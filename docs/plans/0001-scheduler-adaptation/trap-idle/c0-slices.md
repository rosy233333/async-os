---
status: approved
applies_to:
  - modules/trampoline
  - modules/taskctx
  - modules/executor
  - modules/runtime
  - modules/axhal
  - apps
---

# C0：trap/idle 组实施切片（O2/O3/O4）

> 本文件是 [0001](../README.md) 阶段 C 的 trap/idle 组切片，只覆盖 O2/O3/O4。路径见 [B1](../../../analysis/os-adaptation/trap-idle/b1-path-mapping.md)，接口见 [B2](../../../analysis/os-adaptation/trap-idle/b2-interface-changes.md)，依赖见 [B3](../../../analysis/os-adaptation/trap-idle/b3-change-inventory.md)，验证见 [B4](../../../analysis/os-adaptation/trap-idle/b4-validation.md)。

## 门禁与当前状态

- A3/A4 已于 2026-12-22 通过组评审（`decided`）；B-API 已切至 C8 `c3ac7fc` 并完成 1/4 核编译，C9 尚未到达。
- B1–B4 已于 2026-12-22 按用户审阅意见评审，本文件同日批准；Q-015 已关闭，采用保留请求槽 `TrapFrame` 副本并补内部写回接口的方案。K 的初始上下文已决定为 `Coroutine`，C8 的登记检查已解除。B/C 已补入 C8-04/09/10 的无栈 K 现场和线程/协程返回契约，**该 C8 增量已确认**。
- **O2/O3 已实现并完成 1/4 核编译**，O4/idle 尚未开始。C8 的 `trap_entry` 已解除普通 trap 门禁，但仍要求 K/handler 已登记；内核任务 pid 已对齐为 0，`SMP=1/4` 的 `coroutine_test` 已运行通过（`SMP=1` 日志确认定时器 trap 委派），`thread_test` 仍受 C9 idle 阻塞，T05/B-RUN 未整体通过。
- 每段实现必须先有通过的 B 文档和本 C0 条目；C9 到达后还需要按 A1 重新生成对应 wrapper，不混用旧生成物。

## C8 栈与返回的共同约束（O2/O3）

- **K-02**：K 不占内核栈；用户 trap（同步异常或中断）的完整现场独立保存到 K，保存不调用会取当前栈的 `set_stack_ctx`；`run_shadow_task` 在当前内核调度栈恢复，不读取 `K.thread_stack()`。该栈仍归调度器，下一次用户 trap 回收。内核 trap 仍用带栈保存，二者不能混用；两类 trap 仍都会更换 `sscratch` 的预保存栈。在用户态处理的中断（`privilege == 1`）仍不实现。
- **T-01**：Thread 恢复保持关中断；yield/block/park 包装和未来初始 Thread 的启动包装调用 `resume_current_thread()`；协程内 resched 后恢复原在途 poll，线程上下文恢复后要求 `context_type` 回到 `Coroutine`，C8 在 poll 返回后检查；OS 不提前释放活动栈。O2/O3 的任务都从 `Coroutine` 开始。

## O2：trap 入口与 per-CPU K

| 项 | 内容 |
|---|---|
| 目标 | 为每 CPU 创建并登记 K；trap 入口按保存现场的 `SPP` 区分用户 trap（同步异常或中断）/K 与内核 trap；用户 K 保存完整现场但不取栈，内核 trap 保存到当前内核任务并保留原栈；保持 C8 B-API、fast path 1024 和 T-01 的语义；`privilege == 1` 的用户态处理中断仍不支持 |
| 覆盖差异 | K-01、K-02、P-01（T-01 共同） |
| 前置 | C8 `c3ac7fc`、O0/O1、A3/A2、B1–B4 和本 C0；C8 增量已确认；运行还需 O2/O3 实现后的 B-RUN |
| 接口影响 | OS 侧新增 per-CPU K 存储/登记、初始 `Coroutine`+空业务 Future 的 K 任务、无栈与带栈两种 trap 现场保存路径；调用 `register_shadow_task`/`current_shadow_task`；不改变 vsched2 API，不新增 `from_user` 参数，不为 K 做 context type 特判 |
| 实施范围 | K 以空业务 Future 创建、不占内核栈、不要求初始 `Running`（只不为 `Exited`）、优先级最低；登记后由调度器置 `Running`；K 独立 trap 现场与生命周期；主/次核 K 创建和登记；arch slow path 分类、K 无栈保存与内核 trap 带栈保存；初始化失败 panic；核对 T-01 |
| 不做 | 不实现 handler/请求队列/派发任务（O3）；不实现 idle（O4）；不修改 C8 的 `kschedule`/栈池内部实现或用户任务库；不把用户来源 trap 的运行验收纳入本周 |
| 验证 | B4 的 O2：1/4 核编译、代码/反汇编核对、K 数量和登记失败路径、K 无栈/内核带栈保存分支；T05 需在 O3 完成后执行 |
| 完成标准 | C8 上 OS 编译并通过 K 登记；每 CPU K 创建/登记路径明确且唯一；K 现场和栈的两种保存分支符合 A3；未执行项在 B4 明确标为未跑；不以编译替代 trap 运行 |
| 回退 | 回退 O2 的相关代码/生成物；不保留半登记的 K；普通 trap 回到未登记即拒绝的状态，不能为了“能编译”绕过登记或恢复旧阻塞 handler |

## O3：handler、请求队列与服务派发任务

| 项 | 内容 |
|---|---|
| 目标 | 每 CPU 创建/登记 handler；`TrapInfo::handle` 不阻塞，按 Q-012 将委派请求放入全局固定队列；单个全局派发任务等待调度器阻塞队列并创建一次性子服务任务；子服务任务只处理一条请求并调用一次 `complete_trap` |
| 覆盖差异 | H-01、H-02、S-01～S-04、D-02（T-01 共同） |
| 前置 | O2；C8 handler/complete/block queue API；A3/A2、Q-012/Q-015；B1–B4 和本 C0；C8 增量确认；运行还需 O3 实现后的 B-RUN |
| 接口影响 | 使用 `register_trap_handler`、`trap_handler`、`complete_trap`；OS 内部新增预分配请求队列、派发任务和内核阻塞队列号；不新增 vsched2 请求管理 API；handler 仍按 C8 的 0/1/-1 语义，任务从 `Coroutine` 开始 |
| 实施范围 | handler 通过不自动发布的纯内核构造入口 `executor::new_kernel_task` 初始化（12/23 起取代 `block_on` 调用异步 `new_ktask`）、保存 Arc 并登记；初始中断状态关中断；`TrapInfo::handle` 替换旧阻塞路径，O3 初始所有现有请求返回 `1`；请求槽/容量/无分配入队；派发任务、唤醒和排空；按目标 pid 创建/发布子服务任务；按 Q-015 补内部现场写回和一次完成；失败/生命周期处理；核对 handler/子服务的线程返回和协程返回（T-01） |
| 不做 | 不实现 O4 idle；不实现用户任务库/用户调度器（A5）和接收队列（A6）；不把用户来源 trap 计入本轮验收；不引入与 Q-012 冲突的 handler 内任务创建 |
| 验证 | B4 的 O3：1/4 核编译、handler 内无阻塞路径静态核对、队列槽/容量断言、调用点和 Arc 生命周期审查、T-01 返回语义核对；T05 已做部分运行验证，线程等待仍需 C9 idle |
| 完成标准 | C8 接口调用完整，旧 `new_handler` 无回退，handler 内没有任务创建/阻塞调用；O3 初始全部委派；请求队列/派发/完成路径符合 Q-012/Q-015；T05 的运行范围、通过项和未通过项明确记录 |
| 回退 | 回退 O3；不保留 handler 内动态创建或不一致的半委派；不能把旧 `block_on` 处理作为隐藏回退，因为 C7/C8 已删除 `new_handler` 且 A3 要求 handler 非阻塞；回退后普通 trap 回到未登记即拒绝的状态 |

## O4：idle 登记与选择

| 项 | 内容 |
|---|---|
| 目标 | C9 到达后，每 CPU 创建/登记只在内核的 idle；异步包装 `idle_entry`；保证开中断 WFI、无任务选择、K 优先、主/次核初始化和 timer 唤醒 |
| 覆盖差异 | L-01、L-02；A4 |
| 前置 | C9 接口；C8/C9 可运行版本；O0/O1/A4、B1–B4 和本 C0；C9 后按 A1 重新生成对应 wrapper |
| 接口影响 | 等 C9 提供 `api::idle_entry() -> !` 和 `register_idle_task(cpu_id, task) -> bool`；OS 侧创建/登记 per-CPU idle，不再创建 `SCHEDULER_WAIT_CONTEXT`；当前 C8 不存在这两个 API |
| 实施范围（C9 后） | 主/次核创建 idle、使用实际 `cpu_id`、登记失败 panic；idle 的 Future 包装、pid=0/最低优先级/开中断；平台 timer 和 WFI 唤醒核对；启动顺序 |
| 不做 | 不在 C9 前实现或伪造 idle 入口；不为用户进程 idle；不改用户调度器；不把旧等待上下文当降级实现 |
| 验证 | 当前不可编译/执行；C9 后按 B4 的 T06（主/次核登记、WFI、时钟唤醒、K Ready 优先、idle 不入队）验证 |
| 完成标准 | C9 到达前不能标 O4 完成；到达后每 CPU 唯一 idle、只在内核、开中断 WFI 和每核 timer 验证通过 |
| 回退 | 回退 O4 代码；保留现有等待上下文删除状态，不为了跑通而重新引入旧等待容器；若 C9 不配套，停在未实现状态 |

## 实施顺序与停止条件

1. A2/A3/B1–B4/C0 的 C8 增量已确认（K-02 无栈现场、T-01 线程/协程返回），按该契约开工。
2. O2 已完成 K-01/K-02/P-01 的实现和 1/4 核编译；K 登记、无栈/带栈保存分支已进入代码，T05 仍未执行。
3. O3 已实现并完成 1/4 核编译；Q-015 的写回接口已落到代码和 B4；当前全部委派，后续再分析 syscall 的非阻塞部分。T05 已完成部分运行验证；线程等待仍需 C9 idle，未整体通过。
4. O4 只在 C9 到达并完成 B-API 重生成后开始；不能提前用 C8 生成物伪装 idle 接口。

任何时候不得绕过 C8 对 K/handler 登记的普通 trap 前置条件、不得在 handler 内执行子服务创建、不得以编译结果替代 T05/T06 运行结论。外部标记/发布仍由用户决定，本文件不预写 vsched2 的改动。

后续工作：分析当前系统 syscall 处理流程哪些实际不会阻塞；实际不阻塞的保留当前 `block_on` 处理实现，会阻塞的交给子服务任务。该分析不改变 O3 当前全部委派的实现范围，结果同步回 A3/B2/B3。
