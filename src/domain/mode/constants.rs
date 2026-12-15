//! 模式域共享常量。
//!
//! 存在意义是打破 `mode::config` 与 `mode::state` 的循环依赖：校验模式是否
//! 含退出工具需要 [`SUBMIT_TOOL`]，而运行态需要 [`ENTRY`] / [`STATUS_KEY`]。
//! 常量本身不含逻辑，放在独立模块后两个方向都只依赖它。

/// 会话分支里保存模式状态的 customType。
pub const ENTRY: &str = "agent-mode";

/// 状态栏 key。
pub const STATUS_KEY: &str = "agent-team";

/// 统一的退出/提交工具名。
pub const SUBMIT_TOOL: &str = "mode_submit";
