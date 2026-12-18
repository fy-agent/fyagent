# MCP 发现目录新增 AI/ML API 远程预设（#522 · Poka-Yoke 防呆粘贴）

## Goal & User Value
在 MCP 发现目录新增开箱即用的 AI/ML API 远程 Streamable HTTP 预设，结合 Poka-Yoke 防呆清洗（自动去除用户粘贴 API Key 时误带的 `"Bearer "` 前缀、引号与首尾空白）与直达领 Key 文档链接，让懒人用户粘贴一次 Key 即可零出错完成多客户端分配。

## Confirmed Facts
- `src/pages/mcp/catalog.ts` 已提供成熟的 `catalogItem` 远程 HTTP 构建模板（如 `keenable`）；
- `.trellis/spec/frontend/mcp-fde-catalog.md` 冻结了精确 20 个 `"fde"` ID，通用目录项归入 `["multimodal", "basics"]` 不触碰 `"fde"`。

## Requirements
- **R1（复用构建模板与防呆清洗）**：复用 `catalogItem` 在 `src/pages/mcp/catalog.ts` 新增 `id: "aimlapi"`（`type: "http"`, `url: "https://mcp.aimlapi.com/mcp"`, `categories: ["multimodal", "basics"]`, `docs: "https://aimlapi.com/app/keys"`）：
  - 必填 `password` 字段 `apiKey` 在构建时自动清洗首尾空白、成对包裹引号以及大小写不敏感的重复前导 `"Bearer "` 前缀；清洗后为空则抛出直白中文 `UserFacingError`；
  - 生成纯净 `headers: { Authorization: "Bearer <cleanedKey>" }`。
- **R2**：更新 `tests/renderer/features/mcpCatalog.test.ts`，覆盖有序目录列表、空 Key 拦截、粘贴 `"Bearer sk-xxx"` / `""sk-xxx"
"` 自动防呆清洗及搜索文本零密钥泄漏断言。

## Acceptance Criteria
- [ ] 用户输入 `"sk-123"`、`"Bearer sk-123"` 或 `" "Bearer sk-123" 
"` 均统一产出 `Authorization: "Bearer sk-123"`，绝不拼出双 `"Bearer"`。
- [ ] 空 Key 或未选目标软件时安装前准确阻断；密钥不出现在公开搜索文本中；20 项 `fde` 集合零回归。
- [ ] Windows `mise run check` 全绿，文案符合 `user-facing-copy.md`。

## Out of Scope
- 联网调用外部接口做实时鉴权探测或新增后端安装端口。
