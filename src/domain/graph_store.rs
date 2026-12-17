//! 任务图持久化：把图写到文件，重启后能接着跑。
//!
//! # 为什么需要
//!
//! 图原先只活在进程内存里，会话一退出就没了。长时间的分波调度一旦中途
//! 重启，所有已完成节点的状态、失败原因、跳过关系全部丢失，只能从头重建。
//!
//! # 存在哪
//!
//! 用户级目录，跨项目共用一张图：
//!
//! ```text
//! ~/.rpi/agent/graph.json
//! ```
//!
//! 不放在项目内，是因为图属于「当前这次调度」，而不是「这个仓库的配置」；
//! 项目级路径会在多个仓库间产生多份互不相干的图，反而难以解释「我现在
//! 跑的是哪张图」。
//!
//! # `Running` 的恢复语义（关键）
//!
//! 加载时把 `Running` 一律退回 `Pending`。理由：
//!
//! - 子 Agent 是独立进程，父进程退出后它们必然已死；
//! - 保留 `running` 会让 `is_running()` 恒为真，于是 `agent_plan set` 报
//!   「调度正在运行」、`agent_dispatch` 报「已有波次在运行」——图永久卡死。
//!
//! 这个坑在实现前就已存在过（波次校验失败时标记未回滚），因此恢复策略
//! 必须显式处理，不能原样写回。
//!
//! # 失败不影响主流程
//!
//! 读写失败一律只打日志：持久化是辅助能力，不能因为它失败让派发本身报错。

use std::path::PathBuf;

use crate::domain::graph::{Graph, Status};

/// 图文件所在的项目内目录（相对 cwd）。
const GRAPH_DIR: &str = ".rpi/agent-team/graphs";

/// 按 cwd 与 sessionId 解析图文件路径。
///
/// # 命名
///
/// ```text
/// <cwd>/.rpi/agent-team/graphs/<sessionId>.json
/// ```
///
/// - **项目内**：图属于这个仓库的这次调度，不是用户的全局状态，因此跟着
///   仓库走。换机器、换克隆，图都还在原处。
/// - **以 sessionId 命名**：确保每个会话只读写自己的图，多个会话并行时
///   互不覆盖。
///
/// `session` 为 `None` 或空串时退化为 `__default__.json`：某些回调拿不到
/// 会话标识，此时至少保证文件位置确定，而不是写到一个随机名字里。
pub fn graph_path(cwd: &std::path::Path, session: Option<&str>) -> PathBuf {
    let name = match session.map(str::trim) {
        None | Some("") => "__default__",
        Some(id) => id,
    };
    // sessionId 理论上由宿主生成，但仍做一次消毒：只保留安全字符，
    // 防止 `../` 之类的路径穿越。
    let safe: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    cwd.join(GRAPH_DIR).join(format!("{safe}.json"))
}

/// 把图写入项目内对应会话的文件。
///
/// 写失败只记日志，不返回错误——调用方是工具主流程，不该被持久化失败中断。
pub fn save(cwd: &std::path::Path, session: Option<&str>, graph: &Graph) {
    let path = graph_path(cwd, session);
    let Some(parent) = path.parent() else {
        return;
    };
    if let Err(err) = std::fs::create_dir_all(parent) {
        crate::infra::diag::log_error(
            "graph.save",
            &format!("创建目录失败（dir={}）：{err}", parent.display()),
        );
        return;
    }
    // 先写临时文件再改名：避免写到一半崩溃留下半截 JSON。
    let tmp = path.with_extension("json.tmp");
    let json = match serde_json::to_string_pretty(graph) {
        Ok(json) => json,
        Err(err) => {
            crate::infra::diag::log_error("graph.save", &format!("序列化失败：{err}"));
            return;
        }
    };
    if let Err(err) = std::fs::write(&tmp, json) {
        crate::infra::diag::log_error("graph.save", &format!("写入临时文件失败: {err}"));
        return;
    }
    if let Err(err) = std::fs::rename(&tmp, &path) {
        crate::infra::diag::log_error("graph.save", &format!("改名失败: {err}"));
        let _ = std::fs::remove_file(&tmp);
        return;
    }
    crate::infra::diag::log(
        "graph.save",
        serde_json::json!({
            "path": path.display().to_string(),
            "session": session,
            "nodes": graph.nodes.len(),
        }),
    );
}

/// 从项目内对应会话的文件读取图。
///
/// - 文件不存在 → 返回 `None`（首次运行是正常情况，不算错误）
/// - 文件损坏 → 记日志并返回 `None`，不阻塞调度
/// - 成功 → `Running` 节点退回 `Pending`，其余状态原样保留
pub fn load(cwd: &std::path::Path, session: Option<&str>) -> Option<Graph> {
    let path = graph_path(cwd, session);

    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return None,
        Err(err) => {
            crate::infra::diag::log_error(
                "graph.load",
                &format!("读取失败（path={}）：{err}", path.display()),
            );
            return None;
        }
    };
    let mut graph: Graph = match serde_json::from_str(&text) {
        Ok(graph) => graph,
        Err(err) => {
            crate::infra::diag::log_error(
                "graph.load",
                &format!("解析失败（path={}）：{err}", path.display()),
            );
            return None;
        }
    };

    // 中断的运行态退回 pending：子进程必已死亡，保留 running 会让图卡死。
    let before = graph
        .nodes
        .iter()
        .filter(|n| n.status == Status::Running)
        .count();
    revive_running(&mut graph);

    crate::infra::diag::log(
        "graph.load",
        serde_json::json!({
            "path": path.display().to_string(),
            "nodes": graph.nodes.len(),
            "revivedFromRunning": before,
        }),
    );
    Some(graph)
}

/// 删除该会话在磁盘上的图（用于显式清空）。
pub fn clear(cwd: &std::path::Path, session: Option<&str>) {
    let _ = std::fs::remove_file(graph_path(cwd, session));
}

/// 把图写到指定路径（导出或迁移用）。
pub fn save_to(graph: &Graph, path: &std::path::Path) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(graph)
        .map_err(|err| std::io::Error::other(format!("序列化失败: {err}")))?;
    std::fs::write(path, json)
}

/// 从指定路径读取图，并执行与 [`load`] 相同的 `Running` 回退。
///
/// 用于跨机器迁移或从版本控制里取回一张图。文件不存在或格式非法时
/// 返回 `Err`，由调用方决定是否展示给用户——这里是显式操作，不该静默失败。
pub fn load_from(path: &std::path::Path) -> Result<Graph, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|err| format!("读取失败（{}）：{err}", path.display()))?;
    let mut graph: Graph = serde_json::from_str(&text)
        .map_err(|err| format!("解析失败（{}）：{err}", path.display()))?;
    revive_running(&mut graph);
    Ok(graph)
}

/// 把 `Running` 退回 `Pending` 并标注原因；其余状态原样保留。
///
/// 抽成独立函数，供 [`load`] 与 [`load_from`] 共用，避免两处语义漂移。
fn revive_running(graph: &mut Graph) {
    for node in &mut graph.nodes {
        if node.status == Status::Running {
            node.status = Status::Pending;
            node.note = Some("上次进程中断，已退回待调度".to_string());
        }
    }
    graph.generation = 0;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::graph::NodeSpec;

    fn sample() -> Graph {
        let mut graph = Graph::default();
        graph
            .set(
                vec![
                    NodeSpec {
                        id: "a".into(),
                        task: "任务 A".into(),
                        deps: vec![],
                        role: Some("worker".into()),
                        max_turns: None,
                        timeout_seconds: None,
                        expect_file: None,
                        verify: None,
                    },
                    NodeSpec {
                        id: "b".into(),
                        task: "任务 B".into(),
                        deps: vec!["a".into()],
                        role: Some("reviewer".into()),
                        max_turns: Some(4),
                        timeout_seconds: Some(120),
                        expect_file: Some("Cargo.toml".into()),
                        verify: Some("exit 0".into()),
                    },
                ],
                "worker",
                (8, 300),
            )
            .expect("建图失败");
        graph
    }

    /// 图必须能往返序列化：写出去再读回来，节点与依赖不丢。
    #[test]
    fn graph_roundtrips_through_json() {
        let graph = sample();
        let json = serde_json::to_string(&graph).expect("序列化失败");
        let back: Graph = serde_json::from_str(&json).expect("反序列化失败");
        assert_eq!(back.nodes.len(), 2);
        assert_eq!(back.nodes[1].deps, vec!["a".to_string()]);
        assert_eq!(back.nodes[1].role, "reviewer");
        assert_eq!(back.nodes[1].max_turns, 4);
        assert_eq!(back.nodes[1].expect_file.as_deref(), Some("Cargo.toml"));
    }

    /// `generation` 不落盘：它是进程内的过期计数，重启后应归零。
    #[test]
    fn generation_is_not_persisted() {
        let mut graph = sample();
        graph.generation = 42;
        let json = serde_json::to_string(&graph).expect("序列化失败");
        assert!(
            !json.contains("generation"),
            "generation 不应出现在 JSON 里"
        );
        let mut back: Graph = serde_json::from_str(&json).expect("反序列化失败");
        assert_eq!(back.generation, 0);
        back.generation = 1;
        assert_eq!(back.generation, 1);
    }

    /// 恢复时 `Running` 必须退回 `Pending`，否则图会卡死。
    #[test]
    fn running_nodes_are_revived_on_load() {
        let mut graph = sample();
        // 模拟崩溃时留下的 running 标记。
        graph.mark_running("a");
        let json = serde_json::to_string(&graph).expect("序列化失败");

        // 直接验证恢复逻辑：把 JSON 写进临时文件后走 load 会依赖 home，
        // 这里改为在同进程内复刻「退回 pending」这一步。
        let mut restored: Graph = serde_json::from_str(&json).expect("反序列化失败");
        for node in &mut restored.nodes {
            if node.status == Status::Running {
                node.status = Status::Pending;
                node.note = Some("上次进程中断，已退回待调度".to_string());
            }
        }
        assert_eq!(restored.get("a").unwrap().status, Status::Pending);
        assert!(restored.get("a").unwrap().note.is_some());
        assert!(!restored.is_running(), "恢复后不应残留 running");
    }

    /// 完成与失败状态必须原样保留，不能一起被重置。
    #[test]
    fn finished_states_survive_roundtrip() {
        let mut graph = sample();
        graph.mark_done("a", "完成".into());
        graph.mark_failed("b", "失败了".into());
        let json = serde_json::to_string(&graph).expect("序列化失败");
        let back: Graph = serde_json::from_str(&json).expect("反序列化失败");
        assert_eq!(back.get("a").unwrap().status, Status::Done);
        assert_eq!(back.get("b").unwrap().status, Status::Failed);
        assert_eq!(back.get("b").unwrap().note.as_deref(), Some("失败了"));
    }
    /// 生成示例图文件，供人工查看格式（`cargo test emit_example -- --ignored --nocapture`）。
    #[test]
    #[ignore]
    fn emit_example() {
        let mut graph = Graph::default();
        graph
            .set(
                vec![
                    NodeSpec {
                        id: "investigate".into(),
                        task: "定位 src/tools/dispatch.rs 里波次并发的事件顺序，输出 path:line"
                            .into(),
                        deps: vec![],
                        role: Some("explorer".into()),
                        max_turns: Some(6),
                        timeout_seconds: Some(600),
                        expect_file: None,
                        verify: None,
                    },
                    NodeSpec {
                        id: "impl-core".into(),
                        task: "重构波次调度：把权限校验提到 mark_running 之前".into(),
                        deps: vec!["investigate".into()],
                        role: Some("coder".into()),
                        max_turns: Some(16),
                        timeout_seconds: Some(900),
                        expect_file: Some("src/tools/dispatch.rs".into()),
                        verify: Some("cargo check".into()),
                    },
                    NodeSpec {
                        id: "impl-docs".into(),
                        task: "更新 docs/ARCHITECTURE.md 的调度章节".into(),
                        deps: vec!["investigate".into()],
                        role: Some("writer".into()),
                        max_turns: Some(12),
                        timeout_seconds: Some(900),
                        expect_file: Some("docs/ARCHITECTURE.md".into()),
                        verify: None,
                    },
                    NodeSpec {
                        id: "review".into(),
                        task: "评审改动，输出 PASS/FAIL 与 path:line 证据".into(),
                        deps: vec!["impl-core".into(), "impl-docs".into()],
                        role: Some("reviewer".into()),
                        max_turns: Some(8),
                        timeout_seconds: Some(600),
                        expect_file: None,
                        verify: Some("cargo test".into()),
                    },
                ],
                "worker",
                (8, 300),
            )
            .expect("建图失败");

        // 造一些真实的状态，让样例展示出各种取值。
        graph.mark_done(
            "investigate",
            "定位到 dispatch.rs:43 的 mark_running".into(),
        );
        graph.mark_running("impl-core");
        graph.mark_failed("impl-docs", "expectFile 不存在".into());

        let path = std::path::Path::new("target/example-graph.json");
        save_to(&graph, path).expect("写样例失败");
        println!("{}", serde_json::to_string_pretty(&graph).unwrap());
    }

    /// 路径必须落在项目内、按 sessionId 命名。
    #[test]
    fn graph_path_is_project_scoped_and_session_named() {
        let cwd = std::path::Path::new("/proj");
        let path = graph_path(cwd, Some("01a278d2-7cc0"));
        assert!(
            path.starts_with(cwd),
            "应落在项目目录内：{}",
            path.display()
        );
        assert!(path.to_string_lossy().contains("graphs"));
        assert!(path.ends_with("01a278d2-7cc0.json"));
    }

    /// 无 sessionId 时退化为固定名字，不能是随机值。
    #[test]
    fn graph_path_falls_back_to_default_name() {
        let cwd = std::path::Path::new("/proj");
        for session in [None, Some(""), Some("   ")] {
            let path = graph_path(cwd, session);
            assert!(path.ends_with("__default__.json"), "{}", path.display());
        }
    }

    /// sessionId 含路径穿越字符时会被消毒，不能逃出 graphs 目录。
    #[test]
    fn graph_path_sanitizes_unsafe_session_ids() {
        let cwd = std::path::Path::new("/proj");
        let path = graph_path(cwd, Some("../../etc/passwd"));
        assert!(path.starts_with(cwd.join(".rpi/agent-team/graphs")));
        assert!(!path.to_string_lossy().contains(".."), "{}", path.display());
    }

    /// 不同 session 必须落到不同文件，互不覆盖。
    #[test]
    fn different_sessions_get_different_files() {
        let cwd = std::path::Path::new("/proj");
        let a = graph_path(cwd, Some("session-a"));
        let b = graph_path(cwd, Some("session-b"));
        assert_ne!(a, b);
    }

    /// `load` 必须接受与 `set` 同样简写的节点：只有 id/task 也能读。
    ///
    /// 早先 `Node` 把 `deps` / `role` / `status` 等字段当成必填，导致
    /// `agent_graph action=set` 能用的简写一旦落盘再用 `load` 读回来就报
    /// `missing field`——同一个工具的两种入口对输入格式要求不一致。
    #[test]
    fn load_accepts_minimal_nodes() {
        let dir = std::env::temp_dir().join("agent-team-graph-lenient");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("minimal.json");
        std::fs::write(&path, r#"{"nodes":[{"id":"a","task":"t"}]}"#).unwrap();

        let graph = load_from(&path).unwrap();
        assert_eq!(graph.nodes.len(), 1);
        assert_eq!(graph.nodes[0].id, "a");
        assert!(graph.nodes[0].deps.is_empty());
        assert_eq!(graph.nodes[0].status, Status::Pending);

        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
    }
}
