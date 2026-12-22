---
status: approved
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

# C0：内核任务组实施切片（首轮）

> 本文件是 async-os 阶段 C 的首轮切片，只覆盖 O0/O1。路径与差异见 [B1](../../../analysis/os-adaptation/kernel-task/b1-path-mapping.md)，接口见 [B2](../../../analysis/os-adaptation/kernel-task/b2-interface-changes.md)，依赖见 [B3](../../../analysis/os-adaptation/kernel-task/b3-change-inventory.md)，测试见 [B4](../../../analysis/os-adaptation/kernel-task/b4-validation.md)。2026-12-21 用户确认 A1/A2/A7、B1–B4 和本切片均已评审通过，可按此开始 O0/O1 实施。

**执行状态（2026-12-21）**：O0/O1 已实施，生成链、符号/vtable/helper/VVAR 核对和 1/4 核 B-API 编译通过；O0 的日志开关生成与编译也通过。运行验收、线程栈交接和后续场景仍等 C8/B-RUN，详细记录见 [B4](../../../analysis/os-adaptation/kernel-task/b4-validation.md)。本文件的下方表格保留实施输入。

## 门禁与交付边界

- 进入本文件前：A1/A2/A7 按组完成整篇评审；B1–B4 已评审；C0 本身经用户确认。以上条件已于 2026-12-21 满足。
- O0/O1 共享一个编译边界：O0 只更新生成链和 wrapper，旧 OS `Task` 实现可能暂时无法通过编译；O1 完成后才能声明 OS 内核任务适配可编译。不能把 O0 单独当作可运行 OS 版本。
- 本组不包含 C7 handler、C8 调度循环/Context/完整栈交接、C9 idle 和 C10 收尾。真实线程/协程运行验收要等 C8 的 B-RUN。
- 用户来源 trap、用户任务库、接收队列和完整用户调度器不在本组。

## O0：vDSO 生成链与 C6 wrapper

| 项 | 内容 |
|---|---|
| 目标 | 在 cargo 之前固定输入生成 C6（`4f71a0d6`）wrapper/.so；`vdso/build.rs` 改为只校验；生成物可追溯、路径可移植 |
| 覆盖差异 | G-01～G-05、V-01；A1/A7 的 O0 部分 |
| 前置 | A1/A7 评审；模板和 vsched2 helper 已固定到 `dca791d9`；B1–B4 |
| 接口影响 | 生成 vtable/Task 参数、`Irq`、C6 K API 随 `4f71a0d6` 更新；不手改偏移或生成物 |
| 实施范围 | 独立生成入口、固定输入/stamp、模板/helper 检查、wrapper 传递依赖锁 seed、生成物 Cargo 路径规范化、非生成式 build.rs 校验；必要时调整构建入口使其先运行脚本 |
| 不做 | 不实现 O1 的 Task/IRQ 代码；不修改 C7–C10 接口；不承诺 OS 可运行 |
| 验证 | B4 的 T01/T02/T03 中与生成相关的部分：干净生成与同一输入可重跑、换输入重生成、wrapper 依赖锁 seed 稳定、符号/vtable 与 pin 一致、日志开关生成、两个 Cargo 根 helper 一致 |
| 完成标准 | 干净产物目录可生成；stamp 和失败策略生效；生成 wrapper 可编译；旧 wrapper 不再被使用；未通过项明确记录 |
| 回退 | 回退本切片文件和生成物；不保留旧 wrapper 与新生成物混用。不得只回退一部分生成物 |

## O1：内核任务接口适配

| 项 | 内容 |
|---|---|
| 目标 | OS 内核 `Task` 适配 C6 接口；状态/action/状态锁、上下文类型、拆分恢复、Waker、priority、IRQ 接口可用；内核 vtable 注册 `Irq` |
| 覆盖差异 | N-01/N-02、T-01～T-08、I-01、V-01 的 O1 部分 |
| 前置 | O0 生成物；A1/A2/A7 组评审；B1–B4 |
| 接口影响 | 按 B2：Task 的 20 方法集合、`Irq` vtable、Waker API、状态锁约定；旧用户任务路径不接入内核 vtable |
| 实施范围 | `Task` 实现与 `TaskInner` 字段/锁；等待队列、定时器、线程让权/阻塞/退出改用调度器 Waker；初始化注册 `Irq`；栈/返回值只做 B1 中可确定的落点 |
| 不做 | 不实现 K/trap/handler/idle；不实现用户任务库；不在本组解决 C8 的完整栈交接/调度循环 |
| 验证 | B4：编译与 vtable 检查；T01–T03；T04 的运行部分只有拿到 C8/B-RUN 后执行。状态锁/Waker 先按 B4 代码审计 |
| 完成标准 | OS 内核代码按 C6 接口编译；`Irq` 注册；Task 方法/字段齐全；已知运行时缺口在 B4 中标记为未跑；不把编译通过当作运行通过 |
| 回退 | 回退本切片；保留 O0 的生成物但不得恢复旧 Task 接口混用；若生成物不配套，整套回退到最后一个通过的两仓版本对 |

## 组完成后的状态

O0/O1 已于 2026-12-21 完成 B-API 生成与编译；运行、线程栈和后续场景标记为未跑/等 C8，见 [B4](../../../analysis/os-adaptation/kernel-task/b4-validation.md)。因此本组不声称 B-RUN 通过，也不以代码完成替代联调。

后续 trap/idle 组已通过 A3/A4 评审（2026-12-22）；Q-012 已按 A3 可选方向 2 关闭：handler 只入队请求，专用内核服务派发任务在 handler 外创建子服务任务。C7 实际接口已于 12/22 核对，B-API 现已切至 C8 `c3ac7fc`（无接口 tag）并完成 1/4 核编译，K 的初始 `Coroutine` 登记检查已解除。OS 初始化任务已通过 `thread_exit` 进入 C8 调度器。本组 B1–B4 已 `reviewed`，[O2/O3/O4 的 C0](../trap-idle/c0-slices.md) 已批准，Q-015 已关闭；C8-04/09/10 的 K/线程设计更新待完成。O5–O6 在各自 A/B 文档和 C0 条目具备后再排。本文件不预写它们的步骤。
