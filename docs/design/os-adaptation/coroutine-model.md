---
status: draft
applies_to:
  - modules/trampoline
  - modules/taskctx
  - modules/task_api
  - modules/executor
  - vdso
---

# async-os 中的“协程”与一般协程的区别

> **必读**：在修改 `Task`/`Context`/栈、handler、K、idle 或用户任务库（A2–A5、O1/O3/O5）之前先读本文。这里的“协程”不是通常语言运行时里的轻量协程；按一般协程的“无栈、不能阻塞、不能 trap、不能调用线程 API”假设设计，会直接写错调度和栈的所有权。
>
> 权威来源是 vsched2 的 [任务模型·任务上下文](../../../../vsched2/doc/design/task-model/design.md#任务上下文)（基线 `bd6acc9` / tag `context-and-stack-model`）。本文只写 async-os 适配需要记住的差异和本地特例，不复制完整论证。

## 1. 一般协程 vs 目标模型

| 维度 | 一般协程 | async-os/vsched2 目标 |
|---|---|---|
| 层级 | 常被视为线程的下级，由某个线程/运行时驱动 | `Thread`、`Coroutine`、`Trap` 是**平级**的上下文类型；任务可以被独立选择、阻塞、唤醒和恢复 |
| 栈 | 实现相关：无栈状态机或用户态有栈协程 | **创建时不持有独立栈**，运行时使用调度器空栈；一旦保存 `Trap`/`Thread` 上下文，当前栈随上下文转交 |
| 阻塞 | 通常不能阻塞宿主线程 | 可以独立阻塞；`JustBlock`/`Block(id)` 都是任务级 action，不是“阻塞整个线程” |
| trap | 一般不参与硬件 trap | 可以被 trap；trap 现场保存为 `Trap` 上下文，任务对象和执行流保持连续 |
| 线程 API | 通常不能调用线程阻塞/让权 API | 可以调用；调用线程让权路径时保存 `Thread` 上下文，即协程“转化为线程” |
| 身份 | 创建后类型固定 | 创建入口只决定**初始**上下文；之后上下文类型随最近保存的现场变化，这是正常身份变化，不是新任务 |
| 恢复 | 只通过 `poll` | `Coroutine` 用 `poll`；`Thread` 用 `restore_thread_context`；`Trap` 用 `restore_trap_context` |
| 创建入口 | 必须是 `async`/Future | 普通函数入口也可以包进 `async move { ... }`，再用协程创建函数创建（async-os 特例，见第 3 节） |

## 2. 栈的所有权（最容易误解）

目标模型的规则（详见[任务上下文](../../../../vsched2/doc/design/task-model/design.md#任务上下文)和“栈的回收与复用”）：

1. 协程创建时不持有独立栈，运行时使用调度器空栈；
2. 协程被 trap，或调用线程让权 API，保存动作把**当前栈随上下文转交**给保存下来的 `Trap`/`Thread` 上下文；
3. 所有权链是 **调度器 → 当前任务 → 上下文**；不能只看 `current_stack` 指针；
4. 只有“不活动空”的栈可以回到栈池复用；活动栈和“不活动非空”的栈都不能回收，直到上下文恢复或释放；
5. 因此不会出现“调度器栈”和“已保存上下文”之间的栈争用。

任务模型用两个维度描述栈：

| 状态 | 含义 | 可被调度器复用 |
|---|---|---|
| 活动非空 | 当前任务正在使用的线程/trap 栈 | 否 |
| 活动空 | 调度器当前使用的空栈 | 仅调度器自身使用 |
| 不活动非空 | 已被 `Thread`/`Trap` 上下文保存的栈 | 否；归该上下文所有 |
| 不活动空 | 栈池中的空栈 | 是 |

这直接推翻了两个常见结论：

- “协程无栈，所以不能 trap/阻塞”——错；它可以先保存 `Trap`/`Thread`，栈所有权随现场转移；
- “idle 必须独立内核栈”——不要求。idle 可以是协程创建、复用调度器栈；被中断后 `Trap` 上下文持有当前栈直到恢复。

## 3. async-os 的本地特例：函数入口可以包进 async

async-os 现有的协程创建函数（如 `TaskInner::new`/`Executor::new_ktask`）接收 `Future`。**普通函数入口不需要新增线程创建函数**，可以直接包成 async 块：

```rust
// 普通函数入口 -> 协程创建
let task = new_ktask(
    "idle".into(),
    Box::pin(async move {
        idle_entry(); // fn() -> !
        0
    }),
).await;
```

- `idle_entry()` 是 `fn() -> !` 的 `wfi` 循环。按任务模型，若系统有同步创建入口，同步入口的初始上下文是 `Thread`；async-os 只有 Future 创建入口，因此包进 `async move` 后初始上下文为 `Coroutine`。两种都不要求独立内核栈。
- C7 的 `trap_handler` 入口是同步函数，队列空时在内部用 `resched` 等待；可以包成 async 块交给现有协程构造器，初始为 `Coroutine`，第一次 poll 进入同步循环，等待时由 OS 保存为 `Thread`。它不使用 `block_async`/`block_poll`；不需要为了 handler 新增线程构造器。
- 如果包装后的函数内部调用**线程**阻塞/让权接口，任务会保存 `Thread` 上下文并转移栈所有权；这也是允许的上下文转化，不是错误。
- 普通函数入口包进 async 后，函数内部的等待必须使用协程式接口，不能忙等或直接占用调度器栈无限自旋；`idle_entry` 的 `wfi` 是例外，因为它就是 idle 的执行流，被中断时现场会保存为 `Trap`。

因此当前**只有协程创建函数已经足够**；线程创建函数不是本次适配的必要新增接口。

## 4. 对 OS 适配的具体结论

- 不要为“协程不能阻塞/不能 trap”增加特殊分支；`context_type` 由最近保存的 `StackCtx` 决定。
- `Task`/`Context` 的状态转换以调度器为准；OS 不设置普通任务状态/action。
- K 只是逻辑角色（per-CPU 登记），不新增 `Shadow` 种类；它的上下文是 `Trap`。
- handler 可以是协程（推荐用 async 包装 + 协程式阻塞接口），也可以是线程；不要以“协程不能承载阻塞循环”为理由新增构造器。
- idle 可以是协程（`async move { idle_entry() }`，async-os 只有 Future 入口时）或线程（有同步入口时）；不要求独立内核栈；被中断后 `Trap` 上下文持有当前栈。
- 子服务任务按处理逻辑选择协程或线程；同一套 `TaskInner`/调度入口。
- 用户任务库（A5）同样可以复用这套协程/线程上下文模型；不要把它当成“内核 TaskInner + utrap_frame”。

## 5. 常见误解清单

| 误解 | 正确理解 |
|---|---|
| 协程是线程的下级 | `Thread`/`Coroutine`/`Trap` 平级；协程可独立选择、阻塞、唤醒 |
| 协程不能 trap | 可以；trap 现场保存为 `Trap` 上下文 |
| 协程不能调用线程阻塞 API | 可以；调用后保存 `Thread` 上下文，协程转线程 |
| 协程无栈 = 永远不能有栈 | 创建时无栈；保存 `Trap`/`Thread` 时当前栈所有权转移 |
| idle 必须独立内核栈 | 不要求；协程 idle 复用调度器栈，trap 时上下文持有栈 |
| idle 一定是 Coroutine | 不一定：同步入口初始 `Thread`；async-os 只有 Future 入口，async 包装后初始 `Coroutine` |
| handler 必须线程 | 可以用协程 + 协程式阻塞接口 |
| 普通函数入口必须新增线程构造器 | 用 `async move { entry() }` 包进现有协程创建函数 |
| 上下文类型是永久身份 | 创建入口只决定初始上下文；之后可变化 |

## 6. 验证/检查

- 改 `context_type`/`restore_*`/栈相关代码前，先对照[任务上下文](../../../../vsched2/doc/design/task-model/design.md#任务上下文)的 `Thread`/`Coroutine`/`Trap` 表和栈所有权规则。
- 新增任务创建路径时，先检查“是否可以用现有协程创建函数 + async 包装”；不要默认新增线程构造器。
- idle/handler 的栈相关问题，先确认当前上下文是 `Coroutine`、`Thread` 还是 `Trap`，再决定栈归属。

## 相关文档

- [设计索引](README.md)
- [A2：Task、状态与 action](a2-task-state-action.md)
- [A3：trap 入口、K 与 handler](a3-trap-k-handler.md)
- [A4：idle](a4-idle.md)
- [vsched2 任务模型·任务上下文](../../../../vsched2/doc/design/task-model/design.md#任务上下文)
- [vsched2 调度循环设计](../../../../vsched2/doc/design/scheduling-loop/design.md)
- [问题台账](../../questions.md)
