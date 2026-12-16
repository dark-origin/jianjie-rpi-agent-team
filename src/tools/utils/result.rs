//! 工具结果构造。
//!
//! 实现在 [`crate::infra::payload`]，这里只做转发，便于各工具统一引用路径
//! 而不必每次都写完整模块路径。

use serde_json::Value;

/// 构造工具结果 JSON（含 `details.markdown = true`）。
pub(crate) fn result(text: String, details: Value) -> String {
    crate::infra::payload::payload(text, details)
}
