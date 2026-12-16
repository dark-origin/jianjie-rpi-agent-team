//! 任务图生命周期工具：导出、加载、清空。
//!
//! 与 `agent_plan` 的分工：
//!
//! - `agent_plan` 编辑**当前**图（set/update/show）
//! - 本模块管理图的**边界**：导出成可视化格式、从文件取回、清空
//!
//! # 为什么导出要单独成套
//!
//! `agent_plan action=show` 输出节点表格，能看清单个节点，但看不出结构——
//! 哪些并行、哪些串行、哪条链最长，要逐行对 `deps` 才能推出来。节点一多
//! 就没法读。导出成 mermaid / dot 后可以直接贴进文档或渲染器。

use std::path::PathBuf;

use serde_json::{json, Value};

use crate::domain::graph_export::{self, Format};
use crate::domain::graph_store;
use crate::runtime;

use super::params::{cwd_of, str_field};
use super::planning::result;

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

/// `agent_graph_export`：把当前任务图导出为 mermaid / dot / json。
///
/// 不传 `path` 时只把内容返回给调用方，不落盘——多数场景是「贴进文档」，
/// 传路径反而多此一举。
pub fn export(params: &Value) -> Result<String, String> {
    let format_name = str_field(params, "format").unwrap_or("mermaid");
    let format = Format::parse(format_name)
        .ok_or_else(|| format!("未知格式 `{format_name}`，可用：{}", Format::names()))?;

    let graph = runtime::with_graph(None, |slot| slot.graph.clone());
    let rendered = graph_export::export(&graph, format);

    // 空图直接返回提示，不落盘——避免产生一个空文件让人误以为导出成功。
    if graph.nodes.is_empty() {
        return Ok(result(
            rendered,
            json!({ "exported": false, "reason": "empty" }),
        ));
    }

    let saved = match str_field(params, "path") {
        Some(raw) => {
            let cwd = cwd_of(params);
            let path = resolve_path(raw, cwd.as_deref());
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|err| format!("创建目录失败（{}）：{err}", parent.display()))?;
            }
            std::fs::write(&path, &rendered)
                .map_err(|err| format!("写入失败（{}）：{err}", path.display()))?;
            Some(path.display().to_string())
        }
        None => None,
    };

    let note = match &saved {
        Some(path) => format!("已导出 {format_name} 到 `{path}`"),
        None => format!("已生成 {format_name}（未指定 path，未落盘）"),
    };
    Ok(result(
        format!("{note}\n\n```{format_name}\n{rendered}```"),
        json!({
            "exported": true,
            "format": format_name,
            "path": saved,
            "nodes": graph.nodes.len(),
        }),
    ))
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
pub fn clear(_params: &Value) -> Result<String, String> {
    let running = runtime::with_graph(None, |slot| slot.graph.is_running());
    if running {
        return Err("当前有波次在运行，等它结束后再清空".to_string());
    }

    let before = runtime::with_graph(None, |slot| {
        let count = slot.graph.nodes.len();
        slot.graph = crate::domain::graph::Graph::default();
        count
    });
    // 内存清空后 generation 归零，with_graph 判定「未改动」不会自动落盘，
    // 因此这里显式删掉磁盘文件。
    graph_store::clear();

    Ok(result(
        format!("已清空任务图（原有 {before} 个节点）。"),
        json!({ "cleared": true, "removed": before }),
    ))
}
