---
status: active
---

# 跨仓协作协议（async-os 侧）

> 本文件是 async-os 会话执行协作规则时的本地副本。完整规则和唯一权威版本在 vsched2 的 [sync-protocol](../../../../vsched2/doc/plans/0003-scheduler-refactor/sync-protocol.md)；接口契约唯一来源是 [OS 契约](../../../../vsched2/doc/analysis/scheduler-refactor/os-contract.md)。两份协议冲突时，以 vsched2 版本为准，并在下一个同步点修正本文件。

## 1. 角色

| 角色 | 负责 | 不负责 |
|---|---|---|
| vsched2 会话 | 调度器代码、vsched2 设计/B1–B4/C 切片、`os-contract.md`、`sched-api-*` tag | async-os 计划、A/B 设计、OS 代码 |
| async-os 会话 | 本仓 `docs/plans/0001`、`docs/design/os-adaptation/`、`docs/analysis/os-adaptation/`、OS 代码、`os-adapt-*` tag | vsched2 契约、C 切片、vsched2 代码 |
| 用户 | 转达变更、确认同步点、裁决跨仓争议 | — |

两个会话没有直接消息通道，**只用 git commit/tag + 文档 + 用户转达**交接。

## 2. 当前基线与 pin 规则

> 下表是协议建立时的基线，不含本协议自身的提交；之后以实际 tag/commit 和同步记录为准。

| 项 | 当前值 |
|---|---|
| async-os 文档 HEAD | `3d432e9` |
| async-os 代码基线 | `40ba018` |
| vsched2 设计基线 | `5e50625` |
| 接口 tag | 未冻结（`sched-api-v0` 待 C1/C2 后创建） |
| OS 计划状态 | 阶段 A（A1–A4 draft，A5–A7 未开始） |

规则：

1. 适配实现只针对 vsched2 的 **tag 或明确 commit**，不跟 `main` 浮动。
2. 本仓计划/设计记录所依据的 vsched2 tag/commit；不知道时先查，不凭记忆。
3. vsched2 有未提交修改时，不在该工作区上构建/验证；先确认干净并记录 `git rev-parse HEAD`。
4. `vdso/build.rs` 使用 sibling `../../vsched2`；长期联调建议固定到独立 worktree/tag。

### 三类基线

以下为 OS 本地交接记录口径，不取代 S0–S6，不改变正式接口发布规则。上面的初始快照只作历史参考；当前候选见 [0001](README.md#前置假设与同步基线)。

| 基线 | 候选 | 使用条件与证据 |
|---|---|---|
| B-API 接口适配 | C5 或已推送、核对后的 C6 | 按固定提交核对导出、生成与编译差异；不保证能启动，不用未推送代码作依据。 |
| B-RUN 基础运行 | C8 或更早的可运行提交 | 实测初始化、首任务，再分别记录 yield、线程、阻塞唤醒、时钟 trap；不能由切片名推断支持范围。 |
| B-FULL 完整联调 | C9/C10 配套版本 | 有真实 idle、主次核初始化及清理路径后跑全套内核回归；发布第一版不等于通过。 |

每条记录注明基线名、OS 和调度器 SHA/tag、模板 SHA、实际 helper 来源、工具链、CPU_NUM/SMP、日志开关、VVAR 大小、命令及结果。换版本先比对接口和布局，按 [A1](../../design/os-adaptation/a1-vdso-abi.md) 重新生成，再复跑已通过的场景。不可混用旧镜像与新绑定。未取得正式 tag 时只能记录候选验证，不得宣称 S0 通过。

## 3. 文档边界

- OS 现状、OS 侧改动：`docs/analysis/os-adaptation/`。
- OS 适配计划、A/B 设计、同步记录：`docs/plans/0001-scheduler-adaptation/`。
- 接口/ABI 契约：只读 vsched2 的 `os-contract.md`，不在本仓复制签名。
- 发现契约差异时，在本仓记录“差异提案”，由用户转达 vsched2；不要直接改 vsched2 文档。

## 4. 同步点

| 同步点 | vsched2 侧 | async-os 侧 | 通过标准 |
|---|---|---|---|
| S0 契约/骨架 | C1 `Irq` + C2 `Task`/`TrapInfo`；`sched-api-v0` | O0 重新生成 wrapper；O1 Task/状态/action 骨架 | OS 编译并启动到第一个任务；vtable 非空 |
| S1 内核任务路径 | C2/C3；`sched-api-v0.1` | O1 完成 | `coroutine_test`/`thread_test` 通过 |
| S2 trap 与 K | C6 + C7；`sched-api-v0.2` | O2/O3 | 用户 trap、内核 trap、跨 vspace 通过 |
| S3 idle | C9；`sched-api-v0.3` | O4 | 无任务、时钟唤醒、K 优先通过 |
| S4 接收队列/IPC | C5 + C8 的 `uschedule` 搬运；`sched-api-v0.4` | O6 | 同进程回归、跨进程、满队列、无在线任务通过 |
| S5 用户调度器 | C8；`sched-api-v0.5` | O5 | 用户 spawn/yield/block/trap、SMP 通过 |
| S6 回归 | C10；`sched-api-v1` | O7 全量 OS 测试 | 两边全量通过，打适配版本 tag |

每个同步点至少“编译 + 一个垂直场景”；未通过不进入下一个 OS 切片。O0 不是一次性：C6–C9 改变 `Context`/`TrapInfo`/K/idle 入口时，要重新生成/校验 wrapper。

## 5. async-os 侧操作流程

### 开始一轮同步

1. 读本文件和 vsched2 的 sync-protocol、`os-contract.md`；
2. 查 vsched2 最新 tag 和对应 commit，记录到本计划；
3. 确认本仓工作区干净，记录 `git rev-parse HEAD`；
4. 只基于该 pin 修改，不引用未提交的 vsched2 工作区。

### 发现契约差异

1. 在本仓计划/分析中写清：当前契约、期望、理由、影响文件；
2. 不直接编辑 vsched2 契约；
3. 请用户转达 vsched2 会话；
4. 等 vsched2 更新契约并打新 tag 后，重新 pin 再实现。

### 完成一轮同步

1. 记录 vsched2 tag/commit、本仓 commit、构建/测试命令和结果；
2. 打 `os-adapt-vX.Y`（与 vsched2 tag 配对）；
3. 更新本计划“当前状态”和同步记录；
4. 已知差异保留，不静默忽略。

## 6. 构建与验证

```text
# 先确认 vsched2 clean，并记录 commit
cd ../vsched2 && git status --porcelain && git rev-parse HEAD

# async-os
SMP=4 CPU_NUM=4 make run
```

- `SMP` 与 `CPU_NUM` 必须成对；
- OS 构建结果要记录对应的 vsched2 commit；
- 旧分析文档、旧二进制、旧 testcase 不能当作新接口已验证的证据。

## 7. 提交与记录

- 本仓单独提交、单独评审；不把 vsched2 的 C 切片改动带进本仓。
- 同一轮同步使用配对 tag；不做 cross-repo cherry-pick。
- 同步记录追加，不覆盖历史：

| 日期 | 同步点 | vsched2 tag/commit | async-os commit | 验证 | 已知差异 |
|---|---|---|---|---|---|
| 2026-12-11 | 建立协议 | `5e50625` | `3d432e9` | 文档检查 | 接口未冻结；A5–A7/B/C 未开始 |

## 8. 当前工作边界

- 本仓当前在阶段 A：可以继续 A/B 设计，**不凭未冻结接口做 O0–O7 实施**。
- O0 需要 vsched2 C1/C2 的代码和 `sched-api-v0`；在此之前不重新生成正式 wrapper。
- A3/A4 已记录 `5e50625`/Q-071 的 `TrapWaitQueue` 移出 `Scheduler` 依据；后续 A 文档继续以该基线为准。
- 旧分析文档与契约冲突时，以 `os-contract.md` 和 A 设计为准，不把旧分析当现状。

## 9. 反模式

- 用 vsched2 的 `main` 代替 pin 的 tag。
- 在本仓复制一份接口签名，之后只改其中一份。
- 在脏的 vsched2 工作区构建，并把结果归因到某个 commit。
- 直接修改 vsched2 契约或把 C 切片实现写进 OS 计划。
- 用旧 `required-changes`/`test-plan` 替代当前契约。

## 相关文档

- [async-os 适配计划](README.md)
- [vsched2 协作协议（权威）](../../../../vsched2/doc/plans/0003-scheduler-refactor/sync-protocol.md)
- [OS 契约](../../../../vsched2/doc/analysis/scheduler-refactor/os-contract.md)
- [async-os 适配分析](../../analysis/os-adaptation/README.md)
- [A 设计索引](../../design/os-adaptation/README.md)
