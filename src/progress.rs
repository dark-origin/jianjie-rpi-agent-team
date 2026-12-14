//! 进度上报：把每个子代理的实时状态渲染成宿主可显示的一行/多行文本。
//!
//! 宿主把工具调用的 `partial` 内容作为「tool-message-progress」实时渲染，
//! 这就是 rpi 侧等价的「TUI 侧栏状态」。因此这里不做 UI，只负责把状态
//! 说得准确、稳定、可读。

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Instant;

/// 单个子代理的展示状态。
#[derive(Clone)]
pub struct Entry {
    /// 展示名，通常是 `<role>#<node>` 或 `<role>`。
    pub label: String,
    /// `queued` / `running` / `done` / `failed` / `skipped`。
    pub state: &'static str,
    /// 结果摘要或失败原因。
    pub note: String,
}

/// 一次工具调用内的状态板。
pub struct Board {
    title: String,
    entries: Mutex<Vec<Entry>>,
    started: Instant,
    /// 版本号，避免内容未变时重复推送 partial。
    version: AtomicU64,
    pushed: AtomicU64,
}

impl Board {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            entries: Mutex::new(Vec::new()),
            started: Instant::now(),
            version: AtomicU64::new(1),
            pushed: AtomicU64::new(0),
        }
    }

    /// 登记一批待执行项（初始为 queued）。
    pub fn declare(&self, labels: impl IntoIterator<Item = String>) {
        let mut entries = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        entries.clear();
        for label in labels {
            entries.push(Entry {
                label,
                state: "queued",
                note: String::new(),
            });
        }
        self.bump();
    }

    /// 更新单个条目的状态。
    pub fn update(&self, label: &str, state: &'static str, note: impl Into<String>) {
        let mut entries = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(entry) = entries.iter_mut().find(|e| e.label == label) {
            entry.state = state;
            let note = note.into();
            if !note.is_empty() {
                entry.note = note;
            }
        } else {
            entries.push(Entry {
                label: label.to_string(),
                state,
                note: note.into(),
            });
        }
        self.bump();
    }

    fn bump(&self) {
        self.version.fetch_add(1, Ordering::SeqCst);
    }

    /// 渲染完整进度文本。
    pub fn render(&self) -> String {
        let entries = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        let mut out = String::new();
        let elapsed = self.started.elapsed().as_secs();
        let running = entries.iter().filter(|e| e.state == "running").count();
        let done = entries.iter().filter(|e| e.state == "done").count();
        let failed = entries.iter().filter(|e| e.state == "failed").count();
        out.push_str(&format!(
            "{} · {}s · 运行 {running} / 完成 {done} / 失败 {failed}\n",
            self.title, elapsed
        ));
        for entry in entries.iter() {
            let mark = match entry.state {
                "running" => "▶",
                "done" => "✔",
                "failed" => "✘",
                "skipped" => "⊘",
                _ => "·",
            };
            if entry.note.is_empty() {
                out.push_str(&format!("{mark} {} — {}\n", entry.label, entry.state));
            } else {
                out.push_str(&format!(
                    "{mark} {} — {} · {}\n",
                    entry.label, entry.state, entry.note
                ));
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
        assert!(text.contains("coder#a"));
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
}
