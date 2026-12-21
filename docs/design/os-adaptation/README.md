# async-os 调度器适配设计

> 本目录是 [0001 调度器适配计划](../../plans/0001-scheduler-adaptation/README.md) 阶段 A 的设计产出。目标接口/ABI 以 vsched2 的 [OS 契约](../../../../vsched2/doc/analysis/scheduler-refactor/os-contract.md) 为唯一来源；本文档只写 OS 侧如何实现和接入，不重复 vsched2 的设计论证。

> **实施进展（2026-12-21）**：内核任务组的 O0/O1 已按 A1/A2/A7 实施，生成链、C6 vtable、Task/状态/action/IRQ 和 Waker 路径完成 B-API 编译；运行、`thread_stack` 与 handler 路径分别等 C8、A3/C7。详见 [B4](../../analysis/os-adaptation/b4-validation.md)。A1/A2/A7 仍为 `decided`，未把编译结果提升为完整运行通过。

## 索引

| 文档 | 回答什么 | 状态 | 依赖 | 相关计划步骤 |
|---|---|---|---|---|
| [coroutine-model.md](coroutine-model.md) | 本项目的“协程”与一般协程的区别、栈所有权、函数入口的 async 包装特例 | draft（必读） | — | A2–A5、O1/O3/O5 |
| [a1-vdso-abi.md](a1-vdso-abi.md) | vDSO/wrapper 如何生成，内核/用户两套 vtable 何时由谁初始化，入口与 VVAR 映射约定 | decided（2026-12-21 组评审通过；Q-006/Q-013 已关闭，Q-014 内核路径已定） | — | A1、O0 |
| [a2-task-state-action.md](a2-task-state-action.md) | 内核 `Task` 实现的四态/action、状态锁、上下文类型、priority、wake data | decided（2026-12-21 组评审通过；Q-004/Q-005/Q-011 已关闭） | A1 | A2、O1 |
| [a3-trap-k-handler.md](a3-trap-k-handler.md) | trap 入口、per-CPU K、handler 与子服务任务 | draft（Q-012 已关闭；待 C7 实际接口和整篇评审） | A1、A2 | A3、O2/O3 |
| [a4-idle.md](a4-idle.md) | per-CPU idle 的创建、登记、选择与中断 | draft（Q-008 已关闭） | A1–A3 | A4、O4 |
| `a5-user-scheduler-context.md` | 每进程用户 Scheduler、用户 vtable、`into_user`/`into_kernel` | 未开始（Q-003） | A1–A3 | A5、O5 |
| `a6-receive-queue-ipc.md` | VVAR 接收队列、跨进程唤醒、进程生命周期 | 未开始 | A1、A2、A5 | A6、O6 |
| [a7-test-build.md](a7-test-build.md) | 构建、模板 ABI、内核与后续联调验收 | decided（2026-12-21 组评审通过；Q-009、Q-014） | 构建随 A1，场景随各设计 | A7、O0–O7 |

## 阅读顺序

1. 先读 [计划的前置假设与同步基线](../../plans/0001-scheduler-adaptation/README.md#前置假设与同步基线)，确认引用的 vsched2 commit 和接口版本。
2. **修改 Task/Context/栈、handler、K、idle、用户任务库之前，先读 [coroutine-model.md](coroutine-model.md)。** 本项目的协程与一般协程不同，按一般协程假设会写错栈所有权和上下文转换。
3. A1/A2 是其余设计的前置：A3/A4 依赖 Task 语义，A5/A6 依赖两套 vtable 与用户入口。
4. 内核任务组的 A1/A2/A7 已于 2026-12-21 通过评审并标为 `decided`；Q-001/Q-002/Q-004/Q-006/Q-008/Q-010/Q-011/Q-012 已关闭。A3/A4 仍待整篇评审（A3 还待 C7 实际接口核对）后才能标 `decided`。
5. 每篇的“接口影响”只写 OS 侧旧→新→理由；完整差异表在阶段 B 汇总。

## 状态规则

- `draft`：方案已写，待评审；可以被 B 引用，但不能作为 O 切片的最终输入。
- `decided`：评审通过，能生成实施切片。
- `implemented`：代码已反映目标，文档仍是权威。
- 设计变更时先改文档，再改计划/切片；不允许只改代码不改设计。
