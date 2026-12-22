//! C8 per-CPU K 的创建与登记。
//!
//! K 的现场由 trap 入口写入，不使用内核栈；这里只负责创建普通内核任务、
//! 设置优先级、登记到 vsched2，并保存 Arc 引用直到 CPU 下线。

use core::sync::atomic::{AtomicPtr, Ordering};

use alloc::{boxed::Box, sync::Arc};
use executor::KERNEL_EXECUTOR;
use taskctx::{SchedPolicy, SchedStatus};

static K_TASKS: [AtomicPtr<()>; axconfig::SMP] =
    [const { AtomicPtr::new(core::ptr::null_mut()) }; axconfig::SMP];

/// 在当前 CPU 的初始化流中创建并登记 K。
///
/// 当前每次启动只调用一次；K 的 Arc 由 `K_TASKS` 持有，直到 CPU 下线。
pub(crate) fn init_current_cpu() {
    let cpu = axhal::cpu::this_cpu_id();
    assert!(cpu < K_TASKS.len(), "invalid current CPU id {cpu}");
    assert!(
        K_TASKS[cpu].load(Ordering::Acquire).is_null(),
        "K already registered on CPU {cpu}"
    );

    // 初始化期使用同步任务构造路径；K 不进入 TID2TASK/signal 表，也不需要内核栈。
    let task = KERNEL_EXECUTOR.new_ktask_init("k-shadow".into(), Box::pin(async { 0 }));
    assert!(!task.have_stack_ctx(), "K must start as Coroutine");
    task.set_sched_status(SchedStatus {
        policy: SchedPolicy::SCHED_FIFO,
        // vsched2 C8 的 LOWEST_PRIORITY；K 不进就绪队列，不参与优先级选择。
        priority: 15,
    });

    let ptr = Arc::into_raw(task) as *mut ();
    assert!(
        libvsched2::register_shadow_task(cpu, ptr),
        "register_shadow_task failed on CPU {cpu}"
    );
    K_TASKS[cpu].store(ptr, Ordering::Release);
}
