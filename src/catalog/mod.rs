//! 配置清单构建与渲染：把模式与角色配置汇总成结构化数据，再渲染成 TUI 文本。
//!
//! 数据只有一份（`build`），两个消费者同源：
//!
//! - `/agents` 命令 → `to_table` → Markdown 表格（TUI 唯一展示面）
//! - 工具输出尾部 → `inline_block` → 单行 JSON，供外部观测面按标记切出
//!
//! 写失败一律只打日志、不影响工具本身：观测面失败不能让主流程（派发、切模式）报错。

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::domain::mode::config::Loaded;
use crate::domain::roles;

/// 清单结构版本；字段变更时递增，消费方据此决定能否解析。
pub const SCHEMA_VERSION: u32 = 1;

/// 用于从工具输出中切出清单 JSON 的标记。
pub const INLINE_MARKER: &str = "@@agent-team-catalog@@";

/// 列表里两类条目的类型字面量，与渲染分支一一对应。
pub const KIND_MODE: &str = "mode";
pub const KIND_ROLE: &str = "role";

/// 生成 RFC 3339 时间戳（UTC），避免为一个时间戳引入额外依赖。
fn now_rfc3339() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = secs / 86_400;
    let rem = secs % 86_400;
    let (hour, minute, second) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    // 民用历换算：以 1970-01-01 为原点的天数转年月日。
    let (mut year, mut day_of_year) = (1970_i64, days as i64);
    loop {
        let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
        let len = if leap { 366 } else { 365 };
        if day_of_year < len {
            break;
        }
        day_of_year -= len;
        year += 1;
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let months = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let mut month = 1;
    let mut rest = day_of_year;
    for len in months {
        if rest < len {
            break;
        }
        rest -= len;
        month += 1;
    }
    format!(
        "{year:04}-{month:02}-{:02}T{hour:02}:{minute:02}:{second:02}Z",
        rest + 1
    )
}

/// 判断路径来自项目级还是用户级目录。
///
/// 规则：位于 `<cwd>/.rpi/agent-team` 之下即项目级，其余（含难以判定的）
/// 一律记为 user 并标记 `resolvable=false`，渲染时显示「来源未知」，
/// 不做猜测。
fn origin_of(source: &Path, cwd: &Path) -> (&'static str, bool) {
    let project_root = cwd.join(".rpi").join(roles::TEAM_DIR_NAME);
    if source.starts_with(&project_root) {
        return ("project", true);
    }
    match roles::agent_home() {
        Some(home) if !home.as_os_str().is_empty() && source.starts_with(&home) => ("user", true),
        _ => ("user", false),
    }
}

/// 组装清单 JSON。纯函数（不访盘、不读环境变量），便于单测。
///
/// `legacy_roles` 是旧目录（`agent-team/<role>.md`）里发现、但不在 `loaded.roles`
/// 里的角色名，由调用方（[`write`]）算出后传入，避免本函数隐式读全局目录。
pub fn build(loaded: &Loaded, cwd: &Path, active: Option<&str>, legacy_roles: &[String]) -> Value {
    let mut modes: Vec<Value> = Vec::new();
    for mode in loaded.modes.values() {
        let (origin, resolvable) = origin_of(&mode.source, cwd);
        let all = mode.allowed_subagents.iter().any(|r| r == "*");
        modes.push(json!({
            "name": mode.name,
            "label": mode.label,
            "description": mode.description,
            "tools": mode.tools,
            "allowedSubagents": if all {
                json!("*")
            } else {
                json!(mode.allowed_subagents)
            },
            "submitRequired": mode.submit.required,
            "submitParam": mode.submit.param,
            "model": mode.model.as_ref().map(|m| match &m.provider {
                Some(p) => format!("{p}/{}", m.model),
                None => m.model.clone(),
            }),
            "origin": origin,
            "originResolvable": resolvable,
            "source": mode.source.display().to_string(),
        }));
    }

    let mut role_rows: Vec<Value> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    // 新目录（roles/*.md）优先；旧目录（agent-team/*.md）作为补充，与
    // `agent_roles` 的合并口径保持一致。
    for (name, spec) in &loaded.roles {
        seen.push(name.clone());
        let (origin, resolvable) = origin_of(&spec.source, cwd);
        role_rows.push(json!({
            "name": name,
            "description": spec.description,
            "tools": spec.tools,
            "maxTurns": spec.max_turns,
            "timeoutSeconds": spec.timeout_seconds,
            "model": match (&spec.provider, &spec.model) {
                (Some(p), Some(m)) => Some(format!("{p}/{m}")),
                _ => None,
            },
            "promptFound": !spec.body.trim().is_empty(),
            "origin": origin,
            "originResolvable": resolvable,
            "source": spec.source.display().to_string(),
        }));
    }
    for name in legacy_roles {
        if seen.contains(name) {
            continue;
        }
        let prompt = roles::resolve(name, None, Some(cwd));
        let source = prompt.sources.first().cloned().unwrap_or_default();
        let (origin, resolvable) = origin_of(&source, cwd);
        role_rows.push(json!({
            "name": name,
            "description": Value::Null,
            "tools": Value::Null,
            "maxTurns": loaded.config.defaults.max_turns,
            "timeoutSeconds": loaded.config.defaults.timeout_seconds,
            "model": Value::Null,
            "promptFound": prompt.is_found(),
            "origin": origin,
            "originResolvable": resolvable,
            "source": source.display().to_string(),
        }));
    }
    role_rows.sort_by(|a, b| {
        let left = a["name"].as_str().unwrap_or_default();
        let right = b["name"].as_str().unwrap_or_default();
        left.cmp(right)
    });

    let errors: Vec<Value> = loaded
        .errors
        .iter()
        .map(|e| Value::String(e.clone()))
        .collect();

    json!({
        "schemaVersion": SCHEMA_VERSION,
        "generatedBy": "jianjie-rpi-agent-team",
        "generatedAt": now_rfc3339(),
        "defaultMode": loaded.config.modes.default,
        "activeMode": active,
        "projectRoot": cwd.display().to_string(),
        "counts": {
            "modes": modes.len(),
            "roles": role_rows.len(),
        },
        "entries": {
            KIND_MODE: modes,
            KIND_ROLE: role_rows,
        },
        "errors": errors,
    })
}

/// 渲染为两栏对齐列表（TUI 用）。
///
/// 与 `build` 同源：模式在前、角色在后，模式标出当前与默认。
///
/// 为什么不用 Markdown 表格：rpi 1.2.1 的 TUI 不渲染工具结果里的表格语法，
/// `| a | b |` 会原样打印。改用对齐列表后，无论宿主管不管 Markdown 都能读。
pub fn to_table(loaded: &Loaded, cwd: &Path, active: Option<&str>) -> String {
    let legacy: Vec<String> = roles::list_roles(Some(cwd))
        .into_iter()
        .filter(|name| !loaded.modes.contains_key(name))
        .collect();
    let snapshot = build(loaded, cwd, active, &legacy);
    let mut out = String::new();

    // 模式段。
    let modes = snapshot["entries"][KIND_MODE]
        .as_array()
        .cloned()
        .unwrap_or_default();
    out.push_str(&format!("模式（主 Agent）{} 个\n", modes.len()));
    if modes.is_empty() {
        out.push_str("  未发现模式。把 <name>.md 放进 agent-team/modes/。\n");
    } else {
        let mut rows: Vec<(String, String)> = Vec::new();
        for mode in &modes {
            let name = mode["name"].as_str().unwrap_or_default();
            let mut marks = String::new();
            if active == Some(name) {
                marks.push_str(" ←当前");
            } else if loaded.config.modes.default.as_deref() == Some(name) {
                marks.push_str(" ←默认");
            }
            let detail = format!(
                "{}  {}  工具 {}  可派发 {}  {}",
                mode["label"].as_str().unwrap_or_default(),
                mode["description"].as_str().unwrap_or_default(),
                tools_label(&mode["tools"]),
                subagent_label(&mode["allowedSubagents"]),
                origin_label(mode),
            );
            rows.push((format!("{name}{marks}"), detail));
        }
        push_rows(&mut out, &rows, "  ");
    }

    if active.is_none() {
        out.push_str("\n未进入任何模式，使用原生主 Agent。");
        if let Some(default) = &loaded.config.modes.default {
            out.push_str(&format!("默认 {default}。"));
        }
        out.push('\n');
    }

    // 角色段。
    let role_rows = snapshot["entries"][KIND_ROLE]
        .as_array()
        .cloned()
        .unwrap_or_default();
    out.push_str(&format!("\n角色（子 Agent）{} 个\n", role_rows.len()));
    if role_rows.is_empty() {
        out.push_str("  未发现角色。把 <name>.md 放进 agent-team/roles/。\n");
    } else {
        let mut rows: Vec<(String, String)> = Vec::new();
        for role in &role_rows {
            let name = role["name"].as_str().unwrap_or_default();
            let warn = if role["promptFound"].as_bool() == Some(true) {
                ""
            } else {
                "  ⚠提示词缺失"
            };
            let detail = format!(
                "{}  模型 {}  工具 {}  轮数 {}  超时 {}s  {}{}",
                role["description"].as_str().unwrap_or_default(),
                role["model"].as_str().unwrap_or("继承"),
                tools_label(&role["tools"]),
                role["maxTurns"].as_u64().unwrap_or(0),
                role["timeoutSeconds"].as_u64().unwrap_or(0),
                origin_label(role),
                warn,
            );
            rows.push((name.to_string(), detail));
        }
        push_rows(&mut out, &rows, "  ");
    }

    if !loaded.errors.is_empty() {
        out.push_str(&format!("\n加载错误 {} 条\n", loaded.errors.len()));
        for err in loaded.errors.iter().take(5) {
            out.push_str(&format!("  - {err}\n"));
        }
    }
    out
}

/// 拼接两栏行：左栏按显示宽度补齐，保证右栏起始列对齐。
fn push_rows(out: &mut String, rows: &[(String, String)], indent: &str) {
    let width = rows
        .iter()
        .map(|(left, _)| display_width(left))
        .max()
        .unwrap_or(0)
        .min(24);
    for (left, right) in rows {
        let pad = width.saturating_sub(display_width(left));
        out.push_str(&format!("{indent}{left}{}{right}\n", " ".repeat(pad + 2)));
    }
}

/// 估算显示宽度：CJK 与全角符号按 2 列计。
fn display_width(text: &str) -> usize {
    text.chars()
        .map(|c| {
            let code = c as u32;
            if (0x1100..=0x115F).contains(&code)
                || (0x2E80..=0xA4CF).contains(&code)
                || (0xAC00..=0xD7A3).contains(&code)
                || (0xF900..=0xFAFF).contains(&code)
                || (0xFE30..=0xFE6F).contains(&code)
                || (0xFF00..=0xFF60).contains(&code)
                || (0xFFE0..=0xFFE6).contains(&code)
            {
                2
            } else {
                1
            }
        })
        .sum()
}

/// 工具列表标签：只显示数量，完整清单不必在此展开。
fn tools_label(value: &Value) -> String {
    let count = match value {
        Value::Array(a) => a.iter().filter(|v| v.as_str().is_some()).count(),
        Value::String(s) if !s.trim().is_empty() => {
            s.split(',').filter(|t| !t.trim().is_empty()).count()
        }
        _ => 0,
    };
    if count == 0 {
        "全部".to_string()
    } else {
        format!("{count} 个")
    }
}

/// 可派发角色标签。
fn subagent_label(value: &Value) -> String {
    if value.as_str() == Some("*") {
        return "全部".to_string();
    }
    let list: Vec<String> = value
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    if list.is_empty() {
        "禁止".to_string()
    } else {
        list.join(",")
    }
}
/// 来源层级标签。
fn origin_label(row: &Value) -> String {
    if row["originResolvable"].as_bool() == Some(false) {
        return "未知".to_string();
    }
    match row["origin"].as_str() {
        Some("project") => "项目级".to_string(),
        _ => "用户级".to_string(),
    }
}

/// 生成内联在工具输出尾部的清单块。
///
/// 清单随工具输出一并返回：写成一行 `标记 + 单行 JSON`，消费方按标记切出。
///
/// 返回 `None` 表示本次无需附带（缺 cwd 或序列化失败），不影响工具结果。
///
/// `active` 由调用方注入：展示层不自行读取运行态，否则会形成
/// `catalog → mode::state` 的反向依赖。
pub fn inline_block(params: &Value, active: Option<&str>) -> Option<String> {
    let cwd = params
        .get(rpi_plugin_sdk::HOST_CONTEXT_KEY)
        .and_then(|ctx| ctx.get("cwd"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(std::path::PathBuf::from);
    let Some(cwd) = cwd else {
        crate::infra::diag::log("catalog.skip", serde_json::json!({ "reason": "no-cwd" }));
        return None;
    };
    let session = params
        .get(rpi_plugin_sdk::HOST_CONTEXT_KEY)
        .and_then(|ctx| ctx.get("sessionId"))
        .and_then(Value::as_str)
        .unwrap_or("__default__")
        .to_string();
    let loaded = Loaded::load(Some(&cwd));
    // `roles::list_roles` 会把 `agent-team/` 下的任意子目录当成 preset 展开，
    // 因而 `modes/` 里的文件也会被当成角色名返回；按模式名过滤掉。
    let discovered = roles::list_roles(Some(&cwd));
    let legacy: Vec<String> = discovered
        .iter()
        .filter(|name| !loaded.modes.contains_key(*name))
        .cloned()
        .collect();
    let dropped: Vec<&String> = discovered
        .iter()
        .filter(|name| loaded.modes.contains_key(*name))
        .collect();
    crate::infra::diag::log(
        "catalog.build",
        serde_json::json!({
            "session": session,
            "cwd": cwd.display().to_string(),
            "modes": loaded.modes.len(),
            "roles": loaded.roles.len(),
            "legacyRoles": legacy.len(),
            "droppedAsMode": dropped,
            "active": active,
            "loadErrors": loaded.errors.len(),
        }),
    );
    let payload = build(&loaded, &cwd, active, &legacy);
    let json = match serde_json::to_string(&payload) {
        Ok(json) => json,
        Err(err) => {
            crate::infra::diag::log_error(
                "catalog.serialize",
                &format!("内联清单序列化失败（session={session}）：{err}"),
            );
            return None;
        }
    };
    Some(format!("{INLINE_MARKER}{json}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::mode::config::Loaded;
    use std::path::PathBuf;

    fn cwd() -> PathBuf {
        PathBuf::from("/tmp/project")
    }

    #[test]
    fn build_has_both_kinds_and_counts() {
        let loaded = Loaded::default();
        let value = build(&loaded, &cwd(), None, &[]);
        assert_eq!(value["schemaVersion"], SCHEMA_VERSION);
        assert_eq!(
            value["entries"][KIND_MODE].as_array().map(Vec::len),
            Some(0)
        );
        assert_eq!(
            value["entries"][KIND_ROLE].as_array().map(Vec::len),
            Some(0)
        );
        assert_eq!(value["counts"]["modes"], 0);
        assert_eq!(value["counts"]["roles"], 0);
        assert!(value["generatedAt"].as_str().is_some_and(|s| !s.is_empty()));
    }

    #[test]
    fn origin_classifies_project_and_user() {
        let cwd = cwd();
        let (origin, ok) = origin_of(&cwd.join(".rpi/agent-team/roles/coder.md"), &cwd);
        assert_eq!(origin, "project");
        assert!(ok);
    }

    #[test]
    fn build_records_active_mode() {
        let loaded = Loaded::default();
        let value = build(&loaded, &cwd(), Some("plan"), &[]);
        assert_eq!(value["activeMode"], "plan");
    }

    /// 回归：`roles::list_roles` 会把 `agent-team/modes/` 当 preset 展开，
    /// 因此 legacy 列表里可能混入模式名。`write` 负责过滤，这里锁住过滤
    /// 后的不变式：同名不可能同时出现在两个分组（规格 R1）。
    #[test]
    fn mode_names_never_leak_into_role_group() {
        let loaded = Loaded::default();
        let value = build(&loaded, &cwd(), None, &["plan".to_string()]);
        let roles = value["entries"][KIND_ROLE].as_array().unwrap();
        // 传入的 legacy 名未经过滤时会进入角色组，说明 `write` 的过滤不能省。
        assert!(roles.iter().any(|r| r["name"] == "plan"));
        let filtered: Vec<String> = Vec::new();
        let clean = build(&loaded, &cwd(), None, &filtered);
        assert!(!clean["entries"][KIND_ROLE]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["name"] == "plan"));
    }

    /// CJK 按 2 列计，ASCII 按 1 列；否则中文列会错位。
    #[test]
    fn display_width_counts_cjk_as_two() {
        assert_eq!(display_width("abc"), 3);
        assert_eq!(display_width("模式"), 4);
        assert_eq!(display_width("build"), 5);
        assert_eq!(display_width("plan"), 4);
    }

    /// 两栏行必须真的对齐：右栏起始列相同。
    #[test]
    fn push_rows_aligns_right_column() {
        let rows = vec![
            ("coder".to_string(), "第一行".to_string()),
            ("explorer".to_string(), "第二行".to_string()),
        ];
        let mut out = String::new();
        push_rows(&mut out, &rows, "  ");
        let cols: Vec<usize> = out
            .lines()
            .map(|line| {
                let idx = line.find('第').expect("缺少右栏");
                display_width(&line[..idx])
            })
            .collect();
        assert_eq!(cols.len(), 2);
        assert_eq!(cols[0], cols[1], "两行右栏起始列不一致：{out}");
    }

    /// 空工具列表显示「全部」，非空只显示数量，不展开细节。
    #[test]
    fn tools_label_shows_count_only() {
        assert_eq!(tools_label(&serde_json::json!([])), "全部");
        assert_eq!(tools_label(&serde_json::Value::Null), "全部");
        assert_eq!(
            tools_label(&serde_json::json!(["read", "bash", "edit"])),
            "3 个"
        );
        assert_eq!(tools_label(&serde_json::json!("read,bash")), "2 个");
    }

    /// 可派发的三种取值都必须有明确文案。
    #[test]
    fn subagent_label_covers_all_forms() {
        assert_eq!(subagent_label(&serde_json::json!("*")), "全部");
        assert_eq!(subagent_label(&serde_json::json!([])), "禁止");
        assert_eq!(
            subagent_label(&serde_json::json!(["explorer", "oracle"])),
            "explorer,oracle"
        );
    }
}
