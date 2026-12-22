---
status: reviewed
applies_to:
  - modules/trampoline/src/arch/riscv
  - modules/trampoline/src/vsched2
  - modules/trampoline/src/init_api.rs
  - modules/taskctx/src/task.rs
  - modules/executor/src/executor.rs
  - modules/executor/src/api.rs
  - modules/runtime/src/lib.rs
  - modules/runtime/src/mp.rs
  - modules/axhal/src/platform/riscv64_qemu_virt
  - modules/axhal/src/arch/riscv
  - vdso_output
---

# B1：trap/idle 组的路径映射（O2/O3/O4）

> 范围：A3、A4 对应的 trap/K、handler/服务派发和 idle 路径，即 O2/O3/O4。基线：vsched2 B-API C8 `c3ac7fc`（无 `sched-api-*` tag），async-os O0/O1 已完成并在 C8 上编译；旧 C7 `5cad8c6` 记录只作历史。本文已按 2026-12-22 用户审阅意见收束，并补入 C8-04/09/10 对 K 现场、线程恢复和协程返回的影响（C8 增量已确认）。O2/O3 已实现并完成编译，内核任务 pid 已对齐为 0；`SMP=1/4` 的 `coroutine_test` 已通过（`SMP=1` 日志确认定时器 trap 委派），`thread_test` 仍受 C9 idle 阻塞，T05/B-RUN 未整体通过，详见 [B4](b4-validation.md)。C9 的 idle 入口尚未到达；用户来源 trap 的运行验收、A5 用户任务库和 A6 接收队列不在本组。测试映射见 [B4](b4-validation.md)，接口见 [B2](b2-interface-changes.md)，依赖与设计补充项见 [B3](b3-change-inventory.md)。

## 现状与目标

以下记录的是 O2/O3 实施前的基线：C8 B-API 已提供 `register_shadow_task`、`current_shadow_task`、`register_trap_handler`、`complete_trap` 和同步的 `trap_handler`，当时 OS 还没有调用它们；`init_vsched2` 只创建 boot task 并调用 `kernel_init_main`，slow path 只把 trap 保存到 `current_task`，`TrapInfo::handle` 用 `block_on` 执行旧的异步处理。O2 已补上 K、无栈现场和 trap 分类，O3 已补上 handler、请求队列、派发任务和子服务任务。C8 的 `trap_entry` 已解除普通 trap 的临时门禁，但仍要求本 CPU 的 K 和 handler 已登记（`vsched2@c3ac7fc src/main_loop.rs:83-120`）。

目标路径是 A3/A4 的路径：

```text
用户态 trap（同步异常或中断） ──slow path──> per-CPU K ──raw_trap_entry(0/1,0)──> trap_entry
                                                                      │
                                                         handler / 服务派发任务 / 子服务

内核态 trap ─────slow path──> 当前内核任务 ──raw_trap_entry(0/1,0)──> trap_entry

无用户任务 ──> C9 选择本 CPU idle ──idle_entry() -> !（C9 未实现）
```

## 路径映射

### P-01 trap 入口分类与 K/当前任务分支

| 项 | 当前 | 目标 |
|---|---|---|
| 用户态同步异常 | `trap_vector_base` → `fast_path_entry`/`slow_path_entry`；slow path 使用 `current_task().set_stack_ctx` 后调用 `raw_trap_entry`（`modules/trampoline/src/arch/riscv/mod.rs:31-57`、`:59-81`、`:83-173`） | 读取保存现场中的 `sstatus.SPP`；用户同步异常取得 K，把完整现场独立保存到 K（不取走当前内核栈、不填 `kstack`），再调用 `raw_trap_entry(0,0)`；不改写 `IN_KERNEL` 的更新顺序 |
| 用户态发生、内核处理的中断 | 没有独立分支 | `SPP == 0` 且 `scause` 为中断；同样保存完整现场到 K，再调用 `raw_trap_entry(1,0)`；不 panic、不误判为内核 trap |
| 在用户态处理的中断（`privilege == 1`） | 未实现 | 保持未实现；C8 `trap_entry` 的 `privilege == 0` 断言必须保留 |
| 内核态异常 | 同样保存到 `current_task` | 保存到当前内核任务，不写 K；仍用 `set_stack_ctx` 保留其原执行栈；置 `Blocked` 后入 trap 队列 |
| 内核态外部中断 | 保存到 `current_task` | 保存到当前内核任务；是否产生 `task=None` 以 C7/C8 最终实现为准 |
| 系统调用 1024 | fast path 直接 `raw_trap_entry(2,0)`（`:59-81`） | 保持 fast path；不创建 K |

用户和内核两条路径都会在 C8 `trap_entry` 中更换 `sscratch` 的预保存栈；用户路径的差别是旧调度器栈不交给 K，内核路径则把被中断内核任务的原执行栈留在其上下文中。下面的 P-01 只描述 OS 保存分支，`sscratch` 更换由 C8 的 `prepare_trap_stack` 统一完成。

### K-01 per-CPU K 的 TCB、上下文和登记

当前没有 K 或 per-CPU K 存储。可复用的 C8 接口是 `register_shadow_task(cpu_id, task) -> bool` 和 `current_shadow_task() -> *mut ()`。C8 已移除登记时对 `ContextType::Trap` 的初始检查，改为在真实保存后调用 `begin` 时检查；登记会把逻辑空闲状态设为 `Running`（`vsched2@c3ac7fc src/shadow.rs:36-80`）。OS 不需要为 K 增加 context type 特判。

OS 侧的现有约束：

- `TaskInner` 只有 `utrap_frame`/`StackCtx` 表示，没有 K 角色；`Task::context_type` 在无 `StackCtx` 时返回 `Coroutine`（`modules/trampoline/src/vsched2/mod.rs:108-114`、`modules/taskctx/src/task.rs:198-242`、`:581`、`:853-920`）。这正是 K 初始上下文的要求：K 用空业务 Future 创建普通任务，初始 `Coroutine`，首次 trap 保存完整现场后自然成为 `Trap`；A3 的“保存前没有活动现场”与该路径一致。
- K 创建后不要求初始状态为 `Running`，只要求不是 `Exited`；`register_shadow_task` 成功后在调度模块中把状态设为 `Running`。K 仍需优先级最低和与 CPU 同生命周期的存储，但按 C8-09 **不要求独立内核栈**（A3/A2）。
- 现有 `init_vsched2`/`init_vsched2_secondary` 只创建 boot task（`:690-715`）；没有每 CPU 存储、登记调用或 K 生命周期。

### K-02 K 的现场保存与恢复（C8-09）

| 项 | 当前 | 目标 |
|---|---|---|
| 用户 trap 保存 | 所有 trap 都用 `current_task().set_stack_ctx` 保存，取走当前内核栈 | 用户同步 trap 只把完整 `TrapFrame` 独立存入 K；不调用会取栈的 `set_stack_ctx`，`kstack` 为空 |
| K 恢复 | C7 文档曾按“调度器安装 K 栈”描述 | C8 的 `run_shadow_task` 不读取 `K.thread_stack()`，以当前内核调度栈为载体；OS 的 `restore_trap_context` 消费 K 的完整现场并返回用户。该栈仍归调度器，不在 `sret` 前释放，下一次用户 trap 回收 |
| 内核 trap | 与用户 trap 共用带栈保存 | 仍用 `set_stack_ctx` 保留原执行栈，不与 K 混用保存路径 |
| 现场所有权 | Q-015 保留请求副本并补内部写回 | 写回对 K 保留无栈现场，对内核任务保留带栈现场；恢复只消费一次，不在 poll/处理过程中提前释放 |

### H-01 handler 创建、登记和运行入口

O2/O3 实施前没有 handler 路径，`new_handler` 已由 C7 删除；O3 已创建并登记每 CPU handler。C7/C8 要求 OS 为每个 CPU 创建一个 handler，登记成功会校验内核任务、初始 `Thread`/`Coroutine`、优先级范围及 `Ready`/`Blocked` 状态，并把它置为 `Blocked`（C8 的 `src/api.rs`、`src/trap_handler.rs`）。

OS 侧必须补上：

- 用现有 Future 创建入口包装同步函数 `async move { libvsched2::api::trap_handler(ptr::null()) }`；`new_ktask` 是异步函数（`modules/executor/src/executor.rs:983-1008`），同步初始化路径可以直接使用本模块的 `block_on` 调用它（`modules/trampoline/src/vsched2/mod.rs:678`）。
- handler 的初始状态、pid、优先级和 IRQ 状态。A3 要求 handler 初始 pid=0、优先级最高、运行在关中断入口；handler 的初始中断状态设为关中断，恢复协程时按其保存的中断状态恢复，不把恢复解释为强制开中断。`TaskInner::new` 当前以名称 `trap_handler` 特判优先级和 IRQ wrapper（`modules/taskctx/src/task.rs:303-351`），实现不能把正确性只建立在名称上。
- handler 初始为 `Coroutine`，队列空时 `resched` 后由 C8 的返回包装恢复 IRQ；恢复线程上下文不能提前开中断，不能重新 poll 在途 Future（C8-10/A2）。
- handler 的 Arc 生命周期必须延伸到 CPU 下线；登记接口只保存裸指针，OS 不能在中途释放任务（B3 H-01/S-04）。
- C7/C8 `trap_handler` 的实际入口、固定队列归属和完成语义见 A3；当前没有对它的调用点。

### H-02 `TrapInfo::handle` 与委派

O3 实施前 `TrapInfo::handle` 仍调用 `block_on(vsched2_trap_handle(...))` 并返回 `0`；`vsched2_trap_handle` 的 syscall、缺页和中断处理都是 async 函数。现在 `handle` 只把请求复制入队并返回 `1`（队列满返回 `-1`），旧 `vsched2_trap_handle` 已删除。目标是 handler 内不阻塞：

- `0`：内联处理，handler 发布原任务；
- `1`：请求复制入队，handler 不发布，后续由子服务任务调用 `complete_trap`；
- `-1`：入队前失败，由 C7/C8 按约定处理。

旧入口直接使用旧用户任务及其 `utrap_frame`，不能直接放进新 handler；O3 已把处理逻辑移到子服务任务并改为对保存现场副本处理，A3 的 K 路径和 A5 的目标用户任务库仍负责最终用户任务语义。当前所有实际 trap 处理函数均为 async；按 12/22 审阅意见，O3 初始版本把所有请求都交给子服务任务，`0` 内联路径保留为接口能力。未来工作：分析当前 syscall 处理流程哪些实际不阻塞；实际不阻塞的保留现有 `block_on` 实现，会阻塞的交给子服务任务（见 B3 后续工作）。

### S-01～S-04 请求队列、服务派发和子服务任务

O3 实施前没有 Q-012 的请求队列、派发任务或子服务任务代码；O3 已按本节的边界实现这些结构。可复用的现有基础设施是：

- `Executor` 的异步内核任务构造 `new_ktask`（`modules/executor/src/executor.rs:983-1008`）和全局进程表 `PID2PC`（`:38-40`）；
- 当前任务启动/入队 API `push_task_into_current` 的实际使用点 `spawn_raw`（`modules/executor/src/api.rs:61-92`）；
- C7/C8 的调度器阻塞队列接口 `alloc_block_queue`、`block`/`block_async`、`wake`（`vsched2@c3ac7fc src/api.rs`）。

目标边界见 A3：全局唯一的固定容量请求队列、一个不绑定 CPU 的派发任务、每个请求创建一个一次性子服务任务。队列槽大小/容量、满队列返回 `-1`、入队后创建失败 panic、释放队列锁后再唤醒、派发任务排空后再阻塞等规则已经由 Q-012 决定。O3 已实现这些结构；当前状态、静态核对和 B-RUN 阻塞见 [B3](b3-change-inventory.md) 与 [B4](b4-validation.md)。Q-015 已决定保留 `TrapFrame` 副本，只补内部现场写回接口。

### T-01 线程恢复与协程返回（C8-04/C8-10）

| 项 | 当前 | 目标 |
|---|---|---|
| Thread 恢复 | `restore_thread_from_stack_ctx` 消费 Thread 现场，`set_stack_ctx` 已把 `kstack` 交出 | 恢复保持关中断；yield/block/park 包装及未来初始 Thread 的启动包装在真实任务栈上调用 `resume_current_thread()`；栈对象只由调度器栈池持有 |
| 协程内 `resched` | OS 已能恢复原 Future；C8 调整栈交接 | 恢复原在途 poll；线程上下文恢复后要求 `context_type` 回到 `Coroutine`，C8 在 poll 返回后检查；活动栈仍归调度器，OS 不自行释放 |
| 当前任务种类 | OS 直接创建的任务都从 Future 开始 | O2/O3 的 K、handler、派发/子服务任务都从 `Coroutine` 开始；若后续新增初始 Thread，启动包装必须调用 `resume_current_thread()` |

本项主要是保存/返回契约和验证项，不新增 vsched2 ABI；A2 给出 OS 侧的完整规则。`poll` 返回后控制流直接回到 C8 调度循环；OS 不在 `poll` 返回后执行栈回收，只须不提前释放活动栈。O2/O3 不得为了“线程化”把 handler 或 K 改成初始 `Thread` 而跳过该包装。

### L-01/L-02 idle

C7/C8 已把 `SCHEDULER_WAIT_CONTEXT` 槽置空（C8 `src/api.rs` 中相应槽为空），旧等待路径在没有 idle 时会拒绝运行，但 C7/C8 都没有 `idle_entry`/`register_idle_task`（C9 尚未实现）。当前 OS 也没有 idle 创建/登记代码；`init_vsched2` 已创建 K、handler 和派发任务，但尚未创建 idle。

已有平台背景：主核注册 timer handler（`modules/runtime/src/lib.rs:281-312`），次核经 `platform_init_secondary` → `init_percpu`（`modules/runtime/src/mp.rs:10-30`、`modules/axhal/src/platform/riscv64_qemu_virt/mod.rs:14-23`）初始化本地 timer；`time::init_percpu` 用 `sbi_rt::set_timer(0)` 形成本地初始事件（`modules/axhal/src/platform/riscv64_qemu_virt/time.rs:55-62`）。A4 的 idle 创建、真实 `cpu_id` 读取和每核 timer 验证要等 C9 接口后再补，本轮不能开始 O4。

## 不在本组

- vsched2 内部的 `kschedule`/`uschedule` 选择算法、用户栈池和线程栈池实现；本组负责 OS 侧 K 的完整现场保存/恢复和线程/协程返回契约。
- C9 的 idle 入口/登记实现；O4 只记录路径和阻塞条件。
- A5 的用户任务库、完整用户调度器、用户来源 trap 的运行验收；A6 的接收队列/IPC。
- C10 的初始化/生命周期收尾；本组只补 K/handler/服务派发任务的 OS 初始化落点。

## 评审重点

K 的初始 `Coroutine` 登记已由 C8 解除阻塞；O2/O3 已按 [C0](../../../plans/0001-scheduler-adaptation/trap-idle/c0-slices.md) 实现并完成编译，内核任务 pid 已对齐为 0，`coroutine_test` 已做单/四核运行验证；剩余 B-RUN 重点是需要 C9 idle 的线程等待场景和多核 trap 证据。内联/委派策略已按 12/22 审阅意见决定为当前全部委派，并记录未来 syscall 分类工作；Q-015 的请求槽/写回决定见 B3。验证状态见 [B4](b4-validation.md)。
