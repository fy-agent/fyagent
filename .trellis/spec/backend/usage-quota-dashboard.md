# 用量与额度面板 IPC

页面从 `FeaturePorts.usageQuota` 读取数据。运行时字段校验和可导入的 TypeScript 类型在 `src/shared/features/usage-quota.ts`，原生调用在 `src/shared/platform/tauri/feature-ports/usageQuota.ts`。专项权限为主窗口的 `allow-usage-quota-dashboard`。

## 命令与原始 JSON

下表的参数是直接传给 `invoke(command, args)` 的对象。可选筛选项可省略或传 `null`。命令名用 snake_case，参数、嵌套对象和响应字段用 camelCase。

| 命令 | 参数 | 结果 | Port 方法 |
| --- | --- | --- | --- |
| `get_usage_dashboard` | `Filters & { days: 1 \| 7 \| 30 }` | `Dashboard` | `dashboard(query)` |
| `get_usage_day_breakdown` | `Filters & { date: string }` | `Day` | `dayBreakdown(query)` |
| `get_session_usage_summary` | `{ appType: string, sessionId: string }` | `SessionWire` | `session(appType, sessionId)` |
| `sync_session_usage` | 无参数 | `Sync` | `sync()` |
| `list_usage_quota_channels` | 无参数 | `(Channel & { label: string })[]` | `listQuotaChannels()` |
| `get_usage_quota_channel` | `{ channel: Channel }` | `Quota` | `quota(channel)` |

```ts
type Filters = { appType?: string | null; model?: string | null };
type Reason = { code: string; message: string };
type Metric = { value: number; reason: null } | { value: null; reason: Reason };
type Metrics = {
  requests: Metric;
  totalTokens: Metric;
  inputTokens: Metric;
  outputTokens: Metric;
  cacheReadTokens: Metric;
  cacheCreationTokens: Metric;
  cacheHitRate: Metric;
  estimatedCostUsd: Metric;
  sourceIds: string[];
};
type Source = {
  sourceId: string;
  appType: string;
  availability: "available" | "unavailable" | "stale";
  reason: Reason | null;
  lastSyncCompletedAt: number | null;
  lastRecordedAt: number | null;
};
type Dashboard = {
  summary: Metrics;
  trends: { date: string; metrics: Metrics }[];
  sources: Source[];
};
type Day = {
  date: string;
  summary: Metrics;
  byApp: { appType: string; metrics: Metrics }[];
  byModel: { model: string; metrics: Metrics }[];
  topSessions: { appType: string; sessionId: string; metrics: Metrics }[];
  sessionCoverageReason: Reason | null;
  sources: Source[];
};
type SessionWire = {
  metrics: Metrics;
  sources: Source[];
  totalRequests: number;
  totalCost: string;
  totalInputTokens: number;
  totalOutputTokens: number;
  totalCacheCreationTokens: number;
  totalCacheReadTokens: number;
  successRate: number;
  realTotalTokens: number;
  cacheHitRate: number;
};
type Sync = {
  imported: number;
  skipped: number;
  filesScanned: number;
  suspectedDuplicates: number;
  deferredFiles: number;
  errors: string[];
};
type Channel = {
  kind: "officialSubscription" | "codingPlan" | "balance";
  appType: string;
  providerId: string | null;
};
type Quota = {
  channel: Channel;
  availability: "available" | "unavailable";
  reason: Reason | null;
  queriedAt: number;
  items: {
    name: string;
    remaining: number;
    unit: string | null;
    resetsAt: string | null;
  }[];
};
```

## 读数与刷新

- 自动扫描 Claude Code、Codex、Gemini CLI、OpenCode 和 Grok Build 的本地来源。`claude-code` 和 `claude-desktop` 筛选归入历史统计使用的 `claude` 分组。WorkBuddy、QoderWork、TRAE Work 等缺少采集器的客户端可直接传其标识，读取对应的不可用原因。
- 时间范围包含今天。趋势返回完整的本地自然日序列。下钻传回趋势项的 `date`（`YYYY-MM-DD`）。`appType` 和有效计价模型 `model` 可叠加筛选，其中 `model` 按有效计价模型执行不区分大小写的子串匹配（转义 SQL LIKE 通配符）。会话按 `(appType, sessionId)` 定位，同时覆盖本地会话日志与跨源去重后的代理接管记录（自动剥离 Codex / Grok Build 代理前缀 `codex_` / `grokbuild_`），Top 10 优先按有完整证据的 Token 总数排序并排除代理随机合成的一次性会话 ID。日归档和缺少可导航会话 ID 的记录仍计入客户端与模型分布。界面用 `sessionCoverageReason` 说明排名覆盖范围。
- `metrics` 汇总有记录的来源。保留字段级别的 `null`，直接展示 `reason.message`。例如 `no_log_source` 表示客户端没有日志来源，`cache_field_absent` 表示缓存字段缺失，`no_cacheable_input` 表示没有命中率分母。当来源本身不可用（`no_log_source` / `source_unreadable`）且无记录时，单会话查询也优先返回来源原因而非泛化的 `session_usage_unavailable`。代理失败请求（`status_code >= 400` 且无任何 Token / 报数证据）仍计入 `requests`，但不污染同范围内有效请求的 Token、缓存与费用完整度。可读来源在 0 请求空闲日返回 `0`（含缓存写入/读取与估算费用），`cacheHitRate` 仍因 `0/0` 返回 `null` 与 `no_cacheable_input`。命中率为 0–1，显示百分数时乘以 100。套餐窗口的 `remaining` 在 `unit === "%"` 时已经是 0–100。
- `inputTokens` 是已去除缓存部分的新增输入。含缓存输入协议（`codex`、`gemini`、`grokbuild`）在具备 `cache_read` 证据时即可按 `input_tokens - cache_read_tokens - cache_creation_tokens` 推导新增输入，不要求协议回报 `cache_creation`。估算费用以美元计。缺少完整计价证据时 `estimatedCostUsd.value` 为 `null`。会话页只消费 `metrics` 和 `sources`，Port 已投影这两个字段。原始会话响应同时保留旧版数值。
- `lastSyncCompletedAt` 是对应本地日志源上次成功扫描的 Unix 毫秒时间戳。`lastRecordedAt` 是当前筛选范围内最近一条明细的事件时间，也以毫秒计。无对应时间时返回 `null`。上次成功扫描超过 15 分钟且无更新扫描结果时，来源带 `stale_reading`。手动同步完成后重读面板，`Sync.errors` 允许部分来源失败。
- 先列出渠道，再为每个渠道建立独立查询。官方渠道分别使用 Claude Code、Codex、Gemini CLI 和 Grok Build 当前 CLI 的订阅身份，`providerId` 为 `null`。Coding Plan 和余额使用已保存的供应商 ID。向命令传入渠道的三个身份字段，列表中的 `label` 仅用于显示。Port 会选取正确字段。凭据由后端解析。带指定托管账号的页面继续使用已有的 `managedAuth.getAccountQuota(accountId)`。
- 每个渠道独立设有 30 秒上限。按完整渠道身份和本次刷新绑定响应。账号或供应商切换时丢弃前一次请求的结果并重新查询。`queriedAt` 是本次查询完成的 Unix 毫秒时间戳，显示缓存读数时用 `Date.now() - queriedAt > 900_000` 判断过期。失败返回 `unavailable`、中文原因和空的 `items`。服务商缺少有效重置时间时 `resetsAt` 为 `null`，其余情况是 RFC 3339 时间字符串。
