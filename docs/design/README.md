# 设计文档

> 本目录放“应该是什么”的目标设计。现状放 `analysis/`/`reference/`，执行步骤放 `plans/`；格式约定见 [文档约定](../conventions.md#2-design)。

## 索引

| 文档 | 回答什么 | 状态 | 相关计划 |
|---|---|---|---|
| [os-adaptation/README.md](os-adaptation/README.md) | async-os 适配 vsched2 的设计索引 | draft | [0001](../plans/0001-scheduler-adaptation/README.md) |

## 约定

- 一篇设计只回答一个主问题；跨文档用相对链接，不复制正文。
- 接口影响必须写旧→新→理由；未决问题用 `Q-xx`，不写裸 TODO。
- 设计达到 `decided` 才能作为实施切片的输入；实现完成后标 `implemented`。
