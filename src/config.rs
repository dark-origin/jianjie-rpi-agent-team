//! 通用配置：`agent-team/config.json`。
//!
//! 只放「一处改、影响多个模式/角色」的项；模式与角色的专属配置写在各自
//! 提示词文件的 frontmatter 里。

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::roles;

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

#[derive(Debug, Clone, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RoleDefaults {
    /// 是否允许派发未在 `roles/` 中声明的角色名。
    pub allow_unknown: bool,
}

impl Default for RoleDefaults {
    fn default() -> Self {
        Self { allow_unknown: false }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Config {
    pub defaults: Defaults,
    pub modes: ModeDefaults,
    pub roles: RoleDefaults,
}

impl Config {
    /// 从搜索根读取 `config.json`；第一个存在的生效，非法则回退默认值。
    pub fn load(cwd: Option<&Path>) -> Self {
        for root in roles::search_roots(cwd) {
            let path = root.join("config.json");
            if let Ok(text) = fs::read_to_string(&path) {
                match serde_json::from_str::<Config>(&text) {
                    Ok(config) => return config,
                    Err(err) => {
                        eprintln!("agent-team: {} 解析失败，使用默认配置：{err}", path.display());
                        return Self::default();
                    }
                }
            }
        }
        Self::default()
    }

    /// 子目录搜索路径（模式 / 角色）。
    pub fn subdir(cwd: Option<&Path>, name: &str) -> Vec<PathBuf> {
        roles::search_roots(cwd)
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
    }
}
