//! 工具 schema 定义（JSON Schema 字符串）。

use serde_json::{json, Value};

/// 返回某个工具的参数 schema。
pub fn tool_schema(name: &str) -> Value {
    match name {
        "agent_task" => json!({
            "type": "object",
            "properties": {
                "task": {
                    "type": "string",
                    "description": "自包含任务说明：目标、涉及路径、允许修改范围、约束、验收标准与期望输出。子代理看不到本会话上下文。"
                },
                "role": {
                    "type": "string",
                    "description": "角色名，决定加载哪份提示词、模型与工具白名单（见 agent_roles）。"
                },
                "maxTurns": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 32,
                    "description": "子进程轮数上限；默认取角色配置。"
                },
                "timeoutSeconds": {
                    "type": "integer",
                    "minimum": 10,
                    "maximum": 1800,
                    "description": "子进程墙钟超时（秒）；默认取角色配置。"
                }
            },
            "required": ["task"]
        }),
        "agent_plan" => json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["set", "update", "show"],
                    "description": "set 替换整图；update 局部改图；show 渲染当前图（默认）。"
                },
                "role": {
                    "type": "string",
                    "description": "未在节点上声明 role 时使用的默认角色。"
                },
                "nodes": {
                    "type": "array",
                    "description": "action=set 时的节点数组。",
                    "items": {
                        "type": "object",
                        "properties": {
                            "id": { "type": "string" },
                            "task": { "type": "string" },
                            "deps": { "type": "array", "items": { "type": "string" } },
                            "role": { "type": "string" },
                            "maxTurns": { "type": "integer", "minimum": 1, "maximum": 32 },
                            "timeoutSeconds": { "type": "integer", "minimum": 10, "maximum": 1800 },
                            "expectFile": { "type": "string", "description": "验收：该路径必须存在。" },
                            "verify": { "type": "string", "description": "验收：该 shell 命令必须退出 0。" }
                        },
                        "required": ["id", "task"]
                    }
                },
                "addNodes": {
                    "type": "array",
                    "description": "action=update 时追加的节点。",
                    "items": { "type": "object" }
                },
                "removeIds": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "action=update 时移除的节点 id。"
                },
                "setDeps": {
                    "type": "array",
                    "description": "action=update 时替换依赖，每项 {id, deps}。",
                    "items": {
                        "type": "object",
                        "properties": {
                            "id": { "type": "string" },
                            "deps": { "type": "array", "items": { "type": "string" } }
                        },
                        "required": ["id", "deps"]
                    }
                },
                "reset": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "action=update 时把节点退回 pending。"
                }
            }
        }),
        "agent_dispatch" => json!({
            "type": "object",
            "properties": {
                "maxParallel": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": 64,
                    "description": "本波并发上限。缺省取 config.json 的 concurrency.maxParallel；超过 concurrency.hardLimit 时被夹到该值并在结果中回舸说明。绝对上限 64。"
                }
            }
        }),
        "agent_roles" => json!({
            "type": "object",
            "properties": {}
        }),
        "agent_graph_export" => json!({
            "type": "object",
            "properties": {
                "format": {
                    "type": "string",
                    "enum": ["mermaid", "dot", "json"],
                    "description": "导出格式，缺省 mermaid。mermaid 可直接贴入 Markdown；dot 交给 Graphviz 渲染；json 与 graph.json 结构一致。"
                },
                "path": {
                    "type": "string",
                    "description": "写入路径。相对路径按项目根解析；不传则只返回内容不落盘。"
                }
            }
        }),
        "agent_graph_load" => json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "要加载的 JSON 文件路径，相对路径按项目根解析。加载会替换当前图；Running 节点退回 pending。"
                }
            },
            "required": ["path"]
        }),
        "agent_graph_clear" => json!({
            "type": "object",
            "properties": {}
        }),
        "agent_session_probe" => json!({
            "type": "object",
            "properties": {}
        }),
        "agent_switch" => json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["switch", "exit", "list"],
                    "description": "switch 切到 role（默认）；exit 还原为原生主 Agent；list 列出可用角色。"
                },
                "role": {
                    "type": "string",
                    "description": "目标角色名，action=switch 时必需。决定系统提示词、工具白名单与模型。"
                }
            }
        }),
        "agent_current" => json!({
            "type": "object",
            "properties": {}
        }),
        _ => json!({ "type": "object", "properties": {} }),
    }
}

/// 工具描述。
pub fn tool_description(name: &str) -> &'static str {
    match name {
        "agent_task" => {
            "Run one bounded task in a fresh rpi subprocess as a named role. The role's prompt file, model binding and tool allowlist are applied to the child, so each role behaves consistently across calls. Pass a self-contained task; the child cannot see this conversation and cannot delegate further."
        }
        "agent_plan" => {
            "Author or edit the session task graph (a DAG). Nodes carry id, task, deps and an optional role plus expectFile/verify acceptance. Completion is written only by agent_dispatch; there is no way to hand-mark a node done. Cycles, unknown ids and unknown deps are rejected in code."
        }
        "agent_dispatch" => {
            "Run one wave of the task graph: every pending node whose dependencies are all done starts now, up to maxParallel at once. Newly unblocked nodes wait for the next call, so results can reshape the graph. A node without a passing expectFile/verify is recorded failed even if the child exited 0. Concurrency is configurable via config.json (concurrency.maxParallel / hardLimit) and is hard-capped at 64; each agent is a full subprocess, so raising it costs real memory."
        }
        "agent_roles" => {
            "List the roles discoverable on this machine with their description, prompt source, model binding, tool allowlist and budgets. Use it before delegating to confirm which role names exist."
        }
        "agent_graph_export" => {
            "Export the current task graph as mermaid, dot or json. Use it when the node table from agent_plan is hard to read: mermaid shows parallel vs serial structure at a glance and pastes directly into Markdown. Pass `path` to write a file; omit it to just return the text."
        }
        "agent_graph_load" => {
            "Replace the current task graph with one read from a JSON file. Running nodes are reset to pending because their subprocesses are certainly dead. Rejects the load while a wave is running; use it to move a graph between machines or restore one from version control."
        }
        "agent_graph_clear" => {
            "Clear the task graph from memory and remove its on-disk snapshot. Rejects the call while a wave is running. Prefer this over overwriting with an empty `agent_plan set`, which is not allowed."
        }
        "agent_session_probe" => {
            "Temporary diagnostic: compare the injected __rpi.sessionId with the one returned by GetExecutionContext, to find which source can be trusted for persisting the task graph under a stable id."
        }
        "agent_switch" => {
            "Switch the primary agent's role in the current session. The role's prompt is injected into the system prompt, its tool allowlist replaces the active tool set, and its model binding is applied when the host supports it. State persists in the session branch; use action=exit to restore the previous state. This changes who answers in this conversation, unlike agent_task which spawns a separate child process."
        }
        "agent_current" => {
            "Report the primary agent's currently active role and whether its prompt is loaded. Use it when the conversation's current role is unclear."
        }
        _ => "rpi agent team tool",
    }
}
