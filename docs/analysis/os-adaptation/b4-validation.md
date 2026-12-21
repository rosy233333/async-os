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
  - apps
---

# B4：内核任务组的验证映射（O0/O1）

> 测试场景和通过标准以 [A7](../../design/os-adaptation/a7-test-build.md) 为准；本文只把 [B1](b1-path-mapping.md) 的差异编号映射到测试，不再定义第二套验收。当前没有任何本轮通过记录。

## 差异到测试的映射

| 差异 | 验证项（A7 / A2） | 前置 | 通过标准 |
|---|---|---|---|
| G-01、G-04 | T01：干净生成后只构建一次；绕过脚本直接构建时明确失败 | 模板、vsched2 pin 可用 | 生成产物与脚本/stamp 一致；没有静默旧产物 |
| G-02、G-03 | T01：检查模板/调度器 SHA、helper、toolchain、`CPU_NUM/SMP`、两个生成 Cargo 根及路径 | `4f71a0d6`、模板 `dca791d9` | 输入变化触发重生成；两个 Cargo 根 helper 一致；无绝对路径依赖 |
| G-05、N-01 | T02 + 编译：vtable 含 `Irq` 与当前 pin 的 Task 方法集，没有按终版清单误判 | 已生成 wrapper | 生成的符号、`api.rs` 和 OS 注册项对应；编译通过 |
| G-05、V-01 | T01/T02：最小内核构建入口和生成后编译 | O0 产物；O1 完成接口适配后 | O0 只证明生成物可编译，不声称 OS 镜像可编译；O1 完成后 OS 构建通过，失败点可定位 |
| N-02、T-03、T-04 | T03 的日志构建 + 后续 B-RUN 的 T04 | 内核日志打开；C8 可运行版本 | 主核先安装 logger、次核不重复初始化；真实任务切换后才声明运行时通过 |
| T-01、T-02、T-06 | B4 代码审计 + 编译；T04 做运行时验证 | O1 补丁 | `state`/`action` 只由调度器设置，状态锁调用点无锁外访问/重复获取；默认优先级与 Q-005 一致 |
| T-05 | A2 的边界值测试：0、1、16、99、超出范围值；K/idle/handler | O1 编译 | 返回值限制在 0–15；默认内核任务 1；用户任务转换只在 A5 |
| T-07 | A2 的等待/唤醒场景 + T04（B-RUN） | C8 可运行版本 | 等待队列/定时器只注册 Waker，不写状态；提前唤醒不丢失、不重复入队 |
| T-08、I-01 | 编译与 C8 后的真实线程/栈验证；IRQ vtable 注册 | C8 与可运行版本 | `thread_stack` 指针对象/回收责任与 C8 一致；`Irq` 的 disable/restore 在内核态生效 |

## 构建与运行命令

沿用 [A7](../../design/os-adaptation/a7-test-build.md) 和 [测试分析](test-plan.md)：

```text
# O0 先实现独立生成入口和 build.rs 校验后
SMP=1 CPU_NUM=1 scripts/gen-vdso.sh
SMP=1 CPU_NUM=1 make run A=apps/coroutine_test
SMP=1 CPU_NUM=1 make run A=apps/thread_test

# 接口和单核通过后
SMP=4 CPU_NUM=4 scripts/gen-vdso.sh
SMP=4 CPU_NUM=4 make run A=apps/coroutine_test
SMP=4 CPU_NUM=4 make run A=apps/thread_test
```

当前 `scripts/gen-vdso.sh` 不存在，不能把这些命令记作已执行；O0 先完成入口再启用。最小内核验证入口沿用现有 `apps/coroutine_test` → `apps/thread_test`，不另建 hello 类应用。

## 不能由本组证明的内容

- 真实 `sret`/线程/协程恢复、C8 栈交接、C9 idle、C7 trap/handler 和多核时间窗口；B-API 编译或主机审计不能替代。
- 用户来源 trap、用户任务库、跨进程接收队列和用户态调度器；分别属于 O5/O6 及后续验证。
- 状态锁在新 C6 之后的真实多核竞争：只能先做调用点审计，再用 B-RUN 和多核测例验证。
- 旧二进制和历史测例不是新接口的证据（A7/Q-009）。
