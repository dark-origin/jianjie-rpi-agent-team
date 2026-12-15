//! 结构化日志：把插件内部关键流程写成 JSONL，便于事后定位。
//!
//! 目的：扩展与宿主 UI 之间没有直接通道，出问题时只能靠日志还原执行路径。
//! 本模块提供单一写入口 [`log`]，所有事件写进
//! `~/.rpi/agent/logs/jianjie-rpi-agent-team.jsonl`。
//!
//! # 为什么默认不写 stderr
//!
//! TUI 宿主会把扩展的 stderr 直接渲染到界面上（紧邻输入框）。早先每条日志都
//! 镜像一份 stderr，于是 `plugin.register` 这种启动必发的事件每次都会在界面
//! 上打断一行完整 JSON。因此常规事件**只进文件**，只有 [`log_error`] 与日志
//! 自身失败才写 stderr——那些是真出事、应当让人看见的。
//!
//! 设计约束：
//! - 日志失败绝不影响主流程（日志是观测面）。
//! - 不记录敏感内容：只记结构、计数、路径、错误摘要，不记提示词正文。
//! - 单行 JSON，追加写，便于 `tail` 与逐行 `jq`。

use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};

/// 日志文件名。
const LOG_FILE: &str = "jianjie-rpi-agent-team.jsonl";

/// stderr 前缀，便于与宿主自身的日志区分。
const STDERR_PREFIX: &str = "agent-team[log]";

/// 日志文件路径；无法解析 home 时返回 `None`。
pub fn log_path() -> Option<PathBuf> {
    crate::infra::paths::agent_home().map(|home| home.join("logs").join(LOG_FILE))
}

/// 当前毫秒时间戳，与既有插件日志格式保持一致。
fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// 组装单行 JSONL 记录。
///
/// 序列化失败返回 `None`（并在 stderr 留一条提示），绝不 panic。
fn record_line(event: &str, fields: Value) -> Option<String> {
    let mut record = Map::new();
    record.insert("ts".to_string(), json!(now_ms()));
    record.insert("pid".to_string(), json!(std::process::id()));
    record.insert("event".to_string(), json!(event));
    if let Value::Object(extra) = fields {
        for (key, value) in extra {
            record.insert(key, value);
        }
    }
    match serde_json::to_string(&Value::Object(record)) {
        Ok(line) => Some(line),
        Err(err) => {
            eprintln!("{STDERR_PREFIX}: 序列化失败（event={event}）：{err}");
            None
        }
    }
}

/// 追加写入日志文件。
///
/// 失败只写 stderr 提示，不影响调用方。
fn write_line(line: &str) {
    let Some(path) = log_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        if let Err(err) = std::fs::create_dir_all(parent) {
            eprintln!(
                "{STDERR_PREFIX}: 创建日志目录失败（dir={}）：{err}",
                parent.display()
            );
            return;
        }
    }
    match OpenOptions::new().create(true).append(true).open(&path) {
        Ok(mut file) => {
            if let Err(err) = writeln!(file, "{line}") {
                eprintln!(
                    "{STDERR_PREFIX}: 写入日志失败（path={}）：{err}",
                    path.display()
                );
            }
        }
        Err(err) => {
            eprintln!(
                "{STDERR_PREFIX}: 打开日志失败（path={}）：{err}",
                path.display()
            );
        }
    }
}

/// 写一条日志。
///
/// `event` 用点号分段（如 `catalog.inline`），`fields` 是附加字段。
/// 会自动补 `ts`、`event`、`pid`，并保证单行输出。
///
/// **常规事件只写文件，不写 stderr**：TUI 会把 stderr 渲染到界面上。
/// 需要让用户看到的错误走 [`log_error`]。
pub fn log(event: &str, fields: Value) {
    let Some(line) = record_line(event, fields) else {
        return;
    };
    write_line(&line);
}

/// 记录一次内部错误：写入文件，**并**写 stderr。
///
/// 与 [`log`] 的区别就在 stderr：错误是应当让人当场看见的，
/// 写在 TUI 里比埋在日志文件里更有用。
pub fn log_error(event: &str, message: &str) {
    let fields = json!({ "level": "error", "message": message });
    let Some(line) = record_line(event, fields) else {
        return;
    };
    eprintln!("{STDERR_PREFIX} [error] {line}");
    write_line(&line);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_path_ends_with_expected_file() {
        if let Some(path) = log_path() {
            assert!(path.ends_with(LOG_FILE));
            assert!(path.to_string_lossy().contains("logs"));
        }
    }

    #[test]
    fn log_does_not_panic_on_odd_fields() {
        // 空事件与非对象字段都不应 panic，仅做尽力记录。
        log("test.empty", json!({}));
        log("test.scalar", json!("not-an-object"));
    }

    /// 常规事件必须带上 `ts` / `pid` / `event`，并保持单行。
    #[test]
    fn record_line_is_single_line_json() {
        let line = record_line("tui.probe", json!({ "k": "v" })).expect("应能序列化");
        assert!(!line.contains('\n'), "记录必须是单行：{line}");
        let parsed: Value = serde_json::from_str(&line).expect("应是合法 JSON");
        assert_eq!(parsed["event"], "tui.probe");
        assert_eq!(parsed["k"], "v");
        assert!(parsed["ts"].as_u64().is_some());
        assert!(parsed["pid"].as_u64().is_some());
    }

    /// 字段里的换行不能破坏单行契约。
    #[test]
    fn record_line_escapes_embedded_newlines() {
        let line = record_line("x", json!({ "msg": "a\nb" })).expect("应能序列化");
        assert!(!line.contains('\n'), "换行应被转义：{line}");
    }
}
