---
status: decided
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

> 目标设计，不是现状。`Task` 的签名和调度器侧行为以 vsched2 的 [OS 契约](../../../../vsched2/doc/analysis/scheduler-refactor/os-contract.md) 和 [Q-064 分析](../../../../vsched2/doc/analysis/scheduler-refactor/q-064-context-restore.md) 为准。本文只决定 OS 侧的 `Task` 实现、状态锁和上下文恢复。
>
> **依据**：vsched2 设计基线 `5e50625`；接口补充至 `bd6acc9` / tag `context-and-stack-model`（Q-072–Q-078；vsched2 Q-076 仍 open，OS 调用点需审计）。协程/栈语义见 [task-model#任务上下文](../../../../vsched2/doc/design/task-model/design.md#任务上下文)；状态同步约定见 `4c17599`/`5d3d715`；线程 Waker 见 D-007/`244a29c`；`complete_trap` 见 `8181e14`。
>
> 两个边界先写清：
>
> - **普通任务的状态/action 由调度器代码和调度 API 设置，OS 侧不设置。** OS 只实现 `state`/`set_state`/`set_action` 原语供调度器调用；OS 的等待、定时、让权路径不直接改状态或 action。K 的完成发布属于 trap 完成路径，见 A3。
> - **用户任务不是内核 `TaskInner` + `utrap_frame`。** 目标是单独的用户态任务库/用户 vtable，见 A5；内核只定义内核任务、K、idle。A2 不把 `utrap_frame` 当作调度器用户任务的表示。

> **必读**：先读 [coroutine-model.md](coroutine-model.md)。本项目的协程与一般协程不同（平级上下文、栈所有权转移、函数入口可 async 包装）；按一般协程假设会写错栈和上下文。

> **12/21 核对（C2/C6 接口，历史）**：合作者 `4f71a0d6` 的 `Task` 仍包含 `thread_stack`、`set_return_value`、`set_irq_state`/`get_irq_state`。当前 OS 已有前两项和 `set_pid`，没有 IRQ 存取方法。A2 已覆盖 IRQ 状态的字段和 `usize` 语义；当时未审定 `thread_stack` 在栈所有权下的返回对象和转移责任，当前实现取出 `StackCtx.kstack` 后 `Box::into_raw`，不能直接当作目标语义。C6 的 R-002 把 K/线程栈交接留到 C8；12/22 C8 已给出最终约定，见下方设计同步。
>
> **12/21 实施记录（O1）**：C6 `Task` 的 20 个方法已实现；`TaskInner` 增加独立状态锁、action、wake data、IRQ state，`Task` 只做四态映射；拆分线程/trap 恢复，`TrapInfo` 完成 C6 签名适配，内核注册 `Irq`。等待队列/定时器只登记 Waker，线程让权/阻塞/退出与协程让权/退出改用调度器 API。`coroutine_test` 与 `thread_test` 在 `SMP=1`、`SMP=4` 下完成 B-API 编译；真实运行和栈交接仍等 C8。`TrapInfo::handle` 暂保留 C6 的阻塞兼容实现，旧用户任务/信号路径仍未清理；详见 [B4](../../analysis/os-adaptation/kernel-task/b4-validation.md)。
>
> **12/22 C8 设计同步（已确认）**：C8 `c3ac7fc` 的栈和恢复约定已写入本文，OS 仍按 C8 编译。要点：
>
> - **K 的现场不再绑定内核栈**：K 创建时不占内核栈；用户 trap 的完整 `TrapFrame` 独立保存在 K，`StackCtx.kstack` 为空。K 不调用 `thread_stack()`；`run_shadow_task` 以当前内核调度栈为载体恢复现场，恢复时消费 K 保存的现场。该调度栈仍归调度器栈池，K 不持有它，也不在 `sret` 前释放它。C8-09。
> - **内核 trap 仍保留原执行栈**：`SPP=1` 的 trap 继续用 `set_stack_ctx` 把当前内核栈交给被 trap 的任务；Thread/Trap 的 `thread_stack()` 只负责把该栈对象交给调度器栈池，`TaskInner` 不能保留第二份所有权。C8-04/09。
> - **Thread 恢复与首次启动**：`restore_thread_context` 保持关中断；yield/block/park 的返回包装在真实任务栈上调用 `resume_current_thread()`。OS 当前直接创建的任务（含 K、handler、派发任务和子服务任务）都是初始 `Coroutine`；若 A5 或后续增加以 `Thread` 启动的任务，其启动包装必须在业务入口前调用 `resume_current_thread()`。C8-10。
> - **协程内调用线程 API**：协程在 `poll` 内 `resched` 后恢复的仍是原在途 `poll`；**线程上下文恢复后要求 `context_type` 回到 `Coroutine`**（OS 消费临时 Thread `StackCtx` 后满足），C8 调度循环在 `poll` 返回后检查这一条件。活动栈仍归调度器栈池；OS 的 `poll` 在返回 `Poll` 前不换栈、不释放它，返回后由 C8 调度循环接管。C8-04/10。
>
> `Context::into_user_context` 已删除，`into_user` 已指向 `raw_uschedule`；`Stack::alloc_user` 仍返回 `UserStack::empty()`，有效目标用户栈由 A5 提供。最近一次 B-API 生成/编译记录见[计划当前状态](../../plans/0001-scheduler-adaptation/README.md#当前状态)。

## 问题/目标/非目标

**问题**：OS 现有 `Task` 实现把内部 `TaskState`（含 `Blocking`/`Waked`）直接映射给调度器，用 `is_coroutine`/通用 `restore_context`/无参 `poll`，并且 `is_kernel` 恒为 `true`、`priority` 恒为 `0`。旧 OS 的等待队列/定时器/唤醒路径直接设置 `Blocking`/`Waked`/`Ready`，与“状态由调度器设置”冲突。目标接口还需要 `context_type`、`set_wake_data`、IRQ 状态和状态锁。

**目标**：

- 调度器只看到 `Ready/Running/Blocked/Exited`；OS 内部旧枚举可以暂时保留，但不能泄漏、不能在调度器路径使用；
- OS 不设置状态/action；等待、定时、让权改为使用调度器 API/Waker（协程 `poll(cx)`，线程 `current_task_waker()` + `park_current()`）；
- 明确 `state_lock_acquire/release` 的 OS 实现边界：`state()`/`set_state()`/`set_action()` 自身不同步，调用方必须持有状态锁；OS 用独立不可重入锁；
- 明确线程/协程的外部等待：协程用 `poll(cx)` 的 Waker，线程用 `current_task_waker()` + `park_current()`；
- 明确 `context_type`、`is_kernel`、`pid`、`priority`、`set_wake_data` 对内核任务、K、idle 的取值；
- 明确 K 创建时没有已保存上下文（空业务 Future、初始 `Coroutine`），首次 trap 后使用 `StackCtx(CtxType::Interrupt)`，不使用 `utrap_frame`；
- 明确线程/trap 上下文恢复的拆分和 `sstatus.SPP` 判定；
- 明确 OS 等待队列与调度器阻塞队列的边界：OS 等待队列保留，线程/协程都用 Waker；调度器不增加停车层。

**非目标**：

- 不设计 K 的创建、per-CPU 存储和恢复路径（A3）；
- 不设计 idle 的创建/登记（A4）；
- 不设计用户态 `Task`/用户任务库（A5）；
- 不设计接收队列/跨进程唤醒（A6）；
- 不改 vsched2 的状态机。

## 设计前现状（代码锚点，O1 前）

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
| `modules/taskctx/src/task.rs:112-158` | `utrap_frame`/`new_user` 是旧内核用户任务表示；目标用户任务改由用户任务库定义 |

生成物 `vdso_output/libvsched2/src/api.rs` 仍按旧的 14 参数 `init_vtable_Task` 生成，O0 之前这些问题不会在编译期暴露；A2 的设计必须和 A1 的重新生成一起落地。

## 模型

### 适用范围

| 任务种类 | `Task` 实现 | 说明 |
|---|---|---|
| 内核线程 | OS 内核 vtable | `TaskInner`，`context_type = Thread` |
| 内核协程 | OS 内核 vtable | `TaskInner`，`context_type = Coroutine` |
| 内核任务被 trap | OS 内核 vtable | `context_type = Trap` |
| 影子任务 K | OS 内核 vtable | 创建时为 `Coroutine`；用户 trap 保存到 K 后为 `Trap`；pid = 被中断用户任务 U 的 pid |
| idle | OS 内核 vtable | 以协程创建时初始 `Coroutine`；被中断后 `Trap`；调用线程 API 后 `Thread`；不要求独立栈 |
| 用户任务 | 用户 vtable/用户任务库 | 不由内核 `TaskInner` 表示；A5 |

**I-12 边界**：内核 vtable 只服务内核地址空间中的任务。用户任务由 K 保存 trap 上下文、由用户任务库/用户调度器选择、由用户 vtable 恢复；内核不通过内核对 `Task` 的实现恢复用户任务。

### 用户任务不在内核 `TaskInner` 中

当前 `TaskInner::new_user` + `utrap_frame` 表示“内核直接按用户上下文恢复”的用户任务；它依赖内核态调度切换，不能作为目标用户任务库的表示。目标：

- 用户任务由用户态任务库定义（A5），包括用户 `Task`、用户栈、用户调度器和用户 vtable；
- 内核只定义内核任务、K、idle；K 保存用户 trap 上下文；
- 内核 `TaskInner` 的 `utrap_frame` 不再参与调度器 `context_type`；它只可能在 O5 之前的旧用户进程路径中残留，B1 要列出并清理。

### 状态与 action

**状态全部由调度器设置**：

| 状态 | 含义 | 设置者 |
|---|---|---|
| `Ready` | 可运行；通常已在就绪队列 | 调度器（`push_prev_task`/`run_task`/唤醒路径） |
| `Running` | 当前在核上运行 | 调度器（`run_task`/`run_shadow_task`） |
| `Blocked` | 不可运行；等待条件或阻塞队列 | 调度器（`thread_entry`/`run_task`/`trap_entry`） |
| `Exited` | 已退出，等待 `dealloc` | 调度器（`run_task`/`thread_entry`） |

**action 也由调度器 API 设置**：

| `SchedAction` | 含义 | 设置者 |
|---|---|---|
| `JustBlock` | 默认；协程 `poll` 返回 `Pending` 时按阻塞处理 | 调度器入口重置 |
| `Yield` | 让出但仍可运行 | 调度器 API（`yield_now`）；调度器 waker 提前唤醒 |
| `Block(id)` | 阻塞到 vsched2 分配的阻塞队列 `id` | 调度器 API（`block`） |
| `Exit` | 退出 | 调度器 API（`exit`） |

OS 不直接调用 `set_state`/`set_action` 完成让权、阻塞或唤醒；只实现这些方法供调度器调用。OS 的 `task_api`/等待队列/定时器要么调用调度器 API，要么只注册调度器 waker。

### TaskState 迁移策略（减少改动面）

不立即删除 `Blocking`/`Waked`，也不做全局重命名：

- OS 内部枚举保留现有变体，`Runable` 仍作为 `Ready` 的内部名；
- `Task::state` 只映射四态：`Running→Running`、`Runable→Ready`、`Blocked→Blocked`、`Exited→Exited`；遇到 `Blocking`/`Waked` **panic**；`Task::set_state` 只接受四态并映射回内部枚举；
- OS 代码不再为调度器任务设置 `Blocking`/`Waked`；旧路径要么删除，要么限制在不会被调度器看到的内核对象上；

### K 的上下文存储：独立 trap 现场，不占内核栈

- K 创建时没有已保存的 trap 上下文：用空业务 Future 构造普通内核任务，初始 `context_type = Coroutine`，不需要为 K 做 `context_type` 特判，也不分配供其保存现场使用的内核栈；
- 用户 trap 保存到 K 后，K 的完整 `TrapFrame`（Box）独立保存在 TCB 的 trap 现场，`context_type = Trap`；该保存不调用 `set_stack_ctx`、不取走当前内核调度栈，也不给 K 填写 `kstack`；
- `TrapInfo::from_task`、现场写回和 `Task::context_type` 都以 K 的 trap 现场为准；`utrap_frame` 属于旧内核用户任务表示，目标用户任务在用户任务库中，K 不借用它；
- 调度器恢复 K 时调用 `run_shadow_task`，不读取 `K.thread_stack()`；`restore_trap_context()` 在当前内核调度栈上复制并消费 K 的 trap 现场，随后返回用户。K 不需要独立的恢复栈；现场消费后 K 回到 `Coroutine`；
- K 的保存入口与内核任务的保存入口不同：前者只保存完整 trap 现场，后者还要把原执行栈交给被 trap 的任务。两者不能为了复用代码而都调用会取走当前栈的 `set_stack_ctx`。

## 规则与不变量

- **I-01 调度器四态**：调度器只看到 `Ready/Running/Blocked/Exited`；OS 内部可暂时保留 `Runable`/`Blocking`/`Waked`，但不得把 `Blocking`/`Waked` 传给调度器；`Task::state` 遇到它们 panic。
- **I-02 action 与状态同锁**：`state` 与 `action` 由同一临界区保护；任何“读状态再改状态/action”的复合操作必须持有 `state_lock`。
- **I-03 状态锁**：`state_lock_acquire` 返回一个 `*const ()` token，`state_lock_release` 用同一 token 释放；同一任务不允许嵌套获取；持锁期间本核中断关闭。OS 内部用“持有者 CPU token”（0 表示空闲）识别持有者：其它 CPU 持有时当前核自旋等待，当前 CPU 再次获取时才按嵌套 panic。
- **I-04 状态锁是唯一同步点**：`state()`/`set_state()`/`set_action()` 自身不获取、不释放锁；调用方必须持有 `state_lock`；锁不可重入，临界区覆盖完整读改写以及需要与队列/通知原子衔接的操作。OS 实现独立不可重入锁 + 无锁访问器；OS 调用点要按 vsched2 Q-076 审计。
- **实现选择**：不采用“多个 CPU 各自置位”的无锁位图作为互斥条件；那样会允许同时置多个位，破坏互斥。正确做法必须把锁字从 0 原子地变为当前 CPU 的位或 token，这与持有者 CPU token 等价，且不受固定位数限制。
- **I-05 OS 不设置普通任务的状态/action**：OS 的让权、阻塞、唤醒、定时路径不直接调用 `Task::set_state`/`set_action`；状态/action 由调度器循环/API 设置。OS 只提供原语和调度器 waker 的调用点。K 的完成发布通过 `complete_trap`，见 A3。
- **I-06 context_type**：有 `StackCtx::Interrupt` 的任务为 `Trap`；有 `StackCtx::Thread` 的任务为 `Thread`；无 `StackCtx` 的协程为 `Coroutine`。K 创建时无 `StackCtx`，因此初始为 `Coroutine`；首次 trap 后为 `Trap`，不为 K 做额外特判。`utrap_frame` 不参与内核 `Task` 的 `context_type`；用户任务由用户任务库实现。
- **I-07 is_kernel**：内核线程/协程、K、idle 为 `true`；用户任务不由内核 vtable 表示，其 `is_kernel` 由用户任务库定义。不能用 `pid == 0` 或 `is_coroutine` 推断。
- **I-08 pid**：内核任务返回所属进程 id（内核进程为 0）；K 返回被中断用户任务 U 的 pid，由 trap 入口 `set_pid`；idle 为 0。
- **I-09 priority**：来源是 `TaskInner.sched_status.priority`；按 vsched2 约定 `0` 最高、`LOWEST_PRIORITY` 最低。返回值超出范围时，低于 `HIGHEST_PRIORITY` 就按 `HIGHEST_PRIORITY` 处理，高于 `LOWEST_PRIORITY` 就按 `LOWEST_PRIORITY` 处理。K/idle 不参与就绪队列，返回 `LOWEST_PRIORITY`。用户可见的调度策略到该值的映射不在 A2 范围。
- **I-10 wake data**：`set_wake_data(u64)` 做单次原子写（Release）；OS 侧提供 `get_wake_data()`（Acquire），不通过 `Task` trait 暴露 getter；只有目标地址空间的接收方可以写。
- **I-11 恢复**：`restore_thread_context` 只恢复同特权级线程；`restore_trap_context` 按保存的 `sstatus.SPP` 选择 `preempt_return`（SPP=1，内核）或 `user_return`（SPP=0，用户）；两者都不切换地址空间、不设置当前栈。
- **I-13 退出**：`dealloc` 只在任务按状态机到达 `Exited` 后调用；K 不复用 `dealloc`（per-CPU 槽保留），idle 不退出。
- **I-14 唤醒/入队归调度器**：OS 不用 `push_task` 实现普通等待队列的唤醒，也不在等待队列里做 `Ready`/`Blocked` 转换；任务创建/初始化和 K 完成发布按调度器提供的 API 处理。提前唤醒、重复入队由调度器 waker 处理。
- **I-15 K 现场与栈解耦**：K 的完整 trap 现场独立于任何内核栈；K 不从调度器取栈，`thread_stack()` 不用于 K，恢复以当前内核调度栈为载体。内核任务被 trap 时仍保留其原执行栈，不能套用 K 的无栈现场规则。
- **I-16 线程恢复与协程返回**：`restore_thread_context` 不提前开中断；线程返回包装（以及未来初始 Thread 的启动包装）在真实任务栈上调用 `resume_current_thread()`。协程内调用线程 API 后，恢复和返回都在原在途 `poll` 中完成；**线程上下文恢复后要求 `context_type` 回到 `Coroutine`**（OS 消费临时 Thread `StackCtx` 后满足），C8 在 `poll` 返回后检查。活动栈所有权归调度器栈池，OS 的 `poll` 在返回 `Poll` 前不得换栈或释放它。

- **I-17 协程 IRQ 边界（已实施，待运行验收）**：首次与后续 poll 均由调度器恢复 `TaskInner.irq_state`，返回即关 IRQ 并保存实际状态。移除任务级 `IrqWrapper`，保留局部保护；异步等待只跨 Pending 保存登记，不持有 IRQ guard。普通内核任务及进程内服务初始开，handler、idle、boot、K 初始关，用户线程暂不变。合法状态由架构层提供，不把布尔值当掩码。旧手动 poll 见 [A8](a8-sched-api-integration.md)；[O1-IRQ 与独立 O1-WQ](../../plans/0001-scheduler-adaptation/irq-wait.md) 分别验收任务边界和等待登记。

## 路径/时序（调度器实现，OS 只需提供原语）

> 本节只用于接口对齐。状态/action 的转换由 vsched2 调度循环/API 完成，OS 不实现；OS 的职责是保存上下文、注册 waker 和提供 trap 入口。

| 场景 | OS 侧职责 | 调度器侧职责 |
|---|---|---|
| 线程让权/阻塞 | `resched()` 保存 `Thread` 上下文并进 `raw_thread_entry` | 调度器 API 设 action；`thread_entry` 设状态/入队 |
| 协程让权/阻塞 | 无（`poll` 由调度器调用） | 调度器设 action、`run_task` 设状态 |
| 唤醒 | 等待队列只保存/触发调度器 waker（协程来自 `poll(cx)`，线程来自 `current_task_waker`）；不设状态、不 `push_task` | waker 在 Running 时设 `Yield`，Blocked 时置 `Ready` 并入队 |
| 用户 trap | trap 入口把完整现场保存到 K；不取走当前内核栈 | `trap_entry` 设 K 状态、入队；handler 完成置 Ready |
| K 恢复 | `restore_trap_context()` 消费 K 的独立现场；不以 K 的栈为恢复栈 | `kschedule` 切 vspace、`run_shadow_task` 设 `CURRENT_TASK`/状态，并以当前调度栈恢复 |
| 内核 trap | trap 入口保存到当前任务 | `trap_entry`/`run_task` 设状态并恢复 |
| 线程恢复/协程返回 | `restore_thread_context` 消费 Thread 现场并保持关中断；返回包装调用 `resume_current_thread` | `run_task` 安装线程栈；线程上下文恢复后要求 `context_type` 回到 `Coroutine`；C8 在 poll 返回后检查并管理活动栈 |

### 线程让权/阻塞

1. 调度器 API 设置 `SchedAction`（`Yield`/`JustBlock`/`Block(id)`/`Exit`）；
2. OS `resched()` 保存 `Thread` 上下文并进入 `raw_thread_entry`；
3. 调度器入口按 action 设置状态并入队/阻塞/退出；
4. OS 不设置 `TaskState`。

### 协程让权/阻塞

1. 调度器 API 设置 action；
2. `poll` 返回 `Pending`；
3. `run_task` 在状态锁内读取 action 并设置状态；
4. OS 不设置 `TaskState`。

### 唤醒

1. OS 等待队列/定时器持有调度器 waker（协程来自 `poll(cx)`；线程来自 `current_task_waker()`）；
2. `notify_*` 调用 `waker.wake()`；
3. 调度器 waker 在 `Running` 时设 `Yield`，在 `Blocked` 时置 `Ready` 并入队；
4. OS 不读取/修改任务状态，不直接 `push_task`。

### K 的恢复

1. handler 完成，K 置 `Ready`（调度器）；
2. `kschedule` 按 K.pid 切换地址空间；
3. `run_shadow_task` 设置 `CURRENT_TASK = U`、K 状态 `Running`；它不读取 `K.thread_stack()`，也不把某个 K 专属栈设为当前栈，当前内核调度栈就是恢复载体；
4. 调用 `K.restore_trap_context()`；该函数在当前内核栈上复制并消费 K 的完整 trap 现场，用户的 sp 来自现场，`sstatus.SPP == 0`，走 `user_return`；
5. K 的现场消费后 `context_type` 回到 `Coroutine`，等待下一轮用户 trap 再保存；K 不给调度器留下待回收的专属线程栈；
6. 恢复用的当前内核栈仍归调度器栈池，K 不持有它。C8 不在 `sret` 前释放它；该栈在下一次从用户进入内核、确认 CPU 已实际离开后回收。不能以“栈池是 per-CPU、其它执行流不会取用”为由在 `sret` 前释放它，因为释放的是当前仍在执行的栈内存。

### 线程恢复与协程内 resched

1. 协程在其 `poll` 内调用线程 API（如 `yield_now`/`park_current`）；OS `resched()` 把当前执行流保存为 `Thread` 上下文，调度器可能先运行其它任务；
2. 再次选中该任务时，调度器按 `Thread` 取走并安装它的内核栈（`thread_stack` 的栈对象交给调度器栈池），调用 `restore_thread_context()`；
3. `restore_thread_context()` 消费 Thread 的 `StackCtx`，在任务栈上返回原来的 API 包装，且不提前开中断；
4. 包装调用 `resume_current_thread()`，在真实任务栈上完成延迟栈回收并恢复该任务保存的 IRQ 状态，然后返回原在途 `poll`；
5. 线程上下文恢复后要求任务的 `context_type` 回到 `Coroutine`；OS 消费临时 Thread 现场后即满足这个条件。`poll` 返回后控制流回到 C8 调度循环，由 C8 检查该条件；活动栈仍归调度器栈池，OS 的 `poll` 不释放或换走它；
6. 当前 OS 直接创建 K、handler、派发任务和子服务任务时都走初始 `Coroutine`。若后续创建以 `Thread` 启动的任务（例如 A5 的用户线程构造），必须由启动包装在业务入口前调用 `resume_current_thread()`。

### 内核任务被 trap

1. 入口把 trap frame 保存到当前内核任务的 `StackCtx(CtxType::Interrupt)`；
2. 调度器选择该任务时 `context_type = Trap`；
3. `restore_trap_context()` 根据 `sstatus.SPP` 选择 `preempt_return`（内核 trap）或 `user_return`（不应发生在内核任务上，若发生说明状态错误）。

## OS 等待队列、线程 Waker 与阻塞队列（Q-011，已关闭）

不能替换的原因：

- vsched2 block queue 是固定容量：`BLOCK_QUEUE_NUM`（当前 16）、`BLOCK_QUEUE_SIZE`（当前 64），不是按 OS 对象动态增长；
- 它没有超时、没有按对象键（futex 地址、pipe 端点等）索引的能力；OS 的等待对象数量和生命周期远超 16 条队列；
- 它是进程/特权级私有的（用户态和内核态各一份），而 OS 的某些等待需要跨地址空间/跨特权级；
- OS 的等待语义包含条件重查、公平性、通知计数和对象生命周期；block queue 只提供“挂起/唤醒”原语。

Q-011 的结论（vsched2 D-007/Q-077，`244a29c`）：

- **协程**：等待队列保存 `poll(cx)` 注入的调度器 Waker；
- **线程**：用 `current_task_waker()` 取得调度器 Waker；等待时调用 `park_current()`（`JustBlock`），不进入 block queue；
- **统一唤醒**：外部等待队列保存 Waker，事件到达时直接 `Waker::wake()`；`Blocked → Ready` 入队，`Running → Yield`；
- **不增加停车层**：调度器不保存 OS 任务作为“停车”条目；block queue 仍只用于调度器自己的阻塞 API；
- **用户任务库**：A5 复用同一套 Waker/`park_current` 机制；
- **生命周期**：Waker 非拥有、不持 Task 强引用；外部等待队列必须在任务退出/队列销毁前注销 Waker；同一阻塞周期只支持一个 Waker，多唤醒源需要额外协议。

| 等待类型 | 做法 |
|---|---|
| 协程/future 等待 | OS 等待队列保存 `poll(cx)` 的 Waker；`notify_*` 调 `wake()`；不设置状态/action |
| 线程等待 | OS 等待队列保存 `current_task_waker()` 的 Waker；**先注册 Waker，再重新检查条件，再 `park_current()`**；不进入 block queue |
| 定时等待 | timer 保存对应 Waker；到期 `wake()`；不设置状态 |
| futex/poll/select 等 | 保留 OS 等待队列；按线程/协程分别使用 `current_task_waker`/`cx.waker()` |

`taskctx::wakeup_task` 和 OS 侧 Waker 不再用于调度器任务；`task_api::block_current` 改为“注册 Waker + 重新检查条件 + `park_current()`”。

Q-012 的补充：[A3](a3-trap-k-handler.md) 的专用内核服务派发任务直接等待**一个调度器阻塞队列**，由所有 CPU 的 handler 通过同一队列通知唤醒；这是多个生产者通知一个固定等待任务的特例。它不改变上述一般 OS 等待队列使用 Waker 的结论，也不把一般对象等待搬到 block queue。

## 接口影响

| 项 | 旧 | 新 | 理由 |
|---|---|---|---|
| `TaskState` | `Running/Runable/Blocking/Waked/Blocked/Exited` | 调度器可见 `Ready/Running/Blocked/Exited`；OS 内部暂留旧枚举，`Blocking/Waked` 不泄漏、遇到即 panic | 减少一次性删除/重命名的改动面，同时保证调度器边界 |
| `state`/`set_state` | 加锁，返回旧状态 | 作为调度器原语；调用方必须持 `state_lock`；访问器自身不加锁；OS 代码不调用 | 状态由调度器设置；状态锁是唯一同步点 |
| `set_action` | 无 | 作为调度器原语；OS 代码不调用；默认 `JustBlock` | action 由调度器 API 设置 |
| `state_lock_acquire/release` | 无（只有 `state_lock_manual`） | 返回/释放 token；独立不可重入锁；`state`/`set_state`/`set_action` 自身不加锁 | 调度器在锁内完成“检查通知 + 入队”；访问器不做同步 |
| `priority` | 恒 `0` | 使用 `sched_status.priority`；高于 `LOWEST` 时按 `LOWEST` 处理，低于 `HIGHEST` 时按 `HIGHEST` 处理 | 目标按优先级选择；OS 已有调度状态 |
| `is_coroutine` | `!have_stack_ctx()` | 删除，改用 `context_type` | `bool` 无法表达 trap |
| `restore_context` | 通用恢复 | 拆为 `restore_thread_context`/`restore_trap_context` | 避免按 TCB 类型猜是否 `sret` |
| `poll` | 无 `cx`，内部造 waker | `poll(&self, cx)` 使用传入 `cx` | 调度器负责 waker；OS 不重复构造 |
| `is_kernel` | 恒 `true` | 内核线程/协程/K/idle 为 `true`；用户任务由用户任务库定义 | 不把用户任务混入内核 vtable |
| `pid`/`set_pid` | 已有 | 语义不变；K 用 U 的 pid | 目标 K 的地址空间归属 |
| `set_wake_data` | 无 | 增加 `AtomicU64` 字段 + OS getter | 接收队列写 TCB；单次原子写 |
| IRQ state | `IrqSave::State` | `usize` | 共享代码不依赖 `kernel_guard`；与 `Irq` 接口一致 |
| `match_set_state` | 旧 trait 有 | 目标 trait 删除；OS 实现不再保留 | 四态 + action 取代多状态匹配 |
| 等待队列/定时器 | 置 `Blocking` | 只保存/触发调度器 waker；不设置状态/action | 状态归调度器；避免提前唤醒丢失/重复入队 |
| `taskctx::wakeup_task` | 直接改状态并 `push_task` | 删除；OS 等待队列保存调度器 Waker；OS 不再实现唤醒状态机 | 唤醒状态归调度器；Waker 非拥有、需注销 |
| `task_api::yield_now`/`exit_current` | 置 `Runable`/`Exited` | 调用调度器 API；OS 不置状态/action | 状态/action 由调度器设置 |
| 线程外部等待 | 只能进 block queue/OS waker | `current_task_waker()` + `park_current()`；Waker 由 OS 等待队列保存 | 线程没有 `poll(cx)`，但不需要调度器停车层（D-007） |
| K 完成发布 | 无 | 子服务任务调用 `complete_trap(task, is_shadow)` | OS 不直接置 K 状态；A3 |
| K 的上下文 | `utrap_frame` 或通用上下文 | 初始无保存上下文/`Coroutine`；首次 trap 后保存完整 trap 现场，`kstack` 为空，K 不占内核栈 | K 以普通任务创建，不为 K 特判；`restore_trap_context`/`TrapInfo::from_task` 使用 trap 后的上下文 |
| `thread_stack` | 从 `StackCtx` 取出 `kstack` 并裸指针交给调度器 | Thread/Trap 调用一次并把栈对象交给调度器栈池；K 不调用 | C8-04/09：K 现场独立于栈，内核任务仍保留原执行栈 |
| 用户任务 | 内核 `TaskInner` + `utrap_frame` | 用户任务库/用户 vtable | 目标用户任务不在内核定义（A5） |

### Q-005 优先级核对（已决定）

- O1 前代码：`TaskInner` 的 `SchedStatus` 默认 `SCHED_FIFO/1`（`modules/taskctx/src/task.rs:248-251`、`:289-292`）；`sched_setparam` 对 `SCHED_OTHER`/`BATCH`/`IDLE` 只接受 0，对 `FIFO`/`RR` 接受 1–99（`modules/syscall/src/syscall_task/imp/schedule.rs:169-188`）。vsched2 的优先级是 `0` 最高、`15` 最低（`build.rs:20-22`）。
- 12/21 检索 O1 前 Rust 源码：任务构造只把默认优先级写为 `1`（`TaskInner::new`、`new_user` 两处）；没有把 16–99 硬编码到任何任务。`set_priority` 当前是返回 `false` 的占位实现；`sched_setparam` 仍可接受调用者运行时传入的 0 或 1–99。
- 已决定：A2 的内核 `Task` 直接返回 `sched_status.priority`，并把返回值限制在 0–15 之间；大于 15 时按 15 处理（字段是无符号整数，小于 0 不会发生），不在内核 vtable 做 POSIX 方向反转。默认内核任务因此从旧实现的 `0` 变为 `1`，handler 构造默认 `0`，K/idle 取最低。
- O1 实施：handler 构造写 `0`，其余内核任务默认 `1`；`Task::priority` 调用同一限制函数，0/1/15/16/99 的边界以编译期断言检查。K/idle 的取值仍随 A3/A4 实现。
- 用户任务不在内核 vtable。用户可见的 POSIX 策略到 vsched2 的转换属于 A5：`SCHED_OTHER/BATCH/IDLE` 的 0 映射到最低，`FIFO/RR` 的更大数值映射到更小数值（例如 1 最低、99 最高）。运行时 `sched_setparam` 的 16–99 不能直接作用于内核任务；A5/A2 后续要让该路径只写用户任务或做策略转换。

## OS 内部改动（O1 已实施 1–3、5–9、11；第 4 项保留旧信号路径，第 10 项中 K/idle 属 A3/A4）

1. `TaskState` 不立即删除/重命名；`Task::state`/`set_state` 做四态映射，`Blocking/Waked` panic；O7 再清理旧变体。
2. `TaskInner` 增加 `action: UnsafeCell<SchedAction>`、任务创建标记（K/idle 不要求独立枚举）、`wake_data: AtomicU64`、IRQ 状态 `AtomicUsize`。
3. 状态锁实现为独立不可重入锁 + 无锁访问器；`state()`/`set_state()`/`set_action()` 不再加锁；OS 调用点要审计是否都在锁内（vsched2 Q-076）。
4. `taskctx::wakeup_task`/OS Waker 删除或改为调度器 Waker；`TaskInner::join` 只注册 Waker；`task_api::thread_join` 用 `current_task_waker` + `park_current`。
5. `WaitTaskList::prepare_to_wait`、`set_alarm_wakeup` 删除 `set_state(Blocking)`；改为保存调度器 Waker（协程 `cx.waker()`，线程 `current_task_waker()`）。
6. `thread_yield`/协程让权调用调度器 API；OS 不设置 `TaskState`/`SchedAction`。
7. 线程等待：注册 Waker → 重新检查条件 → `park_current()`；协程等待使用 `poll(cx)` 的 Waker。不把 block queue 当通用停车层。
8. `restore_from_stack_ctx` 拆成两个函数；`Task::restore_*` 按 `context_type` 调用；`restore_thread_context` 保持关中断并消费 Thread 现场，`restore_trap_context` 读 `sstatus.SPP` 分支；两者都不开中断。
9. `Task::poll` 使用传入 `cx`，删除内部 `waker_from_task`。
10. K/idle 不新增独立任务种类（逻辑角色由登记表达）；K 创建时是空业务 Future 的 `Coroutine`，不要求初始 `Running`；登记由调度器校验后设为 `Running`；K 不需要独立内核栈，用户 trap 的完整现场独立保存，`StackCtx` 不带 `kstack`；恢复以当前调度栈为载体；K 的 `dealloc` 不释放槽位。
11. `TaskInner::new_user`/`utrap_frame` 的用户任务路径在 A5 前保留但不得进入内核 vtable；B1 列出所有调用点，O5 清理。

## 验证

| 测试 | 场景 | 期望 |
|---|---|---|
| 调度器四态 | `Task::state` 对内核任务 | 只返回 `Ready/Running/Blocked/Exited`；`Blocking/Waked` 触发 panic |
| OS 不设状态 | 等待/定时/让权/唤醒路径 | 不出现 `set_state`/`set_action`/`push_task` 的 OS 调用；状态由调度器设置 |
| 状态锁内读写 | `state_lock_acquire` 后调用 `state()`/`set_state()`/`set_action()` | 不死锁、不加锁；锁外访问视为 bug；同任务嵌套 acquire 明确 panic |
| 跨核状态锁竞争 | 一个 CPU 持有状态锁时，另一个 CPU 获取同一任务 | 后者自旋等待，持有者释放后成功取得；不能把跨核同步误判为嵌套 |
| 提前唤醒 | 任务 `Running` 时调度器 waker 唤醒 | 调度器置 `Yield`；OS 不重复入队 |
| 阻塞唤醒 | 任务 `Blocked` 时调度器 waker 唤醒 | 调度器置 `Ready` 并入队一次 |
| 上下文类型 | 内核线程/协程/trap、K、idle | `Thread`/`Coroutine`/`Trap`；`utrap_frame` 不参与 |
| K 上下文 | K 创建、首次 trap 与恢复 | 创建时 `Coroutine`/无已保存上下文/不占内核栈；首次 trap 后保存完整现场且 `kstack` 为空；`TrapInfo::from_task` 可读；恢复后不留下 K 专属栈 |
| 线程恢复 | Thread 上下文恢复与返回 | `restore_thread_context` 不提前开中断；返回包装调用 `resume_current_thread`；Thread 的栈对象只交给调度器一次 |
| 协程内 resched | 协程 poll 内调用线程 API 后返回 | 恢复原在途 poll；线程上下文恢复后 `context_type` 回到 `Coroutine`；C8 在 poll 返回后检查；OS 不释放调度器当前持有的活动栈 |
| 用户任务边界 | 内核 vtable 调用点 | 不接收用户任务；用户任务在 A5 |
| priority | 不同的 `sched_status.priority`，包括超出 0–15 的值 | 高于 15 时按 15 处理，低于 0 时按 0 处理；K/idle 为最低 |
| wake data | 接收方写 `u64`，任务读取 | 单次原子写可见；无撕裂 |
| K 状态 | `Blocked → Ready → Running` | K 不入就绪队列，重复完成不重复恢复 |
| 等待队列 waker | 协程等待队列 notify | 调用调度器 Waker；不设置状态 |
| 线程外部等待 | `current_task_waker` + `park_current` | 线程 `Blocked` 后被 `wake`；提前唤醒不丢失；不进入 block queue |
| 多核 | 4 核并发唤醒/让权 | 不丢失、不重复入队 |
| 回归 | `coroutine_test`/`thread_test` | S1 同步点通过 |

## 未决/风险

1. **状态锁调用点审计**：O1 已让调度器接口使用不可重入锁并让等待/定时/线程路径不再写状态；旧用户任务信号、executor 退出和异步 syscall 路径仍保留旧状态操作，留待 A5，不能继续外推到新路径。
2. **Waker 生命周期**：OS 等待队列/定时器保存的 Waker 指向调度器任务；任务退出/队列销毁前必须注销，避免悬垂唤醒；同一阻塞周期只支持一个 Waker。
3. **旧 `taskctx::wakeup_task` 调用点**：`signal.rs` 等仍有直接调用；A5 前必须区分内核任务/用户任务，不能继续用旧状态机。
4. **K 的 TCB/现场**：K 以空业务 Future 的普通任务创建（初始 `Coroutine`）；首次 trap 后完整现场独立保存，K 不占内核栈；不要求初始 `Running`，登记后由调度器设置；A3 决定构造器和生命周期，C8 的 K 恢复/现场消费要单独验证。
5. **`sstatus.SPP`**：O1 的 `restore_trap_context` 已按 `sstatus.SPP` 选择 `preempt_return`/`user_return`；K 的用户 trap 帧来源、独立现场和真实恢复仍由 A3/C8/B-RUN 验证。
6. **旧用户任务路径**：`TaskInner::new_user`/`utrap_frame` 在 A5 前仍可能存在；B1 要逐个检查内核 vtable 调用点，避免误恢复。
7. **`thread_stack` 的栈移交**：C8-04/09 下，Thread/Trap 的 `thread_stack()` 把该上下文的栈对象指针交给调度器栈池，`TaskInner` 不得保留第二份所有权；K 不调用此接口。当前 OS 的 `Box::into_raw` 取出 `kstack` 后，由调度器在安全栈上接管和回收；该路径仍需 C8/OS B-RUN 验证，不能用编译通过替代。
8. **handler 与旧用户路径**：当前 OS 的 `TrapInfo::handle` 仍保留旧的阻塞调用并返回 0；C7/C8 的 handler API 已可用，但 A3/Q-012 的非阻塞处理、请求队列/派发任务和唯一完成方尚未接入（Q-012 已按 A3 可选方向 2 决定由服务派发任务/请求队列创建子服务任务）。`taskctx::wakeup_task` 与 executor 退出/异步 syscall 的旧状态路径不在 O1 验收范围内。

## 相关文档

- [设计索引](README.md)
- [协程模型差异（必读）](coroutine-model.md)
- [A1：vDSO 生成与 vtable ABI](a1-vdso-abi.md)
- [A3：trap 入口、K 与 handler](a3-trap-k-handler.md)
- [0001 调度器适配计划](../../plans/0001-scheduler-adaptation/README.md)
- [OS 契约](../../../../vsched2/doc/analysis/scheduler-refactor/os-contract.md)
- [vsched2 调度循环设计](../../../../vsched2/doc/design/scheduling-loop/design.md)
- [vsched2 阻塞队列实现](../../../../vsched2/src/block_and_wake/block_queue.rs)
- [D-007：线程外部等待采用 Waker + park_current](../../../../vsched2/doc/decisions/0007-thread-external-wake.md)
- [问题台账](../../questions.md)
