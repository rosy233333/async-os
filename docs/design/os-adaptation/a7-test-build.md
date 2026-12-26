---
status: decided
---

# A7：内核适配的构建与测试

## 目标与范围

回答“这个版本能生成、能编译，还是已经实际运行”。先评审 [A1](a1-vdso-abi.md) 的生成链，再随 A2–A4 增加真实场景；不以 mock、历史二进制或提交时间代替系统结果。完整用户运行时、IPC 和性能测试不在首版内核验收范围。本页是测试设计；O0/O1 的生成与编译记录见 [B4](../../analysis/os-adaptation/kernel-task/b4-validation.md)，运行测试尚未执行。

**本周验收边界（2026-12-20）**：只验收内核来源 trap 和当前入口可独立验证的路径；用户来源 trap 与最小用户入口由用户另行负责，不列入本周计划。下文保留用户来源 trap 的后续测试设计，但不得把未运行的用户来源 trap 记为本轮通过。

**O0/O1 执行记录（12/21）**：`scripts/gen-vdso.sh` 已实现并由 Makefile 在 cargo 前调用，`vdso/build.rs` 只校验 stamp/产物；`CPU_NUM` 与 `SMP` 由 Makefile 成对传入。模板 PR #16 合入 `dca791d9`，调度器固定 `4f71a0d6`。O0 已通过符号/vtable/helper/VVAR 核对，干净生成和 `CPU_NUM=1`、`CPU_NUM=4` 的 wrapper/OS 入口编译通过；wrapper 的传递依赖锁固定为 `scripts/vdso-wrapper.lock`，`thread_test` 的线程接口路径也完成编译。T01 的生成/核对部分与 T02 的 `unsafe` 签名静态检查已执行；T02 的调用样例、T03 的运行部分、T04 及后续场景因 C8/B-RUN 未提供而未跑。

**C7 B-API 重生成记录（12/22）**：B-API 固定为 C7 `5cad8c6` 后，删除 `vdso_output` 的干净生成、符号/vtable/helper/VVAR 核对和 `CPU_NUM=1/4` 编译通过；`TrapInfo` vtable 为 3 项，`new_handler` 已删除。生成器宿主构建的 `RUSTFLAGS` 泄漏也已修复。T01 的 C7 生成部分通过，T02 调用样例、T03 运行部分及 T04 仍等 C8/B-RUN，详见 [B4](../../analysis/os-adaptation/kernel-task/b4-validation.md)。

**C8 B-API 重生成记录（12/22）**：B-API 切至 C8 `c3ac7fc` 后重新生成，符号/vtable/helper/VVAR 核对和 `CPU_NUM=1/4` 的 `coroutine_test`/`thread_test` 编译通过；`Stack` 新增 `alloc_user`、`Context` 删除 `into_user_context`，新增 `raw_uschedule`/`resume_current_thread`。C8 无接口 tag；OS 初始化任务通过 `thread_exit` 进入调度器，T02 调用样例、T03 运行部分、T04 与 B-RUN 仍未执行，详见 [B4](../../analysis/os-adaptation/kernel-task/b4-validation.md)。

**当前基线（12/26）**：`scripts/vdso-pins.env` 固定主线 PR #19 合并 `6023746`（含 C9 idle 和 C10 生命周期改动）。直接使用默认同级目录 `../vsched2`，也可显式传 `VSCHED2_DIR=../vsched2`；不要沿用历史命令中的 `target/vdso-inputs/vsched2`。构建前核对同级检出 HEAD 与固定 SHA 一致。四核 `LOG=info` 已重新生成并链接，但运行未通过，见 [trap/idle B4](../../analysis/os-adaptation/trap-idle/b4-validation.md)。

## 模型与规则

- **I-01**：每次按[三类基线](../../plans/0001-scheduler-adaptation/sync-protocol.md#三类基线)记录版本、配置、命令、完成标志、超时、结果和首个失败点。结果分通过、失败、未跑；未跑注明前置条件。
- **I-02**：`SMP=CPU_NUM`，先 1 后 4；每次换配置或 ABI 重新生成。生成物与镜像一起回退，不手改偏移。
- **I-03**：每个测例开跑前确定预期任务数、最终计数或唯一结束标志和超时。仅启动、打印第一条日志或挂起不算通过。

## 路径与验证矩阵

生成入口已由 O0 提供。按 A1 准备固定版本的检出并生成产物后，从 OS 根目录运行 `SMP=1 make run A=apps/coroutine_test`；`CPU_NUM` 可省略，由 Makefile/生成脚本取 `SMP`，显式同时传入时仍必须相等。换 `A=apps/thread_test`，随后把 `SMP` 改为 4。当前已生成并编译；O2/O3 接线已落地，内核任务 pid 已对齐为 0；`SMP=1/4` 的 `coroutine_test` 已通过（`SMP=1` 日志确认定时器 trap 委派），`thread_test` 仍受 C9 idle 阻塞，B-RUN 尚未整体通过，该入口沿用[原测试分析](../../analysis/os-adaptation/test-plan.md)。

| 编号 / 前置 | 操作 | 判据 |
|---|---|---|
| T01 · B-API | 干净生成，查模板提交、工具链、实际 helper、stamp、导出和镜像布局；分别核对 `.so` 的 `vdso_wrapper` 与宿主 `libvsched2` 两个 Cargo 根；按当前 pin 的 `interface.rs` 对照，不按未到的终版清单；重复生成，再换模板或 CPU 配置 | 相同输入结果一致；输入变化重生成；两个根解析到同一 helper；不配套拒用，VVAR 报告大小与实际页数匹配。 |
| T02 · B-API | 编译普通入口和 `shared_notify`、`retry_shared_wake` 的生成调用样例，检查 `PendingSharedWake` 可引用 | ELF 和 wrapper 都有导出；表项及调用保留 unsafe；无 unsafe 上下文的调用样例应因安全要求编译失败。 |
| T03 · B-API → B-RUN | 按 `config.log` 开、关各生成并构建一次；运行时检查首次输出、次核启动和长消息 | 关闭时无日志初始化依赖；开启时宿主先就绪、同一映射不重复注册，长消息允许截断但不崩溃。内核副本不泄漏 callback 到用户映射；用户映射另列。 |
| T04 · B-RUN | 首任务、双任务 yield、协程与线程 app、提前及重复唤醒、停车和退出 | 两任务均推进，唤醒不丢失、不重复入队，计数及退出符合用例。 |
| T05 · B-RUN 有 trap 支持 | 本周触发内核来源 trap 及当前入口可验证的委派；用户来源 trap 与最小用户入口由用户另验 | 内核现场归属正确，handler 不等待，委派只完成一次；多个 handler 向同一全局请求队列委派并由同一派发任务处理，调度器阻塞队列通知不丢失；K 恢复原执行位置。用户来源 trap 暂不记本周结果。 |
| T06 · B-FULL | 无工作进入 idle，分别在睡前和睡后到达工作，触发时钟和 K Ready | 工作能推进、K 优先、idle 不入普通队列；主次核登记唯一，重复初始化可检测。 |
| T07 · 后续用户态 | 不同基址加载两份映射，核对重定位、日志指针、私有页及共享 VVAR | 第二次加载不破坏第一份地址；用户不调用内核回调。不能用内核日志通过代替。 |

## 接口影响与未决项

不新增运行时 API。旧的单一构建结果改为按基线记录，避免把导出成功误报为可运行。生成脚本、模板依赖与回调契约见 A1。Q-013 的 helper 已在 vsched2 清单和锁文件中同步，仍需在 O0 生成后核对两个 Cargo 根；按[问题台账](../../questions.md)继续跟踪 Q-014；Q-012 已决定将委派创建后移，T05 需验证服务派发与唯一完成，Q-009 只决定旧二进制处置。A7 评审时补足范围内各 app 的实际断言、超时及日志位置，未定义前不标 `decided`；B4 只把差异映射到测试编号。
