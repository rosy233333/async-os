//! C7/C8 per-CPU trap handler 的创建与登记。
//!
//! handler 是普通内核任务，初始为空闲的 `Coroutine`，登记后由调度器置 `Blocked`；
//! 它只消费登记 CPU 的 trap 队列，不创建子服务任务，也不阻塞在业务处理上。

use core::sync::atomic::{AtomicPtr, Ordering};

use alloc::{boxed::Box, sync::Arc};
use executor::KERNEL_EXECUTOR;
use taskctx::{SchedPolicy, SchedStatus};

static HANDLER_TASKS: [AtomicPtr<()>; axconfig::SMP] =
    [const { AtomicPtr::new(core::ptr::null_mut()) }; axconfig::SMP];

/// 在当前 CPU 的初始化流中创建并登记唯一 handler。
pub(crate) fn init_current_cpu() {
    let cpu = axhal::cpu::this_cpu_id();
    assert!(cpu < HANDLER_TASKS.len(), "invalid current CPU id {cpu}");
    assert!(
        HANDLER_TASKS[cpu].load(Ordering::Acquire).is_null(),
        "trap handler already registered on CPU {cpu}"
    );

    // C7 入口是同步循环；C7/C8 接受由 Future 包装的同步函数。名称为 trap_handler
    // 时 TaskInner::new 使用关中断的 IrqWrapper；调用前也显式关中断，避免只依赖名称。
    let future = Box::pin(async move {
        axhal::arch::disable_irqs();
        libvsched2::trap_handler(core::ptr::null());
        0
    });
    let task = super::block_on(KERNEL_EXECUTOR.new_ktask("trap_handler".into(), future));

    // 显式设置 A3/H-01 要求的初始身份、优先级和中断状态，不以名称特判作为唯一依据。
    assert!(
        !task.have_stack_ctx(),
        "trap handler must start as Coroutine"
    );
    task.set_process_id(0);
    task.set_sched_status(SchedStatus {
        policy: SchedPolicy::SCHED_FIFO,
        priority: 0,
    });
    task.set_irq_state(0);

    let ptr = Arc::into_raw(task) as *mut ();
    assert!(
        libvsched2::register_trap_handler(cpu, ptr),
        "register_trap_handler failed on CPU {cpu}"
    );
    HANDLER_TASKS[cpu].store(ptr, Ordering::Release);
}
