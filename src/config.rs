//! 角色级配置：模型绑定、工具白名单与预算默认值。
//!
//! 配置文件是 `agent-team/roles.json`，与提示词目录同级：
//!
//! ```json
//! {
//!   "defaults": { "maxTurns": 8, "timeoutSeconds": 300 },
//!   "roles": {
//!     "coder": {
//!       "provider": "opendesign",
//!       "model": "deepseek-v4.1-flash",
//!       "tools": "read,edit,write,bash",
//!       "maxTurns": 16,
//!       "timeoutSeconds": 900
//!     }
//!   }
//! }
//! ```
//!
//! 缺文件、字段缺失或类型错误一律回退默认值，不让配置错误阻塞工具调用。

use std::fs;
use std::path::Path;

use serde::Deserialize;

use crate::roles;

/// 单个角色的配置覆盖。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RoleConfig {
    /// 模型 provider；与 `model` 同时给才生效（避免半套覆盖）。
    pub provider: Option<String>,
    /// 模型 id。
    pub model: Option<String>,
    /// `--tools` 白名单，逗号分隔。
    pub tools: Option<String>,
    /// 单次子进程轮数上限（宿主硬约束）。
    pub max_turns: Option<u64>,
    /// 单次子进程墙钟超时（秒）。
    pub timeout_seconds: Option<u64>,
    /// 该角色的定位一句话说明，供 `agent_roles` 展示。
    pub description: Option<String>,
}

/// 全局默认值。
#[derive(Debug, Clone, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Defaults {
    pub max_turns: u64,
    pub timeout_seconds: u64,
}

impl Default for Defaults {
    fn default() -> Self {
        Self {
            max_turns: 8,
            timeout_seconds: 300,
        }
    }
}

/// `roles.json` 的整体形状。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct TeamConfig {
    pub defaults: Defaults,
    #[serde(alias = "roles")]
    pub roles: std::collections::BTreeMap<String, RoleConfig>,
}

impl TeamConfig {
    /// 从搜索根读取配置；多个根里第一个存在的生效。
    pub fn load(cwd: Option<&Path>) -> Self {
        for root in roles::search_roots(cwd) {
            let path = root.join("roles.json");
            if let Ok(text) = fs::read_to_string(&path) {
                match serde_json::from_str::<TeamConfig>(&text) {
                    Ok(config) => return config,
                    Err(_) => continue,
                }
            }
        }
        Self::default()
    }

    /// 取某角色的有效预算：角色覆盖优先，其次全局默认，最后内置兜底。
    pub fn budgets(&self, role: &str) -> (u64, u64) {
        let entry = self.roles.get(role);
        let max_turns = entry
            .and_then(|e| e.max_turns)
            .unwrap_or(self.defaults.max_turns)
            .clamp(1, 32);
        let timeout_seconds = entry
            .and_then(|e| e.timeout_seconds)
            .unwrap_or(self.defaults.timeout_seconds)
            .clamp(10, 1800);
        (max_turns, timeout_seconds)
    }

    /// 取角色的模型绑定；只配了一半时整体忽略，避免 provider/model 错配。
    pub fn model(&self, role: &str) -> (Option<String>, Option<String>) {
        let Some(entry) = self.roles.get(role) else {
            return (None, None);
        };
        let provider = entry
            .provider
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let model = entry
            .model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        match (provider, model) {
            (Some(p), Some(m)) => (Some(p), Some(m)),
            _ => (None, None),
        }
    }

    /// 取角色的工具白名单。
    pub fn tools(&self, role: &str) -> Option<String> {
        self.roles
            .get(role)?
            .tools
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(json: &str) -> TeamConfig {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn budgets_fall_back_to_defaults_then_role_override() {
        let cfg = config(r#"{"defaults":{"maxTurns":6,"timeoutSeconds":120}}"#);
        assert_eq!(cfg.budgets("nobody"), (6, 120));

        let cfg = config(
            r#"{"defaults":{"maxTurns":6,"timeoutSeconds":120},
                "roles":{"coder":{"maxTurns":20,"timeoutSeconds":900}}}"#,
        );
        assert_eq!(cfg.budgets("coder"), (20, 900));
        assert_eq!(cfg.budgets("other"), (6, 120));
    }

    #[test]
    fn budgets_are_clamped_to_host_ranges() {
        let cfg = config(
            r#"{"roles":{"a":{"maxTurns":999,"timeoutSeconds":1},
                         "b":{"maxTurns":0,"timeoutSeconds":99999}}}"#,
        );
        assert_eq!(cfg.budgets("a"), (32, 10));
        assert_eq!(cfg.budgets("b"), (1, 1800));
    }

    #[test]
    fn half_configured_model_is_ignored() {
        let cfg = config(r#"{"roles":{"coder":{"provider":"p"}}}"#);
        assert_eq!(cfg.model("coder"), (None, None));

        let cfg = config(r#"{"roles":{"coder":{"provider":"p","model":"m"}}}"#);
        assert_eq!(
            cfg.model("coder"),
            (Some("p".to_string()), Some("m".to_string()))
        );
    }

    #[test]
    fn tools_blank_is_none() {
        let cfg = config(r#"{"roles":{"coder":{"tools":"   "}}}"#);
        assert!(cfg.tools("coder").is_none());
        let cfg = config(r#"{"roles":{"coder":{"tools":"read,bash"}}}"#);
        assert_eq!(cfg.tools("coder").as_deref(), Some("read,bash"));
    }
}
