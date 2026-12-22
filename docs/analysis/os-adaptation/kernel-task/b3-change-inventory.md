---
status: reviewed
applies_to:
  - scripts
  - vdso
  - vdso_output
  - modules/trampoline
  - modules/taskctx
  - modules/task_api
  - modules/executor
  - Cargo.toml
---

# B3：内核任务组的改动清单与依赖（O0/O1）

> 差异编号沿用 [B1](b1-path-mapping.md)，接口变化见 [B2](b2-interface-changes.md)，验证见 [B4](b4-validation.md)。本文是 O0/O1 的增量清单；A1/A2/A7、B1–B4 和 O0/O1 的 [C0](../../../plans/0001-scheduler-adaptation/kernel-task/c0-slices.md) 已于 2026-12-21 评审通过，O0/O1 已实施并通过 B-API 编译，记录见 [B4](b4-validation.md)。2026-12-22 B-API 已切至 C7 `5cad8c6`，C7 的接口变化和编译结果见 A1/B4；本文保留 O0/O1 的 C6 增量清单。

## 缺失/需替换的代码点

| 类别 | 实施前缺口 | 相关差异 | 预计归属 |
|---|---|---|---|
| 生成入口 | 无 `scripts/gen-vdso.sh`；生成只在 `vdso/build.rs` 发生，无法在 cargo 前固定输入并校验 | G-01、G-02、G-04 | O0 |
| 生成输入 | 没有模板/调度器 SHA、helper、toolchain、`CPU_NUM/SMP` 的常量记录和失败策略；生成物写死绝对路径 | G-02、G-03 | O0 |
| 产物 | `vdso_output` 仍是旧 wrapper；Task vtable、`Irq`、当前 K API 都没有 | G-05 | O0 |
| 初始化 | 内核 vtable 没有注册 `Irq`；初始化顺序需要随新生成物复核 | N-01、N-02 | O1 |
| 状态/同步 | `TaskInner` 没有 action、wake data、目标 IRQ 状态、独立状态锁；旧路径仍写状态 | T-01、T-02、T-06、T-07 | O1 |
| 上下文/Waker | 旧 `context_type`、通用 `restore_context`、无参 `poll` 仍需替换；等待队列/定时器仍按旧状态工作 | T-03、T-04、T-07 | O1 |
| 优先级 | `priority()` 恒为 0，`TaskInner` 默认值是 1；尚无边界测试 | T-05 | O1 |
| 栈接口 | `thread_stack` 当前取走 `StackCtx.kstack`；C4/C8 的真实交接还没落定 | T-08 | B1/O1 核对，C8 运行验证 |
| 测试 | 实施前生成脚本、最小内核 app 和构建入口尚未接入现有 Makefile | V-01 | O0/O1 |

## 需保留/暂不删除的旧代码

- `TaskState` 的 `Blocking`/`Waked` 暂时保留在 OS 内部，不能传给调度器；其清理不属于 O0/O1（A2）。
- `TaskInner::new_user`/`utrap_frame` 是旧用户任务表示，O5 前可能仍有调用点；O1 不得把它们接入新内核 vtable。
- `TrapInfo::new_handler`、`Context::into_user_context` 在当前 C6 pin 中仍存在，删除属于 C7/C8。
- C4/C8 的栈池与 `thread_stack` 交接逻辑不能在本组为了编译通过而删断言或改为无关实现。

## 依赖与执行顺序

```text
固定 vsched2 4f71a0d6 + 模板 dca791d9
        │
        v
O0：生成脚本、stamp、校验、重新生成 wrapper/.so
        │  （后一构建读取新生成物）
        v
O1：Task 接口/状态锁/Waker/IRQ + init_vsched2 注册 Irq
        │
        ├── B-API 编译结果（本轮能验证的范围）
        │
        └── 等待 C8/B-RUN：真实线程/协程、wait/唤醒、栈交接
```

- O0 必须先于 O1；O1 的代码不能依赖手工保留的旧 wrapper。
- O0 完成后，旧 OS Task 实现可能暂时无法通过编译；O0 只验收生成物，不把它当作可编译的 OS 版本。O1 完成后才建立内核任务组的编译边界。
- 生成脚本和 wrapper 的接口必须固定到 `4f71a0d6`，后续 C7/C8 改变接口时按同步点重新生成，不在 O1 中预先硬编码 C7/C8 的名字。
- C4 已实现 per-CPU 池，C6 已实现 K 的局部路径，但 `thread_stack`/K 栈的实际交接在 C8 统一；该依赖限制运行时验收，不阻止 O0/O1 的接口编译适配。
- C7（handler）、C8（调度循环/Context）、C9（idle）不由本组实现。它们的接口和运行路径在对应组补。

## 可独立编译和验证的边界

| 阶段 | 可以验证 | 不能据此声称 |
|---|---|---|
| O0 | 生成脚本可重跑、stamp/符号/vtable 与 pin 一致、wrapper 可编译 | 内核能启动或任务能运行 |
| O1 仅编译 | Task/IRQ/状态字段符合目标 trait，`init_vsched2` 注册齐全 | 线程上下文、Waker、等待队列在真实 CPU 上正确 |
| O1 主机/静态审计 | 状态锁调用点、任务字段初始化、Waker 注册顺序 | 真实多核竞争、C8 栈交接正确 |
| 后续 B-RUN | 以可运行 vsched2 版本验证任务/线程/暂停唤醒 | C7/C8/C9 未完成的功能 |

## 需评审的外部变化

| 变化 | 影响 | 评审对象 |
|---|---|---|
| 独立生成脚本及生成器入口 | 构建入口、可复现性、生成物路径 | A1/Q-013、O0 |
| 模板和 helper 固定值 | `.so`、宿主 API 和构建环境 | A1/Q-013，用户与模板仓 |
| generated wrapper 的 Task/Irq/K API | ABI 和 vtable 参数集 | B2、C6 固定 SHA |
| 状态锁/Waker 语义 | 任务生命周期与并发正确性 | A2/Q-076，B4 代码审计 |
| 用户优先级策略 | 用户任务库与内核优先级边界 | Q-005 已决定内核部分，A5 负责用户部分 |

本组产生的文件清单和差异编号不得在新会话中重新推导；B1/B2 是路径与接口的唯一索引。
