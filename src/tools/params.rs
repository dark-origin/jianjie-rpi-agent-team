//! 工具参数读取：从注入的 `__rpi` 上下文与用户参数里取字段。
//!
//! 全部是纯函数，不触碰状态，便于各工具子模块共用。

use std::path::PathBuf;

use serde_json::Value;

/// 从注入的 `__rpi` 上下文取会话 id。
///
/// 模式状态与任务图都是进程级的，这个值**仅用于日志与错误信息**，
/// 不参与任何定位。
pub fn session_of(params: &Value) -> Option<String> {
    params
        .get(rpi_plugin_sdk::HOST_CONTEXT_KEY)
        .and_then(|ctx| ctx.get("sessionId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// 从注入上下文取工作目录。
pub fn cwd_of(params: &Value) -> Option<PathBuf> {
    params
        .get(rpi_plugin_sdk::HOST_CONTEXT_KEY)
        .and_then(|ctx| ctx.get("cwd"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

pub(crate) fn str_field<'a>(params: &'a Value, key: &str) -> Option<&'a str> {
    params
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

pub(crate) fn u64_field(params: &Value, key: &str) -> Option<u64> {
    params.get(key).and_then(Value::as_u64)
}

pub(crate) fn string_list(params: &Value, key: &str) -> Result<Vec<String>, String> {
    match params.get(key).filter(|v| !v.is_null()) {
        None => Ok(Vec::new()),
        Some(value) => {
            serde_json::from_value(value.clone()).map_err(|err| format!("{key} 解析失败: {err}"))
        }
    }
}

// 注意：`Plan` 定义在 planning.rs，这里不要重复声明。
