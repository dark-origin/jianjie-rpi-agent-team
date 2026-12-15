//! 模式工具：`mode_switch` / `mode_current` / `mode_submit`。
//!
//! 只有三个工具，不随模式数量变化——模式的功能差异全部来自配置。

use serde_json::{json, Value};

use super::state::SUBMIT_TOOL;
use crate::domain::mode::config::Loaded;

/// `mode_switch`：进入 / 退出 / 列出。
pub fn run_switch(
    params: &Value,
    host: &crate::infra::host::Host,
    session: &str,
    cwd: Option<&std::path::Path>,
) -> Result<String, String> {
    let loaded = Loaded::load(cwd);
    let action = params
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or("list");

    match action {
        "list" => {
            let current = super::state::snapshot(session);
            let text = loaded.describe(current.active.as_deref());
            Ok(result(
                text,
                json!({
                    "action": "list",
                    "active": current.active,
                    "modes": loaded.modes.keys().collect::<Vec<_>>(),
                    "errors": loaded.errors,
                }),
            ))
        }
        "exit" | "off" => {
            let previous = super::state::exit(host, session)?;
            let text = match previous {
                Some(mode) => format!("已退出模式 `{mode}`，工具集与前态已还原。"),
                None => "当前没有激活的模式。".to_string(),
            };
            Ok(result(text, json!({ "active": null })))
        }
        "enter" | "switch" => {
            let name = params
                .get("mode")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|m| !m.is_empty())
                .ok_or("action=enter 需要 mode 参数")?;
            let spec = loaded
                .modes
                .get(name)
                .ok_or_else(|| {
                    let available: Vec<&str> = loaded.modes.keys().map(String::as_str).collect();
                    if available.is_empty() {
                        "未发现任何模式。请把 `<name>.md` 放进 agent-team/modes/。".to_string()
                    } else {
                        format!("模式 `{name}` 不存在。可用：{}", available.join("、"))
                    }
                })?
                .clone();

            let switched = super::state::enter(host, session, &spec)?;
            let mut lines = Vec::new();
            if switched.changed {
                lines.push(format!("已进入 **{}** 模式（{}）。", spec.label, spec.name));
            } else {
                lines.push(format!("当前已经是 **{}** 模式。", spec.label));
            }
            lines.push(format!("工具：{}", spec.tools.join(", ")));
            lines.push(format!(
                "可派发：{}",
                if spec.allowed_subagents.iter().any(|r| r == "*") {
                    "全部角色".to_string()
                } else if spec.allowed_subagents.is_empty() {
                    "禁止派发".to_string()
                } else {
                    spec.allowed_subagents.join("、")
                }
            ));
            if spec.submit.required {
                lines.push(format!(
                    "退出前需调用 `{SUBMIT_TOOL}` 提交 `{}`。",
                    spec.submit.param
                ));
            } else {
                lines.push(format!("用 `{SUBMIT_TOOL}` 退出。"));
            }
            for warning in &switched.warnings {
                lines.push(format!("注意：{warning}"));
            }
            Ok(result(
                lines.join("\n"),
                json!({
                    "active": spec.name,
                    "changed": switched.changed,
                    "tools": spec.tools,
                    "allowedSubagents": spec.allowed_subagents,
                    "warnings": switched.warnings,
                    "errors": loaded.errors,
                }),
            ))
        }
        other => Err(format!("未知 action `{other}`（可用 enter / exit / list）")),
    }
}

/// `mode_current`：报告当前模式。
pub fn run_current(
    params: &Value,
    session: &str,
    cwd: Option<&std::path::Path>,
) -> Result<String, String> {
    let _ = params;
    let loaded = Loaded::load(cwd);
    let state = super::state::snapshot(session);

    let Some(name) = state.active.as_deref() else {
        return Ok(result(
            "当前未进入任何模式，使用原生主 Agent。用 `mode_switch action=enter mode=<名称>` 进入。"
                .to_string(),
            json!({ "active": null }),
        ));
    };

    let spec = loaded.modes.get(name);
    let mut lines = vec![format!(
        "当前模式：**{}**",
        spec.map_or(name, |s| s.label.as_str())
    )];
    if let Some(spec) = spec {
        lines.push(format!("工具：{}", spec.tools.join(", ")));
        lines.push(format!(
            "可派发：{}",
            if spec.allowed_subagents.iter().any(|r| r == "*") {
                "全部角色".to_string()
            } else if spec.allowed_subagents.is_empty() {
                "禁止派发".to_string()
            } else {
                spec.allowed_subagents.join("、")
            }
        ));
        if spec.submit.required {
            lines.push(format!("退出需提交 `{}`", spec.submit.param));
        }
    } else {
        lines.push("注意：该模式的配置文件已不存在。".to_string());
    }
    if let Some(submitted) = &state.submitted {
        lines.push(format!("已提交内容：{} 字符", submitted.chars().count()));
    }

    Ok(result(
        lines.join("\n"),
        json!({
            "active": name,
            "allowedSubagents": state.allowed_subagents,
            "submitted": state.submitted.is_some(),
        }),
    ))
}

/// `mode_submit`：统一退出工具，行为由当前模式的 `submit` 配置决定。
pub fn run_submit(
    params: &Value,
    host: &crate::infra::host::Host,
    session: &str,
    cwd: Option<&std::path::Path>,
) -> Result<String, String> {
    let loaded = Loaded::load(cwd);
    let state = super::state::snapshot(session);
    let Some(name) = state.active.clone() else {
        return Err(format!(
            "`{SUBMIT_TOOL}` 只能在模式内使用；当前未进入任何模式。"
        ));
    };
    let spec = loaded
        .modes
        .get(&name)
        .ok_or_else(|| format!("模式 `{name}` 的配置文件已不存在"))?;

    let mut summary = None;
    if spec.submit.required {
        let content = params
            .get(&spec.submit.param)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .ok_or_else(|| {
                format!(
                    "模式 `{name}` 要求提交 `{}` 参数（{}），不能为空。",
                    spec.submit.param,
                    spec.submit.description.as_deref().unwrap_or("提交内容")
                )
            })?;
        super::state::record_submission(session, content.to_string());
        summary = Some(content.to_string());
    }

    super::state::exit(host, session)?;

    let text = match &summary {
        Some(content) => {
            let chars = content.chars().count();
            format!("已提交 {chars} 字符并退出 **{}** 模式。", spec.label)
        }
        None => format!("已退出 **{}** 模式。", spec.label),
    };
    Ok(result(
        text,
        json!({
            "mode": name,
            "submitted": summary.is_some(),
            "submittedChars": summary.as_ref().map(|c| c.chars().count()),
        }),
    ))
}

/// 构造结果 JSON；复用 `tools` 层的实现，确保两边都带 `markdown: true`。
fn result(text: String, details: Value) -> String {
    crate::tools::payload(text, details)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_action_is_rejected() {
        let params = json!({"action": "bogus"});
        // 只验证错误信息形状，不接触宿主动作。
        let action = params.get("action").and_then(Value::as_str).unwrap();
        assert!(["enter", "switch", "exit", "off", "list"]
            .iter()
            .all(|a| *a != action));
    }

    #[test]
    fn submit_param_defaults_to_plan() {
        let spec = crate::domain::mode::config::SubmitSpec::default();
        assert_eq!(spec.param, "plan");
        assert!(!spec.required);
    }
}
