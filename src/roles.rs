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

/// 存放角色提示词与 `roles.json` 的目录名。
pub const TEAM_DIR_NAME: &str = "agent-team";

/// 单个角色的解析结果。
#[derive(Debug, Clone)]
pub struct RolePrompt {
    /// 角色名（文件名去掉后缀）。
    #[allow(dead_code)]
    pub name: String,
    /// 基础提示词全文；缺文件时为 `None`。
    pub prompt: Option<String>,
    /// 追加提示词；缺文件时为 `None`。
    pub append: Option<String>,
    /// 实际命中的提示词文件路径（基础 + 追加，便于排错）。
    #[allow(dead_code)]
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

/// 提示词搜索根目录，按优先级从低到高推导。
///
/// 顺序（后者覆盖前者，与 slim 的 user-over-project 语义一致）：
/// 1. 项目工作目录下的 `.rpi/agent-team`
/// 2. `RPI_CODING_AGENT_DIR` 或 `~/.rpi/agent` 下的 `agent-team`
pub fn search_roots(cwd: Option<&Path>) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(cwd) = cwd {
        roots.push(cwd.join(".rpi").join(TEAM_DIR_NAME));
    }
    if let Some(home) = agent_home() {
        roots.push(home.join(TEAM_DIR_NAME));
    }
    roots
}

/// 解析 `~/.rpi/agent` 这类 agent home；优先尊重宿主环境变量。
pub fn agent_home() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("RPI_CODING_AGENT_DIR") {
        let path = PathBuf::from(dir);
        if !path.as_os_str().is_empty() {
            return Some(path);
        }
    }
    home_dir().map(|home| home.join(".rpi").join("agent"))
}

/// 跨平台 home 目录（Windows 用 `USERPROFILE`，类 Unix 用 `HOME`）。
fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .or_else(|| std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()))
        .map(PathBuf::from)
}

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

/// 列出搜索根内可用的角色名（去重、排序）。
pub fn list_roles(cwd: Option<&Path>) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for root in search_roots(cwd) {
        let Ok(entries) = fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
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
}
