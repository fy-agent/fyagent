# 修复环境迁移重开口令锁分裂、WorkBuddy 预检误锁与提示词重试降级（#495 · 防呆保留草稿）

## Goal & User Value
修复 `v0.4.19` 仍存的跨流程状态同步漏洞并落实懒人防呆体验：环境迁移重开保留原包勾选、自动聚焦补口令且对连点按钮无感防重入；WorkBuddy 订阅预检过期不锁死页面、不丢用户已填草稿；提示词多软件启用部分失败后改存草稿时自动保护已成功启用的软件，无需用户手动改勾选。

## Confirmed Facts (`v0.4.19` 增量核实)
- `WorkspaceTransferDialog.tsx:983,1273,1310,1962` 清空口令未复位 `secretsLocked`，且 `handleApplyImport`、`handleApplySsh`、`handleApplyWsl` 缺同步 `useRef` 防重入锁；
- `WorkBuddySubscriptionSection.tsx:844` 将确定性预检拒绝 `onApplyError` 直接接入 `markUnconfirmed()` 锁死全页；`WorkBuddyPanel`/`ProviderPanel` 的 `notifyUndoableChange` 时序及 `OmpModelsPanel` 同步写锁待收口；
- `prompts/Page.tsx:541-581` 在 `completedAction === "save-and-enable"` 后改点 `save-draft` 会将同批次已启用目标写回 `enabled: false`。

## Requirements
- **R1**：`WorkspaceTransferDialog.tsx` 所有清空导入密钥口令路径同步复位 `secretsLocked: true`（保留原包预览与导入勾选项，重开自动展示并聚焦口令框）；三个执行入口补 `try/finally` 同步 `useRef` 锁静默忽略同帧双击。
- **R2**：`WorkBuddySubscriptionSection.tsx` 遇明确零副作用预检拒绝释放锁、保留草稿并给出刷新重试提示，不置 `unconfirmed`；核保 `WorkBuddyPanel` 未确认异常下点关闭不绕过禁写保护；收口 `notifyUndoableChange` 时序与 `OmpModelsPanel` 同步写锁。
- **R3**：`prompts/Page.tsx` 同一会话内已完成 `"save-and-enable"` 的目标在后续改点 `"save-draft"` 时自动跳过并维持已启用状态。

## Acceptance Criteria
- [ ] 加密包解锁后关闭重开保留原包勾选并自动显示口令框，不静默发 `passphrase: null`；同帧双击仅触发一次请求且无报错。
- [ ] WorkBuddy 预检 `rejected`（如 `stale`）后表单草稿保留且不锁全页；未知提交后关闭工作区不解除写保护。
- [ ] 提示词批量启用部分失败后直接点「仅保存草稿」，已启用成功的目标保持 `enabled: true`。
- [ ] 100% 复用既有共享原语，Windows `mise run check` 全绿。

## Out of Scope
- 修改环境迁移加密包格式或后端 Change Plan 执行协议。
