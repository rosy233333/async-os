// #[cfg(feature = "thread-api")]
use crate::TaskStack;
use crate::{stat::TimeStat, Scheduler, TrapFrame};
use alloc::{boxed::Box, collections::vec_deque::VecDeque, string::String, sync::Arc};
use axhal::{
    arch::{disable_irqs, enable_irqs},
    cpu::this_cpu_id,
};
use kernel_guard::{BaseGuard, IrqSave, NoPreemptIrqSave};
use log::warn;
// #[cfg(feature = "preempt")]
use core::sync::atomic::AtomicUsize;
use core::{
    cell::UnsafeCell,
    fmt,
    future::Future,
    mem::ManuallyDrop,
    ops::{Deref, DerefMut},
    pin::Pin,
    sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering},
    task::Waker,
};
use spinlock::SpinNoIrq;

/// 任务状态锁的不可重入实现。
///
/// 状态和 action 只在调度器给定的短临界区内访问。锁通过关中断和一个
/// 保存持有者 CPU token 的原子字实现，因此调度器可以在持锁时关闭中断，
/// 而不会把 OS 的 `SpinNoIrq` 类型暴露给共享代码。跨核等待自旋；同一
/// CPU 再次获取同一个任务锁视为嵌套并用 panic 报错。
#[derive(Debug)]
pub(crate) struct TaskStateLock {
    owner: AtomicUsize,
    irq_state: AtomicUsize,
}

impl TaskStateLock {
    const fn new() -> Self {
        Self {
            owner: AtomicUsize::new(0),
            irq_state: AtomicUsize::new(0),
        }
    }

    fn acquire(&self) {
        let irq_state = NoPreemptIrqSave::acquire();
        let cpu_id = this_cpu_id();
        let owner = cpu_id
            .checked_add(1)
            .expect("CPU id is too large for Task state lock");
        loop {
            match self
                .owner
                .compare_exchange(0, owner, Ordering::Acquire, Ordering::Relaxed)
            {
                Ok(_) => break,
                Err(current) if current == owner => {
                    panic!("nested Task state lock acquisition on CPU {cpu_id}")
                }
                Err(_) => core::hint::spin_loop(),
            }
        }
        self.irq_state.store(irq_state, Ordering::Relaxed);
    }

    fn release(&self) {
        let cpu_id = this_cpu_id();
        let owner = cpu_id
            .checked_add(1)
            .expect("CPU id is too large for Task state lock");
        let current = self.owner.load(Ordering::Relaxed);
        assert_eq!(
            current, owner,
            "Task state lock released by CPU {cpu_id}, holder token is {current}"
        );
        let irq_state = self.irq_state.swap(0, Ordering::Relaxed);
        self.owner.store(0, Ordering::Release);
        NoPreemptIrqSave::release(irq_state);
    }
}

/// OS 内部使用的状态锁 guard。
pub struct TaskStateGuard<'a> {
    task: &'a TaskInner,
}

impl Deref for TaskStateGuard<'_> {
    type Target = TaskState;

    fn deref(&self) -> &Self::Target {
        unsafe { &*self.task.state.get() }
    }
}

impl DerefMut for TaskStateGuard<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        unsafe { &mut *self.task.state.get() }
    }
}

impl Drop for TaskStateGuard<'_> {
    fn drop(&mut self) {
        self.task.state_lock.release();
    }
}

/// A unique identifier for a thread.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct TaskId(u64);

static ID_COUNTER: AtomicU64 = AtomicU64::new(1);
impl TaskId {
    /// Create a new task ID.
    pub fn new() -> Self {
        Self(ID_COUNTER.fetch_add(1, Ordering::Relaxed))
    }

    /// Convert the task ID to a `u64`.
    pub const fn as_u64(&self) -> u64 {
        self.0
    }
}

impl Default for TaskId {
    fn default() -> Self {
        Self::new()
    }
}

/// The possible states of a task.
#[repr(u8)]
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
#[allow(missing_docs)]
pub enum TaskState {
    Running = 0,
    Runable = 1,
    Blocking = 2,
    Waked = 3,
    Blocked = 4,
    Exited = 5,
}

#[derive(PartialEq, Eq, Clone, Copy)]
#[allow(non_camel_case_types)]
/// The policy of the scheduler
pub enum SchedPolicy {
    /// The default time-sharing scheduler
    SCHED_OTHER = 0,
    /// The first-in, first-out scheduler
    SCHED_FIFO = 1,
    /// The round-robin scheduler
    SCHED_RR = 2,
    /// The batch scheduler
    SCHED_BATCH = 3,
    /// The idle task scheduler
    SCHED_IDLE = 5,
    /// Unknown scheduler
    SCHED_UNKNOWN,
}

impl From<usize> for SchedPolicy {
    #[inline]
    fn from(policy: usize) -> Self {
        match policy {
            0 => SchedPolicy::SCHED_OTHER,
            1 => SchedPolicy::SCHED_FIFO,
            2 => SchedPolicy::SCHED_RR,
            3 => SchedPolicy::SCHED_BATCH,
            5 => SchedPolicy::SCHED_IDLE,
            _ => SchedPolicy::SCHED_UNKNOWN,
        }
    }
}

impl From<SchedPolicy> for isize {
    #[inline]
    fn from(policy: SchedPolicy) -> Self {
        match policy {
            SchedPolicy::SCHED_OTHER => 0,
            SchedPolicy::SCHED_FIFO => 1,
            SchedPolicy::SCHED_RR => 2,
            SchedPolicy::SCHED_BATCH => 3,
            SchedPolicy::SCHED_IDLE => 5,
            SchedPolicy::SCHED_UNKNOWN => -1,
        }
    }
}

#[derive(Clone, Copy)]
/// The status of the scheduler
pub struct SchedStatus {
    /// The policy of the scheduler
    pub policy: SchedPolicy,
    /// The priority of the scheduler policy
    pub priority: usize,
}

/// OS 成员身份在构造时确定，不随调度器切换 vspace 改变。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TaskKind {
    KernelOnly,
    ProcessKernel,
    UserThread,
}

pub struct TaskInner {
    kind: TaskKind,
    fut: UnsafeCell<Pin<Box<dyn Future<Output = isize> + 'static>>>,
    utrap_frame: UnsafeCell<Option<Box<TrapFrame>>>,

    // executor: SpinNoIrq<Arc<Executor>>,
    pub(crate) wait_wakers: UnsafeCell<VecDeque<Waker>>,
    pub(crate) scheduler: SpinNoIrq<Arc<SpinNoIrq<Scheduler>>>,

    pub(crate) id: TaskId,
    pub(crate) name: UnsafeCell<String>,
    /// Whether the task is the initial task
    ///
    /// If the task is the initial task, the kernel will terminate
    /// when the task exits.
    pub(crate) is_init: bool,
    pub(crate) state: UnsafeCell<TaskState>,
    pub(crate) action: UnsafeCell<libvsched2::SchedAction>,
    pub(crate) wake_data: AtomicU64,
    pub(crate) irq_state: AtomicUsize,
    pub(crate) state_lock: TaskStateLock,
    time: UnsafeCell<TimeStat>,
    exit_code: AtomicIsize,
    set_child_tid: AtomicU64,
    clear_child_tid: AtomicU64,
    // #[cfg(feature = "preempt")]
    /// Whether the task needs to be rescheduled
    ///
    /// When the time slice is exhausted, it needs to be rescheduled
    need_resched: AtomicBool,
    // #[cfg(feature = "preempt")]
    /// The disable count of preemption
    ///
    /// When the task get a lock which need to disable preemption, it
    /// will increase the count. When the lock is released, it will
    /// decrease the count.
    ///
    /// Only when the count is zero, the task can be preempted.
    preempt_disable_count: AtomicUsize,
    /// 在内核中发生抢占或者使用线程接口时的上下文
    // #[cfg(feature = "thread-api")]
    stack_ctx: UnsafeCell<Option<StackCtx>>,

    /// 是否是所属进程下的主线程
    is_leader: AtomicBool,
    process_id: AtomicU64,
    pub page_table_token: UnsafeCell<usize>,

    /// The scheduler status of the task, which defines the scheduling policy and priority
    pub sched_status: UnsafeCell<SchedStatus>,
    pub cpu_set: AtomicU64,
}

unsafe impl Send for TaskInner {}
unsafe impl Sync for TaskInner {}

/// 用于为Future维护中断状态的Wrapper。
///
/// 无论内部Future的叶子Future是否维护了中断状态，都保证在进入调度器前先关中断。
///
/// 对于init_state为true的情况（一般任务）：
///
/// - 如果内部Future的叶子Future已经维护了中断状态，则release不会开中断；
/// - 如果内部Future的叶子Future没有维护中断状态，则release会开中断。
///
/// 对于init_state为false的情况（trap handler）：
///
/// - 如果内部Future的叶子Future已经维护了中断状态，则按照内部Future的逻辑处理；
/// - 如果内部Future的叶子Future没有维护中断状态，则全程不会开中断。
struct IrqWrapper {
    init_state: bool, // true：开中断，false：关中断
    state: Option<<IrqSave as BaseGuard>::State>,
    fut: Pin<Box<dyn Future<Output = isize> + 'static>>,
}

impl IrqWrapper {
    fn new(fut: Pin<Box<dyn Future<Output = isize> + 'static>>, init_state: bool) -> Self {
        Self {
            init_state,
            state: None,
            fut,
        }
    }
}

impl Future for IrqWrapper {
    type Output = isize;

    fn poll(
        mut self: Pin<&mut Self>,
        cx: &mut core::task::Context<'_>,
    ) -> core::task::Poll<Self::Output> {
        if let Some(state) = self.state.take() {
            IrqSave::release(state);
        } else {
            if self.init_state {
                enable_irqs();
            }
        }
        let res = self.fut.as_mut().poll(cx);
        self.state = Some(IrqSave::acquire());
        res
    }
}

impl TaskInner {
    pub fn kind(&self) -> TaskKind {
        self.kind
    }

    /// 由目标 Executor 在发布前登记进程信号记录。
    pub fn new_process_kernel(
        name: String,
        process_id: u64,
        scheduler: Arc<SpinNoIrq<Scheduler>>,
        page_table_token: usize,
        fut: Pin<Box<dyn Future<Output = isize> + 'static>>,
    ) -> Self {
        assert_ne!(process_id, 0, "process service requires a user Executor");
        let mut task = Self::new(name, process_id, scheduler, page_table_token, fut);
        task.kind = TaskKind::ProcessKernel;
        task
    }

    pub fn new(
        name: String,
        process_id: u64,
        scheduler: Arc<SpinNoIrq<Scheduler>>,
        page_table_token: usize,
        fut: Pin<Box<dyn Future<Output = isize> + 'static>>,
    ) -> Self {
        let enable_on_poll = name != "trap_handler";
        Self::new_with_initial_irq(
            name, process_id, scheduler, page_table_token, fut, enable_on_poll,
        )
    }

    /// `false` 保持调度器恢复的关中断状态，不在首次 poll 前打开 IRQ。
    pub fn new_with_initial_irq(
        name: String,
        process_id: u64,
        scheduler: Arc<SpinNoIrq<Scheduler>>,
        page_table_token: usize,
        fut: Pin<Box<dyn Future<Output = isize> + 'static>>,
        enable_on_poll: bool,
    ) -> Self {
        let is_init = &name == "main";
        let is_handler = &name == "trap_handler";
        let priority = if is_handler { 0 } else { 1 };
        let t = Self {
            kind: TaskKind::KernelOnly,
            id: TaskId::new(),
            name: UnsafeCell::new(name),
            is_init,
            exit_code: AtomicIsize::new(0),
            fut: UnsafeCell::new(Box::pin(IrqWrapper::new(fut, enable_on_poll))),
            utrap_frame: UnsafeCell::new(None),
            wait_wakers: UnsafeCell::new(VecDeque::new()),
            scheduler: SpinNoIrq::new(scheduler),
            state: UnsafeCell::new(TaskState::Runable),
            action: UnsafeCell::new(libvsched2::SchedAction::JustBlock),
            wake_data: AtomicU64::new(0),
            irq_state: AtomicUsize::new(0),
            state_lock: TaskStateLock::new(),
            time: UnsafeCell::new(TimeStat::new()),
            set_child_tid: AtomicU64::new(0),
            clear_child_tid: AtomicU64::new(0),
            // #[cfg(feature = "preempt")]
            need_resched: AtomicBool::new(false),
            // #[cfg(feature = "preempt")]
            preempt_disable_count: AtomicUsize::new(0),
            is_leader: AtomicBool::new(false),
            process_id: AtomicU64::new(process_id),
            page_table_token: UnsafeCell::new(page_table_token),
            // #[cfg(feature = "thread-api")]
            stack_ctx: UnsafeCell::new(None),
            sched_status: UnsafeCell::new(SchedStatus {
                policy: SchedPolicy::SCHED_FIFO,
                priority,
            }),
            cpu_set: AtomicU64::new(0),
        };
        t.set_cpu_set((1 << axconfig::SMP) - 1, 1, axconfig::SMP);
        t
    }

    pub fn new_user(
        name: String,
        process_id: u64,
        scheduler: Arc<SpinNoIrq<Scheduler>>,
        page_table_token: usize,
        fut: Pin<Box<dyn Future<Output = isize> + 'static>>,
        utrap_frame: Box<TrapFrame>,
    ) -> Self {
        let is_init = &name == "main";
        let t = Self {
            kind: TaskKind::UserThread,
            id: TaskId::new(),
            name: UnsafeCell::new(name),
            is_init,
            exit_code: AtomicIsize::new(0),
            fut: UnsafeCell::new(fut),
            utrap_frame: UnsafeCell::new(Some(utrap_frame)),
            wait_wakers: UnsafeCell::new(VecDeque::new()),
            scheduler: SpinNoIrq::new(scheduler),
            state: UnsafeCell::new(TaskState::Runable),
            action: UnsafeCell::new(libvsched2::SchedAction::JustBlock),
            wake_data: AtomicU64::new(0),
            irq_state: AtomicUsize::new(0),
            state_lock: TaskStateLock::new(),
            time: UnsafeCell::new(TimeStat::new()),
            set_child_tid: AtomicU64::new(0),
            clear_child_tid: AtomicU64::new(0),
            // #[cfg(feature = "preempt")]
            need_resched: AtomicBool::new(false),
            // #[cfg(feature = "preempt")]
            preempt_disable_count: AtomicUsize::new(0),
            is_leader: AtomicBool::new(false),
            process_id: AtomicU64::new(process_id),
            page_table_token: UnsafeCell::new(page_table_token),
            // #[cfg(feature = "thread-api")]
            stack_ctx: UnsafeCell::new(None),
            sched_status: UnsafeCell::new(SchedStatus {
                policy: SchedPolicy::SCHED_FIFO,
                priority: 1,
            }),
            cpu_set: AtomicU64::new(0),
        };
        t.set_cpu_set((1 << axconfig::SMP) - 1, 1, axconfig::SMP);
        t
    }

    /// 获取到任务的 Future
    pub fn get_fut(&self) -> &mut Pin<Box<dyn Future<Output = isize> + 'static>> {
        unsafe { &mut *self.fut.get() }
    }

    /// Gets the ID of the task.
    pub const fn id(&self) -> TaskId {
        self.id
    }

    /// Gets the name of the task.
    pub fn name(&self) -> &str {
        unsafe { (*self.name.get()).as_str() }
    }

    /// Sets the name of the task.
    pub fn set_name(&self, name: &str) {
        unsafe {
            *self.name.get() = String::from(name);
        }
    }

    /// Get a combined string of the task ID and name.
    pub fn id_name(&self) -> alloc::string::String {
        alloc::format!("Task({}, {:?})", self.id.as_u64(), self.name())
    }

    /// Whether the task has been inited
    #[inline]
    pub const fn is_init(&self) -> bool {
        self.is_init
    }

    /// set the scheduling policy and priority
    pub fn set_sched_status(&self, status: SchedStatus) {
        let prev_status = self.sched_status.get();
        unsafe {
            *prev_status = status;
        }
    }

    /// get the scheduling policy and priority
    pub fn get_sched_status(&self) -> SchedStatus {
        let status = self.sched_status.get();
        unsafe { *status }
    }

    /// 设置CPU set，其中set_size为bytes长度
    pub fn set_cpu_set(&self, mask: usize, set_size: usize, max_cpu_num: usize) {
        let len = if set_size * 4 > max_cpu_num {
            max_cpu_num
        } else {
            set_size * 4
        };
        let now_mask = mask & 1 << ((len) - 1);
        self.cpu_set.store(now_mask as u64, Ordering::Release)
    }

    /// to get the CPU set
    pub fn get_cpu_set(&self) -> usize {
        self.cpu_set.load(Ordering::Acquire) as usize
    }

    /// Get the exit code
    #[inline]
    pub fn get_exit_code(&self) -> isize {
        self.exit_code.load(Ordering::Acquire)
    }

    /// Set the task exit code
    #[inline]
    pub fn set_exit_code(&self, code: isize) {
        self.exit_code.store(code, Ordering::Release)
    }

    #[inline]
    /// set the state of the task
    pub fn state(&self) -> TaskState {
        let guard = ManuallyDrop::into_inner(self.state_lock_manual());
        let state = *guard;
        drop(guard);
        state
    }

    /// Read the state while the caller holds `state_lock_acquire`.
    #[inline]
    pub fn state_unlocked(&self) -> TaskState {
        unsafe { *self.state.get() }
    }

    /// Set the state while the caller holds `state_lock_acquire`.
    #[inline]
    pub fn set_state_unlocked(&self, state: TaskState) {
        unsafe { *self.state.get() = state }
    }

    #[inline]
    /// lock the task state and ctx_ptr access
    pub fn state_lock_manual(&self) -> ManuallyDrop<TaskStateGuard<'_>> {
        self.state_lock.acquire();
        ManuallyDrop::new(TaskStateGuard { task: self })
    }

    /// Acquire the scheduler-visible task state lock.
    #[inline]
    pub fn state_lock_acquire(&self) {
        self.state_lock.acquire();
    }

    /// Release the scheduler-visible task state lock.
    #[inline]
    pub fn state_lock_release(&self) {
        self.state_lock.release();
    }

    #[inline]
    /// set the state of the task
    pub fn set_state(&self, state: TaskState) {
        let mut guard = ManuallyDrop::into_inner(self.state_lock_manual());
        *guard = state;
        drop(guard);
    }

    /// Whether the task is Exited
    #[inline]
    pub fn is_exited(&self) -> bool {
        matches!(self.state(), TaskState::Exited)
    }

    /// Whether the task is runnalbe
    #[inline]
    pub fn is_runable(&self) -> bool {
        matches!(self.state(), TaskState::Runable)
    }

    /// Whether the task is blocking
    #[inline]
    pub fn is_blocking(&self) -> bool {
        matches!(self.state(), TaskState::Blocking)
    }

    /// Whether the task is blocked
    #[inline]
    pub fn is_blocked(&self) -> bool {
        matches!(self.state(), TaskState::Blocked)
    }

    /// Replace the scheduler action without taking the state lock.
    #[inline]
    pub fn set_sched_action(&self, action: libvsched2::SchedAction) -> libvsched2::SchedAction {
        unsafe {
            let old = *self.action.get();
            *self.action.get() = action;
            old
        }
    }

    /// Set the opaque wake data written by the receiver of a cross-domain wake.
    #[inline]
    pub fn set_wake_data(&self, data: u64) {
        self.wake_data.store(data, Ordering::Release);
    }

    /// Read wake data with acquire ordering for the target domain.
    #[inline]
    pub fn wake_data(&self) -> u64 {
        self.wake_data.load(Ordering::Acquire)
    }

    /// Save an opaque IRQ state as part of the task context.
    #[inline]
    pub fn set_irq_state(&self, state: usize) {
        self.irq_state.store(state, Ordering::Release);
    }

    /// Read the opaque IRQ state saved for this task.
    #[inline]
    pub fn irq_state(&self) -> usize {
        self.irq_state.load(Ordering::Acquire)
    }

    /// Return the currently saved context type, if the task has a saved context.
    #[inline]
    pub fn saved_context_type(&self) -> Option<CtxType> {
        unsafe { (*self.stack_ctx.get()).as_ref().map(|ctx| ctx.ctx_type) }
    }

    pub fn get_scheduler(&self) -> Arc<SpinNoIrq<Scheduler>> {
        self.scheduler.lock().clone()
    }

    pub fn set_scheduler(&self, scheduler: Arc<SpinNoIrq<Scheduler>>) {
        *self.scheduler.lock() = scheduler;
    }

    /// store the child thread ID at the location pointed to by child_tid in clone args
    pub fn set_child_tid(&self, tid: usize) {
        self.set_child_tid.store(tid as u64, Ordering::Release)
    }

    /// clear (zero) the child thread ID at the location pointed to by child_tid in clone args
    pub fn set_clear_child_tid(&self, tid: usize) {
        self.clear_child_tid.store(tid as u64, Ordering::Release)
    }

    /// get the pointer to the child thread ID
    pub fn get_clear_child_tid(&self) -> usize {
        self.clear_child_tid.load(Ordering::Acquire) as usize
    }

    /// set the flag whether the task is the main thread of the process
    pub fn set_leader(&self, is_lead: bool) {
        self.is_leader.store(is_lead, Ordering::Release);
    }

    /// whether the task is the main thread of the process
    pub fn is_leader(&self) -> bool {
        self.is_leader.load(Ordering::Acquire)
    }

    #[inline]
    /// get the process ID of the task
    pub fn get_process_id(&self) -> u64 {
        self.process_id.load(Ordering::Acquire)
    }

    #[inline]
    /// set the process ID of the task
    pub fn set_process_id(&self, process_id: u64) {
        self.process_id.store(process_id, Ordering::Release);
    }

    #[inline]
    /// get the page table token of the process which the task belongs to
    pub fn get_page_table_token(&self) -> usize {
        unsafe { *self.page_table_token.get() }
    }

    #[inline]
    /// force to set the page table token of the process UNSAFELY
    pub fn set_page_table_token(&self, token: usize) {
        unsafe {
            *self.page_table_token.get() = token;
        }
    }
}

/// Methods for task switch
impl TaskInner {
    pub fn notify_waker_for_exit(&self) {
        // warn!("{}: notify waker for exit", self.id_name());
        let wait_wakers = unsafe { &mut *self.wait_wakers.get() };
        while let Some(waker) = wait_wakers.pop_front() {
            waker.wake();
        }
    }

    /// 将waker注册进waker队列，并设置任务状态为Blocking。
    ///
    /// 不进行resched，因此调用后需要单独resched。
    pub fn join(&self, waker: Waker) {
        assert!(!waker.data().is_null());
        let wait_wakers = unsafe { &mut *self.wait_wakers.get() };
        wait_wakers.push_back(waker);
    }

    pub fn utrap_frame(&self) -> Option<&mut TrapFrame> {
        unsafe { &mut *self.utrap_frame.get() }
            .as_mut()
            .map(|tf| tf.as_mut())
    }
}

/// Methods for time statistics
impl TaskInner {
    #[inline]
    /// update the time information when the task is switched from user mode to kernel mode
    pub fn time_stat_from_user_to_kernel(&self, current_tick: usize) {
        let time = self.time.get();
        unsafe {
            (*time).switch_into_kernel_mode(self.id.as_u64() as isize, current_tick);
        }
    }

    #[inline]
    /// update the time information when the task is switched from kernel mode to user mode
    pub fn time_stat_from_kernel_to_user(&self, current_tick: usize) {
        let time = self.time.get();
        unsafe {
            (*time).switch_into_user_mode(self.id.as_u64() as isize, current_tick);
        }
    }

    #[inline]
    /// update the time information when the task is switched out
    pub fn time_stat_when_switch_from(&self, current_tick: usize) {
        let time = self.time.get();
        unsafe {
            (*time).swtich_from_old_task(self.id.as_u64() as isize, current_tick);
        }
    }

    #[inline]
    /// update the time information when the task is ready to be switched in
    pub fn time_stat_when_switch_to(&self, current_tick: usize) {
        let time = self.time.get();
        unsafe {
            (*time).switch_to_new_task(self.id.as_u64() as isize, current_tick);
        }
    }

    #[inline]
    /// output the time statistics
    ///
    /// The format is (user time, kernel time) in nanoseconds
    pub fn time_stat_output(&self) -> (usize, usize) {
        let time = self.time.get();
        unsafe { (*time).output() }
    }

    #[inline]
    /// 输出计时器信息
    /// (计时器周期，当前计时器剩余时间)
    /// 单位为us
    pub fn timer_output(&self) -> (usize, usize) {
        let time = self.time.get();
        unsafe { (*time).output_timer_as_us() }
    }

    #[inline]
    /// 设置计时器信息
    ///
    /// 若type不为None则返回成功
    pub fn set_timer(
        &self,
        timer_interval_ns: usize,
        timer_remained_ns: usize,
        timer_type: usize,
    ) -> bool {
        let time = self.time.get();
        unsafe { (*time).set_timer(timer_interval_ns, timer_remained_ns, timer_type) }
    }

    #[inline]
    /// 重置统计时间
    pub fn time_stat_reset(&self, current_tick: usize) {
        let time = self.time.get();
        unsafe {
            (*time).reset(current_tick);
        }
    }

    /// Check whether the timer triggered
    ///
    /// If the timer has triggered, then reset it and return the signal number
    pub fn check_pending_signal(&self) -> Option<usize> {
        let time = self.time.get();
        unsafe { (*time).check_pending_timer_signal() }
    }
}

// #[cfg(feature = "preempt")]
impl TaskInner {
    /// Set the task waiting for reschedule
    #[inline]
    pub fn set_preempt_pending(&self, pending: bool) {
        self.need_resched.store(pending, Ordering::Release)
    }

    /// Get whether the task is waiting for reschedule
    #[inline]
    pub fn get_preempt_pending(&self) -> bool {
        self.need_resched.load(Ordering::Acquire)
    }

    /// Whether the task can be preempted
    #[inline]
    pub fn can_preempt(&self) -> bool {
        self.preempt_disable_count.load(Ordering::Acquire) == 0
    }

    /// Disable the preemption
    #[inline]
    pub fn disable_preempt(&self) {
        self.preempt_disable_count.fetch_add(1, Ordering::Relaxed);
    }

    /// Enable the preemption by increasing the disable count
    ///
    /// Only when the count is zero, the task can be preempted
    #[inline]
    pub fn enable_preempt(&self) {
        self.preempt_disable_count.fetch_sub(1, Ordering::Relaxed);
    }

    /// Get the number of preempt disable counter
    #[inline]
    pub fn preempt_num(&self) -> usize {
        self.preempt_disable_count.load(Ordering::Acquire)
    }
}

impl fmt::Debug for TaskInner {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.debug_struct("TaskInner")
            .field("id", &self.id)
            .field("name", &self.name)
            .finish()
    }
}

impl Drop for TaskInner {
    fn drop(&mut self) {
        log::debug!("task drop: {}", self.id_name());
    }
}

// #[cfg(any(feature = "thread-api", feature = "preempt"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub enum CtxType {
    /// 其中的 usize 是中断状态，在使用线程接口让权时，将当前的中断状态保存至此，并且关闭中断
    /// 在线程恢复执行后，需要恢复原来的中断状态
    // #[cfg(feature = "thread-api")]
    Thread = 0,
    // #[cfg(feature = "preempt")]
    Interrupt,
}

// #[cfg(any(feature = "thread-api", feature = "preempt"))]
pub struct StackCtx {
    pub kstack: Option<Box<TaskStack>>,
    pub trap_frame: *const TrapFrame,
    pub ctx_type: CtxType,
}

impl Drop for StackCtx {
    fn drop(&mut self) {
        // 任务在未恢复中断上下文（CtxType::Interrupt）的情况下被销毁时，
        // 回收 slow_path_entry 在堆上创建的 Box<TrapFrame>，避免内存泄漏。
        // 恢复路径 restore_from_stack_ctx 会先通过 get_stack_ctx() 整体取走 StackCtx，
        // 因此这里不会与之发生双重释放。
        if self.ctx_type == CtxType::Interrupt && !self.trap_frame.is_null() {
            unsafe {
                drop(Box::from_raw(self.trap_frame as *mut TrapFrame));
            }
            self.trap_frame = core::ptr::null();
        }
    }
}

// #[cfg(any(feature = "thread-api", feature = "preempt"))]
/// 线程的接口需要根据任务的状态来进行不同的操作
impl TaskInner {
    /// 需要在关中断条件下调用
    pub fn set_stack_ctx(&self, trap_frame: *const TrapFrame, ctx_type: CtxType) -> usize {
        // log::warn!(
        //     "call set_stack_ctx() for task {:#x}, type {:?}",
        //     self as *const _ as usize,
        //     ctx_type
        // );
        let stack_ctx = unsafe { &mut *self.stack_ctx.get() };
        // 更改了“已有线程上下文”的判定标准，需要有栈才会判定为已有。
        // 因为调度器使用的SCHEDULER_WAIT_CONTEXT在使用时只会取走栈，不会取走寄存器上下文，而会在此状态下继续覆盖新的上下文。
        if let Some(ctx) = stack_ctx {
            if ctx.kstack.is_some() {
                panic!("{} cannot use thread api to do task switch", self.id_name())
            }
        }
        // assert!(
        //     stack_ctx.is_none(),
        //     "{} cannot use thread api to do task switch",
        //     self.id_name()
        // );
        // log::info!("before pick current stack");
        let kstack = crate::pick_current_stack();
        // log::info!("after pick current stack");
        let top = kstack.top();
        stack_ctx.replace(StackCtx {
            kstack: Some(kstack),
            trap_frame,
            ctx_type,
        });
        top.as_usize()
    }

    /// 保存不带内核栈的完整 trap 现场（K 路径）。
    ///
    /// 调用方须保证目标任务当前没有旧的未处理现场，并在关中断条件下调用。
    /// 本函数只保存 `TrapFrame` 和 `Interrupt` 类型，不取走当前内核栈。
    pub fn set_trap_ctx_no_stack(&self, trap_frame: *const TrapFrame) {
        assert!(!trap_frame.is_null(), "saved trap frame is null");
        let stack_ctx = unsafe { &mut *self.stack_ctx.get() };
        assert!(
            stack_ctx.is_none(),
            "{} already has a live saved context",
            self.id_name()
        );
        stack_ctx.replace(StackCtx {
            kstack: None,
            trap_frame,
            ctx_type: CtxType::Interrupt,
        });
    }

    /// 就地写回已保存的 trap 现场，保留 `StackCtx` 和其中的内核栈所有权（Q-015）。
    ///
    /// 只替换保存现场的内容，不取走当前栈、不改变 `context_type`；K 的无栈现场
    /// 和内核任务的带栈现场都适用。调用方须保证目标任务在完成发布前仍然有效。
    pub fn update_trap_frame(&self, trap_frame: &TrapFrame) {
        let stack_ctx = unsafe { &mut *self.stack_ctx.get() };
        let Some(ctx) = stack_ctx.as_mut() else {
            panic!("{} has no saved trap context", self.id_name());
        };
        assert_eq!(
            ctx.ctx_type,
            CtxType::Interrupt,
            "{} does not hold a trap context",
            self.id_name()
        );
        assert!(
            !ctx.trap_frame.is_null(),
            "{} has a null saved trap frame",
            self.id_name()
        );
        // 只改写现场内容，kstack 及其所有权保持不变。
        unsafe {
            *(ctx.trap_frame as *mut TrapFrame) = *trap_frame;
        }
    }

    pub fn get_stack_ctx(&self) -> Option<StackCtx> {
        // log::warn!(
        //     "call get_stack_ctx() for task {:#x}",
        //     self as *const _ as usize,
        // );
        let stack_ctx = unsafe { &mut *self.stack_ctx.get() };
        stack_ctx.take()
    }

    pub fn have_stack_ctx(&self) -> bool {
        let stack_ctx = unsafe { &*self.stack_ctx.get() };
        stack_ctx.is_some()
    }

    pub fn get_stack(&self) -> Box<TaskStack> {
        // log::warn!("call get_stack() for task {:#x}", self as *const _ as usize,);
        let stack_ctx = unsafe { &mut *self.stack_ctx.get() };
        stack_ctx.as_mut().unwrap().kstack.take().unwrap()
    }

    pub fn trap_frame(&self) -> Option<&TrapFrame> {
        let stack_ctx = unsafe { &*self.stack_ctx.get() };
        stack_ctx.as_ref().map(|ctx| unsafe { &*ctx.trap_frame })
    }
}
