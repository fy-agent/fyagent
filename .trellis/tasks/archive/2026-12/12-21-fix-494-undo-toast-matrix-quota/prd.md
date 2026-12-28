# 修复 Undo Toast 模态框下被遮挡且倒计时不暂停、MIN_RESUME_MS 死代码及矩阵/用量面板交互缺陷（#494）

## Goal & User Value
确保用户在任意弹窗打开期间不会错失 10 秒配置撤销窗口，修复暂停恢复最小缓冲死代码，消除分配矩阵批量冲突漂移漏标与限额错误吞没，并彻底阻断用量面板暴露本机文件系统路径或触发并发刷新风暴。

## Requirements & Architecture Guardrails
- **R1（模态框期间 Undo Toast 暂停与层级对齐）**：失效的 `[aria-label=...]` 选择器改为基于真实打开模态框状态协调——当业务模态框处于打开态时自动暂停 Undo Toast 10 秒倒计时（弹窗关闭后保留可操作余量继续计时），并消除双 Toast 宿主视觉重叠。
- **R2（修复 `MIN_RESUME_MS` 死代码与退场粘滞）**：修正 `UndoToastRegion` effect 生命周期顺序，在 cleanup 清空 `startedAtRef` 前准确扣减已流逝毫秒并保障恢复后不少于 `MIN_RESUME_MS`（800ms），同时在暂停/恢复时复位 `leavingPhase`。
- **R3（矩阵安全提示、冲突漂移标记、同步防重入锁与撤销缓存失效）**：`SkillsPage` 映射已知安全限额提示（严禁包裹原始 `error.message`），写入冲突且回读身份不匹配时正确标记 `drifted: true`，矩阵提交补充 `useRef` 同步锁并锁定视图切换，`invalidateAfterUndo` 补齐 `config-pack` 与 `usage-quota` 键。
- **R4（用量面板路径脱敏、防刷新风暴与无障碍收口）**：`UsageQuotaPanel` 移除所有原始 `error.message` / 本机路径直出，全部刷新按钮接入 `useIsFetching` 防连点风暴并同步新鲜度时钟，钳制 `aria-valuenow` 至 `[0, 100]`，修复时钟回拨卡死、变更历史重开残留反馈与 Skills 搜索 300ms 防抖空态闪烁。

## Acceptance Criteria
- [ ] 任意业务模态框打开期间 Undo Toast 倒计时可靠暂停，关闭模态框后用户仍可正常点击撤销；悬停恢复保底不少于 800ms。
- [ ] 分配矩阵冲突回读正确标记 `drifted: true`，同步锁吞掉同帧双击，撤销后关联查询完整失效刷新。
- [ ] `UsageQuotaPanel` 任何异常态零本机路径泄露且渠道抓取期间禁用重复全量刷新。
- [ ] 前端单测、构建包体积门禁与浏览器窄窗/暗色验证全部通过。
