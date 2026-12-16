//! 工具共享代码。
//!
//! 只放**被 2 个以上工具使用**的代码；单工具专用的逻辑留在它自己的模块里。
//!
//! | 模块 | 内容 | 使用方 |
//! |---|---|---|
//! | [`params`] | 参数读取（纯函数） | 全部工具 |
//! | [`result`] | 结果 JSON 构造 | 全部工具 |
//! | [`role`] | 角色解析 + 白名单校验 | task / dispatch / graph |
//! | [`stream`] | 子进程输出摘要 | task / dispatch |
//!
//! `role` 与 `stream` 含业务逻辑而非纯工具函数。之所以仍放在 utils：它们
//! 只服务 tools 层，放进 `domain` 会造成「domain 为 tools 服务」的反向依赖。

pub mod params;
pub mod result;
pub mod role;
pub mod stream;
