# FyAgent v0.4.19 老单核销归档与下一版发版关闭总计划

## 一、目标与基线

- **已核查发布基线**：[`FyAgent v0.4.19`](https://github.com/fy-agent/fyagent/releases/tag/v0.4.19)（`2026-12-16 20:26+08:00`，`targetCommitish: 275f584c4893fe46378a45f3d005a324bcb7688b`，`artifactSourceSha: cbd295cbdfc4e8ab40b008873c30be8e610931e2`，共 7 个资产：`macOS.dmg`、`Windows-x64/arm64-setup.exe`、`signing-status.json`、`build-metadata.json`、`download-manifest.json`、`artifact-attestation.sigstore.json`）。
- **未发版主干增量**：`upstream/main`（`8efe6f629`）超前 `v0.4.19` 共 **63 个提交 / 18 条已合并 PR**（`#524–#530`、`#533–#535`、`#537–#539`、`#541–#545`）。
- **当前 Issue 总量**：已完成 6 单核销关闭，全仓剩余 **36 张 OPEN Issue**。

## 二、已核销关闭与归口记录（2026-12-28）

| Issue | 状态 | 核销结论与说明 |
| --- | --- | --- |
| `#68` | `CLOSED / COMPLETED` | `v0.4.19` 双架构 Windows 安装包均已 `Authenticode: Valid` + `Certum Timestamp 2026` + `artifact-attestation.sigstore.json` + 离线准入证明；组织治理与轮换演练继续在 `#67` 留痕 |
| `#497` | `CLOSED / COMPLETED` | PR `#520`（`cbd295cbd` / `72d84ad4a`）代码与 Vitest 回归 100% 落地；双端原生 WebView 改前/改后对比截图归口至 `#505` |
| `#498` | `CLOSED / COMPLETED` | PR `#520` `AC-1`–`AC-4` 视觉止血与 `900×600` 窄窗代码 100% 落地；`AC-5` 双端原生 WebView 对比截图归口至 `#505` |
| `#457` | `CLOSED / COMPLETED` | PR `#459`（`eedfd00ba`）代码与测试 100% 落地；发版后 PR `#539`（`e0aaa40aa`）已加固本地写入错误分类；Windows 已签名自升级 HIL 留待 `v0.4.20` 验收补齐 |
| `#377` | `CLOSED / COMPLETED` | 主干 3 项诉求及诊断日志已随 `#407` / `#432` / `#458` 落地 `v0.4.19`；**评论 8**（`OpenAI.Codex` MSIX `0x80073D28` + `helper.rs` `os_error=-` 原始 `HRESULT` 透传）已按决策直接归入 **`#510`** |
| `#446` | `CLOSED / NOT PLANNED` | 候选 PR `#445`（`ca59409a4`）已随 `v0.4.19` 发布；经确认不再单挂老单，统一并入 **`#505`** macOS 实机验收（不代表已完成独立 macOS 真机验收） |

## 三、子任务地图与剩余 36 张 OPEN Issue 归口

| 子任务目录 | 覆盖范围 | Issue 数 |
| --- | --- | --- |
| `12-28-v0420-release-hil-501` | Batch 0：`v0.4.20` 切版发布（63 commits / 18 PRs）、`#501` 约 15% 尾项、`#505` 双端截图与并入的 `#446`、`#457` Windows 自升级 HIL、`#67` 治理单 | 3（`#505`、`#501`、`#67`） |
| `12-28-wave12-security-gaps` | Batch 1：Wave 1/2 安全与核心缺口（`#499`、`#500`、`#503`、`#490`、`#502`、`#506`、`#507`、`#508`） | 8 |
| `12-28-partial-and-new-issues` | Batch 2：部分落地拆单收口（`#481`–`#483`、`#381`）与 `v0.4.19` 后新建 4 单（`#546`、`#523`、`#540`、`#536`） | 8 |
| `12-28-wave3-and-tech-debt` | Batch 3/4：Wave 3 演进（`#504`、`#509`–`#516`，含已并入 `#510` 的 `#377` 评论 8）、协同单（`#484`、`#478`、`#466`–`#468`）与重构债（`#438`–`#440`） | 17 |

> 合计：`3 + 8 + 8 + 17 = 36` 张 OPEN Issue，与 GitHub 实时计数一致。

## 四、约束与红线

- 不虚标运行态、双端截图、macOS 验收或 Windows 自升级 HIL；无真实证据前不得关闭 `#505`、`#503` 或 `#67`。
- 不将 `#377` 评论 8（`0x80073D28`）视为已修复；须在 `#510` 阶段 ① 补齐 `HRESULT` 透传与官方引导路线，阶段 ③ 随第三方安装器退役彻底消除。
- 所有后续代码变更仍须通过 `mise run check`（或对应层门禁）与 PR 合入规范。

## 五、总体验收标准

- [ ] 4 个子任务全部完成各自 PRD 验收并归档。
- [ ] `v0.4.20` 正式包发布完成，包含 `upstream/main` 上 18 条已合并 PR（`#524–#545`）与 `#501` 收口改动。
- [ ] `#505` 补齐 macOS WKWebView + Windows WebView2 改前/改后对比图与 `#446` 并入的 macOS 校验结论。
- [ ] `#510` 中并入的 `#377` 评论 8 边界形成明确方案与代码/验收闭环。
- [ ] 公开仓 GitHub Issue 状态与本总计划逐单核对一致。
