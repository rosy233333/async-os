---
status: draft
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

> 差异编号沿用 [B1](b1-path-mapping.md)，接口见 [B2](b2-interface-changes.md)，验证见 [B4](b4-validation.md)。基线是 C7 `5cad8c6` 和 OS C7 B-API 提交 `9bf783f`；本组尚未改代码。C8 的调度选择/R-002 栈交接、C9 的 idle 入口尚未到达。

## 先决的设计补充项

以下三项不是新功能，而是把已批准设计落到 C7 API 和当前 OS 实现时必须说清的接口/所有权。它们不改变 A3/A4 的目标；需要用户确认后才能进入实现，其中 D-01 直接阻塞 O2。

| 编号 | 问题 | 现状证据 | 建议处理 | 影响 |
|---|---|---|---|---|
| D-01 K 初始 `context_type` | C7 `register_shadow_task` 要求任务为内核 `ContextType::Trap`；OS 的 `Task::context_type` 在没有 `StackCtx` 时返回 `Coroutine`；A3 I-04 又要求 K 在首次 trap 前不持有活动 `StackCtx` | `vsched2@5cad8c6 src/shadow.rs:45-65`；`modules/trampoline/src/vsched2/mod.rs:108-114`；A2 I-06 / A3 K 表 | 给 OS 内部的 K 角色增加标记，使 `context_type()` 在未保存现场时仍报告 `Trap`；K 和普通任务共用 `TaskInner`，不新增 Shadow/Idle 任务种类。同步补 A2/A3 的说明：K 的“空上下文”指没有活动 `StackCtx`，不改变其对外的 `Trap` 类型 | O2 无法通过 K 登记；必须先确认 |
| D-02 trap frame 写回 | A3 的 `TrapInfo`/请求保存 `TrapFrame` 副本；C8 恢复的是 K/内核任务 `StackCtx` 中的权威现场。若 handler 或子服务任务处理了 syscall/缺页，结果必须写回该权威现场 | A3 `from_task`/请求槽定义；`modules/taskctx/src/task.rs:904` 只有只读 `trap_frame()` | 增加 OS 内部的可变现场访问/写回路径，并规定：请求槽中的 `TrapFrame` 只是处理快照；子服务任务在 `complete_trap` 前把结果写回原任务保存的现场。保存现场的角色由 `task` 指针确定，不按当前 CPU 猜测 | 影响所有需要返回结果的 trap；O3 完成后才可声称处理成功 |
| D-03 内联/委派分类 | A3 允许简单 trap 返回 `0`；当前 syscall、缺页、中断处理函数全部是 async，不能在 handler 内等待 | `modules/syscall/src/trap.rs:43-57`；`modules/trampoline/src/trap_api.rs:34`；`modules/trampoline/src/vsched2/mod.rs:421-538` | O3 初始版本把所有现有 trap 处理都返回 `1` 交给子服务任务，`0` 只保留接口能力，待有可证明无阻塞的简单处理时再使用。若要求本轮必须有一条真实内联路径，需要另行给出不阻塞的处理范围 | 决定 O3 的实际 trap 分类和验证范围；不影响 A3 ABI |

## 代码点与改动清单

| 编号 | 现状/缺口 | 需要改动/新增 | 依赖 | 预计切片 |
|---|---|---|---|---|
| K-01 | 无 per-CPU K、无 K 存储和登记；K 任务的角色/初始上下文不满足 C7 登记 | 新建每 CPU K TCB：内核任务、占位 Future、优先级最低、初始 `Running`、无活动 `StackCtx`；用 D-01 的 K 角色报告 `Trap`；`KERNEL_EXECUTOR` 构造后保存 Arc；调用 `register_shadow_task` 并检查返回值 | D-01、C7 K API | O2 |
| P-01 | slow path 对所有 trap 都保存到 `current_task`（`modules/trampoline/src/arch/riscv/mod.rs:83-173`） | 读保存的 `SPP`/原因：用户同步异常取 K、保存到 K、`raw_trap_entry(0,0)`；内核异常/中断保存到当前任务；保留 fast path 1024；保持 `IN_KERNEL` 更新前读值、第二参数恒 0；C8 未到前不放开 C7 普通 trap 门禁 | K-01、A3/C7 | O2 |
| H-01 | 无 handler；`new_handler` 已删除；`new_ktask` 是 async，`new_ktask_init` 初始 `Running`（`modules/executor/src/executor.rs:983-1034`） | 每 CPU 创建 handler：用现有 Future 入口包装 `trap_handler(null)`，初始 `Coroutine`、状态 `Ready`/`Blocked`、handler 名称/最高优先级/关中断入口、初始 pid=0；保存 Arc；`register_trap_handler` 并检查返回值。必要时在 executor 增加内部同步服务任务构造入口，不能改用会初始化为 running 的 boot 任务 | C7 handler API、TaskInner 初始建态 | O3 |
| H-02 | `TrapInfo::handle` 仍 `block_on(vsched2_trap_handle)`（`modules/trampoline/src/vsched2/mod.rs:383-393`） | 改为非阻塞：根据 D-03 返回 `0`/`1`/`-1`；委派路径把请求复制入队，不创建任务、不分配、不等待 OS 锁；不保留 `new_handler` 或异常返回到旧阻塞路径 | D-03、S-01 | O3 |
| S-01 | 无全局请求队列 | 增加固定容量静态队列；槽字段为 `TrapFrame`、`task`、`is_shadow`；用 `size_of`/编译期断言核对；容量按 A3 的 `CPU_NUM × 256`（OS 用 `axconfig::SMP`，构建仍需保证 `SMP=CPU_NUM`）；生产者短临界区或原子队列；满时在转移所有权前返回失败 | H-02、A3/Q-012 | O3 |
| S-02 | 无派发任务、无内核服务阻塞队列 | 初始化时分配一个全局内核阻塞队列号；创建一个全局派发任务并保存引用和队列号；任务在队列上等待，排空后重新阻塞；从请求队列取一项后释放队列锁再创建/等待；handler 在释放队列锁后调用 `wake` | S-01、C7 block queue API、Q-012 | O3 |
| S-03 | 无按目标 vspace 创建的一次性子服务任务；现有 `Executor::new_ktask` 是 async 且不自动发布（`modules/executor/src/executor.rs:983-1008`） | 派发任务根据 `task` 的 pid 查 `PID2PC` 取得目标 `Executor`，创建只处理本请求的子服务任务并发布；`task=None` 时按内核空间处理（此归属需在 B/C 评审中确认）；保存必要 Arc，避免排队/在途任务被释放；调度器只接受新任务的首次发布 | S-02、A3/Q-007/Q-012 | O3 |
| S-04 | 无子服务任务完成发布和失败路径 | 子服务任务在结束前调用一次 `complete_trap(task, is_shadow)`；`false` 不重试；队列满由 `handle` 返回 `-1`；入队后创建失败 panic；请求和任务的生命周期覆盖到完成发布；不能让 handler/派发任务重复发布 | S-03、C7 complete API、A3 I-09/I-12 | O3 |
| L-01 | C7 没有 `idle_entry`/`register_idle_task`；旧 `SCHEDULER_WAIT_CONTEXT` 槽为空（C7 `api.rs:54`、`:114`） | 等 C9 提供后创建每 CPU idle、设置 pid/优先级、包装 `async move { idle_entry() }` 并登记；不得用旧等待上下文替代 | C9、A4、D-01 类似上下文约定 | O4（未开始） |
| L-02 | 无 idle 路径；timer/初始化顺序只有平台基础设施 | C9 到达后核对主/次核登记、实际 `cpu_id`、开中断顺序和每核 timer 唤醒；当前仅保留核对点 | L-01、C8/C9、A4 | O4（未开始） |

## 关键实现的边界

### K/handler 的同步初始化和任务所有权

- `TaskInner::new` 的名字特判同时决定默认优先级和 IRQ wrapper（`modules/taskctx/src/task.rs:303-351`）：handler 必须走关中断入口并保持最高优先级；K 必须是最低优先级且不进入普通就绪队列；这些不能只依赖创建后的调度器返回值。
- 现有 `new_ktask` 需要异步的 `memory_set`/`signal_modules` 锁，而 `init_vsched2`/`init_vsched2_secondary` 是同步入口；`new_ktask_init` 虽然同步但把任务设为 `Running`，handler 登记只接受 `Ready`/`Blocked`。因此需要在 executor 增加一个内部同步服务任务构造路径，明确初始状态、名字、pid、优先级、是否插入 signal module，以及由谁持有 Arc。该路径只复用现有 `TaskInner`/`Future`，不新增任务种类或对外 API。
- K/handler 的 Arc 至少保活到 CPU 下线；C7 只保存裸指针，OS 的静态存储/生命周期必须明确。子服务任务在 `complete_trap` 前也必须保活，并在退出后按 OS 现有任务退出/释放规则处理。
- handler 的首个 Future poll 必须进入 C7 的同步循环；之后等待时保存为 Thread，不能重新 poll 同一个在途 Future（A3/C7-10）。这不是新增线程构造器，但要求初始化路径保留 Future 入口语义。

### trap 分类与写回

- 用户同步异常选择 K、内核异常/中断选择当前任务，不能只靠 `trap_entry` 的第二参数区分；OS 在调用 `raw_trap_entry` 前必须保留正确的 trap 前域。
- 当前 `slow_path_entry` 直接对 `current_task()` 调用 `set_stack_ctx`；改为 K 后，必须保证 K 在保存前没有活动 `StackCtx`（D-01），并在 C8 的栈交接规则下说明 K 的独立内核栈归属。R-002 不由本组解决，也不能以本组的编译结果代替。
- D-02 的写回必须在 `complete_trap` 之前完成；请求副本和原任务保存现场的指针/所有权必须在请求槽中清楚，不能把 `TrapInfo` 的 Box 指针传给子服务任务。
- C7 的 `handle_item` 在 `handle` 返回后立即 `dealloc`；OS 复制后的请求不得引用该 Box。C7/C8 的普通 trap 门禁仍由 `trap_entry` 拒绝普通 trap，本组不绕过该门禁。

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
C7 B-API（已完成）
   │
   ├── D-01 ──> K-01 ──> P-01 ──> O2 编译
   │
   ├── H-01 ──> H-02 ──> S-01 ──> S-02 ──> S-03 ──> S-04 ──> O3 编译
   │               └── D-03
   │
   └── D-02（O3 的处理结果责任，需在完成路径中落地）

C9 ─────────────> L-01 ──> L-02 ──> O4（当前不可开始）

C8/R-002 ───────> 普通 trap/K 恢复的运行验证
```

- O2 的编译顺序是 K-01 → P-01；未解决 D-01 时不能登记 K。
- O3 的编译顺序是 H-01 → H-02 → S-01 → S-02 → S-03 → S-04；D-03 决定 H-02 的实际返回路径，D-02 决定结果如何写回。
- O4 被 C9 完全阻塞；当前 C7 pin 没有 idle 入口，不能生成/编译 O4 所需 API。
- C8/R-002 只影响运行时；O2/O3 的可交付范围以 B-API 编译和静态核对为限，不能提前声称 T05 通过。

## 可独立编译和验证的边界

| 阶段 | 可以验证 | 不能据此声称 |
|---|---|---|
| O2 编译 | K 角色/登记、trap 入口分类、1/4 核编译、C7 接口签名 | 普通 trap 可运行、K 保存/恢复正确、R-002 栈交接 |
| O3 编译 | handler/队列/派发任务接线、源码审计无 handler 阻塞/分配路径、队列容量断言 | 真实 handler 调度、队列并发无丢唤醒、T05 |
| O4 | 无：C9 尚未提供 idle 接口 | 不能编译或验证 idle |
| B-RUN（C8/C9 后） | T05/T06 的运行场景；用户来源 trap 仍另列 | 不把用户来源 trap 记入本周结果 |

## 需保留或暂不混用的旧代码

- `TaskInner::new_user`/`utrap_frame` 是 A2 标记的旧用户任务表示；A5 前可能仍有调用点，不能把它们当作 K/idle 的构造路径或用于验证用户来源 trap。当前 `Task::is_kernel` 恒为真（`modules/trampoline/src/vsched2/mod.rs:214-216`），不能据此把旧用户任务当目标用户任务库。
- 当前 `vsched2_trap_handle`/`block_on` 和 `Context::into_user_context` 仍是旧路径；O3 不能为了通过编译调用它们作为 handler 的阻塞回退，C8 删除/替换的项目不由本组提前改写。
- `SCHEDULER_WAIT_CONTEXT` 的旧等待路径在 C7 已拒绝无 idle 运行；O4 不得通过恢复它来规避 C9。
- 当前 C7 的 `trap_entry` 普通 trap 门禁和 C8 的栈交接边界必须保持；本组不修改 vsched2，也不以绕过失败断言的方式宣称 trap 可运行。

## 需单独评审的外部变化

| 变化 | 影响 | 评审对象 |
|---|---|---|
| D-01 K 的角色/初始上下文补充 | A2/A3、K 登记和 C6/C7 类型检查 | 用户确认 A2/A3 补充后进入 O2 |
| D-02 保存现场写回 | A3、TrapInfo 生命周期、C8 恢复 | 用户确认后形成 O3 完成义务；B4 增加审计项 |
| D-03 内联/委派分类 | O3 handler 的实际行为和验收范围 | 用户/B/C 评审；A3 的 `0` 分支保留为接口能力 |
| C7 K/handler/complete 与 block queue 接口 | 内核 trap 路径与调度器协作 | B2、C7 `5cad8c6`（无 tag，不是 S0） |
| 内部同步服务任务构造入口 | handler/dispatcher 初始化、任务生命周期 | B2、B3、G/B 评审；不改变对外 API |
| C9 idle 接口 | O4 的启动条件 | 等 C9 到达后补 B-API/B 文档与 C0 |

本组不预设实现代码；D-01～D-03 和 B1～B4/C0 评审通过后，才能按 [C0 草案](../../../plans/0001-scheduler-adaptation/trap-idle/c0-slices.md) 开工。
