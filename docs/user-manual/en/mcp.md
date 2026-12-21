# MCP management

## Add a service

Open 「MCP 管理 → 添加 MCP」. Enter a unique ID, name, and optional description and tags.

In 「快速配置」 (Quick configuration), fill in the transport's fields:

- `stdio`: command, one argument per line, optional working directory, and environment variables as `KEY=VALUE`.
- HTTP / SSE: connection URL and required headers as `Name: Value` or `Name=Value`.

Alternatively, enter a single service configuration in 「JSON 编辑」. Review software assignments before saving. Use 「编辑」 in an existing service's details to change it.

## Discover and import

Search the curated catalog in 「发现」. Check its documentation, authentication and runtime requirements, select a target, fill in the requested parameters and install. Prepare Node.js / npx or uv / uvx when required.

「导入现有」 (Import existing) reads MCP configurations from installed software. Check the imported count and content under 「已安装」.

## Assign and maintain

Select a service and enable or disable it for the target app. After saving, refresh the app’s MCP list. Try calling an enabled service, or check that a disabled service is no longer available. If a call fails, check the runtime, credentials and remote service.

「重新配置」 overwrites existing configuration; review manual edits before confirming. 「删除」 removes the service from management and enabled software. Environment variables and headers can contain secrets; redact them before sharing diagnostic material.

## Bulk preview and partial failures

In the header, select 「批量分配」. Filter and select services, choose one target and whether to enable or disable them, then preview and confirm. If the configuration changes after the preview, preview again. If the operation fails, some changes may already have taken effect. Refresh the assignment list before selecting unfinished items for a new preview. Afterward, refresh the target app’s MCP list and check that enabled services can be called and disabled services are no longer available.

[Back to manual](README.md)
