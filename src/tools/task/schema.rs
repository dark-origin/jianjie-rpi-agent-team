//! `agent_task` 的参数 schema 与描述。

use serde_json::{json, Value};

/// 参数 schema。
pub fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "task": {
                "type": "string",
                "description": "自包含任务说明：目标、涉及路径、允许修改范围、约束、验收标准与期望输出。子代理看不到本会话上下文。"
            },
            "role": {
                "type": "string",
                "description": "角色名，决定加载哪份提示词、模型与工具白名单（见 agent_roles）。"
            },
            "maxTurns": {
                "type": "integer",
                "minimum": 1,
                "maximum": 32,
                "description": "子进程轮数上限；默认取角色配置。"
            },
            "timeoutSeconds": {
                "type": "integer",
                "minimum": 10,
                "maximum": 1800,
                "description": "子进程墙钟超时（秒）；默认取角色配置。"
            }
        },
        "required": ["task"]
    })
}

/// 工具描述。
pub const DESCRIPTION: &str = "Run one bounded task in a fresh rpi subprocess as a named role. The role's prompt file, model binding and tool allowlist are applied to the child, so each role behaves consistently across calls. Pass a self-contained task; the child cannot see this conversation and cannot delegate further.";
