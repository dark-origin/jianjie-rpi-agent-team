//! 工具运行时：句柄、状态机与 `poll` 驱动的后台执行。
//!
//! `execute` 必须立即返回句柄，真正工作放在后台线程；`poll` 读取共享状态，
//! 保持非阻塞并观察取消标志。

pub mod progress;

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

/// 任务图：整个进程共享一张。
///
/// # 为什么是进程级
///
/// 早先按 `sessionId` 分图，出现了与模式状态完全同类的错位：命令侧与工具侧
/// 拿到的 `sessionId` 可能不同（真实 UUID / `ephemeral` / 缺失），于是
/// `agent_plan set` 建好的图，`agent_dispatch` 读不到，报「任务图为空」。
///
/// 与模式状态同理——**一个 rpi 进程同一时刻只可能有一张在跑的图**：节点状态、
/// 运行标记、波次抢占都是进程级资源。分会话存储没有收益，只会制造键不匹配。
#[derive(Default)]
pub struct GraphSlot {
    pub graph: crate::domain::graph::Graph,
}

/// 进程级任务图。
static GRAPH: Mutex<Option<GraphSlot>> = Mutex::new(None);

/// 在全局任务图上做一次读改写，**改动后自动落盘**。
///
/// `session` 参数保留以兼容既有调用方，**不参与定位**。
///
/// 自动保存放这里而不是各个调用点：图有 7 处读写入口，逐个加保存必然
/// 漏掉某一个。集中到唯一的访问函数后，「只要图变了就一定会写盘」成为
/// 结构保证。
pub fn with_graph<R>(session: Option<&str>, f: impl FnOnce(&mut GraphSlot) -> R) -> R {
    let mut guard = GRAPH.lock().unwrap_or_else(|p| p.into_inner());
    let slot = guard.get_or_insert_with(GraphSlot::default);
    // 版本号用于判断本次调用是否真的改动了图：纯读（如 show）不必写盘。
    let before = slot.graph.generation;
    let out = f(slot);
    let changed = slot.graph.generation != before;
    let snapshot = slot.graph.clone();
    drop(guard);

    // 锁外落盘：写文件较慢，不应占着图锁。
    if changed {
        if let Ok(cwd) = std::env::current_dir() {
            crate::domain::graph_store::save(&cwd, session, &snapshot);
        }
    }
    out
}

/// 从磁盘恢复任务图（会话启动时调用一次）。
///
/// 已有内存图时不覆盖：内存里的永远比磁盘新。
/// `session` 由调用方提供；注册期拿不到会话标识时传 `None`，
/// 会退化为 `__default__.json`。
pub fn restore_graph_from_disk(session: Option<&str>) {
    let mut guard = GRAPH.lock().unwrap_or_else(|p| p.into_inner());
    if guard.as_ref().is_some_and(|s| !s.graph.nodes.is_empty()) {
        return;
    }
    let Ok(cwd) = std::env::current_dir() else {
        let _ = guard.get_or_insert_with(GraphSlot::default);
        return;
    };
    match crate::domain::graph_store::load(&cwd, session) {
        Some(graph) => {
            *guard = Some(GraphSlot { graph });
        }
        None => {
            let _ = guard.get_or_insert_with(GraphSlot::default);
        }
    }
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
