---
status: draft
applies_to:
  - modules/executor/src/api.rs
  - modules/executor/src/executor.rs
  - modules/trampoline/src/task_api.rs
  - modules/trampoline/src/vsched2/service.rs
  - modules/syscall/src/syscall_task/imp/task.rs
---

# A8：原调度 API 与退出收口

> 目标设计，不是现状。2026-12-23 用户要求核对“原调度 API（让出、阻塞、退出等）是否接入调度器 API”，并指出 `executor::exit` 未适配调度器退出。本文记录代码审计结果、差距和建议拆分；低层规则仍以 [A2](a2-task-state-action.md)、[A3](a3-trap-k-handler.md) 为准。
>
> **用户确认（2026-12-23）**：O3 子服务任务应在处理完一条 trap 后退出，原用户任务由 `complete_trap` 和现场写回恢复继续执行。因此 `executor::exit` 作用于子服务任务是预期行为；此前把它理解为“误退用户任务”的分析已纠正。O1b-1 已按此实现，其余 B/C 与用户退出系统调用语义仍待补。

## 结论

- `task_api` 的让出、阻塞、睡眠、join 和线程退出大多已有调度器路径，符合 A2 I-05；主要缺口在 `executor::exit`、O3 子服务任务收尾和遗留 `IS_ASYNC` 系统调用分支。
- `executor::exit` 是“当前进程关联任务的退出策略 + 调度器退出”的组合；此前最后一步直接写 `Exited`，现已改为调用调度器 `exit_current`。O3 子服务在完成请求后调用它，清理自身 `signal_modules` 登记并退出，随后由调度器恢复原用户任务。
- 纯内核任务使用 `executor::spawn`/`spawn_raw`，不能调用 `executor::exit`：它没有 `signal_modules` 登记，`executor::exit` 会在查找登记时 panic。需要在目标用户进程地址空间运行的内核任务使用该 Executor 的 `new_ktask`，它登记 `signal_modules`，因此可由 `executor::exit` 收尾。
- 用户来源 trap 中的 `exit` 系统调用是另一项语义：它应退出用户任务，而不是只退出服务任务。这需要 A5/O5 的目标任务身份设计，不在 O1b-1 中解决。

## 代码审计（2026-12-23）

| 入口 | 现状 | 判断 |
|---|---|---|
| `TaskApiImpl::yield_now/block_current/exit_current`（`modules/trampoline/src/task_api.rs:238-269`） | 线程/协程按 feature 分别使用调度器 Future 或线程包装 | 已接入 |
| `thread_yield/thread_blocked/thread_exit`（同文件 `:312-333`） | 分别调用 `libvsched2::yield_now`、`park_current`、`exit` | 已接入 |
| `task_api` 的睡眠、join、等待队列 | 使用调度器 Waker、状态锁和 `block_current`/Future | 已接入；不再直接改任务状态 |
| `executor::exit`（`modules/executor/src/api.rs:107-225`） | 清理进程/线程记录后通过 `exit_current()` 退出，不再直接写 `Exited` | 已接入；O3 子服务调用它 |
| 遗留 `IS_ASYNC` 系统调用分支（`modules/trampoline/src/task_api.rs:118-170`） | 临时替换 `CurrentTask`，pending 时直接 `set_state(Runable)`，没有按调度器发布任务 | **未接入**；属于旧用户运行时路径，应在 A5/O5 中删除或重做 |
| O3 子服务任务结束（`modules/trampoline/src/vsched2/service.rs:166-239`） | 处理完成后调用 `executor::exit(0)`，由调度器退出 | 已补齐 |
| `new_ktask_init` 初始任务（`modules/executor/src/executor.rs:1017`） | 创建时直接置 `Running` | 初始化特例，不按普通调度路径处理 |
| `current_executor()`（`modules/executor/src/api.rs:46-60`） | 内核 pid=0 直接返回 `KERNEL_EXECUTOR` | 已补齐 |

## 内核任务构造与退出接口

| 项 | `executor::spawn` / `spawn_raw` | `Executor::new_ktask` |
|---|---|---|
| 所属执行器/地址空间 | 固定 pid 0、内核地址空间 | 本 `Executor` 的 pid 和 `memory_set` 地址空间 |
| 进程登记 | 不登记 `signal_modules`/`TID2TASK` | 登记 `SignalModule`；不加入 `Executor.tasks`/`TID2TASK` |
| 发布 | 创建后立即 `push_task_into_current` | 不自动发布；调用方负责首次 `push_task`/`register_trap_handler` 等登记或发布 |
| 典型用途 | 纯内核任务：内核 main、内核服务的后台工作等 | 需要目标用户地址空间的进程内内核任务，如 O3 trap 子服务、遗留 async syscall handler；也用于 handler/派发这种必须先登记再发布的内核任务 |
| 退出接口 | Future 返回或调度器 `exit_current`；**不能**调用 `executor::exit`（没有 `signal_modules`） | 需要清理进程内登记时调用 `executor::exit`；它最终由 `exit_current` 完成调度器退出 |

`new_ktask_init` 只用于每 CPU 启动期的初始任务，不登记 `signal_modules`、不自动发布、创建时已是 `Running`，不是普通内核任务构造器。

O3 子服务必须使用目标 `Executor::new_ktask`，不能改用 `executor::spawn`：它要处理目标进程的系统调用/缺页等按目标 vspace 解释的 trap。`executor::exit` 对它是正常收尾；用户在 K 中保存的现场由 `complete_trap` 恢复。

## 纯内核任务登记现状

2026-12-23 检索当前创建路径，纯内核任务（pid=0、内核地址空间）确实存在登记差异：

| 创建路径 | 实例 | `signal_modules` | `TID2TASK` |
|---|---|---|---|
| `executor::spawn`/`spawn_raw` | runtime 内核 main、`aos_api::spawn` | 否 | 否 |
| `KERNEL_EXECUTOR.new_ktask` | 每 CPU handler、全局 trap 派发任务 | 是 | 否 |
| `new_ktask_init` | 每 CPU K、启动期 boot 任务 | 否 | 否 |
| 目标 `Executor::new_ktask` | O3 trap 子服务、遗留 async syscall handler | 是 | 否 |
| 用户任务 `new_user`/clone | 用户进程/线程 | 是 | 是 |

**没有内核任务进入 `TID2TASK`**；只有用户任务创建/克隆路径登记它。因此当前准确地说，是**纯内核任务在 `signal_modules` 上有登记和不登记两类**，不是两者都登记。

倾向见 [Q-017](../../questions.md)：handler/派发之所以登记 `signal_modules`，是因为 `new_ktask` 同时承担了“未发布构造”的职责，并不是它们需要接收用户信号。纯内核任务应统一为不登记；handler/派发/idle 需要先登记或准备再运行，应通过一个不自动发布的纯内核构造路径创建。不能直接换成 `executor::spawn`，因为 handler 会在 `register_trap_handler` 之前被调度，idle 也需要先登记再进入空闲路径。进程内 trap 服务在 A5/O5 前仍保留 `signal_modules` 兼容，不能把服务换成 `spawn`（会丢失目标 vspace），也不能现在删除其登记（系统调用信号查表和 `executor::exit` 会失败）。K/boot 的构造依赖启动期约束，保持 `new_ktask_init` 特例。

## 约束与风险

1. **策略与原语分离**：`executor::exit` 负责进程/线程记录清理；最终的“任务退出”交给调度器 `exit_current`。普通任务不得由 OS 直接写状态/action（A2 I-05）。
2. **构造器与退出接口配套**：纯内核 `spawn` 任务只通过 Future 返回/调度器退出；否则 `executor::exit` 会因缺少 `signal_modules` 项 panic。进程内 `new_ktask` 任务有登记，应在退出时走 `executor::exit`（或显式清理）。
3. **目标进程并发销毁**：子服务持有目标 `Executor` Arc，但 `executor::exit` 仍经 `current_executor()` 从 `PID2PC` 查找，且要求 `signal_modules` 仍有本任务项。若原进程先被 leader 退出并从 `PID2PC` 删除、清空 `signal_modules`，在途子服务的收尾会失败。需后续决定用 Arc 直传、延迟进程移除或其它生命周期方案；见 [Q-016](../../questions.md)。用户来源 trap 不在本轮验收，但设计不能忽略。
4. **两种退出形式**：Thread 通过非返回的调度器 `exit` 包装退出；Coroutine 通过 `Exit` action/Future 结束退出。OS 不能在所有上下文里都改成同一种形式，也不能在错误上下文里等待退出 Future。
5. **用户 `exit` 系统调用**：在 O3 委托模型中，它运行在子服务任务内；普通 trap 处理结束后服务退出是正确行为，但 `exit` 系统调用应同时结束原用户任务。这需要 A5/O5 的目标任务身份/系统调用执行域设计，不能靠改 `executor::exit` 的最后一步解决。

## 建议实施拆分

- **A8-B1/B2/B3**：补齐调用点、退出协议和接口影响；A8 不改变 vsched2 接口。B 文档应给出 `signal_modules`、`TID2TASK`、`Executor.tasks` 三项登记与退出清理的对应表。
- **A8-O1b-1（内核服务收尾）**：已实现。`executor::exit` 改用调度器退出；trap 子服务在完成请求后调用 `executor::exit(0)`。验证：`coroutine_test` 单/四核及 `LOG=info` 的服务退出记录；重复 trap 时 `signal_modules` 不再增长（当前以代码审计和无异常运行为准，定量计数待补充）。
- **A8-O1b-2（用户进程退出）**：在 A5/O5 中明确“被陷入任务 vs 服务任务”身份后，处理用户 `exit` 系统调用、leader 清理和遗留 `IS_ASYNC` 分支；不得把服务任务的普通收尾当作该语义。
- **A8-O1b-3（回归）**：单/四核编译、重复服务收尾、退出/join/等待场景；C9 idle 未到时明确标出阻塞，不用编译代替运行。

## 未决问题

- 目标进程被销毁时，在途子服务如何可靠地找到原 `Executor` 并清理登记？当前持有 Arc 但 `executor::exit` 仍走 `PID2PC`；本文把它列为后续生命周期工作。
- `new_ktask` 为 handler、派发任务等长期任务也登记 `signal_modules`；这些任务不调用 `executor::exit`，登记会保留到进程销毁。纯内核任务登记是否统一见 [Q-017](../../questions.md)。
- 用户来源 trap 的 `exit` 系统调用如何把退出意图交给 K 中的用户任务，以及是否由用户调度器处理；需要 A5/O5。

## 相关但独立

外部中断的 PLIC ack 不属于本计划。用户已确认当前没有外部中断源，暂不实现；将来需要 PLIC 平台初始化、源编号和 handler 命名空间，以及“入口前 claim、处理中保存源号、处理后 complete”的跨 trap 传递设计。
