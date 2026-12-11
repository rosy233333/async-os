# async-os 调度器适配设计

> 本目录是 [0001 调度器适配计划](../../plans/0001-scheduler-adaptation/README.md) 阶段 A 的设计产出。目标接口/ABI 以 vsched2 的 [OS 契约](../../../../vsched2/doc/analysis/scheduler-refactor/os-contract.md) 为唯一来源；本文档只写 OS 侧如何实现和接入，不重复 vsched2 的设计论证。

## 索引

| 文档 | 回答什么 | 状态 | 依赖 | 相关计划步骤 |
|---|---|---|---|---|
| [a1-vdso-abi.md](a1-vdso-abi.md) | vDSO/wrapper 如何生成，内核/用户两套 vtable 何时由谁初始化，入口与 VVAR 映射约定 | draft | — | A1、O0 |
| [a2-task-state-action.md](a2-task-state-action.md) | 内核 `Task` 实现的四态/action、状态锁、上下文类型、priority、wake data | draft | A1 | A2、O1 |
| [a3-trap-k-handler.md](a3-trap-k-handler.md) | trap 入口、per-CPU K、handler 与子服务任务 | draft（P0：Q-001/Q-002/Q-007/Q-010） | A1、A2 | A3、O2/O3 |
| [a4-idle.md](a4-idle.md) | per-CPU idle 的创建、登记、选择与中断 | draft（Q-008） | A1–A3 | A4、O4 |
| `a5-user-scheduler-context.md` | 每进程用户 Scheduler、用户 vtable、`into_user`/`into_kernel` | 未开始（Q-003） | A1–A3 | A5、O5 |
| `a6-receive-queue-ipc.md` | VVAR 接收队列、跨进程唤醒、进程生命周期 | 未开始 | A1、A2、A5 | A6、O6 |
| `a7-test-build.md` | 测试分层、构建入口、旧测试处置 | 未开始（Q-009） | A1–A6 | A7、O7 |

## 阅读顺序

1. 先读 [计划的前置假设与同步基线](../../plans/0001-scheduler-adaptation/README.md#前置假设与同步基线)，确认引用的 vsched2 commit 和接口版本。
2. A1/A2 是其余设计的前置：A3/A4 依赖 Task 语义，A5/A6 依赖两套 vtable 与用户入口。
3. A3/A4 已建立初稿，但 A3 有 4 个 P0 接口项（Q-001/Q-002/Q-007/Q-010）需要 vsched2 侧补契约；A4 的 idle 入口 ABI 为 Q-008。关闭对应 Q 之前，A3/A4 不能标 `decided`。
4. 每篇的“接口影响”只写 OS 侧旧→新→理由；完整差异表在阶段 B 汇总。

## 状态规则

- `draft`：方案已写，待评审；可以被 B 引用，但不能作为 O 切片的最终输入。
- `decided`：评审通过，能生成实施切片。
- `implemented`：代码已反映目标，文档仍是权威。
- 设计变更时先改文档，再改计划/切片；不允许只改代码不改设计。
