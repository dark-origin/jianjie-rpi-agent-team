//! 子进程输出处理：实时摘要与结果截断。
//!
//! 被 `agent_task` 与 `agent_dispatch` 共用。

/// 从子进程输出增量里提取「最后一行有效内容」，用于状态板实时摘要。
///
/// 回调收到的是原始字节块，可能只有半行、也可能整块是空白。这里只取最后
/// 一个非空行并截断长度——状态板一行放不下完整输出，也没必要放。
pub(crate) fn last_meaningful_line(chunk: &str) -> Option<String> {
    chunk
        .lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty())
        .map(|line| {
            let cleaned = line.trim_start_matches(|c: char| {
                c.is_whitespace() || c == '>' || c == '-' || c == '*'
            });
            let text = if cleaned.is_empty() { line } else { cleaned };
            if text.chars().count() > 80 {
                format!("{}…", text.chars().take(80).collect::<String>())
            } else {
                text.to_string()
            }
        })
}

/// 取首行作为摘要，超长截断。
pub(crate) fn summarize(text: &str) -> String {
    let first = text.lines().next().unwrap_or("").trim();
    if first.is_empty() {
        "完成（无文本）".to_string()
    } else if first.chars().count() > 120 {
        format!("{}…", first.chars().take(120).collect::<String>())
    } else {
        first.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 状态板摘要取最后一行有效内容，忽略空白与纯符号行。
    #[test]
    fn last_line_picks_trailing_content() {
        assert_eq!(
            last_meaningful_line("第一行\n第二行\n").as_deref(),
            Some("第二行")
        );
        assert_eq!(last_meaningful_line("   \n\n  \n"), None);
        assert_eq!(last_meaningful_line(""), None);
    }

    /// 超长行必须截断，否则状态板一行放不下。
    #[test]
    fn last_line_truncates_long_content() {
        let long = "x".repeat(200);
        let got = last_meaningful_line(&long).expect("应有内容");
        assert!(got.chars().count() <= 81, "未截断：{}", got.chars().count());
        assert!(got.ends_with('…'));
    }

    /// 常见的前缀符号（列表、引用）应被剥掉，只留正文。
    #[test]
    fn last_line_strips_list_markers() {
        assert_eq!(last_meaningful_line("- 列表项").as_deref(), Some("列表项"));
        assert_eq!(last_meaningful_line("> 引用").as_deref(), Some("引用"));
    }
}
