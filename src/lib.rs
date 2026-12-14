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
mod graph;
mod host;
mod progress;
mod role_state;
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
const TOOL_NAMES: [&str; 6] = [
    "agent_task",
    "agent_plan",
    "agent_dispatch",
    "agent_roles",
    "agent_switch",
    "agent_current",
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
            "agent_switch" => run_switch(&value),
            "agent_current" => run_current(&value),
            other => Err(format!("未知工具: {other}")),
        };
        match outcome {
            Ok(text) => worker.finish(runtime::State::Done(text)),
            Err(message) => worker.finish(runtime::State::Err(message)),
        }
    });
    handle
}

/// `agent_switch`：切换主 Agent 角色。
fn run_switch(params: &serde_json::Value) -> Result<String, String> {
    let host = host().ok_or("宿主运行时不可用")?;
    let session = session_of(params);
    let cwd = tools::cwd_of(params);

    let action = params
        .get("action")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("switch");

    if action == "exit" || action == "off" {
        let previous = role_state::exit(&host, &session)?;
        let text = match previous {
            Some(role) => format!("已退出角色 `{role}`，工具集与前态已还原。"),
            None => "当前没有激活的角色。".to_string(),
        };
        return Ok(result(text, serde_json::json!({ "active": null })));
    }

    if action == "list" {
        let text = role_state::describe_roles(cwd.as_deref());
        return Ok(result(text, serde_json::json!({ "action": "list" })));
    }

    let role = params
        .get("role")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .ok_or("需要 role 参数（或 action=exit / list）")?;

    let switched = role_state::switch_to(&host, &session, role, cwd.as_deref())?;

    let mut lines = Vec::new();
    if switched.changed {
        lines.push(format!("已切换主 Agent 角色为 `{}`。", switched.role));
    } else {
        lines.push(format!("当前已经是 `{}` 角色。", switched.role));
    }
    lines.push(format!(
        "提示词：{}",
        if switched.prompt_found {
            "已注入"
        } else {
            "缺失（仅有工具/模型生效）"
        }
    ));
    if let Some(model) = &switched.model_changed {
        lines.push(format!("模型：{model}"));
    }
    for warning in &switched.warnings {
        lines.push(format!("注意：{warning}"));
    }
    lines.push("用 `agent_switch action=exit` 或 `/role exit` 还原。".to_string());

    Ok(result(
        lines.join("\n"),
        serde_json::json!({
            "active": switched.role,
            "changed": switched.changed,
            "promptFound": switched.prompt_found,
            "modelChanged": switched.model_changed,
            "warnings": switched.warnings,
        }),
    ))
}

/// `agent_current`：查看当前角色。
fn run_current(params: &serde_json::Value) -> Result<String, String> {
    let session = session_of(params);
    let state = role_state::snapshot(&session);
    let text = match state.active.as_deref() {
        Some(role) => format!(
            "当前角色：`{role}`\n提示词：{}\n可用 {action} 切换。",
            if state.prompt.is_some() { "已注入" } else { "缺失" },
            action = "agent_switch"
        ),
        None => "当前未切换角色，使用原生主 Agent。用 `agent_switch role=<角色名>` 切换。"
            .to_string(),
    };
    Ok(result(
        text,
        serde_json::json!({ "active": state.active, "hasPrompt": state.prompt.is_some() }),
    ))
}

fn result(text: String, details: serde_json::Value) -> String {
    serde_json::json!({ "content": [{ "text": text }], "details": details }).to_string()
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
extern "C" fn execute_switch(
    _: StbStringRef,
    params: StbString,
    free_params: Option<rpi_plugin_sdk::FreeStringFn>,
) -> StepHandle {
    start("agent_switch", params, free_params)
}
extern "C" fn execute_current(
    _: StbStringRef,
    params: StbString,
    free_params: Option<rpi_plugin_sdk::FreeStringFn>,
) -> StepHandle {
    start("agent_current", params, free_params)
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

// `/role` 命令：`/role`（列角色）、`/role <name>`（切换）、`/role exit`、`/role list`。
rpi_plugin_sdk::string_handler! {
fn role_command(args_json, out, _owner) {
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
            let first = args.split_whitespace().next().unwrap_or("").to_lowercase();
            match first.as_str() {
                "" | "list" | "ls" => role_state::describe_roles(None),
                "exit" | "off" | "none" => match role_state::exit(&host, &session) {
                    Ok(Some(role)) => format!("已退出角色 `{role}`。"),
                    Ok(None) => "当前没有激活的角色。".to_string(),
                    Err(err) => format!("退出失败：{err}"),
                },
                "show" | "current" => {
                    let state = role_state::snapshot(&session);
                    match state.active {
                        Some(role) => format!("当前角色：`{role}`"),
                        None => "当前未切换角色。".to_string(),
                    }
                }
                name => match role_state::switch_to(&host, &session, name, None) {
                    Ok(switched) => {
                        let mut text = if switched.changed {
                            format!("已切换主 Agent 角色为 `{}`。", switched.role)
                        } else {
                            format!("当前已经是 `{}`。", switched.role)
                        };
                        if !switched.prompt_found {
                            text.push_str("\n注意：该角色没有提示词文件。");
                        }
                        for warning in &switched.warnings {
                            text.push_str(&format!("\n注意：{warning}"));
                        }
                        text
                    }
                    Err(err) => format!("切换失败：{err}"),
                },
            }
        }
    };

    if out.is_available() {
        out.write(
            serde_json::json!({
                "kind": "message",
                "text": message,
                "details": { "kind": "agent-role" }
            })
            .to_string(),
        );
    }
    0
}
}

// `before_agent_start`：把当前角色提示词并入系统提示词。
//
// 契约是「替换」：读 `event.systemPrompt`，返回拼接后的完整提示词；不改则返回 `{}`。
rpi_plugin_sdk::string_handler! {
fn on_before_agent_start(event_json, out, _owner) {
    // 子进程里不注入：子代理有自己的角色提示词，再注入主角色会串味。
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
    let state = role_state::snapshot(session);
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
    if base.contains("## 当前主 Agent 角色：") {
        if out.is_available() {
            out.write("{}".to_string());
        }
        return 0;
    }
    let next = format!("{base}\n\n{section}");
    if out.is_available() {
        out.write(serde_json::json!({ "systemPrompt": next }).to_string());
    }
    0
}
}

// 会话开始/树切换时从分支恢复角色状态。
rpi_plugin_sdk::event_handler! {
fn on_session_event(_event, _owner) {
    if let Some(host) = host() {
        // 事件不携带会话 id 时用单键，与工具侧保持一致。
        let _ = role_state::restore(&host, "__default__");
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
    let executors: [ToolExecuteFn; 6] = [
        execute_task,
        execute_plan,
        execute_dispatch,
        execute_roles,
        execute_switch,
        execute_current,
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
            StbStringRef::from_str("role"),
            StbStringRef::from_str("查看或切换主 Agent 角色：/role、/role <name>、/role exit"),
            role_command,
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
