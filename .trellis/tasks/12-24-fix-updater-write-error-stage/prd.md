# 修复更新下载本地写入错误分类与无效镜像切换

## Goal

将 `src-tauri/src/updater/download.rs` 下载链路中所有本地缓存/分片操作（打开、读取元数据、大小一致性检查、删除、写入与落盘同步）产生的错误从 `UpdaterErrorStage::Download` 正确归类为 `UpdaterErrorStage::Cache`，使 `run()` 在遇到本地写入或缓存边界错误时立即中止，不切换下一镜像重试、也不删除既有可续传分片，同时保留网络/响应/校验失败时的镜像回退行为。

## Requirements

- 在 `src-tauri/src/updater/download.rs` 中新增 `cache_error()` 辅助函数，统一映射本地缓存与分片 IO 错误到 `UpdaterErrorStage::Cache`。
- 以下本地错误必须归类为 `UpdaterErrorStage::Cache`（在 `install.rs` 中自动映射为 `error_code = "cache_failed"`）：
  - `run()` 初始打开 `.part` 与读取 `metadata()` 失败；
  - `transfer()` 中 `416` 分支调用 `cache.remove_download(part)` 失败；
  - `transfer()` 中 `cache.open_part(...)`、`file.metadata()` 或续传分片长度变化；
  - `transfer()` 中 `file.write_all(&chunk)` 与 `file.sync_all()` 失败。
- `run()` 循环中遇到 `Err((UpdaterErrorStage::Cache, reason))` 时立即返回该错误：
  - 不请求后续镜像/官方下载源；
  - 不执行 `cache.remove_download(&part)`（保留既有已落盘分片，避免掩盖原始 IO 错误）。
- 网络请求失败、超时、非预期 HTTP 状态、`response.chunk()` 读取失败、响应大小/SHA-256/签名校验失败仍保持 `Download`/`Verify` 语义及现有镜像回退与清理行为。
- 不修改 IPC wire format、前端代码或发布流水线。

## Acceptance Criteria

- [x] `download.rs` 中所有本地缓存/分片写入与同步 IO 错误返回 `UpdaterErrorStage::Cache`（`install.rs` 上报 `cache_failed`）。
- [x] `run()` 遇到 `UpdaterErrorStage::Cache` 时立即中止，不请求后续下载源且不尝试删除既有 `.part` 文件。
- [x] 现有镜像回退（超时、502、大小/哈希/签名错误）、Range 续传（206/200/416）及取消保留分片行为全部保持通过。
- [x] 新增回归测试覆盖：传输前打开 `.part` 失败、HTTP 200 后 `open_part` 失败、续传过程中 `.part` 长度变化、以及 `write_all` IO 错误映射为 `UpdaterErrorStage::Cache`。
- [x] `cargo fmt --check`、`cargo clippy --lib --tests -- -D warnings` 与 `cargo test --lib updater::`（46 passed）通过。

## Notes

- 轻量级缺陷修复任务，仅保留 PRD。
- 工作区原有的 4 个 `.trellis/spec/` 未提交改动与本任务无关，严禁纳入本任务提交或回滚。
