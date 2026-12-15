//! 子进程树管理：确保取消与超时能杀掉**整棵**进程树，而不只是直接子进程。
//!
//! # 为什么允许 unsafe
//!
//! 两套平台机制都只能走系统调用：Windows 的 Job Object 需 `CreateJobObjectW`
//! 等 kernel32 函式与裸句柄，Unix 的 `kill(2)` 需按负 pid 向进程组发信号。
//! 这些调用无法用标准库表达，因此本模块与 `abi.rs` 一样单独放开 `unsafe_code`，
//! 其余模块继续 `deny`。
#![allow(unsafe_code)]
//!
//! 直接 `child.kill()` 只终止直接子进程。子代理内部若跑了 `npm run build`
//! 这类会派生的命令，孙进程会被孤儿化并继续占用文件锁、端口与 CPU。
//!
//! 两套平台机制：
//!
//! | 平台 | 机制 | 覆盖范围 |
//! |---|---|---|
//! | Unix | `setsid` 新建进程组 | 组内所有后代 |
//! | Windows | 隐藏 Job Object（`KILL_ON_JOB_CLOSE`） | Job 内所有后代 |
//!
//! Unix 侧进程组在子进程退出后仍然存在，可直接按组发信号；Windows 侧 Job
//! 句柄必须在子进程存活期间创建并保持打开，`Drop` 时关句柄即连带终止。

use std::process::{Child, Command};

/// 把即将启动的命令放进独立进程组 / Job，便于整树回收。
///
/// Unix：调用 `setsid` 使子进程成为新进程组组长。注意这也会脱离控制终端，
/// 对一次性 worker 是期望行为。
#[cfg(unix)]
pub fn isolate_kill_tree(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    // process_group(0) 等价于让子进程自成一个新进程组，其 pid 即组 id。
    command.process_group(0);
}

/// Windows 侧不需要在命令上做标记，改由 [`ProcessTree::attach`] 建 Job。
#[cfg(windows)]
pub fn isolate_kill_tree(_command: &mut Command) {}

/// 进程树句柄：持有时可整树终止。
///
/// Unix 只记录进程组 id，不持有额外资源；Windows 持有 Job Object 句柄，
/// 丢弃时关闭句柄即终止仍在 Job 内的后代（`KILL_ON_JOB_CLOSE`）。
pub struct ProcessTree {
    #[cfg(unix)]
    pgid: i32,
    #[cfg(windows)]
    job: Option<win_job::Job>,
}

impl ProcessTree {
    /// 在子进程启动后立即挂接。
    ///
    /// Windows 必须尽快调用：子进程若在挂接前就派生了后代，那些后代不在 Job 内，
    /// 无法被整树终止。
    pub fn attach(child: &Child) -> Self {
        #[cfg(unix)]
        {
            // 子进程已 setsid，其 pid 即进程组 id。
            Self {
                pgid: child.id() as i32,
            }
        }
        #[cfg(windows)]
        {
            Self {
                job: win_job::Job::create_for(child.id()).ok(),
            }
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = child;
            Self {}
        }
    }

    /// 终止整棵进程树。重复调用是安全的。
    pub fn kill(&self) {
        #[cfg(unix)]
        {
            // 负号表示「整个进程组」。即使组长已退出，组内其余成员仍会收到信号。
            unsafe {
                libc_kill(-self.pgid, 9);
            }
        }
        #[cfg(windows)]
        {
            if let Some(job) = &self.job {
                job.terminate();
            }
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = self;
        }
    }
}

/// 最小 libc 绑定：只为 `kill(2)`，避免为一个函数引入 libc 依赖。
#[cfg(unix)]
mod libc_kill_impl {
    extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }

    /// 发送信号；返回值忽略（进程组可能已全部退出）。
    pub fn kill(pid: i32, sig: i32) {
        unsafe {
            kill(pid, sig);
        }
    }
}

#[cfg(unix)]
use libc_kill_impl::kill as libc_kill;

/// Windows Job Object 封装。
#[cfg(windows)]
mod win_job {
    use std::ffi::c_void;

    /// Job Object 句柄；丢弃即关闭，触发 `KILL_ON_JOB_CLOSE`。
    pub struct Job {
        handle: *mut c_void,
    }

    // 句柄本身可跨线程移动；Job 的终止语义与线程无关。
    unsafe impl Send for Job {}
    unsafe impl Sync for Job {}

    #[repr(C)]
    struct BasicLimitInformation {
        per_process_user_time_limit: i64,
        per_job_user_time_limit: i64,
        limit_flags: u32,
        minimum_working_set_size: usize,
        maximum_working_set_size: usize,
        active_process_limit: u32,
        affinity: usize,
        priority_class: u32,
        scheduling_class: u32,
    }

    #[repr(C)]
    struct IoCounters {
        read_operation_count: u64,
        write_operation_count: u64,
        other_operation_count: u64,
        read_transfer_count: u64,
        write_transfer_count: u64,
        other_transfer_count: u64,
    }

    #[repr(C)]
    struct ExtendedLimitInformation {
        basic_limit_information: BasicLimitInformation,
        io_info: IoCounters,
        process_memory_limit: usize,
        job_memory_limit: usize,
        peak_process_memory_used: usize,
        peak_job_memory_used: usize,
    }

    /// `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`
    const KILL_ON_JOB_CLOSE: u32 = 0x2000;
    /// `JobObjectExtendedLimitInformation`
    const EXTENDED_LIMIT_CLASS: i32 = 9;
    /// `PROCESS_SET_QUOTA | PROCESS_TERMINATE`
    const JOB_RIGHTS: u32 = 0x0100 | 0x0001;

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateJobObjectW(attrs: *mut c_void, name: *const u16) -> *mut c_void;
        fn SetInformationJobObject(
            job: *mut c_void,
            info_class: i32,
            info: *mut c_void,
            len: u32,
        ) -> i32;
        fn AssignProcessToJobObject(job: *mut c_void, process: *mut c_void) -> i32;
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
        fn TerminateJobObject(job: *mut c_void, exit_code: u32) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }

    impl Job {
        /// 创建一个绑定子进程的 Job；任一步失败都返回 `Err`，调用方退回单进程杀。
        pub fn create_for(pid: u32) -> Result<Self, String> {
            unsafe {
                let handle = CreateJobObjectW(std::ptr::null_mut(), std::ptr::null());
                if handle.is_null() {
                    return Err("CreateJobObjectW 失败".to_string());
                }
                let job = Job { handle };

                let mut info: ExtendedLimitInformation = std::mem::zeroed();
                info.basic_limit_information.limit_flags = KILL_ON_JOB_CLOSE;
                let ok = SetInformationJobObject(
                    job.handle,
                    EXTENDED_LIMIT_CLASS,
                    &mut info as *mut _ as *mut c_void,
                    std::mem::size_of::<ExtendedLimitInformation>() as u32,
                );
                if ok == 0 {
                    return Err("SetInformationJobObject 失败".to_string());
                }

                let process = OpenProcess(JOB_RIGHTS, 0, pid);
                if process.is_null() {
                    return Err("OpenProcess 失败".to_string());
                }
                let assigned = AssignProcessToJobObject(job.handle, process);
                CloseHandle(process);
                if assigned == 0 {
                    return Err("AssignProcessToJobObject 失败".to_string());
                }
                Ok(job)
            }
        }

        /// 终止 Job 内所有进程。
        pub fn terminate(&self) {
            unsafe {
                TerminateJobObject(self.handle, 1);
            }
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            unsafe {
                // 关闭句柄时 KILL_ON_JOB_CLOSE 生效，回收残留后代。
                CloseHandle(self.handle);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn isolate_sets_process_group() {
        // 只验证调用不 panic；进程组正确性由集成测试覆盖。
        let mut command = Command::new("echo");
        isolate_kill_tree(&mut command);
    }

    #[cfg(windows)]
    #[test]
    fn isolate_is_noop_on_windows() {
        let mut command = Command::new("cmd");
        isolate_kill_tree(&mut command);
    }
}
