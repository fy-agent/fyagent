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
import { MemoryRouter, useLocation } from "react-router-dom";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  FirstUseGuide,
  type FirstUseClock,
  type FirstUseDraftSnapshot,
  type FirstUseDraftStoragePort,
  type FirstUseMetricEvent,
  type FirstUseMetricsSink,
  type FirstUseNetworkMonitor,
  type FirstUseTaskDeliveryPort,
  type SelectionRewriteHostProps,
} from "@/pages/agents/FirstUseGuide";
import { FeatureProvider } from "@/shared/features/provider";
import { useFirstUseGuideState } from "@/shared/features/queries";
import { PersistentSurface } from "@/shared/ui/PersistentSurface";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import type { FeaturePorts } from "@/shared/features/ports";
import type {
  AgentCatalogEntry,
  AgentInstallReadiness,
  ProviderAppId,
  ProviderLiveSummary,
} from "@/shared/features/types";
import type {
  Review,
  Snapshot,
  WorkbenchSourceSummary,
} from "@/shared/features/workbench-task";

const configuredLive: ProviderLiveSummary = {
  target: "codex",
  state: "configured",
  exists: true,
  connection: {
    modelId: "file-model",
    baseUrl: "https://live.example.test/v1",
    protocol: "responses",
  },
};

const verifiedCodexSource: WorkbenchSourceSummary = {
  agentId: "codex",
  displayName: "Codex",
  modelId: "file-model",
  baseUrl: "https://live.example.test/v1",
  summary: "个人 API Key · file-model",
  billingSource: "personal_api_key",
  billingDisclosure: "计费源：使用你自己的个人 API Key 结算，FyAgent 不代付",
  isLocalModel: false,
  revision: "codex-rev-1",
};

const verifiedLocalCodexSource: WorkbenchSourceSummary = {
  agentId: "codex",
  displayName: "Codex",
  modelId: "qwen2.5:7b",
  baseUrl: "http://127.0.0.1:11434/v1",
  summary: "本机模型 · qwen2.5:7b",
  billingSource: "local_model",
  billingDisclosure: "计费源：本机 Codex 本地模型接口（不外发云端）",
  isLocalModel: true,
  revision: "codex-local-rev-1",
};

const UUID_REGEX =
  /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

function makeReadiness(
  agentId: AgentCatalogEntry["id"],
  installState: AgentInstallReadiness["installState"],
  overrides: Partial<AgentInstallReadiness> = {},
): AgentInstallReadiness {
  const isCli =
    agentId === "claude-code" || agentId === "grokbuild" || agentId === "omp";
  return {
    contractVersion: 5,
    agentId,
    reviewedAt: "2026-09-03",
    installState,
    inventoryState: installState === "installed" ? "single" : "not_observed",
    requiresTargetSelection: false,
    updateState: "up_to_date",
    releaseId: null,
    localVersion: installState === "installed" ? "1.0.0" : null,
    remoteVersion: null,
    authOwnership: agentId === "codex" ? "fyagent_managed" : "agent_owned",
    authState: "logged_out",
    sourceKind:
      agentId === "codex"
        ? "codex_desktop"
        : isCli
          ? "cli_tooling"
          : "managed_desktop",
    configurationEligibility:
      installState === "installed"
        ? {
            state: "eligible",
            evidence: isCli ? "cli_runnable" : "installation_detected",
          }
        : { state: "not_detected", evidence: "none" },
    allowedActions: [],
    reasonCodes: [],
    ...overrides,
  };
}

function createControllableNetwork(initialOnline = true) {
  let online = initialOnline;
  const listeners = new Set<(next: boolean) => void>();
  const monitor: FirstUseNetworkMonitor = {
    isOnline: () => online,
    subscribe: (listener) => {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
  };
  return {
    monitor,
    setOnline(next: boolean) {
      online = next;
      for (const listener of listeners) listener(next);
    },
  };
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function missingLive(target: ProviderAppId): ProviderLiveSummary {
  return {
    target,
    state: "missing",
    exists: false,
    connection: null,
  };
}

describe("FirstUseGuide (#510 task-first adaptive canvas)", () => {
  let queryClient: QueryClient;
  let ports: FeaturePorts;

  const mockCatalogEntries: AgentCatalogEntry[] = [
    {
      id: "codex",
      variantId: "codex",
      displayName: "Codex",
      description: "OpenAI Codex 智能编程助手",
      officialLinks: [
        {
          id: "download",
          label: "Codex 官方下载",
          url: "https://example.test/codex-download",
        },
      ],
      capabilities: [],
    },
    {
      id: "grokbuild",
      variantId: "grokbuild",
      displayName: "Grok Build",
      description: "xAI 命令行开发助手",
      officialLinks: [
        {
          id: "download",
          label: "Grok Build 官方下载",
          url: "https://example.test/grokbuild",
        },
      ],
      capabilities: [],
    },
    {
      id: "claude-code",
      variantId: "claude-code",
      displayName: "Claude Code",
      description: "编程助手",
      officialLinks: [
        {
          id: "download",
          label: "Claude Code 官方下载",
          url: "https://example.test/claude-code",
        },
      ],
      capabilities: [],
    },
    {
      id: "workbuddy",
      variantId: "workbuddy",
      displayName: "WorkBuddy",
      description: "腾讯通用办公助手",
      officialLinks: [
        {
          id: "download",
          label: "WorkBuddy 官方下载",
          url: "https://example.test/workbuddy",
        },
      ],
      capabilities: [],
    },
  ];

  function LocationProbe() {
    const location = useLocation();
    return (
      <div data-testid="location">
        {location.pathname}
        {location.search}
      </div>
    );
  }

  function renderGuide(
    props: Partial<React.ComponentProps<typeof FirstUseGuide>> = {},
  ) {
    return render(
      <MemoryRouter initialEntries={["/connections/software"]}>
        <QueryClientProvider client={queryClient}>
          <FeatureProvider ports={ports}>
            <FirstUseGuide entries={mockCatalogEntries} {...props} />
            <LocationProbe />
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>,
    );
  }

  beforeEach(() => {
    window.localStorage.clear();
    queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    ports = createBrowserFeaturePorts();
    ports.settings.getFirstUseGuideState = vi.fn(
      async () => "pending" as const,
    );
    ports.settings.dismissFirstUseGuide = vi.fn(
      async () => "dismissed" as const,
    );
    ports.settings.openExternal = vi.fn(async () => undefined);
    ports.agentInstallReadiness.get = vi.fn(async (agentId) =>
      makeReadiness(agentId, "not_installed"),
    );
    ports.providers.getSummary = vi.fn(async (app: ProviderAppId) => ({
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
    ports.workbuddy.getModelIds = vi.fn(async () => ({
      ids: [],
      revision: "",
    }));
    ports.opencodeModels.getSnapshot = vi.fn(async () => ({
      providers: [],
      revision: "",
      path: "",
      backupPath: "",
      exists: false,
    }));
    ports.ompModels.readConfig = vi.fn(async () => ({
      profile: "default",
      modelsPath: "",
      configPath: "",
      modelsRevision: "",
      configRevision: "",
      providers: [],
      defaultModel: null,
      modelsFileStatus: "notFound" as const,
      configFileStatus: "notFound" as const,
    }));
  });

  it("opens directly into the task-first canvas without the 3-option questionnaire, starts read-only probe within 300ms, and never misreports not_installed while probing", async () => {
    const gate = deferred<AgentInstallReadiness>();
    ports.agentInstallReadiness.get = vi.fn(() => gate.promise);

    let nowMs = 1_000;
    const clock: FirstUseClock = { now: () => nowMs };
    const events: FirstUseMetricEvent[] = [];
    const metricsSink: FirstUseMetricsSink = {
      record: (event) => {
        events.push(event);
      },
    };

    renderGuide({ clock, metricsSink });

    // No legacy 3-option questionnaire
    expect(
      screen.queryByRole("heading", { name: "你主要想用 AI 做什么？" }),
    ).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "编程开发" })).toBeNull();
    expect(screen.queryByRole("button", { name: "日常办公" })).toBeNull();
    expect(screen.queryByRole("button", { name: "两者都用" })).toBeNull();

    // Task canvas is immediately interactive and probing started <= 300ms
    expect(
      screen.getByRole("heading", { level: 1, name: "直接开始你的第一件任务" }),
    ).toHaveFocus();
    expect(screen.getByRole("textbox", { name: /任务内容/ })).toBeEnabled();
    expect(ports.agentInstallReadiness.get).toHaveBeenCalled();

    const interactiveEvent = events.find(
      (event) => event.type === "canvas_interactive",
    );
    expect(interactiveEvent).toBeDefined();
    if (interactiveEvent?.type === "canvas_interactive") {
      expect(interactiveEvent.probeStartedWithinMs).toBeLessThanOrEqual(300);
    }

    // While probing, NEVER misreport software as uninstalled
    expect(screen.getByText("探测中")).toBeVisible();
    expect(screen.queryByText(/未检测到已装软件/)).not.toBeInTheDocument();

    nowMs = 1_120;
    await act(async () => {
      gate.resolve(makeReadiness("codex", "not_installed"));
    });
    expect(await screen.findByText("未检测到已装软件")).toBeVisible();
  });

  it("shows read-only ready state with billing disclosure before explicit send, requires manual real-result confirmation to record timing, and refuses direct send when native source is unavailable", async () => {
    const user = userEvent.setup();
    ports.agentInstallReadiness.get = vi.fn(async (agentId) =>
      agentId === "codex"
        ? makeReadiness("codex", "installed")
        : makeReadiness(agentId, "not_installed"),
    );
    ports.providers.getSummary = vi.fn(async (app) => ({
      currentId: "",
      providers: {},
      writeTargets: [],
      live: app === "codex" ? configuredLive : missingLive(app),
    }));

    // 1. Unavailable native workbench source MUST NOT allow direct send or fake success
    ports.workbenchTask.getSource = vi.fn(async () => null);
    const submitSpy = vi.fn();
    ports.workbenchTask.submitTask = submitSpy;
    const metricsUnwired: FirstUseMetricEvent[] = [];
    const { unmount } = renderGuide({
      metricsSink: {
        record: (event) => {
          metricsUnwired.push(event);
        },
      },
    });

    expect(await screen.findByText("已就绪")).toBeVisible();
    const envRegion = screen.getByRole("region", { name: "本机环境状态" });
    expect(within(envRegion).getByText(/file-model/)).toBeVisible();
    expect(within(envRegion).getByText("Codex")).toBeVisible();

    const input = screen.getByRole("textbox", { name: /任务内容/ });
    await user.type(input, "请把这段周报改成三点结论");
    expect(screen.getByRole("button", { name: "发送任务" })).toBeDisabled();
    expect(submitSpy).not.toHaveBeenCalled();
    expect(input).toHaveValue("请把这段周报改成三点结论");
    expect(
      metricsUnwired.some((event) => event.type === "real_task_confirmed"),
    ).toBe(false);
    unmount();

    // 2. Verified Codex source + injected taskDelivery: explicit pre-send confirmation & manual confirmation timing
    ports.workbenchTask.getSource = vi.fn(async () => verifiedCodexSource);
    let nowMs = 10_000;
    const clock: FirstUseClock = { now: () => nowMs };
    const recorded: FirstUseMetricEvent[] = [];
    const submitTask = vi.fn<FirstUseTaskDeliveryPort["submitTask"]>(
      async (req) => ({
        status: "completed",
        outputText: "1. 完成首页改造\n2. 通过单测\n3. 准备灰度",
        modelUsed: req.target.modelId ?? "file-model",
        billingDisclosure: req.target.billingDisclosure,
        deliveredAtMs: nowMs,
      }),
    );

    renderGuide({
      clock,
      taskDelivery: { submitTask },
      metricsSink: {
        record: (event) => {
          recorded.push(event);
        },
      },
    });

    expect(await screen.findByText("已就绪")).toBeVisible();
    expect(submitTask).not.toHaveBeenCalled();

    await user.type(
      screen.getByRole("textbox", { name: /任务内容/ }),
      "整理三条本周结论",
    );
    expect(submitTask).not.toHaveBeenCalled();

    nowMs = 18_500;
    await user.click(screen.getByRole("button", { name: "发送任务" }));
    expect(submitTask).not.toHaveBeenCalled();

    const confirmRegion = await screen.findByRole("region", {
      name: "发送前确认",
    });
    expect(within(confirmRegion).getByText(/file-model/)).toBeVisible();
    expect(
      within(confirmRegion).getByText(verifiedCodexSource.billingDisclosure),
    ).toBeVisible();

    await user.click(
      within(confirmRegion).getByRole("button", { name: "确认发送" }),
    );

    expect(submitTask).toHaveBeenCalledTimes(1);
    expect(submitTask.mock.calls[0]?.[0]).toMatchObject({
      requestId: expect.stringMatching(UUID_REGEX),
      promptText: "整理三条本周结论",
      explicitUserDispatch: true,
      offlineMode: false,
    });
    expect(await screen.findByText(/1\. 完成首页改造/)).toBeVisible();
    expect(screen.getByRole("textbox", { name: /任务内容/ })).toHaveValue(
      "整理三条本周结论",
    );

    // Timing MUST NOT be recorded before manual user confirmation
    expect(recorded.some((event) => event.type === "real_task_confirmed")).toBe(
      false,
    );

    nowMs = 24_200;
    await user.click(screen.getByRole("button", { name: "确认结果有效" }));

    const confirmed = recorded.find(
      (event) => event.type === "real_task_confirmed",
    );
    expect(confirmed).toEqual({
      type: "real_task_confirmed",
      kind: "real",
      environment: "ready",
      interactiveAtMs: 10_000,
      confirmedAtMs: 24_200,
      elapsedMs: 14_200,
      agentId: "codex",
      billingSource: "personal_api_key",
    });
    // Metric event must NEVER contain user draft or output text
    expect(JSON.stringify(recorded)).not.toContain("整理三条本周结论");
    expect(JSON.stringify(recorded)).not.toContain("完成首页改造");
    expect(window.localStorage.length).toBe(0);
  });

  it("preserves 100% of draft text when opening, navigating, and cancelling the missing_account connect drawer", async () => {
    const user = userEvent.setup();
    ports.agentInstallReadiness.get = vi.fn(async (agentId) =>
      agentId === "codex"
        ? makeReadiness("codex", "installed")
        : makeReadiness(agentId, "not_installed"),
    );

    renderGuide();

    expect(await screen.findByText("缺账号/模型")).toBeVisible();
    const draft = "这是机密项目排期草案，绝对不能在接通模型或取消抽屉时丢失。";
    const textarea = screen.getByRole("textbox", { name: /任务内容/ });
    await user.type(textarea, draft);

    await user.click(screen.getByRole("button", { name: "接通模型或账号" }));
    const drawer = await screen.findByRole("dialog", {
      name: "接通模型或账号",
    });
    expect(within(drawer).getByText(/计费披露：/)).toBeVisible();

    // Switch source option inside drawer and cancel via Escape/button
    await user.click(
      within(drawer).getByRole("button", { name: /个人 API Key/ }),
    );
    await user.click(
      within(drawer).getByRole("button", { name: "暂不接通，返回草稿" }),
    );

    await waitFor(() => {
      expect(
        screen.queryByRole("dialog", { name: "接通模型或账号" }),
      ).not.toBeInTheDocument();
    });
    expect(screen.getByRole("textbox", { name: /任务内容/ })).toHaveValue(
      draft,
    );
    expect(window.localStorage.length).toBe(0);
  });

  it("preserves existing live-config keep/replace/unknown protection without probing or writing models", async () => {
    const user = userEvent.setup();
    const onConfigure = vi.fn();
    const forbiddenCalls = [
      vi.spyOn(ports.providers, "fetchModels"),
      vi.spyOn(ports.providers, "checkModel"),
      vi.spyOn(ports.providers, "checkReachability"),
      vi.spyOn(ports.providers, "applyQuickSetupWithResult"),
      vi.spyOn(ports.changePlans, "createCodexProviderUpsertPlan"),
      vi.spyOn(ports.changePlans, "applyChangePlan"),
    ];

    ports.agentInstallReadiness.get = vi.fn(async (agentId) =>
      agentId === "codex"
        ? makeReadiness("codex", "installed")
        : makeReadiness(agentId, "not_installed"),
    );
    ports.providers.getSummary = vi.fn(async (app) => ({
      currentId: "custom-gpt",
      providers: {
        "custom-gpt": {
          id: "custom-gpt",
          name: "公司内部专属模型",
          modelId: "gpt-4o",
        },
      },
      writeTargets: [],
      live: app === "codex" ? configuredLive : missingLive(app),
    }));

    renderGuide({ onConfigure });
    expect(await screen.findByText("已就绪")).toBeVisible();

    await user.click(screen.getByRole("button", { name: "接通或切换来源" }));
    const drawer = await screen.findByRole("dialog", {
      name: "接通模型或账号",
    });
    await user.click(
      within(drawer).getByRole("button", { name: /配置 Codex/ }),
    );

    const confirmDialog = await screen.findByRole("dialog", {
      name: "确认 Codex 配置方式",
    });
    expect(confirmDialog).toHaveTextContent("模型：file-model");
    expect(confirmDialog).toHaveTextContent("https://live.example.test/v1");
    expect(screen.queryByText("公司内部专属模型")).not.toBeInTheDocument();

    await user.click(
      within(confirmDialog).getByRole("button", { name: "保留现有配置" }),
    );
    await waitFor(() => {
      expect(onConfigure).toHaveBeenCalledWith({
        agentId: "codex",
        intent: "keep",
        existingSummary:
          "模型：file-model；服务地址：https://live.example.test/v1",
      });
    });
    for (const call of forbiddenCalls) expect(call).not.toHaveBeenCalled();
  });

  it("handles AC-5D not_installed #467 handoff, window-return auto re-scan, and never treats install-only as model-ready", async () => {
    const startActionSpy = vi.spyOn(ports.agentInstallReadiness, "startAction");
    const preflightSpy = vi.spyOn(ports.agentInstallReadiness, "preflight");
    const user = userEvent.setup();
    const writeText = vi.fn(async () => undefined);
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });

    let stage: "none" | "installed_only" | "ready" = "none";
    ports.agentInstallReadiness.get = vi.fn(async (agentId) => {
      if (agentId === "claude-code" && stage !== "none") {
        return makeReadiness("claude-code", "installed");
      }
      return makeReadiness(agentId, "not_installed");
    });
    ports.providers.getSummary = vi.fn(async (app) => ({
      currentId: "",
      providers: {},
      writeTargets: [],
      live:
        app === "claude" && stage === "ready"
          ? {
              target: "claude" as const,
              state: "configured" as const,
              exists: true as const,
              connection: {
                modelId: "claude-sonnet-4-5",
                baseUrl: "https://api.anthropic.com",
                protocol: "anthropic" as const,
              },
            }
          : missingLive(app),
    }));

    renderGuide();
    expect(await screen.findByText("未检测到已装软件")).toBeVisible();

    const draft = "帮我总结今天的产品评审结论";
    await user.type(screen.getByRole("textbox", { name: /任务内容/ }), draft);

    // One-click copy official CLI install command (#467)
    await user.click(
      screen.getByRole("button", { name: /复制 Claude Code 官方安装命令/ }),
    );
    expect(writeText).toHaveBeenCalledWith(
      "npm install -g @anthropic-ai/claude-code",
    );

    // Simulate user returning after install ONLY (no model configured yet!)
    stage = "installed_only";
    act(() => {
      window.dispatchEvent(new Event("focus"));
    });

    // MUST transition to missing_account, NEVER ready!
    expect(await screen.findByText("缺账号/模型")).toBeVisible();
    expect(screen.queryByText("已就绪")).not.toBeInTheDocument();
    expect(screen.getByRole("textbox", { name: /任务内容/ })).toHaveValue(
      draft,
    );

    // Simulate user finishing model config and returning to window
    stage = "ready";
    act(() => {
      window.dispatchEvent(new Event("focus"));
    });
    expect(await screen.findByText("已就绪")).toBeVisible();
    expect(screen.getByRole("textbox", { name: /任务内容/ })).toHaveValue(
      draft,
    );
    expect(startActionSpy).not.toHaveBeenCalled();
    expect(preflightSpy).not.toHaveBeenCalled();
  });

  it("clearly segregates sample demos with 「示例演示」 badge, preserves user draft, and never emits real_task_confirmed", async () => {
    const user = userEvent.setup();
    const recorded: FirstUseMetricEvent[] = [];

    const recordMetricSpy = vi.fn(async () => null);
    const submitTaskSpy = vi.fn();
    ports.workbenchTask.recordMetric = recordMetricSpy;
    ports.workbenchTask.submitTask = submitTaskSpy;

    renderGuide({
      metricsSink: {
        record: (event) => {
          recorded.push(event);
        },
      },
    });

    expect(await screen.findByText("未检测到已装软件")).toBeVisible();
    const userDraft = "我的真实未发送原文";
    await user.type(
      screen.getByRole("textbox", { name: /任务内容/ }),
      userDraft,
    );

    await user.click(screen.getByRole("button", { name: /体验示例演示/ }));

    const sampleRegion = await screen.findByRole("region", {
      name: "示例演示预览",
    });
    expect(within(sampleRegion).getByText("示例演示")).toBeVisible();
    expect(
      within(sampleRegion).getByText(/不会调用真实模型.*计入/),
    ).toBeVisible();
    // User draft remains untouched
    expect(screen.getByRole("textbox", { name: /任务内容/ })).toHaveValue(
      userDraft,
    );
    // Metrics record ONLY sample_demo_viewed, NEVER real_task_confirmed or native metric
    expect(
      recorded.some(
        (event) =>
          event.type === "sample_demo_viewed" && event.kind === "sample_demo",
      ),
    ).toBe(true);
    expect(recorded.some((event) => event.type === "real_task_confirmed")).toBe(
      false,
    );
    expect(recordMetricSpy).not.toHaveBeenCalled();
    expect(submitTaskSpy).not.toHaveBeenCalled();
  });

  it("handles offline mode with local loopback model dispatch and lossless injectable draftStorage without localStorage", async () => {
    const user = userEvent.setup();
    const network = createControllableNetwork(false);
    let stored: FirstUseDraftSnapshot | null = {
      content: "断网重启前已保存的离线草稿",
      updatedAtMs: 5_000,
      preferredAgentId: "codex",
    };
    const draftStorage: FirstUseDraftStoragePort = {
      loadDraft: vi.fn(async () => stored),
      saveDraft: vi.fn(async (snapshot) => {
        stored = snapshot;
      }),
      clearDraft: vi.fn(async () => {
        stored = null;
      }),
    };
    ports.agentInstallReadiness.get = vi.fn(async (agentId) =>
      agentId === "codex"
        ? makeReadiness("codex", "installed")
        : makeReadiness(agentId, "not_installed"),
    );
    ports.providers.getSummary = vi.fn(async (app) => ({
      currentId: "",
      providers: {},
      writeTargets: [],
      live:
        app === "codex"
          ? {
              target: "codex" as const,
              state: "configured" as const,
              exists: true as const,
              connection: {
                modelId: "qwen2.5:7b",
                baseUrl: "http://127.0.0.1:11434/v1",
                protocol: "chat" as const,
              },
            }
          : missingLive(app),
    }));
    ports.workbenchTask.getSource = vi.fn(async () => verifiedLocalCodexSource);
    const submitTask = vi.fn<FirstUseTaskDeliveryPort["submitTask"]>(
      async (req) => ({
        status: "completed",
        outputText: "本地模型整理结果",
        modelUsed: req.target.modelId ?? "qwen2.5:7b",
        billingDisclosure: req.target.billingDisclosure,
        deliveredAtMs: 9_000,
      }),
    );

    renderGuide({
      networkMonitor: network.monitor,
      draftStorage,
      taskDelivery: { submitTask },
    });

    expect(await screen.findByText("离线模式")).toBeVisible();
    expect(screen.getByRole("textbox", { name: /任务内容/ })).toHaveValue(
      "断网重启前已保存的离线草稿",
    );

    await user.type(
      screen.getByRole("textbox", { name: /任务内容/ }),
      "（补充一段）",
    );
    await user.click(screen.getByRole("button", { name: "保存本地草稿" }));
    expect(draftStorage.saveDraft).toHaveBeenCalledWith(
      expect.objectContaining({
        content: "断网重启前已保存的离线草稿（补充一段）",
      }),
    );
    expect(window.localStorage.length).toBe(0);

    // Local loopback model can still execute offline after explicit confirmation
    await user.click(screen.getByRole("button", { name: "使用本机模型处理" }));
    const confirmRegion = await screen.findByRole("region", {
      name: "发送前确认",
    });
    await user.click(
      within(confirmRegion).getByRole("button", { name: "确认发送" }),
    );
    expect(submitTask).toHaveBeenCalledWith(
      expect.objectContaining({
        offlineMode: true,
        target: expect.objectContaining({ isLocalModel: true }),
      }),
    );
    expect(await screen.findByText("本地模型整理结果")).toBeVisible();
  });

  it("exposes a clean in-canvas React boundary for #510 selection rewrite without system selection hooks", async () => {
    const user = userEvent.setup();
    const latestSlotProps: { current: SelectionRewriteHostProps | null } = {
      current: null,
    };

    renderGuide({
      renderSelectionRewrite: (slotProps) => {
        latestSlotProps.current = slotProps;
        return slotProps.selection ? (
          <button
            type="button"
            onClick={() =>
              slotProps.onApplyRangeReplacement(
                slotProps.selection!,
                "更清晰的表述",
              )
            }
          >
            应用划词改写
          </button>
        ) : null;
      },
    });

    const textarea = screen.getByRole("textbox", {
      name: /任务内容/,
    }) as HTMLTextAreaElement;
    await user.type(textarea, "请润色这段模糊的话再发送");

    fireEvent.select(textarea, {
      target: { selectionStart: 3, selectionEnd: 9 },
    });

    expect(latestSlotProps.current?.selection).toEqual({
      surface: "draft_editor",
      start: 3,
      end: 9,
    });

    await user.click(screen.getByRole("button", { name: "应用划词改写" }));
    expect(textarea).toHaveValue("请润色更清晰的表述再发送");
  });

  it("persists dismissal cleanly on skip to workbench or view all software and surfaces retryable error on failure", async () => {
    const user = userEvent.setup();
    ports.settings.dismissFirstUseGuide = vi
      .fn()
      .mockRejectedValueOnce(new Error("private native path"))
      .mockResolvedValueOnce("dismissed" as const);

    function UnmountingGuideHost() {
      const guideState = useFirstUseGuideState(true);
      return guideState.data === "pending" ? (
        <FirstUseGuide entries={mockCatalogEntries} />
      ) : null;
    }

    render(
      <MemoryRouter initialEntries={["/connections/software"]}>
        <FeatureProvider ports={ports}>
          <UnmountingGuideHost />
          <LocationProbe />
        </FeatureProvider>
      </MemoryRouter>,
    );

    const enterWorkbench = await screen.findByRole("button", {
      name: "跳过，进入工作台",
    });
    await user.click(enterWorkbench);

    expect(
      await screen.findByText("暂时无法保存引导状态，请重试。"),
    ).toBeVisible();
    expect(screen.queryByText(/private native path/)).not.toBeInTheDocument();

    await user.click(enterWorkbench);
    await waitFor(() => {
      expect(ports.settings.dismissFirstUseGuide).toHaveBeenCalledTimes(2);
      expect(screen.getByTestId("location")).toHaveTextContent("/workbench");
    });
    expect(
      screen.queryByRole("region", { name: "首次使用引导" }),
    ).not.toBeInTheDocument();
  });

  it("separates detected ready software from verified Codex direct-dispatch source and gives configure/switch entry for other ready apps", async () => {
    const user = userEvent.setup();
    ports.agentInstallReadiness.get = vi.fn(async (agentId) =>
      agentId === "claude-code"
        ? makeReadiness("claude-code", "installed")
        : makeReadiness(agentId, "not_installed"),
    );
    ports.providers.getSummary = vi.fn(async (app) => ({
      currentId: "",
      providers: {},
      writeTargets: [],
      live:
        app === "claude"
          ? {
              target: "claude" as const,
              state: "configured" as const,
              exists: true as const,
              connection: {
                modelId: "claude-sonnet-4-5",
                baseUrl: "https://api.anthropic.com",
                protocol: "anthropic" as const,
              },
            }
          : missingLive(app),
    }));
    ports.workbenchTask.getSource = vi.fn(async () => null);
    const submitSpy = vi.fn();
    ports.workbenchTask.submitTask = submitSpy;

    renderGuide();

    expect(await screen.findByText("已就绪")).toBeVisible();
    expect(screen.getByText(/Claude Code/)).toBeVisible();
    expect(screen.getByText(/第一期.*Codex/)).toBeVisible();

    const draft = "保持原文不变的来源隔离测试";
    await user.type(screen.getByRole("textbox", { name: /任务内容/ }), draft);
    expect(screen.getByRole("button", { name: "发送任务" })).toBeDisabled();
    expect(submitSpy).not.toHaveBeenCalled();

    await user.click(screen.getByRole("button", { name: "接通或切换来源" }));
    const drawer = await screen.findByRole("dialog", {
      name: "接通模型或账号",
    });
    expect(
      within(drawer).getByRole("button", { name: "配置 Claude Code" }),
    ).toBeEnabled();
    await user.click(
      within(drawer).getByRole("button", { name: "暂不接通，返回草稿" }),
    );
    expect(screen.getByRole("textbox", { name: /任务内容/ })).toHaveValue(
      draft,
    );
  });

  it("keeps probe failures honest as unconfirmed without leaking raw native errors or claiming not_installed", async () => {
    ports.agentInstallReadiness.get = vi.fn(async () => {
      throw new Error("secret /Users/private/disk failure");
    });

    renderGuide();

    expect(await screen.findByText("状态待确认")).toBeVisible();
    expect(
      screen.getByText(/暂时无法确认本机 AI 软件安装状态（不会误判为未安装）/),
    ).toBeVisible();
    expect(
      screen.queryByText(/secret \/Users\/private/),
    ).not.toBeInTheDocument();
    expect(screen.queryByText("未检测到已装软件")).not.toBeInTheDocument();
  });

  it.each([
    ["older host", undefined],
    [
      "unreadable file",
      { target: "codex", state: "unreadable", exists: null, connection: null },
    ],
    ["wrong target", { ...configuredLive, target: "claude" }],
  ] satisfies Array<[string, ProviderLiveSummary | undefined]>)(
    "keeps %s existing live config unknown in connect drawer without auto-replacing or showing keep",
    async (_label, live) => {
      const user = userEvent.setup();
      const onConfigure = vi.fn();
      ports.agentInstallReadiness.get = vi.fn(async (agentId) =>
        agentId === "codex"
          ? makeReadiness("codex", "installed")
          : makeReadiness(agentId, "not_installed"),
      );
      ports.providers.getSummary = vi.fn(async () => ({
        currentId: "db-only",
        providers: { "db-only": { id: "db-only", name: "仅数据库方案" } },
        writeTargets: [],
        ...(live ? { live } : {}),
      }));

      renderGuide({ onConfigure });
      expect(await screen.findByText("缺账号/模型")).toBeVisible();

      await user.click(screen.getByRole("button", { name: "接通模型或账号" }));
      const drawer = await screen.findByRole("dialog", {
        name: "接通模型或账号",
      });
      await user.click(
        within(drawer).getByRole("button", { name: /配置 Codex/ }),
      );

      expect(
        await screen.findByRole("dialog", { name: "无法确认 Codex 配置状态" }),
      ).toBeInTheDocument();
      expect(
        screen.queryByRole("button", { name: "保留现有配置" }),
      ).not.toBeInTheDocument();
      expect(onConfigure).not.toHaveBeenCalled();

      await user.click(
        screen.getByRole("button", { name: "进入软件详情查看" }),
      );
      await waitFor(() => {
        expect(onConfigure).toHaveBeenCalledWith({
          agentId: "codex",
          intent: "inspect",
          existingSummary: undefined,
        });
      });
    },
  );

  it("supports pure keyboard navigation including Escape closing connect drawer while keeping #457 appUpdater untouched", async () => {
    const user = userEvent.setup();
    const checkUpdateSpy = vi.spyOn(ports.appUpdater, "checkForUpdate");
    const applyUpdateSpy = vi.spyOn(ports.appUpdater, "applyUpdate");

    ports.agentInstallReadiness.get = vi.fn(async (agentId) =>
      agentId === "codex"
        ? makeReadiness("codex", "installed")
        : makeReadiness(agentId, "not_installed"),
    );

    renderGuide();
    expect(await screen.findByText("缺账号/模型")).toBeVisible();

    const textarea = screen.getByRole("textbox", { name: /任务内容/ });
    await user.type(textarea, "纯键盘可达测试草稿");

    const connectBtn = screen.getByRole("button", { name: "接通模型或账号" });
    connectBtn.focus();
    expect(connectBtn).toHaveFocus();
    vi.stubGlobal("PointerEvent", MouseEvent);
    try {
      await user.keyboard("{Enter}");
    } finally {
      vi.unstubAllGlobals();
    }

    expect(
      await screen.findByRole("dialog", { name: "接通模型或账号" }),
    ).toBeVisible();
    await user.keyboard("{Escape}");

    await waitFor(() => {
      expect(
        screen.queryByRole("dialog", { name: "接通模型或账号" }),
      ).not.toBeInTheDocument();
    });
    expect(textarea).toHaveValue("纯键盘可达测试草稿");
    expect(checkUpdateSpy).not.toHaveBeenCalled();
    expect(applyUpdateSpy).not.toHaveBeenCalled();
  });

  it("integrates native workbenchTask ports end-to-end: pre-send confirmation, unique UUID requestId, preserved draft, and confirmed-only metric", async () => {
    const user = userEvent.setup();
    let nowMs = 20_000;
    const clock: FirstUseClock = { now: () => nowMs };
    ports.workbenchTask.getSource = vi.fn(async () => verifiedCodexSource);
    ports.workbenchTask.getDraft = vi.fn(async () => null);
    const submitTask = vi.fn<FeaturePorts["workbenchTask"]["submitTask"]>(
      async () => ({
        status: "completed" as const,
        outputText: "原生真实模型结果",
        modelUsed: "file-model",
        billingDisclosure: verifiedCodexSource.billingDisclosure,
        deliveredAtMs: 25_000,
      }),
    );
    const recordMetric = vi.fn<FeaturePorts["workbenchTask"]["recordMetric"]>(
      async () => null,
    );
    ports.workbenchTask.submitTask = submitTask;
    ports.workbenchTask.recordMetric = recordMetric;

    renderGuide({ clock });

    expect(await screen.findByText("已就绪")).toBeVisible();
    const textarea = screen.getByRole("textbox", { name: /任务内容/ });
    await user.type(textarea, "请整理本季度风险项");

    await user.click(screen.getByRole("button", { name: "发送任务" }));
    expect(submitTask).not.toHaveBeenCalled();
    const confirmRegion = await screen.findByRole("region", {
      name: "发送前确认",
    });
    expect(within(confirmRegion).getByText(/file-model/)).toBeVisible();
    expect(
      within(confirmRegion).getByText(verifiedCodexSource.billingDisclosure),
    ).toBeVisible();

    await user.click(
      within(confirmRegion).getByRole("button", { name: "确认发送" }),
    );
    expect(await screen.findByText("原生真实模型结果")).toBeVisible();
    expect(submitTask).toHaveBeenCalledTimes(1);
    const firstReq = submitTask.mock.calls[0]![0];
    expect(firstReq).toEqual({
      requestId: expect.stringMatching(UUID_REGEX),
      promptText: "请整理本季度风险项",
      sourceRevision: "codex-rev-1",
      explicitUserDispatch: true,
    });
    // Sent draft must NOT be auto-cleared
    expect(textarea).toHaveValue("请整理本季度风险项");
    // Metric must NOT be sent before manual confirmation
    expect(recordMetric).not.toHaveBeenCalled();

    nowMs = 31_000;
    await user.click(screen.getByRole("button", { name: "确认结果有效" }));
    await waitFor(() => expect(recordMetric).toHaveBeenCalledTimes(1));
    expect(recordMetric).toHaveBeenCalledWith({
      type: "real_task_confirmed",
      requestId: firstReq.requestId,
      environment: "ready",
      interactiveAtMs: 20_000,
      confirmedAtMs: 31_000,
    });
    expect(JSON.stringify(recordMetric.mock.calls)).not.toContain(
      "请整理本季度风险项",
    );
    expect(JSON.stringify(recordMetric.mock.calls)).not.toContain(
      "原生真实模型结果",
    );

    // Second dispatch MUST use a brand-new UUID requestId
    await user.click(screen.getByRole("button", { name: "发送任务" }));
    const confirm2 = await screen.findByRole("region", { name: "发送前确认" });
    await user.click(
      within(confirm2).getByRole("button", { name: "确认发送" }),
    );
    await waitFor(() => expect(submitTask).toHaveBeenCalledTimes(2));
    const secondReq = submitTask.mock.calls[1]![0];
    expect(secondReq.requestId).toMatch(UUID_REGEX);
    expect(secondReq.requestId).not.toBe(firstReq.requestId);
  });

  it("blocks dispatch on window blur, page hide, source revision/billing change, and refuses to promise cancellation while in flight", async () => {
    const user = userEvent.setup();
    let currentSource: WorkbenchSourceSummary = verifiedCodexSource;
    ports.workbenchTask.getSource = vi.fn(async () => currentSource);
    ports.workbenchTask.getDraft = vi.fn(async () => null);
    const submitGate = deferred<{
      status: "completed";
      outputText: string;
      modelUsed: string;
      billingDisclosure: string;
      deliveredAtMs: number;
    }>();
    const submitTask = vi.fn<FeaturePorts["workbenchTask"]["submitTask"]>(
      () => submitGate.promise,
    );
    ports.workbenchTask.submitTask = submitTask;

    const view = (active: boolean) => (
      <MemoryRouter initialEntries={["/agents"]}>
        <QueryClientProvider client={queryClient}>
          <FeatureProvider ports={ports}>
            <PersistentSurface active={active}>
              <FirstUseGuide entries={mockCatalogEntries} />
            </PersistentSurface>
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>
    );
    const rendered = render(view(true));

    expect(await screen.findByText("已就绪")).toBeVisible();
    await user.type(
      screen.getByRole("textbox", { name: /任务内容/ }),
      "关键任务正文",
    );

    // 1. Window blur invalidates pre-send confirmation
    await user.click(screen.getByRole("button", { name: "发送任务" }));
    expect(
      await screen.findByRole("region", { name: "发送前确认" }),
    ).toBeVisible();
    act(() => {
      window.dispatchEvent(new Event("blur"));
    });
    expect(
      screen.queryByRole("region", { name: "发送前确认" }),
    ).not.toBeInTheDocument();
    expect(submitTask).not.toHaveBeenCalled();

    // Regain focus
    act(() => {
      window.dispatchEvent(new Event("focus"));
    });
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "发送任务" })).toBeEnabled(),
    );

    // 2. Page switch (PersistentSurface hidden) invalidates confirmation
    await user.click(screen.getByRole("button", { name: "发送任务" }));
    expect(
      await screen.findByRole("region", { name: "发送前确认" }),
    ).toBeVisible();
    rendered.rerender(view(false));
    rendered.rerender(view(true));
    expect(
      screen.queryByRole("region", { name: "发送前确认" }),
    ).not.toBeInTheDocument();
    expect(submitTask).not.toHaveBeenCalled();

    // 3. Billing source / revision change forces re-confirmation with updated disclosure
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "发送任务" })).toBeEnabled(),
    );
    currentSource = {
      ...verifiedCodexSource,
      billingSource: "custom_gateway",
      modelId: "gateway-model-v2",
      billingDisclosure: "计费源：自定义网关结算（已变更）",
      revision: "codex-rev-2",
    };
    await user.click(screen.getByRole("button", { name: "发送任务" }));
    const updatedConfirm = await screen.findByRole("region", {
      name: "发送前确认",
    });
    expect(within(updatedConfirm).getByText(/gateway-model-v2/)).toBeVisible();
    expect(
      within(updatedConfirm).getByText("计费源：自定义网关结算（已变更）"),
    ).toBeVisible();
    expect(submitTask).not.toHaveBeenCalled();

    // 4. In-flight submit never promises cancellation of already-sent request
    await user.click(
      within(updatedConfirm).getByRole("button", { name: "确认发送" }),
    );
    expect(submitTask).toHaveBeenCalledTimes(1);
    expect(submitTask.mock.calls[0]?.[0]).toMatchObject({
      sourceRevision: "codex-rev-2",
    });
    expect(
      screen.queryByRole("button", { name: /取消发送|撤回请求/ }),
    ).not.toBeInTheDocument();
    expect(screen.getByText(/无法承诺撤回/)).toBeVisible();

    await act(async () => {
      submitGate.resolve({
        status: "completed",
        outputText: "网关结果",
        modelUsed: "gateway-model-v2",
        billingDisclosure: "计费源：自定义网关结算（已变更）",
        deliveredAtMs: 50_000,
      });
    });
    expect(await screen.findByText("网关结果")).toBeVisible();
  });

  it("handles pending_verification without auto-retry, binds requestId for inspection, and blocks new sends until acknowledged", async () => {
    const user = userEvent.setup();
    ports.workbenchTask.getSource = vi.fn(async () => verifiedCodexSource);
    ports.workbenchTask.getDraft = vi.fn(async () => null);
    const submitTask = vi
      .fn()
      .mockRejectedValueOnce("pending_verification")
      .mockResolvedValueOnce({
        status: "completed" as const,
        outputText: "核查后新发送结果",
        modelUsed: "file-model",
        billingDisclosure: verifiedCodexSource.billingDisclosure,
        deliveredAtMs: 60_000,
      });
    ports.workbenchTask.submitTask = submitTask;

    renderGuide();
    expect(await screen.findByText("已就绪")).toBeVisible();

    const textarea = screen.getByRole("textbox", { name: /任务内容/ });
    await user.type(textarea, "不要自动重发计费");
    await user.click(screen.getByRole("button", { name: "发送任务" }));
    const confirmRegion = await screen.findByRole("region", {
      name: "发送前确认",
    });
    await user.click(
      within(confirmRegion).getByRole("button", { name: "确认发送" }),
    );

    const firstId = submitTask.mock.calls[0]?.[0]?.requestId as string;
    expect(firstId).toMatch(UUID_REGEX);
    expect(await screen.findByText(new RegExp(firstId))).toBeVisible();
    expect(submitTask).toHaveBeenCalledTimes(1);
    expect(textarea).toHaveValue("不要自动重发计费");
    expect(screen.getByRole("button", { name: "发送任务" })).toBeDisabled();

    await user.click(screen.getByRole("button", { name: "我已核对本次请求" }));
    expect(screen.getByRole("button", { name: "发送任务" })).toBeEnabled();

    await user.click(screen.getByRole("button", { name: "发送任务" }));
    const confirm2 = await screen.findByRole("region", { name: "发送前确认" });
    await user.click(
      within(confirm2).getByRole("button", { name: "确认发送" }),
    );
    expect(await screen.findByText("核查后新发送结果")).toBeVisible();
    const secondId = submitTask.mock.calls[1]?.[0]?.requestId as string;
    expect(secondId).toMatch(UUID_REGEX);
    expect(secondId).not.toBe(firstId);
  });

  it("verifies authoritative readback for native draft save/clear and requires explicit confirmation before clearing", async () => {
    const user = userEvent.setup();
    let persisted: FirstUseDraftSnapshot | null = {
      content: "上次加密保存的草稿",
      preferredAgentId: "codex",
      updatedAtMs: 1_000,
    };
    let readbackMismatch = false;
    ports.workbenchTask.getSource = vi.fn(async () => verifiedCodexSource);
    ports.workbenchTask.getDraft = vi.fn(async () =>
      readbackMismatch
        ? {
            content: "旧内容",
            preferredAgentId: "codex" as const,
            updatedAtMs: 999,
          }
        : persisted,
    );
    ports.workbenchTask.saveDraft = vi.fn(async (req) => {
      persisted = req;
      return req;
    });
    ports.workbenchTask.clearDraft = vi.fn(async () => {
      persisted = null;
      return null;
    });

    renderGuide();
    const textarea = await screen.findByRole("textbox", { name: /任务内容/ });
    await waitFor(() => expect(textarea).toHaveValue("上次加密保存的草稿"));

    // Readback mismatch keeps edited text and shows safe error
    await user.type(textarea, "（新增）");
    readbackMismatch = true;
    await user.click(screen.getByRole("button", { name: "保存本地草稿" }));
    expect(await screen.findByText(/未能确认本地草稿已保存/)).toBeVisible();
    expect(textarea).toHaveValue("上次加密保存的草稿（新增）");

    // Authoritative readback succeeds
    readbackMismatch = false;
    await user.click(screen.getByRole("button", { name: "保存本地草稿" }));
    expect(await screen.findByText(/已核对回读/)).toBeVisible();

    // Clear requires explicit confirmation; cancel preserves draft
    await user.click(screen.getByRole("button", { name: "清空草稿" }));
    const confirmDialog = await screen.findByRole("dialog", {
      name: "确认清空草稿",
    });
    await user.click(
      within(confirmDialog).getByRole("button", { name: "取消" }),
    );
    expect(ports.workbenchTask.clearDraft).not.toHaveBeenCalled();
    expect(textarea).toHaveValue("上次加密保存的草稿（新增）");

    // Confirm clear verifies null readback before clearing editor
    await user.click(screen.getByRole("button", { name: "清空草稿" }));
    const confirmDialog2 = await screen.findByRole("dialog", {
      name: "确认清空草稿",
    });
    await user.click(
      within(confirmDialog2).getByRole("button", { name: "确认清空" }),
    );
    await waitFor(() => expect(textarea).toHaveValue(""));
    expect(ports.workbenchTask.clearDraft).toHaveBeenCalledTimes(1);
  });

  it("opens independent SelectionRewritePanel manually during first-use without inheriting draft text or reading clipboard", async () => {
    const user = userEvent.setup();
    const writeText = vi.fn(async () => undefined);
    const readText = vi.fn(async () => "不应读取的系统剪贴板");
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText, readText },
    });

    const rewriteSnapshot: Snapshot = {
      text: "独立划词正文",
      documentRevision: 1,
      draft: null,
      receipt: null,
      pendingId: null,
    };
    const rewriteReview: Review = {
      documentRevision: 1,
      draftId: "rw-1",
      draftVersion: 1,
      original: "划词",
      model: "gpt-5.4",
      billing: "个人 API Key",
    };
    const rewriteGenerated: Snapshot = {
      ...rewriteSnapshot,
      draft: {
        draftId: "rw-1",
        draftVersion: 1,
        original: "划词",
        proposed: "润色",
      },
    };
    ports.workbenchTask.getSource = vi.fn(async () => verifiedCodexSource);
    ports.workbenchTask.getDraft = vi.fn(async () => null);
    ports.workbenchTask.selectionRewrite.read = vi.fn(
      async () => rewriteSnapshot,
    );
    ports.workbenchTask.selectionRewrite.prepare = vi.fn(
      async () => rewriteReview,
    );
    ports.workbenchTask.selectionRewrite.generate = vi.fn(
      async () => rewriteGenerated,
    );
    ports.workbenchTask.selectionRewrite.replace = vi.fn(async (req) => ({
      ...rewriteGenerated,
      text: "独立润色正文",
      documentRevision: 2,
      receipt: {
        kind: "replace" as const,
        actionId: req.actionId,
        confirmedVersion: 2,
      },
    }));
    ports.workbenchTask.selectionRewrite.undo = vi.fn(async (req) => ({
      ...rewriteGenerated,
      text: "独立划词正文",
      documentRevision: 3,
      receipt: {
        kind: "undo" as const,
        actionId: req.actionId,
        confirmedVersion: 3,
      },
    }));

    renderGuide();
    expect(await screen.findByText("已就绪")).toBeVisible();
    await user.type(
      screen.getByRole("textbox", { name: /任务内容/ }),
      "首开私密草稿不可带入划词",
    );
    expect(ports.workbenchTask.selectionRewrite.read).not.toHaveBeenCalled();

    await user.click(screen.getByRole("button", { name: "划词改写" }));
    const drawer = await screen.findByRole("dialog", { name: "划词改写" });
    const rewriteEditor = (await within(drawer).findByDisplayValue(
      "独立划词正文",
    )) as HTMLTextAreaElement;
    expect(rewriteEditor.value).not.toContain("首开私密草稿");

    rewriteEditor.focus();
    rewriteEditor.setSelectionRange(2, 4);
    fireEvent.select(rewriteEditor);
    await user.click(within(drawer).getByRole("button", { name: "检查选区" }));
    await user.click(within(drawer).getByRole("button", { name: "确认发送" }));
    await within(drawer).findByText("润色");

    expect(writeText).not.toHaveBeenCalled();
    await user.click(within(drawer).getByRole("button", { name: "复制结果" }));
    expect(writeText).toHaveBeenCalledWith("润色");
    expect(readText).not.toHaveBeenCalled();

    await user.click(within(drawer).getByRole("button", { name: "确认替换" }));
    expect(rewriteEditor).toHaveValue("独立润色正文");
    await user.click(within(drawer).getByRole("button", { name: "撤销替换" }));
    expect(rewriteEditor).toHaveValue("独立划词正文");
  });

  it("ignores stale out-of-order probes and refreshes source when native submit returns source_changed", async () => {
    const user = userEvent.setup();
    const firstSourceGate = deferred<WorkbenchSourceSummary | null>();
    const secondSource: WorkbenchSourceSummary = {
      ...verifiedCodexSource,
      modelId: "fresh-model-v2",
      billingSource: "custom_gateway",
      billingDisclosure: "计费源：最新自定义网关结算",
      revision: "rev-fresh-2",
    };
    const thirdSource: WorkbenchSourceSummary = {
      ...verifiedCodexSource,
      modelId: "rotated-model-v3",
      billingSource: "personal_api_key",
      billingDisclosure: "计费源：轮换后的个人 API Key 结算",
      revision: "rev-fresh-3",
    };
    ports.workbenchTask.getSource = vi
      .fn()
      .mockImplementationOnce(() => firstSourceGate.promise)
      .mockResolvedValueOnce(secondSource)
      .mockResolvedValueOnce(secondSource)
      .mockResolvedValueOnce(thirdSource);
    ports.workbenchTask.getDraft = vi.fn(async () => null);
    ports.workbenchTask.submitTask = vi
      .fn()
      .mockRejectedValueOnce("source_changed");

    renderGuide();
    // Trigger newer probe via window focus before slow initial probe finishes
    act(() => {
      window.dispatchEvent(new Event("focus"));
    });
    expect(await screen.findByText("已就绪")).toBeVisible();

    // Now let stale older probe resolve; it MUST NOT overwrite newer source
    await act(async () => {
      firstSourceGate.resolve(verifiedCodexSource);
    });

    const textarea = screen.getByRole("textbox", { name: /任务内容/ });
    await user.type(textarea, "测试过时探测与来源变更保护");
    await user.click(screen.getByRole("button", { name: "发送任务" }));
    const confirmRegion = await screen.findByRole("region", {
      name: "发送前确认",
    });
    expect(within(confirmRegion).getByText(/fresh-model-v2/)).toBeVisible();

    // Backend rejects with source_changed -> must re-probe and show updated model, keeping draft
    await user.click(
      within(confirmRegion).getByRole("button", { name: "确认发送" }),
    );
    expect(await screen.findByText(/模型或计费来源已变化/)).toBeVisible();
    expect(textarea).toHaveValue("测试过时探测与来源变更保护");
    expect(await screen.findByText(/轮换后的个人 API Key 结算/)).toBeVisible();
  });
});
