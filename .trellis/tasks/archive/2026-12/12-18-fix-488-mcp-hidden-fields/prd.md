# 修复 MCP 快速配置模式静默隐藏高危扩展字段与切回损毁（#488）

## Goal & User Value
保证 MCP 编辑器在「快速配置」模式下严格满足「所见即所存」，并用傻瓜式一键防呆交互处理高级字段：粘贴含高危扩展字段的 JSON 时无需重填即可直接在 JSON 模式核对保存；想切回快速表单时若仅含额外扩展键，提供一键剥离并切换按钮，绝不让用户手动找 JSON 括号删字段，也绝不静默拆坏多行参数或偷渡隐藏字段。

## Confirmed Facts
- `src/pages/mcp/parseMcpJsonSnippet.ts` 浅拷贝原始 JSON 未知键；
- `src/pages/mcp/McpEditor.tsx:72-83` 未检测白名单之外的扩展字段，切回快速模式无防呆守卫；
- 仓库 `src/shared/ui/{InlineNotice,Button,useVisibleFocus}` 已提供现成提示与焦点原语，无需新建自定义弹窗。

## Requirements
- **R1（复用与白名单）**：复用既有 UI 原语，定义 `stdio`（`type/command/args/cwd/env`）与 `http`/`sse`（`type/url/headers`）快速模式显式字段白名单，`parseMcpJsonSnippet` 返回额外字段列表。
- **R2（粘贴防呆）**：粘贴或打开含任意额外字段的 MCP 配置时自动停留在「JSON 编辑」模式，以直白中文列出多出的字段名，用户无需重填即可直接点击保存。
- **R3（一键傻瓜切换守卫）**：从「JSON 编辑」点「快速配置」时校验当前 JSON；若含多行 `args` 或特殊键值则阻断切换防损毁；若仅含额外扩展字段则在 `InlineNotice` 内提供**一键「移除额外字段并切到快速配置」**按钮（默认保留在 JSON 模式不丢数据）。
- **R4（纯净保存）**：快速模式保存时仅从可见表单字段构造纯净 `McpServerSpec`，切断隐藏字段透传通路。

## Acceptance Criteria
- [ ] 粘贴含高危扩展字段的 JSON 自动停留在「JSON 编辑」模式并列出字段名，不静默切入快速配置。
- [ ] 仅含额外字段时点击「快速配置」展示阻断提示与一键移除切换按钮；点击该按钮可自动剥离额外字段并切入快速配置。
- [ ] 含多行 `args` 时阻断切回快速配置，不静默拆坏参数；快速模式保存结果 100% 仅含白名单可见字段。
- [ ] 100% 复用 `src/shared/**` 既有原语，Windows `mise run check` 全绿，文案符合 `user-facing-copy.md`。

## Out of Scope
- 修改后端 `codex.rs` 对用户在「JSON 编辑」模式下显式保留的高级字段的正常落盘支持。
