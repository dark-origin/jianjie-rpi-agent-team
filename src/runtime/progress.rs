//! 进度上报：把每个子代理的实时状态渲染成宿主可显示的一行/多行文本。
//!
//! 宿主把工具调用的 `partial` 内容作为「tool-message-progress」实时渲染，
//! 这就是 rpi 侧等价的「TUI 侧栏状态」。因此这里不做 UI，只负责把状态
//! 说得准确、稳定、可读。
//!
//! # 为什么按角色折叠
//!
//! 并行上限可配到几十个节点，逐节点各占一行会把工具输出区撑爆，反而什
//! 么都看不清。因此默认按角色分组：每组先列运行中的条目，再列最近完成的
//! [`max_per_group`] 条，其余折叠成一行计数。被折叠的只是展示，状态本身
//! 一条不丢——最终结果表里仍然是全量。

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Instant;

/// 单个子代理的展示状态。
#[derive(Clone)]
pub struct Entry {
    /// 展示名，通常是 `<role>#<node>`。
    pub label: String,
    /// 角色名，用于分组；从 `label` 的 `#` 前段取得。
    pub role: String,
    /// `queued` / `running` / `done` / `failed` / `skipped`。
    pub state: &'static str,
    /// 结果摘要或失败原因。
    pub note: String,
}

impl Entry {
    fn new(label: String, state: &'static str) -> Self {
        let role = label
            .split_once('#')
            .map(|(role, _)| role.to_string())
            .unwrap_or_else(|| label.clone());
        Self {
            label,
            role,
            state,
            note: String::new(),
        }
    }

    fn mark(&self) -> &'static str {
        match self.state {
            "running" => "▶",
            "done" => "✔",
            "failed" => "✘",
            "skipped" => "⊘",
            _ => "·",
        }
    }
}

/// 一次工具调用内的状态板。
pub struct Board {
    title: String,
    entries: Mutex<Vec<Entry>>,
    started: Instant,
    /// 每组最多展示的条目数，超出折叠成计数。
    group_limit: usize,
    /// 版本号，避免内容未变时重复推送 partial。
    version: AtomicU64,
    pushed: AtomicU64,
}

impl Board {
    pub fn new(title: impl Into<String>) -> Self {
        Self::with_group_limit(title, 3)
    }

    /// 指定每组展示上限，便于按配置调整。
    pub fn with_group_limit(title: impl Into<String>, group_limit: usize) -> Self {
        Self {
            title: title.into(),
            entries: Mutex::new(Vec::new()),
            started: Instant::now(),
            group_limit: group_limit.max(1),
            version: AtomicU64::new(1),
            pushed: AtomicU64::new(0),
        }
    }

    /// 登记一批待执行项（初始为 queued）。
    pub fn declare(&self, labels: impl IntoIterator<Item = String>) {
        let mut entries = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        entries.clear();
        for label in labels {
            entries.push(Entry::new(label, "queued"));
        }
        self.bump();
    }

    /// 更新单个条目的状态。
    pub fn update(&self, label: &str, state: &'static str, note: impl Into<String>) {
        let mut entries = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        let note = note.into();
        if let Some(entry) = entries.iter_mut().find(|e| e.label == label) {
            entry.state = state;
            if !note.is_empty() {
                entry.note = note;
            }
        } else {
            let mut entry = Entry::new(label.to_string(), state);
            entry.note = note;
            entries.push(entry);
        }
        self.bump();
    }

    fn bump(&self) {
        self.version.fetch_add(1, Ordering::SeqCst);
    }

    /// 渲染完整进度文本：汇总行 + 按角色分组的折叠视图。
    pub fn render(&self) -> String {
        let entries = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        let elapsed = self.started.elapsed().as_secs();
        let running = entries.iter().filter(|e| e.state == "running").count();
        let done = entries.iter().filter(|e| e.state == "done").count();
        let failed = entries.iter().filter(|e| e.state == "failed").count();
        let queued = entries.iter().filter(|e| e.state == "queued").count();

        let mut out = format!(
            "{} · {}s · 运行 {running} / 完成 {done} / 失败 {failed} / 排队 {queued}\n",
            self.title, elapsed
        );

        // 按角色分组，角色名有序，避免每次渲染顺序跳动。
        let mut groups: BTreeMap<&str, Vec<&Entry>> = BTreeMap::new();
        for entry in entries.iter() {
            groups.entry(entry.role.as_str()).or_default().push(entry);
        }

        for (role, members) in groups {
            let running = members.iter().filter(|e| e.state == "running").count();
            let failed = members.iter().filter(|e| e.state == "failed").count();
            let done = members.iter().filter(|e| e.state == "done").count();
            let total = members.len();
            out.push_str(&format!(
                "\n[{role}] {total} 个 · 运行 {running} / 完成 {done} / 失败 {failed}\n"
            ));

            // 先列未完成项（运行中优先），再列已结束项，保证「正在干什么」总在最前。
            let mut shown = 0usize;
            for entry in members.iter().filter(|e| e.state == "running") {
                if shown >= self.group_limit {
                    break;
                }
                out.push_str(&line_of(entry));
                shown += 1;
            }
            for entry in members
                .iter()
                .filter(|e| e.state != "running" && e.state != "queued")
            {
                if shown >= self.group_limit {
                    break;
                }
                out.push_str(&line_of(entry));
                shown += 1;
            }
            let hidden = total.saturating_sub(shown);
            if hidden > 0 {
                out.push_str(&format!("  … 另有 {hidden} 个已折叠\n"));
            }
        }
        out
    }

    /// 仅在内容更新后推送一次，避免每帧重复 partial。
    pub fn take_if_changed(&self) -> Option<String> {
        let current = self.version.load(Ordering::SeqCst);
        if self.pushed.swap(current, Ordering::SeqCst) == current {
            None
        } else {
            Some(self.render())
        }
    }
}

/// 渲染单行条目。
fn line_of(entry: &Entry) -> String {
    if entry.note.is_empty() {
        format!("{} {} — {}\n", entry.mark(), entry.label, entry.state)
    } else {
        format!(
            "{} {} — {} · {}\n",
            entry.mark(),
            entry.label,
            entry.state,
            entry.note
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_counts_and_marks() {
        let board = Board::new("dispatch");
        board.declare(vec!["coder#a".to_string(), "reviewer#b".to_string()]);
        board.update("coder#a", "running", "");
        board.update("reviewer#b", "failed", "验收失败");
        let text = board.render();
        assert!(text.contains("运行 1"));
        assert!(text.contains("失败 1"));
        assert!(text.contains("coding") || text.contains("coder#a"));
        assert!(text.contains("验收失败"));
    }

    #[test]
    fn unchanged_board_is_not_repushed() {
        let board = Board::new("task");
        board.declare(vec!["solo".to_string()]);
        assert!(board.take_if_changed().is_some());
        assert!(board.take_if_changed().is_none());
        board.update("solo", "done", "ok");
        assert!(board.take_if_changed().is_some());
    }

    /// 同角色条目超出展示上限时必须折叠，否则几十个并行会把输出区撑爆。
    #[test]
    fn same_role_entries_fold_beyond_limit() {
        let board = Board::with_group_limit("dispatch", 2);
        board.declare((0..10).map(|i| format!("coder#n{i}")));
        for i in 0..10 {
            board.update(&format!("coder#n{i}"), "done", "ok");
        }
        let text = board.render();
        assert!(text.contains("[coder] 10 个"), "缺少分组汇总：{text}");
        assert!(text.contains("另有 8 个已折叠"), "未折叠：{text}");
        // 展示的行数不得超过上限。
        assert_eq!(text.matches("✔ coder#").count(), 2);
    }

    /// 不同角色必须分组，且顺序稳定（BTreeMap 保证）。
    #[test]
    fn roles_are_grouped_stably() {
        let board = Board::new("dispatch");
        board.declare(vec!["reviewer#r1".to_string(), "coder#c1".to_string()]);
        board.update("reviewer#r1", "running", "");
        board.update("coder#c1", "running", "");
        let text = board.render();
        let coder = text.find("[coder]").expect("缺 coder 组");
        let reviewer = text.find("[reviewer]").expect("缺 reviewer 组");
        assert!(coder < reviewer, "分组顺序应稳定递增：{text}");
    }

    #[test]
    fn running_entries_are_listed_before_finished() {
        let board = Board::with_group_limit("dispatch", 2);
        board.declare(vec![
            "coder#done1".to_string(),
            "coder#run1".to_string(),
            "coder#run2".to_string(),
        ]);
        board.update("coder#done1", "done", "ok");
        board.update("coder#run1", "running", "");
        board.update("coder#run2", "running", "");
        let text = board.render();
        // 上限 2 时，两个运行中的必须优先占位，完成项被折叠。
        assert!(text.contains("▶ coder#run1"));
        assert!(text.contains("▶ coder#run2"));
        assert!(text.contains("另有 1 个已折叠"));
    }
}
