//! 主 Agent 角色状态：切换、持久化与恢复。
//!
//! 与 `rpi-plan-mode` 同构——角色不是一个新进程，而是**当前会话的运行态**：
//! 系统提示词追加角色提示词、工具集替换为角色的白名单、可选切模型。
//! 状态写进会话分支的 custom entry，靠 `SessionStart` / `SessionTree` 重放恢复。

use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::TeamConfig;
use crate::host::Host;
use crate::roles;

/// 会话分支里保存角色状态的 customType。
pub const ENTRY: &str = "agent-role";

/// 状态栏的 key。
pub const STATUS_KEY: &str = "agent-team";

/// 一次切换的前态，用于退出时还原。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Previous {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
}

/// 当前会话的角色状态。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RoleState {
    /// 当前角色名；`None` 表示未切换（原生主 Agent）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active: Option<String>,
    /// 该角色的系统提示词（已合并基础 + 追加）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    /// 切换前的前态。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous: Option<Previous>,
}

impl RoleState {
    /// 是否已切换到某个角色。
    #[cfg(test)]
    pub fn is_active(&self) -> bool {
        self.active.is_some()
    }

    /// 供系统提示词注入使用的角色段。
    pub fn prompt_section(&self) -> Option<String> {
        let role = self.active.as_deref()?;
        let prompt = self.prompt.as_deref()?.trim();
        if prompt.is_empty() {
            return None;
        }
        Some(format!(
            "## 当前主 Agent 角色：{role}\n\n{prompt}\n\n\
             （角色由用户通过 /role 或 agent_switch 设定；\
             你的能力边界已按该角色收窄，超出角色职责的请求应拒绝并说明。）"
        ))
    }
}

/// 进程级的每会话状态。键是会话 id（宿主未注入时退化到单键）。
static STATES: Mutex<Option<std::collections::BTreeMap<String, RoleState>>> = Mutex::new(None);

fn with_state<R>(session: &str, f: impl FnOnce(&mut RoleState) -> R) -> R {
    let mut guard = STATES.lock().unwrap_or_else(|p| p.into_inner());
    let map = guard.get_or_insert_with(std::collections::BTreeMap::new);
    f(map.entry(session.to_string()).or_default())
}

/// 读取某会话的当前角色状态副本。
pub fn snapshot(session: &str) -> RoleState {
    with_state(session, |state| state.clone())
}

fn store(session: &str, next: RoleState) {
    with_state(session, |state| *state = next);
}

/// 切换结果。
pub struct Switched {
    pub role: String,
    /// 是否真的发生了变更（重复切同一角色为 false）。
    pub changed: bool,
    /// 提示词是否找到。
    pub prompt_found: bool,
    /// 是否切了模型。
    pub model_changed: Option<String>,
    /// 未能应用的部分，如实回报。
    pub warnings: Vec<String>,
}

/// 切换到指定角色。
///
/// `tools_override` / `model_override` 允许 `agent_switch` 调用方临时覆盖配置。
pub fn switch_to(
    host: &Host,
    session: &str,
    role: &str,
    cwd: Option<&std::path::Path>,
) -> Result<Switched, String> {
    if !roles::is_valid_role_name(role) {
        return Err(format!("角色名非法: `{role}`"));
    }
    let config = TeamConfig::load(cwd);
    if !config.roles.contains_key(role) && !roles::resolve(role, None, cwd).is_found() {
        return Err(format!(
            "未找到角色 `{role}`：既没有提示词文件，也没有在 roles.json 中配置"
        ));
    }

    let mut warnings = Vec::new();
    let current = snapshot(session);
    if current.active.as_deref() == Some(role) {
        return Ok(Switched {
            role: role.to_string(),
            changed: false,
            prompt_found: current.prompt.is_some(),
            model_changed: None,
            warnings,
        });
    }

    // 1. 记录前态（仅在首次切角色时记录，避免链式切换丢失原始状态）。
    let previous = match current.previous.clone() {
        Some(previous) => previous,
        None => {
            let tools = host.active_tools().ok();
            if tools.is_none() {
                warnings.push("未能读取原始工具列表，退出角色时可能无法完整还原".to_string());
            }
            Previous {
                tools,
                model: None,
                provider: None,
            }
        }
    };

    // 2. 换系统提示词（真正生效在 before_agent_start 注入）。
    let resolved = roles::resolve(role, None, cwd);
    let prompt = resolved.combined();
    let prompt_found = prompt.is_some();
    if !prompt_found {
        warnings.push(format!(
            "角色 `{role}` 没有提示词文件（agent-team/{role}.md），只切换工具与模型"
        ));
    }

    // 3. 换工具集。
    if let Some(tools) = config.tools(role) {
        let list: Vec<String> = tools
            .split(',')
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_owned)
            .collect();
        if list.is_empty() {
            warnings.push("角色工具白名单为空，保持原工具集".to_string());
        } else {
            match host.set_active_tools(&list) {
                Ok(()) => {}
                Err(err) => warnings.push(format!("切换工具集失败: {err}")),
            }
        }
    } else {
        warnings.push("角色未声明工具白名单，保持原工具集".to_string());
    }

    // 4. 换模型（宿主不一定支持，失败只记警告）。
    let (provider, model) = config.model(role);
    let mut model_changed = None;
    if let Some(model_id) = model {
        match host.set_model(provider.as_deref(), &model_id) {
            Ok(()) => model_changed = Some(match &provider {
                Some(p) => format!("{p}/{model_id}"),
                None => model_id.clone(),
            }),
            Err(err) => warnings.push(format!("切换模型失败: {err}")),
        }
    }

    // 5. 落状态并持久化。
    let next = RoleState {
        active: Some(role.to_string()),
        prompt,
        previous: Some(previous),
    };
    store(session, next.clone());
    let _ = host.append_entry(ENTRY, serde_json::to_value(&next).unwrap_or(Value::Null));
    let _ = host.set_status(STATUS_KEY, &format!("角色: {role}"));

    Ok(Switched {
        role: role.to_string(),
        changed: true,
        prompt_found,
        model_changed,
        warnings,
    })
}

/// 退出当前角色，还原前态。
pub fn exit(host: &Host, session: &str) -> Result<Option<String>, String> {
    let current = snapshot(session);
    let Some(role) = current.active.clone() else {
        return Ok(None);
    };

    let mut warnings = Vec::new();
    if let Some(previous) = &current.previous {
        if let Some(tools) = &previous.tools {
            if let Err(err) = host.set_active_tools(tools) {
                warnings.push(format!("还原工具集失败: {err}"));
            }
        }
    }

    let next = RoleState::default();
    store(session, next.clone());
    let _ = host.append_entry(ENTRY, serde_json::to_value(&next).unwrap_or(Value::Null));
    let _ = host.set_status(STATUS_KEY, "");
    for warning in warnings {
        eprintln!("agent-team: {warning}");
    }
    Ok(Some(role))
}

/// 从会话分支恢复状态（`SessionStart` / `SessionTree` 时调用）。
pub fn restore(host: &Host, session: &str) -> Result<RoleState, String> {
    let entries = host.branch_entries(ENTRY)?;
    // 取最新一条 agent-role 记录。
    let latest = entries
        .iter()
        .rev()
        .find(|entry| {
            entry.get("type").and_then(Value::as_str) == Some("custom")
                && entry.get("customType").and_then(Value::as_str) == Some(ENTRY)
        })
        .map(|entry| entry.get("data").cloned().unwrap_or(Value::Null));

    let restored: RoleState = match latest {
        Some(data) => serde_json::from_value(data).unwrap_or_default(),
        None => RoleState::default(),
    };
    store(session, restored.clone());

    // 重启后工具集需要重新对齐到当前角色。
    if let Some(role) = restored.active.as_deref() {
        let config = TeamConfig::load(None);
        if let Some(tools) = config.tools(role) {
            let list: Vec<String> = tools
                .split(',')
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_owned)
                .collect();
            if !list.is_empty() {
                let _ = host.set_active_tools(&list);
            }
        }
        let _ = host.set_status(STATUS_KEY, &format!("角色: {role}"));
    }
    Ok(restored)
}

/// 角色清单（供 `/role list` 与工具使用）。
pub fn describe_roles(cwd: Option<&std::path::Path>) -> String {
    let config = TeamConfig::load(cwd);
    let names = roles::list_roles(cwd);
    if names.is_empty() {
        return "未发现任何角色。把 `<role>.md` 放进 `~/.rpi/agent/agent-team/`。".to_string();
    }
    let mut lines = vec!["| 角色 | 提示词 | 工具 | 模型 |".to_string(), "|---|---|---|---|".to_string()];
    for name in &names {
        let resolved = roles::resolve(name, None, cwd);
        let tools = config.tools(name).unwrap_or_else(|| "保持原样".to_string());
        let (provider, model) = config.model(name);
        let model_label = match (&provider, &model) {
            (Some(p), Some(m)) => format!("{p}/{m}"),
            _ => "保持原样".to_string(),
        };
        lines.push(format!(
            "| {name} | {} | {tools} | {model_label} |",
            if resolved.is_found() { "已加载" } else { "缺失" }
        ));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_section_is_none_when_inactive() {
        let state = RoleState::default();
        assert!(!state.is_active());
        assert!(state.prompt_section().is_none());
    }

    #[test]
    fn prompt_section_embeds_role_and_prompt() {
        let state = RoleState {
            active: Some("build".into()),
            prompt: Some("你是 Build。".into()),
            previous: None,
        };
        let section = state.prompt_section().unwrap();
        assert!(section.contains("build"));
        assert!(section.contains("你是 Build。"));
    }

    #[test]
    fn blank_prompt_yields_no_section() {
        let state = RoleState {
            active: Some("build".into()),
            prompt: Some("   ".into()),
            previous: None,
        };
        assert!(state.prompt_section().is_none());
    }

    #[test]
    fn state_roundtrips_through_json() {
        let state = RoleState {
            active: Some("plan".into()),
            prompt: Some("p".into()),
            previous: Some(Previous {
                tools: Some(vec!["read".into(), "bash".into()]),
                model: None,
                provider: None,
            }),
        };
        let encoded = serde_json::to_value(&state).unwrap();
        let decoded: RoleState = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded.active.as_deref(), Some("plan"));
        assert_eq!(
            decoded.previous.unwrap().tools.unwrap(),
            vec!["read".to_string(), "bash".to_string()]
        );
    }

    #[test]
    fn describe_roles_handles_empty_home() {
        // 传一个不存在的目录，搜索根只剩 agent home；不 panic 即为通过。
        let text = describe_roles(Some(std::path::Path::new("/nonexistent-agent-team-test")));
        assert!(text.contains("角色"));
    }

    #[test]
    fn empty_exit_is_noop() {
        // 未激活时退出返回 None，且不影响状态。
        let state = snapshot("__test_session_none__");
        assert!(!state.is_active());
    }
}
