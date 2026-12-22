---
status: active
---

# 跨仓协作协议（async-os 侧）

> 本文件是 async-os 会话执行协作规则时的本地副本。完整规则和唯一权威版本在合作者的 [sync-protocol](https://github.com/lou-xia/vsched2/blob/4f71a0d67b376ff8803f875f16a9b29de98b5f22/doc/plans/0003-scheduler-refactor/sync-protocol.md) 和 [OS 契约](https://github.com/lou-xia/vsched2/blob/4f71a0d67b376ff8803f875f16a9b29de98b5f22/doc/analysis/scheduler-refactor/os-contract.md)；本仓的相对链接只作对应固定版本的离线镜像。两份协议冲突时，以合作者版本为准，并在下一个同步点修正本文件。

## 1. 角色

| 角色 | 负责 | 不负责 |
|---|---|---|
| vsched2 会话 | 调度器代码、vsched2 设计/B1–B4/C 切片、`os-contract.md`、`sched-api-*` tag | async-os 计划、A/B 设计、OS 代码 |
| async-os 会话 | 本仓 `docs/plans/0001`、`docs/design/os-adaptation/`、`docs/analysis/os-adaptation/`、OS 代码、`os-adapt-*` tag | vsched2 契约、C 切片、vsched2 代码 |
| 用户 | 转达变更、确认同步点、裁决跨仓争议 | — |

两个会话没有直接消息通道，**只用 git commit/tag + 文档 + 用户转达**交接。

## 2. 当前基线与 pin 规则

> 下表是截至 2026-12-20 的当前值，不含本协议自身的提交；协议建立时的快照为 async-os `3d432e9`、vsched2 `5e50625`，之后以实际 tag/commit 和同步记录为准。

| 项 | 当前值 |
|---|---|
| async-os 文档 HEAD | `94d7d9a`（D1 核对提交） |
| async-os 代码基线 | `c8653c3` |
| vsched2 设计基线 | `5e50625`；接口补充至 `bd6acc9` / tag `context-and-stack-model` |
| vsched2 实现候选 | `4f71a0d6`（C1–C6；C6 局部验证，普通 trap 与栈路径待 C7/C8） |
| 本地 vsched2 镜像 | `99cb356`（含下一轮影子任务迁移设计；不属 0003，不作实现基线） |
| vDSO 模板/helper | `dca791d9`；vsched2 `4f71a0d6` 两处 helper 声明与锁文件已同步 |
| 接口 tag | 未冻结（`sched-api-v0` 待 C1/C2 后创建） |
| B-API 审批 | 固定 SHA 可作接口适配依据（用户 2026-12-20 批准）；当前固定 `4f71a0d6`，不等同 S0 通过 |
| OS 计划状态 | 阶段 A 设计收束；按实施组放行 A/B/C（见 [0001](README.md#实施组放行)） |

> **2026-12-22 更新**：本表保留 12/20 初始快照。当前 B-API 已切至 C8 `c3ac7fc`（用户 2026-12-22 要求同步，无 `sched-api-*` tag，不等同 S0），A3/A4 已通过组评审；O0/O1 已在 C8 上完成 1/4 核重生成/编译。C8 B-API 编译不代表 OS 已进入调度循环或 B-RUN 通过。当前状态以 [0001 的计划状态](README.md#当前状态) 为准。

规则：

1. 适配实现只针对 vsched2 的 **tag 或明确 commit**，不跟 `main` 浮动。
2. 本仓计划/设计记录所依据的 vsched2 tag/commit；不知道时先查，不凭记忆。
3. vsched2 有未提交修改时，不在该工作区上构建/验证；先确认干净并记录 `git rev-parse HEAD`。
4. `vdso/build.rs` 使用 sibling `../../vsched2`；该工作区必须检出于选定的合作者提交且保持干净。长期联调使用独立 worktree/tag。本仓 `../../vsched2/...` 链接只作离线镜像，不能把本地 `main` 当实现基线；本地 `main@99cb356` 的下一轮迁移设计不属本轮。
5. 没有正式 tag 时，只有用户明确批准的固定 SHA 才能用于 B-API 接口适配；记录中必须标 B-API，并说明它不能作为 S0 通过证据。

### 三类基线

以下为 OS 本地交接记录口径，不取代 S0–S6，不改变正式接口发布规则。上面的初始快照只作历史参考；当前候选见 [0001](README.md#前置假设与同步基线)。

| 基线 | 候选 | 使用条件与证据 |
|---|---|---|
| B-API 接口适配 | C8 `c3ac7fc`（当前固定；无接口 tag）。此前 O0/O1 的 C6 `4f71a0d6` 和 C7 `5cad8c6` 记录保留为历史 | 按固定提交核对导出、生成与编译差异；不保证能启动，不用未推送代码作依据。用户 2026-12-20 批准固定 SHA 可用于接口适配，2026-12-22 要求同步 C8；不构成 S0 通过。 |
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

每个同步点至少“编译 + 一个垂直场景”；未通过不得把依赖它的功能标记为完成，也不能借用尚未兑现的接口。不依赖该点的开发、测试准备和已批准的切片可继续。本轮按实施组推进 A/B/C：每个组完成本组的 A、B1–B4 和 C0 切片评审后即可实施，不要求全量 A1–A7/B1–B4 先行；详见 [0001](README.md#a-的完成门槛)。O0 不是一次性：C6–C9 改变 `Context`/`TrapInfo`/K/idle 入口时，要重新生成/校验 wrapper。

本轮验收例外：用户来源 trap、最小用户入口、完整用户调度器和跨进程业务不在本周范围内；O2/O3 只按内核来源 trap 和当前可用入口验证。

## 5. async-os 侧操作流程

### 开始一轮同步

1. 读本文件和 vsched2 的 sync-protocol、`os-contract.md`；
2. 查 vsched2 最新 tag 和对应 commit，记录到本计划；没有 tag 时按第 2 节的固定 SHA 例外记录为 B-API，不冒充正式同步点；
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

- 本仓当前在内核适配设计收束：按实施组完成本组的 A、B1–B4 和 C0 切片评审后，可进入对应的 O 切片。用户已批准固定 SHA 作为 B-API；正式 S0 仍需要 `sched-api-v0` tag。
- 本周不验收用户来源 trap；最小用户入口由用户负责，不列入本计划。K 未完成时本核不运行用户任务作为已知限制，不在本轮通过影子任务迁移解除。
- A3/A4 已记录 `5e50625`/Q-071 的 `TrapWaitQueue` 移出 `Scheduler` 依据；后续 A 文档继续以该基线为准。
- 旧分析文档与契约冲突时，以 `os-contract.md` 和 A 设计为准，不把旧分析当现状。

## 9. 反模式

- 用 vsched2 的 `main` 代替 pin 的 tag。
- 把本地 `vsched2` 镜像当合作者实现，或用未批准的固定 SHA 冒充正式同步点。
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
