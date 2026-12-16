//! 领域层：模式、角色、任务图与验收等业务规则。
//!
//! 只允许依赖 `infra`，不得引用 `runtime`、`tools`、`catalog` 或 `plugin`。
//! 运行态（句柄、状态板）不属于本层，需要时由调用方以参数传入。

pub mod config;
pub mod graph;
pub mod graph_export;
pub mod graph_store;
pub mod mode;
pub mod proctree;
pub mod roles;
pub mod spawn;
pub mod subagent_prompt;
pub mod verify;
