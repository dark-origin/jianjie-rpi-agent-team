//! `agent_session_probe` 的参数 schema 与描述。

use serde_json::{json, Value};

/// 参数 schema（无参数）。
pub fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {}
    })
}

/// 工具描述。
pub const DESCRIPTION: &str = "Temporary diagnostic: compare the injected __rpi.sessionId with the one returned by GetExecutionContext, to find which source can be trusted for persisting the task graph under a stable id.";
