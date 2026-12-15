//! 模式域：定义加载、运行态与工具实现。
//!
//! `config` 与 `state` 之间曾存在循环引用，根因是双方共用的常量被放进了
//! `state`。现在常量下沉到 [`constants`]，`config` 只依赖它，`state` 依赖
//! `config`，方向单一。

pub mod config;
pub mod constants;
pub mod state;
pub mod tools;
