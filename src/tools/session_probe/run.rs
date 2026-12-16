//! 临时诊断：对比 `__rpi.sessionId` 与 `GetExecutionContext` 的 sessionId。
//!
//! 目的：确认哪种途径能稳定拿到真实会话 UUID，供图持久化的命名使用。

use serde_json::{json, Value};

use crate::infra::host::Host;
use crate::tools::utils::params::session_of;

/// 同时读取两个来源，输出对比结果。
pub fn run(params: &Value, host: &Host) -> Result<String, String> {
    let injected = session_of(params);

    let ctx = host.call(
        rpi_plugin_sdk::RuntimeActionId::GetExecutionContext,
        json!({}),
    );
    let (ctx_session, ctx_raw) = match &ctx {
        Ok(value) => (
            value
                .get("sessionId")
                .and_then(Value::as_str)
                .map(str::to_string),
            value.clone(),
        ),
        Err(err) => (None, json!({ "error": err })),
    };

    let verdict = match (&injected, &ctx_session) {
        (Some(a), Some(b)) if a == b => "两者一致".to_string(),
        (Some(a), Some(b)) => format!("不一致：注入={a} 上下文={b}"),
        (Some(a), None) => format!("注入有值（{a}），上下文缺失"),
        (None, Some(b)) => format!("注入缺失，上下文有值（{b}）"),
        (None, None) => "两者均缺失".to_string(),
    };

    crate::infra::diag::log(
        "session.probe",
        json!({
            "injected": injected,
            "context": ctx_session,
            "verdict": verdict,
        }),
    );

    Ok(json!({
        "content": [{ "text": format!(
            "注入 __rpi.sessionId: {}\nGetExecutionContext.sessionId: {}\n结论：{verdict}\n\n完整上下文：{}",
            injected.as_deref().unwrap_or("<缺失>"),
            ctx_session.as_deref().unwrap_or("<缺失>"),
            serde_json::to_string_pretty(&ctx_raw).unwrap_or_default(),
        ) }],
        "details": { "injected": injected, "context": ctx_session }
    })
    .to_string())
}
