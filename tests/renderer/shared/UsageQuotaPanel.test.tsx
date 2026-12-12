import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { FeatureProvider } from "@/shared/features/provider";
import type { FeaturePorts } from "@/shared/features/ports";
import type {
  UsageDashboard,
  UsageMetrics,
  UsageQuotaPort,
} from "@/shared/features/usage-quota";
import { UsageQuotaPanel } from "@/shared/features/usage-quota-ui/UsageQuotaPanel";

const DATES = [
  "2026-12-06",
  "2026-12-07",
  "2026-12-08",
  "2026-12-09",
  "2026-12-10",
  "2026-12-11",
  "2026-12-12",
];

const num = (value: number) => ({ value, reason: null });
const miss = (code: string, message: string) => ({
  value: null,
  reason: { code, message },
});

function buildMetrics(overrides: Partial<UsageMetrics> = {}): UsageMetrics {
  return {
    requests: num(0),
    totalTokens: num(0),
    inputTokens: num(0),
    outputTokens: num(0),
    cacheCreationTokens: num(0),
    cacheReadTokens: num(0),
    cacheHitRate: num(0),
    estimatedCostUsd: num(0),
    sourceIds: [],
    ...overrides,
  };
}

function createPorts(usageQuota: Partial<UsageQuotaPort>): FeaturePorts {
  const defaultPort: UsageQuotaPort = {
    dashboard: vi.fn(),
    dayBreakdown: vi.fn().mockResolvedValue({
      date: DATES[6],
      summary: buildMetrics(),
      byApp: [],
      byModel: [],
      topSessions: [],
      sessionCoverageReason: null,
      sources: [],
    }),
    session: vi.fn(),
    sync: vi.fn().mockResolvedValue({
      imported: 0,
      skipped: 0,
      filesScanned: 0,
      suspectedDuplicates: 0,
      deferredFiles: 0,
      errors: [],
    }),
    listQuotaChannels: vi.fn().mockResolvedValue([]),
    quota: vi.fn(),
    ...usageQuota,
  };
  return {
    usageQuota: defaultPort,
    appUpdater: {
      getState: vi.fn().mockResolvedValue(null),
      subscribe: vi.fn(() => () => undefined),
    },
  } as unknown as FeaturePorts;
}

describe("UsageQuotaPanel four-state semantics (#498)", () => {
  it("collapses filters, KPI cards, and pseudo-clickable dates when all sources are no_log_source without errors", async () => {
    const user = userEvent.setup();
    const noLogMetrics = buildMetrics({
      requests: miss("no_log_source", "未检测到本机日志文件"),
      totalTokens: miss("no_log_source", "未检测到本机日志文件"),
      inputTokens: miss("no_log_source", "未检测到本机日志文件"),
      outputTokens: miss("no_log_source", "未检测到本机日志文件"),
      cacheCreationTokens: miss("no_log_source", "未检测到本机日志文件"),
      cacheReadTokens: miss("no_log_source", "未检测到本机日志文件"),
      cacheHitRate: miss("no_log_source", "未检测到本机日志文件"),
      estimatedCostUsd: miss("no_log_source", "未检测到本机日志文件"),
    });
    const dashboard: UsageDashboard = {
      summary: noLogMetrics,
      trends: DATES.map((date) => ({ date, metrics: noLogMetrics })),
      sources: [
        {
          sourceId: "codex:codex_session",
          appType: "codex",
          availability: "unavailable",
          reason: { code: "no_log_source", message: "未检测到本机日志文件" },
          lastSyncCompletedAt: Date.now(),
          lastRecordedAt: null,
        },
        {
          sourceId: "claude:claude_session",
          appType: "claude",
          availability: "unavailable",
          reason: { code: "no_log_source", message: "未检测到本机日志文件" },
          lastSyncCompletedAt: Date.now(),
          lastRecordedAt: null,
        },
      ],
    };
    const dayBreakdown = vi.fn();
    const sync = vi.fn().mockResolvedValue({
      imported: 0,
      skipped: 0,
      filesScanned: 0,
      suspectedDuplicates: 0,
      deferredFiles: 0,
      errors: [],
    });
    const ports = createPorts({
      dashboard: vi.fn().mockResolvedValue(dashboard),
      dayBreakdown,
      sync,
    });

    render(
      <FeatureProvider ports={ports}>
        <UsageQuotaPanel enabled />
      </FeatureProvider>,
    );

    expect(await screen.findByTestId("uq-no-log-empty")).toBeVisible();
    expect(screen.queryByRole("group", { name: "统计时间范围" })).toBeNull();
    expect(screen.queryByRole("combobox", { name: "软件筛选" })).toBeNull();
    expect(screen.queryByRole("textbox", { name: "模型筛选" })).toBeNull();
    expect(screen.queryByTestId("uq-kpi-tokens")).toBeNull();
    expect(screen.queryByTestId("uq-trend-bar-2026-12-12")).toBeNull();
    expect(dayBreakdown).not.toHaveBeenCalled();

    await user.click(screen.getByRole("button", { name: "来源明细" }));
    expect(screen.getByTestId("uq-sources-detail")).toBeVisible();
    await user.click(screen.getByRole("button", { name: "同步本机日志" }));
    await waitFor(() => expect(sync).toHaveBeenCalledTimes(1));
  });

  it("preserves full controls, KPI cards, and trend chart for true zero usage", async () => {
    const zeroMetrics = buildMetrics({ sourceIds: ["codex:codex_session"] });
    const dashboard: UsageDashboard = {
      summary: zeroMetrics,
      trends: DATES.map((date) => ({ date, metrics: zeroMetrics })),
      sources: [
        {
          sourceId: "codex:codex_session",
          appType: "codex",
          availability: "available",
          reason: null,
          lastSyncCompletedAt: Date.now(),
          lastRecordedAt: null,
        },
      ],
    };
    const ports = createPorts({
      dashboard: vi.fn().mockResolvedValue(dashboard),
    });

    render(
      <FeatureProvider ports={ports}>
        <UsageQuotaPanel enabled />
      </FeatureProvider>,
    );

    expect(await screen.findByTestId("uq-kpi-tokens")).toBeVisible();
    expect(screen.queryByTestId("uq-no-log-empty")).toBeNull();
    expect(screen.getByRole("group", { name: "统计时间范围" })).toBeVisible();
    expect(screen.getByRole("combobox", { name: "软件筛选" })).toBeVisible();
    expect(screen.getByTestId("uq-kpi-tokens")).toHaveTextContent("0 次请求");
    expect(screen.getByTestId("uq-trend-bar-2026-12-12")).toBeVisible();
  });

  it("never collapses acquisition errors or parse failures as empty and avoids pseudo-clickable null bars", async () => {
    const errorMetrics = buildMetrics({
      requests: miss("log_parse_error", "日志文件解析失败"),
      totalTokens: miss("log_parse_error", "日志文件解析失败"),
      inputTokens: miss("log_parse_error", "日志文件解析失败"),
      outputTokens: miss("log_parse_error", "日志文件解析失败"),
      cacheCreationTokens: miss("log_parse_error", "日志文件解析失败"),
      cacheReadTokens: miss("log_parse_error", "日志文件解析失败"),
      cacheHitRate: miss("log_parse_error", "日志文件解析失败"),
      estimatedCostUsd: miss("log_parse_error", "日志文件解析失败"),
    });
    const dashboard: UsageDashboard = {
      summary: errorMetrics,
      trends: DATES.map((date) => ({ date, metrics: errorMetrics })),
      sources: [
        {
          sourceId: "codex:codex_session",
          appType: "codex",
          availability: "unavailable",
          reason: { code: "log_parse_error", message: "日志文件解析失败" },
          lastSyncCompletedAt: Date.now(),
          lastRecordedAt: null,
        },
      ],
    };
    const ports = createPorts({
      dashboard: vi.fn().mockResolvedValue(dashboard),
    });

    render(
      <FeatureProvider ports={ports}>
        <UsageQuotaPanel enabled />
      </FeatureProvider>,
    );

    expect(await screen.findByTestId("uq-kpi-tokens")).toBeVisible();
    expect(screen.queryByTestId("uq-no-log-empty")).toBeNull();
    expect(screen.getByTestId("uq-kpi-tokens")).toHaveTextContent(
      "日志文件解析失败",
    );
    expect(screen.queryByTestId("uq-trend-bar-2026-12-12")).toBeNull();
  });

  it("renders normal 7-day trends and allows switching selected date", async () => {
    const user = userEvent.setup();
    const normalSummary = buildMetrics({
      requests: num(24),
      totalTokens: num(680_000),
      inputTokens: num(214_000),
      outputTokens: num(92_000),
      cacheCreationTokens: num(48_000),
      cacheReadTokens: num(326_000),
      cacheHitRate: num(0.604),
      estimatedCostUsd: num(4.82),
      sourceIds: ["codex:codex_session"],
    });
    const dashboard: UsageDashboard = {
      summary: normalSummary,
      trends: DATES.map((date, idx) => ({
        date,
        metrics: buildMetrics({
          requests: num(idx + 1),
          totalTokens: num((idx + 1) * 10_000),
          inputTokens: num((idx + 1) * 6_000),
          outputTokens: num((idx + 1) * 4_000),
          cacheReadTokens: num((idx + 1) * 2_000),
          cacheCreationTokens: num(0),
          cacheHitRate: num(0.25),
          estimatedCostUsd: num((idx + 1) * 0.5),
          sourceIds: ["codex:codex_session"],
        }),
      })),
      sources: [
        {
          sourceId: "codex:codex_session",
          appType: "codex",
          availability: "available",
          reason: null,
          lastSyncCompletedAt: Date.now(),
          lastRecordedAt: Date.now(),
        },
      ],
    };
    const dayBreakdown = vi.fn().mockResolvedValue({
      date: DATES[2],
      summary: dashboard.trends[2].metrics,
      byApp: [],
      byModel: [],
      topSessions: [],
      sessionCoverageReason: null,
      sources: dashboard.sources,
    });
    const ports = createPorts({
      dashboard: vi.fn().mockResolvedValue(dashboard),
      dayBreakdown,
    });

    render(
      <FeatureProvider ports={ports}>
        <UsageQuotaPanel enabled />
      </FeatureProvider>,
    );

    expect(await screen.findByTestId("uq-kpi-tokens")).toHaveTextContent(
      "680.0K",
    );
    expect(screen.queryByTestId("uq-no-log-empty")).toBeNull();
    const targetBar = screen.getByTestId("uq-trend-bar-2026-12-08");
    await user.click(targetBar);
    expect(targetBar).toHaveAttribute("aria-pressed", "true");
    await waitFor(() =>
      expect(dayBreakdown).toHaveBeenCalledWith(
        expect.objectContaining({ date: "2026-12-08" }),
      ),
    );
  });
});
