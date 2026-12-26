---
status: decided
applies_to:
  - modules/taskctx/src/task.rs
  - modules/executor/src/api.rs
  - modules/executor/src/executor.rs
  - modules/trampoline/src/task_api.rs
  - modules/trampoline/src/vsched2/handler.rs
  - modules/trampoline/src/vsched2/service.rs
  - modules/trampoline/src/vsched2/mod.rs
  - modules/syscall/src/syscall_task/imp/task.rs
---

# A8：原调度 API 与退出收口

> 目标设计，不是现状。2026-12-23 用户要求核对“原调度 API（让出、阻塞、退出等）是否接入调度器 API”，并指出 `executor::exit` 未适配调度器退出。低层规则仍以 [A2](a2-task-state-action.md)、[A3](a3-trap-k-handler.md) 为准。
>
> **用户确认（2026-12-23）**：O3 处理完 trap 后退出的是子服务任务，原用户任务由 `complete_trap` 和现场写回恢复。纯内核任务不登记 `signal_modules`（Q-017）；统一退出见 Q-018。
>
> **术语（2026-12-24）**：本文的“用户线程”指 async-os 中可返回用户态的内核级线程（带用户 trap 现场、可回到用户态的 kernel Task），不是 vsched2 用户调度器中的“用户任务”。
>
> **用户决定（2026-12-24）**：`task=None` 的 trap 子服务改用纯内核构造器；任务以显式类别/进程成员标记区分纯内核、进程内内核服务和 async-os 用户线程；OS 退出入口按类别统一，进程内内核服务与用户线程共享进程成员清理，用户线程特有动作仅对用户线程执行。Q-018 因此关闭，实现归 A8-O1b-3。

## 结论

- `task_api` 的让出、阻塞、睡眠、join 和线程退出大多已有调度器路径，符合 A2 I-05；缺口集中在进程/任务退出清理和遗留 `IS_ASYNC` 系统调用分支。
- `executor::exit` 按当前任务类别清理，再调用 `exit_current`。O3 子服务完成请求后调用它，只有进程内服务需要注销 `signal_modules`。
- 纯内核任务新增 `executor::new_kernel_task`：pid=0、内核地址空间、不登记 `signal_modules`/`TID2TASK`、不自动发布。`executor::spawn` 是它的立即发布版本；handler 和派发任务已改用该入口。
- Q-018 已实施：`TaskKind` 区分 `KernelOnly`、`ProcessKernel` 和 `UserThread`。
- 用户来源 trap 的 `exit` 系统调用需要退出 K 中保存的用户任务，而普通 trap 子服务退出只恢复用户任务；两者语义不同，仍由 A5/O5 处理。

## 代码审计（2026-12-23）

| 入口 | 现状 | 判断 |
|---|---|---|
| `TaskApiImpl::yield_now/block_current/exit_current`（`modules/trampoline/src/task_api.rs:238-269`） | 线程/协程按 feature 使用调度器 Future 或线程包装 | 已接入 |
| `thread_yield/thread_blocked/thread_exit`（同文件 `:312-333`） | 调用 `libvsched2::yield_now`、`park_current`、`exit` | 已接入 |
| `task_api` 的睡眠、join、等待队列 | 使用调度器 Waker、状态锁和 `block_current`/Future | 已接入；不直接改任务状态 |
| `executor::exit`（`modules/executor/src/api.rs:136-253`） | 清理后通过 `exit_current()` 退出，不再直接写 `Exited` | 已接入；O3 子服务调用它 |
| 遗留 `IS_ASYNC` 系统调用分支（`modules/trampoline/src/task_api.rs:118-170`） | 临时替换 `CurrentTask`，pending 时直接 `set_state(Runable)`，未按调度器发布 | **未接入**；属于旧用户运行时路径，应在 A5/O5 中删除或重做 |
| `executor::new_kernel_task_init`（`modules/executor/src/api.rs`） | 纯内核启动期任务：内核页表 token、初始 `Running`、不登记进程表 | 初始化特例，不自动发布 |
| `current_executor()`（`modules/executor/src/api.rs:46-60`） | 内核 pid=0 直接返回 `KERNEL_EXECUTOR` | 已补齐 |

## 内核任务构造与退出接口

| 项 | `executor::spawn`/`spawn_raw` | `executor::new_kernel_task` | `Executor::new_ktask` |
|---|---|---|---|
| 所属执行器/地址空间 | 固定 pid 0、内核地址空间 | 固定 pid 0、内核地址空间 | 本 `Executor` 的 pid 和地址空间 |
| 进程登记 | 不登记 `signal_modules`/`TID2TASK` | 不登记 `signal_modules`/`TID2TASK` | 登记 `SignalModule`；不加入 `Executor.tasks`/`TID2TASK` |
| 发布 | 立即 `push_task_into_current` | 不自动发布；调用方负责首次登记/发布 | 不自动发布；调用方负责首次登记/发布 |
| 典型用途 | 创建后即可运行的纯内核任务 | 必须先准备/登记的纯内核任务：handler、派发任务、未来 idle | 需要目标用户 vspace 的进程内内核任务：trap 子服务、遗留 async syscall handler |
| 退出接口 | Future 返回或 `executor::exit` | Future 返回或 `executor::exit` | `executor::exit` 注销进程登记后调用 `exit_current` |

`new_kernel_task_init` 只用于每 CPU 启动期初始任务（K、boot），不登记 `signal_modules`/`TID2TASK`、不自动发布、创建时已是 `Running`。`new_ktask_init` 已删除。O3 需要用户 vspace 时必须使用目标 `Executor::new_ktask`，以便按目标地址空间解释系统调用/缺页。

## 纯内核任务登记现状

Q-017 已实施：handler、派发任务改用 `executor::new_kernel_task`，不再登记 `signal_modules`。当前分类：

- `executor::spawn`/`spawn_raw`：pure kernel main、`aos_api::spawn`；不登记。
- `executor::new_kernel_task`：handler、派发任务、内核空间子服务；不登记。
- `executor::new_kernel_task_init`：K、boot；不登记。
- 目标 `Executor::new_ktask`：用户空间 trap 子服务、遗留 async syscall handler；登记 `signal_modules`，不登记 `TID2TASK`。
- 用户任务 `new_user`/clone：登记 `signal_modules` 和 `TID2TASK`。

**没有内核任务进入 `TID2TASK`**。进程内 trap 服务在 A5/O5 前仍保留 `signal_modules` 兼容；不能把服务换成 `spawn`（丢失目标 vspace），也不能现在删除 `signal_modules`（系统调用信号查表和 `executor::exit` 会失败）。

当前不使用的 `IS_ASYNC` 和 TAIC 系统调用路径仍调用 `new_ktask`：它们是进程内内核任务（需要目标 vspace 和现有进程登记），不是纯内核任务；保留到 A5/O5 删除或重做，本轮不迁移为纯内核构造。启动期任务已全部改用 `new_kernel_task_init`，没有纯内核任务再调用 `Executor::new_ktask`/`new_ktask_init`。

O3 根据请求所需的地址空间选择新服务的构造器。`task=None` 和有现场但目标为内核空间的请求均使用 `new_kernel_task`；后者仍需写回现场并调用 `complete_trap`。目标为用户空间时使用目标 `Executor::new_ktask`。这不改变被中断任务的类别。

### IS_ASYNC 的局部兼容（选择一，已实施，待运行验收）

`user_task_top` 按寄存器值选择的遗留分支绕过 `run_coroutine`。移除 `IrqWrapper` 时，只在此处显式保护单次手动 poll：关 IRQ 并保存调用者状态后切换身份，恢复子任务 IRQ，poll 返回立即关 IRQ 并保存子任务状态，Ready/Pending 均先恢复调用者身份再恢复其 IRQ。临时身份期间不得 await。见 [O1-IRQ](../../plans/0001-scheduler-adaptation/irq-wait.md)。该过渡不解决旧发布、抢占及生命周期问题，整体重做仍归 A5/O5。

## 任务类别与统一退出

调度器层已经统一：所有任务最终都通过 `exit_current`/Future 返回退出；`executor::exit` 只是在调度器退出前执行 OS 清理。

已核对 handler 的 pid 行为与当前调度器设计一致：vsched2 `trap.md` I-04 和已关闭的 Q-024 规定，只有 handler 阻塞时才把其 pid 设为当前 K 的 vspace，运行中不修改，handler 内部也不切 vspace；C8 `TrapHandlers::wake` 只在 Blocked 时 `set_pid`，`ShadowTasks::begin` 设置 K 的 pid。因此这是调度器的当前 vspace 选择，不是进程成员身份。handler 是全局纯内核任务，K 是每 CPU 影子特例。

### TaskKind

采用 `TaskKind` 枚举（或等价的进程成员标记），由任务构造函数设置并保存在 `TaskInner`；C8 的 `pid`/vspace 变化不改变它：

| 类别 | 进程成员 | 进程登记 | 用途/构造 | 退出策略 |
|---|---|---|---|---|
| `KernelOnly` | 否 | 无 `signal_modules`/`TID2TASK` | `new_kernel_task`/`new_kernel_task_init`/`spawn`；handler、派发任务、`task=None` 子服务、boot | 不执行用户退出策略；直接由调度器退出 |
| `ProcessKernel` | 是，pid>0 | `signal_modules`；不登记 `TID2TASK` | 目标 Executor 的 `new_ktask`；进程内 trap 子服务等不可返回用户态的内核任务 | 只做进程成员清理，再做调度器退出；不执行 leader/退出信号等用户线程动作 |
| `UserThread` | 是，可返回用户态 | `signal_modules`、`TID2TASK` | 用户线程 `new_user`/clone | 现有用户线程退出策略（含 leader、退出信号、clear_child_tid、TID 清理） |

K 是影子特例，不作为三类的正常任务处理；K 不退出。handler 作为 `KernelOnly` 可由 C8 设置当前 pid，但类别不变。

### 不变量与退出入口

- 纯内核任务不进入任何进程登记；`pid=0` 下不得出现登记了 `signal_modules` 的 `ProcessKernel`。`task=None` 子服务必须用纯内核构造器，不能再用 `KERNEL_EXECUTOR.new_ktask`。
- `TaskKind` 是唯一类别来源；不从 pid、当前 vspace、`signal_modules` 或 `TID2TASK` 是否存在推断类别。
- `TID2TASK` 只登记 async-os 用户线程；`ProcessKernel` 不进入该表，否则信号/线程查找会把它当用户线程。
- OS 只保留一个任务退出入口（`executor::exit`），按类别分派：`KernelOnly` 跳过进程清理；`ProcessKernel` 与 `UserThread` 共享进程成员清理；用户线程特有动作仅对 `UserThread`。最后统一调用 `exit_current`。
- `ProcessKernel` 与 `UserThread` 都必须被进程生命周期管理；目标进程退出时的在途服务收尾仍受 [Q-016](../../questions.md) 约束。

`TaskInner::new`、`new_process_kernel`、`new_user` 分别设置三类身份，通过 `kind()` 只读访问。进程内服务和非 leader 用户线程通过 `unregister_member` 注销信号记录；leader 仍按原进程销毁流程整表清理。

## 约束与风险

1. **策略与原语分离**：OS 清理与用户进程策略在 `executor::exit` 内，最终退出交给 `exit_current`；OS 不直接写状态/action（A2 I-05）。
2. **构造器与退出接口配套**：纯内核任务调用 `executor::exit` 不查进程表；进程内服务不能仅靠 Future 返回注销信号记录。
3. **目标进程并发销毁**：进程内服务持有目标 `Executor` Arc，注销不要求信号记录仍在，但退出仍从 `PID2PC` 查找；leader 先删除该项时仍会失败，见 [Q-016](../../questions.md)。
4. **用户 `exit` 系统调用**：在 O3 委托模型中运行在子服务任务内；普通 trap 后服务退出是正确的，但 `exit` 系统调用应同时结束原用户任务。这需要 A5/O5 的目标任务身份设计。

## 建议实施拆分

- **A8-B1/B2/B3**：补齐调用点、退出协议和接口影响；B 文档应给出 `signal_modules`、`TID2TASK`、`Executor.tasks` 三项登记与退出的对应表。
- **A8-O1b-1（进程内服务收尾）**：已实现。`executor::exit` 使用调度器退出；trap 子服务完成请求后调用它。
- **A8-O1b-2（纯内核构造统一）**：已实现。新增 `executor::new_kernel_task` 和 `executor::new_kernel_task_init`；handler/派发任务、K、boot 改用它；旧 `Executor::new_ktask_init` 删除；初始化不再通过 `block_on` 调用异步 `new_ktask`。
- **A8-O1b-3（TaskKind 与退出接口统一）**：已实现，见上文及 [B4 验证](../../analysis/os-adaptation/trap-idle/b4-validation.md)。
- **A8-O1b-4（回归）**：单/四核编译、重复服务收尾、handler/派发任务运行、退出/join/等待场景；C9 idle 未到时明确标出阻塞。

## 未决问题

- 目标进程被销毁时在途子服务的退出与注销；见 [Q-016](../../questions.md)。
- 用户来源 trap 的 `exit` 系统调用如何把退出意图交给 K 中的用户任务；需要 A5/O5。

## 相关但独立

外部中断的 PLIC ack 不属于本计划。用户已确认当前没有外部中断源，暂不实现；将来需要 PLIC 平台初始化、源编号和 handler 命名空间，以及“入口前 claim、处理中保存源号、处理后 complete”的跨 trap 传递设计。
