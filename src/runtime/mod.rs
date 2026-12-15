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
    pub fn take_terminal(&self) -> Option<State> {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        match &*guard {
            State::Running => None,
            State::Done(text) => {
                let text = text.clone();
                *guard = State::Running;
                Some(State::Done(text))
            }
            State::Err(text) => {
                let text = text.clone();
                *guard = State::Running;
                Some(State::Err(text))
            }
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
pub fn session_key(session: Option<&str>) -> String {
    session.unwrap_or("__default__").to_string()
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
