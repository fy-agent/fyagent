import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { detectCodingPlanProvider } from "@/domain/configuration/presets/codingPlanProviders";
import { FeatureProvider } from "@/shared/features/provider";
import type {
  QuotaChannel,
  QuotaReading,
  UsageDashboard,
  UsageDayBreakdown,
  UsageMetrics,
} from "@/shared/features/usage-quota";
import {
  formatQuotaItemName,
  formatUsageSourceLabel,
} from "@/shared/features/usage-quota-ui/formatters";
import { SessionUsageStrip } from "@/shared/features/usage-quota-ui/SessionUsageStrip";
import { UsageQuotaDialog } from "@/shared/features/usage-quota-ui/UsageQuotaDialog";
import { UsageQuotaPanel } from "@/shared/features/usage-quota-ui/UsageQuotaPanel";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";

function num(value: number) {
  return { value, reason: null } as const;
}

function miss(code: string, message: string) {
  return { value: null, reason: { code, message } } as const;
}

function makeMetrics(overrides: Partial<UsageMetrics> = {}): UsageMetrics {
  return {
    requests: num(12),
    totalTokens: num(125_000),
    inputTokens: num(25_000),
    outputTokens: num(15_000),
    cacheCreationTokens: num(10_000),
    cacheReadTokens: num(75_000),
    cacheHitRate: num(0.6818),
    estimatedCostUsd: num(1.42),
    sourceIds: ["claude:session_log"],
    ...overrides,
  };
}

function renderWithPorts(
  ports: ReturnType<typeof createBrowserFeaturePorts>,
  ui: ReactNode,
  queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  }),
) {
  return {
    queryClient,
    ...render(
      <QueryClientProvider client={queryClient}>
        <FeatureProvider ports={ports}>{ui}</FeatureProvider>
      </QueryClientProvider>,
    ),
  };
}

afterEach(() => {
  vi.useRealTimers();
});

describe("UsageQuotaPanel & SessionUsageStrip", () => {
  it("switches 1/7/30 day ranges, filters by app/model, and shows loading without stale day mismatch", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    const dashboardMock = vi.fn(
      async ({
        days,
        appType,
        model,
      }: {
        days: 1 | 7 | 30;
        appType?: string | null;
        model?: string | null;
      }): Promise<UsageDashboard> => {
        if (appType === "workbuddy") {
          const reason = {
            code: "no_log_source",
            message: "此客户端尚无可读取的本地用量来源",
          };
          const unavailableMetrics: UsageMetrics = {
            requests: { value: null, reason },
            totalTokens: { value: null, reason },
            inputTokens: { value: null, reason },
            outputTokens: { value: null, reason },
            cacheCreationTokens: { value: null, reason },
            cacheReadTokens: { value: null, reason },
            cacheHitRate: { value: null, reason },
            estimatedCostUsd: { value: null, reason },
            sourceIds: ["workbuddy:local"],
          };
          return {
            summary: unavailableMetrics,
            trends: [{ date: "2026-12-01", metrics: unavailableMetrics }],
            sources: [
              {
                sourceId: "workbuddy:local",
                appType: "workbuddy",
                availability: "unavailable",
                reason,
                lastSyncCompletedAt: null,
                lastRecordedAt: null,
              },
            ],
          };
        }
        return {
          summary: makeMetrics({
            totalTokens: num(
              model
                ? 42_000
                : days === 1
                  ? 50_000
                  : days === 30
                    ? 980_000
                    : 250_000,
            ),
          }),
          trends: [
            {
              date: "2026-11-30",
              metrics: makeMetrics({ totalTokens: num(90_000) }),
            },
            {
              date: "2026-12-01",
              metrics: makeMetrics({ totalTokens: num(160_000) }),
            },
          ],
          sources: [
            {
              sourceId: "claude:session_log",
              appType: "claude",
              availability: "available",
              reason: null,
              lastSyncCompletedAt: Date.now() - 60_000,
              lastRecordedAt: Date.now() - 120_000,
            },
          ],
        };
      },
    );

    let resolveNov30: ((value: UsageDayBreakdown) => void) | null = null;
    const makeDayBreakdown = (date: string): UsageDayBreakdown => ({
      date,
      summary: makeMetrics({
        totalTokens: num(date === "2026-11-30" ? 90_000 : 160_000),
      }),
      byApp: [
        {
          appType: "claude",
          metrics: makeMetrics({ totalTokens: num(100_000) }),
        },
        {
          appType: "codex",
          metrics: makeMetrics({ totalTokens: num(60_000) }),
        },
      ],
      byModel: [
        {
          model: "claude-sonnet-4-6",
          metrics: makeMetrics({ totalTokens: num(100_000) }),
        },
      ],
      topSessions: [
        {
          appType: "claude",
          sessionId: `sess-${date}-alpha`,
          metrics: makeMetrics({ totalTokens: num(88_000) }),
        },
      ],
      sessionCoverageReason: {
        code: "session_ranking_scope",
        message: "仅包含具备会话 ID 的明细记录",
      },
      sources: [],
    });

    const breakdownMock = vi.fn(
      async ({
        date,
      }: {
        date: string;
        appType?: string | null;
        model?: string | null;
      }): Promise<UsageDayBreakdown> => {
        if (date === "2026-11-30" && !resolveNov30) {
          return new Promise<UsageDayBreakdown>((resolve) => {
            resolveNov30 = resolve;
          });
        }
        return makeDayBreakdown(date);
      },
    );

    ports.usageQuota.dashboard = dashboardMock;
    ports.usageQuota.dayBreakdown = breakdownMock;
    ports.usageQuota.listQuotaChannels = vi.fn(async () => []);

    renderWithPorts(ports, <UsageQuotaPanel />);

    // Browser preview disclosure notice is explicitly visible in non-Tauri mode
    expect(screen.getByTestId("uq-browser-preview-notice")).toHaveTextContent(
      "浏览器预览演示数据",
    );

    // Default 7 days loads and automatically selects latest active date (2026-12-01)
    expect(await screen.findByText("250.0K")).toBeVisible();
    await waitFor(() => {
      expect(breakdownMock).toHaveBeenCalledWith({
        date: "2026-12-01",
        appType: null,
        model: null,
      });
    });
    expect(await screen.findByText("sess-2026-12-01-alpha")).toBeVisible();
    expect(screen.getByTestId("uq-session-coverage-reason")).toHaveTextContent(
      "仅包含具备会话 ID 的明细记录",
    );

    // Click earlier day bar -> immediately shows loading, NEVER pairs 2026-12-01 session under 2026-11-30 heading
    await user.click(screen.getByTestId("uq-trend-bar-2026-11-30"));
    expect(await screen.findByTestId("uq-breakdown-loading")).toBeVisible();
    expect(screen.queryByText("sess-2026-12-01-alpha")).toBeNull();

    act(() => {
      resolveNov30?.(makeDayBreakdown("2026-11-30"));
    });
    expect(await screen.findByText("sess-2026-11-30-alpha")).toBeVisible();

    // Switch to 1 day ("今日") and 30 days ("近 30 天")
    await user.click(screen.getByRole("button", { name: "今日" }));
    await waitFor(() => {
      expect(dashboardMock).toHaveBeenCalledWith({
        days: 1,
        appType: null,
        model: null,
      });
    });
    await user.click(screen.getByRole("button", { name: "近 30 天" }));
    await waitFor(() => {
      expect(dashboardMock).toHaveBeenCalledWith({
        days: 30,
        appType: null,
        model: null,
      });
    });

    // Model filter
    const modelInput = screen.getByLabelText("模型筛选");
    await user.type(modelInput, "claude-sonnet-4-6");
    await waitFor(() => {
      expect(dashboardMock).toHaveBeenLastCalledWith({
        days: 30,
        appType: null,
        model: "claude-sonnet-4-6",
      });
    });

    // Unsupported software shows honest no_log_source reason
    await user.selectOptions(screen.getByLabelText("软件筛选"), "workbuddy");
    expect(
      await screen.findByText(/WorkBuddy：此客户端尚无可读取的本地用量来源/),
    ).toBeVisible();
  });

  it("prevents account-switch cross-contamination when panel closes and reopens while an official quota request is in flight", async () => {
    const ports = createBrowserFeaturePorts();
    const sharedQueryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });

    ports.usageQuota.dashboard = vi.fn(async () => ({
      summary: makeMetrics(),
      trends: [{ date: "2026-12-01", metrics: makeMetrics() }],
      sources: [],
    }));
    ports.usageQuota.dayBreakdown = vi.fn(async ({ date }) => ({
      date,
      summary: makeMetrics(),
      byApp: [],
      byModel: [],
      topSessions: [],
      sessionCoverageReason: null,
      sources: [],
    }));
    ports.usageQuota.listQuotaChannels = vi.fn(async () => [
      {
        kind: "officialSubscription" as const,
        appType: "claude",
        providerId: null,
        label: "Claude Code",
      },
    ]);

    let resolveAccountA: ((reading: QuotaReading) => void) | null = null;
    const quotaMock = vi.fn((channel: QuotaChannel): Promise<QuotaReading> => {
      if (quotaMock.mock.calls.length === 1) {
        // Account A: slow in-flight request
        return new Promise<QuotaReading>((resolve) => {
          resolveAccountA = resolve;
        });
      }
      // Account B: fresh request after reopen
      return Promise.resolve({
        channel,
        availability: "available",
        reason: null,
        queriedAt: Date.now(),
        items: [
          {
            name: "five_hour",
            remaining: 95,
            unit: "%",
            resetsAt: null,
          },
        ],
      });
    });
    ports.usageQuota.quota = quotaMock;

    const firstRender = renderWithPorts(
      ports,
      <UsageQuotaPanel enabled />,
      sharedQueryClient,
    );

    // Wait for account A's quota request to start
    await waitFor(() => {
      expect(quotaMock).toHaveBeenCalledTimes(1);
    });

    // Close/unmount panel BEFORE account A resolves (user switches to account B)
    firstRender.unmount();

    // Reopen panel with the SAME shared QueryClient
    renderWithPorts(ports, <UsageQuotaPanel enabled />, sharedQueryClient);

    // Must initiate a brand-new query for account B rather than attaching to A's in-flight promise
    await waitFor(() => {
      expect(quotaMock).toHaveBeenCalledTimes(2);
    });
    const claudeCard = await screen.findByTestId(
      "uq-quota-card-officialSubscription:claude:",
    );
    expect(await within(claudeCard).findByText("95%")).toBeVisible();

    // Even when account A resolves late, it MUST NOT overwrite account B
    act(() => {
      resolveAccountA?.({
        channel: {
          kind: "officialSubscription",
          appType: "claude",
          providerId: null,
        },
        availability: "available",
        reason: null,
        queriedAt: Date.now(),
        items: [
          {
            name: "five_hour",
            remaining: 12,
            unit: "%",
            resetsAt: null,
          },
        ],
      });
    });

    await waitFor(() => {
      expect(within(claudeCard).getByText("95%")).toBeVisible();
    });
    expect(within(claudeCard).queryByText("12%")).toBeNull();
  });

  it("distinguishes exact 0 from null unavailable and never formats null as 0% or $0.00", async () => {
    const ports = createBrowserFeaturePorts();

    const honestZeroAndNull: UsageMetrics = {
      requests: num(0),
      totalTokens: num(0),
      inputTokens: num(0),
      outputTokens: num(0),
      cacheCreationTokens: miss(
        "cache_field_absent",
        "用量记录未完整提供此缓存字段",
      ),
      cacheReadTokens: miss(
        "cache_field_absent",
        "用量记录未完整提供此缓存字段",
      ),
      cacheHitRate: miss(
        "no_cacheable_input",
        "尚无输入 Token 可用于计算命中率",
      ),
      estimatedCostUsd: miss("pricing_unavailable", "缺少可核实的完整计价记录"),
      sourceIds: ["claude:session_log"],
    };

    ports.usageQuota.dashboard = vi.fn(async () => ({
      summary: honestZeroAndNull,
      trends: [{ date: "2026-12-01", metrics: honestZeroAndNull }],
      sources: [
        {
          sourceId: "claude:session_log",
          appType: "claude",
          availability: "available" as const,
          reason: null,
          lastSyncCompletedAt: Date.now() - 30_000,
          lastRecordedAt: null,
        },
      ],
    }));
    ports.usageQuota.dayBreakdown = vi.fn(async ({ date }) => ({
      date,
      summary: honestZeroAndNull,
      byApp: [],
      byModel: [],
      topSessions: [],
      sessionCoverageReason: null,
      sources: [],
    }));
    ports.usageQuota.listQuotaChannels = vi.fn(async () => []);

    renderWithPorts(ports, <UsageQuotaPanel />);

    const tokensCard = await screen.findByTestId("uq-kpi-tokens");
    expect(
      within(tokensCard).getByText("0", { selector: ".fy-uq-kpi-value" }),
    ).toBeVisible();
    expect(within(tokensCard).getByText("0 次请求")).toBeVisible();

    const cacheCard = screen.getByTestId("uq-kpi-cache-hit");
    expect(within(cacheCard).getByText("暂不可查")).toBeVisible();
    expect(
      within(cacheCard).getByText("尚无输入 Token 可用于计算命中率"),
    ).toBeVisible();
    expect(cacheCard.textContent).not.toMatch(/0(\.0)?%/);

    const costCard = screen.getByTestId("uq-kpi-cost");
    expect(within(costCard).getByText("暂不可查")).toBeVisible();
    expect(
      within(costCard).getByText("缺少可核实的完整计价记录"),
    ).toBeVisible();
    expect(costCard.textContent).not.toContain("$0.00");
  });

  it("loads quota channels independently without cross-channel blocking, respects resetsAt: null, exhausted <= 0, and >15m staleness", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    const now = Date.now();

    ports.usageQuota.dashboard = vi.fn(async () => ({
      summary: makeMetrics(),
      trends: [{ date: "2026-12-01", metrics: makeMetrics() }],
      sources: [],
    }));
    ports.usageQuota.dayBreakdown = vi.fn(async ({ date }) => ({
      date,
      summary: makeMetrics(),
      byApp: [],
      byModel: [],
      topSessions: [],
      sessionCoverageReason: null,
      sources: [],
    }));

    const channels: Array<QuotaChannel & { label: string }> = [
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
        kind: "balance",
        appType: "opencode",
        providerId: "prov-balance",
        label: "余额通道",
      },
      {
        kind: "codingPlan",
        appType: "claude",
        providerId: "prov-failing",
        label: "异常通道",
      },
    ];
    ports.usageQuota.listQuotaChannels = vi.fn(async () => channels);

    let balanceQueries = 0;
    const quotaMock = vi.fn(
      async (channel: QuotaChannel): Promise<QuotaReading> => {
        if (channel.providerId === "prov-failing") {
          throw new Error("网络连接超时");
        }
        if (channel.appType === "claude") {
          return {
            channel,
            availability: "available",
            reason: null,
            queriedAt: now - 20 * 60_000, // stale (> 15 min)
            items: [
              {
                name: "weekly_limit",
                remaining: 0,
                unit: "%",
                resetsAt: new Date(now + 3_600_000).toISOString(),
              },
            ],
          };
        }
        if (channel.appType === "codex") {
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
        balanceQueries += 1;
        return {
          channel,
          availability: "available",
          reason: null,
          queriedAt: now - 30_000,
          items: [
            {
              name: "账户余额",
              remaining: balanceQueries === 1 ? 18.5 : 17.25,
              unit: "USD",
              resetsAt: null,
            },
          ],
        };
      },
    );
    ports.usageQuota.quota = quotaMock;

    renderWithPorts(ports, <UsageQuotaPanel />);

    // Claude card: Chinese window label, exhausted 0% -> "已满", stale (>15 min) badge, and reset timestamp present
    const claudeCard = await screen.findByTestId(
      "uq-quota-card-officialSubscription:claude:",
    );
    expect(await within(claudeCard).findByText("每周额度")).toBeVisible();
    expect(
      within(claudeCard).getByTestId("uq-quota-exhausted"),
    ).toHaveTextContent("已满");
    expect(within(claudeCard).getByTestId("uq-quota-stale")).toHaveTextContent(
      "已过期（超过 15 分钟）",
    );
    expect(within(claudeCard).getByTestId("uq-quota-reset")).toBeVisible();

    // Balance card: unaffected by failing sibling, resetsAt: null renders NO reset time, not stale
    const balanceCard = screen.getByTestId(
      "uq-quota-card-balance:opencode:prov-balance",
    );
    expect(await within(balanceCard).findByText("$18.50")).toBeVisible();
    expect(within(balanceCard).queryByTestId("uq-quota-reset")).toBeNull();
    expect(within(balanceCard).queryByText(/重置/)).toBeNull();
    expect(within(balanceCard).queryByTestId("uq-quota-stale")).toBeNull();

    // Failing card shows error honestly without blocking siblings
    const failingCard = screen.getByTestId(
      "uq-quota-card-codingPlan:claude:prov-failing",
    );
    expect(await within(failingCard).findByText("网络连接超时")).toBeVisible();

    // Unavailable card shows explicit reason
    const codexCard = screen.getByTestId(
      "uq-quota-card-officialSubscription:codex:",
    );
    expect(
      await within(codexCard).findByText("该渠道的凭据缺失、过期或不可读取"),
    ).toBeVisible();

    // Refreshing only the balance card updates its reading without re-querying other cards
    const callsBeforeRefresh = quotaMock.mock.calls.length;
    await user.click(
      within(balanceCard).getByRole("button", { name: "刷新 余额通道 额度" }),
    );
    expect(await within(balanceCard).findByText("$17.25")).toBeVisible();
    expect(quotaMock.mock.calls.length).toBe(callsBeforeRefresh + 1);
  });

  it("syncs local logs without waiting on slow external quota channels and reports deferredFiles & partial errors", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    ports.usageQuota.dashboard = vi.fn(async () => ({
      summary: makeMetrics(),
      trends: [{ date: "2026-12-01", metrics: makeMetrics() }],
      sources: [],
    }));
    ports.usageQuota.dayBreakdown = vi.fn(async ({ date }) => ({
      date,
      summary: makeMetrics(),
      byApp: [],
      byModel: [],
      topSessions: [],
      sessionCoverageReason: null,
      sources: [],
    }));
    ports.usageQuota.listQuotaChannels = vi.fn(async () => [
      {
        kind: "officialSubscription" as const,
        appType: "claude",
        providerId: null,
        label: "Claude Code",
      },
    ]);
    // Simulate a slow external quota request that never resolves during sync
    const slowQuotaMock = vi.fn(
      () => new Promise<QuotaReading>(() => undefined),
    );
    ports.usageQuota.quota = slowQuotaMock;
    ports.usageQuota.sync = vi.fn(async () => ({
      imported: 5,
      skipped: 10,
      filesScanned: 4,
      suspectedDuplicates: 0,
      deferredFiles: 2,
      errors: ["gemini: 日志目录不可读"],
    }));

    renderWithPorts(ports, <UsageQuotaPanel />);

    await screen.findByTestId("uq-kpi-tokens");
    expect(slowQuotaMock).toHaveBeenCalledTimes(1);

    // Sync must finish immediately without waiting on slowQuotaMock or triggering a second quota call
    await user.click(screen.getByRole("button", { name: "同步本机日志" }));

    expect(
      await screen.findByText(
        /已同步本机日志（新增 5 条，扫描 4 个文件），有 2 个写入中的日志文件待下次补读，有 1 项来源未能完整读取。/,
      ),
    ).toBeVisible();
    expect(
      screen.getByText(
        "Gemini CLI：无法读取部分本机日志文件，请检查目录访问权限后重试。",
      ),
    ).toBeVisible();
    expect(slowQuotaMock).toHaveBeenCalledTimes(1);
  });

  it("recovers a failed quota channel list when clicking 全部刷新", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    ports.usageQuota.dashboard = vi.fn(async () => ({
      summary: makeMetrics(),
      trends: [{ date: "2026-12-01", metrics: makeMetrics() }],
      sources: [],
    }));
    ports.usageQuota.dayBreakdown = vi.fn(async ({ date }) => ({
      date,
      summary: makeMetrics(),
      byApp: [],
      byModel: [],
      topSessions: [],
      sessionCoverageReason: null,
      sources: [],
    }));

    let listAttempt = 0;
    ports.usageQuota.listQuotaChannels = vi.fn(async () => {
      listAttempt += 1;
      if (listAttempt === 1) {
        throw new Error("读取已配置额度渠道失败");
      }
      return [
        {
          kind: "officialSubscription" as const,
          appType: "claude",
          providerId: null,
          label: "Claude Code",
        },
      ];
    });
    ports.usageQuota.quota = vi.fn(async (channel) => ({
      channel,
      availability: "available" as const,
      reason: null,
      queriedAt: Date.now(),
      items: [
        {
          name: "30_day",
          remaining: 74,
          unit: "%",
          resetsAt: null,
        },
      ],
    }));

    renderWithPorts(ports, <UsageQuotaPanel />);

    expect(await screen.findByText("读取已配置额度渠道失败")).toBeVisible();
    await user.click(screen.getByRole("button", { name: "全部刷新" }));

    const claudeCard = await screen.findByTestId(
      "uq-quota-card-officialSubscription:claude:",
    );
    expect(await within(claudeCard).findByText("30 天窗口")).toBeVisible();
    expect(within(claudeCard).getByText("74%")).toBeVisible();
  });

  it("transitions SessionUsageStrip to stale promptly after crossing the 15-minute threshold", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const baseNow = new Date("2026-12-01T12:00:00Z").getTime();
    vi.setSystemTime(baseNow);

    const ports = createBrowserFeaturePorts();
    ports.usageQuota.session = vi.fn(async () => ({
      metrics: makeMetrics({
        totalTokens: num(48_200),
        inputTokens: num(12_000),
        outputTokens: num(6_200),
        cacheHitRate: miss(
          "cache_field_absent",
          "用量记录未完整提供此缓存字段",
        ),
        estimatedCostUsd: miss(
          "pricing_unavailable",
          "缺少可核实的完整计价记录",
        ),
      }),
      sources: [
        {
          sourceId: "claude:session_log",
          appType: "claude",
          availability: "available" as const,
          reason: null,
          // 14m 58s ago -> fresh right now, stale in 2s
          lastSyncCompletedAt: baseNow - (900_000 - 2_000),
          lastRecordedAt: baseNow - 60_000,
        },
      ],
    }));

    renderWithPorts(
      ports,
      <SessionUsageStrip appType="claude" sessionId="sess-partial" />,
    );

    await act(async () => {
      await vi.advanceTimersByTimeAsync(10);
    });

    const strip = screen.getByTestId("session-usage-strip");
    expect(within(strip).getByText("48.2K")).toBeVisible();
    expect(within(strip).getByTestId("session-usage-io")).toHaveTextContent(
      "12.0K / 6,200",
    );
    expect(within(strip).getByTestId("session-usage-cache")).toHaveTextContent(
      "暂不可查",
    );
    expect(
      within(strip).getByTestId("session-usage-cache").textContent,
    ).not.toMatch(/0(\.0)?%/);
    expect(within(strip).getByTestId("session-usage-cost")).toHaveTextContent(
      "暂不可查",
    );
    expect(
      within(strip).getByTestId("session-usage-cost").textContent,
    ).not.toContain("$0.00");
    expect(within(strip).queryByTestId("session-usage-stale")).toBeNull();

    // Advance 2.1 seconds past exact 15m boundary -> stale badge appears immediately
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2_100);
    });
    expect(within(strip).getByTestId("session-usage-stale")).toHaveTextContent(
      "读数已过期",
    );
  });

  it("maps backend quota window identifiers cleanly to Chinese labels and keeps preview sync idempotent", async () => {
    expect(formatQuotaItemName("weekly_limit")).toBe("每周额度");
    expect(formatQuotaItemName("monthly")).toBe("每月额度");
    expect(formatQuotaItemName("30_day")).toBe("30 天窗口");
    expect(formatQuotaItemName("gemini_pro")).toBe("Gemini Pro 额度");
    expect(formatQuotaItemName("gemini_flash")).toBe("Gemini Flash 额度");
    expect(formatQuotaItemName("gemini_flash_lite")).toBe(
      "Gemini Flash Lite 额度",
    );
    expect(formatQuotaItemName("weekly_limit_amount")).toBe(
      "每周额度（可用金额）",
    );
    expect(formatQuotaItemName("14_day")).toBe("14 天窗口");

    const ports = createBrowserFeaturePorts();
    const first = await ports.usageQuota.sync();
    const second = await ports.usageQuota.sync();
    expect(first.imported).toBeGreaterThan(0);
    expect(second.imported).toBe(0);
  });

  it("opens and closes UsageQuotaDialog cleanly", async () => {
    const user = userEvent.setup();
    const onOpenChange = vi.fn();
    const ports = createBrowserFeaturePorts();

    renderWithPorts(
      ports,
      <UsageQuotaDialog open onOpenChange={onOpenChange} />,
    );

    expect(
      await screen.findByRole("dialog", { name: "Token 用量与套餐额度" }),
    ).toBeVisible();
    await user.click(screen.getByRole("button", { name: "关闭" }));
    expect(onOpenChange).toHaveBeenCalledWith(false);
  });

  it("debounces model filter input, scopes discovered models by appType, and distinguishes session_log vs proxy sources", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    const dashboardMock = vi.fn(
      async ({
        appType,
        model,
      }: {
        days: 1 | 7 | 30;
        appType?: string | null;
        model?: string | null;
      }): Promise<UsageDashboard> => ({
        summary: makeMetrics({
          totalTokens: num(model ? 42_000 : 125_000),
        }),
        trends: [{ date: "2026-12-01", metrics: makeMetrics() }],
        sources:
          appType === "codex"
            ? [
                {
                  sourceId: "codex:codex_session",
                  appType: "codex",
                  availability: "available",
                  reason: null,
                  lastSyncCompletedAt: Date.now() - 60_000,
                  lastRecordedAt: Date.now() - 120_000,
                },
              ]
            : [
                {
                  sourceId: "claude:session_log",
                  appType: "claude",
                  availability: "available",
                  reason: null,
                  lastSyncCompletedAt: Date.now() - 60_000,
                  lastRecordedAt: Date.now() - 120_000,
                },
                {
                  sourceId: "claude:proxy",
                  appType: "claude",
                  availability: "available",
                  reason: null,
                  lastSyncCompletedAt: null,
                  lastRecordedAt: Date.now() - 30_000,
                },
              ],
      }),
    );

    const breakdownMock = vi.fn(
      async ({
        date,
        appType,
      }: {
        date: string;
        appType?: string | null;
        model?: string | null;
      }): Promise<UsageDayBreakdown> => ({
        date,
        summary: makeMetrics(),
        byApp: [],
        byModel:
          appType === "codex"
            ? [
                {
                  model: "gpt-5.4",
                  metrics: makeMetrics({ totalTokens: num(50_000) }),
                },
              ]
            : [
                {
                  model: "claude-sonnet-4-6",
                  metrics: makeMetrics({ totalTokens: num(80_000) }),
                },
              ],
        topSessions: [],
        sessionCoverageReason: null,
        sources: [],
      }),
    );

    ports.usageQuota.dashboard = dashboardMock;
    ports.usageQuota.dayBreakdown = breakdownMock;
    ports.usageQuota.listQuotaChannels = vi.fn(async () => []);

    const { container } = renderWithPorts(ports, <UsageQuotaPanel />);

    // Initial load discovers Claude model in datalist
    await waitFor(() => {
      const options = Array.from(
        container.querySelectorAll("datalist option"),
      ).map((el) => el.getAttribute("value"));
      expect(options).toEqual(["claude-sonnet-4-6"]);
    });

    // Open sources drawer -> distinguishes 本地日志 vs 本地代理
    await user.click(screen.getByRole("button", { name: "来源明细" }));
    const drawer = screen.getByTestId("uq-sources-detail");
    expect(within(drawer).getByText("Claude Code · 本地日志")).toBeVisible();
    expect(within(drawer).getByText("Claude Code · 本地代理")).toBeVisible();
    expect(within(drawer).getByText(/实时记录/)).toBeVisible();
    expect(formatUsageSourceLabel("claude", "claude:daily_rollup")).toBe(
      "Claude Code · 历史归档",
    );

    // Rapid model typing fires only ONE debounced dashboard call instead of per-keystroke calls
    const callsBeforeType = dashboardMock.mock.calls.length;
    const modelInput = screen.getByLabelText("模型筛选");
    await user.type(modelInput, "sonnet");
    await waitFor(() => {
      expect(dashboardMock).toHaveBeenLastCalledWith({
        days: 7,
        appType: null,
        model: "sonnet",
      });
    });
    expect(dashboardMock.mock.calls.length).toBe(callsBeforeType + 1);
    const filteredTokensCard = await screen.findByTestId("uq-kpi-tokens");
    expect(within(filteredTokensCard).getByText("42.0K")).toBeVisible();

    // Clear button resets filter immediately (serving cached unfiltered summary)
    await user.click(screen.getByRole("button", { name: "清除模型筛选" }));
    expect(modelInput).toHaveValue("");
    const unfilteredTokensCard = await screen.findByTestId("uq-kpi-tokens");
    expect(
      await within(unfilteredTokensCard).findByText("125.0K"),
    ).toBeVisible();

    // Switching appType scopes datalist models so Claude models do not leak into Codex
    await user.selectOptions(screen.getByLabelText("软件筛选"), "codex");
    await waitFor(() => {
      const options = Array.from(
        container.querySelectorAll("datalist option"),
      ).map((el) => el.getAttribute("value"));
      expect(options).toEqual(["gpt-5.4"]);
    });

    // Kimi global domain matches Coding Plan detector alongside .com
    expect(detectCodingPlanProvider("https://api.kimi.com/coding/v1")).toBe(
      "kimi",
    );
    expect(detectCodingPlanProvider("https://api.kimi.ai/coding/v1")).toBe(
      "kimi",
    );
  });

  it("redacts raw Windows/macOS paths, SQLite errors, and sync cursor internals across dashboard, breakdown, sync, and quota channels", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    let dashboardFail = true;
    ports.usageQuota.dashboard = vi.fn(async () => {
      if (dashboardFail) {
        throw new Error(
          "sqlite open failed at C:\\Users\\alice\\.gemini\\tmp\\usage.db: EACCES",
        );
      }
      return {
        summary: makeMetrics({ cacheHitRate: num(1.45) }),
        trends: [{ date: "2026-12-01", metrics: makeMetrics() }],
        sources: [
          {
            sourceId: "gemini:session_log",
            appType: "gemini",
            availability: "unavailable" as const,
            reason: {
              code: "io_error",
              message:
                "cannot open /Users/alice/.gemini/tmp/usage.db: permission denied",
            },
            lastSyncCompletedAt: null,
            lastRecordedAt: null,
          },
        ],
      };
    });
    ports.usageQuota.dayBreakdown = vi.fn(async () => {
      throw new Error(
        "rusqlite query failed on /Users/alice/.fyagent/fyagent.db: database is locked",
      );
    });

    let syncAttempt = 0;
    ports.usageQuota.sync = vi.fn(async () => {
      syncAttempt += 1;
      if (syncAttempt === 1) {
        throw new Error(
          "预取同步游标失败: unable to open database file C:\\Users\\alice\\.fyagent\\fyagent.db",
        );
      }
      return {
        imported: 1,
        skipped: 0,
        filesScanned: 2,
        suspectedDuplicates: 0,
        deferredFiles: 0,
        errors: [
          "预取同步游标失败: database is locked at /Users/alice/.fyagent/fyagent.db",
          "codex 同步失败: 无法打开文件: C:\\Users\\alice\\.codex\\sessions\\01.jsonl (os error 13)",
        ],
      };
    });

    ports.usageQuota.listQuotaChannels = vi.fn(async () => [
      {
        kind: "officialSubscription" as const,
        appType: "claude",
        providerId: null,
        label: "Claude Code",
      },
    ]);
    ports.usageQuota.quota = vi.fn(async () => {
      throw new Error(
        "credential file unreadable at /Users/alice/.claude/.credentials.json: EACCES",
      );
    });

    renderWithPorts(ports, <UsageQuotaPanel />);

    expect(
      await screen.findByText(
        "无法读取本机用量记录，请检查本地数据访问权限后重试。",
      ),
    ).toBeVisible();

    const claudeCard = await screen.findByTestId(
      "uq-quota-card-officialSubscription:claude:",
    );
    expect(
      await within(claudeCard).findByText(
        "无法读取该渠道凭据或额度，请检查账号授权状态后重试。",
      ),
    ).toBeVisible();

    // First sync throws cursor + path error -> redacted
    await user.click(screen.getByRole("button", { name: "同步本机日志" }));
    expect(
      await screen.findByText("本机用量索引暂不可用，请稍后重新同步。"),
    ).toBeVisible();

    // Second sync succeeds with partial result.errors + dashboard loads with clamped progressbar
    dashboardFail = false;
    await user.click(screen.getByRole("button", { name: "同步本机日志" }));
    expect(
      await screen.findByText(/Codex：无法读取部分本机日志文件/),
    ).toBeVisible();

    // Cache hit rate > 100% clamps aria-valuenow strictly to [0, 100]
    const cacheMeter = await screen.findByRole("progressbar", {
      name: "输入缓存命中率",
    });
    expect(cacheMeter).toHaveAttribute("aria-valuenow", "100");

    // Breakdown SQLite error is also redacted
    expect(
      await screen.findByText("读取当日用量明细失败，请稍后重试。"),
    ).toBeVisible();

    // Expand sources drawer and verify source reason path is redacted too
    await user.click(screen.getByRole("button", { name: "来源明细" }));
    expect(screen.getByTestId("uq-sources-detail")).toBeVisible();

    const fullDomText = document.body.textContent ?? "";
    expect(fullDomText).not.toContain("C:\\Users\\alice");
    expect(fullDomText).not.toContain("/Users/alice");
    expect(fullDomText).not.toContain("usage.db");
    expect(fullDomText).not.toContain("fyagent.db");
    expect(fullDomText).not.toContain(".credentials.json");
    expect(fullDomText).not.toContain("EACCES");
    expect(fullDomText).not.toContain("游标");
  });

  it("disables 全部刷新 while channel quota queries are in flight, syncs child card freshness clock, and handles backward system clock jumps", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const t0 = new Date("2026-12-10T12:00:00Z").getTime();
    vi.setSystemTime(t0);

    const ports = createBrowserFeaturePorts();
    ports.usageQuota.dashboard = vi.fn(async () => ({
      summary: makeMetrics({ cacheHitRate: num(-0.25) }),
      trends: [{ date: "2026-12-10", metrics: makeMetrics() }],
      sources: [
        {
          sourceId: "claude:session_log",
          appType: "claude",
          availability: "available" as const,
          reason: null,
          lastSyncCompletedAt: Date.now() - 30_000,
          lastRecordedAt: Date.now() - 30_000,
        },
      ],
    }));
    ports.usageQuota.dayBreakdown = vi.fn(async ({ date }) => ({
      date,
      summary: makeMetrics(),
      byApp: [],
      byModel: [],
      topSessions: [],
      sessionCoverageReason: null,
      sources: [],
    }));
    ports.usageQuota.listQuotaChannels = vi.fn(async () => [
      {
        kind: "officialSubscription" as const,
        appType: "claude",
        providerId: null,
        label: "Claude Code",
      },
    ]);

    let resolveQuota!: (reading: QuotaReading) => void;
    const quotaMock = vi.fn(
      () =>
        new Promise<QuotaReading>((resolve) => {
          resolveQuota = resolve;
        }),
    );
    ports.usageQuota.quota = quotaMock;

    renderWithPorts(ports, <UsageQuotaPanel />);

    // Wait for listQuotaChannels to settle while channel quota HTTP request is still in flight
    await waitFor(() => expect(quotaMock).toHaveBeenCalledTimes(1));
    const refreshAllBtn = screen.getByRole("button", { name: "全部刷新" });
    expect(refreshAllBtn).toBeDisabled();

    // Negative cacheHitRate clamps aria-valuenow to 0
    const cacheMeter = await screen.findByRole("progressbar", {
      name: "输入缓存命中率",
    });
    expect(cacheMeter).toHaveAttribute("aria-valuenow", "0");

    // Rapid clicks while channel fetch is active cannot trigger overlapping HTTP storms
    fireEvent.click(refreshAllBtn);
    fireEvent.click(refreshAllBtn);
    expect(quotaMock).toHaveBeenCalledTimes(1);

    // Complete first channel fetch
    await act(async () => {
      resolveQuota({
        channel: {
          kind: "officialSubscription",
          appType: "claude",
          providerId: null,
        },
        availability: "available",
        reason: null,
        queriedAt: Date.now(),
        items: [
          { name: "five_hour", remaining: 80, unit: "%", resetsAt: null },
        ],
      });
    });

    await waitFor(() => expect(refreshAllBtn).toBeEnabled());

    // Simulate a 1-hour backward system clock jump -> reading must NOT get stuck or falsely age
    const rolledBack = t0 - 3_600_000;
    vi.setSystemTime(rolledBack);
    act(() => {
      window.dispatchEvent(new Event("focus"));
    });

    // Trigger 全部刷新 with synchronous double-click: only ONE fresh channel query starts
    fireEvent.click(refreshAllBtn);
    fireEvent.click(refreshAllBtn);
    await waitFor(() => expect(quotaMock).toHaveBeenCalledTimes(2));

    await act(async () => {
      resolveQuota({
        channel: {
          kind: "officialSubscription",
          appType: "claude",
          providerId: null,
        },
        availability: "available",
        reason: null,
        queriedAt: Date.now(),
        items: [
          { name: "five_hour", remaining: 79, unit: "%", resetsAt: null },
        ],
      });
    });

    const claudeCard = await screen.findByTestId(
      "uq-quota-card-officialSubscription:claude:",
    );
    expect(await within(claudeCard).findByText("79%")).toBeVisible();
    expect(within(claudeCard).queryByTestId("uq-quota-stale")).toBeNull();

    // Advancing 15m + 2s after the rolled-back clock cleanly transitions to stale
    await act(async () => {
      await vi.advanceTimersByTimeAsync(902_000);
    });
    expect(within(claudeCard).getByTestId("uq-quota-stale")).toBeVisible();
  });

  it("blocks mixed-language SQLite, Bearer token, credential file, and IP diagnostics in text, title, aria-label, and SessionUsageStrip", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    ports.usageQuota.dashboard = vi.fn(async () => ({
      summary: makeMetrics({
        totalTokens: miss(
          "unknown_err",
          "读取失败：no such table: usage_events",
        ),
        cacheHitRate: miss("unknown_err", "查询失败：token=abc123"),
        estimatedCostUsd: miss(
          "unknown_err",
          "认证失败: Bearer sk-proj-secret",
        ),
      }),
      trends: [
        {
          date: "2026-12-10",
          metrics: makeMetrics({
            totalTokens: miss(
              "unknown_err",
              "读取失败：no such table: usage_events",
            ),
            estimatedCostUsd: num(1.25),
          }),
        },
        {
          date: "2026-12-11",
          metrics: makeMetrics({
            totalTokens: num(10_000),
            estimatedCostUsd: num(0.5),
          }),
        },
      ],
      sources: [
        {
          sourceId: "claude:session_log",
          appType: "claude",
          availability: "unavailable" as const,
          reason: {
            code: "unknown_err",
            message: "无法读取 .credentials.json",
          },
          lastSyncCompletedAt: null,
          lastRecordedAt: null,
        },
      ],
    }));
    ports.usageQuota.dayBreakdown = vi.fn(async ({ date }) => ({
      date,
      summary: makeMetrics({
        cacheHitRate: miss("unknown_err", "查询失败：token=abc123"),
      }),
      byApp: [],
      byModel: [],
      topSessions: [],
      sessionCoverageReason: {
        code: "unknown_err",
        message: "连接 192.168.1.10:8080 失败",
      },
      sources: [],
    }));
    ports.usageQuota.listQuotaChannels = vi.fn(async () => [
      {
        kind: "officialSubscription" as const,
        appType: "claude",
        providerId: null,
        label: "Claude Code",
      },
      {
        kind: "codingPlan" as const,
        appType: "codex",
        providerId: "prov-unknown",
        label: "Codex Plan",
      },
    ]);
    ports.usageQuota.quota = vi.fn(async (channel) => {
      if (channel.appType === "claude") {
        return {
          channel,
          availability: "unavailable" as const,
          reason: {
            code: "unknown_err",
            message: "连接 192.168.1.10:8080 失败",
          },
          queriedAt: Date.now(),
          items: [],
        };
      }
      return {
        channel,
        availability: "unavailable" as const,
        reason: {
          code: "unmapped_code",
          message: "内部诊断详情 xyz-999",
        },
        queriedAt: Date.now(),
        items: [],
      };
    });
    ports.usageQuota.session = vi.fn(async () => ({
      metrics: makeMetrics({
        totalTokens: miss(
          "unknown_err",
          "读取失败：no such table: usage_events",
        ),
        inputTokens: num(100),
        outputTokens: num(50),
        cacheHitRate: miss("unknown_err", "查询失败：token=abc123"),
        estimatedCostUsd: miss(
          "unknown_err",
          "认证失败: Bearer sk-proj-secret",
        ),
      }),
      sources: [],
    }));

    const { container } = renderWithPorts(
      ports,
      <>
        <UsageQuotaPanel />
        <SessionUsageStrip appType="claude" sessionId="sess-leak-check" />
      </>,
    );

    await screen.findByTestId("uq-kpi-tokens");
    await screen.findByTestId("uq-session-coverage-reason");
    const sessionStrip = await screen.findByTestId("session-usage-strip");
    expect(await within(sessionStrip).findByText("100 / 50")).toBeVisible();
    await user.click(screen.getByRole("button", { name: "来源明细" }));

    // Quota card with unknown reason uses quota fallback, never dashboard fallback
    const codexCard = await screen.findByTestId(
      "uq-quota-card-codingPlan:codex:prov-unknown",
    );
    expect(
      await within(codexCard).findByText("该渠道暂未返回可读取的额度数据"),
    ).toBeVisible();
    expect(codexCard.textContent).not.toContain("读取本机用量数据失败");

    // Inspect visible text AND all title / aria-label attributes across the entire DOM
    const allAttrsAndText = [
      container.textContent ?? "",
      ...Array.from(container.querySelectorAll("[title]")).map(
        (el) => el.getAttribute("title") ?? "",
      ),
      ...Array.from(container.querySelectorAll("[aria-label]")).map(
        (el) => el.getAttribute("aria-label") ?? "",
      ),
    ].join("\n");

    for (const leaked of [
      "no such table",
      "usage_events",
      "token=abc123",
      "sk-proj-secret",
      ".credentials.json",
      "192.168.1.10:8080",
      "xyz-999",
    ]) {
      expect(allAttrsAndText).not.toContain(leaked);
    }
  });

  it("renders unavailable without invalid aria-valuenow or scaleX(NaN) when cacheHitRate or quota percentage is NaN", async () => {
    const ports = createBrowserFeaturePorts();

    ports.usageQuota.dashboard = vi.fn(async () => ({
      summary: makeMetrics({ cacheHitRate: num(Number.NaN) }),
      trends: [{ date: "2026-12-10", metrics: makeMetrics() }],
      sources: [],
    }));
    ports.usageQuota.dayBreakdown = vi.fn(async ({ date }) => ({
      date,
      summary: makeMetrics(),
      byApp: [],
      byModel: [],
      topSessions: [],
      sessionCoverageReason: null,
      sources: [],
    }));
    ports.usageQuota.listQuotaChannels = vi.fn(async () => [
      {
        kind: "officialSubscription" as const,
        appType: "claude",
        providerId: null,
        label: "Claude Code",
      },
    ]);
    ports.usageQuota.quota = vi.fn(async (channel) => ({
      channel,
      availability: "available" as const,
      reason: null,
      queriedAt: Date.now(),
      items: [
        { name: "five_hour", remaining: Number.NaN, unit: "%", resetsAt: null },
      ],
    }));

    const { container } = renderWithPorts(ports, <UsageQuotaPanel />);

    const cacheCard = await screen.findByTestId("uq-kpi-cache-hit");
    expect(within(cacheCard).getByText("暂不可查")).toBeVisible();
    expect(within(cacheCard).queryByRole("progressbar")).toBeNull();

    const claudeCard = await screen.findByTestId(
      "uq-quota-card-officialSubscription:claude:",
    );
    expect(await within(claudeCard).findByText("暂不可查")).toBeVisible();
    expect(within(claudeCard).queryByRole("progressbar")).toBeNull();

    expect(container.innerHTML).not.toContain("NaN");
  });

  it("self-rearms useFreshnessClock after a backward clock jump on an existing reading without refresh or focus events", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const t0 = new Date("2026-12-10T12:00:00Z").getTime();
    vi.setSystemTime(t0);

    const ports = createBrowserFeaturePorts();
    ports.usageQuota.dashboard = vi.fn(async () => ({
      summary: makeMetrics(),
      trends: [{ date: "2026-12-10", metrics: makeMetrics() }],
      sources: [],
    }));
    ports.usageQuota.dayBreakdown = vi.fn(async ({ date }) => ({
      date,
      summary: makeMetrics(),
      byApp: [],
      byModel: [],
      topSessions: [],
      sessionCoverageReason: null,
      sources: [],
    }));
    ports.usageQuota.listQuotaChannels = vi.fn(async () => [
      {
        kind: "officialSubscription" as const,
        appType: "claude",
        providerId: null,
        label: "Claude Code",
      },
    ]);
    ports.usageQuota.quota = vi.fn(async (channel) => ({
      channel,
      availability: "available" as const,
      reason: null,
      queriedAt: t0,
      items: [{ name: "five_hour", remaining: 88, unit: "%", resetsAt: null }],
    }));

    renderWithPorts(ports, <UsageQuotaPanel />);
    const claudeCard = await screen.findByTestId(
      "uq-quota-card-officialSubscription:claude:",
    );
    expect(await within(claudeCard).findByText("88%")).toBeVisible();
    expect(within(claudeCard).queryByTestId("uq-quota-stale")).toBeNull();

    // Advance 5 minutes (12:05), then roll system clock backward 1 hour to 11:05 WITHOUT clicking refresh or firing focus
    await act(async () => {
      await vi.advanceTimersByTimeAsync(5 * 60_000);
    });
    vi.setSystemTime(t0 - 55 * 60_000); // 11:05:00

    // Original 15m timer fires early at wall time 11:15:01 -> stays fresh AND self-rearms for 12:15:00!
    await act(async () => {
      await vi.advanceTimersByTimeAsync(10 * 60_000 + 1_000);
    });
    expect(within(claudeCard).queryByTestId("uq-quota-stale")).toBeNull();

    // Advance 59 minutes to 12:14:01 -> still fresh
    await act(async () => {
      await vi.advanceTimersByTimeAsync(59 * 60_000);
    });
    expect(within(claudeCard).queryByTestId("uq-quota-stale")).toBeNull();

    // Advance 61 seconds to 12:15:02 -> re-armed timer fires and marks the existing reading stale!
    await act(async () => {
      await vi.advanceTimersByTimeAsync(61_000);
    });
    expect(within(claudeCard).getByTestId("uq-quota-stale")).toBeVisible();
  });

  it("keeps existing channel cards mounted and keeps 全部刷新 disabled until in-flight native quota() settles even if listQuotaChannels refetch fails", async () => {
    const ports = createBrowserFeaturePorts();

    ports.usageQuota.dashboard = vi.fn(async () => ({
      summary: makeMetrics(),
      trends: [{ date: "2026-12-10", metrics: makeMetrics() }],
      sources: [],
    }));
    ports.usageQuota.dayBreakdown = vi.fn(async ({ date }) => ({
      date,
      summary: makeMetrics(),
      byApp: [],
      byModel: [],
      topSessions: [],
      sessionCoverageReason: null,
      sources: [],
    }));

    let listAttempt = 0;
    ports.usageQuota.listQuotaChannels = vi.fn(async () => {
      listAttempt += 1;
      if (listAttempt === 2) {
        throw new Error("网络连接超时");
      }
      return [
        {
          kind: "officialSubscription" as const,
          appType: "claude",
          providerId: null,
          label: "Claude Code",
        },
      ];
    });

    let resolveSecondQuota!: (reading: QuotaReading) => void;
    const quotaMock = vi.fn((channel: QuotaChannel) => {
      if (quotaMock.mock.calls.length === 1) {
        return Promise.resolve({
          channel,
          availability: "available" as const,
          reason: null,
          queriedAt: Date.now(),
          items: [
            { name: "five_hour", remaining: 82, unit: "%", resetsAt: null },
          ],
        });
      }
      return new Promise<QuotaReading>((resolve) => {
        resolveSecondQuota = resolve;
      });
    });
    ports.usageQuota.quota = quotaMock;

    renderWithPorts(ports, <UsageQuotaPanel />);

    const claudeCard = await screen.findByTestId(
      "uq-quota-card-officialSubscription:claude:",
    );
    expect(await within(claudeCard).findByText("82%")).toBeVisible();
    const refreshAllBtn = screen.getByRole("button", { name: "全部刷新" });
    await waitFor(() => expect(refreshAllBtn).toBeEnabled());

    // Click 全部刷新: listQuotaChannels fails quickly while the 2nd native quota() stays in flight
    fireEvent.click(refreshAllBtn);
    await waitFor(() => expect(quotaMock).toHaveBeenCalledTimes(2));

    // Background list error banner is shown while existing card stays mounted & 全部刷新 remains disabled
    expect(await screen.findByText("网络连接超时")).toBeVisible();
    expect(
      screen.getByTestId("uq-quota-card-officialSubscription:claude:"),
    ).toBeVisible();
    expect(refreshAllBtn).toBeDisabled();

    // Extra click while native quota() is still pending cannot start a 3rd overlapping call
    fireEvent.click(refreshAllBtn);
    expect(quotaMock).toHaveBeenCalledTimes(2);

    // Once native quota() settles, 全部刷新 re-enables cleanly
    await act(async () => {
      resolveSecondQuota({
        channel: {
          kind: "officialSubscription",
          appType: "claude",
          providerId: null,
        },
        availability: "available",
        reason: null,
        queriedAt: Date.now(),
        items: [
          { name: "five_hour", remaining: 80, unit: "%", resetsAt: null },
        ],
      });
    });
    await waitFor(() => expect(refreshAllBtn).toBeEnabled());
    expect(await within(claudeCard).findByText("80%")).toBeVisible();
  });
});
