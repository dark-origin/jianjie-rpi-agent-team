//! 任务图（DAG）：节点、依赖、状态与守卫。
//!
//! 状态机：`pending → running → done | failed`，依赖失败的节点转 `skipped`。
//! 所有守卫在代码里强制，不依赖模型自觉。

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 节点状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// 待调度；也是从文件加载时的默认值。
    #[default]
    Pending,
    Running,
    Done,
    Failed,
    Skipped,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Pending => "pending",
            Status::Running => "running",
            Status::Done => "done",
            Status::Failed => "failed",
            Status::Skipped => "skipped",
        }
    }
}

/// 一个任务节点。
///
/// 双向可序列化：既要能写进 `graph.json`（Serialize），也要能从那里读回来
/// 继续跑（Deserialize）。`status` 与 `note` 一并持久化，重启后才知道
/// 哪些节点已经完成。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Node {
    pub id: String,
    pub task: String,
    /// 依赖节点；缺省为空，与 [`NodeSpec`] 的宽容度保持一致。
    #[serde(default)]
    pub deps: Vec<String>,
    /// 角色名；决定提示词、模型与工具白名单。
    ///
    /// 从文件加载时允许缺省，由加载方用配置默认值填入。
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub max_turns: u64,
    #[serde(default)]
    pub timeout_seconds: u64,
    /// 验收：必须存在的路径。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expect_file: Option<String>,
    /// 验收：必须通过的 shell 命令。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verify: Option<String>,
    /// 节点状态；缺省为 `pending`，使 `load` 可以接受只写 id/task 的简写。
    #[serde(default)]
    pub status: Status,
    /// 失败原因或结果摘要。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// 建图/改图的输入节点（不含状态）。
#[derive(Debug, Clone, Deserialize)]
pub struct NodeSpec {
    pub id: String,
    pub task: String,
    #[serde(default)]
    pub deps: Vec<String>,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default, alias = "maxTurns")]
    pub max_turns: Option<u64>,
    #[serde(default, alias = "timeoutSeconds")]
    pub timeout_seconds: Option<u64>,
    #[serde(default, alias = "expectFile")]
    pub expect_file: Option<String>,
    #[serde(default)]
    pub verify: Option<String>,
}

/// 整张图。
///
/// `generation` 不落盘：它只是进程内的过期检测计数器，重启后重新计数。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Graph {
    pub nodes: Vec<Node>,
    /// 每次结构性改动自增，用于识别过期的波次结果。
    #[serde(skip)]
    pub generation: u64,
}

impl Graph {
    pub fn get(&self, id: &str) -> Option<&Node> {
        self.nodes.iter().find(|n| n.id == id)
    }

    fn get_mut(&mut self, id: &str) -> Option<&mut Node> {
        self.nodes.iter_mut().find(|n| n.id == id)
    }

    pub fn is_running(&self) -> bool {
        self.nodes.iter().any(|n| n.status == Status::Running)
    }

    /// 依赖全部 `done` 且自身 `pending` 的节点 id，保持声明顺序。
    pub fn ready(&self) -> Vec<String> {
        self.nodes
            .iter()
            .filter(|node| node.status == Status::Pending)
            .filter(|node| {
                node.deps.iter().all(|dep| {
                    self.get(dep)
                        .map(|d| d.status == Status::Done)
                        .unwrap_or(false)
                })
            })
            .map(|node| node.id.clone())
            .collect()
    }

    /// 用节点规格替换整张图，校验 id 唯一、依赖存在、无环。
    pub fn set(
        &mut self,
        specs: Vec<NodeSpec>,
        default_role: &str,
        defaults: (u64, u64),
    ) -> Result<(), String> {
        if specs.is_empty() {
            return Err("nodes 不能为空".to_string());
        }
        let mut nodes: Vec<Node> = Vec::with_capacity(specs.len());
        let mut seen = std::collections::BTreeSet::new();
        for spec in specs {
            let id = spec.id.trim().to_string();
            if id.is_empty() {
                return Err("节点 id 不能为空".to_string());
            }
            if !seen.insert(id.clone()) {
                return Err(format!("节点 id 重复: {id}"));
            }
            let task = spec.task.trim().to_string();
            if task.is_empty() {
                return Err(format!("节点 `{id}` 的 task 不能为空"));
            }
            let role = spec
                .role
                .as_deref()
                .map(str::trim)
                .filter(|r| !r.is_empty())
                .unwrap_or(default_role)
                .to_string();
            let deps: Vec<String> = spec
                .deps
                .iter()
                .map(|d| d.trim().to_string())
                .filter(|d| !d.is_empty())
                .collect();
            nodes.push(Node {
                id,
                task,
                deps,
                role,
                max_turns: spec.max_turns.unwrap_or(defaults.0).clamp(1, 32),
                timeout_seconds: spec.timeout_seconds.unwrap_or(defaults.1).clamp(10, 1800),
                expect_file: spec
                    .expect_file
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty()),
                verify: spec
                    .verify
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty()),
                status: Status::Pending,
                note: None,
            });
        }
        let graph = Graph {
            nodes,
            generation: self.generation + 1,
        };
        graph.validate_deps()?;
        graph.check_cycle()?;
        *self = graph;
        Ok(())
    }

    fn validate_deps(&self) -> Result<(), String> {
        for node in &self.nodes {
            for dep in &node.deps {
                if self.get(dep).is_none() {
                    return Err(format!("节点 `{}` 依赖不存在的 `{dep}`", node.id));
                }
                if dep == &node.id {
                    return Err(format!("节点 `{}` 不能依赖自己", node.id));
                }
            }
        }
        Ok(())
    }

    /// 三色 DFS 检测环，命中时给出环路径。
    pub fn check_cycle(&self) -> Result<(), String> {
        #[derive(Clone, Copy, PartialEq)]
        enum Mark {
            White,
            Grey,
            Black,
        }
        fn visit(
            graph: &Graph,
            id: &str,
            marks: &mut std::collections::BTreeMap<String, Mark>,
            stack: &mut Vec<String>,
        ) -> Result<(), String> {
            match marks.get(id).copied().unwrap_or(Mark::White) {
                Mark::Black => return Ok(()),
                Mark::Grey => {
                    let mut path = stack.clone();
                    path.push(id.to_string());
                    return Err(format!("依赖图存在环: {}", path.join(" -> ")));
                }
                Mark::White => {}
            }
            marks.insert(id.to_string(), Mark::Grey);
            stack.push(id.to_string());
            if let Some(node) = graph.get(id) {
                for dep in &node.deps {
                    visit(graph, dep, marks, stack)?;
                }
            }
            stack.pop();
            marks.insert(id.to_string(), Mark::Black);
            Ok(())
        }
        let mut marks = std::collections::BTreeMap::new();
        let mut stack = Vec::new();
        for node in &self.nodes {
            visit(self, &node.id, &mut marks, &mut stack)?;
        }
        Ok(())
    }

    /// 标记一个节点开始运行。
    pub fn mark_running(&mut self, id: &str) {
        if let Some(node) = self.get_mut(id) {
            node.status = Status::Running;
            self.generation += 1;
        }
    }

    /// 记录节点结果。
    pub fn mark_done(&mut self, id: &str, summary: String) {
        if let Some(node) = self.get_mut(id) {
            node.status = Status::Done;
            node.note = Some(summary);
            self.generation += 1;
        }
    }

    pub fn mark_failed(&mut self, id: &str, reason: String) {
        if let Some(node) = self.get_mut(id) {
            node.status = Status::Failed;
            node.note = Some(reason);
            self.generation += 1;
        }
    }

    /// 取消后把未开始的节点退回 pending，避免幽灵 running。
    pub fn reset_unstarted(&mut self) {
        let mut changed = false;
        for node in &mut self.nodes {
            if node.status == Status::Running && node.note.is_none() {
                node.status = Status::Pending;
                changed = true;
            }
        }
        if changed {
            self.generation += 1;
        }
    }

    /// 失败节点的下游传递式转 `skipped`。
    ///
    /// 只在真的改了状态时自增 `generation`：调用方靠它判断「是否需要落盘」，
    /// 无条件自增会让纯读路径也触发写盘。
    pub fn propagate_failures(&mut self) {
        let mut total = 0usize;
        loop {
            let mut changed = false;
            let blocked: Vec<String> = self
                .nodes
                .iter()
                .filter(|n| n.status == Status::Pending)
                .filter(|n| {
                    n.deps.iter().any(|dep| {
                        self.get(dep)
                            .map(|d| d.status == Status::Failed || d.status == Status::Skipped)
                            .unwrap_or(false)
                    })
                })
                .map(|n| n.id.clone())
                .collect();
            for id in blocked {
                if let Some(node) = self.get_mut(&id) {
                    node.status = Status::Skipped;
                    node.note = Some("上游节点失败".to_string());
                    changed = true;
                    total += 1;
                }
            }
            if !changed {
                break;
            }
        }
        // 只在真的新增了 skipped 时自增，避免纯读路径触发落盘。
        if total > 0 {
            self.generation += 1;
        }
    }

    /// 是否还有未完成工作；用于「无进展」判定。
    pub fn has_pending(&self) -> bool {
        self.nodes
            .iter()
            .any(|n| n.status == Status::Pending || n.status == Status::Running)
    }

    /// 渲染成给模型看的紧凑表格。
    pub fn render(&self) -> String {
        if self.nodes.is_empty() {
            return "任务图为空。用 agent_graph action=set 建立节点。".to_string();
        }
        let mut out = String::from("| id | role | status | deps |\n|---|---|---|---|\n");
        for node in &self.nodes {
            let deps = if node.deps.is_empty() {
                "-".to_string()
            } else {
                node.deps.join(",")
            };
            out.push_str(&format!(
                "| {} | {} | {} | {} |\n",
                node.id,
                node.role,
                node.status.as_str(),
                deps
            ));
        }
        let ready = self.ready();
        if !ready.is_empty() {
            out.push_str(&format!("\n就绪: {}", ready.join(", ")));
        }
        out
    }

    /// 序列化为 `details` 用的 JSON。
    pub fn to_value(&self) -> Value {
        serde_json::json!({
            "nodes": self.nodes,
            "ready": self.ready(),
            "hasPending": self.has_pending(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(id: &str, deps: &[&str]) -> NodeSpec {
        NodeSpec {
            id: id.into(),
            task: format!("task {id}"),
            deps: deps.iter().map(|d| d.to_string()).collect(),
            role: None,
            max_turns: None,
            timeout_seconds: None,
            expect_file: None,
            verify: None,
        }
    }

    fn graph(specs: Vec<NodeSpec>) -> Graph {
        let mut g = Graph::default();
        g.set(specs, "worker", (8, 300)).unwrap();
        g
    }

    #[test]
    fn ready_only_includes_nodes_whose_deps_are_done() {
        let mut g = graph(vec![spec("a", &[]), spec("b", &["a"])]);
        assert_eq!(g.ready(), vec!["a"]);
        g.mark_done("a", "ok".into());
        assert_eq!(g.ready(), vec!["b"]);
    }

    #[test]
    fn cycles_are_rejected_before_anything_runs() {
        let mut g = Graph::default();
        let err = g
            .set(
                vec![spec("a", &["b"]), spec("b", &["a"])],
                "worker",
                (8, 300),
            )
            .unwrap_err();
        assert!(err.contains("环"), "{err}");
    }

    #[test]
    fn self_dependency_is_rejected() {
        let mut g = Graph::default();
        let err = g
            .set(vec![spec("a", &["a"])], "worker", (8, 300))
            .unwrap_err();
        assert!(err.contains("自己"), "{err}");
    }

    #[test]
    fn unknown_dependency_is_rejected() {
        let mut g = Graph::default();
        let err = g
            .set(vec![spec("a", &["ghost"])], "worker", (8, 300))
            .unwrap_err();
        assert!(err.contains("不存在"), "{err}");
    }

    #[test]
    fn duplicate_and_empty_ids_are_rejected() {
        let mut g = Graph::default();
        assert!(g
            .set(vec![spec("a", &[]), spec("a", &[])], "worker", (8, 300))
            .is_err());
        assert!(g.set(vec![], "worker", (8, 300)).is_err());
    }

    #[test]
    fn failed_node_skips_dependents_transitively() {
        let mut g = graph(vec![spec("a", &[]), spec("b", &["a"]), spec("c", &["b"])]);
        g.mark_failed("a", "boom".into());
        g.propagate_failures();
        assert_eq!(g.get("b").unwrap().status, Status::Skipped);
        assert_eq!(g.get("c").unwrap().status, Status::Skipped);
        assert!(!g.has_pending());
    }

    #[test]
    fn budgets_are_clamped_on_node_creation() {
        let mut g = Graph::default();
        let mut s = spec("a", &[]);
        s.max_turns = Some(999);
        s.timeout_seconds = Some(1);
        g.set(vec![s], "worker", (8, 300)).unwrap();
        let node = g.get("a").unwrap();
        assert_eq!(node.max_turns, 32);
        assert_eq!(node.timeout_seconds, 10);
    }

    #[test]
    fn role_defaults_to_graph_default() {
        let g = graph(vec![spec("a", &[])]);
        assert_eq!(g.get("a").unwrap().role, "worker");
    }

    /// 回归：状态变更必须让 generation 自增。
    ///
    /// `with_graph` 靠 generation 判断是否需要落盘；早先 `mark_done` 等
    /// 不改 generation，导致 dispatch 完成后磁盘仍是 pending，重启后
    /// 已完成的工作全部丢失。
    #[test]
    fn status_changes_bump_generation() {
        let mut graph = Graph::default();
        graph
            .set(
                vec![NodeSpec {
                    id: "a".into(),
                    task: "A".into(),
                    deps: vec![],
                    role: Some("worker".into()),
                    max_turns: None,
                    timeout_seconds: None,
                    expect_file: None,
                    verify: None,
                }],
                "worker",
                (8, 300),
            )
            .expect("建图失败");

        let base = graph.generation;
        graph.mark_running("a");
        assert!(graph.generation > base, "mark_running 应自增");
        let after_running = graph.generation;

        graph.mark_done("a", "完成".into());
        assert!(graph.generation > after_running, "mark_done 应自增");

        let after_done = graph.generation;
        graph.mark_failed("a", "失败".into());
        assert!(graph.generation > after_done, "mark_failed 应自增");
    }

    /// 失败传播只在真的改了状态时自增，纯读不触发落盘。
    #[test]
    fn propagate_failures_bumps_only_when_changed() {
        let mut graph = Graph::default();
        graph
            .set(
                vec![
                    NodeSpec {
                        id: "a".into(),
                        task: "A".into(),
                        deps: vec![],
                        role: Some("worker".into()),
                        max_turns: None,
                        timeout_seconds: None,
                        expect_file: None,
                        verify: None,
                    },
                    NodeSpec {
                        id: "b".into(),
                        task: "B".into(),
                        deps: vec!["a".into()],
                        role: Some("worker".into()),
                        max_turns: None,
                        timeout_seconds: None,
                        expect_file: None,
                        verify: None,
                    },
                ],
                "worker",
                (8, 300),
            )
            .expect("建图失败");

        // 无失败节点：不应自增。
        let base = graph.generation;
        graph.propagate_failures();
        assert_eq!(graph.generation, base, "无变化时不应自增");

        // a 失败 → b 被跳过，应自增。
        graph.mark_failed("a", "失败".into());
        let after_fail = graph.generation;
        graph.propagate_failures();
        assert!(graph.generation > after_fail, "新增 skipped 应自增");
        assert_eq!(graph.get("b").unwrap().status, Status::Skipped);
    }
}
