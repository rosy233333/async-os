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

> 测试场景和通过标准以 [A7](../../../design/os-adaptation/a7-test-build.md) 为准；本文只把 [B1](b1-path-mapping.md) 的差异编号映射到测试，不再定义第二套验收。2026-12-21 已执行 O0/O1 在 C6 上的生成与 B-API 编译；2026-12-22 已按 C7 和 C8 重新生成并通过 1/4 核 B-API 编译（见文末 C7/C8 记录；C8 仍无接口 tag）。B-RUN 及 C9 的运行场景未执行。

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

下面命令块保留 O0/O1 在 C6 `4f71a0d6` 时的验证命令；当前 B-API 已切至 C8
`c3ac7fc`，C8 的生成/编译记录见文末。两种情况下 `VSCHED2_DIR` 都必须指向对应 pin
的干净检出；本机核对时使用 `target/vdso-inputs/vsched2`（当前已切至 C8 提交）。
默认的 `../vsched2` 当前是离线镜像 `99cb356`，脚本会拒绝它。模板固定使用相邻的
`../vdso_crate_template@dca791d9`。

```text
# O0/O1 已验证的生成与编译
export VSCHED2_DIR=<pinned 4f71a0d6 checkout>
SMP=1 CPU_NUM=1 scripts/gen-vdso.sh
SMP=1 CPU_NUM=1 make build A=apps/coroutine_test
SMP=1 CPU_NUM=1 make build A=apps/thread_test

SMP=4 CPU_NUM=4 scripts/gen-vdso.sh
SMP=4 CPU_NUM=4 make build A=apps/coroutine_test
SMP=4 CPU_NUM=4 make build A=apps/thread_test

# C8/B-RUN 到达后再执行；本轮未跑
SMP=1 CPU_NUM=1 make run A=apps/coroutine_test
SMP=1 CPU_NUM=1 make run A=apps/thread_test
SMP=4 CPU_NUM=4 make run A=apps/coroutine_test
SMP=4 CPU_NUM=4 make run A=apps/thread_test
```

`CPU_NUM` 可以省略；Makefile 会把它赋为 `SMP`，直接运行生成脚本时也会做同样的默认赋值。
上面保留显式传入两者的命令。显式同时传入时，两者必须相等；直接调用 cargo 而不是
make 时，仍需在 Cargo 编译依赖前同时提供 `SMP` 和 `CPU_NUM`。

生成入口已经存在并由 Makefile 自动调用。最小内核验证入口沿用现有
`apps/coroutine_test` → `apps/thread_test`，不另建 hello 类应用。上面列出的
`make run` 是后续 B-RUN 命令；OS 初始化流通过 `arch_boot` 的
`rust_entry`/`rust_entry_secondary` 中的 `thread_exit` 进入 C8 调度器，但 B-RUN
尚未执行，K/handler 和 C8 运行边界也尚未完成，当前不能记作通过。

## O0/O1 执行记录（2026-12-21）

| 检查 | 执行/证据 | 结果 |
|---|---|---|
| 固定输入生成 | `SMP=1/4 CPU_NUM=1/4 scripts/gen-vdso.sh --force`；输入为 `4f71a0d6`、模板 `dca791d9`、`nightly-2026-05-26`；核对 `VDSO_STAMP`、导出表、生成的 `api.rs` 和 ELF `.dynsym` | 通过；`.so` 53 个导出、8 个 vtable、43 个函数；wrapper 的每个函数偏移与 ELF 值一致 |
| 干净生成 | 删除整个 `vdso_output` 后运行脚本 | 通过；wrapper 的 `Cargo.lock` seed 固定为当前解析（`x86_64=0.15.4`）且未被 Cargo 改写；否则脚本/构建应失败 |
| 生成器拒绝旧输入 | 用默认 `../vsched2@99cb356` 运行脚本；`SMP=4 CPU_NUM=2`；缺失 stamp；篡改 stamp 的 `smp` | 全部按预期失败并给出原因，没有静默使用旧产物 |
| 重复生成 | 同一输入再次 `--force`，比较 `.so` 与 stamp | 哈希一致 |
| helper 来源 | `cargo metadata` 分别读取 `.so` 的 `vdso_wrapper` 与宿主 `libvsched2` 两个 Cargo 根 | wrapper 解析为模板本地 path，宿主解析为固定 git rev；两者均为 `dca791d9` |
| VVAR 大小 | `cargo rustc ... -- -Zprint-type-sizes` 测 `VvarData` | `CPU_NUM=1`：115752 B / 29 页；`CPU_NUM=4`：121968 B / 30 页；stamp 与页数一致 |
| 日志开关 | `VDSO_LOG=0` 生成并编译 `coroutine_test`；`VDSO_LOG=1` 生成并编译 | 均通过；关闭日志时不导出 `init_log` |
| B-API 编译 | `SMP=1` 与 `SMP=4` 下分别编译 `apps/coroutine_test`、`apps/thread_test` | 全部通过；`thread_test` 启用 `thread-api` 路径 |
| unsafe ABI | 生成校验检查 `shared_notify`、`retry_shared_wake` 的生成签名和 vtable 表项 | 通过；wrapper 与 C 函数指针保留 `unsafe` |
| 调用样例 | `shared_notify`/`retry_shared_wake` 的编译样例，以及缺少 `unsafe` 的负例 | **未执行**；本次只校验生成签名与 vtable 的 `unsafe` 属性 |
| 运行 | `make run ...`、真实 yield/线程/提前唤醒/退出、T03 运行部分、T04 | **未跑**；C6 没有可运行的选择循环，需等 C8/B-RUN |

### O1 代码核对

- `Task` 的 C6 20 个方法已实现；状态只接受调度器四态，内部 `Blocking`/`Waked` 泄漏时 panic。
- 状态锁由持有者 CPU token + 关中断实现；跨核获取自旋，只有同一 CPU 再次获取才判定为嵌套，`state`/`set_state`/`set_action` 由调用方持锁；修复该并发判定后 `coroutine_test`/`thread_test` 在 4 核下重新编译通过。`TaskInner` 已有 action、wake data、IRQ state，`Task` 实现改用无锁访问器。
- `restore_thread_context`/`restore_trap_context` 已拆分；trap 恢复按 `sstatus.SPP` 选择 `preempt_return`/`user_return`。`Task::context_type` 从 `StackCtx` 判定。
- `Irq` 已实现并注册；`priority` 直接读取 `sched_status.priority` 并限制在 0–15，handler 构造默认优先级为 0（Q-005 的边界值由编译期断言覆盖）。
- `WaitTaskList`、定时器不再写任务状态；线程等待和 join 使用 `scheduler_waker` + `park_current`；协程的 yield/exit future 转给调度器 API；线程 yield/exit 使用调度器入口。`taskctx::wakeup_task`、executor 退出/异步 syscall 和网络模块的旧 Waker 调用仍留给 A5/兼容路径，不作为新等待机制。
- `TrapInfo::handle` 只完成 C6 签名适配，仍保留旧的阻塞实现并返回 0；这不是 A3/C7 的最终 handler。`thread_stack` 语义仍未审定，等 C8。

## 不能由本组证明的内容

- 真实 `sret`/线程/协程恢复、C8 栈交接、C9 idle、C7 trap/handler 和多核时间窗口；B-API 编译或主机审计不能替代。
- 用户来源 trap、用户任务库、跨进程接收队列和用户态调度器；分别属于 O5/O6 及后续验证。
- 状态锁的跨核自旋/同核嵌套区分已按持有者 CPU token 实现并通过编译核对，但真实多核竞争仍需 B-RUN 测例验证；不能只用代码审查代替。
- 旧二进制和历史测例不是新接口的证据（A7/Q-009）。

## C7 B-API 切换记录（2026-12-22）

本节记录将 B-API 从 C6 `4f71a0d6` 切换到 C7 `5cad8c6` 的接口与编译结果；不包含
O2/O3 的 K、handler 注册、子服务任务或运行时实现。

| 检查 | 执行/证据 | 结果 |
|---|---|---|
| 固定输入 | `scripts/vdso-pins.env` 更新为 C7 `5cad8c6`；模板/vDSO 工具链仍为 `dca791d9`/`nightly-2026-05-26` | C7 无 `sched-api-*` tag；只能记为 B-API，不是 S0 |
| 接口核对 | 对照 C7 `interface.rs`/`api.rs`：`TrapInfo` vtable 由 4 项变为 3 项，`new_handler` 删除，新增 `register_trap_handler`/`complete_trap` | 生成物 55 个导出、8 个 vtable、45 个函数；`TrapInfo` 为 `from_task`/`handle`/`dealloc` |
| 干净生成 | 删除整个 `vdso_output` 后用 C7、SMP=4 执行 `scripts/gen-vdso.sh` | 通过；生成后重新核对符号、vtable、helper 和 VVAR |
| VVAR | C7 下分别生成 SMP=1/4 | `CPU_NUM=1`：115752 B / 29 页；`CPU_NUM=4`：121968 B / 30 页 |
| OS 适配 | 删除 OS `TrapInfo` 的 `new_handler` 实现，其余 Task/TrapInfo vtable 按 C7 生成 | `coroutine_test`/`thread_test` 在 SMP=1、4 下编译通过 |
| 生成器宿主构建 | 从 `make` 调用生成器并切换 SMP，使 host `vdso-gen` 重建 | 发现 Makefile 导出的 RISC-V `RUSTFLAGS` 污染 host 链接；`scripts/gen-vdso.sh` 已清除 host 的 `RUSTFLAGS`/`CARGO_ENCODED_RUSTFLAGS`，SMP=1 重试通过 |
| 未重跑项 | T01 重复生成/非法输入拒绝/日志开关组合、T02 调用样例、T03 运行部分、T04 | 不计为 C7 通过证据；C8/B-RUN 及后续轮次仍须补 |
| 运行 | C8/B-RUN、真实 trap/handler/委派 | **未跑**；C7 的普通 trap 入口仍受 C8/R-002 门禁 |

## C8 B-API 切换记录（2026-12-22）

本节记录将 B-API 从 C7 `5cad8c6` 切换到 C8 `c3ac7fcf89d73b68a516dbadc6ca8649af09e09d` 的
接口与编译结果；不包含 O2/O3 的 K/handler 注册、子服务任务或 OS 运行验收。C8 没有
`sched-api-*` tag，仍只是 B-API。

| 检查 | 执行/证据 | 结果 |
|---|---|---|
| 固定输入 | `scripts/vdso-pins.env` 更新为 C8 `c3ac7fc`；模板/vDSO 工具链仍为 `dca791d9`/`nightly-2026-05-26` | C8 无 `sched-api-*` tag；不是 S0 |
| C8 实现范围 | 对照 C8 记录和 C7→C8 diff：`ShadowTasks` 登记移除初始 `ContextType::Trap` 检查，`Stack` 新增 `alloc_user`，`Context` 删除 `into_user_context`，新增 `raw_uschedule`/`resume_current_thread`，`VvarData` 布局改变；普通 trap 解除门禁但 K/handler 缺失时仍拒绝 | C8 记录报告 56 项主机测试、四核编译、vDSO 链接和单 hart QEMU 内核冒烟；这些不是 OS 验收 |
| 接口/生成物 | C8 生成后核对导出、vtable 和 helper | 57 个导出、8 个 vtable、47 个函数；helper 来源核对通过（模板 `dca791d9`） |
| VVAR | C8 下分别生成 SMP=1/4 | `CPU_NUM=1`：115752 B / 29 页；`CPU_NUM=4`：115824 B / 29 页 |
| OS 适配 | 删除 `ContextImpl::into_user_context`；`into_user` 改指向 `raw_uschedule`；新增 `Stack::alloc_user`，当前返回 `UserStack::empty()`，目标用户栈留给 A5 | `coroutine_test`/`thread_test` 在 SMP=1、4 下编译通过 |
| OS 调度入口 | 主核 `arch_boot::rust_entry` 和副核 `arch_boot::rust_entry_secondary` 调用 `thread_exit`；`thread_exit` → C8 `exit` → OS `Task::resched` → `raw_thread_entry`，初始化流由此进入调度器。`raw_kschedule` 不被这条 OS 启动路径使用 | 入口存在不等于 B-RUN；路径正确性仍需运行验证 |
| OS 现状 | OS 已创建/登记 K 和每 CPU handler；O3 的请求队列、派发任务、子服务任务和现场写回已实现并完成 1/4 核编译；内核任务 pid 已对齐为 0；`SMP=1/4` 的 `coroutine_test` 已通过（`SMP=1` 日志确认定时器 trap 委派），`thread_test` 仍受 C9 idle 阻塞；`Stack::alloc_user` 返回空（A5）；当前 OS 直接创建的任务是 `Coroutine`，没有单独的首次 Thread 启动包装；C8-04/09/10 设计已补入 A2/A3/B/C（已确认） | 编译通过不代表 B-RUN；运行已取得部分结果，详见 [trap/idle B4](../trap-idle/b4-validation.md) |
| 未重跑项 | T01 重复生成/非法输入/日志开关、T02 调用样例、C8 库测试本身 | 不计为 C8 B-API 通过证据之外的结论 |

## 启动入口统一（2026-12-22）

按用户确认，副核的初始化线程退出从 `runtime::rust_main_secondary` 移到
`arch_boot::rust_entry_secondary`：

- `runtime::rust_main_secondary` 不再返回 `!`；初始化、等待所有 CPU、开中断和
  TLS 初始化完成后正常返回，不再在 `runtime` 中禁中断或调用 `thread_exit`。
- `arch_boot::rust_entry_secondary` 调用 `runtime::rust_main_secondary` 后禁中断并
  调用 `thread_exit`，与主核 `arch_boot::rust_entry` 的入口位置一致。
- 重新执行 `SMP=1` 与 `SMP=4` 的 `coroutine_test`/`thread_test` 编译，全部通过；
  未执行 B-RUN，不能据此声称调度器运行验证完成。
