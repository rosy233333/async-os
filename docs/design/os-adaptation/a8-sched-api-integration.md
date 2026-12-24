---
status: draft
applies_to:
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
> **用户确认（2026-12-23）**：O3 处理完 trap 后退出的是子服务任务，原用户任务由 `complete_trap` 和现场写回恢复；`executor::exit` 作用于子服务任务是预期行为。纯内核任务不登记 `signal_modules`，并增加不自动发布的纯内核构造入口（Q-017，已实施）；退出接口是否能统一见 Q-018，尚未实施。
>
> **术语（2026-12-24）**：本文的“用户线程”指 async-os 中可返回用户态的内核级线程（带用户 trap 现场、可回到用户态的 kernel Task），不是 vsched2 用户调度器中的“用户任务”。

## 结论

- `task_api` 的让出、阻塞、睡眠、join 和线程退出大多已有调度器路径，符合 A2 I-05；缺口集中在进程/任务退出清理和遗留 `IS_ASYNC` 系统调用分支。
- `executor::exit` 是“当前进程关联任务的退出策略 + 调度器退出”的组合，最后一步已改为 `exit_current`。O3 子服务在完成请求后调用它，清理自身 `signal_modules` 登记并退出。
- 纯内核任务新增 `executor::new_kernel_task`：pid=0、内核地址空间、不登记 `signal_modules`/`TID2TASK`、不自动发布。`executor::spawn` 是它的立即发布版本；handler 和派发任务已改用该入口。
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
| 退出接口 | Future 返回或调度器 `exit_current` | Future 返回或调度器 `exit_current` | 需要进程内清理时调用 `executor::exit`，最终仍由 `exit_current` 退出 |

`new_kernel_task_init` 只用于每 CPU 启动期初始任务（K、boot），不登记 `signal_modules`/`TID2TASK`、不自动发布、创建时已是 `Running`，不是普通内核任务构造器。`new_ktask_init` 已删除；所有纯内核构造入口集中在 `executor::api`。O3 子服务必须使用目标 `Executor::new_ktask`，不能改用纯内核构造器：它要按目标 vspace 解释系统调用/缺页。

## 纯内核任务登记现状

Q-017 已实施：handler、派发任务改用 `executor::new_kernel_task`，不再登记 `signal_modules`。当前分类：

- `executor::spawn`/`spawn_raw`：pure kernel main、`aos_api::spawn`；不登记。
- `executor::new_kernel_task`：handler、派发任务；不登记。
- `executor::new_kernel_task_init`：K、boot；不登记。
- 目标 `Executor::new_ktask`：trap 子服务、遗留 async syscall handler；登记 `signal_modules`，不登记 `TID2TASK`。
- 用户任务 `new_user`/clone：登记 `signal_modules` 和 `TID2TASK`。

**没有内核任务进入 `TID2TASK`**。进程内 trap 服务在 A5/O5 前仍保留 `signal_modules` 兼容；不能把服务换成 `spawn`（丢失目标 vspace），也不能现在删除 `signal_modules`（系统调用信号查表和 `executor::exit` 会失败）。

当前不使用的 `IS_ASYNC` 和 TAIC 系统调用路径仍调用 `new_ktask`：它们是进程内内核任务（需要目标 vspace 和现有进程登记），不是纯内核任务；保留到 A5/O5 删除或重做，本轮不迁移为纯内核构造。启动期任务已全部改用 `new_kernel_task_init`，没有纯内核任务再调用 `Executor::new_ktask`/`new_ktask_init`。

## 退出接口统一调查

调度器层已经统一：所有任务最终都通过 `exit_current`/Future 返回退出；`executor::exit` 只是在调度器退出前执行 OS 清理。差异在 OS 层：纯内核任务没有进程登记；trap 子服务有 `signal_modules`，并且进程用户事件还会执行 leader/退出信号等策略。

注意：当前退出策略的差异依据是是否登记 `signal_modules`/`TID2TASK`，而不只是地址空间。`task=None` 的 trap 子服务目标为 pid=0/内核地址空间，仍由 `KERNEL_EXECUTOR.new_ktask` 创建并登记 `signal_modules`（供 `executor::exit` 收尾）；纯内核 main/handler 不登记。

也不能按 pid 判定任务类别：纯内核任务创建时 pid=0，但 `task=None` 的进程内子服务同样 pid=0；进程内子服务和 async-os 用户线程都可能 pid>0。更关键的是，C8 的 `TrapHandlers::wake` 会把每 CPU handler 的 pid 设为当前 vspace 的 pid，`ShadowTasks::begin` 也会设置 K 的 pid；handler 和 K 都不是进程成员（无 `signal_modules`/`TID2TASK`）。pid 是调度器选择的地址空间，不是任务成员身份，且会变化。

按用户 2026-12-24 的目标（纯内核=无进程成员；pid=0 只有纯内核；进程成员共享清理）评估：

1. “无进程成员关系=纯内核”可行，但“关联”必须按创建/生命周期上的进程成员关系定义，不能按当前 vspace/pid；否则 handler/K 会被误分类。K 还是影子任务，需作为影子特例排除。
2. “pid=0 只有纯内核”可作为单向不变量实施：把 `task=None` 子服务改为纯内核构造，并禁止给 pid=0 登记进程信息。但纯内核 handler/K 的 pid 可被 C8 改为非 0，所以不能反过来由 pid>0 判定进程成员，也不能用 pid 判定类别。
3. 进程内内核服务与 async-os 用户线程共享“进程成员清理”可行；但 leader、退出信号、`clear_child_tid`、TID 等用户线程特有动作应只对用户线程执行。`TID2TASK` 应保持只登记 async-os 用户线程；进程内服务用 `signal_modules`/显式进程成员标记表示归属，否则会被信号和 TID 查询当作用户线程。

统一是可行的，但有两种做法：

1. **按存在性清理（最小改动）**：把 `signal_modules` 查找改为可空，`TID2TASK` 和 `signal_modules` 只在存在时删除，`clear_child_tid` 跳过非用户线程，最后调用 `exit_current`。纯内核任务和进程内服务即可调用同一个退出入口。
2. **显式任务类别/成员标记（推荐）**：为任务记录 `Kernel`/`ProcessKernel`/`UserThread`（或至少“是否进程成员”）类别，由类别决定是否执行用户退出清理、是否清理哪些表。不能仅凭当前 pid、`signal_modules`/`TID2TASK` 是否存在推断，否则会把漏登记或 C8 临时设置 pid 误判。

当前 `TaskInner` 没有显式类别；`TID2TASK` 成员、legacy `utrap_frame`、`is_leader` 只能作为过渡判定。即使统一入口，[Q-016](../../questions.md) 的原 `Executor`/`PID2PC` 归属问题仍未解决。Q-018 记录此未决项；本切片不改变 `executor::exit` 对纯内核任务的调用限制。

## 约束与风险

1. **策略与原语分离**：OS 清理与用户进程策略在 `executor::exit` 内，最终退出交给 `exit_current`；OS 不直接写状态/action（A2 I-05）。
2. **构造器与退出接口配套**：纯内核任务无 `signal_modules`，目前只能通过 Future 返回/`exit_current` 退出，调用 `executor::exit` 会 panic；进程内 `new_ktask` 任务需要清理时调用 `executor::exit`。是否解除该限制见 Q-018。
3. **目标进程并发销毁**：子服务持有目标 `Executor` Arc，但 `executor::exit` 仍从 `PID2PC` 查找并读取 `signal_modules`；leader 先删除/清空时在途服务收尾会失败，见 [Q-016](../../questions.md)。
4. **用户 `exit` 系统调用**：在 O3 委托模型中运行在子服务任务内；普通 trap 后服务退出是正确的，但 `exit` 系统调用应同时结束原用户任务。这需要 A5/O5 的目标任务身份设计。

## 建议实施拆分

- **A8-B1/B2/B3**：补齐调用点、退出协议和接口影响；B 文档应给出 `signal_modules`、`TID2TASK`、`Executor.tasks` 三项登记与退出的对应表。
- **A8-O1b-1（进程内服务收尾）**：已实现。`executor::exit` 使用调度器退出；trap 子服务完成请求后调用它。
- **A8-O1b-2（纯内核构造统一）**：已实现。新增 `executor::new_kernel_task` 和 `executor::new_kernel_task_init`；handler/派发任务、K、boot 改用它；旧 `Executor::new_ktask_init` 删除；初始化不再通过 `block_on` 调用异步 `new_ktask`。
- **A8-O1b-3（退出接口统一）**：待 Q-018 的类别/清理协议决定后再实施；不得只用存在性判断替代用户进程策略。
- **A8-O1b-4（回归）**：单/四核编译、重复服务收尾、handler/派发任务运行、退出/join/等待场景；C9 idle 未到时明确标出阻塞。

## 未决问题

- 退出入口统一需要显式任务类别还是可接受过渡判定；见 [Q-018](../../questions.md)。
- 目标进程被销毁时在途子服务的退出与注销；见 [Q-016](../../questions.md)。
- 用户来源 trap 的 `exit` 系统调用如何把退出意图交给 K 中的用户任务；需要 A5/O5。

## 相关但独立

外部中断的 PLIC ack 不属于本计划。用户已确认当前没有外部中断源，暂不实现；将来需要 PLIC 平台初始化、源编号和 handler 命名空间，以及“入口前 claim、处理中保存源号、处理后 complete”的跨 trap 传递设计。
