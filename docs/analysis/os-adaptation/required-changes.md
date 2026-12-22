---
status: draft
applies_to:
  - modules/trampoline
  - modules/taskctx
  - modules/task_api
  - modules/executor
  - vdso
---

# async-os 适配改动清单

> 本文只列 **OS 仓**要改的内容；调度器仓的接口/ABI 义务见 [OS 契约](../../../../vsched2/doc/analysis/scheduler-refactor/os-contract.md)。两项工作分开评审、分计划；本文不预设 vsched2 的 C 切片顺序。

> **基线提醒**：本文是阶段 A 之前的初步分析（基线 `b3bd9c2`，代码自 `40ba018` 起未变）。文中曾出现的 `trap_entry` 新增 `from_user`、idle 由 OS 自己实现 `wfi` 循环等表述已按 vsched2 `884115f` 修正；以 [OS 契约](../../../../vsched2/doc/analysis/scheduler-refactor/os-contract.md) 和 [设计索引](../../design/os-adaptation/README.md) 为准。B 阶段已产出 B1–B4；其中 O0/O1 已完成生成与 B-API 编译，运行验收等 C8，记录见 [B4](kernel-task/b4-validation.md)。

## 分组的依赖关系

```text
O0 重新生成 vDSO 绑定
 ├─> O1 Task/状态/action 适配
 │     ├─> O2 trap 入口与 K
 │     │     └─> O3 handler / 子服务任务
 │     └─> O5 用户态调度器接入
 ├─> O4 idle 登记与选择
 ├─> O6 接收队列 / IPC
 └─> O7 测试与构建入口
```

O0 必须先做，否则旧 wrapper 的函数偏移和 vtable 参数会与新 vsched2 不匹配。O1 是 O2/O4/O6 的共同前置；O5 与 O2/O3 可以并行，但依赖 O0/O1。

## O0：重新生成 vDSO 绑定

| 项 | 内容 |
|---|---|
| 文件 | `async-os/vdso/build.rs`、`async-os/vdso_output/libvsched2/src/api.rs`、`async-os/vdso_output/libvsched2.so`、`async-os/vdso_output/vdso_wrapper` |
| 现状 | `vdso/build.rs` 从 `../../vsched2` 构建；`libvsched2/src/api.rs` 用硬编码偏移注册函数，`VdsoVTable` 只有旧的 `init_vtable_Task/Stack/Context/TrapInfo/SMP/VSpace/UserData` |
| 目标 | 用新版 vsched2 重新生成 `.so` 和 wrapper；`VdsoVTable` 增加 `init_vtable_Irq`、新的 `Task` 参数、`register_idle_task`/`current_shadow_task` 等符号；不能手改偏移 |
| 理由 | 新增/删除 vDSO 函数会移动所有偏移；旧 wrapper 会把错误的函数指针注册进 vtable |
| 验证 | 对比生成的符号表与 vsched2 的 `VdsoVTable`；在 kernel/user 两侧各跑一次 vtable 初始化；`cargo check -p trampoline` 通过 |
| 风险 | `vdso/build.rs` 的 toolchain 固定为 `nightly-2026-05-26`；vsched2 的构建工具链变化时要同步，否则生成失败 |

## O1：Task、TaskState 与 SchedAction

| 项 | 内容 |
|---|---|
| 文件 | `modules/trampoline/src/vsched2/mod.rs`、`modules/taskctx/src/task.rs`、`modules/taskctx/src/lib.rs`、`modules/task_api/src/*`、`modules/executor/src/*` |
| 现状 | `Task` 实现有 `Blocking`、`Waked`、`is_coroutine`、无参 `poll`、通用 `restore_context`；没有 `set_action`、`context_type`、`restore_thread_context`/`restore_trap_context`、`set_wake_data`、`state_lock_acquire/release`、`set/get_irq_state`；`is_kernel` 恒为 `true`；`priority` 恒为 `0` |
| 目标 | 按目标 `Task` trait 补齐；`TaskState` 内部不再把 `Blocking` 暴露给调度器；用 `SchedAction` 表达 block/yield/exit；等待队列/定时器改用调度器 Waker（协程 `poll(cx)`，线程 `current_task_waker`/`park_current`）；`context_type` 返回 `Thread`/`Coroutine`/`Trap`；`restore_thread_context`/`restore_trap_context` 分离；`poll(&self, cx)` 使用传入 `cx` |
| 子项 | 1. `TaskInner` 增加 action 字段和 get/set；2. `context_type` 由 `StackCtx`/K 类型决定；`utrap_frame` 不参与；3. `restore_trap_context` 根据保存的 `sstatus.SPP` 选择 `user_return` 或 `preempt_return`；4. `is_kernel` 用任务创建类型而非恒 true；5. `set_wake_data` 增加 TCB `u64` 字段；6. IRQ state 用 `usize` |
| 理由 | 旧状态机与目标调度器的状态/action 语义不一致；不改会在 `set_state(Blocking)`、`is_coroutine`、`poll` 签名处直接编译失败或运行错误 |
| 验证 | Task 接口契约测试；协程/线程 yield/block/exit；多核阻塞唤醒；`is_kernel` 对内核、用户、K、idle 分别正确 |
| 依赖 | O0 |

**注意**：不能在 `Task::state` 里把 `Blocking` 简单映射成 `Ready` 就算完成。目标调度器依赖 `set_action` 在“尚未阻塞”时正确处理提前唤醒；OS 的 `WaitTaskList`/`timers`/`wakeup_task` 要一起改为调度器 Waker；线程等待用 `current_task_waker` + `park_current`。

## O2：trap 入口与 per-CPU K

| 项 | 内容 |
|---|---|
| 文件 | `modules/trampoline/src/arch/riscv/mod.rs`、`modules/trampoline/src/vsched2/mod.rs`、`modules/taskctx/src/task.rs` |
| 现状 | `slow_path_entry` 把 trap 保存到 `current_task` 的 `CtxType::Interrupt`，统一 `raw_trap_entry(1/0, 0)`；没有 K，没有用户态发生的内核态 trap 与内核态 trap 的区分 |
| 目标 | OS 创建 per-CPU K 并 `register_shadow_task(cpu_id, task) -> bool` 登记；用户态发生的内核态 trap：通过 `current_shadow_task()` 取已登记的 K，把 trap 上下文保存到 K；内核态 trap：保存到当前内核任务；`privilege == 1` 的用户态中断保持未实现 |
| 关键缺口 | 当前 `raw_trap_entry(trap_type, privilege)` 只有“trap 后特权级”；用户态 trap 与内核 trap 的 trap 后特权级都是 0。目标由 `trap_entry` 读取更新前的 `IN_KERNEL` 区分，OS trap 入口用 `sstatus.SPP` 选择保存到 K 还是当前任务；不需要新增 `from_user` 参数 |
| 理由 | K 的所有权、地址空间和直接恢复（Q-049/Q-058/Q-072）要求 trap 入口保存到 K，而不是 U；否则内核仍会覆盖用户任务 TCB |
| 验证 | 用户态系统调用/缺页：K 保存、handler、`run_shadow_task` 恢复；内核态异常：当前内核任务；用户态中断：仍未实现；K 的 pid/地址空间正确 |
| 依赖 | O0、O1 |

## O3：handler 与子服务任务

| 项 | 内容 |
|---|---|
| 文件 | `modules/trampoline/src/vsched2/mod.rs`、`modules/trampoline/src/init_api.rs`、`modules/executor/src/*` |
| 现状 | `TrapInfo::new_handler` 动态 `KERNEL_EXECUTOR.new_ktask`；`TrapInfo::handle` 用 `block_on(vsched2_trap_handle)`，会阻塞；没有 boot 时每 CPU 一个 handler 的固定池 |
| 目标 | 启动阶段每 CPU 创建一个 handler（固定队列 cpuid，不阻塞，循环取 TrapInfo）；另创建一个全局专用内核服务派发任务和一个全局请求队列。`TrapInfo::handle(task, is_shadow) -> isize`：`0` 未委派/handler 唤醒，`1` 请求已入队/派发任务随后创建子服务任务，`-1` 失败暂时 panic；耗时/阻塞/跨 vspace 的创建不在 handler 内完成，handler 只复制请求入队并返回；派发任务创建的子服务任务只处理一条 TrapInfo，不访问 `TrapWaitQueue`，可阻塞/中断，从创建起属于目标 vspace，不在任务内切换 vspace，可以在一个 vspace 中创建属于另一个 vspace 的子服务任务（Q-012 方向 2） |
| 子项 | 1. `init_vsched2` 为每个 CPU 创建 handler，并创建单个全局服务派发任务、全局请求队列和一个内核态调度器阻塞队列；2. `TrapInfo::handle` 不 `block_on`、不调用任务创建路径，只复制调度器给出的 trap 信息并入队；3. 派发任务通过调度器阻塞队列被多个 handler 唤醒，在 handler 外创建子服务任务并转移 TrapFrame/TrapInfo 的拷贝或所有权；4. handler/子服务任务的 CPU 亲和性（`TaskInner.cpu_set`）；全局派发任务不按 CPU 复制；5. 请求槽大小与容量、队列满、派发任务阻塞、多个 handler 共用阻塞队列的唤醒竞态 |
| 理由 | 目标 I-02/I-13：handler 不阻塞；阻塞/跨 vspace 必须移出 handler，否则 trap 队列会卡住 |
| 验证 | 简单系统调用 inline；handler 委派不进入任务创建路径、不等待；缺页/阻塞在子服务任务；跨 vspace trap 由目标 vspace 子服务任务处理；单个全局派发任务接收所有 CPU 的请求；请求队列满/派发阻塞的失败路径；handler 数量 = CPU 数 |
| 依赖 | O2 |

## O4：idle 任务

| 项 | 内容 |
|---|---|
| 文件 | `modules/trampoline/src/vsched2/mod.rs`、`modules/trampoline/src/init_api.rs`、`modules/taskctx/src/task.rs`、`modules/taskctx/src/kstack.rs` |
| 现状 | 没有 idle 任务；删除 `SCHEDULER_WAIT_CONTEXT` 后没有“无任务等待”路径 |
| 目标 | 每 CPU 一个内核 idle 任务：OS 用 `api::idle_entry() -> !` 创建 pid=0 的 Task（不要求独立内核栈，可用协程上下文），通过 `register_idle_task(cpu_id, task) -> bool` 登记；idle 不进就绪/阻塞队列，不贡献优先级；就绪/接收队列都空时由内核选择 idle；只在内核设置（Q-069/Q-074） |
| 子项 | 1. 创建 idle Task 并登记；2. `kschedule`/`uschedule` 无任务时选择 idle；3. `trap_entry` 对 K/idle 的 Ready 不放入就绪队列；4. idle 被中断时上下文保存在 idle 自身 TCB |
| 理由 | Q-018/Q-063/Q-069；idle 的生命周期/栈由 OS 创建，选择由调度器管理 |
| 验证 | 无任务进入 WFI；时钟中断唤醒；idle 中断不进入就绪队列；用户调度器空时进入内核选 idle；每 CPU 独立 idle |
| 依赖 | O0、O1 |

## O5：用户态调度器接入（最大缺口）

| 项 | 内容 |
|---|---|
| 文件 | `vdso/src/vsched2.rs`、`vdso/src/lib.rs`、`modules/trampoline/src/vsched2/mod.rs`、`user-lib`/`uruntime`（或新用户运行时） |
| 现状 | `vdso/src/vsched2.rs` 空；`ContextImpl::into_kernel` 在 kernel 中 panic；`ContextImpl::into_user` 直接 `raw_run_task`；用户进程仍用 `user-lib`/TAIC，不是 vDSO 用户调度器 |
| 目标 | 每进程一个用户 Scheduler；用户态初始化 vtable（Task/Stack/Context/TrapInfo/SMP/IRQ/UserData）；`kschedule` 通过 `into_user` 进入 `uschedule` 第 1 步；用户调度器选任务后 `run_task`；用户任务被 trap 时进入 K |
| 子项 | 1. 用户态 `Context` 实现：`into_kernel`（trap_entry 参数 2）、`into_user`（uschedule 入口，不是 raw_run_task）；2. 用户态 `Task`/`Stack`/`TrapInfo` vtable；3. `Init` 时调用 `user_init` 并注册用户 vtable；4. 用户运行时的 `yield_now`/`block`/`spawn` 接到用户 Scheduler；5. `raw_uschedule` 符号/入口 |
| 理由 | A2/B1 的核心：内核不替用户调度器选用户任务；当前仓库没有这条路径 |
| 验证 | 用户进程内 spawn/yield/block；进程选择；用户 trap 返回；用户调度器只选本进程任务 |
| 依赖 | O0、O1、O2 |

**注意**：如果先只做 O2/O3 而不做 O5，内核 trap/K 可以工作，但“每进程一个用户调度器”仍不成立。O5 应作为独立工作流评审。

## O6：接收队列、唤醒与进程生命周期

| 项 | 内容 |
|---|---|
| 文件 | `modules/taskctx/src/lib.rs`、`modules/executor/src/executor.rs`、`modules/trampoline/src/vsched2/mod.rs`、`vdso/src/lib.rs` |
| 现状 | `wakeup_task` 直接 `libvsched2::api::push_task`；`executor` 用 `push_task_into_process`；没有 VVAR 接收队列、优先级或跨进程新接口 |
| 目标 | 同进程/内核 `wake`/`wake_task` 保持签名，只限制语义；跨进程写目标进程 VVAR 接收队列；接收方 `uschedule` 搬运、写 TCB；容量默认 16，满时返回失败；`process_init`/`process_drop` 管理接收队列生命周期 |
| 子项 | 1. `Task::set_wake_data(u64)` TCB 字段；2. 新跨进程唤醒 API（不修改旧 `wake_task` 签名）；3. VVAR `RECEIVE_QUEUES` 按 pid 索引、容量/溢出；4. `uschedule` 第 1 步搬运；5. `process_drop` 清空/无引用 |
| 理由 | D-003/D-005/Q-065；发送方不能直接推目标就绪队列，也不能跨进程调用目标 `Task` |
| 验证 | 同进程 wake 回归；跨进程一对一/批处理；无在线任务；满时失败；任务指针生命周期；`process_drop` 无残留 |
| 依赖 | O0、O1 |

## O7：测试与构建入口

| 项 | 内容 |
|---|---|
| 文件 | `apps/*`、`user_apps/*`、`testcases/*`、`scripts/test/*`、`Makefile`/`scripts/make/test.mk` |
| 现状 | 只有旧 app 测例；`vdso_scheduler_ktest` 源码缺失；`testcases` 的 vDSO 调度二进制是旧 API；`scripts/test/app_test.sh` 缺失；`user_boot` 只启用 `hello_world` |
| 目标 | 增加可复现的 kernel/user 调度测试；修复 test runner；把新测例加入 `test_all.sh`/`user_boot` 的 TESTCASES；删除或更新旧预编译测试 |
| 验证 | 见 [test-plan.md](test-plan.md) |
| 依赖 | O0–O6 |

## 不能由 OS 单独完成的部分

以下属于 vsched2 侧，不能写进 OS 改动清单：

- `Task`/`TrapInfo`/`Context`/`Irq` 的目标签名和 vtable 生成；
- `current_shadow_task`、`register_idle_task` 等公共 API 的语义；
- VVAR 布局/容量、接收队列结构；
- `trap_entry` 参数/ABI 的最终定义；
- 调度器的 K/idle/接收队列内部实现和测试。

这些内容见 [调度器侧 OS 契约](../../../../vsched2/doc/analysis/scheduler-refactor/os-contract.md)。未来计划应至少分成两个工作流：**vsched2 C 切片** 与 **async-os 适配切片**；OS 工作流可以依赖某个 vsched2 接口版本，但不应把 OS 代码混入 vsched2 的 C 切片。

## 相关文档

- [async-os 现状](current-state.md)
- [OS 测试计划](test-plan.md)
- [调度器侧 OS 契约](../../../../vsched2/doc/analysis/scheduler-refactor/os-contract.md)
