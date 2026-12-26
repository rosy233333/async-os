---
status: active
applies_to:
  - modules/trampoline
  - modules/taskctx
  - modules/task_api
  - modules/executor
  - vdso
  - vdso_output
  - apps
  - user_apps
  - testcases
  - scripts
---

# async-os 调度器适配计划

> **当前处于阶段 C 的内核任务组收尾**：A1/A2/A7、B1–B4 与 O0/O1 的 [C0](kernel-task/c0-slices.md) 已于 2026-12-21 评审通过；O0 生成链和 O1 接口适配已完成 B-API 编译，运行验收等 B-RUN，记录见 [B4](../../analysis/os-adaptation/kernel-task/b4-validation.md)。合作者负责调度器，我们负责 OS 设计、实现和真实测例；第一版交付与联调通过分开记录，正式 S 表仍有效。
>
> **12/22 上游更新与组评审**：合作者 main `c3ac7fc` 已实现 C8，C8 记录报告 56 项主机测试、四核编译和单 hart QEMU 内核冒烟，无 `sched-api-*` tag。OS 已将 B-API 切到 C8，按 C8 重新生成 wrapper 并在 1/4 核完成 `coroutine_test`/`thread_test` 编译；C8 的 `ShadowTasks` 登记已移除初始 `ContextType::Trap` 检查，K 初始 `Coroutine` 的登记阻塞解除。trap/idle 组的 B1–B4 已按用户审阅意见转为 `reviewed`，C0 已批准；D-01、D-02（Q-015）、D-03、H-01 和 K 初始状态均已决定。**C8 B-API 同步已产生部分运行结果**：OS 初始化流已通过 `arch_boot::rust_entry`/`rust_entry_secondary` 的 `thread_exit` 进入 C8 调度器。A2/A3 和 trap/idle B1–B4/C0 已补入 C8-04/09/10 的无栈 K 现场、线程恢复和协程返回契约（**C8 增量已确认**）；O2/O3 已实现并完成 1/4 核编译，内核任务 pid 已对齐为 0；`SMP=1/4` 的 `coroutine_test` 已通过（`SMP=1` 日志确认定时器 trap 委派），`thread_test` 仍受 C9 idle 阻塞，B-RUN 未整体通过。主/副核的 `thread_exit` 已统一到 `arch_boot`；副核 `runtime::rust_main_secondary` 改为初始化后返回。

> **12/23 退出与调度 API 计划**：用户要求核对原调度 API 的调度器接入，并指出 `executor::exit` 未适配调度器退出。审计发现低层 yield/block/exit 大多已接入，但 `executor::exit`、O3 子服务收尾和遗留 `IS_ASYNC` 系统调用分支仍绕过调度器；A8 已登记。用户确认“处理完 trap 后退出的是子服务任务，原用户任务恢复”，据此 O1b-1 已实现：`executor::exit` 改用调度器退出，trap 子服务处理完后调用 `executor::exit(0)`。随后用户决定纯内核任务不登记 `signal_modules`，Q-017 已实施：新增 `executor::new_kernel_task`（不自动发布）和 `executor::new_kernel_task_init`（K/boot），handler/派发任务及启动期任务改用新入口，旧 `Executor::new_ktask_init` 与 `block_on` 辅助删除；退出接口能否统一为 Q-018 待决。内核 pid=0 的 `current_executor()` 已直接返回 `KERNEL_EXECUTOR`，记录见 [B4](../../analysis/os-adaptation/trap-idle/b4-validation.md)。A8 的 B/C 和用户退出系统调用语义仍待补。

> **12/24 任务类别与退出统一**：用户确认 `task=None` 子服务改用纯内核构造器，并采用显式任务类别/进程成员标记统一 OS 退出入口：纯内核只走调度器退出；进程内内核服务与 async-os 用户线程共享进程成员清理，用户线程特有动作只对用户线程执行。Q-018 已关闭，A8 转为 `decided`，实现归 A8-O1b-3；`TID2TASK` 仅登记 async-os 用户线程，pid 不作为类别判据（C8 会设置 handler/K 的 pid）。目标进程销毁时的成员生命周期仍由 Q-016 跟踪。

> 本文只覆盖 **async-os 仓**为适配 vsched2 调度器重构所需的工作。vsched2 仓的修改仍由 [0003-scheduler-refactor](../../../../vsched2/doc/plans/0003-scheduler-refactor/README.md) 管理；两者分开计划、分开提交，通过接口契约和同步点协作。

## 背景与目标

- 调度器实现进度以[合作者仓库](https://github.com/lou-xia/vsched2)为准；目标以 [OS 契约](../../../../vsched2/doc/analysis/scheduler-refactor/os-contract.md) 为准。实际导出与设计不一致时记录差异，不能把中间实现直接当作最终契约。
- async-os 现有旧版 vDSO 适配：`modules/trampoline/src/vsched2` 实现旧 `Task`/`TrapInfo`/`Context`；`Blocking`/`is_coroutine`/通用 `restore_context`/无参 `poll` 与目标不一致。
- 用户态调度器尚未接入：`vdso/src/vsched2.rs` 为空；`ContextImpl::into_kernel` 在 kernel panic；`into_user` 仍直接 `raw_run_task`。
- K、idle、接收队列尚未接入；关键测试只有旧二进制，`scripts/test/app_test.sh` 缺失。
- **目标**：先收束 OS 适配设计（阶段 A），再对照现有代码做差异分析（阶段 B），最后由差异生成实施切片（阶段 C）。
- **非目标**：本文不在计划阶段改代码；不重复 vsched2 的设计论证；不把 vsched2 的 C 切片混入本计划；不在 A/B 完成前写 C 实现步骤。

## 参考源与引用

- **合作者仓库是进度与实现的唯一来源**：[lou-xia/vsched2](https://github.com/lou-xia/vsched2)。实现候选、接口是否开放以及未推送状态，都以该仓库的固定 commit/tag 和合作者的明确说明为准，不以本地同名分支或旧计划推断。
- **本地镜像只用于离线阅读**：本仓中的 `../../vsched2/...` 链接指向本地镜像；引用依据是文档标明的 commit（当前设计基线 `5e50625`/接口补充 `bd6acc9`），不代表合作者当前实现。引用时必须写明 commit；需要当前实现证据时改用合作者仓库的固定提交。
- **本地主线不作为本轮实现基线**：本地 `rosy233333/vsched2@99cb356` 含下一轮影子任务迁移等设计，且这些设计明确不属于 0003、不改变本轮接口与验收。不得把该本地 `main` 的内容当作合作者代码或本轮契约要求。
- **B-API 例外**：用户于 2026-12-20 批准固定 SHA 可作为接口适配依据；B-API 输出只证明接口核对和编译适配，不构成 S0 通过，正式同步点仍按 `sched-api-*` tag 管理。

## 前置假设与同步基线

| 项 | 取值 | 说明 |
|---|---|---|
| async-os 基线 | `vdso-test@05ae375` | 本轮修改前的规划快照；代码基线为 `c8653c3`，旧分析保留其原基线 |
| vsched2 设计基线 | `merge-18` / `5e50625`；接口补充至 `bd6acc9` / tag `context-and-stack-model`（Q-072–Q-078 + 任务上下文/栈状态模型；Q-076 仍 open，OS 调用点需审计） | `os-contract.md` 与 `design/` 的结论以这些 commit 为准 |
| vsched2 实现候选 | [`5cad8c6`](https://github.com/lou-xia/vsched2/commit/5cad8c6d29f08d29175dc2ebd86ac00e6cacf356)（C7）；12/22 main [`c3ac7fc`](https://github.com/lou-xia/vsched2/commit/c3ac7fcf89d73b68a516dbadc6ca8649af09e09d)（C8） | C1–C8 已提交；C8 实现调度循环/栈交接/用户选择接口，无 `sched-api-*` tag，不证明 OS 可运行 |
| vsched2 B-API 审批 | 当前固定 C8 `c3ac7fc`；O0/O1 的 C6 `4f71a0d6` 记录和 C7 `5cad8c6` 记录保留为历史 | 用户 2026-12-22 要求同步 C8；C8 无接口 tag，仍不等同 S0 通过 |
| 本地 vsched2 镜像 | `rosy233333/vsched2@99cb356` | 含下一轮影子任务迁移等设计；不属 0003，不作为本轮实现基线，见[参考源与引用](#参考源与引用) |
| vDSO 模板 | [dca791d9](https://github.com/rosy233333/vdso_crate_template/pull/16) | 本地模板工作区已更新到该提交；C6/C7 的两处 helper 声明和锁文件都同步到该提交；O0 已在 C6 和 C7 上实际生成并核对两个 Cargo 根 |
| 接口契约版本 | 未冻结 | 每个 C 切片合入后打接口 tag；OS 只引用 tag/commit，不跟 `main` 浮动 |
| 架构 | riscv64 | x86_64 本轮不评估 |
| 用户态中断 | `privilege == 1` 未实现 | 不设计、不测试 |
| 异步系统调用 | 不实现 | 不引入第二条 trap 队列 |

计划在这些条件下成立；出现下列变化时先改本计划再继续：

1. vsched2 修改 `Task`/`Context`/`TrapInfo`/`Irq`/初始化/接收队列契约：更新基线 commit，重做受影响的 A 设计与 B 差异。
2. vsched2 拆分或合并 C 切片：更新“同步点”表，不保留旧切片编号。
3. OS 发现契约无法实现或需要 OS 侧额外接口：先在 vsched2 侧关闭问题并出新契约，不在 OS 单方面绕过。
4. 生成工具链（`nightly-2026-05-26`）或 `vdso_crate_template` 变化：更新 A1 的生成与验证方式。

## 方案概述

- **两个工作流**：vsched2 的 C1–C10 与 async-os 的 O0–O7 分开提交、分开评审；本计划只排 O 侧。
- **A → B → C**：A 只做 OS 适配设计（每项一篇 design 文档）；B 把目标映射到现有代码，产出接口/ABI 表与改动清单；C 由 B 的依赖生成切片，不预设固定顺序。本轮内核适配按实施组推进，不要求全量 A1–A7、B1–B4 先完成；详见[阶段 A 的完成门槛](#a-的完成门槛)。
- **A 的设计文档位置**：`docs/design/os-adaptation/`；计划只保留摘要和链接，不复制设计正文。
- **B 的证据位置**：`docs/analysis/os-adaptation/`。现有三篇分析是初步材料，B1–B4 要按本计划重新产出。

关键设计结论（详见 A1/A2）：

1. 生成物 `vdso_output` 是构建产物，不是源码；必须从 pin 的 vsched2 commit 重新生成，不能手改偏移。
2. 内核 `Task` 实现只服务内核任务、影子任务 K 和 idle；用户任务由用户态 vtable 实现，内核不通过内核 vtable 恢复用户任务。
3. OS 内部状态收束为目标四态 `Ready/Running/Blocked/Exited`，阻塞意图由 `SchedAction` 表达；删除 `Blocking`/`Waked` 和 `match_set_state`。
4. `trap_entry` 不新增 `from_user` 参数：先读更新前的 `IN_KERNEL` 再分支；K 由 OS 创建并 `register_shadow_task` 登记，通过 `current_shadow_task()` 获取。
5. handler 由 OS 每 CPU 创建并 `register_trap_handler` 登记；idle 由 OS 用 `api::idle_entry()` 创建并 `register_idle_task` 登记。
6. 接收队列在 VVAR 中按 pid 索引，容量默认 16；跨进程唤醒只写接收队列，不直接推目标就绪队列。

## 相关文档

| 文档 | 回答什么 | 状态 |
|---|---|---|
| [设计索引](../../design/os-adaptation/README.md) | A1–A7 设计文档入口与状态 | draft（A1/A2/A3/A4/A7 已 decided） |
| [协程模型差异](../../design/os-adaptation/coroutine-model.md) | 本项目协程与一般协程的区别（必读） | draft |
| [A1：vDSO 生成与 vtable ABI](../../design/os-adaptation/a1-vdso-abi.md) | 生成物、两套 vtable、入口与 VVAR | decided（Q-006/Q-013 已关闭；Q-014 内核路径已定） |
| [A2：Task、状态与 action](../../design/os-adaptation/a2-task-state-action.md) | 四态/action、状态锁、用户/线程 Waker、priority | decided（Q-004/Q-005/Q-011 已关闭） |
| [A3：trap 入口、K 与 handler](../../design/os-adaptation/a3-trap-k-handler.md) | trap 分类、K、handler、子服务任务 | decided（2026-12-22 组评审通过；Q-012 已关闭；C7 接口已核对） |
| [A4：idle](../../design/os-adaptation/a4-idle.md) | idle 创建/登记/选择/中断 | decided（2026-12-22 组评审通过；Q-008 已关闭） |
| [A7：测试与构建](../../design/os-adaptation/a7-test-build.md) | 测试分层、构建入口与验收边界 | decided（先覆盖内核） |
| [A8：原调度 API 与退出收口](../../design/os-adaptation/a8-sched-api-integration.md) | 原调度 API 的调度器接入、`executor::exit`、服务任务收尾 | decided（O1b-1 至 O1b-3 已实现，O1b-4 部分回归，Q-016 未决） |
| [问题台账](../../questions.md) | 未决/有倾向的问题 | — |
| [OS 契约](../../../../vsched2/doc/analysis/scheduler-refactor/os-contract.md) | vsched2 侧的接口/ABI 义务（唯一来源） | draft |
| [async-os 现状分析](../../analysis/os-adaptation/current-state.md) | 旧实现与接入点（基线 `b3bd9c2`） | draft |
| [vsched2 0003 计划](../../../../vsched2/doc/plans/0003-scheduler-refactor/README.md) | 调度器侧 C1–C10 | active |

## 阶段 A：设计收束

### A 步骤表

| 步骤 | 要决定什么 | 产出 | 完成标准 | 依赖 | 状态 |
|---|---|---|---|---|---|
| A1 | vDSO 生成、两套 vtable、入口 ABI、VVAR 映射 | [a1-vdso-abi.md](../../design/os-adaptation/a1-vdso-abi.md) | 生成链可复现；初始化点/入口/映射有唯一约定 | — | decided（2026-12-21 组评审通过；Q-006/Q-013 已关闭，Q-014 内核路径已定） |
| A2 | Task 四态/action、状态锁、用户/线程 Waker、priority | [a2-task-state-action.md](../../design/os-adaptation/a2-task-state-action.md) | 旧→新→理由完整；内核/K/idle 的判定明确 | A1 | decided（2026-12-21 组评审通过；Q-004/Q-005/Q-011 已关闭） |
| A3 | trap 入口、per-CPU K、handler/子服务任务 | [a3-trap-k-handler.md](../../design/os-adaptation/a3-trap-k-handler.md) | 入口参数、K 所有权、handler 创建/登记、生命周期明确 | A1、A2 | decided（2026-12-22 组评审通过；Q-012 已关闭；C7 接口已核对） |
| A4 | idle 创建、登记、选择与 trap | [a4-idle.md](../../design/os-adaptation/a4-idle.md) | 只在内核设置；入口/栈/状态/中断约定明确 | A1–A3 | decided（2026-12-22 组评审通过；Q-008 已关闭） |
| A5 | 用户态调度器、用户 vtable、`into_user`/`into_kernel` | `a5-user-scheduler-context.md` | 每进程一个用户 Scheduler；不替内核选进程 | A1、A2、A3 | 未开始 |
| A6 | VVAR 接收队列、跨进程唤醒、进程生命周期 | `a6-receive-queue-ipc.md` | 布局/容量/失败语义/优先级/清理明确 | A1、A2、A5 | 未开始 |
| A7 | 测试分层、构建入口、旧测试处置 | [测试与构建](../../design/os-adaptation/a7-test-build.md) | 每条设计有可执行验证；旧二进制有处置结论 | 构建随 A1，场景随各设计 | decided（2026-12-21 组评审通过；先覆盖内核） |
| A8 | 原调度 API 接入、退出策略与子服务收尾 | [A8](../../design/os-adaptation/a8-sched-api-integration.md) | 现有绕过调度器的路径有处置；用户/内核退出语义分离 | A2、A3、A5 | decided（O1b-1 至 O1b-3 已实现，O1b-4 部分回归，Q-016 未决） |

### 各项约束摘要

- **A3**：trap 入口先读更新前的 `IN_KERNEL`，不新增 `from_user` 参数；用户态发生的内核态 trap 保存到 K，内核态 trap 保存到当前内核任务；`TrapInfo::handle` 不得阻塞，委派只把请求放入全局请求队列，由一个专用服务派发任务在 handler 外创建耗时/阻塞/跨 vspace 的子服务任务（Q-012）；`new_handler` 删除，改为 `register_trap_handler(cpu_id, task) -> bool`。
- **A4**：idle 任务**只在内核设置**（每 CPU 一个，pid=0；不要求独立内核栈）；OS 用现有协程创建函数包装 `async move { idle_entry() }`，再 `register_idle_task`；idle 不进就绪/阻塞队列、不贡献优先级；用户调度器空时 `into_kernel`，由内核选 idle。
- **A5**：`into_user` 签名不变但语义改为进入 `uschedule` 第 1 步；`into_user_context` 删除，K 用 `restore_trap_context`；用户 vtable 在用户进程内初始化，不能调用内核实现；用户调度器只选本进程任务。
- **A6**：VVAR 中独立 `RECEIVE_QUEUES` 按 pid 索引，容量默认 16，满时插入返回失败；同进程 `wake`/`wake_task` 签名不变但只处理同进程用户任务/内核任务；跨进程使用新接收队列接口；`process_drop` 前队列无残留。
- **A7**：测试分层至少覆盖编译/vtable、内核 Task、trap/K、idle、用户调度器、接收队列、多核；旧二进制测试要么补源码，要么明确删除；`SMP` 与 `CPU_NUM` 必须成对。

### A 的完成门槛

- A1–A7 达到 `decided`，或明确标为不在本次范围并写原因；
- 没有 P0/P1 问题阻塞 OS 适配设计；
- 每个接口/ABI 变更有明确的旧→新→理由；
- 能列出“目标 vs 现状”的待分析清单，供 B1 使用；
- 与 vsched2 的接口契约 tag/commit 一致。

### 实施组放行

用户 2026-12-20 批准本轮内核适配按实施组放行：不要求先完成 A1–A7 全量评审，但每个实施组仍必须完成本组对应的设计评审、B1–B4 和 C 切片评审。当前分组为：

| 实施组 | 先完成的设计 | 对应切片 | 说明 |
|---|---|---|---|
| 内核任务组 | A1、A2、A7 的构建/内核部分 | O0、O1 | 可对照固定 B-API SHA 生成、编译和适配 |
| trap/idle 组 | A3、A4 | O2、O3、O4 | A3/A4 已于 12/22 通过组评审；[B1–B4](../../analysis/os-adaptation/README.md) 已 `reviewed`，[C0](trap-idle/c0-slices.md) 已批准；Q-015 已关闭；C8 B-API 已同步/编译，K 初始 Coroutine 检查已解除；C8 契约已确认，O2/O3 已实现并完成 1/4 核编译，O4 未开始；内核任务 pid 已对齐为 0，SMP=1/4 coroutine_test 已通过，thread_test 仍受 C9 idle 阻塞，B-RUN 未整体通过；Q-012 已决定采用服务派发任务/请求队列 |
| 用户侧边界 | A5、A6 的内核边界 | 暂不排 | 不要求完整用户运行时、IPC 业务和用户来源 trap |

分组放行只改变 A/B/C 的先后约束，不放宽接口核对、测试记录和回退要求；未在本组范围内的设计、入口或测例不得据此宣称完成。正式 S0 仍以接口 tag 为准，固定 SHA 仅按 B-API 使用。

## 阶段 B：差异分析

### B 步骤表

| 步骤 | 产出 | 内容 | 完成标准 | 依赖 |
|---|---|---|---|---|
| B1 | [b1-path-mapping.md](../../analysis/os-adaptation/kernel-task/b1-path-mapping.md) | 把 A 的目标映射到 `modules/trampoline`、`taskctx`、`task_api`、`executor`、`vdso`、`apps`、`user_apps`，逐入口记录当前/目标/差异/代码锚点（当前为 O0/O1 首轮） | 每个入口有文件:行锚点 | A1–A7（本轮按实施组） |
| B2 | [b2-interface-changes.md](../../analysis/os-adaptation/kernel-task/b2-interface-changes.md) | OS 侧旧→新→理由→受影响模块；至少覆盖 Task/TaskState/SchedAction、TrapInfo/handler、Context、Irq、K/idle、接收队列、vDSO/vtable（当前为 O0/O1 首轮） | 可逐项评审，无“待确认”遗漏 | B1 |
| B3 | [b3-change-inventory.md](../../analysis/os-adaptation/kernel-task/b3-change-inventory.md) | 缺失/多余/顺序不一致的代码点；依赖图；可独立编译/验证的边界；需单独评审的外部接口（当前为 O0/O1 首轮） | 能按依赖分组 | B2 |
| B4 | [b4-validation.md](../../analysis/os-adaptation/kernel-task/b4-validation.md) | 每个差异的 OS 场景/测试；不能自动化的 QEMU/断点/走查；构建矩阵；与 vsched2 B4 分工（当前为 O0/O1 首轮） | 每条改动有验证方式 | B3 |

本轮 trap/idle 组的 B 文档另为 [B1](../../analysis/os-adaptation/trap-idle/b1-path-mapping.md)、[B2](../../analysis/os-adaptation/trap-idle/b2-interface-changes.md)、[B3](../../analysis/os-adaptation/trap-idle/b3-change-inventory.md)、[B4](../../analysis/os-adaptation/trap-idle/b4-validation.md)，已于 2026-12-22 评审为 `reviewed`；上面的 b1–b4 是内核任务组首轮，不覆盖本组。

### B 的完成门槛

- 每个 OS 适配差异有代码锚点；
- 接口/ABI 变更表可评审，且与 A 的 design 一致；
- 能按依赖把改动分组，并说明每组如何验证；
- 明确哪些测试属于 OS 仓、哪些属于 vsched2 仓。

本轮按实施组产出 B 文档：每组只需覆盖本组切片涉及的入口，但本组内必须满足以上四项；未覆盖的入口在组内显式标为未评审，不得进入对应 O 切片。

## 阶段 C：实施切片

阶段 C 的步骤由 B 的改动清单和依赖生成，当前不预设实现步骤。C 的入口是 C0：每组整理一份 `c0-slices.md` 并评审；内核任务组的在 [kernel-task/c0-slices.md](kernel-task/c0-slices.md)，trap/idle 组的在 [trap-idle/c0-slices.md](trap-idle/c0-slices.md)。本轮按实施组放行，可先写并评审本组 O 切片的 C0 条目，不必等全量 A/B/C 完成；全量 C0 可随后汇总。内核任务组的 A1/A2/A7、B1–B4 和 O0/O1 的 C0 已于 2026-12-21 通过评审，O0/O1 也已完成 B-API 生成与编译；trap/idle 组的 C0 已于 2026-12-22 批准，覆盖 O2/O3/O4；未评审的切片仍不得开工。

候选切片只用于说明粒度，不是承诺顺序：

| 候选 | 覆盖 | 前置 |
|---|---|---|
| O0 重新生成 vDSO 绑定 | A1 | vsched2 固定 commit；O0/O1 的 C6 记录使用 `4f71a0d6`，C7 `5cad8c6` 与 C8 `c3ac7fc` 均已重生成并编译；正式 S0 仍需接口 tag |
| O1 Task/状态/action/IRQ | A2 | O0 |
| [O1-IRQ 协程 IRQ 边界补正](irq-wait.md) | A2、A3、A4、A8 | O1；设计已确认，待实施。移除重复包装，旧 `IS_ASYNC` 只在手动 poll 处兼容；纳入 O4 回归 |
| [O1-WQ OS 等待队列专项](irq-wait.md#o1-wqos-等待队列专项) | A2 | 本计划内独立步骤；可先复现，按 O1-IRQ 语义修复验证。覆盖重复 Pending、取消和超时，不能用 O4 通过替代 |
| O1b 原调度 API 与退出收口 | A8 | O1、O3；O1b-1 至 O1b-3 已实现，O1b-4 部分回归；用户退出语义依赖 O5 |
| O2 trap 入口与 per-CPU K | A3 | O0、O1 |
| O3 handler/子服务任务 | A3 | O2 |
| O4 idle 登记与选择 | A4 | O0、O1 |
| O5 用户态调度器与 Context | A5 | O0、O1、O2 |
| O6 接收队列/IPC/生命周期 | A6 | O0、O1、O5 |
| O7 测试与构建入口收尾 | A7 | O0–O6 |

每个切片至少包含：目标与不涉及范围；接口/ABI 影响（旧→新→理由）；前置依赖（含 vsched2 接口版本）；文档更新；测试/验证；完成标准；回滚或降级方式。

## 与 vsched2 的同步

契约唯一来源是 vsched2 的 [OS 契约](../../../../vsched2/doc/analysis/scheduler-refactor/os-contract.md)。下表的 vsched2 列是**设计切片**，不是当前代码状态。

| 同步点 | vsched2 侧 | async-os 侧 | 通过标准 |
|---|---|---|---|
| S0 契约/骨架 | C1（`Irq`）+ C2（`Task`/`TrapInfo` 基线）合入并打接口 tag | O0 重新生成 wrapper；O1 Task/状态/action 骨架 | OS 编译并启动到第一个任务；vtable 非空 |
| S1 内核任务路径 | C2、C3 | O1 完成 | `coroutine_test`/`thread_test` 通过 |
| S2 trap 与 K | C6（K/trap 入口）+ C7（handler） | O2/O3 | 用户 trap、内核 trap、跨 vspace 通过 |
| S3 idle | C9 | O4 | 无任务、时钟唤醒、K 优先通过 |
| S4 接收队列/IPC | C5 + C8（`uschedule` 搬运） | O6 | 同进程回归、跨进程、满队列、无在线任务通过 |
| S5 用户调度器 | C8 | O5 | 用户 spawn/yield/block/trap、SMP 通过 |
| S6 回归 | C10 | O7 全量 OS 测试 | 两边全量通过，打接口/适配版本 tag |

**本轮范围例外**：用户来源 trap、最小用户入口、完整用户调度器和跨进程业务不纳入本周验收；O2/O3 只按内核来源 trap 和当前可用入口验证。该例外不改变上表作为长期同步设计的含义。

同步规则：

1. vsched2 每个正式同步点打接口 tag（如 `sched-api-v0.2`），async-os 计划固定引用该 tag/commit，不跟 `main` 浮动。用户已批准本轮 B-API 使用固定 SHA，但该验证不能记作 S0 通过。
2. 每个同步点至少完成“编译 + 一个垂直场景”，不要求全量测例；接口变更必须有一次真实 OS 验证。
3. 同步点未通过不得把依赖它的功能标记完成，也不能借用未兑现的接口；不依赖该点的设计、测试准备和已批准的开发可继续。接口变更要 bump 版本并重新同步。
4. 两边分别提交、分别评审；不把 OS 代码混入 vsched2 的 C 切片。
5. O0 不是一次性：C6–C9 改变 `Context`/`TrapInfo`/K/idle 入口时，OS 在对应同步点重新生成并校验 wrapper，不沿用旧生成物。

## 接口变更摘要（设计级）

详细表在 B2；这里只列会改变 OS 代码的接口，供 A 阶段评审。

| 接口 | 旧 | 新 | 理由 | 设计 |
|---|---|---|---|---|
| `Task` 状态 | `Blocking`/`Waked` 暴露给调度器 | 只保留 `Ready/Running/Blocked/Exited`；阻塞意图用 `SchedAction` | 删除过渡态，把“检测通知+入队”放进同一临界区 | A2 |
| `Task` 上下文 | `is_coroutine`、`restore_context`、无参 `poll` | `context_type`、`restore_thread_context`/`restore_trap_context`、`poll(cx)` | 用类型代替猜测；K 固定 `Trap` | A2 |
| `Task` 同步 | 无 `set_action`/`state_lock_*` | 增加 `set_action`/`state_lock_acquire`/`state_lock_release` | 状态与 action 必须在同一临界区操作 | A2 |
| `Task` 数据 | 无唤醒数据、IRQ 状态非 `usize` | `set_wake_data(u64)`；IRQ 状态 `usize` | 接收队列写 TCB；共享代码不依赖 `kernel_guard` | A2 |
| `Context` | `into_user` 进 `run_task`；有 `into_user_context` | `into_user` 进 `uschedule` 第 1 步；删除 `into_user_context` | 内核不替用户调度器选任务；K 用 `restore_trap_context` | A5 |
| `TrapInfo` | `new_handler` 动态创建；`handle` 可阻塞 | `register_trap_handler` 由 OS 登记；`handle` 不阻塞，耗时/阻塞/跨 vspace 建子服务任务 | handler 数量固定；避免 trap 队列卡住 | A3 |
| K | 无接口 | `current_shadow_task() -> *mut ()` | OS trap 入口保存到 per-CPU K，不放入 VVAR | A3 |
| 中断 | 共享代码直接用 `kernel_guard` | `Irq` interface；用户态 no-op、内核态架构实现 | 用户/内核需要不同实现 | A1/A3 |
| idle | 无 `register_idle_task`，无 idle 入口 | OS 用调度模块 idle 入口创建并登记 per-CPU idle | 内核无任务时进入 WFI，不再自建等待上下文 | A4 |
| 接收队列 | `wakeup_task` 直接 `push_task`；`push_task_into_process` | VVAR `RECEIVE_QUEUES` 按 pid；跨进程新接口；`push_task_into_process` 删除/限制 | 发送方不能直接改目标就绪队列 | A6 |
| vDSO/vtable | 旧 wrapper 缺 `Irq`/`raw_uschedule`/`register_*` 等 | 从 pin 的 vsched2 重新生成；不手改偏移 | 新增/删除函数会移动所有偏移 | A1 |

## 风险与验证

| 风险 | 影响 | 缓解 |
|---|---|---|
| vsched2 C1+ 代码与文档漂移 | O0 生成出与契约不符的 wrapper | 每次生成记录 commit；对照 `interface.rs`/符号表；只引用接口 tag |
| `vdso_output` 被 gitignore，干净检出无法解析 path 依赖 | 新环境无法构建 | O0 增加 bootstrap（A1 设计）；CI/文档固定命令 |
| 生成仍留在 `vdso/build.rs` | Cargo 先编译 path 依赖，同一轮构建使用旧 wrapper，需要二次构建 | 生成移到独立脚本；`build.rs` 只校验；构建入口先跑脚本 |
| `SMP` 与 `CPU_NUM` 不成对 | vsched2 编译期数组大小与 OS CPU 数不一致 | 未提供 `CPU_NUM` 时取 `SMP`；同时提供时两者相等，否则生成/构建拒绝；Cargo 依赖编译前必须已有该值 |
| 状态锁调用点 | 锁外访问 `state`/`set_state`/`set_action`，或嵌套获取 | A2 规定访问器不加锁、锁不可重入；OS 调用点按 vsched2 Q-076 审计 |
| 提前唤醒 | 丢失唤醒或重复入队 | 调度器 Waker 处理 Running→Yield、Blocked→Ready；OS 等待队列只注册 Waker；S1 测试 |
| handler 内创建子服务任务阻塞 | 任务创建路径的分配器/`sync::Mutex`/队列锁可能换出 handler | Q-012 已决定将创建移出 handler，交给专用服务派发任务/请求队列；handler 只入队并返回；C7 实际接口已核对，A3 已通过评审 |
| K/用户任务混用内核 vtable | 用错恢复路径、覆盖用户状态 | A2/A3 明确内核 vtable 的适用范围；B1 检查调用点 |
| K 未完成时本核不运行用户任务 | 同核单核“服务等待另一用户任务”会形成循环等待 | 本周按现行限制选择测例，不验收单核该场景，也不重修影子任务模型；下一轮迁移另立项 |
| 旧测试二进制误导 | 误以为新路径已覆盖 | A7 明确保留/删除；B4 重建测例 |

## 当前状态

- 当前所在：阶段 C（实施切片），计划 `active`。12/26 O4 方案 B 已接入 OS 主/次核，单/四核协程和线程镜像编译通过。**固定的 `../vsched2` 版本 `6023746` 拒绝初始 Coroutine idle，单核启动在登记处停止，T06/B-RUN 未通过**。待调度器支持后复测登记、WFI、线程等待；此前复现的栈回收断言单独跟踪。见 [B4](../../analysis/os-adaptation/trap-idle/b4-validation.md)。
- 前期进度：A1/A2/A3/A4/A7、B1–B4 和 O0/O1 的 [C0](kernel-task/c0-slices.md) 已通过评审；trap/idle 组的 B1–B4 已 `reviewed`，[C0](trap-idle/c0-slices.md) 已批准，Q-015 已关闭。C8 已解除 K 初始 `Coroutine` 检查，初始化通过 `thread_exit` 进入调度器；C8-04/09/10 的 A2/A3/B/C 设计增量已确认。O2/O3 已实现，内核任务 pid 已对齐为 0，C8 单/四核默认日志协程回归通过。A5/A6 本周只明确内核可见边界，完整用户运行时与 IPC 业务另排。
- O0/O1 已交付：`scripts/gen-vdso.sh`/`scripts/vdso-gen`、wrapper 依赖锁 seed 与只校验的 `vdso/build.rs`；C6 `4f71a0d6` 下生成并核对 53 个导出、8 个 vtable、43 个函数；C7 `5cad8c6` 为 55/8/45，C8 `c3ac7fc` 为 57/8/47，两个 Cargo 根的 helper 来源和 VVAR 页面数一致；`coroutine_test`/`thread_test` 在 1/4 核完成编译。**未执行运行验收**；初始化任务通过 `thread_exit` 进入调度器的路径已存在，但 `Task::thread_stack`/栈交接、handler 和最终 trap 路径仍待实现/验证，详见 [B4](../../analysis/os-adaptation/kernel-task/b4-validation.md)。
- **开工决定（2026-12-20）**：用户批准固定 SHA 作为 B-API、按实施组放行 A/B/C；本周不验收用户来源 trap，最小用户入口由用户负责。K 未完成时本核不运行用户任务作为已知限制，下一轮才讨论影子任务迁移。
- Q-001、Q-002、Q-008、Q-010 已由 vsched2 `884115f`–`bd6acc9` 的 Q-072/Q-075/Q-078/Q-074/Q-073 关闭；Q-004、Q-005、Q-006、Q-011、Q-012 已关闭。Q-012 选择 A3 可选方向 2：创建移出 handler，handler 只投递请求队列，专用内核服务任务创建子服务任务。A1/A2/A3/A4/A7 已按组转为 `decided`；A5/A6 未开始。
- 仍需收敛的有 Q-003（用户 bootstrap）、Q-009（旧测试二进制）和 Q-016（在途子服务与目标进程销毁竞态），见 [问题台账](../../questions.md)。Q-004（状态锁）、Q-011（等待队列/Waker）、Q-015（trap 请求槽/现场写回）、Q-017（纯内核任务登记）和 Q-018（退出接口统一）已关闭。
- Q-013 已决定并由合作者落地：模板为 `dca791d9`、工具链为 `nightly-2026-05-26`、入口为 `scripts/gen-vdso.sh`；vsched2 `4f71a0d6` 的两处 `vdso_helper` 声明和锁文件已同步到 `dca791d9`。O0 已用 `cargo metadata` 核对 `.so` 的 `vdso_wrapper` 和宿主 `libvsched2` 两个 Cargo 根，helper 分别解析为模板本地 path 与固定 git rev，不能把清单一致代替这项核对。Q-014 的内核日志路径已核对，用户映射留给 A5（见 [A1](../../design/os-adaptation/a1-vdso-abi.md#模板配套与待决项)）。O0 已使用批准的 B-API 固定 SHA 生成，但不得记作 S0 通过；正式同步点仍要求接口 tag。
- 现有分析文档（`current-state.md`/`required-changes.md`/`test-plan.md`）是初步材料，基线早于 vsched2 C0；与契约冲突处（如 `trap_entry` 参数、idle 入口）以 [OS 契约](../../../../vsched2/doc/analysis/scheduler-refactor/os-contract.md) 和 A 设计为准，B 文档已按组重新产出。
- 后续 trap/idle 组的 B1–B4 已评审、C0 已批准；C8 B-API 已同步并编译。C8 的实际差异（K 无独立 `thread_stack`、现场独立保存到 K、`into_user`/`alloc_user`、首个 Thread 的 `resume_current_thread`、Coroutine poll 返回必须交还临时 Thread 栈）已写入 A2/A3 和 trap/idle B1–B4/C0，**C8 增量已确认**。O2 的 K 创建/登记、无栈现场保存和 trap 入口分类，以及 O3 的 handler、请求队列、派发任务、子服务任务和 Q-015 写回均已实现并完成 1/4 核编译；内核任务 pid 已对齐为 0，`SMP=1/4` 的 `coroutine_test` 已通过（`SMP=1` 日志确认定时器 trap 委派），`thread_test` 仍受 C9 idle 阻塞，B-RUN 未整体通过。OS 的初始化流已通过 `thread_exit` 进入调度器，主/副核 `thread_exit` 已统一到 `arch_boot`。Q-012/Q-015 已决定请求队列、槽与容量、内部现场写回、多个 handler 共用调度器阻塞队列唤醒和资源耗尽策略。O4 仍等 C9；O5–O6 在各自 A/B/C 输入具备前不进入实现。

## 相关文档

- [跨仓协作协议](sync-protocol.md)
- [vsched2 协作协议（权威）](../../../../vsched2/doc/plans/0003-scheduler-refactor/sync-protocol.md)
- [OS 契约](../../../../vsched2/doc/analysis/scheduler-refactor/os-contract.md)
- [async-os 适配分析](../../analysis/os-adaptation/README.md)
- [A 设计索引](../../design/os-adaptation/README.md)
