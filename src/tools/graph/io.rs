//! 图的输入输出：加载（load）、清空（clear）。
//!
//! 与 [`edit`](super::edit) 模块（show/set/update）的分工：本模块处理图的
//! **边界**，即「这张图怎么进来、怎么销毁」。
//!

use std::path::PathBuf;

use serde_json::{json, Value};

use crate::domain::graph_store;
use crate::runtime;

use crate::tools::utils::params::{cwd_of, session_of, str_field};
use crate::tools::utils::result::result;

/// 解析导出目标路径：相对路径按项目根解析，便于把图放进仓库。
fn resolve_path(raw: &str, cwd: Option<&std::path::Path>) -> PathBuf {
    let path = PathBuf::from(raw);
    if path.is_absolute() {
        return path;
    }
    match cwd {
        Some(base) => base.join(path),
        None => path,
    }
}

/// `agent_graph_load`：从文件读取任务图，替换当前图。
///
/// 这是显式覆盖操作：加载后当前图被完全替换。`Running` 节点按恢复语义
/// 退回 `Pending`。
pub fn load(params: &Value) -> Result<String, String> {
    let raw = str_field(params, "path").ok_or("path 不能为空")?;
    let cwd = cwd_of(params);
    let path = resolve_path(raw, cwd.as_deref());

    let graph = graph_store::load_from(&path)?;
    if graph.nodes.is_empty() {
        return Err(format!("`{}` 里没有任何节点", path.display()));
    }

    // 波次运行中替换图会让在跑的节点失去归属，必须先挡住。
    let running = runtime::with_graph(None, |slot| slot.graph.is_running());
    if running {
        return Err("当前有波次在运行，等它结束后再加载新图".to_string());
    }

    let node_count = graph.nodes.len();
    let rendered = graph.render();
    runtime::with_graph(None, |slot| {
        slot.graph = graph;
    });

    Ok(result(
        format!(
            "已从 `{}` 加载 {node_count} 个节点。\n\n{rendered}",
            path.display()
        ),
        json!({ "loaded": true, "path": path.display().to_string(), "nodes": node_count }),
    ))
}

/// `agent_graph_clear`：清空当前图与磁盘快照。
pub fn clear(params: &Value) -> Result<String, String> {
    // session 必须与 set/load 用同一来源，否则删错文件：
    // 早先传 None，删的是 __default__.json，而真实文件是 <sessionId>.json。
    let session = session_of(params);
    let running = runtime::with_graph(session.as_deref(), |slot| slot.graph.is_running());
    if running {
        return Err("当前有波次在运行，等它结束后再清空".to_string());
    }

    let before = runtime::with_graph(session.as_deref(), |slot| {
        let count = slot.graph.nodes.len();
        slot.graph = crate::domain::graph::Graph::default();
        count
    });
    // 内存清空后 generation 归零，with_graph 判定「未改动」不会自动落盘，
    // 因此这里显式删掉磁盘文件。
    if let Ok(cwd) = std::env::current_dir() {
        graph_store::clear(&cwd, session.as_deref());
    }

    Ok(result(
        format!("已清空任务图（原有 {before} 个节点）。"),
        json!({ "cleared": true, "removed": before }),
    ))
}
