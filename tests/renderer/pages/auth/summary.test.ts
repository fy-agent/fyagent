import { describe, expect, it } from "vitest";
import {
  connectionPhaseCopy,
  requestModeLabel,
} from "@/pages/auth/presentation";
import {
  connectionPresentation,
  summarizeAuthOverview,
  summarizeConnections,
} from "@/pages/auth/summary";
import {
  parseManagedAuthOverview,
  type ManagedAuthConnectionSummary,
  type ManagedAuthOverview,
} from "@/shared/features/managed-auth";
import { managedAuthOverviewFixture } from "../../fixtures/managedAuth";

function parsedFixtureOverview(overview: ManagedAuthOverview) {
  overview.accounts = overview.accounts.map((account) => ({
    ...account,
    connectedConsumerCount: new Set(
      overview.connections
        .filter((connection) => connection.accountId === account.accountId)
        .map((connection) => connection.consumer),
    ).size,
  }));
  return parseManagedAuthOverview(overview);
}

function fixtureSummary(connections: ManagedAuthConnectionSummary[]) {
  const overview = managedAuthOverviewFixture();
  overview.connections = connections.map((connection, index) => ({
    ...connection,
    connectionId: `mc1:${(index + 1).toString(16).padStart(32, "0")}`,
  }));
  return summarizeConnections(parsedFixtureOverview(overview).connections);
}
describe("managed auth summaries", () => {
  it("keeps empty accounts and disconnected positions distinct", () => {
    const overview = managedAuthOverviewFixture();
    overview.accounts = [];
    overview.connections = overview.connections.map((item) => ({
      ...item,
      accountId: null,
      authStatus: "disconnected",
      requestMode: "none",
      requestProviderLabel: null,
    }));
    const summary = summarizeAuthOverview(parsedFixtureOverview(overview));
    expect(summary.label).toBe("尚未保存账号");
    expect(summary.connections.visibleConsumers).toEqual([
      "codex",
      "grokbuild",
      "opencode",
    ]);
    expect(summary.connections.countsLabel).toBe("3 个软件 · 0 个已连接");
    expect(summary.connections.tone).toBe("neutral");
  });

  it("uses the same partial status with explicit remaining states", () => {
    const [connected, disconnected] = managedAuthOverviewFixture().connections;
    const result = fixtureSummary([
      connected,
      { ...disconnected, accountId: null, authStatus: "disconnected" },
    ]);
    expect(result).toMatchObject({
      total: 2,
      connected: 1,
      label: "部分连接 1/2",
      summary: "部分连接 1/2 · 未连接",
      tone: "neutral",
    });
  });

  it("never counts saved credentials or pending pickup as connected", () => {
    const [connection] = managedAuthOverviewFixture().connections;
    const saved = {
      ...connection,
      reasonCodes: ["native_projection_unavailable" as const],
    };
    expect(fixtureSummary([saved])).toMatchObject({
      connected: 0,
      label: "账号已保存",
      summary: "账号已保存",
      tone: "warning",
    });
    expect(
      fixtureSummary([{ ...connection, authStatus: "disconnected" }]),
    ).toMatchObject({ connected: 0, label: "账号已保存" });
    expect(
      fixtureSummary([
        { ...connection, authStatus: "pending_restart", pendingRestart: true },
      ]),
    ).toMatchObject({ connected: 0, label: "等待重启" });
  });

  it.each([
    "checking",
    "requires_reauth",
    "pending_restart",
    "unavailable",
  ] as const)("retains %s alongside a connected position", (authStatus) => {
    const [connection] = managedAuthOverviewFixture().connections;
    const pending = {
      ...connection,
      authStatus,
      pendingRestart: authStatus === "pending_restart",
    };
    const result = fixtureSummary([connection, pending]);
    expect(result.label).toBe("部分连接 1/2");
    expect(result.summary).toContain(connectionPresentation(pending).label);
    expect(result.connected).toBe(1);
    expect(result.tone).toBe(authStatus === "checking" ? "neutral" : "warning");
  });

  it("does not infer managed binding from native login or request source", () => {
    const [connection] = managedAuthOverviewFixture().connections;
    const nativeOnly = {
      ...connection,
      accountId: null,
      authStatus: "disconnected" as const,
      officialSessionPreserved: true,
      requestMode: "third_party_api" as const,
    };
    expect(fixtureSummary([nativeOnly])).toMatchObject({
      connected: 0,
      label: "未连接",
    });
    expect(nativeOnly.officialSessionPreserved).toBe(true);
    expect(nativeOnly.requestMode).toBe("third_party_api");
    expect(
      fixtureSummary([
        {
          ...nativeOnly,
          authStatus: "unavailable",
          requestMode: "unknown",
          requestProviderLabel: null,
        },
      ]),
    ).toMatchObject({ connected: 0, label: "状态不可用" });
  });
  it("does not turn saved ready accounts into connected positions", () => {
    const overview = managedAuthOverviewFixture();
    overview.connections = overview.connections.map((item) => ({
      ...item,
      accountId: null,
      authStatus: "disconnected",
    }));
    expect(
      summarizeAuthOverview(parsedFixtureOverview(overview)),
    ).toMatchObject({
      label: "未连接",
      connections: { connected: 0, total: 4, label: "未连接" },
    });
  });

  it("keeps all-connected and no-position groups explicit", () => {
    expect(
      fixtureSummary([managedAuthOverviewFixture().connections[0]]),
    ).toMatchObject({
      connected: 1,
      total: 1,
      label: "已连接",
      tone: "accent",
    });
    expect(
      fixtureSummary(managedAuthOverviewFixture().connections),
    ).toMatchObject({
      connected: 4,
      total: 4,
      label: "已连接 4/4",
      tone: "accent",
    });
    expect(fixtureSummary([])).toMatchObject({
      connected: 0,
      total: 0,
      label: "暂时没有可管理的连接",
      tone: "neutral",
    });
  });

  it("retains unreadable request source without changing connection authority", () => {
    const overview = managedAuthOverviewFixture();
    overview.connections[0] = {
      ...overview.connections[0],
      requestMode: "unknown",
      requestProviderLabel: null,
    };
    expect(
      summarizeAuthOverview(parsedFixtureOverview(overview)),
    ).toMatchObject({
      label: "模型来源待确认",
      connections: { connected: 4 },
      needsAttention: true,
    });
  });

  it("shows only the saved state for a saved proxy and an unreadable unbound slot", () => {
    const overview = managedAuthOverviewFixture();
    overview.accounts = overview.accounts.slice(0, 1);
    overview.connections = overview.connections
      .slice(0, 2)
      .map((connection) => ({
        ...connection,
        accountId:
          connection.consumer === "fyagent_proxy" ? connection.accountId : null,
        authStatus: "disconnected",
        requestMode:
          connection.consumer === "fyagent_proxy" ? "none" : "unknown",
        requestProviderLabel: null,
      }));
    expect(
      summarizeAuthOverview(parsedFixtureOverview(overview)),
    ).toMatchObject({
      label: "账号已保存",
      connections: { connected: 0, total: 2 },
      needsAttention: true,
    });
  });

  it("prioritizes reauthentication over other account, connection, and source states", () => {
    const overview = managedAuthOverviewFixture();
    overview.accounts[0].health = "unavailable";
    overview.accounts[1].health = "requires_reauth";
    overview.connections[0] = {
      ...overview.connections[0],
      authStatus: "pending_restart",
      pendingRestart: true,
      requestMode: "unknown",
      requestProviderLabel: null,
    };
    expect(
      summarizeAuthOverview(parsedFixtureOverview(overview)),
    ).toMatchObject({
      label: "需要重新登录",
      connections: { connected: 3 },
      needsAttention: true,
    });
  });

  it("AC-4: reports Grok Build with accountId=null and native_projection_unavailable as 未连接 instead of 账号已登录", () => {
    const overview = managedAuthOverviewFixture();
    overview.accounts = [];
    const grok = {
      ...overview.connections.find((item) => item.consumer === "grokbuild")!,
      accountId: null,
      authStatus: "disconnected" as const,
      requestMode: "unknown" as const,
      requestProviderLabel: null,
      reasonCodes: ["native_projection_unavailable" as const],
    };

    expect(connectionPresentation(grok)).toEqual({
      label: "未连接",
      tone: "neutral",
    });
    const phase = connectionPhaseCopy(grok);
    expect(phase.title).toBe("未连接");
    expect(phase.title).not.toContain("账号已登录");
    expect(phase.next).toContain("请在 Grok Build 应用内完成官方登录");
    expect(phase.next).not.toContain("当前账号仅保存在 FyAgent 中");
  });

  it("AC-5: hides idle FyAgent Local Proxy from deduplicated software count and normalizes lowercase provider labels", () => {
    const overview = managedAuthOverviewFixture();
    overview.accounts = [];
    overview.connections = overview.connections.map((item) => ({
      ...item,
      accountId: null,
      authStatus: "disconnected",
      requestMode: "none",
      requestProviderLabel: null,
      reasonCodes: [],
    }));
    // Add a second OpenCode slot to prove denominator deduplicates visible software rows
    overview.connections.push({
      ...overview.connections.find((item) => item.consumer === "opencode")!,
      connectionId: `mc1:${"9".repeat(32)}`,
      provider: "openai",
    });
    const summary = summarizeAuthOverview(parsedFixtureOverview(overview));
    expect(summary.connections.total).toBe(3);
    expect(summary.connections.connected).toBe(0);

    expect(requestModeLabel("official_subscription", "openai")).toBe("OpenAI");
    expect(requestModeLabel("provider_connections", "xai")).toBe("xAI");
    expect(requestModeLabel("provider_connections", "github_copilot")).toBe(
      "GitHub Copilot",
    );
  });

  it("AC-4: evaluates account health independently on saved native_projection_unavailable connections", () => {
    const overview = managedAuthOverviewFixture();
    const grok = {
      ...overview.connections.find((item) => item.consumer === "grokbuild")!,
      reasonCodes: ["native_projection_unavailable" as const],
    };
    const readyAccount = overview.accounts.find(
      (account) => account.accountId === grok.accountId,
    )!;
    expect(connectionPresentation(grok, readyAccount)).toEqual({
      label: "账号已保存",
      tone: "warning",
    });
    expect(connectionPhaseCopy(grok, readyAccount).title).toBe(
      "已保存账号，暂不支持自动同步",
    );

    const reauthAccount = {
      ...readyAccount,
      health: "requires_reauth" as const,
    };
    expect(connectionPresentation(grok, reauthAccount)).toEqual({
      label: "需要重新登录",
      tone: "warning",
    });
    expect(connectionPhaseCopy(grok, reauthAccount).title).toBe("需要重新登录");
  });

  it("AC-5: shows FyAgent Local Proxy when enabled, bound, or abnormal", () => {
    const base = managedAuthOverviewFixture();
    base.accounts = [];
    base.connections = base.connections.map((item) => ({
      ...item,
      accountId: null,
      authStatus: "disconnected",
      requestMode: "none",
      requestProviderLabel: null,
      reasonCodes: [],
    }));
    const abnormalProxy = structuredClone(base);
    const proxy = abnormalProxy.connections.find(
      (item) => item.consumer === "fyagent_proxy",
    )!;
    proxy.reasonCodes = ["connection_unavailable"];
    const summary = summarizeAuthOverview(parsedFixtureOverview(abnormalProxy));
    expect(summary.connections.visibleConsumers).toContain("fyagent_proxy");
    expect(summary.connections.total).toBe(4);
  });

  it("does not raise 模型来源待确认 warning for disconnected gated Grok Build once accounts exist", () => {
    const overview = managedAuthOverviewFixture();
    overview.accounts = [overview.accounts[0]];
    overview.connections = overview.connections.map((item) => {
      if (item.consumer === "codex") {
        return {
          ...item,
          accountId: overview.accounts[0].accountId,
          authStatus: "connected",
          requestMode: "official_subscription",
        };
      }
      if (item.consumer === "grokbuild") {
        return {
          ...item,
          accountId: null,
          authStatus: "disconnected",
          requestMode: "unknown",
          requestProviderLabel: null,
          reasonCodes: ["native_projection_unavailable"],
        };
      }
      return {
        ...item,
        accountId: null,
        authStatus: "disconnected",
        requestMode:
          item.consumer === "opencode" ? "provider_connections" : "none",
        requestProviderLabel: null,
        reasonCodes: [],
      };
    });

    const summary = summarizeAuthOverview(parsedFixtureOverview(overview));
    expect(summary.label).toBe("部分连接 1/3");
    expect(summary.needsAttention).toBe(false);
  });
});
