import type {
  QuotaChannel,
  QuotaReading,
  UsageDashboard,
  UsageDayBreakdown,
  UsageMetrics,
  UsageQuotaPort,
} from "../../features/usage-quota";

type Reason = { code: string; message: string };
type Metric = { value: number; reason: null } | { value: null; reason: Reason };

const NO_SOURCE: Reason = {
  code: "no_log_source",
  message: "此客户端尚无可读取的本地用量来源",
};
const NO_CACHE: Reason = {
  code: "cache_field_absent",
  message: "用量记录未完整提供此缓存字段",
};
const NO_PRICE: Reason = {
  code: "pricing_unavailable",
  message: "缺少可核实的完整计价记录",
};
const NO_INPUT: Reason = {
  code: "no_cacheable_input",
  message: "尚无输入 Token 可用于计算命中率",
};
const STALE_REASON: Reason = {
  code: "stale_reading",
  message: "距上次成功同步已超过 15 分钟",
};
const NO_SESSION: Reason = {
  code: "session_usage_unavailable",
  message: "未找到此会话的本地用量明细",
};

const UNSUPPORTED_APPS = new Set([
  "workbuddy",
  "qoderwork",
  "trae-work",
  "omp",
]);

const num = (value: number): Metric => ({ value, reason: null });
const miss = (reason: Reason): Metric => ({ value: null, reason });

function normalizeApp(appType?: string | null): string | null {
  if (!appType) return null;
  if (appType === "claude-code" || appType === "claude-desktop") {
    return "claude";
  }
  return appType;
}

function localDateKey(daysAgo: number): string {
  const date = new Date();
  date.setHours(12, 0, 0, 0);
  date.setDate(date.getDate() - daysAgo);
  const y = date.getFullYear();
  const m = String(date.getMonth() + 1).padStart(2, "0");
  const d = String(date.getDate()).padStart(2, "0");
  return `${y}-${m}-${d}`;
}

interface PreviewRow {
  appType: string;
  sourceId: string;
  model: string;
  sessionId: string;
  requests: number;
  input: number;
  output: number;
  cacheCreate: number | null;
  cacheRead: number | null;
  costUsd: number | null;
}

const DAILY_SEEDS: ReadonlyArray<
  Omit<
    PreviewRow,
    "requests" | "input" | "output" | "cacheCreate" | "cacheRead" | "costUsd"
  > & {
    baseReq: number;
    baseIn: number;
    baseOut: number;
    baseCreate: number | null;
    baseRead: number | null;
    baseCost: number | null;
  }
> = [
  {
    appType: "claude",
    sourceId: "claude:session_log",
    model: "claude-sonnet-4-6",
    sessionId: "sess_claude_9f2a8c1e40b7",
    baseReq: 26,
    baseIn: 34_200,
    baseOut: 21_600,
    baseCreate: 18_400,
    baseRead: 162_000,
    baseCost: 1.48,
  },
  {
    appType: "claude",
    sourceId: "claude:session_log",
    model: "claude-opus-4-6",
    sessionId: "sess_claude_a17c3d58e910",
    baseReq: 8,
    baseIn: 14_800,
    baseOut: 11_200,
    baseCreate: 9_600,
    baseRead: 64_500,
    baseCost: 2.15,
  },
  {
    appType: "codex",
    sourceId: "codex:codex_session",
    model: "gpt-5.4",
    sessionId: "sess_codex_4b71d03af221",
    baseReq: 22,
    baseIn: 28_600,
    baseOut: 17_400,
    baseCreate: 0,
    baseRead: 88_400,
    baseCost: 0.94,
  },
  {
    appType: "gemini",
    sourceId: "gemini:gemini_session",
    model: "gemini-2.5-pro",
    sessionId: "sess_gemini_e81c2b9041aa",
    baseReq: 11,
    baseIn: 24_000,
    baseOut: 9_800,
    baseCreate: 0,
    baseRead: 19_200,
    baseCost: 0.42,
  },
  {
    appType: "opencode",
    sourceId: "opencode:opencode_session",
    model: "deepseek-reasoner",
    sessionId: "sess_opencode_7d04aa12f98c",
    baseReq: 9,
    baseIn: 16_500,
    baseOut: 8_900,
    baseCreate: 0,
    baseRead: 21_400,
    baseCost: 0.19,
  },
];

function rowsForDay(daysAgo: number): PreviewRow[] {
  const wave = [1.0, 1.24, 0.86, 1.38, 0.72, 0.44, 1.12][daysAgo % 7];
  return DAILY_SEEDS.map((seed, idx) => {
    const scale = Math.max(0.35, wave * (0.85 + ((daysAgo + idx) % 4) * 0.1));
    return {
      appType: seed.appType,
      sourceId: seed.sourceId,
      model: seed.model,
      sessionId: seed.sessionId,
      requests: Math.max(1, Math.round(seed.baseReq * scale)),
      input: Math.round(seed.baseIn * scale),
      output: Math.round(seed.baseOut * scale),
      cacheCreate:
        seed.baseCreate === null ? null : Math.round(seed.baseCreate * scale),
      cacheRead:
        seed.baseRead === null ? null : Math.round(seed.baseRead * scale),
      costUsd:
        seed.baseCost === null
          ? null
          : Number((seed.baseCost * scale).toFixed(4)),
    };
  });
}

function aggregate(
  rows: PreviewRow[],
  emptyReason: Reason | null,
  fallbackSources: string[],
): UsageMetrics {
  if (rows.length === 0) {
    if (emptyReason) {
      return {
        requests: miss(emptyReason),
        totalTokens: miss(emptyReason),
        inputTokens: miss(emptyReason),
        outputTokens: miss(emptyReason),
        cacheCreationTokens: miss(emptyReason),
        cacheReadTokens: miss(emptyReason),
        cacheHitRate: miss(emptyReason),
        estimatedCostUsd: miss(emptyReason),
        sourceIds: fallbackSources,
      };
    }
    return {
      requests: num(0),
      totalTokens: num(0),
      inputTokens: num(0),
      outputTokens: num(0),
      cacheCreationTokens: num(0),
      cacheReadTokens: num(0),
      cacheHitRate: miss(NO_INPUT),
      estimatedCostUsd: num(0),
      sourceIds: fallbackSources,
    };
  }

  let requests = 0;
  let input = 0;
  let output = 0;
  let cacheCreate = 0;
  let cacheRead = 0;
  let cost = 0;
  let allCacheKnown = true;
  let allCostKnown = true;
  const sourceIds = new Set<string>();

  for (const row of rows) {
    requests += row.requests;
    input += row.input;
    output += row.output;
    if (row.cacheCreate === null || row.cacheRead === null) {
      allCacheKnown = false;
    } else {
      cacheCreate += row.cacheCreate;
      cacheRead += row.cacheRead;
    }
    if (row.costUsd === null) {
      allCostKnown = false;
    } else {
      cost += row.costUsd;
    }
    sourceIds.add(row.sourceId);
  }

  const total = input + output + cacheCreate + cacheRead;
  const denom = input + cacheCreate + cacheRead;

  return {
    requests: num(requests),
    totalTokens: num(total),
    inputTokens: num(input),
    outputTokens: num(output),
    cacheCreationTokens: allCacheKnown ? num(cacheCreate) : miss(NO_CACHE),
    cacheReadTokens: allCacheKnown ? num(cacheRead) : miss(NO_CACHE),
    cacheHitRate: !allCacheKnown
      ? miss(NO_CACHE)
      : denom > 0
        ? num(cacheRead / denom)
        : miss(NO_INPUT),
    estimatedCostUsd: allCostKnown
      ? num(Number(cost.toFixed(4)))
      : miss(NO_PRICE),
    sourceIds: Array.from(sourceIds),
  };
}

export function createBrowserUsageQuotaPort(): UsageQuotaPort {
  let lastSyncedAt = Date.now() - 3 * 60_000;
  let geminiSyncedAt = Date.now() - 22 * 60_000;
  let codingPlanQueriedAt = Date.now() - 18 * 60_000;
  let hasSyncedOnce = false;

  const buildSources = (
    appFilter: string | null,
  ): UsageDashboard["sources"] => {
    const now = Date.now();
    const geminiStale = now - geminiSyncedAt > 900_000;
    const all: UsageDashboard["sources"] = [
      {
        sourceId: "claude:session_log",
        appType: "claude",
        availability: "available",
        reason: null,
        lastSyncCompletedAt: lastSyncedAt,
        lastRecordedAt: now - 6 * 60_000,
      },
      {
        sourceId: "codex:codex_session",
        appType: "codex",
        availability: "available",
        reason: null,
        lastSyncCompletedAt: lastSyncedAt,
        lastRecordedAt: now - 11 * 60_000,
      },
      {
        sourceId: "gemini:gemini_session",
        appType: "gemini",
        availability: geminiStale ? "stale" : "available",
        reason: geminiStale ? STALE_REASON : null,
        lastSyncCompletedAt: geminiSyncedAt,
        lastRecordedAt: now - 40 * 60_000,
      },
      {
        sourceId: "opencode:opencode_session",
        appType: "opencode",
        availability: "available",
        reason: null,
        lastSyncCompletedAt: lastSyncedAt,
        lastRecordedAt: now - 25 * 60_000,
      },
      {
        sourceId: "grokbuild:grok_session",
        appType: "grokbuild",
        availability: "unavailable",
        reason: {
          code: "meter_not_reported",
          message: "日志中尚无可识别的用量记录",
        },
        lastSyncCompletedAt: lastSyncedAt,
        lastRecordedAt: null,
      },
      {
        sourceId: "workbuddy:local",
        appType: "workbuddy",
        availability: "unavailable",
        reason: NO_SOURCE,
        lastSyncCompletedAt: null,
        lastRecordedAt: null,
      },
      {
        sourceId: "qoderwork:local",
        appType: "qoderwork",
        availability: "unavailable",
        reason: NO_SOURCE,
        lastSyncCompletedAt: null,
        lastRecordedAt: null,
      },
      {
        sourceId: "trae-work:local",
        appType: "trae-work",
        availability: "unavailable",
        reason: NO_SOURCE,
        lastSyncCompletedAt: null,
        lastRecordedAt: null,
      },
    ];
    if (!appFilter) return all;
    const matched = all.filter((s) => s.appType === appFilter);
    if (matched.length > 0) return matched;
    return [
      {
        sourceId: `${appFilter}:local`,
        appType: appFilter,
        availability: "unavailable",
        reason: NO_SOURCE,
        lastSyncCompletedAt: null,
        lastRecordedAt: null,
      },
    ];
  };

  const filterRows = (
    rows: PreviewRow[],
    appFilter: string | null,
    modelFilter: string | null,
  ) =>
    rows.filter((row) => {
      if (appFilter && row.appType !== appFilter) return false;
      if (
        modelFilter &&
        !row.model.toLowerCase().includes(modelFilter.toLowerCase())
      ) {
        return false;
      }
      return true;
    });

  return {
    dashboard: async ({ days, appType, model }) => {
      const appFilter = normalizeApp(appType);
      const modelFilter = model?.trim() || null;
      const sources = buildSources(appFilter);
      const emptyReason =
        appFilter && UNSUPPORTED_APPS.has(appFilter)
          ? NO_SOURCE
          : appFilter === "grokbuild"
            ? {
                code: "meter_not_reported",
                message: "日志中尚无可识别的用量记录",
              }
            : null;
      const fallbackIds = sources.map((s) => s.sourceId);

      const trends: UsageDashboard["trends"] = [];
      const allRows: PreviewRow[] = [];

      for (let i = days - 1; i >= 0; i -= 1) {
        const date = localDateKey(i);
        const dayRows = emptyReason
          ? []
          : filterRows(rowsForDay(i), appFilter, modelFilter);
        allRows.push(...dayRows);
        trends.push({
          date,
          metrics: aggregate(dayRows, emptyReason, fallbackIds),
        });
      }

      return {
        summary: aggregate(allRows, emptyReason, fallbackIds),
        trends,
        sources,
      };
    },

    dayBreakdown: async ({ date, appType, model }) => {
      const appFilter = normalizeApp(appType);
      const modelFilter = model?.trim() || null;
      const sources = buildSources(appFilter);
      const emptyReason =
        appFilter && UNSUPPORTED_APPS.has(appFilter)
          ? NO_SOURCE
          : appFilter === "grokbuild"
            ? {
                code: "meter_not_reported",
                message: "日志中尚无可识别的用量记录",
              }
            : null;
      const fallbackIds = sources.map((s) => s.sourceId);

      let daysAgo = 0;
      for (let i = 0; i < 30; i += 1) {
        if (localDateKey(i) === date) {
          daysAgo = i;
          break;
        }
      }
      const rows = emptyReason
        ? []
        : filterRows(rowsForDay(daysAgo), appFilter, modelFilter);

      const appMap = new Map<string, PreviewRow[]>();
      const modelMap = new Map<string, PreviewRow[]>();
      for (const row of rows) {
        const appList = appMap.get(row.appType) ?? [];
        appList.push(row);
        appMap.set(row.appType, appList);

        const modelList = modelMap.get(row.model) ?? [];
        modelList.push(row);
        modelMap.set(row.model, modelList);
      }

      const byApp: UsageDayBreakdown["byApp"] = Array.from(appMap.entries())
        .map(([key, items]) => ({
          appType: key,
          metrics: aggregate(items, null, fallbackIds),
        }))
        .sort(
          (a, b) =>
            (b.metrics.totalTokens.value ?? -1) -
            (a.metrics.totalTokens.value ?? -1),
        );

      const byModel: UsageDayBreakdown["byModel"] = Array.from(
        modelMap.entries(),
      )
        .map(([key, items]) => ({
          model: key,
          metrics: aggregate(items, null, fallbackIds),
        }))
        .sort(
          (a, b) =>
            (b.metrics.totalTokens.value ?? -1) -
            (a.metrics.totalTokens.value ?? -1),
        );

      const topSessions: UsageDayBreakdown["topSessions"] = rows
        .map((row) => ({
          appType: row.appType,
          sessionId: row.sessionId,
          metrics: aggregate([row], null, [row.sourceId]),
        }))
        .sort(
          (a, b) =>
            (b.metrics.totalTokens.value ?? -1) -
            (a.metrics.totalTokens.value ?? -1),
        );

      return {
        date,
        summary: aggregate(rows, emptyReason, fallbackIds),
        byApp,
        byModel,
        topSessions,
        sessionCoverageReason:
          rows.length > 0
            ? {
                code: "session_ranking_scope",
                message:
                  "仅包含具备可定位会话 ID 的本地明细，日汇总记录仍计入软件与模型分布。",
              }
            : null,
        sources,
      };
    },

    session: async (appType, sessionId) => {
      const normalized = normalizeApp(appType);
      const sources = buildSources(normalized);
      if (
        (normalized && UNSUPPORTED_APPS.has(normalized)) ||
        (sources.length > 0 &&
          sources.every((s) => s.reason?.code === "no_log_source"))
      ) {
        return {
          metrics: aggregate(
            [],
            NO_SOURCE,
            sources.map((s) => s.sourceId),
          ),
          sources,
        };
      }
      const match = rowsForDay(0).find(
        (row) => row.appType === normalized && row.sessionId === sessionId,
      );
      if (!match) {
        return {
          metrics: aggregate(
            [],
            NO_SESSION,
            sources.map((s) => s.sourceId),
          ),
          sources,
        };
      }
      return {
        metrics: aggregate([match], null, [match.sourceId]),
        sources,
      };
    },

    sync: async () => {
      const now = Date.now();
      lastSyncedAt = now;
      geminiSyncedAt = now;
      if (hasSyncedOnce) {
        return {
          imported: 0,
          skipped: 142,
          filesScanned: 9,
          suspectedDuplicates: 0,
          deferredFiles: 0,
          errors: [],
        };
      }
      hasSyncedOnce = true;
      return {
        imported: 14,
        skipped: 128,
        filesScanned: 9,
        suspectedDuplicates: 0,
        deferredFiles: 0,
        errors: [],
      };
    },

    listQuotaChannels: async () => [
      {
        kind: "officialSubscription",
        appType: "claude",
        providerId: null,
        label: "Claude Code",
      },
      {
        kind: "officialSubscription",
        appType: "codex",
        providerId: null,
        label: "Codex",
      },
      {
        kind: "officialSubscription",
        appType: "gemini",
        providerId: null,
        label: "Gemini CLI",
      },
      {
        kind: "codingPlan",
        appType: "claude",
        providerId: "demo-coding-plan",
        label: "DeepSeek Coding Plan",
      },
      {
        kind: "balance",
        appType: "opencode",
        providerId: "demo-openrouter-balance",
        label: "OpenRouter 余额",
      },
    ],

    quota: async (channel: QuotaChannel): Promise<QuotaReading> => {
      const now = Date.now();
      if (
        channel.kind === "officialSubscription" &&
        channel.appType === "claude"
      ) {
        return {
          channel,
          availability: "available",
          reason: null,
          queriedAt: now - 2 * 60_000,
          items: [
            {
              name: "five_hour",
              remaining: 68,
              unit: "%",
              resetsAt: new Date(now + 2.5 * 3_600_000).toISOString(),
            },
            {
              name: "seven_day",
              remaining: 42,
              unit: "%",
              resetsAt: new Date(now + 4 * 86_400_000).toISOString(),
            },
          ],
        };
      }
      if (
        channel.kind === "officialSubscription" &&
        channel.appType === "codex"
      ) {
        return {
          channel,
          availability: "available",
          reason: null,
          queriedAt: now - 60_000,
          items: [
            {
              name: "five_hour",
              remaining: 0,
              unit: "%",
              resetsAt: new Date(now + 75 * 60_000).toISOString(),
            },
            {
              name: "codex_credits",
              remaining: 120,
              unit: "credits",
              resetsAt: null,
            },
          ],
        };
      }
      if (
        channel.kind === "officialSubscription" &&
        channel.appType === "gemini"
      ) {
        return {
          channel,
          availability: "unavailable",
          reason: {
            code: "credentials_unavailable",
            message: "该渠道的凭据缺失、过期或不可读取",
          },
          queriedAt: now - 30_000,
          items: [],
        };
      }
      if (channel.kind === "codingPlan") {
        const queriedAt = codingPlanQueriedAt;
        codingPlanQueriedAt = now;
        return {
          channel,
          availability: "available",
          reason: null,
          queriedAt,
          items: [
            {
              name: "月度套餐额度",
              remaining: 81.5,
              unit: "%",
              resetsAt: new Date(now + 12 * 86_400_000).toISOString(),
            },
          ],
        };
      }
      return {
        channel,
        availability: "available",
        reason: null,
        queriedAt: now - 45_000,
        items: [
          {
            name: "账户余额",
            remaining: 24.65,
            unit: "USD",
            resetsAt: null,
          },
        ],
      };
    },
  };
}
