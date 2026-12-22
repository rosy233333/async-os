---
status: decided
applies_to:
  - vdso/build.rs
  - vdso/src/lib.rs
  - vdso/src/vsched2.rs
  - vdso_output
  - modules/trampoline/src/vsched2
  - modules/executor/src/loader.rs
---

# A1：vDSO 生成与 vtable ABI

> 目标设计，不是现状。`Task`/`Context`/`TrapInfo`/`Irq` 的签名以 vsched2 的 [OS 契约](../../../../vsched2/doc/analysis/scheduler-refactor/os-contract.md) 为准；本文只决定 OS 侧如何生成、初始化、校验和映射。设计基线为 vsched2 `merge-18`/`5e50625`；接口补充至 `bd6acc9`（task-model/栈状态）。Q-006 已关闭：采用独立生成脚本，在 `cargo build` 之前生成，`vdso/build.rs` 只校验。
>
> **12/21 实施记录（O0）**：独立生成入口已经落地：`scripts/gen-vdso.sh` 调用 `scripts/vdso-gen`（固定 `dca791d9` 的 `build_vdso`），验证后写入 `VDSO_STAMP`；`vdso/build.rs` 只校验，不再生成。以 `4f71a0d6`、模板 `dca791d9`、工具链 `nightly-2026-05-26` 生成并核对：`.so` 导出 53 个符号、8 个 vtable、43 个函数，两个 Cargo 根的 helper 分别解析为固定 git rev 与模板本地 path。`CPU_NUM=1` 时实测 `VvarData` 为 115752 B（29 页），`CPU_NUM=4` 时为 121968 B（30 页）；脚本拒绝未固定的 vsched2 检出。干净生成的 wrapper 传递依赖由 `scripts/vdso-wrapper.lock` 固定（当前 `x86_64=0.15.4`），删除 `vdso_output` 后重新生成通过。详细命令与边界见 [B4](../../analysis/os-adaptation/kernel-task/b4-validation.md)。
>
> **12/22 C7 B-API 切换**：合作者 main `5cad8c6` 已实现固定 handler 登记、`trap_handler`、`complete_trap`，删除 `TrapInfo::new_handler`；`TrapInfo` vtable 从 4 项变为 3 项。C7 记录报告 49 项主机测试和四核编译通过，普通 trap 仍等 C8，尚无 `sched-api-*` tag。B-API 已固定到 C7；删除 `vdso_output` 后以 C7 干净重生成，得到 55 个导出、8 个 vtable、45 个函数，CPU_NUM=1/4 的 VVAR 为 115752 B/29 页与 121968 B/30 页，`coroutine_test`/`thread_test` 在 1/4 核下完成编译。OS 的 `TrapInfo` 实现已删除 `new_handler`；C7 仍不是 S0。
>
> **12/22 C8 B-API 切换**：合作者 main `c3ac7fc` 已实现 C8；C8 记录报告 56 项主机测试、CPU_NUM=4 编译、vDSO 链接和单 hart QEMU 内核冒烟，尚无 `sched-api-*` tag。C8 接口变化包括：`Stack` 新增 `alloc_user() -> UserStack`，`Context` 删除 `into_user_context`，新增 `raw_uschedule`/`resume_current_thread`，`ShadowTasks` 登记不再要求初始 `ContextType::Trap`（保存现场时检查），`VvarData` 布局改变。B-API 已固定到 C8；以 C8 重新生成得到 57 个导出、8 个 vtable、47 个函数，helper 来源核对通过，SMP=1 的 VVAR 为 115752 B/29 页，SMP=4 为 115824 B/29 页。OS 删除 `into_user_context`，`into_user` 改指向 `raw_uschedule`；`Stack::alloc_user` 当前返回 `UserStack::empty()`（A5 目标用户栈未接线）。`coroutine_test`/`thread_test` 在 1/4 核下编译通过；C8 仍无接口 tag，不是 S0，OS 运行验收和 C9 未完成。

## 问题/目标/非目标

**问题**：async-os 通过 `vdso/build.rs` 从 vsched2 生成 `libvsched2.so` 和 `libvsched2` wrapper，wrapper 的 vtable 字段与函数偏移是生成的。目标接口新增/删除了方法，旧 wrapper 仍按旧参数个数和旧符号表工作；生成目录 `vdso_output` 又被 gitignore，干净检出和不同开发者机器上的生成物可能不一致。只要生成物与契约不一致，OS 可能编译通过但调用错误的函数指针。更严重的是，当前生成放在 `vdso/build.rs` 中：Cargo 在运行 build.rs 前已经解析并编译了 `vdso` 的 path 依赖 `libvsched2`，build.rs 生成的新 wrapper/.so 对同一轮构建无效，必须连续构建两次；多开发者环境和干净检出下更容易出现“构建成功但用的是旧版”。

**目标**：

- 固定生成的来源、工具链、`CPU_NUM` 和输出目录，使生成可复现、可校验；
- 明确内核态/用户态两套 vtable 的初始化者、初始化时机和注册范围；
- 明确 `raw_trap_entry`/`raw_thread_entry`/`raw_run_task`/`raw_kschedule`/`raw_uschedule` 的入口约定；
- 明确 VVAR 大小、接收队列位置和映射上限的 OS 侧责任；
- 生成在 `cargo build` 之前完成，使一次构建就能使用新的 wrapper/.so；`vdso/build.rs` 只做校验，不再生成；
- 给出 O0 的验证方法，使“重新生成”不是手工操作。

**非目标**：

- 不定义 trait 的方法签名和语义（vsched2 契约）；
- 不实现 C 切片，不改 OS 代码；
- 不决定用户运行时的组织方式（A5）和接收队列协议（A6）；
- 不评估 x86_64。

## 设计前现状（代码锚点，O0 前）

| 位置 | 事实 |
|---|---|
| `vdso/build.rs:4-11` | 从 `../../vsched2` 生成，`out_dir="../vdso_output"`，工具链 `nightly-2026-05-26`，feature `vdso_only`。核心数必须由编译时的命令行/环境提供：async-os 用 `SMP`，vsched2 的构建用 `CPU_NUM`；async-os 的构建流程会把 `CPU_NUM` 传给调度器构建，build.rs 本身不设置 `CPU_NUM` |
| `.gitignore:8` | 整个 `vdso_output` 被忽略；干净检出没有 `libvsched2` 路径依赖 |
| `vdso_output/libvsched2/Cargo.toml:6` | 生成结果写死了绝对路径 `/home/rosy/桌面/vsched2` |
| `vdso_output/libvsched2/src/api.rs:6-32` | 旧 `VdsoVTable`：有 `trap_handler`/`push_task_into_process`，没有 `init_vtable_Irq`、`raw_uschedule`、`register_trap_handler`、`register_idle_task`、`current_shadow_task` |
| `vdso_output/libvsched2/src/api.rs:25`、`497-506` | `init_vtable_Task` 仍按 14 个参数生成，包含旧 `match_set_state`/`is_coroutine`/`restore_context`，没有 `set_action`/`state_lock_*` |
| `vdso_output/vdso_version.map` | 导出符号表没有 `raw_uschedule`，有旧 `trap_handler`/`push_task_into_process` |
| `modules/trampoline/src/vsched2/mod.rs:703-719` | 内核初始化只注册 7 个 vtable，然后 `kernel_init_main`；没有 `Irq` |
| `modules/trampoline/src/vsched2/mod.rs:721-729` | 次级核只创建 init stack/task 并 `kernel_init_secondary` |
| `vdso/src/vsched2.rs:1` | 空文件，且 `vdso` crate 依赖 `axhal`/`axalloc`，是内核 crate，不能承担用户态初始化 |
| `vdso/src/lib.rs:36-39`、`59`、`66-70` | 内核 include `.so`、`load_and_init`、把 vDSO 映射到进程；VVAR/VDSO 大小由 `size_of`/ELF 计算 |
| `vdso/src/lib.rs:72-86` | `VVAR_PAGES`/`VVAR_SIZE` 由 `size_of::<VvarData>()` 推导，`VVAR` 放在 `.vvar` |
| `vdso_output/libvsched2/src/loader.rs:102` | wrapper 侧 `VVAR_SIZE` 同样由 `size_of::<VvarData>()` 推导 |
| `modules/executor/src/loader.rs:105-107` | 用户进程的 auxv 写入 `AT_SYSINFO_EHDR = vdso_base`，可作为用户侧取得 vDSO 基址的来源 |
| `modules/executor/src/executor.rs:453` | 内核在进程创建时调用 `process_init`，传入地址空间 |

O0 前的结论：生成物与目标接口已经不一致：合作者 `4f71a0d6` 已有 `set_action`/`state_lock_*`/`poll(cx)`/`context_type`，以及 C6 的 K 登记/查询接口，当时的 `vdso_output` 仍是旧 wrapper。O0 已按批准的 B-API 固定 SHA 重新生成，但还不是 S0；`Context`/`TrapInfo`/handler/idle 的入口还会被后续 C 切片改变，因此 O0 会在这些接口上重复执行，不能一次生成后长期沿用。C7 `5cad8c6` 已改变 `TrapInfo` vtable 和 handler 导出，O0 已按 C7 再次生成并完成 1/4 核编译（见上）；C8/C9 改变其它入口时仍需再生成。

## 模型

```text
三仓固定版本 + 实际 helper + toolchain + CPU_NUM/SMP + 日志配置
  └── vdso_crate_template/build_vdso（由 scripts/gen-vdso.sh 调用）
        └── vdso_output/
              ├── libvsched2.so          （vDSO 本体，映射到内核/用户）
              ├── libvsched2/            （wrapper：函数偏移 + VDSO_VTABLE）
              │     ├── Cargo.toml       （path 依赖 vsched2）
              │     └── src/api.rs       （生成物，禁止手改）
              ├── vdso_version.map       （导出符号）
              └── VDSO_STAMP             （新增：见 I-02）
```

两套 vtable：

| 特权级 | 初始化位置 | 初始化者 | 注册的接口 |
|---|---|---|---|
| 内核 | `init_vsched2()`，在 `kernel_init_main` 前 | OS 内核 | `Task`、`Stack`、`Context`、`TrapInfo`、`SMP`、`VSpace`、`UserData`、`Irq` |
| 用户 | 用户进程内，第一次执行用户 Scheduler 前 | 用户运行时 | `Task`、`Stack`、`Context`、`TrapInfo`、`SMP`、`Irq` |

`VSpace`/`UserData` 是内核地址空间翻译接口，用户侧不注册；用户侧不得注册任何内核函数指针。

## 规则与不变量

- **I-01 生成物是产物**：`vdso_output` 只能由生成器产生；任何手改 `.so`、`api.rs`、符号表、偏移的行为都不允许。
- **I-02 生成可追溯**：记录 OS、vsched2、模板的 SHA，实际解析的 helper 来源和版本、工具链、target、`CPU_NUM/SMP`、日志开关、wrapper 依赖锁及实测 VVAR 大小。生成输入变化须重生成，产物不配套则停止；不得只检查调度器 SHA。
- **I-03 内核 vtable 先于使用**：`kernel_init_main`/`kernel_init_secondary` 前，内核侧所有 vtable 非空；次级核不重复注册内核 vtable，只初始化 per-CPU 状态。
- **I-04 用户 vtable 先于用户 Scheduler**：第一次进入用户 `uschedule`/`push_task` 前，用户侧 `Task`/`Stack`/`Context`/`TrapInfo`/`SMP`/`Irq` 已初始化；用户实现只调用用户代码。
- **I-05 入口只经 vtable**：OS 通过 `VDSO_VTABLE.raw_*` 进入调度模块，不直接链接 `.so` 符号；`raw_trap_entry` 的参数 1 为 trap 类型（0/1/2），参数 2 为 trap 后特权级（1 用户/0 内核）。
- **I-06 不新增 `from_user`**：用户态发生的内核态 trap 与内核态 trap 的区分由 `trap_entry` 读取更新前的 `IN_KERNEL` 完成；OS 侧不引入额外参数。
- **I-07 VVAR 由 `VvarData` 决定**：内核 `.vvar`、wrapper `VVAR_SIZE`、映射大小都从同一个 `size_of::<VvarData>()` 推导；新增接收队列后不写死页数。
- **I-08 VVAR 是跨地址空间共享区**：`RECEIVE_QUEUES` 在 VVAR 中按 pid 索引，进程私有调度数据（用户 Scheduler/用户栈池）在可写私有段，不放进共享 VVAR。
- **I-09 K/内核私有数据不进 VVAR**：`current_shadow_task()` 返回内核私有指针；用户 vtable 不注册、不访问 K、内核调度器和内核栈池。

- **I-10 安全边界不变**：`pub unsafe extern "C" fn` → `unsafe extern "C" fn` 表项及 `pub unsafe fn` wrapper。不得漏导出或变成安全调用；OS 调用点负责裸指针有效性、独占访问和生命周期。
- **I-11 日志按映射初始化**：启用日志时，宿主先安装 logger，模板在 `init_vdso_vtable` 内自动连接 C ABI 字节回调。每份私有数据初始化一次；不跨镜像传 `dyn Log`/`Record`，不向用户映射复制内核回调。

## 模板配套与待决项

12/21 核对：[模板 PR #16](https://github.com/rosy233333/vdso_crate_template/pull/16) 已合入 `dca791d9`，本地模板工作区已更新到该提交，`vdso/Cargo.toml:26` 通过本地 path 依赖 `build_vdso`。合作者 `4f71a0d6` 的两处 helper 声明和 `Cargo.lock` 已固定到 `dca791d9`；async-os 当前根 `Cargo.lock` 仍保留旧的 `5ed6e9c`，要等 O0 重新生成和构建。PR #16 在生成 `.so` 的 `vdso_output/vdso_wrapper` 中生成 source patch，指向相邻模板的 helper；宿主 API crate `vdso_output/libvsched2` 则按 vsched2 的新 Git rev 解析。清单层面两个来源已一致；实际生成物仍须按 Q-013 核对。

| 问题 | 评审要决定什么 | 关闭证据 |
|---|---|---|
| Q-013 | 固定同一模板提交并由生成 wrapper 的 source patch 选取相邻 `vdso_helper`，还是由上游同步 Git rev？同时确定配套 nightly 与生成器入口。 | 分别核对直接构建与生成 wrapper 的 Cargo 根、锁文件、`cargo metadata` 中实际解析的 helper 包 ID/路径及其 Git SHA。确认 patch 生效范围、相邻目录存在且无旧 ABI 混入；不一致先停止。 |
| Q-014 | 核对 logger 安装、自动初始化、主次核顺序、回调与字节缓冲在当前地址空间的可访问性；未具备用户侧回调时明确禁用或推迟方案。 | 给出内核启动调用点、每映射初始化次数和失败处理；按 A7 验证开关、首次输出及次核。用户映射未测则单列，不外推。 |

**Q-013 策略（用户 12/20 选定，12/21 已落地）**：支持的生成入口为 `scripts/gen-vdso.sh`（其内部调用 `build_vdso` 的工具属于 O0 实现，不要求采用独立的 `../vdso_builder`；如采用外部 builder，必须固定其提交且不得使用带未提交改动的工作区）；模板和生成工具链按 `dca791d9`、`nightly-2026-05-26` 固定。helper 采用上游同步策略：

- 由合作者在 vsched2 的 `Cargo.toml` 两处 `vdso_helper` 将 rev 固定到模板提交 `dca791d9`，async-os 只校验实际解析结果。这样 `.so` 与宿主 API 使用同一套 helper，vsched2 的改动仅为依赖版本。
- 备选（不采用）：不改 vsched2，在 async-os 根 `Cargo.toml` 增加针对该 Git URL 的 `vdso_helper` source patch。该补丁依赖本地模板目录，只适合当前 OS 构建布局。

**完成记录**：合作者已在 `4f71a0d6` 中把两处 helper 声明和锁文件同步到 `dca791d9`。O0 生成后用 `cargo metadata` 分别核对了 `.so` 的 `vdso_output/vdso_wrapper` 和宿主 `vdso_output/libvsched2` 两个 Cargo 根：前者解析到模板本地 path，后者解析到固定 git rev；清单一致没有被当作单独证据。

**Q-014 内核范围已明确**：`axlog::init()` 在主核启动早期完成；`runtime::rust_main` 随后调用 `executor::init()`，其中 `vdso::init()` → `load_and_init(0)` → 生成的 `init_vdso_vtable` 自动安装日志回调。次核只走 `executor::init_secondary`/`init_vsched2_secondary`，不重复初始化 vtable 或日志。内核副本的 callback 与 vDSO 在同一内核地址空间，回调参数只在调用期间有效；1024 B 栈缓冲、等级快照和截断限制已接受。每份私有数据必须只初始化一次，用户映射禁止使用内核 callback，相关映射与初始化路径留给 A5。因此 Q-014 的内核/O0 路径已定，用户侧仍待 A5；A7 只验收内核开关、首次输出和次核行为，不把用户映射记为已通过。

日志等级为初始化时快照，缓冲占栈 1024 B，长消息可能截断，`flush` 不转发。映射评审另查含重定位目标的只读段是否使用私有页：不同基址二次加载不得覆盖第一份绝对地址；分别核对代码、私有数据、VVAR 与内核私有对象，不能仅凭模板更新说明判定已通过。

## 初始化时序

### 内核

1. `vdso::init()`：include `.so`，`load_and_init(0)` 加载/重定位内核副本，初始化内核空间 vtable 偏移（`vdso/src/lib.rs:59`）。
2. `trampoline::init_trampoline` → `executor::init` → `init_vsched2`：注册内核 `Task`/`Stack`/`Context`/`TrapInfo`/`SMP`/`VSpace`/`UserData`/`Irq`，创建 init stack 和 init task，调用 `kernel_init_main`（`modules/trampoline/src/vsched2/mod.rs:703-719`）。
3. 次级核：创建自己的 init stack/task，调用 `kernel_init_secondary`；per-CPU K、idle、handler 的登记放在 A3/A4 定义的初始化步骤，不在这里重复注册全局 vtable。

### 用户进程

1. 内核 `load_app` 映射 vDSO/VVAR，把 `vdso_base` 写入 auxv 的 `AT_SYSINFO_EHDR`（`modules/executor/src/loader.rs:105-107`）。
2. 内核 `process_init(vspace)` 初始化该进程的用户 Scheduler 和用户栈池等私有数据（`modules/executor/src/executor.rs:453`）。
3. 用户运行时在用户态读取 auxv，取得 `vdso_base`，调用 `init_vdso_vtable(base)` 初始化**用户侧** wrapper 的函数偏移。
4. 用户运行时注册用户 `Task`/`Stack`/`Context`/`TrapInfo`/`SMP`/`Irq`。
5. 之后才允许进入 `uschedule` 或调用用户侧 `push_task`。

**引导边界**：首次进入用户态时，用户 Scheduler 是否已有可运行任务、用户 vtable 由哪段用户代码初始化，属于 A5 的核心问题；A1 只固定“任何用户 Scheduler 入口前必须完成第 3、4 步”，不在 A1 选定 bootstrap 方案。

## 接口影响

| 项 | 旧 | 新 | 理由 |
|---|---|---|---|
| 生成方式 | 旧 `vdso_output` 可被手工保留/修改 | 只通过 `scripts/gen-vdso.sh` 调用 pin 的 `build_vdso` 从 pin 的 vsched2 生成；记录 stamp | 旧生成物已与 `interface.rs` 不一致 |
| `init_vtable_Task` | 14 个参数，含 `match_set_state`/`is_coroutine`/`restore_context` | 按目标 `Task` 方法集合生成，含 `set_action`/`state_lock_*`/`context_type`/`restore_thread_context`/`restore_trap_context`/`set_wake_data` | 方法增删会改变参数个数和偏移；手改不可维护 |
| `init_vtable_Context` | 3 个参数，含 `into_user_context` | 2 个参数（`into_kernel`/`into_user`） | `into_user_context` 删除 |
| `init_vtable_TrapInfo` | 4 个参数，含 `new_handler` | 3 个参数（`from_task`/`handle`/`dealloc`），另加 `register_trap_handler` 与 `complete_trap` API | handler 改由 OS 创建并登记；子服务任务通过 `complete_trap` 发布 |
| `Irq` | 无 | 新增 `init_vtable_Irq`（`disable`/`restore`） | 共享代码不能按编译目标依赖 `kernel_guard` |
| 入口符号 | 无 `raw_uschedule` | 生成 `raw_uschedule`；保留 `raw_trap_entry`/`raw_thread_entry`/`raw_run_task`/`raw_kschedule` | 目标 `into_user`/`uschedule` 路径需要 |
| K/idle | 无接口 | 生成 `current_shadow_task`/`register_idle_task` 等入口 | OS trap 入口和 idle 创建需要 |
| 跨进程 | `push_task_into_process` | 删除/限制；新增接收队列接口 | 发送方不能直接推目标就绪队列 |
| 用户基址 | 无约定 | auxv `AT_SYSINFO_EHDR` | 用户运行时不需要新系统调用即可定位 vDSO |
| VVAR | 大小由旧 `VvarData` 决定 | 随 `VvarData` 接收队列增长，映射必须覆盖 | 接收队列按 pid 索引 |

具体函数名以 vsched2 C1–C10 合入后的 `interface.rs` 和生成物为准；本表只约束“必须删除旧项、必须包含新项”。

## 构建与验证

### 生成入口（O0 实现，Q-006 已关闭）

采用独立生成脚本 `scripts/gen-vdso.sh`（或等价的 `cargo xtask`），在 `cargo build` **之前**运行；`vdso/build.rs` 改为只校验，不再生成。脚本职责：

1. 显式指定并核对调度器和模板路径、固定 SHA 及干净状态；发布时调度器 SHA 必须对应接口 tag，不默认跟随 sibling HEAD；
2. 要求 `CPU_NUM` 与 OS 的 `SMP` 成对；显式同时给出时必须相等，未给出 `CPU_NUM` 时由 Makefile 和生成脚本取 `SMP`。直接调用 cargo 时仍必须让 Cargo 进程在编译调度器依赖前看到 `CPU_NUM`，`vdso/build.rs` 无法安全地事后补值；
3. 核对 `../../vdso_crate_template` 的实际提交与 `build_vdso` 一致后运行；如调用外部 builder，先核对/固定其提交且确认工作区干净；按 Q-013 检查 `.so` wrapper 与宿主 API 的实际 helper 解析；
4. 把生成 `vdso_output/libvsched2/Cargo.toml` 和 `vdso_output/vdso_wrapper/Cargo.toml` 中写死的绝对路径改成相对路径（或推动生成器支持相对路径）；
5. 按 I-02 写入 `vdso_output/VDSO_STAMP`；
6. 对比 `vdso_version.map` 与目标入口/`init_vtable_*` 集合，缺项直接失败；
7. 不把生成物加入 git；干净检出的 README/Makefile 必须先跑该脚本。
8. 在生成 wrapper 前注入 `scripts/vdso-wrapper.lock`，生成后与该 seed 比较；Cargo 若无锁重新解析到与固定工具链不兼容的传递依赖（例如 `x86_64 0.15.5`），生成必须失败，更新锁必须显式评审。

### 为什么 build.rs 里生成需要两次构建

Cargo 先解析/编译 `vdso` 的 path 依赖 `libvsched2`，再运行 `vdso/build.rs`。build.rs 生成的新 wrapper/.so 对已经编译的依赖无效，只能下一轮生效；这不是缓存偶发问题，而是依赖顺序决定的。

改为独立脚本后，顺序变成：

```text
gen-vdso.sh (pin + CPU_NUM/SMP)
  → vdso_output/{libvsched2, libvsched2.so, VDSO_STAMP}
  → cargo build
      → libvsched2（重新读取生成物）
      → vdso build.rs（只校验）
      → vdso（include 新的 .so）
```

新一轮 cargo 会重新读取 path 依赖并重编译 `libvsched2`/`vdso`，因此一次 async-os 构建即可（脚本内部的 vsched2 构建不计入）。成立条件：

- `vdso/build.rs` 只校验 stamp/产物，不生成；保留生成会与脚本竞争，仍可能一轮旧一轮新；
- 构建入口（Makefile/CI/README）总是先跑脚本；
- 直接 `cargo build` 且产物目录缺失时，Cargo 会在解析 path 依赖时失败；stamp 不匹配时 build.rs 明确报错并提示运行脚本，不能静默使用旧产物；
- build.rs 对 `.so` 和 wrapper 发 `cargo:rerun-if-changed`，保证 `.so` 变化时 `vdso` 重新编译；
- 脚本按 I-02 的生成输入幂等，避免每次全量生成。验证矩阵见 [A7](a7-test-build.md)。

### 验证项

| 测试 | 目的 | 方式 |
|---|---|---|
| 单轮生效 | 生成后只跑一次 cargo，使用的就是新 wrapper/.so | 删除 `vdso_output`，运行 `scripts/gen-vdso.sh`，再跑一次 `make`；确认 `libvsched2`/`vdso` 被重新编译、vtable 参数与 `interface.rs` 一致 |
| 生成可重复 | 从 pin 的 commit 可重复生成 | 重复运行脚本，stamp/符号表不变 |
| 符号/vtable 与当前 pin 对齐（O0） | 生成物和当前固定接口逐项一致；C8 pin 的 `TrapInfo` 为 3 项、`Stack` 为 4 项、`Context` 为 2 项，已删除 `into_user_context`，已有 `raw_uschedule`/`register_trap_handler`/`complete_trap` 等；C9 的其它入口尚未出现，按实际 pin 记录，不能按终版清单误判 | 对照固定提交的 `src/interface.rs`、`vdso_version.map`、`api.rs` 的参数个数 |
| 符号/vtable 终版移除 | C10 终版不再有 `is_coroutine`/`restore_context`/`match_set_state`/`new_handler`/`into_user_context`；有 `Irq`/`raw_uschedule`/`register_*`/`current_shadow_task`/`complete_trap`/`current_task_waker`/`park_current` | C8 已同步到对应入口；C9/C10 的同步点再检查，不能用未到的终版要求阻塞当前 B-API |
| 无脚本构建 | 避免静默使用旧产物 | 删除/改 stamp 后直接 `cargo build -p trampoline`，build.rs 必须失败并提示运行生成脚本 |
| 内核初始化 | 所有内核 vtable 非空，启动到第一个任务 | `SMP=1 CPU_NUM=1 make run A=apps/coroutine_test` |
| 用户初始化 | `init_vdso_vtable(base)` 后 `SMP::cpu_id` 等用户实现可调用；不调用内核函数 | A5 落地后的用户 smoke 测例 |
| 干净检出 | 新 clone 按文档可生成并编译 | `rm -rf vdso_output && SMP=4 CPU_NUM=4 scripts/gen-vdso.sh && SMP=4 CPU_NUM=4 make run` |
| 多核 | `CPU_NUM=SMP=4` 时数组大小与 OS 一致 | `SMP=4 CPU_NUM=4 make run` |
| 变更 vsched2 | 换接口 tag/commit 后重新生成 | 修改 `VSCHED2_COMMIT`，脚本重新生成，单次构建后符号表与旧版不同 |

## 未决/风险

1. **vsched2 代码与接口基线**：O0 以 C6 `4f71a0d6` 生成并通过接口核对，随后按 C7 `5cad8c6` 和 C8 `c3ac7fc` 重新生成并通过 1/4 核编译；C8 在 OS 端新增 `alloc_user`，目前仍为 `UserStack::empty()` 的 A5 占位，`into_user` 已指向 `raw_uschedule`。OS 初始化任务通过 `thread_exit` 进入 C8 调度器，`raw_kschedule` 不是这条 OS 启动路径的入口；运行验收仍需 O2/O3 与 B-RUN；C9 改变 idle 入口时还要继续重新生成。
2. **生成器写绝对路径**：O0 已由脚本把两个生成项目的 `path` 改写为相对路径，并由 `verify-vdso.py` 检查，不再留下绝对依赖。
3. **`vdso_output` 被忽略**：O0 已把生成脚本设为 Makefile 前置；产物缺失或 stamp 不匹配时 `vdso/build.rs` 报错，不会静默使用旧产物。
4. **工具链固定**：OS 的 `rust-toolchain.toml`、生成的 `.so` 和生成工具统一使用 `nightly-2026-05-26`；合作者独立测试记录的 `nightly-2025-12-12` 不是 OS 产物的工具链基线。工具链升级要单独验证。
5. **用户运行时位置**：`vdso/src/vsched2.rs` 是内核 crate 里的空文件，不能作为用户初始化实现；A5 要决定用户运行时 crate 和首次进入用户态的引导方式。
6. **VVAR 容量**：O0 已实测当前 pin 的 `VvarData` 大小（`CPU_NUM=1` 29 页，`CPU_NUM=4` 30 页）；接收队列落成后的容量与映射上限仍由 A6 验证。
7. **build.rs 仍生成**：O0 已关闭：`vdso/build.rs` 现在只校验 stamp、输入和产物。
8. **helper 双版本**：O0 已用 `cargo metadata` 核对两个 Cargo 根：宿主侧来自固定 git rev，wrapper 侧来自固定模板的本地 path。
9. **日志初始化范围**：内核路径已按启动顺序设计；用户映射的 vtable/回调初始化属于 A5，本轮不验收，也不能把内核 callback 复制到用户地址空间。
10. **生成期传递依赖**：wrapper 是独立 Cargo 项目，干净生成会重新解析依赖；当前以 `scripts/vdso-wrapper.lock` 固定（`x86_64=0.15.4`），脚本注入并在生成后比较，`vdso/build.rs` 校验 seed 的 FNV 值。没有锁的新解析可能选到与 `nightly-2026-05-26` 不兼容的 `x86_64`；依赖更新时必须显式更新 seed 并重新验证，不能移除该检查。

## 相关文档

- [设计索引](README.md)
- [A2：Task、状态与 action](a2-task-state-action.md)
- [0001 调度器适配计划](../../plans/0001-scheduler-adaptation/README.md)
- [OS 契约](../../../../vsched2/doc/analysis/scheduler-refactor/os-contract.md)
- [vsched2 B2 接口变更表](../../../../vsched2/doc/analysis/scheduler-refactor/b2-interface-changes.md)
- [async-os 现状](../../analysis/os-adaptation/current-state.md)
