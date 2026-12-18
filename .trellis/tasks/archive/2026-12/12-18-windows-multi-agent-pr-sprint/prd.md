# Windows 多智能体协同并行 6-PR 冲刺与双盲红队审计（#488 / #492 / #493 / #495 / #441 / #442 / #522）

## Goal & User Value
在 Windows 端通过多工作树并行调度 Claude（前端复杂状态机、傻瓜式防呆交互与零防御文案）、OMP GPT（Rust 严格形式化状态机与快照基准）及 Gemini 4 Neon + 独立审计子智能体（零上下文双盲红队找洞），单批次高质量交付并入队 6 个独立 PR（覆盖 7 个 Issue）。

## Requirements & Architecture Guardrails
- **R1（角色特长分工与双盲红队）**：开发智能体与盲测智能体严格物理隔离，盲测方不读取开发者的自辩解释，直接对代码与跨栈边界做对抗性审计与回归补测。
- **R2（前端懒人式傻瓜防呆 Poka-Yoke）**：输入自动清洗、写前预检拦截保留草稿并自动聚焦修正控件、全链路 `try / finally` 同步 `useRef` 锁无感吞掉同帧连点、严禁自保免责套话与内部工程黑话。
- **R3（后端低内存零拷贝与零造轮子）**：Rust 提取与校验热路径单块消息采用 `Cow::Borrowed` 零拷贝借用（多块精确字节预分配），100% 复用仓库既有 `semver`、`serde_json` 与 `src/shared/ui/**` 原语，零新增外部依赖。
- **R4（Windows 本地门禁与 Merge Queue 治理）**：本地仅执行 Windows 端验证，每个子任务独立归档并通过 GitHub Merge Queue（`--auto --match-head-commit`）保护双亲合并拓扑。

## Acceptance Criteria
- [x] PR #524（`#441` 前两步 + `#442` 子项 A）：锁定活跃供应商预设快照、清理 4 个零引用预设文件并加固 `hdiutilRetry` 超时。
- [x] PR #525（`#488`）：拦截 MCP 快速配置隐藏高危字段并提供一键剥离切换与自动聚焦防呆交互。
- [x] PR #526（`#522`）：MCP 发现目录新增 `aimlapi` 远程预设与 Bearer/引号防呆清洗。
- [x] PR #527（`#493`）：消除会话导入弹窗三条死锁路径并加固多卡片并发校验隔离。
- [x] PR #528（`#492`）：修复 Codex `0.166` `commentary` 终态误计、`<image>` 宿主路径脱敏与 `Cow<'a, str>` 零拷贝校验。
- [x] PR #529（`#495`）：修复环境迁移口令锁分裂、WorkBuddy 写前预检误锁与提示词改稿重试防降级。
