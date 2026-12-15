//! 工具层：7 个工具的实现与 schema 声明。
//!
//! `agent_task` / `agent_plan` / `agent_dispatch` / `agent_roles` 属于派发面，
//! 模式相关的三个工具由 `plugin::commands` 转接到 `domain::mode::tools`。
//!
//! 与 `rpi-orchestrator` 的差异集中在一点：节点的 `role` 会真正解析成
//! 提示词文件 + 模型 + 工具白名单，而不只是记录。

pub mod schema;

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;

use serde_json::{json, Value};

use crate::domain::graph::{Graph, Node, NodeSpec, Status};
use crate::domain::mode::config::{Loaded, RoleSpec};
use crate::domain::roles;
use crate::domain::spawn::{self, Launch};
use crate::domain::verify::{self, Verdict};
use crate::runtime::{self, SessionGraph, Slot};

/// 任务正文上限（字节）。
pub const MAX_TASK_BYTES: usize = 20_000;

/// 从注入的 `__rpi` 上下文取会话 id。
pub fn session_of(params: &Value) -> Option<String> {
    params
        .get(rpi_plugin_sdk::HOST_CONTEXT_KEY)
        .and_then(|ctx| ctx.get("sessionId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// 从注入上下文取工作目录。
pub fn cwd_of(params: &Value) -> Option<PathBuf> {
    params
        .get(rpi_plugin_sdk::HOST_CONTEXT_KEY)
        .and_then(|ctx| ctx.get("cwd"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

fn str_field<'a>(params: &'a Value, key: &str) -> Option<&'a str> {
    params
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn u64_field(params: &Value, key: &str) -> Option<u64> {
    params.get(key).and_then(Value::as_u64)
}

fn string_list(params: &Value, key: &str) -> Result<Vec<String>, String> {
    match params.get(key).filter(|v| !v.is_null()) {
        None => Ok(Vec::new()),
        Some(value) => {
            serde_json::from_value(value.clone()).map_err(|err| format!("{key} 解析失败: {err}"))
        }
    }
}

/// 角色解析后的执行计划。
struct Plan {
    prompt: Option<String>,
    provider: Option<String>,
    model: Option<String>,
    tools: Option<String>,
    max_turns: u64,
    timeout_seconds: u64,
}

fn plan_for(role: &str, loaded: &Loaded, cwd: Option<&Path>) -> Plan {
    let spec = loaded.roles.get(role);
    let tools = spec
        .and_then(|s| s.tools.clone())
        .map(|list| list.join(","));
    let provider = spec.and_then(|s| s.provider.clone());
    let model = spec.and_then(|s| s.model.clone());
    let max_turns = spec.map_or(loaded.config.defaults.max_turns, |s| s.max_turns);
    let timeout_seconds = spec.map_or(loaded.config.defaults.timeout_seconds, |s| {
        s.timeout_seconds
    });

    // 提示词优先取 roles/<name>.md 的正文；没有则回退到旧的 agent-team/<name>.md。
    let prompt = match spec {
        Some(role_spec) if !role_spec.body.trim().is_empty() => {
            Some(role_spec.body.trim().to_string())
        }
        _ => roles::resolve(role, None, cwd).combined(),
    };

    Plan {
        prompt,
        provider,
        model,
        tools,
        max_turns,
        timeout_seconds,
    }
}

/// 校验当前模式是否允许派发该角色。
fn check_subagent_allowed(role: &str, loaded: &Loaded, session: &str) -> Result<(), String> {
    let state = crate::domain::mode::state::snapshot(session);
    if state.allows_subagent(role, loaded.config.modes.allow_unknown_subagents) {
        return Ok(());
    }
    let active = state.active.as_deref().unwrap_or("当前");
    let allowed = if state.allowed_subagents.is_empty() {
        "（禁止派发子 Agent）".to_string()
    } else {
        state.allowed_subagents.join("、")
    };
    Err(format!(
        "当前 {active} 模式只允许派发给：{allowed}。`{role}` 不在白名单内。\n\
         用 `mode_switch action=exit` 退出模式，或改派白名单内的角色。"
    ))
}

/// 构造成功结果 JSON（`AgentToolResult` 形状）。
///
/// `details.markdown = true` 告诉 TUI 用 markdown 组件渲染正文，而不是把
/// `| a | b |` 与 `###` 当作纯文本打印。本扩展所有工具正文都是 markdown
/// 表格或列表，因此统一开启；已存在的 details 字段保持不变。
fn result(text: String, details: Value) -> String {
    payload(text, details)
}

/// 注入 `markdown: true` 并组装 result JSON。
///
/// `details` 非对象时（含 `Null`）替换为只含开关的对象，避免丢弃标记。
pub(crate) fn payload(text: String, details: Value) -> String {
    let details = match details {
        Value::Object(mut map) => {
            map.insert("markdown".to_string(), Value::Bool(true));
            Value::Object(map)
        }
        _ => json!({ "markdown": true }),
    };
    json!({ "content": [{ "text": text }], "details": details }).to_string()
}

/// `agent_task`：按角色跑一次委派。
pub fn run_task(params: &Value, slot: &Arc<Slot>) -> Result<String, String> {
    let task = str_field(params, "task").ok_or("task 不能为空")?;
    if task.len() > MAX_TASK_BYTES {
        return Err(format!(
            "task 过长（{} 字节，上限 {MAX_TASK_BYTES}）",
            task.len()
        ));
    }
    let role = str_field(params, "role").unwrap_or("worker");
    if !roles::is_valid_role_name(role) {
        return Err(format!("role 名非法: `{role}`"));
    }
    let cwd = cwd_of(params);
    let loaded = Loaded::load(cwd.as_deref());
    let session_key = crate::runtime::session_key(session_of(params).as_deref());
    check_subagent_allowed(role, &loaded, &session_key)?;
    let mut plan = plan_for(role, &loaded, cwd.as_deref());

    if let Some(turns) = u64_field(params, "maxTurns") {
        plan.max_turns = turns.clamp(1, 32);
    }
    if let Some(timeout) = u64_field(params, "timeoutSeconds") {
        plan.timeout_seconds = timeout.clamp(10, 1800);
    }

    slot.set_progress(format!("角色 `{role}` 执行中"));
    let board = std::sync::Arc::new(crate::runtime::progress::Board::new(format!(
        "agent_task ({role})"
    )));
    board.declare(vec![format!("{role}#task")]);
    board.update(&format!("{role}#task"), "running", "");
    slot.install_board(board.clone());
    let launch = Launch {
        role,
        task,
        prompt: plan.prompt.as_deref(),
        provider: plan.provider.as_deref(),
        model: plan.model.as_deref(),
        tools: plan.tools.as_deref(),
        max_turns: plan.max_turns,
        timeout_seconds: plan.timeout_seconds,
        cwd: cwd.as_deref(),
    };
    let label = format!("{role}#task");
    let stream_board = board.clone();
    let stream_label = label.clone();
    let outcome = spawn::run_with_progress(
        &launch,
        &slot.cancelled,
        Some(move |chunk: &str| {
            if let Some(line) = last_meaningful_line(chunk) {
                stream_board.update(&stream_label, "running", line);
            }
        }),
    )?;
    board.update(&label, "done", summarize(&outcome.text));

    let details = json!({
        "role": role,
        "rolePromptFound": plan.prompt.is_some(),
        "tools": plan.tools,
        "provider": plan.provider,
        "model": plan.model,
        "maxTurns": plan.max_turns,
        "timeoutSeconds": plan.timeout_seconds,
        "turnLimited": outcome.turn_limited,
    });
    let mut body = outcome.text;
    if outcome.turn_limited {
        body.push_str(
            "\n\n[注意] 子进程达到轮数上限而退出（turnLimited），结果不代表任务完成，请复核交付物。",
        );
    }
    Ok(result(body, details))
}

/// `agent_plan`：建图 / 改图 / 展示。
pub fn run_plan(params: &Value) -> Result<String, String> {
    let action = str_field(params, "action").unwrap_or("show");
    let session = session_of(params);
    let cwd = cwd_of(params);
    let loaded = Loaded::load(cwd.as_deref());
    let defaults = (
        loaded.config.defaults.max_turns,
        loaded.config.defaults.timeout_seconds,
    );

    match action {
        "show" => runtime::with_graph(session.as_deref(), |state: &mut SessionGraph| {
            let text = state.graph.render();
            Ok(result(text, state.graph.to_value()))
        }),
        "set" => {
            let raw = params.get("nodes").ok_or("action=set 需要 nodes 数组")?;
            if raw.as_array().map(|a| a.is_empty()).unwrap_or(true) {
                return Err("nodes 必须是非空数组".to_string());
            }
            let specs: Vec<NodeSpec> = serde_json::from_value(raw.clone())
                .map_err(|err| format!("nodes 解析失败: {err}"))?;
            let default_role = str_field(params, "role").unwrap_or("worker");
            runtime::with_graph(session.as_deref(), |state: &mut SessionGraph| {
                if state.graph.is_running() {
                    return Err("调度正在运行，请等本波结束后再改图".to_string());
                }
                state.graph.set(specs, default_role, defaults)?;
                let text = state.graph.render();
                Ok(result(text, state.graph.to_value()))
            })
        }
        "update" => {
            let added: Vec<NodeSpec> = params
                .get("addNodes")
                .filter(|v| !v.is_null())
                .map(|v| serde_json::from_value(v.clone()))
                .transpose()
                .map_err(|err| format!("addNodes 解析失败: {err}"))?
                .unwrap_or_default();
            let removed = string_list(params, "removeIds")?;
            let reset = string_list(params, "reset")?;
            let set_deps = parse_set_deps(params)?;
            let default_role = str_field(params, "role").unwrap_or("worker");
            runtime::with_graph(session.as_deref(), |state: &mut SessionGraph| {
                if state.graph.is_running() {
                    return Err("调度正在运行，请等本波结束后再改图".to_string());
                }
                apply_update(
                    &mut state.graph,
                    added,
                    &removed,
                    set_deps,
                    &reset,
                    default_role,
                    defaults,
                )?;
                state.graph.generation += 1;
                let text = state.graph.render();
                Ok(result(text, state.graph.to_value()))
            })
        }
        other => Err(format!("未知 action: `{other}`（可用 set/update/show）")),
    }
}

fn parse_set_deps(params: &Value) -> Result<Vec<(String, Vec<String>)>, String> {
    let Some(value) = params.get("setDeps").filter(|v| !v.is_null()) else {
        return Ok(Vec::new());
    };
    let array = value.as_array().ok_or("setDeps 必须是数组")?;
    let mut out = Vec::with_capacity(array.len());
    for item in array {
        let id = item
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or("setDeps 每项需要 id")?;
        let deps = item
            .get("deps")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        out.push((id, deps));
    }
    Ok(out)
}

fn node_spec(node: &Node) -> NodeSpec {
    NodeSpec {
        id: node.id.clone(),
        task: node.task.clone(),
        deps: node.deps.clone(),
        role: Some(node.role.clone()),
        max_turns: Some(node.max_turns),
        timeout_seconds: Some(node.timeout_seconds),
        expect_file: node.expect_file.clone(),
        verify: node.verify.clone(),
    }
}

fn apply_update(
    graph: &mut Graph,
    added: Vec<NodeSpec>,
    removed: &[String],
    set_deps: Vec<(String, Vec<String>)>,
    reset: &[String],
    default_role: &str,
    defaults: (u64, u64),
) -> Result<(), String> {
    // 先追加，再删除，再改依赖，最后重置（顺序影响校验结果）。
    if !added.is_empty() {
        let previous: std::collections::BTreeMap<String, Status> = graph
            .nodes
            .iter()
            .map(|n| (n.id.clone(), n.status))
            .collect();
        let mut existing: Vec<NodeSpec> = graph.nodes.iter().map(node_spec).collect();
        existing.extend(added);
        graph.set(existing, default_role, defaults)?;
        // 保留原有节点状态，避免改图把已完成的工作重置。
        for node in &mut graph.nodes {
            if let Some(status) = previous.get(&node.id) {
                node.status = *status;
            }
        }
    }

    for id in removed {
        let id = id.trim();
        if graph.get(id).is_some() {
            graph.nodes.retain(|n| n.id != id);
            for node in &mut graph.nodes {
                node.deps.retain(|d| d != id);
            }
        }
    }

    for (id, deps) in set_deps {
        if graph.get(&id).is_none() {
            return Err(format!("setDeps 指向不存在的节点 `{id}`"));
        }
        let cleaned: Vec<String> = deps
            .iter()
            .map(|d| d.trim().to_string())
            .filter(|d| !d.is_empty())
            .collect();
        for dep in &cleaned {
            if graph.get(dep).is_none() {
                return Err(format!("节点 `{id}` 依赖不存在的 `{dep}`"));
            }
        }
        if let Some(node) = graph.nodes.iter_mut().find(|n| n.id == id) {
            node.deps = cleaned;
        }
    }

    for id in reset {
        let id = id.trim();
        let node = graph
            .nodes
            .iter_mut()
            .find(|n| n.id == id)
            .ok_or_else(|| format!("reset 指向不存在的节点 `{id}`"))?;
        node.status = Status::Pending;
        node.note = None;
    }

    graph.check_cycle()
}

/// `agent_dispatch`：推进一波。
pub fn run_dispatch(params: &Value, slot: &Arc<Slot>) -> Result<String, String> {
    let session = session_of(params);
    let cwd = cwd_of(params);
    let loaded = Loaded::load(cwd.as_deref());
    let session_key = crate::runtime::session_key(session.as_deref());

    // 并发由配置决定，但受硬上限与绝对上限两层拦截；被夹小时必须告知用户。
    let (max_parallel, cap_note) = loaded
        .config
        .concurrency
        .resolve(u64_field(params, "maxParallel"));
    let group_limit = loaded.config.concurrency.group_limit();

    // 取就绪集合，并在锁内标记 running 抢占本波。
    let (ready, generation) =
        runtime::with_graph(session.as_deref(), |state: &mut SessionGraph| {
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
            for id in &ready {
                state.graph.mark_running(id);
            }
            Ok((ready, state.graph.generation))
        })?;

    slot.set_progress(format!("本波 {} 个节点", ready.len()));

    // 状态板：按角色分组折叠，每组最多 `group_limit` 行。
    let board = std::sync::Arc::new(crate::runtime::progress::Board::with_group_limit(
        format!("agent_dispatch ({} 个节点)", ready.len()),
        group_limit,
    ));
    let labels: Vec<String> = ready
        .iter()
        .map(|id| {
            let role = runtime::with_graph(session.as_deref(), |s: &mut SessionGraph| {
                s.graph.get(id).map(|n| n.role.clone())
            })
            .unwrap_or_else(|| "worker".to_string());
            format!("{role}#{id}")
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
            let node = runtime::with_graph(session.as_deref(), |s: &mut SessionGraph| {
                s.graph.get(id).cloned()
            })
            .ok_or_else(|| format!("节点 `{id}` 在调度中消失"))?;
            check_subagent_allowed(&node.role, &loaded, &session_key)?;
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
    let (text, details) = runtime::with_graph(session.as_deref(), |state: &mut SessionGraph| {
        if state.graph.generation != generation {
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

/// 从子进程输出增量里提取「最后一行有效内容」，用于状态板实时摘要。
///
/// 回调收到的是原始字节块，可能只有半行、也可能整块是空白。这里只取最后
/// 一个非空行并截断长度——状态板一行放不下完整输出，也没必要放。
fn last_meaningful_line(chunk: &str) -> Option<String> {
    chunk
        .lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty())
        .map(|line| {
            let cleaned = line.trim_start_matches(|c: char| {
                c.is_whitespace() || c == '>' || c == '-' || c == '*'
            });
            let text = if cleaned.is_empty() { line } else { cleaned };
            if text.chars().count() > 80 {
                format!("{}…", text.chars().take(80).collect::<String>())
            } else {
                text.to_string()
            }
        })
}
fn summarize(text: &str) -> String {
    let first = text.lines().next().unwrap_or("").trim();
    if first.is_empty() {
        "完成（无文本）".to_string()
    } else if first.chars().count() > 120 {
        format!("{}…", first.chars().take(120).collect::<String>())
    } else {
        first.to_string()
    }
}

/// 角色清单工具：列出可用角色及其配置来源。
pub fn run_roles(params: &Value) -> Result<String, String> {
    let cwd = cwd_of(params);
    let loaded = Loaded::load(cwd.as_deref());

    // 新目录（roles/*.md）优先；旧目录（agent-team/<role>.md）作为补充。
    //
    // 再套一层 `loaded.modes` 过滤：即便 `list_roles` 已经跳过 `modes/`，
    // 项目级 preset 目录仍可能与某个模式同名，这里兜住，避免把模式名
    // 报成「提示词缺失的角色」。
    let mut names: Vec<String> = loaded.roles.keys().cloned().collect();
    for name in roles::list_roles(cwd.as_deref()) {
        if loaded.modes.contains_key(&name) {
            continue;
        }
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names.sort();

    if names.is_empty() {
        return Ok(result(
            "未找到任何角色。请把 `<name>.md` 放进 `agent-team/roles/` 或 `~/.rpi/agent/agent-team/roles/`。"
                .to_string(),
            json!({ "roles": [] }),
        ));
    }

    let mut text = String::from(
        "| 角色 | 提示词 | 模型 | 工具 | maxTurns | timeout |\n|---|---|---|---|---|---|\n",
    );
    let mut details = Vec::new();
    let defaults = &loaded.config.defaults;

    for name in &names {
        let spec: Option<&RoleSpec> = loaded.roles.get(name);
        let legacy = roles::resolve(name, None, cwd.as_deref());
        let prompt_found = spec.is_some_and(|s| !s.body.trim().is_empty()) || legacy.is_found();

        let provider = spec.and_then(|s| s.provider.clone());
        let model = spec.and_then(|s| s.model.clone());
        let model_label = match (&provider, &model) {
            (Some(p), Some(m)) => format!("{p}/{m}"),
            _ => "继承调用方".to_string(),
        };
        let tools_vec = spec.and_then(|s| s.tools.clone());
        let tools_label = tools_vec
            .as_ref()
            .map(|t| t.join(","))
            .unwrap_or_else(|| "全部".to_string());
        let max_turns = spec.map_or(defaults.max_turns, |s| s.max_turns);
        let timeout_seconds = spec.map_or(defaults.timeout_seconds, |s| s.timeout_seconds);

        text.push_str(&format!(
            "| {name} | {} | {model_label} | {tools_label} | {max_turns} | {timeout_seconds}s |\n",
            if prompt_found { "已加载" } else { "缺失" }
        ));
        details.push(json!({
            "role": name,
            "promptFound": prompt_found,
            "provider": provider,
            "model": model,
            "tools": tools_vec,
            "maxTurns": max_turns,
            "timeoutSeconds": timeout_seconds,
            "source": spec.map(|s| s.source.display().to_string()),
        }));
    }

    if !loaded.errors.is_empty() {
        text.push_str("\n**加载错误**\n");
        for err in &loaded.errors {
            text.push_str(&format!("- {err}\n"));
        }
    }

    Ok(result(
        text,
        json!({ "roles": details, "errors": loaded.errors }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 回归：TUI 靠 `details.markdown = true` 决定走 markdown 渲染，
    /// 缺少该标记时表格会被当作纯文本打印（管道符原样出现）。
    #[test]
    fn result_marks_body_as_markdown() {
        let encoded = payload("| a | b |".to_string(), json!({ "k": 1 }));
        let parsed: Value = serde_json::from_str(&encoded).unwrap();
        assert_eq!(parsed["details"]["markdown"], Value::Bool(true));
        // 原有字段必须保留，不能被标记覆盖掉。
        assert_eq!(parsed["details"]["k"], 1);
        assert_eq!(parsed["content"][0]["text"], "| a | b |");
    }

    /// `details` 不是对象时也不能丢标记。
    #[test]
    fn result_keeps_markdown_flag_for_non_object_details() {
        for details in [Value::Null, json!([]), json!("x")] {
            let encoded = payload("### t".to_string(), details);
            let parsed: Value = serde_json::from_str(&encoded).unwrap();
            assert_eq!(parsed["details"]["markdown"], Value::Bool(true));
        }
    }

    /// 状态板摘要取最后一行有效内容，忽略空白与纯符号行。
    #[test]
    fn last_line_picks_trailing_content() {
        assert_eq!(
            last_meaningful_line("第一行\n第二行\n").as_deref(),
            Some("第二行")
        );
        assert_eq!(last_meaningful_line("   \n\n  \n"), None);
        assert_eq!(last_meaningful_line(""), None);
    }

    /// 超长行必须截断，否则状态板一行放不下。
    #[test]
    fn last_line_truncates_long_content() {
        let long = "x".repeat(200);
        let got = last_meaningful_line(&long).expect("应有内容");
        assert!(got.chars().count() <= 81, "未截断：{}", got.chars().count());
        assert!(got.ends_with('…'));
    }

    /// 常见的前缀符号（列表、引用）应被剥掉，只留正文。
    #[test]
    fn last_line_strips_list_markers() {
        assert_eq!(last_meaningful_line("- 列表项").as_deref(), Some("列表项"));
        assert_eq!(last_meaningful_line("> 引用").as_deref(), Some("引用"));
    }

    /// 回归：工具返回值必须是**单个完整 JSON**。
    ///
    /// 历史上 `inline_block` 会往结果串尾部拼 `标记+JSON`，导致宿主解析失败、
    /// 界面显示「工具成功但内容为空」。任何往尾部追加不属于 JSON 的内容都会
    /// 被这条测试拦下。
    #[test]
    fn tool_result_is_pure_json() {
        let encoded = payload("# 标题\n\n正文".to_string(), json!({ "k": 1 }));
        let parsed: Value = serde_json::from_str(&encoded)
            .unwrap_or_else(|err| panic!("工具结果不是合法 JSON: {err}\n原始值：{encoded}"));
        assert!(parsed["content"].is_array());
        assert_eq!(parsed["details"]["markdown"], Value::Bool(true));
        // 尾部不能有多余字符：能被解析说明整体合法，这里再确认无残留标记。
        assert!(!encoded.contains("@@agent-team-catalog@@"));
    }
}
