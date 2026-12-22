---
status: draft
applies_to:
  - modules/trampoline
  - modules/taskctx
  - modules/executor
  - modules/runtime
  - modules/axhal
  - apps
---

# C0：trap/idle 组实施切片（O2/O3/O4）

> 本文件是 [0001](../README.md) 阶段 C 的 trap/idle 组草案，只覆盖 O2/O3/O4；不是开工批准。路径见 [B1](../../../analysis/os-adaptation/trap-idle/b1-path-mapping.md)，接口见 [B2](../../../analysis/os-adaptation/trap-idle/b2-interface-changes.md)，依赖和待确认项见 [B3](../../../analysis/os-adaptation/trap-idle/b3-change-inventory.md)，验证见 [B4](../../../analysis/os-adaptation/trap-idle/b4-validation.md)。

## 门禁与当前状态

- A3/A4 已于 2026-12-22 通过组评审（`decided`），B-API 固定为 C7 `5cad8c6`；C8/R-002 和 C9 尚未到达。
- B1–B4 和本文件仍是 `draft`，尚未通过用户评审；**未评审不得开工**。B3 的 D-01（K 初始上下文）阻塞 O2，D-02（现场写回）和 D-03（内联/委派）阻塞 O3 的完成/验收，需先确认。
- 当前 OS 只有 O0/O1；K、handler、请求队列、派发任务、idle 和 O2/O3/O4 代码都未开始。C7 的普通 trap 门禁仍由 `trap_entry` 拒绝，不能用本组的编译结果声称 T05 通过。
- 每段实现必须先有通过的 B 文档和本 C0 条目；C8/C9 到达后还需要按 A1 重新生成 C7/C8/C9 对应的 wrapper，不混用旧生成物。

## O2：trap 入口与 per-CPU K

| 项 | 内容 |
|---|---|
| 目标 | 为每 CPU 创建并登记 K；trap 入口按保存现场的 `SPP` 区分用户同步异常/K 与内核异常/中断；内核 trap 保存到当前内核任务；保持 C7 B-API 和 fast path 1024 的现有语义 |
| 覆盖差异 | K-01、P-01；D-01 |
| 前置 | C7 pin（C6 K API、C7 B-API 编译）、O0/O1、A3、B1–B4/B3 D-01 和本 C0 评审；运行还需 C8/R-002 |
| 接口影响 | OS 侧新增 K 角色/初始上下文、per-CPU K 存储、同步服务任务构造路径；调用 `register_shadow_task`/`current_shadow_task`；不改变 vsched2 API，不新增 `from_user` 参数 |
| 实施范围 | Task K 角色和初始状态/优先级；K TCB/占位 Future 与生命周期；主/次核 K 创建和登记；arch slow path 分类及 K 保存分支；初始化失败 panic；保持当前 C7 普通 trap 门禁 |
| 不做 | 不实现 handler/请求队列/派发任务（O3）；不实现 idle（O4）；不修改 C8 的 `kschedule`、R-002 栈交接、用户任务库或用户来源 trap |
| 验证 | B4 的 O2：1/4 核编译、代码/反汇编核对、K 数量和登记失败路径；T05 需等 C8，当前不能执行 |
| 完成标准 | OS 在 C7 上编译通过；每 CPU K 创建/登记路径明确且唯一；保存到 K/当前任务的分支符合 A3；D-01 已确认；未执行项在 B4 明确标为未跑；不以编译替代 trap 运行 |
| 回退 | 回退 O2 的相关代码/生成物；不保留半登记的 K；普通 trap 仍由 C7 门禁拒绝，不能为了“能编译”绕过门禁或恢复旧阻塞 handler |

## O3：handler、请求队列与服务派发任务

| 项 | 内容 |
|---|---|
| 目标 | 每 CPU 创建/登记 handler；`TrapInfo::handle` 不阻塞，按 Q-012 将委派请求放入全局固定队列；单个全局派发任务等待调度器阻塞队列并创建一次性子服务任务；子服务任务只处理一条请求并调用一次 `complete_trap` |
| 覆盖差异 | H-01、H-02、S-01～S-04、D-02、D-03 |
| 前置 | O2；C7 handler/complete/block queue API；A3/Q-012；B1–B4、D-02/D-03 和本 C0 评审；运行还需 C8/B-RUN |
| 接口影响 | 使用 `register_trap_handler`、`trap_handler`、`complete_trap`；OS 内部新增预分配请求队列、派发任务和内核阻塞队列号；不新增 vsched2 请求管理 API；handler 仍按 C7 的 0/1/-1 语义 |
| 实施范围 | handler 同步创建/登记和生命周期；`TrapInfo::handle` 替换旧 `block_on` 路径；请求槽/容量/无分配入队；派发任务、唤醒和排空；按目标 pid 创建/发布子服务任务；现场写回和一次完成；失败/生命周期处理 |
| 不做 | 不实现 O4 idle；不实现用户任务库/用户调度器（A5）和接收队列（A6）；不把用户来源 trap 计入本轮验收；不引入与 Q-012 冲突的 handler 内任务创建 |
| 验证 | B4 的 O3：1/4 核编译、handler 内无阻塞路径静态核对、队列槽/容量断言、调用点和 Arc 生命周期审查；T05 需等 C8/内核来源 trap 入口，当前不能执行 |
| 完成标准 | C7 接口调用完整，旧 `new_handler` 无回退，handler 内没有任务创建/阻塞调用；请求队列/派发/完成路径符合 Q-012；D-02/D-03 已确认；未通过的 T05 明确记为未跑 |
| 回退 | 回退 O3；不保留 handler 内动态创建或不一致的半委派；不能把旧 `block_on` 处理作为隐藏回退，因为 C7 已删除 `new_handler` 且 A3 要求 handler 非阻塞；回退后普通 trap 仍由门禁拒绝 |

## O4：idle 登记与选择

| 项 | 内容 |
|---|---|
| 目标 | C9 到达后，每 CPU 创建/登记只在内核的 idle；异步包装 `idle_entry`；保证开中断 WFI、无任务选择、K 优先、主/次核初始化和 timer 唤醒 |
| 覆盖差异 | L-01、L-02；A4 |
| 前置 | C9 接口；C8/C9 可运行版本；O0/O1/A4、B1–B4 和本 C0 评审；C9 后按 A1 重新生成对应 wrapper |
| 接口影响 | 等 C9 提供 `api::idle_entry() -> !` 和 `register_idle_task(cpu_id, task) -> bool`；OS 侧创建/登记 per-CPU idle，不再创建 `SCHEDULER_WAIT_CONTEXT`；当前 C7 不存在这两个 API |
| 实施范围（C9 后） | 主/次核创建 idle、使用实际 `cpu_id`、登记失败 panic；idle 的 Future 包装、pid=0/最低优先级/开中断；平台 timer 和 WFI 唤醒核对；启动顺序 |
| 不做 | 不在 C9 前实现或伪造 idle 入口；不为用户进程 idle；不改用户调度器；不把旧等待上下文当降级实现 |
| 验证 | 当前不可编译/执行；C9 后按 B4 的 T06（主/次核登记、WFI、时钟唤醒、K Ready 优先、idle 不入队）验证 |
| 完成标准 | C9/C8 到达前不能标 O4 完成；到达后每 CPU 唯一 idle、只在内核、开中断 WFI 和每核 timer 验证通过 |
| 回退 | 回退 O4 代码；保留现有等待上下文删除状态，不为了跑通而重新引入旧等待容器；若 C9 不配套，停在未实现状态 |

## 实施顺序与停止条件

1. 用户确认 B3 D-01～D-03（至少 D-01 先决）并评审 B1–B4、本 C0。
2. O2 先完成 K-01/P-01 的编译和静态核对；C8 未到不代表 O2 的 T05 已通过。
3. O3 在 O2 编译边界上完成；D-02/D-03 的结论必须落到代码和 B4。
4. O4 只在 C9 到达并完成 B-API 重生成后开始；不能提前用 C7 生成物伪装 idle 接口。

任何时候不得绕过 C7/C8 的普通 trap 门禁、不得在 handler 内执行子服务创建、不得以编译结果替代 T05/T06 运行结论。外部标记/发布仍由用户决定，本文件不预写 vsched2 的改动。
