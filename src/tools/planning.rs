//! 派发前的准备工作：解析角色执行计划、校验模式白名单、构造结果 JSON。
//!
//! 这三个能力被 `agent_task` 与 `agent_dispatch` 共用，抽出来避免两处
//! 各写一份导致口径漂移。

use std::path::Path;

use serde_json::Value;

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
/// 提示词优先取 `roles/<name>.md` 正文；没有则回退到旧的 `agent-team/<name>.md`。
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

    // 提示词分两段拼：角色正文 + 统一追加层。
    //
    // 追加层（子 Agent 身份、不可交互、信息不足先自查）对所有角色一致，
    // 因此不放在角色文件里手写——8 个文件各写一遍必然措辞漂移。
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

/// 构造工具结果；实现在 [`crate::infra::payload`]，两层共用同一份。
pub(crate) fn result(text: String, details: Value) -> String {
    crate::infra::payload::payload(text, details)
}

/// 从子进程输出增量里提取「最后一行有效内容」，用于状态板实时摘要。
///
/// 回调收到的是原始字节块，可能只有半行、也可能整块是空白。这里只取最后
/// 一个非空行并截断长度——状态板一行放不下完整输出，也没必要放。
pub(crate) fn last_meaningful_line(chunk: &str) -> Option<String> {
    chunk
        .lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty())
        .map(|line| {
            let cleaned = line.trim_start_matches(|c: char| {
                c.is_whitespace() || c == '>' || c == '-' || c == '*'
            });
            let text = if cleaned.is_empty() { line } else { cleaned };
            if text.chars().count() > 80 {
                format!("{}…", text.chars().take(80).collect::<String>())
            } else {
                text.to_string()
            }
        })
}

/// 取首行作为摘要，超长截断。
pub(crate) fn summarize(text: &str) -> String {
    let first = text.lines().next().unwrap_or("").trim();
    if first.is_empty() {
        "完成（无文本）".to_string()
    } else if first.chars().count() > 120 {
        format!("{}…", first.chars().take(120).collect::<String>())
    } else {
        first.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 状态板摘要取最后一行有效内容，忽略空白与纯符号行。
    #[test]
    fn last_line_picks_trailing_content() {
        assert_eq!(
            last_meaningful_line("第一行\n第二行\n").as_deref(),
            Some("第二行")
        );
        assert_eq!(last_meaningful_line("   \n\n  \n"), None);
        assert_eq!(last_meaningful_line(""), None);
    }

    /// 超长行必须截断，否则状态板一行放不下。
    #[test]
    fn last_line_truncates_long_content() {
        let long = "x".repeat(200);
        let got = last_meaningful_line(&long).expect("应有内容");
        assert!(got.chars().count() <= 81, "未截断：{}", got.chars().count());
        assert!(got.ends_with('…'));
    }

    /// 常见的前缀符号（列表、引用）应被剥掉，只留正文。
    #[test]
    fn last_line_strips_list_markers() {
        assert_eq!(last_meaningful_line("- 列表项").as_deref(), Some("列表项"));
        assert_eq!(last_meaningful_line("> 引用").as_deref(), Some("引用"));
    }
}
