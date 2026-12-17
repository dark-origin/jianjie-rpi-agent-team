//! 子进程启动与收集。
//!
//! 相比 `rpi-orchestrator`，这里多传两个参数，正是「按角色固化」的落点：
//!
//! ```text
//! --append-system-prompt <角色提示词>   角色人设常驻
//! --tools <白名单>                      角色工具隔离
//! ```
//!
//! 任务走 stdin（`rpi -p` 会把下一个非 flag token 当 prompt，任务以 `-` 开头
//! 会被误解析为 flag）。

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// 递归守卫：子代理不得再编排。
pub fn excluded_tools() -> String {
    crate::domain::naming::excluded_tools()
}

/// 回填编排层前的输出上限。
pub const MAX_OUTPUT_BYTES: usize = 40_000;

/// 宿主已实现的轮数硬上限环境变量。
pub const MAX_TURNS_ENV: &str = "RPI_MAX_TURNS_PER_RUN";

/// 标记子进程身份，避免角色指南递归注入。
pub const SUBAGENT_ENV: &str = "RPI_AGENT_TEAM_SUBAGENT";

const POLL_SLICE: Duration = Duration::from_millis(100);

/// 一次子进程调用的全部参数。
pub struct Launch<'a> {
    /// 角色名，仅用于报告与告警文案。
    pub role: &'a str,
    /// 任务正文，走 stdin。
    pub task: &'a str,
    /// 角色提示词（已合并基础 + 追加），走 `--append-system-prompt`。
    pub prompt: Option<&'a str>,
    /// 模型 provider。
    pub provider: Option<&'a str>,
    /// 模型 id。
    pub model: Option<&'a str>,
    /// 工具白名单。
    pub tools: Option<&'a str>,
    /// 轮数上限。
    pub max_turns: u64,
    /// 墙钟超时（秒）。
    pub timeout_seconds: u64,
    /// 工作目录。
    pub cwd: Option<&'a Path>,
}

/// 构造子进程命令；与 `run` 分离以便单测不真正启动进程。
pub fn child_command(exe: &Path, launch: &Launch<'_>) -> Command {
    let mut command = Command::new(exe);
    command
        .arg("-p")
        // 一次性 worker 无会话可续，也避免在父会话目录留下会话文件。
        .arg("--no-session")
        // 递归守卫。
        .arg("--exclude-tools")
        .arg(excluded_tools());

    if let Some(prompt) = launch.prompt.filter(|p| !p.trim().is_empty()) {
        command.arg("--append-system-prompt").arg(prompt);
    }
    if let Some(tools) = launch.tools.filter(|t| !t.trim().is_empty()) {
        command.arg("--tools").arg(tools);
    }
    if let Some(provider) = launch.provider.filter(|p| !p.is_empty()) {
        command.arg("--provider").arg(provider);
    }
    if let Some(model) = launch.model.filter(|m| !m.is_empty()) {
        command.arg("--model").arg(model);
    }

    command
        .env(MAX_TURNS_ENV, launch.max_turns.to_string())
        .env(SUBAGENT_ENV, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    if let Some(cwd) = launch.cwd {
        command.current_dir(cwd);
    }
    // 把子进程放进独立进程组 / Job，取消时才能连孙进程一起回收。
    crate::domain::proctree::isolate_kill_tree(&mut command);
    command
}

/// 一次调用的结果。
pub struct Outcome {
    /// 子进程最终文本输出（已截断）。
    pub text: String,
    /// 是否检测到轮数上限（输出里带 host 的预算文案）。
    pub turn_limited: bool,
}

/// 运行一次角色化子进程。
/// 运行一次角色化子进程。
pub fn run(launch: &Launch<'_>, cancelled: &Arc<AtomicBool>) -> Result<Outcome, String> {
    run_with_progress::<fn(&str)>(launch, cancelled, None)
}

/// 带进度回调的运行：子进程每产出字节就回调一次，供调用方刷新状态板。
///
/// 回调在读取线程里同步执行，必须廉价且不能阻塞——它跑在热路径上。
pub fn run_with_progress<F>(
    launch: &Launch<'_>,
    cancelled: &Arc<AtomicBool>,
    on_output: Option<F>,
) -> Result<Outcome, String>
where
    F: Fn(&str) + Send + 'static,
{
    let exe =
        std::env::current_exe().map_err(|err| format!("无法解析 rpi 可执行文件路径: {err}"))?;
    run_with_exe_inner(&exe, launch, cancelled, on_output)
}

/// 指定可执行文件的版本（测试用）。
pub fn run_with_exe(
    exe: &Path,
    launch: &Launch<'_>,
    cancelled: &Arc<AtomicBool>,
) -> Result<Outcome, String> {
    run_with_exe_inner::<fn(&str)>(exe, launch, cancelled, None)
}

fn run_with_exe_inner<F>(
    exe: &Path,
    launch: &Launch<'_>,
    cancelled: &Arc<AtomicBool>,
    on_output: Option<F>,
) -> Result<Outcome, String>
where
    F: Fn(&str) + Send + 'static,
{
    check_cancelled(cancelled)?;
    let mut command = child_command(exe, launch);
    let mut child = command
        .spawn()
        .map_err(|err| format!("启动角色 `{}` 失败: {err}", launch.role))?;
    // 启动后立即挂接进程树，避免子进程抢先派生后代后漏杀。
    let tree = crate::domain::proctree::ProcessTree::attach(&child);

    let deadline = Instant::now() + Duration::from_secs(launch.timeout_seconds);
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let out_reader = stdout.map(|r| spawn_reader_streaming(r, on_output));
    let err_reader = stderr.map(|r| spawn_reader_streaming::<_, fn(&str)>(r, None));
    let input = write_stdin(child.stdin.take(), launch.task);

    let result = loop {
        if cancelled.load(Ordering::SeqCst) {
            kill_child(&mut child, &tree);
            break Err(format!("角色 `{}` 已取消", launch.role));
        }
        if Instant::now() >= deadline {
            kill_child(&mut child, &tree);
            break Err(format!(
                "角色 `{}` 超过 {}s 未完成，已终止",
                launch.role, launch.timeout_seconds
            ));
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                let text = out_reader.and_then(|r| r.join().ok()).unwrap_or_default();
                let err_text = err_reader.and_then(|r| r.join().ok()).unwrap_or_default();
                let mut combined = text;
                if !status.success() && !err_text.trim().is_empty() {
                    combined.push_str("\n[stderr]\n");
                    combined.push_str(err_text.trim_end());
                }
                let combined = truncate_output(combined);
                if !status.success() {
                    break Err(format!(
                        "角色 `{}` 退出码 {:?}: {}",
                        launch.role,
                        status.code(),
                        combined.trim()
                    ));
                }
                break Ok(Outcome {
                    turn_limited: looks_turn_limited(&combined),
                    text: if combined.trim().is_empty() {
                        "[子进程正常退出但未产出最终文本]".to_string()
                    } else {
                        combined
                    },
                });
            }
            Ok(None) => std::thread::sleep(POLL_SLICE),
            Err(err) => {
                kill_child(&mut child, &tree);
                break Err(format!("等待角色 `{}` 失败: {err}", launch.role));
            }
        }
    };

    drop(input);
    result
}

fn check_cancelled(cancelled: &Arc<AtomicBool>) -> Result<(), String> {
    if cancelled.load(Ordering::SeqCst) {
        Err("调用已取消".to_string())
    } else {
        Ok(())
    }
}

/// 终止子进程及其整棵后代树。
///
/// 先按进程组 / Job 整树终止，再回收直接子进程。仅 `child.kill()` 会漏杀
/// 子代理派生的孙进程（如 `npm run build` 的子进程），它们会继续持有文件锁。
fn kill_child(child: &mut Child, tree: &crate::domain::proctree::ProcessTree) {
    tree.kill();
    let _ = child.kill();
    let _ = child.wait();
}

/// 子进程输出里出现宿主预算文案时视为触顶，提示调用方复核验收。
fn looks_turn_limited(text: &str) -> bool {
    let lowered = text.to_ascii_lowercase();
    lowered.contains("max_turns_per_run")
        || lowered.contains("turn limit")
        || lowered.contains("reached the turn")
}

/// 在字符边界截断并加标记。
pub fn truncate_output(mut text: String) -> String {
    const MARKER: &str = "\n[角色输出已截断]";
    if text.len() <= MAX_OUTPUT_BYTES {
        return text;
    }
    let mut end = MAX_OUTPUT_BYTES;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    text.push_str(MARKER);
    text
}

struct Reader(Option<std::thread::JoinHandle<String>>);

impl Reader {
    fn join(self) -> std::io::Result<String> {
        match self.0 {
            Some(handle) => handle
                .join()
                .map_err(|_| std::io::Error::other("读取子进程输出失败")),
            None => Ok(String::new()),
        }
    }
}

/// 带进度回调的读取器：每读到一块就回调一次，同时照常累积完整输出。
///
/// 回调拿到的是一整块原始文本，可能含多行或半行。调用方负责提取「最后
/// 一行有效内容」之类的高层语义——本层只保证「有字节到达就通知」。
///
/// 这是让 TUI 看到子 Agent 过程的关键：没有它在，父进程只能等子进程退出
/// 才拿到输出，整个执行期间界面上不会有任何新信息。
fn spawn_reader_streaming<R, F>(mut reader: R, on_chunk: Option<F>) -> Reader
where
    R: Read + Send + 'static,
    F: Fn(&str) + Send + 'static,
{
    Reader(Some(std::thread::spawn(move || {
        let mut output = Vec::new();
        let mut buf = [0u8; 8192];
        let mut truncated = false;
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(count) => {
                    let chunk = &buf[..count];
                    if let Some(cb) = on_chunk.as_ref() {
                        // 只把可解码的部分交给回调；跨块的多字节字符可能在
                        // 边界处被截断，用 lossy 处理，避免读线程 panic。
                        cb(&String::from_utf8_lossy(chunk));
                    }
                    if output.len() < MAX_OUTPUT_BYTES {
                        let keep = count.min(MAX_OUTPUT_BYTES - output.len());
                        output.extend_from_slice(&buf[..keep]);
                        truncated |= keep < count;
                    } else {
                        truncated = true;
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
        let mut text = String::from_utf8_lossy(&output).into_owned();
        if truncated {
            text.push_str("\n[输出已截断]");
        }
        text
    })))
}
fn write_stdin(
    stdin: Option<std::process::ChildStdin>,
    task: &str,
) -> Option<std::thread::JoinHandle<()>> {
    let mut stdin = stdin?;
    let task = task.to_string();
    Some(std::thread::spawn(move || {
        let _ = stdin.write_all(task.as_bytes());
        let _ = stdin.flush();
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn launch<'a>(prompt: Option<&'a str>, tools: Option<&'a str>) -> Launch<'a> {
        Launch {
            role: "coder",
            task: "do the thing",
            prompt,
            provider: Some("p"),
            model: Some("m"),
            tools,
            max_turns: 6,
            timeout_seconds: 60,
            cwd: None,
        }
    }

    #[test]
    fn role_prompt_and_tools_reach_the_child_argv() {
        let command = child_command(
            Path::new("rpi"),
            &launch(Some("you are coder"), Some("read,bash")),
        );
        let args: Vec<String> = command
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(args.contains(&"--append-system-prompt".to_string()));
        assert!(args.contains(&"you are coder".to_string()));
        assert!(args.contains(&"--tools".to_string()));
        assert!(args.contains(&"read,bash".to_string()));
    }

    #[test]
    fn missing_prompt_and_tools_are_omitted() {
        let command = child_command(Path::new("rpi"), &launch(None, Some("   ")));
        let args: Vec<String> = command
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(!args.contains(&"--append-system-prompt".to_string()));
        assert!(!args.contains(&"--tools".to_string()));
    }

    #[test]
    fn recursion_guard_and_turn_budget_are_always_set() {
        let command = child_command(Path::new("rpi"), &launch(None, None));
        let args: Vec<String> = command
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let index = args.iter().position(|a| a == "--exclude-tools").unwrap();
        assert_eq!(args[index + 1], excluded_tools());
        let env: Vec<_> = command
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|v| v.to_string_lossy().into_owned()),
                )
            })
            .collect();
        assert!(env.contains(&(MAX_TURNS_ENV.to_string(), Some("6".to_string()))));
        assert!(env.contains(&(SUBAGENT_ENV.to_string(), Some("1".to_string()))));
    }

    #[test]
    fn truncate_keeps_char_boundaries() {
        let long = "角".repeat(MAX_OUTPUT_BYTES);
        let out = truncate_output(long);
        assert!(out.is_char_boundary(0));
        assert!(out.contains("[角色输出已截断]"));
        assert!(out.len() <= MAX_OUTPUT_BYTES + 64);
    }

    #[test]
    fn short_output_is_untouched() {
        assert_eq!(truncate_output("ok".into()), "ok");
    }
}
