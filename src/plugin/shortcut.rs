//! 模式切换快捷键：在输入框按 Tab / Shift+Tab 循环切换模式。
//!
//! # 为什么用 Input 事件而不是纯 shortcut
//!
//! `register_shortcut` 只声明「这个键归我」，宿主的实际派发仍走
//! `EventTag::Input`——回调收到的是按键 JSON，扩展自己判断键位。这与
//! `jianjie-rpi-state` 的 F2 实现是同一套机制。
//!
//! # 键位可配置
//!
//! 默认 `tab` / `shift+tab`，可在 `config.json` 的 `shortcuts` 段改：
//!
//! ```json
//! { "shortcuts": { "nextMode": "ctrl+tab", "prevMode": null } }
//! ```
//!
//! 设为 `null` 或空串即禁用该方向。
//!
//! # 切换顺序
//!
//! 以 `config.json` 的 `modes.default` 为首，其余按字母序：
//!
//! ```text
//! default = build  →  build → orchestrator → plan → research → test → build
//! ```
//!
//! 未进入任何模式时，Tab 切到序列首项（即 `modes.default`）。

use serde_json::Value;

use crate::domain::config::ShortcutConfig;
use crate::domain::mode::config::Loaded;
use crate::domain::mode::state;
use crate::infra::host::Host;

/// 一次按键解析结果。
#[derive(Debug, PartialEq, Eq)]
pub struct KeyPress {
    /// 规范化后的键名，小写，组合键用 `+` 连接，如 `tab`、`shift+tab`。
    pub combo: String,
}

/// 把 Input 事件的 payload 解析成组合键；非按键或非按下返回 `None`。
///
/// payload 形如：
///
/// ```json
/// {"type":"key","key":"tab","kind":"press","ctrl":false,"alt":false,"shift":false}
/// ```
pub fn parse_key(payload: &str) -> Option<KeyPress> {
    let v: Value = serde_json::from_str(payload).ok()?;
    // 只响应按下，忽略 release / repeat，避免长按连跳。
    if v.get("kind").and_then(Value::as_str) != Some("press") {
        return None;
    }
    let key = v.get("key").and_then(Value::as_str)?;
    if key.trim().is_empty() {
        return None;
    }
    let flag = |name: &str| v.get(name).and_then(Value::as_bool) == Some(true);

    // 修饰键顺序固定为 ctrl+alt+shift，与配置里的写法保持一致。
    let mut parts: Vec<&str> = Vec::new();
    if flag("ctrl") {
        parts.push("ctrl");
    }
    if flag("alt") {
        parts.push("alt");
    }
    if flag("shift") {
        parts.push("shift");
    }
    let lower = key.to_ascii_lowercase();
    parts.push(lower.as_str());
    Some(KeyPress {
        combo: parts.join("+"),
    })
}

/// 计算循环序列：`modes.default` 优先，其余按字母序。
///
/// 默认模式不存在于 `modes` 里时忽略它，只用字母序——配置写错不该让
/// 切换功能整体失效。
pub fn mode_cycle(loaded: &Loaded) -> Vec<String> {
    let mut names: Vec<String> = loaded.modes.keys().cloned().collect();
    names.sort();
    let Some(default) = loaded.config.modes.default.as_deref() else {
        return names;
    };
    if !loaded.modes.contains_key(default) {
        return names;
    }
    // 把 default 提到最前，其余保持字母序。
    let mut out = Vec::with_capacity(names.len());
    out.push(default.to_string());
    out.extend(names.into_iter().filter(|n| n != default));
    out
}

/// 在循环序列里取相邻项；`step` 为 `1`（正向）或 `-1`（反向）。
///
/// 当前模式不在序列里（未进入模式，或模式文件已删）时，正向从首项开始，
/// 反向从末项开始——这样两个方向都能一步进入有效模式。
pub fn neighbor(cycle: &[String], current: Option<&str>, step: isize) -> Option<String> {
    if cycle.is_empty() {
        return None;
    }
    let len = cycle.len() as isize;
    let index = match current.and_then(|c| cycle.iter().position(|n| n == c)) {
        Some(pos) => {
            let next = (pos as isize + step).rem_euclid(len);
            next as usize
        }
        None => {
            if step > 0 {
                0
            } else {
                (len - 1) as usize
            }
        }
    };
    cycle.get(index).cloned()
}

/// 处理一次 Input 事件。返回 `true` 表示本次按键已被消费。
///
/// 任何失败都只写日志、返回 `false`，绝不 panic——按键处理失败不该影响输入。
pub fn handle_input(host: &Host, payload: &str, shortcuts: &ShortcutConfig) -> bool {
    let Some(press) = parse_key(payload) else {
        return false;
    };

    let step = if shortcuts.next_key() == Some(press.combo.as_str()) {
        1
    } else if shortcuts.prev_key() == Some(press.combo.as_str()) {
        -1
    } else {
        return false;
    };

    let loaded = Loaded::load(None);
    let cycle = mode_cycle(&loaded);
    if cycle.len() < 2 {
        // 只有一个模式时切换没有意义，但按键仍算消费掉，避免 Tab 落入
        // 补全等其它用途造成行为不一致。
        crate::infra::diag::log(
            "shortcut.mode",
            serde_json::json!({ "outcome": "skip", "reason": "too-few-modes", "modes": cycle.len() }),
        );
        return true;
    }

    let current = state::snapshot().active;
    let Some(target) = neighbor(&cycle, current.as_deref(), step) else {
        return false;
    };
    // 目标与当前相同（序列只有一项时不会走到这里，但防御性保留）。
    if current.as_deref() == Some(target.as_str()) {
        return true;
    }

    match loaded.modes.get(&target) {
        Some(spec) => match state::enter(host, spec) {
            Ok(switched) => {
                crate::infra::diag::log(
                    "shortcut.mode",
                    serde_json::json!({
                        "outcome": "ok",
                        "from": current,
                        "to": target,
                        "step": step,
                        "changed": switched.changed,
                        "warnings": switched.warnings,
                    }),
                );
                // 状态栏由 state::enter 写入「模式: <label>」，这里不再重复。
            }
            Err(err) => {
                crate::infra::diag::log_error(
                    "shortcut.mode",
                    &format!("切换到 `{target}` 失败：{err}"),
                );
            }
        },
        None => {
            crate::infra::diag::log_error(
                "shortcut.mode",
                &format!("模式 `{target}` 在配置里不存在"),
            );
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 造一个最小可用的 ModeSpec（只关心名字）。
    fn mode_spec(name: &str) -> crate::domain::mode::config::ModeSpec {
        crate::domain::mode::config::ModeSpec {
            name: name.to_string(),
            label: name.to_string(),
            description: String::new(),
            tools: vec![],
            allowed_subagents: vec![],
            submit: Default::default(),
            inject_as: Default::default(),
            model: None,
            body: String::new(),
            source: std::path::PathBuf::from(format!("{name}.md")),
        }
    }

    fn press(key: &str, ctrl: bool, alt: bool, shift: bool) -> String {
        serde_json::json!({
            "type": "key",
            "key": key,
            "kind": "press",
            "ctrl": ctrl,
            "alt": alt,
            "shift": shift,
        })
        .to_string()
    }

    /// 普通按键解析为单个键名。
    #[test]
    fn parses_plain_key() {
        let k = parse_key(&press("tab", false, false, false)).expect("应解析");
        assert_eq!(k.combo, "tab");
    }

    /// 修饰键顺序固定为 ctrl+alt+shift。
    #[test]
    fn modifier_order_is_stable() {
        let k = parse_key(&press("tab", true, true, true)).expect("应解析");
        assert_eq!(k.combo, "ctrl+alt+shift+tab");
        let k = parse_key(&press("tab", false, false, true)).expect("应解析");
        assert_eq!(k.combo, "shift+tab");
    }

    /// release / repeat 不响应，避免长按连跳。
    #[test]
    fn ignores_non_press_kinds() {
        for kind in ["release", "repeat"] {
            let payload = format!(r#"{{"type":"key","key":"tab","kind":"{kind}"}}"#);
            assert!(parse_key(&payload).is_none(), "{kind} 不应响应");
        }
    }

    /// 非 JSON 或缺少 key 字段时安全返回 None。
    #[test]
    fn malformed_payload_is_ignored() {
        assert!(parse_key("not json").is_none());
        assert!(parse_key(r#"{"type":"key","kind":"press"}"#).is_none());
        assert!(parse_key(r#"{"type":"key","key":"","kind":"press"}"#).is_none());
    }

    /// 循环序列以 modes.default 打头，其余按字母序。
    #[test]
    fn cycle_puts_default_first() {
        let mut loaded = Loaded::default();
        for name in ["build", "plan", "research", "test"] {
            loaded.modes.insert(name.to_string(), mode_spec(name));
        }
        loaded.config.modes.default = Some("plan".into());
        let cycle = mode_cycle(&loaded);
        assert_eq!(cycle, vec!["plan", "build", "research", "test"]);
    }

    /// default 指向不存在的模式时忽略它，只用字母序。
    #[test]
    fn cycle_ignores_unknown_default() {
        let mut loaded = Loaded::default();
        for name in ["build", "plan"] {
            loaded.modes.insert(name.to_string(), mode_spec(name));
        }
        loaded.config.modes.default = Some("ghost".into());
        assert_eq!(mode_cycle(&loaded), vec!["build", "plan"]);
    }

    /// 正向/反向都要循环，且未进模式时分别落到首项/末项。
    #[test]
    fn neighbor_wraps_both_directions() {
        let cycle: Vec<String> = ["a", "b", "c"].iter().map(|s| s.to_string()).collect();
        assert_eq!(neighbor(&cycle, Some("a"), 1).as_deref(), Some("b"));
        assert_eq!(neighbor(&cycle, Some("c"), 1).as_deref(), Some("a"));
        assert_eq!(neighbor(&cycle, Some("a"), -1).as_deref(), Some("c"));
        assert_eq!(neighbor(&cycle, Some("b"), -1).as_deref(), Some("a"));
        // 未进模式
        assert_eq!(neighbor(&cycle, None, 1).as_deref(), Some("a"));
        assert_eq!(neighbor(&cycle, None, -1).as_deref(), Some("c"));
        // 当前模式不在序列里
        assert_eq!(neighbor(&cycle, Some("ghost"), 1).as_deref(), Some("a"));
        assert_eq!(neighbor(&cycle, Some("ghost"), -1).as_deref(), Some("c"));
    }

    /// 空序列返回 None，不能 panic。
    #[test]
    fn neighbor_handles_empty_cycle() {
        assert!(neighbor(&[], Some("a"), 1).is_none());
        assert!(neighbor(&[], None, -1).is_none());
    }

    /// 默认配置是 tab / shift+tab。
    #[test]
    fn default_shortcuts_are_tab_and_shift_tab() {
        let c = ShortcutConfig::default();
        assert_eq!(c.next_key(), Some("tab"));
        assert_eq!(c.prev_key(), Some("shift+tab"));
    }

    /// 空串视为禁用。
    #[test]
    fn blank_keys_disable_direction() {
        let c = ShortcutConfig {
            next_mode: Some("   ".into()),
            prev_mode: None,
        };
        assert!(c.next_key().is_none());
        assert!(c.prev_key().is_none());
    }
}

// ---------------------------------------------------------------------------
// ABI 回调
// ---------------------------------------------------------------------------

// `EventTag::Input` 回调：把按键交给 `handle_input`。
//
// 失败一律吞掉——按键处理出错不该影响用户输入。
//
// 注意：`event_handler!` 生成的函数不接受 `pub` 与文档注释，因此这里用
// 普通注释，并通过 `input_event_fn()` 对外暴露函数指针。
rpi_plugin_sdk::event_handler! {
fn on_input(event, _owner) {
    let Some(host) = crate::plugin::dispatch::host() else {
        return 0;
    };
    let payload = event.data_text().unwrap_or_default();
    let shortcuts = crate::domain::config::Config::load(None).shortcuts;
    let consumed = handle_input(&host, &payload, &shortcuts);
    crate::infra::diag::log(
        "shortcut.input",
        serde_json::json!({ "consumed": consumed, "bytes": payload.len() }),
    );
    0
}
}

/// 向外暴露 Input 事件回调。
pub fn input_event_fn() -> rpi_plugin_sdk::EventHandlerFn {
    on_input as rpi_plugin_sdk::EventHandlerFn
}
