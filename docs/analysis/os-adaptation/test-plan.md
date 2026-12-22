---
status: draft
applies_to:
  - modules/trampoline
  - modules/taskctx
  - modules/task_api
  - modules/executor
  - vdso
---

# async-os 调度测试计划

> 本文只覆盖 **OS 侧**测例与运行入口；vsched2 仓库内的 B4 验证方案不在这里重复。测试目标是为 [OS 改动清单](required-changes.md) 的 O0–O6 提供可复现验证。

> **执行进展（2026-12-21）**：O0/O1 已生成并完成 B-API 编译；本页关于旧调度路径和旧测例的描述是基线材料。生成与编译记录见 [B4](kernel-task/b4-validation.md)，B-RUN 尚未执行。

## 现状

| 类别 | 资产 | 状态 | 问题 |
|---|---|---|---|
| 内核协程 | `apps/coroutine_test` | 可运行（旧调度路径） | 100 协程/Mutex/yield/join，但不覆盖 K/idle/接收队列 |
| 内核线程 | `apps/thread_test` | 可运行（旧调度路径） | `thread-api`，不能覆盖协程分支 |
| 网络/spawn | `apps/echoserver` | 可运行 | 适合回归，不针对新接口 |
| 用户进程 | `apps/user_boot` | 可运行 | `TESTCASES` 只启用 `hello_world` |
| 旧 vDSO 内核测试 | `apps/vdso_scheduler_ktest/*.bin/.elf` | 只有二进制 | 源码缺失；字符串显示旧 `__vdso_add_scheduler` API |
| 旧 vDSO 用户测试 | `testcases/riscv64_linux_musl/vdso_scheduler_*` | 只有二进制 | 旧 API；`test_all.sh` 未包含 |
| 用户线程/协程 | `user_apps/std_thread_test` | 可运行 | 使用 `user-lib`/TAIC，不是 vsched2 用户调度器 |
| 用户 syscall/IPC | `user_apps/syscall_test`、`pipetest`、`batch_syscall` | 部分可运行 | 不覆盖调度器 |
| vDSO 用户测试 | `user_apps/vdso_test` | 空/注释 | 需要重写 |
| 测试 runner | `scripts/test/app_test.sh` | 缺失 | `scripts/make/test.mk` 引用它 |

构建入口：`SMP=4 CPU_NUM=4 make run`；切换 app 用 `A=apps/thread_test` 等。当前 `cargo check -p trampoline` 受只读 `/home/rosy/.cargo` 阻塞，不是源码结论。

## 测试分层

### T0：编译与 vtable 契约

| 测试 | 目的 | 方式 |
|---|---|---|
| `cargo check -p trampoline` | Task/TrapInfo/Context 实现与当前 libvsched2 匹配 | 可写 `CARGO_HOME` 环境；失败要区分依赖网络/缓存与源码错误 |
| vtable 生成检查 | 新 `VdsoVTable` 包含所有 init 函数/符号 | 对比 `vdso_output/libvsched2/src/api.rs` 与 vsched2 导出的 vtable |
| 内核初始化 | `init_vtables` + `kernel_init_main` 不空指针 | QEMU 启动到第一个任务 |

### T1：内核 Task/状态/action

| 测试 | 场景 | 期望 |
|---|---|---|
| `coroutine_test` | 100 协程 + Mutex + yield + join | 不丢唤醒、不重复入队、最终计数正确 |
| `thread_test` | 线程 yield/block/sleep/join | 线程上下文恢复；阻塞/唤醒正确 |
| 优先级 | 两个不同优先级任务就绪 | 每次取最高优先级；同优先级 FIFO |
| `context_type` | Thread/Coroutine/Trap 三类任务 | 三类恢复分支正确；`is_coroutine` 不再被调用 |
| `set_action` 提前唤醒 | 任务尚未阻塞时被唤醒 | 只改 action，不重复入队 |
| 退出/清理 | 任务 `Exited`/`dealloc` | 不留在队列；引用释放 |

### T2：trap 与 K

| 测试 | 场景 | 期望 |
|---|---|---|
| 用户态系统调用 | 用户任务 `ecall` | K 保存 trap 上下文；handler 处理；`run_shadow_task` 返回用户 |
| 用户态缺页 | 用户缺页 | 子服务任务/异步处理；K 不被覆盖 |
| 内核态异常 | 内核任务 trap | 保存到当前内核任务，不使用 K |
| 用户态中断 | `privilege == 1` | 保持未实现；不误走 K |
| K 跨核完成 | handler 在另一 CPU 完成，目标核睡眠 | 先写结果/Ready；不主动 IPI；目标核由时钟中断唤醒并恢复 K |
| K 嵌套/再次 trap | K 恢复前再次 trap | 同核不出现第二个 K；新 trap 排队 |
| handle 返回语义 | 简单/委派/失败 | `0` handler 唤醒；`1` 请求入队、handler 不唤醒、由服务派发任务创建子服务任务；`-1` handler 暂时 panic；不 `block_on` |
| 委派请求与服务派发 | 多个 CPU 的 handler 同时委派、请求队列满、派发任务被创建路径阻塞 | handler 不进入任务创建路径；请求槽只含调度器传入的 trap 信息副本，自包含且不引用 TrapInfo；入队后由队列/派发任务/子服务任务持有；多个 handler 通过同一调度器阻塞队列唤醒一个全局派发任务，缓存/合并通知不丢失；满队列在入队前返回 `-1`；仅子服务任务调用一次 `complete_trap` |
| 子服务任务 | 耗时/阻塞/跨 vspace | 只处理一条 TrapInfo；不访问 TrapWaitQueue；可阻塞/中断；从创建起属于目标 vspace；不在任务内切换 vspace；可以在一个 vspace 中创建属于另一个 vspace 的子服务任务 |

### T3：idle

| 测试 | 场景 | 期望 |
|---|---|---|
| idle 登记 | 每个 CPU `register_idle_task(cpu_id, ...)` | 每 CPU 一个 pid=0 内核 idle；使用实际 cpu_id，不假定主核 0；不要求独立栈，栈所有权随上下文 |
| 时钟中断每核 | `SMP=4`，每核 idle WFI | 每个核都能被本地 timer 中断唤醒，不依赖主核广播 |
| 无任务 | 就绪/接收队列都空 | 选 idle，WFI；不自建等待上下文 |
| K Ready 优先 | K Ready + 无就绪任务 | 先恢复 K，不进入 idle |
| 用户调度器空 | `uschedule` 无本进程任务 | `into_kernel`，内核选 idle；不在用户态运行 idle |
| idle 中断 | idle 运行中 trap | 上下文保存在 idle 自身 TCB；Ready 但不入就绪队列 |
| 用户 idle 禁止 | 用户进程/每进程每 CPU | 不创建用户 idle（Q-069） |

### T4：用户态调度器（O5 完成后）

| 测试 | 场景 | 期望 |
|---|---|---|
| 用户 spawn | 用户进程内 `spawn_async`/`yield` | 用户调度器选任务；不经过内核替用户选 |
| 用户 block/wake | 用户 `Mutex`/等待 | 任务状态/action 正确；唤醒后恢复 |
| 进程选择 | 两个进程有不同优先级任务 | 内核选进程；用户调度器只选本进程任务 |
| 用户 trap 返回 | 用户任务被 trap | K 恢复后继续原用户位置；用户调度器状态不被覆盖 |
| 用户 vtable | 用户态 Context/Task/Stack/TrapInfo/IRQ | vtable 初始化正确；`into_kernel`/`into_user` 不 panic |

### T5：接收队列/IPC

| 测试 | 场景 | 期望 |
|---|---|---|
| 同进程 wake 回归 | `wake`/`wake_task` | 接口不变；只唤醒同进程用户任务/内核任务 |
| 跨进程一对一 | 发送方写目标接收队列 | 目标 `uschedule` 搬运；写 TCB；目标任务运行 |
| 无在线任务 | 目标进程无就绪/运行任务 | 内核按接收队列优先级选进程；目标搬运 |
| 满队列 | 填满 16 条 | 插入返回失败；不 panic/不静默丢 |
| 优先级 | 发送方更新接收队列优先级 | 进程选择反映；搬空后重置最低 |
| 生命周期 | `process_drop` | 队列空/无残留任务指针；无悬挂引用 |

### T6：多核与栈

| 测试 | 场景 | 期望 |
|---|---|---|
| `SMP=4` 协程/线程 | 4 核并发 yield/block | 无丢失唤醒/重复入队 |
| 跨核 K | 用户 trap + handler 在另一核 | K 指针/地址空间正确；目标核时钟唤醒 |
| 栈池 | 多核线程/协程切换 | 每 CPU 栈池独立；不跨核复用 |
| 用户栈 | `into_user` 取 ustack | 调度模块仍访问用户态 `StackHandler`；per-CPU |

## 构建矩阵

| 维度 | 取值 | 说明 |
|---|---|---|
| `SMP` | 1、4 | 单核简化；4 核覆盖 per-CPU K/idle/栈/接收队列 |
| `CPU_NUM` | 1、4 | 必须与 `SMP` 一致 |
| features | `multitask`、`thread-api`、`irq`、`monolithic`、`net` | 按 app 选择；`thread-api` 覆盖线程路径，`multitask` 覆盖协程 |
| app | `coroutine_test`、`thread_test`、`echoserver`、`user_boot` | 回归；`user_boot` 需启用新用户测试 |
| 架构 | riscv64（主） | 当前 Makefile 默认；x86_64 后续再评估 |
| 模式 | release（默认）、debug | debug 日志会改变时序，不能替代 release |

## 需要新增/修复的测试入口

1. **`apps/vdso_scheduler_ktest/src`**：补齐源码和 `Cargo.toml`；覆盖内核 vDSO API（Task/TrapInfo/idle/K）。
2. **`user_apps/vdso_scheduler_*`**：补齐源码；不要只保留旧 `__vdso_add_scheduler` 二进制。
3. **`user_apps/vdso_test`**：重写为空实现以外的真实测试（vtable、VVAR、用户调度）。
4. **`testcases` 调度测试**：把新二进制加入 `test_all.sh`，或改为独立 `run_scheduler_tests.sh`。
5. **`scripts/test/app_test.sh`**：补齐或改 `scripts/make/test.mk` 指向新 runner。
6. **`apps/user_boot`**：`TESTCASES` 增加 `vdso_scheduler_user_test`/`std_thread_test` 等，避免只跑 `hello_world`。
7. **CI/本地命令**：至少记录 `SMP=1 CPU_NUM=1 make run A=apps/coroutine_test` 和 `SMP=4 CPU_NUM=4 make run A=apps/thread_test` 两条；用户测试需要 `A=apps/user_boot`。

## 不能自动化的部分

- K 与用户调度器的交错（用户保存状态时 trap）：需要 QEMU/断点注入或外部测例。
- 跨 vspace 子服务任务：需要两个地址空间和用户缺页/系统调用。
- 无在线任务的接收队列：需要进程调度与 IPC 协同。
- 时钟中断恰好发生在最后一次检查与 WFI 之间：需要定时器/QEMU 注入；失败可能是时序而非逻辑。

## 与 vsched2 测试的分工

- **vsched2 B4**：不依赖 OS 的接口契约、队列/状态机、vtable/编译检查。
- **OS T0–T6**：依赖 QEMU、真实 trap/进程/地址空间；不能放进 vsched2 仓的单元测试。
- 两者共享场景名（如 K 跨核、idle、接收队列满），但实现和运行环境分开；未来计划也应分成两个工作流。

## 相关文档

- [async-os 现状](current-state.md)
- [OS 改动清单](required-changes.md)
- [调度器侧 OS 契约](../../../../vsched2/doc/analysis/scheduler-refactor/os-contract.md)
