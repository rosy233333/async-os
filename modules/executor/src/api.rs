use crate::{
    flags::WaitStatus, futex::futex_wake, send_signal_to_process, send_signal_to_thread,
    CurrentExecutor, Executor, KERNEL_EXECUTOR, KERNEL_EXECUTOR_ID, KERNEL_PAGE_TABLE_TOKEN,
    PID2PC, TID2TASK, UTRAP_HANDLER,
};
use alloc::{boxed::Box, string::String, sync::Arc};
use axsignal::signal_no::SignalNo;
use core::{future::Future, ops::Deref, pin::Pin};
use spinlock::SpinNoIrq;
pub use task_api::*;
use taskctx::TaskKind;

// Initializes the executor (for the primary CPU).
pub fn init(utrap_handler: fn() -> Pin<Box<dyn Future<Output = isize> + 'static>>) {
    info!("Initialize executor...");
    // taskctx::init();
    vdso::init();
    UTRAP_HANDLER.init_by(utrap_handler);
    // let mut scheduler = Scheduler::new();
    // scheduler.init();
    // KERNEL_SCHEDULER.init_by(Arc::new(SpinNoIrq::new(scheduler)));
    let kexecutor = Arc::new(Executor::new_init());
    KERNEL_EXECUTOR.init_by(kexecutor.clone());
    unsafe { CurrentExecutor::init_current(kexecutor) };
    #[cfg(feature = "irq")]
    task_api::init();
    info!("  use {} scheduler.", Scheduler::scheduler_name());
}

#[cfg(feature = "smp")]
/// Initializes the executor for secondary CPUs.
pub fn init_secondary() {
    assert!(KERNEL_EXECUTOR.is_init());
    // taskctx::init();
    let kexecutor = KERNEL_EXECUTOR.clone();
    unsafe { CurrentExecutor::init_current(kexecutor) };
}

pub fn current_task_may_uninit() -> Option<CurrentTask> {
    CurrentTask::try_get()
}

pub fn current_task() -> CurrentTask {
    CurrentTask::get()
}

pub async fn current_executor() -> Arc<Executor> {
    let current_task = current_task();
    // 内核任务 pid 与 C8 内核进程项一致为 0；纯内核 app 尚未登记用户进程时
    // PID2PC[0] 可能不存在，内核任务应直接取得内核 Executor。
    if current_task.get_process_id() == KERNEL_EXECUTOR_ID {
        return KERNEL_EXECUTOR.clone();
    }
    let current_process = Arc::clone(
        PID2PC
            .lock()
            .await
            .get(&current_task.get_process_id())
            .unwrap(),
    );
    current_process
}

/// 创建一个不自动发布的纯内核任务。
///
/// 任务固定 pid 0、内核地址空间，不登记 `signal_modules`/`TID2TASK`，创建后为
/// `Ready` 但不入调度器队列。调用方在完成必要的登记或初始化后负责首次
/// `push_task`/`push_task_into_process`；需要创建后立即发布的纯内核任务使用
/// [`spawn`]/[`spawn_raw`]。纯内核任务可通过 Future 返回或 [`exit`] 结束。
pub fn new_kernel_task<F, T>(f: F, name: String) -> TaskRef
where
    F: FnOnce() -> T,
    T: Future<Output = isize> + 'static,
{
    Arc::new(Task::new(TaskInner::new(
        name,
        KERNEL_EXECUTOR_ID,
        Arc::new(SpinNoIrq::new(Scheduler::new())),
        0,
        Box::pin(f()),
    )))
}

/// 与 `new_kernel_task` 一样不发布；首次 poll 不主动开 IRQ，供 idle 使用。
pub fn new_kernel_task_irq_off(fut: impl Future<Output = isize> + 'static, name: String) -> TaskRef {
    Arc::new(Task::new(TaskInner::new_with_initial_irq(
        name,
        KERNEL_EXECUTOR_ID,
        Arc::new(SpinNoIrq::new(Scheduler::new())),
        0,
        Box::pin(fut),
        false,
    )))
}

/// 创建一个不自动发布的启动期纯内核任务。
///
/// 与 [`new_kernel_task`] 相同，不登记 `signal_modules`/`TID2TASK`；额外的区别是
/// 使用内核页表 token，并创建为 `Running`，供每 CPU 的初始 boot 任务和 K 使用。
/// 调用方仍负责登记（K 用 `register_shadow_task`，boot 交给调度器入口）。
pub fn new_kernel_task_init<F, T>(f: F, name: String) -> TaskRef
where
    F: FnOnce() -> T,
    T: Future<Output = isize> + 'static,
{
    let task = new_kernel_task(f, name);
    task.set_page_table_token(*KERNEL_PAGE_TABLE_TOKEN);
    task.set_state(TaskState::Running);
    task
}

/// Spawns a new task with the given parameters.
///
/// Returns the task reference.
///
/// 这是纯内核任务：固定 pid 0、内核地址空间，且不登记 `signal_modules`/`TID2TASK`。
/// 创建后立即发布；通过 Future 返回或 [`exit`] 结束。需要运行在目标用户进程地址空间、并登记进程内信息的任务使用
/// [`Executor::new_ktask`]。
pub fn spawn_raw<F, T>(f: F, name: String) -> TaskRef
where
    F: FnOnce() -> T,
    T: Future<Output = isize> + 'static,
{
    let task = new_kernel_task(f, name.clone());
    // scheduler.lock().add_task(task.clone());
    let res = libvsched2::api::push_task_into_current(Arc::into_raw(task.clone()) as *const ());
    assert!(res);
    debug!(
        "spawn task: {} @ {:#x}",
        name,
        Arc::into_raw(task.clone()) as usize
    );
    task
}

/// 按构造时的成员身份清理，最终由调度器完成状态迁移和退出发布。
pub async fn exit(exit_code: isize) {
    let curr = current_task();
    let curr_id = curr.id().as_u64();
    info!(
        "exit task id {} {:?} with code _{}_",
        curr_id, curr.kind(), exit_code
    );
    match curr.kind() {
        TaskKind::KernelOnly => {}
        TaskKind::ProcessKernel => {
            let executor = current_executor().await;
            unregister_member(&executor, curr_id).await;
        }
        TaskKind::UserThread => exit_user_thread(&curr, exit_code).await,
    }
    curr.set_exit_code(exit_code);
    exit_current().await;
    unreachable!("scheduler exit returned");
}

async fn unregister_member(executor: &Executor, id: u64) {
    executor.signal_modules.lock().await.remove(&id);
}

// 这里直接将进程从 PID2PC 中删除会导致问题
// 因为当两个核并行时，这里的还没有回到调度函数，
// 其它核上运行的父进程 wait 到这个任务后，将会把进程释放掉，页表也会失效
// 这个核此时才回到调度函数，就会产生页错误
// 1. 把删除的操作放到 wait_pid 那里进行，同样会导致这个问题，因为没有保证在这个核上运行的任务已经回到了调度函数
// 2. 在这里更换页表，并且关闭中断，若产生中断，则下一次恢复执行时，会继续使用原来的页表
async fn exit_user_thread(curr: &CurrentTask, exit_code: isize) {
    let curr_id = curr.id().as_u64();

    let current_executor = current_executor().await;

    let exit_signal = current_executor
        .signal_modules
        .lock()
        .await
        .get(&curr_id)
        .unwrap()
        .get_exit_signal();

    if exit_signal.is_some() || curr.is_leader() {
        let parent = current_executor.get_parent();
        if parent != KERNEL_EXECUTOR_ID {
            // send exit signal
            let signal = if exit_signal.is_some() {
                exit_signal.unwrap()
            } else {
                SignalNo::SIGCHLD
            };
            send_signal_to_process(parent as isize, signal as isize, None)
                .await
                .unwrap();
        }
    }

    // clear_child_tid 的值不为 0，则将这个用户地址处的值写为0
    let clear_child_tid = curr.get_clear_child_tid();
    if clear_child_tid != 0 {
        // 先确认是否在用户空间
        if current_executor
            .manual_alloc_for_lazy(clear_child_tid.into())
            .await
            .is_ok()
        {
            unsafe {
                *(clear_child_tid as *mut i32) = 0;
                // TODO:
                let _ = futex_wake(clear_child_tid.into(), 0, 1).await;
            }
        }
    }
    if curr.is_leader() {
        loop {
            let mut all_exited = true;
            for task in current_executor.tasks.lock().await.deref() {
                if !task.is_leader() && task.state() != TaskState::Exited {
                    all_exited = false;
                    send_signal_to_thread(task.id().as_u64() as isize, SignalNo::SIGKILL as isize)
                        .await
                        .unwrap();
                }
            }
            if !all_exited {
                yield_now().await;
            } else {
                break;
            }
        }
        TID2TASK.lock().await.remove(&curr_id);
        current_executor.exit_main_task().await;
        current_executor.tasks.lock().await.clear();

        current_executor.fd_manager.fd_table.lock().await.clear();

        current_executor.signal_modules.lock().await.clear();

        let mut pid2pc = PID2PC.lock().await;
        let kernel_executor = &*KERNEL_EXECUTOR;
        // 将子进程交给idle进程
        // process.memory_set = Arc::clone(&kernel_process.memory_set);
        for child in current_executor.children.lock().await.deref() {
            child.set_parent(KERNEL_EXECUTOR_ID);
            kernel_executor
                .children
                .lock()
                .await
                .push(Arc::clone(child));
        }
        if let Some(parent_process) = pid2pc.get(&current_executor.get_parent()) {
            parent_process.set_vfork_block(false).await;
        }
        pid2pc.remove(&current_executor.pid());
        drop(pid2pc);
        // 在这里直接更换为内核页表，并且关闭中断
        axhal::arch::disable_irqs();
        unsafe {
            axhal::arch::write_page_table_root0((*crate::KERNEL_PAGE_TABLE_TOKEN).into());
        };
        current_executor.set_exit_code(exit_code);
        current_executor.set_zombie(true);
        drop(current_executor);
    } else {
        TID2TASK.lock().await.remove(&curr_id);
        // 从进程中删除当前线程
        let mut tasks = current_executor.tasks.lock().await;
        let len = tasks.len();
        for index in 0..len {
            if tasks[index].id().as_u64() == curr_id {
                tasks.remove(index);
                break;
            }
        }
        drop(tasks);
        unregister_member(&current_executor, curr_id).await;
    }
}

/// Spawns a new task with the default parameters.
///
/// The default task name is an empty string. The default task stack size is
/// [`axconfig::TASK_STACK_SIZE`].
///
/// Returns the task reference.
pub fn spawn<F, T>(f: F) -> TaskRef
where
    F: FnOnce() -> T,
    T: Future<Output = isize> + 'static,
{
    spawn_raw(f, "".into())
}

/// Set the priority for current task.
///
/// The range of the priority is dependent on the underlying scheduler. For
/// example, in the [CFS] scheduler, the priority is the nice value, ranging from
/// -20 to 19.
///
/// Returns `true` if the priority is set successfully.
///
/// [CFS]: https://en.wikipedia.org/wiki/Completely_Fair_Scheduler
pub fn set_priority(prio: isize) -> bool {
    // let curr = current_task();
    // let scheduler = curr.get_scheduler();
    // let mut scheduler_guard = scheduler.lock();
    // scheduler_guard.set_priority(current_task().as_task_ref(), prio)
    false
}

/// 在当前进程找对应的子进程，并等待子进程结束
/// 若找到了则返回对应的pid
/// 否则返回一个状态
///
/// # Safety
///
/// 保证传入的 ptr 是有效的
pub async unsafe fn wait_pid(pid: i32, exit_code_ptr: *mut i32) -> Result<u64, WaitStatus> {
    // 获取当前进程
    let curr_process = current_executor().await;
    let mut exit_task_id: usize = 0;
    let mut answer_id: u64 = 0;
    let mut answer_status = WaitStatus::NotExist;
    for (index, child) in curr_process.children.lock().await.iter().enumerate() {
        if pid <= 0 {
            if pid == 0 {
                axlog::warn!("Don't support for process group.");
            }
            // 任意一个进程结束都可以的
            answer_status = WaitStatus::Running;
            if let Some(exit_code) = child.get_code_if_exit() {
                answer_status = WaitStatus::Exited;
                info!("wait pid _{}_ with code _{}_", child.pid(), exit_code);
                exit_task_id = index;
                if !exit_code_ptr.is_null() {
                    unsafe {
                        // 因为没有切换页表，所以可以直接填写
                        *exit_code_ptr = (exit_code as i32) << 8;
                    }
                }
                answer_id = child.pid();
                break;
            }
        } else if child.pid() == pid as u64 {
            // 找到了对应的进程
            if let Some(exit_code) = child.get_code_if_exit() {
                answer_status = WaitStatus::Exited;
                info!("wait pid _{}_ with code _{:?}_", child.pid(), exit_code);
                exit_task_id = index;
                if !exit_code_ptr.is_null() {
                    unsafe {
                        *exit_code_ptr = (exit_code as i32) << 8;
                        // 用于WEXITSTATUS设置编码
                    }
                }
                answer_id = child.pid();
            } else {
                answer_status = WaitStatus::Running;
            }
            break;
        }
    }
    // 若进程成功结束，需要将其从父进程的children中删除
    if answer_status == WaitStatus::Exited {
        curr_process.children.lock().await.remove(exit_task_id);
        return Ok(answer_id);
    }
    Err(answer_status)
}
