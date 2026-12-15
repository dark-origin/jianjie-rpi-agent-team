//! 节点验收：`expect_file` 与 `verify`。
//!
//! 子进程正常退出（含达到轮数上限后退出）**不等于**任务完成，因此验收必须由
//! 代码判定，而不是写进提示词让模型自觉。

use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const POLL_SLICE: Duration = Duration::from_millis(50);
const MAX_VERIFY_OUTPUT: usize = 8_000;

/// 验收结果。
pub enum Verdict {
    Pass,
    Fail(String),
}

/// 依次执行 `expect_file` 与 `verify`；未声明的项跳过。
pub fn check(
    expect_file: Option<&str>,
    verify: Option<&str>,
    cwd: Option<&Path>,
    timeout_seconds: u64,
    cancelled: &Arc<AtomicBool>,
) -> Verdict {
    if let Some(path) = expect_file {
        let resolved = match cwd {
            Some(base) => base.join(path),
            None => std::path::PathBuf::from(path),
        };
        if !resolved.exists() {
            return Verdict::Fail(format!(
                "验收失败：expectFile 不存在 `{}`",
                resolved.display()
            ));
        }
    }
    if let Some(command) = verify {
        if cancelled.load(Ordering::SeqCst) {
            return Verdict::Fail("验收前调用已取消".to_string());
        }
        return run_verify(command, cwd, timeout_seconds);
    }
    Verdict::Pass
}

fn run_verify(command: &str, cwd: Option<&Path>, timeout_seconds: u64) -> Verdict {
    let mut builder = shell_command(command);
    builder
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(cwd) = cwd {
        builder.current_dir(cwd);
    }
    let mut child = match builder.spawn() {
        Ok(child) => child,
        Err(err) => return Verdict::Fail(format!("验收命令启动失败: {err}")),
    };
    // 验收命令也可能派生子进程（如 `make test`），超时需连整树回收。
    let tree = crate::domain::proctree::ProcessTree::attach(&child);
    let deadline = Instant::now() + Duration::from_secs(timeout_seconds);
    loop {
        if Instant::now() >= deadline {
            tree.kill();
            let _ = child.kill();
            let _ = child.wait();
            return Verdict::Fail(format!("验收命令超过 {timeout_seconds}s 未完成"));
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                let output = child
                    .wait_with_output()
                    .map(|o| o.stdout)
                    .unwrap_or_default();
                let text = String::from_utf8_lossy(&output).into_owned();
                let text = truncate(&text, MAX_VERIFY_OUTPUT);
                if status.success() {
                    return Verdict::Pass;
                }
                return Verdict::Fail(format!(
                    "验收命令退出码 {:?}: {}",
                    status.code(),
                    text.trim()
                ));
            }
            Ok(None) => std::thread::sleep(POLL_SLICE),
            Err(err) => return Verdict::Fail(format!("验收命令等待失败: {err}")),
        }
    }
}

/// 按平台构造 shell 调用，保持引号内路径完整。
///
/// Windows 用 `/D /S /C "<脚本>"`：`/S` 剔除最外层引号并保留内部引号，
/// 带空格的路径（如 `C:\Program Files\...`）才不会断在空格处。
#[cfg(windows)]
fn shell_command(command: &str) -> Command {
    use std::os::windows::process::CommandExt;
    let mut cmd = Command::new("cmd.exe");
    cmd.args(["/D", "/S", "/C"])
        .raw_arg(format!("\"{command}\""));
    cmd
}

#[cfg(not(windows))]
fn shell_command(command: &str) -> Command {
    let mut cmd = Command::new("sh");
    cmd.arg("-c").arg(command);
    cmd
}

fn truncate(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_string();
    }
    let mut end = limit;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…[截断]", &text[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn not_cancelled() -> Arc<AtomicBool> {
        Arc::new(AtomicBool::new(false))
    }

    #[test]
    fn missing_expect_file_fails() {
        let verdict = check(
            Some("definitely-not-here-12345.txt"),
            None,
            None,
            10,
            &not_cancelled(),
        );
        assert!(matches!(verdict, Verdict::Fail(_)));
    }

    #[test]
    fn existing_expect_file_passes() {
        let dir = std::env::temp_dir();
        let name = format!("agent-team-expect-{}.txt", std::process::id());
        let path = dir.join(&name);
        std::fs::write(&path, b"ok").unwrap();
        let verdict = check(Some(&name), None, Some(&dir), 10, &not_cancelled());
        let _ = std::fs::remove_file(&path);
        assert!(matches!(verdict, Verdict::Pass));
    }

    #[test]
    fn no_acceptance_declared_passes() {
        assert!(matches!(
            check(None, None, None, 10, &not_cancelled()),
            Verdict::Pass
        ));
    }

    #[cfg(unix)]
    #[test]
    fn failing_verify_command_fails() {
        let verdict = check(None, Some("exit 3"), None, 10, &not_cancelled());
        assert!(matches!(verdict, Verdict::Fail(_)));
    }

    #[cfg(unix)]
    #[test]
    fn passing_verify_command_passes() {
        let verdict = check(None, Some("true"), None, 10, &not_cancelled());
        assert!(matches!(verdict, Verdict::Pass));
    }
}
