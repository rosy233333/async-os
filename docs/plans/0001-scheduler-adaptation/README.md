---
status: draft
applies_to:
  - modules/trampoline
  - modules/taskctx
  - modules/task_api
  - modules/executor
  - vdso
  - apps
  - user_apps
  - testcases
---

# async-os 调度器适配计划

> 本文只覆盖 **async-os 仓**为适配 vsched2 调度器重构所需的工作。vsched2 仓的修改仍由 [0003-scheduler-refactor](../../../../vsched2/doc/plans/0003-scheduler-refactor/README.md) 管理；两者分开计划、分开提交，通过接口契约和同步点协作。

## 背景与目标

- vsched2 正在从旧事件源/D-001 方案重构为影子任务 K、接收队列、idle 和拆分上下文恢复接口。
- async-os 当前有旧版 vDSO 适配：`modules/trampoline/src/vsched2` 实现旧 `Task`/`TrapInfo`/`Context`；`Blocking`/`is_coroutine`/通用 `restore_context`/无参 `poll` 与目标不一致。
- 用户态调度器尚未接入：`vdso/src/vsched2.rs` 为空；`ContextImpl::into_kernel` 在 kernel panic；`into_user` 仍直接 `raw_run_task`。
- K、idle、接收队列尚未接入；关键测试只有旧二进制。
- **目标**：先收束 async-os 适配设计，再对照旧实现做差异分析，最后由差异生成实施切片。
- **非目标**：本文不写具体实施步骤；不重复 vsched2 的设计论证；不把 vsched2 的 C 切片混入本计划；不在计划阶段改代码。

## 计划制定方式

```text
阶段 A：设计收束
  → 阶段 B：新设计与旧实现的差异分析
  → 阶段 C：按差异生成实施切片
```

- **A** 只做 OS 适配设计和接口约定，不写实施步骤。
- **B** 把目标接口映射到 async-os 现有代码，产出 OS 侧接口/ABI 表和改动清单。
- **C** 根据 B 的依赖和可验证边界切片，不预先规定“先改 Task、再 trap、再 idle”的固定顺序。
- 在 A/B 完成前，本计划保持 `draft`，不写占位步骤。

## 阶段 A：设计收束

### A1：vDSO 生成与 vtable ABI

- 明确 `vdso/build.rs`、`vdso_output/libvsched2`、`VdsoVTable` 的生成/更新方式。
- 明确内核态/用户态两套 vtable 的初始化时机和初始化者。
- 明确 `raw_trap_entry`、`raw_thread_entry`、`raw_run_task`、`raw_kschedule`、`raw_uschedule` 的入口约定。
- 明确 VVAR 大小、接收队列布局和映射上限。
- 产出：OS 侧 vDSO/ABI 设计；接口变更表。

### A2：Task、状态与 action

- 目标 `Task` 接口：`context_type`、`restore_thread_context`/`restore_trap_context`、`set_action`、`state_lock_*`、`set_wake_data`、`set/get_irq_state`、`poll(cx)`。
- 明确 OS 内部 `TaskState`（`Blocking`/`Waked`）与目标 `Ready/Running/Blocked/Exited` + `SchedAction` 的映射。
- 明确 `is_kernel` 对用户任务、K、idle 的判定。
- 明确 `priority` 的来源和更新时机。
- 产出：Task 适配设计、状态/action 映射、旧→新接口表。

### A3：trap 入口、K 与 handler

- 明确用户态发生的内核态 trap 与内核态 trap 的区分方式；`trap_entry` 的参数/ABI 需要定稿。
- 明确 per-CPU K 的创建/存储、`current_shadow_task`、K 的 pid/地址空间和恢复方式。
- 明确 startup handler 每 CPU 一个、不阻塞、固定队列 cpuid；耗时/阻塞/跨 vspace 创建子服务任务。
- 明确 `TrapInfo::from_task` 对 K 和内核任务不特殊；`TrapInfo::handle` 不阻塞。
- 明确 `privilege == 1` 的用户态中断保持未实现。
- 产出：trap/K 设计、handler/子服务任务生命周期、OS 侧接口表。

### A4：idle

- 明确 OS 创建 pid=0、循环 `wfi`、独立内核栈的 per-CPU idle Task，通过 `register_idle_task(cpu_id, task)` 登记。
- 明确 idle 只在内核设置（Q-069），不进就绪/阻塞队列、不贡献优先级。
- 明确无任务选择、K Ready 优先、idle 被中断时上下文保存在自身 TCB、`trap_entry` 的 K/idle 例外。
- 产出：idle 设计、初始化/栈/时钟唤醒约定。

### A5：用户态调度器与 Context

- 明确每进程一个用户 Scheduler，以及用户态 vtable 的初始化。
- 明确 `Context::into_user` 进入 `uschedule` 第 1 步；`into_kernel` 进入 `trap_entry` 参数 2；删除 `into_user_context`。
- 明确用户任务被 trap 时保存到 K；用户调度器不替内核选进程。
- 明确用户态 `Task`/`Stack`/`TrapInfo`/`SMP`/`IRQ` 实现边界；当前 `ContextImpl::into_kernel` 的 panic 必须消除。
- 产出：用户调度器接入设计、vtable/入口约定、与现有 `user-lib`/TAIC 的关系。

### A6：接收队列、IPC 与进程生命周期

- 明确 VVAR `RECEIVE_QUEUES` 按 pid 索引、容量默认 16、满时返回失败。
- 明确同进程 `wake`/`wake_task` 只处理同进程用户任务/内核任务；跨进程使用新接口。
- 明确接收方 `uschedule` 第 1 步搬运、`set_wake_data(u64)` 写 TCB、优先级更新/重置。
- 明确 `process_init`/`process_drop` 与接收队列生命周期。
- 产出：接收队列/IPC 的 OS 侧设计、接口表。

### A7：测试与构建入口

- 明确 QEMU/test runner、`SMP`/`CPU_NUM`、feature 组合。
- 明确现有 app/用户 app/testcases 中哪些保留、更新或删除。
- 明确新增测例的层级（编译/内核/用户/多核/IPC）。
- 产出：OS 测试计划；测试入口清单。

### A 的完成门槛

- A1–A7 的 OS 适配设计达到 `decided`，或明确标为不在本次范围；
- 没有 P0/P1 问题阻塞 OS 适配设计；
- 每个需要改 OS 接口/ABI 的设计项有明确的旧→新→理由；
- 能从设计文档列出“目标 vs 现状”的待分析清单；
- 与 vsched2 的接口契约版本（如 `sched-api-v0`）一致。

## 阶段 B：差异分析

### B1：路径映射

- 把 OS 适配目标映射到 `modules/trampoline`、`modules/taskctx`、`modules/task_api`、`modules/executor`、`vdso`、`apps`、`user_apps`。
- 对每个入口/出口记录：当前实现、目标、差异、受影响 OS 模块。

### B2：接口/ABI 变更表

产出 OS 侧旧 → 新 → 理由 → 受影响模块的表，至少覆盖：

- `Task`/`TaskState`/`SchedAction`；
- `TrapInfo`/startup handler/子服务任务；
- `Context`/`into_user`/`into_kernel`/`into_user_context`；
- `Irq`/IRQ state；
- K、idle、接收队列；
- vDSO vtable/符号/入口。

### B3：改动清单与依赖

- 缺失、多余、顺序不一致的代码点；
- 哪些改动必须先做，哪些可以并行；
- 哪些改动可以独立编译/验证；
- 哪些改动会改变 OS 外部接口/ABI，需要单独评审；
- 与 vsched2 接口 tag/commit 的对应关系。

### B4：验证方案

- 每个差异对应的 OS 场景/测试；
- 不能自动测试的部分，写清 QEMU/断点/走查；
- 构建矩阵、`SMP`/`CPU_NUM`、feature 和外部测试；
- 与 vsched2 B4 的分工。

### B 的完成门槛

- 每个 OS 适配差异有代码锚点；
- 接口/ABI 变更表可评审；
- 能按依赖把改动分组，并说明每组如何验证；
- 明确哪些测试属于 OS 仓、哪些属于 vsched2 仓。

## 阶段 C：实施切片

阶段 C 的步骤由 B 的改动清单和依赖生成，当前不预设固定步骤名。

每个切片至少包含：

- 目标与不涉及范围；
- 接口/ABI 影响（旧→新→理由）；
- 前置依赖（含 vsched2 接口版本）；
- 文档更新；
- 测试/验证；
- 完成标准；
- 回滚或降级方式。

候选切片只用于说明粒度，不是承诺顺序：

- vDSO/vtable 重新生成；
- Task/状态/action；
- trap 入口与 K；
- startup handler/子服务任务；
- idle；
- 接收队列/IPC；
- 用户态调度器与 Context；
- 测试入口收尾。

## 与 vsched2 计划的同步

本计划与 vsched2 的 0003 计划分开，但通过共享契约和同步点协作。契约唯一来源见 vsched2 的 [os-contract](../../../../vsched2/doc/analysis/scheduler-refactor/os-contract.md)。

| 同步点 | vsched2 侧 | async-os 侧 | 通过标准 |
|---|---|---|---|
| S0 契约/骨架 | 接口/ABI v0 定稿；vDSO/vtable 可生成 | O0 重新生成 wrapper；O1 Task/状态/IRQ 骨架 | OS 编译并启动到第一个任务 |
| S1 内核任务路径 | Task/IRQ/action/事件源基线 | O1 完成；协程/线程适配 | `coroutine_test`/`thread_test` 通过 |
| S2 trap 与 K | K、trap 入口、startup handler | O2/O3 | 用户 trap/内核 trap/跨 vspace 通过 |
| S3 idle | idle 选择、trap_entry K/idle 例外 | O4 | 无任务、时钟唤醒、K 优先通过 |
| S4 接收队列/IPC | VVAR 接收队列、跨进程唤醒、优先级 | O6 | 同进程回归、跨进程、满队列、无在线任务通过 |
| S5 用户调度器 | `into_user`→`uschedule`、用户 vtable、旧入口删除 | O5 | 用户 spawn/yield/block/trap、SMP 通过 |
| S6 回归 | B4 全场景 | O7 全量 OS 测试 | 两边全量通过，打接口/适配版本 tag |

同步规则：

1. vsched2 打接口 tag（如 `sched-api-v0.2`），async-os 计划固定引用该 tag/commit，不跟 `main` 浮动。
2. 每个同步点至少完成“编译 + 一个垂直场景”，不要求全量测例；接口变更必须有一次真实 OS 验证。
3. 同步点未通过，不进入下一个 OS/C 切片；接口变更要 bump 版本并重新同步。
4. 两边分别提交、分别评审；不把 OS 代码混入 vsched2 的 C 切片。

## 当前状态

- 当前所在：阶段 A 之前的前置调研已完成；A/B 尚未正式收束。
- 现有证据：[async-os 现状](../../analysis/os-adaptation/current-state.md)、[OS 侧改动清单](../../analysis/os-adaptation/required-changes.md)、[OS 测试计划](../../analysis/os-adaptation/test-plan.md)。
- 这些文档是初步分析，不等同于阶段 A/B 完成；阶段 A 需要逐项把设计/接口定稿，阶段 B 需要按本文的 B1–B4 重新产出可评审表。
- 当前没有 C 切片；不预设切片顺序，不写占位步骤。
- 与 vsched2 的接口契约版本尚未冻结；在 S0 前不进入实现阶段。

## 相关文档

- [async-os 现状](../../analysis/os-adaptation/current-state.md)
- [OS 侧改动清单](../../analysis/os-adaptation/required-changes.md)
- [OS 测试计划](../../analysis/os-adaptation/test-plan.md)
- [vsched2 侧 OS 契约](../../../../vsched2/doc/analysis/scheduler-refactor/os-contract.md)
- [vsched2 0003 计划](../../../../vsched2/doc/plans/0003-scheduler-refactor/README.md)
