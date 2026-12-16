//! 角色解析与派发白名单校验。
//!
//! 被 `agent_task`、`agent_dispatch` 与 `agent_graph` 的白名单检查共用，
//! 因此从工具实现里抽出来。

use std::path::Path;

use crate::domain::mode::config::Loaded;
use crate::domain::roles;

/// 角色解析后的执行计划。
pub(crate) struct Plan {
    pub prompt: Option<String>,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub tools: Option<String>,
    pub max_turns: u64,
    pub timeout_seconds: u64,
}

/// 把角色配置解析成可直接启动子进程的计划。
///
/// 提示词分两段：角色正文 + 统一追加层（子 Agent 身份、不可交互等）。
/// 追加层由 [`crate::domain::subagent_prompt`] 负责，所有角色一致。
pub(crate) fn plan_for(role: &str, loaded: &Loaded, cwd: Option<&Path>) -> Plan {
    let spec = loaded.roles.get(role);
    let tools = spec
        .and_then(|s| s.tools.clone())
        .map(|list| list.join(","));
    let provider = spec.and_then(|s| s.provider.clone());
    let model = spec.and_then(|s| s.model.clone());
    let max_turns = spec.map_or(loaded.config.defaults.max_turns, |s| s.max_turns);
    let timeout_seconds = spec.map_or(loaded.config.defaults.timeout_seconds, |s| {
        s.timeout_seconds
    });

    let body = match spec {
        Some(role_spec) if !role_spec.body.trim().is_empty() => role_spec.body.clone(),
        _ => roles::resolve(role, None, cwd)
            .combined()
            .unwrap_or_default(),
    };
    let tags: &[String] = spec.map(|s| s.tags.as_slice()).unwrap_or(&[]);
    let prompt = crate::domain::subagent_prompt::append_to(&body, tags);

    Plan {
        prompt,
        provider,
        model,
        tools,
        max_turns,
        timeout_seconds,
    }
}

/// 校验当前模式是否允许派发该角色。
///
/// 模式状态是进程级的，因此这里不接受 sessionId。
pub(crate) fn check_subagent_allowed(role: &str, loaded: &Loaded) -> Result<(), String> {
    let state = crate::domain::mode::state::snapshot();
    if state.allows_subagent(role, loaded.config.modes.allow_unknown_subagents) {
        return Ok(());
    }
    let active = state.active.as_deref().unwrap_or("未进入模式");
    let allowed = if state.allowed_subagents.is_empty() {
        "（禁止派发子 Agent）".to_string()
    } else {
        state.allowed_subagents.join("、")
    };
    Err(format!(
        "当前「{active}」只允许派发给：{allowed}。`{role}` 不在白名单内。\n\
         用 `mode_switch action=exit` 退出模式，或改派白名单内的角色。"
    ))
}
