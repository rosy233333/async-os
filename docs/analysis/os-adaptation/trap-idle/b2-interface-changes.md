---
status: reviewed
applies_to:
  - modules/trampoline
  - modules/taskctx
  - modules/executor
  - modules/runtime
  - vdso_output
---

# B2：trap/idle 组的接口变化表（O2/O3/O4）

> 目标接口来源是 vsched2 C7 `5cad8c6` 的 `src/interface.rs`、生成 API 和 A3/A4；本文件只列 O2/O3/O4 的 OS 适配影响。C7 的 `new_handler` 删除和 `TrapInfo` vtable 4→3 已在 `9bf783f` 完成，不再重复列为本组新增改动。本文已按 2026-12-22 用户审阅意见收束；C8 B-API 已同步并完成编译，但本文仍是 C7 语义，C8-04/09/10 的差异尚未并入。C9 的 idle 接口尚未到达；用户来源 trap、A5/A6 不在本组。

## 外部接口（vsched2 → OS）

| 项 | 当前 C7 接口 | OS 旧实现/影响 | 目标与理由 |
|---|---|---|---|
| `TrapInfo` vtable | 3 项：`from_task`、`handle`、`dealloc`（`vsched2@5cad8c6 src/interface.rs:153-171`） | OS `TrapInfo` 已在 `modules/trampoline/src/vsched2/mod.rs:370-406` 实现 3 项；`new_handler` 已删除 | 不再动态创建 handler；本组替换 `handle` 语义 |
| `TrapInfo::handle` | `handle(&self, task: Option<*const ()>, is_shadow: bool) -> isize`（`src/interface.rs:166`） | 当前仍 `block_on(vsched2_trap_handle(...))` 并返回 `0`（`modules/trampoline/src/vsched2/mod.rs:383-393`） | `0` 内联成功，handler 发布；`1` 委派后由子服务任务完成；`-1` 入队前失败。O3 初始版本所有现有请求都走 `1`，handler 不得阻塞（A3/Q-012） |
| K 登记/查询 | `register_shadow_task(cpu_id, task) -> bool`、`current_shadow_task() -> *mut ()`（`src/api.rs:468-497`） | OS 没有调用点，没有 K TCB、per-CPU 存储或 trap 分支 | OS 创建/登记 per-CPU K；用户同步 trap 保存到 K。K 以空业务 Future 创建，初始 `Coroutine`，不要求初始 `Running`（登记成功后由调度器设为 `Running`）。当前 C7 `5cad8c6` 的登记实现还校验 `ContextType::Trap`（`src/shadow.rs:45-65`），合作者本地已删除但未上传；OS 不做 context type 特判 |
| handler 登记/入口 | `register_trap_handler(cpu_id, task) -> bool`、`trap_handler(_reserved: *const ())`、`complete_trap(task, is_shadow) -> bool`（`src/api.rs:499-559`） | 当前没有 handler；旧 `new_handler` 已由 B-API 删除 | OS 每 CPU 创建一个 handler，Future 包装同步入口后登记；成功登记后 handler 为 `Blocked`，由 traps 唤醒；子服务任务完成后发布（A3/C7） |
| 调度器阻塞队列 | `alloc_block_queue`, `block`/`block_async`, `wake`（`src/api.rs:870-1001`；生成 wrapper 的 `block_async` 在 `vdso_output/libvsched2/src/api.rs:1330`） | OS 没有内核服务等待使用；普通等待队列仍按 A2 使用 Waker | Q-012 的派发任务使用一个固定的内核阻塞队列，多个 handler 唤醒同一队列；这是 Q-011/A2 的固定服务等待特例，不替换一般等待队列 |
| `TrapItem`/handler 内部 | `TrapItem { trap_info, task, is_shadow }`；handler 从登记 CPU 的队列取条目 | OS 侧看不到队列内部，只实现 `TrapInfo::handle` | `is_shadow` 只来自 C7；OS 不按当前 CPU 猜测 K/用户归属 |
| idle | **C7 不存在** `idle_entry`/`register_idle_task` | 没有 idle；`SCHEDULER_WAIT_CONTEXT` 槽为空（`src/api.rs:54`、`:114`） | 等 C9 提供 `api::idle_entry() -> !` 和 `register_idle_task(cpu_id, task) -> bool` 后再打开 O4；不得用旧等待上下文代替 |

## OS 内部新增/变化的接口

这些不是 vsched2 ABI，不修改生成 wrapper，但会形成新的 OS 内部边界：

| 项 | 旧 | 新/约束 | 理由 |
|---|---|---|---|
| K 的初始上下文 | `Task::context_type` 由 `StackCtx` 推导；无 `StackCtx` 为 `Coroutine`（`modules/trampoline/src/vsched2/mod.rs:108-114`） | K 以空业务 Future 创建普通任务，初始 `Coroutine`；首次 trap 保存到 K 后为 `Trap`。不增加 K 角色或 `context_type` 特判 | 当前 C7 检查需要上游删除；A2/A3 已按“无特判”调整 |
| handler 构造 | 只有旧 `new_handler` 的动态 Future 创建路径，已删除 | OS 在同步初始化中使用 `block_on` 调用异步 `new_ktask`，保留任务引用并登记；handler 初始中断状态设为关中断 | C7 要求初始 `Thread`/`Coroutine` 且状态为 `Ready`/`Blocked`；当前 `new_ktask` 返回的任务为 `Ready`（`modules/executor/src/executor.rs:983-1008`）；`block_on` 在 `modules/trampoline/src/vsched2/mod.rs:678` |
| 请求队列 | 无 | 全局唯一、固定容量、预分配槽；Q-015 决定保留 A3/Q-012 的 `TrapFrame` 副本、`task` 指针和 `is_shadow`，`enqueue` 不分配 | Q-012/Q-015；容量/槽大小按 A3，`CPU_NUM × 256` 槽，当前 RISC-V 328 B/槽 |
| 派发任务 | 无 | 全局一个内核任务，等待固定内核阻塞队列；排空请求后创建一次性子服务任务；不绑定 CPU | Q-012；避免在 handler 内执行任务创建/阻塞路径 |
| 子服务任务 | 无统一的 trap 委派路径 | 按原任务 pid 取得目标 `Executor`，在派发任务中创建并发布；只处理一条请求，完成后调用 `complete_trap(task, is_shadow)` 并退出 | A3/Q-007/Q-012；任务创建路径可能阻塞，不能进入 handler |
| trap frame 写回 | 旧处理函数直接读写被中断任务的 `utrap_frame`/现场（`modules/trampoline/src/vsched2/mod.rs:421-538`） | 目标 handler/子服务任务必须把 syscall/缺页结果写回被中断任务保存的现场，再发布完成；Q-015 决定保留请求槽的 `TrapFrame` 副本，新增内部写回接口，通过任务指针更新权威现场；不能用 `set_stack_ctx` | 请求副本与 C8 恢复的权威 `StackCtx` 不同；`task=None` 的外部中断没有写回目标 |

## 行为语义

- **K 登记**：每 CPU 唯一；登记必须早于该 CPU 的第一个用户 trap。失败要 panic，不能继续启用 trap。
- **K 完成**：只有 handler 的内联成功路径或子服务任务的 `complete_trap` 可以发布；`is_shadow=true` 时只置 `Ready`、不入普通就绪队列。
- **handler**：每 CPU 一个；初始 `Coroutine` 或 `Thread`，不接受初始 `Trap`；优先级合法；登记成功后为 `Blocked`。handler 循环从登记 CPU 的队列取条目，队列空时等待；运行期间不切换 vspace、不创建任务、不调用阻塞锁。
- **handler 的逐条行为**：调用 `TrapInfo::handle(task, is_shadow)`。`0` 表示未委派、handler 发布；`1` 表示请求已交给派发任务，handler 不发布；`-1` 按 C7 约定失败处理。O3 初始版本对现有请求统一走 `1`；未来再按 syscall 是否实际阻塞决定是否保留内联 `block_on`。
- **请求**：handler 只复制请求；队列满在入队前返回 `-1`，不留下半状态；入队成功后请求归队列所有，handler 不再访问。派发任务在创建子服务任务前释放队列锁。
- **子服务任务**：只处理一条请求，不访问 `TrapWaitQueue`；从创建起属于目标 vspace；创建/执行可以阻塞，但不切换 vspace；完成后只发布一次。
- **等待**：派发任务等待内核阻塞队列；多个 handler 可缓存/合并唤醒。派发任务必须在排空队列后重新检查再等待，不能假设一次唤醒对应一个请求。

## 审阅决定

- **K 初始上下文（已决定）**：K 以空业务 Future 创建，初始 `Coroutine`；不要求初始 `Running`，登记成功后由调度器设为 `Running`。当前 C7 `5cad8c6` 的类型检查尚未删除，OS 不做特判，等合作者上传后更新 B-API。
- **H-01（已决定）**：同步初始化使用 `block_on` 调用异步任务创建；handler 初始中断状态为关中断，恢复协程按保存的中断状态，不依赖恢复时强制开中断。
- **内联/委派（已决定）**：O3 初始版本全部返回 `1` 交给子服务任务。未来工作：分析当前 syscall 处理流程哪些实际不阻塞；实际不阻塞的保留现有 `block_on` 实现，会阻塞的交给子服务任务。
- **D-02/Q-015（已决定）**：保留请求槽的 `TrapFrame` 副本（也覆盖 `task=None`），任务指针继续用于目标 pid 和 `complete_trap`；任务存在时通过任务指针定位权威现场，并增加保留栈所有权的内部写回接口，在 `complete_trap` 前更新；不使用 `set_stack_ctx`。

## 受影响模块

| 模块 | 变化 |
|---|---|
| `modules/trampoline/src/arch/riscv/mod.rs` | trap slow path 读取 `SPP`，用户同步异常保存到 K；保持 `IN_KERNEL` 时序和 `raw_trap_entry` 参数 |
| `modules/trampoline/src/vsched2/mod.rs` | `TrapInfo::handle` 改为非阻塞；K/handler/队列/派发任务的初始化与入口 |
| 新增 `modules/trampoline/src/vsched2` 下的服务/队列模块（具体文件名由 B3 实施时确定） | 全局请求队列、派发任务、子服务任务创建和完成 |
| `modules/taskctx/src/task.rs` | K 初始为空业务 Future 的普通任务；新增保留 `StackCtx` 所有权的内部 trap frame 写回访问 |
| `modules/executor/src/executor.rs`、`api.rs` | handler/服务任务的异步创建经既有同步 `block_on` 调用、目标 pid 查找和任务引用生命周期 |
| `modules/trampoline/src/init_api.rs`、`init_vsched2*` | 每 CPU K/handler、全局队列/派发任务、C9 之后的 idle 初始化顺序 |
| `modules/runtime/src/lib.rs`、`mp.rs`、`axhal/.../time.rs` | idle/本地 timer 验证点和初始化顺序；本轮不改 timer 实现 |
| `vdso_output` | C7 已生成；C8/C9 接口到达后按 A1 重新生成，不能沿用旧 wrapper 混用 |

本文件与 [B1](b1-path-mapping.md)、[B3](b3-change-inventory.md)、[B4](b4-validation.md) 一起完成评审；K 登记需等合作者上传删除 `ContextType::Trap` 检查的新版本，且 C8 到达后需要先完成 B-API 同步。
