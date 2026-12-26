use alloc::{boxed::Box, format, sync::Arc};
use axhal::time::{current_time, TimeValue};
use core::{future::poll_fn, mem::ManuallyDrop, task::Poll, time::Duration};
pub use executor::*;
use kernel_guard::{BaseGuard, NoPreemptIrqSave};
use riscv::register::scause::{Exception, Trap};
use spin::Mutex;
use syscall::trap::{handle_page_fault, MappingFlags};
#[cfg(feature = "sched_taic")]
use syscall::LQS;

use crate::arch::check_trapframe;

// #[cfg(feature = "preempt")]
/// Checks if the current task should be preempted.
/// This api called after handle irq,it may be on a
/// disable_preempt ctx
pub fn current_check_preempt_pending(tf: &mut TrapFrame) {
    // 不需要特意实现抢占，因为从trap处理任务返回后，本来就是运行最高优先级的任务。
    // if let Some(curr) = current_task_may_uninit() {
    //     // if task is already exited or blocking,
    //     // no need preempt, they are rescheduling
    //     if curr.get_preempt_pending()
    //         && curr.can_preempt()
    //         && !curr.is_exited()
    //         && !curr.is_blocking()
    //     {
    //         trace!(
    //             "current {} is to be preempted in kernel, allow {}",
    //             curr.id_name(),
    //             curr.can_preempt()
    //         );
    //         curr.set_preempt_pending(false);
    //         tf.trap_status = TrapStatus::Blocked;
    //         set_task_tf(tf, CtxType::Interrupt);
    //     }
    // }
}

// #[cfg(feature = "preempt")]
/// Checks if the current task should be preempted.
/// This api called after handle irq,it may be on a
/// disable_preempt ctx
pub async fn current_check_user_preempt_pending(_tf: &mut TrapFrame) {
    if let Some(curr) = current_task_may_uninit() {
        // if task is already exited or blocking,
        // no need preempt, they are rescheduling
        if curr.get_preempt_pending()
            && curr.can_preempt()
            && !curr.is_exited()
            && !curr.is_blocking()
        {
            trace!(
                "current {} is to be preempted in user mode, allow {}",
                curr.id_name(),
                curr.can_preempt()
            );
            curr.set_preempt_pending(false);
            _tf.trap_status = TrapStatus::Blocked;
            yield_now().await;
        }
    }
}

/// 这个接口还没有统一，后续还需要统一成两种接口都可以使用的形式
pub async fn wait(task: &TaskRef) -> Option<i32> {
    // #[cfg(feature = "thread-api")]
    // let res = thread_join(task);
    // #[cfg(not(feature = "thread-api"))]
    // let res = None;
    // JoinFuture::new(task.clone(), res).await
    TaskApiImpl::join(task).await
}

pub async fn user_task_top() -> isize {
    loop {
        let curr = current_task();
        let mut tf = curr.utrap_frame().unwrap();
        if tf.trap_status == TrapStatus::Blocked {
            let trap = tf.get_scause_type();
            let stval = tf.stval;
            match trap {
                Trap::Interrupt(_interrupt) => {
                    crate::handle_user_irq(tf.get_scause_code()).await;
                }
                Trap::Exception(Exception::UserEnvCall) => {
                    axhal::arch::enable_irqs();
                    tf.sepc += 4;
                    // 简单的方式是根据参数的值进行不同的处理，根据参数进行不同的处理
                    let result = if tf.regs.t0 != crate::IS_ASYNC {
                        // 若没有传递指定的参数，则会按照阻塞的方式进行
                        syscall::trap::handle_syscall(
                            tf.regs.a7,
                            [
                                tf.regs.a0, tf.regs.a1, tf.regs.a2, tf.regs.a3, tf.regs.a4,
                                tf.regs.a5,
                            ],
                        )
                        .await
                    } else {
                        /*  按照非阻塞的方式处理系统调用，新建一个属于当前进程的内核协程来执行，
                            在执行之前需要临时修改 CurrentTask 为新建的内核协程，
                            相当于这个内核协程临时抢占了原本的系统调用处理协程，
                            过程中如果产生了中断不会对原本的逻辑产生影响，

                            需要注意的是，在临时修改了 CurrentTask 之间（代码中使用/***/包括的部分）不允许使用 await 关键字，
                            因为 await 携带的信息是 curr 的信息，而不是新建的内核协程的信息，需要使用临时构建的 cx 来执行 poll 函数，

                            1. 当这个内核协程返回 Pending 时，会将 EAGAIN 当作返回值传给用户态，用户态继续执行其他的协程
                            2. 当这个内核协程返回 Ready 时，会将内核协程的返回值传给用户态，用户态继续当前的协程

                        */
                        let syscall_id = tf.regs.a7;
                        let args = [
                            tf.regs.a0, tf.regs.a1, tf.regs.a2, tf.regs.a3, tf.regs.a4, tf.regs.a5,
                        ];
                        let ret_ptr = tf.regs.t1;
                        let ktask_callback: Arc<spin::mutex::Mutex<Option<usize>>> =
                            Arc::new(Mutex::new(None));
                        let ktask_callback_clone = ktask_callback.clone();
                        let _pid = current_executor().await.pid() as usize;
                        let fut = Box::pin(async move {
                            let res = syscall::trap::handle_syscall(syscall_id, args).await;
                            // 将结果写回到用户态 SyscallFuture 的 res 中
                            unsafe {
                                let ret = ret_ptr as *mut Option<Result<usize, syscalls::Errno>>;
                                (*ret).replace(syscalls::Errno::from_ret(res as _));
                            }
                            #[cfg(feature = "sched_taic")]
                            // 唤醒 waker，获取 waker
                            if let Some(utask_ptr) = *ktask_callback_clone.lock() {
                                debug!("using taic wakeup mechanism {:#X}", utask_ptr);
                                // taic 控制器唤醒用户态任务
                                let lqs = LQS.lock().await;
                                let lq = lqs.get(&(1, _pid)).unwrap();
                                lq.task_enqueue(utask_ptr);
                            }
                            drop(ktask_callback_clone);
                            res
                        });
                        let ktask = current_executor()
                            .await
                            .new_ktask(format!("syscall {}", tf.regs.a7), fut)
                            .await;
                        debug!("new ktask about syscall {}", ktask.id_name());
                        // 旧 IS_ASYNC 绕过 run_coroutine，仅在这里补齐单次 poll 的 IRQ 边界。
                        use kernel_guard::{BaseGuard, IrqSave};
                        let caller = curr.clone();
                        let caller_irq = IrqSave::acquire();
                        unsafe {
                            CurrentTask::clean_current();
                            CurrentTask::init_current(ktask.clone());
                        }
                        let waker = current_task().waker();
                        let mut cx = core::task::Context::from_waker(&waker);
                        /************************************************************/
                        IrqSave::release(ktask.irq_state());
                        let result = ktask.get_fut().as_mut().poll(&mut cx);
                        ktask.set_irq_state(IrqSave::acquire());
                        let res = if let Poll::Ready(res) = result {
                            CurrentTask::clean_current();
                            res
                        } else {
                            ktask.set_state(TaskState::Runable);
                            // ktask.get_scheduler().lock().add_task(ktask.clone());
                            CurrentTask::clean_current_without_drop();
                            let utask_ptr = tf.regs.t2;
                            ktask_callback.lock().replace(utask_ptr);
                            drop(ktask_callback);
                            axerrno::LinuxError::EAGAIN as isize
                        };
                        /************************************************************/
                        unsafe {
                            CurrentTask::init_current(caller);
                        }
                        IrqSave::release(caller_irq);
                        res
                    };
                    // 判断任务是否退出
                    if curr.is_exited() {
                        // 任务结束，需要切换至其他任务，关中断
                        axhal::arch::disable_irqs();
                        return curr.get_exit_code() as isize;
                    }
                    if -result == syscall::SyscallError::ERESTART as isize {
                        // Restart the syscall
                        tf.rewind_pc();
                    } else {
                        tf.regs.a0 = result as usize;
                    }
                    axhal::arch::disable_irqs();
                }
                Trap::Exception(Exception::InstructionPageFault) => {
                    // warn!("tf {:#X?}", tf);
                    handle_page_fault(stval.into(), MappingFlags::USER | MappingFlags::EXECUTE)
                        .await;
                }

                Trap::Exception(Exception::LoadPageFault) => {
                    // warn!("tf {:#X?}", tf);
                    handle_page_fault(stval.into(), MappingFlags::USER | MappingFlags::READ).await;
                }

                Trap::Exception(Exception::StorePageFault) => {
                    // warn!("tf {:#X?}", tf);
                    handle_page_fault(stval.into(), MappingFlags::USER | MappingFlags::WRITE).await;
                }

                _ => {
                    panic!(
                        "Unhandled trap {:?} @ {:#x}:\n{:#x?}",
                        tf.get_scause_type(),
                        tf.sepc,
                        tf
                    );
                }
            }
            syscall::trap::handle_signals().await;
            tf.trap_status = TrapStatus::Done;
            // 判断任务是否退出
            if curr.is_exited() {
                // 任务结束，需要切换至其他任务，关中断
                axhal::arch::disable_irqs();
                return curr.get_exit_code() as isize;
            }
        }
        poll_fn(|_cx| {
            if tf.trap_status == TrapStatus::Done {
                Poll::Pending
            } else {
                Poll::Ready(())
            }
        })
        .await
    }
}

struct TaskApiImpl;

#[crate_interface::impl_interface]
impl task_api::TaskApi for TaskApiImpl {
    fn current_task() -> CurrentTask {
        current_task()
    }

    fn yield_now() -> YieldFuture {
        debug!("before yield_now");
        #[cfg(feature = "thread-api")]
        {
            thread_yield();
            YieldFuture::new(Default::default())
        }
        #[cfg(not(feature = "thread-api"))]
        {
            YieldFuture::new(Default::default())
        }
    }

    fn block_current() -> BlockFuture {
        debug!("before block_current");
        #[cfg(feature = "thread-api")]
        thread_blocked();
        BlockFuture::new()
    }

    fn exit_current() -> ExitFuture {
        debug!("before exit_current");
        #[cfg(feature = "thread-api")]
        {
            thread_exit();
            unreachable!("scheduler exit returned")
        }
        #[cfg(not(feature = "thread-api"))]
        {
            ExitFuture::new()
        }
    }

    fn sleep(dur: Duration) -> SleepFuture {
        debug!("before sleep");
        let deadline = current_time() + dur;
        #[cfg(feature = "thread-api")]
        {
            thread_sleep(deadline);
            SleepFuture::new(deadline, Default::default())
        }
        #[cfg(not(feature = "thread-api"))]
        {
            SleepFuture::new(deadline, Default::default())
        }
    }

    fn sleep_until(deadline: TimeValue) -> SleepFuture {
        debug!("before sleep_until");
        #[cfg(feature = "thread-api")]
        {
            thread_sleep(deadline);
            SleepFuture::new(deadline, Default::default())
        }
        #[cfg(not(feature = "thread-api"))]
        {
            SleepFuture::new(deadline, Default::default())
        }
    }

    fn join(task: &TaskRef) -> JoinFuture {
        debug!("before join");
        #[cfg(feature = "thread-api")]
        {
            let res = thread_join(task);
            JoinFuture::new(task.clone(), res, Default::default())
        }
        #[cfg(not(feature = "thread-api"))]
        {
            JoinFuture::new(task.clone(), None, Default::default())
        }
    }
}

pub fn thread_yield() {
    libvsched2::yield_now();
}

/// 线程停车。调用前必须通过 `current_task_waker()` 准备等待并登记 Waker，
/// 并在释放外部队列锁后重查等待条件。
pub fn thread_blocked() {
    libvsched2::park_current();
}

pub fn thread_sleep(deadline: TimeValue) {
    let waker = current_task().scheduler_waker();
    task_api::set_alarm_wakeup(deadline, waker.clone());
    thread_blocked();
    task_api::cancel_alarm(&waker);
}

pub fn thread_exit() {
    libvsched2::exit();
    unreachable!("scheduler exit returned");
}

pub fn thread_join(task: &TaskRef) -> Option<i32> {
    loop {
        if task.is_exited() {
            return Some(task.get_exit_code() as i32);
        }
        // 每一轮等待都先准备新的 Waker，再在目标状态锁内登记，最后停车。
        let waker = current_task().scheduler_waker();
        let guard = task.state_lock_manual();
        if **guard == TaskState::Exited {
            drop(ManuallyDrop::into_inner(guard));
            return Some(task.get_exit_code() as i32);
        }
        task.join(waker);
        drop(ManuallyDrop::into_inner(guard));
        thread_blocked();
    }
}

// #[cfg(any(feature = "thread-api", feature = "preempt"))]
// pub fn set_task_tf(tf: &mut TrapFrame, ctx_type: CtxType) {
//     let curr = current_task();
//     let mut state = curr.state_lock_manual();
//     let new_kstack_top = curr.set_stack_ctx(tf as *const _, ctx_type);
//     // let new_kstack_top = taskctx::current_stack_top();
//     match **state {
//         // await 主动让权，将任务的状态修改为就绪后，放入就绪队列中
//         TaskState::Running => {
//             **state = TaskState::Runable;
//             curr.get_scheduler()
//                 .lock()
//                 .put_prev_task(curr.clone(), false);
//             CurrentTask::clean_current();
//         }
//         // 处于 Runable 状态的任务一定处于就绪队列中，不可能在 CPU 上运行
//         TaskState::Runable => panic!("Runable {} cannot be peding", curr.id_name()),
//         // 等待 Mutex 等进入到 Blocking 状态，但还在这个 CPU 上运行，
//         // 此时还没有被唤醒，因此将状态修改为 Blocked，等待被唤醒
//         TaskState::Blocking => {
//             **state = TaskState::Blocked;
//             CurrentTask::clean_current_without_drop();
//         }
//         // 由于等待 Mutex 等，导致进入到了 Blocking 状态，但在这里还没有修改状态为 Blocked 时
//         // 已经被其他 CPU 上运行的任务唤醒了，因此这里直接返回，让当前的任务继续执行
//         TaskState::Waked => {
//             **state = TaskState::Running;
//             drop(core::mem::ManuallyDrop::into_inner(state));
//             return;
//         }
//         // Blocked 状态的任务不可能在 CPU 上运行
//         TaskState::Blocked => panic!("Blocked {} cannot be pending", curr.id_name()),
//         // 退出的任务只能对应到 Poll::Ready
//         TaskState::Exited => panic!("Exited {} cannot be pending", curr.id_name()),
//     }
//     // 在这里释放锁，中间的过程不会发生中断
//     drop(core::mem::ManuallyDrop::into_inner(state));
//     unsafe {
//         core::arch::asm!(
//             "li a1, 0",
//             "li a2, 0",
//             "mv sp, {new_kstack_top}",
//             "j  {trampoline}",
//             new_kstack_top = in(reg) new_kstack_top,
//             trampoline = sym crate::trampoline,
//         )
//     }
// }

/// 把用户同步 trap 的完整现场保存到本 CPU 的 K，不取走当前内核栈。
///
/// 必须在关中断、已进入 trap 入口但尚未调用 `raw_trap_entry` 时调用。
pub fn save_shadow_trap_context(tf: &TrapFrame) {
    let shadow = libvsched2::current_shadow_task();
    assert!(
        !shadow.is_null(),
        "shadow task is not registered for this CPU"
    );
    let task = unsafe { &*(shadow as *const taskctx::Task) };
    task.set_trap_ctx_no_stack(Box::into_raw(Box::new(tf.clone())));
}

/// 恢复同特权级线程上下文。
///
/// 不切换地址空间，不设置当前栈；保存的上下文必须来自 `CtxType::Thread`。
pub fn restore_thread_from_stack_ctx(task: &TaskRef) {
    let mut ctx = task
        .get_stack_ctx()
        .expect("cannot restore thread context without StackCtx");
    assert_eq!(ctx.ctx_type, CtxType::Thread, "expected Thread context");
    assert!(ctx.kstack.is_none());
    let trap_frame = ctx.trap_frame;
    // 线程的 TrapFrame 属于线程栈；不让 StackCtx 的 Drop 误认成 Interrupt 帧。
    ctx.trap_frame = core::ptr::null();
    let tf = unsafe { &*trap_frame };
    if !check_trapframe(tf, false) {
        panic!("thread return trapframe invalid: trapframe {tf:#x?}");
    }
    tf.thread_return();
    unreachable!("thread context restore failed");
}

/// 通过 sret 恢复 trap 上下文；特权级由保存现场的 `sstatus.SPP` 决定。
///
/// 不切换地址空间，不设置当前栈。内核态 trap 使用 `preempt_return`；
/// 用户态 trap（K 路径）使用 `user_return`，其完整生命周期由 A3/C8 验证。
pub fn restore_trap_from_stack_ctx(task: &TaskRef) {
    let mut ctx = task
        .get_stack_ctx()
        .expect("cannot restore trap context without StackCtx");
    assert_eq!(
        ctx.ctx_type,
        CtxType::Interrupt,
        "expected Interrupt context"
    );
    assert!(ctx.kstack.is_none());
    let trap_frame = ctx.trap_frame;
    // 帧由本函数接管，阻止 StackCtx::drop 再次释放它。
    ctx.trap_frame = core::ptr::null();
    let tf_box = unsafe { Box::from_raw(trap_frame as *mut TrapFrame) };
    let tf_stack = *tf_box; // TrapFrame: Copy，拷贝到当前内核栈后释放堆内存
    drop(tf_box);
    const SSTATUS_SPP: usize = 1 << 8;
    if tf_stack.sstatus & SSTATUS_SPP == 0 {
        unsafe { tf_stack.user_return() }
    } else {
        if !check_trapframe(&tf_stack, true) {
            panic!("interrupt return trapframe invalid: trapframe {tf_stack:#x?}");
        }
        tf_stack.preempt_return();
    }
    unreachable!("trap context restore failed");
}
