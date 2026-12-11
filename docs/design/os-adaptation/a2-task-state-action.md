---
status: draft
applies_to:
  - modules/trampoline/src/vsched2/mod.rs
  - modules/trampoline/src/vsched2/task.rs
  - modules/trampoline/src/task_api.rs
  - modules/taskctx/src/task.rs
  - modules/taskctx/src/lib.rs
  - modules/taskctx/src/current.rs
  - modules/task_api/src/wait_list.rs
  - modules/task_api/src/timers.rs
---

# A2：Task、状态与 action

> 目标设计，不是现状。`Task` 的签名和调度器侧行为以 vsched2 的 [OS 契约](../../../../vsched2/doc/analysis/scheduler-refactor/os-contract.md) 和 [Q-064 分析](../../../../vsched2/doc/analysis/scheduler-refactor/q-064-context-restore.md) 为准。本文只决定 OS 侧的 `Task` 实现、状态/action 映射、状态锁和上下文恢复；用户任务由用户 vtable 实现，见 A5。

## 问题/目标/非目标

**问题**：OS 现有 `Task` 实现把内部 `TaskState`（含 `Blocking`/`Waked`）直接映射给调度器，用 `is_coroutine`/通用 `restore_context`/无参 `poll`，并且 `is_kernel` 恒为 `true`、`priority` 恒为 `0`。目标接口删除 `Blocking`、拆分上下文恢复、要求状态与 action 在同一临界区、要求 `context_type`/`set_wake_data`/IRQ 状态。OS 不能只改方法名：等待队列、定时器、唤醒协议和上下文恢复都要跟着改。

**目标**：

- 把 OS 内部状态收束为目标四态 `Ready/Running/Blocked/Exited`，删除 `Blocking`/`Waked`；
- 明确 `SchedAction` 的默认值、设置时机和提前唤醒协议；
- 明确 `state_lock_acquire/release` 在 OS 侧的实现和重入规则；
- 明确 `context_type`、`is_kernel`、`pid`、`priority`、`set_wake_data` 对内核任务、K、idle、用户任务的取值；
- 明确线程/trap 上下文恢复的拆分和 `sstatus.SPP` 判定；
- 明确 OS 等待队列/定时器/`task_api` 如何从“设置 Blocking”改为“设置 action”。

**非目标**：

- 不设计 K 的创建、per-CPU 存储和恢复路径（A3）；
- 不设计 idle 的创建/登记（A4）；
- 不设计用户态 `Task` 实现（A5）；
- 不设计接收队列/跨进程唤醒（A6）；
- 不改 vsched2 的状态机；本文只实现契约要求的 OS 侧原语。

## 现状（代码锚点）

| 位置 | 事实 |
|---|---|
| `modules/trampoline/src/vsched2/mod.rs:26-108` | 旧 `Task` 实现：`Blocking`/`Waked` 映射、`match_set_state`、`is_coroutine`、无 `set_action`/`state_lock_*` |
| `modules/trampoline/src/vsched2/mod.rs:110-113` | `priority()` 恒为 `0` |
| `modules/trampoline/src/vsched2/mod.rs:168-215` | `restore_context()` 通用；`poll()` 无 `cx` 参数 |
| `modules/trampoline/src/vsched2/mod.rs:224-228` | `is_kernel()` 恒为 `true` |
| `modules/taskctx/src/task.rs:48-55` | 内部状态 `Running/Runable/Blocking/Waked/Blocked/Exited` |
| `modules/taskctx/src/task.rs:127` | `state: SpinNoIrq<TaskState>`；`state_lock_manual` 返回 `ManuallyDrop<Guard>` |
| `modules/taskctx/src/task.rs:489-496`、`:493` | `join()` 把等待任务置 `Blocking` |
| `modules/taskctx/src/lib.rs:56-99` | `wakeup_task` 处理 `Blocking→Waked`、`Blocked→Runable`，再 `push_task` |
| `modules/task_api/src/wait_list.rs:48-55` | `prepare_to_wait` 直接把任务置 `Blocking` |
| `modules/task_api/src/timers.rs:17-23` | `set_alarm_wakeup` 直接把任务置 `Blocking` |
| `modules/trampoline/src/task_api.rs:324-358` | `thread_yield` 置 `Runable`；`thread_blocked` 不设状态；`thread_exit` 置 `Exited` |
| `modules/trampoline/src/task_api.rs:447-495` | `restore_from_stack_ctx` 按 `CtxType::Thread/Interrupt` 恢复，Interrupt 一律 `preempt_return` |
| `modules/trampoline/src/vsched2/task.rs:7-41` | `resched()` 保存 `Thread` 上下文并进 `raw_thread_entry` |

生成物 `vdso_output/libvsched2/src/api.rs` 仍按旧的 14 参数 `init_vtable_Task` 生成，O0 之前这些问题不会在编译期暴露；A2 的设计必须和 A1 的重新生成一起落地。

## 模型

### 适用范围

| 任务种类 | `Task` 实现 | 说明 |
|---|---|---|
| 内核线程 | OS 内核 vtable | `TaskInner`，`context_type = Thread` |
| 内核协程 | OS 内核 vtable | `TaskInner`，`context_type = Coroutine` |
| 内核任务被 trap | OS 内核 vtable | `context_type = Trap` |
| 影子任务 K | OS 内核 vtable | `context_type = Trap`，pid = 被中断用户任务 U 的 pid |
| idle | OS 内核 vtable | `context_type = Thread`；被中断后为 `Trap` |
| 用户任务 | 用户 vtable | 用户运行时实现；内核 vtable 不接收用户 `Task` 指针 |

**I-12 边界**：内核 vtable 只服务内核地址空间中的任务。用户任务由 K 保存 trap 上下文、由用户调度器选择、由用户 vtable 恢复；内核不通过内核对 `Task` 的实现恢复用户任务。

### 状态与 action

| 状态 | 含义 | 谁设置 |
|---|---|---|
| `Ready` | 可运行；通常已在就绪队列 | 调度器/唤醒路径/OS 让权 |
| `Running` | 当前在核上运行 | 调度器恢复前 |
| `Blocked` | 不可运行；等待条件或阻塞队列 | 调度器入口/阻塞队列 |
| `Exited` | 已退出，等待 `dealloc` | 任务自身/调度器 |

| `SchedAction` | 含义 | OS 何时设置 |
|---|---|---|
| `JustBlock` | 默认；没有显式让权意图，协程 `poll` 返回 `Pending` 时按阻塞处理 | 调度器入口重置；OS 等待路径 |
| `Yield` | 让出但仍可运行 | `yield_now`/`thread_yield`；唤醒一个仍在 `Running` 的任务 |
| `Block(id)` | 阻塞到 vsched2 分配的阻塞队列 `id` | 使用 vsched2 阻塞队列 API 时 |
| `Exit` | 退出 | `exit_current`/线程退出 |

OS 内部不再有 `Blocking`/`Waked`：`Blocking` 表达的“已决定阻塞但尚未保存上下文”由 `Running + action` 表示；`Waked` 表达的“提前唤醒”由 `Running + action = Yield` 表示。

## 规则与不变量

- **I-01 四态**：`TaskState` 只暴露 `Ready/Running/Blocked/Exited`；OS 内部枚举同名，不保留 `Runable`/`Blocking`/`Waked` 别名。
- **I-02 action 与状态同锁**：`state` 与 `action` 由同一临界区保护；任何“读状态再改状态/action”的复合操作必须持有 `state_lock`。
- **I-03 状态锁**：`state_lock_acquire` 返回一个 `*const ()` token，`state_lock_release` 用同一 token 释放；同一任务不允许嵌套获取；持锁期间本核中断关闭。
- **I-04 锁内读写**：vsched2 在持有 `state_lock` 时会调用 `state()`/`set_state()`/`set_action()`；这些方法必须识别“本 CPU 已持有该任务的状态锁”，直接读写，不能再次加锁。
- **I-05 提前唤醒**：任务仍是 `Running` 时被唤醒，只把 `action` 设为 `Yield`，不修改状态、不 `push_task`；任务已 `Blocked` 时置 `Ready` 并放入就绪队列；`Ready`/`Exited` 不重复入队。
- **I-06 context_type**：K 固定 `Trap`；有 `StackCtx::Interrupt` 的任务为 `Trap`；有 `StackCtx::Thread` 的任务为 `Thread`；无 `StackCtx` 的协程为 `Coroutine`；用户任务（`utrap_frame` 存在）为 `Trap`，但内核 vtable 不应恢复它。
- **I-07 is_kernel**：内核线程/协程、K、idle 为 `true`；用户任务为 `false`。不能用 `pid == 0` 或 `is_coroutine` 推断。
- **I-08 pid**：内核任务返回所属进程 id（内核进程为 0）；K 返回被中断用户任务 U 的 pid，由 trap 入口 `set_pid`；idle 为 0。
- **I-09 priority**：来源是 `TaskInner.sched_status.priority`；按 vsched2 约定 `0` 最高、`LOWEST_PRIORITY` 最低，返回前 clamp 到 `[HIGHEST_PRIORITY, LOWEST_PRIORITY]`。K/idle 不参与就绪队列，返回 `LOWEST_PRIORITY`。用户可见的调度策略到该值的映射不在 A2 范围。
- **I-10 wake data**：`set_wake_data(u64)` 做单次原子写（Release）；OS 侧提供 `get_wake_data()`（Acquire），不通过 `Task` trait 暴露 getter；只有目标地址空间的接收方可以写。
- **I-11 恢复**：`restore_thread_context` 只恢复同特权级线程；`restore_trap_context` 按保存的 `sstatus.SPP` 选择 `preempt_return`（SPP=1，内核）或 `user_return`（SPP=0，用户）；两者都不切换地址空间、不设置当前栈。
- **I-13 退出**：`dealloc` 只在任务按状态机到达 `Exited` 后调用；K 不复用 `dealloc`（per-CPU 槽保留），idle 不退出。
- **I-14 不重复入队**：`push_task` 只能由 `Ready` 的持有者调用；`wakeup_task` 在锁内完成“检查状态 + 入队”，不能在锁外补一次。

## 路径/时序

### 线程让权/阻塞

1. OS API 设置 `action`（`yield_now` → `Yield`，等待/`block_current` → `JustBlock` 或 `Block(id)`）；
2. 关中断，`resched()` 保存 `Thread` 上下文并进入 `raw_thread_entry`；
3. 调度入口读取 `action`：`Yield` → `Ready`；`JustBlock`/`Block` → `Blocked`；`Exit` → `Exited`；
4. 调度器按状态入队/放阻塞队列/释放。

### 协程让权/阻塞

1. 协程 API 设置 `action`；
2. `poll` 返回 `Pending`，`run_task` 在状态锁内读取 `action`；
3. `Ready`/`Blocked`/`Exited` 按目标状态机设置；
4. `JustBlock` 或 `Block(id)` 的交由 `push_prev_task` 处理。

### 唤醒

1. `wakeup_task(task)` 获取 `task` 的状态锁；
2. `Running` → `set_action(Yield)`，不 push；
3. `Blocked` → `set_state(Ready)`，`push_task`；
4. `Ready`/`Exited` → 不操作；
5. 释放锁。

`WaitTaskList`/`set_alarm_wakeup` 只注册 waker，不再把任务置 `Blocking`；阻塞状态由调度入口在保存上下文后设置。这样“注册 waker 之后、真正阻塞之前”到达的唤醒会走 `Running → Yield`，不会丢失，也不会重复入队。

### K 的恢复（A3 细化）

1. handler 完成，K 置 `Ready`；
2. `kschedule` 按 K.pid 切换地址空间；
3. `run_shadow_task` 设置 `CURRENT_TASK = U`、当前栈为 K 的栈、K 状态 `Running`；
4. 调用 `K.restore_trap_context()`；K 的 trap frame 来自用户态，`sstatus.SPP == 0`，走 `user_return`。

### 内核任务被 trap

1. 入口把 trap frame 保存到当前内核任务的 `StackCtx(CtxType::Interrupt)`；
2. 调度器选择该任务时 `context_type = Trap`；
3. `restore_trap_context()` 根据 `sstatus.SPP` 选择 `preempt_return`（内核 trap）或 `user_return`（不应发生在内核任务上，若发生说明状态错误）。

## 接口影响

| 项 | 旧 | 新 | 理由 |
|---|---|---|---|
| `TaskState` | `Running/Runable/Blocking/Waked/Blocked/Exited` | `Ready/Running/Blocked/Exited` | 目标状态机不再需要过渡态；避免把 OS 内部状态泄漏给调度器 |
| `state`/`set_state` | 加锁，返回旧状态 | 语义不变；在状态锁内调用时不得再次加锁 | 与 `state_lock_*` 配合 |
| `set_action` | 无 | 增加；返回旧 action；默认 `JustBlock` | 状态与 action 同锁；提前唤醒只改 action |
| `state_lock_acquire/release` | 无（只有 `state_lock_manual`） | 返回/释放 token；同任务不可嵌套 | 调度器需要在锁内完成“检查通知 + 入队” |
| `priority` | 恒 `0` | 从 `sched_status.priority` clamp 到 `[HIGHEST, LOWEST]` | 目标按优先级选择；OS 已有调度状态 |
| `is_coroutine` | `!have_stack_ctx()` | 删除，改用 `context_type` | `bool` 无法表达 trap/kernel/user |
| `restore_context` | 通用恢复 | 拆为 `restore_thread_context`/`restore_trap_context` | 避免按 TCB 类型猜是否 `sret` |
| `poll` | 无 `cx`，内部造 waker | `poll(&self, cx)` 使用传入 `cx` | 调度器负责 waker；OS 不重复构造 |
| `is_kernel` | 恒 `true` | 按任务种类返回 | K/idle/用户/内核需要可靠区分 |
| `pid`/`set_pid` | 已有 | 语义不变；K 用 U 的 pid | 目标 K 的地址空间归属 |
| `set_wake_data` | 无 | 增加 `AtomicU64` 字段 + OS getter | 接收队列写 TCB；单次原子写 |
| IRQ state | `IrqSave::State` | `usize` | 共享代码不依赖 `kernel_guard`；与 `Irq` 接口一致 |
| `match_set_state` | 旧 trait 有 | 目标 trait 删除；OS 实现不再保留 | 四态 + action 取代多状态匹配 |
| 等待队列/定时器 | 置 `Blocking` | 只注册 waker；阻塞由调度入口设置 | 去掉过渡态，避免提前唤醒丢失/重复入队 |
| `task_api::yield_now` | 置 `Runable` | 置 `action = Yield` | 状态由调度入口设置 |
| `task_api::exit_current` | 置 `Exited` | 置 `action = Exit` | 同上 |

## OS 内部改动（供 B1 使用，不是实施步骤）

1. `TaskState` 重命名 `Runable → Ready`，删除 `Blocking`/`Waked`；更新 `taskctx`、`trampoline/src/task_api.rs`、`trampoline/src/lib.rs`。
2. `TaskInner` 增加 `action: UnsafeCell<SchedAction>`、任务种类、`wake_data: AtomicU64`、IRQ 状态 `AtomicUsize`。
3. 去掉 `state: SpinNoIrq<TaskState>`/`state_lock_manual` 的实现，改为“原子锁标志 + 持锁 CPU + `UnsafeCell` 状态/action”，实现 trait 的 `state_lock_acquire/release`；`state()`/`set_state()`/`set_action()` 支持本 CPU 重入读。
4. `taskctx::wakeup_task` 改为 I-05 协议；`TaskInner::join` 只注册 waker；`task_api::thread_join` 使用新的状态锁 API。
5. `WaitTaskList::prepare_to_wait`、`set_alarm_wakeup` 删除 `set_state(Blocking)`。
6. `thread_yield`/`coroutine yield` 改设 `action`；`thread_blocked`/`block_current` 的调用方负责在 resched 前设 `JustBlock`/`Block(id)`。
7. `restore_from_stack_ctx` 拆成两个函数；`Task::restore_*` 按 `context_type` 调用；`restore_trap_context` 读 `sstatus.SPP` 分支。
8. `Task::poll` 使用传入 `cx`，删除内部 `waker_from_task`。
9. K/idle 构造器增加任务种类和独立内核栈；K 的 `dealloc` 不释放槽位。

## 验证

| 测试 | 场景 | 期望 |
|---|---|---|
| 状态锁重入 | `state_lock_acquire` 后调用 `state()`/`set_state()`/`set_action()` | 不死锁；读到同一临界区的值 |
| 嵌套获取 | 同一任务第二次 `state_lock_acquire` | 明确 panic，不静默死锁 |
| 提前唤醒 | 任务 `Running` 时 `wakeup_task` | 只置 `Yield`，不 push；随后入口置 `Ready` |
| 阻塞唤醒 | 任务 `Blocked` 时 `wakeup_task` | 置 `Ready` 并 push 一次 |
| 重复唤醒 | `Ready`/`Exited` 时 `wakeup_task` | 不重复入队、不 panic |
| 上下文类型 | 内核线程/协程/trap、K、idle、用户任务 | 分别返回 `Thread`/`Coroutine`/`Trap`；内核 vtable 不恢复用户任务 |
| 恢复分支 | 内核 trap（SPP=1）、K（SPP=0）、线程 | `preempt_return`/`user_return`/`thread_return` 各走一次 |
| priority | 不同 `sched_status.priority`、越界值 | clamp 到 `[HIGHEST, LOWEST]`；K/idle 为最低 |
| wake data | 接收方写 `u64`，任务读取 | 单次原子写可见；无撕裂 |
| K 状态 | `Blocked → Ready → Running` | K 不入就绪队列，重复完成不重复恢复 |
| 多核 | 4 核并发唤醒/让权 | 不丢失、不重复入队 |
| 回归 | `coroutine_test`/`thread_test` | S1 同步点通过 |

## 未决/风险

1. **状态锁实现**：本文选择“原子锁 + 持锁 CPU + 无堆分配”的方案；如果 vsched2 在持锁时调用 `state()` 的模式变化（例如改为只调用 `state` 的原子版本），需要重新评估。
2. **提前唤醒协议依赖 C8**：`Running + Yield` 的语义要求 `thread_entry`/`run_coroutine` 在状态锁内读取 action；C8 实现若不同，A2 的等待队列改动要跟着改。
3. **priority 方向**：OS 现有 `SchedStatus.priority` 的 syscall 语义（如 `SCHED_FIFO` 数值越大越高）与 vsched2 的“0 最高”相反；A2 只定义内核任务直接使用该字段，用户可见策略映射必须在 A5/后续切片显式转换，不能默认。
4. **K 的 TCB**：K 需要一个可复用的 `TaskInner`/内核栈槽位，但不应有可 `poll` 的业务 Future；A3 决定构造器和生命周期。
5. **用户任务边界**：如果内核代码在 A5 完成前仍把用户 `Task` 指针传给内核 vtable，`context_type` 会返回 `Trap`、`is_kernel` 返回 `false`，但恢复路径不适用；B1 要逐个检查调用点。
6. **`sstatus.SPP`**：RISC-V trap frame 的 `sstatus` 保存值必须来自 trap 入口；如果 OS 在别处构造 trap frame（如 `TrapFrame::init_user_context`），要确保 SPP 字段正确，否则 `restore_trap_context` 会选错分支。

## 相关文档

- [设计索引](README.md)
- [A1：vDSO 生成与 vtable ABI](a1-vdso-abi.md)
- [0001 调度器适配计划](../../plans/0001-scheduler-adaptation/README.md)
- [OS 契约](../../../../vsched2/doc/analysis/scheduler-refactor/os-contract.md)
- [Q-064：K 恢复使用哪个上下文接口](../../../../vsched2/doc/analysis/scheduler-refactor/q-064-context-restore.md)
- [vsched2 调度循环设计](../../../../vsched2/doc/design/scheduling-loop/design.md)
