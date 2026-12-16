//! 模式与角色的定义加载。
//!
//! 目录即声明：`modes/*.md` 里每个文件就是一个模式，`roles/*.md` 里每个文件
//! 就是一个角色。没有额外的清单需要维护。

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::domain::config::{Config, InjectAs};
use crate::domain::roles;
use crate::infra::frontmatter;

/// `modes/<name>.md` 的 frontmatter。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModeMeta {
    pub label: String,
    pub description: String,
    pub tools: Vec<String>,
    #[serde(default)]
    pub allowed_subagents: Vec<String>,
    #[serde(default)]
    pub submit: SubmitSpec,
    #[serde(default)]
    pub inject_as: Option<InjectAs>,
    #[serde(default)]
    pub model: Option<ModelSpec>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmitSpec {
    /// `true` 时退出前必须提交文本。
    #[serde(default)]
    pub required: bool,
    /// 提交使用的参数名。
    #[serde(default = "default_submit_param")]
    pub param: String,
    /// 工具描述里的说明。
    #[serde(default)]
    pub description: Option<String>,
}

impl Default for SubmitSpec {
    fn default() -> Self {
        Self {
            required: false,
            param: default_submit_param(),
            description: None,
        }
    }
}

fn default_submit_param() -> String {
    "plan".to_string()
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelSpec {
    #[serde(default)]
    pub provider: Option<String>,
    pub model: String,
}

/// 一个已加载的模式。
#[derive(Debug, Clone)]
pub struct ModeSpec {
    pub name: String,
    pub label: String,
    pub description: String,
    pub tools: Vec<String>,
    pub allowed_subagents: Vec<String>,
    pub submit: SubmitSpec,
    pub inject_as: InjectAs,
    pub model: Option<ModelSpec>,
    pub body: String,
    /// 定义文件路径，供错误报告与 `/mode show` 溯源。
    pub source: PathBuf,
}

impl ModeSpec {
    /// 该模式是否允许派发给 `role`。
    ///
    /// 白名单校验在 `tools.rs` 里走 `ModeState`（运行态），这里保留一份
    /// 基于配置的判定，供面板与测试使用。
    pub fn allows_subagent(&self, role: &str) -> bool {
        self.allowed_subagents.iter().any(|r| r == "*" || r == role)
    }

    /// 是否允许派发任何子 Agent。
    pub fn allows_any_subagent(&self) -> bool {
        !self.allowed_subagents.is_empty()
    }
}

/// `roles/<name>.md` 的 frontmatter。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RoleMeta {
    pub description: Option<String>,
    /// 逗号分隔或数组都接受。
    pub tools: Option<ToolList>,
    pub max_turns: Option<u64>,
    pub timeout_seconds: Option<u64>,
    pub provider: Option<String>,
    pub model: Option<String>,
    /// 自由标签：命中 `domain::subagent_prompt` 的条件追加规则。
    ///
    /// 允许写任意值而不报错——将来新增规则时不必回头改所有角色文件。
    #[serde(default)]
    pub tags: Vec<String>,
}

/// 工具白名单：允许写成 `"read,bash"` 或 `[read, bash]`。
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum ToolList {
    Text(String),
    List(Vec<String>),
}

impl ToolList {
    pub fn into_vec(self) -> Vec<String> {
        match self {
            ToolList::Text(text) => text
                .split(',')
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_owned)
                .collect(),
            ToolList::List(list) => list
                .into_iter()
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty())
                .collect(),
        }
    }
}

/// 一个已加载的角色。
#[derive(Debug, Clone)]
pub struct RoleSpec {
    /// 角色名，与文件名一致。
    pub name: String,
    /// 定位说明，供 `agent_roles` 展示。
    pub description: Option<String>,
    pub tools: Option<Vec<String>>,
    pub max_turns: u64,
    pub timeout_seconds: u64,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub body: String,
    /// 角色标签，用于条件性提示词追加（见 `domain::subagent_prompt`）。
    pub tags: Vec<String>,
    pub source: PathBuf,
}

/// 加载结果；坏文件只记录错误，不影响其他文件。
#[derive(Debug, Default)]
pub struct Loaded {
    pub config: Config,
    pub modes: BTreeMap<String, ModeSpec>,
    pub roles: BTreeMap<String, RoleSpec>,
    pub errors: Vec<String>,
}

impl Loaded {
    pub fn load(cwd: Option<&Path>) -> Self {
        let config = Config::load(cwd);
        let mut loaded = Loaded {
            config: config.clone(),
            ..Default::default()
        };

        // 模式：后搜索的根优先级更高（项目级覆盖全局级）。
        for dir in Config::subdir(cwd, "modes") {
            let mut errors = Vec::new();
            let mut each =
                |name: &str, path: &Path, text: &str| match parse_mode(name, path, text, &config) {
                    Ok(mode) => {
                        loaded.modes.insert(name.to_string(), mode);
                    }
                    Err(err) => errors.push(format!("{}: {err}", path.display())),
                };
            let dir_errors = collect_md(&dir, &mut each);
            loaded.errors.extend(dir_errors);
            loaded.errors.extend(errors);
        }

        for dir in Config::subdir(cwd, "roles") {
            let mut errors = Vec::new();
            let mut each =
                |name: &str, path: &Path, text: &str| match parse_role(name, path, text, &config) {
                    Ok(role) => {
                        loaded.roles.insert(name.to_string(), role);
                    }
                    Err(err) => errors.push(format!("{}: {err}", path.display())),
                };
            let dir_errors = collect_md(&dir, &mut each);
            loaded.errors.extend(dir_errors);
            loaded.errors.extend(errors);
        }

        loaded.validate();
        loaded
    }

    /// 交叉校验：模式引用的角色是否存在、是否含退出工具。
    /// 交叉校验入口：拆成三个独立检查，各自负责一类错误。
    fn validate(&mut self) {
        self.validate_submit_tool();
        self.validate_subagent_refs();
        self.validate_default_mode();
    }

    /// 每个模式的工具列表都必须含退出工具，否则进去出不来。
    fn validate_submit_tool(&mut self) {
        let submit = crate::domain::mode::constants::SUBMIT_TOOL;
        for mode in self.modes.values() {
            if !mode.tools.iter().any(|t| t == submit) {
                self.errors.push(format!(
                    "模式 `{}` 的工具列表缺少 `{submit}`，进入后无法退出",
                    mode.name
                ));
            }
        }
    }

    /// 模式引用的角色必须真实存在（`*` 表示全部，跳过）。
    fn validate_subagent_refs(&mut self) {
        let role_names: Vec<String> = self.roles.keys().cloned().collect();
        for mode in self.modes.values() {
            for role in &mode.allowed_subagents {
                if role == "*" {
                    continue;
                }
                if !role_names.contains(role) {
                    self.errors.push(format!(
                        "模式 `{}` 允许派发未定义的角色 `{role}`（roles/ 下没有该文件）",
                        mode.name
                    ));
                }
            }
        }
    }

    /// `config.json` 的默认模式必须真实存在。
    fn validate_default_mode(&mut self) {
        if let Some(default) = &self.config.modes.default {
            if !self.modes.contains_key(default) {
                self.errors.push(format!(
                    "config.json 的 modes.default 指向不存在的模式 `{default}`"
                ));
            }
        }
    }

    /// 供 `/mode` 列表与 `mode_switch action=list` 使用。
    pub fn describe(&self, active: Option<&str>) -> String {
        if self.modes.is_empty() {
            return format!(
                "未发现任何模式。把 `<name>.md` 放进 `{}` 或 `~/.rpi/agent/agent-team/modes/`。",
                "模式目录"
            );
        }
        let mut out =
            String::from("| 模式 | 说明 | 工具数 | 可派发 | 当前 |\n|---|---|---|---|---|\n");
        for mode in self.modes.values() {
            let mark = if active == Some(mode.name.as_str()) {
                "✅"
            } else {
                ""
            };
            let subs = if mode.allowed_subagents.iter().any(|r| r == "*") {
                "全部".to_string()
            } else if mode.allowed_subagents.is_empty() {
                "禁止".to_string()
            } else {
                mode.allowed_subagents.join(",")
            };
            out.push_str(&format!(
                "| {} | {} | {} | {subs} | {mark} |\n",
                mode.name,
                mode.description,
                mode.tools.len()
            ));
        }
        if !self.errors.is_empty() {
            out.push_str("\n**加载错误**\n");
            for err in &self.errors {
                out.push_str(&format!("- {err}\n"));
            }
        }
        out
    }
}

fn collect_md(dir: &Path, each: &mut dyn FnMut(&str, &Path, &str)) -> Vec<String> {
    let mut errors = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return errors;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() || path.extension().and_then(|e| e.to_str()) != Some("md") {
            continue;
        }
        let Some(name) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if !roles::is_valid_role_name(name) {
            errors.push(format!(
                "{}: 文件名只能包含字母、数字、- 和 _",
                path.display()
            ));
            continue;
        }
        match fs::read_to_string(&path) {
            Ok(text) => each(name, &path, &text),
            Err(err) => errors.push(format!("{}: 读取失败 {err}", path.display())),
        }
    }
    errors
}

fn parse_mode(name: &str, path: &Path, text: &str, config: &Config) -> Result<ModeSpec, String> {
    let parsed: frontmatter::Parsed<ModeMeta> = frontmatter::parse(text)?;
    let meta = parsed
        .meta
        .ok_or("模式文件缺少 frontmatter（需要用 --- 围栏声明 label/tools）")?;
    if meta.label.trim().is_empty() {
        return Err("label 不能为空".to_string());
    }
    if meta.tools.is_empty() {
        return Err("tools 不能为空".to_string());
    }
    Ok(ModeSpec {
        name: name.to_string(),
        label: meta.label,
        description: meta.description,
        tools: meta.tools,
        allowed_subagents: meta.allowed_subagents,
        submit: meta.submit,
        inject_as: meta.inject_as.unwrap_or(config.defaults.inject_as),
        model: meta.model,
        body: parsed.body,
        source: path.to_path_buf(),
    })
}

fn parse_role(name: &str, path: &Path, text: &str, config: &Config) -> Result<RoleSpec, String> {
    let parsed: frontmatter::Parsed<RoleMeta> = frontmatter::parse(text)?;
    let meta = parsed.meta.unwrap_or_default();
    let (provider, model) = match (meta.provider, meta.model) {
        (Some(p), Some(m)) if !p.trim().is_empty() && !m.trim().is_empty() => (Some(p), Some(m)),
        (provider, model) if provider.is_some() != model.is_some() => {
            return Err("provider 与 model 必须同时给出".to_string());
        }
        _ => (None, None),
    };
    Ok(RoleSpec {
        name: name.to_string(),
        description: meta.description,
        tools: meta.tools.map(ToolList::into_vec),
        max_turns: meta
            .max_turns
            .unwrap_or(config.defaults.max_turns)
            .clamp(1, 32),
        timeout_seconds: meta
            .timeout_seconds
            .unwrap_or(config.defaults.timeout_seconds)
            .clamp(10, 1800),
        provider,
        model,
        body: parsed.body,
        tags: meta.tags,
        source: path.to_path_buf(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode_text(extra: &str) -> String {
        format!("---\nlabel: 规划\ndescription: 只读\ntools: [read, mode_submit]\n{extra}---\n正文")
    }

    #[test]
    fn parses_mode_with_minimal_fields() {
        let config = Config::default();
        let text = mode_text("");
        let mode = parse_mode("plan", Path::new("plan.md"), &text, &config).unwrap();
        assert_eq!(mode.label, "规划");
        assert_eq!(mode.tools, vec!["read", "mode_submit"]);
        assert!(mode.allowed_subagents.is_empty());
        assert!(!mode.submit.required);
        assert_eq!(mode.submit.param, "plan");
        assert_eq!(mode.inject_as, InjectAs::Append);
        assert_eq!(mode.body, "正文");
    }

    #[test]
    fn parses_mode_submit_and_subagents() {
        let config = Config::default();
        let text =
            mode_text("allowedSubagents: [explorer]\nsubmit:\n  required: true\n  param: doc\n");
        let mode = parse_mode("plan", Path::new("plan.md"), &text, &config).unwrap();
        assert!(mode.submit.required);
        assert_eq!(mode.submit.param, "doc");
        assert!(mode.allows_subagent("explorer"));
        assert!(!mode.allows_subagent("coder"));
    }

    #[test]
    fn wildcard_subagents_allow_everything() {
        let config = Config::default();
        let text = mode_text("allowedSubagents: [\"*\"]\n");
        let mode = parse_mode("build", Path::new("build.md"), &text, &config).unwrap();
        assert!(mode.allows_subagent("coder"));
        assert!(mode.allows_subagent("anything"));
        assert!(mode.allows_any_subagent());
    }

    #[test]
    fn mode_without_frontmatter_is_rejected() {
        let config = Config::default();
        let err = parse_mode("plan", Path::new("plan.md"), "只有正文", &config).unwrap_err();
        assert!(err.contains("缺少 frontmatter"), "{err}");
    }

    #[test]
    fn empty_tools_rejected() {
        let config = Config::default();
        let text = "---\nlabel: x\ndescription: y\ntools: []\n---\n正文";
        let err = parse_mode("x", Path::new("x.md"), text, &config).unwrap_err();
        assert!(err.contains("tools"), "{err}");
    }

    #[test]
    fn role_tools_accept_text_and_list() {
        let config = Config::default();
        let text_role = "---\ntools: \"read, bash\"\n---\n正文";
        let role = parse_role("a", Path::new("a.md"), text_role, &config).unwrap();
        assert_eq!(role.tools.unwrap(), vec!["read", "bash"]);

        let list_role = "---\ntools: [read, edit]\n---\n正文";
        let role = parse_role("b", Path::new("b.md"), list_role, &config).unwrap();
        assert_eq!(role.tools.unwrap(), vec!["read", "edit"]);
    }

    #[test]
    fn role_budgets_fall_back_to_config() {
        let config: Config =
            serde_json::from_str(r#"{"defaults": {"maxTurns": 12, "timeoutSeconds": 600}}"#)
                .unwrap();
        let role = parse_role("c", Path::new("c.md"), "无 frontmatter 正文", &config).unwrap();
        assert_eq!(role.max_turns, 12);
        assert_eq!(role.timeout_seconds, 600);
    }

    #[test]
    fn role_budgets_are_clamped() {
        let config = Config::default();
        let text = "---\nmaxTurns: 999\ntimeoutSeconds: 1\n---\n正文";
        let role = parse_role("d", Path::new("d.md"), text, &config).unwrap();
        assert_eq!(role.max_turns, 32);
        assert_eq!(role.timeout_seconds, 10);
    }

    #[test]
    fn half_configured_model_is_rejected() {
        let config = Config::default();
        let text = "---\nprovider: magpie\n---\n正文";
        let err = parse_role("e", Path::new("e.md"), text, &config).unwrap_err();
        assert!(err.contains("必须同时给出"), "{err}");
    }

    #[test]
    fn validate_flags_missing_submit_tool() {
        let config = Config::default();
        let text = "---\nlabel: x\ndescription: y\ntools: [read]\n---\n正文";
        let mut loaded = Loaded {
            config: config.clone(),
            ..Default::default()
        };
        loaded.modes.insert(
            "x".into(),
            parse_mode("x", Path::new("x.md"), text, &config).unwrap(),
        );
        loaded.validate();
        assert!(loaded.errors.iter().any(|e| e.contains("无法退出")));
    }

    #[test]
    fn validate_flags_undefined_role() {
        let config = Config::default();
        let text = mode_text("allowedSubagents: [ghost]\n");
        let mut loaded = Loaded {
            config: config.clone(),
            ..Default::default()
        };
        loaded.modes.insert(
            "plan".into(),
            parse_mode("plan", Path::new("plan.md"), &text, &config).unwrap(),
        );
        loaded.validate();
        assert!(loaded.errors.iter().any(|e| e.contains("ghost")));
    }

    #[test]
    fn orchestrator_mode_parses() {
        let home = crate::infra::paths::agent_home();
        let Some(home) = home else {
            return;
        };
        let dir = home.join("agent-team");
        if !dir.is_dir() {
            return;
        }
        let loaded = crate::domain::mode::config::Loaded::load(None);
        let orch = loaded.modes.get("orchestrator");
        match orch {
            Some(spec) => {
                assert!(spec.tools.contains(&"agent_plan".to_string()));
                assert!(spec.tools.contains(&"ask_user".to_string()));
                assert!(!spec.tools.contains(&"bash".to_string()));
                assert!(!loaded.errors.iter().any(|e| e.contains("orchestrator")));
                println!(
                    "orchestrator 解析成功: label={} tools={:?}",
                    spec.label, spec.tools
                );
            }
            None => println!("未找到 orchestrator（可能 home 目录不同）"),
        }
    }

    /// test 模式必须能解析，且开放全部关键能力。
    ///
    /// 它是扩展自测用的「全开」模式：工具缺失会让验证链断掉，
    /// 因此这里逐项断言关键工具都在。
    #[test]
    fn test_mode_opens_full_toolset() {
        let Some(home) = crate::infra::paths::agent_home() else {
            return;
        };
        if !home.join("agent-team").is_dir() {
            return;
        }
        let loaded = Loaded::load(None);
        let Some(spec) = loaded.modes.get("test") else {
            return; // 该模式只在用户目录存在时校验
        };
        for tool in [
            "read",
            "bash",
            "edit",
            "write",
            "powershell",
            "agent_task",
            "agent_plan",
            "agent_dispatch",
            "agent_roles",
            "mode_switch",
            "mode_current",
            "mode_submit",
            "ask_user",
            "codemode",
            "code_lens",
            "websearch",
            "webfetch",
        ] {
            assert!(
                spec.tools.iter().any(|t| t == tool),
                "test 模式缺少工具 `{tool}`"
            );
        }
        // 全角色可派发。
        assert!(spec.allows_subagent("coder"));
        assert!(spec.allows_subagent("reviewer"));
        // 第三方编排工具不应混入，避免两套 dispatch 语义打架。
        for excluded in ["subagent", "delegate_task"] {
            assert!(
                !spec.tools.iter().any(|t| t == excluded),
                "test 模式不应包含 `{excluded}`"
            );
        }
    }

    /// 校验：配置了 model 的模式能被正确解析。
    ///
    /// 模式切换不换模型的典型原因是 frontmatter 里根本没有 `model` 字段；
    /// 这条测试锁住「写了就能读到」这个前提。
    #[test]
    fn modes_with_model_are_parsed() {
        let Some(home) = crate::infra::paths::agent_home() else {
            return;
        };
        if !home.join("agent-team").is_dir() {
            return;
        }
        let loaded = Loaded::load(None);
        // 只校验用户目录里确实配了 model 的那些模式，避免测试依赖具体环境。
        for (name, spec) in &loaded.modes {
            if let Some(model) = &spec.model {
                assert!(
                    !model.model.trim().is_empty(),
                    "模式 `{name}` 的 model 为空"
                );
                println!("{name} -> {:?}/{}", model.provider, model.model);
            }
        }
    }
}
