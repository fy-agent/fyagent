import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router-dom";
import { describe, expect, it, vi } from "vitest";

import { AuthPage } from "@/pages/auth/Page";
import type { FeaturePorts } from "@/shared/features/ports";
import { FeatureProvider } from "@/shared/features/provider";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { TooltipProvider } from "@/shared/ui/primitives";
import {
  CODEX_CONNECTION_ID,
  OPENAI_ACCOUNT_ID,
  accountQuotaFixture,
  deviceLoginSessionFixture,
  managedAuthOverviewFixture,
  mutationResultFixture,
  removalPreviewFixture,
  connectionPreviewFixture,
} from "../../fixtures/managedAuth";

function createPorts(
  overrides: Partial<FeaturePorts["managedAuth"]> = {},
): FeaturePorts {
  const ports = createBrowserFeaturePorts();
  ports.managedAuth = {
    getOverview: vi.fn(async () => managedAuthOverviewFixture()),
    getAccountQuota: vi.fn(async (accountId) => accountQuotaFixture(accountId)),
    startLogin: vi.fn(async () => deviceLoginSessionFixture()),
    getLoginSession: vi.fn(async () => deviceLoginSessionFixture()),
    cancelLogin: vi.fn(async () =>
      deviceLoginSessionFixture({ stage: "cancelled", terminal: true }),
    ),
    reopenLogin: vi.fn(async () => deviceLoginSessionFixture()),
    confirmLogin: vi.fn(),
    switchLoginMethod: vi.fn(async () => deviceLoginSessionFixture()),
    setDefaultAccount: vi.fn(async () => mutationResultFixture()),
    previewAccountRemoval: vi.fn(async () => removalPreviewFixture()),
    removeAccount: vi.fn(async () => mutationResultFixture()),
    applyConnectionAction: vi.fn(async () => mutationResultFixture()),
    previewConnectionAction: vi.fn(async (request) =>
      connectionPreviewFixture(request),
    ),
    ...overrides,
  };
  return ports;
}

function renderAuth(ports: FeaturePorts, route = "/auth") {
  return render(
    <MemoryRouter initialEntries={[route]}>
      <TooltipProvider delayDuration={0} skipDelayDuration={0}>
        <FeatureProvider ports={ports}>
          <AuthPage />
        </FeatureProvider>
      </TooltipProvider>
    </MemoryRouter>,
  );
}

describe("AuthPage honest source, freshness, and stale-result guards (#454)", () => {
  it("shows an unknown source despite a provider label, last verified time, and a repair action", async () => {
    const user = userEvent.setup();
    const overview = managedAuthOverviewFixture();
    overview.connections = overview.connections.map((item) =>
      item.connectionId === CODEX_CONNECTION_ID
        ? {
            ...item,
            requestMode: "unknown",
            requestProviderLabel: "openai",
            allowedActions: [],
          }
        : item,
    );

    const getOverview = vi.fn(async () => overview);
    const ports = createPorts({ getOverview });
    renderAuth(ports, "/auth?consumer=codex&view=connections");

    const detail = await screen.findByRole("region", {
      name: "Codex 连接详情",
    });
    expect(within(detail).getByText("暂时无法确认")).toBeVisible();
    expect(within(detail).getByText("来源未知")).toBeVisible();
    expect(within(detail).queryByText("openai")).not.toBeInTheDocument();
    expect(within(detail).getByText("核验时间")).toBeVisible();
    expect(screen.queryByText(/上次核验/)).toBeNull();
    expect(screen.getByTestId("managed-auth-last-verified")).toHaveTextContent(
      /核验时间：.*\d{2}:\d{2}:\d{2}/,
    );

    const repairBtn = within(detail).getByRole("button", { name: "刷新核验" });
    await user.click(repairBtn);
    await waitFor(() => expect(getOverview).toHaveBeenCalledTimes(2));
  });

  it("shows last verified timestamp in account detail and clears stale completed banner after revision changes", async () => {
    const user = userEvent.setup();
    const initial = managedAuthOverviewFixture();
    const afterConnect = managedAuthOverviewFixture();
    afterConnect.connections = afterConnect.connections.map((item) =>
      item.connectionId === CODEX_CONNECTION_ID
        ? { ...item, revision: "rev-after-connect" }
        : item,
    );
    const afterExternalSwitch = managedAuthOverviewFixture();
    afterExternalSwitch.connections = afterExternalSwitch.connections.map(
      (item) =>
        item.connectionId === CODEX_CONNECTION_ID
          ? {
              ...item,
              revision: "rev-after-external-switch",
              requestMode: "unknown",
              requestProviderLabel: null,
            }
          : item,
    );

    // Start with codex disconnected so user triggers connect -> records completed banner at rev-after-connect
    initial.connections = initial.connections.map((item) =>
      item.connectionId === CODEX_CONNECTION_ID
        ? {
            ...item,
            accountId: null,
            authStatus: "disconnected",
            allowedActions: ["connect_account", "refresh"],
            revision: "rev-initial",
          }
        : item,
    );

    const getOverview = vi.fn().mockResolvedValue(initial);
    const applyConnectionAction = vi
      .fn()
      .mockResolvedValueOnce(mutationResultFixture(afterConnect))
      .mockResolvedValueOnce(mutationResultFixture(afterExternalSwitch));
    const ports = createPorts({ getOverview, applyConnectionAction });
    renderAuth(ports, `/auth?account=${OPENAI_ACCOUNT_ID}`);

    const openaiLogin = initial.accounts.find(
      (a) => a.accountId === OPENAI_ACCOUNT_ID,
    )!.login;
    const detail = await screen.findByRole("region", {
      name: `${openaiLogin} 账号详情`,
    });
    expect(within(detail).getByText("核验时间")).toBeVisible();
    expect(screen.queryByText(/上次核验/)).toBeNull();

    const codexCard = within(detail)
      .getByRole("heading", { name: "Codex" })
      .closest("article")!;
    await user.click(
      within(codexCard).getByRole("button", { name: "用此账号连接" }),
    );
    const dialog = screen.getByRole("dialog");
    await user.click(within(dialog).getByRole("button", { name: "确认" }));

    expect(
      await screen.findByText("此连接操作已完成并校验生效。"),
    ).toBeVisible();

    // Switch to Connections tab and trigger refresh returning a newer connection revision ->
    // stale completed banner MUST disappear and honest unknown source badge appears!
    await user.click(screen.getByRole("tab", { name: /软件连接/ }));
    const connDetail = await screen.findByRole("region", {
      name: "Codex 连接详情",
    });
    await user.click(
      within(connDetail).getByRole("button", { name: "刷新状态" }),
    );
    await waitFor(() =>
      expect(
        screen.queryByText("此连接操作已完成并校验生效。"),
      ).not.toBeInTheDocument(),
    );
    expect(within(connDetail).getByText("来源未知")).toBeVisible();
  });

  it("does not show 刷新核验 or 模型来源待确认 header warning on disconnected gated Grok Build when accounts exist", async () => {
    const overview = managedAuthOverviewFixture();
    overview.connections = overview.connections.map((item) =>
      item.consumer === "grokbuild"
        ? {
            ...item,
            accountId: null,
            authStatus: "disconnected",
            requestMode: "unknown",
            requestProviderLabel: null,
            reasonCodes: ["native_projection_unavailable"],
            allowedActions: [],
          }
        : item,
    );

    const ports = createPorts({ getOverview: vi.fn(async () => overview) });
    renderAuth(ports, "/auth?consumer=grokbuild&view=connections");

    const detail = await screen.findByRole("region", {
      name: "Grok Build 连接详情",
    });
    expect(within(detail).getByText("未配置")).toBeVisible();
    expect(
      within(detail).queryByRole("button", { name: "刷新核验" }),
    ).not.toBeInTheDocument();
    expect(screen.queryByText("模型来源待确认")).not.toBeInTheDocument();
  });
});
