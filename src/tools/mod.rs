//! 工具层：8 个工具的实现与 schema。
//!
//! # 结构
//!
//! 每个工具一个目录，内含 `run.rs`（实现）与 `schema.rs`（参数定义）。
//! 共享代码集中在 [`utils`]。
//!
//! ```text
//! tools/
//! ├── mod.rs          本文件：注册清单 + 分发
//! ├── utils/          共享代码（参数、结果、角色、输出摘要）
//! ├── task/           agent_task
//! ├── graph/          agent_graph（show/set/update/load/clear）
//! ├── dispatch/       agent_dispatch
//! ├── roles/          agent_roles
//! └── session_probe/  agent_session_probe（临时诊断）
//! ```
//!
//! # 为什么 schema 就近
//!
//! 早先所有工具的 schema 集中在 `schema.rs`，改一个工具要同时动两处、且容易
//! 漏掉。现在参数定义与实现同目录，改工具时必然看到 schema。
//!
//! # 工具清单的来源
//!
//! [`crate::plugin::dispatch::TOOL_NAMES`] 是唯一权威清单。本文件按同序提供
//! 每个工具的 `schema()` 与 `run()`，两边顺序必须一致。

pub mod dispatch;
pub mod graph;
pub mod mode_tools;
pub mod roles;
pub mod session_probe;
pub mod task;
pub mod utils;

use std::sync::Arc;

use serde_json::Value;

use crate::runtime::Slot;

/// 任务正文上限（字节）。
pub const MAX_TASK_BYTES: usize = 20_000;

/// 从注入的 `__rpi` 上下文取会话 id（重导出，保持既有调用路径）。
pub use utils::params::{cwd_of, session_of};

/// 某个工具的参数 schema；未知工具返回空对象 schema。
pub fn schema(name: &str) -> Value {
    match name {
        "agent_task" => task::schema::schema(),
        "agent_graph" => graph::schema::schema(),
        "agent_dispatch" => dispatch::schema::schema(),
        "agent_roles" => roles::schema::schema(),
        "agent_session_probe" => session_probe::schema::schema(),
        "mode_switch" => mode_tools::schema::switch_schema(),
        "mode_current" => mode_tools::schema::current_schema(),
        "mode_submit" => mode_tools::schema::submit_schema(),
        _ => serde_json::json!({ "type": "object", "properties": {} }),
    }
}

/// 某个工具的描述；未知工具返回兜底文案。
pub fn description(name: &str) -> &'static str {
    match name {
        "agent_task" => task::schema::DESCRIPTION,
        "agent_graph" => graph::schema::DESCRIPTION,
        "agent_dispatch" => dispatch::schema::DESCRIPTION,
        "agent_roles" => roles::schema::DESCRIPTION,
        "agent_session_probe" => session_probe::schema::DESCRIPTION,
        "mode_switch" => mode_tools::schema::SWITCH_DESCRIPTION,
        "mode_current" => mode_tools::schema::CURRENT_DESCRIPTION,
        "mode_submit" => mode_tools::schema::SUBMIT_DESCRIPTION,
        _ => "rpi agent team tool",
    }
}

/// `agent_task`：按角色跑一次委派。
pub fn run_task(params: &Value, slot: &Arc<Slot>) -> Result<String, String> {
    task::run(params, slot)
}

/// `agent_graph`：查看、建图、改图、加载、清空。
pub fn run_graph(params: &Value) -> Result<String, String> {
    graph::run(params)
}

/// `agent_dispatch`：推进一波。
pub fn run_dispatch(params: &Value, slot: &Arc<Slot>) -> Result<String, String> {
    dispatch::run(params, slot)
}

/// `agent_roles`：列出可用角色。
pub fn run_roles(params: &Value) -> Result<String, String> {
    roles::run(params)
}

/// `agent_session_probe`：对比 sessionId 的两种来源。
pub fn run_session_probe(
    params: &Value,
    host: &crate::infra::host::Host,
) -> Result<String, String> {
    session_probe::run(params, host)
}
