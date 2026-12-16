//! 主 Agent 模式状态：进入、退出、持久化与恢复。
//!
//! 与 `rpi-plan-mode` 同构——模式不是新进程，而是**当前会话的运行态**：
//! 系统提示词追加模式提示词、工具集替换为模式白名单、可选切模型。
//! 状态写进会话分支的 custom entry，靠 `SessionStart` / `SessionTree` 重放恢复。

use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::domain::config::InjectAs;
use crate::domain::mode::config::{Loaded, ModeSpec};
use crate::infra::host::Host;

// 常量定义在 `constants`，这里重导出以保持调用方无需改动路径。
pub use crate::domain::mode::constants::{ENTRY, STATUS_KEY, SUBMIT_TOOL};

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
        self.allowed_subagents.iter().any(|r| r == "*" || r == role)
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

/// 进程级的模式状态。
///
/// # 为什么是进程级而不是会话级
///
/// 早先按 `sessionId` 分会话存储，结果连续踩了三类坑：
///
/// 1. `restore` 由 `SessionStart` / `SessionTree` 事件驱动，而事件处理器拿不到
///    `sessionId`，只能写死 `"__default__"`；工具侧却用真实 UUID 读取，两边
///    永远对不上。
/// 2. 宿主在某些会话形态下**根本不派发**这两个事件（实测日志里
///    `session.event` 只在早期几次会话出现过），恢复逻辑等于没跑。
/// 3. 即使广播到已存在的桶，真实 UUID 的桶往往是**之后**才被创建的，
///    新建时拿到的是空状态。
///
/// 而模式本身的性质决定了它不该分会话：**一个 rpi 进程同一时刻只可能处于
/// 一个模式**——工具集与系统提示词都是进程级资源。分会话存储没有收益，
/// 只会持续产生这类状态错位。
///
/// 因此状态改为进程级单例。`session` 参数仍然保留在各函数签名里，是为了
/// 不破坏调用方与将来的多会话扩展，但**不再参与定位**。
static STATE: Mutex<Option<ModeState>> = Mutex::new(None);

/// 在全局状态上做一次读改写。
fn with_state<R>(f: impl FnOnce(&mut ModeState) -> R) -> R {
    let mut guard = STATE.lock().unwrap_or_else(|p| p.into_inner());
    f(guard.get_or_insert_with(ModeState::default))
}

/// 读取当前模式状态副本。
///
/// 状态是进程级的（见 [`STATE`]），不接受也不使用 sessionId。
pub fn snapshot() -> ModeState {
    with_state(|state| state.clone())
}

/// 覆盖当前模式状态。
fn store(next: ModeState) {
    with_state(|state| *state = next);
}

/// 清空模式状态（测试专用）。
///
/// 状态是进程级静态，测试间会互相污染；需要干净起点的用例先调它。
#[cfg(test)]
pub fn reset_state() {
    *STATE.lock().unwrap_or_else(|p| p.into_inner()) = None;
}

/// 兼容旧调用点的别名：状态已是进程级，无需广播。
///
/// 保留它只为让 [`restore`] 的意图（把分支里的状态写回运行时）读起来清晰。
fn store_all(next: ModeState) {
    store(next);
}
/// 切换结果。
pub struct Switched {
    pub mode: String,
    pub changed: bool,
    pub warnings: Vec<String>,
}

/// 进入某个模式。
/// 状态栏文本：模式名 + 目标模型名（若该模式配置了模型）。
///
/// TUI 顶部的模型指示器由宿主控制，不响应插件触发的临时 `SetModel`
/// （rpi 1.2.1 changelog: "keep temporary model switches out of
/// settings.json"）。因此在状态栏显式带上模型名，让切换结果在 TUI 可见。
fn status_text(spec: &ModeSpec) -> String {
    match &spec.model {
        Some(model) => format!("模式: {} · {}", spec.label, model.model),
        None => format!("模式: {}", spec.label),
    }
}

pub fn enter(host: &Host, spec: &ModeSpec) -> Result<Switched, String> {
    let current = snapshot();
    if current.active.as_deref() == Some(spec.name.as_str()) {
        return Ok(Switched {
            mode: spec.name.clone(),
            changed: false,
            warnings: Vec::new(),
        });
    }

    let mut warnings = Vec::new();

    // 1. 记录前态：仅在首次进入时记录，避免链式切换丢失原始状态。
    //
    //    模型也要记——退出模式时要还原回进入前的模型，否则切出去就回不来。
    let previous = match current.previous.clone() {
        Some(previous) => previous,
        None => {
            let tools = host.active_tools().ok();
            if tools.is_none() {
                warnings.push("未能读取原始工具列表，退出模式时可能无法完整还原".to_string());
            }
            // 读当前模型，供退出时还原。失败只记录原始模型缺失，不影响进入。
            let (model, provider) = host
                .execution_context()
                .ok()
                .map(|(provider, model)| (Some(model), Some(provider)))
                .unwrap_or((None, None));
            Previous {
                tools,
                model,
                provider,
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
    store(next.clone());
    let _ = host.append_entry(ENTRY, serde_json::to_value(&next).unwrap_or(Value::Null));
    let _ = host.set_status(STATUS_KEY, &status_text(spec));

    Ok(Switched {
        mode: spec.name.clone(),
        changed: true,
        warnings,
    })
}

/// 退出当前模式，还原前态。
pub fn exit(host: &Host) -> Result<Option<String>, String> {
    let current = snapshot();
    let Some(mode) = current.active.clone() else {
        return Ok(None);
    };

    if let Some(previous) = &current.previous {
        if let Some(tools) = &previous.tools {
            let _ = host.set_active_tools(tools);
        }
        // 还原进入模式前的模型；原始模型读不到就跳过，保持当前模型。
        if let (Some(model), Some(provider)) = (&previous.model, &previous.provider) {
            if let Err(err) = host.set_model(Some(provider.as_str()), model) {
                crate::infra::diag::log_error(
                    "mode.exit",
                    &format!("还原模型失败（{model}）：{err}"),
                );
            }
        }
    }

    let next = ModeState::default();
    store(next.clone());
    let _ = host.append_entry(ENTRY, serde_json::to_value(&next).unwrap_or(Value::Null));
    let _ = host.set_status(STATUS_KEY, "");
    Ok(Some(mode))
}

/// 从会话分支恢复状态。
pub fn restore(host: &Host, loaded: &Loaded) -> Result<ModeState, String> {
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

    // 重启后工具集需要重新对齐到当前模式，模型也要重放——否则
    // 模式状态虽持久化了，模型切换却随进程消失，重启后静默退回默认。
    if let Some(name) = restored.active.as_deref() {
        match loaded.modes.get(name) {
            Some(spec) => {
                let _ = host.set_active_tools(&spec.tools);
                if let Some(model) = &spec.model {
                    if let Err(err) = host.set_model(model.provider.as_deref(), &model.model) {
                        crate::infra::diag::log_error(
                            "mode.restore",
                            &format!("恢复模型失败（{}）：{err}", model.model),
                        );
                    }
                }
                let _ = host.set_status(STATUS_KEY, &status_text(spec));
            }
            None => {
                // 模式文件已被删除，退回未激活状态。
                let next = ModeState::default();
                store_all(next.clone());
                let _ =
                    host.append_entry(ENTRY, serde_json::to_value(&next).unwrap_or(Value::Null));
                let _ = host.set_status(STATUS_KEY, "");
                return Ok(next);
            }
        }
    }

    // 广播到所有会话桶：事件处理器拿不到 sessionId，只写单个键会导致
    // 工具侧（用真实 UUID）读不到状态，进而误报白名单为空。
    store_all(restored.clone());
    Ok(restored)
}

/// 记录提交内容。
pub fn record_submission(content: String) {
    with_state(|state| state.submitted = Some(content));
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

    /// 状态栏文本必须包含模型名，否则模型切换在 TUI 不可见。
    #[test]
    fn status_text_shows_model_when_configured() {
        let mut s = spec("plan", vec![]);
        assert_eq!(status_text(&s), "模式: 规划");

        s.model = Some(crate::domain::mode::config::ModelSpec {
            provider: Some("opendesign".into()),
            model: "kimi-k2.7-code".into(),
        });
        assert_eq!(status_text(&s), "模式: 规划 · kimi-k2.7-code");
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
        assert_eq!(
            merge_prompt("BASE", "SECTION", InjectAs::Replace),
            "SECTION"
        );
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

    /// 回归：模式状态是**进程级**的，不接受 sessionId。
    ///
    /// 早先按 sessionId 分会话存储，导致「已经进过模式，但工具侧用真实
    /// UUID 读不到」的错位；再加上宿主并非总会派发 SessionStart，恢复逻辑
    /// 等于没跑。改为单例后，整个进程只有一份状态。
    #[test]
    fn state_is_process_wide() {
        reset_state();
        store(ModeState {
            active: Some("test".into()),
            allowed_subagents: vec!["*".into()],
            ..Default::default()
        });

        let got = snapshot();
        assert_eq!(got.active.as_deref(), Some("test"));
        assert!(got.allows_subagent("worker", false));
    }

    /// 未进模式时按调用方给的默认值判定，不残留上一次的模式状态。
    #[test]
    fn inactive_state_falls_back_to_caller_default() {
        reset_state();
        store(ModeState::default());
        assert!(snapshot().allows_subagent("worker", true));
        assert!(!snapshot().allows_subagent("worker", false));
    }

    /// 退出模式要还原模型，前提是前态的 model/provider 会随状态持久化。
    #[test]
    fn previous_model_is_serialized() {
        let prev = Previous {
            tools: Some(vec!["read".into()]),
            model: Some("deepseek-v4.1-flash".into()),
            provider: Some("opendesign".into()),
        };
        let value = serde_json::to_value(&prev).expect("应能序列化");
        assert_eq!(
            value["model"].as_str().unwrap(),
            "deepseek-v4.1-flash",
            "model 必须落盘，否则重启后退出模式无法还原"
        );
        assert_eq!(value["provider"].as_str().unwrap(), "opendesign");

        // 反向验证：反序列化回来仍完整。
        let back: Previous = serde_json::from_value(value).expect("应能反序列化");
        assert_eq!(back.model.as_deref(), Some("deepseek-v4.1-flash"));
        assert_eq!(back.provider.as_deref(), Some("opendesign"));
    }
}
