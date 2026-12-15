//! Markdown frontmatter 解析。
//!
//! 配置写在提示词文件顶部，用 `---` 围栏隔开，与 opencode agents、rpi skills
//! 的约定一致：
//!
//! ```text
//! ---
//! label: 规划
//! tools: [read, bash]
//! ---
//! 正文提示词…
//! ```
//!
//! 没有 frontmatter 的文件按纯提示词处理，正文原样返回——向后兼容现有文件。

use serde::de::DeserializeOwned;

/// 一份拆开的文件：机器配置 + 提示词正文。
pub struct Parsed<T> {
    /// frontmatter 反序列化结果；文件没有 frontmatter 时为 `None`。
    pub meta: Option<T>,
    /// 正文，已去掉 frontmatter 与前导空行。
    pub body: String,
}

/// 拆分并解析 frontmatter。
///
/// 只有文件**以** `---` 行开头时才尝试解析；否则整个文件都是正文。
pub fn parse<T: DeserializeOwned>(text: &str) -> Result<Parsed<T>, String> {
    let normalized = text.replace("\r\n", "\n");
    let trimmed = normalized.trim_start();

    let Some(rest) = trimmed.strip_prefix("---") else {
        return Ok(Parsed {
            meta: None,
            body: normalized.trim_start().to_string(),
        });
    };

    // 第一行必须是单独的分隔线，不能是 `---foo`。
    let Some(rest) = rest.strip_prefix('\n') else {
        return Ok(Parsed {
            meta: None,
            body: normalized.trim_start().to_string(),
        });
    };

    // 找结束分隔符：必须是一行独立的 `---`。
    let mut offset = 0usize;
    let mut end = None;
    for line in rest.split('\n') {
        let line_start = offset;
        offset += line.len() + 1;
        if line.trim_end() == "---" {
            end = Some(line_start);
            break;
        }
    }
    let Some(end) = end else {
        return Err("frontmatter 未闭合：缺少结束的 `---`".to_string());
    };

    let yaml = &rest[..end];
    let body = match rest[end..].trim_start_matches('\n').split_once('\n') {
        Some((_, body)) => body.trim_start().to_string(),
        None => String::new(),
    };

    let meta: T =
        serde_yaml_ng::from_str(yaml).map_err(|err| format!("frontmatter 解析失败：{err}"))?;

    Ok(Parsed {
        meta: Some(meta),
        body,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Debug, Deserialize, PartialEq)]
    struct Meta {
        label: String,
        #[serde(default)]
        tools: Vec<String>,
    }

    #[test]
    fn parses_frontmatter_and_body() {
        let text = "---\nlabel: 规划\ntools: [read, bash]\n---\n你是 Plan。\n第二行。\n";
        let parsed: Parsed<Meta> = parse(text).unwrap();
        let meta = parsed.meta.unwrap();
        assert_eq!(meta.label, "规划");
        assert_eq!(meta.tools, vec!["read", "bash"]);
        assert_eq!(parsed.body, "你是 Plan。\n第二行。\n");
    }

    #[test]
    fn file_without_frontmatter_is_all_body() {
        let text = "你是 Explorer。\n只读调查。";
        let parsed: Parsed<Meta> = parse(text).unwrap();
        assert!(parsed.meta.is_none());
        assert_eq!(parsed.body, text);
    }

    #[test]
    fn horizontal_rule_alone_is_not_frontmatter() {
        // 第一行是 `---` 但后面没有第二个围栏 → 视为闭合失败。
        let text = "---\nlabel: x\n正文没有结束围栏";
        let result: Result<Parsed<Meta>, _> = parse(text);
        assert!(result.is_err());
    }

    #[test]
    fn leading_blank_lines_are_tolerated() {
        let text = "\n\n---\nlabel: 执行\n---\n正文";
        let parsed: Parsed<Meta> = parse(text).unwrap();
        assert_eq!(parsed.meta.unwrap().label, "执行");
        assert_eq!(parsed.body, "正文");
    }

    #[test]
    fn crlf_is_normalized() {
        let text = "---\r\nlabel: 调研\r\n---\r\n正文\r\n";
        let parsed: Parsed<Meta> = parse(text).unwrap();
        assert_eq!(parsed.meta.unwrap().label, "调研");
        assert_eq!(parsed.body, "正文\n");
    }

    #[test]
    fn invalid_yaml_reports_error() {
        let text = "---\nlabel: [unclosed\n---\n正文";
        let result: Result<Parsed<Meta>, _> = parse(text);
        assert!(result.is_err_and(|err| err.contains("frontmatter 解析失败")));
    }

    #[test]
    fn empty_body_is_allowed() {
        let text = "---\nlabel: 空\n---\n";
        let parsed: Parsed<Meta> = parse(text).unwrap();
        assert_eq!(parsed.meta.unwrap().label, "空");
        assert!(parsed.body.is_empty());
    }
}
