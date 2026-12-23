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

> 目标设计，不是现状。2026-12-23 用户要求核对“原调度 API（让出、阻塞、退出等）是否接入调度器 API”，并指出 `executor::exit` 未适配调度器退出。本文记录代码审计结果、已确认的差距和建议拆分；**尚未评审，未产生实施切片**。低层规则仍以 [A2](a2-task-state-action.md)、[A3](a3-trap-k-handler.md) 为准。

## 结论

- `task_api` 的让出、阻塞、睡眠、join 和线程退出大多已有调度器路径，符合 A2 I-05；主要缺口在 `executor::exit`、O3 子服务任务收尾和遗留 `IS_ASYNC` 系统调用分支。
- `executor::exit` 是**用户进程/线程退出策略**，不是通用任务退出原语。它当前在清理后直接写 `Exited`，不使用调度器退出；另外 O3 的用户来源系统调用运行在子服务任务里，调用 `executor::exit` 会作用于子服务任务而不是被陷入的用户任务。
- 因此不建议直接把子服务任务收尾改成调用 `executor::exit`。子服务应使用自己的清理路径；`executor::exit` 的调度器适配另列，用户任务语义必须等 A5/O5 明确“当前目标任务”后处理。

## 代码审计（2026-12-23）

| 入口 | 现状 | 判断 |
|---|---|---|
| `TaskApiImpl::yield_now/block_current/exit_current`（`modules/trampoline/src/task_api.rs:238-269`） | 线程/协程按 feature 分别使用调度器 Future 或线程包装 | 已接入 |
| `thread_yield/thread_blocked/thread_exit`（同文件 `:312-333`） | 分别调用 `libvsched2::yield_now`、`park_current`、`exit` | 已接入 |
| `task_api` 的睡眠、join、等待队列 | 使用调度器 Waker、状态锁和 `block_current`/Future | 已接入；不再直接改任务状态 |
| `executor::exit`（`modules/executor/src/api.rs:97-213`） | 清理用户进程/线程记录后 `curr.set_state(TaskState::Exited)` | **未接入**；应改为调度器退出，且不能用于内核服务收尾 |
| 遗留 `IS_ASYNC` 系统调用分支（`modules/trampoline/src/task_api.rs:118-170`） | 临时替换 `CurrentTask`，pending 时直接 `set_state(Runable)`，没有按调度器发布任务 | **未接入**；属于旧用户运行时路径，应在 A5/O5 中删除或重做 |
| O3 子服务任务结束（`modules/trampoline/src/vsched2/service.rs:166-239`） | Future 返回后由调度器释放，OS 的 `signal_modules` 登记未清理 | 缺少 OS 清理；不应借用户 `executor::exit` 实现 |
| `new_ktask_init` 初始任务（`modules/executor/src/executor.rs:1026`） | 创建时直接置 `Running` | 初始化特例，不按普通调度路径处理 |
| `current_executor()`（`modules/executor/src/api.rs:46-56`） | 内核 pid=0 直接返回 `KERNEL_EXECUTOR` | 2026-12-23 已补齐 |

## 约束与风险

1. **策略与原语分离**：`executor::exit` 负责用户退出策略和资源清理；最终的“任务退出”必须交给调度器。普通任务不得由 OS 直接写状态/action（A2 I-05）。
2. **O3 当前目标不是被陷入任务**：用户来源 trap 由 handler 委派，子服务任务执行系统调用。此时 `current_task()` 是子服务任务，`executor::exit` 会清理和退出子服务任务；用户任务仍在 K 的现场中。这不是改一行 `set_state` 能解决的，需与 A5/O5 的用户目标身份/系统调用执行域一起决定。
3. **子服务生命周期**：子服务由目标 `Executor` 创建，并持有目标 `Executor` Arc 到 `complete_trap`；收尾必须用该 Arc 清理自己的 `signal_modules` 项，不能依赖 `PID2PC` 仍存在。清理次序、失败路径和与 `complete_trap` 的先后要在 B/C 中写清。
4. **两种退出形式**：Thread 通过非返回的调度器 `exit` 包装退出；Coroutine 通过 `Exit` action/结束 Future 退出。OS 不能把所有调用点都改成同一种形式，也不能在错误上下文里等待退出 Future。
5. **用户 trap 不在本轮验收**：A8 不以用户来源 trap、最小用户入口或完整用户运行时为验证前提；这些仍属 A5/O5。

## 建议实施拆分（待评审）

先补 B 文档（路径映射、接口变化、代码清单、验证矩阵），再决定 O 切片。建议至少分成：

- **A8-B1/B2/B3**：补齐上表的全部调用点、退出协议和接口影响；A8 不改变 vsched2 接口，只新增/调整 OS 内部清理入口。B 文档应登记 `signal_modules` 是否应在 `new_ktask` 创建时插入服务任务，以及删除该插入的影响。
- **A8-O1b-1（内核服务收尾）**：在 `Executor` 提供专用内核任务清理入口，按目标 Executor Arc 移除服务自身登记；子服务在完成发布后清理并按所选退出形式结束。不要调用 `executor::exit`。验证：重复定时器 trap 后登记项不增长、目标进程退出时仍能清理、服务任务不会误触发用户信号/leader 逻辑。
- **A8-O1b-2（用户进程退出）**：先解决 A5/O5 的“被陷入任务 vs 服务任务”身份问题，再把 `executor::exit` 的最后一步改为调度器退出，并清理遗留 `IS_ASYNC` 分支。验证必须覆盖用户退出、线程退出、leader 清理和调度器释放；在 A5/O5 未定前不宣称可用。
- **A8-O1b-3（回归）**：单/四核编译、重复服务收尾、退出/join/等待场景；C9 idle 未到时明确标出阻塞，不用编译代替运行。

## 未决问题

- 子服务任务是否必须插入目标 Executor 的 `signal_modules`？若这些任务不接收用户信号，建议改为不插入或使用独立的服务登记表，避免再引入一条退出清理链。
- 用户 trap 的系统调用是否需要显式的“目标用户任务”上下文，而不是靠 `current_task()`？需要与 A5/O5 的 `into_kernel`/用户调度器设计一起决定。
- 用户进程退出时 leader 清理、切换内核页表和调度器释放的先后顺序；原 `executor::exit` 在切换页表后直接写状态，适配后必须验证调度器不会在错误页表上恢复用户任务。

## 相关但独立

外部中断的 PLIC ack 不属于本计划。它需要 PLIC 平台初始化、源编号和 handler 命名空间，以及“入口前 claim、处理中保存源号、处理后 complete”的跨 trap 传递设计；当前无已注册外部中断源，不能只补一个 ack。需另立平台/中断计划。
