# 技术设计：Top 10 Rust 巨石文件拆分与规模门禁

## 1. 拆分原则（对齐仓库既有约定）

本仓库已采用 **“门面文件 + 同名私有子目录”** 的 Rust 2018+ 模块约定（如 `services/skill.rs` + `services/skill/*.rs`、`services/proxy.rs` + `services/proxy/*.rs`、`codex_config.rs` + `codex_config/*.rs`、`services/provider/mod.rs` + `services/provider/*_tests.rs`）。

本次拆分严格遵循：

1. **保留原门面路径**：不强行把 `foo.rs` 重命名为 `foo/mod.rs`，避免无谓路径 churn 与架构测试路径失配。
2. **最小可见性**：新拆出的生产子模块全部保持私有 `mod xxx;`（禁止为了拆分方便把模块升级为 `pub mod` 或 `pub(crate) mod`）；子模块内仅供同级/父级调用的条目使用 `pub(super)`，绝不扩大 crate 对外 API。
3. **测试分离优先且语义无损**：
   - 将巨型 `#[cfg(test)] mod tests { ... }` 迁移至同名目录的 `tests.rs` 或按领域拆分的 `tests/*.rs`（保留 `#[cfg(test)]` 与原测试函数名，避免破坏按测试名过滤）；
   - 如 `#[cfg(test)] mod tests` 内部超过 1,000 行，进一步按主题拆为 `tests/` 子模块（通过 `#[path = "..."]` 或 `tests/mod.rs` 聚合，全部保持 `<= 1,000` 行）。
4. **生产代码按内聚领域拆分**：
   - `types` / `constants` / `parsing` / `mapping` / `io` / `recovery` / `handlers` / `cache` / `lifecycle` 等清晰职责单元；
   - 不做按行号机械截断，确保每个子模块能独立阅读和理解。
5. **保持现有架构与安全断言对齐**：
   - `services/provider/mod.rs`：保留 `mod common_config;`、`mod universal;` 及既有 `restore_file_preimage` / `restore_file_preimage_if_owned` 引用位置。
   - `services/proxy.rs`：保留 `mod takeover;` 与 `fn inspect_codex_switch_environment`（`nativeBoundaryGuardrails.test.ts` 断言）。
   - `services/skill.rs`：保留 `mod assignment/discovery/marketplace/migration/repository;`、`impl Default for SkillService`、`fn invalidate_discovery_cache`、`create_uninstall_backup`（raw `fs::write` 棘轮键）。
   - `codex_config.rs`：保留 `mod auth/catalog/features/storage;` 等声明。
   - `services/session_usage_grokbuild.rs`：保留门面，安全测试 `nativeSecurityOrdering.test.ts` 同步覆盖其新拆出的子模块文件（防止漏检 `request_id` 泄露）。

## 2. Top 10 拆分映射概览

| 排名 | 文件路径 | 当前行数 | 现状特征 | 拆分策略 |
| ---: | --- | ---: | --- | --- |
| 1 | `src-tauri/src/services/session_usage_grokbuild.rs` | 28,508 | ~12.5k 生产 + ~16.0k 测试 | 生产拆分为 `session_usage_grokbuild/*.rs`，测试拆为 `session_usage_grokbuild/tests/*.rs`，同步扩展安全断言扫描目录 |
| 2 | `src-tauri/src/services/proxy.rs` | 11,250 | ~4.6k 生产 + ~6.7k 测试，已有 6 子模块 | 保留门面及 `inspect_codex_switch_environment`，生产拆入 `services/proxy/*.rs`，测试拆入 `services/proxy/tests/*.rs` |
| 3 | `src-tauri/src/services/provider/mod.rs` | 9,825 | ~0.6k 生产 + ~9.2k 测试，已有 25 子模块 | 仅将 `mod tests` 拆入 `services/provider/tests/*.rs`，`mod.rs` 直接降至 ~620 行 |
| 4 | `src-tauri/src/proxy/forwarder.rs` | 8,276 | ~4.8k 生产 + ~3.4k 测试，0 子模块 | 拆出 `proxy/forwarder/*.rs` 与 `proxy/forwarder/tests/*.rs` |
| 5 | `src-tauri/src/services/skill.rs` | 8,201 | ~4.8k 生产 + ~3.4k 测试，已有 15 子模块 | 保留门面关键标记及 `create_uninstall_backup`，其余拆入 `services/skill/*.rs` 与 `tests/*.rs` |
| 6 | `src-tauri/src/mode/controller.rs` | 7,322 | ~1.7k 生产 + ~5.6k 测试，已有 `controller/` | 生产拆入 `mode/controller/*.rs`，`tests` / `mode_tests` 拆入 `mode/controller/tests/*.rs` |
| 7 | `src-tauri/src/codex_config.rs` | 7,103 | ~2.5k 生产 + ~4.6k 测试，已有 7 子模块 | 保留门面及既有声明，其余拆入 `codex_config/*.rs` 与 `codex_config/tests/*.rs` |
| 8 | `src-tauri/src/services/usage_stats.rs` | 6,619 | ~3.0k 生产 + ~3.7k 测试 | 拆入 `services/usage_stats/*.rs` 与 `services/usage_stats/tests/*.rs` |
| 9 | `src-tauri/src/services/change_plan/service.rs` | 6,585 | ~3.2k 生产 + ~3.4k 测试，已有 `service/` | 生产拆入 `services/change_plan/service/*.rs`，测试拆入 `tests/*.rs` |
| 10 | `src-tauri/src/proxy/providers/streaming_responses.rs` | 6,527 | ~4.7k 生产 + ~1.8k 测试，0 子模块 | 拆入 `proxy/providers/streaming_responses/*.rs` 与 `tests/*.rs` |

## 3. 自动化规模门禁设计

新增 `tests/architecture/rustFileSizeGuardrail.test.ts`（自动纳入 `mise run test:unit` / `mise run check`）：

- 扫描范围：仓库下所有 `.rs` 文件（排除 `target/`、`node_modules/`、`.git/`）。
- **硬上限**：`MAX_RS_FILE_LINES = 1000`（按物理换行统计）。
- **双向棘轮 `LEGACY_OVERSIZED_RS_FILE_RATCHET`**：
  - 未出现在棘轮中的任何 `.rs` 文件 > 1,000 行 → 立即失败。
  - 出现在棘轮中的文件若 `actual > maxLines`（哪怕多 1 行）→ 立即失败。
  - 出现在棘轮中的文件若已 `<= 1000` 行或已删除/重命名 → 立即失败，要求移除旧条目。
  - 出现在棘轮中的文件若 `maxLines - actual > 200` → 立即失败，要求收紧基线（避免日常删 1-2 行频繁冲突，同时锁定每次真实拆分成果）。
- **文档与代理规范**：
  - `.trellis/spec/backend/rust-file-size.md` 定义推荐规模（新模块 300-600 行、硬上限 1,000 行）、拆分模式、可见性守卫及棘轮维护流程。
  - `AGENTS.md` 追加一条精炼的 Rust 文件规模门禁守卫说明，确保后续所有 AI 代理在启动时即获知该边界。

## 4. 执行编排策略

- 使用 `omp -p --model gpt-6.3-astra --auto-approve --no-session` 执行单个巨石文件的隔离拆分（每波 2-3 个互不冲突的文件并行），主代理负责：
  1. 明确约束每个 `omp` 子任务的允许写入路径、架构断言保护项与“不得修改共享测试/配置/Cargo.toml”；
  2. 拆分后检查 `git diff` 可见性、文件行数与安全边界；
  3. 集中更新 `tests/architecture/nativeSecurityOrdering.test.ts`（如需扩展扫描子模块）；
  4. 统一运行 `cargo fmt`、`cargo clippy`、`cargo test` 与前端 `typecheck` / `lint` / `test:unit`。

## 5. 回滚策略

每完成一个文件或一波验证即检查编译与单测；若单个文件拆分引发复杂编译/语义问题，可仅对该文件目录执行回滚并调整拆分粒度，不影响已完成批次与既有未提交文档。
