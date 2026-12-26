---
status: reviewed
applies_to:
  - modules/trampoline/src/arch/riscv
  - modules/trampoline/src/vsched2
  - modules/trampoline/src/init_api.rs
  - modules/taskctx/src/task.rs
  - modules/executor/src/executor.rs
  - modules/runtime/src/lib.rs
  - apps
---

# B4：trap/idle 组的验证映射（O2/O3/O4）

> 验证编号和通过边界沿用 [A7](../../../design/os-adaptation/a7-test-build.md) 和 [A3](../../../design/os-adaptation/a3-trap-k-handler.md)/[A4](../../../design/os-adaptation/a4-idle.md)；本文件把 [B1](b1-path-mapping.md) 的差异编号映射到验证方式，不另定一套验收。本文件已按 2026-12-22 审阅意见评审；C8 B-API 已同步并完成 1/4 核编译，并已补入 C8-04/09/10 的验证项（C8 增量已确认）。**O2/O3 已实现并完成编译，O4 尚未开始；内核任务 PID 已对齐为 0**；首轮 B-API 的生成/编译记录在[首轮 B4](../kernel-task/b4-validation.md)。`SMP=1/4` 的 `coroutine_test` 已运行通过，`SMP=1` 日志确认定时器 trap 经过 handler/队列/子服务路径；`thread_test` 的 sleep/等待段仍因 C9 idle 缺失无法完成，T05/B-RUN 尚未整体通过。

## 差异到验证的映射

| 差异 | OS 验证 | 前置 | 预期结果 |
|---|---|---|---|
| K 初始上下文/状态（D-01 已决定） | 代码审查 K 以空业务 Future 创建为 `Coroutine`，不要求初始 `Running`/只要求不为 `Exited`；登记后由调度器置 `Running`；`register_shadow_task` 检查返回值；不做 context type 特判 | K-01 代码、C8 API | 在 C8 上 K 登记成功；普通 Coroutine/Thread 的上下文判定不被误改 |
| D-02 现场写回（已决定，Q-015） | 审查保存现场的所有权；审计请求槽保留 `TrapFrame` 副本、内部写回接口保留栈所有权、未用 `set_stack_ctx` 写回；T05 用带返回值的 trap 验证 syscall/缺页结果写回；对照 `TrapInfo::dealloc` 后请求不悬垂 | O3、C8 运行 | 处理结果进入权威保存现场；task=None 使用副本；不重复发布、不访问已释放 `TrapInfo` |
| D-03 内联/委派（已决定） | 评审 O3 返回路径；静态核对 handler 内不调用 `block_on`、任务创建、分配或等待 OS 锁；T05 走委派路径 | O3、C8 运行 | O3 初始全部委派，handler 不阻塞；委派只一次；未来 syscall 分类另行记录 |
| K-01 K 创建/登记 | 1/4 核编译；审查每 CPU K 数量、实际 `cpu_id`、K 初始 `Coroutine`/空业务 Future/优先级、登记后状态、Arc 保活、登记失败 panic | O2、C8 K API | 每 CPU 一个 K；K 初始不占内核栈；登记成功后由调度器置 `Running`；未执行 T05 前不声称 K 恢复 |
| K-02 K 无栈现场保存/恢复 | 代码审查用户 trap 保存不调用会取栈的 `set_stack_ctx`、K 的 `kstack` 为空、内核 trap 的原执行栈仍由其上下文持有；审查两类 trap 都更换 `sscratch` 预保存栈；审查 `run_shadow_task` 不读取 K.thread_stack，也不在 `sret` 前释放当前调度栈；B-RUN 验证现场消费、重复 trap 和下一次用户 trap 的栈回收 | O2、A2/A3、C8 | K 不占内核栈；K 的 `kstack` 为空；内核任务原执行栈保留；两类 trap 都更换 `sscratch`；K 恢复使用调度器当前栈，下一次用户 trap 回收它 |
| P-01 trap 分类 | 反汇编/代码审查 slow path 的 `SPP`/`IN_KERNEL` 顺序；对照用户同步异常、用户态发生的内核处理中断、内核异常、内核中断、fast path 1024；T05 执行内核来源 trap | O2、C8 运行 | 保存位置正确；不改写 `IN_KERNEL` 旧值；用户同步异常和内核处理的中断都走 K，异常/中断分别传 0/1；在用户态处理的中断仍未实现 |
| T-01 线程恢复/协程返回 | 代码审查 `restore_thread_context` 不提前开中断；yield/block/park 包装和未来初始 Thread 启动包装调用 `resume_current_thread()`；审查协程内 resched 后线程上下文恢复后 `context_type` 回到 `Coroutine`，C8 在 poll 返回后检查；OS 不释放活动栈；B-RUN 用 coroutine/thread 测例回归 | O2/O3、A2、C8 | 线程 IRQ 恢复点正确；协程仍在原 poll 返回；线程上下文恢复后 `context_type` 回到 `Coroutine`；栈所有权归调度器；O2/O3 不新增初始 Thread |
| H-01 handler 创建/登记 | 1/4 核编译；审查每 CPU handler 数量、实际 `cpu_id`、Future 入口、通过 `executor::new_kernel_task` 创建（12/23 前为 `block_on(new_ktask)`）、初始 pid/状态/优先级/IRQ 状态、Arc 存活、`register_trap_handler` 返回值；T05 验证 handler 运行 | O3、C8 handler API、C8 运行 | 每 CPU 一个 handler；初始中断状态关中断；登记成功后为 `Blocked`；handler 不创建任务 |
| H-02 `handle` 语义 | 审查 `handle` 只走 Q-012 的 `0`/`1`/`-1` 路径；静态确认没有 `block_on`/`new_ktask`/分配；O3 当前所有现有请求返回 `1`；C8 主机测试覆盖库内 0/1/-1；T05 验证 OS 路径 | O3、C8 运行 | 所有现有请求走委派；handler 不在处理期间阻塞；请求所有权正确；未来 syscall 分类另行工作 |
| S-01 请求队列 | 编译期 `size_of`/容量断言；审查无分配入队、满队列返回 `-1`、handler 释放锁后才唤醒；T05 并发委派；Q-015 保持请求槽含 `TrapFrame` 副本 | O3、C8 运行 | 当前 Q-012/Q-015 槽/容量与 A3 一致；无半入队/丢请求；队列满走 panic 语义 |
| S-02 派发任务 | 审查全局唯一、单阻塞队列号、非按 CPU、排空后再阻塞、等待缓存通知；T05 多 CPU/多 handler 委派 | O3、C8 运行 | 所有 handler 唤醒同一派发者；空醒后重查；不漏通知 |
| S-03 子服务任务 | 审查目标 pid/vspace 选择、`Executor::new_ktask` 创建、首次发布、Arc 生命周期；T05 验证内核来源 trap 的委派 | O3、C8 运行 | 任务从创建起属于目标 vspace；不切换 vspace；任务与进程完成前有效 |
| S-04 完成/失败 | 审查子服务任务恰好一次 `complete_trap`；测试队列满、创建失败、任务/进程竞争（C8 后）；检查 `false` 不重试 | O3、C8 运行 | K 只置 `Ready`、普通内核任务发布一次；失败不留下半状态 |
| L-01 idle 创建/登记 | 代码审查和 A4 测试编号 T06；当前无 C9 API，**未执行** | C9、C8 运行 | 每 CPU idle、实际 `cpu_id`、只在内核；本组不写入结果 |
| L-02 idle 路径/timer | T06：主/次核 timer、无任务 WFI、K 优先、开中断顺序；当前**未执行** | C9、C8 运行 | 每核可被本地时钟唤醒；idle 不入普通队列；本组不写入结果 |

**关于“用户 trap 时当前内核栈为空”**：应验证的是 K 的保存上下文没有 `kstack`（用户路径没有执行“当前内核栈变线程栈”），而不是断言调度器的 `current_stack` 为空。C8 的 trap 入口会先把本次从 `sscratch` 取到的预保存栈设为当前调度栈；在用户路径上，旧的调度器栈由 `from_user` 分支回收，随后 `current_stack` 仍非空。若把“当前内核栈为空”写成 `pool.current_stack.is_none()`，会与 C8 的实际设计冲突。验证点应改为：用户 trap 不调用 `set_stack_ctx`、K 的 `kstack` 为空、旧调度器栈不归 K、两类 trap 都更换 `sscratch`。

## 构建矩阵

当前固定 B-API 是 C8 `c3ac7fc`；现有生成物已由上一轮验证并在 1/4 核编译，K 的初始 `ContextType::Trap` 检查已解除。本组后续代码的编译/更新边界：

| 范围 | 命令/方式 | 当前状态 |
|---|---|---|
| C8 B-API 和 O0/O1 回归 | 首轮 [B4](../kernel-task/b4-validation.md) 的 `SMP=1/4` 生成和 `apps/coroutine_test`/`apps/thread_test` 构建；本组不重复记结果 | 已通过，不代表本组 |
| O2 编译 | C8 pin、1/4 核、现有 app；检查 K 创建/登记、无栈/带栈保存分支、trap 入口和 `register_shadow_task` 调用 | 已完成：1/4 核 `coroutine_test`/`thread_test` 编译通过，见下方 O2 记录 |
| O3 编译 | C8 pin、1/4 核、现有 app；检查 handler/队列/派发/完成调用和 T-01 返回路径；C8 库测试另行报告 | 已完成：1/4 核 `coroutine_test`/`thread_test` 编译通过，见下方 O3 记录 |
| O4 编译 | 需要 C9 提供 idle API；当前不可编译 | **阻塞** |
| T05/B-RUN | O2/O3 完成后实际 trap/委派/完成；用户来源 trap 另列 | **部分验证**：内核 PID 已对齐；`SMP=1/4` 的 `coroutine_test` 通过，`SMP=1` 日志确认定时器 trap 委派；`thread_test` 仍等 C9 idle，T05 未整体通过 |
| T06/B-FULL | C9 后的 idle/无任务/clock/K Ready | **不可执行** |

基线命令仍使用固定版本检出，例如：

```text
SMP=1 VSCHED2_DIR=target/vdso-inputs/vsched2 make build A=apps/coroutine_test
SMP=1 VSCHED2_DIR=target/vdso-inputs/vsched2 make build A=apps/thread_test
SMP=4 VSCHED2_DIR=target/vdso-inputs/vsched2 make build A=apps/coroutine_test
SMP=4 VSCHED2_DIR=target/vdso-inputs/vsched2 make build A=apps/thread_test
```

O3 已提供 handler、请求队列、派发任务和子服务任务接线；内核任务 pid 已对齐为 0，T05 已做部分运行验证（见下一节）。`thread_test` 的 sleep/等待段仍受 C9 idle 阻塞。T06 还要等 C9。C8 已到不代表这些运行验证已全部执行。

## O2 实施记录（2026-12-22）

O2 的 K-01/K-02/P-01 已落地：

- `modules/trampoline/src/vsched2/shadow.rs`：每个 CPU 创建并登记 K；K 用启动期纯内核构造入口 `new_kernel_task_init` 创建为空业务 Future 的 `Coroutine`，优先级设为 15，Arc 由静态 per-CPU 槽保存；主/副核初始化在 `kernel_init_main`/`kernel_init_secondary` 之后调用登记。
- `modules/taskctx/src/task.rs`：新增 `TaskInner::set_trap_ctx_no_stack`，要求没有旧的未处理现场，只保存完整 `TrapFrame` 和 `Interrupt` 类型，不取当前内核栈。
- `modules/trampoline/src/task_api.rs`：`save_shadow_trap_context` 用 `current_shadow_task()` 取 K，把完整现场保存到 K。
- `modules/trampoline/src/arch/riscv/mod.rs`：slow path 按保存现场的 `SPP` 分类；用户同步异常和用户态发生的内核处理中断都保存到 K，分别传 `raw_trap_entry(0,0)`/`(1,0)`；内核异常/中断保存到当前内核任务，继续保持其原执行栈。在用户态处理的中断（`privilege == 1`）仍不实现，C8 `trap_entry` 的 `privilege == 0` 断言保留。

T-01 没有新增 OS 接口或恢复代码；`restore_thread_context`/`resume_current_thread` 的现有约定只做了编译级回归，未执行运行验证。

验证结果：

```text
SMP=1 VSCHED2_DIR=target/vdso-inputs/vsched2 make build A=apps/coroutine_test
SMP=1 VSCHED2_DIR=target/vdso-inputs/vsched2 make build A=apps/thread_test
SMP=4 VSCHED2_DIR=target/vdso-inputs/vsched2 make build A=apps/coroutine_test
SMP=4 VSCHED2_DIR=target/vdso-inputs/vsched2 make build A=apps/thread_test
```

四条均完成 B-API 编译。**O2 记录时没有执行 `make run`、T05 或 B-RUN**；当时还没有 handler，C8 的 `trap_entry` 仍要求 K/handler 登记，所以这些编译结果不证明 K 保存/恢复、handler 或 trap 运行正确。

## O3 实施记录（2026-12-22）

O3 的 H-01/H-02/S-01～S-04/D-02 已落地；O3 初始版本仍把所有现有请求委派给子服务任务，不保留 `new_handler` 或旧的 `block_on(vsched2_trap_handle)` 路径：

- `modules/trampoline/src/vsched2/handler.rs`：每 CPU 通过现有异步创建入口和 `block_on` 创建 handler，显式设 pid=0、优先级 0、初始关中断，断言初始为 `Coroutine`；Future 包裹同步 C7 入口，Arc 由 per-CPU 静态槽保活，调用 `register_trap_handler` 并检查返回值。
- `modules/trampoline/src/vsched2/service.rs`：全局请求队列按 `axconfig::SMP × 256` 预分配，编译期核对 RISC-V64 槽大小 328 B；`SpinNoIrq` 只保护短临界区，队列满在写槽前返回，锁释放后才 `wake`。
- 服务派发任务全局一个，分配一个内核阻塞队列号并等待；每次醒来排空请求队列，释放队列锁后创建子服务任务，不等待子任务运行。
- 子服务任务按原任务 pid 查目标 `Executor` 后创建并首次发布；`task=None` 的内核外部中断按内核空间（pid=0）处理，该归属已由用户确认。Executor 的 Arc 随子服务 Future 保活到完成发布；创建/发布失败按 panic 处理。
- `modules/taskctx/src/task.rs` 新增 `TaskInner::update_trap_frame`：只改写任务已保存的 `TrapFrame`，保留 `StackCtx` 和其中 `kstack` 的所有权；子服务任务在 `complete_trap` 前写回，`complete_trap` 返回 false 时记录告警且不重试。
- 中断源清源在进入 `trap_entry` 前完成：现有定时器路径在 `slow_path_entry` 调用 `raw_trap_entry` 前 `set_oneshot_timer(u64::MAX)` 解除 STIP，服务任务按普通可中断内核任务运行。外部中断的 PLIC ack 仍是平台 TODO，接入时必须沿用“先清源、再进入 trap_entry”的顺序，不能把清源留给服务任务。

静态核对确认：`TrapInfo::handle` 只做栈上 `TrapFrame` 复制、固定槽入队和短锁，不调用 `block_on`、任务创建、分配器或阻塞锁；请求不持有 `TrapInfo` Box；`TrapInfo::dealloc` 仍由 C7/C8 调用一次；旧阻塞处理函数已删除。O2/O3 的 K、handler、派发任务和子服务任务都从 `Coroutine` 开始，没有新增初始 Thread。

验证结果：

```text
SMP=1 VSCHED2_DIR=target/vdso-inputs/vsched2 make build A=apps/coroutine_test
SMP=1 VSCHED2_DIR=target/vdso-inputs/vsched2 make build A=apps/thread_test
SMP=4 VSCHED2_DIR=target/vdso-inputs/vsched2 make build A=apps/coroutine_test
SMP=4 VSCHED2_DIR=target/vdso-inputs/vsched2 make build A=apps/thread_test
```

四条均编译通过。`SMP=1 VSCHED2_DIR=target/vdso-inputs/vsched2 make run A=apps/coroutine_test LOG=info` 的修复前试运行到达主核初始化完成后的调度入口，随后在 C8 `switch_vspace()` 断言 `PROCESS_INFO_TABLE[1].vspace` 为空（`left: 1, right: 0`）而中止。该任务来自已有的 `Executor::spawn_raw` 内核主任务（`KERNEL_EXECUTOR_ID=1`），不是 O3 新增的 handler/派发任务。后续按用户确认将内核任务 pid 对齐为 0，见下一节；这条失败记录保留为修复前证据。

## 内核 PID 对齐与运行验证记录（2026-12-22）

按用户确认，将 `KERNEL_EXECUTOR_ID` 从 1 改为 0，使内核执行器及其直接创建的内核任务 pid 与 C8 `PROCESS_INFO_TABLE` 的内核项（索引 0）一致。`Executor::spawn_raw`、`executor::new_kernel_task`/`new_kernel_task_init` 和 `KERNEL_EXECUTOR.new_ktask` 继承该值；用户进程仍由 `process_init` 从 1 开始分配。带目标用户 pid 的子服务任务仍按原任务 pid 运行，O3 的 handler 和派发任务显式写 0 的路径不受影响。该修改与 O3 实现分开提交。

默认日志关闭时，四条编译命令均通过：

```text
SMP=1 VSCHED2_DIR=target/vdso-inputs/vsched2 make build A=apps/coroutine_test
SMP=1 VSCHED2_DIR=target/vdso-inputs/vsched2 make build A=apps/thread_test
SMP=4 VSCHED2_DIR=target/vdso-inputs/vsched2 make build A=apps/coroutine_test
SMP=4 VSCHED2_DIR=target/vdso-inputs/vsched2 make build A=apps/thread_test
```

运行结果：

- `SMP=1` 的 `coroutine_test` 以 `LOG=info` 构建并运行到 `test passed!`，随后正常关闭；日志出现两次 `into timer irq handler`/`on_timer_tick`，且没有 panic。结合代码审计，内核外部定时器 trap 经 handler、全局请求队列、派发任务和子服务任务提交业务处理；该次运行未执行用户来源 trap，也没有验证 K 恢复用户现场。
- `SMP=4` 的 `coroutine_test`（默认日志关闭）运行到 `test passed!` 并以退出码 0 结束。
- `SMP=1` 的 `thread_test`（`LOG=info`）执行到 `a = 23` 后，在 C8 报 `no runnable kernel work: idle registration is implemented in C9`；`SMP=4` 的同一测例（默认日志）也在该位置未完成，30 秒超时。`thread_test` 的 `sleep`/等待段需要 C9 idle，属于 O4 前置，不能作为 O3 失败。
- `SMP=4` 的 `coroutine_test` 在 `LOG=info` 下构建失败：`rust-lld` 报 `R_RISCV_JAL out of range`，引用 `trampoline::arch::riscv::fast_path_entry` 和 `slow_path_entry`。默认日志关闭时同一四核构建通过；这是当前 trap vector 跳转范围与日志代码体积的约束，需单独处理。

结论：内核任务 pid=1 的调度阻塞已解除；O3 的定时器 trap 委派路径在单核有实测证据，`coroutine_test` 单核和四核均通过。多核多 handler 并发、用户来源 trap、K 恢复，以及需要 idle 的线程 `sleep` 场景仍未完整验证，T05/B-RUN 尚未整体通过。

内核 pid=0 的 `current_executor()` 查找已于 2026-12-23 补齐：内核任务直接返回 `KERNEL_EXECUTOR`，不再依赖 `PID2PC[0]` 是否已由 `load_app` 等路径登记。`SMP=1` 和 `SMP=4` 的 `coroutine_test` 均重新构建并运行到 `test passed!`（退出码 0）；该测例没有直接调用 `current_executor()`，因此这些运行结果只用于回归，不能单独证明新增分支。代码见 `modules/executor/src/api.rs`。

2026-12-23 按用户确认补齐子服务收尾：`executor::exit` 清理进程/线程记录后改为调用调度器 `exit_current`，不再直接写 `Exited`；O3 trap 子服务完成 `complete_trap` 和控制流返回后调用 `executor::exit(0)`，清理 `new_ktask` 登记的 `signal_modules` 项并由调度器退出。原任务由 `complete_trap` 发布，随后恢复。`SMP=1` 的 `LOG=info` 构建运行到 `test passed!`，日志出现 `exit task id 6/107/108/109/110` 等子服务退出记录，无 panic；`SMP=1`、`SMP=4` 的默认日志构建和运行也都到 `test passed!`（退出码 0）。`thread_test` 仍受 C9 idle 阻塞。内核任务构造与退出接口的对应见 [A8](../../../design/os-adaptation/a8-sched-api-integration.md#内核任务构造与退出接口)。

2026-12-23 随后按 Q-017 统一纯内核任务登记：新增 `executor::new_kernel_task`（pid=0、内核地址空间、不登记 `signal_modules`/`TID2TASK`、不自动发布）和 `executor::new_kernel_task_init`（启动期使用内核页表 token、初始 `Running`）；handler 和 trap 派发任务改写前者，K 和 boot 改写后者；`Executor::new_ktask_init` 删除，原来初始化期的 `block_on` 辅助也删除。旧 `IS_ASYNC`、TAIC 路径仍是进程内内核任务，保留 `new_ktask` 到 A5/O5 处理；O3 子服务继续使用目标 `Executor::new_ktask`。`SMP=1`、`SMP=4` 的 `coroutine_test` 均构建并运行到 `test passed!`；`thread_test` 仍受 C9 idle 阻塞。退出接口统一问题见 [Q-018](../../../questions.md)，其决定记录在 [A8 的任务类别与统一退出](../../../design/os-adaptation/a8-sched-api-integration.md#任务类别与统一退出)。

### 2026-12-24：四核委派基线与 A8-O1b-3 回归

- 修改前（`d22fac5`）：四核 `LOG=info` 仍在 fast/slow 入口报 `R_RISCV_JAL out of range`。改用默认日志构建 `coroutine_test`，QEMU 加 `-d exec,int -D target/a8-pre.trace`，以同次 ELF 的 `rust-nm -nC` 对照。hart 0–3 均有 `s_timer`；派发 Future（`ffffffc080284a88`）、子服务 Future（`ffffffc08028554c`）和 `executor::exit`（`ffffffc080235f9e`）反复执行，最终 `test passed!`。这是委派路径证据，不是逐请求完成计数。
- 修改后：`SMP=1/4` 分别执行 `VSCHED2_DIR=target/vdso-inputs/vsched2 make run A=apps/coroutine_test`，均 `test passed!`、退出码 0。单核另加 `LOG=info` 也通过，任务 6、107、108、109 等以 `KernelOnly` 调用统一退出。未直接覆盖 `task=None` 外部中断、进程内服务或用户线程退出。
- 两种核数的 `make build A=apps/thread_test` 均通过；C8 未提供 C9 idle，本次未重跑线程等待，B-RUN 尚未整体验收。

### 2026-12-26：主线 6023746 四核栈回收复测

OS `a181559` 已用 `tail` 修复入口跳转范围。当前固定同级 `../vsched2` 的 PR #19 合并版本（含 C9、C10），上方 C8 命令仅供历史对照。执行 `SMP=4 VSCHED2_DIR=../vsched2 make build A=apps/coroutine_test LOG=info`，生成日志确认 `SMP=4 CPU_NUM=4 log=1`、匹配固定 SHA、从同级目录编译。链接通过，同一镜像在四核 QEMU 下串行运行三次（每次限时 20 秒）。

- 三次均输出 `test passed!` 且退出码为 0，但三次均有其他核 panic，均不通过。第 1、2 次明确出现 `unreaped active stack`（`src/stack/handler.rs:162`）；第 3 次明确出现 `idle must be registered before scheduling`（`src/idle.rs:65`）。第 1 次另有串口交错，未按残缺文本归因。
- 新增的 `reap_stacks()` 位于 idle 循环；`run_coroutine` 的 `poll` 返回后仍未直接回收。Trap 恢复到在途 `poll` 后连续选中带栈任务是待验证假设，未采集逐核栈移交序列。O4 仍需登记每核 idle，不能将缺少登记与栈断言视为同一原因。

### 2026-12-26：O4 方案 B（OS 侧）

使用 `VSCHED2_DIR=../vsched2`、`LOG=info`、`SMP=1/4` 分别 `make build A=apps/coroutine_test` 和 `make build A=apps/thread_test`，四组编译通过。单核协程镜像启动报 `register_idle_task rejected Ready/Coroutine idle on CPU 0`；QEMU 返回 0 仍判失败。`6023746` 的 `IdleTasks::register` 要求 Thread，`ready` 仅接受 Thread/Trap。未绕过登记，也未尝试用其余镜像验收等待。

待调度器支持首次 Coroutine 后重建并复测：每核仅登记一次，首次 poll 保持关 IRQ，RISC-V 在 SIE=0 下 WFI、本地 timer 有效，唤醒后允许派发；检查 K 优先、idle 不入普通队列、Thread/Trap 恢复和线程等待。逐核检查 panic，不能只看退出码。

已知未处理项：

- 进程内服务注销时不再解包信号记录，但仍通过 `current_executor()` 查 `PID2PC`；原进程先删除该项时仍会失败，见 [Q-016](../../../questions.md)。
- 用户来源 trap 的 `exit` 系统调用应退出 K 中保存的用户任务，而普通 trap 子服务退出只恢复用户任务；两者语义不同，以及遗留 `IS_ASYNC` 分支，均留待 A5/O5。
- 外部中断的 PLIC ack 仍是平台 TODO；当前只有定时器路径在 `slow_path_entry` 的 `set_oneshot_timer(u64::MAX)` 中完成入口前清源，外部中断接入时必须遵守同一顺序。

## OS 与 vsched2 的验证分工

- vsched2 C6/C7/C8 主机测试覆盖 K 登记/私有槽、handler 队列绑定、0/1/-1 消费、`complete_trap`、调度循环/栈交接和 C8 内核冒烟等库内逻辑；它们不创建真实 per-CPU OS K、不执行 OS 的 handler 路径，也不验证 OS 请求队列和任务生命周期。
- OS B4 必须覆盖这些库测试看不到的部分：每 CPU 实际创建/登记、K 无栈现场与内核任务带栈保存、trap vector 分支、线程/协程返回、请求队列容量、派发任务、目标 vspace 创建、现场写回和完成发布。
- C8 已提供 K 无栈现场、线程恢复和协程返回的库侧约定；O2/O3 接线已完成，B-RUN 已取得 `coroutine_test` 单/四核的部分通过结果；线程等待和 C9 的 idle 仍未完成。用户来源 trap、最小用户入口由用户另验，不纳入本周 T05。性能测试不并入本组验证。

## 不能由本组证明的内容

- 用户来源 trap/K 的真实保存/恢复、K 无栈现场与内核任务带栈保存的分离；本组编译通过和单核 timer 运行不能代替用户来源 trap 验证。
- 请求队列和多 handler 的多核并发、全局阻塞队列压力场景尚未补测；单核 timer 委派已通过，但不能替代多核验证。
- idle 的主/次核登记、WFI 唤醒、每核 timer 和 K 优先；必须等 C9/T06。
- 用户来源 trap、目标用户任务库、跨进程接收和完整用户调度器；分别为 A5/A6/O5/O6。
- 现场写回 Q-015 的决定只保留副本并补内部写回接口；当前真实运行只覆盖内核来源 timer trap（通常没有用户现场写回目标），带返回值的用户 trap 写回仍需后续运行确认。
