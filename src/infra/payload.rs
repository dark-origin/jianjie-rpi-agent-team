//! 工具结果 JSON 构造。
//!
//! 所有工具返回值都经这里，统一注入 `details.markdown = true`，让 TUI 用
//! markdown 组件渲染正文，而不是把 `| a | b |` 与 `###` 当纯文本打印。
//!
//! # 为什么在 infra 层
//!
//! 它只做 JSON 形状拼装，零业务依赖。`domain::mode::tools` 与 `tools` 都
//! 需要它，放在 infra 才能让两侧同向依赖，避免 `domain → tools` 的反向引用。
//!
//! # 一条硬约束
//!
//! **绝不能在结果串尾部追加任何非 JSON 内容。** 历史上有过 `inline_block`
//! 把清单 JSON 拼在结果后面，导致宿主解析失败、表现为「工具成功但内容为空」。

use serde_json::{json, Value};

/// 注入 `markdown: true` 并组装 `AgentToolResult` JSON。
///
/// `details` 非对象时（含 `Null`）替换为只含开关的对象，避免丢弃标记。
pub fn payload(text: String, details: Value) -> String {
    let details = match details {
        Value::Object(mut map) => {
            map.insert("markdown".to_string(), Value::Bool(true));
            Value::Object(map)
        }
        _ => json!({ "markdown": true }),
    };
    json!({ "content": [{ "text": text }], "details": details }).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 回归：正文必须带 markdown 标记，否则表格退化为纯文本。
    #[test]
    fn marks_body_as_markdown() {
        let encoded = payload("| a | b |".to_string(), json!({ "k": 1 }));
        let parsed: Value = serde_json::from_str(&encoded).unwrap();
        assert_eq!(parsed["details"]["markdown"], Value::Bool(true));
        assert_eq!(parsed["details"]["k"], 1, "原有字段不应被覆盖");
    }

    /// 非对象 `details` 也不能丢标记。
    #[test]
    fn keeps_flag_for_non_object_details() {
        for details in [Value::Null, json!([]), json!("x")] {
            let parsed: Value = serde_json::from_str(&payload("x".to_string(), details)).unwrap();
            assert_eq!(parsed["details"]["markdown"], Value::Bool(true));
        }
    }

    /// 结果是**单个完整 JSON**：尾部不得有多余内容。
    #[test]
    fn result_is_pure_json() {
        let encoded = payload("# 标题".to_string(), json!({}));
        let parsed: Value = serde_json::from_str(&encoded)
            .unwrap_or_else(|err| panic!("不是合法 JSON：{err}\n{encoded}"));
        assert!(parsed["content"].is_array());
    }
}
