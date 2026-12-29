import { installPreflightFixture } from "../../../fixtures/agentInstallPreflight";
import { codexInstallPreflightFixture } from "../../../fixtures/codexInstallPreflight";
import {
  act,
  cleanup,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import {
  MemoryRouter,
  Route,
  Routes,
  useLocation,
  useNavigate,
} from "react-router-dom";
import { afterEach, describe, expect, it, vi } from "vitest";
import { resetBulkAssignmentPendingLocks } from "@/shared/features/bulk-assignment";
import { resetUndoToastStore } from "@/shared/features/change-snapshots-ui/undoToastStore";
import { assignmentReceipt } from "./assignmentReceipt";

import { AgentsPage } from "@/pages/agents/Page";
import * as frontendLifecycle from "@/shared/platform/lifecycle";
import { AGENT_LIFECYCLE_VENDOR_HANDOFF_COPY } from "@/pages/agents/useAgentLifecycleAction";
import {
  AGENT_ACTION_CONTRACT_VERSION,
  AGENT_INSTALL_READINESS_CONTRACT_VERSION,
  type AgentActionJobSnapshot,
  type AgentActionResult,
  type AgentInstallationInventory,
  type AgentInstallReadiness,
  type AgentInstallState,
} from "@/shared/features/agent-install-readiness";
import type { CodexDesktopPort, FeaturePorts } from "@/shared/features/ports";
import { FeatureProvider } from "@/shared/features/provider";
import {
  AGENT_CATALOG_CONTRACT_VERSION,
  AGENT_CATALOG_IDS,
  PROMPT_APP_IDS,
  createMcpAssignments,
  createSkillAssignments,
  type AgentCapabilityId,
  type AgentCatalogEntry,
  type AgentCatalogId,
  type AgentCatalogResult,
  type ManagedPrompt,
  type PromptAppId,
} from "@/shared/features/types";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import type { FirstUseGuideState } from "@/shared/features/first-use-guide";
import { firstUseRecommendations } from "@/pages/agents/firstUseRecommendations";
import { PersistentSurface } from "@/shared/ui/PersistentSurface";

afterEach(() => {
  cleanup();
  resetBulkAssignmentPendingLocks();
  resetUndoToastStore();
});

const capabilityIds: readonly AgentCapabilityId[] = [
  "product.open",
  "app.detect",
  "app.launch",
  "skills.read",
  "skills.write",
  "hooks.read",
  "hooks.write",
  "models.validate",
  "models.write",
  "mcp.validate",
  "mcp.write",
];

const variantById = {
  qoderwork: "qoderwork-cn",
  "trae-work": "trae-work-cn",
  workbuddy: "workbuddy",
  grokbuild: "grokbuild",
  codex: "codex",
  "claude-code": "claude-code",
  opencode: "opencode",
  omp: "omp",
} as const;

function entry(id: AgentCatalogId, displayName: string): AgentCatalogEntry {
  const officialLinks: AgentCatalogEntry["officialLinks"] =
    id === "codex"
      ? []
      : id === "claude-code"
        ? [
            {
              id: "desktop",
              label: "Claude Desktop",
              url: "https://example.test/claude-code",
            },
          ]
        : id === "opencode"
          ? [
              {
                id: "product",
                label: "打开 OpenCode 官方页面",
                url: "https://example.test/opencode",
              },
              {
                id: "desktop",
                label: "打开 OpenCode 官方下载页",
                url: "https://example.test/opencode-desktop",
              },
            ]
          : [
              {
                id: "product",
                label: `打开 ${displayName} 官方页面`,
                url: `https://example.test/${id}`,
              },
            ];
  return {
    id,
    variantId: variantById[id],
    displayName,
    description: `${displayName} 的完整目录说明，用于验证两行摘要与完整介绍访问方式。`,
    officialLinks,
    capabilities: capabilityIds.map((capabilityId) => {
      const qoderModel =
        id === "qoderwork" &&
        (capabilityId === "models.validate" || capabilityId === "models.write");
      const traeModel =
        id === "trae-work" &&
        (capabilityId === "models.validate" || capabilityId === "models.write");
      const codexProduct = id === "codex" && capabilityId === "product.open";
      const runtime =
        capabilityId === "app.detect" || capabilityId === "app.launch";
      return {
        id: capabilityId,
        mode:
          qoderModel || codexProduct
            ? "unsupported"
            : traeModel
              ? "assisted"
              : runtime
                ? "unverified"
                : "direct",
        reasonCode: qoderModel
          ? "vendor_private_storage_unsupported"
          : traeModel
            ? "vendor_ui_required"
            : codexProduct
              ? "no_catalog_product_link"
              : runtime
                ? "trusted_runtime_identity_unavailable"
                : "dedicated_native_contract",
        evidenceIds: ["p0_scope"],
      };
    }),
  };
}

function catalog(): AgentCatalogResult {
  return {
    contractVersion: AGENT_CATALOG_CONTRACT_VERSION,
    reviewedAt: "2026-08-26",
    agents: [
      entry("qoderwork", "QoderWork CN"),
      entry("trae-work", "TRAE Work CN"),
      entry("workbuddy", "WorkBuddy"),
      entry("grokbuild", "Grok Build"),
      entry("codex", "Codex"),
      entry("claude-code", "Claude Code"),
      entry("opencode", "OpenCode"),
      entry("omp", "Oh My Pi (omp)"),
    ],
  };
}

function readiness(
  agentId: AgentCatalogId,
  installState: AgentInstallState = "installed",
  overrides: Partial<AgentInstallReadiness> = {},
): AgentInstallReadiness {
  return {
    contractVersion: AGENT_INSTALL_READINESS_CONTRACT_VERSION,
    configurationEligibility:
      installState === "installed" || installState === "installed_not_runnable"
        ? { state: "eligible", evidence: "installation_detected" }
        : {
            state:
              installState === "not_installed" ? "not_detected" : installState,
            evidence: "none",
          },
    reviewedAt: "2026-08-29",
    inventoryState: "single",
    requiresTargetSelection: false,
    updateState: installState === "installed" ? "up_to_date" : "unknown",
    releaseId: null,
    localVersion:
      installState === "installed" || installState === "installed_not_runnable"
        ? "1.0.0"
        : null,
    remoteVersion: null,
    authOwnership: "agent_owned",
    authState: "unknown",
    sourceKind: "managed_desktop",
    allowedActions: [],
    reasonCodes: ["auth_state_unknown"],
    ...overrides,
    agentId,
    installState,
  };
}

function installationInventory(
  agentId: AgentCatalogId,
): AgentInstallationInventory {
  return {
    contractVersion: 1,
    inventoryId: `i1:${"a".repeat(32)}`,
    agentId,
    state: "single",
    candidates: [
      {
        candidateId: `c1:${"b".repeat(32)}`,
        candidateRevision: `r1:${"c".repeat(64)}`,
        agentId,
        scope: "current_user",
        owner: "vendor_installer",
        packageKind: "app_bundle",
        localVersion: "1.0.0",
        launchEligible: true,
        installEligible: false,
        updateEligible: true,
        reasonCodes: [],
        evidenceCodes: ["bundle_identity"],
        locationLabel: "当前用户安装",
      },
    ],
    freshDestinations: [
      {
        destinationId: `d1:${"d".repeat(32)}`,
        destinationRevision: `r1:${"e".repeat(64)}`,
        scope: "current_user",
        owner: "vendor_installer",
        packageKind: "app_bundle",
        requiresElevation: false,
        writable: true,
        eligible: true,
        reasonCodes: [],
        locationLabel: "当前用户应用目录",
      },
    ],
    reasonCodes: [],
  };
}

function promptStores(): Record<PromptAppId, ManagedPrompt[]> {
  const stores = {} as Record<PromptAppId, ManagedPrompt[]>;
  for (const app of PROMPT_APP_IDS) {
    stores[app] = [];
  }
  return stores;
}

function configuredPorts(): FeaturePorts {
  const ports = createBrowserFeaturePorts();
  ports.catalog.get = vi.fn(async () => catalog());
  ports.agentInstallReadiness.get = vi.fn(async (agentId) =>
    readiness(agentId),
  );
  ports.agentInstallReadiness.getInventory = vi.fn(async (agentId) =>
    installationInventory(agentId),
  );
  ports.agentInstallReadiness.startAction = vi.fn();
  ports.agentInstallReadiness.cancelAction = vi.fn();
  ports.agentInstallReadiness.getActionJob = vi.fn();
  ports.tooling.getSnapshot = vi.fn(async () => ({
    localVersion: "1.0.5",
    latestVersion: "1.0.6",
    distributionOwner: "native_internal" as const,
    latestSource: "native_internal" as const,
    latestAuthority: null,
    installedButBroken: false,
    error: null,
  }));
  ports.tooling.installOfficialNpm = vi.fn();
  ports.tooling.installNative = vi.fn();

  const skills = [
    {
      id: "review",
      name: "Review Companion",
      description: "审查交互与状态反馈",
      directory: "review-companion",
      repoOwner: "fyagent",
      repoName: "skills-review",
      apps: createSkillAssignments(["claude"]),
      installedAt: 1,
      updatedAt: 2,
    },
    {
      id: "release-notes",
      name: "Release Notes",
      description: "整理发布说明",
      directory: "release-notes",
      apps: createSkillAssignments(["codex"]),
      installedAt: 3,
      updatedAt: 4,
    },
  ];
  ports.skills.getInstalled = vi.fn(async () => structuredClone(skills));
  ports.skills.toggleApp = vi.fn();

  const mcpServers = {
    context: {
      id: "context",
      name: "Context Server",
      description: "提供受控上下文",
      source: "fixture",
      server: { type: "stdio" as const, command: "context-server" },
      apps: createMcpAssignments(["claude"]),
    },
    browser: {
      id: "browser",
      name: "Browser Server",
      description: "浏览器控制",
      source: "fixture",
      server: { type: "http" as const, url: "https://example.test/mcp" },
      apps: createMcpAssignments(["codex"]),
    },
  };
  ports.mcp.getAll = vi.fn(async () => structuredClone(mcpServers));
  ports.mcp.toggleApp = vi.fn();
  ports.changeSnapshots.assign = vi.fn<
    FeaturePorts["changeSnapshots"]["assign"]
  >(async (kind, args) => {
    const resource =
      kind === "skill.bulk"
        ? skills.find((skill) => skill.id === args.ids[0])
        : mcpServers[args.ids[0] as keyof typeof mcpServers];
    if (!resource) throw new Error("missing assignment");
    resource.apps[args.target] = args.enabled;
    return assignmentReceipt(args);
  });

  const prompts = promptStores();
  prompts.codex = [
    {
      id: "active",
      name: "Current prompt",
      content: "当前内容",
      description: "当前启用",
      enabled: true,
    },
    {
      id: "review",
      name: "Review prompt",
      content: "核对状态反馈与真实回读。",
      description: "交互审查",
      enabled: false,
    },
  ];
  ports.prompts.getAll = vi.fn(async (app: PromptAppId) =>
    structuredClone(prompts[app]),
  );
  ports.prompts.enable = vi.fn(async (app: PromptAppId, id: string) => {
    prompts[app] = prompts[app].map((prompt) => ({
      ...prompt,
      enabled: prompt.id === id,
    }));
  });

  ports.traeWork.getModelIds = vi.fn(async () => ({
    modelIds: ["trae-observed-model"],
    revision: "trae-revision",
    truncated: false,
  }));
  ports.workbuddy.getStatus = vi.fn(async () => ({
    path: "~/.workbuddy/models.json",
    backupPath: "~/.workbuddy/models.json.backup",
    exists: true,
    modelCount: 1,
    revision: "workbuddy-revision",
    backupExists: true,
    format: "objectRoot" as const,
  }));
  ports.workbuddy.getModelIds = vi.fn(async () => ({
    ids: ["workbuddy-model"],
    revision: "workbuddy-revision",
  }));
  ports.opencodeModels.getSnapshot = vi.fn(async () => ({
    providers: [
      {
        id: "openai",
        name: "OpenAI",
        modelIds: ["opencode-model"],
        editable: true,
      },
    ],
    revision: "opencode-revision",
    path: "~/.config/opencode/opencode.json",
    backupPath: "~/.config/opencode/opencode.json.backup",
    exists: true,
  }));
  ports.providers.getSummary = vi.fn(async (app) => ({
    providers: {
      current: {
        id: "current",
        name: `${app} provider`,
        modelId: `${app}-model`,
      },
    },
    currentId: "current",
    writeTargets: [],
    live: {
      target: app,
      state: "configured" as const,
      exists: true as const,
      connection: {
        baseUrl: "https://api.example.test/v1",
        modelId: `${app}-model`,
        protocol:
          app === "claude" ? ("anthropic" as const) : ("responses" as const),
      },
    },
  }));
  const codexPlatformVersion = {
    kind: "windows_msix" as const,
    major: 1,
    minor: 2,
    build: 3,
    revision: 4,
  };
  ports.codexDesktop = {
    getLocalStatus: async () => ({
      state: "installed",
      application: {
        stableIdentity: "codex-desktop",
        displayName: "Codex",
        displayVersion: "1.2.3.4",
        platformVersion: codexPlatformVersion,
        architecture: "x86_64",
      },
    }),
    checkLatest: async () => ({
      releaseId: `v1:${"a".repeat(64)}`,
      displayVersion: "1.2.3.4",
      platformVersion: codexPlatformVersion,
      downloadSizeHint: 4096,
      checkedAt: "2026-08-26T00:00:00.000Z",
    }),
    getJob: async () => null,
    prepareInstall: vi.fn(async (id) => codexInstallPreflightFixture(id)),
    startInstall: vi.fn(),
    cancelInstall: vi.fn(),
    launch: vi.fn(),
    openLogDirectory: vi.fn(),
    subscribeJobUpdates: async () => () => undefined,
  } satisfies CodexDesktopPort;
  ports.agentInstallReadiness.preflight = vi.fn(async (request) =>
    installPreflightFixture(request),
  );
  return ports;
}

function LocationProbe() {
  const location = useLocation();
  return (
    <output data-testid="location">
      {location.pathname}
      {location.search}
    </output>
  );
}

function renderPage(
  ports: FeaturePorts,
  initialEntry = "/agents",
  queryClient?: QueryClient,
) {
  return render(
    <MemoryRouter initialEntries={[initialEntry]}>
      <FeatureProvider ports={ports}>
        {queryClient ? (
          <QueryClientProvider client={queryClient}>
            <AgentsPage />
          </QueryClientProvider>
        ) : (
          <AgentsPage />
        )}
        <LocationProbe />
      </FeatureProvider>
    </MemoryRouter>,
  );
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((resolvePromise, rejectPromise) => {
    resolve = resolvePromise;
    reject = rejectPromise;
  });
  return { promise, resolve, reject };
}

describe("first-use software guide", () => {
  function firstUsePorts() {
    const ports = configuredPorts();
    let state: FirstUseGuideState = "pending";
    ports.settings.getFirstUseGuideState = vi.fn(async () => state);
    ports.settings.dismissFirstUseGuide = vi.fn(async () => {
      state = "dismissed";
      return "dismissed" as const;
    });
    ports.settings.save = vi.fn();
    return ports;
  }

  it("takes an unconfigured installed software from the connect drawer to its setup controls without auto-installing", async () => {
    const user = userEvent.setup();
    const ports = firstUsePorts();
    ports.workbuddy.getModelIds = vi.fn(async () => ({
      ids: [],
      revision: "empty",
    }));
    ports.agentInstallReadiness.get = vi.fn(async (agentId) =>
      agentId === "workbuddy"
        ? readiness("workbuddy", "installed", {
            allowedActions: [],
          })
        : readiness(agentId, "not_installed", {
            allowedActions: ["install"],
            releaseId: `v1:${"a".repeat(64)}`,
          }),
    );
    renderPage(ports);

    expect(
      await screen.findByRole("heading", { name: "直接开始你的第一件任务" }),
    ).toBeVisible();
    expect(await screen.findByText("缺账号/模型")).toBeVisible();

    await user.click(screen.getByRole("button", { name: "接通模型或账号" }));
    const drawer = await screen.findByRole("dialog", {
      name: "接通模型或账号",
    });
    await user.click(
      within(drawer).getByRole("button", { name: "配置 WorkBuddy" }),
    );

    expect(
      await screen.findByRole("heading", { name: "设置 WorkBuddy" }),
    ).toBeVisible();
    expect(screen.getByTestId("location")).toHaveTextContent(
      "/agents?setup=workbuddy",
    );
    expect(screen.queryByRole("heading", { name: "Codex" })).toBeNull();
    expect(ports.agentInstallReadiness.startAction).not.toHaveBeenCalled();
    expect(ports.agentInstallReadiness.preflight).not.toHaveBeenCalled();
  });

  it("keeps an existing configuration without probing or writing the model", async () => {
    const user = userEvent.setup();
    const ports = firstUsePorts();
    ports.workbuddy.checkModel = vi.fn();
    ports.workbuddy.fetchModels = vi.fn();
    ports.workbuddy.saveModels = vi.fn();
    ports.agentInstallReadiness.get = vi.fn(async (agentId) =>
      agentId === "workbuddy"
        ? readiness("workbuddy", "installed")
        : readiness(agentId, "not_installed"),
    );
    renderPage(ports);

    expect(await screen.findByText("已就绪")).toBeVisible();
    await user.click(screen.getByRole("button", { name: "接通或切换来源" }));
    const drawer = await screen.findByRole("dialog", {
      name: "接通模型或账号",
    });
    await user.click(
      within(drawer).getByRole("button", { name: "配置 WorkBuddy" }),
    );
    await user.click(
      await screen.findByRole("button", { name: "保留现有配置" }),
    );
    expect(await screen.findByText(/已保留当前设置/)).toBeVisible();
    expect(screen.getByTestId("location")).toHaveTextContent("intent=keep");
    expect(ports.workbuddy.checkModel).not.toHaveBeenCalled();
    expect(ports.workbuddy.fetchModels).not.toHaveBeenCalled();
    expect(ports.workbuddy.saveModels).not.toHaveBeenCalled();
    expect(ports.agentInstallReadiness.startAction).not.toHaveBeenCalled();
  });

  it("opens directly into the task-first canvas with read-only probing and zero write side effects", async () => {
    const ports = firstUsePorts();
    renderPage(ports);
    expect(
      await screen.findByRole("heading", { name: "直接开始你的第一件任务" }),
    ).toHaveFocus();
    expect(screen.getByRole("textbox", { name: /任务内容/ })).toBeEnabled();
    expect(screen.getByRole("button", { name: "查看全部软件" })).toBeEnabled();
    expect(ports.settings.save).not.toHaveBeenCalled();
    expect(ports.settings.dismissFirstUseGuide).not.toHaveBeenCalled();
    expect(ports.agentInstallReadiness.startAction).not.toHaveBeenCalled();
  });

  it.each(["directory", "workbench"] as const)(
    "persists dismissal via %s exit and does not reopen with a new query client",
    async (action) => {
      const user = userEvent.setup();
      const ports = firstUsePorts();
      const view = renderPage(ports);
      await screen.findByRole("heading", { name: "直接开始你的第一件任务" });
      await user.click(
        screen.getByRole("button", {
          name: action === "workbench" ? "跳过，进入工作台" : "查看全部软件",
        }),
      );
      if (action === "directory") {
        expect(
          await screen.findByRole("heading", { name: "我的 AI 软件" }),
        ).toHaveFocus();
      } else {
        await waitFor(() =>
          expect(screen.getByTestId("location")).toHaveTextContent(
            "/workbench",
          ),
        );
      }
      expect(ports.settings.dismissFirstUseGuide).toHaveBeenCalledTimes(1);
      expect(ports.settings.save).not.toHaveBeenCalled();
      expect(ports.agentInstallReadiness.startAction).not.toHaveBeenCalled();
      view.unmount();
      renderPage(ports);
      await screen.findByRole("heading", { name: "我的 AI 软件" });
      expect(
        screen.queryByRole("region", { name: "首次使用引导" }),
      ).not.toBeInTheDocument();
    },
  );

  it("keeps the canvas and draft after a save failure and allows a safe retry", async () => {
    const user = userEvent.setup();
    const ports = firstUsePorts();
    vi.mocked(ports.settings.dismissFirstUseGuide).mockRejectedValueOnce(
      new Error("private native path"),
    );
    renderPage(ports);
    await screen.findByRole("heading", { name: "直接开始你的第一件任务" });
    await user.type(
      screen.getByRole("textbox", { name: /任务内容/ }),
      "保存失败后不应丢失的草稿",
    );
    await user.click(screen.getByRole("button", { name: "查看全部软件" }));
    expect(
      await screen.findByText("暂时无法保存引导状态，请重试。"),
    ).toBeVisible();
    expect(screen.queryByText("private native path")).not.toBeInTheDocument();
    expect(screen.getByRole("textbox", { name: /任务内容/ })).toHaveValue(
      "保存失败后不应丢失的草稿",
    );
    await user.click(screen.getByRole("button", { name: "查看全部软件" }));
    await screen.findByRole("heading", { name: "我的 AI 软件" });
  });

  it("waits for native persistence and admits only one in-flight dismissal", async () => {
    const user = userEvent.setup();
    const ports = firstUsePorts();
    const write = deferred<"dismissed">();
    ports.settings.dismissFirstUseGuide = vi.fn(() => write.promise);
    renderPage(ports);
    await user.dblClick(
      await screen.findByRole("button", { name: "查看全部软件" }),
    );
    expect(ports.settings.dismissFirstUseGuide).toHaveBeenCalledTimes(1);
    const savingButtons = screen.getAllByRole("button", { name: "正在保存…" });
    expect(savingButtons.length).toBeGreaterThan(0);
    for (const button of savingButtons) {
      expect(button).toBeDisabled();
    }
    expect(
      screen.queryByRole("heading", { name: "我的 AI 软件" }),
    ).not.toBeInTheDocument();
    await act(async () => write.resolve("dismissed"));
    await screen.findByRole("heading", { name: "我的 AI 软件" });
  });

  it("does not flash a directory or signal ready before the first-use read settles", async () => {
    const ports = firstUsePorts();
    const read = deferred<FirstUseGuideState>();
    ports.settings.getFirstUseGuideState = vi.fn(() => read.promise);
    const signal = vi
      .spyOn(frontendLifecycle, "signalFrontendReady")
      .mockResolvedValue(undefined);
    renderPage(ports);
    await waitFor(() => expect(ports.catalog.get).toHaveBeenCalled());
    expect(
      screen.queryByRole("region", { name: "AI 软件目录" }),
    ).not.toBeInTheDocument();
    expect(signal).not.toHaveBeenCalled();
    await act(async () => read.resolve("pending"));
    await screen.findByRole("heading", { name: "直接开始你的第一件任务" });
    await waitFor(() => expect(signal).toHaveBeenCalledTimes(1));
  });

  it("does not treat a failed first-use read as a fresh installation", async () => {
    const ports = firstUsePorts();
    ports.settings.getFirstUseGuideState = vi
      .fn()
      .mockRejectedValue(new Error("unavailable"));
    renderPage(ports);
    await screen.findByRole("heading", { name: "我的 AI 软件" });
    expect(
      screen.queryByRole("region", { name: "首次使用引导" }),
    ).not.toBeInTheDocument();
    expect(ports.settings.dismissFirstUseGuide).not.toHaveBeenCalled();
  });

  it("keeps a fresh-user catalog error ready without waiting for guide content", async () => {
    const ports = firstUsePorts();
    ports.catalog.get = vi.fn().mockRejectedValue(new Error("unavailable"));
    const signal = vi
      .spyOn(frontendLifecycle, "signalFrontendReady")
      .mockResolvedValue(undefined);
    renderPage(ports);
    await screen.findByText("无法加载 Agent 目录", {}, { timeout: 3000 });
    await waitFor(() => expect(signal).toHaveBeenCalledTimes(1));
    expect(
      screen.queryByRole("region", { name: "首次使用引导" }),
    ).not.toBeInTheDocument();
    expect(ports.settings.dismissFirstUseGuide).not.toHaveBeenCalled();
  });

  it("leaves explicit configuration links in control", async () => {
    const ports = firstUsePorts();
    renderPage(ports, "/agents?target=codex&section=models");
    await waitFor(() =>
      expect(screen.getByTestId("agents-page")).toHaveAttribute(
        "data-view",
        "configuration",
      ),
    );
    expect(ports.settings.getFirstUseGuideState).not.toHaveBeenCalled();
    expect(
      screen.queryByRole("region", { name: "首次使用引导" }),
    ).not.toBeInTheDocument();
  });

  it.each(["success", "failure"])(
    "reconciles hidden dismissal %s without scanning or stealing focus",
    async (outcome) => {
      const user = userEvent.setup();
      const ports = firstUsePorts();
      const write = deferred<"dismissed">();
      ports.settings.dismissFirstUseGuide = vi
        .fn()
        .mockImplementationOnce(() => write.promise)
        .mockResolvedValue("dismissed");
      const view = (active: boolean) => (
        <MemoryRouter>
          <FeatureProvider ports={ports}>
            <button>Other page</button>
            <PersistentSurface active={active}>
              <AgentsPage />
            </PersistentSurface>
          </FeatureProvider>
        </MemoryRouter>
      );
      const rendered = render(view(true));
      // Wait for initial 300ms read-only first-use probe to settle before testing hidden dismissal
      await screen.findByText("已就绪");
      vi.mocked(ports.agentInstallReadiness.get).mockClear();

      await user.click(screen.getByRole("button", { name: "查看全部软件" }));
      rendered.rerender(view(false));
      await user.click(screen.getByRole("button", { name: "Other page" }));
      await act(async () => {
        if (outcome === "success") write.resolve("dismissed");
        else write.reject(new Error("unavailable"));
      });
      expect(screen.getByRole("button", { name: "Other page" })).toHaveFocus();
      expect(ports.agentInstallReadiness.get).not.toHaveBeenCalled();
      expect(
        screen.queryByText("暂时无法保存引导状态，请重试。"),
      ).not.toBeInTheDocument();
      rendered.rerender(view(true));
      if (outcome === "failure") {
        expect(
          await screen.findByText("暂时无法保存引导状态，请重试。"),
        ).toBeVisible();
        await user.click(screen.getByRole("button", { name: "查看全部软件" }));
      }
      await screen.findByRole("heading", { name: "我的 AI 软件" });
      await waitFor(() =>
        expect(ports.agentInstallReadiness.get).toHaveBeenCalled(),
      );
    },
  );

  it("covers every configurable catalog identity across the office and coding recommendations while excluding official-only apps", () => {
    const entries = catalog().agents;
    expect(entries.map((item) => item.id)).toEqual([...AGENT_CATALOG_IDS]);
    const recommendations = [
      ...firstUseRecommendations(entries, "office"),
      ...firstUseRecommendations(entries, "coding"),
    ];
    expect(new Set(recommendations.map((item) => item.entry.id))).toEqual(
      new Set([
        "workbuddy",
        "codex",
        "claude-code",
        "opencode",
        "omp",
        "grokbuild",
      ]),
    );
    for (const recommendation of recommendations) {
      expect(recommendation.reason.trim()).not.toBe("");
      expect(recommendation.reason).not.toBe(recommendation.entry.description);
    }
  });

  it("keeps coding recommendations in priority order with current names", () => {
    const grok = entry("grokbuild", "Current Grok Build name");
    const codex = entry("codex", "Current Codex name");
    expect(firstUseRecommendations([grok, codex], "coding")).toEqual([
      {
        entry: codex,
        reason: "支持桌面端与终端编码开发，可一键接入主流大模型",
        badge: "可接入自有模型",
      },
      {
        entry: grok,
        reason: "终端编码工具，支持接入自定义 Provider 与 MCP",
        badge: "可接入自有模型",
      },
    ]);
    expect(firstUseRecommendations([grok], "office")).toEqual([]);
  });

  it("only recommends supplied catalog identities and uses their current names", () => {
    const renamed = { ...entry("codex", "Current catalog name") };
    expect(firstUseRecommendations([renamed], "coding")).toEqual([
      {
        entry: renamed,
        reason: "支持桌面端与终端编码开发，可一键接入主流大模型",
        badge: "可接入自有模型",
      },
    ]);
    expect(firstUseRecommendations([renamed], "office")).toEqual([]);
    expect(firstUseRecommendations([], "both")).toEqual([]);
  });
});

const CATALOG_NAMES = [
  "WorkBuddy",
  "Codex",
  "Claude Code",
  "OpenCode",
  "Oh My Pi (omp)",
  "Grok Build",
  "QoderWork CN",
  "TRAE Work CN",
] as const;

function directoryArticle(name: (typeof CATALOG_NAMES)[number]) {
  const heading = screen.getByRole("heading", { name });
  const article = heading.closest("article");
  if (!article) {
    throw new Error(`missing article for ${name}`);
  }
  return article;
}

function configureButton(name: (typeof CATALOG_NAMES)[number]) {
  return within(directoryArticle(name)).getByRole("button", {
    name: "进行配置",
  });
}

function queryConfigureButton(name: (typeof CATALOG_NAMES)[number]) {
  return within(directoryArticle(name)).queryByRole("button", {
    name: "进行配置",
  });
}

describe("V3 Agent directory and configuration shell", () => {
  it("waits for the local directory snapshot before announcing a usable startup surface", async () => {
    const signal = vi
      .spyOn(frontendLifecycle, "signalFrontendReady")
      .mockResolvedValue(undefined);
    const ports = configuredPorts();
    let release!: (value: ReturnType<typeof catalog>) => void;
    ports.catalog.get = vi.fn(
      () =>
        new Promise<ReturnType<typeof catalog>>((resolve) => {
          release = resolve;
        }),
    );
    renderPage(ports);
    await waitFor(() => expect(ports.catalog.get).toHaveBeenCalledTimes(1));
    expect(signal).not.toHaveBeenCalled();
    release(catalog());
    await waitFor(() => expect(signal).toHaveBeenCalledTimes(1));
    expect(screen.getByRole("region", { name: "AI 软件目录" })).toBeVisible();
  });
  it.each(["multiple", "unknown"] as const)(
    "opens Claude configuration while preserving %s installation uncertainty",
    async (inventoryState) => {
      const user = userEvent.setup();
      const ports = configuredPorts();
      ports.agentInstallReadiness.get = vi.fn(async (agentId) =>
        agentId === "claude-code"
          ? readiness(agentId, "unknown", {
              sourceKind: "cli_tooling",
              inventoryState,
              requiresTargetSelection: inventoryState === "multiple",
              configurationEligibility: {
                state: "eligible",
                evidence: "cli_runnable",
              },
              allowedActions: [],
            })
          : readiness(agentId, "not_installed"),
      );
      renderPage(ports);
      await waitFor(() => expect(configureButton("Claude Code")).toBeEnabled());
      const card = directoryArticle("Claude Code");
      expect(within(card).getByText("状态未知")).toBeVisible();
      expect(
        within(card).getByText(/已检测到可运行的 CLI，可进入配置/),
      ).toBeVisible();
      expect(
        within(card).queryByRole("button", { name: /安装|更新/ }),
      ).not.toBeInTheDocument();
      await user.click(configureButton("Claude Code"));
      await waitFor(() =>
        expect(screen.getByTestId("agents-page")).toHaveAttribute(
          "data-view",
          "configuration",
        ),
      );
      expect(ports.agentInstallReadiness.startAction).not.toHaveBeenCalled();
    },
  );

  it("keeps 安装 and rescan entry on a cli_tooling card whose install state is unknown without showing 当前不可用", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    let grokState: AgentInstallReadiness["installState"] = "unknown";
    ports.agentInstallReadiness.get = vi.fn(async (agentId) =>
      agentId === "grokbuild"
        ? readiness(agentId, grokState, {
            sourceKind: "cli_tooling",
            inventoryState: grokState === "installed" ? "single" : "unknown",
            allowedActions: grokState === "installed" ? [] : ["install"],
            configurationEligibility:
              grokState === "installed"
                ? { state: "eligible", evidence: "cli_runnable" }
                : { state: "unknown", evidence: "none" },
          })
        : readiness(agentId, "installed"),
    );
    renderPage(ports);
    await waitFor(() =>
      expect(
        within(directoryArticle("Grok Build")).getByText("状态未知"),
      ).toBeVisible(),
    );
    const card = directoryArticle("Grok Build");
    expect(
      await within(card).findByRole("button", { name: "安装" }),
    ).toBeVisible();
    expect(within(card).getByText("状态未知")).toBeVisible();
    expect(within(card).queryByText("当前不可用")).not.toBeInTheDocument();

    const rescan = await screen.findByRole("button", { name: "重新扫描" });
    expect(rescan).toBeEnabled();
    grokState = "installed";
    await user.click(rescan);
    await waitFor(() => expect(configureButton("Grok Build")).toBeEnabled());
    expect(
      within(directoryArticle("Grok Build")).queryByText("状态未知"),
    ).toBeNull();
  });

  it("shows all catalog rows immediately and settles readiness progressively", async () => {
    const ports = configuredPorts();
    const reads = {} as Record<
      AgentCatalogId,
      ReturnType<typeof deferred<AgentInstallReadiness>>
    >;
    for (const agentId of AGENT_CATALOG_IDS) {
      reads[agentId] = deferred<AgentInstallReadiness>();
    }
    ports.agentInstallReadiness.get = vi.fn(
      async (agentId: AgentCatalogId) => reads[agentId].promise,
    );
    renderPage(ports);

    expect(
      await screen.findByRole("heading", { name: "我的 AI 软件" }),
    ).toBeVisible();
    expect(screen.getByTestId("agents-page")).toHaveAttribute(
      "data-view",
      "directory",
    );
    const articles = await screen.findAllByRole("article");
    expect(articles).toHaveLength(8);
    expect(
      articles.map(
        (item) => within(item).getByRole("heading", { level: 2 }).textContent,
      ),
    ).toEqual([...CATALOG_NAMES]);
    expect(directoryArticle("QoderWork CN")).toHaveAttribute(
      "data-official-only",
      "true",
    );
    expect(
      within(directoryArticle("QoderWork CN")).getByText("仅支持官方模型"),
    ).toBeVisible();
    expect(directoryArticle("TRAE Work CN")).toHaveAttribute(
      "data-official-only",
      "true",
    );
    expect(screen.getByRole("button", { name: "扫描中…" })).toBeDisabled();
    expect(screen.getByText("正在扫描本机 AI 软件")).toBeVisible();
    expect(screen.getByText("已发现 0 个")).toBeVisible();
    expect(
      screen.queryByRole("button", { name: /取消扫描/ }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByText("未发现已安装的 AI 软件"),
    ).not.toBeInTheDocument();
    expect(ports.agentInstallReadiness.get).toHaveBeenCalled();

    for (const name of CATALOG_NAMES) {
      expect(queryConfigureButton(name)).not.toBeInTheDocument();
      expect(
        within(directoryArticle(name)).getByText(
          name === "TRAE Work CN" ? "暂不支持" : "正在扫描",
        ),
      ).toBeVisible();
    }
    expect(
      within(directoryArticle("TRAE Work CN")).getByText(
        "默认扫描已跳过，暂不支持在 FyAgent 中配置模型。",
      ),
    ).toBeVisible();

    reads.qoderwork.resolve(readiness("qoderwork", "installed"));
    await waitFor(() => expect(screen.getByText("已发现 1 个")).toBeVisible());
    await waitFor(() => expect(configureButton("QoderWork CN")).toBeEnabled());
    expect(queryConfigureButton("Codex")).not.toBeInTheDocument();
    expect(
      within(directoryArticle("Codex")).getByText("正在扫描"),
    ).toBeVisible();

    reads["trae-work"].resolve(readiness("trae-work", "unknown"));
    reads.workbuddy.resolve(readiness("workbuddy", "installed_not_runnable"));
    for (const agentId of AGENT_CATALOG_IDS.slice(3)) {
      reads[agentId].resolve(readiness(agentId, "not_installed"));
    }

    expect(
      await screen.findByRole("button", { name: "重新扫描" }),
    ).toBeEnabled();
    expect(screen.getAllByRole("article")).toHaveLength(8);
    expect(configureButton("QoderWork CN")).toBeEnabled();
    expect(configureButton("WorkBuddy")).toBeEnabled();
    expect(
      within(directoryArticle("QoderWork CN")).getByText("已安装"),
    ).toBeVisible();
    expect(
      within(directoryArticle("WorkBuddy")).getByText("已检测"),
    ).toBeVisible();
    expect(queryConfigureButton("TRAE Work CN")).not.toBeInTheDocument();
    expect(queryConfigureButton("Grok Build")).not.toBeInTheDocument();
    expect(queryConfigureButton("Codex")).not.toBeInTheDocument();
    expect(queryConfigureButton("Claude Code")).not.toBeInTheDocument();
    expect(queryConfigureButton("OpenCode")).not.toBeInTheDocument();
    expect(queryConfigureButton("Oh My Pi (omp)")).not.toBeInTheDocument();
    expect(
      within(directoryArticle("TRAE Work CN")).getByText("暂不支持"),
    ).toBeVisible();
    expect(within(directoryArticle("Codex")).getByText("未安装")).toBeVisible();
    expect(
      screen.queryByRole("button", { name: "安装" }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "更新" }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByText(/“未确认”不等于“未安装”/),
    ).not.toBeInTheDocument();
    expect(screen.queryByText(/上次扫描：/)).not.toBeInTheDocument();
    expect(screen.queryByText("查看完整介绍")).not.toBeInTheDocument();
    expect(ports.agentInstallReadiness.get).toHaveBeenCalledTimes(7);
    expect(ports.agentInstallReadiness.get).not.toHaveBeenCalledWith(
      "trae-work",
    );
  });

  it("keeps all rows after a complete not-installed scan and retains results when a rescan fails", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    ports.agentInstallReadiness.get = vi.fn(async (agentId) =>
      readiness(agentId, "not_installed"),
    );
    renderPage(ports);

    expect(await screen.findAllByRole("article")).toHaveLength(8);
    expect(
      await screen.findByRole("button", { name: "重新扫描" }),
    ).toBeEnabled();
    expect(
      screen.queryByText("未发现已安装的 AI 软件"),
    ).not.toBeInTheDocument();
    expect(queryConfigureButton("QoderWork CN")).not.toBeInTheDocument();

    vi.mocked(ports.agentInstallReadiness.get).mockRejectedValue(
      new Error("readiness offline"),
    );
    await user.click(screen.getByRole("button", { name: "重新扫描" }));
    expect(
      await screen.findByText(/本次扫描未能读取任何软件状态/),
    ).toHaveTextContent("已保留上次成功结果");
    expect(screen.getAllByRole("article")).toHaveLength(8);
    expect(queryConfigureButton("QoderWork CN")).not.toBeInTheDocument();
    expect(
      within(directoryArticle("QoderWork CN")).getByText("读取失败"),
    ).toBeVisible();
    expect(screen.getByRole("button", { name: "重新扫描" })).toBeEnabled();
  });

  it("fails closed when the first readiness scan cannot be read", async () => {
    const ports = configuredPorts();
    ports.agentInstallReadiness.get = vi.fn(async () => {
      throw new Error("readiness offline");
    });
    // This case checks the first failed scan, not the provider's retry policy.
    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    renderPage(ports, "/agents", queryClient);

    expect(
      await screen.findByText(/本次扫描未能读取任何软件状态/),
    ).toHaveTextContent("请重试");
    const card = directoryArticle("QoderWork CN");
    expect(within(card).getByText("读取失败")).toBeVisible();
    expect(queryConfigureButton("QoderWork CN")).not.toBeInTheDocument();
    expect(
      within(card).queryByRole("button", { name: /^(?:安装|更新)$/ }),
    ).not.toBeInTheDocument();
    expect(ports.agentInstallReadiness.preflight).not.toHaveBeenCalled();
    expect(ports.agentInstallReadiness.startAction).not.toHaveBeenCalled();
  });

  it.each([
    { agentId: "claude-code", name: "Claude Code", sourceKind: "cli_tooling" },
    { agentId: "grokbuild", name: "Grok Build", sourceKind: "cli_tooling" },
    { agentId: "opencode", name: "OpenCode", sourceKind: "managed_desktop" },
  ] as const)(
    "installs $name through one directory card and its checked native request",
    async ({ agentId, name, sourceKind }) => {
      const user = userEvent.setup();
      const ports = configuredPorts();
      let installed = false;
      const entries = catalog();
      entries.agents = entries.agents.map(
        (item): AgentCatalogEntry =>
          item.id === "claude-code"
            ? {
                ...item,
                officialLinks: [
                  {
                    id: "product",
                    label: "Claude Code 官方页面",
                    url: "https://example.test/claude-code",
                  },
                ],
              }
            : item,
      );
      ports.catalog.get = vi.fn(async () => entries);
      ports.agentInstallReadiness.get = vi.fn(async (id) =>
        id === agentId
          ? readiness(id, installed ? "installed" : "not_installed", {
              sourceKind,
              inventoryState: installed ? "single" : "not_observed",
              allowedActions: installed ? [] : ["install", "auth_login"],
              configurationEligibility: installed
                ? {
                    state: "eligible",
                    evidence:
                      sourceKind === "cli_tooling"
                        ? "cli_runnable"
                        : "installation_detected",
                  }
                : { state: "not_detected", evidence: "none" },
            })
          : readiness(id),
      );
      ports.agentInstallReadiness.preflight = vi.fn(async (request) => ({
        ...installPreflightFixture(request),
        ...(sourceKind === "cli_tooling"
          ? {
              downloadUrl: null,
              requiredBytes: null,
              runtime: "node_npm" as const,
              spaceBudgetBasis: "cli_unknown" as const,
            }
          : {}),
      }));
      ports.agentInstallReadiness.startAction = vi.fn(
        async (): Promise<AgentActionResult> => {
          installed = true;
          return {
            contractVersion: AGENT_ACTION_CONTRACT_VERSION,
            agentId,
            action: "install",
            jobId: null,
            stage: "succeeded",
            reasonCode: null,
          };
        },
      );
      renderPage(ports);

      expect(
        await screen.findByRole("button", { name: "重新扫描" }),
      ).toBeEnabled();
      const card = directoryArticle(name);
      expect(
        screen
          .getAllByRole("article")
          .filter((item) =>
            within(item).queryByRole("heading", { name, level: 2 }),
          ),
      ).toHaveLength(1);
      expect(
        within(card).queryByRole("heading", {
          name: /Claude Desktop|命令行|桌面应用/,
        }),
      ).not.toBeInTheDocument();
      expect(
        within(card).queryByRole("button", { name: "登录" }),
      ).not.toBeInTheDocument();
      await user.click(
        await within(card).findByRole("button", { name: "安装" }),
      );
      const dialog = await screen.findByRole("dialog", {
        name: `安装 ${name}`,
      });
      expect(ports.agentInstallReadiness.startAction).not.toHaveBeenCalled();
      expect(ports.tooling.installNative).not.toHaveBeenCalled();
      expect(ports.tooling.installOfficialNpm).not.toHaveBeenCalled();
      const checkedRequest = {
        agentId,
        action: "install",
        inventoryId: `i1:${"a".repeat(32)}`,
        targetId: `d1:${"d".repeat(32)}`,
        expectedTargetRevision: `r1:${"e".repeat(64)}`,
      };
      expect(ports.agentInstallReadiness.preflight).toHaveBeenCalledWith(
        checkedRequest,
      );
      if (sourceKind === "cli_tooling") {
        expect(within(dialog).getByText(/Node\.js \/ npm/)).toBeInTheDocument();
        expect(
          within(dialog).queryByText(/Claude Desktop/),
        ).not.toBeInTheDocument();
      }
      await user.click(
        within(dialog).getByRole("button", {
          name: sourceKind === "cli_tooling" ? "开始命令行安装" : "开始安装",
        }),
      );
      await waitFor(() => expect(configureButton(name)).toBeEnabled());
      expect(
        ports.agentInstallReadiness.startAction,
      ).toHaveBeenCalledExactlyOnceWith(checkedRequest);
      expect(ports.agentInstallReadiness.getActionJob).not.toHaveBeenCalled();
      expect(ports.tooling.installNative).not.toHaveBeenCalled();
      expect(ports.tooling.installOfficialNpm).not.toHaveBeenCalled();
    },
  );

  it("keeps an ineligible system destination out of preflight and native writes", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    const dests = installationInventory("qoderwork");
    dests.state = "not_observed";
    dests.candidates = [];
    dests.freshDestinations = [
      {
        ...dests.freshDestinations[0],
        scope: "all_users",
        requiresElevation: true,
        writable: false,
        eligible: false,
        reasonCodes: ["authorization_required"],
        locationLabel: "系统应用程序文件夹",
      },
    ];
    ports.agentInstallReadiness.get = vi.fn(async (agentId) =>
      agentId === "qoderwork"
        ? readiness(agentId, "not_installed", { allowedActions: ["install"] })
        : readiness(agentId),
    );
    ports.agentInstallReadiness.getInventory = vi.fn(async (agentId) =>
      agentId === "qoderwork" ? dests : installationInventory(agentId),
    );
    renderPage(ports);

    expect(
      await screen.findByRole("button", { name: "重新扫描" }),
    ).toBeEnabled();
    await user.click(
      await within(directoryArticle("QoderWork CN")).findByRole("button", {
        name: "选择安装目标",
      }),
    );
    const dialog = await screen.findByRole("dialog", {
      name: "选择 QoderWork CN 的安装位置",
    });
    expect(
      within(dialog).getByText(/没有找到可用于此操作的安装/),
    ).toBeVisible();
    expect(within(dialog).queryByRole("radio")).not.toBeInTheDocument();
    expect(
      within(dialog).getByRole("button", { name: "检查并继续" }),
    ).toBeDisabled();
    await user.click(within(dialog).getByRole("button", { name: "取消" }));
    expect(queryConfigureButton("QoderWork CN")).not.toBeInTheDocument();
    expect(ports.agentInstallReadiness.preflight).not.toHaveBeenCalled();
    expect(ports.agentInstallReadiness.startAction).not.toHaveBeenCalled();
  });

  it("shows a preflight failure on the directory card before starting an install", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    ports.agentInstallReadiness.get = vi.fn(async (agentId) =>
      agentId === "qoderwork"
        ? readiness(agentId, "not_installed", { allowedActions: ["install"] })
        : readiness(agentId),
    );
    ports.agentInstallReadiness.preflight = vi.fn(async () => {
      throw { reasonCode: "insufficient_disk_space" };
    });
    renderPage(ports);

    expect(
      await screen.findByRole("button", { name: "重新扫描" }),
    ).toBeEnabled();
    await user.click(
      await within(directoryArticle("QoderWork CN")).findByRole("button", {
        name: "安装",
      }),
    );
    expect(
      await within(directoryArticle("QoderWork CN")).findByRole("status"),
    ).toHaveTextContent("安装所需的磁盘空间不足");
    expect(
      screen.queryByRole("dialog", { name: "安装 QoderWork CN" }),
    ).not.toBeInTheDocument();
    expect(queryConfigureButton("QoderWork CN")).not.toBeInTheDocument();
    expect(ports.agentInstallReadiness.startAction).not.toHaveBeenCalled();
    expect(ports.agentInstallReadiness.getActionJob).not.toHaveBeenCalled();
  });

  it("preserves Grok's observed installation when the native owner requires manual updating", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    ports.agentInstallReadiness.get = vi.fn(async (agentId) =>
      agentId === "grokbuild"
        ? readiness(agentId, "installed", {
            sourceKind: "cli_tooling",
            configurationEligibility: {
              state: "eligible",
              evidence: "cli_runnable",
            },
            updateState: "update_available",
            allowedActions: ["update"],
            localVersion: "1.0.5",
            remoteVersion: "1.0.13",
          })
        : readiness(agentId),
    );
    ports.agentInstallReadiness.preflight = vi.fn(async () => {
      throw { reasonCode: "tool_owner_unsupported" };
    });
    renderPage(ports);

    expect(
      await screen.findByRole("button", { name: "重新扫描" }),
    ).toBeEnabled();
    const card = directoryArticle("Grok Build");
    await user.click(
      await within(card).findByRole("button", { name: "更新到 1.0.13" }),
    );
    expect(
      await within(card).findByText(/当前安装来源或位置无法确认/),
    ).toHaveTextContent(
      "请使用原安装方式更新；FyAgent 不会将它改为另一种安装方式",
    );
    expect(configureButton("Grok Build")).toBeEnabled();
    expect(within(card).queryByText("官方资料与许可")).not.toBeInTheDocument();
    await user.click(configureButton("Grok Build"));
    const detail = await screen.findByRole("region", {
      name: "Grok Build 配置",
    });
    await user.click(within(detail).getByText("官方资料与许可"));
    expect(
      within(detail).getByRole("button", { name: /打开 Grok Build 官方页面/ }),
    ).toBeVisible();
    expect(ports.agentInstallReadiness.startAction).not.toHaveBeenCalled();
    expect(ports.tooling.installNative).not.toHaveBeenCalled();
    expect(ports.tooling.installOfficialNpm).not.toHaveBeenCalled();
  });

  it("offers 安装 only when not_installed and backend allows it, then waits for readback", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    const downloadJob = deferred<AgentActionJobSnapshot>();
    const actionJob = deferred<AgentActionJobSnapshot>();
    const postActionRead = deferred<AgentInstallReadiness>();
    let scanComplete = false;
    ports.agentInstallReadiness.get = vi.fn(async (agentId: AgentCatalogId) => {
      if (scanComplete && agentId === "qoderwork") {
        return postActionRead.promise;
      }
      if (agentId === "qoderwork") {
        return readiness("qoderwork", "not_installed", {
          allowedActions: ["install"],
          releaseId: `v1:${"a".repeat(64)}`,
        });
      }
      return readiness(agentId, "installed");
    });
    ports.agentInstallReadiness.startAction = vi.fn(
      async (): Promise<AgentActionResult> => ({
        contractVersion: AGENT_ACTION_CONTRACT_VERSION,
        agentId: "qoderwork",
        action: "install",
        jobId: "job-1",
        stage: "checking",
        reasonCode: null,
      }),
    );
    ports.agentInstallReadiness.getActionJob = vi
      .fn(async () => actionJob.promise)
      .mockImplementationOnce(async () => downloadJob.promise);
    renderPage(ports);

    expect(
      await screen.findByRole("button", { name: "重新扫描" }),
    ).toBeEnabled();
    scanComplete = true;
    expect(
      await within(directoryArticle("QoderWork CN")).findByRole("button", {
        name: "安装",
      }),
    ).toBeVisible();
    expect(
      within(directoryArticle("WorkBuddy")).queryByRole("button", {
        name: "安装",
      }),
    ).not.toBeInTheDocument();
    expect(queryConfigureButton("QoderWork CN")).not.toBeInTheDocument();

    await user.click(
      within(directoryArticle("QoderWork CN")).getByRole("button", {
        name: "安装",
      }),
    );
    expect(ports.agentInstallReadiness.startAction).not.toHaveBeenCalled();
    await user.click(await screen.findByRole("button", { name: "开始安装" }));
    expect(
      await within(directoryArticle("QoderWork CN")).findByText("正在检查来源"),
    ).toBeVisible();
    expect(queryConfigureButton("QoderWork CN")).not.toBeInTheDocument();
    expect(ports.agentInstallReadiness.startAction).toHaveBeenCalledWith({
      agentId: "qoderwork",
      action: "install",
      expectedReleaseId: `v1:${"a".repeat(64)}`,
      inventoryId: `i1:${"a".repeat(32)}`,
      targetId: `d1:${"d".repeat(32)}`,
      expectedTargetRevision: `r1:${"e".repeat(64)}`,
    });

    downloadJob.resolve({
      contractVersion: AGENT_ACTION_CONTRACT_VERSION,
      jobId: "job-1",
      agentId: "qoderwork",
      action: "install",
      stage: "downloading",
      cancellable: true,
      reasonCode: null,
      transfer: {
        phase: "download",
        completedBytes: 3744,
        totalBytes: 10_000,
        attempt: 1,
        maxAttempts: 3,
        sequence: 1,
        observedAt: "2026-08-14T00:00:01.000Z",
      },
    });
    expect(
      await within(directoryArticle("QoderWork CN")).findByText("下载中 37.4%"),
    ).toBeVisible();
    expect(
      within(directoryArticle("QoderWork CN")).queryByText(/0 B\/s/),
    ).not.toBeInTheDocument();
    expect(queryConfigureButton("QoderWork CN")).not.toBeInTheDocument();
    expect(ports.agentInstallReadiness.startAction).toHaveBeenCalledTimes(1);

    actionJob.resolve({
      contractVersion: AGENT_ACTION_CONTRACT_VERSION,
      jobId: "job-1",
      agentId: "qoderwork",
      action: "install",
      stage: "succeeded",
      cancellable: false,
      reasonCode: null,
      transfer: null,
    });
    expect(
      await within(directoryArticle("QoderWork CN")).findByText(
        "正在更新安装状态",
      ),
    ).toBeVisible();
    expect(queryConfigureButton("QoderWork CN")).not.toBeInTheDocument();

    postActionRead.resolve(
      readiness("qoderwork", "installed", { allowedActions: [] }),
    );
    await waitFor(() => expect(configureButton("QoderWork CN")).toBeEnabled());
    expect(
      within(directoryArticle("QoderWork CN")).queryByRole("button", {
        name: "安装",
      }),
    ).not.toBeInTheDocument();
  });

  it("opens an install-target dialog from the directory instead of leaving the list", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    const actionJob = deferred<AgentActionJobSnapshot>();
    const dests: AgentInstallationInventory = {
      ...installationInventory("qoderwork"),
      state: "not_observed",
      candidates: [],
      freshDestinations: [
        {
          destinationId: `d1:${"d".repeat(32)}`,
          destinationRevision: `r1:${"e".repeat(64)}`,
          scope: "current_user",
          owner: "vendor_installer",
          packageKind: "app_bundle",
          requiresElevation: false,
          writable: true,
          eligible: true,
          reasonCodes: [],
          locationLabel: "当前用户应用目录",
        },
        {
          destinationId: `d1:${"f".repeat(32)}`,
          destinationRevision: `r1:${"g".repeat(64)}`,
          scope: "all_users",
          owner: "vendor_installer",
          packageKind: "app_bundle",
          requiresElevation: false,
          writable: true,
          eligible: true,
          reasonCodes: [],
          locationLabel: "/Applications",
        },
      ],
    };
    ports.agentInstallReadiness.get = vi.fn(async (agentId: AgentCatalogId) => {
      if (agentId === "qoderwork") {
        return readiness("qoderwork", "not_installed", {
          allowedActions: ["install"],
          releaseId: `v1:${"a".repeat(64)}`,
          inventoryState: "multiple",
          requiresTargetSelection: true,
        });
      }
      return readiness(agentId, "installed");
    });
    ports.agentInstallReadiness.getInventory = vi.fn(async (agentId) =>
      agentId === "qoderwork" ? dests : installationInventory(agentId),
    );
    ports.agentInstallReadiness.startAction = vi.fn(
      async (): Promise<AgentActionResult> => ({
        contractVersion: AGENT_ACTION_CONTRACT_VERSION,
        agentId: "qoderwork",
        action: "install",
        jobId: "job-1",
        stage: "checking",
        reasonCode: null,
      }),
    );
    ports.agentInstallReadiness.getActionJob = vi.fn(
      async () => actionJob.promise,
    );
    renderPage(ports);

    expect(
      await screen.findByRole("button", { name: "重新扫描" }),
    ).toBeEnabled();
    await user.click(
      await within(directoryArticle("QoderWork CN")).findByRole("button", {
        name: "选择安装目标",
      }),
    );
    const dialog = await screen.findByRole("dialog", {
      name: "选择 QoderWork CN 的安装位置",
    });
    expect(within(dialog).getByText("推荐")).toBeVisible();
    expect(
      within(dialog).getByRole("radio", { name: /当前用户应用目录/ }),
    ).toBeChecked();
    expect(screen.getByTestId("agents-page")).toHaveAttribute(
      "data-view",
      "directory",
    );
    await user.click(
      within(dialog).getByRole("button", { name: "检查并继续" }),
    );
    expect(ports.agentInstallReadiness.startAction).not.toHaveBeenCalled();
    await user.click(await screen.findByRole("button", { name: "开始安装" }));
    await waitFor(() =>
      expect(
        screen.queryByRole("dialog", {
          name: "选择 QoderWork CN 的安装位置",
        }),
      ).not.toBeInTheDocument(),
    );
    expect(
      await within(directoryArticle("QoderWork CN")).findByText("正在检查来源"),
    ).toBeVisible();
    await waitFor(() =>
      expect(ports.agentInstallReadiness.startAction).toHaveBeenCalledWith({
        agentId: "qoderwork",
        action: "install",
        expectedReleaseId: `v1:${"a".repeat(64)}`,
        inventoryId: `i1:${"a".repeat(32)}`,
        targetId: `d1:${"d".repeat(32)}`,
        expectedTargetRevision: `r1:${"e".repeat(64)}`,
      }),
    );
    actionJob.resolve({
      contractVersion: AGENT_ACTION_CONTRACT_VERSION,
      jobId: "job-1",
      agentId: "qoderwork",
      action: "install",
      stage: "succeeded",
      cancellable: false,
      reasonCode: null,
      transfer: null,
    });
    // The job completion triggers readiness and inventory readback. Await the
    // resulting action, not just the deferred promise, before test cleanup.
    expect(
      await within(directoryArticle("QoderWork CN")).findByRole("button", {
        name: "选择安装目标",
      }),
    ).toBeEnabled();
    expect(queryConfigureButton("QoderWork CN")).not.toBeInTheDocument();
  });

  it("does not enable configure after a succeeded job until readback proves installation", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    const postActionRead = deferred<AgentInstallReadiness>();
    let scanComplete = false;
    ports.agentInstallReadiness.get = vi.fn(async (agentId: AgentCatalogId) => {
      if (scanComplete && agentId === "qoderwork")
        return postActionRead.promise;
      if (agentId === "qoderwork") {
        return readiness("qoderwork", "not_installed", {
          allowedActions: ["install"],
          releaseId: `v1:${"b".repeat(64)}`,
        });
      }
      return readiness(agentId, "installed");
    });
    ports.agentInstallReadiness.startAction = vi.fn(
      async (): Promise<AgentActionResult> => ({
        contractVersion: AGENT_ACTION_CONTRACT_VERSION,
        agentId: "qoderwork",
        action: "install",
        jobId: "job-2",
        stage: "checking",
        reasonCode: null,
      }),
    );
    ports.agentInstallReadiness.getActionJob = vi.fn(
      async (): Promise<AgentActionJobSnapshot> => ({
        contractVersion: AGENT_ACTION_CONTRACT_VERSION,
        jobId: "job-2",
        agentId: "qoderwork",
        action: "install",
        stage: "succeeded",
        cancellable: false,
        reasonCode: null,
        transfer: null,
      }),
    );
    renderPage(ports);
    expect(
      await screen.findByRole("button", { name: "重新扫描" }),
    ).toBeEnabled();
    scanComplete = true;

    await user.click(
      await within(directoryArticle("QoderWork CN")).findByRole("button", {
        name: "安装",
      }),
    );
    expect(ports.agentInstallReadiness.startAction).not.toHaveBeenCalled();
    await user.click(await screen.findByRole("button", { name: "开始安装" }));
    expect(
      await within(directoryArticle("QoderWork CN")).findByText(
        "正在更新安装状态",
      ),
    ).toBeVisible();
    expect(queryConfigureButton("QoderWork CN")).not.toBeInTheDocument();

    postActionRead.resolve(
      readiness("qoderwork", "not_installed", { allowedActions: ["install"] }),
    );
    await waitFor(() =>
      expect(
        within(directoryArticle("QoderWork CN")).getByRole("button", {
          name: "安装",
        }),
      ).toBeVisible(),
    );
    expect(queryConfigureButton("QoderWork CN")).not.toBeInTheDocument();
  });

  it("keeps official-installer window copy on the directory card after Windows handoff", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    const postActionRead = deferred<AgentInstallReadiness>();
    let scanComplete = false;
    ports.agentInstallReadiness.get = vi.fn(async (agentId: AgentCatalogId) => {
      if (scanComplete && agentId === "qoderwork")
        return postActionRead.promise;
      if (agentId === "qoderwork") {
        return readiness("qoderwork", "not_installed", {
          allowedActions: ["install"],
          releaseId: `v1:${"c".repeat(64)}`,
        });
      }
      return readiness(agentId, "installed");
    });
    ports.agentInstallReadiness.startAction = vi.fn(
      async (): Promise<AgentActionResult> => ({
        contractVersion: AGENT_ACTION_CONTRACT_VERSION,
        agentId: "qoderwork",
        action: "install",
        jobId: "job-vendor",
        stage: "launching_installer",
        reasonCode: null,
      }),
    );
    ports.agentInstallReadiness.getActionJob = vi.fn(
      async (): Promise<AgentActionJobSnapshot> => ({
        contractVersion: AGENT_ACTION_CONTRACT_VERSION,
        jobId: "job-vendor",
        agentId: "qoderwork",
        action: "install",
        stage: "succeeded",
        cancellable: false,
        reasonCode: null,
        transfer: null,
      }),
    );
    renderPage(ports);
    expect(
      await screen.findByRole("button", { name: "重新扫描" }),
    ).toBeEnabled();
    scanComplete = true;

    await user.click(
      await within(directoryArticle("QoderWork CN")).findByRole("button", {
        name: "安装",
      }),
    );
    expect(ports.agentInstallReadiness.startAction).not.toHaveBeenCalled();
    await user.click(await screen.findByRole("button", { name: "开始安装" }));
    expect(
      await within(directoryArticle("QoderWork CN")).findByText(
        "正在更新安装状态",
      ),
    ).toBeVisible();

    postActionRead.resolve(
      readiness("qoderwork", "not_installed", { allowedActions: ["install"] }),
    );
    expect(
      await within(directoryArticle("QoderWork CN")).findByText(
        AGENT_LIFECYCLE_VENDOR_HANDOFF_COPY,
      ),
    ).toBeVisible();
    expect(
      within(directoryArticle("QoderWork CN")).getByRole("button", {
        name: "安装",
      }),
    ).toBeVisible();
  });

  it("offers 更新 only when the product allows it, installed, update_available with confirmed newer version, and backend allows it", async () => {
    const ports = configuredPorts();
    ports.agentInstallReadiness.get = vi.fn(async (agentId: AgentCatalogId) => {
      if (agentId === "opencode") {
        return readiness("opencode", "installed", {
          updateState: "update_available",
          allowedActions: ["update"],
          remoteVersion: "1.2.0",
        });
      }
      if (agentId === "workbuddy") {
        return readiness("workbuddy", "installed", {
          updateState: "update_available",
          allowedActions: ["update"],
          remoteVersion: "1.2.0",
        });
      }
      if (agentId === "trae-work") {
        return readiness("trae-work", "installed", {
          updateState: "update_available",
          allowedActions: ["update"],
          remoteVersion: "1.2.0",
        });
      }
      if (agentId === "qoderwork") {
        return readiness("qoderwork", "installed", {
          updateState: "update_available",
          allowedActions: ["update"],
          remoteVersion: "1.2.0",
        });
      }
      return readiness(agentId, "installed");
    });
    renderPage(ports);

    expect(
      await screen.findByRole("button", { name: "重新扫描" }),
    ).toBeEnabled();
    expect(
      await within(directoryArticle("OpenCode")).findByRole("button", {
        name: "更新到 1.2.0",
      }),
    ).toBeVisible();
    expect(configureButton("OpenCode")).toBeEnabled();
    expect(
      within(directoryArticle("WorkBuddy")).queryByRole("button", {
        name: /更新/,
      }),
    ).not.toBeInTheDocument();
    expect(
      within(directoryArticle("TRAE Work CN")).queryByRole("button", {
        name: /更新/,
      }),
    ).not.toBeInTheDocument();
    expect(
      within(directoryArticle("QoderWork CN")).queryByRole("button", {
        name: /更新/,
      }),
    ).not.toBeInTheDocument();
    expect(configureButton("WorkBuddy")).toBeEnabled();
    expect(queryConfigureButton("TRAE Work CN")).not.toBeInTheDocument();
    expect(
      within(directoryArticle("TRAE Work CN")).getByText("暂不支持"),
    ).toBeVisible();
    expect(configureButton("QoderWork CN")).toBeEnabled();
  });

  it("routes Codex install through the desktop installer owner", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    ports.codexDesktop.getLocalStatus = vi.fn(async () => ({
      state: "not_installed" as const,
      platform: "windows" as const,
      architecture: "x86_64" as const,
    }));
    ports.codexDesktop.startInstall = vi.fn(async (releaseId: string) => ({
      jobId: "11111111-1111-4111-8111-111111111111",
      sequence: 1,
      stage: "checking" as const,
      release: {
        releaseId,
        displayVersion: "1.2.3.4",
        platformVersion: {
          kind: "windows_msix" as const,
          major: 1,
          minor: 2,
          build: 3,
          revision: 4,
        },
        downloadSizeHint: 4096,
        checkedAt: "2026-08-26T00:00:00.000Z",
      },
      startedAt: "2026-08-26T00:00:00.000Z",
      updatedAt: "2026-08-26T00:00:01.000Z",
      progress: null,
      cancellable: true,
      result: null,
      error: null,
    }));
    ports.agentInstallReadiness.get = vi.fn(async (agentId: AgentCatalogId) =>
      readiness(agentId, agentId === "codex" ? "not_installed" : "installed", {
        allowedActions: [],
        reasonCodes:
          agentId === "codex"
            ? ["managed_by_codex_desktop"]
            : ["auth_state_unknown"],
        sourceKind: agentId === "codex" ? "codex_desktop" : "managed_desktop",
      }),
    );
    renderPage(ports);

    expect(
      await screen.findByRole("button", { name: "重新扫描" }),
    ).toBeEnabled();
    const install = await within(directoryArticle("Codex")).findByRole(
      "button",
      { name: "安装" },
    );
    expect(queryConfigureButton("Codex")).not.toBeInTheDocument();
    await user.click(install);
    expect(ports.codexDesktop.startInstall).not.toHaveBeenCalled();
    await user.click(await screen.findByRole("button", { name: "开始安装" }));
    await waitFor(() =>
      expect(ports.codexDesktop.startInstall).toHaveBeenCalledTimes(1),
    );
    expect(ports.agentInstallReadiness.startAction).not.toHaveBeenCalled();
  });

  it("restores target and section from the query, supports back, and enters global management", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    const view = renderPage(ports, "/agents?target=trae-work&section=skills");

    const configuration = await screen.findByRole("region", {
      name: "TRAE Work CN 配置",
    });
    expect(
      within(configuration).getByRole("tab", { name: "Skills" }),
    ).toHaveAttribute("aria-selected", "true");
    expect(screen.getByTestId("location")).toHaveTextContent(
      "/agents?target=trae-work&section=skills",
    );
    await user.click(within(configuration).getByRole("tab", { name: "MCP" }));
    expect(screen.getByTestId("location")).toHaveTextContent(
      "/agents?target=trae-work&section=mcp",
    );
    await user.click(
      within(configuration).getByRole("button", { name: "返回" }),
    );
    expect(screen.getByTestId("location")).toHaveTextContent(/^\/agents$/);
    expect(screen.getByRole("region", { name: "AI 软件目录" })).toBeVisible();

    view.unmount();
    renderPage(ports, "/agents?target=workbuddy&section=mcp");
    await user.click(await screen.findByRole("button", { name: "管理 MCP" }));
    expect(screen.getByTestId("location")).toHaveTextContent(
      /^\/mcp\?agentReturn=workbuddy&agentSection=mcp$/,
    );
  });

  it("carries the selected prompt target into global management", async () => {
    const user = userEvent.setup();
    render(
      <MemoryRouter initialEntries={["/agents?target=codex&section=prompts"]}>
        <FeatureProvider ports={configuredPorts()}>
          <Routes>
            <Route path="/agents" element={<AgentsPage />} />
            <Route path="/prompts" element={null} />
          </Routes>
          <LocationProbe />
        </FeatureProvider>
      </MemoryRouter>,
    );
    await user.click(await screen.findByRole("button", { name: "管理提示词" }));
    expect(screen.getByTestId("location")).toHaveTextContent(
      /^\/prompts\?target=codex&agentReturn=codex&agentSection=prompts$/,
    );
  });

  it("keeps OpenCode installation in the directory rather than configuration", async () => {
    const ports = configuredPorts();
    ports.agentInstallReadiness.get = vi.fn(async (agentId) =>
      readiness(agentId, "installed", {
        sourceKind: agentId === "grokbuild" ? "cli_tooling" : "managed_desktop",
        allowedActions:
          agentId === "opencode" ? ["launch"] : ["update", "launch"],
      }),
    );
    renderPage(ports, "/agents?target=opencode&section=models");
    const configuration = await screen.findByRole("region", {
      name: "OpenCode 配置",
    });
    expect(
      within(configuration).queryByRole("region", { name: "安装与更新" }),
    ).toBeNull();
    expect(
      within(configuration).getByRole("button", { name: "返回" }),
    ).toBeVisible();
    expect(ports.agentInstallReadiness.startAction).not.toHaveBeenCalled();
  });

  it("keeps the dedicated Codex installer out of the configuration page", async () => {
    const ports = configuredPorts();
    renderPage(ports, "/agents?target=codex&section=models");
    const configuration = await screen.findByRole("region", {
      name: "Codex 配置",
    });
    expect(
      within(configuration).queryByRole("region", {
        name: "Codex Desktop 安装器",
      }),
    ).toBeNull();
    expect(
      within(configuration).queryByRole("region", { name: "安装与更新" }),
    ).not.toBeInTheDocument();
  });

  it("writes Skills and MCP only through their existing assignment owners and authoritative readback", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    renderPage(ports, "/agents?target=workbuddy&section=skills");

    const skillSwitches = await screen.findAllByRole("switch", {
      name: /^在 WorkBuddy 中使用 /,
    });
    const skillSwitch = skillSwitches[0];
    expect(skillSwitch).not.toBeChecked();
    await user.click(skillSwitch);
    await waitFor(() => expect(skillSwitch).toBeChecked());
    expect(ports.skills.toggleApp).not.toHaveBeenCalled();
    expect(ports.changeSnapshots.assign).toHaveBeenCalledWith(
      "skill.bulk",
      expect.objectContaining({
        ids: ["review"],
        target: "workbuddy",
        enabled: true,
        operationId: expect.any(String),
      }),
    );
    expect(
      await screen.findByText("已在 WorkBuddy 中启用此 Skill。"),
    ).toBeVisible();

    await user.click(screen.getByRole("tab", { name: "MCP" }));
    const mcpSwitches = await screen.findAllByRole("switch", {
      name: /^在 WorkBuddy 中使用 /,
    });
    const mcpSwitch = mcpSwitches[0];
    expect(mcpSwitch).not.toBeChecked();
    await user.click(mcpSwitch);
    await waitFor(() => expect(mcpSwitch).toBeChecked());
    expect(ports.mcp.toggleApp).not.toHaveBeenCalled();
    expect(ports.changeSnapshots.assign).toHaveBeenCalledWith(
      "mcp.toggle",
      expect.objectContaining({
        ids: ["context"],
        target: "workbuddy",
        enabled: true,
        operationId: expect.any(String),
      }),
    );
    expect(
      await screen.findByText("已在 WorkBuddy 中启用此 MCP。"),
    ).toBeVisible();
    const trustDialog = await screen.findByRole("dialog", {
      name: "需要在 WorkBuddy 中信任 MCP",
    });
    expect(trustDialog).toHaveTextContent("连接器 → 自定义连接器");
    await user.click(
      within(trustDialog).getByRole("button", { name: "知道了" }),
    );
    await waitFor(() => {
      expect(
        screen.queryByRole("dialog", {
          name: "需要在 WorkBuddy 中信任 MCP",
        }),
      ).not.toBeInTheDocument();
    });
  });

  it("fails closed when Skill or MCP assignment readback does not match", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    ports.changeSnapshots.assign = vi.fn<
      FeaturePorts["changeSnapshots"]["assign"]
    >(async (_, args) => assignmentReceipt(args));
    renderPage(ports, "/agents?target=workbuddy&section=skills");

    const skillSwitches = await screen.findAllByRole("switch", {
      name: /^在 WorkBuddy 中使用 /,
    });
    const skillSwitch = skillSwitches[0];
    await user.click(skillSwitch);
    expect(
      await screen.findByText(
        "无法确认 Skill 设置是否已更新。请先核对分配结果。",
      ),
    ).toBeVisible();
    expect(skillSwitch).not.toBeChecked();

    await user.click(screen.getByRole("tab", { name: "MCP" }));
    const mcpSwitches = await screen.findAllByRole("switch", {
      name: /^在 WorkBuddy 中使用 /,
    });
    const mcpSwitch = mcpSwitches[0];
    await user.click(mcpSwitch);
    expect(
      await screen.findByText(
        "无法确认 MCP 设置是否已更新。请先核对分配结果。",
      ),
    ).toBeVisible();
    expect(mcpSwitch).not.toBeChecked();
  });

  it("confirms disabled Skills and MCP from their saved assignment flags", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    renderPage(ports, "/agents?target=claude-code&section=skills");
    const skillSwitch = await screen.findByRole("switch", {
      name: "在 Claude Code 中使用 Review Companion",
    });
    expect(skillSwitch).toBeChecked();
    await user.click(skillSwitch);
    expect(
      await screen.findByText("已在 Claude Code 中停用此 Skill。"),
    ).toBeVisible();
    expect(skillSwitch).not.toBeChecked();

    await user.click(screen.getByRole("tab", { name: "MCP" }));
    const mcpSwitch = await screen.findByRole("switch", {
      name: "在 Claude Code 中使用 Context Server",
    });
    expect(mcpSwitch).toBeChecked();
    await user.click(mcpSwitch);
    expect(
      await screen.findByText("已在 Claude Code 中停用此 MCP。"),
    ).toBeVisible();
    expect(mcpSwitch).not.toBeChecked();
  });

  it.each(["record", "target flag"])(
    "reports a missing %s after disabling a Skill or MCP",
    async (missing) => {
      const user = userEvent.setup();
      const ports = configuredPorts();
      const readSkills = ports.skills.getInstalled;
      const readMcp = ports.mcp.getAll;
      let skillChanged = false;
      let mcpChanged = false;
      ports.changeSnapshots.assign = vi.fn<
        FeaturePorts["changeSnapshots"]["assign"]
      >(async (kind, args) => {
        if (kind === "skill.bulk") skillChanged = true;
        else mcpChanged = true;
        return assignmentReceipt(args);
      });
      ports.skills.getInstalled = vi.fn(async () => {
        const skills = await readSkills();
        if (skillChanged) {
          if (missing === "record") {
            return skills.filter((skill) => skill.id !== "review");
          }
          Reflect.deleteProperty(skills[0].apps, "claude");
        }
        return skills;
      });
      ports.mcp.getAll = vi.fn(async () => {
        const servers = await readMcp();
        if (mcpChanged) {
          if (missing === "record") {
            delete servers.context;
          } else {
            Reflect.deleteProperty(servers.context.apps, "claude");
          }
        }
        return servers;
      });
      renderPage(ports, "/agents?target=claude-code&section=skills");
      const skillSwitch = await screen.findByRole("switch", {
        name: "在 Claude Code 中使用 Review Companion",
      });
      expect(skillSwitch).toBeChecked();
      await user.click(skillSwitch);
      expect(
        await screen.findByText(
          "无法确认 Skill 设置是否已更新。请先核对分配结果。",
        ),
      ).toBeVisible();

      await user.click(screen.getByRole("tab", { name: "MCP" }));
      const mcpSwitch = await screen.findByRole("switch", {
        name: "在 Claude Code 中使用 Context Server",
      });
      expect(mcpSwitch).toBeChecked();
      await user.click(mcpSwitch);
      expect(
        await screen.findByText(
          "无法确认 MCP 设置是否已更新。请先核对分配结果。",
        ),
      ).toBeVisible();
    },
  );

  it.each([
    ["skills", "还没有可用的 Skill", "管理 Skills"],
    ["mcp", "还没有可用的 MCP", "管理 MCP"],
  ])(
    "opens %s management from an empty software section",
    async (section, title, action) => {
      const user = userEvent.setup();
      const ports = configuredPorts();
      ports.skills.getInstalled = vi.fn(async () => []);
      ports.mcp.getAll = vi.fn(async () => ({}));
      renderPage(ports, `/agents?target=workbuddy&section=${section}`);
      await screen.findByText(title);
      await user.click(screen.getByRole("button", { name: action }));
      expect(screen.getByTestId("location")).toHaveTextContent(
        `/${section}?agentReturn=workbuddy&agentSection=${section}`,
      );
    },
  );

  it("#364 resets prompt interactions when the actual route target changes", async () => {
    const ports = configuredPorts();
    ports.prompts.getAll = vi.fn(async (app) => [
      {
        id: "shared",
        name: app === "codex" ? "Source prompt" : "Target prompt",
        content: `${app} body`,
        enabled: false,
      },
    ]);
    function ChangeTarget() {
      const navigate = useNavigate();
      return (
        <button
          onClick={() =>
            void navigate("/agents?target=claude-code&section=prompts")
          }
        >
          切换测试应用
        </button>
      );
    }
    render(
      <MemoryRouter initialEntries={["/agents?target=codex&section=prompts"]}>
        <FeatureProvider ports={ports}>
          <AgentsPage />
          <ChangeTarget />
          <LocationProbe />
        </FeatureProvider>
      </MemoryRouter>,
    );
    const user = userEvent.setup();
    await screen.findByRole("heading", { name: "Source prompt" });
    await user.type(screen.getByRole("searchbox"), "Source");
    await user.click(screen.getByRole("button", { name: "切换测试应用" }));
    expect(
      await screen.findByRole("heading", { name: "Target prompt" }),
    ).toBeVisible();
    expect(screen.getByRole("searchbox")).toHaveValue("");
    expect(screen.getByText("claude body")).toBeVisible();
    expect(screen.getByTestId("location")).toHaveTextContent(
      "target=claude-code",
    );
    expect(ports.prompts.enable).not.toHaveBeenCalled();
  });

  it("keeps model capability honest and uses PromptAppId only where an owner exists", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    const qoder = renderPage(ports, "/agents?target=qoderwork&section=models");

    expect(
      await screen.findByText(/此应用不支持在 FyAgent 中配置第三方模型/),
    ).toBeVisible();
    expect(screen.queryByRole("switch")).not.toBeInTheDocument();
    await user.click(screen.getByRole("tab", { name: "提示词" }));
    expect(await screen.findByText(/此应用暂不支持提示词管理/)).toBeVisible();
    expect(ports.prompts.getAll).not.toHaveBeenCalled();

    qoder.unmount();
    const trae = renderPage(ports, "/agents?target=trae-work&section=models");
    expect(await screen.findByText(/已在 TRAE Work CN 中配置/)).toBeVisible();
    expect(await screen.findAllByText("trae-observed-model")).toHaveLength(1);
    expect(screen.queryByRole("switch")).not.toBeInTheDocument();

    trae.unmount();
    renderPage(ports, "/agents?target=codex&section=prompts");
    await user.click(await screen.findByText("Review prompt"));
    await user.click(screen.getByRole("button", { name: "启用" }));
    expect(ports.prompts.enable).toHaveBeenCalledWith("codex", "review");
    expect(
      await screen.findByText("已在 Codex 中启用此提示词。"),
    ).toBeVisible();
  });

  it("keeps catalog failure explicit instead of inventing a static directory", async () => {
    const ports = configuredPorts();
    ports.catalog.get = vi.fn(async () => {
      throw new Error("catalog unavailable");
    });
    renderPage(ports);

    expect(
      await screen.findByRole(
        "heading",
        { name: "无法加载 Agent 目录" },
        { timeout: 5_000 },
      ),
    ).toBeVisible();
    expect(screen.queryByRole("article")).not.toBeInTheDocument();
    expect(ports.catalog.get).toHaveBeenCalledTimes(2);
  });

  it("keeps directory cards low-noise without default official link foldouts or blame-shifting auth copy", async () => {
    const ports = configuredPorts();
    ports.agentAuth.getObservation = vi.fn(async (agentId) =>
      agentId === "codex"
        ? {
            kind: "fyagent_managed" as const,
            contractVersion: 1 as const,
            agentId,
            ownership: "fyagent_managed" as const,
            authority: "verified" as const,
            destination: "auth_center" as const,
            allowedIntents: [],
            checkedAt: "2026-08-30T00:00:00Z",
            reasonCodes: ["managed_by_auth_center" as const],
          }
        : {
            kind: "handoff_only" as const,
            contractVersion: 1 as const,
            agentId,
            ownership: "agent_owned" as const,
            authority: "unverified" as const,
            allowedIntents: ["login" as const],
            checkedAt: "2026-08-30T00:00:00Z",
            reasonCodes: ["handoff_only" as const],
          },
    );
    renderPage(ports);

    expect(
      await screen.findByRole("button", { name: "重新扫描" }),
    ).toBeEnabled();
    expect(screen.queryByText("官方资料与许可")).not.toBeInTheDocument();
    expect(
      screen.queryByText(/请在“账号与认证”中管理/),
    ).not.toBeInTheDocument();
    expect(screen.queryByText(/请在官方应用中登录/)).not.toBeInTheDocument();
    expect(
      within(directoryArticle("Oh My Pi (omp)")).getByText(
        "轻量命令行编程助手，可接入多家大模型服务并自定义默认模型。",
      ),
    ).toBeVisible();
  });

  it("shows the current configuration and next-step overview card above tabs on Codex configuration", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    ports.providers.getSummary = vi.fn(async (app) => ({
      currentId: "saved",
      providers: {
        saved: {
          id: "saved",
          name: "DeepSeek",
          modelId: "gpt-5.4",
        },
      },
      writeTargets: [],
      live: {
        target: app,
        state: "configured" as const,
        exists: true as const,
        connection: {
          modelId: "gpt-5.4",
          baseUrl: "https://api.example/v1",
          protocol: "responses" as const,
        },
      },
    }));
    ports.skills.getInstalled = vi.fn(async () => [
      {
        id: "review",
        name: "Review Companion",
        description: "审查交互与状态反馈",
        directory: "review-companion",
        repoOwner: "fyagent",
        repoName: "skills-review",
        apps: createSkillAssignments(["claude"]),
        installedAt: 1,
        updatedAt: 2,
      },
    ]);
    renderPage(ports, "/agents?target=codex&section=models");

    const overview = await screen.findByRole("region", {
      name: "当前配置与下一步",
    });
    expect(overview).toBeVisible();
    expect(await within(overview).findByText("gpt-5.4")).toBeVisible();
    expect(await within(overview).findByText("0 / 1 个")).toBeVisible();
    expect(await within(overview).findByText("1 / 2 个")).toBeVisible();
    await user.click(
      within(overview).getByRole("button", { name: "去启用 Skills" }),
    );
    expect(screen.getByTestId("location")).toHaveTextContent(
      "/agents?target=codex&section=skills",
    );
  });

  it("keeps AgentOverviewCard honest for fresh Codex, missing live files, Grok CLI, OpenCode provider auth, and keyless omp", async () => {
    const ports = configuredPorts();
    ports.providers.getSummary = vi.fn(async (app) => ({
      currentId: "stale-db-row",
      providers: {
        "stale-db-row": {
          id: "stale-db-row",
          name: "Stale DB",
          modelId: "stale-model",
        },
      },
      writeTargets: [],
      live: {
        target: app,
        state: "missing" as const,
        exists: false as const,
        connection: null,
      },
    }));
    ports.managedAuth.getOverview = vi.fn(async () => ({
      contractVersion: 1 as const,
      checkedAt: "2026-09-03T08:00:00Z",
      providers: [],
      accounts: [],
      connections: [
        {
          connectionId: `mc1:${"1".repeat(32)}`,
          revision: `mr1:${"a".repeat(64)}`,
          consumer: "codex" as const,
          targetId: null,
          targetLabel: "Codex",
          provider: "openai" as const,
          accountId: null,
          authStatus: "disconnected" as const,
          credentialManager: "codex" as const,
          requestMode: "official_subscription" as const,
          requestProviderLabel: "openai",
          officialSessionPreserved: false,
          pendingRestart: false,
          allowedActions: ["refresh" as const],
          checkedAt: "2026-09-03T08:00:00Z",
          reasonCodes: [],
        },
        {
          connectionId: `mc1:${"2".repeat(32)}`,
          revision: `mr1:${"b".repeat(64)}`,
          consumer: "grokbuild" as const,
          targetId: null,
          targetLabel: "Grok Build",
          provider: "xai" as const,
          accountId: null,
          authStatus: "disconnected" as const,
          credentialManager: "unavailable" as const,
          requestMode: "unknown" as const,
          requestProviderLabel: null,
          officialSessionPreserved: null,
          pendingRestart: false,
          allowedActions: ["refresh" as const],
          checkedAt: "2026-09-03T08:00:00Z",
          reasonCodes: ["native_projection_unavailable" as const],
        },
        {
          connectionId: `mc1:${"3".repeat(32)}`,
          revision: `mr1:${"c".repeat(64)}`,
          consumer: "opencode" as const,
          targetId: null,
          targetLabel: "OpenCode",
          provider: "openai" as const,
          accountId: null,
          authStatus: "disconnected" as const,
          credentialManager: "unavailable" as const,
          requestMode: "provider_connections" as const,
          requestProviderLabel: null,
          officialSessionPreserved: null,
          pendingRestart: false,
          allowedActions: ["refresh" as const],
          checkedAt: "2026-09-03T08:00:00Z",
          reasonCodes: [],
        },
      ],
      activeSessions: [],
      reasonCodes: [],
    }));
    ports.agentAuth.getObservation = vi.fn(async (agentId) =>
      agentId === "opencode"
        ? {
            contractVersion: 1 as const,
            agentId,
            kind: "provider_connections" as const,
            ownership: "provider_owned" as const,
            authority: "verified" as const,
            state: "configured" as const,
            providers: [{ providerId: "anthropic", label: "Anthropic" }],
            allowedIntents: [],
            checkedAt: "2026-09-03T08:00:00Z",
            reasonCodes: [],
          }
        : {
            contractVersion: 1 as const,
            agentId,
            kind: "handoff_only" as const,
            ownership: "agent_owned" as const,
            authority: "unverified" as const,
            allowedIntents: ["login" as const],
            checkedAt: "2026-09-03T08:00:00Z",
            reasonCodes: ["handoff_only" as const],
          },
    );
    ports.ompModels.readConfig = vi.fn(async () => ({
      profile: "default",
      modelsPath: "~/.omp/models.yml",
      configPath: "~/.omp/config.yml",
      modelsRevision: "m1",
      configRevision: "c1",
      defaultModel: "ollama/qwen3",
      modelsFileStatus: "ok" as const,
      configFileStatus: "ok" as const,
      providers: [
        {
          id: "ollama",
          baseUrl: "http://127.0.0.1:11434/v1",
          api: "openai-completions",
          auth: "none",
          hasApiKey: false,
          hasCommandKey: false,
          models: [{ id: "qwen3", name: "Qwen 3" }],
        },
      ],
    }));

    const codexView = renderPage(ports, "/agents?target=codex&section=models");
    const codexOverview = await screen.findByRole("region", {
      name: "当前配置与下一步",
    });
    expect(await within(codexOverview).findByText("尚未配置")).toBeVisible();
    expect(
      within(codexOverview).queryByText("官方订阅"),
    ).not.toBeInTheDocument();
    expect(
      within(codexOverview).queryByText("stale-model"),
    ).not.toBeInTheDocument();
    codexView.unmount();

    const grokView = renderPage(
      ports,
      "/agents?target=grokbuild&section=models",
    );
    const grokOverview = await screen.findByRole("region", {
      name: "当前配置与下一步",
    });
    expect(await within(grokOverview).findByText("尚未配置")).toBeVisible();
    expect(
      await within(grokOverview).findByText("官方 CLI 登录"),
    ).toBeVisible();
    expect(
      within(grokOverview).queryByText("账号已保存（未连接）"),
    ).not.toBeInTheDocument();
    grokView.unmount();

    const openCodeView = renderPage(
      ports,
      "/agents?target=opencode&section=models",
    );
    const openCodeOverview = await screen.findByRole("region", {
      name: "当前配置与下一步",
    });
    const openCodeAuthRow = within(openCodeOverview)
      .getByText("认证状态")
      .closest("div")!;
    expect(
      await within(openCodeAuthRow).findByText("已连接 1 个服务商"),
    ).toBeVisible();
    openCodeView.unmount();

    const ompView = renderPage(ports, "/agents?target=omp&section=models");
    const ompOverview = await screen.findByRole("region", {
      name: "当前配置与下一步",
    });
    expect(await within(ompOverview).findByText("本地无鉴权")).toBeVisible();
    expect(
      within(ompOverview).queryByText("API Key 鉴权"),
    ).not.toBeInTheDocument();
    ompView.unmount();
  });

  it("keeps official source and license disclosure out of directory cards and inside configuration detail", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    ports.agentInstallReadiness.get = vi.fn(async (agentId) =>
      agentId === "workbuddy"
        ? readiness(agentId, "not_installed", {
            allowedActions: ["install"],
          })
        : readiness(agentId, "installed"),
    );
    renderPage(ports);

    expect(
      await screen.findByRole("button", { name: "重新扫描" }),
    ).toBeEnabled();
    expect(
      within(directoryArticle("WorkBuddy")).queryByText("官方资料与许可"),
    ).not.toBeInTheDocument();
    expect(
      within(directoryArticle("Claude Code")).queryByText("官方资料与许可"),
    ).not.toBeInTheDocument();

    await user.click(configureButton("Claude Code"));
    const detail = await screen.findByRole("region", {
      name: "Claude Code 配置",
    });
    expect(within(detail).getByText("官方资料与许可")).toBeVisible();
  });

  it("resets AgentConfiguration child state when navigating directly from one agent to another", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();

    function DirectSwitcher() {
      const navigate = useNavigate();
      return (
        <button
          type="button"
          onClick={() => navigate("/agents?target=codex&section=skills")}
        >
          直达 Codex Skills
        </button>
      );
    }

    render(
      <MemoryRouter
        initialEntries={["/agents?target=workbuddy&section=skills"]}
      >
        <FeatureProvider ports={ports}>
          <AgentsPage />
          <DirectSwitcher />
          <LocationProbe />
        </FeatureProvider>
      </MemoryRouter>,
    );

    const workbuddyDetail = await screen.findByRole("region", {
      name: "WorkBuddy 配置",
    });
    const workbuddySearch = await within(workbuddyDetail).findByRole(
      "searchbox",
      { name: "搜索 WorkBuddy 的 Skills" },
    );
    await user.type(workbuddySearch, "Review");
    expect(workbuddySearch).toHaveValue("Review");
    await user.click(
      within(workbuddyDetail).getByRole("switch", {
        name: "在 WorkBuddy 中使用 Review Companion",
      }),
    );
    expect(
      await within(workbuddyDetail).findByText(
        "已在 WorkBuddy 中启用此 Skill。",
      ),
    ).toBeVisible();

    await user.click(screen.getByRole("button", { name: "直达 Codex Skills" }));

    const codexDetail = await screen.findByRole("region", {
      name: "Codex 配置",
    });
    const codexSearch = await within(codexDetail).findByRole("searchbox", {
      name: "搜索 Codex 的 Skills",
    });
    expect(codexSearch).toHaveValue("");
    expect(
      within(codexDetail).queryByText("已在 WorkBuddy 中启用此 Skill。"),
    ).not.toBeInTheDocument();
  });

  it("exits FirstUseGuide into software directory and opens uninstalled Codex configuration with an explicit install path", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    let guideState: FirstUseGuideState = "pending";
    ports.settings.getFirstUseGuideState = vi.fn(async () => guideState);
    ports.settings.dismissFirstUseGuide = vi.fn(async () => {
      guideState = "dismissed";
      return "dismissed" as const;
    });
    ports.agentInstallReadiness.get = vi.fn(async (agentId) =>
      agentId === "codex"
        ? readiness("codex", "not_installed", {
            allowedActions: ["install"],
          })
        : readiness(agentId, "installed"),
    );
    ports.providers.getSummary = vi.fn(async (app) => ({
      currentId: "",
      providers: {},
      writeTargets: [],
      live: {
        target: app,
        state: "missing" as const,
        exists: false as const,
        connection: null,
      },
    }));
    ports.managedAuth.getOverview = vi.fn(async () => ({
      contractVersion: 1 as const,
      checkedAt: "2026-09-03T08:00:00Z",
      providers: [],
      accounts: [],
      connections: [],
      activeSessions: [],
      reasonCodes: [],
    }));

    renderPage(ports, "/agents");

    await user.click(
      await screen.findByRole("button", { name: "查看全部软件" }),
    );
    expect(
      await screen.findByRole("heading", { name: "我的 AI 软件" }),
    ).toBeVisible();

    renderPage(ports, "/agents?target=codex&section=models");

    const codexDetail = await screen.findByRole("region", {
      name: "Codex 配置",
    });
    expect(screen.getAllByTestId("location").at(-1)).toHaveTextContent(
      "/agents?target=codex&section=models",
    );
    const overview = within(codexDetail).getByRole("region", {
      name: "当前配置与下一步",
    });
    const installRow = within(overview).getByText("安装状态").closest("div")!;
    expect(await within(installRow).findByText("未安装")).toBeVisible();
    const configRow = within(overview).getByText("当前配置").closest("div")!;
    expect(await within(configRow).findByText("尚未配置")).toBeVisible();
    expect(
      within(overview).queryByRole("button", { name: "去配置模型" }),
    ).not.toBeInTheDocument();
    const backToInstallBtn = within(overview).getByRole("button", {
      name: "返回软件目录安装",
    });
    expect(backToInstallBtn).toBeVisible();

    await user.click(backToInstallBtn);
    expect(
      (await screen.findAllByRole("heading", { name: "我的 AI 软件" })).length,
    ).toBeGreaterThan(0);
  });

  it("does not flash 尚未配置 on Codex overview card while providerSummary is still loading", async () => {
    const ports = configuredPorts();
    const pendingSummary =
      deferred<Awaited<ReturnType<FeaturePorts["providers"]["getSummary"]>>>();
    ports.providers.getSummary = vi.fn(() => pendingSummary.promise);
    ports.managedAuth.getOverview = vi.fn(async () => ({
      contractVersion: 1 as const,
      checkedAt: "2026-09-03T08:00:00Z",
      providers: [],
      accounts: [],
      connections: [],
      activeSessions: [],
      reasonCodes: [],
    }));

    renderPage(ports, "/agents?target=codex&section=models");

    const overview = await screen.findByRole("region", {
      name: "当前配置与下一步",
    });
    const configRow = within(overview).getByText("当前配置").closest("div")!;
    await waitFor(() => {
      expect(within(overview).getByText("未检测到连接")).toBeVisible();
    });
    expect(within(configRow).getByText("读取中…")).toBeVisible();
    expect(within(configRow).queryByText("尚未配置")).not.toBeInTheDocument();

    pendingSummary.resolve({
      currentId: "current",
      providers: {
        current: { id: "current", name: "Codex", modelId: "gpt-5.4" },
      },
      writeTargets: [],
      live: {
        target: "codex",
        state: "configured",
        exists: true,
        connection: {
          baseUrl: "https://api.example.test/v1",
          modelId: "gpt-5.4",
          protocol: "responses",
        },
      },
    });
    expect(await within(configRow).findByText("gpt-5.4")).toBeVisible();
  });

  it("exposes manual SelectionRewritePanel entry on returning directory visit without adding a route or reading eagerly", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    const writeText = vi.fn(async () => undefined);
    const readText = vi.fn(async () => "不应读取");
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText, readText },
    });
    ports.workbenchTask.selectionRewrite.read = vi.fn(async () => ({
      text: "复访划词草稿",
      documentRevision: 1,
      draft: {
        draftId: "revisit-1",
        draftVersion: 1,
        original: "草稿",
        proposed: "定稿",
      },
      receipt: null,
      pendingId: null,
    }));

    renderPage(ports, "/agents");

    expect(
      await screen.findByRole("heading", { name: "我的 AI 软件" }),
    ).toBeVisible();
    expect(ports.workbenchTask.selectionRewrite.read).not.toHaveBeenCalled();

    const trigger = screen.getByRole("button", { name: "划词改写" });
    await user.click(trigger);

    const drawer = await screen.findByRole("dialog", { name: "划词改写" });
    expect(
      await within(drawer).findByDisplayValue("复访划词草稿"),
    ).toBeVisible();
    expect(screen.getByTestId("location")).toHaveTextContent("/agents");

    await user.click(within(drawer).getByRole("button", { name: "复制结果" }));
    expect(writeText).toHaveBeenCalledWith("定稿");
    expect(readText).not.toHaveBeenCalled();

    await user.keyboard("{Escape}");
    await waitFor(() => {
      expect(
        screen.queryByRole("dialog", { name: "划词改写" }),
      ).not.toBeInTheDocument();
    });
  });

  it("wires FirstUseGuide in AgentsPage directly to native workbenchTask ports without prop injection", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    ports.settings.getFirstUseGuideState = vi.fn(
      async () => "pending" as const,
    );
    ports.workbenchTask.getSource = vi.fn(async () => ({
      agentId: "codex" as const,
      displayName: "Codex",
      modelId: "gpt-5.4",
      baseUrl: "https://api.openai.com/v1",
      summary: "个人 API Key · gpt-5.4",
      billingSource: "personal_api_key" as const,
      billingDisclosure: "计费源：使用你自己的个人 API Key 结算",
      isLocalModel: false,
      revision: "page-rev-1",
    }));
    ports.workbenchTask.getDraft = vi.fn(async () => ({
      draft: null,
      revision: null,
    }));
    const submitTask = vi.fn<FeaturePorts["workbenchTask"]["submitTask"]>(
      async () => ({
        status: "completed" as const,
        outputText: "真实入口首开结果",
        modelUsed: "gpt-5.4",
        billingDisclosure: "计费源：使用你自己的个人 API Key 结算",
        deliveredAtMs: 12_345,
      }),
    );
    const recordMetric = vi.fn<FeaturePorts["workbenchTask"]["recordMetric"]>(
      async () => null,
    );
    ports.workbenchTask.submitTask = submitTask;
    ports.workbenchTask.recordMetric = recordMetric;

    renderPage(ports, "/agents");

    expect(
      await screen.findByRole("heading", { name: "直接开始你的第一件任务" }),
    ).toBeVisible();
    await user.type(
      screen.getByRole("textbox", { name: /任务内容/ }),
      "真实入口首开任务",
    );
    await user.click(screen.getByRole("button", { name: "发送任务" }));
    const confirmRegion = await screen.findByRole("region", {
      name: "发送前确认",
    });
    await user.click(
      within(confirmRegion).getByRole("button", { name: "确认发送" }),
    );
    expect(await screen.findByText("真实入口首开结果")).toBeVisible();
    expect(submitTask).toHaveBeenCalledTimes(1);
    expect(recordMetric).not.toHaveBeenCalled();

    await user.click(screen.getByRole("button", { name: "确认结果有效" }));
    await waitFor(() => expect(recordMetric).toHaveBeenCalledTimes(1));
    expect(recordMetric).toHaveBeenCalledWith(
      expect.objectContaining({
        type: "real_task_confirmed",
        requestId: submitTask.mock.calls[0]?.[0]?.requestId,
        environment: "ready",
      }),
    );
  });

  it("reads persisted project-scoped review on AgentsPage mount and requires verified acknowledgeReview before sending", async () => {
    const user = userEvent.setup();
    const projectScope = "77777777-7777-4777-8777-777777777779";
    const pendingId = "cccc1111-1111-4111-8111-111111111111";
    const ports = configuredPorts();
    ports.settings.getFirstUseGuideState = vi.fn(
      async () => "pending" as const,
    );
    ports.projectHome.read = vi.fn(async () => ({
      scope: projectScope,
      projects: [
        {
          id: projectScope,
          name: "测试项目",
          updatedAtMs: 1_000,
        },
      ],
      current: {
        id: projectScope,
        name: "测试项目",
        revision: "project-rev-1",
        seats: [],
        items: [],
      },
    }));

    const readReview = vi.fn(async () => ({
      requestId: pendingId,
      interactiveAtMs: 12_345,
      environment: "ready" as const,
      agentId: "codex" as const,
      modelLabel: "gpt-5.4",
      billingSource: "personal_api_key" as const,
      billingDisclosure: "计费源：使用你自己的个人 API Key 结算",
      completed: null,
    }));
    const acknowledgeReview = vi.fn(async () => undefined);
    const submitTask = vi.fn();

    const rawForProject = ports.workbenchTask.forProject;
    ports.workbenchTask.forProject = vi.fn((scope: string) => {
      const bound = rawForProject(scope);
      return {
        ...bound,
        getSource: vi.fn(async () => ({
          agentId: "codex" as const,
          displayName: "Codex",
          modelId: "gpt-5.4",
          baseUrl: "https://api.openai.com/v1",
          summary: "个人 API Key · gpt-5.4",
          billingSource: "personal_api_key" as const,
          billingDisclosure: "计费源：使用你自己的个人 API Key 结算",
          isLocalModel: false,
          revision: "page-bound-rev-1",
        })),
        getDraft: vi.fn(async () => ({ draft: null, revision: null })),
        readReview,
        acknowledgeReview,
        submitTask,
      };
    });

    renderPage(ports, "/agents");

    expect(
      await screen.findByRole("heading", { name: "直接开始你的第一件任务" }),
    ).toBeVisible();
    expect(await screen.findByText(new RegExp(pendingId))).toBeVisible();
    expect(readReview).toHaveBeenCalledTimes(1);

    await user.type(
      screen.getByRole("textbox", { name: /任务内容/ }),
      "等待核对原编号",
    );
    expect(screen.getByRole("button", { name: "发送任务" })).toBeDisabled();
    expect(submitTask).not.toHaveBeenCalled();

    await user.click(screen.getByRole("button", { name: "我已核对本次请求" }));
    await waitFor(() =>
      expect(acknowledgeReview).toHaveBeenCalledWith(pendingId),
    );
    expect(screen.getByRole("button", { name: "发送任务" })).toBeEnabled();
  });
});
