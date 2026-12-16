//! 插件层：ABI 边界与宿主挂点装配。
//!
//! 本层回答「注册了什么、如何跨 ABI」，不含业务规则。业务实现全部在
//! `domain` 与 `tools` 中，本层只做转接、分发与参数搬运。

pub mod commands;
pub mod dispatch;
pub mod hooks;
pub mod registry;
pub mod shortcut;

pub use registry::register;
