//! 角色定义：提示词文件解析、目录搜索顺序与配置查找。
//!
//! 提示词目录约定与 `oh-my-opencode-slim` 兼容，便于直接复用既有角色文件：
//!
//! ```text
//! <搜索根>/agent-team/<preset>/<role>.md         优先级最高
//! <搜索根>/agent-team/<role>.md
//! ```
//!
//! 另接受 `_append.md` 后缀：`<role>_append.md` 追加在基础提示词之后。

use std::fs;
use std::path::{Path, PathBuf};

use crate::domain::config::RoleDefaults;

/// 单个角色的解析结果。
#[derive(Debug, Clone)]
pub struct RolePrompt {
    /// 角色名（文件名去掉后缀）。
    pub name: String,
    /// 基础提示词全文；缺文件时为 `None`。
    pub prompt: Option<String>,
    /// 追加提示词；缺文件时为 `None`。
    pub append: Option<String>,
    /// 实际命中的提示词文件路径（基础 + 追加，便于排错）。
    pub sources: Vec<PathBuf>,
}

impl RolePrompt {
    /// 拼出最终要传给子进程的追加提示词。
    ///
    /// 宿主已有自己的系统提示词，这里只产出**追加段**，两者都不存在时返回 `None`。
    pub fn combined(&self) -> Option<String> {
        let mut parts: Vec<&str> = Vec::new();
        if let Some(prompt) = self.prompt.as_deref() {
            let trimmed = prompt.trim();
            if !trimmed.is_empty() {
                parts.push(trimmed);
            }
        }
        if let Some(append) = self.append.as_deref() {
            let trimmed = append.trim();
            if !trimmed.is_empty() {
                parts.push(trimmed);
            }
        }
        if parts.is_empty() {
            None
        } else {
            Some(parts.join("\n\n"))
        }
    }

    /// 是否找到了任何提示词内容。
    pub fn is_found(&self) -> bool {
        self.combined().is_some()
    }
}

/// 角色名合法性：只允许字母、数字、`-`、`_`，避免路径穿越。
pub fn is_valid_role_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// 提示词搜索根目录；实现已下沉到 [`crate::infra::paths`]，此处重导出。
pub use crate::infra::paths::search_roots;

/// 解析 agent home；实现在 [`crate::infra::paths`]。
pub use crate::infra::paths::agent_home;

/// 存放角色提示词与配置的目录名（重导出，保持调用方路径不变）。
pub use crate::infra::paths::TEAM_DIR_NAME;

/// 在搜索根内定位某个角色的提示词文件。
///
/// 同名文件命中第一个存在的根即停止；基础与追加文件各自独立查找。
pub fn resolve(role: &str, preset: Option<&str>, cwd: Option<&Path>) -> RolePrompt {
    let mut sources = Vec::new();
    let prompt = read_first(role, "", preset, cwd, &mut sources);
    let append = read_first(role, "_append", preset, cwd, &mut sources);
    RolePrompt {
        name: role.to_string(),
        prompt,
        append,
        sources,
    }
}

fn read_first(
    role: &str,
    suffix: &str,
    preset: Option<&str>,
    cwd: Option<&Path>,
    sources: &mut Vec<PathBuf>,
) -> Option<String> {
    let file = format!("{role}{suffix}.md");
    for root in search_roots(cwd) {
        let mut candidates = Vec::new();
        if let Some(preset) = preset.filter(|p| is_valid_role_name(p)) {
            candidates.push(root.join(preset).join(&file));
        }
        candidates.push(root.join(&file));
        for path in candidates {
            if let Ok(text) = fs::read_to_string(&path) {
                sources.push(path);
                return Some(text);
            }
        }
    }
    None
}

/// 存放模式定义的子目录名；它不是 preset，不应被当成角色来源。
pub const MODES_DIR_NAME: &str = "modes";

/// 列出搜索根内可用的角色名（去重、排序）。
///
/// # 为什么要排除 `modes/`
///
/// 搜索根布局是：
///
/// ```text
/// agent-team/
/// ├── roles/      ← 角色
/// ├── modes/      ← 模式（不是角色）
/// └── <preset>/   ← preset 子目录，展开一层
/// ```
///
/// 早期实现把**任意**子目录都当 preset 展开，于是 `modes/build.md` 被读成
/// 角色 `build`，在 `agent_roles` 里显示为「提示词缺失」——那是名字错位，
/// 不是真的缺文件。这里显式跳过 `modes/`，让角色列表只含真实角色。
pub fn list_roles(cwd: Option<&Path>) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for root in search_roots(cwd) {
        let Ok(entries) = fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                // 模式目录不是 preset，跳过整棵子树。
                if path.file_name().and_then(|n| n.to_str()) == Some(MODES_DIR_NAME) {
                    continue;
                }
                // preset 子目录：展开一层。
                if let Ok(inner) = fs::read_dir(&path) {
                    for item in inner.flatten() {
                        if let Some(name) = role_from_path(&item.path()) {
                            names.push(name);
                        }
                    }
                }
                continue;
            }
            if let Some(name) = role_from_path(&path) {
                names.push(name);
            }
        }
    }
    names.sort();
    names.dedup();
    names
}

fn role_from_path(path: &Path) -> Option<String> {
    if path.extension().and_then(|e| e.to_str()) != Some("md") {
        return None;
    }
    let stem = path.file_stem()?.to_str()?;
    let name = stem.strip_suffix("_append").unwrap_or(stem);
    if is_valid_role_name(name) {
        Some(name.to_string())
    } else {
        None
    }
}

/// 解析未指定角色时应使用的默认角色。
///
/// 优先级：
/// 1. `config.json` 的 `roles.default`；
/// 2. 搜索根下**首个**可用角色（按字母序）。
///
/// 角色由用户定义，所以这里不写死任何角色名。两级都取不到时返回
/// `Err`，让调用方明确报「没有可用角色」，而不是悄悄用一个不存在的角色。
pub fn resolve_default_role(defaults: &RoleDefaults, cwd: Option<&Path>) -> Result<String, String> {
    if let Some(name) = defaults.default_role() {
        if !is_valid_role_name(name) {
            return Err(format!("roles.default 名非法: `{name}`"));
        }
        return Ok(name.to_string());
    }
    list_roles(cwd).into_iter().next().ok_or_else(|| {
        "没有可用角色：在 roles/ 下放一个角色文件，或在 config.json 里设 roles.default".to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn role_names_reject_path_traversal() {
        assert!(is_valid_role_name("coder"));
        assert!(is_valid_role_name("security-reviewer"));
        assert!(!is_valid_role_name("../etc/passwd"));
        assert!(!is_valid_role_name("a/b"));
        assert!(!is_valid_role_name(""));
        assert!(!is_valid_role_name(&"x".repeat(65)));
    }

    #[test]
    fn combined_joins_prompt_and_append() {
        let role = RolePrompt {
            name: "coder".into(),
            prompt: Some("base".into()),
            append: Some("extra".into()),
            sources: Vec::new(),
        };
        assert_eq!(role.combined().as_deref(), Some("base\n\nextra"));
    }

    #[test]
    fn combined_ignores_blank_sections() {
        let role = RolePrompt {
            name: "coder".into(),
            prompt: Some("   ".into()),
            append: Some("only".into()),
            sources: Vec::new(),
        };
        assert_eq!(role.combined().as_deref(), Some("only"));
        let empty = RolePrompt {
            name: "x".into(),
            prompt: None,
            append: None,
            sources: Vec::new(),
        };
        assert!(empty.combined().is_none());
        assert!(!empty.is_found());
    }

    #[test]
    fn role_from_path_strips_append_suffix() {
        assert_eq!(
            role_from_path(Path::new("/tmp/coder_append.md")).as_deref(),
            Some("coder")
        );
        assert_eq!(
            role_from_path(Path::new("/tmp/coder.md")).as_deref(),
            Some("coder")
        );
        assert_eq!(role_from_path(Path::new("/tmp/notes.txt")), None);
    }

    /// 回归：`modes/` 目录不是 preset，不能被当成角色来源。
    ///
    /// 早期把任意子目录都当 preset 展开，导致 `agent_roles` 把模式名
    /// （build / plan / research / team / test）列成「提示词缺失
    /// 的角色」，误导使用者以为存在同名角色。
    #[test]
    fn list_roles_excludes_modes_directory() {
        let Some(home) = crate::infra::paths::agent_home() else {
            return;
        };
        let team = home.join(TEAM_DIR_NAME);
        if !team.join(MODES_DIR_NAME).is_dir() {
            return;
        }
        // 取一个确实存在于 modes/ 的模式名，它不应出现在角色列表里。
        let loaded = crate::domain::mode::config::Loaded::load(None);
        let Some(mode_name) = loaded.modes.keys().next() else {
            return;
        };
        let names = list_roles(None);
        assert!(
            !names.contains(mode_name),
            "模式 `{mode_name}` 被当成了角色：{names:?}"
        );
    }

    /// 真实角色必须仍然被列出，过滤不能误伤。
    #[test]
    fn list_roles_still_finds_real_roles() {
        let Some(home) = crate::infra::paths::agent_home() else {
            return;
        };
        if !home.join(TEAM_DIR_NAME).join("roles").is_dir() {
            return;
        }
        let names = list_roles(None);
        assert!(
            names.contains(&"worker".to_string()),
            "缺少真实角色 worker：{names:?}"
        );
    }
}
