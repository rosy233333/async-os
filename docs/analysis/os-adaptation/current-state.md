---
status: draft
applies_to:
  - modules/trampoline
  - modules/taskctx
  - modules/task_api
  - modules/executor
  - vdso
---

# async-os 现状与调度器接入点

> 基线：`/home/rosy/桌面/async-os`，commit `b3bd9c2`（代码自 `40ba018` 起未变，之后只有文档提交），worktree 干净，无 tag。本文只描述 OS 现状；vsched2 需要补的接口和验证见 [OS 契约](../../../../vsched2/doc/analysis/scheduler-refactor/os-contract.md)，OS 侧改动见 [required-changes.md](required-changes.md)。

> **后续进展（2026-12-21）**：O0/O1 已实施；`vdso/build.rs` 现在只校验，生成入口为 `scripts/gen-vdso.sh`，内核 `Task` 已适配 C6 接口。本文保留 `b3bd9c2` 基线，不反映这些变化；最新路径映射、接口和验证见 [B1](kernel-task/b1-path-mapping.md)–[B4](kernel-task/b4-validation.md)。

## 仓库与构建

- 工作区：`async-os` 是独立 Git 仓库，`vdso_output/libvsched2` 通过 `vdso/build.rs` 从 `../../vsched2` 生成；`vdso_output/libvsched2/src/api.rs` 保存的是生成的 vtable/符号偏移。
- 运行入口：`README.md` 给出 `SMP=4 CPU_NUM=4 make run`；默认 `A=apps/coroutine_test`。
- `SMP` 是 OS 的 CPU 数，`CPU_NUM` 是 vsched2 的 `mut_cfg`；两者必须一致。
- 当前 `cargo check -p trampoline` 在依赖解析阶段失败：`/home/rosy/.cargo` 为只读，Cargo 无法创建 `axerrno` 的 checkout；这是环境问题，不能据此判断源码可编译。
- `apps/vdso_scheduler_ktest/` 只有预编译 `.bin/.elf`，没有 `Cargo.toml`/`src`；`testcases/riscv64_linux_musl/vdso_scheduler_*` 也是预编译二进制。
- `scripts/make/test.mk` 引用 `scripts/test/app_test.sh`，但当前 `scripts/test/` 不存在；没有可直接运行的新调度测试套件。

## 内核侧接入链

```text
async-os boot
  └── trampoline::init_trampoline
        ├── executor::init
        │     ├── vdso::init：加载/映射 libvsched2.so，准备 VVAR
        │     └── UTRAP_HANDLER / KERNEL_EXECUTOR
        └── trampoline::vsched2::init_vsched2
              ├── init_vtable_Context/SMP/Stack/Task/TrapInfo/UserData/VSpace
              └── libvsched2::kernel_init_main
```

关键文件：

| 位置 | 作用 | 现状 |
|---|---|---|
| `async-os/modules/trampoline/src/vsched2/mod.rs:26` | `impl libvsched2::Task for Task` | 旧接口：`Blocking`、`is_coroutine`、通用 `restore_context`、无参 `poll`、无 `set_action`/`set_wake_data`/IRQ state |
| `async-os/modules/trampoline/src/vsched2/mod.rs:341` | `Context::into_user` | 构造 `TrapFrame::init_user_context(raw_run_task, ustack)` 后 `user_return`，直接进 `run_task` |
| `async-os/modules/trampoline/src/vsched2/mod.rs:366` | `Context::into_user_context` | 存在，供内核直接恢复用户线程 |
| `async-os/modules/trampoline/src/vsched2/mod.rs:381` | `TrapInfo` | `from_task` 读 `taskctx::Task::trap_frame`；`handle` 用 `block_on`；`new_handler` 动态创建 `KERNEL_EXECUTOR` 任务 |
| `async-os/modules/trampoline/src/vsched2/mod.rs:703` | `init_vsched2` | 注册旧 vtable；只创建 init stack/task，没有 per-CPU K、handler、idle 登记 |
| `async-os/modules/trampoline/src/arch/riscv/mod.rs:31` | trap vector/slow path | 所有 trap 都保存到 `current_task` 的 `StackCtx(CtxType::Interrupt)`，再 `raw_trap_entry(1/0, 0)` |
| `async-os/modules/trampoline/src/arch/riscv/mod.rs:149` | 保存 trap | `current_task().set_stack_ctx(...)`；没有用户态发生的内核态 trap 与内核态 trap 的区分 |
| `async-os/modules/trampoline/src/vsched2/task.rs:7` | 线程让权 | `TrapFrame::thread_ctx` → `raw_thread_entry`，依赖旧 `raw_thread_entry` ABI |
| `async-os/modules/taskctx/src/lib.rs:56` | `wakeup_task` | 用 `Blocking/Waked` + `libvsched2::api::push_task` |
| `async-os/modules/task_api/src/wait_list.rs:52` | 等待队列 | 把任务设为 `TaskState::Blocking` |
| `async-os/modules/task_api/src/timers.rs:20` | 定时唤醒 | 把任务设为 `TaskState::Blocking` |
| `async-os/modules/executor/src/executor.rs:401` | 用户进程创建 | `process_init`、`push_task_into_process`、`TaskInner::new_user` |
| `async-os/vdso/src/lib.rs:74` | VVAR 映射 | `VVAR` 大小由 `VvarData` 计算；`MemIfImpl` 负责 map/alloc |
| `async-os/vdso/src/vsched2.rs:1` | 用户态 vDSO 初始化 | 空实现，没有用户态 vtable/Context/Stack/Task 初始化 |
| `async-os/vdso/build.rs:1` | 生成 `vdso_output` | 从 vsched2 构建 `.so` 和 `libvsched2` wrapper；工具链固定为 `nightly-2026-05-26` |

## 当前任务/状态模型

`taskctx::TaskState`（`async-os/modules/taskctx/src/task.rs:48`）为：

```text
Running / Runable / Blocking / Waked / Blocked / Exited
```

目标 vsched2 只使用 `Running / Ready / Blocked / Exited`，并用 `SchedAction` 表达阻塞/让权意图。当前 OS：

- `Task::state` 把 `Blocking` 映射为 `libvsched2::TaskState::Blocking`，`Waked` 映射为 `Ready`；
- `Task::set_state` 反向映射；
- 等待队列/定时器直接把任务置 `Blocking`；
- `wakeup_task` 处理 `Blocking → Waked`、`Blocked → Runable`；
- 没有 `SchedAction` 字段/接口。

这意味着 OS 不是简单改几个方法名：阻塞路径、唤醒协议和 `TaskState` 都要跟着目标调度器改。

## 现有测试资产

### 内核侧

| 测例 | 覆盖 | 现状 |
|---|---|---|
| `apps/coroutine_test` | 100 个协程、`Mutex`、`yield_now`、`join` | 默认 `make run` 应用；走旧内核调度路径 |
| `apps/thread_test` | 线程 `yield_now`、`Mutex`、`sleep`、`join` | 依赖 `thread-api` |
| `apps/echoserver` | 网络、spawn、阻塞 I/O | 依赖网络 `net` |
| `apps/user_boot` | 用户进程 `init_user`/`wait` | `TESTCASES` 当前只启用 `hello_world` |
| `apps/vdso_scheduler_ktest` | 旧 vDSO 调度器测试 | 只有预编译 `.bin/.elf`，源码缺失；字符串显示旧 `__vdso_add_scheduler` API |

### 用户侧

| 测例 | 覆盖 | 现状 |
|---|---|---|
| `user_apps/std_thread_test` | 用户态 `spawn_async`/`yield_now` | 使用 `user-lib`/TAIC，不是 vsched2 用户调度器 |
| `user_apps/syscall_test`、`pipetest`、`batch_syscall` | 系统调用/管道/批处理 | 不是调度器测试 |
| `user_apps/vdso_test` | vDSO 用户测试 | 主体被注释，当前 `main` 为空 |
| `testcases/riscv64_linux_musl/vdso_scheduler_*` | 旧用户 vDSO 调度测试 | 预编译；调用 `__vdso_add_scheduler` 等旧符号；不在 `test_all.sh` 中 |

## 关键结论

1. **内核侧有旧 vDSO 适配，但接口是旧版**：Task/TrapInfo/Context 都直接实现了旧 vsched2 trait；目标接口变化会直接导致编译不通过。
2. **用户态 vDSO 调度器没有接上**：`vdso/src/vsched2.rs` 为空，`ContextImpl::into_kernel` 在 kernel 中 panic，`into_user` 直接 `raw_run_task`；用户进程仍用 `user-lib`/TAIC 或内核直接调度。目标“每进程一个用户 Scheduler”是当前仓库最大的缺口。
3. **K 不存在**：trap 入口把所有 trap 保存到 `current_task`，没有 per-CPU K、`current_shadow_task` 或用户态发生的内核态 trap 区分。
4. **idle 不存在**：没有 `register_idle_task`、per-CPU idle 任务、WFI 循环或“无任务选 idle”的路径。
5. **接收队列/IPC 还没接入**：`wakeup_task` 直接 `push_task`，`executor` 用 `push_task_into_process`；没有 VVAR 接收队列、优先级更新或跨进程新接口。
6. **测试不可复现**：关键 scheduler 测试只有旧二进制，源码/构建入口缺失；现有 app 测例覆盖协程/线程/网络，但不覆盖新 K、idle、接收队列和用户调度器。

## 相关文档

- [OS 侧改动清单](required-changes.md)
- [OS 测试计划](test-plan.md)
- [调度器侧 OS 契约](../../../../vsched2/doc/analysis/scheduler-refactor/os-contract.md)
