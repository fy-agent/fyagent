import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter, useLocation } from "react-router-dom";
import { describe, expect, it, vi } from "vitest";

import { AuthPage } from "@/pages/auth/Page";
import { resolveLegacyRoute } from "@/shared/config/navigation";
import type { AgentAuthPort } from "@/shared/features/agent-auth";
import {
  parseManagedAuthOverview,
  type ManagedAuthConnectionActionRequest,
} from "@/shared/features/managed-auth";
import type { FeaturePorts } from "@/shared/features/ports";
import { FeatureProvider } from "@/shared/features/provider";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { TooltipProvider } from "@/shared/ui/primitives";
import {
  ACCOUNT_REVISION,
  CODEX_CONNECTION_ID,
  CONNECTION_REVISION,
  OPENAI_ACCOUNT_ID,
  XAI_ACCOUNT_ID,
  GROK_CONNECTION_ID,
  OPENCODE_CONNECTION_ID,
  OPERATION_ID,
  PREVIEW_ID,
  accountQuotaFixture,
  deviceLoginSessionFixture,
  managedAuthOverviewFixture,
  mutationResultFixture,
  removalPreviewFixture,
  connectionPreviewFixture,
  COPILOT_ACCOUNT_ID,
} from "../../fixtures/managedAuth";

function LocationProbe() {
  const location = useLocation();
  return (
    <output data-testid="test-location">
      {location.pathname}
      {location.search}
    </output>
  );
}

function managedPorts(
  overrides: Partial<FeaturePorts["managedAuth"]> = {},
): FeaturePorts {
  const ports = createBrowserFeaturePorts();
  ports.managedAuth = {
    getOverview: vi.fn(async () => managedAuthOverviewFixture()),
    getAccountQuota: vi.fn(async (accountId) =>
      accountQuotaFixture(
        accountId,
        accountId === OPENAI_ACCOUNT_ID ? { planSummary: "ChatGPT Plus" } : {},
      ),
    ),
    startLogin: vi.fn(async () => deviceLoginSessionFixture()),
    getLoginSession: vi.fn(async () => deviceLoginSessionFixture()),
    cancelLogin: vi.fn(async () =>
      deviceLoginSessionFixture({
        stage: "cancelled",
        canCancel: false,
        reasonCode: "cancelled",
        terminal: true,
      }),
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

function renderPage(ports: FeaturePorts, initialEntry = "/auth") {
  return render(
    <MemoryRouter initialEntries={[initialEntry]}>
      <TooltipProvider delayDuration={0} skipDelayDuration={0}>
        <FeatureProvider ports={ports}>
          <AuthPage />
        </FeatureProvider>
      </TooltipProvider>
      <LocationProbe />
    </MemoryRouter>,
  );
}

function withoutOpenAiAccount() {
  const next = managedAuthOverviewFixture();
  next.accounts = next.accounts.filter(
    (account) => account.accountId !== OPENAI_ACCOUNT_ID,
  );
  next.connections = next.connections.filter(
    (connection) => connection.accountId !== OPENAI_ACCOUNT_ID,
  );
  return next;
}

function disconnectedOverview() {
  const overview = managedAuthOverviewFixture();
  overview.accounts = [];
  overview.connections = overview.connections.map((item) => ({
    ...item,
    accountId: null,
    authStatus: "disconnected",
    requestMode: "none",
    requestProviderLabel: null,
  }));
  return parseManagedAuthOverview(overview);
}

describe("AuthPage", () => {
  it("offers Grok official CLI handoff without claiming login or invoking xAI OAuth", async () => {
    const user = userEvent.setup();
    const ports = managedPorts();
    const observation = {
      contractVersion: 1 as const,
      agentId: "grokbuild" as const,
      kind: "handoff_only" as const,
      ownership: "agent_owned" as const,
      authority: "unverified" as const,
      allowedIntents: ["login", "logout"] as ("login" | "logout")[],
      checkedAt: "2026-09-20T00:00:00Z",
      reasonCodes: ["handoff_only"] as "handoff_only"[],
    };
    ports.agentAuth = {
      getObservation: vi.fn(async () => observation),
      getActiveSession: vi.fn(async () => null),
      startSession: vi.fn<AgentAuthPort["startSession"]>(async (request) => ({
        contractVersion: 1,
        sessionId: "123e4567-e89b-42d3-a456-426614174000",
        agentId: "grokbuild",
        intent: request.intent,
        stage: "handoff_complete",
        canStopWaiting: false,
        outcome: "handoff_only",
        observation,
        reasonCode: "handoff_only",
      })),
      getSession: vi.fn(),
      stopWaiting: vi.fn(),
    };
    renderPage(ports, "/auth?consumer=grokbuild&view=connections");
    const login = await screen.findByRole("button", {
      name: "打开官方 CLI 登录",
    });
    await waitFor(() => expect(login).toBeEnabled());
    await user.click(login);
    expect(
      await screen.findByText("已打开官方 CLI 登录入口，请在终端完成登录。"),
    ).toBeVisible();
    expect(ports.agentAuth.startSession).toHaveBeenCalledWith({
      agentId: "grokbuild",
      intent: "login",
    });
    expect(ports.managedAuth.startLogin).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", { name: "退出官方 CLI 登录" }));
    const dialog = screen.getByRole("dialog", {
      name: "退出 Grok 官方 CLI 登录",
    });
    expect(ports.agentAuth.startSession).toHaveBeenCalledTimes(1);
    await user.click(
      within(dialog).getByRole("button", { name: "确认退出官方 CLI" }),
    );
    expect(
      await screen.findByText(
        "已向官方 CLI 发出退出操作，请在官方终端确认结果。",
      ),
    ).toBeVisible();
    expect(ports.agentAuth.startSession).toHaveBeenLastCalledWith({
      agentId: "grokbuild",
      intent: "logout",
    });
  });

  it("does not present a gated Grok connection as an account reuse or device-code target", async () => {
    const user = userEvent.setup();
    const overview = managedAuthOverviewFixture();
    const grok = overview.connections.find(
      (item) => item.connectionId === GROK_CONNECTION_ID,
    )!;
    Object.assign(grok, {
      accountId: null,
      authStatus: "disconnected",
      allowedActions: ["refresh"],
      reasonCodes: ["native_projection_unavailable"],
    });
    renderPage(
      managedPorts({ getOverview: vi.fn(async () => overview) }),
      `/auth?account=${XAI_ACCOUNT_ID}`,
    );
    const detail = await screen.findByRole("region", {
      name: "xai@example.com 账号详情",
    });
    expect(
      within(detail).queryByRole("button", { name: "连接 Grok Build" }),
    ).not.toBeInTheDocument();
    await user.click(within(detail).getByRole("button", { name: "重新登录" }));
    expect(screen.getByRole("dialog")).toHaveTextContent("xAI 设备码账号");
    expect(screen.getByRole("dialog")).not.toHaveTextContent("用于 Grok Build");
  });

  it("preserves target A success when B fails and retries B with a fresh preview", async () => {
    const user = userEvent.setup();
    let overview = managedAuthOverviewFixture();
    overview.connections = overview.connections
      .filter((item) =>
        [CODEX_CONNECTION_ID, OPENCODE_CONNECTION_ID].includes(
          item.connectionId,
        ),
      )
      .map((item) => ({
        ...item,
        provider: "openai",
        accountId: null,
        authStatus: "disconnected",
        allowedActions: ["connect_account", "refresh"],
        reasonCodes: [],
      }));
    let previewSequence = 0;
    const previewConnectionAction = vi.fn(
      async (request: ManagedAuthConnectionActionRequest) => ({
        ...connectionPreviewFixture(request),
        previewId: `323e4567-e89b-42d3-a456-${String(++previewSequence).padStart(12, "0")}`,
      }),
    );
    let failB = true;
    const applyConnectionAction = vi.fn<
      FeaturePorts["managedAuth"]["applyConnectionAction"]
    >(async (request) => {
      if (request.connectionId === OPENCODE_CONNECTION_ID && failB) {
        failB = false;
        throw { contractVersion: 1, reasonCode: "external_change_detected" };
      }
      overview = {
        ...overview,
        connections: overview.connections.map((connection) =>
          connection.connectionId === request.connectionId
            ? {
                ...connection,
                accountId: OPENAI_ACCOUNT_ID,
                authStatus: "connected",
                allowedActions: ["refresh"],
              }
            : connection,
        ),
      };
      return mutationResultFixture(overview);
    });
    const ports = managedPorts({
      getOverview: vi.fn(async () => overview),
      applyConnectionAction,
      previewConnectionAction,
    });
    renderPage(ports);
    const connect = async (name: string) => {
      const card = (await screen.findByRole("heading", { name })).closest(
        "article",
      )!;
      await user.click(
        within(card).getByRole("button", { name: "用此账号连接" }),
      );
      const dialog = screen.getByRole("dialog");
      await waitFor(() =>
        expect(
          within(dialog).getByRole("button", { name: "确认" }),
        ).toBeEnabled(),
      );
      await user.click(within(dialog).getByRole("button", { name: "确认" }));
      await waitFor(() =>
        expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
      );
    };
    await connect("Codex");
    await connect("OpenCode Desktop");
    const a = screen.getByRole("article", { name: "Codex · OpenAI 操作结果" });
    const b = screen.getByRole("article", {
      name: "OpenCode Desktop · OpenAI 操作结果",
    });
    expect(a).toHaveTextContent("此连接操作已完成并校验生效。");
    expect(b).toHaveTextContent("检测到软件在 FyAgent 外部修改了登录信息");
    const firstB = applyConnectionAction.mock.calls.find(
      ([request]) => request.connectionId === OPENCODE_CONNECTION_ID,
    )![1];
    await user.click(within(b).getByRole("button", { name: "重试此连接" }));
    const retry = screen.getByRole("dialog");
    await waitFor(() =>
      expect(within(retry).getByRole("button", { name: "确认" })).toBeEnabled(),
    );
    await user.click(within(retry).getByRole("button", { name: "确认" }));
    await waitFor(() =>
      expect(b).toHaveTextContent("此连接操作已完成并校验生效。"),
    );
    expect(
      applyConnectionAction.mock.calls.filter(
        ([request]) => request.connectionId === CODEX_CONNECTION_ID,
      ),
    ).toHaveLength(1);
    const bCalls = applyConnectionAction.mock.calls.filter(
      ([request]) => request.connectionId === OPENCODE_CONNECTION_ID,
    );
    expect(bCalls).toHaveLength(2);
    expect(bCalls[1][1]).not.toBe(firstB);
    expect(a).toHaveTextContent("此连接操作已完成并校验生效。");
    await user.click(
      within(a).getByRole("button", { name: "关闭Codex · OpenAI结果" }),
    );
    expect(
      screen.queryByRole("article", { name: "Codex · OpenAI 操作结果" }),
    ).not.toBeInTheDocument();
    expect(b).toBeInTheDocument();
  });

  it("keeps account identity, software connection and current request source visually separate", async () => {
    renderPage(managedPorts());

    expect(
      await screen.findByRole("heading", { name: "账号与认证" }),
    ).toBeVisible();
    expect(
      screen.getByRole("heading", { name: "person@example.com" }),
    ).toBeVisible();
    const accountDetail = screen.getByRole("region", {
      name: "person@example.com 账号详情",
    });
    expect(accountDetail).toHaveTextContent("OpenAI · ChatGPT Plus");
    const connectedSection = screen
      .getByRole("heading", { name: "已连接软件" })
      .closest("section");
    expect(connectedSection).not.toBeNull();
    expect(
      within(connectedSection!).getByRole("heading", { name: "Codex" }),
    ).toBeVisible();
    expect(
      within(connectedSection!).getAllByText("Codex", { exact: true }),
    ).toHaveLength(1);
    expect(within(connectedSection!).getByText("DeepSeek API")).toBeVisible();
    expect(within(connectedSection!).getByText("已保留")).toBeVisible();
    const codexCard = within(connectedSection!)
      .getByRole("heading", { name: "Codex" })
      .closest("article");
    expect(codexCard).not.toBeNull();
    expect(
      within(codexCard!).getByText("当前请求走 DeepSeek API（官方登录已保留）"),
    ).toBeVisible();
    expect(
      within(connectedSection!).getByText("由 Codex 自动续期"),
    ).toBeVisible();
    expect(
      within(connectedSection!).getAllByRole("button", { name: "切回官方" }),
    ).toHaveLength(1);
    expect(document.body.textContent).not.toMatch(
      /access[_ ]?token|refresh[_ ]?token|authorization[_ ]?code|secretRef/iu,
    );
  });

  it("retains a connection target that differs from the software name", async () => {
    const overview = managedAuthOverviewFixture();
    overview.connections[0] = {
      ...overview.connections[0],
      targetLabel: "Codex · 工作配置",
    };
    renderPage(managedPorts({ getOverview: vi.fn(async () => overview) }));
    const detail = await screen.findByRole("region", {
      name: "person@example.com 账号详情",
    });
    expect(
      within(detail).getByText("Codex · 工作配置", { exact: true }),
    ).toBeVisible();
    expect(
      within(detail).getByRole("heading", { name: "Codex" }),
    ).toBeVisible();
  });

  it("connects matching software from the account detail with this account preselected", async () => {
    const user = userEvent.setup();
    const overview = managedAuthOverviewFixture();
    overview.connections[0] = {
      ...overview.connections[0],
      accountId: null,
      authStatus: "disconnected",
      requestMode: "none",
      requestProviderLabel: null,
      allowedActions: ["connect_account", "refresh"],
    };
    overview.accounts[0] = {
      ...overview.accounts[0],
      connectedConsumerCount: 1,
    };
    const applyConnectionAction = vi.fn(async () => {
      const next = managedAuthOverviewFixture();
      return mutationResultFixture(next);
    });
    renderPage(
      managedPorts({
        getOverview: vi.fn(async () => overview),
        applyConnectionAction,
      }),
    );

    const connectSection = (
      await screen.findByRole("heading", { name: "连接到软件" })
    ).closest("section");
    expect(connectSection).not.toBeNull();
    await user.click(
      within(connectSection!).getByRole("button", { name: "用此账号连接" }),
    );
    const dialog = screen.getByRole("dialog", { name: "连接 Codex 账号" });
    await user.click(within(dialog).getByRole("button", { name: "确认" }));

    expect(applyConnectionAction).toHaveBeenCalledWith(
      {
        connectionId: CODEX_CONNECTION_ID,
        expectedRevision: CONNECTION_REVISION,
        action: "connect_account",
        accountId: OPENAI_ACCOUNT_ID,
      },
      "323e4567-e89b-42d3-a456-426614174000",
    );
  });

  it("lets a saved-only Codex account connect even when the card still names that account", async () => {
    const user = userEvent.setup();
    const overview = managedAuthOverviewFixture();
    overview.connections[0] = {
      ...overview.connections[0],
      accountId: OPENAI_ACCOUNT_ID,
      authStatus: "disconnected",
      requestMode: "official_subscription",
      requestProviderLabel: "openai",
      allowedActions: ["connect_account", "refresh"],
    };
    overview.accounts[0] = {
      ...overview.accounts[0],
      connectedConsumerCount: 1,
    };
    const applyConnectionAction = vi.fn(async () => {
      const next = managedAuthOverviewFixture();
      return mutationResultFixture(next);
    });
    renderPage(
      managedPorts({
        getOverview: vi.fn(async () => overview),
        applyConnectionAction,
      }),
    );

    const connectSection = (
      await screen.findByRole("heading", { name: "连接到软件" })
    ).closest("section");
    expect(connectSection).not.toBeNull();
    await user.click(
      within(connectSection!).getByRole("button", { name: "用此账号连接" }),
    );
    const dialog = screen.getByRole("dialog", { name: "连接 Codex 账号" });
    await user.click(within(dialog).getByRole("button", { name: "确认" }));

    expect(applyConnectionAction).toHaveBeenCalledWith(
      {
        connectionId: CODEX_CONNECTION_ID,
        expectedRevision: CONNECTION_REVISION,
        action: "connect_account",
        accountId: OPENAI_ACCOUNT_ID,
      },
      "323e4567-e89b-42d3-a456-426614174000",
    );
  });

  it("lets a disconnected Codex slot restore the unofficial model source", async () => {
    const user = userEvent.setup();
    const overview = managedAuthOverviewFixture();
    overview.connections[0] = {
      ...overview.connections[0],
      accountId: OPENAI_ACCOUNT_ID,
      authStatus: "disconnected",
      requestMode: "official_subscription",
      requestProviderLabel: "openai",
      allowedActions: ["connect_account", "disconnect", "refresh"],
    };
    overview.accounts[0] = {
      ...overview.accounts[0],
      connectedConsumerCount: 1,
    };
    const applyConnectionAction = vi.fn(async () => {
      const next = managedAuthOverviewFixture();
      return mutationResultFixture(next);
    });
    const previewConnectionAction = vi.fn(async (request) => ({
      ...connectionPreviewFixture(request),
      writeTargets:
        request.action === "disconnect"
          ? [
              {
                path: "~/.codex/config.toml",
                backupPath: "~/.codex/config.toml.fyagent.backup",
                exists: true,
              },
            ]
          : connectionPreviewFixture(request).writeTargets,
      preservedPaths:
        request.action === "disconnect"
          ? ["~/.codex/auth.json"]
          : connectionPreviewFixture(request).preservedPaths,
    }));
    renderPage(
      managedPorts({
        getOverview: vi.fn(async () => overview),
        applyConnectionAction,
        previewConnectionAction,
      }),
    );

    const connectSection = (
      await screen.findByRole("heading", { name: "连接到软件" })
    ).closest("section");
    expect(connectSection).not.toBeNull();
    await user.click(
      within(connectSection!).getByRole("button", {
        name: "恢复第三方模型来源",
      }),
    );
    const dialog = screen.getByRole("dialog", {
      name: "恢复 Codex 的第三方模型来源？",
    });
    expect(await within(dialog).findByText("将修改")).toBeVisible();
    expect(within(dialog).getByText("~/.codex/config.toml")).toBeVisible();
    await user.click(within(dialog).getByRole("button", { name: "恢复" }));

    expect(applyConnectionAction).toHaveBeenCalledWith(
      {
        connectionId: CODEX_CONNECTION_ID,
        expectedRevision: CONNECTION_REVISION,
        action: "disconnect",
        accountId: null,
      },
      "323e4567-e89b-42d3-a456-426614174000",
    );
  });

  it("starts a Codex connection login when the saved account cannot connect yet", async () => {
    const user = userEvent.setup();
    const overview = managedAuthOverviewFixture();
    overview.connections[0] = {
      ...overview.connections[0],
      accountId: null,
      authStatus: "disconnected",
      requestMode: "none",
      requestProviderLabel: null,
      allowedActions: ["refresh"],
    };
    overview.accounts[0] = {
      ...overview.accounts[0],
      connectedConsumerCount: 1,
    };
    const startLogin = vi.fn(async () => deviceLoginSessionFixture());
    renderPage(
      managedPorts({
        getOverview: vi.fn(async () => overview),
        startLogin,
      }),
    );

    await user.click(await screen.findByRole("button", { name: "连接 Codex" }));
    const dialog = screen.getByRole("dialog", { name: "添加官方账号" });
    expect(within(dialog).getByLabelText("连接 Codex")).toBeChecked();
    await user.click(within(dialog).getByRole("button", { name: "下一步" }));
    await user.click(within(dialog).getByRole("button", { name: "继续" }));

    expect(startLogin).toHaveBeenCalledWith({
      provider: "openai",
      purpose: "connect_consumer",
      consumer: "codex",
      method: "browser_loopback",
      accountId: null,
    });
  });

  it("opens the consumer deep link and preserves the three-state explanation", async () => {
    renderPage(
      managedPorts(),
      "/auth?consumer=codex&view=connections&agentReturn=codex&agentSection=models",
    );

    expect(await screen.findByRole("heading", { name: "Codex" })).toBeVisible();
    expect(screen.getByText("OpenAI · person@example.com")).toBeVisible();
    const detail = screen.getByRole("region", { name: "Codex 连接详情" });
    expect(within(detail).getByText("DeepSeek API")).toBeVisible();
    expect(within(detail).getByText("已保留")).toBeVisible();
    expect(within(detail).getByText("由 Codex 自动续期")).toBeVisible();
    expect(screen.getByTestId("test-location")).toHaveTextContent(
      "agentReturn=codex",
    );
  });

  it("does not treat an unbound Codex slot as a missing installation", async () => {
    const overview = managedAuthOverviewFixture();
    overview.connections[0] = {
      ...overview.connections[0],
      targetId: null,
      targetLabel: null,
    };
    renderPage(
      managedPorts({
        getOverview: vi.fn(async () => overview),
      }),
      "/auth?consumer=codex&view=connections",
    );

    expect(await screen.findByRole("heading", { name: "Codex" })).toBeVisible();
    expect(screen.getByText("OpenAI · person@example.com")).toBeVisible();
    expect(
      screen.queryByText(
        "未检测到可管理的安装实例。账号页面不会自动安装软件。",
      ),
    ).not.toBeInTheDocument();
  });

  it("does not claim Codex is using the saved account when native projection is unavailable", async () => {
    const overview = managedAuthOverviewFixture();
    overview.connections[0] = {
      ...overview.connections[0],
      reasonCodes: ["native_projection_unavailable", "observer_unavailable"],
      requestMode: "third_party_api",
      requestProviderLabel: "custom",
    };
    renderPage(
      managedPorts({
        getOverview: vi.fn(async () => overview),
      }),
      "/auth?consumer=codex&view=connections",
    );

    const detail = await screen.findByRole("region", {
      name: "Codex 连接详情",
    });
    expect(within(detail).getAllByText("账号已保存").length).toBeGreaterThan(0);
    expect(
      screen.queryByText("账号已保存，尚未确认软件连接"),
    ).not.toBeInTheDocument();
    expect(within(detail).getByText("custom")).toBeVisible();
    expect(
      within(detail).getByText("暂时无法读取最新状态，请稍后重试。"),
    ).toBeVisible();
    expect(
      within(detail).getByText("已保存账号，暂不支持自动同步"),
    ).toBeVisible();
    expect(
      within(detail).getByText(
        "请在 Codex 应用内完成官方登录；当前账号仅保存在 FyAgent 中。",
      ),
    ).toBeVisible();
    expect(
      within(detail).queryByText(
        "请在对应软件内通过官方入口完成登录；此处保存的账号仅用于记录与切换参考。",
      ),
    ).not.toBeInTheDocument();
    expect(within(detail).queryByText("已连接")).not.toBeInTheDocument();
  });

  it("starts the selected official device-code flow without exposing callback data", async () => {
    const user = userEvent.setup();
    const startLogin = vi.fn(async () => deviceLoginSessionFixture());
    const ports = managedPorts({ startLogin });
    renderPage(ports, "/auth?consumer=codex&view=connections");

    await user.click(await screen.findByRole("button", { name: "添加账号" }));
    const dialog = screen.getByRole("dialog", { name: "添加官方账号" });
    await user.click(within(dialog).getByLabelText("设备码登录"));
    await user.click(within(dialog).getByRole("button", { name: "下一步" }));
    expect(dialog).toHaveTextContent("auth.openai.com / chatgpt.com");
    await user.click(within(dialog).getByRole("button", { name: "继续" }));

    expect(startLogin).toHaveBeenCalledWith({
      provider: "openai",
      purpose: "connect_consumer",
      consumer: "codex",
      method: "device_code",
      accountId: null,
    });
    expect(await within(dialog).findByText("ABCD-EFGH")).toBeVisible();
    expect(
      within(dialog).getByRole("region", { name: "设备码登录" }),
    ).toHaveTextContent("auth.openai.com");
    expect(dialog.textContent).not.toContain("localhost");
    expect(dialog.textContent).not.toContain("authorization_code");
  });

  it("recovers an active backend login session without starting another", async () => {
    const overview = managedAuthOverviewFixture();
    overview.activeSessions = [deviceLoginSessionFixture()];
    const startLogin = vi.fn();
    const ports = managedPorts({
      getOverview: vi.fn(async () => overview),
      startLogin,
    });
    renderPage(ports);

    expect(await screen.findByText("等待你完成官方登录")).toBeVisible();
    await userEvent.click(screen.getByRole("button", { name: "继续登录" }));
    expect(screen.getByRole("dialog", { name: "添加官方账号" })).toBeVisible();
    expect(screen.getByText("ABCD-EFGH")).toBeVisible();
    expect(startLogin).not.toHaveBeenCalled();
  });

  it("previews impact before removing an account and commits only the reviewed preview", async () => {
    const user = userEvent.setup();
    const previewAccountRemoval = vi.fn(async () => removalPreviewFixture());
    const removeAccount = vi.fn(async () => ({
      ...mutationResultFixture(withoutOpenAiAccount()),
      removal: {
        refresh: "completed",
        connections: "completed",
        nativeSignOut: "not_requested",
        local: "completed",
        serverRevocation: "unsupported",
      } as const,
    }));
    const ports = managedPorts({ previewAccountRemoval, removeAccount });
    renderPage(ports);

    await user.click(await screen.findByRole("button", { name: "移除账号" }));
    const dialog = await screen.findByRole("dialog", {
      name: "移除 person@example.com？",
    });
    expect(await within(dialog).findByText("将断开")).toBeVisible();
    expect(within(dialog).getByText("FyAgent Local Proxy")).toBeVisible();
    expect(within(dialog).getByText("不会改变")).toBeVisible();
    await user.click(within(dialog).getByRole("button", { name: "移除账号" }));

    expect(await screen.findByText(/已停止刷新/)).toBeVisible();
    expect(screen.getByText(/其他软件仍可能保持登录/)).toBeVisible();
    expect(screen.getByText(/请到服务商的账号设置中撤销授权/)).toBeVisible();
    expect(previewAccountRemoval).toHaveBeenCalledWith(
      OPENAI_ACCOUNT_ID,
      ACCOUNT_REVISION,
    );
    expect(removeAccount).toHaveBeenCalledWith(
      PREVIEW_ID,
      OPENAI_ACCOUNT_ID,
      ACCOUNT_REVISION,
    );
    await waitFor(() =>
      expect(screen.queryByText("person@example.com")).not.toBeInTheDocument(),
    );
  });

  it("shows managed-auth reason copy when account removal returns a command error", async () => {
    const user = userEvent.setup();
    const removeAccount = vi.fn(async () => {
      throw {
        contractVersion: 1,
        reasonCode: "secret_unavailable",
      };
    });
    const ports = managedPorts({ removeAccount });
    renderPage(ports);

    await user.click(await screen.findByRole("button", { name: "移除账号" }));
    const dialog = await screen.findByRole("dialog", {
      name: "移除 person@example.com？",
    });
    await user.click(within(dialog).getByRole("button", { name: "移除账号" }));

    expect(
      await screen.findAllByText("系统凭据库暂时不可用。"),
    ).not.toHaveLength(0);
    expect(screen.queryByText("请稍后重试。")).not.toBeInTheDocument();
  });

  it("confirms switching Codex back to the official account separately from its current provider", async () => {
    const user = userEvent.setup();
    let currentId = "third-party";
    const applyConnectionAction = vi.fn(async () => {
      currentId = "official";
      const overview = managedAuthOverviewFixture();
      overview.connections[0] = {
        ...overview.connections[0],
        requestMode: "official_subscription",
        requestProviderLabel: "OpenAI 官方订阅",
      };
      return mutationResultFixture(overview);
    });
    const ports = managedPorts({ applyConnectionAction });
    ports.providers.getSummary = vi.fn(async () => ({
      currentId,
      providers: {
        official: { id: "official", name: "Official" },
        "third-party": { id: "third-party", name: "Third-party API" },
      },
      writeTargets: [],
    }));
    ports.changePlans.listRecoverableChangeJobs = vi.fn(async () => []);
    renderPage(ports, "/auth?consumer=codex&view=connections");
    expect(await screen.findByRole("combobox", { name: "切换到" })).toHaveValue(
      "official",
    );

    await user.click(await screen.findByRole("button", { name: "切回官方" }));
    const dialog = screen.getByRole("dialog", {
      name: "切回 Codex 官方模式？",
    });
    expect(dialog).toHaveTextContent("DeepSeek API");
    await user.click(within(dialog).getByRole("button", { name: "切换" }));

    expect(applyConnectionAction).toHaveBeenCalledWith(
      {
        connectionId: CODEX_CONNECTION_ID,
        expectedRevision: CONNECTION_REVISION,
        action: "switch_to_official",
        accountId: null,
      },
      "323e4567-e89b-42d3-a456-426614174000",
    );
    await waitFor(() => {
      const detail = screen.getByRole("region", {
        name: "Codex 连接详情",
      });
      expect(detail).toHaveTextContent("OpenAI 官方订阅");
    });
    await waitFor(() =>
      expect(ports.providers.getSummary).toHaveBeenCalledTimes(2),
    );
    expect(screen.getByRole("combobox", { name: "切换到" })).toHaveValue(
      "third-party",
    );
  });

  it("shows recovery reasons with a refresh action instead of a generic unavailable banner", async () => {
    const user = userEvent.setup();
    const overview = managedAuthOverviewFixture();
    overview.reasonCodes = ["secret_unavailable", "migration_blocked"];
    overview.accounts[0] = {
      ...overview.accounts[0],
      health: "migration_blocked",
      reasonCodes: ["migration_blocked"],
    };
    overview.connections[0] = {
      ...overview.connections[0],
      authStatus: "pending_restart",
      pendingRestart: true,
      reasonCodes: ["pending_restart", "external_change_detected"],
      allowedActions: ["restart", "refresh", "open_consumer"],
    };
    const getOverview = vi.fn(async () => overview);
    renderPage(managedPorts({ getOverview }));

    expect(await screen.findByText("系统凭据库暂时不可用。")).toBeVisible();
    expect(
      screen.getAllByText("旧账号数据尚未完成安全迁移。").length,
    ).toBeGreaterThan(0);
    expect(
      screen.queryByText("部分账号状态暂时无法确认，请刷新后再进行危险操作。"),
    ).not.toBeInTheDocument();
    expect(screen.getAllByText("需要完成迁移").length).toBeGreaterThan(0);
    const accountDetail = screen.getByRole("region", {
      name: "person@example.com 账号详情",
    });
    expect(
      within(accountDetail).getAllByText("等待重启").length,
    ).toBeGreaterThan(0);
    expect(
      screen.getAllByText(
        "检测到软件在 FyAgent 外部修改了登录信息，请刷新确认。",
      ).length,
    ).toBeGreaterThan(0);

    await user.click(screen.getByRole("button", { name: "刷新状态" }));
    await waitFor(() =>
      expect(getOverview.mock.calls.length).toBeGreaterThan(1),
    );
  });

  it("moves between account and connection tabs with the keyboard", async () => {
    const user = userEvent.setup();
    renderPage(managedPorts());

    const accountsTab = await screen.findByRole("tab", { name: /账号 2/ });
    await user.click(accountsTab);
    await user.keyboard("{ArrowRight}");

    const connectionsTab = screen.getByRole("tab", { name: /软件连接 4\/4/ });
    expect(connectionsTab).toHaveFocus();
    // Radix moves focus synchronously; selected state is owned by a separate
    // Router update. Await that commit rather than racing an effect under load.
    await waitFor(() => {
      expect(connectionsTab).toHaveAttribute("aria-selected", "true");
      expect(
        screen.getByRole("region", { name: "软件连接列表" }),
      ).toBeVisible();
    });
  });

  it("closes the login dialog with Escape without leaving a second login owner", async () => {
    const user = userEvent.setup();
    renderPage(managedPorts());

    await user.click(await screen.findByRole("button", { name: "添加账号" }));
    expect(screen.getByRole("dialog", { name: "添加官方账号" })).toBeVisible();
    await user.keyboard("{Escape}");
    await waitFor(() => {
      expect(
        screen.queryByRole("dialog", { name: "添加官方账号" }),
      ).not.toBeInTheDocument();
      expect(screen.getByRole("button", { name: "添加账号" })).toHaveFocus();
    });
  });

  it("copies the device code without moving focus", async () => {
    const user = userEvent.setup();
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });
    renderPage(managedPorts(), "/auth?consumer=codex&view=connections");

    await user.click(await screen.findByRole("button", { name: "添加账号" }));
    const dialog = screen.getByRole("dialog", { name: "添加官方账号" });
    await user.click(within(dialog).getByLabelText("设备码登录"));
    await user.click(within(dialog).getByRole("button", { name: "下一步" }));
    await user.click(within(dialog).getByRole("button", { name: "继续" }));

    const copy = await within(dialog).findByRole("button", {
      name: "复制设备码",
    });
    copy.focus();
    await user.click(copy);
    expect(writeText).toHaveBeenCalledWith("ABCD-EFGH");
    expect(copy).toHaveFocus();
    expect(
      await within(dialog).findByRole("button", { name: "已复制设备码" }),
    ).toHaveFocus();
  });

  it("keeps the browser-only state explicit instead of seeding fake accounts", async () => {
    renderPage(createBrowserFeaturePorts());

    expect(
      await screen.findByRole(
        "heading",
        { name: "无法加载账号与认证" },
        { timeout: 4_000 },
      ),
    ).toBeVisible();
    expect(
      screen.getByText("此功能仅在 FyAgent 桌面应用中可用。"),
    ).toBeVisible();
    expect(screen.queryByText("person@example.com")).not.toBeInTheDocument();
  });
  it("shows empty managed accounts and counts disconnected positions truthfully", async () => {
    renderPage(
      managedPorts({ getOverview: async () => disconnectedOverview() }),
      "/auth?view=connections&consumer=opencode",
    );
    const summary = await screen.findByTestId("managed-auth-overview-summary");
    expect(summary).toHaveTextContent(/^尚未保存账号$/);
    expect(summary).not.toHaveTextContent("状态正常");
    expect(screen.getByRole("tab", { name: "软件连接 0/3" })).toBeVisible();
    expect(
      screen.getByRole("region", { name: "软件连接列表" }),
    ).toHaveTextContent("3 个软件 · 0 个已连接");
    expect(
      screen.queryByTestId("managed-auth-consumer-fyagent_proxy"),
    ).not.toBeInTheDocument();
  });

  it("keeps an idle proxy bookmark unselected until the user chooses a visible connection", async ({
    onTestFinished,
  }) => {
    const user = userEvent.setup();
    const ports = managedPorts({
      getOverview: async () => disconnectedOverview(),
    });
    const bookmark = resolveLegacyRoute(
      "/auth",
      "?consumer=fyagent_proxy&view=connections",
    );
    expect(bookmark).toBe(
      "/connections/sources/auth?consumer=fyagent_proxy&view=connections",
    );
    renderPage(ports, bookmark ?? "");
    const list = await screen.findByRole("region", { name: "软件连接列表" });
    expect(within(list).queryByRole("button", { current: true })).toBeNull();
    expect(screen.getByTestId("auth-page")).toHaveAttribute(
      "data-mobile-detail",
      "false",
    );
    expect(screen.getByText(/链接中的软件连接暂不可用/)).toBeVisible();
    expect(screen.queryByRole("region", { name: "Codex 连接详情" })).toBeNull();
    const add = screen.getByRole("button", { name: "添加账号" });
    add.focus();
    vi.stubGlobal("PointerEvent", MouseEvent);
    onTestFinished(() => {
      vi.unstubAllGlobals();
    });
    await user.keyboard("{Enter}");
    const dialog = screen.getByRole("dialog", { name: "添加官方账号" });
    expect(
      within(dialog).getByRole("group", { name: "账号类型" }),
    ).toBeVisible();
    await user.click(within(dialog).getByRole("button", { name: "下一步" }));
    expect(
      within(dialog).getByRole("radio", { name: "仅保存账号" }),
    ).toBeChecked();
    await user.keyboard("{Escape}");
    await waitFor(() => expect(add).toHaveFocus());
    const entry = screen.getByTestId("managed-auth-consumer-opencode");
    entry.focus();
    await user.keyboard(" ");
    await waitFor(() => expect(entry).toHaveAttribute("aria-current", "true"));
    expect(screen.getByTestId("test-location")).toHaveTextContent(
      "consumer=opencode",
    );
    expect(screen.queryByText(/链接中的软件连接暂不可用/)).toBeNull();
    expect(ports.managedAuth.startLogin).not.toHaveBeenCalled();
    expect(ports.managedAuth.applyConnectionAction).not.toHaveBeenCalled();
  });

  it("keeps a hidden bookmark neutral across the account and connection tabs and source entry", async () => {
    const user = userEvent.setup();
    const ports = managedPorts({
      getOverview: async () => disconnectedOverview(),
    });
    renderPage(ports, "/auth?consumer=fyagent_proxy&view=connections");
    const connections = await screen.findByRole("tab", {
      name: "软件连接 0/3",
    });
    act(() => connections.focus());
    await user.keyboard("{ArrowLeft}");
    await waitFor(() =>
      expect(screen.getByRole("tab", { name: "账号 0" })).toHaveAttribute(
        "aria-selected",
        "true",
      ),
    );
    expect(screen.queryByRole("button", { name: /清除筛选/ })).toBeNull();
    expect(screen.getByRole("button", { name: "添加账号" })).toBeEnabled();
    await user.keyboard("{ArrowRight}");
    await waitFor(() =>
      expect(connections).toHaveAttribute("aria-selected", "true"),
    );
    expect(screen.getByTestId("test-location")).toHaveTextContent(
      "consumer=fyagent_proxy",
    );
    await user.click(screen.getByRole("button", { name: "新增来源" }));
    const dialog = await screen.findByRole("dialog", { name: "新增来源" });
    expect(
      within(dialog).getByRole("radio", { name: "仅保存官方账号（稍后分配）" }),
    ).toBeChecked();
    expect(ports.managedAuth.startLogin).not.toHaveBeenCalled();
  });

  it.each([
    ["/auth?consumer=fyagent_proxy&view=connections", "fyagent_proxy"],
    ["/auth?view=connections", "codex"],
  ])(
    "keeps the available target or the unrequested default for %s",
    async (url, target) => {
      const user = userEvent.setup();
      renderPage(managedPorts(), url);
      const entry = await screen.findByTestId(
        `managed-auth-consumer-${target}`,
      );
      expect(entry).toHaveAttribute("aria-current", "true");
      await user.click(screen.getByRole("tab", { name: "账号 2" }));
      await user.click(screen.getByRole("tab", { name: /软件连接/ }));
      expect(entry).toHaveAttribute("aria-current", "true");
      expect(screen.queryByText(/链接中的软件连接暂不可用/)).toBeNull();
    },
  );

  it.each([
    ["disconnected", "账号已登录，尚未连接软件"],
    ["pending_restart", "配置已写入，等待重启"],
    ["native_projection_unavailable", "账号已登录，尚未连接软件"],
    ["connected", "已连接：Codex"],
  ] as const)(
    "shows %s accurately in the account list",
    async (state, label) => {
      const overview = managedAuthOverviewFixture();
      const connection = overview.connections[state === "disconnected" ? 1 : 0];
      overview.accounts = [
        { ...overview.accounts[0], connectedConsumerCount: 1 },
      ];
      overview.connections = [
        {
          ...connection,
          authStatus:
            state === "native_projection_unavailable" ? "connected" : state,
          pendingRestart: state === "pending_restart",
          requestMode:
            state === "disconnected" ? "none" : connection.requestMode,
          requestProviderLabel:
            state === "disconnected" ? null : connection.requestProviderLabel,
          reasonCodes:
            state === "native_projection_unavailable"
              ? ["native_projection_unavailable"]
              : [],
        },
      ];
      renderPage(
        managedPorts({
          getOverview: vi.fn(async () => parseManagedAuthOverview(overview)),
        }),
        `/auth?account=${OPENAI_ACCOUNT_ID}`,
      );
      const account = await screen.findByTestId(
        `managed-auth-account-${OPENAI_ACCOUNT_ID}`,
      );
      expect(within(account).getByText(label)).toBeVisible();
      if (state !== "connected") {
        expect(account).not.toHaveTextContent("已连接：");
      }
      if (
        state === "disconnected" ||
        state === "native_projection_unavailable"
      ) {
        expect(
          screen.getByText("此账号尚未连接任何软件，可在下方选择绑定。"),
        ).toBeVisible();
        expect(
          screen.getByTestId("managed-auth-overview-summary"),
        ).toHaveTextContent(/^账号已保存$/);
      }
    },
  );

  it("uses one partial summary for the OpenCode rail and group badge", async () => {
    const overview = managedAuthOverviewFixture();
    const connected = overview.connections.find(
      (item) => item.consumer === "opencode",
    )!;
    overview.connections.push({
      ...connected,
      connectionId: `mc1:${"9".repeat(32)}`,
      provider: "openai",
      accountId: null,
      authStatus: "disconnected",
      requestMode: "none",
      requestProviderLabel: null,
      allowedActions: ["refresh"],
    });
    renderPage(
      managedPorts({
        getOverview: vi.fn(async () => parseManagedAuthOverview(overview)),
      }),
      "/auth?view=connections&consumer=opencode",
    );
    const rail = await screen.findByTestId("managed-auth-consumer-opencode");
    expect(rail).toHaveTextContent("部分连接 1/2 · 未连接");
    expect(within(rail).queryByText("部分连接 1/2")).not.toBeInTheDocument();
    const detail = screen.getByRole("region", {
      name: "OpenCode Desktop 连接详情",
    });
    expect(within(detail).getByText("部分连接 1/2")).toBeVisible();
    expect(within(detail).getByText("已连接")).toBeVisible();
    expect(within(detail).getByText("未连接")).toBeVisible();
    expect(
      screen.getByTestId("managed-auth-overview-summary"),
    ).toHaveTextContent("已连接 4/4");
    expect(screen.getByRole("tab", { name: "软件连接 4/4" })).toBeVisible();
  });

  it("preserves native login and third-party source without claiming a managed binding", async () => {
    const overview = managedAuthOverviewFixture();
    overview.accounts[0].connectedConsumerCount = 1;
    const codex = overview.connections[0];
    Object.assign(codex, {
      accountId: null,
      authStatus: "disconnected",
      officialSessionPreserved: true,
      allowedActions: ["refresh"],
    });
    renderPage(
      managedPorts({
        getOverview: vi.fn(async () => parseManagedAuthOverview(overview)),
      }),
      "/auth?view=connections&consumer=codex",
    );
    const detail = await screen.findByRole("region", {
      name: "Codex 连接详情",
    });
    expect(within(detail).getByText("未关联账号")).toBeVisible();
    expect(within(detail).getByText("已保留")).toBeVisible();
    expect(within(detail).getByText("DeepSeek API")).toBeVisible();
    expect(within(detail).queryByText("已连接")).not.toBeInTheDocument();
  });

  it("keeps unknown reads separate from disconnected state and request source", async () => {
    const overview = managedAuthOverviewFixture();
    overview.accounts[0].connectedConsumerCount = 1;
    Object.assign(overview.connections[0], {
      accountId: null,
      authStatus: "unavailable",
      requestMode: "unknown",
      requestProviderLabel: null,
      officialSessionPreserved: null,
      reasonCodes: ["observer_unavailable"],
      allowedActions: ["refresh"],
    });
    renderPage(
      managedPorts({
        getOverview: vi.fn(async () => parseManagedAuthOverview(overview)),
      }),
      "/auth?view=connections&consumer=codex",
    );
    const detail = await screen.findByRole("region", {
      name: "Codex 连接详情",
    });
    expect(within(detail).getAllByText("状态不可用").length).toBeGreaterThan(0);
    expect(within(detail).getByText("暂时无法确认")).toBeVisible();
    expect(within(detail).queryByText("未连接")).not.toBeInTheDocument();
    expect(
      screen.getByTestId("managed-auth-overview-summary"),
    ).toHaveTextContent("状态不可用");
  });

  it.each(["saved", "pending_restart"] as const)(
    "keeps %s distinct from connection and current request source",
    async (state) => {
      const overview = managedAuthOverviewFixture();
      Object.assign(overview.connections[0], {
        authStatus: state === "saved" ? "disconnected" : "pending_restart",
        pendingRestart: state === "pending_restart",
        reasonCodes:
          state === "saved"
            ? ["native_projection_unavailable"]
            : ["pending_restart"],
        allowedActions: ["refresh"],
      });
      renderPage(
        managedPorts({
          getOverview: vi.fn(async () => parseManagedAuthOverview(overview)),
        }),
        "/auth?view=connections&consumer=codex",
      );
      const detail = await screen.findByRole("region", {
        name: "Codex 连接详情",
      });
      const label = state === "saved" ? "账号已保存" : "等待重启";
      expect(within(detail).getAllByText(label).length).toBeGreaterThan(0);
      expect(
        within(detail).getByText("OpenAI · person@example.com"),
      ).toBeVisible();
      expect(within(detail).getByText("DeepSeek API")).toBeVisible();
      expect(within(detail).getByText("已保留")).toBeVisible();
      expect(within(detail).queryByText("已连接")).not.toBeInTheDocument();
      if (state === "pending_restart") {
        expect(within(detail).getByText("配置已写入，等待重启")).toBeVisible();
        expect(
          within(detail).getByText(/当前使用第三方转发（DeepSeek API）/),
        ).toBeVisible();
        expect(
          within(detail).getByText(/完全退出并重新打开 Codex/),
        ).toBeVisible();
      }
      if (state === "saved") {
        expect(
          within(detail).getByText("已保存账号，暂不支持自动同步"),
        ).toBeVisible();
        expect(
          within(detail).getByText(/当前账号仅保存在 FyAgent 中/),
        ).toBeVisible();
      }
      expect(
        screen.getByTestId("managed-auth-overview-summary"),
      ).toHaveTextContent(label);
      expect(screen.getByRole("tab", { name: "软件连接 3/4" })).toBeVisible();
    },
  );

  it("states the next step after a native official Codex save", async () => {
    const pending = managedAuthOverviewFixture();
    Object.assign(pending.connections[0], {
      authStatus: "pending_restart",
      pendingRestart: true,
      requestMode: "official_subscription",
      requestProviderLabel: "OpenAI / Codex 订阅",
      officialSessionPreserved: true,
      reasonCodes: ["pending_restart"],
      allowedActions: ["refresh"],
    });
    const pendingView = renderPage(
      managedPorts({
        getOverview: vi.fn(async () => parseManagedAuthOverview(pending)),
      }),
      "/auth?view=connections&consumer=codex",
    );
    const pendingDetail = await screen.findByRole("region", {
      name: "Codex 连接详情",
    });
    expect(
      within(pendingDetail).getByText("配置已写入，等待重启"),
    ).toBeVisible();
    expect(
      within(pendingDetail).getByText(/将使用此官方账号生效/),
    ).toBeVisible();
    expect(within(pendingDetail).queryByText("已生效")).not.toBeInTheDocument();
    pendingView.unmount();

    const live = managedAuthOverviewFixture();
    Object.assign(live.connections[0], {
      authStatus: "connected",
      pendingRestart: false,
      requestMode: "official_subscription",
      requestProviderLabel: "OpenAI / Codex 订阅",
      officialSessionPreserved: true,
      reasonCodes: [],
      allowedActions: ["refresh"],
    });
    renderPage(
      managedPorts({
        getOverview: vi.fn(async () => parseManagedAuthOverview(live)),
      }),
      "/auth?view=connections&consumer=codex",
    );
    const liveDetail = await screen.findByRole("region", {
      name: "Codex 连接详情",
    });
    expect(within(liveDetail).getByText("已生效")).toBeVisible();
    expect(
      within(liveDetail).getByText(/Codex 已使用此官方账号/),
    ).toBeVisible();
  });

  it("keeps only the selected account quota as stale after a temporary failure", async () => {
    const user = userEvent.setup();
    let failRefresh = false;
    const getAccountQuota = vi.fn(async (accountId: string) => {
      if (failRefresh) {
        throw { contractVersion: 1, reasonCode: "observer_unavailable" };
      }
      return accountQuotaFixture(accountId, {
        checkedAt: new Date().toISOString(),
        windows: [
          {
            windowId: accountId === XAI_ACCOUNT_ID ? "monthly" : "five_hour",
            remainingPercent: accountId === XAI_ACCOUNT_ID ? 41 : 88,
            resetsAt: "2026-09-03T13:00:00Z",
          },
        ],
      });
    });
    renderPage(
      managedPorts({ getAccountQuota }),
      `/auth?view=accounts&account=${OPENAI_ACCOUNT_ID}`,
    );
    const openaiDetail = await screen.findByRole("region", {
      name: "person@example.com 账号详情",
    });
    expect(
      await within(openaiDetail).findByText(/5 小时剩余 88%/),
    ).toBeVisible();
    expect(getAccountQuota).toHaveBeenCalledWith(OPENAI_ACCOUNT_ID);

    await user.click(
      screen.getByTestId(`managed-auth-account-${XAI_ACCOUNT_ID}`),
    );
    const xaiDetail = await screen.findByRole("region", {
      name: "xai@example.com 账号详情",
    });
    expect(await within(xaiDetail).findByText(/每月剩余 41%/)).toBeVisible();
    expect(
      within(xaiDetail).queryByText(/5 小时剩余 88%/),
    ).not.toBeInTheDocument();
    expect(getAccountQuota).toHaveBeenCalledWith(XAI_ACCOUNT_ID);

    expect(within(xaiDetail).queryByText(/过时/)).not.toBeInTheDocument();
    failRefresh = true;
    await user.click(
      within(xaiDetail).getByRole("button", { name: "刷新额度" }),
    );
    expect(
      await within(xaiDetail).findByText(/过时.*每月剩余 41%/),
    ).toBeVisible();
    expect(
      within(xaiDetail).queryByText(/5 小时剩余 88%/),
    ).not.toBeInTheDocument();
  });

  it("reads the verified plan and both subscription windows back into the account list", async () => {
    const getAccountQuota = vi.fn(async (accountId: string) => {
      return accountQuotaFixture(accountId, {
        status: "stale",
        planSummary: "ChatGPT Pro",
        reasonCode: "observer_unavailable",
        windows: [
          { windowId: "five_hour", remainingPercent: 88, resetsAt: null },
          { windowId: "seven_day", remainingPercent: 42, resetsAt: null },
        ],
      });
    });
    renderPage(
      managedPorts({
        getAccountQuota,
      }),
      `/auth?view=accounts&account=${OPENAI_ACCOUNT_ID}`,
    );
    const row = await screen.findByTestId(
      `managed-auth-account-${OPENAI_ACCOUNT_ID}`,
    );
    await waitFor(() =>
      expect(row).toHaveTextContent(/Pro.*过时.*5h余88%.*7d余42%/),
    );
    const detail = screen.getByRole("region", {
      name: "person@example.com 账号详情",
    });
    expect(detail).toHaveTextContent("ChatGPT Pro");
    expect(
      within(detail).getByText(/过时.*5 小时剩余 88%.*7 天剩余 42%/),
    ).toBeVisible();
    expect(getAccountQuota).toHaveBeenCalledTimes(1);
  });

  it("discards a late quota result after switching accounts", async () => {
    const user = userEvent.setup();
    let release!: () => void;
    const slow = new Promise<void>((resolve) => {
      release = resolve;
    });
    const getAccountQuota = vi.fn(async (accountId: string) => {
      if (accountId === OPENAI_ACCOUNT_ID) await slow;
      return accountQuotaFixture(accountId, {
        windows: [
          {
            windowId: "five_hour",
            remainingPercent: accountId === OPENAI_ACCOUNT_ID ? 88 : 12,
            resetsAt: null,
          },
        ],
      });
    });
    renderPage(
      managedPorts({ getAccountQuota }),
      `/auth?view=accounts&account=${OPENAI_ACCOUNT_ID}`,
    );
    await waitFor(() =>
      expect(getAccountQuota).toHaveBeenCalledWith(OPENAI_ACCOUNT_ID),
    );
    await user.click(
      screen.getByTestId(`managed-auth-account-${XAI_ACCOUNT_ID}`),
    );
    const detail = await screen.findByRole("region", {
      name: "xai@example.com 账号详情",
    });
    expect(await within(detail).findByText(/剩余 12%/)).toBeVisible();
    await act(async () => {
      release();
      await slow;
    });
    expect(within(detail).queryByText(/剩余 88%/)).not.toBeInTheDocument();
    expect(within(detail).getByText(/剩余 12%/)).toBeVisible();
    expect(getAccountQuota).toHaveBeenCalledTimes(2);
  });

  it("does not query a sibling for a removed selection and hides windows after reauthentication is required", async () => {
    const user = userEvent.setup();
    const getAccountQuota = vi.fn(async (id: string) =>
      accountQuotaFixture(id, {
        checkedAt: new Date().toISOString(),
      }),
    );
    const removed = renderPage(
      managedPorts({ getAccountQuota }),
      `/auth?view=accounts&account=${COPILOT_ACCOUNT_ID}`,
    );
    await screen.findByTestId(`managed-auth-account-${OPENAI_ACCOUNT_ID}`);
    expect(getAccountQuota).not.toHaveBeenCalled();
    removed.unmount();

    renderPage(
      managedPorts({ getAccountQuota }),
      `/auth?view=accounts&account=${OPENAI_ACCOUNT_ID}`,
    );
    const detail = await screen.findByRole("region", {
      name: "person@example.com 账号详情",
    });
    expect(await within(detail).findByText(/5 小时剩余 88%/)).toBeVisible();
    getAccountQuota.mockRejectedValueOnce({
      contractVersion: 1,
      reasonCode: "requires_reauth",
    });
    await user.click(within(detail).getByRole("button", { name: "刷新额度" }));
    expect(
      await within(detail).findByText("登录已失效，请重新登录。"),
    ).toBeVisible();
    expect(within(detail).queryByText(/剩余 88%/)).not.toBeInTheDocument();
    expect(
      screen.getByTestId(`managed-auth-account-${OPENAI_ACCOUNT_ID}`),
    ).not.toHaveTextContent("88%");
  });

  it("clears old quota on a sibling grant rotation without changing the action revision", async () => {
    const user = userEvent.setup();
    let changed = false;
    const getOverview = vi.fn(async () => {
      const overview = managedAuthOverviewFixture();
      overview.reasonCodes = ["observer_unavailable"];
      Object.assign(overview.accounts[0], {
        quotaRevision: `mr1:${(changed ? "e" : "f").repeat(64)}`,
        quotaSummary: null,
      });
      return overview;
    });
    let release!: () => void;
    const slow = new Promise<void>((done) => {
      release = done;
    });
    const getAccountQuota = vi.fn(async (id: string) => {
      const current = changed;
      if (current) await slow;
      return accountQuotaFixture(id, {
        windows: [
          {
            windowId: "five_hour",
            remainingPercent: current ? 19 : 88,
            resetsAt: null,
          },
        ],
      });
    });
    const previewAccountRemoval = vi.fn(async () => removalPreviewFixture());
    renderPage(
      managedPorts({ getOverview, getAccountQuota, previewAccountRemoval }),
      `/auth?view=accounts&account=${OPENAI_ACCOUNT_ID}`,
    );
    const detail = await screen.findByRole("region", {
      name: "person@example.com 账号详情",
    });
    expect(await within(detail).findByText(/剩余 88%/)).toBeVisible();
    changed = true;
    await user.click(screen.getByRole("button", { name: "刷新状态" }));
    await waitFor(() => expect(getAccountQuota).toHaveBeenCalledTimes(2));
    expect(within(detail).queryByText(/剩余 88%/)).not.toBeInTheDocument();
    await act(async () => {
      release();
      await slow;
    });
    expect(await within(detail).findByText(/剩余 19%/)).toBeVisible();
    await user.click(within(detail).getByRole("button", { name: "移除账号" }));
    await waitFor(() =>
      expect(previewAccountRemoval).toHaveBeenCalledWith(
        OPENAI_ACCOUNT_ID,
        ACCOUNT_REVISION,
      ),
    );
  });

  it("offers account reauthentication when native quota access has expired", async () => {
    const user = userEvent.setup();
    const startLogin = vi.fn(async () =>
      deviceLoginSessionFixture({
        purpose: "reauthenticate",
        consumer: null,
        accountId: OPENAI_ACCOUNT_ID,
      }),
    );
    renderPage(
      managedPorts({
        getAccountQuota: vi.fn(async (accountId) =>
          accountQuotaFixture(accountId, {
            status: "native_refresh_required",
            windows: [],
          }),
        ),
        startLogin,
      }),
      `/auth?view=accounts&account=${OPENAI_ACCOUNT_ID}`,
    );
    expect(await screen.findByText("请重新登录以读取额度")).toBeVisible();
    const detail = screen.getByRole("region", {
      name: "person@example.com 账号详情",
    });
    await user.click(within(detail).getByRole("button", { name: "重新登录" }));
    const dialog = screen.getByRole("dialog", {
      name: "重新登录 person@example.com",
    });
    await user.click(within(dialog).getByRole("button", { name: "下一步" }));
    await user.click(
      await within(dialog).findByRole("button", { name: "继续" }),
    );
    expect(startLogin).toHaveBeenCalledWith({
      provider: "openai",
      purpose: "reauthenticate",
      consumer: null,
      method: "browser_loopback",
      accountId: OPENAI_ACCOUNT_ID,
    });
  });

  it("does not query quota for unsupported accounts or the connections view", async () => {
    const overview = managedAuthOverviewFixture();
    overview.accounts.push({
      accountId: COPILOT_ACCOUNT_ID,
      revision: `mr1:${"d".repeat(64)}`,
      provider: "github_copilot",
      login: "copilot@example.com",
      displayName: null,
      health: "ready",
      isDefault: false,
      lastAuthenticatedAt: "2026-09-01T20:00:00Z",
      connectedConsumerCount: 0,
      planSummary: null,
      quotaSummary: null,
      allowedActions: ["reauthenticate", "remove"],
      reasonCodes: [],
    });
    const getAccountQuota = vi.fn(async (accountId: string) =>
      accountQuotaFixture(accountId),
    );
    const copilotView = renderPage(
      managedPorts({
        getOverview: vi.fn(async () => overview),
        getAccountQuota,
      }),
      `/auth?view=accounts&account=${COPILOT_ACCOUNT_ID}`,
    );
    const copilotDetail = await screen.findByRole("region", {
      name: "copilot@example.com 账号详情",
    });
    expect(within(copilotDetail).getByText("暂不可查")).toBeVisible();
    expect(
      within(copilotDetail).queryByRole("button", { name: "刷新额度" }),
    ).not.toBeInTheDocument();
    expect(getAccountQuota).not.toHaveBeenCalled();
    copilotView.unmount();

    const connectionPorts = managedPorts({ getAccountQuota: vi.fn() });
    renderPage(connectionPorts, "/auth?view=connections&consumer=codex");
    await screen.findByRole("tab", { name: "软件连接 4/4" });
    expect(connectionPorts.managedAuth.getAccountQuota).not.toHaveBeenCalled();
  });

  it("renders a single status badge on a single-connection consumer and avoids duplicate rail badges", async () => {
    renderPage(managedPorts(), "/auth?view=connections&consumer=codex");
    const detail = await screen.findByRole("region", {
      name: "Codex 连接详情",
    });
    expect(within(detail).getAllByText("已连接")).toHaveLength(1);
    const codexRail = screen.getByTestId("managed-auth-consumer-codex");
    expect(within(codexRail).getAllByText(/已连接/)).toHaveLength(1);
    expect(within(codexRail).getByText("已连接")).toBeVisible();
    expect(within(codexRail).queryByText("已连接 1/1")).not.toBeInTheDocument();
    expect(
      within(detail).getByText("当前请求走 DeepSeek API（官方登录已保留）"),
    ).toBeVisible();
    expect(
      within(detail).getAllByRole("button", { name: "切回官方" }),
    ).toHaveLength(1);
  });

  it("does not auto-project on login completion when software is selected and verifies accountId via getOverview", async () => {
    const user = userEvent.setup();
    const overview = managedAuthOverviewFixture();
    overview.accounts[0] = {
      ...overview.accounts[0],
      connectedConsumerCount: 1,
    };
    overview.connections[0] = {
      ...overview.connections[0],
      accountId: null,
      authStatus: "disconnected",
      requestMode: "official_subscription",
      requestProviderLabel: "openai",
      allowedActions: ["connect_account", "refresh"],
    };
    const completedSession = {
      ...deviceLoginSessionFixture(),
      stage: "completed" as const,
      terminal: true,
      accountId: OPENAI_ACCOUNT_ID,
      connectionId: overview.connections[0].connectionId,
      canCancel: false,
      canRetry: false,
      canSwitchToDeviceCode: false,
    };
    const getOverview = vi.fn(async () => parseManagedAuthOverview(overview));
    const startLogin = vi.fn(async () => completedSession);
    const previewConnectionAction = vi.fn(async (request) =>
      connectionPreviewFixture(request),
    );
    const applyConnectionAction = vi.fn(async () => mutationResultFixture());
    renderPage(
      managedPorts({
        getOverview,
        startLogin,
        previewConnectionAction,
        applyConnectionAction,
      }),
      "/auth?view=accounts",
    );

    await user.click(await screen.findByRole("button", { name: "添加账号" }));
    const dialog = screen.getByRole("dialog", { name: "添加官方账号" });
    await user.click(within(dialog).getByRole("button", { name: "下一步" }));
    await user.click(within(dialog).getByRole("radio", { name: "连接 Codex" }));
    const confirmCheckbox = within(dialog).getByRole("checkbox", {
      name: "授权完成后打开连接确认",
    });
    expect(confirmCheckbox).not.toBeChecked();

    await user.click(within(dialog).getByRole("button", { name: "下一步" }));
    await user.click(within(dialog).getByRole("button", { name: "继续" }));

    expect(await within(dialog).findByText("账号已保存")).toBeVisible();
    await waitFor(() =>
      expect(getOverview.mock.calls.length).toBeGreaterThanOrEqual(2),
    );
    expect(previewConnectionAction).not.toHaveBeenCalled();
    expect(applyConnectionAction).not.toHaveBeenCalled();
  });

  it("hands off to independent ConnectionActionDialog confirmation when opted in and overview confirms accountId", async () => {
    const user = userEvent.setup();
    const overview = managedAuthOverviewFixture();
    overview.accounts[0] = {
      ...overview.accounts[0],
      connectedConsumerCount: 1,
    };
    overview.connections[0] = {
      ...overview.connections[0],
      accountId: null,
      authStatus: "disconnected",
      requestMode: "third_party_api",
      requestProviderLabel: "DeepSeek API",
      allowedActions: ["connect_account", "refresh"],
    };
    const completedSession = {
      ...deviceLoginSessionFixture(),
      stage: "completed" as const,
      terminal: true,
      accountId: OPENAI_ACCOUNT_ID,
      connectionId: overview.connections[0].connectionId,
      canCancel: false,
      canRetry: false,
      canSwitchToDeviceCode: false,
    };
    const applyConnectionAction = vi.fn(async () => mutationResultFixture());
    renderPage(
      managedPorts({
        getOverview: vi.fn(async () => parseManagedAuthOverview(overview)),
        startLogin: vi.fn(async () => completedSession),
        applyConnectionAction,
      }),
      "/auth?view=connections&consumer=codex",
    );

    await user.click(await screen.findByRole("button", { name: "添加账号" }));
    const dialog = screen.getByRole("dialog", { name: "添加官方账号" });
    await user.click(
      within(dialog).getByRole("checkbox", {
        name: "授权完成后打开连接确认",
      }),
    );
    await user.click(within(dialog).getByRole("button", { name: "下一步" }));
    await user.click(within(dialog).getByRole("button", { name: "继续" }));

    const confirmDialog = await screen.findByRole("dialog", {
      name: "连接 Codex 账号",
    });
    expect(confirmDialog).toBeVisible();
    expect(applyConnectionAction).not.toHaveBeenCalled();
  });

  it("hands off to switch confirmation on OpenCode when opted in and never writes automatically", async () => {
    const user = userEvent.setup();
    const overview = managedAuthOverviewFixture();
    overview.accounts[0] = {
      ...overview.accounts[0],
      connectedConsumerCount: 3,
    };
    overview.accounts[1] = {
      ...overview.accounts[1],
      connectedConsumerCount: 1,
    };
    overview.connections[3] = {
      ...overview.connections[3],
      provider: "openai",
      accountId: OPENAI_ACCOUNT_ID,
      authStatus: "connected",
      allowedActions: ["switch_account", "disconnect", "refresh"],
    };
    const completedSession = {
      ...deviceLoginSessionFixture({
        provider: "openai",
        consumer: "opencode",
      }),
      stage: "completed" as const,
      terminal: true,
      accountId: OPENAI_ACCOUNT_ID,
      connectionId: overview.connections[3].connectionId,
      canCancel: false,
      canRetry: false,
      canSwitchToDeviceCode: false,
    };
    const applyConnectionAction = vi.fn(async () => mutationResultFixture());
    renderPage(
      managedPorts({
        getOverview: vi.fn(async () => parseManagedAuthOverview(overview)),
        startLogin: vi.fn(async () => completedSession),
        applyConnectionAction,
      }),
      "/auth?view=connections&consumer=opencode",
    );

    await user.click(await screen.findByRole("button", { name: "添加账号" }));
    const dialog = screen.getByRole("dialog", { name: "添加官方账号" });
    await user.click(
      within(dialog).getByRole("checkbox", {
        name: "授权完成后打开连接确认",
      }),
    );
    await user.click(within(dialog).getByRole("button", { name: "下一步" }));
    await user.click(within(dialog).getByRole("button", { name: "继续" }));

    expect(
      await screen.findByRole("dialog", { name: "切换 OpenCode Desktop 账号" }),
    ).toBeVisible();
    expect(applyConnectionAction).not.toHaveBeenCalled();
  });

  it("preserves opted-in confirmation handoff across retries while hiding it for FyAgent Local Proxy", async () => {
    const user = userEvent.setup();
    const overview = managedAuthOverviewFixture();
    overview.accounts[0] = {
      ...overview.accounts[0],
      connectedConsumerCount: 1,
    };
    overview.connections[0] = {
      ...overview.connections[0],
      accountId: null,
      authStatus: "disconnected",
      requestMode: "official_subscription",
      requestProviderLabel: "openai",
      allowedActions: ["connect_account", "refresh"],
    };
    const expiredSession = {
      ...deviceLoginSessionFixture(),
      stage: "expired" as const,
      terminal: true,
      canCancel: false,
      canRetry: true,
      canSwitchToDeviceCode: false,
      reasonCode: "device_code_expired" as const,
    };
    const completedSession = {
      ...deviceLoginSessionFixture(),
      stage: "completed" as const,
      terminal: true,
      accountId: OPENAI_ACCOUNT_ID,
      connectionId: overview.connections[0].connectionId,
      canCancel: false,
      canRetry: false,
      canSwitchToDeviceCode: false,
    };
    const startLogin = vi
      .fn()
      .mockResolvedValueOnce(expiredSession)
      .mockResolvedValueOnce(completedSession);
    const applyConnectionAction = vi.fn(async () => mutationResultFixture());
    renderPage(
      managedPorts({
        getOverview: vi.fn(async () => parseManagedAuthOverview(overview)),
        startLogin,
        applyConnectionAction,
      }),
      "/auth?view=accounts",
    );

    await user.click(await screen.findByRole("button", { name: "添加账号" }));
    const dialog = screen.getByRole("dialog", { name: "添加官方账号" });
    await user.click(within(dialog).getByRole("button", { name: "下一步" }));

    // FyAgent Local Proxy has no direct bind action and must not offer confirmation handoff.
    await user.click(
      within(dialog).getByRole("radio", { name: "连接 FyAgent Local Proxy" }),
    );
    expect(
      within(dialog).queryByRole("checkbox", {
        name: "授权完成后打开连接确认",
      }),
    ).not.toBeInTheDocument();

    await user.click(within(dialog).getByRole("radio", { name: "连接 Codex" }));
    const confirmCheckbox = within(dialog).getByRole("checkbox", {
      name: "授权完成后打开连接确认",
    });
    expect(confirmCheckbox).not.toBeChecked();
    await user.click(confirmCheckbox);
    expect(confirmCheckbox).toBeChecked();

    await user.click(within(dialog).getByRole("button", { name: "下一步" }));
    await user.click(within(dialog).getByRole("button", { name: "继续" }));

    await user.click(
      await within(dialog).findByRole("button", { name: "重新登录" }),
    );

    expect(
      await screen.findByRole("dialog", { name: "连接 Codex 账号" }),
    ).toBeVisible();
    expect(applyConnectionAction).not.toHaveBeenCalled();
  });

  it("shows the inline 切回官方 button on ConnectionsView when native Codex only advertises connect_account", async () => {
    const overview = managedAuthOverviewFixture();
    overview.accounts[0] = {
      ...overview.accounts[0],
      connectedConsumerCount: 1,
    };
    overview.connections[0] = {
      ...overview.connections[0],
      accountId: null,
      authStatus: "disconnected",
      requestMode: "third_party_api",
      requestProviderLabel: "DeepSeek API",
      officialSessionPreserved: false,
      allowedActions: ["refresh", "connect_account"],
    };
    renderPage(
      managedPorts({
        getOverview: vi.fn(async () => parseManagedAuthOverview(overview)),
      }),
      "/auth?view=connections&consumer=codex",
    );

    const detail = await screen.findByRole("region", {
      name: "Codex 连接详情",
    });
    expect(
      within(detail).getAllByRole("button", { name: "切回官方" }),
    ).toHaveLength(1);
    expect(
      within(detail).queryByRole("button", { name: "连接账号" }),
    ).not.toBeInTheDocument();
  });

  it("shows pending verification without auto-projecting when getOverview omits the completed accountId", async () => {
    const user = userEvent.setup();
    const beforeOverview = managedAuthOverviewFixture();
    beforeOverview.accounts = [];
    beforeOverview.connections = beforeOverview.connections.map((item) => ({
      ...item,
      accountId: null,
      authStatus: "disconnected",
      requestMode: "none",
      requestProviderLabel: null,
      allowedActions:
        item.consumer === "codex"
          ? ["connect_account", "refresh"]
          : ["refresh"],
    }));
    const confirmedOverview = managedAuthOverviewFixture();
    confirmedOverview.accounts[0] = {
      ...confirmedOverview.accounts[0],
      connectedConsumerCount: 1,
    };
    confirmedOverview.connections[0] = {
      ...confirmedOverview.connections[0],
      accountId: null,
      authStatus: "disconnected",
      allowedActions: ["connect_account", "refresh"],
    };
    const completedSession = {
      ...deviceLoginSessionFixture(),
      stage: "completed" as const,
      terminal: true,
      accountId: OPENAI_ACCOUNT_ID,
      connectionId: beforeOverview.connections[0].connectionId,
      canCancel: false,
      canRetry: false,
      canSwitchToDeviceCode: false,
    };
    const getOverview = vi
      .fn()
      .mockResolvedValueOnce(parseManagedAuthOverview(beforeOverview))
      .mockResolvedValueOnce(parseManagedAuthOverview(beforeOverview))
      .mockResolvedValueOnce(parseManagedAuthOverview(confirmedOverview));
    const applyConnectionAction = vi.fn(async () => mutationResultFixture());
    renderPage(
      managedPorts({
        getOverview,
        startLogin: vi.fn(async () => completedSession),
        applyConnectionAction,
      }),
      "/auth?view=connections&consumer=codex",
    );

    await user.click(await screen.findByRole("button", { name: "添加账号" }));
    const dialog = screen.getByRole("dialog", { name: "添加官方账号" });
    await user.click(
      within(dialog).getByRole("checkbox", {
        name: "授权完成后打开连接确认",
      }),
    );
    await user.click(within(dialog).getByRole("button", { name: "下一步" }));
    await user.click(within(dialog).getByRole("button", { name: "继续" }));

    expect(
      await within(dialog).findByRole("heading", { name: "账号状态待核验" }),
    ).toBeVisible();
    expect(applyConnectionAction).not.toHaveBeenCalled();
    expect(
      screen.queryByRole("dialog", { name: "连接 Codex 账号" }),
    ).not.toBeInTheDocument();

    await user.click(within(dialog).getByRole("button", { name: "重新核验" }));
    expect(
      await screen.findByRole("dialog", { name: "连接 Codex 账号" }),
    ).toBeVisible();
    expect(applyConnectionAction).not.toHaveBeenCalled();
  });

  it.each(["continue", "reopen"] as const)(
    "AC-3: recovers the matching login on %s after a lost start reply without focus events",
    async (action) => {
      const user = userEvent.setup();
      const session = deviceLoginSessionFixture();
      const other = deviceLoginSessionFixture({
        sessionId: OPERATION_ID,
        provider: "xai",
        purpose: "save_only",
        consumer: null,
        userCode: "OTHER-CODE",
        officialHost: "auth.x.ai",
        verificationUri: "https://auth.x.ai/device",
      });
      let created = false;
      const startLogin = vi.fn(async () => {
        created = true;
        throw new Error("private-start-error");
      });
      const getOverview = vi.fn(async () =>
        parseManagedAuthOverview({
          ...managedAuthOverviewFixture(),
          activeSessions: created ? [other, session] : [],
        }),
      );
      const getLoginSession = vi.fn(async () => session);
      renderPage(
        managedPorts({ startLogin, getOverview, getLoginSession }),
        "/auth?view=connections&consumer=codex",
      );
      const origin = await screen.findByRole("button", { name: "添加账号" });
      await user.click(origin);
      let dialog = screen.getByRole("dialog", { name: "添加官方账号" });
      await user.click(
        within(dialog).getByRole("radio", { name: "设备码登录" }),
      );
      await user.click(within(dialog).getByRole("button", { name: "下一步" }));
      await user.click(within(dialog).getByRole("button", { name: "继续" }));
      expect(await within(dialog).findByText("请稍后重试。")).toBeVisible();
      const reads = getOverview.mock.calls.length;
      if (action === "continue") {
        await user.click(within(dialog).getByRole("button", { name: "继续" }));
      } else {
        await user.keyboard("{Escape}");
        await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
        await user.click(origin);
        dialog = await screen.findByRole("dialog", { name: "添加官方账号" });
      }
      expect(startLogin).toHaveBeenCalledTimes(1);
      expect(getOverview).toHaveBeenCalledTimes(reads + 1);
      expect(await within(dialog).findByText("ABCD-EFGH")).toBeVisible();
      expect(within(dialog).queryByText("OTHER-CODE")).toBeNull();
      expect(dialog).not.toHaveTextContent("private-start-error");
      expect(getLoginSession).not.toHaveBeenCalledWith(other.sessionId);
    },
  );

  it("AC-3: queries getLoginSession by the same sessionId when collapsing and reopening an active login without calling startLogin again", async () => {
    const user = userEvent.setup();
    const activeSession = deviceLoginSessionFixture();
    const startLogin = vi.fn(async () => activeSession);
    const getLoginSession = vi.fn(async () => activeSession);
    renderPage(
      managedPorts({ startLogin, getLoginSession }),
      "/auth?view=connections&consumer=codex",
    );

    await user.click(await screen.findByRole("button", { name: "添加账号" }));
    const dialog = screen.getByRole("dialog", { name: "添加官方账号" });
    await user.click(within(dialog).getByRole("radio", { name: "设备码登录" }));
    await user.click(within(dialog).getByRole("button", { name: "下一步" }));
    await user.click(within(dialog).getByRole("button", { name: "继续" }));
    expect(await within(dialog).findByText("ABCD-EFGH")).toBeVisible();
    expect(startLogin).toHaveBeenCalledTimes(1);

    await user.click(within(dialog).getByRole("button", { name: "后台继续" }));
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );

    await user.click(screen.getByRole("button", { name: "继续登录" }));
    await waitFor(() =>
      expect(getLoginSession).toHaveBeenCalledWith(activeSession.sessionId),
    );
    expect(startLogin).toHaveBeenCalledTimes(1);
    expect(screen.getByRole("dialog", { name: "添加官方账号" })).toBeVisible();
  });

  it("AC-1/AC-4/AC-5: renders single empty CTA, removable filter chip, BrandIconFrame, honest Grok Build status, OpenAI normalization, and direct login CTA", async () => {
    const user = userEvent.setup();
    const overview = managedAuthOverviewFixture();
    overview.accounts = [];
    overview.connections = [
      {
        ...overview.connections[0],
        accountId: null,
        authStatus: "disconnected",
        requestMode: "official_subscription",
        requestProviderLabel: "openai",
        officialSessionPreserved: false,
        allowedActions: ["refresh"],
        reasonCodes: [],
      },
      {
        ...overview.connections[1],
        accountId: null,
        authStatus: "disconnected",
        requestMode: "none",
        requestProviderLabel: null,
        allowedActions: ["refresh"],
        reasonCodes: [],
      },
      {
        ...overview.connections[2],
        accountId: null,
        authStatus: "disconnected",
        requestMode: "unknown",
        requestProviderLabel: null,
        allowedActions: ["refresh", "open_consumer"],
        reasonCodes: ["native_projection_unavailable"],
      },
      {
        ...overview.connections[3],
        accountId: null,
        authStatus: "disconnected",
        requestMode: "unknown",
        requestProviderLabel: null,
        allowedActions: ["refresh"],
        reasonCodes: [],
      },
    ];
    renderPage(
      managedPorts({
        getOverview: vi.fn(async () => parseManagedAuthOverview(overview)),
      }),
      "/auth?view=accounts&consumer=codex",
    );

    // Single primary Add Account CTA on zero-account Accounts tab + removable filter chip
    const addButtons = await screen.findAllByRole("button", {
      name: "添加账号",
    });
    expect(addButtons).toHaveLength(1);
    const chip = screen.getByRole("button", { name: "清除筛选：Codex" });
    expect(chip).toBeVisible();
    await user.click(chip);
    expect(
      screen.queryByRole("button", { name: "清除筛选：Codex" }),
    ).not.toBeInTheDocument();
    expect(screen.getByText("还没有官方账号")).toBeVisible();

    // Switch to Connections tab: idle Proxy hidden, 0/3 count, BrandIconFrame images
    await user.click(screen.getByRole("tab", { name: "软件连接 0/3" }));
    const listRegion = await screen.findByRole("region", {
      name: "软件连接列表",
    });
    expect(
      within(listRegion).queryByTestId("managed-auth-consumer-fyagent_proxy"),
    ).not.toBeInTheDocument();
    expect(listRegion.querySelectorAll(".fy-catalog-brand-frame").length).toBe(
      3,
    );
    expect(listRegion.querySelectorAll(".fy-auth-consumer-mark").length).toBe(
      0,
    );

    // Codex detail: normalized "OpenAI", "未保留", direct "登录 OpenAI 账号" CTA
    const codexDetail = screen.getByRole("region", { name: "Codex 连接详情" });
    expect(
      within(codexDetail).getAllByText("OpenAI", { exact: true }),
    ).toHaveLength(2);
    expect(
      codexDetail.querySelector(".fy-auth-source-value"),
    ).toHaveTextContent(/^OpenAI$/);
    expect(within(codexDetail).queryByText("openai")).not.toBeInTheDocument();
    expect(within(codexDetail).getByText("未保留")).toBeVisible();
    const directLoginBtn = within(codexDetail).getByRole("button", {
      name: "登录 OpenAI 账号",
    });
    expect(directLoginBtn).toBeVisible();
    await user.click(directLoginBtn);
    const codexDialog = screen.getByRole("dialog", { name: "添加官方账号" });
    expect(
      within(codexDialog).getByRole("radio", { name: "连接 Codex" }),
    ).toBeChecked();
    await user.click(within(codexDialog).getByRole("button", { name: "取消" }));
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );

    // Grok Build detail: honest "未连接", in-app guidance, "打开 Grok Build", no "账号已登录", neutral unconfigured badge
    await user.click(screen.getByTestId("managed-auth-consumer-grokbuild"));
    const grokDetail = await screen.findByRole("region", {
      name: "Grok Build 连接详情",
    });
    expect(grokDetail).not.toHaveTextContent("账号已登录");
    expect(grokDetail).toHaveTextContent("请在 Grok Build 应用内完成官方登录");
    expect(
      within(grokDetail).getByRole("button", { name: "打开 Grok Build" }),
    ).toBeVisible();
    expect(within(grokDetail).queryByText("来源未知")).not.toBeInTheDocument();

    // Clicking top Add Account on Grok Build renders valid in-app guidance + Cancel
    await user.click(screen.getByRole("button", { name: "添加账号" }));
    const grokDialog = screen.getByRole("dialog", { name: "添加官方账号" });
    expect(grokDialog).toHaveTextContent("请在 Grok Build 应用内完成官方登录");
    expect(
      within(grokDialog).getByRole("button", { name: "取消" }),
    ).toBeVisible();
  });

  it("Review-1: collapsed banner does not claim 账号已保存 when background completed login fails overview readback", async () => {
    const user = userEvent.setup();
    const overviewWithoutAccount = managedAuthOverviewFixture();
    overviewWithoutAccount.accounts = [];
    overviewWithoutAccount.connections = overviewWithoutAccount.connections.map(
      (item) => ({
        ...item,
        accountId: null,
        authStatus: "disconnected",
        requestMode: "none",
        requestProviderLabel: null,
      }),
    );
    const awaiting = deviceLoginSessionFixture({ stage: "awaiting_user" });
    const completed = deviceLoginSessionFixture({
      stage: "completed",
      terminal: true,
      canCancel: false,
      canRetry: false,
      canSwitchToDeviceCode: false,
      accountId: OPENAI_ACCOUNT_ID,
    });
    let pollStep = 0;
    const getLoginSession = vi.fn(async () => {
      pollStep += 1;
      return pollStep >= 1 ? completed : awaiting;
    });
    renderPage(
      managedPorts({
        getOverview: vi.fn(async () =>
          parseManagedAuthOverview(overviewWithoutAccount),
        ),
        startLogin: vi.fn(async () => awaiting),
        getLoginSession,
      }),
      "/auth?view=connections&consumer=codex",
    );

    await user.click(await screen.findByRole("button", { name: "添加账号" }));
    const dialog = screen.getByRole("dialog", { name: "添加官方账号" });
    await user.click(within(dialog).getByRole("radio", { name: "设备码登录" }));
    await user.click(within(dialog).getByRole("button", { name: "下一步" }));
    await user.click(within(dialog).getByRole("button", { name: "继续" }));
    expect(await within(dialog).findByText("ABCD-EFGH")).toBeVisible();

    // Collapse dialog while session completes in background
    await user.click(within(dialog).getByRole("button", { name: "后台继续" }));
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );

    // Wait for background poll to finish and overview readback (which omits accountId) to settle
    expect(
      await screen.findByText("账号状态待核验", {}, { timeout: 3_000 }),
    ).toBeVisible();
    expect(screen.queryByText("账号已保存")).not.toBeInTheDocument();
  });

  it("resumes reauthentication for the original account and rejects a different completed identity", async () => {
    const user = userEvent.setup();
    const overview = managedAuthOverviewFixture();
    const active = deviceLoginSessionFixture({
      purpose: "reauthenticate",
      consumer: null,
      accountId: OPENAI_ACCOUNT_ID,
    });
    overview.activeSessions = [active];
    const startLogin = vi.fn();
    const applyConnectionAction = vi.fn();
    renderPage(
      managedPorts({
        getOverview: vi.fn(async () => overview),
        getLoginSession: vi.fn(async () => ({
          ...active,
          stage: "completed" as const,
          accountId: `ma1:${"e".repeat(32)}`,
          terminal: true,
          canCancel: false,
        })),
        startLogin,
        applyConnectionAction,
      }),
      `/auth?view=accounts&account=${XAI_ACCOUNT_ID}`,
    );
    await user.click(await screen.findByRole("button", { name: "继续登录" }));
    const dialog = await screen.findByRole("dialog", {
      name: "重新登录 person@example.com",
    });
    expect(await within(dialog).findByText(/原账号不一致/)).toBeVisible();
    expect(dialog).not.toHaveTextContent("账号已保存");
    expect(startLogin).not.toHaveBeenCalled();
    expect(applyConnectionAction).not.toHaveBeenCalled();
  });

  it("Review-3: does not let cached overview activeSessions regress a live session after stage advance or method switch", async () => {
    const user = userEvent.setup();
    const cachedBrowserSession = deviceLoginSessionFixture({
      method: "browser_loopback",
      stage: "awaiting_user",
      canSwitchToDeviceCode: true,
      userCode: null,
      verificationUri: null,
      expiresAt: null,
    });
    const switchedDeviceSession = deviceLoginSessionFixture({
      method: "device_code",
      stage: "awaiting_user",
      canSwitchToDeviceCode: false,
    });
    const exchangingSession = deviceLoginSessionFixture({
      method: "device_code",
      stage: "exchanging_code",
      canSwitchToDeviceCode: false,
    });
    const overview = managedAuthOverviewFixture();
    overview.activeSessions = [cachedBrowserSession];

    let pollCount = 0;
    const getLoginSession = vi.fn(async () => {
      pollCount += 1;
      if (pollCount === 1) return cachedBrowserSession;
      return exchangingSession;
    });
    const switchLoginMethod = vi.fn(async () => switchedDeviceSession);
    renderPage(
      managedPorts({
        getOverview: vi.fn(async () => parseManagedAuthOverview(overview)),
        getLoginSession,
        switchLoginMethod,
      }),
    );

    await user.click(await screen.findByRole("button", { name: "继续登录" }));
    const dialog = screen.getByRole("dialog", { name: "添加官方账号" });
    await user.click(
      await within(dialog).findByRole("button", { name: "改用设备码" }),
    );
    expect(await within(dialog).findByText("ABCD-EFGH")).toBeVisible();

    // Next poll advances to exchanging_code; cached overview (awaiting_user/browser_loopback) must NOT overwrite it.
    expect(
      await within(dialog).findByRole(
        "heading",
        { name: "正在确认官方登录" },
        { timeout: 3_000 },
      ),
    ).toBeVisible();
    expect(
      within(dialog).queryByRole("button", { name: "改用设备码" }),
    ).not.toBeInTheDocument();
  });

  it("Review-6a: deferred getOverview from a superseded draft retry cannot overwrite a new draft's xAI selection via React Query", async () => {
    const user = userEvent.setup();
    const initialUnavailable = managedAuthOverviewFixture();
    initialUnavailable.providers = initialUnavailable.providers.map((item) =>
      item.provider === "openai"
        ? { ...item, available: false, loginMethods: [] }
        : item,
    );
    const staleOpenAiOnly = managedAuthOverviewFixture();
    staleOpenAiOnly.providers = staleOpenAiOnly.providers.map((item) =>
      item.provider === "openai"
        ? item
        : { ...item, available: false, loginMethods: [] },
    );

    let resolveDeferredOverview!: (
      value: ReturnType<typeof managedAuthOverviewFixture>,
    ) => void;
    const getOverview = vi
      .fn()
      .mockResolvedValueOnce(parseManagedAuthOverview(initialUnavailable))
      .mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            resolveDeferredOverview = resolve;
          }),
      );
    renderPage(
      managedPorts({ getOverview }),
      `/auth?view=accounts&account=${OPENAI_ACCOUNT_ID}`,
    );

    // 1. Open reauth for OpenAI (unavailable) -> click 刷新状态 (fires deferred getOverview #2 in g1)
    const detail = await screen.findByRole("region", {
      name: "person@example.com 账号详情",
    });
    await user.click(within(detail).getByRole("button", { name: "重新登录" }));
    const reauthDialog = screen.getByRole("dialog", {
      name: "重新登录 person@example.com",
    });
    await user.click(
      within(reauthDialog).getByRole("button", { name: "刷新状态" }),
    );
    expect(getOverview).toHaveBeenCalledTimes(2);

    // 2. Cancel reauth, open fresh Add Account draft (g2), select xAI
    await user.click(
      within(reauthDialog).getByRole("button", { name: "取消" }),
    );
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );
    await user.click(screen.getByRole("button", { name: "添加账号" }));
    const addDialog = screen.getByRole("dialog", { name: "添加官方账号" });
    await user.click(within(addDialog).getByRole("button", { name: /xAI/ }));
    expect(
      within(addDialog).getByRole("button", { name: /xAI/ }),
    ).toHaveAttribute("aria-pressed", "true");

    // 3. Stale deferred getOverview #2 from g1 finally resolves with OpenAI-only (xAI unavailable)
    await act(async () => {
      resolveDeferredOverview(parseManagedAuthOverview(staleOpenAiOnly));
      await Promise.resolve();
    });

    // xAI selection in g2 MUST remain intact!
    await user.click(within(addDialog).getByRole("button", { name: "下一步" }));
    expect(addDialog).toHaveTextContent("xAI 设备码账号");
  });

  it("Review-6b: reopening an active login sends only one getLoginSession call and never discards it with a duplicate call", async () => {
    const user = userEvent.setup();
    const activeSession = deviceLoginSessionFixture();
    const updatedSession = deviceLoginSessionFixture({
      stage: "exchanging_code",
    });
    const getLoginSession = vi
      .fn()
      .mockResolvedValueOnce(updatedSession)
      .mockRejectedValueOnce({
        contractVersion: 1,
        reasonCode: "observer_unavailable",
      });
    renderPage(
      managedPorts({
        startLogin: vi.fn(async () => activeSession),
        getLoginSession,
      }),
      "/auth?view=connections&consumer=codex",
    );

    await user.click(await screen.findByRole("button", { name: "添加账号" }));
    const dialog = screen.getByRole("dialog", { name: "添加官方账号" });
    await user.click(within(dialog).getByRole("radio", { name: "设备码登录" }));
    await user.click(within(dialog).getByRole("button", { name: "下一步" }));
    await user.click(within(dialog).getByRole("button", { name: "继续" }));
    expect(await within(dialog).findByText("ABCD-EFGH")).toBeVisible();

    await user.click(within(dialog).getByRole("button", { name: "后台继续" }));
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );

    await user.click(screen.getByRole("button", { name: "继续登录" }));
    const reopened = screen.getByRole("dialog", { name: "添加官方账号" });
    expect(
      await within(reopened).findByRole("heading", {
        name: "正在确认官方登录",
      }),
    ).toBeVisible();
    expect(getLoginSession).toHaveBeenCalledTimes(1);
    expect(reopened).not.toHaveTextContent("暂时无法读取最新状态");
  });

  it("Review-7: rejects identity mismatch on reauth and refuses confirmation handoff when target account is unhealthy so Account B is never silently preselected", async () => {
    const user = userEvent.setup();
    const otherOpenAiId = `ma1:${"e".repeat(32)}`;
    const twoOpenAiOverview = managedAuthOverviewFixture();
    twoOpenAiOverview.accounts.push({
      ...twoOpenAiOverview.accounts[0],
      accountId: otherOpenAiId,
      revision: `mr1:${"9".repeat(64)}`,
      login: "other-openai@example.com",
      isDefault: false,
      connectedConsumerCount: 0,
      health: "ready",
    });

    // Part A: Reauthenticating Account A (OPENAI_ACCOUNT_ID) but backend returns Account B (otherOpenAiId)
    const mismatchedReauth = deviceLoginSessionFixture({
      purpose: "reauthenticate",
      consumer: null,
      stage: "completed",
      terminal: true,
      canCancel: false,
      canRetry: false,
      canSwitchToDeviceCode: false,
      accountId: otherOpenAiId,
    });
    const partA = renderPage(
      managedPorts({
        getOverview: vi.fn(async () =>
          parseManagedAuthOverview(twoOpenAiOverview),
        ),
        startLogin: vi.fn(async () => mismatchedReauth),
      }),
      `/auth?view=accounts&account=${OPENAI_ACCOUNT_ID}`,
    );
    const detail = await screen.findByRole("region", {
      name: "person@example.com 账号详情",
    });
    await user.click(within(detail).getByRole("button", { name: "重新登录" }));
    const reauthDialog = screen.getByRole("dialog", {
      name: "重新登录 person@example.com",
    });
    await user.click(
      within(reauthDialog).getByRole("button", { name: "下一步" }),
    );
    await user.click(
      within(reauthDialog).getByRole("button", { name: "继续" }),
    );
    expect(
      await within(reauthDialog).findByRole("heading", {
        name: "账号状态待核验",
      }),
    ).toBeVisible();
    expect(reauthDialog).toHaveTextContent("原账号不一致");
    expect(reauthDialog).not.toHaveTextContent("账号已保存");
    partA.unmount();

    // Part B: connect_consumer completes with Account A, but overview shows Account A still requires_reauth while Account B is ready.
    // Must NOT hand off to ConnectionActionDialog (which would silently preselect Account B).
    const unhealthyAOverview = structuredClone(twoOpenAiOverview);
    unhealthyAOverview.accounts[0].health = "requires_reauth";
    unhealthyAOverview.accounts[0].connectedConsumerCount = 1;
    unhealthyAOverview.connections[0] = {
      ...unhealthyAOverview.connections[0],
      accountId: null,
      authStatus: "disconnected",
      allowedActions: ["connect_account", "refresh"],
    };
    const completedUnhealthyA = deviceLoginSessionFixture({
      stage: "completed",
      terminal: true,
      canCancel: false,
      canRetry: false,
      canSwitchToDeviceCode: false,
      accountId: OPENAI_ACCOUNT_ID,
      connectionId: unhealthyAOverview.connections[0].connectionId,
    });
    const applyConnectionAction = vi.fn();
    renderPage(
      managedPorts({
        getOverview: vi.fn(async () =>
          parseManagedAuthOverview(unhealthyAOverview),
        ),
        startLogin: vi.fn(async () => completedUnhealthyA),
        applyConnectionAction,
      }),
      "/auth?view=connections&consumer=codex",
    );
    await user.click(await screen.findByRole("button", { name: "添加账号" }));
    const addDialog = screen.getByRole("dialog", { name: "添加官方账号" });
    await user.click(
      within(addDialog).getByRole("checkbox", {
        name: "授权完成后打开连接确认",
      }),
    );
    await user.click(within(addDialog).getByRole("button", { name: "下一步" }));
    await user.click(within(addDialog).getByRole("button", { name: "继续" }));

    expect(
      await within(addDialog).findByRole("heading", { name: "账号状态待核验" }),
    ).toBeVisible();
    expect(
      screen.queryByRole("dialog", { name: "连接 Codex 账号" }),
    ).not.toBeInTheDocument();
    expect(applyConnectionAction).not.toHaveBeenCalled();
  });

  it("opens SourceSetupDialog from AuthPage (even with zero accounts) to launch LoginDialog or route single-target API key setup cleanly", async () => {
    const user = userEvent.setup();
    const emptyOverview = managedAuthOverviewFixture();
    emptyOverview.accounts = [];
    const startLogin = vi.fn();
    renderPage(
      managedPorts({
        getOverview: vi.fn(async () => emptyOverview),
        startLogin,
      }),
      "/auth?agentReturn=codex&agentSection=models",
    );

    const trigger = await screen.findByRole("button", { name: "新增来源" });
    await user.click(trigger);
    const dialog = await screen.findByRole("dialog", { name: "新增来源" });
    await user.click(
      within(dialog).getByRole("button", { name: "打开官方登录引导" }),
    );

    const loginDialog = await screen.findByRole("dialog", {
      name: "添加官方账号",
    });
    expect(loginDialog).toBeVisible();
    expect(startLogin).not.toHaveBeenCalled();

    await user.click(within(loginDialog).getByRole("button", { name: "取消" }));
    await waitFor(() => {
      expect(
        screen.queryByRole("dialog", { name: "添加官方账号" }),
      ).not.toBeInTheDocument();
    });

    await user.click(trigger);
    const secondDialog = await screen.findByRole("dialog", {
      name: "新增来源",
    });
    await user.click(
      within(secondDialog).getByRole("radio", { name: /填自己的 API Key/ }),
    );
    await user.click(
      within(secondDialog).getByRole("radio", {
        name: /为单款软件单独填写 API Key/,
      }),
    );
    await user.click(
      within(secondDialog).getByRole("radio", { name: "Codex" }),
    );
    await user.click(
      within(secondDialog).getByRole("button", {
        name: "新建 Codex 空白 API Key 来源",
      }),
    );

    expect(screen.getByTestId("test-location").textContent).toBe(
      "/connections/sources/models?target=codex&agentReturn=codex&agentSection=models",
    );
  });
});
