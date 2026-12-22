## 当前临时构建安排

当前固定提交是 [`scripts/vdso-pins.env`](scripts/vdso-pins.env) 中的
`VSCHED2_COMMIT`（当前为 C8 `c3ac7fc`，尚无 `sched-api-*` tag）。本机 `../vsched2` 目前是 `99cb356`，
不是这一提交，因此暂时把合作者该提交的干净检出放在
`target/vdso-inputs/vsched2`（位于被 Git 忽略的 `target/` 下）。

临时安排期间：

- 所有构建命令都要带上 `VSCHED2_DIR=target/vdso-inputs/vsched2`。
- **不要执行 `cargo clean`**。它会连同 `target/vdso-inputs/vsched2` 一起删除；
  如果已经执行，必须先重新取得固定提交的干净检出，再继续构建。

重新取得检出：

```bash
commit=$(sed -n 's/^VSCHED2_COMMIT=//p' scripts/vdso-pins.env)
rm -rf target/vdso-inputs/vsched2
git init target/vdso-inputs/vsched2
git -C target/vdso-inputs/vsched2 remote add origin https://github.com/lou-xia/vsched2.git
git -C target/vdso-inputs/vsched2 fetch --depth 1 origin "$commit"
git -C target/vdso-inputs/vsched2 checkout FETCH_HEAD
```

出现以下任一变化时，先更新本节并重新取得对应检出/生成物：

- 固定版本变化（更新 [`scripts/vdso-pins.env`](scripts/vdso-pins.env) 中的
  `VSCHED2_COMMIT`）：本临时安排继续为新版本服务，刷新 `target/vdso-inputs/vsched2`
  的检出并重新生成；未完成前不得使用旧检出或旧生成物；
- 合作者的 vsched2 修改合入主线并同步到本地，本地默认检出能满足当前固定版本要求：
  此时取消临时安排，并从构建命令中移除 `VSCHED2_DIR=target/vdso-inputs/vsched2`。

取消时改用常规的固定版本检出（默认 `../vsched2`，也可用 `VSCHED2_DIR=<path>`
指定，必须与 `VSCHED2_COMMIT` 一致）；固定版本变化时仍须重新生成并校验生成物。

## 运行命令

按上一节准备好固定版本的调度器检出后运行：

`SMP=4 VSCHED2_DIR=target/vdso-inputs/vsched2 make run`

只构建：`SMP=4 VSCHED2_DIR=target/vdso-inputs/vsched2 make build A=apps/coroutine_test`

调试：`SMP=4 VSCHED2_DIR=target/vdso-inputs/vsched2 make debug`

`CPU_NUM` 可省略，Makefile 会把它赋为 `SMP`；如果需要显式传入两者，仍然使用
`SMP=4 CPU_NUM=4 VSCHED2_DIR=target/vdso-inputs/vsched2 make run`，但两者的值必须相等。

`make` 会先运行 `scripts/gen-vdso.sh`；输入未变时脚本跳过生成。生成脚本也检查
模板提交和 `SMP`/`CPU_NUM` 是否成对，并校验生成物与当前 pin 一致。直接调用生成脚本时
也可以只设 `SMP`，脚本会把 `CPU_NUM` 赋成 `SMP`；显式同时传入时仍要求两者相等。生成器使用相邻的
`../vdso_crate_template`，该目录也必须位于 pin 提交且工作区干净。手动重建：

`SMP=4 VSCHED2_DIR=target/vdso-inputs/vsched2 scripts/gen-vdso.sh --force`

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
