//! 每核 idle 只由调度器的专属槽选择，不进入普通队列。

use alloc::{format, sync::Arc};
use core::sync::atomic::Ordering;
use taskctx::{SchedPolicy, SchedStatus};

pub(crate) fn init_current_cpu() {
    let cpu = axhal::cpu::this_cpu_id();
    assert!(cpu < axconfig::SMP);
    let task = executor::new_kernel_task(
        || async move {
            assert_eq!(axhal::cpu::this_cpu_id(), cpu);
            assert!(!axhal::arch::irqs_enabled());
            libvsched2::idle_entry()
        },
        format!("idle-{cpu}"),
    );
    task.set_sched_status(SchedStatus {
        policy: SchedPolicy::SCHED_FIFO,
        priority: 15,
    });
    // 登记前同步 OS 亲和性元数据；实际选择权由调度器的每核槽保证。
    task.cpu_set.store(1u64 << cpu, Ordering::Release);
    task.set_initial_irq(false);
    assert!(
        libvsched2::register_idle_task(cpu, Arc::as_ptr(&task) as *mut ()),
        "register_idle_task rejected Ready/Coroutine idle on CPU {cpu}"
    );
    // 登记表只借用指针，没有注销接口；保留强引用至 CPU 下线。
    let _ = Arc::into_raw(task);
    log::info!("registered Coroutine idle on CPU {cpu}");
}
