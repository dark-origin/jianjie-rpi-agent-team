//! 任务图导出：把 DAG 渲染成可视化格式。
//!
//! # 为什么需要
//!
//! `agent_plan action=show` 输出的是节点表格，能看清单个节点，但看不出
//! **结构**——哪些节点并行、哪些串行、哪条链最长，表格要一行行对 `deps`
//! 才能推出来。节点一多就无法阅读。
//!
//! 导出成 mermaid / dot 后，直接把文本贴进 Markdown 文档或渲染器就能看到
//! 有向图。
//!
//! # 三种格式
//!
//! | 格式 | 用途 |
//! |---|---|
//! | `mermaid` | 贴进 Markdown（GitHub/GitLab/多数编辑器原生支持） |
//! | `dot` | Graphviz 渲染成 PNG/SVG，适合复杂图 |
//! | `json` | 给外部工具消费，结构与 `graph.json` 一致 |
//!
//! # 节点视觉编码
//!
//! 状态用不同的节点形状与样式区分，不依赖颜色（纯文本渲染器可能不支持）：
//!
//! ```text
//! pending  [label]        矩形
//! running  (label)        圆角
//! done     [[label]]      双边框
//! failed   {{label}}      六边形
//! skipped  >label]        旗帜形
//! ```

use crate::domain::graph::{Graph, Status};

/// 导出格式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Mermaid,
    Dot,
    Json,
}

impl Format {
    /// 解析格式名，大小写不敏感。未知格式返回 `None`。
    pub fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "mermaid" | "mmd" => Some(Self::Mermaid),
            "dot" | "graphviz" => Some(Self::Dot),
            "json" => Some(Self::Json),
            _ => None,
        }
    }

    /// 全部可用格式名，供错误信息列出。
    pub fn names() -> &'static str {
        "mermaid、dot、json"
    }
}

/// 把图渲染成指定格式；图为空时返回一句提示而非空串，避免导出空文件。
pub fn export(graph: &Graph, format: Format) -> String {
    if graph.nodes.is_empty() {
        return "任务图为空，没有可导出的内容。".to_string();
    }
    match format {
        Format::Mermaid => mermaid(graph),
        Format::Dot => dot(graph),
        Format::Json => {
            serde_json::to_string_pretty(graph).unwrap_or_else(|err| format!("序列化失败：{err}"))
        }
    }
}

/// 节点标签：`id\nrole · status`，状态便于一眼分辨进度。
fn label(graph: &Graph, id: &str) -> String {
    match graph.get(id) {
        Some(node) => format!("{}\\n{} · {}", node.id, node.role, node.status.as_str()),
        None => id.to_string(),
    }
}

/// mermaid 的节点包裹符：按状态选形状。
fn mermaid_wrapper(status: Status) -> (&'static str, &'static str) {
    match status {
        Status::Pending => ("[", "]"),
        Status::Running => ("(", ")"),
        Status::Done => ("[[", "]]"),
        Status::Failed => ("{{", "}}"),
        Status::Skipped => (">", "]"),
    }
}

fn mermaid(graph: &Graph) -> String {
    let mut out = String::from("graph TD\n");
    for node in &graph.nodes {
        let (open, close) = mermaid_wrapper(node.status);
        // 标签里的双引号会提前结束 mermaid 字符串，改用单引号。
        let text = label(graph, &node.id).replace('"', "'");
        out.push_str(&format!("    {}{open}\"{text}\"{close}\n", node.id));
    }
    // 边：dep → node，表示「node 依赖 dep」。
    for node in &graph.nodes {
        for dep in &node.deps {
            if graph.get(dep).is_some() {
                out.push_str(&format!("    {dep} --> {}\n", node.id));
            }
        }
    }
    out
}

fn dot(graph: &Graph) -> String {
    let mut out = String::from("digraph tasks {\n    rankdir=TB;\n");
    out.push_str("    node [shape=box, style=rounded];\n");
    for node in &graph.nodes {
        let shape = match node.status {
            Status::Pending => "box",
            Status::Running => "box, style=rounded",
            Status::Done => "box, style=\"rounded,filled\", fillcolor=lightgrey",
            Status::Failed => "box, style=\"rounded,dashed\", color=red",
            Status::Skipped => "box, style=dotted",
        };
        out.push_str(&format!(
            "    \"{}\" [label=\"{}\\n{} · {}\", {}];\n",
            node.id,
            node.id,
            node.role,
            node.status.as_str(),
            shape
        ));
    }
    for node in &graph.nodes {
        for dep in &node.deps {
            if graph.get(dep).is_some() {
                out.push_str(&format!("    \"{dep}\" -> \"{}\";\n", node.id));
            }
        }
    }
    out.push_str("}\n");
    out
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
                        role: Some("reviewer".into()),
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
        graph
    }

    /// 格式名大小写与别名都要能识别。
    #[test]
    fn format_parsing_accepts_aliases() {
        assert_eq!(Format::parse("mermaid"), Some(Format::Mermaid));
        assert_eq!(Format::parse("MMD"), Some(Format::Mermaid));
        assert_eq!(Format::parse(" dot "), Some(Format::Dot));
        assert_eq!(Format::parse("graphviz"), Some(Format::Dot));
        assert_eq!(Format::parse("JSON"), Some(Format::Json));
        assert_eq!(Format::parse("png"), None);
    }

    /// 空图导出必须给出提示，不能产出空串。
    #[test]
    fn empty_graph_is_reported() {
        let graph = Graph::default();
        for f in [Format::Mermaid, Format::Dot, Format::Json] {
            let out = export(&graph, f);
            assert!(out.contains("任务图为空"), "格式 {f:?} 未提示：{out}");
        }
    }

    /// mermaid 必须含声明头、全部节点、全部依赖边。
    #[test]
    fn mermaid_contains_nodes_and_edges() {
        let out = export(&sample(), Format::Mermaid);
        assert!(out.starts_with("graph TD"));
        assert!(out.contains("a["), "缺少节点 a：{out}");
        assert!(out.contains("a --> b"), "缺少边 a→b：{out}");
    }

    /// 不同状态用不同形状，纯文本渲染器也能区分。
    #[test]
    fn mermaid_shapes_differ_by_status() {
        let mut graph = sample();
        graph.mark_done("a", "完成".into());
        graph.mark_failed("b", "失败".into());
        let out = export(&graph, Format::Mermaid);
        assert!(out.contains("[[\"a"), "done 应为双边框：{out}");
        assert!(out.contains("{{\"b"), "failed 应为六边形：{out}");
    }

    /// dot 必须有声明头、节点定义与边。
    #[test]
    fn dot_contains_nodes_and_edges() {
        let out = export(&sample(), Format::Dot);
        assert!(out.starts_with("digraph tasks"));
        assert!(out.contains("\"a\" ["));
        assert!(out.contains("\"a\" -> \"b\""));
        assert!(out.trim_end().ends_with('}'));
    }

    /// json 导出必须可被重新解析，且节点数一致。
    #[test]
    fn json_roundtrips() {
        let out = export(&sample(), Format::Json);
        let parsed: Graph = serde_json::from_str(&out).expect("导出的 JSON 应可解析");
        assert_eq!(parsed.nodes.len(), 2);
    }

    /// 依赖指向不存在的节点时，跳过该边而不是产出一条悬空边。
    #[test]
    fn missing_dep_edge_is_skipped() {
        let mut graph = sample();
        graph.nodes[1].deps = vec!["ghost".into()];
        let out = export(&graph, Format::Mermaid);
        assert!(!out.contains("ghost -->"), "不应出现悬空边：{out}");
    }
}
