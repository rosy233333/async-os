---
status: draft
applies_to:
  - modules/trampoline/src/arch/riscv
  - modules/trampoline/src/vsched2
  - modules/trampoline/src/init_api.rs
  - modules/taskctx/src/task.rs
  - modules/executor/src/executor.rs
  - modules/runtime/src/lib.rs
  - apps
---

# B4：trap/idle 组的验证映射（O2/O3/O4）

> 验证编号和通过边界沿用 [A7](../../../design/os-adaptation/a7-test-build.md) 和 [A3](../../../design/os-adaptation/a3-trap-k-handler.md)/[A4](../../../design/os-adaptation/a4-idle.md)；本文件把 [B1](b1-path-mapping.md) 的差异编号映射到验证方式，不另定一套验收。**本组尚未开始实现**，因此这里没有 O2/O3/O4 的新测试结果；已有的 C7 B-API 生成/编译记录在[首轮 B4](../kernel-task/b4-validation.md)。C7 的普通 trap 门禁、C8/R-002 和 C9 都还在，不能把下面的未来验证命令记成已通过。

## 差异到验证的映射

| 差异 | OS 验证 | 前置 | 预期结果 |
|---|---|---|---|
| D-01 K 初始 `context_type` | 用户确认 A2/A3 补充；代码审查 `Task::context_type` 在无 `StackCtx` 的 K 上返回 `Trap`；`register_shadow_task` 检查返回值 | D-01 决策、K-01 代码 | K 登记成功；普通 Coroutine/Thread 的上下文判定不被误改 |
| D-02 现场写回 | 审查保存现场的所有权；T05 用带返回值的 trap 验证 syscall/缺页结果写回；对照 `TrapInfo::dealloc` 后请求不悬垂 | D-02 决策、O3、C8 运行 | 处理结果进入 C8 恢复的保存现场；不重复发布、不访问已释放 `TrapInfo` |
| D-03 内联/委派 | 评审 O3 返回路径；静态核对 handler 内不调用 `block_on`、任务创建、分配或等待 OS 锁；T05 走委派路径 | D-03 决策、C8 运行 | handler 不阻塞；委派只一次；是否保留真实简单 trap 的 `0` 路径按决定记录 |
| K-01 K 创建/登记 | 1/4 核编译；审查每 CPU K 数量、实际 `cpu_id`、K 状态/优先级/上下文、Arc 保活、登记失败 panic；T05 验证 K 保存/恢复 | O2、C7 K API、C8 运行 | 每 CPU 一个 K；重复/非法登记不会静默；T05 通过前不声称 K 恢复 |
| P-01 trap 分类 | 反汇编/代码审查 slow path 的 `SPP`/`IN_KERNEL` 顺序；对照用户同步、内核异常、内核中断、fast path 1024；T05 执行内核来源 trap | O2、C8 运行 | 保存位置正确；不改写 `IN_KERNEL` 旧值；用户来源 trap 仅记录设计路径 |
| H-01 handler 创建/登记 | 1/4 核编译；审查每 CPU handler 数量、实际 `cpu_id`、Future 入口、状态/优先级/关中断、Arc 存活、`register_trap_handler` 返回值；T05 验证 handler 运行 | O3、C7 handler API、C8 运行 | 每 CPU 一个 handler；登记成功后为 `Blocked`；handler 不创建任务 |
| H-02 `handle` 语义 | 审查 `handle` 只走 Q-012 的 `0`/`1`/`-1` 路径；静态确认没有 `block_on`/`new_ktask`/分配；C7 主机测试覆盖库内 0/1/-1；T05 验证 OS 路径 | O3、C8 运行 | 所有现有处理按决定委派；handler 不在处理期间阻塞；请求所有权正确 |
| S-01 请求队列 | 编译期 `size_of`/容量断言；审查无分配入队、满队列返回 `-1`、handler 释放锁后才唤醒；T05 并发委派 | O3、C8 运行 | 当前 RISC-V 槽/容量与 A3 一致；无半入队/丢请求；队列满走 panic 语义 |
| S-02 派发任务 | 审查全局唯一、单阻塞队列号、非按 CPU、排空后再阻塞、等待缓存通知；T05 多 CPU/多 handler 委派 | O3、C8 运行 | 所有 handler 唤醒同一派发者；空醒后重查；不漏通知 |
| S-03 子服务任务 | 审查目标 pid/vspace 选择、`Executor::new_ktask` 创建、首次发布、Arc 生命周期；T05 验证内核来源 trap 的委派 | O3、C8 运行 | 任务从创建起属于目标 vspace；不切换 vspace；任务与进程完成前有效 |
| S-04 完成/失败 | 审查子服务任务恰好一次 `complete_trap`；测试队列满、创建失败、任务/进程竞争（C8 后）；检查 `false` 不重试 | O3、C8 运行 | K 只置 `Ready`、普通内核任务发布一次；失败不留下半状态 |
| L-01 idle 创建/登记 | 代码审查和 A4 测试编号 T06；当前无 C9 API，**未执行** | C9、C8 运行 | 每 CPU idle、实际 `cpu_id`、只在内核；本组不写入结果 |
| L-02 idle 路径/timer | T06：主/次核 timer、无任务 WFI、K 优先、开中断顺序；当前**未执行** | C9、C8 运行 | 每核可被本地时钟唤醒；idle 不入普通队列；本组不写入结果 |

## 构建矩阵

当前固定 B-API 是 C7 `5cad8c6`；现有生成物已由上一轮验证并在 1/4 核编译。本组后续代码的编译边界：

| 范围 | 命令/方式 | 当前状态 |
|---|---|---|
| C7 B-API 和 O0/O1 回归 | 首轮 [B4](../kernel-task/b4-validation.md) 的 `SMP=1/4` 生成和 `apps/coroutine_test`/`apps/thread_test` 构建；本组不重复记结果 | 已通过，不代表本组 |
| O2 编译 | C7 pin、1/4 核、现有 app；检查 K/入口相关代码和 `register_shadow_task` 调用 | 待实现 |
| O3 编译 | C7 pin、1/4 核、现有 app；检查 handler/队列/派发/完成调用；C7 库测试另行报告 | 待实现 |
| O4 编译 | 需要 C9 提供 idle API；当前不可编译 | **阻塞** |
| T05/B-RUN | C8 到达后实际 trap/委派/完成；用户来源 trap 另列 | **不可执行** |
| T06/B-FULL | C8/C9 后的 idle/无任务/clock/K Ready | **不可执行** |

基线命令仍使用固定版本检出，例如：

```text
SMP=1 VSCHED2_DIR=target/vdso-inputs/vsched2 make build A=apps/coroutine_test
SMP=1 VSCHED2_DIR=target/vdso-inputs/vsched2 make build A=apps/thread_test
SMP=4 VSCHED2_DIR=target/vdso-inputs/vsched2 make build A=apps/coroutine_test
SMP=4 VSCHED2_DIR=target/vdso-inputs/vsched2 make build A=apps/thread_test
```

`make run` 的 T05/T06 在 C8/C9 未到前不能执行。

## OS 与 vsched2 的验证分工

- vsched2 C6/C7 主机测试覆盖 K 登记/私有槽、handler 队列绑定、0/1/-1 消费和 `complete_trap` 等库内逻辑；它们不创建真实 per-CPU OS K、不执行真实 trap/栈恢复，也不验证 OS 请求队列和任务生命周期。
- OS B4 必须覆盖 C7 测试看不到的部分：每 CPU 实际创建/登记、K/handler 任务初始化、trap vector 分支、请求队列容量、派发任务、目标 vspace 创建、现场写回和完成发布。
- C8 的选择/R-002 栈交接、C9 的 idle 是运行验收前置；用户来源 trap、最小用户入口由用户另验，不纳入本周 T05。性能测试不并入本组验证。

## 不能由本组证明的内容

- 普通 trap/K 的真实保存/恢复、C8 选择和 R-002 栈交接；本组编译通过不能代替这些。
- handler 在真实中断下不阻塞、请求队列在多核并发下不丢唤醒；必须等 C8/B-RUN。
- idle 的主/次核登记、WFI 唤醒、每核 timer 和 K 优先；必须等 C8/C9/T06。
- 用户来源 trap、目标用户任务库、跨进程接收和完整用户调度器；分别为 A5/A6/O5/O6。
- 现场写回 D-02 的影响只在代码审查和 C8 后带返回值的 trap 中得到最终确认；没有真实 trap 前不把设计路径记作运行结果。
