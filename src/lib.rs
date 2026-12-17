//! rpi 扩展入口。
//!
//! 提供两层能力：
//!
//! 1. **主 Agent 模式切换**（`/mode` 命令 + `mode_switch` 工具）——改系统
//!    提示词、换工具集、可选换模型，状态存进会话分支。
//! 2. **Sub Agent 派发**（`agent_task` / `agent_graph` / `agent_dispatch` /
//!    `agent_roles`）——起子进程执行，每个子进程带自己的提示词、模型与工具白名单。
//!
//! # 分层
//!
//! 依赖方向自上而下单向，任何一层都不得反向引用上层：
//!
//! ```text
//! plugin   ← ABI 边界与注册装配（本层只转接，不含业务规则）
//!   ↑
//! tools    ← 7 个工具的实现
//!   ↑
//! runtime  ← 句柄、状态机与进度板
//!   ↑
//! catalog  ← 展示面渲染（模式 / 角色清单）
//!   ↑
//! domain   ← 模式、角色、任务图、验收等业务规则
//!   ↑
//! infra    ← 路径、日志、ABI 胶水、宿主通道（零业务依赖）
//! ```
//!
//! 校验方式：`infra` 只允许依赖 SDK 与标准库；`domain` 只允许依赖 `infra`；
//! 依此类推。历史上 `domain::mode::config` 与 `domain::mode::state` 曾互相
//! 引用，根因是共享常量放在了 `state`，现已下沉到 `domain::mode::constants`。

pub mod catalog;
pub mod domain;
pub mod infra;
pub mod plugin;
pub mod runtime;
pub mod tools;

rpi_plugin_sdk::export_plugin!(plugin::register);
