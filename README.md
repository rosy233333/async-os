# 运行命令

运行：`SMP=4 CPU_NUM=4 make run`

调试：`SMP=4 CPU_NUM=4 make debug`

调试默认断点设置在 `rust_main`（见 `Makefile` 中 `debug` / `justdebug` 目标）。如果要修改断点，请修改脚本（`Makefile`）中对应位置的 `-ex 'b xxx'`。

## 文档

- [调度器适配计划](docs/plans/0001-scheduler-adaptation/README.md)
- [async-os 适配分析](docs/analysis/os-adaptation/README.md)
