# 补齐文案合规门禁盲区并清除前后端及用户手册 30+ 处残留内部工程黑话（#496）

## Goal & User Value
清除前后端界面、导出报告与用户手册中残留的「读回」「对账」「前像」「投影」「内容 digest」等内部实现术语，全部替换为以用户任务结果、不确定性与下一步动作为核心的直白简体中文，并补齐自动化文案门禁盲区防止回潮。

## Requirements & Architecture Guardrails
- **R1（封堵 `userFacingCopy.test.ts` 三大盲区）**：`forbiddenFragments` 补齐「读回」「对账」「更新前像」「权威写回」；`retiredCopy` 扫描范围扩展至全 `src/`；新增对 `src-tauri/src/` 用户可见错误/导出描述及 `docs/user-manual/` 的门禁扫描（对 `src/pages/mcp/catalog.ts` 等外部命令行原始参数使用精确路径/上下文白名单放行，不改动该文件本身）。
- **R2（前端组件与共享模块文案净化）**：清理 `BulkAssignmentDialog`、`sessions/**`、`session-migration.ts`、`helpers.ts`、`skills/AuxiliaryDialogs.tsx` 与 `mcp/Page.tsx` 中的「读回」「需要对账」「内容 digest」「未确认」黑话，保留对失败与不确定状态的诚实表达。
- **R3（Rust 后端与公开手册文案净化）**：清理 `services/prompt.rs`、`services/workspace_pack/**` 与 `services/skill/update.rs` 中面向用户展示或写入导出索引的「投影」「前像」「读回」，并同步修正 `docs/user-manual/` 中英日对应说明及关联测试断言与 `.trellis/spec/frontend/user-facing-copy.md`。

## Acceptance Criteria
- [ ] `tests/renderer/app/userFacingCopy.test.ts` 覆盖 `src/`、`src-tauri/src/` 用户可见字符串与 `docs/user-manual/`，并对反例具备确定性拦截能力。
- [ ] 前后端用户可见文案与用户手册零残留「读回」「对账」「更新前像」「会话投影」「内容 digest」等工程黑话，且不触碰 `src/pages/mcp/catalog.ts`。
- [ ] 前后端全量单测、架构合约检查与文档门禁 100% 通过。
