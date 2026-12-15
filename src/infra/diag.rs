//! 结构化日志：把插件内部关键流程写成 JSONL，便于事后定位。
//!
//! 目的：扩展与宿主 UI 之间没有直接通道，出问题时只能靠日志还原执行路径。
//! 本模块提供单一写入口 [`log`]，所有事件写进
//! `~/.rpi/agent/logs/jianjie-rpi-agent-team.jsonl`，同时镜像到 stderr
//! （rpi 宿主会把扩展的 stderr 收进自己的日志）。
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

/// 写一条日志。
///
/// `event` 用点号分段（如 `catalog.inline`），`fields` 是附加字段。
/// 会自动补 `ts`、`event`、`pid`，并保证单行输出。
pub fn log(event: &str, fields: Value) {
    let mut record = Map::new();
    record.insert("ts".to_string(), json!(now_ms()));
    record.insert("pid".to_string(), json!(std::process::id()));
    record.insert("event".to_string(), json!(event));
    if let Value::Object(extra) = fields {
        for (key, value) in extra {
            record.insert(key, value);
        }
    }
    let line = match serde_json::to_string(&Value::Object(record)) {
        Ok(line) => line,
        Err(err) => {
            eprintln!("agent-team[log]: 序列化失败（event={event}）：{err}");
            return;
        }
    };

    // stderr 镜像：宿主日志可见，便于与本文件对时。
    eprintln!("agent-team[log] {line}");

    let Some(path) = log_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        if let Err(err) = std::fs::create_dir_all(parent) {
            eprintln!(
                "agent-team[log]: 创建日志目录失败（dir={}）：{err}",
                parent.display()
            );
            return;
        }
    }
    match OpenOptions::new().create(true).append(true).open(&path) {
        Ok(mut file) => {
            if let Err(err) = writeln!(file, "{line}") {
                eprintln!(
                    "agent-team[log]: 写入日志失败（path={}）：{err}",
                    path.display()
                );
            }
        }
        Err(err) => {
            eprintln!(
                "agent-team[log]: 打开日志失败（path={}）：{err}",
                path.display()
            );
        }
    }
}

/// 记录一次内部错误：带上事件名与错误文本。
pub fn log_error(event: &str, message: &str) {
    log(event, json!({ "level": "error", "message": message }));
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
}
