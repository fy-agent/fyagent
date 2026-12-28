import type { QuotaChannel, UsageMetrics } from "../usage-quota";

export type UsageRangeDays = 1 | 7 | 30;

export const USAGE_RANGE_OPTIONS: ReadonlyArray<{
  days: UsageRangeDays;
  label: string;
}> = [
  { days: 1, label: "今日" },
  { days: 7, label: "近 7 天" },
  { days: 30, label: "近 30 天" },
];

export const USAGE_APP_OPTIONS: ReadonlyArray<{
  value: string;
  label: string;
}> = [
  { value: "", label: "全部软件" },
  { value: "claude", label: "Claude Code" },
  { value: "codex", label: "Codex" },
  { value: "gemini", label: "Gemini CLI" },
  { value: "opencode", label: "OpenCode" },
  { value: "grokbuild", label: "Grok Build" },
  { value: "workbuddy", label: "WorkBuddy" },
  { value: "qoderwork", label: "QoderWork" },
  { value: "trae-work", label: "TRAE Work" },
  { value: "omp", label: "OMP" },
];

const APP_LABELS: Record<string, string> = {
  claude: "Claude Code",
  "claude-code": "Claude Code",
  "claude-desktop": "Claude Code",
  codex: "Codex",
  gemini: "Gemini CLI",
  opencode: "OpenCode",
  grokbuild: "Grok Build",
  workbuddy: "WorkBuddy",
  qoderwork: "QoderWork",
  "trae-work": "TRAE Work",
  omp: "OMP",
  hermes: "Hermes",
  openclaw: "OpenClaw",
};

const QUOTA_ITEM_LABELS: Record<string, string> = {
  five_hour: "5 小时窗口",
  five_hour_amount: "5 小时可用额度",
  seven_day: "7 天窗口",
  seven_day_amount: "7 天可用额度",
  seven_day_fable: "7 天 Fable 窗口",
  seven_day_sonnet: "7 天 Sonnet 窗口",
  seven_day_opus: "7 天 Opus 窗口",
  seven_day_oauth_apps: "7 天 OAuth 窗口",
  weekly_limit: "每周额度",
  monthly: "每月额度",
  "30_day": "30 天窗口",
  credits: "套餐积分",
  gemini_pro: "Gemini Pro 额度",
  gemini_flash: "Gemini Flash 额度",
  gemini_flash_lite: "Gemini Flash Lite 额度",
  extra_usage: "超额用量",
  extra_usage_amount: "超额可用额度",
  codex_credits: "Codex 积分",
  command_code_credits: "Command Code 积分",
};

export const QUOTA_STALE_THRESHOLD_MS = 900_000;
export const UNAVAILABLE_LABEL = "暂不可查";

export function formatAppLabel(appType: string): string {
  return APP_LABELS[appType] ?? appType;
}

export function getUsageSourceKind(sourceId: string): string {
  const separator = sourceId.indexOf(":");
  return separator >= 0 ? sourceId.slice(separator + 1) : "";
}

export function formatUsageSourceLabel(
  appType: string,
  sourceId: string,
): string {
  const appLabel = formatAppLabel(appType);
  const kind = getUsageSourceKind(sourceId);
  if (kind === "proxy") return `${appLabel} · 本地代理`;
  if (kind === "daily_rollup") return `${appLabel} · 历史归档`;
  if (kind === "session_log" || kind.endsWith("_session")) {
    return `${appLabel} · 本地日志`;
  }
  return appLabel;
}

export function formatChannelKind(kind: QuotaChannel["kind"]): string {
  switch (kind) {
    case "officialSubscription":
      return "官方订阅";
    case "codingPlan":
      return "Coding Plan";
    case "balance":
      return "账户余额";
  }
}

export function formatQuotaItemName(name: string): string {
  const direct = QUOTA_ITEM_LABELS[name];
  if (direct) return direct;
  if (name.endsWith("_amount")) {
    const base = name.slice(0, -"_amount".length);
    const baseLabel = formatQuotaItemName(base);
    return baseLabel !== base ? `${baseLabel}（可用金额）` : name;
  }
  const dayMatch = /^(\d+)_day$/u.exec(name);
  if (dayMatch) return `${dayMatch[1]} 天窗口`;
  const hourMatch = /^(\d+)_hour$/u.exec(name);
  if (hourMatch) return `${hourMatch[1]} 小时窗口`;
  return name;
}

export function formatTokenCount(value: number): string {
  if (!Number.isFinite(value)) return UNAVAILABLE_LABEL;
  const rounded = Math.max(0, Math.round(value));
  if (rounded < 10_000) return rounded.toLocaleString("en-US");
  if (rounded < 1_000_000) return `${(rounded / 1_000).toFixed(1)}K`;
  if (rounded < 1_000_000_000) return `${(rounded / 1_000_000).toFixed(2)}M`;
  return `${(rounded / 1_000_000_000).toFixed(2)}B`;
}

export function formatExactCount(value: number): string {
  if (!Number.isFinite(value)) return UNAVAILABLE_LABEL;
  return Math.round(value).toLocaleString("en-US");
}

export function formatCacheHitRate(value: number): string {
  if (!Number.isFinite(value)) return UNAVAILABLE_LABEL;
  const clamped = Math.max(0, Math.min(1, value));
  return `${(clamped * 100).toFixed(1)}%`;
}

export function formatUsdCost(value: number): string {
  if (!Number.isFinite(value)) return UNAVAILABLE_LABEL;
  if (value === 0) return "$0.00";
  if (Math.abs(value) < 0.01) return `$${value.toFixed(4)}`;
  return `$${value.toFixed(2)}`;
}

export function formatQuotaRemaining(
  remaining: number,
  unit: string | null,
): string {
  if (!Number.isFinite(remaining)) return UNAVAILABLE_LABEL;
  if (unit === "%") {
    const clamped = Math.max(0, Math.min(100, remaining));
    return `${Number.isInteger(clamped) ? clamped : clamped.toFixed(1)}%`;
  }
  if (unit === "USD") return `$${remaining.toFixed(2)}`;
  if (unit === "CNY" || unit === "RMB") return `¥${remaining.toFixed(2)}`;
  if (unit === "EUR") return `€${remaining.toFixed(2)}`;
  const formatted = remaining.toLocaleString("en-US", {
    maximumFractionDigits: 2,
  });
  if (unit === "credits") return `${formatted} 积分`;
  return unit ? `${formatted} ${unit}` : formatted;
}

function pad2(value: number): string {
  return String(value).padStart(2, "0");
}

export function formatTimestampShort(ms: number | null): string | null {
  if (ms === null || !Number.isFinite(ms)) return null;
  const date = new Date(ms);
  if (Number.isNaN(date.getTime())) return null;
  return `${pad2(date.getMonth() + 1)}-${pad2(date.getDate())} ${pad2(date.getHours())}:${pad2(date.getMinutes())}`;
}

export function formatTimestampFull(ms: number | null): string | undefined {
  if (ms === null || !Number.isFinite(ms)) return undefined;
  const date = new Date(ms);
  if (Number.isNaN(date.getTime())) return undefined;
  return `${date.getFullYear()}-${pad2(date.getMonth() + 1)}-${pad2(date.getDate())} ${pad2(date.getHours())}:${pad2(date.getMinutes())}:${pad2(date.getSeconds())}`;
}

export function formatResetTime(resetsAt: string | null): string | null {
  if (!resetsAt) return null;
  const date = new Date(resetsAt);
  if (Number.isNaN(date.getTime())) return null;
  const now = new Date();
  const sameYear = date.getFullYear() === now.getFullYear();
  const datePart = sameYear
    ? `${pad2(date.getMonth() + 1)}-${pad2(date.getDate())}`
    : `${date.getFullYear()}-${pad2(date.getMonth() + 1)}-${pad2(date.getDate())}`;
  return `${datePart} ${pad2(date.getHours())}:${pad2(date.getMinutes())}`;
}

export function isStaleTimestamp(
  ms: number | null,
  now: number = Date.now(),
): boolean {
  if (ms === null || !Number.isFinite(ms) || !Number.isFinite(now)) {
    return false;
  }
  return Math.max(0, now - ms) >= QUOTA_STALE_THRESHOLD_MS;
}

export type UsageErrorContext =
  | "dashboard"
  | "breakdown"
  | "sync"
  | "syncSource"
  | "channels"
  | "quota";

export interface UsageReasonLike {
  readonly code?: string | null;
  readonly message?: string | null;
}

const KNOWN_USAGE_REASON_CODE_MESSAGES: Readonly<Record<string, string>> = {
  no_log_source: "此客户端尚无可读取的本地用量来源",
  no_local_logs: "未检测到本机日志文件",
  no_usage_records: "暂未采集到本机用量记录",
  no_successful_sync: "尚未成功读取此客户端的本地用量日志",
  stale_reading: "距上次成功同步已超过 15 分钟",
  token_field_absent: "用量记录未完整提供所需的 Token 计数",
  cache_field_absent: "用量记录未完整提供此缓存字段",
  no_cacheable_input: "尚无输入 Token 可用于计算命中率",
  pricing_unavailable: "缺少可核实的完整计价记录",
  session_usage_unavailable: "未找到此会话的本地用量明细",
  meter_not_reported: "日志中尚无可识别的用量记录",
  source_unreadable: "最近一次同步未能完整读取此来源",
  scan_deferred: "部分用量日志尚待同步完成",
  session_ranking_scope: "仅包含具备会话 ID 的明细记录",
  session_ranking_incomplete:
    "部分记录缺少会话 ID 或完整 Token 计数，已知总量优先排列",
  session_id_unavailable:
    "部分记录缺少客户端会话 ID，仅计入当日、客户端和模型用量",
  log_parse_error: "日志文件解析失败",
  quota_not_reported: "该渠道未提供可读取的额度数值",
  network_unavailable: "暂时无法连接额度服务",
  source_unavailable: "该额度渠道未配置、已停用或已变更",
  provider_unsupported: "该渠道尚不支持此额度查询",
  credentials_unavailable: "该渠道的凭据缺失、过期或不可读取",
  provider_response_unavailable: "服务商未返回可读取的额度响应",
};

const KNOWN_SAFE_USAGE_DISPLAY_MESSAGES: ReadonlySet<string> = new Set([
  ...Object.values(KNOWN_USAGE_REASON_CODE_MESSAGES),
  "未找到此客户端的本地用量日志",
  "未提供缓存写入",
  "未提供缓存读取",
  "仅包含具备可定位会话 ID 的本地明细，日汇总记录仍计入软件与模型分布。",
  "部分记录缺少会话 ID，部分会话缺少完整 Token 计数。已知总量优先排列",
  "部分会话缺少完整 Token 计数，已知总量优先排列",
  "部分记录来自按日归档或缺少客户端会话 ID，仅计入当日、客户端和模型用量",
  "读取已配置额度渠道失败",
  "网络连接超时",
  UNAVAILABLE_LABEL,
]);

const PERMISSION_ERROR_PATTERN =
  /\bEACCES\b|\bEPERM\b|os error 13|os error 5|permission denied|access is denied|拒绝访问|权限|不可读/iu;

const STORAGE_INDEX_ERROR_PATTERN =
  /sqlite|rusqlite|\bsql\b|\bdatabase\b|no such table|no such column|\blocked\b|\bEBUSY\b|cursor|游标|账本|事务|偏移|边界|截断|损坏/iu;

const NETWORK_ERROR_PATTERN =
  /\bETIMEDOUT\b|\bECONNREFUSED\b|\bECONNRESET\b|\bENOTFOUND\b|timeout|timed out|network|fetch|超时|网络|连接.*失败|\b(?:429|502|503|504)\b/iu;

const AUTH_ERROR_PATTERN =
  /\bunauthorized\b|\bforbidden\b|\b(?:401|403)\b|\bbearer\b|\btoken\b|credential|凭据|授权|认证|过期|未登录/iu;

function fallbackUsageErrorMessage(context: UsageErrorContext): string {
  switch (context) {
    case "dashboard":
      return "读取本机用量数据失败，请稍后重试。";
    case "breakdown":
      return "读取当日用量明细失败，请稍后重试。";
    case "sync":
      return "同步本机日志失败，请稍后重试。";
    case "syncSource":
      return "部分本机日志来源暂时无法读取，请稍后重新同步。";
    case "channels":
      return "读取额度渠道列表失败，请稍后重试。";
    case "quota":
      return "暂时无法读取该渠道额度，请稍后刷新重试。";
  }
}

function mapUsageErrorCategory(
  raw: string,
  context?: UsageErrorContext,
): string | null {
  if (raw.includes("仅在 FyAgent 桌面应用中可用")) {
    return "此功能仅在 FyAgent 桌面应用中可用。";
  }
  if (PERMISSION_ERROR_PATTERN.test(raw)) {
    if (context === "quota" || context === "channels") {
      return "无法读取该渠道凭据或额度，请检查账号授权状态后重试。";
    }
    if (context === "sync" || context === "syncSource") {
      return "无法读取部分本机日志文件，请检查目录访问权限后重试。";
    }
    return "无法读取本机用量记录，请检查本地数据访问权限后重试。";
  }
  if (STORAGE_INDEX_ERROR_PATTERN.test(raw)) {
    if (context === "sync" || context === "syncSource") {
      return "本机用量索引暂不可用，请稍后重新同步。";
    }
    if (context === "dashboard") {
      return "读取本机用量总览失败，请稍后点击「同步本机日志」或重试。";
    }
    return null;
  }
  if (AUTH_ERROR_PATTERN.test(raw)) {
    return "账号凭据已过期或不可用，请前往账号页面重新验证后刷新。";
  }
  if (NETWORK_ERROR_PATTERN.test(raw)) {
    return "网络连接异常或请求超时，请稍后刷新重试。";
  }
  return null;
}

export function sanitizeUsageReasonMessage(
  reason: UsageReasonLike | null | undefined,
  fallback: string,
  context?: UsageErrorContext,
): string {
  if (!reason) return fallback;
  const trimmed = reason.message?.trim() ?? "";
  if (trimmed && KNOWN_SAFE_USAGE_DISPLAY_MESSAGES.has(trimmed)) {
    return trimmed;
  }
  const code = reason.code?.trim() ?? "";
  if (
    code &&
    Object.prototype.hasOwnProperty.call(KNOWN_USAGE_REASON_CODE_MESSAGES, code)
  ) {
    return KNOWN_USAGE_REASON_CODE_MESSAGES[code];
  }
  if (trimmed) {
    const mapped = mapUsageErrorCategory(trimmed, context);
    if (mapped) return mapped;
  }
  return fallback;
}

export function formatUsageQuotaError(
  error: unknown,
  context: UsageErrorContext,
): string {
  const raw =
    typeof error === "string"
      ? error.trim()
      : error instanceof Error
        ? error.message.trim()
        : "";
  if (!raw) return fallbackUsageErrorMessage(context);
  if (KNOWN_SAFE_USAGE_DISPLAY_MESSAGES.has(raw)) {
    return raw;
  }
  return (
    mapUsageErrorCategory(raw, context) ?? fallbackUsageErrorMessage(context)
  );
}

const KNOWN_SYNC_APP_PREFIX =
  /^(claude(?:-code|-desktop)?|codex|gemini|opencode|grokbuild|workbuddy|qoderwork|trae-work|omp|pi)(?:\s*同步失败)?\s*[:：]\s*(.+)$/iu;

export function formatUsageSyncSourceError(raw: string): string {
  const trimmed = raw.trim();
  if (KNOWN_SAFE_USAGE_DISPLAY_MESSAGES.has(trimmed)) return trimmed;
  const match = KNOWN_SYNC_APP_PREFIX.exec(trimmed);
  if (match) {
    const appKey = match[1].toLowerCase();
    const label =
      appKey === "pi" ? "OMP" : (APP_LABELS[appKey] ?? formatAppLabel(appKey));
    return `${label}：${formatUsageQuotaError(match[2], "syncSource")}`;
  }
  return formatUsageQuotaError(trimmed, "syncSource");
}

export function formatUsageSyncSourceErrors(
  errors: readonly string[],
): string[] {
  const formatted = errors
    .map((entry) => formatUsageSyncSourceError(entry))
    .filter((entry) => entry.length > 0);
  return Array.from(new Set(formatted));
}

export function formatShortDate(isoDate: string): string {
  const parts = isoDate.split("-");
  if (parts.length === 3) return `${parts[1]}-${parts[2]}`;
  return isoDate;
}

export function quotaChannelIdentity(channel: QuotaChannel): string {
  return `${channel.kind}:${channel.appType}:${channel.providerId ?? ""}`;
}

export function pickDefaultTrendDate(
  trends: ReadonlyArray<{ date: string; metrics: UsageMetrics }>,
): string | null {
  if (trends.length === 0) return null;
  for (let i = trends.length - 1; i >= 0; i -= 1) {
    const item = trends[i];
    if (
      (item.metrics.totalTokens.value ?? 0) > 0 ||
      (item.metrics.requests.value ?? 0) > 0
    ) {
      return item.date;
    }
  }
  return trends[trends.length - 1].date;
}
