//! `agent_plan`：建图 / 改图 / 展示。

use serde_json::Value;

use crate::domain::graph::{Graph, Node, NodeSpec, Status};
use crate::domain::mode::config::Loaded;
use crate::runtime::{self, GraphSlot};

use super::params::{cwd_of, session_of, str_field, string_list};
use super::planning::result;

/// `agent_plan`：建图 / 改图 / 展示。
pub fn run(params: &Value) -> Result<String, String> {
    let action = str_field(params, "action").unwrap_or("show");
    let session = session_of(params);
    let cwd = cwd_of(params);
    let loaded = Loaded::load(cwd.as_deref());
    let defaults = (
        loaded.config.defaults.max_turns,
        loaded.config.defaults.timeout_seconds,
    );

    match action {
        "show" => runtime::with_graph(session.as_deref(), |state: &mut GraphSlot| {
            let text = state.graph.render();
            Ok(result(text, state.graph.to_value()))
        }),
        "set" => {
            let raw = params.get("nodes").ok_or("action=set 需要 nodes 数组")?;
            if raw.as_array().map(|a| a.is_empty()).unwrap_or(true) {
                return Err("nodes 必须是非空数组".to_string());
            }
            let specs: Vec<NodeSpec> = serde_json::from_value(raw.clone())
                .map_err(|err| format!("nodes 解析失败: {err}"))?;
            let default_role = str_field(params, "role").unwrap_or("worker");
            runtime::with_graph(session.as_deref(), |state: &mut GraphSlot| {
                if state.graph.is_running() {
                    return Err("调度正在运行，请等本波结束后再改图".to_string());
                }
                state.graph.set(specs, default_role, defaults)?;
                let text = state.graph.render();
                Ok(result(text, state.graph.to_value()))
            })
        }
        "update" => {
            let added: Vec<NodeSpec> = params
                .get("addNodes")
                .filter(|v| !v.is_null())
                .map(|v| serde_json::from_value(v.clone()))
                .transpose()
                .map_err(|err| format!("addNodes 解析失败: {err}"))?
                .unwrap_or_default();
            let removed = string_list(params, "removeIds")?;
            let reset = string_list(params, "reset")?;
            let set_deps = parse_set_deps(params)?;
            let default_role = str_field(params, "role").unwrap_or("worker");
            runtime::with_graph(session.as_deref(), |state: &mut GraphSlot| {
                if state.graph.is_running() {
                    return Err("调度正在运行，请等本波结束后再改图".to_string());
                }
                apply_update(
                    &mut state.graph,
                    added,
                    &removed,
                    set_deps,
                    &reset,
                    default_role,
                    defaults,
                )?;
                state.graph.generation += 1;
                let text = state.graph.render();
                Ok(result(text, state.graph.to_value()))
            })
        }
        other => Err(format!("未知 action: `{other}`（可用 set/update/show）")),
    }
}

fn parse_set_deps(params: &Value) -> Result<Vec<(String, Vec<String>)>, String> {
    let Some(value) = params.get("setDeps").filter(|v| !v.is_null()) else {
        return Ok(Vec::new());
    };
    let array = value.as_array().ok_or("setDeps 必须是数组")?;
    let mut out = Vec::with_capacity(array.len());
    for item in array {
        let id = item
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or("setDeps 每项需要 id")?;
        let deps = item
            .get("deps")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        out.push((id, deps));
    }
    Ok(out)
}

fn node_spec(node: &Node) -> NodeSpec {
    NodeSpec {
        id: node.id.clone(),
        task: node.task.clone(),
        deps: node.deps.clone(),
        role: Some(node.role.clone()),
        max_turns: Some(node.max_turns),
        timeout_seconds: Some(node.timeout_seconds),
        expect_file: node.expect_file.clone(),
        verify: node.verify.clone(),
    }
}

fn apply_update(
    graph: &mut Graph,
    added: Vec<NodeSpec>,
    removed: &[String],
    set_deps: Vec<(String, Vec<String>)>,
    reset: &[String],
    default_role: &str,
    defaults: (u64, u64),
) -> Result<(), String> {
    // 先追加，再删除，再改依赖，最后重置（顺序影响校验结果）。
    if !added.is_empty() {
        let previous: std::collections::BTreeMap<String, Status> = graph
            .nodes
            .iter()
            .map(|n| (n.id.clone(), n.status))
            .collect();
        let mut existing: Vec<NodeSpec> = graph.nodes.iter().map(node_spec).collect();
        existing.extend(added);
        graph.set(existing, default_role, defaults)?;
        // 保留原有节点状态，避免改图把已完成的工作重置。
        for node in &mut graph.nodes {
            if let Some(status) = previous.get(&node.id) {
                node.status = *status;
            }
        }
    }

    for id in removed {
        let id = id.trim();
        if graph.get(id).is_some() {
            graph.nodes.retain(|n| n.id != id);
            for node in &mut graph.nodes {
                node.deps.retain(|d| d != id);
            }
        }
    }

    for (id, deps) in set_deps {
        if graph.get(&id).is_none() {
            return Err(format!("setDeps 指向不存在的节点 `{id}`"));
        }
        let cleaned: Vec<String> = deps
            .iter()
            .map(|d| d.trim().to_string())
            .filter(|d| !d.is_empty())
            .collect();
        for dep in &cleaned {
            if graph.get(dep).is_none() {
                return Err(format!("节点 `{id}` 依赖不存在的 `{dep}`"));
            }
        }
        if let Some(node) = graph.nodes.iter_mut().find(|n| n.id == id) {
            node.deps = cleaned;
        }
    }

    for id in reset {
        let id = id.trim();
        let node = graph
            .nodes
            .iter_mut()
            .find(|n| n.id == id)
            .ok_or_else(|| format!("reset 指向不存在的节点 `{id}`"))?;
        node.status = Status::Pending;
        node.note = None;
    }

    graph.check_cycle()
}
