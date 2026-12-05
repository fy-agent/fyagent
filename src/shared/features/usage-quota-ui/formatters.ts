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
  return (
    ms !== null && Number.isFinite(ms) && now - ms > QUOTA_STALE_THRESHOLD_MS
  );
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
