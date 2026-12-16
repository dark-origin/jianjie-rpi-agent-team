//! 注册装配：把工具、命令、事件与提示词钩子挂到宿主。
//!
//! 本文件只表达「注册了什么」，不表达「做什么」——实现全部在
//! `domain` / `tools` / `plugin::commands` 中。

use rpi_plugin_sdk::callbacks::free_string;
use rpi_plugin_sdk::{EventTag, PluginApi, StbString, StbStringRef, StepHandle};

use crate::plugin::commands::{agents_command_fn, mode_command_fn};
use crate::plugin::dispatch::{self, TOOL_NAMES};
use crate::plugin::hooks::{before_agent_start_fn, session_event_fn};

extern "C" fn execute_task(
    _: StbStringRef,
    params: StbString,
    free_params: Option<rpi_plugin_sdk::FreeStringFn>,
) -> StepHandle {
    dispatch::start("agent_task", params, free_params)
}
extern "C" fn execute_plan(
    _: StbStringRef,
    params: StbString,
    free_params: Option<rpi_plugin_sdk::FreeStringFn>,
) -> StepHandle {
    dispatch::start("agent_plan", params, free_params)
}
extern "C" fn execute_dispatch(
    _: StbStringRef,
    params: StbString,
    free_params: Option<rpi_plugin_sdk::FreeStringFn>,
) -> StepHandle {
    dispatch::start("agent_dispatch", params, free_params)
}
extern "C" fn execute_roles(
    _: StbStringRef,
    params: StbString,
    free_params: Option<rpi_plugin_sdk::FreeStringFn>,
) -> StepHandle {
    dispatch::start("agent_roles", params, free_params)
}
extern "C" fn execute_graph_export(
    _: StbStringRef,
    params: StbString,
    free_params: Option<rpi_plugin_sdk::FreeStringFn>,
) -> StepHandle {
    dispatch::start("agent_graph_export", params, free_params)
}
extern "C" fn execute_graph_load(
    _: StbStringRef,
    params: StbString,
    free_params: Option<rpi_plugin_sdk::FreeStringFn>,
) -> StepHandle {
    dispatch::start("agent_graph_load", params, free_params)
}
extern "C" fn execute_graph_clear(
    _: StbStringRef,
    params: StbString,
    free_params: Option<rpi_plugin_sdk::FreeStringFn>,
) -> StepHandle {
    dispatch::start("agent_graph_clear", params, free_params)
}
extern "C" fn execute_session_probe(
    _: StbStringRef,
    params: StbString,
    free_params: Option<rpi_plugin_sdk::FreeStringFn>,
) -> StepHandle {
    dispatch::start("agent_session_probe", params, free_params)
}
extern "C" fn execute_mode_switch(
    _: StbStringRef,
    params: StbString,
    free_params: Option<rpi_plugin_sdk::FreeStringFn>,
) -> StepHandle {
    dispatch::start("mode_switch", params, free_params)
}
extern "C" fn execute_mode_current(
    _: StbStringRef,
    params: StbString,
    free_params: Option<rpi_plugin_sdk::FreeStringFn>,
) -> StepHandle {
    dispatch::start("mode_current", params, free_params)
}
extern "C" fn execute_mode_submit(
    _: StbStringRef,
    params: StbString,
    free_params: Option<rpi_plugin_sdk::FreeStringFn>,
) -> StepHandle {
    dispatch::start("mode_submit", params, free_params)
}

/// 工具执行器，与 [`TOOL_NAMES`] 下标严格一一对应。
const EXECUTORS: [rpi_plugin_sdk::ToolExecuteFn; 11] = [
    execute_task,
    execute_plan,
    execute_dispatch,
    execute_roles,
    execute_graph_export,
    execute_graph_load,
    execute_graph_clear,
    execute_session_probe,
    execute_mode_switch,
    execute_mode_current,
    execute_mode_submit,
];

/// 插件入口：装配全部宿主挂点。
pub fn register(api: &PluginApi) -> i32 {
    dispatch::install_host(api);

    // 从磁盘恢复上次的任务图：会话重启后能接着跑，不用从头建图。
    //
    // 放在注册期而不是首次工具调用时，是为了让 `agent_plan action=show`
    // 在会话开头就能看到旧图。
    crate::runtime::restore_graph_from_disk();

    if let Some(register_event) = api.register_event_handler {
        for tag in [EventTag::SessionStart, EventTag::SessionTree] {
            if register_event(tag, session_event_fn(), api.user_data) != 0 {
                return 1;
            }
        }
    }

    if let Some(register_prompt) = api.register_before_agent_start {
        let rc = register_prompt(before_agent_start_fn(), free_string, api.user_data);
        if rc != 0 {
            return rc;
        }
    }

    let Some(register_tool) = api.register_tool else {
        return 1;
    };
    for (index, name) in TOOL_NAMES.iter().enumerate() {
        let schema = dispatch::schema_for(name);
        let rc = register_tool(
            &schema,
            EXECUTORS[index],
            dispatch::poll as rpi_plugin_sdk::ToolPollFn,
            dispatch::cancel as rpi_plugin_sdk::ToolCancelFn,
            dispatch::destroy as rpi_plugin_sdk::ToolDestroyFn,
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
            mode_command_fn(),
        );
        if rc != 0 {
            crate::infra::diag::log_error(
                "plugin.register",
                &format!("注册 /mode 命令失败（rc={rc}）"),
            );
            return rc;
        }
        let rc = register_command(
            StbStringRef::from_str("agents"),
            StbStringRef::from_str(
                "列出模式（主 Agent）与角色（子 Agent）配置：/agents、/agents modes、/agents roles",
            ),
            agents_command_fn(),
        );
        if rc != 0 {
            crate::infra::diag::log_error(
                "plugin.register",
                &format!("注册 /agents 命令失败（rc={rc}）"),
            );
            return rc;
        }
    }

    crate::infra::diag::log(
        "plugin.register",
        serde_json::json!({
            "tools": TOOL_NAMES,
            "commands": ["mode", "agents"],
            "logFile": crate::infra::diag::log_path().map(|p| p.display().to_string()),
        }),
    );
    0
}
