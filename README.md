## 运行命令

运行前先准备固定版本的调度器检出（默认 `../vsched2`，必须正好是
[`scripts/vdso-pins.env`](scripts/vdso-pins.env) 中的 `VSCHED2_COMMIT` 且工作区干净；
也可用 `VSCHED2_DIR=...` 指定另一个检出），然后运行：

`SMP=4 make run`

调试：`SMP=4 make debug`

`CPU_NUM` 可省略，Makefile 会把它赋为 `SMP`；如果需要显式传入两者，仍然使用
`SMP=4 CPU_NUM=4 make run`，但两者的值必须相等。

`make` 会先运行 `scripts/gen-vdso.sh`；输入未变时脚本跳过生成。生成脚本也检查
模板提交和 `SMP`/`CPU_NUM` 是否成对，并校验生成物与当前 pin 一致。直接调用生成脚本时
也可以只设 `SMP`，脚本会把 `CPU_NUM` 赋成 `SMP`；显式同时传入时仍要求两者相等。生成器使用相邻的
`../vdso_crate_template`，该目录也必须位于 pin 提交且工作区干净。手动重建：

`SMP=4 scripts/gen-vdso.sh --force`

日志默认开启；可用 `VDSO_LOG=0` 生成关闭日志的 vDSO，并在相同的环境变量下构建。

生成器还用 [`scripts/vdso-wrapper.lock`](scripts/vdso-wrapper.lock) 固定 wrapper 的
传递依赖；该 seed 与生成锁不一致时脚本会失败，不要删除。

调试默认断点设置在 `rust_main`（见 `Makefile` 中 `debug` / `justdebug` 目标）。如果要修改断点，请修改脚本（`Makefile`）中对应位置的 `-ex 'b xxx'`。

## 文档

维护文档的约定：

- [文档约定](docs/conventions.md)
- [维护规则](docs/maintenance.md)

与修改计划相关的文档列表：

- [调度器适配计划](docs/plans/0001-scheduler-adaptation/README.md)
- [调度器适配设计](docs/design/os-adaptation/README.md)
- [async-os 适配分析](docs/analysis/os-adaptation/README.md)
- [问题台账](docs/questions.md)
