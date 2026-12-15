//! rpi 扩展入口。
//!
//! 提供两层能力：
//!
//! 1. **主 Agent 角色切换**（`/role` 命令 + `agent_switch` 工具）——同 `rpi-plan-mode`
//!    的做法：改系统提示词、换工具集、可选换模型，状态存进会话分支。
//! 2. **Sub Agent 派发**（`agent_task` / `agent_plan` / `agent_dispatch` / `agent_roles`）——
//!    起子进程执行，每个子进程带自己的提示词、模型与工具白名单。

mod abi;
mod config;
mod frontmatter;
mod graph;
mod host;
mod mode_config;
mod mode_state;
mod mode_tools;
mod progress;
mod roles;
mod runtime;
mod spawn;
mod tool_schema;
mod tools;
mod verify;

use std::ffi::c_void;

use rpi_plugin_sdk::callbacks::{free_string, Output};
use rpi_plugin_sdk::{
    EventTag, PluginApi, StableToolSchema, StepHandle, StepResult, StbString, StbStringRef,
    ToolExecuteFn, ToolPartialCb, ToolPollFn,
};

use host::Host;
use runtime::Slot;

/// 工具名，与 `executors()` 顺序一一对应。
const TOOL_NAMES: [&str; 7] = [
    "agent_task",
    "agent_plan",
    "agent_dispatch",
    "agent_roles",
    "mode_switch",
    "mode_current",
    "mode_submit",
];

/// 进程级的宿主通道（每个注册一份即可；切换角色只需要它）。
static HOST: std::sync::Mutex<Option<Host>> = std::sync::Mutex::new(None);

fn install_host(api: &PluginApi) {
    let host = Host::new(api);
    *HOST.lock().unwrap_or_else(|p| p.into_inner()) = Some(host);
}

fn host() -> Option<Host> {
    *HOST.lock().unwrap_or_else(|p| p.into_inner())
}

/// 从注入上下文取会话 id。
fn session_of(params: &serde_json::Value) -> String {
    tools::session_of(params).unwrap_or_else(|| "__default__".to_string())
}

fn schema_for(name: &str) -> StableToolSchema {
    StableToolSchema {
        name: StbString::from_string(name.to_string()),
        description: StbString::from_string(tool_schema::tool_description(name).to_string()),
        parameters: StbString::from_string(tool_schema::tool_schema(name).to_string()),
    }
}

/// 统一启动逻辑：登记句柄 + 后台线程。
fn start(
    name: &'static str,
    params: StbString,
    free_params: Option<rpi_plugin_sdk::FreeStringFn>,
) -> StepHandle {
    let value = abi::parse_params(params, free_params);
    let (handle, slot) = runtime::spawn_slot();
    let worker: std::sync::Arc<Slot> = slot;
    std::thread::spawn(move || {
        let outcome = match name {
            "agent_task" => tools::run_task(&value, &worker),
            "agent_plan" => tools::run_plan(&value),
            "agent_dispatch" => tools::run_dispatch(&value, &worker),
            "agent_roles" => tools::run_roles(&value),
            "mode_switch" => run_mode_switch(&value),
            "mode_current" => run_mode_current(&value),
            "mode_submit" => run_mode_submit(&value, &worker),
            other => Err(format!("未知工具: {other}")),
        };
        match outcome {
            Ok(text) => worker.finish(runtime::State::Done(text)),
            Err(message) => worker.finish(runtime::State::Err(message)),
        }
    });
    handle
}

/// `mode_switch`：进入 / 退出 / 列出模式。
fn run_mode_switch(params: &serde_json::Value) -> Result<String, String> {
    let host = host().ok_or("宿主运行时不可用")?;
    let session = session_of(params);
    let cwd = tools::cwd_of(params);
    mode_tools::run_switch(params, &host, &session, cwd.as_deref())
}

/// `mode_current`：报告当前模式。
fn run_mode_current(params: &serde_json::Value) -> Result<String, String> {
    let session = session_of(params);
    let cwd = tools::cwd_of(params);
    mode_tools::run_current(params, &session, cwd.as_deref())
}

/// `mode_submit`：统一退出工具。
fn run_mode_submit(
    params: &serde_json::Value,
    slot: &std::sync::Arc<Slot>,
) -> Result<String, String> {
    let host = host().ok_or("宿主运行时不可用")?;
    let session = session_of(params);
    let cwd = tools::cwd_of(params);
    mode_tools::run_submit(params, slot, &host, &session, cwd.as_deref())
}

extern "C" fn execute_task(
    _: StbStringRef,
    params: StbString,
    free_params: Option<rpi_plugin_sdk::FreeStringFn>,
) -> StepHandle {
    start("agent_task", params, free_params)
}
extern "C" fn execute_plan(
    _: StbStringRef,
    params: StbString,
    free_params: Option<rpi_plugin_sdk::FreeStringFn>,
) -> StepHandle {
    start("agent_plan", params, free_params)
}
extern "C" fn execute_dispatch(
    _: StbStringRef,
    params: StbString,
    free_params: Option<rpi_plugin_sdk::FreeStringFn>,
) -> StepHandle {
    start("agent_dispatch", params, free_params)
}
extern "C" fn execute_roles(
    _: StbStringRef,
    params: StbString,
    free_params: Option<rpi_plugin_sdk::FreeStringFn>,
) -> StepHandle {
    start("agent_roles", params, free_params)
}
extern "C" fn execute_mode_switch(
    _: StbStringRef,
    params: StbString,
    free_params: Option<rpi_plugin_sdk::FreeStringFn>,
) -> StepHandle {
    start("mode_switch", params, free_params)
}
extern "C" fn execute_mode_current(
    _: StbStringRef,
    params: StbString,
    free_params: Option<rpi_plugin_sdk::FreeStringFn>,
) -> StepHandle {
    start("mode_current", params, free_params)
}
extern "C" fn execute_mode_submit(
    _: StbStringRef,
    params: StbString,
    free_params: Option<rpi_plugin_sdk::FreeStringFn>,
) -> StepHandle {
    start("mode_submit", params, free_params)
}

extern "C" fn poll(
    handle: StepHandle,
    partial_cb: Option<ToolPartialCb>,
    user_data: *mut c_void,
) -> StepResult {
    let Some(state) = runtime::HANDLES.get(handle) else {
        return StepResult::err(StbString::from_string("无效的工具句柄".to_string()));
    };
    let slot = state.lock().clone();
    if let Some(terminal) = slot.take_terminal() {
        return match terminal {
            runtime::State::Done(text) => StepResult::done(StbString::from_string(text)),
            runtime::State::Err(message) => StepResult::err(StbString::from_string(message)),
            runtime::State::Running => StepResult::pending(StbString::empty()),
        };
    }
    let progress = match slot.board() {
        Some(board) => board.take_if_changed().unwrap_or_default(),
        None => slot.progress(),
    };
    if let Some(cb) = partial_cb {
        if !progress.is_empty() {
            let payload = serde_json::json!({ "content": [{ "text": progress }] }).to_string();
            cb(StbString::from_string(payload), user_data);
        }
    }
    StepResult::pending(StbString::empty())
}

extern "C" fn cancel(handle: StepHandle) {
    runtime::HANDLES.cancel(handle);
}

extern "C" fn destroy(handle: StepHandle) {
    runtime::HANDLES.remove(handle);
}

// `/mode` 命令：`/mode`（列模式）、`/mode <name>`（进入）、`/mode <name> <文本>`
// （进入并自动提交请求）、`/mode exit`。
rpi_plugin_sdk::string_handler! {
fn mode_command(args_json, out, _owner) {
    let envelope: serde_json::Value =
        serde_json::from_str(args_json).unwrap_or(serde_json::Value::Null);
    let args = envelope
        .get("args")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();

    let message = match host() {
        None => "宿主运行时不可用".to_string(),
        Some(host) => {
            let session = envelope
                .get("__rpi")
                .and_then(|c| c.get("sessionId"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or("__default__")
                .to_string();

            let mut parts = args.splitn(2, char::is_whitespace);
            let first = parts.next().unwrap_or("").to_lowercase();
            let rest = parts.next().unwrap_or("").trim().to_string();

            match first.as_str() {
                "" | "list" | "ls" => {
                    let loaded = mode_config::Loaded::load(None);
                    let state = mode_state::snapshot(&session);
                    loaded.describe(state.active.as_deref())
                }
                "exit" | "off" | "none" => match mode_state::exit(&host, &session) {
                    Ok(Some(mode)) => format!("已退出模式 `{mode}`，工具集已还原。"),
                    Ok(None) => "当前没有激活的模式。".to_string(),
                    Err(err) => format!("退出失败：{err}"),
                },
                "show" | "current" | "status" => {
                    let loaded = mode_config::Loaded::load(None);
                    let state = mode_state::snapshot(&session);
                    match state.active.as_deref() {
                        Some(name) => {
                            let label = loaded.modes.get(name).map_or(name, |s| s.label.as_str());
                            format!("当前模式：**{label}**（{name}）")
                        }
                        None => "当前未进入任何模式，使用原生主 Agent。".to_string(),
                    }
                }
                name => {
                    let loaded = mode_config::Loaded::load(None);
                    match loaded.modes.get(name) {
                        None => {
                            let available: Vec<&str> =
                                loaded.modes.keys().map(String::as_str).collect();
                            if available.is_empty() {
                                "未发现任何模式。请把 `<name>.md` 放进 agent-team/modes/。"
                                    .to_string()
                            } else {
                                format!(
                                    "模式 `{name}` 不存在。可用：{}",
                                    available.join("、")
                                )
                            }
                        }
                        Some(spec) => match mode_state::enter(&host, &session, spec) {
                            Ok(switched) => {
                                let mut text = if switched.changed {
                                    format!("已进入 **{}** 模式。", spec.label)
                                } else {
                                    format!("当前已经是 **{}** 模式。", spec.label)
                                };
                                for warning in &switched.warnings {
                                    text.push_str(&format!("\n注意：{warning}"));
                                }
                                // 带文本时自动提交请求，一步开工。
                                if !rest.is_empty() {
                                    if let Some(host_api) = host_api_user_message() {
                                        let prompt = format!(
                                            "（已进入 {} 模式）\n\n{rest}",
                                            spec.label
                                        );
                                        match host_api(&host, prompt) {
                                            Ok(()) => text.push_str(&format!(
                                                "\n已提交请求：{}",
                                                truncate(&rest, 60)
                                            )),
                                            Err(err) => text
                                                .push_str(&format!("\n提交请求失败：{err}")),
                                        }
                                    }
                                }
                                text
                            }
                            Err(err) => format!("进入失败：{err}"),
                        },
                    }
                }
            }
        }
    };

    if out.is_available() {
        out.write(
            serde_json::json!({
                "kind": "message",
                "text": message,
                "details": { "kind": "agent-mode" }
            })
            .to_string(),
        );
    }
    0
}
}

fn truncate(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    format!("{}…", text.chars().take(limit).collect::<String>())
}

/// 把文本作为用户消息发给主 Agent（对应 `SendUserMessage`）。
fn host_api_user_message() -> Option<impl Fn(&Host, String) -> Result<(), String>> {
    Some(|host: &Host, text: String| {
        host.send_user_message(&text)
    })
}

// `before_agent_start`：把当前模式提示词并入系统提示词。
//
// 契约是「替换」：读 `event.systemPrompt`，返回拼接后的完整提示词；不改则返回 `{}`。
rpi_plugin_sdk::string_handler! {
fn on_before_agent_start(event_json, out, _owner) {
    // 子进程里不注入：子代理有自己的角色提示词，再注入主模式会串味。
    if std::env::var(spawn::SUBAGENT_ENV).is_ok() {
        if out.is_available() {
            out.write("{}".to_string());
        }
        return 0;
    }

    let Ok(parsed) = serde_json::from_str::<serde_json::Value>(event_json) else {
        if out.is_available() {
            out.write("{}".to_string());
        }
        return 0;
    };
    let session = parsed
        .get("__rpi")
        .and_then(|c| c.get("sessionId"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("__default__");
    let state = mode_state::snapshot(session);
    let Some(section) = state.prompt_section() else {
        if out.is_available() {
            out.write("{}".to_string());
        }
        return 0;
    };

    let base = parsed
        .get("systemPrompt")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    // 已经注入过就不重复叠加。
    if base.contains("## 当前模式：") {
        if out.is_available() {
            out.write("{}".to_string());
        }
        return 0;
    }

    let inject_as = state.inject_as.unwrap_or_default();
    let next = mode_state::merge_prompt(base, section, inject_as);
    if out.is_available() {
        out.write(serde_json::json!({ "systemPrompt": next }).to_string());
    }
    0
}
}

// 会话开始/树切换时从分支恢复模式状态。
rpi_plugin_sdk::event_handler! {
fn on_session_event(_event, _owner) {
    if let Some(host) = host() {
        // 事件不携带会话 id 时用单键，与工具侧保持一致。
        let loaded = mode_config::Loaded::load(None);
        let _ = mode_state::restore(&host, "__default__", &loaded);
    }
    0
}
}

fn register(api: &PluginApi) -> i32 {
    install_host(api);

    if let Some(register_event) = api.register_event_handler {
        for tag in [EventTag::SessionStart, EventTag::SessionTree] {
            if register_event(tag, on_session_event as rpi_plugin_sdk::EventHandlerFn, api.user_data)
                != 0
            {
                return 1;
            }
        }
    }

    if let Some(register_prompt) = api.register_before_agent_start {
        let rc = register_prompt(
            on_before_agent_start,
            rpi_plugin_sdk::callbacks::free_string,
            api.user_data,
        );
        if rc != 0 {
            return rc;
        }
    }

    let Some(register_tool) = api.register_tool else {
        return 1;
    };
    let executors: [ToolExecuteFn; 7] = [
        execute_task,
        execute_plan,
        execute_dispatch,
        execute_roles,
        execute_mode_switch,
        execute_mode_current,
        execute_mode_submit,
    ];
    for (index, name) in TOOL_NAMES.iter().enumerate() {
        let schema = schema_for(name);
        let rc = register_tool(
            &schema,
            executors[index],
            poll as ToolPollFn,
            cancel as rpi_plugin_sdk::ToolCancelFn,
            destroy as rpi_plugin_sdk::ToolDestroyFn,
            free_string,
        );
        if rc != 0 {
            return rc;
        }
    }

    if let Some(register_command) = api.register_command {
        let rc = register_command(
            StbStringRef::from_str("mode"),
            StbStringRef::from_str("查看或切换主 Agent 模式：/mode、/mode <name>、/mode exit"),
            mode_command,
        );
        if rc != 0 {
            return rc;
        }
    }
    0
}

#[allow(dead_code)]
fn unused_output_marker(_: &mut Output<'_>) {}

rpi_plugin_sdk::export_plugin!(register);
