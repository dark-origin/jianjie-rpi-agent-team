//! `agent_roles`：列出可用角色及其配置来源。

use serde_json::{json, Value};

use crate::domain::mode::config::{Loaded, RoleSpec};
use crate::domain::roles;

use crate::tools::utils::params::cwd_of;
use crate::tools::utils::result::result;

/// 角色清单工具：列出可用角色及其配置来源。
pub fn run(params: &Value) -> Result<String, String> {
    let cwd = cwd_of(params);
    let loaded = Loaded::load(cwd.as_deref());

    // 新目录（roles/*.md）优先；旧目录（agent-team/<role>.md）作为补充。
    //
    // 再套一层 `loaded.modes` 过滤：即便 `list_roles` 已经跳过 `modes/`，
    // 项目级 preset 目录仍可能与某个模式同名，这里兜住，避免把模式名
    // 报成「提示词缺失的角色」。
    let mut names: Vec<String> = loaded.roles.keys().cloned().collect();
    for name in roles::list_roles(cwd.as_deref()) {
        if loaded.modes.contains_key(&name) {
            continue;
        }
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names.sort();

    if names.is_empty() {
        return Ok(result(
            "未找到任何角色。请把 `<name>.md` 放进 `agent-team/roles/` 或 `~/.rpi/agent/agent-team/roles/`。"
                .to_string(),
            json!({ "roles": [] }),
        ));
    }

    let mut text = String::from(
        "| 角色 | 说明 | 提示词 | 模型 | 工具 | maxTurns | timeout |\n|---|---|---|---|---|---|---|\n",
    );
    let mut details = Vec::new();
    let defaults = &loaded.config.defaults;

    for name in &names {
        let spec: Option<&RoleSpec> = loaded.roles.get(name);
        let legacy = roles::resolve(name, None, cwd.as_deref());
        let prompt_found = spec.is_some_and(|s| !s.body.trim().is_empty()) || legacy.is_found();

        let provider = spec.and_then(|s| s.provider.clone());
        let model = spec.and_then(|s| s.model.clone());
        let model_label = match (&provider, &model) {
            (Some(p), Some(m)) => format!("{p}/{m}"),
            _ => "继承调用方".to_string(),
        };
        let tools_vec = spec.and_then(|s| s.tools.clone());
        let tools_label = tools_vec
            .as_ref()
            .map(|t| t.join(","))
            .unwrap_or_else(|| "全部".to_string());
        let max_turns = spec.map_or(defaults.max_turns, |s| s.max_turns);
        let timeout_seconds = spec.map_or(defaults.timeout_seconds, |s| s.timeout_seconds);

        // 描述可能含管道符，不转义会直接破坏表格结构。
        let desc = spec
            .and_then(|s| s.description.clone())
            .unwrap_or_else(|| "-".to_string())
            .replace('|', "\\|");

        text.push_str(&format!(
            "| {name} | {desc} | {} | {model_label} | {tools_label} | {max_turns} | {timeout_seconds}s |\n",
            if prompt_found { "已加载" } else { "缺失" }
        ));
        details.push(json!({
            "role": name,
            "description": spec.and_then(|s| s.description.clone()),
            "promptFound": prompt_found,
            "provider": provider,
            "model": model,
            "tools": tools_vec,
            "maxTurns": max_turns,
            "timeoutSeconds": timeout_seconds,
            "source": spec.map(|s| s.source.display().to_string()),
        }));
    }

    if !loaded.errors.is_empty() {
        text.push_str("\n**加载错误**\n");
        for err in &loaded.errors {
            text.push_str(&format!("- {err}\n"));
        }
    }

    Ok(result(
        text,
        json!({ "roles": details, "errors": loaded.errors }),
    ))
}
