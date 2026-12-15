//! 路径解析：agent home、提示词搜索根与平台 home 目录。
//!
//! 本模块只回答「某个目录在哪」，不含任何业务规则，也不依赖上层模块。
//! 它被日志层与配置层共同使用，因此必须保持零业务依赖——否则日志层会
//! 反向依赖业务层。

use std::path::PathBuf;

/// 存放角色提示词与配置的目录名。
pub const TEAM_DIR_NAME: &str = "agent-team";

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
pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .or_else(|| std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()))
        .map(PathBuf::from)
}

/// 提示词搜索根目录，按优先级从低到高推导。
///
/// 顺序（后者覆盖前者，与 slim 的 user-over-project 语义一致）：
/// 1. 项目工作目录下的 `.rpi/agent-team`
/// 2. `RPI_CODING_AGENT_DIR` 或 `~/.rpi/agent` 下的 `agent-team`
pub fn search_roots(cwd: Option<&std::path::Path>) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(cwd) = cwd {
        roots.push(cwd.join(".rpi").join(TEAM_DIR_NAME));
    }
    if let Some(home) = agent_home() {
        roots.push(home.join(TEAM_DIR_NAME));
    }
    roots
}

/// 子目录搜索根（模式 / 角色等），保持与 [`search_roots`] 同序。
pub fn subdir_roots(cwd: Option<&std::path::Path>, name: &str) -> Vec<PathBuf> {
    search_roots(cwd)
        .into_iter()
        .map(|root| root.join(name))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_roots_put_project_first() {
        let roots = search_roots(Some(std::path::Path::new("/tmp/project")));
        assert!(roots
            .first()
            .is_some_and(|p| p.ends_with(".rpi/agent-team") || p.ends_with(".rpi\\agent-team")));
    }

    #[test]
    fn subdir_roots_extend_each_root() {
        let roots = subdir_roots(Some(std::path::Path::new("/tmp/project")), "modes");
        assert!(roots.iter().all(|p| p.ends_with("modes")));
        assert!(!roots.is_empty());
    }
}
