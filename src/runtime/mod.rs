//! 工具运行时：句柄、状态机与 `poll` 驱动的后台执行。
//!
//! `execute` 必须立即返回句柄，真正工作放在后台线程；`poll` 读取共享状态，
//! 保持非阻塞并观察取消标志。

pub mod progress;

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use rpi_plugin_sdk::handles::ToolHandles;
use rpi_plugin_sdk::StepHandle;

/// 一次工具调用的执行状态。
pub enum State {
    /// 后台仍在跑。
    Running,
    /// 终态：成功结果 JSON。
    Done(String),
    /// 终态：错误文案。
    Err(String),
}

/// 一次调用的共享槽。
pub struct Slot {
    pub cancelled: Arc<AtomicBool>,
    state: Mutex<State>,
    /// 进度文案，供 Pending 阶段回显。
    progress: Mutex<String>,
    /// 结构化状态板；`Some` 时优先于纯文本进度。
    board: Mutex<Option<Arc<crate::runtime::progress::Board>>>,
}

impl Slot {
    pub fn new(cancelled: Arc<AtomicBool>) -> Self {
        Self {
            cancelled,
            state: Mutex::new(State::Running),
            progress: Mutex::new(String::new()),
            board: Mutex::new(None),
        }
    }

    /// 安装状态板，后续进度以它为唯一来源。
    pub fn install_board(&self, board: Arc<crate::runtime::progress::Board>) {
        *self.board.lock().unwrap_or_else(|p| p.into_inner()) = Some(board);
    }

    /// 取状态板（若已安装）。
    pub fn board(&self) -> Option<Arc<crate::runtime::progress::Board>> {
        self.board.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    pub fn finish(&self, state: State) {
        *self.state.lock().unwrap_or_else(|p| p.into_inner()) = state;
    }

    /// 读取当前状态；返回 `None` 表示仍在运行。
    ///
    /// # 为什么要幂等
    ///
    /// 宿主可能多次调用 `poll`。早先这里取走终态后把状态重置为
    /// `Running`，于是第二次 poll 会谎报「还在运行」，把已经拿到的结果
    /// 丢掉，界面表现为「工具成功但内容为空」。终态一旦产生就一直保持，
    /// 直到 `destroy` 移除句柄——那才是唯一的清理点（SDK 保证 destroy
    /// 在驱动器看到 Done/Err 后正好调用一次）。
    pub fn take_terminal(&self) -> Option<State> {
        let guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        match &*guard {
            State::Running => None,
            State::Done(text) => Some(State::Done(text.clone())),
            State::Err(text) => Some(State::Err(text.clone())),
        }
    }

    pub fn progress(&self) -> String {
        self.progress
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn set_progress(&self, text: impl Into<String>) {
        *self.progress.lock().unwrap_or_else(|p| p.into_inner()) = text.into();
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

/// 所有工具的句柄表（进程级共享，句柄本身唯一）。
pub static HANDLES: ToolHandles<Arc<Slot>> = ToolHandles::new();

/// 每个会话一张任务图；session 变化时重置。
#[derive(Default)]
pub struct SessionGraph {
    pub session: Option<String>,
    pub graph: crate::domain::graph::Graph,
}

/// 会话图注册表。
pub static GRAPHS: Mutex<Option<BTreeMap<String, SessionGraph>>> = Mutex::new(None);

/// 会话键：无会话 id 时退化为单一键，保证旧宿主仍可用。
///
/// # 为什么要归一化 `ephemeral`
///
/// 宿主对**无持久会话**的场景会下发 `sessionId = "ephemeral"`，但命令回调
/// 与工具回调并不总是拿到同一个值：`/mode` 命令可能拿到真实 sessionId，
/// 而 `agent_task` 拿到 `ephemeral`（或反之）。两者一旦不同，模式写入与
/// 白名单校验就落在两个不同的键上，表现出来就是「明明进了编排模式，派发却
/// 报白名单为空」。
///
/// 这些无标识的会话本就不该区分，统一归为 `__default__` 后，命令与工具
/// 必然命中同一份状态。
pub fn session_key(session: Option<&str>) -> String {
    match session.map(str::trim) {
        None | Some("") | Some("ephemeral") => "__default__".to_string(),
        Some(other) => other.to_string(),
    }
}

/// 在会话作用域内操作图。
pub fn with_graph<R>(session: Option<&str>, f: impl FnOnce(&mut SessionGraph) -> R) -> R {
    let key = session_key(session);
    let mut guard = GRAPHS.lock().unwrap_or_else(|p| p.into_inner());
    let map = guard.get_or_insert_with(BTreeMap::new);
    let entry = map.entry(key.clone()).or_default();
    // 记录本图所属会话，供排错与 stale 校验使用。
    if entry.session.as_deref() != Some(key.as_str()) {
        entry.session = Some(key);
    }
    f(entry)
}

/// 新建并登记一次调用的句柄。
pub fn spawn_slot() -> (StepHandle, Arc<Slot>) {
    let cancelled = Arc::new(AtomicBool::new(false));
    let slot = Arc::new(Slot::new(cancelled));
    let handle = HANDLES.insert(slot.clone());
    (handle, slot)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 缺失、空串、`ephemeral` 都必须归为同一个键。
    ///
    /// 这是「进了模式但派发说白名单为空」的根因回归测试：宿主给命令与工具
    /// 下发的 sessionId 不一致时，两边必须落到同一个状态桶里。
    #[test]
    fn session_key_normalizes_identity_less_sessions() {
        assert_eq!(session_key(None), "__default__");
        assert_eq!(session_key(Some("")), "__default__");
        assert_eq!(session_key(Some("   ")), "__default__");
        assert_eq!(session_key(Some("ephemeral")), "__default__");
    }

    /// 真实会话 id 必须原样保留，否则不同会话会互相覆盖状态。
    #[test]
    fn session_key_keeps_real_ids() {
        let id = "01a278d2-7cc0-7363-9ad1-ea9e56da1faa";
        assert_eq!(session_key(Some(id)), id);
    }

    /// 回归：终态必须幂等。宿主多次 poll 时，第二次不能谎报「还在运行」，
    /// 否则结果会丢，界面表现为「工具成功但内容为空」。
    #[test]
    fn take_terminal_is_idempotent() {
        let cancelled = Arc::new(AtomicBool::new(false));
        let slot = Slot::new(cancelled);
        slot.finish(State::Done("payload".to_string()));

        let first = slot.take_terminal();
        let second = slot.take_terminal();
        let third = slot.take_terminal();

        assert!(matches!(first, Some(State::Done(ref t)) if t == "payload"));
        assert!(matches!(second, Some(State::Done(ref t)) if t == "payload"));
        assert!(matches!(third, Some(State::Done(ref t)) if t == "payload"));
    }

    /// 错误终态同样幂等。
    #[test]
    fn take_terminal_error_is_idempotent() {
        let cancelled = Arc::new(AtomicBool::new(false));
        let slot = Slot::new(cancelled);
        slot.finish(State::Err("boom".to_string()));
        assert!(matches!(slot.take_terminal(), Some(State::Err(ref m)) if m == "boom"));
        assert!(matches!(slot.take_terminal(), Some(State::Err(ref m)) if m == "boom"));
    }

    /// 运行中必须返回 None，不能被终态逻辑误判。
    #[test]
    fn running_slot_has_no_terminal() {
        let cancelled = Arc::new(AtomicBool::new(false));
        let slot = Slot::new(cancelled);
        assert!(slot.take_terminal().is_none());
    }
}
