---
status: decided
applies_to:
  - modules/trampoline/src/arch/riscv
  - modules/trampoline/src/vsched2
  - modules/trampoline/src/init_api.rs
  - modules/taskctx/src/task.rs
  - modules/taskctx/src/arch/riscv/mod.rs
  - modules/executor/src/executor.rs
  - vdso_output
---

# A3：trap 入口、K 与 handler

> 目标设计，不是现状。trap 入口参数、K 的取得、handler 登记和子服务任务语义以 vsched2 的 [OS 契约](../../../../vsched2/doc/analysis/scheduler-refactor/os-contract.md) 和 [trap 设计](../../../../vsched2/doc/design/trap.md) 为准。本文只决定 OS 侧实现。Q-001/Q-002/Q-010 已由 vsched2 `884115f`–`8181e14` 的 Q-072/Q-075/Q-078/Q-073 关闭；Q-012 已按下方可选方向 2 关闭：handler 不创建子服务任务，只把请求交给全局请求队列，由单个专用内核服务任务在 handler 外创建；该任务使用调度器阻塞队列等待多个 handler 的唤醒。A3 已于 2026-12-22 通过组评审并标为 `decided`；C8 已到达并同步，O3 已实现并完成编译，运行仍等 B-RUN。
>
> **依据**：vsched2 设计基线 `merge-18` / `5e50625`；接口补充至 `bd6acc9` / tag `context-and-stack-model`（[Q-072–Q-078](../../../../vsched2/doc/questions.md)；协程/栈语义见 [task-model#任务上下文](../../../../vsched2/doc/design/task-model/design.md#任务上下文)）。其中 [Q-071](../../../../vsched2/doc/questions.md) 在 `5e50625` 将 `TrapWaitQueue` 移出 `Scheduler`，因此本文按 per-CPU 内核私有队列描述 handler，不按 `Scheduler` 成员描述。

> **必读**：先读 [coroutine-model.md](coroutine-model.md)。本项目的协程与一般协程不同（平级上下文、栈所有权转移、函数入口可 async 包装）；按一般协程假设会写错栈和上下文。

> **12/21 C6 核对（历史）**：合作者 `4f71a0d6` 已提供 C6 的 `register_shadow_task`、`current_shadow_task`、`TrapItem { trap_info, task, is_shadow }`、内核私有 K 槽和 `run_shadow_task` 路径，代码见 [C6 记录](https://github.com/lou-xia/vsched2/blob/4f71a0d67b376ff8803f875f16a9b29de98b5f22/doc/plans/0003-scheduler-refactor/c6-shadow-task.md)。当时普通 trap 仍被 C6 门禁拒绝，C7 handler/`complete_trap` 和 C8 选择循环未实现；C6 的栈交接问题 R-002 暂缓到 C8，R-006 也明确不能把 K 局部验证当作 trap 可运行。C6 的 39 项主机测试不覆盖真实硬件保存/恢复。
>
> **12/22 C7 核对**：合作者 main `5cad8c6` 已实现 C7（[C7 记录](https://github.com/lou-xia/vsched2/blob/5cad8c6d29f08d29175dc2ebd86ac00e6cacf356/doc/plans/0003-scheduler-refactor/c7-trap-handler.md)）：`register_trap_handler`、固定 `trap_handler(_reserved)`、`complete_trap`，删除 `new_handler`；`TrapInfo` vtable 从 4 项变为 3 项。C7 记录报告 49 项主机测试、四核编译通过；普通 trap 仍受 C8/R-002 门禁，未打 `sched-api-*` tag。C7 的 `handle_item` 只消费 `handle` 的返回值并在返回后立即 `dealloc`，不要求子服务任务在返回时已经存在；Q-012 的延迟创建方案与该实现兼容。OS B-API 已切换为 C7，1/4 核重生成与编译结果见 [B4](../../analysis/os-adaptation/kernel-task/b4-validation.md)。
>
> **12/22 审阅补充（K 初始上下文）**：K 创建时不要求已经保存 Trap 上下文；按普通内核任务构造空业务 Future，初始 `context_type = Coroutine`，不要求初始状态为 `Running`（只要求未 `Exited`）。`register_shadow_task` 成功后由调度模块把它设为 `Running`。当前已固定 C7 `5cad8c6` 的 `register_shadow_task` 仍检查 `ContextType::Trap`；合作者本地已删除该检查但尚未上传，OS 不为该检查增加 `context_type` 特判，等新提交到达后再更新 B-API。
>
> **12/22 C8 设计同步（已确认）**：C8 `c3ac7fc` 已移除 `register_shadow_task` 的初始 `ContextType::Trap` 检查，改为在真实保存后调用 `begin` 时检查，初始 `Coroutine` 的 K 可登记；普通 trap 门禁已解除，但仍要求该 CPU 的 K 和 handler 已登记。C8-09 的栈和恢复约定已写入本文：
>
> - K 不占独立内核栈。用户 trap 保存时只把完整 `TrapFrame` 独立存入 K，**不调用会取走当前内核栈的 `set_stack_ctx`**；K 的 `StackCtx` 不携带 `kstack`。
> - K 恢复时调度器不读取 `K.thread_stack()`；`run_shadow_task` 以当前内核调度栈为恢复载体，`restore_trap_context()` 复制并消费 K 的现场后返回用户。该调度栈仍归调度器栈池，K 不持有它；不在 `sret` 前释放，下一次用户 trap 才回收。K 现场不复用原预保存帧。
> - 内核任务被 trap 仍使用 `set_stack_ctx` 把原执行栈交给该任务；该路径保留执行栈，不能套用 K 的无栈现场规则。
> - OS 需要两种内部保存路径：内核任务的带栈保存，以及 K 的无栈完整现场保存。现场写回接口必须对两者都保留原栈所有权。

> **12/22 O3 实施同步**：O3 的 handler、全局请求队列、服务派发任务、一次性子服务任务、非阻塞 `TrapInfo::handle` 和 Q-015 现场写回已实现并通过 1/4 核编译。`task=None` 的内核外部中断按用户确认走内核空间（pid=0）。中断源清源按用户 12/22 指示在进入 `trap_entry` 前完成，不留给服务任务：现有定时器路径已在 `slow_path_entry` 中先 disarm，服务任务按普通可中断内核任务运行；外部中断的 PLIC ack 仍是平台 TODO，接入时必须沿用该顺序。内核任务 pid 已对齐为 0，`SMP=1/4` 的 `coroutine_test` 已通过（`SMP=1` 日志确认定时器 trap 委派），`thread_test` 仍受 C9 idle 阻塞，T05/B-RUN 未整体通过，详见 [B4](../../analysis/os-adaptation/trap-idle/b4-validation.md)。

## 问题/目标/非目标

**问题**：当前 OS 把所有 trap 都保存到 `current_task` 的 `StackCtx(CtxType::Interrupt)`，再统一 `raw_trap_entry(1/0, 0)`；没有 per-CPU K，也没有“用户态发生的内核态 trap”和“内核态 trap”的区分。`TrapInfo::handle` 用 `block_on` 阻塞 handler，`new_handler` 在运行期动态创建 handler。目标要求用户 trap 保存到 K、handler 每 CPU 一个且不阻塞、跨 vspace/耗时 trap 交给子服务任务。

**目标**：

- 明确 trap 入口如何用 `sstatus.SPP`/`scause` 分类，并分别保存到 K、当前内核任务或走 `into_kernel` 快速路径；
- 明确 per-CPU K 的 TCB、独立 trap 现场、状态、pid 和获取接口；K 不需要专门的内核栈（C8-09）；
- 明确 OS 需要的任务构造方式（handler 协程/线程；idle 用 async 包装现有协程创建函数）和 handler 的创建/登记；
- 明确 handler 的委派请求、全局请求队列和单个专用内核服务任务的所有权、失败处理和唯一完成方（Q-012）；
- 明确 `TrapInfo::from_task`/`handle`/`dealloc` 的生命周期和子服务任务；
- 明确跨 vspace、跨核完成、内核处理的用户态中断与 `privilege == 1` 用户态中断的边界；
- 把需要 vsched2 补的接口集中列出；对应 Q-072–Q-075 已关闭。

**非目标**：

- 不设计 `kschedule`/`run_shadow_task` 的内部实现（vsched2 C6/C8）；
- 不设计 idle（A4）和用户调度器（A5）；
- 不实现异步系统调用模块；
- 不实现在用户态处理的中断（`privilege == 1`）；在用户态发生、由内核处理的中断不是这个未实现项；
- 不在本文写实施步骤。

**本轮限制**：现行 per-CPU K 设计规定 K 未完成时本核不运行用户任务，K 就绪后优先恢复原现场。因此 handler 和子服务任务不得等待只能由同核用户任务推进的工作；单核“K 等待同核另一用户任务”的场景不在本轮验收，也不在本轮通过影子任务迁移解除。Q-012 已按可选方向 2 决定：创建不在 handler 内进行，由专用内核服务任务/请求队列在 handler 外完成；本限制仍不变。

## 现状（代码锚点）

| 位置 | 事实 |
|---|---|
| `modules/trampoline/src/arch/riscv/mod.rs:31-57` | `trap_vector_base`：交换 `sp/sscratch`，在栈上预留 `TrapFrame`；系统调用号 1024 走 fast path，其余 `SAVE_REGS` 后进 `slow_path_entry` |
| `modules/trampoline/src/arch/riscv/mod.rs:59-81` | fast path 直接 `raw_trap_entry(2, 0)`，不保存用户上下文 |
| `modules/trampoline/src/arch/riscv/mod.rs:83-173` | slow path：`current_task().set_stack_ctx(Box<TrapFrame>, Interrupt)`，再 `raw_trap_entry(1/0, 0)`；没有 K 分支；异常/中断若走到不支持路径会 panic |
| `modules/trampoline/src/vsched2/mod.rs:331-376` | `Context::into_kernel` 在 kernel panic；`into_user` 直接构造 `init_user_context` 并 `user_return`；仍有 `into_user_context` |
| `modules/trampoline/src/vsched2/mod.rs:381-431` | `TrapInfo::from_task` 读 `task.trap_frame()`；`handle` 用 `block_on(vsched2_trap_handle)`；`new_handler` 动态 `KERNEL_EXECUTOR.new_ktask`；`dealloc` 释放 Box |
| `modules/trampoline/src/vsched2/mod.rs:703-719` | `init_vsched2` 只注册 vtable、创建 init stack/task、`kernel_init_main`；没有 K、handler、idle |
| `modules/trampoline/src/init_api.rs:6-19` | 主核 `executor::init` → `init_vsched2`；次核 `executor::init_secondary` → `init_vsched2_secondary` |
| `modules/taskctx/src/task.rs:112-158` | `TaskInner` 没有“内核线程入口”或“K 槽位”构造；`new`/`new_user` 都围绕 Future |
| `modules/taskctx/src/arch/riscv/mod.rs:101-114` | 只有 `init_user_context`；没有内核线程初始上下文 |
| `modules/executor/src/api.rs`、`modules/executor/src/executor.rs` | 纯内核任务用 `new_kernel_task`/`new_kernel_task_init` 构造；进程内任务用 `Executor::new_ktask`；普通函数入口可用 `async move` 包装后传入，不需要新增线程构造器 |
| `modules/executor/src/executor.rs:40` | `PID2PC: BTreeMap<pid, Arc<Executor>>`，可用于按 pid 找目标 vspace |

C6 及之前的 `trap_handler(scheduler)` 仍接收 `Scheduler` 指针；C7 `5cad8c6` 已改为 `trap_handler(_reserved)`，按 handler 任务身份查找注册 CPU 的队列，`register_trap_handler` 不再依赖 `Scheduler`（`TrapWaitQueue` 已移出 `Scheduler`，Q-071/Q-073）。

## 模型

### trap 分类

| 来源 | 判定 | 保存位置 | `raw_trap_entry` 参数 | 后续 |
|---|---|---|---|---|
| 用户态同步异常（syscall、缺页等） | `sstatus.SPP == 0` 且 `scause` 非中断 | per-CPU K | `(0, 0)` | `trap_entry` 置 `CURRENT_TASK=K`、K.pid=U.pid、K `Blocked`，入 trap 队列 |
| 用户态外部/时钟中断 | `SPP == 0` 且 `scause` 为中断 | per-CPU K | `(1, 0)` | 与用户同步异常一样保存到 K；`trap_entry` 将 K `Blocked` 并入 trap 队列，由 handler 处理 |
| 内核态异常 | `SPP == 1` 且非中断 | 当前内核任务 | `(0, 0)` | `trap_entry` 置当前任务 `Blocked`，入 trap 队列 |
| 内核态外部中断 | `SPP == 1` 且为中断 | 当前内核任务 | `(1, 0)` | 入 trap 队列；handler 可处理中断 |
| 用户调度器主动陷入内核 | 系统调用号 1024，fast path | 不保存 | `(2, 0)` | `trap_entry` 直接进 `kschedule`；用户上下文由用户调度器自行保存 |

`SPP` 从已保存的 `TrapFrame.sstatus` 读取（bit 8）；不要用 `raw_trap_entry` 的第二个参数区分用户/内核——两者 trap 后都是 S-mode，必须是 0。用户态/内核态的区分由 `trap_entry` 读取**更新前**的 `IN_KERNEL` 完成，OS 不新增 `from_user` 参数，也不在 trap 入口修改 `IN_KERNEL`。

这里要区分两个“用户态中断”概念：`SPP == 0` 且 `scause` 为中断，表示中断**发生在用户态、由内核处理**，必须走 K 路径；而 `privilege == 1` 表示中断**在用户态处理**，本轮仍不支持，C8 的 `trap_entry` 会断言 `privilege == 0`。

**中断源清源约束**：中断源必须在进入 `trap_entry` 前解除本核的 pending 状态，不能留到服务/子服务任务中，否则服务任务重新开中断时可能立即再次进入同一中断。当前定时器路径在 `slow_path_entry` 调用 `raw_trap_entry` 前通过 `set_oneshot_timer(u64::MAX)` 清 `sip.STIP`，业务 handler 在服务任务中重装下一次 timer；外部中断的 PLIC ack 仍是平台 TODO，接入时必须遵守同一顺序。

**trap 入口有两类独立的栈动作**：

1. **把被中断内核任务的执行栈交给其上下文**：只有内核 trap 执行。用户 trap 不执行这一步，K 不获得 `kstack`；用户 trap 前留在 `current_stack` 的旧调度器栈由 C8 的 `from_user` 分支回收，不能交给 K。
2. **更换 `sscratch` 的预保存栈**：用户 trap 和内核 trap 都执行。C8 的 `prepare_trap_stack` 把本次从 `sscratch` 取到的预保存栈设为当前调度栈，再分配下一条预保存栈写回 `sscratch`。

因此，“内核 trap 原栈不丢失”只指第 1 类动作中的被中断内核任务执行栈；它不表示 `sscratch` 不更换。

### K 的 TCB 与存储

| 项 | 设计 |
|---|---|
| 任务种类 | 不新增 `Shadow` 变体；K 只是逻辑角色：普通内核 `TaskInner` + per-CPU 登记 + 独立 trap 现场。`is_kernel = true`；以空业务 Future 创建时为 `Coroutine`，用户 trap 保存到 K 后为 `Trap` |
| 数量/存储 | 每 CPU 一个；内核私有 per-CPU 数组，不放入 VVAR、不进入就绪/阻塞队列 |
| 内核栈 | **不要求独立内核栈**。用户 trap 保存完整现场时不取走当前内核栈；恢复的载体是当前内核调度栈，用户 sp 由保存现场恢复。该调度栈归调度器，不在 `sret` 前释放，下一次用户 trap 回收（C8-09） |
| 保存现场 | 用 Box 独立保存完整 `TrapFrame`，跨多轮 trap 复用一个槽位；保存时 `StackCtx.kstack` 为空，不复用入口的临时帧 |
| Future | 可以有一个空的业务 Future（占位），不参与 `poll` |
| 状态 | 创建/登记前不要求 `Running`，只要求不为 `Exited`；`register_shadow_task` 成功后由调度模块设为 `Running`（逻辑上“无 K”）；用户 trap 后 `Blocked`；handler 完成 `Ready`；`run_shadow_task` 恢复时 `Running` |
| pid | 用户 trap 时设为被中断用户任务 U 的 pid；恢复后保留最后值或清 0 |
| 优先级 | `LOWEST_PRIORITY`；K 不贡献优先级、不进入就绪队列 |
| 生命周期 | 与 CPU 同生命周期，不调用 `dealloc`；地址空间由 `kschedule` 在 K `Ready` 分支切换 |

### 创建与登记（Q-001，已关闭）

Q-001 已由 vsched2 Q-072（`884115f`）关闭：

- OS 在启动时创建每 CPU K（普通内核 `TaskInner`，不新增 `Shadow` 种类；不分配供现场使用的独立内核栈），调用 `register_shadow_task(cpu_id, task) -> bool` 登记；
- vsched2 校验每 CPU 唯一并保存内核私有指针；`current_shadow_task()` 返回已登记的 K；
- 重复/非法登记返回 `false`；OS 必须检查并 panic（初始化错误）；
- 登记必须早于任何用户 trap；K 生命周期到 CPU 下线，不调用 `dealloc`。

选择理由：与 handler/idle 的“OS 创建、调度器登记”一致；OS 能保存并维护 K 的 TCB 和完整 trap 现场；vsched2 不创建 OS TCB。K 的“影子”语义由 per-CPU 登记和 `current_shadow_task` 表达，不需要代码中的独立种类。C8-09 将现场与内核栈解耦后，K 的恢复不再依赖“OS 设置一条独立内核栈”。

### K 的现场保存与恢复（C8-09）

**保存**：

1. 用户态同步 trap 进入 slow path；OS 读取保存现场的 `SPP`，确认来源为用户态，并用 `current_shadow_task()` 取得本 CPU 的 K；
2. 保存前断言 K 没有旧的未处理现场（前一轮恢复已经消费，或首次 trap 尚未保存）；
3. OS 把完整 `TrapFrame` 复制到 Box，写入 K 的 trap 现场并报告 `context_type = Trap`。**这一步不调用 `set_stack_ctx`**：它不取走当前调度器栈，也不给 K 填写 `kstack`；
4. 调用 `raw_trap_entry(0, 0)`；`trap_entry` 在真实保存后调用 `begin`，校验 K 已经是 `Trap` 并保存 `CURRENT_TASK = U`；
5. 调度器随后以当前内核调度栈为恢复载体；原预保存栈由调度器的栈池管理，不归 K。

**恢复**：

1. handler/子服务任务完成后 K 置 `Ready`；`kschedule` 按 K.pid 切换地址空间；
2. `run_shadow_task` 设置 `CURRENT_TASK = U`、K `Running`；不调用 `K.thread_stack()`，也不要求 K 拥有区别于当前调度栈的内核栈；
3. `K.restore_trap_context()` 在当前内核栈上复制并消费 K 的完整现场，把用户的 sp 从现场恢复并执行 `user_return`；
4. 恢复后 K 不再持有现场；下一轮用户 trap 前重新保存。K 的现场所有权随恢复结束，调度器的当前内核栈继续由栈池管理。

**调度器栈的回收时点**：`run_shadow_task` 不释放当前内核栈，也不在 `sret` 前调用 `dealloc_stack`。该栈留在 `pool.current_stack`；下一次从用户态进入内核时，`prepare_trap_stack(from_user=true)` 在 CPU 已实际离开该栈后释放它。不能在返回前“提前回收”这条栈：OS 的 `TaskStack` 析构会立即 `alloc::alloc::dealloc` 这段栈内存，而当前核还要在这条栈上执行到 `sret`；栈池是 per-CPU，只能排除其它执行流取用，不能排除当前执行流继续使用已释放的内存。内核线程路径的回收点是线程返回包装；K 没有内核恢复后的继续执行点，所以回收点延后到下一次用户 trap。C8 当前实现即按此顺序（见 [C8 `prepare_trap_stack`](https://github.com/lou-xia/vsched2/blob/c3ac7fcf89d73b68a516dbadc6ca8649af09e09d/src/main_loop.rs#L63-L75) 和 [C8 `run_shadow_task`](https://github.com/lou-xia/vsched2/blob/c3ac7fcf89d73b68a516dbadc6ca8649af09e09d/src/main_loop.rs#L482-L495)）。

**与内核 trap 的区别**：内核任务被 trap 时仍通过 `set_stack_ctx` 把原执行栈交给该任务；其恢复走 `run_task` 的 `thread_stack`/恢复路径，原执行栈不会因为切换而丢失。K 不套用这条带栈保存路径。两种路径都必须支持 Q-015 的现场写回，且写回不能改变已有栈所有权。

### 任务构造与协程/线程

async-os 中协程与线程是平级的，且可以互相转化：协程可以被中断并保存中断上下文，也可以调用线程的阻塞/让出接口并保存线程上下文。不能以“协程不能承载 `trap_handler` 的阻塞循环”为理由强制新增线程构造器。

- C7 `5cad8c6` 的 handler 入口 `trap_handler(_reserved)` 是**同步函数**；队列空时由它内部的 `next_or_wait` + `resched` 等待，不使用 `block_async`/`block_poll`，入口直到 CPU 停止才返回；
- async-os 当前只有 Future 创建入口，可用 `async move { trap_handler(core::ptr::null()) }` 包装该同步函数并交给现有协程构造器；C7/C8 接受初始 `Coroutine`，第一次 poll 进入同步循环，队列空时 `resched` 由 OS 保存为 `Thread`，以后恢复的是该函数栈，不重新 poll 同一个 Future（C7-10/C8-10）；
- 上述内层 `resched` 恢复后，由 C8 的 yield/block/park 包装在真实任务栈上调用 `resume_current_thread()` 并恢复该任务保存的 IRQ 状态；OS 的 `restore_thread_context` 不提前开中断；恢复后的同步循环不重新进入 Future poll。若 handler 的同步入口最终返回，poll 正常返回时 OS 应报告 `Coroutine`（见 A2）；
- 创建 handler 的初始化路径是同步函数；用 `executor::new_kernel_task` 创建，登记前显式设置关 IRQ，登记后按保存状态恢复。按 [O1-IRQ](../../plans/0001-scheduler-adaptation/irq-wait.md) 移除名称驱动的 IRQ 包装，不能依赖首次 poll 之后再关中断；派发和一次性子服务默认以开 IRQ 启动；
- 如系统提供线程构造入口，也可以 `Thread` 直接进入同一同步函数；C7 接受 `Thread` 或 `Coroutine`，拒绝初始 `Trap`。不新增线程构造器不是接口前提，而是 async-os 当前入口的约束；
- idle 用 `async move { idle_entry() }` 创建，不要求独立内核栈（A4）；
- 子服务任务按 trap 处理逻辑选择协程或线程；同一套 `TaskInner`/调度入口，不新增 `Shadow` 种类。

### handler

- **创建**：每个 CPU 一个，OS 在启动时创建；C7 `5cad8c6` 的固定入口是同步 `trap_handler(_reserved)`。C7 要求 handler 是内核任务，初始上下文为 `Thread` 或 `Coroutine`、不能是 `Trap`，优先级在合法范围，初始状态为 `Ready` 或 `Blocked`。async-os 当前用现有 Future 创建入口包装该同步入口；`new_handler` 已由 C7 删除（C7-02/C7-10）。
- **登记**：`register_trap_handler(cpu_id, task) -> bool`；拒绝非内核任务、初始 `Trap`、非法优先级、正在运行/退出的任务、重复登记和重复占用 CPU；成功时把任务置为 `Blocked` 并保存登记，之后 OS 不得把它放入就绪队列。登记必须发生在任何 trap 入队前，handler 生命周期到 CPU 下线。
- **运行**：C7 的 handler 循环消费**其登记 CPU 的** `TrapWaitQueue`，队列归属按任务身份查得，不按 handler 运行时所在 CPU 重新绑定；队列空时在内部准备等待并 `resched`，不切换 vspace，不做耗时/阻塞业务。C7 记录要求处理期间保持关中断；运行中的 handler 不修改 pid。
- **简单 trap**：`handle(task, is_shadow)` 返回 `0` 表示未委派、处理成功；C7 在 `handle` 返回后立即 `dealloc` 请求，再由 handler 调用 `complete_trap` 发布原任务。
- **委派**：耗时、可能阻塞或目标 vspace 不同，调用 `TrapInfo::handle(task, is_shadow)`；`handle` 只复制委派请求、放入全局请求队列并返回 `1`，由专用服务派发任务随后创建子服务任务；handler 不唤醒原任务；子服务任务完成后调用 `complete_trap(task, is_shadow)` 发布（Q-002/Q-075/Q-078/Q-012）。
- **当前 O3 委派策略（12/22 审阅）**：在后续分析完成前，所有 trap 请求都交给子服务任务，handler 不内联处理；`0` 路径保留为接口能力。未来工作：分析当前系统 syscall 处理流程哪些实际不会阻塞；实际不阻塞的保留现有 `block_on` 实现，会阻塞的继续交给子服务任务。
- **优先级**：建议 `HIGHEST_PRIORITY`（0），保证 trap 及时处理；它是内核任务，不参与用户进程优先级合并；C7 登记时校验全局优先级范围。
- **pid/vspace**：初始 pid=0；C7 只在 handler 处于 `Blocked` 并唤醒它时把 pid 设置为当前 K 的 vspace；handler 运行中不切换 vspace，也不修改正在运行 handler 的 pid。

### 子服务任务

- 只处理一条 TrapInfo；不访问 `TrapWaitQueue`；不属于 handler 池。
- 从创建起属于目标 vspace；不在任务内切换 vspace；可以在一个 vspace 中创建属于另一个 vspace 的子服务任务。
- 可阻塞/被中断；可以使用内核线程或协程，取决于 trap 处理逻辑是否阻塞。
- 完成后调用 `complete_trap(task, is_shadow)`：K → `Ready`（不入队）；普通内核任务 → `Ready` + 入队；若原任务已 `Exited`，按状态机释放，不重复入队。
- 持有原任务指针和 `is_shadow`；原任务/进程在完成前必须有效（Q-056）。

### 服务派发任务与请求队列（Q-012，已关闭）

Q-012 采用可选方向 2：**不在 handler 内创建子服务任务**。`TrapInfo::handle` 只把委派请求放入全局请求队列；专用的内核服务派发任务在 handler 之外创建一次性子服务任务。

- **服务派发任务**：OS 启动时创建**一个**专用内核任务，不按 CPU 复制，也不绑定 CPU。它不是 handler、K、idle 或子服务任务；循环等待请求队列，取出请求后创建只处理该条 `TrapInfo` 的子服务任务。创建完成后不等待子服务任务运行，继续处理下一请求。
- **请求队列**：全局唯一、固定容量、预分配槽的队列；所有 CPU 的 handler 是生产者，派发任务是消费者。handler 只在槽内保存调度器交给它的 trap 信息副本：OS `TrapInfo` 的负载（当前就是 `TrapFrame`）、`task`（空指针表示 `None`）和 `is_shadow`；不另存目标 vspace 标识，目标 vspace 由原任务的 pid 取得。handler 不分配，不调用任务创建、栈分配、`Executor::memory_set`、`signal_modules`、`PID2PC` 等创建路径，也不 `block_on`。入队使用不换出 handler 的短临界区或原子多生产者队列；不得为入队等待会阻塞的 OS 锁。
- **槽大小与容量**：当前 RISC-V 下 `TrapFrame` 为 312 B，加上 `task` 指针和 `is_shadow` 后按对齐计为 328 B/槽；实现用 `size_of` 和编译期断言，不手写偏移。容量按当前每 CPU trap 队列上限 256 与 `CPU_NUM` 取：SMP=1 为 256 槽（约 82 KiB），SMP=4 为 1024 槽（约 328 KiB）。它覆盖所有 CPU 的 trap 队列同时被取空的最坏单波；后续持续积压仍可能耗尽，资源耗尽 panic 按既定策略接受。

  请求槽的字段形状：

  ```text
  struct DelegatedTrap {
      trap_info: TrapInfo,   // OS 的 TrapInfo 负载；当前为 TrapFrame（312 B）
      task: *const (),       // null 表示 None，来自 TrapItem.task
      is_shadow: bool,
  }
  ```
- **等待与唤醒**：派发任务使用**调度器阻塞队列**等待；OS 在初始化时分配一个内核态的阻塞队列号并保持到关机。所有 CPU 的 handler 把请求放入全局请求队列后，对同一阻塞队列调用调度器唤醒接口；多个 handler 可以同时或重复唤醒同一个派发任务，通知计数会缓存或合并唤醒。handler 在释放请求队列锁之后才调用唤醒；派发任务在释放请求队列锁之后才 `block` 或创建子服务任务，不能在持队列锁时等待调度器锁或执行创建路径。handler 不把唤醒返回 `false` 当作失败；派发任务把每次唤醒只当作“请求队列可能非空”的提示，排空请求队列、确认空后再 `block`，不能假设一次唤醒恰好对应一条请求。缓存通知可能导致一次没有请求的唤醒，派发任务必须重新检查后继续阻塞。
- **执行域**：handler 与派发任务都是内核任务，并在内核态执行、使用内核映射的那一份调度器阻塞队列，不是各用户进程的用户态阻塞队列；阻塞队列号由 OS 初始化时分配。该用法是调度器阻塞 API 的一个固定内核服务等待，不改变 Q-011/[A2](a2-task-state-action.md) 对一般 OS 等待对象使用 Waker 的结论。C7 代码已存在；handler 是否在所有入口都保持内核执行仍属于 C8/B-RUN 联调检查项。
- **所有权与生命周期**：入队成功后请求归队列所有，handler 返回后不再访问；`TrapInfo` 的 Box 仍按本文的生命周期规则释放。请求内容必须自包含，不持有 `TrapInfo` 指针；队列、派发任务和子服务任务对原任务/进程的生命周期保证延续到子服务任务调用 `complete_trap`（I-12/Q-056）。派发任务把请求转交子服务任务后，仅由子服务任务调用一次 `complete_trap`；派发任务不发布、不等待完成。
- **失败**：请求队列满或没有空槽时，`handle` 在转移所有权前返回 `-1`，不留下半入队请求；handler 按契约暂时 panic。入队成功后的子服务任务创建失败由派发任务作为内核错误 panic；接口没有异步失败回执，不能用虚假的 `complete_trap` 代替处理完成。这是已经接受的资源耗尽失败路径，不以阻塞换取等待空间。
- **vspace**：派发任务不切换 vspace；对于带原任务的请求，它从原任务的 pid 取得目标 vspace，通过 OS 内部同步创建路径创建属于目标 vspace 的子服务任务。`task=None` 的内核外部中断没有用户现场，按内核空间（pid=0）处理。handler 不因派发请求切换 vspace。
- **跨仓边界**：本方案不改变 vsched2 的 `TrapInfo::handle` 签名、`0`/`1`/`-1` 返回值或 `complete_trap` 语义；只把 OS 内部创建时机后移到派发任务。C7 `5cad8c6` 的 `handle_item` 在 `handle` 返回后立即 `dealloc` 请求并检查返回值，不检查子服务任务是否已经创建，因此“返回 `1` 时只需保证最终处理、不要求子任务已存在”与当前代码一致。C7/C8 的 trap 运行仍等 OS 的 O2/O3/B-RUN；C7 文档仍用“handle 创建子服务任务”的描述，建议与合作者同步措辞，不影响 ABI。

### 子服务任务的构造（Q-007/Q-012）

Q-007 关于“不设置专门的 vsched2 构造接口、OS 内部按目标 pid 取得 `Executor`/`page_table_token`”的结论保持有效；Q-012 已将创建动作从 `TrapInfo::handle` 移到专用服务派发任务。

- `handle` 仍负责决定内联还是委派；委派时只复制请求并放入全局请求队列。
- 派发任务负责创建只处理本条 `TrapInfo` 的子服务任务；任务创建路径可以阻塞，因此不在 handler 内执行。
- OS 内部按目标 pid 取得 `Executor`、`page_table_token` 和内核任务构造器；这些仍是 OS 内部实现，不进入 vsched2 接口。
- 现有创建路径包含分配器/`sync::Mutex`/队列锁等阻塞点；这些路径只允许在派发任务中发生，不能在 handler 中。
- `handle` 返回 `1` 表示请求已入队并交给派发流程，不表示子服务任务此刻已经创建；子服务任务完成后调用 `complete_trap(task, is_shadow)` 发布（Q-002/Q-075/Q-078）。

### handle 接口变更（新设计语义）

| 项 | 旧 | 新 |
|---|---|---|
| 签名 | `handle(&self, task: Option<*const ()>)` | `handle(task: Option<*const ()>, is_shadow: bool) -> isize` |
| 返回 | `()` | `0` 未委派/处理成功；`1` 已委派且请求已入队；`-1` 失败 |
| 执行 | 内部 `block_on`，handler 等它完成 | 不阻塞；简单 trap 内联；耗时/阻塞/跨 vspace 只复制请求、入队并立即返回，由派发任务创建子服务任务 |
| 唤醒 | `handle` 返回后 handler 无条件唤醒原任务 | `0` 由 handler 唤醒；`1` 由子服务任务 `complete_trap` 发布；`-1` handler 暂时 panic |
| `is_shadow` | 无 | 从 `TrapItem` 传入，子服务任务原样持有并传给 `complete_trap`，用于区分 K 与普通内核任务 |
| TrapInfo 所有权 | handler 在 `handle` 返回后 `dealloc` | `handle` 委派时复制 `TrapFrame`/任务指针/`is_shadow` 到请求槽；请求由队列转交派发任务和子服务任务，不把 `TrapInfo` 指针交给它们；handler 返回后可 `dealloc` |
| 失败 | `block_on` 内 panic/阻塞 | 入队前失败返回 `-1`，由 handler 暂时 panic，不留下半委派状态；入队后的创建失败由派发任务 panic |

OS 侧实现约束：

- `handle` 不能调用 `block_on`、任务创建、分配、栈分配或等待阻塞锁；只能投递预分配请求（见 Q-012）；
- 子服务任务只由派发任务创建；handler 不取得创建路径锁，派发任务可以阻塞；
- 内联条件必须同时满足“不耗时、不阻塞、目标 vspace 相同”；否则返回 `1`；
- 子服务任务持有 `task`/`is_shadow` 后，task 的所有权按 `complete_trap` 约定转移，不能重复发布；
- handler 只根据返回值处理，不自行检查 K 状态或重复唤醒。

### handler 内创建子服务任务的阻塞点（Q-012，已关闭）

Q-012 的背景是：`TrapInfo::handle` 在 handler 内被调用，handler 运行在 IRQ 关闭环境，不能阻塞。当时 OS 的任务创建路径存在以下可能阻塞点：

| 步骤 | 代码锚点 | 阻塞性质 | 说明 |
|---|---|---|---|
| `TaskInner`/`Box`/`Arc` 分配 | `modules/taskctx/src/task.rs:213`、`modules/executor/src/executor.rs:991` | 分配器锁/自旋；可能等待其它 CPU | IRQ 关闭下等待分配器/回收路径 |
| `TaskStack::alloc` | `modules/taskctx/src/kstack.rs:31` | 同上 | 子服务任务需要内核栈 |
| `Executor::memory_set.lock()` | `modules/executor/src/executor.rs:990` | `sync::Mutex::lock` 在 `thread-api` 下可 `wait_until`/`block_current`（`modules/sync/src/mutex.rs:89-120`） | handler 可能被换出，违反“不阻塞” |
| `signal_modules.lock()` | `modules/executor/src/executor.rs:998-1001` | 同上 | 向 task 表插入 signal module |
| `PID2PC`/`TID2TASK` 查找 | `modules/executor/src/executor.rs:40`、`:973` | `sync::Mutex`，同上的等待语义 | 目标 vspace 的 Executor 查找 |
| 就绪队列 `push_task` | vsched2 `block_and_wake`/`Scheduler::push_task` | 队列 SpinMutex 自旋 | 不换出 handler，但可能在 IRQ 关闭下等待其它核 |
| 跨 vspace 页表/token | `Executor` 构造/`page_table_token` | 读取/加锁 | 目标 vspace 创建路径可能加锁 |

结论：**存在真实阻塞点，不能在 handler 内直接创建**。12/21 决定采用可选方向 2：将“创建子服务任务”移出 handler，交给专用的内核服务派发任务/请求队列；handler 只入队并返回。具体模型见上文“服务派发任务与请求队列”，它保留“子服务任务只处理一条 TrapInfo 并调用 `complete_trap`”的现有契约。无等待创建、`try_lock` 降级和写回 vsched2 服务任务创建入口不作为本轮实现方向。

当时列出的可选方向是：

1. 把任务创建改成 handler 内的无等待路径：预取/缓存 `Executor` 引用、避免 `sync::Mutex`、使用无锁分配/预分配 TCB；
2. 将“创建子服务任务”移出 handler，交给专用内核服务任务/请求队列；handler 只入队并返回；
3. 允许 handler 在极短临界区使用 `try_lock`/无等待原语，失败则降级为请求队列；
4. 由 vsched2 提供 `complete_trap` 类似的服务任务创建入口（需契约评审）。

### TrapInfo 生命周期

- `from_task(task)`：从 K 或当前内核任务的 `StackCtx(CtxType::Interrupt)` 复制 `TrapFrame` 到 Box；task 指针只在处理期间有效。
- `handle(task, is_shadow)`：简单情况内联并返回 `0`；委派时把 `TrapFrame`、原任务指针、`is_shadow` 复制到请求槽并交给服务派发任务，**不复用** `self` 的 Box，返回 `1`；入队前失败返回 `-1`。
- `dealloc`：由 vsched2 在每个 `from_task` 实例上调用一次；如果 `handle` 已复制数据，`dealloc` 只释放 Box，不再影响请求、派发任务或子服务任务。
- 不把 `TrapInfo` 指针传给请求队列、派发任务或子服务任务；避免 handler 返回后 vsched2 释放 TrapInfo 导致悬垂。
- **现场写回（Q-015，已决定）**：请求槽保留 `TrapFrame` 副本（同时覆盖 `task=None` 的外部中断），任务指针仍用于目标 pid 和 `complete_trap`。任务存在时，handler/子服务任务通过任务指针定位 K/内核任务保存的权威 `TrapFrame`，并在 `complete_trap` 前用 OS 内部的现场写回接口更新它；该接口必须保留 `StackCtx`/栈所有权，不能调用会换入当前栈的 `set_stack_ctx`。

## 规则与不变量

- **I-01 用户 trap 保存到 K**：`SPP == 0` 的同步异常必须先通过 `current_shadow_task()` 取得 K，把 TrapFrame 存到 K；不能写用户任务 U 的 TCB。
- **I-02 内核 trap 保存到当前任务**：`SPP == 1` 的 trap 保存到 `CURRENT_TASK`；不使用 K。
- **I-03 不新增 `from_user`**：用户/内核区分由 `trap_entry` 读取更新前的 `IN_KERNEL`；OS 不修改 `IN_KERNEL`，第二个参数恒为 0（trap 后 S-mode）。
- **I-04 K 唯一**：每 CPU 一个 K；同一核在 K 未完成时不能产生第二个 K；K 的 `StackCtx` 必须为空才能保存新 trap，否则 panic。
- **I-05 K 不入队**：K 不进入就绪/阻塞队列、不贡献优先级；handler 完成只把 K 置 `Ready`，由 `kschedule` 的 K `Ready` 分支恢复。
- **I-06 handler 固定**：每 CPU 一个，启动时创建/登记，之后不再创建；`new_handler` 删除；handler 不阻塞、不切 vspace。
- **I-06a handler 不创建任务**：`TrapInfo::handle` 不调用任务创建路径，不取得 `Executor::memory_set`/`signal_modules`/`PID2PC` 等创建锁；委派只复制自包含请求入队并返回。
- **I-06b 服务派发任务**：全局共用一个专用内核服务任务，等待全局请求队列并创建子服务任务；它不是 handler，不访问 trap 队列，不调用 `complete_trap`，不等待子服务任务完成。
- **I-07 handler 入口**：handler 消费它登记 CPU 的 trap 队列（按任务身份查找，不按运行时 CPU 重新绑定）；入口不再接收 `Scheduler` 指针，由 `register_trap_handler` 绑定登记（Q-073/C7-03）。
- **I-08 子服务任务**：只处理一条 TrapInfo，不访问 trap 队列，不属于 handler 池；从创建起属于目标 vspace，不在任务内切换 vspace。
- **I-08a 请求队列**：所有 CPU 的 handler 是生产者、同一个派发任务是消费者；请求槽预分配，入队路径不阻塞；队列满在所有权转移前以 `-1` 返回；入队后请求归队列所有，handler 不再访问。派发任务等待调度器阻塞队列，handlers 通过同一队列的唤醒接口通知；一次唤醒不保证恰有一条请求。
- **I-09 完成发布**：内联处理由 handler 唤醒；委派处理由子服务任务调用 `complete_trap(task, is_shadow)` 发布；同一 TrapInfo/任务只发布一次，不重复入队。
- **I-10 跨核**：K 完成先写结果、置 `Ready`，不主动 IPI；目标核由时钟中断唤醒并恢复 K。
- **I-11 用户态中断的边界**：`SPP == 0` 且 `scause` 为中断（在用户态发生、由内核处理）必须像用户同步异常一样保存到 K，并以 `trap_type=1` 进入 `trap_entry`，不得 panic 或误判为内核 trap；`privilege == 1`（在用户态处理）的中断才保持未实现。
- **I-12 生命周期**：TrapInfo 关联的任务/进程在完成前有效；`dealloc` 一次；请求队列、派发任务和子服务任务不持有 TrapInfo 指针；入队后的请求必须由队列/派发任务/子服务任务延续所需的任务和进程生命周期到 `complete_trap`。

## 路径/时序

### 用户态同步 trap

1. 硬件进入 `trap_vector_base`，保存 TrapFrame；
2. `slow_path_entry` 读 `TrapFrame.sstatus.SPP`；`SPP == 0` 且非中断：
3. `current_shadow_task()` 取 K；断言 K 没有旧的未处理现场；
4. 把完整 `TrapFrame` 独立保存到 K，报告 `Interrupt`/`Trap`，但不取走当前内核栈、不填写 `kstack`；不得调用 `set_stack_ctx`；
5. `raw_trap_entry(0, 0)`；
6. `trap_entry` 读更新前 `IN_KERNEL`（false），设置 `CURRENT_TASK=K`、K.pid=U.pid、K `Blocked`，把 K 和 `TrapInfo(is_shadow=true)` 入 trap 队列，进入 `kschedule`；
7. handler 内联处理则完成后 K `Ready`；委派时由子服务任务调用 `complete_trap(K, true)`；
8. `kschedule` 的 K `Ready` 分支切地址空间，`run_shadow_task` 设 `CURRENT_TASK=U`，在当前内核调度栈上调用 `K.restore_trap_context()` 并返回用户；恢复不读取 `K.thread_stack()`。

### 用户态发生、内核处理的中断

1. 硬件进入 `trap_vector_base`，保存 TrapFrame；
2. `slow_path_entry` 读到 `SPP == 0` 且 `scause` 为中断；
3. 与用户同步异常一样，把完整 TrapFrame 独立保存到 K，不取走当前内核栈；
4. `raw_trap_entry(1, 0)`；`trap_type=1` 表示外部中断，`from_user` 仍由更新前的 `IN_KERNEL` 决定；
5. `trap_entry` 创建/取得 K，设置 `CURRENT_TASK=K`、`K.pid=U.pid`、K `Blocked`，把 K 和 `TrapInfo(is_shadow=true)` 入队列，并唤醒 handler；
6. handler/子服务任务处理中断并完成发布，`run_shadow_task` 恢复 K，返回被中断的用户现场。

`privilege == 1` 的用户态处理中断不经过此路径，C8 入口仍拒绝它。

### 内核态 trap

1. `slow_path_entry` 读 `SPP == 1`：
2. `current_task().set_stack_ctx(Box::new(tf.clone()), Interrupt)`；
3. `raw_trap_entry(1/0, 0)`；
4. `trap_entry` 读更新前 `IN_KERNEL`（true），设置当前内核任务 `Blocked`，入 trap 队列，进入 `kschedule`；
5. handler 内联处理则完成后任务 `Ready` + `push_task`（或 `Exited` 释放）；委派时由子服务任务调用 `complete_trap(task, false)`。

### `into_kernel` 快速路径

1. 用户调度器执行系统调用号 1024；
2. `trap_vector_base` 识别 fast path，不保存寄存器上下文；
3. `raw_trap_entry(2, 0)`；
4. `trap_entry` 直接进入 `kschedule`；用户调度器状态由用户运行时自行保存。

### handler

1. 启动时 OS 创建每 CPU handler 并 `register_trap_handler`；同时创建全局请求队列、单个服务派发任务，并分配它等待的调度器阻塞队列号；
2. handler 进入“取 TrapItem”循环；队列空则阻塞；
3. 取到 TrapItem 后判断耗时/阻塞/vspace；
4. `TrapInfo::handle` 返回 `0`：未委派，由 handler 唤醒原任务；
5. 返回 `1`：请求已入队，由服务派发任务创建子服务任务；handler 不唤醒，回到循环；
6. 返回 `-1`：处理失败，handler 暂时 panic。

### 委派请求入队与服务派发

1. handler 调用 `TrapInfo::handle`；需要委派时，`handle` 把快照写入一个预分配请求槽、发布到全局请求队列，并调用调度器阻塞队列的唤醒接口，返回 `1`；
2. handler 不唤醒原任务，立即回到取 TrapItem 的循环；它不等待任务创建，也不等待派发任务；其它 CPU 的 handler 也可以同时向同一队列发布请求并唤醒同一派发任务；
3. 服务派发任务从多个 handler 共用的调度器阻塞队列醒来，排空请求队列；缓存通知可能造成一次没有请求的唤醒，此时重新 `block`。对取到的请求，派发任务在 handler 之外根据原任务的 pid 取得目标 vspace，创建只处理本条 `TrapInfo` 的子服务任务；如果创建路径阻塞，派发任务可以等待，后续请求在队列中排队；
4. 请求转交子服务任务后，派发任务继续取下一请求，不等待子服务任务运行或完成；
5. 子服务任务完成后调用 `complete_trap` 并退出；handler 和派发任务都不再发布该任务。

### 子服务任务完成

1. 子服务任务持有 `TrapFrame` 副本、原任务指针、`is_shadow`；
2. 处理 trap（syscall/缺页/信号等）；
3. 调用 `complete_trap(task, is_shadow)`：`is_shadow` 时 K 只置 `Ready`、不入队；普通内核任务置 `Ready` 并入队；
4. task/参数按本次发布转移所有权，调用后不得再使用或重复调用；
5. 子服务任务退出。

## 接口影响

| 项 | 旧 | 新 | 理由 |
|---|---|---|---|
| `trap_entry` 参数 | 第二个参数表示 trap 后特权级（实际恒 0） | 保持两个参数；`trap_entry` 读更新前 `IN_KERNEL` 分支，分支后置 true | 用户 trap 与内核 trap 的 trap 后特权级相同，不能靠参数区分 |
| 用户 trap 上下文 | 保存到 `current_task`（U） | 保存到 per-CPU K；完整现场独立保存，不取走当前内核栈 | 内核不覆盖用户任务 TCB；C8-09；Q-058 |
| K 获取 | 无 | `current_shadow_task() -> *mut ()` | OS trap 入口需要 K；不放入 VVAR |
| K 创建/登记 | 无 | `register_shadow_task(cpu_id, task) -> bool`；`current_shadow_task()` 返回已登记 K（Q-072） | OS 创建 TCB/现场存储，调度器校验并保存 per-CPU 指针 |
| K 保存/恢复 | 与内核 trap 共用 `set_stack_ctx` 和当前任务栈 | 内核 trap 保持带栈保存；K 使用“仅保存完整 trap 现场、不取栈”的内部路径，恢复在当前调度栈进行 | C8-09：K 不再要求独立 `thread_stack`；两种保存路径不能混用 |
| handler 创建 | `TrapInfo::new_handler` 动态创建 | OS 创建每 CPU handler，`register_trap_handler(cpu_id, task) -> bool` 登记；删除 `new_handler` | handler 数量固定，避免运行期创建 |
| handler 登记 | 无 | `register_trap_handler(cpu_id, task) -> bool`：每 CPU 唯一，校验内核任务、初始 `Thread`/`Coroutine`、优先级范围、初始状态；成功后置 `Blocked` | 不允许运行期创建/重复登记；绑定登记 CPU 的队列（Q-070/C7-01/C7-09/C7-10） |
| handler 入口 | `trap_handler(scheduler)` | 不再接收 `Scheduler` 指针；C7 的 `trap_handler(_reserved)` 按 handler 任务身份查登记 CPU 的队列（Q-073） | `TrapWaitQueue` 已移出 `Scheduler`；handler 迁移不改变队列归属 |
| `TrapInfo::handle` | `handle(&self, task)`，`block_on` | `handle(task, is_shadow) -> isize`：`0` 未委派/handler 唤醒，`1` 请求已入队/派发任务随后创建子服务任务，`-1` 失败/暂时 panic（Q-012/Q-075/Q-078） | handler 不能阻塞；`is_shadow` 区分 K 与普通内核任务；任务创建留在派发任务 |
| `TrapInfo::complete_trap` | 无 | 子服务任务调用 `complete_trap(task, is_shadow) -> bool`；K 只置 `Ready`、不入队，普通内核任务置 `Ready` 并入队；重复/已退出返回 `false`（Q-078） | OS 不直接置 K 状态；发布所有权转移 |
| `TrapInfo::from_task` | 读 `taskctx::Task::trap_frame` | 语义不变；传入 K 或内核任务 | K 是内核任务，不需要特殊分支 |
| `TrapInfo::dealloc` | 释放 Box | 语义不变；`handle` 委派时复制到请求槽，不引用 `self` | 避免 handler 返回后悬垂 |
| trap 现场写回 | 旧处理函数直接读写任务的 `utrap_frame`/`StackCtx` | 请求槽保留 `TrapFrame` 副本；任务存在时在 `complete_trap` 前通过任务指针和内部写回接口更新权威现场，`task=None` 继续用副本 | 请求副本与 C8 恢复的保存现场不同；写回不能使用会换入当前栈的 `set_stack_ctx`，并须保留 K 的无栈/内核任务的带栈所有权（Q-015/C8-09） |
| OS 任务构造 | 只有协程构造 | 现有协程创建函数 + `async move` 包装普通函数入口；不新增线程构造器 | 协程/线程平级；handler/派发任务/子服务任务都适用 async 包装 |
| 子服务任务创建位置 | 由 `TrapInfo::handle` 内部创建 | handler 只复制请求入队；专用服务派发任务创建子服务任务 | 创建路径可能阻塞，不能进入 IRQ 关闭的 handler（Q-012） |
| 服务派发等待 | 无 | OS 创建一个全局派发任务和请求队列，并用调度器阻塞队列等待；多个 handler 唤醒同一阻塞队列 | 多个 handler 可共同通知一个消费者；不新增 vsched2 API（Q-012） |
| 跨 vspace 子服务 | 无 | 由 handler 入队、服务派发任务创建；不新增专门构造接口（Q-007/Q-012） | 子服务从创建起属于目标 vspace；构造在 handler 外完成 |
| `TrapItem.is_shadow` | 无 | vsched2 内部标记 | handler 判断 K 与普通内核任务 |

## 未决 Q 与风险
Q-001/Q-002/Q-007/Q-010/Q-012/Q-015 已关闭。A3 已于 2026-12-22 通过组评审；C8 已到达，O3 已实现并完成编译，以下是实现风险和运行验证边界；内核任务 pid 已对齐为 0，B-RUN 已取得 `coroutine_test` 单/四核结果，线程等待场景仍需 C9 idle，尚未整体通过。

| 风险 | 内容 | 影响 |
|---|---|---|
| 1 | K 的无栈现场保存与内核 trap 的带栈保存混用，或 K 恢复时错误地安装/释放调度栈 | 可能覆盖调度器栈、丢失内核任务原栈或用户现场 |
| 2 | 子服务任务与 TrapInfo/原任务生命周期不一致 | 悬垂指针/重复唤醒 |
| 3 | `privilege == 1` 的用户态处理中断未实现 | 若硬件/入口把它当普通 trap，可能误走 K；C8 的 `privilege == 0` 断言必须保留 |
| 4 | `complete_trap` 所有权/重复调用：子服务任务发布后继续使用 task 指针或重复发布 | 悬垂/重复入队；按契约“发布后不得使用”并加测试 |
| 5 | 全局请求队列容量、单个派发任务阻塞，以及多个 handler 共用调度器阻塞队列的唤醒竞态 | 队列满导致 handler `-1` panic；派发任务长期阻塞会积压请求；缓存/合并通知可能产生无请求的唤醒；C7/C8 接口已存在，仍需 B-RUN 做内核阻塞队列执行域和多核压力验证 |

## 验证
| 测试 | 场景 | 期望 |
|---|---|---|
| 用户 syscall | 用户任务 `ecall` | 上下文在 K；K 现场独立且不带 `kstack`；K.pid=U.pid；handler 处理；`run_shadow_task` 在当前调度栈恢复并返回用户 |
| 用户缺页 | 用户缺页 | K 保存；子服务任务处理；不写 U 的 TCB |
| 内核异常 | 内核任务 trap | 保存到当前内核任务；不使用 K |
| 用户中断 | `SPP=0` + 中断（用户态发生、内核处理） | 保存到 K，传 `trap_type=1`；handler 处理；不 panic、不误判为内核 trap |
| K 复用 | 连续两次用户 trap | 第二次前上一轮完整现场已消费；无嵌套 K；K 不留下专属栈 |
| K 无栈保存 | 用户 trap 保存后与恢复前检查 | K 的 `context_type` 为 `Trap` 且没有 `kstack`；OS 未调用 `set_stack_ctx`；调度器不调用 `K.thread_stack()`；内核 trap 的原执行栈仍保留；两类 trap 的 `sscratch` 预保存栈均更换；K 恢复所用调度栈在下一次用户 trap 回收 |
| handler 数量与登记 | 启动后检查及非法登记注入 | 每 CPU 一个；重复登记、非法优先级、非内核任务、初始 `Trap` 均失败且无副作用；`new_handler` 不存在 |
| 服务派发任务数量 | 启动和代码检查 | 全局一个；不按 CPU 复制，不绑定 CPU；请求队列只有一个消费者 |
| handler 委派 | 委派 trap，任务创建路径可能阻塞 | handler 只复制并入队，不进入任务创建路径、不等待创建锁、不换出；派发任务创建子服务任务 |
| 请求槽与容量 | 编译期检查及启动检查 | 槽含 `TrapInfo` 负载、`task`、`is_shadow`；当前 RISC-V 为 328 B；容量按 `CPU_NUM` 和 trap 队列上限计算并核对内存数字 |
| 请求队列/派发任务 | 多个 CPU 的 handler 同时委派、队列满、创建路径长时间阻塞 | handler 不等待；已入队请求不丢失；满队列在入队前返回 `-1`，无半状态；入队后的创建失败 panic；派发任务恢复后逐条创建 |
| 阻塞队列唤醒 | 多个 handler 同时或重复唤醒同一派发任务 | 唤醒被缓存或合并，不丢失；派发任务排空请求队列后才 `block`，偶发无请求唤醒后重新阻塞；不重复创建子任务 |
| handle 返回语义 | 简单/委派/失败 | 0：handler 唤醒；1：请求入队、handler 不唤醒、派发任务创建、子服务任务 `complete_trap`；-1：handler 暂时 panic |
| complete_trap | K/普通内核任务/重复调用 | K 只置 Ready 不入队；普通内核任务入队；重复/已退出返回 false |
| 子服务 | 耗时/阻塞/跨 vspace | 只处理一条 TrapInfo；不访问队列；完成后唤醒一次 |
| handler 协程让权 | 队列空时 `resched`，请求到达后恢复 | 恢复原线程栈和同步循环；不重新 poll 在途 Future；OS 不提前开中断 |
| 跨核 K | handler 在其它核完成 | 先写结果/Ready；不主动 IPI；目标核时钟中断恢复 |
| 生命周期 | 处理期间任务退出/进程销毁；handler 返回后队列仍有请求 | TrapInfo/任务/进程引用有效；`dealloc` 一次；请求自包含且不引用 TrapInfo |

## 相关文档
- [设计索引](README.md)
- [协程模型差异（必读）](coroutine-model.md)
- [A1：vDSO 生成与 vtable ABI](a1-vdso-abi.md)
- [A2：Task、状态与 action](a2-task-state-action.md)
- [A4：idle](a4-idle.md)
- [0001 调度器适配计划](../../plans/0001-scheduler-adaptation/README.md)
- [OS 契约](../../../../vsched2/doc/analysis/scheduler-refactor/os-contract.md)
- [vsched2 trap 设计](../../../../vsched2/doc/design/trap.md)
- [vsched2 内核影子任务](../../../../vsched2/doc/design/kernel-shadow-task.md)
- [问题台账](../../questions.md)
