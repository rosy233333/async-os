# O1 补正：协程中断状态和 OS 等待队列

2026-12-26，属于 [0001](README.md) 的两个独立实施步骤。O1-IRQ 和 O1-WQ 异步路径已实施，真实 OS 运行验收受 Coroutine idle 登记阻塞。基线：OS `de0b493`、vsched2 `6023746`。

## O1-IRQ：任务级 poll 只有一个 IRQ 状态来源

普通路径由 vsched2 `run_coroutine` 恢复 `task.get_irq_state()`、调用 `poll`、保存 `disable()` 的返回值，再处理任务状态。OS 不在外面再次保存/恢复。叶子 Future 的局部临界区、Thread 返回包装、Trap 的 `sstatus` 各有自己的边界，不能随 `IrqWrapper` 一起删除。

| 顺序 | 实现与接口原因 | 同步与检查 |
|---|---|---|
| IRQ-1 | `modules/kernel_guard` 在架构层提供开/关两种合法初始状态的构造能力，返回与 `IrqSave::acquire` 同域的 `usize`；不新增调度器 vtable 项 | 同步 A2。RV64 是 `sstatus.SIE` 掩码，开为 2、关为 0；上层不写裸常量。核对各目标架构的编码，不能把 `bool as usize` 当作状态 |
| IRQ-2 | `modules/taskctx/src/task.rs` 删除 `IrqWrapper`，直接保存 Future，初始化 `TaskInner.irq_state`。不改变 `new`、`new_user` 的已有签名 | 同步 A2。首次普通内核任务开 IRQ；分别以开、关状态返回 Pending，再 poll 时必须恢复前值，Ready/Pending 返回后调度器均关 IRQ |
| IRQ-3 | `modules/trampoline/src/task_api.rs` 仅给旧 `IS_ASYNC` 手动 poll 加局部兼容，见下文 | 同步 A8。分别覆盖 Ready/Pending，父子初值不同、子任务改变 IRQ；检查身份和 IRQ 成对恢复，未跑用户路径时明确标未验收 |
| IRQ-4 | handler、idle 复用 `executor::new_kernel_task`；移除 O4 临时接口 `new_kernel_task_irq_off`、`TaskInner::new_with_initial_irq`，不以名称决定 IRQ。boot/K 通过启动构造保持关 IRQ | 同步 A3/A4 和 O4 切片。检查未发布前设值、登记后仍关、首次进入无短暂开 IRQ；不改变角色、优先级、栈归属和普通发布语义 |
| IRQ-5 | 核对所有任务级 `get_fut().poll` 和 IRQ 写入点；按下方矩阵回归 | 在 B4 分开记录编译、运行、遗留路径和阻塞证据，不用协程测试替代用户运行时验证 |

IRQ-2～4 作为一次一致性切换交付：不能让普通任务仍以零初始化却已失去包装，也不能先删除特殊构造器而让旧包装打开 idle IRQ。失败时整体回退这组变更，保留复现证据。

### 状态及遗留路径

- 初始开：普通 `KernelOnly`、`ProcessKernel`，包括 main、派发任务和两类一次性子服务。初始关：handler、idle、boot、K；K 不走普通 poll。`new_user` 原本直接保存 Future，保持现有初始化，用户态返回留给 A5/O5。
- RISC-V `local_irq_restore` 用 `csrrs`，恢复零不会清 SIE。调用前必须已关中断；不能用 `restore(0)` 替代 `disable()`。登记时按角色显式设值，后续只用保存值，不能每轮重置初值。
- `user_task_top` 中 `t0 == IS_ASYNC` 是运行时分支。先完成所有异步准备；在切换 `CurrentTask` 之前保存调用者 IRQ 并关中断。安装子任务和对应 Waker 后按子任务状态恢复，只 poll 一次；返回立即关中断并把实际状态写回子任务，再处理 Ready/Pending。子任务引用必须存活到写回完成。
- 两个分支均在关中断下恢复原任务身份，再恢复调用者进入兼容段时的 IRQ；不把子任务状态写给父任务。临时身份期间不得 `.await`，不要持锁跨 poll。保留已有返回值/回调约定，不把 Pending 的旧 `Runable` 写入当成合法发布。此处不解决替换身份期间的调度、抢占与生命周期问题，仍由 A5/O5 删除或重做。

## O1-WQ：OS 等待队列专项

独立于 O4/idle 和调度器栈回收问题。不修改 vsched2，不在 OS 队列内直接改任务状态或自行 push。WQ-1 描述修改前的静态风险，未在旧版 OS 动态复现。

### WQ-1：复现与归因

1. **重复 Pending**：非 `thread-api` 的 `WaitUntilFuture` 和 `WaitTimeoutUntilFuture` 每次条件为假都会重写 `_irq_state`（约 282、405 行）。从开 IRQ 起，首次保存开并关 IRQ，返回 Pending；被唤醒但条件仍假，再次保存的可能是关，覆盖最初的开。最终 Ready 只能恢复关。旧包装也可能保留关状态，不能把问题归因于删除包装。
2. **保护配对**：当前调度器不根据抢占计数决定抢占，`modules/taskctx/src/lib.rs` 的抢占回调为空。检查局部保护配对与实际 IRQ 恢复，不以抢占计数判断调度行为。
3. **等待节点身份**：四种等待 Future 都可能在后续 poll 新建 `Arc<WaitWakerNode>`；`WaitTaskList::remove` 按节点移除，不按 `will_wake`。通知已摘除旧节点时无需再删；超时、无关唤醒或取消时新节点不能代替旧节点。检查残留节点是否吞掉下一次 `notify_one`，并区分条件等待与只靠 `_flag` 判断第二次 poll 的无条件等待。
4. **闹钟与取消**：重复登记可能留下多个 alarm；`modules/task_api/src/timers.rs` 按 `will_wake` 取消，不能唯一标识同一任务的不同等待。核对超时、条件满足、通知先摘除、取消和回调已取出五种顺序。不能假定 Drop 一定运行在原任务或原核，禁止从任意 Drop 直接恢复保存的本地 IRQ。
5. **上层寿命**：`modules/aos_api/src/task.rs::wait_queue_wait` 每次创建临时 Future、只 poll 一次，并按 `now + dur` 重算截止时间。Pending 后不能依赖临时对象保留登记。当前未找到仓内有效直接调用者；先核对导出与实际消费者，单独验证跨调用超时不被不断延后。

### WQ-2：修复边界与接口评审

已确认迁移 `aos_api::wait_queue_wait(wq, cx, condition, timeout) -> Poll<bool>` 到 `async fn wait_queue_wait(wq, condition, timeout) -> bool`。调用方改为 `.await`，手动 poll 则必须固定并保留同一 Future 至完成或取消；首次 poll 计算一次截止时间。仓内未发现有效直接调用者。回退时同步回退调用方，不可让临时 Future 在 Pending 后立即撤销登记。

- 优先评估每次 poll 内完成局部 acquire/release，显式保留等待登记而不是跨 Pending 持有 CPU 局部保护。必须先证明在释放保护至调度器消费 Pending 的窗口内早到唤醒不会丢失；保留“检查→登记→再检查”和通知已摘除分支。若仍需跨 Pending，必须证明首次状态只保存一次、所有完成/取消路径能由正确执行者配对释放。仅改为 `Option::get_or_insert` 不足以解决取消和节点问题。
- 同一次等待至多一个有效节点、一个有效闹钟、一个绝对截止时间；保存实际节点，处理 Waker 变化、重复 poll、并发摘除及幂等清理。区分通知、超时、无关重轮询和取消，不误删同任务其他等待。不得持队列锁跨 Pending。
- 先确定上层等待所有权、定时器是否需要独立取消标识及返回语义。若需改变 `wait_queue_wait`、timer 等现有接口或修改既有测试，先列出旧/新签名、调用方、迁移与回退，征求同意；本计划不授权这些变更。同步 A2 的局部保护边界和等待队列说明，单独提交，不与 IRQ 补正合并。

### WQ-3：专项验收

- 覆盖 `wait`、`wait_until`、`wait_timeout`、`wait_timeout_until`。非线程路径从开/关两种状态进入，至少两次 Pending 后条件满足或超时；检查最终 IRQ 等于进入值，保护配对，节点/闹钟回到基线。`thread-api` 同步路径另做对照，不能替代异步测试。
- 覆盖登记前后通知、二次检查转真、无关唤醒、Waker 变化、Pending 后取消、同一 Waker 多等待、超时与通知竞争。核对下一等待者仍能被唤醒、不会重复入队、截止时间不漂移。单核强制交错，四核验证并发；取消后允许已在途回调到达，但不能再次完成已取消等待。
- 在本计划验证记录中列明各场景的 feature、核数、实际执行路径、失败前后证据及未覆盖项。未通过时仅回退 WQ 修改，不恢复任务级双重 IRQ 管理。

## 实施与验证记录

- 异步路径用 `wait_queue/registration.rs` 的私有 FIFO 和按 Arc 身份绑定的登记。条件等待在登记前后检查，通知摘除后条件仍假则重新排队；无条件等待不因无关重轮询完成。每个超时登记有独立代理 Waker，转发目标随 poll 更新；完成或取消时清空目标并取消闹钟。线程阻塞分支沿用原实现。
- `SpinNoIrq` 只保护局部操作，不跨 Pending。`vsched2/src/task_state.rs` 的 Running 唤醒记录 Yield，finish(Pending) 同锁消费；先阻塞则由唤醒发布。当前通知在锁内转发非拥有型调度器 Waker，要求回调不同步重入该队列；宿主测试不证明任意重入 Waker 安全。
- 运行 `rustc --edition=2021 --test --cfg 'feature="irq"' modules/sync/src/wait_queue_host.rs -o target/wait-host && target/wait-host`，4/4 通过。使用真实异步等待代码和宿主锁、模拟时钟/闹钟，覆盖早到通知、重复 Pending、替换 Waker、取消后迟到回调、同 Waker 多闹钟及下一等待者。未验证硬件 IRQ、实际 SMP 竞争或同步线程运行。
- `SMP=1/4`、`LOG=info` 的协程和线程镜像均构建通过。四核协程启动在 CPU 2 登记 idle 时被拒绝，退出码 0 不算通过。首次及后续 poll 的实际 SIE、旧 `IS_ASYNC`、用户态路径和线程等待均待验收。

### 12/26 补测：等待竞争与 RV64 IRQ

宿主测试追加通知与超时竞争、取消与已取出回调竞争（各 64 轮），以及同一 Waker 多等待的 FIFO、定向通知和广播。调试和优化构建均 7/7 通过。并发回调允许多个唤醒提示，检查完成或取消后不再转发。时钟和闹钟由测试线程控制，不测试硬件定时器。静态核对 `6023746` 的 `block_and_wake/waker.rs`：唤醒更新任务状态，必要时发布，不直接重入等待队列；不得将这一点推广到任意自定义 Waker。

RV64 探针直接复用架构层 IRQ 函数，关闭局部中断源，验证调用者与子任务开/关四种组合、嵌套保存、恢复和再次加载。OpenSBI 在 `0x80200000` 进入 S 模式，串口输出 `IRQ PASS`。本机直接加载 ELF 会跳至低地址段 `0x10000`，需用裸镜像。探针不执行真实 `CurrentTask` 切换、`IS_ASYNC` 或调度器 poll。

```sh
set -e
mkdir -p target
for opt in 0 3; do
    rustc --edition=2021 --test --cfg 'feature="irq"' -C opt-level=$opt modules/sync/src/wait_queue_host.rs -o target/wait-host-$opt
    timeout 20 target/wait-host-$opt
done
rustc --edition=2021 --target riscv64gc-unknown-none-elf -O -C panic=abort -C link-arg=-Ttext=0x80200000 modules/kernel_guard/tests-rv64/irq_state.rs -o target/irq-probe
rust-objcopy -O binary target/irq-probe target/irq-probe.bin
timeout 15 qemu-system-riscv64 -machine virt -smp 1 -bios default -kernel target/irq-probe.bin -nographic
```

## 共同回归门槛

使用 `VSCHED2_DIR=../vsched2`，核对固定 SHA、SMP 与 CPU_NUM；分别以 `SMP=1/4` 构建、运行 `apps/coroutine_test` 和 `apps/thread_test`，带 `LOG=info` 核查所有核的 panic 与测试标记。另按上述步骤验证 IRQ、手动 poll 和等待交错，不将通用冒烟当作专项通过。`6023746` 拒绝 Coroutine idle，登记前移已阻断启动；待调度器兼容并更新固定版本后再验收，不绕过登记。既有栈断言和用户运行时未接入分别记账。
