# 执行计划（总控清单）

1. [x] 核查 `v0.4.19` 公开产物与 `signing-status.json` / `build-metadata.json`
2. [x] 评论并关闭 `#68`、`#497`、`#498`、`#457`、`#377`
3. [x] 复核 `#505`、`#446`，按决策将 `#446` 并入 `#505` 关闭，将 `#377` 评论 8 并入 `#510`
4. [ ] 激活并执行 `12-28-v0420-release-hil-501`（切版 `v0.4.20` + `#501` 尾项 + 双端验收 + `#67`）
5. [ ] 按 P0 → P1 执行 `12-28-wave12-security-gaps`
6. [ ] 并行推进 `12-28-partial-and-new-issues`（快收 `#546`、拆单 `#381`、推进 `#481`–`#483`）
7. [ ] 按 Wave 3 依赖执行 `12-28-wave3-and-tech-debt`（含 `#510` 中 `#377` 评论 8 收敛）
8. [ ] 全部子任务验收通过后，对账 GitHub OPEN Issue 并归档本父任务

## 验证命令

- 核对开源 Issue 状态：`gh issue list --state open --limit 100 --json number,title`
- 核对 `v0.4.19` 与 `upstream/main` 差异：`git rev-list --count v0.4.19..upstream/main`
- Trellis 任务校验：`python ./.trellis/scripts/task.py validate 12-28-v0419-closeout-plan`
