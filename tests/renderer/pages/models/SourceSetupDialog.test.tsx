import type { CSSProperties, ReactNode } from "react";
import {
  QueryClient,
  QueryClientProvider,
  useQueryClient,
} from "@tanstack/react-query";
import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { StrictMode } from "react";
import { createMemoryRouter, RouterProvider } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { appRoutes } from "@/app/router";
import { prefetchPrimaryRoutes } from "@/app/primaryPages";
import { PresetBatchDrawer } from "@/pages/models/PresetBatchDrawer";
import {
  SourceSetupDialog,
  clearPendingSourceSetupHandoff,
  enqueueSourceSetupHandoff,
} from "@/pages/models/SourceSetupDialog";
import type { ManagedAuthOverview } from "@/shared/features/managed-auth";
import type { FeaturePorts } from "@/shared/features/ports";
import { FeatureProvider } from "@/shared/features/provider";
import { featureKeys } from "@/shared/features/queries";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import * as featureFactory from "@/shared/platform/features";
import { TooltipProvider } from "@/shared/ui/primitives";
import { changePlanWorkBuddyWire } from "../../fixtures/changePlans";
import { managedAuthOverviewFixture } from "../../fixtures/managedAuth";

vi.mock("@samasante/liquid-glass", () => ({
  Glass: ({
    children,
    className,
    style,
    "data-testid": testId,
  }: {
    children?: ReactNode;
    className?: string;
    style?: CSSProperties;
    "data-testid": string;
  }) => (
    <span className={className} style={style} data-testid={testId}>
      {children}
    </span>
  ),
}));

function createSourceTestPorts(): FeaturePorts {
  const ports = createBrowserFeaturePorts();
  ports.managedAuth = {
    ...ports.managedAuth,
    getOverview: vi.fn(async () => managedAuthOverviewFixture()),
    startLogin: vi.fn(),
    applyConnectionAction: vi.fn(),
  };
  ports.providers.previewBatchSetup = vi.fn();
  ports.providers.applyBatchSetup = vi.fn();
  ports.providers.saveCustomGatewayTemplate = vi.fn();
  ports.providers.applyQuickSetupWithResult = vi.fn();
  ports.providers.previewClaudeQuickSetup = vi.fn();
  ports.providers.checkModel = vi.fn();
  ports.providers.checkReachability = vi.fn();
  return ports;
}

function renderAppRoute(
  initialEntries: NonNullable<
    Parameters<typeof createMemoryRouter>[1]
  >["initialEntries"],
  ports: FeaturePorts,
  options?: { strictMode?: boolean },
) {
  prefetchPrimaryRoutes();
  vi.spyOn(featureFactory, "createFeaturePorts").mockReturnValue(ports);
  const router = createMemoryRouter(appRoutes, {
    initialEntries,
  });
  const tree = <RouterProvider router={router} />;
  const view = render(
    options?.strictMode ? <StrictMode>{tree}</StrictMode> : tree,
  );
  return { router, ...view };
}

const originalMatchMedia = window.matchMedia;

function mockCompactViewport(compact: boolean) {
  Object.defineProperty(window, "matchMedia", {
    writable: true,
    configurable: true,
    value: vi.fn((query: string) => ({
      matches: compact && query.includes("max-width: 1024px"),
      media: query,
      onchange: null,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      addListener: vi.fn(),
      removeListener: vi.fn(),
      dispatchEvent: vi.fn(),
    })),
  });
}

describe("#512 source setup entry and capability filtering", () => {
  beforeEach(() => {
    clearPendingSourceSetupHandoff();
    window.sessionStorage.clear();
    window.localStorage.clear();
  });

  afterEach(() => {
    clearPendingSourceSetupHandoff();
    Object.defineProperty(window, "matchMedia", {
      writable: true,
      configurable: true,
      value: originalMatchMedia,
    });
    vi.restoreAllMocks();
  });

  it("opens the three-way natural-language source setup wizard from #509 models subpage and hands off official login to Auth LoginDialog without auto-starting", async () => {
    const user = userEvent.setup();
    const ports = createSourceTestPorts();
    const { router } = renderAppRoute(
      [
        "/connections/sources/models?target=codex&agentReturn=codex&agentSection=models",
      ],
      ports,
      { strictMode: true },
    );

    await screen.findByTestId("models-page");
    const trigger = screen.getByRole("button", { name: "新增来源" });
    await user.click(trigger);

    const dialog = await screen.findByRole("dialog", { name: "新增来源" });
    const radioGroup = within(dialog).getByRole("radiogroup", {
      name: "选择来源接入方式",
    });
    expect(
      within(radioGroup).getByRole("radio", { name: /登录官方账号/ }),
    ).toHaveAttribute("aria-checked", "true");
    expect(
      within(radioGroup).getByRole("radio", { name: /填自己的 API Key/ }),
    ).toBeVisible();
    expect(
      within(radioGroup).getByRole("radio", { name: /接公司或第三方网关/ }),
    ).toBeVisible();
    expect(within(radioGroup).queryByText(/直连|路由|聚合/)).toBeNull();

    // Selecting never implies connected, tested, billing confirmed, or applied
    expect(dialog.textContent).toContain(
      "不会自动连接、测试、确认费用或改动本地配置",
    );

    await user.click(within(dialog).getByRole("radio", { name: /^Codex$/ }));
    await user.click(
      within(dialog).getByRole("button", { name: "打开官方登录引导" }),
    );

    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/connections/sources/auth");
    });
    expect(router.state.location.search).toContain("consumer=codex");
    expect(router.state.location.search).toContain("view=connections");
    expect(router.state.location.search).toContain("agentReturn=codex");
    expect(router.state.location.search).toContain("agentSection=models");

    const loginDialog = await screen.findByRole("dialog", {
      name: "添加官方账号",
    });
    expect(loginDialog).toBeVisible();
    expect(ports.managedAuth.startLogin).not.toHaveBeenCalled();
    expect(ports.managedAuth.applyConnectionAction).not.toHaveBeenCalled();

    // Closing LoginDialog returns cleanly to AuthPage; Back -> Models -> Forward -> Auth does not reopen dialogs
    await user.click(within(loginDialog).getByRole("button", { name: "取消" }));
    await waitFor(() => {
      expect(
        screen.queryByRole("dialog", { name: "添加官方账号" }),
      ).not.toBeInTheDocument();
    });

    await act(async () => {
      await router.navigate(-1);
    });
    await waitFor(() => {
      expect(router.state.location.pathname).toBe(
        "/connections/sources/models",
      );
    });
    expect(
      screen.queryByRole("dialog", { name: "新增来源" }),
    ).not.toBeInTheDocument();

    await act(async () => {
      await router.navigate(1);
    });
    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/connections/sources/auth");
    });
    expect(
      screen.queryByRole("dialog", { name: "添加官方账号" }),
    ).not.toBeInTheDocument();
  });

  it("connects personal API key and custom gateway choices to real forms/drawers and filters #504 official-only targets with reasons and actionable entries", async () => {
    const user = userEvent.setup();
    const ports = createSourceTestPorts();
    const { router } = renderAppRoute(
      ["/connections/sources/models?target=codex"],
      ports,
    );

    await screen.findByTestId("models-page");
    await user.click(screen.getByRole("button", { name: "新增来源" }));

    const dialog = await screen.findByRole("dialog", { name: "新增来源" });
    await user.click(
      within(dialog).getByRole("radio", { name: /填自己的 API Key/ }),
    );

    // #504 official-only targets are excluded from single-software configurable target picker
    await user.click(
      within(dialog).getByRole("radio", { name: /为单款软件单独填写 API Key/ }),
    );
    const targetPicker = within(dialog).getByRole("radiogroup", {
      name: "选择要配置的软件",
    });
    expect(
      within(targetPicker).queryByRole("radio", { name: "QoderWork CN" }),
    ).not.toBeInTheDocument();
    expect(
      within(targetPicker).queryByRole("radio", { name: "TRAE Work CN" }),
    ).not.toBeInTheDocument();
    expect(
      within(targetPicker).getByRole("radio", { name: "WorkBuddy" }),
    ).toBeVisible();
    expect(
      within(targetPicker).getByRole("radio", { name: "Codex" }),
    ).toBeVisible();

    const filtered = within(dialog).getByRole("region", {
      name: /已按目录过滤/,
    });
    expect(within(filtered).getByText("QoderWork CN")).toBeVisible();
    expect(within(filtered).getByText("TRAE Work CN")).toBeVisible();
    expect(within(filtered).getAllByText(/由该软件内官方登录管理/).length).toBe(
      2,
    );
    expect(
      within(filtered).getAllByRole("button", { name: /前往软件页/ }),
    ).toHaveLength(2);
    expect(
      within(filtered).getByRole("button", {
        name: /查看只读模型：TRAE Work CN/,
      }),
    ).toBeVisible();

    // Choosing custom gateway opens PresetBatchDrawer directly in custom gateway template editor
    await user.click(
      within(dialog).getByRole("radio", { name: /接公司或第三方网关/ }),
    );
    expect(
      within(dialog).getByText("高级说明：底层协议模式与 omp 配置文件"),
    ).toBeVisible();
    await user.click(
      within(dialog).getByRole("button", { name: "打开自定义网关表单" }),
    );

    const batchDialog = await screen.findByRole("dialog", {
      name: "一键配置主流大模型",
    });
    expect(within(batchDialog).getByText("新建自定义网关模板")).toBeVisible();
    expect(ports.providers.previewBatchSetup).not.toHaveBeenCalled();
    expect(ports.providers.applyBatchSetup).not.toHaveBeenCalled();
    expect(ports.providers.saveCustomGatewayTemplate).not.toHaveBeenCalled();
    expect(ports.providers.checkModel).not.toHaveBeenCalled();

    // Close batch drawer and jump from filtered official-only entry to whitelisted software route
    await user.click(within(batchDialog).getByRole("button", { name: "关闭" }));
    await user.click(screen.getByRole("button", { name: "新增来源" }));
    const reopened = await screen.findByRole("dialog", { name: "新增来源" });
    await user.click(
      within(reopened).getByRole("button", {
        name: "前往软件页：QoderWork CN",
      }),
    );
    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/connections/software");
    });
    expect(router.state.location.search).toBe(
      "?target=qoderwork&section=models",
    );
  });

  it("shows #504 official-only targets as filtered in PresetBatchDrawer and wipes API key draft when navigating to software page", async () => {
    const user = userEvent.setup();
    const ports = createSourceTestPorts();
    const drawerSecret = "sk-drawer-secret-must-be-cleared-456";
    const onOpenChange = vi.fn();
    const router = createMemoryRouter(
      [
        {
          path: "*",
          element: <PresetBatchDrawer open onOpenChange={onOpenChange} />,
        },
      ],
      { initialEntries: ["/connections/sources/models"] },
    );

    render(
      <TooltipProvider delayDuration={0} skipDelayDuration={0}>
        <FeatureProvider ports={ports}>
          <RouterProvider router={router} />
        </FeatureProvider>
      </TooltipProvider>,
    );

    const keyInput = await screen.findByPlaceholderText(/粘贴 .* API Key/);
    await user.type(keyInput, drawerSecret);

    const filtered = screen.getByRole("region", {
      name: /已按目录过滤/,
    });
    expect(within(filtered).getByText("QoderWork CN")).toBeVisible();
    expect(within(filtered).getByText("TRAE Work CN")).toBeVisible();
    expect(
      screen.queryByRole("checkbox", { name: "QoderWork CN" }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("checkbox", { name: "TRAE Work CN" }),
    ).not.toBeInTheDocument();

    await user.click(
      within(filtered).getByRole("button", {
        name: "前往软件页：QoderWork CN",
      }),
    );
    expect(onOpenChange).toHaveBeenCalledWith(false);
    expect(router.state.location.pathname).toBe("/connections/software");
    expect(router.state.location.search).toBe(
      "?target=qoderwork&section=models",
    );
    expect(router.state.location.search).not.toContain(drawerSecret);
    expect(JSON.stringify(router.state.location.state ?? null)).not.toContain(
      drawerSecret,
    );
    expect(JSON.stringify(window.sessionStorage)).not.toContain(drawerSecret);
  });

  it("does not leak unsaved API key drafts across pages or into batch drawer, logs, URL, or storage", async () => {
    const user = userEvent.setup();
    const ports = createSourceTestPorts();
    const secretDraft = "sk-unsaved-secret-must-not-cross-pages-999";
    const consoleLogSpy = vi.spyOn(console, "log").mockImplementation(() => {});
    const consoleWarnSpy = vi
      .spyOn(console, "warn")
      .mockImplementation(() => {});
    const consoleErrorSpy = vi
      .spyOn(console, "error")
      .mockImplementation(() => {});

    const { router } = renderAppRoute(
      ["/connections/sources/models?target=claude"],
      ports,
    );

    await screen.findByTestId("models-page");
    const apiKeyInput = await screen.findByLabelText("API Key");
    await user.type(apiKeyInput, secretDraft);

    // 1. Opening API Key batch drawer from the same entry does not copy the page's secret draft
    await user.click(screen.getByRole("button", { name: "新增来源" }));
    const dialog1 = await screen.findByRole("dialog", { name: "新增来源" });
    await user.click(
      within(dialog1).getByRole("radio", { name: /填自己的 API Key/ }),
    );
    await user.click(
      within(dialog1).getByRole("button", { name: "打开主流服务商配置" }),
    );
    const batchDialog = await screen.findByRole("dialog", {
      name: "一键配置主流大模型",
    });
    expect(
      within(batchDialog).getByPlaceholderText(/粘贴 .* API Key/),
    ).toHaveValue("");
    await user.click(within(batchDialog).getByRole("button", { name: "关闭" }));

    // 2. Navigating cross-page to official login does not carry the secret draft anywhere
    await user.click(screen.getByRole("button", { name: "新增来源" }));
    const dialog2 = await screen.findByRole("dialog", { name: "新增来源" });
    await user.click(
      within(dialog2).getByRole("button", { name: "打开官方登录引导" }),
    );

    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/connections/sources/auth");
    });
    const loginDialog = await screen.findByRole("dialog", {
      name: "添加官方账号",
    });
    expect(loginDialog.textContent).not.toContain(secretDraft);
    expect(router.state.location.search).not.toContain(secretDraft);
    expect(JSON.stringify(router.state.location.state ?? null)).not.toContain(
      secretDraft,
    );
    expect(JSON.stringify(window.sessionStorage)).not.toContain(secretDraft);
    expect(JSON.stringify(window.localStorage)).not.toContain(secretDraft);

    await user.click(within(loginDialog).getByRole("button", { name: "取消" }));
    const authPage = await screen.findByTestId("auth-page");
    expect(authPage.textContent).not.toContain(secretDraft);
    expect(
      within(authPage).getByRole("button", { name: "添加账号" }),
    ).toBeVisible();

    const allLogged = [
      ...consoleLogSpy.mock.calls,
      ...consoleWarnSpy.mock.calls,
      ...consoleErrorSpy.mock.calls,
    ]
      .flat()
      .map(String)
      .join(" ");
    expect(allLogged).not.toContain(secretDraft);
  });

  it("supports keyboard roving selection, Escape cancel with focus return, and compact narrow-screen entry", async () => {
    const user = userEvent.setup();
    const ports = createSourceTestPorts();
    mockCompactViewport(true);
    renderAppRoute(["/connections/sources/models?target=codex"], ports);

    const page = await screen.findByTestId("models-page");
    expect(page).toHaveAttribute("data-compact-layout", "true");

    const trigger = within(page).getByRole("button", { name: "新增来源" });
    expect(trigger).toBeVisible();
    expect(within(page).queryByRole("button", { name: "更多 ▾" })).toBeNull();

    await user.click(trigger);
    const dialog = await screen.findByRole("dialog", { name: "新增来源" });
    const officialRadio = within(dialog).getByRole("radio", {
      name: /登录官方账号/,
    });
    const apiKeyRadio = within(dialog).getByRole("radio", {
      name: /填自己的 API Key/,
    });
    const gatewayRadio = within(dialog).getByRole("radio", {
      name: /接公司或第三方网关/,
    });

    officialRadio.focus();
    await user.keyboard("{ArrowRight}");
    expect(apiKeyRadio).toHaveAttribute("aria-checked", "true");
    expect(apiKeyRadio).toHaveFocus();

    await user.keyboard("{ArrowRight}");
    expect(gatewayRadio).toHaveAttribute("aria-checked", "true");
    expect(gatewayRadio).toHaveFocus();

    await user.keyboard("{Home}");
    expect(officialRadio).toHaveAttribute("aria-checked", "true");
    expect(officialRadio).toHaveFocus();

    await user.keyboard("{End}");
    expect(gatewayRadio).toHaveAttribute("aria-checked", "true");
    expect(gatewayRadio).toHaveFocus();

    await user.keyboard("{Escape}");
    await waitFor(() => {
      expect(
        screen.queryByRole("dialog", { name: "新增来源" }),
      ).not.toBeInTheDocument();
    });
    await waitFor(() => {
      expect(trigger).toHaveFocus();
    });
  });

  it("does not auto-open dialogs on simulated refresh with stale location state or on legacy #509 bookmarks", async () => {
    const ports = createSourceTestPorts();

    // 1. Simulated reload: stale history.state token exists, but runtime handoff memory was cleared by reload
    const staleToken = enqueueSourceSetupHandoff({
      kind: "official-login",
      consumer: "codex",
      provider: null,
    });
    clearPendingSourceSetupHandoff();

    const authReload = renderAppRoute(
      [
        {
          pathname: "/connections/sources/auth",
          search: "?consumer=codex&view=connections",
          state: { sourceSetupToken: staleToken },
        },
      ],
      ports,
    );
    await screen.findByTestId("auth-page");
    expect(
      screen.queryByRole("dialog", { name: "添加官方账号" }),
    ).not.toBeInTheDocument();
    authReload.unmount();

    // 2. Legacy bookmark /models?target=codex redirects to canonical route without auto-opening wizard
    const legacyModels = renderAppRoute(["/models?target=codex"], ports);
    await waitFor(() => {
      expect(legacyModels.router.state.location.pathname).toBe(
        "/connections/sources/models",
      );
      expect(legacyModels.router.state.location.search).toBe("?target=codex");
    });
    expect(await screen.findByTestId("models-page")).toBeVisible();
    expect(
      screen.queryByRole("dialog", { name: "新增来源" }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("dialog", { name: "一键配置主流大模型" }),
    ).not.toBeInTheDocument();
    legacyModels.unmount();

    // 3. Legacy bookmark /auth?consumer=codex&view=connections redirects cleanly without auto-opening login
    const legacyAuth = renderAppRoute(
      ["/auth?consumer=codex&view=connections"],
      ports,
    );
    await waitFor(() => {
      expect(legacyAuth.router.state.location.pathname).toBe(
        "/connections/sources/auth",
      );
      expect(legacyAuth.router.state.location.search).toBe(
        "?consumer=codex&view=connections",
      );
    });
    expect(await screen.findByTestId("auth-page")).toBeVisible();
    expect(
      screen.queryByRole("dialog", { name: "添加官方账号" }),
    ).not.toBeInTheDocument();
  });

  it("opens login directly from the overview without exposing the wizard or starting login", async () => {
    const user = userEvent.setup();
    const ports = createSourceTestPorts();
    const { router } = renderAppRoute(["/connections/sources/models"], ports);
    const overview = within(await screen.findByTestId("models-overview"));
    expect(overview.queryByRole("button", { name: "新增来源" })).toBeNull();
    await user.click(overview.getByRole("button", { name: "添加账号" }));
    const dialog = await screen.findByRole("dialog", { name: "添加官方账号" });
    expect(dialog).toBeVisible();
    expect(router.state.location.pathname).toBe("/connections/sources/auth");
    expect(ports.managedAuth.startLogin).not.toHaveBeenCalled();
    expect(ports.managedAuth.applyConnectionAction).not.toHaveBeenCalled();
    await user.click(within(dialog).getByRole("button", { name: "取消" }));
    const authPage = within(await screen.findByTestId("auth-page"));
    expect(authPage.queryByRole("button", { name: "新增来源" })).toBeNull();
    await user.click(authPage.getByRole("button", { name: "返回模型与账号" }));
    expect(await screen.findByTestId("models-overview")).toBeVisible();
  });

  function createSingleSourcePorts() {
    const ports = createSourceTestPorts();
    ports.agentInstallReadiness.get = vi.fn(async (agentId) => ({
      configurationEligibility: {
        state: "eligible" as const,
        evidence:
          agentId === "claude-code" ||
          agentId === "omp" ||
          agentId === "grokbuild"
            ? ("cli_runnable" as const)
            : ("installation_detected" as const),
      },
      contractVersion: 5 as const,
      agentId,
      reviewedAt: "2026-08-20",
      installState: "installed" as const,
      inventoryState: "single" as const,
      requiresTargetSelection: false,
      updateState: "up_to_date" as const,
      releaseId: null,
      localVersion: "1.0.0",
      remoteVersion: null,
      authOwnership:
        agentId === "codex"
          ? ("fyagent_managed" as const)
          : ("agent_owned" as const),
      authState: "unknown" as const,
      sourceKind:
        agentId === "codex"
          ? ("codex_desktop" as const)
          : agentId === "claude-code" ||
              agentId === "omp" ||
              agentId === "grokbuild"
            ? ("cli_tooling" as const)
            : ("managed_desktop" as const),
      allowedActions: [],
      reasonCodes: [],
    }));
    ports.providers.fetchModels = vi.fn<
      FeaturePorts["providers"]["fetchModels"]
    >(async () => []);
    ports.providers.checkModel = vi.fn<FeaturePorts["providers"]["checkModel"]>(
      async (req) => ({
        requestId: req.requestId,
        terminal: "completed" as const,
        requestCount: 1,
        retryCount: 0,
        inputMode: "compatibility" as const,
        success: true,
        status: "operational" as const,
        message: "ok",
        responseTimeMs: 42,
        httpStatus: 200,
        modelUsed: req.modelId,
        errorCategory: null,
      }),
    );
    ports.providers.previewBatchSetup = vi.fn<
      FeaturePorts["providers"]["previewBatchSetup"]
    >(async (req) => ({
      previewId: "isolated-create-preview-1",
      items: req.targets.map((item) => ({
        target: item.target,
        paths: [
          item.target === "workbuddy"
            ? "~/.workbuddy/models.json"
            : "~/.claude/settings.json",
        ],
        baseUrl: item.baseUrl,
        modelId: item.modelId,
        ready: true,
      })),
    }));
    ports.providers.applyBatchSetup = vi.fn<
      FeaturePorts["providers"]["applyBatchSetup"]
    >(async (req) => ({
      outcomes: req.targets.map((item) => ({
        target: item.target,
        status: "applied" as const,
        message: "ok",
        paths: [
          item.target === "workbuddy"
            ? "~/.workbuddy/models.json"
            : "~/.claude/settings.json",
        ],
        receipt: {
          targetId: item.target,
          stage: "Readback" as const,
          reason: "confirmed",
          outcome: "confirmed" as const,
          beforeRevision: "unversioned",
        },
      })),
    }));

    return ports;
  }

  async function openSingleSource(
    user: ReturnType<typeof userEvent.setup>,
    target = "Claude Code",
    gateway = false,
  ) {
    await user.click(await screen.findByRole("button", { name: "新增来源" }));
    const wizard = within(
      await screen.findByRole("dialog", { name: "新增来源" }),
    );
    await user.click(
      wizard.getByRole("radio", {
        name: gateway ? /接公司或第三方网关/ : /填自己的 API Key/,
      }),
    );
    await user.click(
      wizard.getByRole("radio", {
        name: gateway
          ? /在单款软件中手动接入网关/
          : /为单款软件单独填写 API Key/,
      }),
    );
    await user.click(wizard.getByRole("radio", { name: target }));
    await user.click(
      wizard.getByRole("button", { name: (name) => name.includes(target) }),
    );
    return within(
      await screen.findByRole("dialog", { name: "新建来源 · " + target }),
    );
  }

  type Draft = Awaited<ReturnType<typeof openSingleSource>>;

  function fillSingleSource(draft: Draft) {
    for (const [label, value] of [
      ["配置名称", "企业网关"],
      ["服务地址", "https://gateway-a.example"],
      ["API Key", "placeholder-a"],
      ["模型 ID", "model-a"],
    ] as const) {
      fireEvent.change(draft.getByLabelText(label), { target: { value } });
    }
  }

  async function submitSingleSource(
    user: ReturnType<typeof userEvent.setup>,
    draft: Draft,
  ) {
    const preview = draft.getByRole("button", { name: "预览改动范围" });
    await waitFor(() => expect(preview).toBeEnabled());
    await user.click(preview);
    await user.click(await draft.findByRole("button", { name: "确认写入" }));
  }

  it.each([false, true])(
    "单软件新建从模型配置进入空白会话，返回不会重放（网关 %s）",
    async (gateway) => {
      const user = userEvent.setup();
      const ports = createSingleSourcePorts();
      const { router } = renderAppRoute(
        [
          "/connections/sources/auth",
          "/connections/sources/models?target=codex&agentReturn=codex&agentSection=models",
        ],
        ports,
        { strictMode: true },
      );
      await screen.findByTestId("models-page");
      const draft = await openSingleSource(user, "Claude Code", gateway);
      for (const label of ["配置名称", "服务地址", "API Key", "模型 ID"]) {
        expect(draft.getByLabelText(label)).toHaveValue("");
      }
      // The dialog selects Claude independently of the underlying Codex editor.
      expect(router.state.location.search).toContain("target=codex");
      expect(router.state.location.search).toContain("agentReturn=codex");
      expect(
        draft.getByText(gateway ? /独立空白网关表单/ : /独立空白表单/),
      ).toBeVisible();
      expect(ports.providers.checkModel).not.toHaveBeenCalled();
      expect(ports.providers.previewBatchSetup).not.toHaveBeenCalled();
      expect(ports.providers.applyBatchSetup).not.toHaveBeenCalled();
      await user.click(draft.getByRole("button", { name: "取消" }));
      await act(async () => {
        await router.navigate(-1);
      });
      await screen.findByTestId("auth-page");
      await act(async () => {
        await router.navigate(1);
      });
      await screen.findByTestId("models-page");
      expect(screen.queryByRole("dialog", { name: /新建来源/ })).toBeNull();
    },
  );

  it("单软件新建换地址废弃预览和密钥，不能带旧输入测试或写入", async () => {
    const user = userEvent.setup();
    const ports = createSingleSourcePorts();
    renderAppRoute(["/connections/sources/models?target=claude"], ports);
    const draft = await openSingleSource(user);
    fillSingleSource(draft);
    await user.click(draft.getByRole("button", { name: "预览改动范围" }));
    await draft.findByRole("button", { name: "确认写入" });
    fireEvent.change(draft.getByLabelText("服务地址"), {
      target: { value: "https://gateway-b.example" },
    });
    expect(draft.queryByRole("button", { name: "确认写入" })).toBeNull();
    expect(draft.getByLabelText("API Key")).toHaveValue("");
    expect(draft.getByRole("button", { name: "测试连通" })).toBeDisabled();
    expect(draft.getByRole("button", { name: "预览改动范围" })).toBeDisabled();
    expect(ports.providers.checkModel).not.toHaveBeenCalled();
    expect(ports.providers.applyBatchSetup).not.toHaveBeenCalled();
    fireEvent.change(draft.getByLabelText("API Key"), {
      target: { value: "placeholder-b" },
    });
    await user.click(draft.getByRole("button", { name: "测试连通" }));
    expect(ports.providers.checkModel).toHaveBeenCalledWith(
      expect.objectContaining({
        baseUrl: "https://gateway-b.example",
        apiKey: "placeholder-b",
      }),
    );
    await submitSingleSource(user, draft);
    expect(ports.providers.applyBatchSetup).toHaveBeenCalledWith(
      expect.objectContaining({
        apiKey: "placeholder-b",
        targets: [
          expect.objectContaining({ baseUrl: "https://gateway-b.example" }),
        ],
      }),
      expect.anything(),
    );
  });

  it("单软件新建换地址时旧测试迟到不能显示，也不能卡住新输入", async () => {
    const user = userEvent.setup();
    const ports = createSingleSourcePorts();
    const check = ports.providers.checkModel;
    let release!: () => void;
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    ports.providers.checkModel = vi.fn<typeof check>(async (req) => {
      await gate;
      return check(req);
    });
    renderAppRoute(["/connections/sources/models?target=claude"], ports);
    const draft = await openSingleSource(user);
    fillSingleSource(draft);
    await user.click(draft.getByRole("button", { name: "测试连通" }));
    fireEvent.change(draft.getByLabelText("服务地址"), {
      target: { value: "https://gateway-b.example" },
    });
    fireEvent.change(draft.getByLabelText("API Key"), {
      target: { value: "placeholder-b" },
    });
    await act(async () => release());
    expect(draft.queryByText(/连通测试成功/)).toBeNull();
    expect(draft.getByRole("button", { name: "预览改动范围" })).toBeEnabled();
    await user.click(draft.getByRole("button", { name: "测试连通" }));
    expect(await draft.findByText(/连通测试成功/)).toBeVisible();
    expect(ports.providers.checkModel).toHaveBeenCalledTimes(2);
  });

  it("单软件新建切换草稿后，旧成功结果不与新待确认混用", async () => {
    const user = userEvent.setup();
    const ports = createSingleSourcePorts();
    renderAppRoute(["/connections/sources/models?target=claude"], ports);
    const draft = await openSingleSource(user);
    fillSingleSource(draft);
    await submitSingleSource(user, draft);
    expect(await draft.findByText("已写入本地配置")).toBeVisible();
    expect(draft.getByText(/待在软件中核对/)).toBeVisible();
    expect(draft.queryByText(/已生效|已采用/)).toBeNull();
    vi.mocked(ports.providers.applyBatchSetup).mockRejectedValueOnce(
      new Error("untrusted"),
    );
    fireEvent.change(draft.getByLabelText("模型 ID"), {
      target: { value: "model-b" },
    });
    expect(draft.queryByText("已写入本地配置")).toBeNull();
    fireEvent.change(draft.getByLabelText("API Key"), {
      target: { value: "placeholder-b" },
    });
    await submitSingleSource(user, draft);
    expect(await draft.findByText("结果待确认，已暂停写入")).toBeVisible();
    expect(draft.queryByText("已写入本地配置")).toBeNull();
    expect(draft.queryByText(/untrusted/)).toBeNull();
  });

  it("单软件新建两次同名中文 OMP 预览和保存各自同号，跨会话不同号", async () => {
    const user = userEvent.setup();
    const ports = createSingleSourcePorts();
    renderAppRoute(["/connections/sources/models?target=omp"], ports);
    const ids = new Set<string>();
    for (let i = 0; i < 2; i++) {
      const draft = await openSingleSource(user, "Oh My Pi (omp)", true);
      fillSingleSource(draft);
      await submitSingleSource(user, draft);
      await draft.findByText("已写入本地配置");
      const id = vi.mocked(ports.providers.previewBatchSetup).mock.calls[i][0]
        .targets[0].providerId;
      expect(id).toMatch(/^new-omp-source-/);
      expect(
        vi.mocked(ports.providers.applyBatchSetup).mock.calls[i][0].targets[0]
          .providerId,
      ).toBe(id);
      ids.add(id);
      await user.click(draft.getByRole("button", { name: "关闭" }));
    }
    expect(ids.size).toBe(2);
  });

  it.each([
    { outcome: "unknown", inFlight: false },
    { outcome: "rollback_failed", inFlight: false },
    { outcome: "unknown", inFlight: true },
  ] as const)(
    "单软件新建 WorkBuddy 返回 $outcome 后，关闭、重开不能提交计划（已有在途预览 $inFlight）",
    async ({ outcome, inFlight }) => {
      const user = userEvent.setup();
      const ports = createSingleSourcePorts();
      vi.mocked(ports.providers.applyBatchSetup).mockResolvedValueOnce({
        outcomes: [
          {
            target: "workbuddy",
            status: "failed",
            message: "failed",
            paths: [],
            receipt: {
              targetId: "workbuddy",
              stage: "Readback",
              outcome,
              reason: "readback_failed",
              beforeRevision: "unversioned",
            },
          },
        ],
      });
      ports.workbuddy.getStatus = vi.fn(async () => ({
        path: "~/.workbuddy/models.json",
        backupPath: "~/.workbuddy/models.json.backup",
        exists: true,
        modelCount: 1,
        revision: "wb-r1",
        backupExists: false,
        format: "objectRoot" as const,
      }));
      ports.workbuddy.getModelIds = vi.fn(async () => ({
        ids: ["m1"],
        revision: "wb-r1",
      }));
      let release!: () => void;
      const gate = new Promise<void>((resolve) => {
        release = resolve;
      });
      const create = vi
        .spyOn(ports.changePlans, "createWorkBuddySavePlan")
        .mockImplementation(async () => {
          if (inFlight) await gate;
          return { ...changePlanWorkBuddyWire, risks: [] };
        });
      const apply = vi.spyOn(ports.changePlans, "applyChangePlan");
      renderAppRoute(["/connections/sources/models?target=workbuddy"], ports);
      const save = await screen.findByRole("button", { name: "保存并应用" });
      await waitFor(() => expect(save).toBeEnabled());
      fireEvent.change(screen.getByLabelText("服务地址"), {
        target: { value: "https://gateway-a.example/v1" },
      });
      fireEvent.change(screen.getByLabelText("API Key"), {
        target: { value: "placeholder-a" },
      });
      fireEvent.change(screen.getByLabelText("自定义模型 ID"), {
        target: { value: "model-a" },
      });
      if (inFlight) {
        await user.click(save);
        expect(create).toHaveBeenCalledTimes(1);
      }
      const draft = await openSingleSource(user, "WorkBuddy");
      fillSingleSource(draft);
      await submitSingleSource(user, draft);
      const warning =
        outcome === "unknown"
          ? "结果待确认，已暂停写入"
          : "恢复失败，已暂停写入";
      expect(await draft.findByText(warning)).toBeVisible();
      await user.click(draft.getByRole("button", { name: "关闭" }));
      await act(async () => release());
      await user.click(save);
      expect(apply).not.toHaveBeenCalled();
      expect(create).toHaveBeenCalledTimes(inFlight ? 1 : 0);
      expect(save).toBeDisabled();
      const reopened = await openSingleSource(user, "WorkBuddy");
      fillSingleSource(reopened);
      expect(reopened.getByText(warning)).toBeVisible();
      expect(
        reopened.getByRole("button", { name: "预览改动范围" }),
      ).toBeDisabled();
      expect(ports.providers.applyBatchSetup).toHaveBeenCalledTimes(1);
      if (outcome === "unknown" && !inFlight) {
        await user.click(reopened.getByRole("button", { name: "取消" }));
        expect(screen.getByLabelText("API Key")).toHaveValue("placeholder-a");
        await user.click(
          screen.getByRole("button", { name: "一键配置主流大模型" }),
        );
        const batch = within(
          await screen.findByRole("dialog", { name: "一键配置主流大模型" }),
        );
        vi.mocked(ports.workbuddy.getModelIds).mockResolvedValueOnce({
          ids: ["m1"],
          revision: "wb-r2",
        });
        await user.click(batch.getByRole("button", { name: "重新检查" }));
        expect(
          await batch.findByText(/配置状态与模型列表版本不一致/),
        ).toBeVisible();
        expect(save).toBeDisabled();
        await user.click(batch.getByRole("button", { name: "重新检查" }));
        await waitFor(() => expect(save).toBeEnabled());
        await user.click(batch.getByRole("button", { name: "关闭" }));
        expect(create).not.toHaveBeenCalled();
        expect(apply).not.toHaveBeenCalled();
        await user.click(save);
        expect(create).toHaveBeenCalledTimes(1);
        expect(apply).not.toHaveBeenCalled();
        await user.click(
          await screen.findByRole("button", { name: "应用更改" }),
        );
        expect(apply).toHaveBeenCalledTimes(1);
      }
    },
  );

  it("isolates same-software manual API key create from existing unsaved edits and forbids credentialed calls before explicit new input", async () => {
    const user = userEvent.setup();
    const ports = createSingleSourcePorts();

    const oldSecret = "sk-old-unsaved-claude-draft-111";
    const newSecret = "sk-brand-new-isolated-claude-222";

    renderAppRoute(["/connections/sources/models?target=claude"], ports);
    await screen.findByTestId("models-page");

    const panelBaseUrl = await screen.findByLabelText("服务地址");
    const panelApiKey = screen.getByLabelText("API Key");
    const panelModelId = screen.getByLabelText("模型 ID");
    await user.type(panelBaseUrl, "https://old-draft.example");
    await user.type(panelApiKey, oldSecret);
    await user.type(panelModelId, "old-draft-model");

    // Open 新增来源 -> same software (Claude Code) single API key create
    await user.click(screen.getByRole("button", { name: "新增来源" }));
    const wizard = await screen.findByRole("dialog", { name: "新增来源" });
    await user.click(
      within(wizard).getByRole("radio", { name: /填自己的 API Key/ }),
    );
    await user.click(
      within(wizard).getByRole("radio", { name: /为单款软件单独填写 API Key/ }),
    );
    expect(
      within(wizard).getByRole("radio", { name: "Claude Code" }),
    ).toHaveAttribute("aria-checked", "true");
    await user.click(
      within(wizard).getByRole("button", { name: /Claude Code/ }),
    );

    const createDialog = await screen.findByRole("dialog", {
      name: "新建来源 · Claude Code",
    });
    expect(within(createDialog).getByLabelText("配置名称")).toHaveValue("");
    expect(within(createDialog).getByLabelText("服务地址")).toHaveValue("");
    expect(within(createDialog).getByLabelText("API Key")).toHaveValue("");
    expect(within(createDialog).getByLabelText("模型 ID")).toHaveValue("");
    expect(createDialog.textContent).not.toContain(oldSecret);
    expect(createDialog.textContent).not.toContain("old-draft-model");
    expect(createDialog.textContent).not.toContain("old-draft.example");

    // Without entering new values, credentialed actions are disabled and never fire
    expect(
      within(createDialog).getByRole("button", { name: "测试连通" }),
    ).toBeDisabled();
    expect(
      within(createDialog).getByRole("button", { name: "预览改动范围" }),
    ).toBeDisabled();
    expect(ports.providers.checkModel).not.toHaveBeenCalled();
    expect(ports.providers.fetchModels).not.toHaveBeenCalled();
    expect(ports.providers.checkReachability).not.toHaveBeenCalled();
    expect(ports.providers.previewBatchSetup).not.toHaveBeenCalled();
    expect(ports.providers.applyBatchSetup).not.toHaveBeenCalled();

    // Closing the independent create dialog preserves the underlying panel's unsaved draft
    await user.click(
      within(createDialog).getByRole("button", { name: "取消" }),
    );
    await waitFor(() => {
      expect(
        screen.queryByRole("dialog", { name: "新建来源 · Claude Code" }),
      ).not.toBeInTheDocument();
    });
    expect(panelBaseUrl).toHaveValue("https://old-draft.example");
    expect(panelApiKey).toHaveValue(oldSecret);
    expect(panelModelId).toHaveValue("old-draft-model");

    // Reopen and explicitly enter NEW values -> probe + preview + apply use ONLY the new values
    await user.click(screen.getByRole("button", { name: "新增来源" }));
    const wizard2 = await screen.findByRole("dialog", { name: "新增来源" });
    await user.click(
      within(wizard2).getByRole("radio", { name: /填自己的 API Key/ }),
    );
    await user.click(
      within(wizard2).getByRole("radio", {
        name: /为单款软件单独填写 API Key/,
      }),
    );
    await user.click(
      within(wizard2).getByRole("button", { name: /Claude Code/ }),
    );
    const createDialog2 = await screen.findByRole("dialog", {
      name: "新建来源 · Claude Code",
    });

    await user.type(
      within(createDialog2).getByLabelText("配置名称"),
      "New Claude Source",
    );
    await user.type(
      within(createDialog2).getByLabelText("服务地址"),
      "https://new-source.example",
    );
    await user.type(within(createDialog2).getByLabelText("API Key"), newSecret);
    await user.type(
      within(createDialog2).getByLabelText("模型 ID"),
      "claude-sonnet-new",
    );

    await user.click(
      within(createDialog2).getByRole("button", { name: "测试连通" }),
    );
    await waitFor(() => {
      expect(ports.providers.checkModel).toHaveBeenCalledWith(
        expect.objectContaining({
          app: "claude",
          baseUrl: "https://new-source.example",
          apiKey: newSecret,
          modelId: "claude-sonnet-new",
          protocol: "anthropic",
        }),
      );
    });
    expect(createDialog2.textContent).not.toContain(newSecret);
    expect(createDialog2.textContent).not.toContain(oldSecret);

    await user.click(
      within(createDialog2).getByRole("button", { name: "预览改动范围" }),
    );
    await within(createDialog2).findByText("即将改动的配置文件");
    await user.click(
      within(createDialog2).getByRole("button", { name: "确认写入" }),
    );
    await waitFor(() => {
      expect(ports.providers.applyBatchSetup).toHaveBeenCalledWith(
        expect.objectContaining({
          apiKey: newSecret,
          targets: [
            expect.objectContaining({
              target: "claude",
              providerName: "New Claude Source",
              baseUrl: "https://new-source.example",
              modelId: "claude-sonnet-new",
            }),
          ],
        }),
        expect.objectContaining({
          previewId: "isolated-create-preview-1",
          targetId: "batch",
        }),
      );
    });
    // Underlying panel's unsaved draft is STILL preserved!
    await user.click(
      within(createDialog2).getByRole("button", { name: "关闭" }),
    );
    expect(panelBaseUrl).toHaveValue("https://old-draft.example");
    expect(panelApiKey).toHaveValue(oldSecret);
    expect(panelModelId).toHaveValue("old-draft-model");
  });

  it("forbids retaining saved Codex credentials in isolated gateway create and honestly disables omp direct probe", async () => {
    const user = userEvent.setup();
    const ports = createSourceTestPorts();
    ports.providers.getSummary = vi.fn<FeaturePorts["providers"]["getSummary"]>(
      async (app) => {
        const providers: Awaited<
          ReturnType<FeaturePorts["providers"]["getSummary"]>
        >["providers"] =
          app === "codex"
            ? {
                "fyagent-v2-quick-setup-codex": {
                  id: "fyagent-v2-quick-setup-codex",
                  name: "Saved Codex",
                  modelId: "gpt-saved-old",
                  connection: {
                    baseUrl: "https://saved-codex.example/v1",
                    modelId: "gpt-saved-old",
                    protocol: "responses",
                  },
                },
              }
            : {};
        return {
          providers,
          currentId: app === "codex" ? "fyagent-v2-quick-setup-codex" : "",
          writeTargets: [
            {
              path: "~/.codex/config.toml",
              backupPath: "~/.codex/config.toml.backup",
              exists: true,
            },
          ],
        };
      },
    );
    ports.providers.probeCodexDraft = vi.fn();
    ports.changePlans.createCodexProviderUpsertPlan = vi.fn();
    ports.agentInstallReadiness.get = vi.fn(async (agentId) => ({
      configurationEligibility: {
        state: "eligible" as const,
        evidence:
          agentId === "omp"
            ? ("cli_runnable" as const)
            : ("installation_detected" as const),
      },
      contractVersion: 5 as const,
      agentId,
      reviewedAt: "2026-08-20",
      installState: "installed" as const,
      inventoryState: "single" as const,
      requiresTargetSelection: false,
      updateState: "up_to_date" as const,
      releaseId: null,
      localVersion: "1.0.0",
      remoteVersion: null,
      authOwnership:
        agentId === "codex"
          ? ("fyagent_managed" as const)
          : ("agent_owned" as const),
      authState: "unknown" as const,
      sourceKind:
        agentId === "codex"
          ? ("codex_desktop" as const)
          : agentId === "omp"
            ? ("cli_tooling" as const)
            : ("managed_desktop" as const),
      allowedActions: [],
      reasonCodes: [],
    }));

    renderAppRoute(["/connections/sources/models?target=codex"], ports);
    await screen.findByTestId("models-page");

    await user.click(screen.getByRole("button", { name: "新增来源" }));
    const wizard = await screen.findByRole("dialog", { name: "新增来源" });
    await user.click(
      within(wizard).getByRole("radio", { name: /接公司或第三方网关/ }),
    );
    await user.click(
      within(wizard).getByRole("radio", { name: /在单款软件中手动接入网关/ }),
    );
    await user.click(within(wizard).getByRole("button", { name: /Codex/ }));

    const codexCreate = await screen.findByRole("dialog", {
      name: "新建来源 · Codex",
    });
    expect(codexCreate.textContent).not.toContain("留空保留已保存的 API Key");
    // Even if user enters the same URL as saved Codex connection without a new API key, actions stay disabled
    await user.type(
      within(codexCreate).getByLabelText("配置名称"),
      "New Gateway",
    );
    await user.type(
      within(codexCreate).getByLabelText("服务地址"),
      "https://saved-codex.example/v1",
    );
    await user.type(within(codexCreate).getByLabelText("模型 ID"), "gpt-new");
    expect(
      within(codexCreate).getByRole("button", { name: "测试连通" }),
    ).toBeDisabled();
    expect(
      within(codexCreate).getByRole("button", { name: "预览改动范围" }),
    ).toBeDisabled();
    expect(ports.providers.checkModel).not.toHaveBeenCalled();
    expect(ports.providers.probeCodexDraft).not.toHaveBeenCalled();
    expect(
      ports.changePlans.createCodexProviderUpsertPlan,
    ).not.toHaveBeenCalled();
    await user.click(within(codexCreate).getByRole("button", { name: "取消" }));

    // omp direct probe is honestly disabled in isolated create dialog
    await user.click(screen.getByRole("button", { name: "新增来源" }));
    const wizard2 = await screen.findByRole("dialog", { name: "新增来源" });
    await user.click(
      within(wizard2).getByRole("radio", { name: /接公司或第三方网关/ }),
    );
    await user.click(
      within(wizard2).getByRole("radio", { name: /在单款软件中手动接入网关/ }),
    );
    await user.click(
      within(wizard2).getByRole("radio", { name: "Oh My Pi (omp)" }),
    );
    await user.click(
      within(wizard2).getByRole("button", { name: /Oh My Pi \(omp\)/ }),
    );
    const ompCreate = await screen.findByRole("dialog", {
      name: "新建来源 · Oh My Pi (omp)",
    });
    await user.type(within(ompCreate).getByLabelText("配置名称"), "OMP GW");
    await user.type(
      within(ompCreate).getByLabelText("服务地址"),
      "https://omp-gw.example/v1",
    );
    await user.type(
      within(ompCreate).getByLabelText("API Key"),
      "sk-omp-explicit-1",
    );
    await user.type(within(ompCreate).getByLabelText("模型 ID"), "omp-model");
    expect(
      within(ompCreate).getByRole("button", { name: "测试连通" }),
    ).toBeDisabled();
    expect(ompCreate.textContent).toContain("暂不支持在独立新建表单内直接测通");
    expect(
      within(ompCreate).getByRole("button", { name: "预览改动范围" }),
    ).toBeEnabled();
  });

  it("filters official-login options and preselection strictly by live overview provider/consumer capability without hardcoding Grok Build", async () => {
    const user = userEvent.setup();

    // 1. Real native-like overview: xai only supports opencode + fyagent_proxy (no grokbuild)
    const ports = createSourceTestPorts();
    const { router, unmount } = renderAppRoute(
      ["/connections/sources/models?target=grokbuild"],
      ports,
    );

    await screen.findByTestId("models-page");
    await user.click(screen.getByRole("button", { name: "新增来源" }));
    const dialog = await screen.findByRole("dialog", { name: "新增来源" });

    const targetGroup = await within(dialog).findByRole("radiogroup", {
      name: "选择要连接的官方账号目标",
    });
    await waitFor(() => {
      expect(
        within(targetGroup).getByRole("radio", { name: /^Codex$/ }),
      ).toBeVisible();
    });
    expect(
      within(targetGroup).getByRole("radio", { name: /^OpenCode$/ }),
    ).toBeVisible();
    expect(
      within(targetGroup).queryByRole("radio", { name: /Grok Build/ }),
    ).not.toBeInTheDocument();
    expect(
      within(targetGroup).getByRole("radio", {
        name: "仅保存官方账号（稍后分配）",
      }),
    ).toHaveAttribute("aria-checked", "true");

    const filtered = within(dialog).getByRole("region", {
      name: /已按.*过滤/,
    });
    expect(within(filtered).getByText("Grok Build")).toBeVisible();
    expect(
      within(filtered).getByRole("button", { name: "前往软件页：Grok Build" }),
    ).toBeVisible();

    await user.click(
      within(dialog).getByRole("button", { name: "打开官方登录引导" }),
    );
    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/connections/sources/auth");
    });
    expect(router.state.location.search).toBe("?view=accounts");
    expect(router.state.location.search).not.toContain("consumer=grokbuild");
    const loginDialog = await screen.findByRole("dialog", {
      name: "添加官方账号",
    });
    expect(loginDialog.textContent).not.toContain(
      "请在 Grok Build 应用内完成官方登录",
    );
    unmount();

    // 2. Dynamic overview where xai DOES support grokbuild and openai is unavailable -> Grok Build appears & preselects, Codex is excluded (proves no static hardcoding)
    const dynamicPorts = createSourceTestPorts();
    dynamicPorts.managedAuth.getOverview = vi.fn<
      FeaturePorts["managedAuth"]["getOverview"]
    >(async () => ({
      ...managedAuthOverviewFixture(),
      providers: [
        {
          provider: "openai",
          available: false,
          loginMethods: [],
          consumers: ["codex", "opencode", "fyagent_proxy"],
          reasonCodes: ["secret_unavailable"],
        },
        {
          provider: "xai",
          available: true,
          loginMethods: ["device_code"],
          consumers: ["grokbuild", "fyagent_proxy"],
          reasonCodes: [],
        },
      ],
    }));

    const onOpenOfficialLogin = vi.fn();
    const dynamicQueryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    render(
      <QueryClientProvider client={dynamicQueryClient}>
        <FeatureProvider ports={dynamicPorts}>
          <SourceSetupDialog
            open
            originRef={undefined}
            onOpenChange={vi.fn()}
            currentModelTarget="grokbuild"
            onOpenOfficialLogin={onOpenOfficialLogin}
            onOpenApiKeyBatch={vi.fn()}
            onOpenSingleSourceCreate={vi.fn()}
            onOpenCustomGatewayTemplate={vi.fn()}
            onOpenModelTarget={vi.fn()}
            onOpenSoftwarePage={vi.fn()}
          />
        </FeatureProvider>
      </QueryClientProvider>,
    );

    const dynamicDialog = await screen.findByRole("dialog", {
      name: "新增来源",
    });
    const dynamicGroup = within(dynamicDialog).getByRole("radiogroup", {
      name: "选择要连接的官方账号目标",
    });
    const grokRadio = await within(dynamicGroup).findByRole("radio", {
      name: /^Grok Build$/,
    });
    expect(grokRadio).toHaveAttribute("aria-checked", "true");
    expect(
      within(dynamicGroup).queryByRole("radio", { name: /^Codex$/ }),
    ).not.toBeInTheDocument();
    expect(
      within(dynamicGroup).queryByRole("radio", { name: /^OpenCode$/ }),
    ).not.toBeInTheDocument();

    await user.click(
      within(dynamicDialog).getByRole("button", { name: "打开官方登录引导" }),
    );
    expect(onOpenOfficialLogin).toHaveBeenCalledWith({
      consumer: "grokbuild",
      provider: null,
    });
  });

  it("falls back safely to save-only / accounts page when providers are non-empty without consumer matches, loading, failed, or invalidated asynchronously", async () => {
    const user = userEvent.setup();

    // Case A: non-empty providers with usable provider that only supports fyagent_proxy (no directory consumer match)
    const proxyOnlyPorts = createSourceTestPorts();
    proxyOnlyPorts.managedAuth.getOverview = vi.fn<
      FeaturePorts["managedAuth"]["getOverview"]
    >(async () => ({
      ...managedAuthOverviewFixture(),
      providers: [
        {
          provider: "xai",
          available: true,
          loginMethods: ["device_code"],
          consumers: ["fyagent_proxy"],
          reasonCodes: [],
        },
        {
          provider: "openai",
          available: true,
          loginMethods: [],
          consumers: ["codex", "opencode"],
          reasonCodes: [],
        },
      ],
    }));
    const onOpenProxyOnly = vi.fn();
    const viewA = render(
      <QueryClientProvider
        client={
          new QueryClient({ defaultOptions: { queries: { retry: false } } })
        }
      >
        <FeatureProvider ports={proxyOnlyPorts}>
          <SourceSetupDialog
            open
            originRef={undefined}
            onOpenChange={vi.fn()}
            currentModelTarget="codex"
            onOpenOfficialLogin={onOpenProxyOnly}
            onOpenApiKeyBatch={vi.fn()}
            onOpenSingleSourceCreate={vi.fn()}
            onOpenCustomGatewayTemplate={vi.fn()}
            onOpenModelTarget={vi.fn()}
            onOpenSoftwarePage={vi.fn()}
          />
        </FeatureProvider>
      </QueryClientProvider>,
    );

    const dialogA = await screen.findByRole("dialog", { name: "新增来源" });
    await waitFor(() =>
      expect(proxyOnlyPorts.managedAuth.getOverview).toHaveBeenCalledTimes(1),
    );
    const groupA = within(dialogA).getByRole("radiogroup", {
      name: "选择要连接的官方账号目标",
    });
    expect(within(groupA).getAllByRole("radio")).toHaveLength(1);
    expect(
      within(groupA).getByRole("radio", { name: "仅保存官方账号（稍后分配）" }),
    ).toHaveAttribute("aria-checked", "true");
    await user.click(
      within(dialogA).getByRole("button", {
        name: /打开官方登录引导|前往账号页/,
      }),
    );
    expect(onOpenProxyOnly).toHaveBeenCalledWith({
      consumer: null,
      provider: null,
    });
    viewA.unmount();

    // Case B: overview not arrived yet (pending) -> no software consumer exposed, clicking continues safely with consumer: null
    let resolvePendingOverview!: (value: ManagedAuthOverview) => void;
    const pendingPorts = createSourceTestPorts();
    pendingPorts.managedAuth.getOverview = vi.fn(
      () =>
        new Promise<ManagedAuthOverview>((resolve) => {
          resolvePendingOverview = resolve;
        }),
    );
    const onOpenPending = vi.fn();
    const viewB = render(
      <QueryClientProvider
        client={
          new QueryClient({ defaultOptions: { queries: { retry: false } } })
        }
      >
        <FeatureProvider ports={pendingPorts}>
          <SourceSetupDialog
            open
            originRef={undefined}
            onOpenChange={vi.fn()}
            currentModelTarget="codex"
            onOpenOfficialLogin={onOpenPending}
            onOpenApiKeyBatch={vi.fn()}
            onOpenSingleSourceCreate={vi.fn()}
            onOpenCustomGatewayTemplate={vi.fn()}
            onOpenModelTarget={vi.fn()}
            onOpenSoftwarePage={vi.fn()}
          />
        </FeatureProvider>
      </QueryClientProvider>,
    );

    const dialogB = await screen.findByRole("dialog", { name: "新增来源" });
    const groupB = within(dialogB).getByRole("radiogroup", {
      name: "选择要连接的官方账号目标",
    });
    expect(within(groupB).getAllByRole("radio")).toHaveLength(1);
    expect(
      within(groupB).queryByRole("radio", { name: /^Codex$/ }),
    ).not.toBeInTheDocument();
    await user.click(
      within(dialogB).getByRole("button", {
        name: /前往账号页|打开官方登录引导/,
      }),
    );
    expect(onOpenPending).toHaveBeenCalledWith({
      consumer: null,
      provider: null,
    });
    await act(async () => {
      resolvePendingOverview(managedAuthOverviewFixture());
    });
    // Once overview arrives, Codex becomes available and preselected automatically
    expect(
      await within(groupB).findByRole("radio", { name: /^Codex$/ }),
    ).toHaveAttribute("aria-checked", "true");
    viewB.unmount();

    // Case C: overview fetch fails -> safe fallback only, never exposes software consumers; retry recovers live options
    let failErrorCase = true;
    const errorPorts = createSourceTestPorts();
    errorPorts.managedAuth.getOverview = vi.fn(async () => {
      if (failErrorCase) {
        throw new Error("overview unavailable");
      }
      return managedAuthOverviewFixture();
    });
    const onOpenError = vi.fn();
    const viewC = render(
      <QueryClientProvider
        client={
          new QueryClient({ defaultOptions: { queries: { retry: false } } })
        }
      >
        <FeatureProvider ports={errorPorts}>
          <SourceSetupDialog
            open
            originRef={undefined}
            onOpenChange={vi.fn()}
            currentManagedConsumer="codex"
            onOpenOfficialLogin={onOpenError}
            onOpenApiKeyBatch={vi.fn()}
            onOpenSingleSourceCreate={vi.fn()}
            onOpenCustomGatewayTemplate={vi.fn()}
            onOpenModelTarget={vi.fn()}
            onOpenSoftwarePage={vi.fn()}
          />
        </FeatureProvider>
      </QueryClientProvider>,
    );

    const dialogC = await screen.findByRole("dialog", { name: "新增来源" });
    await waitFor(() =>
      expect(errorPorts.managedAuth.getOverview).toHaveBeenCalledTimes(1),
    );
    const groupC = within(dialogC).getByRole("radiogroup", {
      name: "选择要连接的官方账号目标",
    });
    expect(within(groupC).getAllByRole("radio")).toHaveLength(1);
    expect(
      within(groupC).queryByRole("radio", { name: /^Codex$/ }),
    ).not.toBeInTheDocument();
    await user.click(
      within(dialogC).getByRole("button", { name: "前往账号页 / 仅保存" }),
    );
    expect(onOpenError).toHaveBeenCalledWith({
      consumer: null,
      provider: null,
    });
    failErrorCase = false;
    await user.click(within(dialogC).getByRole("button", { name: "重试检查" }));
    expect(
      await within(groupC).findByRole("radio", { name: /^Codex$/ }),
    ).toHaveAttribute("aria-checked", "true");
    viewC.unmount();

    // Case C2: non-empty providers where ALL providers are unavailable -> safe fallback to accounts page / save-only
    const unavailablePorts = createSourceTestPorts();
    unavailablePorts.managedAuth.getOverview = vi.fn<
      FeaturePorts["managedAuth"]["getOverview"]
    >(async () => ({
      ...managedAuthOverviewFixture(),
      providers: [
        {
          provider: "openai",
          available: false,
          loginMethods: [],
          consumers: ["codex", "opencode", "fyagent_proxy"],
          reasonCodes: ["secret_unavailable"],
        },
        {
          provider: "xai",
          available: false,
          loginMethods: [],
          consumers: ["opencode", "fyagent_proxy"],
          reasonCodes: ["secret_unavailable"],
        },
      ],
    }));
    const onOpenUnavailable = vi.fn();
    const viewC2 = render(
      <QueryClientProvider
        client={
          new QueryClient({ defaultOptions: { queries: { retry: false } } })
        }
      >
        <FeatureProvider ports={unavailablePorts}>
          <SourceSetupDialog
            open
            originRef={undefined}
            onOpenChange={vi.fn()}
            currentModelTarget="codex"
            onOpenOfficialLogin={onOpenUnavailable}
            onOpenApiKeyBatch={vi.fn()}
            onOpenSingleSourceCreate={vi.fn()}
            onOpenCustomGatewayTemplate={vi.fn()}
            onOpenModelTarget={vi.fn()}
            onOpenSoftwarePage={vi.fn()}
          />
        </FeatureProvider>
      </QueryClientProvider>,
    );
    const dialogC2 = await screen.findByRole("dialog", { name: "新增来源" });
    await waitFor(() =>
      expect(unavailablePorts.managedAuth.getOverview).toHaveBeenCalledTimes(1),
    );
    const groupC2 = within(dialogC2).getByRole("radiogroup", {
      name: "选择要连接的官方账号目标",
    });
    expect(within(groupC2).getAllByRole("radio")).toHaveLength(1);
    expect(dialogC2.textContent).toContain("当前没有可用的官方登录服务商");
    await user.click(
      within(dialogC2).getByRole("button", { name: "前往账号页 / 仅保存" }),
    );
    expect(onOpenUnavailable).toHaveBeenCalledWith({
      consumer: null,
      provider: null,
    });
    viewC2.unmount();

    // Case D: preselected Codex (and explicit OpenCode selection) become unsupported after async overview refresh -> must NOT submit stale consumer
    let currentOverview: ManagedAuthOverview | null =
      managedAuthOverviewFixture();
    const asyncChangePorts = createSourceTestPorts();
    asyncChangePorts.managedAuth.getOverview = vi.fn(async () => {
      if (!currentOverview) throw new Error("refresh failed");
      return currentOverview;
    });
    const onOpenAsync = vi.fn();
    let capturedClient!: QueryClient;
    function CaptureClient() {
      capturedClient = useQueryClient();
      return null;
    }
    const viewD = render(
      <QueryClientProvider
        client={
          new QueryClient({ defaultOptions: { queries: { retry: false } } })
        }
      >
        <FeatureProvider ports={asyncChangePorts}>
          <CaptureClient />
          <SourceSetupDialog
            open
            originRef={undefined}
            onOpenChange={vi.fn()}
            currentModelTarget="codex"
            onOpenOfficialLogin={onOpenAsync}
            onOpenApiKeyBatch={vi.fn()}
            onOpenSingleSourceCreate={vi.fn()}
            onOpenCustomGatewayTemplate={vi.fn()}
            onOpenModelTarget={vi.fn()}
            onOpenSoftwarePage={vi.fn()}
          />
        </FeatureProvider>
      </QueryClientProvider>,
    );

    const dialogD = await screen.findByRole("dialog", { name: "新增来源" });
    const groupD = within(dialogD).getByRole("radiogroup", {
      name: "选择要连接的官方账号目标",
    });
    expect(
      await within(groupD).findByRole("radio", { name: /^Codex$/ }),
    ).toHaveAttribute("aria-checked", "true");

    // Async refresh removes codex from openai consumers
    currentOverview = {
      ...managedAuthOverviewFixture(),
      providers: [
        {
          provider: "openai",
          available: true,
          loginMethods: ["device_code"],
          consumers: ["opencode", "fyagent_proxy"],
          reasonCodes: [],
        },
        {
          provider: "xai",
          available: true,
          loginMethods: ["device_code"],
          consumers: ["opencode", "fyagent_proxy"],
          reasonCodes: [],
        },
      ],
    };
    await act(async () => {
      await capturedClient.invalidateQueries({
        queryKey: featureKeys.managedAuthOverview,
      });
    });

    await waitFor(() => {
      expect(
        within(groupD).queryByRole("radio", { name: /^Codex$/ }),
      ).not.toBeInTheDocument();
    });
    expect(
      within(groupD).getByRole("radio", { name: "仅保存官方账号（稍后分配）" }),
    ).toHaveAttribute("aria-checked", "true");
    expect(dialogD.textContent).toContain(
      "原预选的官方登录目标当前已无可用服务商支持",
    );

    await user.click(
      within(dialogD).getByRole("button", { name: "打开官方登录引导" }),
    );
    expect(onOpenAsync).toHaveBeenLastCalledWith({
      consumer: null,
      provider: null,
    });

    // User explicitly picks OpenCode, then async refresh errors -> must fall back safely and never submit stale OpenCode
    await user.click(within(groupD).getByRole("radio", { name: /^OpenCode$/ }));
    expect(
      within(groupD).getByRole("radio", { name: /^OpenCode$/ }),
    ).toHaveAttribute("aria-checked", "true");
    currentOverview = null;
    await act(async () => {
      await capturedClient.invalidateQueries({
        queryKey: featureKeys.managedAuthOverview,
      });
    });
    await waitFor(() => {
      expect(
        within(groupD).queryByRole("radio", { name: /^OpenCode$/ }),
      ).not.toBeInTheDocument();
    });
    expect(
      within(groupD).getByRole("radio", { name: "仅保存官方账号（稍后分配）" }),
    ).toHaveAttribute("aria-checked", "true");
    await user.click(
      within(dialogD).getByRole("button", { name: "前往账号页 / 仅保存" }),
    );
    expect(onOpenAsync).toHaveBeenLastCalledWith({
      consumer: null,
      provider: null,
    });
    viewD.unmount();
  });

  it("clears probeBusy and ignores stale probe results when editing inputs in SingleSourceCreateDialog during an in-flight probe", async () => {
    const user = userEvent.setup();
    const ports = createSourceTestPorts();
    ports.agentInstallReadiness.get = vi.fn(async (agentId) => ({
      configurationEligibility: {
        state: "eligible" as const,
        evidence: "cli_runnable" as const,
      },
      contractVersion: 5 as const,
      agentId,
      reviewedAt: "2026-08-20",
      installState: "installed" as const,
      inventoryState: "single" as const,
      requiresTargetSelection: false,
      updateState: "up_to_date" as const,
      releaseId: null,
      localVersion: "1.0.0",
      remoteVersion: null,
      authOwnership: "agent_owned" as const,
      authState: "unknown" as const,
      sourceKind: "cli_tooling" as const,
      allowedActions: [],
      reasonCodes: [],
    }));
    let resolveProbe!: (
      value: Awaited<ReturnType<FeaturePorts["providers"]["checkModel"]>>,
    ) => void;
    ports.providers.checkModel = vi.fn<FeaturePorts["providers"]["checkModel"]>(
      () =>
        new Promise((resolve) => {
          resolveProbe = resolve;
        }),
    );

    renderAppRoute(["/connections/sources/models?target=claude"], ports);
    await screen.findByTestId("models-page");
    await user.click(screen.getByRole("button", { name: "新增来源" }));
    const wizard = await screen.findByRole("dialog", { name: "新增来源" });
    await user.click(
      within(wizard).getByRole("radio", { name: /填自己的 API Key/ }),
    );
    await user.click(
      within(wizard).getByRole("radio", { name: /为单款软件单独填写 API Key/ }),
    );
    await user.click(
      within(wizard).getByRole("button", { name: /Claude Code/ }),
    );

    const createDialog = await screen.findByRole("dialog", {
      name: "新建来源 · Claude Code",
    });
    await user.type(
      within(createDialog).getByLabelText("配置名称"),
      "Probe Test",
    );
    await user.type(
      within(createDialog).getByLabelText("服务地址"),
      "https://probe-test.example",
    );
    await user.type(
      within(createDialog).getByLabelText("API Key"),
      "sk-probe-explicit-1",
    );
    const modelInput = within(createDialog).getByLabelText("模型 ID");
    await user.type(modelInput, "claude-old");

    await user.click(
      within(createDialog).getByRole("button", { name: "测试连通" }),
    );
    expect(
      within(createDialog).getByRole("button", { name: "测通中…" }),
    ).toBeDisabled();

    // Edit model ID while probe is in-flight -> invalidates stale probe and must NOT wedge probeBusy
    await user.type(modelInput, "-v2");
    await act(async () => {
      resolveProbe({
        requestId: "stale-probe-1",
        terminal: "completed",
        requestCount: 1,
        retryCount: 0,
        inputMode: "compatibility",
        success: true,
        status: "operational",
        message: "ok",
        responseTimeMs: 33,
        httpStatus: 200,
        modelUsed: "claude-old",
        errorCategory: null,
      });
    });

    await waitFor(() => {
      expect(
        within(createDialog).getByRole("button", { name: "测试连通" }),
      ).toBeEnabled();
    });
    expect(createDialog.textContent).not.toContain("连通测试成功");
    expect(
      within(createDialog).getByRole("button", { name: "预览改动范围" }),
    ).toBeEnabled();
  });
});
