//! `agent_graph` 的参数 schema 与描述。

use serde_json::{json, Value};

/// 参数 schema。
pub fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "action": {
                "type": "string",
                "enum": ["show", "set", "update", "load", "clear"],
                "description": "show 渲染节点表格（默认）；set 用 nodes 替换整图；update 局部增删改；load 从文件替换整图；clear 清空。"
            },
            "role": {
                "type": "string",
                "description": "action=set/update 时，节点未声明 role 使用的默认角色。"
            },
            "nodes": {
                "type": "array",
                "description": "action=set 时的节点数组，必须非空。",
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
            },
            "path": {
                "type": "string",
                "description": "action=load 时的输入路径（必填）。相对路径按项目根解析。"
            }
        }
    })
}

/// 工具描述。
pub const DESCRIPTION: &str = "Read, edit and manage the session task graph (a DAG). Actions: show renders the node table; set replaces the whole graph from `nodes`; update patches nodes/deps in place; load replaces the graph from a file; clear wipes it. Nodes carry id, task, deps and an optional role plus expectFile/verify acceptance. Completion is written only by agent_dispatch; there is no way to hand-mark a node done. Cycles, unknown ids and unknown deps are rejected in code. Mutating actions are refused while a wave is running.";
