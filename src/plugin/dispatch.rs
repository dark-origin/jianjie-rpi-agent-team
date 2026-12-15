//! 进程级宿主通道与工具分发。
//!
//! `execute` 必须立即返回句柄，真正的工作在后台线程完成；这里只负责把
//! 参数解析、分发到具体工具、并把结束状态写回共享槽。

use std::ffi::c_void;

use rpi_plugin_sdk::{StableToolSchema, StbString, StepHandle, StepResult, ToolPartialCb};

use crate::infra::abi;
use crate::infra::host::Host;
use crate::runtime::Slot;
use crate::tools;

/// 工具名，与 [`execute_all`] 顺序一一对应。
pub const TOOL_NAMES: [&str; 7] = [
    "agent_task",
    "agent_plan",
    "agent_dispatch",
    "agent_roles",
    "mode_switch",
    "mode_current",
    "mode_submit",
];

/// 进程级的宿主通道（每个注册一份即可；切换模式只需要它）。
static HOST: std::sync::Mutex<Option<Host>> = std::sync::Mutex::new(None);

/// 安装宿主通道；重复调用以最后一次为准。
pub fn install_host(api: &rpi_plugin_sdk::PluginApi) {
    let host = Host::new(api);
    *HOST.lock().unwrap_or_else(|p| p.into_inner()) = Some(host);
}

/// 取宿主通道；注册前为 `None`。
pub fn host() -> Option<Host> {
    *HOST.lock().unwrap_or_else(|p| p.into_inner())
}

/// 从注入上下文取会话 id。
pub fn session_of(params: &serde_json::Value) -> String {
    tools::session_of(params).unwrap_or_else(|| "__default__".to_string())
}

/// 构造某个工具的对宿主声明。
pub fn schema_for(name: &str) -> StableToolSchema {
    StableToolSchema {
        name: StbString::from_string(name.to_string()),
        description: StbString::from_string(tools::schema::tool_description(name).to_string()),
        parameters: StbString::from_string(tools::schema::tool_schema(name).to_string()),
    }
}

/// 统一启动逻辑：登记句柄 + 后台线程。
pub fn start(
    name: &'static str,
    params: StbString,
    free_params: Option<rpi_plugin_sdk::FreeStringFn>,
) -> StepHandle {
    let value = abi::parse_params(params, free_params);
    let (handle, slot) = crate::runtime::spawn_slot();
    let worker: std::sync::Arc<Slot> = slot;
    std::thread::spawn(move || {
        let started = std::time::Instant::now();
        let session = session_of(&value);
        crate::infra::diag::log(
            "tool.begin",
            serde_json::json!({
                "tool": name,
                "session": session,
                "cwd": tools::cwd_of(&value).map(|p| p.display().to_string()),
            }),
        );
        let outcome = dispatch(name, &value, &worker);
        // 清单数据：只在会改变配置视图的工具上追加，避免每次调用都带。
        let catalog_block = if matches!(name, "agent_roles" | "mode_switch" | "mode_current") {
            let active = crate::domain::mode::state::snapshot(&session).active;
            let block = crate::catalog::inline_block(&value, active.as_deref());
            crate::infra::diag::log(
                "catalog.inline",
                serde_json::json!({
                    "tool": name,
                    "session": session,
                    "attached": block.is_some(),
                    "bytes": block.as_ref().map(|b| b.len()),
                }),
            );
            block
        } else {
            None
        };
        let elapsed_ms = started.elapsed().as_millis();
        match outcome {
            Ok(mut text) => {
                if let Some(block) = catalog_block {
                    text.push('\n');
                    text.push_str(&block);
                }
                crate::infra::diag::log(
                    "tool.done",
                    serde_json::json!({
                        "tool": name,
                        "session": session,
                        "elapsedMs": elapsed_ms,
                        "outcome": "ok",
                        "bytes": text.len(),
                    }),
                );
                worker.finish(crate::runtime::State::Done(text))
            }
            Err(message) => {
                crate::infra::diag::log(
                    "tool.done",
                    serde_json::json!({
                        "tool": name,
                        "session": session,
                        "elapsedMs": elapsed_ms,
                        "outcome": "error",
                        "message": message,
                    }),
                );
                worker.finish(crate::runtime::State::Err(message))
            }
        }
    });
    handle
}

/// 按工具名分发到具体实现。
fn dispatch(
    name: &str,
    value: &serde_json::Value,
    slot: &std::sync::Arc<Slot>,
) -> Result<String, String> {
    match name {
        "agent_task" => tools::run_task(value, slot),
        "agent_plan" => tools::run_plan(value),
        "agent_dispatch" => tools::run_dispatch(value, slot),
        "agent_roles" => tools::run_roles(value),
        "mode_switch" => super::commands::run_mode_switch(value),
        "mode_current" => super::commands::run_mode_current(value),
        "mode_submit" => super::commands::run_mode_submit(value, slot),
        other => Err(format!("未知工具: {other}")),
    }
}

/// 工具轮询：非阻塞读取共享槽，必要时回吐进度。
pub extern "C" fn poll(
    handle: StepHandle,
    partial_cb: Option<ToolPartialCb>,
    user_data: *mut c_void,
) -> StepResult {
    let Some(state) = crate::runtime::HANDLES.get(handle) else {
        return StepResult::err(StbString::from_string("无效的工具句柄".to_string()));
    };
    let slot = state.lock().clone();
    if let Some(terminal) = slot.take_terminal() {
        return match terminal {
            crate::runtime::State::Done(text) => StepResult::done(StbString::from_string(text)),
            crate::runtime::State::Err(message) => StepResult::err(StbString::from_string(message)),
            crate::runtime::State::Running => StepResult::pending(StbString::empty()),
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

/// 取消一次工具调用。
pub extern "C" fn cancel(handle: StepHandle) {
    crate::runtime::HANDLES.cancel(handle);
}

/// 释放一次工具调用的句柄。
pub extern "C" fn destroy(handle: StepHandle) {
    crate::runtime::HANDLES.remove(handle);
}
