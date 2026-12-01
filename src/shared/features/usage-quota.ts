import * as z from "zod/mini";

const reason = z.object({ code: z.string(), message: z.string() });
const metric = z.union([
  z.object({ value: z.number(), reason: z.null() }),
  z.object({ value: z.null(), reason }),
]);
const metrics = z.object({
  requests: metric,
  totalTokens: metric,
  inputTokens: metric,
  outputTokens: metric,
  cacheReadTokens: metric,
  cacheCreationTokens: metric,
  cacheHitRate: metric,
  estimatedCostUsd: metric,
  sourceIds: z.array(z.string()),
});
const sources = z.array(
  z.object({
    sourceId: z.string(),
    appType: z.string(),
    availability: z.enum(["available", "unavailable", "stale"]),
    reason: z.nullable(reason),
    lastSyncCompletedAt: z.nullable(z.number()),
    lastRecordedAt: z.nullable(z.number()),
  }),
);

export const usageDashboard = z.object({
  summary: metrics,
  trends: z.array(z.object({ date: z.string(), metrics })),
  sources,
});
export const usageDayBreakdown = z.object({
  date: z.string(),
  summary: metrics,
  byApp: z.array(z.object({ appType: z.string(), metrics })),
  byModel: z.array(z.object({ model: z.string(), metrics })),
  topSessions: z.array(
    z.object({ appType: z.string(), sessionId: z.string(), metrics }),
  ),
  sessionCoverageReason: z.nullable(reason),
  sources,
});
// The session command also returns its historic numeric counters. Only the
// evidence-aware fields are exposed by this port for new consumers.
export const sessionUsage = z.object({ metrics, sources });
export const sessionSync = z.object({
  imported: z.number(),
  skipped: z.number(),
  filesScanned: z.number(),
  suspectedDuplicates: z.number(),
  deferredFiles: z.number(),
  errors: z.array(z.string()),
});

const channelFields = {
  kind: z.enum(["officialSubscription", "codingPlan", "balance"]),
  appType: z.string(),
  providerId: z.nullable(z.string()),
};
const channel = z.object(channelFields);
export const quotaChannels = z.array(
  z.object({ ...channelFields, label: z.string() }),
);
export const quotaReading = z.object({
  channel,
  availability: z.enum(["available", "unavailable"]),
  reason: z.nullable(reason),
  queriedAt: z.number(),
  items: z.array(
    z.object({
      name: z.string(),
      remaining: z.number(),
      unit: z.nullable(z.string()),
      resetsAt: z.nullable(z.string()),
    }),
  ),
});

export type UsageMetrics = z.infer<typeof metrics>;
export type UsageDashboard = z.infer<typeof usageDashboard>;
export type UsageDayBreakdown = z.infer<typeof usageDayBreakdown>;
export type SessionUsage = z.infer<typeof sessionUsage>;
export type QuotaChannel = z.infer<typeof channel>;
export type QuotaReading = z.infer<typeof quotaReading>;

export interface UsageFilters {
  appType?: string | null;
  model?: string | null;
}

export interface UsageQuotaPort {
  dashboard(
    query: UsageFilters & { days: 1 | 7 | 30 },
  ): Promise<UsageDashboard>;
  dayBreakdown(
    query: UsageFilters & { date: string },
  ): Promise<UsageDayBreakdown>;
  session(appType: string, sessionId: string): Promise<SessionUsage>;
  sync(): Promise<z.infer<typeof sessionSync>>;
  listQuotaChannels(): Promise<z.infer<typeof quotaChannels>>;
  quota(channel: QuotaChannel): Promise<QuotaReading>;
}
