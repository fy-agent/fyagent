# 拆分臃肿 Rust 文件并建立文件规模门禁

## 背景与目标

当前仓库共有 **758** 个 `.rs` 文件（总计 **587,385** 行，排除 `target/`、`node_modules/`、`.git/`）。其中 Top 10 文件合计 **100,216** 行，占全量 Rust 代码 **17.1%**；超过 1,000 行的文件达 **148** 个。

单文件过大会直接导致后续维护、改版及 AI 代理阅读/编辑时上下文爆炸，并放大误改风险。本任务目标：

1. 建立全量 `.rs` 文件行数基线（见 `research/rs-line-count-inventory.md`），输出 Top 10 排行。
2. 按软件工程规范将 **Wave 1（Top 10 超大 `.rs` 文件）** 拆分为职责单一、可读的小型子模块（保留既有 `pub`/`pub(crate)` 最小可见性边界与门面文件）。
3. 验证原有功能与架构/安全契约无回归、无新增漏洞或边界越界。
4. 编写 `.trellis/spec/backend/rust-file-size.md`、更新 `AGENTS.md`，并落地覆盖全仓库的自动化文件规模双向棘轮门禁（`tests/architecture/rustFileSizeGuardrail.test.ts`），防止后续 AI 代理继续膨胀单文件。

## 需求与验收标准

- [x] 已统计全部 `.rs` 文件行数并降序归档至 `research/rs-line-count-inventory.md`。
- [x] Top 10 目标文件全部完成模块化拆分，生产代码与测试代码合理分离，门面文件保留既有公共签名与最小可见性。
- [x] 拆分后的新子文件及拆分后的原门面文件原则上均不超过 **1,000** 行（推荐生产子模块 `<= 600` 行）。
- [x] 不得破坏既有架构测试与安全断言：
  - `tests/architecture/rustModuleBoundaries.test.ts`
  - `tests/architecture/nativeBoundaryGuardrails.test.ts`
  - `tests/architecture/nativeSecurityOrdering.test.ts`
- [x] 新增全仓库 `.rs` 文件规模自动化门禁 `tests/architecture/rustFileSizeGuardrail.test.ts`：
  - 新增或未入棘轮的 `.rs` 文件硬上限 **1,000** 行；
  - 既有遗留 `> 1,000` 行文件写入双向基线棘轮，禁止增长、下降到阈值内或大幅缩短后强制收紧。
- [x] 新增后端规范 `.trellis/spec/backend/rust-file-size.md` 并在 `.trellis/spec/backend/index.md` 登记，同时更新 `AGENTS.md` 中的仓库守卫说明。
- [x] 执行并通过：`mise run rust:fmt:check`、`mise run rust:clippy`、`fyagent_lib` 全量单元测试（6,008/6,008 通过，4 ignored）及全部 4 个 Rust 架构测试（18/18 通过）。（注：本地 `node_modules` 缺少 `tsc`/`playwright-core`/`@asamuzakjp/css-color`/`@babel/core`，故 `mise run typecheck` 及依赖缺失包的前端测试未跑通，与本次 Rust 拆分无关。）

## 范围与边界

- **本任务直接重构范围（Wave 1）**：Top 10 文件（共 100,216 行）。
- **后续持续收敛（Wave 2+）**：其余 `> 1,000` 行遗留文件（与现有 `#439` 重构债对齐）由双向棘轮门禁立即冻结防膨胀，后续按独立小步任务持续拆解。
- **不包含**：行为变更、功能增删、数据库 Schema 变更、Tauri 命令增删、权限/能力清单变更。
- **保护项**：保留工作区中原本已存在且与本任务无关的 `.trellis/tasks/12-28-*` 与未提交改动，不混入本任务修改。
