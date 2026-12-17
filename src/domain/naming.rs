//! 命名常量与「不写死用户可见名字」的约束。
//!
//! # 为什么要这个模块
//!
//! 模式、角色、模型都是**用户可配置**的：模式来自 `modes/*.md` 的文件名，
//! 角色来自 `roles/*.md` 的文件名，模型来自各自 frontmatter。代码里若出现
//! 具体的模式名 / 角色名 / 模型名，就等于把用户配置写成了代码契约——
//! 用户改个文件名，相关逻辑就悄悄失效（最坏情况是测试走了「找不到」
//! 分支仍然显示绿色）。
//!
//! 所以这里做两件事：
//!
//! 1. 把**确实属于代码**的固定名字集中到一处（如宿主工具名），供全项目引用；
//! 2. 提供扫描测试，确保生产代码里不再出现用户可见的名字字面量。

/// 宿主工具名：这些是**扩展与宿主之间的 ABI**，不随用户配置改变。
///
/// 与用户可配置的模式 / 角色 / 模型名不同，因此可以写死，但只允许出现在
/// 本模块与少数几处引用点。
pub mod host_tool {
    /// 派发单个子 Agent。
    pub const AGENT_TASK: &str = "agent_task";
    /// 任务图（建图 / 改图 / 查看）。
    pub const AGENT_GRAPH: &str = "agent_graph";
    /// 推进一波调度。
    pub const AGENT_DISPATCH: &str = "agent_dispatch";
    /// 列出角色。
    pub const AGENT_ROLES: &str = "agent_roles";
    /// 进入 / 退出模式。
    pub const MODE_SWITCH: &str = "mode_switch";
    /// 查询当前模式。
    pub const MODE_CURRENT: &str = "mode_current";
    /// 退出模式并提交。
    pub const MODE_SUBMIT: &str = "mode_submit";
    /// 会话诊断。
    pub const AGENT_SESSION_PROBE: &str = "agent_session_probe";
}

/// 本扩展注册的全部工具名。
pub const TOOL_NAMES: &[&str] = &[
    host_tool::AGENT_TASK,
    host_tool::AGENT_GRAPH,
    host_tool::AGENT_DISPATCH,
    host_tool::AGENT_ROLES,
    host_tool::AGENT_SESSION_PROBE,
    host_tool::MODE_SWITCH,
    host_tool::MODE_CURRENT,
    host_tool::MODE_SUBMIT,
];

/// 递归守卫：子代理不得再编排。
///
/// 用宿主工具名拼装，与 [`host_tool`] 常量保持一致。
pub fn excluded_tools() -> String {
    [
        host_tool::AGENT_TASK,
        host_tool::AGENT_GRAPH,
        host_tool::AGENT_DISPATCH,
    ]
    .join(",")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::{Path, PathBuf};

    /// 仓库根目录（`CARGO_MANIFEST_DIR` 本身就是项目根）。
    fn repo_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).to_path_buf()
    }

    /// 递归收集 `src/` 下的所有 `.rs` 文件。
    fn collect_sources(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect_sources(&path, out);
            } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                out.push(path);
            }
        }
    }

    /// 读文件内容。
    fn read(path: &Path) -> Option<String> {
        fs::read_to_string(path).ok()
    }

    /// 去掉行尾注释，避免把说明文字里的名字当成硬编码。
    fn strip_line_comment(line: &str) -> &str {
        match line.find("//") {
            Some(idx) => &line[..idx],
            None => line,
        }
    }

    /// 判定某个字符串字面量是否出现在**生产代码**里。
    ///
    /// 规则：
    /// - 只看 `src/` 下的 `.rs`；
    /// - 跳过 `#[cfg(test)]` 模块内的内容（测试用 fixture 名字不算契约）；
    /// - 跳过行注释里的内容（避免误报）。
    fn literal_in_production_source(files: &[PathBuf], needle: &str) -> Vec<String> {
        let mut hits = Vec::new();
        for path in files {
            let Some(text) = read(path) else {
                continue;
            };
            let rel = path
                .strip_prefix(repo_root())
                .unwrap_or(path)
                .display()
                .to_string();

            // 找到 cfg(test) 模块起点，其后内容整体跳过。
            let test_start = text.find("#[cfg(test)]");
            let prod = match test_start {
                Some(idx) => &text[..idx],
                None => text.as_str(),
            };
            for (idx, raw) in prod.lines().enumerate() {
                let line = strip_line_comment(raw);
                if line.contains(needle) {
                    hits.push(format!("{rel}:{}", idx + 1));
                }
            }
        }
        hits
    }

    /// `src/` 下的全部源文件。
    fn src_files() -> Vec<PathBuf> {
        let mut files = Vec::new();
        collect_sources(&repo_root().join("src"), &mut files);
        files
    }

    /// 用户可见的角色名不允许出现在生产代码里。
    ///
    /// 角色由用户在 `roles/` 下自定义；代码写死角色名就等于给配置加隐性契约。
    #[test]
    fn no_role_names_in_production_code() {
        let files = src_files();
        assert!(!files.is_empty(), "没找到 src/ 下的源文件");
        for role in [
            "coder", "designer", "explorer", "fixer", "oracle", "reviewer", "worker", "writer",
            "wbs", "poc",
        ] {
            let hits = literal_in_production_source(&files, &format!("\"{role}\""));
            assert!(
                hits.is_empty(),
                "生产代码里出现了角色名 `{role}`：\n  {}\n角色应由 roles/ 目录声明，代码不得写死。",
                hits.join("\n  ")
            );
        }
    }

    /// 用户可见的模式名不允许出现在生产代码里。
    #[test]
    fn no_mode_names_in_production_code() {
        let files = src_files();
        assert!(!files.is_empty(), "没找到 src/ 下的源文件");
        for mode in ["build", "plan", "research", "team", "test"] {
            let hits = literal_in_production_source(&files, &format!("\"{mode}\""));
            assert!(
                hits.is_empty(),
                "生产代码里出现了模式名 `{mode}`：\n  {}\n模式应由 modes/ 目录声明，代码不得写死。",
                hits.join("\n  ")
            );
        }
    }

    /// 模型名与 provider 名不允许出现在生产代码里。
    #[test]
    fn no_model_names_in_production_code() {
        let files = src_files();
        assert!(!files.is_empty(), "没找到 src/ 下的源文件");
        for model in [
            "kimi-k2.7-code",
            "deepseek-v4.1-flash",
            "group/fastest-first",
            "group/free",
        ] {
            let hits = literal_in_production_source(&files, &format!("\"{model}\""));
            assert!(
                hits.is_empty(),
                "生产代码里出现了模型名 `{model}`：\n  {}\n模型应由各模式 / 角色的 frontmatter 声明，代码不得写死。",
                hits.join("\n  ")
            );
        }
        for provider in ["magpie", "opendesign"] {
            let hits = literal_in_production_source(&files, &format!("\"{provider}\""));
            assert!(
                hits.is_empty(),
                "生产代码里出现了 provider 名 `{provider}`：\n  {}\nprovider 同样是配置项，代码不得写死。",
                hits.join("\n  ")
            );
        }
    }

    /// 宿主工具名是 ABI，不算「用户可见名字」，但仍应集中管理。
    #[test]
    fn host_tool_names_are_centralized() {
        assert_eq!(TOOL_NAMES.len(), 8);
        assert!(excluded_tools().contains("agent_task"));
        assert!(excluded_tools().contains("agent_graph"));
        assert!(excluded_tools().contains("agent_dispatch"));
    }
}
