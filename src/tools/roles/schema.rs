//! `agent_roles` 的参数 schema 与描述。

use serde_json::{json, Value};

/// 参数 schema（无参数）。
pub fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {}
    })
}

/// 工具描述。
pub const DESCRIPTION: &str = "List the roles discoverable on this machine with their description, prompt source, model binding, tool allowlist and budgets. Use it before delegating to confirm which role names exist.";
