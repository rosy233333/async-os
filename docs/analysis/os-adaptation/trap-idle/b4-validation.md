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

> 验证编号和通过边界沿用 [A7](../../../design/os-adaptation/a7-test-build.md) 和 [A3](../../../design/os-adaptation/a3-trap-k-handler.md)/[A4](../../../design/os-adaptation/a4-idle.md)；本文件把 [B1](b1-path-mapping.md) 的差异编号映射到验证方式，不另定一套验收。本文件已按 2026-12-22 审阅意见评审；C8 B-API 已同步并完成 1/4 核编译，并已补入 C8-04/09/10 的验证项（C8 增量已确认）。**O2 已实现并完成编译，O3/O4 尚未开始**；首轮 B-API 的生成/编译记录在[首轮 B4](../kernel-task/b4-validation.md)。C8 已到达，但 OS 的 B-RUN 和 C9 的 idle 运行验证仍未执行，不能把下面的未来验证命令记成已通过。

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
| H-01 handler 创建/登记 | 1/4 核编译；审查每 CPU handler 数量、实际 `cpu_id`、Future 入口、通过 `block_on` 创建、初始 pid/状态/优先级/IRQ 状态、Arc 存活、`register_trap_handler` 返回值；T05 验证 handler 运行 | O3、C8 handler API、C8 运行 | 每 CPU 一个 handler；初始中断状态关中断；登记成功后为 `Blocked`；handler 不创建任务 |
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
| O3 编译 | C8 pin、1/4 核、现有 app；检查 handler/队列/派发/完成调用和 T-01 返回路径；C8 库测试另行报告 | 待实现 |
| O4 编译 | 需要 C9 提供 idle API；当前不可编译 | **阻塞** |
| T05/B-RUN | O2/O3 完成后实际 trap/委派/完成；用户来源 trap 另列 | **不可执行** |
| T06/B-FULL | C9 后的 idle/无任务/clock/K Ready | **不可执行** |

基线命令仍使用固定版本检出，例如：

```text
SMP=1 VSCHED2_DIR=target/vdso-inputs/vsched2 make build A=apps/coroutine_test
SMP=1 VSCHED2_DIR=target/vdso-inputs/vsched2 make build A=apps/thread_test
SMP=4 VSCHED2_DIR=target/vdso-inputs/vsched2 make build A=apps/coroutine_test
SMP=4 VSCHED2_DIR=target/vdso-inputs/vsched2 make build A=apps/thread_test
```

`make run` 的 T05 要等 O2/O3 的 K/handler/队列接线完成；T06 还要等 C9。C8 已到不代表这些运行验证已执行。

## O2 实施记录（2026-12-22）

O2 的 K-01/K-02/P-01 已落地：

- `modules/trampoline/src/vsched2/shadow.rs`：每个 CPU 创建并登记 K；K 用 `new_ktask_init` 创建为空业务 Future 的 `Coroutine`，优先级设为 15，Arc 由静态 per-CPU 槽保存；主/副核初始化在 `kernel_init_main`/`kernel_init_secondary` 之后调用登记。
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

四条均完成 B-API 编译。**没有执行 `make run`、T05 或 B-RUN**；当前还没有 handler，C8 的 `trap_entry` 仍要求 K/handler 登记，所以这些编译结果不证明 K 保存/恢复、handler 或 trap 运行正确。

## OS 与 vsched2 的验证分工

- vsched2 C6/C7/C8 主机测试覆盖 K 登记/私有槽、handler 队列绑定、0/1/-1 消费、`complete_trap`、调度循环/栈交接和 C8 内核冒烟等库内逻辑；它们不创建真实 per-CPU OS K、不执行 OS 的 handler 路径，也不验证 OS 请求队列和任务生命周期。
- OS B4 必须覆盖这些库测试看不到的部分：每 CPU 实际创建/登记、K 无栈现场与内核任务带栈保存、trap vector 分支、线程/协程返回、请求队列容量、派发任务、目标 vspace 创建、现场写回和完成发布。
- C8 已提供 K 无栈现场、线程恢复和协程返回的库侧约定；OS 的 B-RUN、C9 的 idle 和 O2/O3 接线仍是运行验收前置。用户来源 trap、最小用户入口由用户另验，不纳入本周 T05。性能测试不并入本组验证。

## 不能由本组证明的内容

- 普通 trap/K 的真实保存/恢复、K 无栈现场与内核任务带栈保存的分离；本组编译通过不能代替 OS B-RUN。
- handler 在真实中断下不阻塞、请求队列在多核并发下不丢唤醒；必须等 O2/O3/B-RUN。
- idle 的主/次核登记、WFI 唤醒、每核 timer 和 K 优先；必须等 C9/T06。
- 用户来源 trap、目标用户任务库、跨进程接收和完整用户调度器；分别为 A5/A6/O5/O6。
- 现场写回 Q-015 的决定只保留副本并补内部写回接口，实际写回正确性仍需代码审查和 B-RUN 中带返回值的 trap 最终确认；没有真实 trap 前不把设计路径记作运行结果。
