---
status: reviewed
applies_to:
  - vdso
  - vdso_output
  - modules/trampoline
  - modules/taskctx
  - modules/task_api
  - modules/executor
---

# B2：内核任务组的接口变化表（O0/O1）

> 唯一目标接口来源是 vsched2 `4f71a0d6` 的 `src/interface.rs` 和生成 API；本文只列 O0/O1 的 OS 适配影响。A1/A2/A7 的完整设计见 [设计索引](../../../design/os-adaptation/README.md)，路径见 [B1](b1-path-mapping.md)。当前 B-API 已于 2026-12-22 切换到 C7 `5cad8c6`，删除 `TrapInfo::new_handler` 并新增 handler 登记/完成接口；C7 记录见 [B4](b4-validation.md)，本文的 C6 表保留为 O0/O1 历史基线。

## 生成生成物的接口变化

| 项 | 旧生成物 | `4f71a0d6` 目标 | 原因 | 受影响 OS 文件 |
|---|---|---|---|---|
| `init_vtable_Task` 参数 | 旧 `Task` trait 的 14 个函数 | 目标 `Task` 的 20 个函数（含状态锁、action、`context_type`、拆分恢复、`poll(cx)`、wake data、IRQ state 等） | 方法增删会改变 vtable 顺序和参数个数 | `vdso_output/libvsched2/src/api.rs`、`modules/trampoline/src/vsched2/mod.rs` |
| `Irq` | 无 | 新 `Irq` trait（`disable`/`restore`）及 `init_vtable_Irq` | 共享代码不再依赖 `kernel_guard` | `modules/trampoline/src/vsched2/mod.rs`、OS IRQ 实现 |
| `init_log`/日志 ABI | 旧日志接口 | C ABI 字节回调；`init_vdso_vtable` 自动初始化（PR #16） | 不跨镜像传 Rust trait object | `vdso/build.rs`、日志初始化路径；用户侧 A5 |
| K API | 无 | `register_shadow_task`/`current_shadow_task` 等 C6 导出 | K 由 OS 创建并登记到内核私有槽 | `modules/trampoline/src/vsched2/mod.rs`（O2 才使用） |
| 生成符号表 | `vdso_version.map` 不含新符号 | 按目标接口和 `src/api.rs` 生成；含 unsafe 接口 | 新旧 wrapper 不能混用 | `vdso_output/vdso_version.map`、生成脚本 |

> C6 仍保留 `TrapInfo::new_handler` 和 `Context::into_user_context`；它们的删除分别属于 C7/C8，不属于 O0/O1。不能用 C10 终版清单要求当前 B-API。

## 类型级变化

| 类型 | 旧 OS 内部 | 目标 | 原因 |
|---|---|---|---|
| `TaskState` | `Running/Runable/Blocking/Waked/Blocked/Exited` | 调度器只看到 `Ready/Running/Blocked/Exited`；OS 内部暂留 `Blocking`/`Waked`，不得暴露 | 阻塞意图由 `SchedAction` 表达，删除过渡态（A2） |
| `SchedAction` | 无 | `JustBlock`、`Yield`、`Block(id)`、`Exit`，与状态共用锁 | 调度器在一个临界区完成状态/action 交接 |
| `ContextType` | `is_coroutine() -> bool` | `Thread`/`Coroutine`/`Trap` | 区分协程、线程、trap；K 为 Trap |

## `Task` 接口变化

| 方法 | 旧 OS 实现 | 目标 | OS 影响 |
|---|---|---|---|
| `state`/`set_state` | 内部状态直接映射，访问器加锁 | 四态；访问器不自带同步，调用方持 `state_lock`（A2） | 引入不可重入状态锁；OS 不设置普通任务状态 |
| `set_action` | 无 | `SchedAction` 与状态同锁 | `TaskInner` 增加 action 字段 |
| `state_lock_acquire/release` | 只有 `state_lock_manual` | 返回/释放不透明 token；不可重入 | `TaskInner` 提供独立锁和访问器边界 |
| `context_type` | `is_coroutine() -> bool` | `Thread`/`Coroutine`/`Trap`，K 固定 Trap | 从 `StackCtx`/上下文类型决定；不再猜任务种类 |
| `restore_thread_context`/`restore_trap_context` | 通用 `restore_context` | 按上下文类型分别恢复；trap 按 `SPP` 分支 | `task_api::restore_from_stack_ctx` 拆分 |
| `poll` | 无参 `poll()`，内部造 Waker | `poll(&self, cx: &mut Context)` | 使用调度器传入的 Waker |
| `priority` | 恒 0 | 从 `sched_status.priority` 取值，限制在 0–15（Q-005） | 内核默认优先级 1；用户策略留 A5 |
| `set_wake_data` | 无 | 单次原子 u64 写，无 getter | `TaskInner` 增加字段；接收队列用 |
| `set_irq_state`/`get_irq_state` | 旧 guard 状态或缺失 | 不透明 `usize` | `Irq` 接口和上下文保存使用 |
| `thread_stack`/`set_return_value` | 已存在 | 签名不变；栈指针语义受 C4/C8 约束 | B1/O1 核对；不能把当前取出 `kstack` 的实现直接当作 C8 交接结论 |
| `is_kernel`/`pid`/`set_pid` | 已有（`is_kernel` 恒 true） | K/idle/内核任务语义；用户任务由 A5 定义 | 内核 vtable 只用于内核任务 |
| `dealloc` | 已有 | 状态机退出后释放；K/idle 特例 | 退出路径与旧 Waker/等待队列入队解除 |

其他生成 API：

- `current_task_waker()`、`park_current()`（C2）加入 vDSO/API，线程外部等待使用；OS 等待队列保留，不替换为 vsched2 block queue。
- `register_shadow_task`、`current_shadow_task`（C6）加入生成物；O0/O1 只完成接口生成，不在这里实现 K 路径。
- C6 的 `TrapItem`/`trap_handler` 仍不是 handler 路径；`register_trap_handler`、`complete_trap` 在 C7 后才会出现。

## 受影响 OS 模块

| 模块 | 变化 |
|---|---|
| `modules/trampoline/src/vsched2/mod.rs` | Task/Context 实现；状态、action、上下文类型、Waker、IRQ、优先级；`init_vsched2` 增加 `Irq` |
| `modules/trampoline/src/task_api.rs` | 线程让权/阻塞/退出不再写 OS 状态；恢复函数拆分；等待改用调度器 Waker |
| `modules/taskctx/src/task.rs` | `TaskInner` 增加 action、wake data、IRQ state 和独立状态锁；`thread_stack`/返回值的语义 |
| `modules/taskctx/src/lib.rs` | 旧 `wakeup_task` 的状态转换退出普通任务路径 |
| `modules/task_api/src/wait_list.rs`、`timers.rs` | 不再置 `Blocking`，改存调度器 Waker |
| `modules/executor/src/api.rs`、`modules/trampoline/src/init_api.rs` | 初始化顺序保持；生成物和 `Irq` vtable 注册 |
| `vdso/build.rs`、`vdso/Cargo.toml`、`vdso_output` | 生成入口、stamp、路径和 wrapper 版本 |

本表随 A1/A2/A7 和 O0/O1 的 C0 于 2026-12-21 一并评审通过；O0/O1 已按 [C0](../../../plans/0001-scheduler-adaptation/kernel-task/c0-slices.md)、[B3](b3-change-inventory.md) 和 [B4](b4-validation.md) 实施。编译与验证范围见 [B4](b4-validation.md)，运行部分仍等 C8。
