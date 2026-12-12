# 问题台账

> 只放一行摘要；分析写在对应 design/analysis 文档的锚点里。行格式与状态机见 [文档约定](conventions.md#7-question)。`Q-xx` 只增不改号，关闭后保留。

## Open

| ID | 优先级 | 问题 | 类型 | 影响 | 现状/倾向 | 阻塞谁 | 详见 | 状态 |
|---|---|---|---|---|---|---|---|---|
| Q-003 | P1 | 用户进程首次进入用户态时，用户 vtable 和第一个用户任务由谁准备？ | 设计 | 用户调度器/初始化 | 倾向内核只负责映射 vDSO/VVAR 和进入用户运行时入口；用户运行时读取 `AT_SYSINFO_EHDR` 后自初始化。A5 决定 bootstrap 细节 | A5/O5 | [A1](design/os-adaptation/a1-vdso-abi.md)、A5 | open |
| Q-004 | P1 | 内核 `state_lock_acquire/release` 用哪种实现？ | 实现 | Task/状态锁/唤醒 | 倾向 A2 的“原子锁 + 持锁 CPU + `UnsafeCell`”，避免堆分配和重入死锁；待评审 | A2/O1 | [A2](design/os-adaptation/a2-task-state-action.md) | leaning |
| Q-005 | P1 | OS 的 `SchedStatus.priority` 与 vsched2 “0 最高”如何映射？ | 接口 | 优先级/进程选择 | 倾向内核任务直接使用 `sched_status.priority`（clamp 到 `[HIGHEST, LOWEST]`）；用户可见调度策略的转换留到 A5/后续切片 | A5、O1 | [A2](design/os-adaptation/a2-task-state-action.md) | leaning |
| Q-009 | P2 | `apps/vdso_scheduler_ktest` 和 `testcases/.../vdso_scheduler_*` 旧二进制保留还是删除？ | 测试 | 测例/构建 | 倾向删除旧二进制，按 A7 新建源码测例；保留前先确认没有历史用途 | A7/O7 | A7 | open |

## Closed

| ID | 优先级 | 问题 | 类型 | 影响 | 现状/倾向 | 阻塞谁 | 详见 | 状态 |
|---|---|---|---|---|---|---|---|---|
| Q-001 | P0 | per-CPU 影子任务 K 由谁创建、如何交给 vsched2？ | 接口 | K/初始化/OS 适配 | 已由 vsched2 Q-072（`884115f`）解决：OS 创建每 CPU K，调用 `register_shadow_task(cpu_id, task) -> bool` 登记；调度器校验唯一并保存内核私有指针；`current_shadow_task()` 返回已登记 K；重复/非法登记返回 `false`；登记必须早于任何用户 trap；K 生命周期到 CPU 下线 | — | [A3](design/os-adaptation/a3-trap-k-handler.md)、[vsched2 Q-072](../../vsched2/doc/questions.md) | decided |
| Q-002 | P0 | `TrapInfo::handle` 创建子服务任务后，如何告知 handler 不要唤醒原任务？ | 接口 | trap/唤醒/生命周期 | 已由 vsched2 Q-075（`884115f`）解决：`handle(...) -> isize`；`0` 未委派、处理成功，handler 负责唤醒；`1` 已委派给子服务任务，handler 不唤醒；`-1` 处理失败，handler 暂时 panic | — | [A3](design/os-adaptation/a3-trap-k-handler.md)、[vsched2 Q-075](../../vsched2/doc/questions.md) | decided |
| Q-010 | P0 | handler 入口是否还接收 `scheduler` 指针？`TrapWaitQueue` 移出 `Scheduler` 后，handler 需要按当前 CPU 取队列。 | 接口 | trap/handler/入口 ABI | 已由 vsched2 Q-073（`884115f`）解决：C3–C6 不依赖 OS handler 测例，`new_handler` 允许空实现/占位，`trap_handler(scheduler)` 不是有效路径；C7 用 `register_trap_handler` 把 handler 绑定到对应 trap 队列并恢复 trap 处理。handler 入口不再接收 `Scheduler` 指针 | — | [A3](design/os-adaptation/a3-trap-k-handler.md)、[vsched2 Q-073](../../vsched2/doc/questions.md) | decided |
| Q-006 | P1 | `vdso_output` 生成物是否纳入版本控制，干净检出如何 bootstrap？ | 构建 | vDSO/vtable/编译 | 采用独立 `scripts/gen-vdso.sh`，在 `cargo build` 之前生成；`vdso/build.rs` 只校验 stamp/产物，不再生成；一次构建即可用新 wrapper/.so。生成物不纳入 git，stamp 记录 vsched2 commit/`CPU_NUM`/toolchain | — | [A1](design/os-adaptation/a1-vdso-abi.md) | decided |
| Q-007 | P1 | 跨 vspace 的子服务任务如何用同步 API 创建到目标进程？ | 实现 | trap/executor/地址空间 | 由 `TrapInfo::handle` 内部构造子服务任务；不设置专门的构造接口。OS 内部可按目标 pid 取 `Executor`/`page_table_token`，但这是实现细节，不进入 vsched2 契约；若现有创建路径含 async 锁/等待，只能在 OS 内部改为同步路径，不能在 handler 内 `block_on` | — | [A3](design/os-adaptation/a3-trap-k-handler.md) | decided |
| Q-008 | P1 | 调度模块提供的 idle 入口名称/ABI 是什么？ | 接口 | idle/初始化 | 已由 vsched2 Q-074（`884115f`）解决：提供 `api::idle_entry() -> !`（`pub extern "C"`，内含 `wfi` 循环）；OS 用它创建 pid=0、独立内核栈的 idle Task，再调用 `register_idle_task(cpu_id, task) -> bool` 登记 | — | [A4](design/os-adaptation/a4-idle.md)、[vsched2 Q-074](../../vsched2/doc/questions.md) | decided |
