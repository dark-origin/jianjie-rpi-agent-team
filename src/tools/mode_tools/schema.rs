//! `mode_switch` / `mode_current` / `mode_submit` 的参数 schema。
//!
//! # 为什么单独放在这里
//!
//! 这三个工具的实现挂在 `plugin::commands`（它们需要宿主通道），但
//! **schema 属于工具层**：宿主靠 schema 把参数约定告诉模型，缺了它模型只能
//! 靠猜。早先 `tools::schema()` 对这三个工具走兜底分支返回空 `properties`，
//! 结果模型不知道 `mode_switch` 有 `action` / `mode` 参数，第一次调用往往
//! 只拿到模式清单而不是进入模式。

use serde_json::{json, Value};

/// `mode_switch` 的参数 schema。
pub fn switch_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "action": {
                "type": "string",
                "enum": ["list", "enter", "exit"],
                "description": "list 列出全部模式（默认）；enter 进入指定模式；exit 退出当前模式并还原工具集。"
            },
            "mode": {
                "type": "string",
                "description": "action=enter 时的模式名，取 modes/ 下某个 .md 的文件名（见 action=list 的输出）。"
            }
        },
        "required": []
    })
}

/// `mode_switch` 的描述。
pub const SWITCH_DESCRIPTION: &str = "List, enter or exit an agent-team mode. `action`: list (default) | enter | exit. `mode` is required when action=enter and must match a mode file name.";

/// `mode_current` 的参数 schema（无参数）。
pub fn current_schema() -> Value {
    json!({
        "type": "object",
        "properties": {},
        "required": []
    })
}

/// `mode_current` 的描述。
pub const CURRENT_DESCRIPTION: &str = "Report the active mode, its tool list and the roles it may dispatch. Use it to confirm state before dispatching.";

/// `mode_submit` 的参数 schema。
///
/// 提交参数名由**当前模式的 frontmatter** 决定（`submit.param`），可能是
/// `plan`、`content`、`summary` 等任意名字，因此这里不能写死字段名。
/// 用 `additionalProperties: true` 放行任意字段，并在描述里说明约定，
/// 让模型知道该去 `mode_current` 的输出里找参数名。
pub fn submit_schema() -> Value {
    json!({
        "type": "object",
        "properties": {},
        "additionalProperties": true,
        "required": []
    })
}

/// `mode_submit` 的描述。
pub const SUBMIT_DESCRIPTION: &str = "Exit the active mode, optionally submitting its required content. The parameter name is defined by the mode's frontmatter `submit.param` (for example `plan`, `summary`, `content`); check `mode_current` output for the exact name. Modes with `submit.required: false` accept an empty call.";

#[cfg(test)]
mod tests {
    use super::*;

    /// 参数缺失是历史缺陷：模型拿不到 `action` / `mode` 就只能猜。
    #[test]
    fn switch_declares_its_parameters() {
        let schema = switch_schema();
        let props = &schema["properties"];
        assert!(props.get("action").is_some(), "缺少 action 参数");
        assert!(props.get("mode").is_some(), "缺少 mode 参数");
        let actions = props["action"]["enum"].as_array().unwrap();
        assert!(actions.iter().any(|a| a == "list"));
        assert!(actions.iter().any(|a| a == "enter"));
        assert!(actions.iter().any(|a| a == "exit"));
    }

    /// `mode_submit` 的参数名随模式变化，schema 必须放行任意字段。
    #[test]
    fn submit_allows_dynamic_parameter_names() {
        let schema = submit_schema();
        assert_eq!(schema["additionalProperties"], json!(true));
        // 不应写死任何一个具体参数名。
        assert!(schema["properties"].as_object().unwrap().is_empty());
    }

    #[test]
    fn current_takes_no_parameters() {
        let schema = current_schema();
        assert!(schema["properties"].as_object().unwrap().is_empty());
    }
}
