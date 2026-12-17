//! `mode_switch` / `mode_current` / `mode_submit` 的 schema。
//!
//! 这三个工具的实现挂在 `plugin::commands`（它们需要宿主通道），但 schema
//! 属于工具层：宿主靠它把参数约定告诉模型，缺了它模型只能靠猜。

pub mod schema;
