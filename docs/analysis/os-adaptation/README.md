# async-os 适配分析

> 本目录位于 async-os 仓，分析本仓为适配 vsched2 调度器重构需要修改的内容。**OS 侧改动**与 **vsched2 侧接口/契约**分开：前者在本目录，后者见 [调度器侧 OS 契约](../../../../vsched2/doc/analysis/scheduler-refactor/os-contract.md)。未来计划也应分成 OS 适配工作流与 vsched2 C 切片两个工作流。

> **基线提醒**：本目录三篇分析基于 async-os `b3bd9c2`（代码自 `40ba018` 起未变）和 vsched2 阶段 B 初稿。vsched2 已关闭 C0（设计基线 `merge-18`/`5e50625`；接口补充至 `bd6acc9` / tag `context-and-stack-model`，Q-072–Q-078（Q-076 仍 open）），接口以 [OS 契约](../../../../vsched2/doc/analysis/scheduler-refactor/os-contract.md) 为准。文中与契约冲突的表述（如 `trap_entry` 新增参数、idle 由 OS 自己写 `wfi` 循环）不再作为结论；阶段 A 的当前设计见 [适配设计索引](../../design/os-adaptation/README.md)，B1–B4 已按下表产出，旧三篇只作初步材料。

> **阶段 B 进展（2026-12-21）**：内核任务组（O0/O1）的 B1–B4 已产出并评审通过（`reviewed`），基线为 async-os 代码 `c8653c3`、vsched2 `4f71a0d6`、模板 `dca791d9`。O0/O1 已按 C0 实施，生成/符号/helper/VVAR 核对和 1/4 核 B-API 编译通过；运行部分等 C8，记录见 [B4](b4-validation.md)。三篇旧分析仍只作初步材料，不替代 B1–B4；A1/A2/A7 已按组转为 `decided`。
>
> **12/22 C7 B-API 与组评审**：B-API 已由 C6 切换到 C7 `5cad8c6`，O0/O1 在 C7 上完成 1/4 核重生成/编译，记录见 [B4](b4-validation.md)；A3/A4 已通过组评审并转 `decided`。B1–B4 仍是内核任务组的 C6 基线材料；trap/idle 组的 B 文档随后补。

## 基线

- 仓库：`/home/rosy/桌面/async-os`
- commit：`b3bd9c2`（代码内容与 `40ba018` 相同）
- worktree：干净；无 tag
- 构建：`SMP=4 CPU_NUM=4 make run`，默认 `A=apps/coroutine_test`

## 文档

| 文档 | 回答什么 | 状态 |
|---|---|---|
| [current-state.md](current-state.md) | async-os 的接入链、Task/TrapInfo/Context 现状、现有测试与构建现状 | draft |
| [required-changes.md](required-changes.md) | OS 侧 O0–O7 改动、文件/依赖/验证、不能由 OS 单独完成的部分 | draft |
| [test-plan.md](test-plan.md) | OS 侧 T0–T6 测试、构建矩阵、测试入口缺口 | draft |
| [b1-path-mapping.md](b1-path-mapping.md) | 内核任务组 O0/O1 的目标到当前代码路径映射、差异编号与代码锚点 | reviewed |
| [b2-interface-changes.md](b2-interface-changes.md) | O0/O1 的 OS 接口变化、理由和受影响模块 | reviewed |
| [b3-change-inventory.md](b3-change-inventory.md) | 缺失/保留代码点、依赖、编译验证边界和外部变化 | reviewed |
| [b4-validation.md](b4-validation.md) | B1 差异到 A7 测试的映射、运行边界和不能证明的内容 | reviewed |
| [vsched2 侧 OS 契约](../../../../vsched2/doc/analysis/scheduler-refactor/os-contract.md) | vsched2 侧的 vtable/ABI/接口/验证义务；与 OS 改动分开 | draft |

## 结论摘要

1. **内核侧有旧版适配，接口已过期**：`modules/trampoline/src/vsched2` 直接实现旧 `Task`/`TrapInfo`/`Context`；`Blocking`/`is_coroutine`/通用 `restore_context`/无参 `poll` 与目标接口不一致。
2. **用户态调度器没有接上**：`vdso/src/vsched2.rs` 为空；`ContextImpl::into_kernel` 在 kernel panic；`into_user` 仍直接进 `raw_run_task`；用户进程仍用 `user-lib`/TAIC。这是最大的适配缺口。
3. **K 不存在**：trap 入口把所有 trap 保存到 `current_task`；没有 per-CPU K、`current_shadow_task` 或用户态发生的内核态 trap 区分。
4. **idle 不存在**：没有 `register_idle_task`、per-CPU idle、WFI 循环或无任务选择路径。
5. **接收队列/IPC 未接入**：`wakeup_task` 直接 `push_task`；`executor` 用 `push_task_into_process`；没有 VVAR 接收队列/优先级/跨进程新接口。
6. **测试不可复现**：关键 vDSO 调度测试只有旧二进制，源码/runner 缺失；现有 app 主要覆盖协程/线程/网络，不覆盖新 K/idle/接收队列/用户调度器。

## 建议

- 先把 vsched2 的接口/ABI 契约定稿（`os-contract.md`），再排 OS 适配；避免 OS 跟着未定接口反复改。
- OS 适配按 O0→O1→O2/O4/O6→O3/O5 的顺序推进；O5（用户态调度器）单独评审，不与内核 trap 改动混在一个切片。
- OS 测试与 vsched2 B4 分开：B4 只做库内契约/场景设计，真实 QEMU/trap/进程测试在 async-os 侧。
- 本文是分析，不是计划；具体实施阶段见 [async-os 调度器适配计划](../../plans/0001-scheduler-adaptation/README.md)。该计划与 vsched2 0003 分开，不混入 vsched2 的 C 切片。

## 相关文档

- [调度器 B 阶段索引](../../../../vsched2/doc/analysis/scheduler-refactor/README.md)
- [0003 计划](../../../../vsched2/doc/plans/0003-scheduler-refactor/README.md)
- [问题台账](../../../../vsched2/doc/questions.md)
