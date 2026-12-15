//! 宿主事件钩子：提示词注入与会话状态恢复。

use crate::domain::mode::{config::Loaded, state};
use crate::plugin::dispatch::host;

// `before_agent_start`：把当前模式提示词并入系统提示词。
//
// 契约是「替换」：读 `event.systemPrompt`，返回拼接后的完整提示词；不改则返回 `{}`。
rpi_plugin_sdk::string_handler! {
fn on_before_agent_start(event_json, out, _owner) {
    // 子进程里不注入：子代理有自己的角色提示词，再注入主模式会串味。
    if std::env::var(crate::domain::spawn::SUBAGENT_ENV).is_ok() {
        if out.is_available() {
            out.write("{}".to_string());
        }
        return 0;
    }

    let Ok(parsed) = serde_json::from_str::<serde_json::Value>(event_json) else {
        if out.is_available() {
            out.write("{}".to_string());
        }
        return 0;
    };
    let session = crate::runtime::session_key(
        parsed
            .get("__rpi")
            .and_then(|c| c.get("sessionId"))
            .and_then(serde_json::Value::as_str),
    );
    let snapshot = state::snapshot(&session);
    let Some(section) = snapshot.prompt_section() else {
        if out.is_available() {
            out.write("{}".to_string());
        }
        return 0;
    };

    let base = parsed
        .get("systemPrompt")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    // 已经注入过就不重复叠加。
    if base.contains("## 当前模式：") {
        if out.is_available() {
            out.write("{}".to_string());
        }
        return 0;
    }

    let inject_as = snapshot.inject_as.unwrap_or_default();
    let next = state::merge_prompt(base, section, inject_as);
    if out.is_available() {
        out.write(serde_json::json!({ "systemPrompt": next }).to_string());
    }
    0
}
}

// 会话开始/树切换时从分支恢复模式状态。
//
// `event_handler!` 生成的 trampoline 没有可见性修饰（宏不接 `pub`），
// 因此在同模块内用公开包装函数向外暴露，供注册层取函数指针。
rpi_plugin_sdk::event_handler! {
fn on_session_event(_event, _owner) {
    crate::infra::diag::log("session.event", serde_json::json!({}));
    if let Some(host) = host() {
        // 事件不携带会话 id 时用单键，与工具侧保持一致。
        let loaded = Loaded::load(None);
        match state::restore(&host, "__default__", &loaded) {
            Ok(restored) => crate::infra::diag::log(
                "session.restore",
                serde_json::json!({ "outcome": "ok", "active": restored.active }),
            ),
            Err(err) => crate::infra::diag::log_error("session.restore", &err),
        }
    } else {
        crate::infra::diag::log_error("session.event", "宿主运行时不可用，跳过模式恢复");
    }
    0
}
}

/// 向外暴露会话事件回调的函数指针。
///
/// `event_handler!` 生成的 trampoline 是私有的（宏不接受 `pub`），注册层
/// 只能在模块内取得它，因此这里提供一个具名访问器。
pub fn session_event_fn() -> rpi_plugin_sdk::EventHandlerFn {
    on_session_event as rpi_plugin_sdk::EventHandlerFn
}

/// 向外暴露提示词注入回调。
pub fn before_agent_start_fn() -> rpi_plugin_sdk::BeforeAgentStartFn {
    on_before_agent_start
}
