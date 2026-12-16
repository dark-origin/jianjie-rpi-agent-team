//! 工具层：派发面的工具实现与 schema 声明。
//!
//! `agent_task` / `agent_plan` / `agent_dispatch` / `agent_roles` 属于派发面，
//! 模式相关的三个工具由 `plugin::commands` 转接到 `domain::mode::tools`。
//!
//! 与 `rpi-orchestrator` 的差异集中在一点：节点的 `role` 会真正解析成
//! 提示词文件 + 模型 + 工具白名单，而不只是记录。
//!
//! # 子模块
//!
//! | 模块 | 职责 |
//! |---|---|
//! | [`params`] | 参数读取（纯函数，无状态） |
//! | [`planning`] | 角色计划解析、白名单校验、结果构造 |
//! | [`task`] | `agent_task` 实现 |
//! | [`plan`] | `agent_plan` 实现 |
//! | [`dispatch`] | `agent_dispatch` 实现 |
//! | [`roles`] | `agent_roles` 实现 |
//! | [`schema`] | 对宿主声明的 JSON Schema |
//!
//! 本文件只做转发，不放实现——历史上它一度有 775 行、混了六类职责。

pub mod dispatch;
pub mod graph;
pub mod params;
pub mod plan;
pub mod planning;
pub mod roles;
pub mod schema;
pub mod session_probe;
pub mod task;

use std::sync::Arc;

use serde_json::Value;

use crate::runtime::Slot;

/// 任务正文上限（字节）。
pub const MAX_TASK_BYTES: usize = 20_000;

/// 从注入的 `__rpi` 上下文取会话 id（重导出，保持既有调用路径）。
pub use params::{cwd_of, session_of};

/// `agent_task`：按角色跑一次委派。
pub fn run_task(params: &Value, slot: &Arc<Slot>) -> Result<String, String> {
    task::run(params, slot)
}

/// `agent_plan`：建图 / 改图 / 展示。
pub fn run_plan(params: &Value) -> Result<String, String> {
    plan::run(params)
}

/// `agent_dispatch`：推进一波。
pub fn run_dispatch(params: &Value, slot: &Arc<Slot>) -> Result<String, String> {
    dispatch::run(params, slot)
}

/// `agent_roles`：列出可用角色。
pub fn run_roles(params: &Value) -> Result<String, String> {
    roles::run(params)
}

/// `agent_graph_export`：把任务图导出为 mermaid / dot / json。
pub fn run_graph_export(params: &Value) -> Result<String, String> {
    graph::export(params)
}

/// `agent_graph_load`：从文件加载任务图，替换当前图。
pub fn run_graph_load(params: &Value) -> Result<String, String> {
    graph::load(params)
}

/// `agent_graph_clear`：清空当前图与磁盘快照。
pub fn run_graph_clear(params: &Value) -> Result<String, String> {
    graph::clear(params)
}

/// 临时诊断：对比 sessionId 的两种来源。
pub fn run_session_probe(
    params: &Value,
    host: &crate::infra::host::Host,
) -> Result<String, String> {
    session_probe::run(params, host)
}
