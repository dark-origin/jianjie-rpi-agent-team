//! 子 Agent 提示词的后置追加层。
//!
//! # 为什么需要
//!
//! 角色文件（`roles/<name>.md`）负责「这个角色是谁、怎么干活」，但有三件事
//! 不该由每个角色文件重复声明，因为它们对所有子 Agent 一致：
//!
//! 1. **它是子 Agent，不是主会话** —— 否则模型会以为能向用户提问。
//! 2. **不可交互** —— 子进程是 `-p` 一次性模式，问出去没人回答。
//! 3. **信息不足时先自查** —— 否则容易直接返回「请提供更多信息」。
//!
//! 早先这些内容散落在 8 个角色文件末尾，措辞还不统一（「超出你的能力」
//! vs「超出你的角色」）。集中到本模块后，只需维护一处。
//!
//! # 与 slim 的对应
//!
//! slim 的 `appendTaskRejectionInstruction` / `appendVisualReadInstruction`
//! 做的是同一件事：在角色提示词之后统一追加运行时约束。差别只是拼接位置
//! （slim 走 agent config，本扩展走 `--append-system-prompt`）。
//!
//! # 追加顺序
//!
//! ```text
//! 角色正文（<name>.md）
//!   → 子 Agent 身份与交互边界（无条件）
//!   → 条件性追加（按 frontmatter 的 tags 命中）
//! ```

/// 子 Agent 身份与交互边界。
///
/// 无条件追加到每个角色的提示词之后。
pub const SUBAGENT_CONTEXT: &str = "\
你是被另一个会话派发的子 Agent，运行在一次性模式下。

- 无法与用户直接交互，也不能向调用方提问。
- 信息不足时先自己查（读文件、跑只读命令）；查不到再在输出里说明缺什么。
- 任务超出你的角色或与约束冲突时，不做部分工作，说明原因后返回。";

/// 视觉类任务的补充说明。
///
/// 只对声明了 `vision` 标签的角色追加：读图需要视觉模型，且要说明
/// 无法辨认时不要猜测。
pub const VISION_HINT: &str = "\
涉及图片、截图或 PDF 时：直接读原文件，OCR 文本逐字照抄，不转述代码与报错；
模糊、截断或无法辨认的部分明确标注「不确定」，绝不猜测。";

/// 条件性追加规则：命中标签则追加对应文本。
///
/// 标签来自角色 frontmatter 的 `tags` 字段。未知标签被忽略——允许角色文件
/// 写自由标签而不报错，将来新增规则时不必回头改所有文件。
fn conditional_blocks(tags: &[String]) -> Vec<&'static str> {
    let mut blocks = Vec::new();
    if tags.iter().any(|t| t == "vision") {
        blocks.push(VISION_HINT);
    }
    blocks
}

/// 把统一上下文与条件性追加拼到角色正文之后。
///
/// `body` 为空或全空白时返回 `None`：没有角色提示词时不该凭空造一个，
/// 调用方会退化为「不传 `--append-system-prompt`」。
pub fn append_to(body: &str, tags: &[String]) -> Option<String> {
    let base = body.trim();
    if base.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(base.len() + 512);
    out.push_str(base);
    out.push_str("\n\n");
    out.push_str(SUBAGENT_CONTEXT);
    for block in conditional_blocks(tags) {
        out.push_str("\n\n");
        out.push_str(block);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    /// 空正文不产生提示词，避免调用方传一个只有追加层的东西。
    #[test]
    fn blank_body_yields_none() {
        assert!(append_to("", &[]).is_none());
        assert!(append_to("   \n\t ", &[]).is_none());
    }

    /// 正常正文必须保留原文并接上统一上下文。
    #[test]
    fn appends_context_after_body() {
        let out = append_to("你是 Worker。", &[]).expect("应有输出");
        assert!(out.starts_with("你是 Worker。"));
        assert!(out.contains(SUBAGENT_CONTEXT));
        // 正文与追加层之间应有空行分隔。
        assert!(out.contains("你是 Worker。\n\n"));
    }

    /// 追加层只出现一次，不能拼接两次（重复声明会让模型误判为两条规则）。
    #[test]
    fn context_appears_exactly_once() {
        let out = append_to("正文", &[]).expect("应有输出");
        assert_eq!(out.matches("你是被另一个会话派发的子 Agent").count(), 1);
    }

    /// `vision` 标签命中时追加视觉说明。
    #[test]
    fn vision_tag_adds_hint() {
        let with = append_to("正文", &tags(&["vision"])).expect("应有输出");
        assert!(with.contains(VISION_HINT));
        let without = append_to("正文", &tags(&["other"])).expect("应有输出");
        assert!(!without.contains(VISION_HINT));
    }

    /// 未知标签被忽略，不报错也不追加。
    #[test]
    fn unknown_tags_are_ignored() {
        let out = append_to("正文", &tags(&["bogus", "another"])).expect("应有输出");
        assert!(!out.contains(VISION_HINT));
        assert!(out.contains(SUBAGENT_CONTEXT));
    }

    /// 前导空白应被裁掉，避免提示词开头出现空行。
    #[test]
    fn leading_whitespace_is_trimmed() {
        let out = append_to("\n\n  正文  \n\n", &[]).expect("应有输出");
        assert!(out.starts_with("正文"), "开头不应有空行：{out:.40}");
    }
}
