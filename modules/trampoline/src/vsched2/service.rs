//! C7/C8 trap 委派：全局请求队列、服务派发任务和一次性子服务任务。
//!
//! handler 只在本模块的预分配请求队列里投递 `TrapFrame` 副本；派发任务在 handler
//! 之外创建子服务任务，子服务任务处理一条请求、写回现场并调用一次 `complete_trap`。

use core::{
    mem::MaybeUninit,
    ptr,
    sync::atomic::{AtomicPtr, AtomicU32, Ordering},
};

use alloc::{boxed::Box, format, sync::Arc};
use executor::{Executor, KERNEL_EXECUTOR, PID2PC};
use spinlock::SpinNoIrq;
use taskctx::{SchedPolicy, SchedStatus, TrapFrame};

const DELEGATED_TRAP_CAPACITY: usize = axconfig::SMP * 256;

/// 请求槽保持自包含，不引用 handler 随后释放的 `TrapInfo` Box（Q-015）。
struct DelegatedTrap {
    frame: TrapFrame,
    /// 任务裸指针；0 表示 `TrapItem.task == None`。
    task: usize,
    is_shadow: bool,
}

// A3：槽按 `TrapFrame` + 任务指针 + 标志及其对齐计；不手写偏移。
const _: () =
    assert!(core::mem::size_of::<DelegatedTrap>() <= core::mem::size_of::<TrapFrame>() + 16);
#[cfg(target_arch = "riscv64")]
const _: () = assert!(core::mem::size_of::<DelegatedTrap>() == 328);
const _: () = assert!(DELEGATED_TRAP_CAPACITY >= 256);

struct DelegatedQueue {
    slots: [MaybeUninit<DelegatedTrap>; DELEGATED_TRAP_CAPACITY],
    head: usize,
    tail: usize,
    len: usize,
}

impl DelegatedQueue {
    const fn new() -> Self {
        Self {
            slots: [const { MaybeUninit::uninit() }; DELEGATED_TRAP_CAPACITY],
            head: 0,
            tail: 0,
            len: 0,
        }
    }

    /// 满队列在写槽前返回 false，不留下半入队项。
    fn push(&mut self, request: DelegatedTrap) -> bool {
        if self.len == DELEGATED_TRAP_CAPACITY {
            return false;
        }
        self.slots[self.tail].write(request);
        self.tail = (self.tail + 1) % DELEGATED_TRAP_CAPACITY;
        self.len += 1;
        true
    }

    fn pop(&mut self) -> Option<DelegatedTrap> {
        if self.len == 0 {
            return None;
        }
        let request = unsafe { self.slots[self.head].assume_init_read() };
        self.head = (self.head + 1) % DELEGATED_TRAP_CAPACITY;
        self.len -= 1;
        Some(request)
    }
}

/// 所有 CPU 的 handler 是生产者，派发任务是唯一消费者。
///
/// handler 在关中断上下文调用，队列锁使用 `SpinNoIrq`；临界区不跨任务切换，
/// 也不等待会阻塞的 OS 锁。
static REQUEST_QUEUE: SpinNoIrq<DelegatedQueue> = SpinNoIrq::new(DelegatedQueue::new());

/// 派发任务等待的内核调度器阻塞队列号；`u32::MAX` 表示尚未初始化。
static DISPATCH_BLOCK_QUEUE: AtomicU32 = AtomicU32::new(u32::MAX);

/// 保留派发任务的 Arc，直到内核关闭；调度器持有另一份执行权引用。
static DISPATCH_TASK: AtomicPtr<()> = AtomicPtr::new(ptr::null_mut());

/// 主核初始化：分配唯一的全局阻塞队列并创建唯一的派发任务。
pub(crate) fn init_primary() {
    assert!(
        DISPATCH_TASK.load(Ordering::Acquire).is_null(),
        "trap dispatcher already initialized"
    );

    let block_queue = libvsched2::alloc_block_queue();
    assert!(
        block_queue != u32::MAX,
        "no kernel block queue available for trap dispatcher"
    );
    assert_eq!(
        DISPATCH_BLOCK_QUEUE.swap(block_queue, Ordering::AcqRel),
        u32::MAX,
        "trap dispatcher block queue already initialized"
    );

    let task = super::block_on(
        KERNEL_EXECUTOR.new_ktask("trap-dispatch".into(), Box::pin(dispatch_loop(block_queue))),
    );
    assert!(
        !task.have_stack_ctx(),
        "trap dispatcher must start as Coroutine"
    );
    task.set_process_id(0);
    task.set_sched_status(SchedStatus {
        policy: SchedPolicy::SCHED_FIFO,
        priority: 1,
    });

    // 调度器取得一份裸指针引用，静态槽保留另一份 Arc 保活到关机。
    let scheduler_ref = Arc::into_raw(Arc::clone(&task)) as *const ();
    assert!(
        libvsched2::push_task(scheduler_ref),
        "failed to publish trap dispatcher"
    );
    DISPATCH_TASK.store(Arc::into_raw(task) as *mut (), Ordering::Release);
}

/// handler 委派一条请求；成功入队并唤醒派发任务后返回 true。
///
/// 本函数只复制 `TrapFrame`、写预分配槽和短暂取锁，不分配、不创建任务、不调用
/// `block_on`，也不等待会换出 handler 的锁。锁在唤醒前释放。
pub(crate) fn delegate(frame: TrapFrame, task: Option<*const ()>, is_shadow: bool) -> bool {
    let request = DelegatedTrap {
        frame,
        task: task.map_or(0, |task| task as usize),
        is_shadow,
    };
    let enqueued = {
        let mut queue = REQUEST_QUEUE.lock();
        queue.push(request)
    };
    if !enqueued {
        return false;
    }

    let block_queue = DISPATCH_BLOCK_QUEUE.load(Ordering::Acquire);
    assert!(
        block_queue != u32::MAX,
        "trap dispatcher block queue is not initialized"
    );
    // 唤醒只是提示；通知可缓存/合并，返回 false 不代表请求丢失。
    let _ = libvsched2::wake(block_queue);
    true
}

async fn dispatch_loop(block_queue: u32) -> isize {
    loop {
        while let Some(request) = {
            let mut queue = REQUEST_QUEUE.lock();
            queue.pop()
        } {
            spawn_service(request).await;
        }
        // 队列锁已释放；通知缓存会阻止“查空后到达”的请求丢失。
        libvsched2::block_async(block_queue).await;
    }
}

async fn spawn_service(request: DelegatedTrap) {
    let target_pid = if request.task == 0 {
        // 用户确认：task=None 的内核外部中断按内核空间处理。
        0
    } else {
        let target = unsafe { &*(request.task as *const taskctx::Task) };
        target.get_process_id() as usize
    };
    let executor = target_executor(target_pid).await;
    // 子服务任务在完成发布前保持目标 Executor/地址空间存活。
    let keepalive = executor.clone();
    let future = Box::pin(async move {
        let _keepalive = keepalive;
        run_request(request).await;
        // 子服务任务处理完本条请求后退出；原任务已由 complete_trap/现场写回
        // 发布，由调度器恢复。这里同时清理 new_ktask 登记在目标 Executor 中的
        // signal_modules 项，退出动作本身交给调度器 API。
        executor::exit(0).await;
        unreachable!("trap service task exit returned")
    });

    let task = executor
        .new_ktask(format!("trap-service {target_pid}"), future)
        .await;
    assert!(
        !task.have_stack_ctx(),
        "trap service task must start as Coroutine"
    );
    task.set_sched_status(SchedStatus {
        policy: SchedPolicy::SCHED_FIFO,
        priority: 1,
    });
    // new_ktask 继承 Executor 的 pid；这里按本请求的目标 pid 再显式设置一次。
    task.set_process_id(target_pid as u64);

    // 新增任务尚未发布；把一份引用交给调度器，局部 Arc 随后释放。
    let scheduler_ref = Arc::into_raw(Arc::clone(&task)) as *const ();
    assert!(
        libvsched2::push_task(scheduler_ref),
        "failed to publish trap service task"
    );
}

async fn target_executor(pid: usize) -> Arc<Executor> {
    if pid == 0 {
        return KERNEL_EXECUTOR.clone();
    }
    let pid2pc = PID2PC.lock().await;
    pid2pc
        .get(&(pid as u64))
        .cloned()
        .unwrap_or_else(|| panic!("no Executor registered for trapped task pid {pid}"))
}

async fn run_request(request: DelegatedTrap) {
    let DelegatedTrap {
        mut frame,
        task,
        is_shadow,
    } = request;

    process_trap(&mut frame, is_shadow).await;

    if task == 0 {
        // 外部中断没有任务/现场写回目标。
        return;
    }

    let target = unsafe { &*(task as *const taskctx::Task) };
    // Q-015：写回权威保存现场，保留 K 的无栈或内核任务的带栈 StackCtx。
    target.update_trap_frame(&frame);

    // complete_trap 发布后不再使用 task 指针；false 不重试。
    if !libvsched2::complete_trap(task as *const (), is_shadow) {
        log::warn!(
            "complete_trap returned false for task {:#x}, is_shadow={is_shadow}",
            task
        );
    }
}

async fn process_trap(frame: &mut TrapFrame, is_shadow: bool) {
    #[cfg(any(target_arch = "riscv32", target_arch = "riscv64"))]
    {
        use riscv::register::scause::{Exception, Trap};
        use syscall::trap::{handle_page_fault, MappingFlags};

        let trap = frame.get_scause_type();
        let stval = frame.stval;
        match trap {
            Trap::Interrupt(_) => {
                // 定时器中断源已在 slow_path_entry 进入 trap_entry 前解除；这里只做
                // 业务分发，服务任务按普通可中断内核任务运行。外部中断的 PLIC ack
                // 仍是平台 TODO，接入时也必须在 trap_entry 前清源。
                crate::handle_user_irq(frame.get_scause_code()).await;
            }
            Trap::Exception(Exception::UserEnvCall) => {
                if !is_shadow {
                    panic!(
                        "Unhandled kernel trap {:?} @ {:#x}:\n{:#x?}",
                        trap, frame.sepc, frame
                    );
                }
                frame.sepc += 4;
                let result = syscall::trap::handle_syscall(
                    frame.get_syscall_num(),
                    frame.get_syscall_args(),
                )
                .await;
                if -result == syscall::SyscallError::ERESTART as isize {
                    frame.rewind_pc();
                } else {
                    frame.regs.a0 = result as usize;
                }
            }
            Trap::Exception(Exception::InstructionPageFault)
            | Trap::Exception(Exception::LoadPageFault)
            | Trap::Exception(Exception::StorePageFault) => {
                if !is_shadow {
                    panic!(
                        "Unhandled kernel trap {:?} @ {:#x}:\n{:#x?}",
                        trap, frame.sepc, frame
                    );
                }
                let flags = match trap {
                    Trap::Exception(Exception::InstructionPageFault) => {
                        MappingFlags::USER | MappingFlags::EXECUTE
                    }
                    Trap::Exception(Exception::LoadPageFault) => {
                        MappingFlags::USER | MappingFlags::READ
                    }
                    Trap::Exception(Exception::StorePageFault) => {
                        MappingFlags::USER | MappingFlags::WRITE
                    }
                    _ => unreachable!(),
                };
                handle_page_fault(stval.into(), flags).await;
            }
            _ => panic!(
                "Unhandled trap {:?} @ {:#x}:\n{:#x?}",
                trap, frame.sepc, frame
            ),
        }
    }

    #[cfg(not(any(target_arch = "riscv32", target_arch = "riscv64")))]
    {
        let _ = (frame, is_shadow);
        panic!("trap handling is only implemented for RISC-V");
    }
}
