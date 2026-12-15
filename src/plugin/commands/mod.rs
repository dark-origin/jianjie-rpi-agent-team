//! 命令处理：`/mode`、`/agents` 与三个模式工具的业务实现。
//!
//! 命令回调与工具回调共用同一批实现，避免两处逻辑漂移。

use serde_json::Value;

use crate::domain::mode::{config::Loaded, state};
use crate::runtime::Slot;
use crate::tools;

/// `mode_switch`：进入 / 退出 / 列出模式。
pub fn run_mode_switch(params: &Value) -> Result<String, String> {
    let host = super::dispatch::host().ok_or("宿主运行时不可用")?;
    let session = super::dispatch::session_of(params);
    let cwd = tools::cwd_of(params);
    crate::domain::mode::tools::run_switch(params, &host, &session, cwd.as_deref())
}

/// `mode_current`：报告当前模式。
pub fn run_mode_current(params: &Value) -> Result<String, String> {
    let session = super::dispatch::session_of(params);
    let cwd = tools::cwd_of(params);
    crate::domain::mode::tools::run_current(params, &session, cwd.as_deref())
}

/// `mode_submit`：统一退出工具。
pub fn run_mode_submit(params: &Value, _slot: &std::sync::Arc<Slot>) -> Result<String, String> {
    let host = super::dispatch::host().ok_or("宿主运行时不可用")?;
    let session = super::dispatch::session_of(params);
    let cwd = tools::cwd_of(params);
    crate::domain::mode::tools::run_submit(params, &host, &session, cwd.as_deref())
}

/// 截断文本，保留前 `limit` 个字符。
pub fn truncate(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    format!("{}…", text.chars().take(limit).collect::<String>())
}

// `/mode` 命令：`/mode`（列模式）、`/mode <name>`（进入）、`/mode <name> <文本>`
// （进入并自动提交请求）、`/mode exit`。
rpi_plugin_sdk::string_handler! {
fn mode_command(args_json, out, _owner) {
    let envelope: serde_json::Value =
        serde_json::from_str(args_json).unwrap_or(serde_json::Value::Null);
    let args = envelope
        .get("args")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();

    let message = match super::dispatch::host() {
        None => "宿主运行时不可用".to_string(),
        Some(host) => {
            // 与工具侧走同一个归一化函数：`ephemeral` 与缺失值都归为
            // `__default__`，否则命令写入与工具校验会落在不同会话键上。
            let session = crate::runtime::session_key(
                envelope
                    .get("__rpi")
                    .and_then(|c| c.get("sessionId"))
                    .and_then(serde_json::Value::as_str),
            );

            let mut parts = args.splitn(2, char::is_whitespace);
            let first = parts.next().unwrap_or("").to_lowercase();
            let rest = parts.next().unwrap_or("").trim().to_string();

            match first.as_str() {
                "" | "list" | "ls" => {
                    let loaded = Loaded::load(None);
                    let snapshot = state::snapshot(&session);
                    loaded.describe(snapshot.active.as_deref())
                }
                "exit" | "off" | "none" => match state::exit(&host, &session) {
                    Ok(Some(mode)) => format!("已退出模式 `{mode}`，工具集已还原。"),
                    Ok(None) => "当前没有激活的模式。".to_string(),
                    Err(err) => format!("退出失败：{err}"),
                },
                "show" | "current" | "status" => {
                    let loaded = Loaded::load(None);
                    let snapshot = state::snapshot(&session);
                    match snapshot.active.as_deref() {
                        Some(name) => {
                            let label = loaded.modes.get(name).map_or(name, |s| s.label.as_str());
                            format!("当前模式：**{label}**（{name}）")
                        }
                        None => "当前未进入任何模式，使用原生主 Agent。".to_string(),
                    }
                }
                name => {
                    let loaded = Loaded::load(None);
                    match loaded.modes.get(name) {
                        None => {
                            let available: Vec<&str> =
                                loaded.modes.keys().map(String::as_str).collect();
                            if available.is_empty() {
                                "未发现任何模式。请把 `<name>.md` 放进 agent-team/modes/。"
                                    .to_string()
                            } else {
                                format!(
                                    "模式 `{name}` 不存在。可用：{}",
                                    available.join("、")
                                )
                            }
                        }
                        Some(spec) => match state::enter(&host, &session, spec) {
                            Ok(switched) => {
                                let mut text = if switched.changed {
                                    format!("已进入 **{}** 模式。", spec.label)
                                } else {
                                    format!("当前已经是 **{}** 模式。", spec.label)
                                };
                                for warning in &switched.warnings {
                                    text.push_str(&format!("\n注意：{warning}"));
                                }
                                // 带文本时自动提交请求，一步开工。
                                if !rest.is_empty() {
                                    let prompt =
                                        format!("（已进入 {} 模式）\n\n{rest}", spec.label);
                                    match host.send_user_message(&prompt) {
                                        Ok(()) => text.push_str(&format!(
                                            "\n已提交请求：{}",
                                            truncate(&rest, 60)
                                        )),
                                        Err(err) => {
                                            text.push_str(&format!("\n提交请求失败：{err}"))
                                        }
                                    }
                                }
                                text
                            }
                            Err(err) => format!("进入失败：{err}"),
                        },
                    }
                }
            }
        }
    };

    if out.is_available() {
        out.write(
            serde_json::json!({
                "kind": "message",
                "text": message,
                "details": { "kind": "agent-mode" }
            })
            .to_string(),
        );
    }
    0
}
}

// `/agents` 命令：列出模式与角色配置。
//
// TUI 是当前唯一消费面；`catalog::to_table` 与 `catalog::build` 同源。
rpi_plugin_sdk::string_handler! {
fn agents_command(args_json, out, _owner) {
    let envelope: serde_json::Value =
        serde_json::from_str(args_json).unwrap_or(serde_json::Value::Null);
    let args = envelope
        .get("args")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .trim()
        .to_lowercase();

    let session = crate::runtime::session_key(
        envelope
            .get("__rpi")
            .and_then(|c| c.get("sessionId"))
            .and_then(serde_json::Value::as_str),
    );
    // 命令回调没有注入 cwd，用进程当前目录作为项目根。
    let cwd = std::env::current_dir().ok();
    let loaded = Loaded::load(cwd.as_deref());
    let active = state::snapshot(&session).active;

    let message = match args.as_str() {
        "" | "list" | "ls" | "all" => {
            let root = cwd.unwrap_or_else(|| std::path::PathBuf::from("."));
            crate::catalog::to_table(&loaded, &root, active.as_deref())
        }
        "modes" | "mode" => {
            let root = cwd.unwrap_or_else(|| std::path::PathBuf::from("."));
            let full = crate::catalog::to_table(&loaded, &root, active.as_deref());
            // 只保留模式段：从开头到「### 角色」之前。
            match full.find("### 角色") {
                Some(idx) => full[..idx].trim_end().to_string(),
                None => full,
            }
        }
        "roles" | "role" => {
            let root = cwd.unwrap_or_else(|| std::path::PathBuf::from("."));
            let full = crate::catalog::to_table(&loaded, &root, active.as_deref());
            match full.find("### 角色") {
                Some(idx) => full[idx..].trim_end().to_string(),
                None => "未发现角色配置。".to_string(),
            }
        }
        other => format!(
            "未知参数 `{other}`。用法：/agents（全部）、/agents modes（仅模式）、/agents roles（仅角色）"
        ),
    };

    crate::infra::diag::log(
        "command.agents",
        serde_json::json!({
            "session": session,
            "arg": args,
            "modes": loaded.modes.len(),
            "roles": loaded.roles.len(),
            "active": active,
            "bytes": message.len(),
        }),
    );

    if out.is_available() {
        out.write(
            serde_json::json!({
                "kind": "message",
                "text": message,
                "details": { "kind": "agent-team-agents" }
            })
            .to_string(),
        );
    }
    0
}
}

/// 向外暴露 `/mode` 命令回调。
pub fn mode_command_fn() -> rpi_plugin_sdk::CommandHandlerFn {
    mode_command
}

/// 向外暴露 `/agents` 命令回调。
pub fn agents_command_fn() -> rpi_plugin_sdk::CommandHandlerFn {
    agents_command
}
