//! 通用配置：`agent-team/config.json`。
//!
//! 只放「一处改、影响多个模式/角色」的项；模式与角色的专属配置写在各自
//! 提示词文件的 frontmatter 里。

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::infra::paths;

/// 提示词注入方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum InjectAs {
    /// 追加到宿主系统提示词之后（默认）。
    #[default]
    Append,
    /// 整体替换宿主系统提示词。
    Replace,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Defaults {
    pub max_turns: u64,
    pub timeout_seconds: u64,
    pub inject_as: InjectAs,
}

impl Default for Defaults {
    fn default() -> Self {
        Self {
            max_turns: 8,
            timeout_seconds: 300,
            inject_as: InjectAs::Append,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ModeDefaults {
    /// `/mode exit` 之后回到的模式名；`None` 表示回到原生主 Agent。
    pub default: Option<String>,
    /// 未进入任何模式时，是否允许派发子 Agent。
    pub allow_unknown_subagents: bool,
}

impl Default for ModeDefaults {
    fn default() -> Self {
        Self {
            default: None,
            allow_unknown_subagents: true,
        }
    }
}

/// 模式切换快捷键。
///
/// Tab 与 Shift+Tab 默认分别用于正向与反向循环；设为 `null` 或空串可禁用。
#[derive(Debug, Clone, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ShortcutConfig {
    /// 正向切到下一个模式的键位（默认 `tab`）。
    pub next_mode: Option<String>,
    /// 反向切到上一个模式的键位（默认 `shift+tab`）。
    pub prev_mode: Option<String>,
}

impl Default for ShortcutConfig {
    fn default() -> Self {
        Self {
            next_mode: Some("tab".to_string()),
            prev_mode: Some("shift+tab".to_string()),
        }
    }
}

impl ShortcutConfig {
    /// 正向键位；空串或纯空白视为禁用。
    pub fn next_key(&self) -> Option<&str> {
        self.next_mode
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    /// 反向键位；空串或纯空白视为禁用。
    pub fn prev_key(&self) -> Option<&str> {
        self.prev_mode
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RoleDefaults {
    /// 是否允许派发未在 `roles/` 中声明的角色名。
    pub allow_unknown: bool,
    /// 未指定角色时使用的默认角色名。
    ///
    /// 角色是用户可配置的，所以默认值也必须来自配置而不是写死。
    /// `None` 时按「首个可用角色」解析；一个都没有才报错。
    pub default: Option<String>,
}

impl RoleDefaults {
    /// 取出默认角色名；空串视为未配置。
    pub fn default_role(&self) -> Option<&str> {
        self.default
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }
}

/// 并发与进度板展示控制。
///
/// 并发数可配置，但必须有硬上限：每个子 Agent 是一个完整的 rpi 进程，
/// 无限放开会把机器打挂。三层拦截从内到外为：请求值 → `hardLimit` →
/// [`Concurrency::ABSOLUTE_MAX`]。
#[derive(Debug, Clone, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Concurrency {
    /// 未显式传 `maxParallel` 时的默认并发数。
    pub max_parallel: u64,
    /// 硬上限：任何请求都不能超过它。
    pub hard_limit: u64,
    /// 进度板按角色分组时，每组最多展示的条目数，超出折叠成计数。
    pub group_limit: usize,
}

impl Default for Concurrency {
    fn default() -> Self {
        Self {
            max_parallel: 4,
            hard_limit: 32,
            group_limit: 3,
        }
    }
}

impl Concurrency {
    /// 绝对上限：即使配置文件写错，也不会让机器过载。
    pub const ABSOLUTE_MAX: u64 = 64;

    /// 结算实际并发数。
    ///
    /// 返回 `(生效并发数, 调整说明)`；说明为 `Some` 时表示请求被夹小，
    /// 调用方应回舸给用户，不能默默降级。
    pub fn resolve(&self, requested: Option<u64>) -> (usize, Option<String>) {
        let wanted = requested.unwrap_or(self.max_parallel).max(1);
        let cap = self.hard_limit.clamp(1, Self::ABSOLUTE_MAX);
        let effective = wanted.min(cap);
        let note = if wanted > effective {
            Some(format!(
                "请求并发 {wanted} 超过上限 {cap}，已按 {effective} 执行（上限可在 config.json 的 concurrency.hardLimit 调整，绝对上限 {}）",
                Self::ABSOLUTE_MAX
            ))
        } else {
            None
        };
        (effective as usize, note)
    }

    /// 进度板每组展示行数，夹到 1–20。
    pub fn group_limit(&self) -> usize {
        self.group_limit.clamp(1, 20)
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Config {
    pub defaults: Defaults,
    pub modes: ModeDefaults,
    pub roles: RoleDefaults,
    pub concurrency: Concurrency,
    pub shortcuts: ShortcutConfig,
}

impl Config {
    /// 从搜索根读取 `config.json`；第一个存在的生效，非法则回退默认值。
    pub fn load(cwd: Option<&Path>) -> Self {
        for root in paths::search_roots(cwd) {
            let path = root.join("config.json");
            if let Ok(text) = fs::read_to_string(&path) {
                match serde_json::from_str::<Config>(&text) {
                    Ok(config) => return config,
                    Err(err) => {
                        eprintln!(
                            "agent-team: {} 解析失败，使用默认配置：{err}",
                            path.display()
                        );
                        return Self::default();
                    }
                }
            }
        }
        Self::default()
    }

    /// 子目录搜索路径（模式 / 角色）。
    pub fn subdir(cwd: Option<&Path>, name: &str) -> Vec<PathBuf> {
        paths::search_roots(cwd)
            .into_iter()
            .map(|root| root.join(name))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_sane() {
        let config = Config::default();
        assert_eq!(config.defaults.max_turns, 8);
        assert_eq!(config.defaults.timeout_seconds, 300);
        assert_eq!(config.defaults.inject_as, InjectAs::Append);
        assert!(config.modes.allow_unknown_subagents);
        assert!(!config.roles.allow_unknown);
        // 默认角色不写死：未配置时为 None，由调用方按可用角色解析。
        assert!(config.roles.default.is_none());
        assert!(config.roles.default_role().is_none());
    }

    #[test]
    fn roles_default_is_configurable() {
        let config: Config = serde_json::from_str(r#"{"roles": {"default": "my-role"}}"#).unwrap();
        assert_eq!(config.roles.default_role(), Some("my-role"));
        // 空串视为未配置。
        let blank: Config = serde_json::from_str(r#"{"roles": {"default": "  "}}"#).unwrap();
        assert!(blank.roles.default_role().is_none());
    }

    #[test]
    fn camel_case_keys_are_accepted() {
        let config: Config = serde_json::from_str(
            r#"{
                "defaults": {"maxTurns": 12, "timeoutSeconds": 600, "injectAs": "replace"},
                "modes": {"default": "build", "allowUnknownSubagents": false},
                "roles": {"allowUnknown": true}
            }"#,
        )
        .unwrap();
        assert_eq!(config.defaults.max_turns, 12);
        assert_eq!(config.defaults.timeout_seconds, 600);
        assert_eq!(config.defaults.inject_as, InjectAs::Replace);
        assert_eq!(config.modes.default.as_deref(), Some("build"));
        assert!(!config.modes.allow_unknown_subagents);
        assert!(config.roles.allow_unknown);
    }

    #[test]
    fn partial_config_falls_back_to_defaults() {
        let config: Config = serde_json::from_str(r#"{"defaults": {"maxTurns": 4}}"#).unwrap();
        assert_eq!(config.defaults.max_turns, 4);
        assert_eq!(config.defaults.timeout_seconds, 300);
    }

    #[test]
    fn unknown_keys_are_ignored() {
        let config: Config =
            serde_json::from_str(r#"{"defaults": {"maxTurns": 6}, "extra": 1}"#).unwrap();
        assert_eq!(config.defaults.max_turns, 6);
    }

    #[test]
    fn missing_file_yields_defaults() {
        let config = Config::load(Some(Path::new("/definitely-not-a-real-dir-xyz")));
        assert_eq!(config.defaults.max_turns, 8);
        assert_eq!(config.concurrency.max_parallel, 4);
        assert_eq!(config.concurrency.hard_limit, 32);
    }

    #[test]
    fn concurrency_defaults_and_absolute_cap() {
        let c = Concurrency::default();
        // 未传参时用配置默认值，不应被夹小。
        let (n, note) = c.resolve(None);
        assert_eq!(n, 4);
        assert!(note.is_none());

        // 请求值不超上限时原样生效。
        let (n, note) = c.resolve(Some(16));
        assert_eq!(n, 16);
        assert!(note.is_none());

        // 超过 hardLimit 时夹到 hardLimit 并给出说明。
        let (n, note) = c.resolve(Some(300));
        assert_eq!(n, 32);
        assert!(note.is_some_and(|m| m.contains("300")));
    }

    #[test]
    fn hard_limit_cannot_exceed_absolute_max() {
        let c = Concurrency {
            max_parallel: 4,
            hard_limit: 9999,
            group_limit: 3,
        };
        let (n, _) = c.resolve(Some(9999));
        assert_eq!(n, Concurrency::ABSOLUTE_MAX as usize);
    }

    #[test]
    fn zero_and_group_limit_are_clamped() {
        let c = Concurrency {
            max_parallel: 0,
            hard_limit: 0,
            group_limit: 0,
        };
        // 0 并发无意义，至少 1。
        let (n, _) = c.resolve(None);
        assert_eq!(n, 1);
        assert_eq!(c.group_limit(), 1);
    }

    #[test]
    fn concurrency_section_parses_from_json() {
        let config: Config = serde_json::from_str(
            r#"{"concurrency": {"maxParallel": 8, "hardLimit": 24, "groupLimit": 5}}"#,
        )
        .unwrap();
        assert_eq!(config.concurrency.max_parallel, 8);
        assert_eq!(config.concurrency.hard_limit, 24);
        assert_eq!(config.concurrency.group_limit(), 5);
    }
}
