---
status: draft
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

> 目标设计，不是现状。trap 入口参数、K 的取得、handler 登记和子服务任务语义以 vsched2 的 [OS 契约](../../../../vsched2/doc/analysis/scheduler-refactor/os-contract.md) 和 [trap 设计](../../../../vsched2/doc/design/trap.md) 为准。本文只决定 OS 侧实现。Q-001/Q-002/Q-010 已由 vsched2 `884115f`–`8181e14` 的 Q-072/Q-075/Q-078/Q-073 关闭；子服务任务构造路径的阻塞点升级为 Q-012（P0），A3 保持 `draft`。
>
> **依据**：vsched2 设计基线 `merge-18` / `5e50625`；接口补充至 `bd6acc9` / tag `context-and-stack-model`（[Q-072–Q-078](../../../../vsched2/doc/questions.md)；协程/栈语义见 [task-model#任务上下文](../../../../vsched2/doc/design/task-model/design.md#任务上下文)）。其中 [Q-071](../../../../vsched2/doc/questions.md) 在 `5e50625` 将 `TrapWaitQueue` 移出 `Scheduler`，因此本文按 per-CPU 内核私有队列描述 handler，不按 `Scheduler` 成员描述。

> **必读**：先读 [coroutine-model.md](coroutine-model.md)。本项目的协程与一般协程不同（平级上下文、栈所有权转移、函数入口可 async 包装）；按一般协程假设会写错栈和上下文。

> **12/21 C6 核对**：合作者 `4f71a0d6` 已提供 C6 的 `register_shadow_task`、`current_shadow_task`、`TrapItem { trap_info, task, is_shadow }`、内核私有 K 槽和 `run_shadow_task` 路径，代码见 [C6 记录](https://github.com/lou-xia/vsched2/blob/4f71a0d67b376ff8803f875f16a9b29de98b5f22/doc/plans/0003-scheduler-refactor/c6-shadow-task.md)。普通 trap 仍被 C6 门禁拒绝，C7 handler/`complete_trap` 和 C8 选择循环未实现；C6 的栈交接问题 R-002 暂缓到 C8，R-006 也明确不能把 K 局部验证当作 trap 可运行。C6 的 39 项主机测试不覆盖真实硬件保存/恢复。A3 仍为 draft，Q-012 仍未关闭。

## 问题/目标/非目标

**问题**：当前 OS 把所有 trap 都保存到 `current_task` 的 `StackCtx(CtxType::Interrupt)`，再统一 `raw_trap_entry(1/0, 0)`；没有 per-CPU K，也没有“用户态发生的内核态 trap”和“内核态 trap”的区分。`TrapInfo::handle` 用 `block_on` 阻塞 handler，`new_handler` 在运行期动态创建 handler。目标要求用户 trap 保存到 K、handler 每 CPU 一个且不阻塞、跨 vspace/耗时 trap 交给子服务任务。

**目标**：

- 明确 trap 入口如何用 `sstatus.SPP`/`scause` 分类，并分别保存到 K、当前内核任务或走 `into_kernel` 快速路径；
- 明确 per-CPU K 的 TCB、内核栈、状态、pid 和获取接口；
- 明确 OS 需要的任务构造方式（handler 协程/线程；idle 用 async 包装现有协程创建函数）和 handler 的创建/登记；
- 明确 `TrapInfo::from_task`/`handle`/`dealloc` 的生命周期和子服务任务；
- 明确跨 vspace、跨核完成、用户态中断的边界；
- 把需要 vsched2 补的接口集中列出；对应 Q-072–Q-075 已关闭。

**非目标**：

- 不设计 `kschedule`/`run_shadow_task` 的内部实现（vsched2 C6/C8）；
- 不设计 idle（A4）和用户调度器（A5）；
- 不实现异步系统调用模块；
- 不实现 `privilege == 1` 的用户态中断；
- 不在本文写实施步骤。

**本轮限制**：现行 per-CPU K 设计规定 K 未完成时本核不运行用户任务，K 就绪后优先恢复原现场。因此 handler 和子服务任务不得等待只能由同核用户任务推进的工作；单核“K 等待同核另一用户任务”的场景不在本轮验收，也不在本轮通过影子任务迁移解除。Q-012（handler 内创建子服务任务是否阻塞）是独立问题，仍须在 O3 前决定。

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
| `modules/executor/src/executor.rs:983-1033` | `new_ktask`/`new_ktask_init` 接收 Future；普通函数入口可用 `async move` 包装后传入，不需要新增线程构造器 |
| `modules/executor/src/executor.rs:40` | `PID2PC: BTreeMap<pid, Arc<Executor>>`，可用于按 pid 找目标 vspace |

当前 vsched2 代码里的 `trap_handler(scheduler)` 仍接收 `Scheduler` 指针；目标把 `TrapWaitQueue` 移出 `Scheduler`（Q-071），入口不再接收 `Scheduler` 指针，C7 用 `register_trap_handler` 绑定当前 CPU 的队列（Q-073）。

## 模型

### trap 分类

| 来源 | 判定 | 保存位置 | `raw_trap_entry` 参数 | 后续 |
|---|---|---|---|---|
| 用户态同步异常（syscall、缺页等） | `sstatus.SPP == 0` 且 `scause` 非中断 | per-CPU K | `(0, 0)` | `trap_entry` 置 `CURRENT_TASK=K`、K.pid=U.pid、K `Blocked`，入 trap 队列 |
| 用户态外部/时钟中断 | `SPP == 0` 且 `scause` 为中断 | 暂不支持 | — | panic 或屏蔽用户态中断；不能当成 K 路径 |
| 内核态异常 | `SPP == 1` 且非中断 | 当前内核任务 | `(0, 0)` | `trap_entry` 置当前任务 `Blocked`，入 trap 队列 |
| 内核态外部中断 | `SPP == 1` 且为中断 | 当前内核任务 | `(1, 0)` | 入 trap 队列；handler 可处理中断 |
| 用户调度器主动陷入内核 | 系统调用号 1024，fast path | 不保存 | `(2, 0)` | `trap_entry` 直接进 `kschedule`；用户上下文由用户调度器自行保存 |

`SPP` 从已保存的 `TrapFrame.sstatus` 读取（bit 8）；不要用 `raw_trap_entry` 的第二个参数区分用户/内核——两者 trap 后都是 S-mode，必须是 0。用户态/内核态的区分由 `trap_entry` 读取**更新前**的 `IN_KERNEL` 完成，OS 不新增 `from_user` 参数，也不在 trap 入口修改 `IN_KERNEL`。

### K 的 TCB 与存储

| 项 | 设计 |
|---|---|
| 任务种类 | 不新增 `Shadow` 变体；K 只是逻辑角色：普通内核 `TaskInner` + per-CPU 登记 + 独立内核栈。`is_kernel = true`；有 `StackCtx` 时 `context_type = Trap` |
| 数量/存储 | 每 CPU 一个；内核私有 per-CPU 数组，不放入 VVAR、不进入就绪/阻塞队列 |
| 内核栈 | 独立内核栈，跨多轮 trap 复用；不覆盖调度器栈和 idle 的 Trap 上下文持有的栈 |
| Future | 不需要业务 Future；用占位 Future 或专用的“无 Future”构造，不参与 `poll` |
| 状态 | 初始 `Running`（逻辑上“无 K”）；用户 trap 后 `Blocked`；handler 完成 `Ready`；`run_shadow_task` 恢复时 `Running` |
| pid | 用户 trap 时设为被中断用户任务 U 的 pid；恢复后保留最后值或清 0 |
| 优先级 | `LOWEST_PRIORITY`；K 不贡献优先级、不进入就绪队列 |
| 生命周期 | 与 CPU 同生命周期，不调用 `dealloc`；地址空间由 `kschedule` 在 K `Ready` 分支切换 |

### 创建与登记（Q-001，已关闭）

Q-001 已由 vsched2 Q-072（`884115f`）关闭：

- OS 在启动时创建每 CPU K（普通内核 `TaskInner`，不新增 `Shadow` 种类，独立内核栈），调用 `register_shadow_task(cpu_id, task) -> bool` 登记；
- vsched2 校验每 CPU 唯一并保存内核私有指针；`current_shadow_task()` 返回已登记的 K；
- 重复/非法登记返回 `false`；OS 必须检查并 panic（初始化错误）；
- 登记必须早于任何用户 trap；K 生命周期到 CPU 下线，不调用 `dealloc`。

选择理由：与 handler/idle 的“OS 创建、调度器登记”一致；OS 能设置内核栈；vsched2 不创建 OS TCB。K 的“影子”语义由 per-CPU 登记和 `current_shadow_task` 表达，不需要代码中的独立种类。

### 任务构造与协程/线程

async-os 中协程与线程是平级的，且可以互相转化：协程可以被中断并保存中断上下文，也可以调用线程的阻塞/让出接口并保存线程上下文。不能以“协程不能承载 `trap_handler` 的阻塞循环”为理由强制新增线程构造器。

- `trap_handler` 的阻塞操作由 vsched2 提供协程式接口（如 `block_async`/`block_poll`）；handler 可以用现有协程构造器（`new_ktask`）承载；
- 如果选择线程式 handler，则走现有线程接口；两种实现都由 OS 选择，不是接口前提；
- **async-os 特例**：普通函数入口（如 `idle_entry() -> !`、`trap_handler` 循环）可以包进 `async move { ... }`，直接传给现有协程创建函数；当前只有协程创建函数已经足够，**不需要新增线程构造器**；
- idle 用 `async move { idle_entry() }` 创建，不要求独立内核栈（A4）；handler 同理，内部使用协程式阻塞接口；
- 子服务任务按 trap 处理逻辑选择协程或线程；同一套 `TaskInner`/调度入口，不新增 `Shadow` 种类。

### handler

- **创建**：每个 CPU 一个，OS 在启动时创建；入口是 vsched2 C7 提供的 handler 循环。C7 用 `register_trap_handler` 把 handler 绑定到对应 trap 队列，`trap_handler(scheduler)` 不再是有效路径（Q-010/Q-073）。handler 可用协程（配协程式阻塞接口）或线程；OS 只提供任务和上下文。
- **登记**：`register_trap_handler(cpu_id, task) -> bool`；重复/非法登记返回 `false`；登记必须发生在任何 trap 入队前。
- **运行**：循环从当前 CPU 的 `TrapWaitQueue` 取 `TrapItem`；队列空时阻塞在队列上；不切换 vspace；不做耗时/阻塞业务。`handle` 返回 `-1` 时暂时 panic。
- **简单 trap**：`handle(task, is_shadow)` 返回 `0` 表示未委派、处理成功；由 handler 唤醒原任务。
- **委派**：耗时、可能阻塞或目标 vspace 不同，调用 `TrapInfo::handle(task, is_shadow)` 创建子服务任务并返回 `1`；handler 不唤醒原任务；子服务任务完成后调用 `complete_trap(task, is_shadow)` 发布（Q-002/Q-075/Q-078）。
- **优先级**：建议 `HIGHEST_PRIORITY`（0），保证 trap 及时处理；它是内核任务，不参与用户进程优先级合并。
- **pid/vspace**：初始 pid=0；唤醒未运行 handler 前由调度器按当前 K 的 vspace 设置 pid；handler 运行中不切换 vspace。

### 子服务任务

- 只处理一条 TrapInfo；不访问 `TrapWaitQueue`；不属于 handler 池。
- 从创建起属于目标 vspace；不在任务内切换 vspace；可以在一个 vspace 中创建属于另一个 vspace 的子服务任务。
- 可阻塞/被中断；可以使用内核线程或协程，取决于 trap 处理逻辑是否阻塞。
- 完成后调用 `complete_trap(task, is_shadow)`：K → `Ready`（不入队）；普通内核任务 → `Ready` + 入队；若原任务已 `Exited`，按状态机释放，不重复入队。
- 持有原任务指针和 `is_shadow`；原任务/进程在完成前必须有效（Q-056）。

### 子服务任务的构造（Q-007）

Q-007 已关闭：子服务任务由 `TrapInfo::handle` 内部创建，不设置专门的构造接口，也不新增 vsched2 契约。

- `handle` 负责决定内联还是委派；委派时在内部创建只处理本条 TrapInfo 的子服务任务。
- OS 内部可以按目标 pid 取 `Executor`、`page_table_token` 和内核任务构造器；这些是 OS 内部实现，不进入 vsched2 接口。
- 现有创建路径含分配器/`sync::Mutex`/队列锁等阻塞点，见 Q-012；不能在 handler 内 `block_on`，需要无等待路径或把创建移出 handler。
- `handle` 返回 `1` 时，handler 不唤醒原任务；子服务任务完成后调用 `complete_trap(task, is_shadow)` 发布（Q-002/Q-075/Q-078）。

### handle 接口变更（新设计语义）

| 项 | 旧 | 新 |
|---|---|---|
| 签名 | `handle(&self, task: Option<*const ()>)` | `handle(task: Option<*const ()>, is_shadow: bool) -> isize` |
| 返回 | `()` | `0` 未委派/处理成功；`1` 已委派；`-1` 失败 |
| 执行 | 内部 `block_on`，handler 等它完成 | 不阻塞；简单 trap 内联，耗时/阻塞/跨 vspace 创建子服务任务后立即返回 |
| 唤醒 | `handle` 返回后 handler 无条件唤醒原任务 | `0` 由 handler 唤醒；`1` 由子服务任务 `complete_trap` 发布；`-1` handler 暂时 panic |
| `is_shadow` | 无 | 从 `TrapItem` 传入，子服务任务原样持有并传给 `complete_trap`，用于区分 K 与普通内核任务 |
| TrapInfo 所有权 | handler 在 `handle` 返回后 `dealloc` | `handle` 委派时复制 `TrapFrame`/任务指针/`is_shadow`，不把 `TrapInfo` 指针交给子服务任务；handler 返回后可 `dealloc` |
| 失败 | `block_on` 内 panic/阻塞 | 返回 `-1`，由 handler 暂时 panic；不留下半委派状态 |

OS 侧实现约束：

- `handle` 不能调用 `block_on`，也不能在内部等待锁/分配器（见 Q-012）；
- 内联条件必须同时满足“不耗时、不阻塞、目标 vspace 相同”；否则返回 `1`；
- 子服务任务持有 `task`/`is_shadow` 后，task 的所有权按 `complete_trap` 约定转移，不能重复发布；
- handler 只根据返回值处理，不自行检查 K 状态或重复唤醒。

### handler 内创建子服务任务的阻塞点（Q-012）

Q-012 是 P0：`TrapInfo::handle` 在 handler 内被调用，handler 运行在 IRQ 关闭环境，不能阻塞。当前 OS 的任务创建路径存在以下可能阻塞点：

| 步骤 | 代码锚点 | 阻塞性质 | 说明 |
|---|---|---|---|
| `TaskInner`/`Box`/`Arc` 分配 | `modules/taskctx/src/task.rs:213`、`modules/executor/src/executor.rs:991` | 分配器锁/自旋；可能等待其它 CPU | IRQ 关闭下等待分配器/回收路径 |
| `TaskStack::alloc` | `modules/taskctx/src/kstack.rs:31` | 同上 | 子服务任务需要内核栈 |
| `Executor::memory_set.lock()` | `modules/executor/src/executor.rs:990` | `sync::Mutex::lock` 在 `thread-api` 下可 `wait_until`/`block_current`（`modules/sync/src/mutex.rs:89-120`） | handler 可能被换出，违反“不阻塞” |
| `signal_modules.lock()` | `modules/executor/src/executor.rs:998-1001` | 同上 | 向 task 表插入 signal module |
| `PID2PC`/`TID2TASK` 查找 | `modules/executor/src/executor.rs:40`、`:973` | `sync::Mutex`，同上的等待语义 | 目标 vspace 的 Executor 查找 |
| 就绪队列 `push_task` | vsched2 `block_and_wake`/`Scheduler::push_task` | 队列 SpinMutex 自旋 | 不换出 handler，但可能在 IRQ 关闭下等待其它核 |
| 跨 vspace 页表/token | `Executor` 构造/`page_table_token` | 读取/加锁 | 目标 vspace 创建路径可能加锁 |

结论：**存在真实阻塞点**，因此升级为 Q-012；在 Q-012 关闭前，A3 不能认为“handler 创建子服务任务一定不阻塞”。

可选方向：

1. 把任务创建改成 handler 内的无等待路径：预取/缓存 `Executor` 引用、避免 `sync::Mutex`、使用无锁分配/预分配 TCB；
2. 将“创建子服务任务”移出 handler，交给一个专用的内核服务任务/请求队列；handler 只入队并返回；
3. 允许 handler 在极短临界区使用 `try_lock`/无等待原语，失败则降级为请求队列；
4. 由 vsched2 提供 `complete_trap` 类似的服务任务创建入口（需契约评审）。

选择哪个方向需要与 `TrapInfo::handle` 的返回语义（Q-002）和任务创建 API（Q-007）一起评审。
### TrapInfo 生命周期

- `from_task(task)`：从 K 或当前内核任务的 `StackCtx(CtxType::Interrupt)` 复制 `TrapFrame` 到 Box；task 指针只在处理期间有效。
- `handle(task, is_shadow)`：简单情况内联并返回 `0`；委派时把 `TrapFrame`、原任务指针、`is_shadow` 复制给子服务任务，**不复用** `self` 的 Box，返回 `1`；失败返回 `-1`。
- `dealloc`：由 vsched2 在每个 `from_task` 实例上调用一次；如果 `handle` 已复制数据，`dealloc` 只释放 Box，不再影响子服务任务。
- 不把 `TrapInfo` 指针传给子服务任务；避免 handler 返回后 vsched2 释放 TrapInfo 导致悬垂。

## 规则与不变量

- **I-01 用户 trap 保存到 K**：`SPP == 0` 的同步异常必须先通过 `current_shadow_task()` 取得 K，把 TrapFrame 存到 K；不能写用户任务 U 的 TCB。
- **I-02 内核 trap 保存到当前任务**：`SPP == 1` 的 trap 保存到 `CURRENT_TASK`；不使用 K。
- **I-03 不新增 `from_user`**：用户/内核区分由 `trap_entry` 读取更新前的 `IN_KERNEL`；OS 不修改 `IN_KERNEL`，第二个参数恒为 0（trap 后 S-mode）。
- **I-04 K 唯一**：每 CPU 一个 K；同一核在 K 未完成时不能产生第二个 K；K 的 `StackCtx` 必须为空才能保存新 trap，否则 panic。
- **I-05 K 不入队**：K 不进入就绪/阻塞队列、不贡献优先级；handler 完成只把 K 置 `Ready`，由 `kschedule` 的 K `Ready` 分支恢复。
- **I-06 handler 固定**：每 CPU 一个，启动时创建/登记，之后不再创建；`new_handler` 删除；handler 不阻塞、不切 vspace。
- **I-07 handler 入口**：handler 从当前 CPU 的 trap 队列取项；入口不再接收 `Scheduler` 指针，C7 用 `register_trap_handler` 绑定队列（Q-073）。
- **I-08 子服务任务**：只处理一条 TrapInfo，不访问 trap 队列，不属于 handler 池；从创建起属于目标 vspace，不在任务内切换 vspace。
- **I-09 完成发布**：内联处理由 handler 唤醒；委派处理由子服务任务调用 `complete_trap(task, is_shadow)` 发布；同一 TrapInfo/任务只发布一次，不重复入队。
- **I-10 跨核**：K 完成先写结果、置 `Ready`，不主动 IPI；目标核由时钟中断唤醒并恢复 K。
- **I-11 用户态中断**：`SPP == 0` 且 `scause` 为中断时保持未实现；不能误走 K，也不能当成普通内核中断处理。
- **I-12 生命周期**：TrapInfo 关联的任务/进程在完成前有效；`dealloc` 一次；子服务任务不持有 TrapInfo 指针。

## 路径/时序

### 用户态同步 trap

1. 硬件进入 `trap_vector_base`，保存 TrapFrame；
2. `slow_path_entry` 读 `TrapFrame.sstatus.SPP`；`SPP == 0` 且非中断：
3. `current_shadow_task()` 取 K；断言 K 的 `StackCtx` 为空；
4. `K.set_stack_ctx(Box::new(tf.clone()), Interrupt)`；
5. `raw_trap_entry(0, 0)`；
6. `trap_entry` 读更新前 `IN_KERNEL`（false），设置 `CURRENT_TASK=K`、K.pid=U.pid、K `Blocked`，把 K 和 `TrapInfo(is_shadow=true)` 入 trap 队列，进入 `kschedule`；
7. handler 内联处理则完成后 K `Ready`；委派时由子服务任务调用 `complete_trap(K, true)`；
8. `kschedule` 的 K `Ready` 分支切地址空间，`run_shadow_task` 设 `CURRENT_TASK=U`，`K.restore_trap_context()` 返回用户。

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

1. 启动时 OS 创建每 CPU handler 并 `register_trap_handler`；
2. handler 进入“取 TrapItem”循环；队列空则阻塞；
3. 取到 TrapItem 后判断耗时/阻塞/vspace；
4. `TrapInfo::handle` 返回 `0`：未委派，由 handler 唤醒原任务；
5. 返回 `1`：已委派给子服务任务；handler 不唤醒，回到循环；
6. 返回 `-1`：处理失败，handler 暂时 panic。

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
| 用户 trap 上下文 | 保存到 `current_task`（U） | 保存到 per-CPU K | 内核不覆盖用户任务 TCB；Q-058 |
| K 获取 | 无 | `current_shadow_task() -> *mut ()` | OS trap 入口需要 K；不放入 VVAR |
| K 创建/登记 | 无 | `register_shadow_task(cpu_id, task) -> bool`；`current_shadow_task()` 返回已登记 K（Q-072） | OS 创建 TCB/栈，调度器校验并保存 per-CPU 指针 |
| handler 创建 | `TrapInfo::new_handler` 动态创建 | OS 创建每 CPU handler，`register_trap_handler(cpu_id, task) -> bool` 登记；删除 `new_handler` | handler 数量固定，避免运行期创建 |
| handler 入口 | `trap_handler(scheduler)` | 不再接收 `Scheduler` 指针；C7 用 `register_trap_handler` 绑定当前 CPU 的 trap 队列（Q-073） | `TrapWaitQueue` 已移出 `Scheduler` |
| `TrapInfo::handle` | `handle(&self, task)`，`block_on` | `handle(task, is_shadow) -> isize`：`0` 未委派/handler 唤醒，`1` 已委派/子服务任务调用 `complete_trap`，`-1` 失败/暂时 panic（Q-075/Q-078） | handler 不能阻塞；`is_shadow` 区分 K 与普通内核任务 |
| `TrapInfo::complete_trap` | 无 | 子服务任务调用 `complete_trap(task, is_shadow) -> bool`；K 只置 `Ready`、不入队，普通内核任务置 `Ready` 并入队；重复/已退出返回 `false`（Q-078） | OS 不直接置 K 状态；发布所有权转移 |
| `TrapInfo::from_task` | 读 `taskctx::Task::trap_frame` | 语义不变；传入 K 或内核任务 | K 是内核任务，不需要特殊分支 |
| `TrapInfo::dealloc` | 释放 Box | 语义不变；`handle` 委派时复制数据，不引用 `self` | 避免 handler 返回后悬垂 |
| OS 任务构造 | 只有协程构造 | 现有协程创建函数 + `async move` 包装普通函数入口；不新增线程构造器 | 协程/线程平级；idle/handler 都适用 async 包装 |
| 跨 vspace 子服务 | 无 | 由 `TrapInfo::handle` 内部创建；不新增专门构造接口（Q-007 已关闭） | 子服务从创建起属于目标 vspace；构造是 handle 的内部实现 |
| `TrapItem.is_shadow` | 无 | vsched2 内部标记 | handler 判断 K 与普通内核任务 |

## 未决 Q 与风险
Q-001/Q-002/Q-007/Q-010 已关闭；Q-012 仍 open。以下是未决项和实现风险。

| 风险 | 内容 | 影响 |
|---|---|---|
| 1 | K 的栈和 `run_shadow_task` 的 `current_stack` 交接错误 | 可能覆盖调度器栈或用户现场 |
| 2 | 子服务任务与 TrapInfo/原任务生命周期不一致 | 悬垂指针/重复唤醒 |
| Q-012 | handler 内创建子服务任务存在分配器/`sync::Mutex`/队列锁阻塞点 | handler 变相阻塞；需选择无等待路径或移出 handler |
| 4 | 用户态中断未实现但硬件可能产生 | 误走 K 或 panic；需要显式屏蔽/断言 |
| 5 | `complete_trap` 所有权/重复调用：子服务任务发布后继续使用 task 指针或重复发布 | 悬垂/重复入队；按契约“发布后不得使用”并加测试 |

## 验证
| 测试 | 场景 | 期望 |
|---|---|---|
| 用户 syscall | 用户任务 `ecall` | 上下文在 K；K.pid=U.pid；handler 处理；`run_shadow_task` 返回用户 |
| 用户缺页 | 用户缺页 | K 保存；子服务任务处理；不写 U 的 TCB |
| 内核异常 | 内核任务 trap | 保存到当前内核任务；不使用 K |
| 用户中断 | `SPP=0` + 中断 | 未实现路径明确；不误走 K |
| K 复用 | 连续两次用户 trap | 第二次前 K 的 `StackCtx` 已取走；无嵌套 K |
| handler 数量 | 启动后检查 | 每 CPU 一个；重复登记失败；`new_handler` 不存在 |
| handler 创建子服务 | 委派 trap 时构造子服务任务 | Q-012 定稿后验证：分配器/`sync::Mutex`/队列锁不换出 handler；否则走请求队列/无等待路径 |
| handle 返回语义 | 简单/委派/失败 | 0：handler 唤醒；1：handler 不唤醒、子服务任务 `complete_trap`；-1：handler 暂时 panic |
| complete_trap | K/普通内核任务/重复调用 | K 只置 Ready 不入队；普通内核任务入队；重复/已退出返回 false |
| 子服务 | 耗时/阻塞/跨 vspace | 只处理一条 TrapInfo；不访问队列；完成后唤醒一次 |
| 跨核 K | handler 在其它核完成 | 先写结果/Ready；不主动 IPI；目标核时钟中断恢复 |
| 生命周期 | 处理期间任务退出/进程销毁 | TrapInfo/任务/进程引用有效；`dealloc` 一次 |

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
