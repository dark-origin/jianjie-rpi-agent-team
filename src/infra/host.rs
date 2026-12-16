//! 宿主运行时动作封装。
//!
//! `rpi-plan-mode` 用同一套机制做模式切换：`GetActiveTools` / `SetActiveTools`
//! 换工具集，`AppendEntry` + `GetSessionBranch` 做会话级持久化。角色切换复用它。
//!
//! # 为什么允许 unsafe
//!
//! `PluginApi.runtime_action` 是 C 函数指针，入参出参都是 `StbString`。这里把
//! 裸指针调用与所有权归还收敛到本模块，其余模块保持 `unsafe_code = "deny"`。
#![allow(unsafe_code)]

use std::ffi::c_void;

use rpi_plugin_sdk::{PluginApi, RuntimeActionId, StbString};
use serde_json::{json, Value};

/// 一次宿主调用的通道：持有 `PluginApi` 的运行时动作与释放函数。
#[derive(Clone, Copy)]
pub struct Host {
    runtime_action: rpi_plugin_sdk::RuntimeActionFn,
    free_string: rpi_plugin_sdk::FreeStringFn,
    user_data: *mut c_void,
}

// SAFETY: 宿主保证 `PluginApi` 的字段在其注册生命周期内有效；`user_data`
// 是该注册的身份指针，只被原样回传，不解引用。
unsafe impl Send for Host {}
unsafe impl Sync for Host {}

impl Host {
    /// 从注册时的 `PluginApi` 取出调用通道。
    pub fn new(api: &PluginApi) -> Self {
        Self {
            runtime_action: api.runtime_action,
            free_string: api.free_string,
            user_data: api.user_data,
        }
    }

    /// 调用一个宿主运行时动作，返回解析后的 JSON。
    pub fn call(&self, action: RuntimeActionId, args: Value) -> Result<Value, String> {
        let request = args.to_string();
        let request = StbString::from_string(request);
        let mut out = StbString::empty();
        let code = (self.runtime_action)(
            action as u32,
            rpi_plugin_sdk::StbStringRef {
                ptr: request.ptr,
                len: request.len,
            },
            &mut out,
            self.user_data,
        );
        // 请求串是我们分配、传给宿主的；宿主按借用处理，所以这里自己回收。
        unsafe { (self.free_string)(request) };
        let text = if out.is_empty() {
            String::new()
        } else {
            unsafe { out.to_string_lossy() }
        };
        // 响应串由插件释放。
        unsafe { (self.free_string)(out) };
        if code != 0 {
            return Err(if text.trim().is_empty() {
                format!("宿主动作 {action:?} 失败（code={code}）")
            } else {
                text
            });
        }
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(&text)
            .map_err(|err| format!("宿主动作 {action:?} 返回非法 JSON: {err}"))
    }

    /// 读取当前活跃工具名列表。
    pub fn active_tools(&self) -> Result<Vec<String>, String> {
        let value = self.call(RuntimeActionId::GetActiveTools, json!({}))?;
        value
            .get("tools")
            .and_then(Value::as_array)
            .ok_or_else(|| "宿主未返回活跃工具列表".to_string())
            .map(|list| {
                list.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
    }

    /// 替换活跃工具名列表。
    pub fn set_active_tools(&self, tools: &[String]) -> Result<(), String> {
        self.call(RuntimeActionId::SetActiveTools, json!({ "tools": tools }))?;
        Ok(())
    }

    /// 读取当前模型的 `(provider, model)`。
    ///
    /// 读取失败返回 `None`，调用方按需降级。用于进入模式前记录前态，
    /// 以便退出时还原。
    pub fn execution_context(&self) -> Result<(String, String), String> {
        let value = self.call(RuntimeActionId::GetExecutionContext, json!({}))?;
        let model = value
            .get("model")
            .ok_or_else(|| "宿主未返回 model 字段".to_string())?;
        let model_id = model
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| "宿主返回的 model 缺少 id".to_string())?
            .to_string();
        let provider = model
            .get("provider")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_default();
        Ok((provider, model_id))
    }

    /// 切换模型；`provider` 可省略（宿主按 id 解析）。
    ///
    /// 参数形状在不同宿主版本上可能不同，因此按候选形状依次尝试，第一个成功即用。
    pub fn set_model(&self, provider: Option<&str>, model: &str) -> Result<(), String> {
        let attempts = [
            json!({ "provider": provider, "model": model }),
            json!({ "model": model }),
            json!({ "providerID": provider, "modelID": model }),
            json!({ "id": model }),
        ];
        let mut last = String::from("无可用参数形状");
        for args in attempts {
            match self.call(RuntimeActionId::SetModel, args) {
                Ok(_) => return Ok(()),
                Err(err) => last = err,
            }
        }
        Err(last)
    }

    /// 追加一条自定义会话条目（用于持久化角色状态）。
    pub fn append_entry(&self, custom_type: &str, data: Value) -> Result<(), String> {
        self.call(
            RuntimeActionId::AppendEntry,
            json!({ "customType": custom_type, "data": data }),
        )?;
        Ok(())
    }

    /// 读取当前分支上某类自定义条目的历史（由旧到新）。
    pub fn branch_entries(&self, custom_type: &str) -> Result<Vec<Value>, String> {
        let value = self.call(
            RuntimeActionId::GetSessionBranch,
            json!({ "customTypes": [custom_type] }),
        )?;
        // 老宿主可能忽略过滤，必须确认 filtered == true。
        if value.get("filtered").and_then(Value::as_bool) != Some(true) {
            return Err("宿主未确认按 customType 过滤".to_string());
        }
        Ok(value
            .get("entries")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default())
    }

    /// 在宿主状态栏发布一条短状态（TUI 页脚）。无 UI 的宿主会接受但不显示。
    pub fn set_status(&self, key: &str, value: &str) -> Result<(), String> {
        self.call(
            RuntimeActionId::SetStatus,
            json!({ "key": key, "value": value }),
        )?;
        Ok(())
    }

    /// 以用户身份向主 Agent 提交一条消息（`SendUserMessage`）。
    pub fn send_user_message(&self, text: &str) -> Result<(), String> {
        self.call(RuntimeActionId::SendUserMessage, json!({ "text": text }))?;
        Ok(())
    }
}
