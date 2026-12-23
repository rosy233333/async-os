---
status: decided
applies_to:
  - modules/trampoline/src/vsched2
  - modules/trampoline/src/init_api.rs
  - modules/taskctx/src/task.rs
  - modules/taskctx/src/kstack.rs
  - modules/executor/src/executor.rs
---

# A4：idle

> 目标设计，不是现状。idle 的归属、入口和选择规则以 vsched2 的 [OS 契约](../../../../vsched2/doc/analysis/scheduler-refactor/os-contract.md)、[同步、中断与 idle](../../../../vsched2/doc/design/concurrency-and-idle.md) 和 [C9 切片](../../../../vsched2/doc/plans/0003-scheduler-refactor/c0-slices.md) 为准。Q-008 已由 vsched2 Q-074 关闭：入口为 `api::idle_entry() -> !`。
>
> **依据**：vsched2 设计基线 `merge-18` / `5e50625`；接口补充至 `bd6acc9` / tag `context-and-stack-model`（[Q-072–Q-078](../../../../vsched2/doc/questions.md)；协程/栈语义见 [task-model#任务上下文](../../../../vsched2/doc/design/task-model/design.md#任务上下文)）。其中 [Q-071](../../../../vsched2/doc/questions.md) 在 `5e50625` 将 `TrapWaitQueue` 移出 `Scheduler`；Q-063/Q-069 确定 idle 由 OS 创建/登记、只在内核设置；Q-074 确定 idle 入口。

> **必读**：先读 [coroutine-model.md](coroutine-model.md)。本项目的协程与一般协程不同（平级上下文、栈所有权转移、函数入口可 async 包装）；按一般协程假设会写错栈和上下文。
>
> **12/22 C7 核对**：C7 `5cad8c6` 已删除 `TrapInfo::new_handler`，并把 `kernel_init_main/secondary` 的 `SCHEDULER_WAIT_CONTEXT` 槽设为空；C9 登记 idle 之前旧等待路径明确拒绝运行。A4 的目标不变，C9 尚未实现，O4 未开始。
>
> **12/22 C8 同步**：C8 `c3ac7fc` 已实现 `raw_kschedule`/`raw_uschedule`、栈池交接与普通 trap 入口；OS 初始化任务通过 `thread_exit` 进入调度器，但没有 K/handler/idle。C9 的 idle 入口仍未提供，A4/O4 仍未开始。
>
> **评审**：A4 已于 2026-12-22 通过组评审并标为 `decided`；C9 idle 入口仍未实现，本文是 O4 的实施输入。

## 问题/目标/非目标

**问题**：当前 OS 没有 idle 任务。C6 及之前 vsched2 用 `SCHEDULER_WAIT_CONTEXT` 作为“没有可运行任务时”的上下文容器，并在 `kernel_init_main/secondary` 里通过 `new_handler` 动态创建它；C7 已删除该工厂，但旧等待槽在 C9 idle 接入前为空且旧等待路径被拒绝。目标删除等待上下文，改由 OS 创建、调度器管理的 per-CPU idle 任务在无工作时执行 `wfi`。如果没有 idle，最后一个任务阻塞后 CPU 要么忙等，要么在错误的内核栈上进入 WFI。

**目标**：

- 明确每 CPU idle 的创建者、逻辑角色、栈管理、pid、优先级和登记接口；
- 明确 idle 入口（vsched2 `api::idle_entry() -> !`，内含 `wfi` 循环）及进入方式；
- 明确 idle 只在内核设置、不进就绪/阻塞队列、不贡献优先级；
- 明确无任务、K `Ready`、用户调度器空、idle 被中断时的选择与恢复路径；
- 明确 `SCHEDULER_WAIT_CONTEXT` 删除后 OS 不再创建等待上下文；
- 明确主核/次核的初始化顺序和时钟中断唤醒约定。

**非目标**：

- 不设计调度器的 `kschedule`/`uschedule` 内部实现（vsched2 C8/C9）；
- 不为用户进程创建 idle（Q-069 已关闭：只在内核设置）；
- 不实现 CPU 热插拔/离线；
- 不设计在用户态处理的中断（`privilege == 1`）；
- 不在本文写实施步骤。

## 现状（代码锚点）

| 位置 | 事实 |
|---|---|
| `../vsched2/src/api.rs:46-49`、`:90-94` | C6 及之前在 `kernel_init_main/secondary` 用 `TrapInfoVirtImpl::new_handler(null)` 创建 `SCHEDULER_WAIT_CONTEXT`；C7 `5cad8c6` 删除 `new_handler` 并把槽设为空，目标仍是在 C9 用 idle 替代 |
| `../vsched2/src/main_loop.rs:441-449` | 旧实现用 `SCHEDULER_WAIT_CONTEXT` + `IS_SLEEPING` 等待可运行任务；C7 之后旧等待路径在没有 idle 时拒绝运行 |
| `modules/trampoline/src/vsched2/mod.rs:703-719` | `init_vsched2` 只创建 init stack/task，没有 idle 任务或 `register_idle_task` |
| `modules/trampoline/src/vsched2/mod.rs:721-729` | 次核只创建 init stack/task，没有 per-CPU idle |
| `modules/taskctx/src/task.rs:212-297` | `TaskInner::new`/`new_user` 都围绕 Future；没有 idle/kthread 构造 |
| `modules/taskctx/src/kstack.rs:20-52` | `TaskStack::new_init`/`alloc` 可分配栈（idle 不必须使用） |
| `modules/runtime/src/lib.rs:281-314`、`modules/runtime/src/mp.rs:18`、`modules/axhal/src/platform/riscv64_qemu_virt/time.rs:55-62` | 主核 `init_interrupt` 注册一次 timer handler；每个核的 `platform_init_secondary` 调 `time::init_percpu`，用 `sbi_rt::set_timer(0)` 作为本地初始事件（SBI 在 stime 已过期时置 pending）；handler 的 `update_timer` 用 per-CPU deadline 重新设置。SBI timer 按 hart 设置，不是广播；需在 SMP=4 上验证每个核都能从 WFI 被本地时钟唤醒 |
| `modules/trampoline/src/init_api.rs:6-19` | 主核/次核初始化顺序；idle 必须在开中断前登记 |
| `vdso_output/libvsched2/src/api.rs:6-32` | 旧 `VdsoVTable` 没有 `register_idle_task`，也没有 idle 入口 |

## 模型

### idle 任务

| 项 | 设计 |
|---|---|
| 种类 | 不新增 `Idle` 变体；idle 是逻辑角色，由 per-CPU 登记表达；`is_kernel = true` |
| 数量/归属 | 每 CPU 一个；只在内核设置，用户进程不创建 idle |
| pid | 0（内核进程） |
| 栈 | **不要求独立内核栈**；以协程创建（`async move { idle_entry() }`），创建时无栈、复用调度器栈；被 trap 时保存的 Trap 上下文持有当前栈 |
| 入口 | `api::idle_entry() -> !`（`pub extern "C"`，内含 `wfi` 循环；vsched2 Q-074） |
| 上下文类型 | async-os 用 Future 入口包装时初始 `Coroutine`；若有同步入口则 `Thread`；被中断后 `Trap`；调用线程 API 后 `Thread` |
| 优先级 | `LOWEST_PRIORITY`；idle 不进入就绪队列、不贡献最高优先级 |
| 状态 | 运行时 `Running`；被中断时入口置 `Ready` 但不入队；下次被选中时恢复 |
| 生命周期 | 与 CPU 同生命周期；不退出、不 `dealloc` |

### idle 的上下文与栈

idle 不要求独立内核栈。按[任务上下文](../../../../vsched2/doc/design/task-model/design.md#任务上下文)和 [coroutine-model.md](coroutine-model.md)：

- async-os 只有 Future 创建入口，因此把 `idle_entry() -> !` 包进 `async move { idle_entry() }`，初始上下文为 `Coroutine`；如果系统使用同步入口创建，则初始上下文为 `Thread`（task-model 的默认）；两者都不持有独立栈，运行时使用调度器空栈；
- idle 被中断时保存为 `Trap` 上下文，栈所有权按“调度器 → 当前任务 → 上下文”转移给该上下文；只有“不活动空”的栈可回栈池，恢复前调度器不得复用/回收该栈；
- 因此不会与调度器栈或 K 的栈争用，也不需要为 idle 分配独立内核栈；
- 旧实现“用 init_task 作为等待上下文会覆盖栈/上下文”的问题，来自把 init 任务的栈当作等待上下文；协程化后由上下文所有权规则解决；
- 契约差异：vsched2 `os-contract.md` 仍把 idle 写成“同步入口，初始 `Thread`”；async-os 只有 Future 入口，按 task-model 的 async 包装特例得到 `Coroutine`。两者都不要求独立栈；建议 vsched2 在契约中注明 async-os 的包装情况。

### 登记与选择

- OS 在启动时为每个 CPU 创建 idle 任务，调用 `register_idle_task(cpu_id, task) -> bool` 交给调度器；调度器保存 per-CPU 指针。
- 登记发生在**任何 trap 入队前**、开中断前；主核在 `kernel_init_main` 之后，次核在 `kernel_init_secondary` 之后。
- 重复登记/非法 cpu 返回 `false`；OS 必须检查并 panic（初始化错误）。
- 调度器选择顺序：K `Ready` 优先；K `Blocked` 时只选内核任务，没有则选本 CPU idle；K `Running`（无 K）时正常比较内核/用户优先级，没有可运行任务时选 idle。
- 用户调度器在接收队列和就绪队列都取不到任务时 `into_kernel`，由 `kschedule` 选 idle；不在用户态直接运行内核 idle。
- idle 不进入就绪/阻塞队列；`trap_entry` 对 idle 的 `Ready` 不放入就绪队列；idle 不参与 `push_prev_task` 的普通入队。

### idle 入口

入口是 `api::idle_entry() -> !`（`pub extern "C"`，vsched2 Q-074），内部是：

```text
loop {
    wfi
}
```

- 入口不返回；不允许在 idle 入口里选择任务、修改状态或访问用户数据。
- 进入 idle 前，调度器已确认没有可运行工作；入口本身不重复检查。
- 中断唤醒后，硬件进入 trap 入口；若仍无工作，调度器恢复 idle 的 trap 上下文，从 `wfi` 继续。
- 入口运行时必须开中断；否则 `wfi` 无法被时钟中断唤醒。

### 被中断的 idle

- idle 被中断时，`trap_entry` 参数 1 + 更新前 `IN_KERNEL == true`：把 idle 状态置 `Ready`，记录 TrapInfo，但**不放入就绪队列**，也不把 idle 放进 `TrapItem.task`（`TrapItem.task = None`，`is_shadow = false`）。
- 中断处理完成后，kschedule 若没有更高优先级的内核任务，重新选择本 CPU 的 idle；`run_task` 看到 idle 的 `context_type = Trap`，用 `restore_trap_context()` 恢复被打断的 `wfi`。
- idle 的 trap 上下文保存在 idle 自己的 TCB，不保存到 K；K 的上下文和 idle 的 Trap 上下文持有的栈互不覆盖。
- 在用户态处理的中断（`privilege == 1`）仍未实现；idle 不承担该路径。用户态发生、由内核处理的中断由 K 路径处理，不属于 idle。

### 无任务与时钟唤醒

- 没有就绪任务、接收队列也为空时，kschedule 选 idle；不主动 IPI。
- 其它核完成任务/写入接收队列后，不通知 idle 核；目标核由下一次时钟中断唤醒，重新检查 K、内核任务、接收队列和用户进程。
- 最后一次检查与 `wfi` 之间到达的通知不能丢失：依赖时钟中断和内存序，具体顺序由 vsched2 C9 和平台实现；OS 只保证 idle 入口在开中断下执行、栈/映射有效。

## 规则与不变量

- **I-01 只在内核**：每 CPU 一个内核 idle；用户进程/每进程每 CPU 不创建 idle。
- **I-02 OS 创建、调度器选择**：OS 用调度模块的 idle 入口创建 `Task` 并 `register_idle_task`；调度器保存/选择，不自行创建 idle。
- **I-03 不入队**：idle 不进入就绪/阻塞队列，不参与优先级比较，不进入 `TrapItem.task`。
- **I-04 选择顺序**：K `Ready` 优先；K `Blocked` 只选内核任务；无内核任务/无用户任务才选 idle。
- **I-05 栈所有权**：idle 不要求独立内核栈；协程创建时复用调度器栈，被 trap 保存时当前栈所有权转移给 Trap 上下文；运行 idle 不清空/覆盖 K 的上下文。
- **I-06 中断保存自身**：idle 的活动上下文保存在 idle 的 TCB（`StackCtx(Interrupt)`）；不写 K。
- **I-07 开中断 WFI**：idle 入口在开中断下执行 `wfi`；IRQ state 初始为“开中断”，由 `run_task` 恢复。
- **I-08 不退出**：idle 不调用退出/阻塞/让权 API；不参与 `dealloc`。
- **I-09 删除等待上下文**：OS 不再创建 `SCHEDULER_WAIT_CONTEXT`；`new_handler` 删除后没有等待上下文任务。
- **I-10 初始化顺序**：主核/次核都在开中断前完成 idle 创建和登记；未登记就进入调度视为初始化错误。
- **I-11 CPU 归属**：`register_idle_task(cpu_id, task)` 绑定该 CPU；idle 不应迁移到其它 CPU；如果 OS 有 CPU 亲和性，设置 `cpu_set`。
- **I-12 无 IPI**：idle 的唤醒依赖时钟中断；不要求发送方主动 IPI。

## 路径/时序

### OS 与调度器的分工

| 路径/时序 | OS | 调度器 |
|---|---|---|
| 主核初始化 | 创建 idle（协程 + `idle_entry`）、设置 pid/优先级/IRQ、`register_idle_task(cpu_id, idle)`；创建/登记 handler/K；开中断 | `kernel_init_main`；后续 `kschedule`/`run_task` |
| 次核初始化 | 创建 idle 并登记；创建/登记 handler/K；开中断 | `kernel_init_secondary`；后续 `kschedule`/`run_task` |
| 进入 idle | 无 | `kschedule` 选择、`run_task` 切换、`poll`/`idle_entry` 执行 `wfi` |
| idle 被中断 | 第 1 步：trap 入口保存 idle 的 `StackCtx(Interrupt)` | `trap_entry` 状态/入队、handler、`kschedule`、`run_task` 恢复 |
| 用户调度器空 | 用户运行时（A5）执行 `into_kernel` | `trap_entry(2,0)`、`kschedule` 选 idle |

“OS 实现”只包括创建、登记、平台 timer 初始化、trap 入口保存和开中断；调度器的选择/切换/恢复不在 OS 文档里重复实现。

### 主核初始化

1. `[OS]` `executor::init`（`vdso::init`、vtable）→ `[OS]` `init_vsched2` → `[调度器]` `kernel_init_main`；
2. `[OS]` 读取实际 `cpu_id = axhal::cpu::this_cpu_id()`（**不能假定主核为 0**），用不自动发布的纯内核构造入口 `executor::new_kernel_task` 传入 `async move { idle_entry() }`；不要求独立内核栈，且不登记 `signal_modules`；
3. `[OS]` 设置 pid=0、优先级 `LOWEST_PRIORITY`、IRQ state 为开中断；不新增 `Idle` 种类；
4. `[OS]` `register_idle_task(cpu_id, idle)`；失败则 panic；
5. `[OS]` 创建/登记 handler、K（A3）后，再开中断。

### 次核初始化

1. `[OS]` `executor::init_secondary` → `[OS]` `init_vsched2_secondary` → `[调度器]` `kernel_init_secondary`；
2. `[OS]` 读取本核实际 `cpu_id`，创建 idle 并 `register_idle_task(cpu_id, idle)`；
3. `[OS]` 创建/登记本 CPU handler、K（A3）；
4. `[OS]` 开中断。

### 进入 idle

1. `[调度器]` `kschedule` 没有 K `Ready`、没有可运行内核任务/用户进程；
2. `[调度器]` 取本 CPU idle；
3. `[调度器]` `run_task` 按 `Coroutine` 路径设置 `CURRENT_TASK=idle`、状态 `Running`、恢复 IRQ；协程运行在调度器栈；
4. `[调度器]` `poll` 进入 `async move { idle_entry() }`；
5. `[调度器]` 入口 `wfi`。

### idle 被中断

1. `[OS]` 硬件 trap 入口把上下文保存到 idle 的 `StackCtx(Interrupt)`；
2. `[调度器]` `trap_entry`：idle 状态 `Ready`，不放入就绪队列，`TrapItem.task = None`；
3. `[调度器]` handler 处理外部中断（若有）；
4. `[调度器]` `kschedule` 没有更高优先级任务 → 选 idle；
5. `[调度器]` `run_task` 看到 `Trap` → `restore_trap_context()` → 回到 `wfi`。

### 用户调度器空

1. `[用户运行时]` `uschedule` 接收队列/就绪队列都空；
2. `[用户运行时→调度器]` `into_kernel` → `trap_entry(2, 0)` → `kschedule`；
3. `[调度器]` `kschedule` 选 idle；用户进程不创建自己的 idle。

## 接口影响

| 项 | 旧 | 新 | 理由 |
|---|---|---|---|
| `SCHEDULER_WAIT_CONTEXT` | vsched2 初始化时用 `new_handler` 创建；OS 不管理 | 删除；OS 创建 per-CPU idle | 等待上下文会覆盖 init 栈/上下文；idle 用协程上下文和栈所有权规则 |
| idle 创建 | 无 | OS 用 `executor::new_kernel_task` 包装 `async move { idle_entry() }`；不要求独立内核栈 | async-os 初始 `Coroutine`；不登记 `signal_modules`/`TID2TASK`；栈所有权随 trap 转移 |
| idle 登记 | 无 | `register_idle_task(cpu_id, task) -> bool` | 调度器保存 per-CPU 指针；只在内核设置 |
| idle 入口 | 无 | `api::idle_entry() -> !`（`pub extern "C"`，内含 `wfi` 循环；Q-074） | 入口逻辑属于调度模块；OS 不重复实现 |
| `Task` 种类 | 无 `Idle` | 不新增 `Idle` 变体；idle 是逻辑角色，由 `register_idle_task` 的 per-CPU 登记表达；`is_kernel=true`、pid=0、priority 最低 | 与 K 一样不依赖代码种类 |
| 任务构造 | 只有协程构造 | 不新增线程构造器；普通函数入口包进 `async` 后交给 `executor::new_kernel_task` | 纯内核任务不登记进程信息；K/boot 用 `new_kernel_task_init` |
| trap 对 idle | 普通内核任务处理 | idle `Ready` 不入队、`TrapItem.task=None` | 避免 idle 进入就绪队列/被当作普通任务唤醒 |
| 初始化顺序 | 只创建 init task | 主/次核在开中断前创建并登记 idle | 避免第一次无任务时没有 idle |

## 风险

Q-008 已关闭，本节没有未决 Q；以下是实现风险。

| 风险 | 内容 | 影响 |
|---|---|---|
| 1 | idle 入口在关中断下进入 WFI | CPU 永久睡眠；必须由 `run_task` 恢复 IRQ state |
| 2 | idle 迁移到其它 CPU | per-CPU 指针/栈错配；需要亲和性或调度器保证 |
| 3 | 最后一次检查与 WFI 之间到达通知 | 依赖时钟中断；测试需要覆盖“刚进入 WFI 就来工作” |
| 4 | idle 上下文持有的栈在恢复前被回收/复用 | 唤醒后 trap 无法恢复；必须遵守栈所有权规则 |
| 5 | 误在用户进程创建 idle | 与 Q-069 冲突；初始化路径要断言只在内核 |
| 6 | 次核/部分核的 timer 未被 arm、未收到本地时钟中断，或在 handler 注册前触发 | idle 在 WFI 中无法被唤醒或启动 panic；需 SMP=4 验证并确认注册顺序 |

## 验证

| 测试 | 场景 | 期望 |
|---|---|---|
| 主核 idle 登记 | 启动后检查 | 每 CPU 一个 pid=0 idle；`register_idle_task(cpu_id, ...)` 使用实际 cpu_id，不假定 0；重复登记失败 |
| 时钟中断每核 | `SMP=4`，每核 idle WFI；其它核完成任务/写接收队列 | 每个核都能被本地 timer 中断唤醒，不能只依赖主核时钟 |
| 次核 idle | `SMP=4` 启动 | 每个 CPU 独立 idle/栈；不共享 |
| 无任务 | 所有任务阻塞 | kschedule 选 idle；进入 WFI；不忙等 |
| 时钟唤醒 | idle 中时钟中断 | 唤醒后重新检查工作；无工作时回到 WFI |
| K 优先 | K `Ready` + 无就绪任务 | 先恢复 K，不进入 idle |
| 用户调度器空 | `uschedule` 无本进程任务 | `into_kernel`；内核选 idle；用户态不运行 idle |
| idle 中断 | idle 运行中外部中断 | 上下文保存到 idle TCB；`TrapItem.task=None`；不进入就绪队列 |
| 栈所有权 | K 与 idle 交替 | K 的栈不被 idle 覆盖；idle 的 Trap 上下文持有当前栈直到恢复 |
| 删除等待上下文 | 启动/代码检查 | 不再创建 `SCHEDULER_WAIT_CONTEXT`；`new_handler` 不存在 |

## 相关文档

- [设计索引](README.md)
- [协程模型差异（必读）](coroutine-model.md)
- [A1：vDSO 生成与 vtable ABI](a1-vdso-abi.md)
- [A2：Task、状态与 action](a2-task-state-action.md)
- [A3：trap 入口、K 与 handler](a3-trap-k-handler.md)
- [0001 调度器适配计划](../../plans/0001-scheduler-adaptation/README.md)
- [OS 契约](../../../../vsched2/doc/analysis/scheduler-refactor/os-contract.md)
- [vsched2 同步、中断与 idle](../../../../vsched2/doc/design/concurrency-and-idle.md)
- [vsched2 C9 切片](../../../../vsched2/doc/plans/0003-scheduler-refactor/c0-slices.md)
- [问题台账](../../questions.md)
