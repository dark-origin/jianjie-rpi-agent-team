//! `agent_task`：把一个自包含任务派给指定角色的子 Agent。

use std::sync::Arc;

use serde_json::{json, Value};

use crate::domain::mode::config::Loaded;
use crate::domain::roles;
use crate::domain::spawn::{self, Launch};
use crate::runtime::Slot;

use crate::tools::utils::params::{cwd_of, str_field, u64_field};
use crate::tools::utils::result::result;
use crate::tools::utils::role::{check_subagent_allowed, plan_for};
use crate::tools::utils::stream::{last_meaningful_line, summarize};
use crate::tools::MAX_TASK_BYTES;

/// `agent_task`：按角色跑一次委派。
pub fn run(params: &Value, slot: &Arc<Slot>) -> Result<String, String> {
    let task = str_field(params, "task").ok_or("task 不能为空")?;
    if task.len() > MAX_TASK_BYTES {
        return Err(format!(
            "task 过长（{} 字节，上限 {MAX_TASK_BYTES}）",
            task.len()
        ));
    }
    let cwd = cwd_of(params);
    let loaded = Loaded::load(cwd.as_deref());
    let role: String = match str_field(params, "role") {
        Some(name) => name.to_string(),
        None => roles::resolve_default_role(&loaded.config.roles, cwd.as_deref())?,
    };
    if !roles::is_valid_role_name(&role) {
        return Err(format!("role 名非法: `{role}`"));
    }
    check_subagent_allowed(&role, &loaded)?;
    let mut plan = plan_for(&role, &loaded, cwd.as_deref());

    if let Some(turns) = u64_field(params, "maxTurns") {
        plan.max_turns = turns.clamp(1, 32);
    }
    if let Some(timeout) = u64_field(params, "timeoutSeconds") {
        plan.timeout_seconds = timeout.clamp(10, 1800);
    }

    slot.set_progress(format!("角色 `{role}` 执行中"));
    let board = std::sync::Arc::new(crate::runtime::progress::Board::new(format!(
        "agent_task ({role})"
    )));
    board.declare(vec![format!("{role}#task")]);
    board.update(&format!("{role}#task"), "running", "");
    slot.install_board(board.clone());
    let launch = Launch {
        role: &role,
        task,
        prompt: plan.prompt.as_deref(),
        provider: plan.provider.as_deref(),
        model: plan.model.as_deref(),
        tools: plan.tools.as_deref(),
        max_turns: plan.max_turns,
        timeout_seconds: plan.timeout_seconds,
        cwd: cwd.as_deref(),
    };
    let label = format!("{role}#task");
    let stream_board = board.clone();
    let stream_label = label.clone();
    let outcome = spawn::run_with_progress(
        &launch,
        &slot.cancelled,
        Some(move |chunk: &str| {
            if let Some(line) = last_meaningful_line(chunk) {
                stream_board.update(&stream_label, "running", line);
            }
        }),
    )?;
    board.update(&label, "done", summarize(&outcome.text));

    let details = json!({
        "role": role,
        "rolePromptFound": plan.prompt.is_some(),
        "tools": plan.tools,
        "provider": plan.provider,
        "model": plan.model,
        "maxTurns": plan.max_turns,
        "timeoutSeconds": plan.timeout_seconds,
        "turnLimited": outcome.turn_limited,
    });
    let mut body = outcome.text;
    if outcome.turn_limited {
        body.push_str(
            "\n\n[注意] 子进程达到轮数上限而退出（turnLimited），结果不代表任务完成，请复核交付物。",
        );
    }
    Ok(result(body, details))
}
