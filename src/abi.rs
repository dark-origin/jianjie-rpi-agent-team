//! ABI 胶水：把宿主送来的原始参数串转成 `serde_json::Value`。
//!
//! # 为什么允许 unsafe
//!
//! `ToolExecuteFn` 的参数是 `StbString`（`(ptr, len)` 裸指针 + 所有权契约），
//! 读取与释放都必须 `unsafe`。本模块把这类调用收敛到一处，其余模块保持
//! `unsafe_code = "deny"`。
#![allow(unsafe_code)]

use rpi_plugin_sdk::{FreeStringFn, StbString};

/// 读取参数 JSON，并按所有权约定用宿主 `free_string` 归还该分配。
///
/// 空串或非法 JSON 一律返回 `Value::Null`，让调用方按「缺参数」处理，
/// 而不是在 ABI 边界 panic。
pub fn parse_params(params: StbString, free: Option<FreeStringFn>) -> serde_json::Value {
    // SAFETY: 宿主保证 `params` 在本次调用期间指向有效的 UTF-8 分配。
    let text = unsafe { params.to_string_lossy() };
    let value = if text.trim().is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::from_str(&text).unwrap_or(serde_json::Value::Null)
    };
    if let Some(free) = free {
        // SAFETY: 每个非空 `StbString` 只归还一次；这里持有所有权且不再使用。
        unsafe { free(params) };
    }
    value
}
