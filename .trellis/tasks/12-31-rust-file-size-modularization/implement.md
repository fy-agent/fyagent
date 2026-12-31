# 执行计划

## 阶段 1：规划与准备
- [x] 统计全量 `.rs` 文件行数并输出基线清单 `research/rs-line-count-inventory.md`
- [x] 排查 Top 10 文件与 `tests/architecture/*` 的耦合断言
- [x] 编写 `prd.md`、`design.md`、`implement.md` 与 context manifest

## 阶段 2：拆分 Wave 1（Top 10）
按文件互不重叠的批次通过 `omp -p --model gpt-6.3-astra` 执行：
- [x] Batch A（试点验证）：`src-tauri/src/services/provider/mod.rs`（9,825 -> 714 行 + 9 生产子模块 + 14 测试文件） + `src-tauri/src/services/usage_stats.rs`（6,619 -> 352 行 + 8 生产子模块 + 9 测试文件） + `src-tauri/src/mode/controller.rs`（7,322 -> 777 行 + 3 生产子模块 + 12 测试文件）
- [x] Batch B：`src-tauri/src/proxy/forwarder.rs`（8,276 -> 453 行 + 11 生产子模块 + 9 测试文件） + `src-tauri/src/proxy/providers/streaming_responses.rs`（6,527 -> 649 行 + 11 生产子模块 + 6 测试文件） + `src-tauri/src/services/change_plan/service.rs`（6,585 -> 813 行 + 6 生产子模块 + 10 测试文件）
- [x] Batch C（受架构测试强约束的门面）：`src-tauri/src/services/proxy.rs`（11,250 -> 495 行 + 11 生产子模块 + 13 测试文件） + `src-tauri/src/services/skill.rs`（8,201 -> 648 行 + 12 生产子模块 + 11 测试文件） + `src-tauri/src/codex_config.rs`（7,103 -> 456 行 + 15 生产子模块[含拆分 `catalog.rs`] + 12 测试文件）
- [x] Batch D（最大单文件）：`src-tauri/src/services/session_usage_grokbuild.rs`（28,508 -> 170 行 + 25 生产子模块 + 14 测试文件 + 11 场景文件）+ 同步扩展 `tests/architecture/nativeSecurityOrdering.test.ts`

## 阶段 3：规范、AGENTS.md 与门禁
- [x] 新增 `.trellis/spec/backend/rust-file-size.md` 并更新 `.trellis/spec/backend/index.md`
- [x] 更新 `AGENTS.md`（追加 Rust 文件规模门禁守卫说明）
- [x] 新增 `tests/architecture/rustFileSizeGuardrail.test.ts`（含负向变异验证与当前剩余 137 个 `> 1000` 行棘轮基线）

## 阶段 4：全量验证与审查
- [x] 检查所有新拆文件行数、`pub`/`pub(crate)` 可见性与 `git status`
- [x] 运行 `mise run rust:fmt` & `mise run rust:fmt:check`（通过）
- [x] 运行 `mise run rust:clippy`（零警告通过）
- [x] 运行 `cargo test --lib` 全量单元测试（6,005 首次通过 + 3 个复跑通过 = 6,008/6,008，4 ignored）
- [x] 运行全部 4 个 Rust 架构与规模门禁测试（18/18 通过）
- [x] `mise run typecheck && mise run lint` 通过；`mise run test:unit` 371/375 文件（6,027/6,034 用例，2 skipped）通过，`codexWindowsUserScopeContract.test.ts` 已修复并通过（14/14），剩余 3 个失败为 `remainingPlatformSurface.test.ts`（拆分后待确认重封）、`userFacingCopy.test.ts`（既有 3 处“对账”文案）、`repositoryGovernanceScan.test.ts`（既有 Windows CRLF `server-key.pem`）
- [x] Wave 2 内联测试提取：无损提取 **112 个**文件的内联 `#[cfg(test)] mod` 至 **190 个**独立测试文件（`2,630 / 2,630` 测试一致、0 个新文件超过 950 行；跳过用户指定暂缓的 5 个文件：`lib.rs`、`database/schema.rs`、`config.rs`、`services/tooling.rs`、`tests/provider_service.rs`）
- [x] 规模棘轮从 **148 → 137 → 82** 个（剩余 `143,780` 行，`> 5,000` 行仅剩 3 个暂缓文件）
- [x] Wave 2 后验证：`cargo fmt --all --check`、`mise run rust:check`、`mise run rust:clippy`（零警告）、4/4 Rust 架构测试（18/18）、`cargo test --lib` 全量单元测试（6,008/6,008，4 ignored，含修复 `helper/tests.rs` CRLF 与 `process_launch/tests.rs` 边界断言）全部通过
- [x] 核对所有验收标准并汇报结果（未提交改动）
