# async-os 调度器适配设计

> 本目录是 [0001 调度器适配计划](../../plans/0001-scheduler-adaptation/README.md) 阶段 A 的设计产出。目标接口/ABI 以 vsched2 的 [OS 契约](../../../../vsched2/doc/analysis/scheduler-refactor/os-contract.md) 为唯一来源；本文档只写 OS 侧如何实现和接入，不重复 vsched2 的设计论证。

> **实施进展（2026-12-21）**：内核任务组的 O0/O1 已按 A1/A2/A7 实施，生成链、C6 vtable、Task/状态/action/IRQ 和 Waker 路径完成 B-API 编译；运行和 `thread_stack` 等 C8。详见 [B4](../../analysis/os-adaptation/kernel-task/b4-validation.md)。A1/A2/A7 仍为 `decided`，未把编译结果提升为完整运行通过。
>
> **12/22 C7 B-API 与评审**：合作者 main `5cad8c6` 已实现固定 handler 登记/入口和 `complete_trap`，删除 `new_handler`；`TrapInfo` vtable 从 4 项变为 3 项。B-API 已固定到 C7，O0/O1 在 C7 生成并完成 1/4 核编译（55 导出、8 vtable、45 函数）。C7 尚未打 `sched-api-*` tag，普通 trap 仍等 C8/R-002；A3/A4 已于同日通过组评审，状态为 `decided`，本组 B 文档随后补。

> **12/22 C8 设计增量（已确认）**：B-API 已切到 C8 `c3ac7fc` 并完成 1/4 核编译；初始 `ContextType::Trap` 登记检查解除，普通 trap 门禁解除但仍要求 K/handler 已登记。A2/A3 已补入无栈 K 现场、Thread 恢复和 Coroutine 返回约定，trap/idle B1–B4/C0 同步补入 K-02/T-01；这些 C8 增量已确认。O2/O3 已实现并完成 1/4 核编译，内核任务 pid 已对齐为 0；`SMP=1/4` 的 `coroutine_test` 已通过（`SMP=1` 日志确认定时器 trap 委派），`thread_test` 仍受 C9 idle 阻塞，B-RUN 未整体通过。

> **12/23 原调度 API 收口**：用户指出 `executor::exit` 未适配调度器退出，并要求核对原调度 API。审计确认低层 yield/block/exit 多数已接入，但进程退出、O3 服务任务收尾和遗留 `IS_ASYNC` 分支仍绕过调度器；新增 [A8](a8-sched-api-integration.md)（draft），不改变 A2/A3 的已定规则。用户确认“trap 后退出的是子服务任务，原用户任务恢复”，据此 O1b-1 已实现；随后纯内核任务统一不登记 `signal_modules`，新增不自动发布的 `executor::new_kernel_task` 和启动期 `new_kernel_task_init`，handler/派发任务及 K/boot 已切换，旧 `new_ktask_init` 删除。退出接口是否统一见 Q-018；A8 的其余 B/C 和用户退出系统调用语义仍待补。

> **12/24 任务类别与统一退出**：用户决定 `task=None` 子服务改用纯内核构造器，并采用显式 `TaskKind`/进程成员标记统一 OS 退出入口；纯内核只走调度器退出，进程内内核服务与 async-os 用户线程共享进程成员清理，用户线程特有动作只对用户线程执行。Q-018 关闭，A8 转为 `decided`；A8-O1b-3 待实现。`TID2TASK` 仅登记 async-os 用户线程；pid 是可变的 vspace 选择（C8 会设置 handler/K），不作为类别判据。

## 索引

| 文档 | 回答什么 | 状态 | 依赖 | 相关计划步骤 |
|---|---|---|---|---|
| [coroutine-model.md](coroutine-model.md) | 本项目的“协程”与一般协程的区别、栈所有权、函数入口的 async 包装特例 | draft（必读） | — | A2–A5、O1/O3/O5 |
| [a1-vdso-abi.md](a1-vdso-abi.md) | vDSO/wrapper 如何生成，内核/用户两套 vtable 何时由谁初始化，入口与 VVAR 映射约定 | decided（2026-12-21 组评审通过；Q-006/Q-013 已关闭，Q-014 内核路径已定） | — | A1、O0 |
| [a2-task-state-action.md](a2-task-state-action.md) | 内核 `Task` 实现的四态/action、状态锁、上下文类型、priority、wake data | decided（2026-12-21 组评审通过；Q-004/Q-005/Q-011 已关闭） | A1 | A2、O1 |
| [a3-trap-k-handler.md](a3-trap-k-handler.md) | trap 入口、per-CPU K、handler 与子服务任务 | decided（2026-12-22 组评审通过；Q-012 已关闭；C7 接口已核对） | A1、A2 | A3、O2/O3 |
| [a4-idle.md](a4-idle.md) | per-CPU idle 的创建、登记、选择与中断 | decided（2026-12-22 组评审通过；Q-008 已关闭；C7 现状已核对） | A1–A3 | A4、O4 |
| `a5-user-scheduler-context.md` | 每进程用户 Scheduler、用户 vtable、`into_user`/`into_kernel` | 未开始（Q-003） | A1–A3 | A5、O5 |
| `a6-receive-queue-ipc.md` | VVAR 接收队列、跨进程唤醒、进程生命周期 | 未开始 | A1、A2、A5 | A6、O6 |
| [a7-test-build.md](a7-test-build.md) | 构建、模板 ABI、内核与后续联调验收 | decided（2026-12-21 组评审通过；Q-009、Q-014） | 构建随 A1，场景随各设计 | A7、O0–O7 |
| [a8-sched-api-integration.md](a8-sched-api-integration.md) | 原调度 API 的调度器接入、退出策略与服务任务收尾 | decided（O1b-1/O1b-2 已实现；Q-018 已决定，O1b-3 待实现；Q-016 未决） | A2、A3、A5 | A8、O1b |

## 阅读顺序

1. 先读 [计划的前置假设与同步基线](../../plans/0001-scheduler-adaptation/README.md#前置假设与同步基线)，确认引用的 vsched2 commit 和接口版本。
2. **修改 Task/Context/栈、handler、K、idle、用户任务库之前，先读 [coroutine-model.md](coroutine-model.md)。** 本项目的协程与一般协程不同，按一般协程假设会写错栈所有权和上下文转换。
3. A1/A2 是其余设计的前置：A3/A4 依赖 Task 语义，A5/A6 依赖两套 vtable 与用户入口。
4. A1/A2/A7 已于 2026-12-21 通过评审并标为 `decided`；A3/A4 已于 2026-12-22 通过组评审并标为 `decided`。Q-001/Q-002/Q-004/Q-006/Q-008/Q-010/Q-011/Q-012 已关闭；C8 已到达，运行仍等 OS B-RUN。
5. 每篇的“接口影响”只写 OS 侧旧→新→理由；完整差异表在阶段 B 汇总。

## 状态规则

- `draft`：方案已写，待评审；可以被 B 引用，但不能作为 O 切片的最终输入。
- `decided`：评审通过，能生成实施切片。
- `implemented`：代码已反映目标，文档仍是权威。
- 设计变更时先改文档，再改计划/切片；不允许只改代码不改设计。
