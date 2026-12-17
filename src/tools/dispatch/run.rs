//! `agent_dispatch`：推进一波任务图，依赖已完成的节点并行执行。

use std::sync::atomic::Ordering;
use std::sync::Arc;

use serde_json::Value;

use crate::domain::mode::config::Loaded;
use crate::domain::spawn::{self, Launch};
use crate::domain::verify::{self, Verdict};
use crate::runtime::{self, GraphSlot, Slot};

use crate::tools::utils::params::{cwd_of, session_of, u64_field};
use crate::tools::utils::result::result;
use crate::tools::utils::role::{check_subagent_allowed, plan_for};
use crate::tools::utils::stream::{last_meaningful_line, summarize};

/// `agent_dispatch`：推进一波。
pub fn run(params: &Value, slot: &Arc<Slot>) -> Result<String, String> {
    let session = session_of(params);
    let cwd = cwd_of(params);
    let loaded = Loaded::load(cwd.as_deref());

    // 并发由配置决定，但受硬上限与绝对上限两层拦截；被夹小时必须告知用户。
    let (max_parallel, cap_note) = loaded
        .config
        .concurrency
        .resolve(u64_field(params, "maxParallel"));
    let group_limit = loaded.config.concurrency.group_limit();

    // 先取就绪集合，但**先不标记 running**。
    //
    // 早先这里是「取集合 + 立即 mark_running」，而权限校验在后面才做；
    // 校验失败时标记没有回滚，图会永久卡在 running 状态，之后连
    // `agent_plan set` 都被「调度正在运行」挡住。现在把校验提到标记之前。
    let ready = runtime::with_graph(session.as_deref(), |state: &mut GraphSlot| {
        if state.graph.is_running() {
            return Err("已有波次在运行，等待其结束再调用 dispatch".to_string());
        }
        state.graph.propagate_failures();
        let ready = state.graph.ready();
        if ready.is_empty() {
            if state.graph.has_pending() {
                return Err("无进展：剩余节点均被未完成的依赖阻塞".to_string());
            }
            return Err("没有就绪节点（图已完成或为空）".to_string());
        }
        Ok(ready)
    })?;

    // 权限与角色存在性校验：在标记 running **之前**完成，失败时不留下脏状态。
    for id in &ready {
        let role = runtime::with_graph(session.as_deref(), |s: &mut GraphSlot| {
            s.graph.get(id).map(|n| n.role.clone())
        })
        .ok_or_else(|| format!("节点 `{id}` 在调度中消失"))?;
        check_subagent_allowed(&role, &loaded)?;
    }

    // 校验全部通过，才抢占本波。
    //
    // generation 必须在 mark_running **之后**取：mark_running 现在会自增
    // generation（用于触发落盘），若在之前取快照，后面的一致性检查必然
    // 失败，报「计划在调度期间被修改」。
    let generation = runtime::with_graph(session.as_deref(), |state: &mut GraphSlot| {
        for id in &ready {
            state.graph.mark_running(id);
        }
        state.graph.generation
    });

    slot.set_progress(format!("本波 {} 个节点", ready.len()));

    // 状态板：按角色分组折叠，每组最多 `group_limit` 行。
    let board = std::sync::Arc::new(crate::runtime::progress::Board::with_group_limit(
        format!("agent_dispatch ({} 个节点)", ready.len()),
        group_limit,
    ));
    let labels: Vec<String> = ready
        .iter()
        .map(|id| {
            let role = runtime::with_graph(session.as_deref(), |s: &mut GraphSlot| {
                s.graph.get(id).map(|n| n.role.clone())
            });
            match role {
                // 节点建图时 role 已填实；这里只是防御性展示。
                Some(role) => format!("{role}#{id}"),
                None => format!("#{id}"),
            }
        })
        .collect();
    board.declare(labels.clone());
    slot.install_board(board.clone());

    let mut outcomes: Vec<(String, Result<String, String>)> = Vec::new();
    for chunk in ready.chunks(max_parallel) {
        if slot.is_cancelled() {
            break;
        }
        let mut handles = Vec::new();
        for id in chunk {
            let node = runtime::with_graph(session.as_deref(), |s: &mut GraphSlot| {
                s.graph.get(id).cloned()
            })
            .ok_or_else(|| format!("节点 `{id}` 在调度中消失"))?;
            check_subagent_allowed(&node.role, &loaded)?;
            let plan = plan_for(&node.role, &loaded, cwd.as_deref());
            let cancelled = slot.cancelled.clone();
            let task_cwd = cwd.clone();
            let node_id = node.id.clone();
            let label = format!("{}#{}", node.role, node.id);
            board.update(&label, "running", "");
            let stream_board = board.clone();
            let stream_label = label.clone();
            let handle = std::thread::spawn(move || {
                let launch = Launch {
                    role: &node.role,
                    task: &node.task,
                    prompt: plan.prompt.as_deref(),
                    provider: plan.provider.as_deref(),
                    model: plan.model.as_deref(),
                    tools: plan.tools.as_deref(),
                    max_turns: node.max_turns,
                    timeout_seconds: node.timeout_seconds,
                    cwd: task_cwd.as_deref(),
                };
                let outcome = spawn::run_with_progress(
                    &launch,
                    &cancelled,
                    Some(move |chunk: &str| {
                        if let Some(line) = last_meaningful_line(chunk) {
                            stream_board.update(&stream_label, "running", line);
                        }
                    }),
                )?;
                if cancelled.load(Ordering::SeqCst) {
                    return Err("已取消".to_string());
                }
                match verify::check(
                    node.expect_file.as_deref(),
                    node.verify.as_deref(),
                    task_cwd.as_deref(),
                    node.timeout_seconds,
                    &cancelled,
                ) {
                    Verdict::Pass => Ok(outcome.text),
                    Verdict::Fail(reason) => Err(reason),
                }
            });
            handles.push((node_id, label, handle));
        }

        // 按完成顺序收取结果，而不是按派发顺序 join。
        //
        // 顺序 join 的后果是：排在前面的节点跑多久，后面的完成状态就一直
        // 不刷新——即使它们早就结束了。改用通道后，任一节点一结束就立刻
        // 刷新状态板，TUI 里才能看到「谁先完成」。
        let (tx, rx) = std::sync::mpsc::channel();
        let pending = handles.len();
        for (id, label, handle) in handles {
            let tx = tx.clone();
            std::thread::spawn(move || {
                let result = handle
                    .join()
                    .unwrap_or_else(|_| Err(format!("节点 `{id}` 执行线程崩溃")));
                // 接收端消失（取消）时忽略发送失败。
                let _ = tx.send((id, label, result));
            });
        }
        drop(tx);

        for (id, label, result) in rx.iter().take(pending) {
            match &result {
                Ok(output) => board.update(&label, "done", summarize(output)),
                Err(reason) => board.update(&label, "failed", reason.clone()),
            }
            outcomes.push((id, result));
        }
    }

    // 写回结果，并检测图/会话是否在调度期间被改过。
    //
    // 若 generation 变了，说明本波运行期间图被外部改动，结果作废。
    // 此时**必须把本波抢占的节点退回 pending**：早先直接 return Err 而不回滚，
    // 节点会永久停在 running，导致 `set`/`load`/`clear` 全被
    // 「调度正在运行」挡住——图彻底死锁，只能重启进程。
    let (text, details) = runtime::with_graph(session.as_deref(), |state: &mut GraphSlot| {
        if state.graph.generation != generation {
            state.graph.reset_unstarted();
            return Err("计划在调度期间被修改，本波结果已丢弃".to_string());
        }
        let cancelled = slot.is_cancelled();
        let mut lines = String::new();
        // 并发被配置上限夹小时必须回舸，不能默默降级。
        if let Some(note) = &cap_note {
            lines.push_str(&format!("> {note}\n\n"));
        }
        lines.push_str(&format!(
            "并发 {}（本波 {} 个节点，共 {} 波）\n\n",
            max_parallel,
            ready.len(),
            ready.len().div_ceil(max_parallel),
        ));
        lines.push_str("| id | status | 摘要 |\n|---|---|---|\n");
        for (id, result) in &outcomes {
            match result {
                Ok(output) => {
                    let summary = summarize(output).replace('|', "\\|");
                    state.graph.mark_done(id, summarize(output));
                    lines.push_str(&format!("| {id} | done | {summary} |\n"));
                }
                Err(reason) => {
                    state.graph.mark_failed(id, reason.clone());
                    lines.push_str(&format!(
                        "| {id} | failed | {} |\n",
                        reason.replace('|', "\\|")
                    ));
                }
            }
        }
        if cancelled {
            state.graph.reset_unstarted();
            lines.push_str("\n[本波被取消，未开始的节点已退回 pending]\n");
        }
        state.graph.propagate_failures();
        lines.push('\n');
        lines.push_str(&state.graph.render());
        Ok((lines, state.graph.to_value()))
    })?;

    Ok(result(text, details))
}

#[cfg(test)]
mod tests {
    use crate::domain::graph::{Graph, NodeSpec, Status};

    /// 重置全局图为指定节点集合。
    ///
    /// `GRAPH` 是进程级静态，同一模块的测试并行跑会互相覆盖，因此所有
    /// 涉及图的用例合并成**一个** `#[test]` 串行执行。
    fn reset_graph(nodes: Vec<NodeSpec>) {
        crate::runtime::with_graph(None, |slot| {
            slot.graph = Graph::default();
            if !nodes.is_empty() {
                slot.graph.set(nodes, "worker", (8, 300)).unwrap();
            }
        });
    }

    fn spec(id: &str, deps: Vec<&str>) -> NodeSpec {
        NodeSpec {
            id: id.into(),
            task: format!("task {id}"),
            deps: deps.into_iter().map(str::to_string).collect(),
            role: Some("worker".into()),
            max_turns: None,
            timeout_seconds: None,
            expect_file: None,
            verify: None,
        }
    }

    /// 四条与图状态相关的回归，合并为一个用例避免全局状态互相覆盖：
    ///
    /// 1. 权限校验失败不能留下 running（否则图死锁）
    /// 2. `mark_running` 自增 generation 后，快照必须在标记之后取
    /// 3. generation 冲突时必须回滚本波抢占的节点
    /// 4. 失败传播：下游自动 skipped
    #[test]
    fn graph_state_invariants_under_dispatch() {
        // --- 1. 校验失败不留 running ---
        crate::domain::mode::state::reset_state();
        reset_graph(vec![spec("v1", vec![])]);
        let mut config = crate::domain::config::Config::default();
        config.modes.allow_unknown_subagents = false;
        let loaded = crate::domain::mode::config::Loaded {
            config,
            ..Default::default()
        };
        let role =
            crate::runtime::with_graph(None, |slot| slot.graph.get("v1").unwrap().role.clone());
        assert!(
            crate::tools::utils::role::check_subagent_allowed(&role, &loaded).is_err(),
            "未进模式 + 禁止派发，校验应失败"
        );
        let running = crate::runtime::with_graph(None, |slot| slot.graph.is_running());
        assert!(!running, "校验失败后不应有 running 节点");
        crate::domain::mode::state::reset_state();

        // --- 2. generation 快照必须在 mark_running 之后 ---
        reset_graph(vec![spec("g1", vec![])]);
        let snapshot = crate::runtime::with_graph(None, |slot| {
            slot.graph.mark_running("g1");
            slot.graph.generation
        });
        let later = crate::runtime::with_graph(None, |slot| slot.graph.generation);
        assert_eq!(
            snapshot, later,
            "标记 running 后取快照，本波结束不应误判为「被修改」"
        );

        // --- 3. 冲突回滚：running 退回 pending ---
        reset_graph(vec![spec("r1", vec![])]);
        crate::runtime::with_graph(None, |slot| {
            slot.graph.mark_running("r1");
            slot.graph.reset_unstarted();
            assert_eq!(
                slot.graph.get("r1").unwrap().status,
                Status::Pending,
                "冲突后 running 应退回 pending，否则图死锁"
            );
            assert!(!slot.graph.is_running(), "不应残留 running");
        });

        // --- 4. 失败传播：下游自动 skipped ---
        reset_graph(vec![spec("a", vec![]), spec("b", vec!["a"])]);
        crate::runtime::with_graph(None, |slot| {
            slot.graph.mark_failed("a", "boom".into());
            let before = slot.graph.generation;
            slot.graph.propagate_failures();
            assert!(slot.graph.generation > before, "新增 skipped 应自增");
            assert_eq!(slot.graph.get("b").unwrap().status, Status::Skipped);
        });
    }
}
