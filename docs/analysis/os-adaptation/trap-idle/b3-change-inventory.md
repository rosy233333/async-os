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
---

# B3：trap/idle 组的改动清单与依赖（O2/O3/O4）

> 差异编号沿用 [B1](b1-path-mapping.md)，接口见 [B2](b2-interface-changes.md)，验证见 [B4](b4-validation.md)。基线是 C8 `c3ac7fc` 和 OS C8 B-API；旧 C7 `5cad8c6`/`9bf783f` 记录只作历史。O2/O3 已实施并完成编译，O4 尚未开始。内核任务 pid 已对齐为 0；`SMP=1/4` 的 `coroutine_test` 已通过（`SMP=1` 日志确认定时器 trap 委派），`thread_test` 仍受 C9 idle 阻塞，T05/B-RUN 未整体通过，详见 [B4](b4-validation.md)。12/22 审阅后，D-01、D-02、D-03、H-01 和 K 初始状态均已决定，B1–B4 已评审；本文件已补入 C8-04/09/10 的设计增量（已确认）。C9 的 idle 入口尚未到达。

## 12/22 审阅后的决定

- **D-01 已决定**：K 创建时没有已保存的 Trap 上下文，用空业务 Future 构造普通内核任务，初始 `context_type = Coroutine`；不为 K 做 `context_type` 特判，首次 trap 保存后再成为 `Trap`。C8 已删除 `register_shadow_task` 的初始 `Trap` 检查，改为真实保存后的 `begin` 检查；OS 不做特判。
- **K 初始状态已决定**：K 创建/登记前不要求 `Running`，只要求不是 `Exited`；`register_shadow_task` 成功后由调度模块把它设为 `Running`。
- **H-01 已决定**：同步初始化路径用 [vsched2/mod.rs 的 `block_on`](../../../../modules/trampoline/src/vsched2/mod.rs)（`block_on` 在该文件的第 678 行）调用异步 `new_ktask`，不新增同步任务构造器。handler 的初始中断状态设为关中断；恢复协程按其保存的中断状态恢复，不依赖恢复时强制开中断。
- **D-03 已决定**：O3 初始版本把所有现有 trap 请求都交给子服务任务，`TrapInfo::handle` 返回 `1`；`0` 内联路径保留接口能力。未来工作见文末。
- **S-03 的 `task=None` 归属（用户确认）**：内核外部中断没有用户现场，子服务任务按内核空间处理（`KERNEL_EXECUTOR`，pid=0）；带 `task` 的请求仍按原任务 pid 选择目标 vspace。

## 已决定：D-02 请求槽形状与现场写回（Q-015）

用户提出把请求槽中的 `TrapFrame` 副本换成任务指针，由任务指针读取 `TrapFrame`、用 `set_stack_ctx` 写回，并用任务指针调用 `complete_trap`。初步结论分三部分：

| 问题 | 分析 |
|---|---|
| 任务指针获取现场、调用 `complete_trap` | 对 `TrapItem.task` 为 `Some` 的请求可行：K 或内核任务的保存现场在各自 TCB 中（K 不带 `kstack`，内核任务保留原栈），子服务任务可通过任务指针取得；`complete_trap(task, is_shadow)` 本来就以任务指针发布，不需要 `TrapFrame` 副本 |
| 用 `set_stack_ctx` 写回 | 不建议直接这样做。当前 `set_stack_ctx` 会从当前 CPU 取走一条栈并替换目标的 `StackCtx`（`modules/trampoline/src/vsched2/stack.rs:3-5`、`modules/taskctx/src/task.rs:853-882`），不是对已保存现场的就地写回；从子服务任务调用还可能换入子服务任务的栈，或与已有 `kstack` 冲突。应增加保留 `kstack`/所有权的内部可变现场访问或“替换保存现场”接口 |
| `TrapItem.task == None` | C7/C8 对内核外部中断会把 `task` 设为 `None`（C8 的 `src/schedule/trap_wait_queue.rs`）。O3 若仍全部委派，这类请求没有任务指针可取现场；要么保留一个 `TrapFrame` 快照，要么为无任务请求另设携带现场的数据结构/入口，否则不能全部走任务指针槽 |

审阅决定：保留现有 `TrapFrame` 副本，不把请求槽改为任务指针；任务指针继续用于目标 pid/`complete_trap`。新增 OS 内部现场写回接口：任务存在时由任务指针定位 K/内核任务保存的权威 `TrapFrame`，在 `complete_trap` 前更新其内容；接口必须保留 `StackCtx`/栈所有权，不能用会换入当前栈的 `set_stack_ctx`。`task=None` 的外部中断继续用副本处理，没有写回目标。

## C8 增量：无栈 K 现场与线程/协程返回（K-02/T-01）

- **K-02（C8-09）**：用户同步 trap 的完整现场独立存入 K；保存时不调用会取走当前内核栈的 `set_stack_ctx`，不填写 `kstack`。K 恢复不读取 `thread_stack()`；`run_shadow_task` 以当前内核调度栈为载体，`restore_trap_context` 消费 K 的现场后返回用户；该调度栈仍归调度器，下一次用户 trap 回收。内核任务被 trap 仍走带栈保存，不能与 K 混用。两类 trap 的 `sscratch` 预保存栈仍都会更换，用户路径只是不把旧调度栈交给 K。
- **T-01（C8-04/C8-10）**：Thread 恢复保持关中断；yield/block/park 包装以及未来初始 Thread 的启动包装在真实任务栈上调用 `resume_current_thread()`。协程内 `resched` 后恢复原在途 poll；线程上下文恢复后要求 `context_type` 回到 `Coroutine`，C8 在 poll 返回后检查，活动栈继续归调度器栈池。
- **当前边界**：O2/O3 的 K、handler、派发任务和子服务任务都从 `Coroutine` 开始，不新增初始 Thread；若后续需要初始 Thread，必须补启动包装。`Stack::alloc_user`/`Context::into_user` 属 A5 用户入口，不由本组伪造。

## 代码点与改动清单

| 编号 | 现状/缺口 | 需要改动/新增 | 依赖 | 预计切片 |
|---|---|---|---|---|
| K-01 | 无 per-CPU K、无 K 存储和登记 | 新建每 CPU K TCB：内核任务、空业务 Future、优先级最低、初始 `Coroutine`、登记前只要求不为 `Exited`、无活动 `StackCtx`；不增加 K 角色或 `context_type` 特判；登记成功后由调度器置 `Running`；`KERNEL_EXECUTOR` 构造后保存 Arc；调用 `register_shadow_task` 并检查返回值 | C8 K API | O2 |
| K-02 | K 与普通 trap 共用 `set_stack_ctx`；C8 的 K 不占内核栈 | 增加不取当前栈的内部保存路径：用户 trap（同步异常或中断）把完整 `TrapFrame` 独立存入 K，`kstack` 为空；`restore_trap_context` 消费现场并允许当前调度栈恢复，该栈仍归调度器并在下一次用户 trap 回收；内核 trap 继续带栈保存；写回保留两种所有权 | K-01、P-01、A3/C8-09 | O2 |
| P-01 | slow path 对所有 trap 都保存到 `current_task`（`modules/trampoline/src/arch/riscv/mod.rs:83-173`） | 读保存的 `SPP`/原因：用户 trap（同步异常或中断）取 K，按 K-02 无栈保存，再按异常/中断传 `raw_trap_entry(0/1,0)`；内核 trap 保存到当前任务并保留其栈；保留 fast path 1024；保持 `IN_KERNEL` 更新前读值、第二参数恒 0 | K-01、K-02、A3/C8 | O2 |
| T-01 | Thread 恢复和协程返回已有基础实现，C8 调整栈/IRQ 交接 | 核对 `restore_thread_context` 不提前开中断；线程返回包装和未来初始 Thread 启动包装调用 `resume_current_thread()`；协程内 resched 后线程上下文恢复后要求 `context_type` 回到 `Coroutine`，C8 在 poll 返回后检查；活动栈不提前释放；O2/O3 不新增初始 Thread | A2、K-01、C8-04/C8-10 | O2/O3 验证 |
| H-01 | 无 handler；`new_handler` 已删除；`new_ktask` 是 async（`modules/executor/src/executor.rs:983-1008`） | 每 CPU 创建 handler：用现有 Future 入口包装 `trap_handler(null)`，在同步初始化中用 `block_on` 调 `new_ktask`；初始 `Coroutine`、状态 `Ready`/`Blocked`、初始 pid=0、优先级最高、初始中断状态关中断；保存 Arc；`register_trap_handler` 并检查返回值 | C8 handler API、复用的 `block_on`/Future 入口 | O3 |
| H-02 | `TrapInfo::handle` 仍 `block_on(vsched2_trap_handle)`（`modules/trampoline/src/vsched2/mod.rs:383-393`） | 改为非阻塞：O3 初始所有现有请求返回 `1`；委派路径把请求入队，不创建任务、不分配、不等待 OS 锁；`0` 路径保留接口能力；不保留 `new_handler` 或异常返回到旧阻塞路径 | S-01、D-03 已决定 | O3 |
| S-01 | 无全局请求队列 | 增加固定容量静态队列；槽字段保留 `TrapFrame`、`task`、`is_shadow`（Q-015 已决定），用 `size_of`/编译期断言核对，容量按 A3 的 `CPU_NUM × 256`（OS 用 `axconfig::SMP`，构建仍需保证 `SMP=CPU_NUM`）；补内部现场写回接口 | H-02、A3/Q-012、Q-015 | O3 |
| S-02 | 无派发任务、无内核服务阻塞队列 | 初始化时分配一个全局内核阻塞队列号；创建一个全局派发任务并保存引用和队列号；任务在队列上等待，排空后重新阻塞；从请求队列取一项后释放队列锁再创建/等待；handler 在释放队列锁后调用 `wake` | S-01、C8 block queue API、Q-012 | O3 |
| S-03 | 无按目标 vspace 创建的一次性子服务任务；现有 `Executor::new_ktask` 是 async 且不自动发布（`modules/executor/src/executor.rs:983-1008`） | 派发任务根据 `task` 的 pid 查 `PID2PC` 取得目标 `Executor`，创建只处理本请求的子服务任务并发布；`task=None` 时按内核空间处理（用户已确认）；保存必要 Arc，避免排队/在途任务被释放；调度器只接受新任务的首次发布 | S-02、A3/Q-007/Q-012 | O3 |
| S-04 | 无子服务任务完成发布和失败路径 | 子服务任务在结束前调用一次 `complete_trap(task, is_shadow)`；`false` 不重试；队列满由 `handle` 返回 `-1`；入队后创建失败 panic；请求和任务的生命周期覆盖到完成发布；不能让 handler/派发任务重复发布 | S-03、C8 complete API、A3 I-09/I-12 | O3 |
| L-01 | C7/C8 没有 `idle_entry`/`register_idle_task`；旧 `SCHEDULER_WAIT_CONTEXT` 槽为空 | 等 C9 提供后创建每 CPU idle、设置 pid/优先级、包装 `async move { idle_entry() }` 并登记；不得用旧等待上下文替代 | C9、A4 | O4（未开始） |
| L-02 | 无 idle 路径；timer/初始化顺序只有平台基础设施 | C9 到达后核对主/次核登记、实际 `cpu_id`、开中断顺序和每核 timer 唤醒；当前仅保留核对点 | L-01、C8/C9、A4 | O4（未开始） |

## 关键实现的边界

### K/handler 的同步初始化和任务所有权

- `TaskInner::new` 的名字特判同时决定默认优先级和 IRQ wrapper（`modules/taskctx/src/task.rs:303-351`）：handler 必须保持最高优先级并运行在关中断入口；K 必须是最低优先级且不进入普通就绪队列；实现不能把正确性只依赖名称特判，要显式设置。
- `new_ktask` 需要异步的 `memory_set`/`signal_modules` 锁，而 `init_vsched2`/`init_vsched2_secondary` 是同步入口。使用 [vsched2/mod.rs 的 `block_on`](../../../../modules/trampoline/src/vsched2/mod.rs)（第 678 行）调用异步 `new_ktask`，不新增同步任务构造器。K 用空业务 Future 创建为初始 `Coroutine`，不占内核栈、初始状态不要求 `Running`；handler 初始状态为 `Ready`、优先级 0、初始 pid=0、初始中断状态关中断，并从 `Coroutine` 开始。恢复协程按保存的中断状态恢复。
- K/handler 的 Arc 至少保活到 CPU 下线；C7/C8 只保存裸指针，OS 的静态存储/生命周期必须明确。子服务任务在 `complete_trap` 前也必须保活，并在退出后按 OS 现有任务退出/释放规则处理。
- handler 的首个 Future poll 必须进入 C7/C8 的同步循环；之后等待时保存为 Thread，不能重新 poll 同一个在途 Future（A3/C7-10）；C8 的返回包装负责恢复 IRQ，不能在 `restore_thread_context` 中提前开中断。这不是新增线程构造器，但要求初始化路径保留 Future 入口语义。

### trap 分类与写回

- 用户 trap（同步异常或中断）选择 K、内核 trap 选择当前任务，不能只靠 `trap_entry` 的第二参数区分；OS 在调用 `raw_trap_entry` 前必须保留正确的 trap 前域。用户态发生、由内核处理的中断必须以 `trap_type=1` 走 K；`privilege == 1` 的在用户态处理中断仍是未实现项。
- 当前 `slow_path_entry` 直接对 `current_task()` 调用 `set_stack_ctx`；用户分支改为 K 后，必须保证 K 在保存前没有旧现场，并使用不取栈的保存路径；不能为 K 调用会取走当前内核栈的 `set_stack_ctx`。内核 trap 分支继续带栈保存。C8-09 的现场/栈交接必须在 O2 中落实，不能用编译结果代替。
- 用户与内核 trap 都会经过 C8 的 `prepare_trap_stack` 并更换 `sscratch` 的预保存栈；用户路径不把旧调度器栈交给 K。不要为了验证“用户路径无栈”而断言调度器 `current_stack` 为空：trap 入口会先把本次预保存栈设为当前调度栈。验证点应是 K 没有 `kstack`、未调用 `set_stack_ctx`。
- Q-015 决定的写回必须在 `complete_trap` 之前完成；请求副本和原任务保存现场之间的写回通过独立内部接口，不能用 `set_stack_ctx`，也不能把 `TrapInfo` 的 Box 指针传给子服务任务。
- C7/C8 的 `handle_item` 在 `handle` 返回后立即 `dealloc`；OS 复制后的请求不得引用该 Box。C8 的普通 trap 门禁要求 K 和 handler 已登记；本组必须满足登记顺序，不能绕过这些前置条件。

### 请求队列、派发与唤醒

- 请求队列、派发任务和阻塞队列号都是 OS 内部对象，不新增 vsched2 ABI；Q-012 的服务等待是 A2 一般 Waker 规则的固定特例。
- 队列生产/消费不得分配；handler 入队不能等待阻塞锁；handler 释放队列锁后才 `wake`，派发任务释放队列锁后才 `await block_async` 或创建子服务任务。
- `block_async` 是生成 wrapper 的 async 入口（`vdso_output/libvsched2/src/api.rs:1330`）；派发任务作为正常内核 Future 运行，同时可以 `await` 目标进程的任务创建路径。不能把 handler 写成需要该 Future 的等待者。
- 唤醒通知可能缓存/合并；派发任务每次醒来都要以请求队列实际内容为准。队列满和入队后创建失败的 panic 语义按 Q-012，不引入伪 `complete_trap` 或阻塞重试。

### 初始化顺序

- 主核在 `executor::init` → `init_trampoline` → `init_vsched2` → `kernel_init_main` 后初始化 K/handler/派发任务（`modules/trampoline/src/init_api.rs:6-11`、`modules/trampoline/src/vsched2/mod.rs:690-706`）；次核在 `init_vsched2_secondary` 后初始化本 CPU 的 K/handler（`:710-715`）。两者必须在任何用户 trap 和开中断前完成；当前 `runtime::rust_main` 在 `init_interrupt` 后才 spawn main 并开中断（`modules/runtime/src/lib.rs:143-163`），实现时要把登记点放入这段顺序中。
- 派发任务和请求队列只创建一次；不能按 CPU 复制。每 CPU K、handler 的数量和实际 `cpu_id` 要核对（A4 特别提醒不能假定主核为 0）。
- idle 的创建/登记/开中断顺序和每核 timer 唤醒要等 C9，见 L-01/L-02。

## 依赖与执行顺序

```text
C8 B-API（当前 c3ac7fc）
   │
   ├── K-01 ──> K-02 ──> P-01 ──> O2 编译/登记
   │
   ├── H-01 ──> H-02 ──> S-01 ──> S-02 ──> S-03 ──> S-04 ──> O3 编译
   │
   └── Q-015 写回（已决定保留副本+内部写回接口）

C9 ─────────────> L-01 ──> L-02 ──> O4（当前不可开始）

C8 + O2/O3 ─────> 普通 trap/K 恢复和 T-01 的运行验证（B-RUN）
```

- O2 的编译顺序是 K-01 → K-02 → P-01；C8 已解除 K 的初始 `Coroutine` 登记检查；K 的无栈现场保存和内核 trap 的带栈保存必须在 P-01 中分开。
- O3 的编译顺序是 H-01 → H-02 → S-01 → S-02 → S-03 → S-04；O3 初始全部返回 `1`；请求槽保留 `TrapFrame` 副本并补内部写回接口。T-01 是 O2/O3 共用的保存/返回契约，按 B4 验证。
- O4 被 C9 完全阻塞；当前 C8 pin 没有 idle 入口，不能生成/编译 O4 所需 API。
- C8 只解决了上游接口和调度循环；OS 的 K/handler/队列已实现并完成编译，内核任务 pid 已对齐为 0；`SMP=1/4 coroutine_test` 已运行通过，`thread_test` 仍受 C9 idle 阻塞，T05/B-RUN 未整体通过。O2/O3 的编译和静态核对结果不等于 trap 运行验证。

## 可独立编译和验证的边界

| 阶段 | 可以验证 | 不能据此声称 |
|---|---|---|
| O2 编译 | K 初始 Coroutine/登记、无栈/带栈保存分支、trap 入口分类、1/4 核编译、C8 接口签名 | 普通 trap 可运行、K 保存/恢复正确 |
| O3 编译 | handler/队列/派发任务接线、源码审计无 handler 阻塞/分配路径、队列容量断言、T-01 返回语义静态核对 | 真实 handler 调度、队列并发无丢唤醒、T05 |
| O4 | 无：C9 尚未提供 idle 接口 | 不能编译或验证 idle |
| B-RUN（C8 + O2/O3；idle 需 C9） | T05/T06 的运行场景；用户来源 trap 仍另列 | 不把用户来源 trap 记入本周结果 |

## 未来工作

- 分析当前系统 syscall 处理流程哪些实际不会阻塞；实际不阻塞的保留当前 `block_on` 处理实现，会阻塞的交给子服务任务。O3 初始版本先全部委派，不把这条分析作为本组编译前置。分析结果要同步回 A3/B2 和后续 C0。

## 需保留或暂不混用的旧代码

- `TaskInner::new_user`/`utrap_frame` 是 A2 标记的旧用户任务表示；A5 前可能仍有调用点，不能把它们当作 K/idle 的构造路径或用于验证用户来源 trap。当前 `Task::is_kernel` 恒为真（`modules/trampoline/src/vsched2/mod.rs:214-216`），不能据此把旧用户任务当目标用户任务库。
- 旧的 `vsched2_trap_handle` 已删除；`block_on` 现在只用于初始化期任务创建，不能再作为 handler 的处理路径。`Context::into_user_context` 已由 C8 删除、OS 已移除，不能再作为用户恢复路径。
- `SCHEDULER_WAIT_CONTEXT` 的旧等待路径在 C7/C8 已拒绝无 idle 运行；O4 不得通过恢复它来规避 C9。
- C8 的 `trap_entry` 仍要求该 CPU 的 K 和 handler 已登记；K 现场和线程恢复必须遵守 C8-09/10，本组不修改 vsched2，也不以绕过失败断言的方式宣称 trap 可运行。

## 需单独评审的外部变化

| 变化 | 影响 | 评审对象 |
|---|---|---|
| K 初始上下文/初始状态（已决定，C8 已实现） | K 登记、A2/A3、C6/C7/C8 类型检查 | C8 已删除初始 `ContextType::Trap` 检查；OS 不做特判 |
| D-02 保存现场写回/请求槽形状（已决定，Q-015） | A3、TrapInfo 生命周期、C8 恢复 | 保留 `TrapFrame` 副本，任务指针用于 complete；补内部写回接口 |
| D-03 内联/委派分类（已决定） | O3 handler 实际行为和验收范围 | 当前全部委派；未来 syscall 分类列入后续工作 |
| C7/C8 K/handler/complete 与 block queue 接口 | 内核 trap 路径与调度器协作 | B2、C8 `c3ac7fc`（无 tag，不是 S0） |
| 异步创建 + `block_on`/初始 IRQ 状态 | handler/dispatcher 初始化、任务生命周期 | B2/B3 实现约束；不改变对外 API |
| C9 idle 接口 | O4 的启动条件 | 等 C9 到达后补 B-API/B 文档与 C0 |

本组不预设实现代码；C8 的 K 初始登记检查已解除，**无栈 K 现场和线程/协程返回契约的增量评审仍是 O2/O3 的实现前置**；增量确认后按 [C0](../../../plans/0001-scheduler-adaptation/trap-idle/c0-slices.md) 开工。
