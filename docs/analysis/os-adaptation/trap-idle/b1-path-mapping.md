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

> 范围：A3、A4 对应的 trap/K、handler/服务派发和 idle 路径，即 O2/O3/O4。基线：vsched2 B-API C7 `5cad8c6`（无 `sched-api-*` tag），async-os O0/O1 已完成并在 C7 上编译；12/22 已将 B-API 切至 C8 `c3ac7fc`。本文件已按 2026-12-22 用户审阅意见收束，但内容仍按 C7 语义编写，C8-04/09/10 的设计影响尚未写入（见计划当前状态）。C9 的 idle 入口尚未到达；用户来源 trap、A5 用户任务库和 A6 接收队列不在本组。测试映射见 [B4](b4-validation.md)，接口见 [B2](b2-interface-changes.md)，依赖与设计补充项见 [B3](b3-change-inventory.md)。

## 现状与目标

当前 C7 B-API 已提供 `register_shadow_task`、`current_shadow_task`、`register_trap_handler`、`complete_trap` 和同步的 `trap_handler`，但 OS 还没有调用它们。`init_vsched2` 仍只创建 boot task 并调用 `kernel_init_main`（`modules/trampoline/src/vsched2/mod.rs:690-706`），
slow path 仍把 trap 保存到 `current_task`（`modules/trampoline/src/arch/riscv/mod.rs:83-173`），
`TrapInfo::handle` 仍用 `block_on` 执行旧的异步处理（`modules/trampoline/src/vsched2/mod.rs:370-406`）。
普通 trap 在 C7 的 `trap_entry` 中仍被断言拒绝（`vsched2@5cad8c6 src/main_loop.rs:241-249`），因此本组的 O2/O3 只能先到 B-API 编译和静态核对，运行时仍待 C8/R-002。

目标路径是 A3/A4 的路径：

```text
用户态同步 trap ──slow path──> per-CPU K ──raw_trap_entry(0,0)──> trap_entry
                                                                      │
                                                         handler / 服务派发任务 / 子服务

内核态 trap ─────slow path──> 当前内核任务 ──raw_trap_entry(0/1,0)──> trap_entry

无用户任务 ──> C9 选择本 CPU idle ──idle_entry() -> !（C9 未实现）
```

## 路径映射

### P-01 trap 入口分类与 K/当前任务分支

| 项 | 当前 | 目标 |
|---|---|---|
| 用户态同步异常 | `trap_vector_base` → `fast_path_entry`/`slow_path_entry`；slow path 使用 `current_task().set_stack_ctx` 后调用 `raw_trap_entry`（`modules/trampoline/src/arch/riscv/mod.rs:31-57`、`:59-81`、`:83-173`） | 读取保存现场中的 `sstatus.SPP`；用户同步异常取得 K 并保存到 K，再调用 `raw_trap_entry(0,0)`；不改写 `IN_KERNEL` 的更新顺序 |
| 用户态中断 | 没有独立分支 | 仍不支持（A3） |
| 内核态异常 | 同样保存到 `current_task` | 保存到当前内核任务，不写 K；置 `Blocked` 后入 trap 队列 |
| 内核态外部中断 | 保存到 `current_task` | 保存到当前内核任务；是否产生 `task=None` 以 C7/C8 最终实现为准 |
| 系统调用 1024 | fast path 直接 `raw_trap_entry(2,0)`（`:59-81`） | 保持 fast path；不创建 K |

### K-01 per-CPU K 的 TCB、上下文和登记

当前没有 K 或 per-CPU K 存储。可复用的 C7 接口是 `register_shadow_task(cpu_id, task) -> bool` 和 `current_shadow_task() -> *mut ()`。当前固定 C7 `5cad8c6` 的登记实现仍校验任务为内核对象且有 `ContextType::Trap`（`vsched2@5cad8c6 src/shadow.rs:45-65`），并把逻辑空闲状态初始化为 `Running`；合作者已说明本地删除该 context type 检查、尚未上传，本组不为此增加 ContextType 特判。

OS 侧的现有约束：

- `TaskInner` 只有 `utrap_frame`/`StackCtx` 表示，没有 K 角色；`Task::context_type` 在无 `StackCtx` 时返回 `Coroutine`（`modules/trampoline/src/vsched2/mod.rs:108-114`、`modules/taskctx/src/task.rs:198-242`、`:581`、`:853-920`）。这正是 K 初始上下文的要求：K 用空业务 Future 创建普通任务，初始 `Coroutine`，首次 trap 保存后自然成为 `Trap`；A3 I-04 的“保存前没有活动 StackCtx”与该路径一致。
- K 创建后不要求初始状态为 `Running`，只要求不是 `Exited`；`register_shadow_task` 成功后在调度模块中把状态设为 `Running`。K 仍需优先级最低、独立内核栈和与 CPU 同生命周期的存储（A3/A2）。
- 现有 `init_vsched2`/`init_vsched2_secondary` 只创建 boot task（`:690-715`）；没有每 CPU 存储、登记调用或 K 生命周期。

### H-01 handler 创建、登记和运行入口

当前没有 handler 路径，`new_handler` 已由 C7 删除。C7 要求 OS 为每个 CPU 创建并登记一个 handler，登记成功会校验内核任务、初始 `Thread`/`Coroutine`、优先级范围及 `Ready`/`Blocked` 状态，并把它置为 `Blocked`（`vsched2@5cad8c6 src/api.rs:499-533`、`src/trap_handler.rs:44-83`）。

OS 侧必须补上：

- 用现有 Future 创建入口包装同步函数 `async move { libvsched2::api::trap_handler(ptr::null()) }`；`new_ktask` 是异步函数（`modules/executor/src/executor.rs:983-1008`），同步初始化路径可以直接使用本模块的 `block_on` 调用它（`modules/trampoline/src/vsched2/mod.rs:678`）。
- handler 的初始状态、pid、优先级和 IRQ 状态。A3 要求 handler 初始 pid=0、优先级最高、运行在关中断入口；handler 的初始中断状态设为关中断，恢复协程时按其保存的中断状态恢复，不把恢复解释为强制开中断。`TaskInner::new` 当前以名称 `trap_handler` 特判优先级和 IRQ wrapper（`modules/taskctx/src/task.rs:303-351`），实现不能把正确性只建立在名称上。
- handler 的 Arc 生命周期必须延伸到 CPU 下线；登记接口只保存裸指针，OS 不能在中途释放任务（B3 H-01/S-04）。
- C7 `trap_handler` 的实际入口、固定队列归属和完成语义见 A3；当前没有对它的调用点。

### H-02 `TrapInfo::handle` 与委派

当前 `TrapInfo::handle` 仍调用 `block_on(vsched2_trap_handle(...))` 并返回 `0`（`modules/trampoline/src/vsched2/mod.rs:370-406`），`vsched2_trap_handle` 的 syscall、缺页和中断处理都是 async 函数（`:421-538`；`modules/syscall/src/trap.rs:43-57`；`modules/trampoline/src/trap_api.rs:34`）。目标是 handler 内不阻塞：

- `0`：内联处理，handler 发布原任务；
- `1`：请求复制入队，handler 不发布，后续由子服务任务调用 `complete_trap`；
- `-1`：入队前失败，由 C7 按约定处理。

现有 `vsched2_trap_handle` 的入口仍直接使用旧用户任务及其 `utrap_frame`（如 `:449-457`），不能直接放进新 handler；A3 的 K 路径和 A5 的目标用户任务库需要替代这条旧处理路径。当前所有实际 trap 处理函数均为 async；按 12/22 审阅意见，O3 初始版本把所有请求都交给子服务任务，`0` 内联路径保留为接口能力。未来工作：分析当前 syscall 处理流程哪些实际不阻塞；实际不阻塞的保留现有 `block_on` 实现，会阻塞的交给子服务任务（见 B3 后续工作）。

### S-01～S-04 请求队列、服务派发和子服务任务

当前没有 Q-012 的请求队列、派发任务或子服务任务代码。可复用的现有基础设施是：

- `Executor` 的异步内核任务构造 `new_ktask`（`modules/executor/src/executor.rs:983-1008`）和全局进程表 `PID2PC`（`:38-40`）；
- 当前任务启动/入队 API `push_task_into_current` 的实际使用点 `spawn_raw`（`modules/executor/src/api.rs:61-92`）；
- C7 的调度器阻塞队列接口 `alloc_block_queue`、`block`/`block_async`、`wake`（`vsched2@5cad8c6 src/api.rs:870`、`:931-995`）。

目标边界见 A3：全局唯一的固定容量请求队列、一个不绑定 CPU 的派发任务、每个请求创建一个一次性子服务任务。队列槽大小/容量、满队列返回 `-1`、入队后创建失败 panic、释放队列锁后再唤醒、派发任务排空后再阻塞等规则已经由 Q-012 决定。当前没有实现这些结构；O3 的代码点和生命周期问题列在 B3 S-01～S-04。Q-015 已决定保留 `TrapFrame` 副本，只补内部现场写回接口。

### L-01/L-02 idle

C7 已把 `SCHEDULER_WAIT_CONTEXT` 槽置空（`vsched2@5cad8c6 src/api.rs:54`、`:114`），旧等待路径在没有 idle 时会拒绝运行（`src/main_loop.rs:552` 起），但 C7 没有 `idle_entry`/`register_idle_task`（C9 尚未实现）。当前 OS 也没有 idle 创建/登记代码；`init_vsched2` 只创建 boot task。

已有平台背景：主核注册 timer handler（`modules/runtime/src/lib.rs:281-312`），次核经 `platform_init_secondary` → `init_percpu`（`modules/runtime/src/mp.rs:10-30`、`modules/axhal/src/platform/riscv64_qemu_virt/mod.rs:14-23`）初始化本地 timer；`time::init_percpu` 用 `sbi_rt::set_timer(0)` 形成本地初始事件（`modules/axhal/src/platform/riscv64_qemu_virt/time.rs:55-62`）。A4 的 idle 创建、真实 `cpu_id` 读取和每核 timer 验证要等 C9 接口后再补，本轮不能开始 O4。

## 不在本组

- C8 的 `kschedule`/`uschedule` 选择、R-002 栈交接和 K 的完整恢复。
- C9 的 idle 入口/登记实现；O4 只记录路径和阻塞条件。
- A5 的用户任务库、完整用户调度器、用户来源 trap 的运行验收；A6 的接收队列/IPC。
- C10 的初始化/生命周期收尾；本组只补 K/handler/服务派发任务的 OS 初始化落点。

## 评审重点

K 的 context type 不再作为设计阻塞项，但当前 C7 `5cad8c6` 的检查仍使 K 登记不能在此 pin 上通过，需等上游更新；C8 到达后还需先完成 B-API 同步。内联/委派策略已按 12/22 审阅意见决定为当前全部委派，并记录未来 syscall 分类工作；Q-015 的请求槽/写回决定见 B3。下一次实现前的检查见 [B4](b4-validation.md) 和 [C0](../../../plans/0001-scheduler-adaptation/trap-idle/c0-slices.md)。
