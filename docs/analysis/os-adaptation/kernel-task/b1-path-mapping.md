---
status: reviewed
applies_to:
  - scripts
  - vdso
  - vdso_output
  - modules/trampoline
  - modules/taskctx
  - modules/task_api
  - modules/executor
  - modules/runtime
  - Cargo.toml
---

# B1：内核任务组的路径映射（O0/O1）

> 范围：A1、A2、A7 形成的内核任务组，对应 O0/O1。A3–A6 的 B 文档由 trap/idle 组和用户边界另补，不在本文。基线：async-os 代码 `c8653c3`、当前文档 `439ad01`；vsched2 B-API `4f71a0d6`；vDSO 模板 `dca791d9`。A1/A2/A7 已于 2026-12-21 通过组评审，O0/O1 已按 C0 实施；本文保留实施前路径基线，结果见 [B4](b4-validation.md)。C7 B-API 切换后的记录见 B4，本文不重写 O0/O1 的 C6 分析。

## 入口链

```text
scripts/gen-vdso.sh（O0 已实现）
  └── vdso_crate_template/build_vdso（dca791d9）
        ├── libvsched2.so
        └── vdso_output/libvsched2（宿主 wrapper）
              ├── vdso/build.rs 校验（O0 已实现，不再生成）
              └── vdso/src/lib.rs: include .so、load_and_init、VAR 大小
                    └── executor::init → vdso::init
                          └── init_trampoline → init_vsched2 → kernel_init_main
```

## 差异清单

| 编号 | 目标（来源） | 实施前实现/缺失 | 代码锚点 | 关闭点 |
|---|---|---|---|---|
| G-01 独立生成入口 | `scripts/gen-vdso.sh` 在 cargo 前生成；生成器内部工具可自主选择（A1） | 只有 `vdso/build.rs` 在编译中调用 `build_vdso`；无脚本 | `vdso/build.rs:4-11`、`vdso/Cargo.toml:26`、`.gitignore:8` | T01/T02 |
| G-02 固定输入 | 固定 vsched2 SHA、模板 SHA、helper、toolchain、`CPU_NUM/SMP`；写 stamp（A1） | 当前只固定 toolchain/feature；模板与 vsched2 由工作区决定；helper 已由 `4f71a0d6` 同步到 `dca791d9` | `vdso/build.rs:4-9`、`vdso/Cargo.toml:26`、`vdso_output/VDSO_STAMP`（目标） | T01 |
| G-03 生成物路径 | 生成的两个 Cargo.toml 不写死绝对路径；生成器或脚本规范化（A1） | `vdso_output/libvsched2/Cargo.toml:6` 指向绝对 vsched2 路径；生成 wrapper 也有绝对路径 | `vdso_output/libvsched2/Cargo.toml`、`vdso_output/vdso_wrapper/Cargo.toml` | T01 |
| G-04 build.rs 只校验 | 无产物/stamp 不匹配时失败，不再生成（A1/Q-006） | `vdso/build.rs` 仍会生成，可能造成脚本竞争 | `vdso/build.rs:1-12` | T01 |
| G-05 重新生成 wrapper | 以 `4f71a0d6` 的 C6 接口生成 `.so`、wrapper、vtable 和符号表 | `vdso_output` 仍是旧接口，Task vtable 是旧参数集 | `vdso_output/libvsched2/src/api.rs`、`vdso_output/vdso_version.map` | T01/T02 |
| N-01 内核 vtable | 注册 `Irq` vtable，保持 Task/Stack/Context/TrapInfo/SMP/VSpace/UserData 注册 | `init_vsched2` 只注册 7 个 vtable，没有 `Irq` | `modules/trampoline/src/vsched2/mod.rs:703-719` | 编译检查；T02 |
| N-02 初始化顺序 | 主核安装 logger、`vdso::init`，再注册 vtable/`kernel_init_main`；次核不重复注册全局 vtable（A1/A7） | 现有顺序已可用；生成物重建后需再次确认 | `modules/executor/src/api.rs:13-16`、`modules/trampoline/src/init_api.rs:6-19`、`modules/runtime/src/lib.rs:143` | T03 |
| T-01 状态/action | 调度器四态 + `SchedAction`；OS 不设置普通任务状态（A2） | 旧 Task 映射含 `Blocking`/`Waked`，没有 `set_action` | `modules/trampoline/src/vsched2/mod.rs:28-108`、`modules/taskctx/src/task.rs:48-55` | 编译/T04 |
| T-02 状态锁 | `state`/`set_state`/`set_action` 由调用方持锁；OS 独立锁、不可重入（A2） | 只有 `SpinNoIrq` 状态锁，没有 `state_lock_*` API | `modules/trampoline/src/vsched2/mod.rs`、`modules/taskctx/src/task.rs:127` | 编译；B1 代码审计 |
| T-03 上下文类型/恢复 | `context_type` 与 `restore_thread_context`/`restore_trap_context`；无 `is_coroutine`/`restore_context`（A2） | 旧 `restore_context`/`is_coroutine`；`restore_from_stack_ctx` 仍在 task_api | `modules/trampoline/src/vsched2/mod.rs:169-195`、`modules/trampoline/src/task_api.rs:447-495` | 编译/T04 |
| T-04 协程/线程 Waker | `poll(cx)`；`current_task_waker()` + `park_current()`；等待队列只保存 Waker（A2） | 无参 `poll` 内部造 Waker；线程等待仍涉及状态写入 | `modules/trampoline/src/vsched2/mod.rs:197-215`、`modules/taskctx/src/lib.rs:56-99` | T04；C8 运行时 |
| T-05 优先级 | 内核任务直接 `sched_status.priority`，超出 0–15 时按端点处理（Q-005） | `priority()` 恒为 0；TaskInner 默认优先级 1 | `modules/trampoline/src/vsched2/mod.rs:110-113`、`modules/taskctx/src/task.rs:248-251`、`:289-292` | 编译；边界测试 |
| T-06 任务字段 | `action`、`wake_data: AtomicU64`、IRQ state `usize`、状态锁元数据（A2） | `TaskInner` 没有这些目标字段；IRQ 状态仍由旧 guard 类型表示 | `modules/taskctx/src/task.rs:127`、`:148`、`:155-156` | 编译；T04 |
| T-07 等待/让权路径 | 等待队列、定时器、线程让权/阻塞/退出不再写 OS 状态；改用调度器 API/Waker（A2） | `wait_list`/`timers`/`task_api` 仍在写 `Blocking` 或直接设置状态 | `modules/task_api/src/wait_list.rs:48-55`、`modules/task_api/src/timers.rs:17-23`、`modules/trampoline/src/task_api.rs:328-358` | 代码审计；T04 |
| T-08 线程栈/返回值 | 保留 `thread_stack`/`set_return_value`；栈指针与移交责任在 C4/C8 落地（A2） | 现有 `thread_stack` 从 `StackCtx` 取 `kstack` 并 `Box::into_raw` | `modules/trampoline/src/vsched2/mod.rs:218-222`、`:245-261` | B1/O1 核对；C8 运行验证 |
| I-01 内核 Irq 实现与注册 | OS 实现 `Irq` 并 `init_vtable_Irq`；vDSO 内核副本可完成 `disable/restore`（A1） | 无 `Irq` 的 OS 实现和注册 | `modules/trampoline/src/vsched2/mod.rs:703-719`、`modules/trampoline/src/init_api.rs:6-19` | 编译/T02 |
| V-01 构建与测例 | 生成脚本、最小内核 app、分阶段测试入口（A7） | 脚本缺失；默认 `make` 构建未调用生成；现有 app 仍是 `apps/coroutine_test`/`apps/thread_test` | `Makefile:33`、`Makefile:128`、`README.md:3`、`scripts/make/test.mk` | T01–T04 |

## 不在本组

- A3/A4/A5/A6 及 O2–O6 的 trap、K、handler、idle、用户调度器和接收队列路径。
- vsched2 C7–C10 对 `TrapInfo`、`Context`、`register_trap_handler`、`complete_trap`、`idle` 等接口的后续修改；每次接口变化后重新生成 wrapper。
- C4/C8 的完整栈交接：当前组只记录接口落点，真实换栈和回收在 C8/B-RUN 验收。
- 用户来源 trap 和最小用户入口；本周不在范围。

## 下一步

本表与 [B2](b2-interface-changes.md) 的接口差异、[B3](b3-change-inventory.md) 的改动依赖、[B4](b4-validation.md) 的验证编号一起使用。A1/A2/A7、B1–B4 和 [C0](../../../plans/0001-scheduler-adaptation/kernel-task/c0-slices.md) 已于 2026-12-21 评审通过；O0/O1 已完成生成与 B-API 编译，运行验收等 C8，记录见 [B4](b4-validation.md)。
