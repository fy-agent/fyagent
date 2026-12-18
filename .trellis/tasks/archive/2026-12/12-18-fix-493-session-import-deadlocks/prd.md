# 修复会话导入弹窗三条永久死锁路径与恢复核对同步（#493 · 傻瓜式零重启自愈）

## Goal & User Value
消除会话导入弹窗在输错工作区目录、批量部分失败及 `defaultImport` 命中既有槽位丢回复时的三条永久死锁路径，实现傻瓜式原地恢复：输错路径直接保留已加载包并自动聚焦路径框一键重选目录，丢回复点一次核对自动解锁并清掉报错条，彻底告别重启桌面软件。

## Confirmed Facts
- `ImportPackageDialog.tsx` 将后端 `restore.rs:111-153` 的写前零副作用预检错误置为 `unconfirmedRequest = true` 锁死全部控件；
- 混合终态 `[nativeReadbackVerified, failed]` 关闭弹窗未重置；`defaultImport` 既有槽位复用丢回复时仅按新 `requestId` 过滤导致无法解锁与清 Toast。

## Requirements
- **R1（写前预检原地自愈）**：对齐 `restore.rs:111-153` 零副作用预检错误白名单；命中时保留当前已加载迁移包与勾选会话，复用 `useVisibleFocus` 自动聚焦目录输入框并保持「选择目录」与「上一步」可用。
- **R2（终态关闭自动重置）**：解耦「存在未确认写入」与「结果页禁用重配」，所有条目达终态（含混合成败）时关闭弹窗自动执行干净重置。
- **R3（`defaultImport` 一键核对解锁）**：弹窗与 `sessions/Page.tsx` 统一复用 `isCoveredByUnresolvedRequest` 匹配既有默认槽位终态，核对通过即自动解锁并清除顶部错误 Toast（保持非本请求 `failed` 行的禁盲重试保护）。
- **R4（多卡片独立校验）**：详情页校验通过自动清残留错误 Toast；多张 `nativeWritten` 卡片按 `attemptId` 独立保留「重新校验」按钮。

## Acceptance Criteria
- [ ] 触发 `targetDirectoryNotFound` 后焦点落在目录路径框，「选择目录」可点，改对目录后无需重选包即可直接导入成功。
- [ ] 混合批次 `[nativeReadbackVerified, failed]` 关闭并重开弹窗后处于全新初始状态。
- [ ] `defaultImport` 丢回复后点一次「重新核对导入结果」即自动匹配终态、解锁界面并清除报错 Toast。
- [ ] 多张 `nativeWritten` 卡片单条重试不影响其余卡片，100% 复用既有共享原语，Windows `mise run check` 全绿。

## Out of Scope
- 修改后端 `session_restore` 表结构或恢复写入协议。
