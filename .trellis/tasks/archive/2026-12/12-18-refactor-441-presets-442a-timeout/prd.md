# 锁定供应商预设黄金快照、清理 4 个零引用预设死文件并加固测试超时（#441 / #442A）

## Goal & User Value
在不改变任何活跃端供应商预设运行时输出的前提下，用黄金快照锁死 5 个活跃预设模块的结构等价基线，清理 2,855 行零运行时引用的历史遗留预设死文件以减轻维护与类型检查负担，并消除 `hdiutilRetry.test.ts` 在 Windows 重负载并发测试下的默认 5s 超时抖动。

## Confirmed Facts
- `claudeDesktopProviderPresets.ts`、`grokBuildProviderPresets.ts`、`geminiProviderPresets.ts`、`universalProviderPresets.ts` 在 `src/` 运行时 0 引用；
- 5 个活跃预设模块为 `claudeProviderPresets.ts`、`codexProviderPresets.ts`、`hermesProviderPresets.ts`、`openclawProviderPresets.ts`、`opencodeProviderPresets.ts`；
- `tests/hdiutilRetry.test.ts` 多次同步拉起 Git Bash 子进程但未显式设置用例超时。

## Requirements
- **R1（#441 Step 1）**：改动预设目录前，先新增 `tests/domain/presets/presetEquivalenceSnapshot.test.ts`，对 5 个活跃预设导出数组及 `presetModelMetadata` 查找输出建立确定性规范化结构与 SHA-256 摘要断言。
- **R2（#441 Step 2）**：移除上述 4 个零运行时引用的 `*ProviderPresets.ts` 文件及 `grokBuildProviderPresets.test.ts`，同步移除 `tests/domain/presets/` 下 5 个测试文件中针对已删文件的断言分支。
- **R3（#442 子项 A）**：在 `tests/hdiutilRetry.test.ts` 为 spawn 子进程的测试用例显式声明 `15_000` 超时参数，不改变任何退避与错误断言语义。

## Acceptance Criteria
- [ ] `presetEquivalenceSnapshot.test.ts` 100% 通过，5 个活跃预设模块零条目缺失或字段漂移。
- [ ] 4 个零引用预设源文件与关联死测试彻底移除，`mise run build:renderer` 与 `mise run check` 全绿。
- [ ] `tests/hdiutilRetry.test.ts` 在 Windows 并发 `mise run test:unit` 下稳定通过。

## Out of Scope
- `#441` Step 3（抽取 `vendorRegistry.ts` 单源化重构）与 `#442` 子项 B/C。
