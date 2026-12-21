# 问题台账

> 只放一行摘要；分析写在对应 design/analysis 文档的锚点里。行格式与状态机见 [文档约定](conventions.md#7-question)。`Q-xx` 只增不改号，关闭后保留。

## Open

| ID | 优先级 | 问题 | 类型 | 影响 | 现状/倾向 | 阻塞谁 | 详见 | 状态 |
|---|---|---|---|---|---|---|---|---|
| Q-014 | P1 | 日志何时初始化、如何保证回调在当前映射有效？ | 接口/映射 | 内核启动、用户入口 | 内核路径已核对：`axlog::init()` 先于 runtime，`executor::init` → `vdso::init` → `init_vdso_vtable` 自动初始化；仅主核执行，回调位于内核映射。用户映射回调留给 A5，不能复制内核 callback | 用户侧 A5、A7 映射测试 | [A1](design/os-adaptation/a1-vdso-abi.md#模板配套与待决项) | leaning |
| Q-003 | P1 | 用户进程首次进入用户态时，用户 vtable 和第一个用户任务由谁准备？ | 设计 | 用户调度器/初始化 | 倾向内核只负责映射 vDSO/VVAR 和进入用户运行时入口；用户运行时读取 `AT_SYSINFO_EHDR` 后自初始化。A5 决定 bootstrap 细节 | A5/O5 | [A1](design/os-adaptation/a1-vdso-abi.md)、A5 | open |
| Q-009 | P2 | `apps/vdso_scheduler_ktest` 和 `testcases/.../vdso_scheduler_*` 旧二进制保留还是删除？ | 测试 | 测例/构建 | 倾向删除旧二进制，按 A7 新建源码测例；保留前先确认没有历史用途 | A7/O7 | A7 | open |

## Closed

| ID | 优先级 | 问题 | 类型 | 影响 | 现状/倾向 | 阻塞谁 | 详见 | 状态 |
|---|---|---|---|---|---|---|---|---|
| Q-001 | P0 | per-CPU 影子任务 K 由谁创建、如何交给 vsched2？ | 接口 | K/初始化/OS 适配 | 已由 vsched2 Q-072（`884115f`）解决：OS 创建每 CPU K，调用 `register_shadow_task(cpu_id, task) -> bool` 登记；调度器校验唯一并保存内核私有指针；`current_shadow_task()` 返回已登记 K；重复/非法登记返回 `false`；登记必须早于任何用户 trap；K 生命周期到 CPU 下线 | — | [A3](design/os-adaptation/a3-trap-k-handler.md)、[vsched2 Q-072](../../vsched2/doc/questions.md) | decided |
| Q-002 | P0 | `TrapInfo::handle` 委派子服务任务后，如何告知 handler 不要唤醒原任务？ | 接口 | trap/唤醒/生命周期 | 已由 vsched2 Q-075/Q-078（`8181e14`）解决：`handle(task, is_shadow) -> isize`；`0` 未委派、handler 唤醒；`1` 已委派、handler 不唤醒，子服务任务完成后调用 `complete_trap(task, is_shadow)`；`-1` 失败、handler 暂时 panic。Q-012 已把 OS 内部任务创建后移到服务派发任务，0/1 唤醒责任不变 | — | [A3](design/os-adaptation/a3-trap-k-handler.md)、[vsched2 Q-075](../../vsched2/doc/questions.md) | decided |
| Q-010 | P0 | handler 入口是否还接收 `scheduler` 指针？`TrapWaitQueue` 移出 `Scheduler` 后，handler 需要按当前 CPU 取队列。 | 接口 | trap/handler/入口 ABI | 已由 vsched2 Q-073（`884115f`）解决：C3–C6 不依赖 OS handler 测例，`new_handler` 允许空实现/占位，`trap_handler(scheduler)` 不是有效路径；C7 用 `register_trap_handler` 把 handler 绑定到对应 trap 队列并恢复 trap 处理。handler 入口不再接收 `Scheduler` 指针 | — | [A3](design/os-adaptation/a3-trap-k-handler.md)、[vsched2 Q-073](../../vsched2/doc/questions.md) | decided |
| Q-012 | P0 | handler 内创建子服务任务的任务构造路径是否阻塞？如何处理？ | 接口/实现 | trap/handler/任务构造 | 已采用 A3 可选方向 2，并决定细节：handler 仍每 CPU 一个，但派发任务和请求队列只设一个全局实例；handler 只把调度器传入的 trap 信息副本（`TrapInfo` 负载、`task`、`is_shadow`）放入全局请求队列并返回 `1`，单个专用内核服务任务在 handler 外创建一次性子服务任务。请求槽不另存目标 vspace 标识；当前 RISC-V 槽约 328 B，容量按每 CPU trap 队列上限 256 取 `CPU_NUM × 256` 槽（SMP=1 约 82 KiB，SMP=4 约 328 KiB）。多个 handler 通过同一个调度器阻塞队列唤醒派发任务；通知可缓存/合并，派发任务以请求队列为准重新检查。队列满或入队后创建失败按内核错误处理，资源耗尽 panic 已接受。`0`/`-1` 语义不变，仅子服务任务调用 `complete_trap`；不要求 `handle` 返回时子服务任务已存在，C7 只需保证最终处理，但 C7/C8 实际代码与内核阻塞队列执行域仍需复核 | A3/O3 | [A3](design/os-adaptation/a3-trap-k-handler.md) | decided |
| Q-013 | P0 | 如何固定生成器、实际 helper 和工具链？ | 构建/ABI | wrapper、镜像 | 已决定：入口 `scripts/gen-vdso.sh`，模板 `dca791d9`，工具链 `nightly-2026-05-26`；合作者 `4f71a0d6` 已将 vsched2 两处 `vdso_helper` 声明和锁文件同步到模板提交。O0 已实际生成并用 `cargo metadata` 核对 `.so` 的 `vdso_wrapper` 与宿主 `libvsched2` 两个 Cargo 根；T01 的生成/符号/helper/VVAR 部分通过，运行部分仍待 C8 | — | [A1](design/os-adaptation/a1-vdso-abi.md#模板配套与待决项) | decided |
| Q-004 | P1 | 状态锁实现及 `state()`/`set_state()`/`set_action()` 的锁内语义是什么？ | 实现 | Task/状态锁/唤醒 | 已由 vsched2 状态同步约定（`4c17599`/`5d3d715`）解决：访问器自身不获取/释放锁；调用方必须持有 `state_lock`，锁不可重入，临界区覆盖完整读改写。OS 实现独立不可重入锁 + 无锁访问器，用持有者 CPU token 区分跨核自旋与同核嵌套；OS 调用点按 vsched2 Q-076 审计 | — | [A2](design/os-adaptation/a2-task-state-action.md)、[OS 契约](../../vsched2/doc/analysis/scheduler-refactor/os-contract.md) | decided |
| Q-005 | P1 | OS 的 `SchedStatus.priority` 与 vsched2 “0 最高”如何映射？ | 接口 | 优先级/进程选择 | 已决定：内核 `Task` 直接返回 `sched_status.priority` 并限制在 0–15，大于 15 按 15 处理；O1 已实现该限制，handler 构造默认 0，其他内核任务默认 1，编译期检查 0/1/15/16/99 边界。K/idle 最低值与用户任务的 POSIX 策略转换留给 A3/A4/A5；运行时 `sched_setparam` 的 1–99 不得直接作用于内核任务 | — | [A2](design/os-adaptation/a2-task-state-action.md#q-005-优先级核对已决定) | decided |
| Q-006 | P1 | `vdso_output` 生成物是否纳入版本控制，干净检出如何 bootstrap？ | 构建 | vDSO/vtable/编译 | 采用独立 `scripts/gen-vdso.sh`，在 `cargo build` 之前生成；`vdso/build.rs` 只校验 stamp/产物，不再生成；一次构建即可用新 wrapper/.so。生成物不纳入 git，stamp 记录 vsched2 commit/`CPU_NUM`/toolchain | — | [A1](design/os-adaptation/a1-vdso-abi.md) | decided |
| Q-007 | P1 | 跨 vspace 的子服务任务如何用同步 API 创建到目标进程？ | 实现 | trap/executor/地址空间 | Q-012 已决定把创建动作移到专用服务派发任务；不设置专门的 vsched2 构造接口，OS 内部按目标 pid 取 `Executor`/`page_table_token`。原“由 `TrapInfo::handle` 内部构造”的表述由 Q-012 取代；创建路径可以阻塞，但不能在 handler 内执行 | — | [A3](design/os-adaptation/a3-trap-k-handler.md) | decided |
| Q-008 | P1 | 调度模块提供的 idle 入口名称/ABI 是什么？ | 接口 | idle/初始化 | 已由 vsched2 Q-074（`884115f`）解决：提供 `api::idle_entry() -> !`（`pub extern "C"`，内含 `wfi` 循环）；OS 用它创建 pid=0 的 idle Task（async-os 用 Future 入口包装为 `Coroutine`；同步入口则为 `Thread`；不要求独立内核栈），再调用 `register_idle_task(cpu_id, task) -> bool` 登记 | — | [A4](design/os-adaptation/a4-idle.md)、[vsched2 Q-074](../../vsched2/doc/questions.md) | decided |
| Q-011 | P1 | OS 等待队列/线程等待如何与调度器阻塞队列/waker 对接？能否把系统中的阻塞队列都替换为 vsched2 block queue？ | 设计 | 阻塞/唤醒/等待队列 | 已由 vsched2 D-007/Q-077（`244a29c`）解决：不能全部替换；协程用 `poll(cx)` 的 Waker，线程用 `current_task_waker()` + `park_current()`；外部等待队列保存 Waker 并直接 `wake`；调度器不增加任务停车层；用户任务库复用该机制（A5） | — | [A2](design/os-adaptation/a2-task-state-action.md)、[D-007](../../vsched2/doc/decisions/0007-thread-external-wake.md) | decided |
