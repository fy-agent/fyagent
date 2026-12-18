# 修复 Codex 0.166 commentary 终态误计、图片路径脱敏与版本解析口径（#492 · 低内存零拷贝）

## Goal & User Value
修复 Codex `0.154.0` / `0.166.0+` 会话提取器中的 `commentary` 终态混淆、`<image>` 标签跨行吞字与宿主路径外泄及版本标签伪造漏洞；同时严格复用已锁定的 `dtolnay/semver` 库并采用 `Cow<'a, str>` 零拷贝切片借用，消除提取与校验热路径中的大段消息重复堆克隆与临时 `Vec` 分配，压低运行时内存峰值。

## Confirmed Facts
- `turn_events.rs:206-240` 在排除 `commentary` 前累加了 `terminal_matches`；
- `turn_events.rs:43-114` 与 `codex.rs:290-306` 在校验阶段将单块用户/助手正文克隆为新 `String` 存入 `HashMap`；
- `migrate/model.rs:176-181` 每次分配 `Vec<&str>` 并调用手写宽容分词器，未直接复用 `Cargo.toml` 已引入的 `semver = "1.0"`（`parse_codex_source_version`）。

## Requirements
- **R1（终态与镜像严校验）**：`response` 或 `AgentMessage` 镜像 `phase == "commentary"` 时绝不计入 `turn.terminal_matches`；非 `commentary` 未匹配镜像与异常 `task_complete` 严格 fail-closed；统一 `<oai-mem-citation>` 单一闭合后缀校验。
- **R2（零分配 `<image>` 路径防泄）**：使用标准库零分配字节切片算子拒绝含 `\r`、`\n`、`\0` 的伪标签，支持单行含引号路径剥离，紧邻 `input_image` 的无法识别 `<image` / `</image>` 严格 fail-closed。
- **R3（复用 `semver` 与零 `Vec` 分配）**：`ExtractionReport::compatibility_mode` 对 Codex 直接复用 `semver::Version`（`parse_codex_source_version`）与流式迭代器，零临时 `Vec` 分配、零手写版本解析轮子。
- **R4（`Cow<'a, str>` 零拷贝降内存）**：`confirmed_display_text`、`validate_user_events` 与 `validate_final_events` 对单块消息使用 `Cow::Borrowed(&'a str)` 零拷贝借用（多块拼接使用 `String::with_capacity` 精确预分配），避免大段回复重复堆分配。

## Acceptance Criteria
- [ ] `commentary` 缺终态必报 `FinalAnswerIndeterminate`，与合法终态共存时正常提取。
- [ ] 多行伪 `<image>` 不吞字，含引号路径与未知变体零本机路径泄露。
- [ ] `compatibility_mode("codex", Some("custom (0.166.0) fork"))` 不返回 `Verified`，且内部复用 `semver` 零临时 `Vec` 分配。
- [ ] 单块消息校验走 `Cow::Borrowed` 零额外 `String` 克隆，Windows `mise run rust:clippy`、`rust:test` 与 `mise run check` 全绿。

## Out of Scope
- 引入额外第三方 JSON 解析库或修改迁移包 JSON Schema。
