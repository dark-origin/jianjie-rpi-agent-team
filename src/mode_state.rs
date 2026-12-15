//! 主 Agent 模式状态：进入、退出、持久化与恢复。
//!
//! 与 `rpi-plan-mode` 同构——模式不是新进程，而是**当前会话的运行态**：
//! 系统提示词追加模式提示词、工具集替换为模式白名单、可选切模型。
//! 状态写进会话分支的 custom entry，靠 `SessionStart` / `SessionTree` 重放恢复。

use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::InjectAs;
use crate::host::Host;
use crate::mode_config::{Loaded, ModeSpec};

/// 会话分支里保存模式状态的 customType。
pub const ENTRY: &str = "agent-mode";

/// 状态栏 key。
pub const STATUS_KEY: &str = "agent-team";

/// 统一的退出/提交工具名。
pub const SUBMIT_TOOL: &str = "mode_submit";

/// 进入模式前的运行态，用于退出时还原。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Previous {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
}

/// 当前会话的模式状态。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModeState {
    /// 当前模式名；`None` 表示未切换（原生主 Agent）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active: Option<String>,
    /// 注入用的提示词段。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt_section: Option<String>,
    /// 注入方式。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inject_as: Option<InjectAs>,
    /// 可派发的角色白名单。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_subagents: Vec<String>,
    /// 前态。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous: Option<Previous>,
    /// 已提交的内容（若该模式要求提交）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub submitted: Option<String>,
}

impl ModeState {
    pub fn is_active(&self) -> bool {
        self.active.is_some()
    }

    /// 该模式是否允许派发给 `role`。
    ///
    /// 未进入模式时按 `config.modes.allowUnknownSubagents` 决定。
    pub fn allows_subagent(&self, role: &str, allow_by_default: bool) -> bool {
        if !self.is_active() {
            return allow_by_default;
        }
        self.allowed_subagents
            .iter()
            .any(|r| r == "*" || r == role)
    }

    /// 供系统提示词注入使用的段落。
    pub fn prompt_section(&self) -> Option<&str> {
        let section = self.prompt_section.as_deref()?;
        if section.trim().is_empty() {
            None
        } else {
            Some(section)
        }
    }
}

/// 进程级的每会话状态。
static STATES: Mutex<Option<std::collections::BTreeMap<String, ModeState>>> = Mutex::new(None);

fn with_state<R>(session: &str, f: impl FnOnce(&mut ModeState) -> R) -> R {
    let mut guard = STATES.lock().unwrap_or_else(|p| p.into_inner());
    let map = guard.get_or_insert_with(std::collections::BTreeMap::new);
    f(map.entry(session.to_string()).or_default())
}

/// 读取某会话的模式状态副本。
pub fn snapshot(session: &str) -> ModeState {
    with_state(session, |state| state.clone())
}

fn store(session: &str, next: ModeState) {
    with_state(session, |state| *state = next);
}

/// 切换结果。
pub struct Switched {
    #[allow(dead_code)]
    pub mode: String,
    pub changed: bool,
    pub warnings: Vec<String>,
}

/// 进入某个模式。
pub fn enter(host: &Host, session: &str, spec: &ModeSpec) -> Result<Switched, String> {
    let current = snapshot(session);
    if current.active.as_deref() == Some(spec.name.as_str()) {
        return Ok(Switched {
            mode: spec.name.clone(),
            changed: false,
            warnings: Vec::new(),
        });
    }

    let mut warnings = Vec::new();

    // 1. 记录前态：仅在首次进入时记录，避免链式切换丢失原始状态。
    let previous = match current.previous.clone() {
        Some(previous) => previous,
        None => {
            let tools = host.active_tools().ok();
            if tools.is_none() {
                warnings.push("未能读取原始工具列表，退出模式时可能无法完整还原".to_string());
            }
            Previous {
                tools,
                model: None,
                provider: None,
            }
        }
    };

    // 2. 换工具集。
    if let Err(err) = host.set_active_tools(&spec.tools) {
        warnings.push(format!("切换工具集失败：{err}"));
    }

    // 3. 换模型（可选，失败只记警告）。
    if let Some(model) = &spec.model {
        if let Err(err) = host.set_model(model.provider.as_deref(), &model.model) {
            warnings.push(format!("切换模型失败：{err}"));
        }
    }

    // 4. 生成提示词段。
    let section = build_prompt_section(spec);

    let next = ModeState {
        active: Some(spec.name.clone()),
        prompt_section: Some(section),
        inject_as: Some(spec.inject_as),
        allowed_subagents: spec.allowed_subagents.clone(),
        previous: Some(previous),
        submitted: None,
    };
    store(session, next.clone());
    let _ = host.append_entry(ENTRY, serde_json::to_value(&next).unwrap_or(Value::Null));
    let _ = host.set_status(STATUS_KEY, &format!("模式: {}", spec.label));

    Ok(Switched {
        mode: spec.name.clone(),
        changed: true,
        warnings,
    })
}

/// 退出当前模式，还原前态。
pub fn exit(host: &Host, session: &str) -> Result<Option<String>, String> {
    let current = snapshot(session);
    let Some(mode) = current.active.clone() else {
        return Ok(None);
    };

    if let Some(previous) = &current.previous {
        if let Some(tools) = &previous.tools {
            let _ = host.set_active_tools(tools);
        }
    }

    let next = ModeState::default();
    store(session, next.clone());
    let _ = host.append_entry(ENTRY, serde_json::to_value(&next).unwrap_or(Value::Null));
    let _ = host.set_status(STATUS_KEY, "");
    Ok(Some(mode))
}

/// 从会话分支恢复状态。
pub fn restore(host: &Host, session: &str, loaded: &Loaded) -> Result<ModeState, String> {
    let entries = host.branch_entries(ENTRY)?;
    let latest = entries
        .iter()
        .rev()
        .find(|entry| {
            entry.get("type").and_then(Value::as_str) == Some("custom")
                && entry.get("customType").and_then(Value::as_str) == Some(ENTRY)
        })
        .map(|entry| entry.get("data").cloned().unwrap_or(Value::Null));

    let restored: ModeState = match latest {
        Some(data) => serde_json::from_value(data).unwrap_or_default(),
        None => ModeState::default(),
    };

    // 重启后工具集需要重新对齐到当前模式。
    if let Some(name) = restored.active.as_deref() {
        match loaded.modes.get(name) {
            Some(spec) => {
                let _ = host.set_active_tools(&spec.tools);
                let _ = host.set_status(STATUS_KEY, &format!("模式: {}", spec.label));
            }
            None => {
                // 模式文件已被删除，退回未激活状态。
                let next = ModeState::default();
                store(session, next.clone());
                let _ = host.append_entry(ENTRY, serde_json::to_value(&next).unwrap_or(Value::Null));
                let _ = host.set_status(STATUS_KEY, "");
                return Ok(next);
            }
        }
    }

    store(session, restored.clone());
    Ok(restored)
}

/// 记录提交内容。
pub fn record_submission(session: &str, content: String) {
    with_state(session, |state| state.submitted = Some(content));
}

/// 生成注入用的提示词段。
fn build_prompt_section(spec: &ModeSpec) -> String {
    let subs = if spec.allowed_subagents.iter().any(|r| r == "*") {
        "不限".to_string()
    } else if spec.allowed_subagents.is_empty() {
        "禁止派发子 Agent".to_string()
    } else {
        spec.allowed_subagents.join("、")
    };

    let submit = if spec.submit.required {
        format!(
            "\n完成工作后必须调用 `{SUBMIT_TOOL}` 提交 `{}` 参数，然后退出当前模式。",
            spec.submit.param
        )
    } else {
        format!("\n需要结束当前模式时调用 `{SUBMIT_TOOL}`。")
    };

    format!(
        "## 当前模式：{label}\n\n{description}\n\n{body}\n\n\
         ## 可派发的子 Agent\n{subs}\n\n\
         （只能通过 agent_task 派发给上述角色；其他角色会被拒绝。{submit}）",
        label = spec.label,
        description = spec.description,
        body = spec.body.trim(),
        subs = subs,
        submit = submit,
    )
}

/// 注入方式辅助：把段落并入宿主系统提示词。
pub fn merge_prompt(base: &str, section: &str, inject_as: InjectAs) -> String {
    match inject_as {
        InjectAs::Replace => section.to_string(),
        InjectAs::Append => {
            if base.is_empty() {
                section.to_string()
            } else {
                format!("{base}\n\n{section}")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(name: &str, subs: Vec<&str>) -> ModeSpec {
        ModeSpec {
            name: name.into(),
            label: "规划".into(),
            description: "只读探索".into(),
            tools: vec!["read".into(), SUBMIT_TOOL.into()],
            allowed_subagents: subs.into_iter().map(str::to_string).collect(),
            submit: Default::default(),
            inject_as: InjectAs::Append,
            model: None,
            body: "你是 Plan。".into(),
            source: std::path::PathBuf::from("plan.md"),
        }
    }

    #[test]
    fn inactive_state_allows_by_default_flag() {
        let state = ModeState::default();
        assert!(!state.is_active());
        assert!(state.allows_subagent("anything", true));
        assert!(!state.allows_subagent("anything", false));
    }

    #[test]
    fn active_state_enforces_whitelist() {
        let state = ModeState {
            active: Some("plan".into()),
            allowed_subagents: vec!["explorer".into()],
            ..Default::default()
        };
        assert!(state.allows_subagent("explorer", true));
        assert!(!state.allows_subagent("coder", true));
    }

    #[test]
    fn wildcard_allows_everything() {
        let state = ModeState {
            active: Some("build".into()),
            allowed_subagents: vec!["*".into()],
            ..Default::default()
        };
        assert!(state.allows_subagent("coder", false));
    }

    #[test]
    fn empty_whitelist_blocks_all() {
        let state = ModeState {
            active: Some("plan".into()),
            allowed_subagents: Vec::new(),
            ..Default::default()
        };
        assert!(!state.allows_subagent("anyone", true));
    }

    #[test]
    fn prompt_section_contains_mode_and_prompt() {
        let section = build_prompt_section(&spec("plan", vec!["explorer"]));
        assert!(section.contains("规划"));
        assert!(section.contains("你是 Plan。"));
        assert!(section.contains("explorer"));
        assert!(section.contains(SUBMIT_TOOL));
    }

    #[test]
    fn prompt_section_marks_blocked_subagents() {
        let section = build_prompt_section(&spec("plan", vec![]));
        assert!(section.contains("禁止派发"));
    }

    #[test]
    fn merge_append_keeps_base() {
        let merged = merge_prompt("BASE", "SECTION", InjectAs::Append);
        assert_eq!(merged, "BASE\n\nSECTION");
    }

    #[test]
    fn merge_replace_drops_base() {
        assert_eq!(merge_prompt("BASE", "SECTION", InjectAs::Replace), "SECTION");
    }

    #[test]
    fn state_roundtrips_through_json() {
        let state = ModeState {
            active: Some("plan".into()),
            prompt_section: Some("段".into()),
            inject_as: Some(InjectAs::Append),
            allowed_subagents: vec!["explorer".into()],
            previous: Some(Previous {
                tools: Some(vec!["read".into()]),
                model: None,
                provider: None,
            }),
            submitted: Some("方案".into()),
        };
        let encoded = serde_json::to_value(&state).unwrap();
        let decoded: ModeState = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded.active.as_deref(), Some("plan"));
        assert_eq!(decoded.allowed_subagents, vec!["explorer".to_string()]);
        assert_eq!(decoded.submitted.as_deref(), Some("方案"));
    }

    #[test]
    fn blank_prompt_section_is_none() {
        let state = ModeState {
            active: Some("plan".into()),
            prompt_section: Some("   ".into()),
            ..Default::default()
        };
        assert!(state.prompt_section().is_none());
    }
}
