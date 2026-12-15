//! 基础设施层：无业务依赖的通用能力。
//!
//! 本层只依赖 SDK 与标准库，**不得**引用 `domain`、`runtime`、`tools`、
//! `catalog` 或 `plugin`——否则会形成反向依赖。日志、路径、ABI 与前端面
//! 回落都属于这一层。

pub mod abi;
pub mod diag;
pub mod frontmatter;
pub mod host;
pub mod paths;
pub mod payload;
