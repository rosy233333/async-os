# 问题台账

> 只放一行摘要；分析写在对应 design/analysis 文档的锚点里。行格式与状态机见 [文档约定](conventions.md#7-question)。`Q-xx` 只增不改号，关闭后保留。

## Open

| ID | 优先级 | 问题 | 类型 | 影响 | 现状/倾向 | 阻塞谁 | 详见 | 状态 |
|---|---|---|---|---|---|---|---|---|
| Q-001 | P0 | per-CPU 影子任务 K 由谁创建、如何交给 vsched2？ | 接口 | K/初始化/OS 适配 | 倾向 OS 创建 K（`TaskInner`，独立内核栈），新增 `register_shadow_task(cpu_id, task)` 登记；vsched2 保存并暴露 `current_shadow_task()`。需要 vsched2 C6 补契约 | A3/O2、vsched2 C6 | [A3](design/os-adaptation/a3-trap-k-handler.md) | leaning |
| Q-002 | P0 | `TrapInfo::handle` 创建子服务任务后，如何告知 handler 不要唤醒原任务？ | 接口 | trap/唤醒/生命周期 | 倾向 `handle` 返回 `Inline`/`Delegated`，handler 只在 `Inline` 时唤醒；需要 vsched2 C7 改签名 | A3/O3、vsched2 C7 | [A3](design/os-adaptation/a3-trap-k-handler.md) | leaning |
| Q-003 | P1 | 用户进程首次进入用户态时，用户 vtable 和第一个用户任务由谁准备？ | 设计 | 用户调度器/初始化 | 倾向内核只负责映射 vDSO/VVAR 和进入用户运行时入口；用户运行时读取 `AT_SYSINFO_EHDR` 后自初始化。A5 决定 bootstrap 细节 | A5/O5 | [A1](design/os-adaptation/a1-vdso-abi.md)、A5 | open |
| Q-004 | P1 | 内核 `state_lock_acquire/release` 用哪种实现？ | 实现 | Task/状态锁/唤醒 | 倾向 A2 的“原子锁 + 持锁 CPU + `UnsafeCell`”，避免堆分配和重入死锁；待评审 | A2/O1 | [A2](design/os-adaptation/a2-task-state-action.md) | leaning |
| Q-005 | P1 | OS 的 `SchedStatus.priority` 与 vsched2 “0 最高”如何映射？ | 接口 | 优先级/进程选择 | 倾向内核任务直接使用 `sched_status.priority`（clamp 到 `[HIGHEST, LOWEST]`）；用户可见调度策略的转换留到 A5/后续切片 | A5、O1 | [A2](design/os-adaptation/a2-task-state-action.md) | leaning |
| Q-006 | P1 | `vdso_output` 生成物是否纳入版本控制，干净检出如何 bootstrap？ | 构建 | vDSO/vtable/编译 | 倾向不纳入 git；新增 `scripts/gen-vdso.sh` 从 pin 的 vsched2 commit 生成并记录 stamp | O0 | [A1](design/os-adaptation/a1-vdso-abi.md) | leaning |
| Q-008 | P1 | 调度模块提供的 idle 入口名称/ABI 是什么？ | 接口 | idle/初始化 | 倾向 `idle_entry() -> !`（内部 `wfi` 循环），OS 用内核线程构造器创建并 `register_idle_task`；需 vsched2 C9 确认 | A4/O4、vsched2 C9 | [A4](design/os-adaptation/a4-idle.md) | leaning |
| Q-009 | P2 | `apps/vdso_scheduler_ktest` 和 `testcases/.../vdso_scheduler_*` 旧二进制保留还是删除？ | 测试 | 测例/构建 | 倾向删除旧二进制，按 A7 新建源码测例；保留前先确认没有历史用途 | A7/O7 | A7 | open |
| Q-010 | P0 | handler 入口是否还接收 `scheduler` 指针？`TrapWaitQueue` 移出 `Scheduler` 后，handler 需要按当前 CPU 取队列。 | 接口 | trap/handler/入口 ABI | 倾向改为无参入口（或只传 queue 指针），由 vsched2 C7 定义；当前 `trap_handler(scheduler)` 的语义不再成立 | A3/O3、vsched2 C7 | [A3](design/os-adaptation/a3-trap-k-handler.md) | leaning |

## Closed

| ID | 优先级 | 问题 | 类型 | 影响 | 现状/倾向 | 阻塞谁 | 详见 | 状态 |
|---|---|---|---|---|---|---|---|---|
| Q-007 | P1 | 跨 vspace 的子服务任务如何用同步 API 创建到目标进程？ | 实现 | trap/executor/地址空间 | 由 `TrapInfo::handle` 内部构造子服务任务；不设置专门的构造接口。OS 内部可按目标 pid 取 `Executor`/`page_table_token`，但这是实现细节，不进入 vsched2 契约；若现有创建路径含 async 锁/等待，只能在 OS 内部改为同步路径，不能在 handler 内 `block_on` | — | [A3](design/os-adaptation/a3-trap-k-handler.md) | decided |
