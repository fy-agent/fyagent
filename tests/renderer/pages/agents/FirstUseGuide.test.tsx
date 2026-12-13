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
import { createRef, StrictMode } from "react";
import { MemoryRouter, useLocation } from "react-router-dom";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  FirstUseGuide,
  type FirstUseClock,
  type FirstUseDraftSnapshot,
  type FirstUseDraftStoragePort,
  type FirstUseEnvironmentState,
  type FirstUseMetricEvent,
  type FirstUseMetricsSink,
  type FirstUseNetworkMonitor,
  type FirstUseTaskDeliveryPort,
  type SelectionRewriteHostProps,
} from "@/pages/agents/FirstUseGuide";
import { createIdleUpdaterSnapshot } from "@/shared/features/app-updater";
import UpdateSection from "@/shared/features/app-updater-ui/UpdateSection";
import { FeatureProvider, ProjectTaskScope } from "@/shared/features/provider";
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
import {
  contextApproval,
  contextView,
  inspectInput,
} from "@/shared/features/workbench-context";
import type {
  Review,
  Snapshot,
  WorkbenchReview,
  WorkbenchSourceSummary,
  WorkbenchTaskPort,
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
const DRAFT_REV_1 = "aaaa1111-1111-4111-8111-111111111111";
const DRAFT_REV_2 = "aaaa2222-2222-4222-8222-222222222222";
const DRAFT_REV_3 = "aaaa3333-3333-4333-8333-333333333333";
const PROJECT_SCOPE_A = "77777777-7777-4777-8777-777777777771";
const PROJECT_SCOPE_B = "77777777-7777-4777-8777-777777777772";
const RECOVERED_REQ_ID_A = "bbbb1111-1111-4111-8111-111111111111";
const RECOVERED_REQ_ID_B = "bbbb2222-2222-4222-8222-222222222222";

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

  it("opens personal methods only on request and leaves the project draft in place", async () => {
    const scope = "c0000000-a001-8000-a000-000000000001";
    ports.workbenchTask.forProject = () => ports.workbenchTask;
    ports.workbenchTask.getDraft = vi.fn(async () => ({
      draft: null,
      revision: null,
    }));
    ports.workbenchMethods.read = vi
      .fn()
      .mockRejectedValue(new Error("not available"));
    render(
      <MemoryRouter>
        <QueryClientProvider client={queryClient}>
          <FeatureProvider ports={ports}>
            <ProjectTaskScope scope={scope}>
              <FirstUseGuide entries={mockCatalogEntries} inWorkbench />
            </ProjectTaskScope>
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>,
    );
    const draft = await screen.findByPlaceholderText(/例如，把会议记录/);
    fireEvent.change(draft, { target: { value: "不要覆盖" } });
    expect(ports.workbenchMethods.read).not.toHaveBeenCalled();
    const open = screen.getByRole("button", { name: "工作方法与指令" });
    await waitFor(() => expect(open).toBeEnabled());
    fireEvent.click(open);
    await waitFor(() =>
      expect(ports.workbenchMethods.read).toHaveBeenCalledWith(scope),
    );
    expect(draft).toHaveValue("不要覆盖");
  });

  it("wires workbenchMemory into MethodsDialog with lazy read and keeps workbench draft untouched", async () => {
    const scope = "c0000000-a001-8000-a000-000000000002";
    const methodId = "c3333333-3333-4333-8333-33333333333c";
    const memoryId = "11111111-1111-4111-8111-111111111111";
    ports.workbenchTask.forProject = () => ports.workbenchTask;
    ports.workbenchTask.getDraft = vi.fn(async () => ({
      draft: null,
      revision: null,
    }));
    ports.workbenchMethods.read = vi.fn(async () => ({
      scope,
      items: [
        {
          id: methodId,
          currentRevision: 1,
          revisions: [
            {
              revision: 1,
              parentRevision: null,
              restoredFrom: null,
              createdAtMs: 1_760_000_000_000,
              content: {
                kind: "method" as const,
                title: "导入周报流程",
                inputs: ["日期"],
                steps: ["汇总 {{日期}} 数据"],
                checklist: ["核对结论"],
                contextRefs: [],
                capabilityLockRefs: [],
              },
              requiresRebind: true,
              verified: false,
              completedRuns: 0,
            },
          ],
        },
      ],
      reuse: {
        eligibleUsers: 0 as const,
        reusedUsers: 0 as const,
        rate: null,
        pauseTemplateExpansion: true,
      },
    }));
    ports.workbenchMemory.read = vi.fn(async () => ({
      scope,
      revision: "a0000000-0000-4000-8000-000000000001",
      captures: [],
      items: [
        {
          id: memoryId,
          version: 2,
          text: "周报统一使用北京时间并列出风险项",
          origin: "manual" as const,
          locator: "manual://secret-locator/not-visible",
          capturedAtMs: 1_760_000_000_000,
          confidence: "user_confirmed" as const,
          scope: "project" as const,
          allowedAgents: ["codex" as const],
          expiresAtMs: null,
          ruleKey: "周报规范",
          paused: false,
          expired: false,
        },
      ],
      cleanupPending: 0,
    }));

    const user = userEvent.setup();
    render(
      <MemoryRouter>
        <QueryClientProvider client={queryClient}>
          <FeatureProvider ports={ports}>
            <ProjectTaskScope scope={scope}>
              <FirstUseGuide entries={mockCatalogEntries} inWorkbench />
            </ProjectTaskScope>
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>,
    );

    const draft = await screen.findByPlaceholderText(/例如，把会议记录/);
    fireEvent.change(draft, { target: { value: "保留工作台草稿" } });
    const open = screen.getByRole("button", { name: "工作方法与指令" });
    await waitFor(() => expect(open).toBeEnabled());
    await user.click(open);

    await screen.findByRole("heading", { name: "导入周报流程" });
    // Opening MethodsDialog MUST NOT eagerly read workbenchMemory
    expect(ports.workbenchMemory.read).not.toHaveBeenCalled();

    await user.click(screen.getByRole("button", { name: "绑定本机资料" }));
    await waitFor(() =>
      expect(ports.workbenchMemory.read).toHaveBeenCalledWith(scope),
    );
    expect(
      await screen.findByText(/周报统一使用北京时间并列出风险项/),
    ).toBeVisible();
    expect(draft).toHaveValue("保留工作台草稿");
  });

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
    expect(within(drawer).getByText(/计费说明：/)).toBeVisible();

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

  it("AC-5D 回到首开正文时仅滚到最近边界，继续编辑时不重复滚动", async () => {
    renderGuide();
    await screen.findByText("未检测到已装软件");
    const draft = screen.getByRole("textbox", { name: /任务内容/ });
    const reveal = vi.fn();
    draft.scrollIntoView = reveal;
    draft.focus();
    fireEvent.change(draft, { target: { value: "本机任务" } });
    expect(reveal).toHaveBeenCalledExactlyOnceWith({
      block: "nearest",
      inline: "nearest",
    });
    expect(draft).toHaveFocus();
    expect(draft).toHaveValue("本机任务");
  });

  it.each(["键盘", "指针"])(
    "AC-5D 官方入口等待时防重入，只保留键盘激活的按钮焦点 · %s",
    async (mode) => {
      const gate = deferred<void>();
      vi.mocked(ports.settings.openExternal).mockReturnValue(gate.promise);
      renderGuide();
      const link = await screen.findByRole("button", {
        name: "Codex 官方下载",
      });
      link.focus();
      fireEvent.click(link, { detail: mode === "键盘" ? 0 : 1 });
      expect(link).toHaveAttribute("aria-busy", "true");
      if (mode === "键盘") {
        expect(link).toBeEnabled();
        expect(link).toHaveAttribute("aria-disabled", "true");
        expect(link).toHaveFocus();
      } else expect(link).toBeDisabled();
      fireEvent.click(link, { detail: 1 });
      expect(ports.settings.openExternal).toHaveBeenCalledTimes(1);
      await act(async () => gate.resolve());
      expect(link).toBeEnabled();
      expect(link).not.toHaveAttribute("aria-disabled");
      const receipt = await screen.findByText(/已完成官方引导/);
      if (mode === "键盘")
        expect(link.closest("article")).toContainElement(receipt);
    },
  );

  it.each(["键盘", "指针", "焦点已移开", "滚动位置已变"])(
    "AC-5D %s打开官方链接后，仅在键盘仍停留于入口时就近显示回执",
    async (mode) => {
      const gate = deferred<void>();
      vi.mocked(ports.settings.openExternal).mockReturnValue(gate.promise);
      renderGuide();
      const link = await screen.findByRole("button", {
        name: "Codex 官方下载",
      });
      const draft = screen.getByRole("textbox", { name: /任务内容/ });
      const card = link.closest("article")!;
      const previous = Object.getOwnPropertyDescriptor(
        HTMLElement.prototype,
        "scrollIntoView",
      );
      const reveal = vi.fn();
      Object.defineProperty(HTMLElement.prototype, "scrollIntoView", {
        configurable: true,
        value: reveal,
      });
      try {
        link.focus();
        fireEvent.click(link, { detail: mode === "指针" ? 1 : 0 });
        if (mode === "焦点已移开") draft.focus();
        if (mode === "滚动位置已变")
          vi.spyOn(link, "getBoundingClientRect").mockReturnValue({
            ...link.getBoundingClientRect(),
            top: 50,
          });
        reveal.mockClear();
        await act(async () => gate.resolve());
        const status = await screen.findByText(/已完成官方引导/);
        if (mode === "键盘") {
          expect(card).toContainElement(status);
          expect(reveal).toHaveBeenCalledExactlyOnceWith({
            block: "nearest",
            inline: "nearest",
          });
          expect(reveal.mock.contexts[0]).toBe(status);
          expect(link).toHaveFocus();
        } else {
          expect(reveal).not.toHaveBeenCalled();
          if (mode === "焦点已移开") expect(draft).toHaveFocus();
          if (mode === "指针") expect(card).not.toContainElement(status);
        }
        expect(ports.settings.openExternal).toHaveBeenCalledTimes(1);
      } finally {
        if (previous)
          Object.defineProperty(
            HTMLElement.prototype,
            "scrollIntoView",
            previous,
          );
        else Reflect.deleteProperty(HTMLElement.prototype, "scrollIntoView");
      }
    },
  );

  it("AC-5D 打开官方链接失败时不误报已完成，也不启动安装", async () => {
    const install = vi.spyOn(ports.agentInstallReadiness, "startAction");
    vi.mocked(ports.settings.openExternal).mockRejectedValueOnce(new Error());
    renderGuide();
    fireEvent.click(
      await screen.findByRole("button", { name: "Codex 官方下载" }),
    );
    expect(await screen.findByText("无法打开链接")).toBeVisible();
    expect(screen.queryByText(/已完成官方引导/)).toBeNull();
    expect(install).not.toHaveBeenCalled();
  });

  it.each(["官方链接", "复制命令"])(
    "AC-5D %s不重复执行，离开再回到页面不接收迟到回执",
    async (action) => {
      const gate = deferred<void>();
      userEvent.setup();
      const dispatch =
        action === "官方链接"
          ? vi.mocked(ports.settings.openExternal)
          : vi.spyOn(navigator.clipboard, "writeText");
      dispatch.mockReturnValue(gate.promise);
      const guide = (active: boolean) => (
        <MemoryRouter>
          <FeatureProvider ports={ports}>
            <PersistentSurface active={active}>
              <FirstUseGuide entries={mockCatalogEntries} />
            </PersistentSurface>
          </FeatureProvider>
        </MemoryRouter>
      );
      const view = render(guide(true));
      const trigger = await screen.findByRole("button", {
        name:
          action === "官方链接"
            ? "Codex 官方下载"
            : "复制 Claude Code 官方安装命令",
      });
      fireEvent.click(trigger);
      fireEvent.click(trigger);
      expect.soft(dispatch).toHaveBeenCalledTimes(1);
      expect.soft(screen.queryByText(/已完成官方引导/)).toBeNull();
      view.rerender(guide(false));
      view.rerender(guide(true));
      await screen.findByText("未检测到已装软件");
      await act(async () => gate.resolve());
      expect(screen.queryAllByText(/已完成官方引导|已复制命令/)).toHaveLength(
        0,
      );
    },
  );

  it("AC-5D 命令复制失败后允许主动再试，不误报或执行安装", async () => {
    const user = userEvent.setup();
    const copy = vi
      .spyOn(navigator.clipboard, "writeText")
      .mockRejectedValueOnce(new Error("private"))
      .mockResolvedValueOnce(undefined);
    const install = vi.spyOn(ports.agentInstallReadiness, "startAction");
    renderGuide();
    const button = await screen.findByRole("button", {
      name: "复制 Claude Code 官方安装命令",
    });
    await user.click(button);
    expect(await screen.findByText(/暂时无法自动复制/)).toBeVisible();
    expect(screen.queryByText(/已完成官方引导|private/)).toBeNull();
    await user.click(button);
    expect(await screen.findByText(/已完成官方引导/)).toBeVisible();
    expect(screen.queryByText(/暂时无法自动复制/)).toBeNull();
    expect(copy).toHaveBeenCalledTimes(2);
    expect(install).not.toHaveBeenCalled();
  });

  it("AC-5D 键盘打开官方目录链接，回到应用自动复扫，自身更新仍独立可用", async () => {
    const user = userEvent.setup();
    const idle = { ...createIdleUpdaterSnapshot(), requestRevision: 7 };
    const check = vi.fn(async () => ({
      ...idle,
      requestRevision: 8,
      hasChecked: true,
      status: "upToDate" as const,
    }));
    const install = vi.spyOn(ports.agentInstallReadiness, "startAction");
    const submit = vi.spyOn(ports.workbenchTask, "submitTask");
    ports.appUpdater = {
      ...ports.appUpdater,
      isSupported: true,
      subscribe: async () => () => undefined,
      getState: async () => idle,
      checkForUpdate: check,
      downloadUpdate: vi.fn(),
      applyUpdate: vi.fn(),
    };
    ports.workbenchTask.getSource = vi.fn(async () => null);
    render(
      <MemoryRouter>
        <FeatureProvider ports={ports}>
          <FirstUseGuide entries={mockCatalogEntries} />
          <UpdateSection dialogReturnRef={createRef()} />
        </FeatureProvider>
      </MemoryRouter>,
    );
    const reach = async (target: HTMLElement) => {
      for (let n = 0; n < 40 && document.activeElement !== target; n++)
        await user.tab();
      expect(target).toHaveFocus();
    };
    await screen.findByText("未检测到已装软件");
    const draft = screen.getByRole("textbox", { name: /任务内容/ });
    await reach(draft);
    await user.keyboard("保留原文");
    await reach(screen.getByRole("button", { name: "Codex 官方下载" }));
    vi.stubGlobal("PointerEvent", MouseEvent);
    try {
      await user.keyboard("{Enter}");
      expect(ports.settings.openExternal).toHaveBeenCalledExactlyOnceWith(
        mockCatalogEntries[0].officialLinks![0].url,
      );
      expect(await screen.findByText(/已完成官方引导/)).toBeVisible();
      fireEvent(window, new Event("blur"));
      vi.mocked(ports.agentInstallReadiness.get)
        .mockClear()
        .mockImplementation(async (id) =>
          makeReadiness(id, id === "codex" ? "installed" : "not_installed"),
        );
      vi.mocked(ports.workbenchTask.getSource).mockResolvedValue(
        verifiedCodexSource,
      );
      fireEvent(document, new Event("visibilitychange"));
      expect(await screen.findByText("已就绪")).toBeVisible();
      expect(ports.agentInstallReadiness.get).toHaveBeenCalledWith("codex");
      expect(draft).toHaveValue("保留原文");
      expect(check).not.toHaveBeenCalled();
      await reach(screen.getByRole("button", { name: "检查更新" }));
      await user.keyboard("{Enter}");
      expect(await screen.findByText("已是最新版本")).toBeVisible();
      expect(check).toHaveBeenCalledExactlyOnceWith({
        manual: true,
        requestRevision: 7,
      });
      expect(ports.appUpdater.downloadUpdate).not.toHaveBeenCalled();
      expect(ports.appUpdater.applyUpdate).not.toHaveBeenCalled();
      expect(install).not.toHaveBeenCalled();
      expect(submit).not.toHaveBeenCalled();
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("AC-5D 官方引导前保存多行草稿，离线重开后逐字恢复且不自动外发", async () => {
    let saved: FirstUseDraftSnapshot | null = null;
    const draftStorage: FirstUseDraftStoragePort = {
      loadDraft: async () => saved,
      saveDraft: async (next) => {
        saved = next;
      },
      clearDraft: vi.fn(),
    };
    const submit = vi.spyOn(ports.workbenchTask, "submitTask");
    const original = "  项目甲🙂\n第二段  ";
    const view = renderGuide({ draftStorage });
    await screen.findByText("未检测到已装软件");
    fireEvent.change(screen.getByRole("textbox", { name: /任务内容/ }), {
      target: { value: original },
    });
    fireEvent.click(screen.getByRole("button", { name: "保存本地草稿" }));
    await screen.findByText(/草稿已保存到本机/);
    view.unmount();
    renderGuide({
      draftStorage,
      networkMonitor: createControllableNetwork(false).monitor,
    });
    expect(await screen.findByText("离线模式")).toBeVisible();
    expect(screen.getByRole("textbox", { name: /任务内容/ })).toHaveValue(
      original,
    );
    expect(draftStorage.clearDraft).not.toHaveBeenCalled();
    expect(ports.settings.openExternal).not.toHaveBeenCalled();
    expect(submit).not.toHaveBeenCalled();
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
    ports.workbenchTask.getDraft = vi.fn(async () => ({
      draft: null,
      revision: null,
    }));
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
      interactiveAtMs: 20_000,
      environment: "ready",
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
    ports.workbenchTask.getDraft = vi.fn(async () => ({
      draft: null,
      revision: null,
    }));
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
    ports.workbenchTask.getDraft = vi.fn(async () => ({
      draft: null,
      revision: null,
    }));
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
    const acknowledgeReview = vi.fn<
      FeaturePorts["workbenchTask"]["acknowledgeReview"]
    >(async () => undefined);
    const recordMetric = vi.fn<FeaturePorts["workbenchTask"]["recordMetric"]>(
      async () => null,
    );
    ports.workbenchTask.submitTask = submitTask;
    ports.workbenchTask.acknowledgeReview = acknowledgeReview;
    ports.workbenchTask.recordMetric = recordMetric;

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
    await waitFor(() =>
      expect(acknowledgeReview).toHaveBeenCalledWith(firstId),
    );
    expect(recordMetric).not.toHaveBeenCalled();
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

  it("binds versioned draft save/clear revisions, verifies save/clear responses, and requires explicit confirmation before clearing", async () => {
    const user = userEvent.setup();
    let persisted: {
      draft: FirstUseDraftSnapshot | null;
      revision: string | null;
    } = {
      draft: {
        content: "上次加密保存的草稿",
        preferredAgentId: "codex",
        updatedAtMs: 1_000,
      },
      revision: DRAFT_REV_1,
    };
    let returnMismatchedSave = false;
    ports.workbenchTask.getSource = vi.fn(async () => verifiedCodexSource);
    ports.workbenchTask.getDraft = vi.fn(async () => persisted);
    ports.workbenchTask.saveDraft = vi.fn(async (req) => {
      if (req.expectedRevision !== persisted.revision) {
        throw "stale";
      }
      if (returnMismatchedSave) {
        return {
          draft: {
            content: "旧内容",
            preferredAgentId: "codex" as const,
            updatedAtMs: 999,
          },
          revision: DRAFT_REV_2,
        };
      }
      persisted = { draft: req.draft, revision: DRAFT_REV_2 };
      return { draft: req.draft, revision: DRAFT_REV_2 };
    });
    ports.workbenchTask.clearDraft = vi.fn(async (req) => {
      if (req.expectedRevision !== persisted.revision) {
        throw "stale";
      }
      persisted = { draft: null, revision: DRAFT_REV_3 };
      return { draft: null, revision: DRAFT_REV_3 };
    });

    renderGuide();
    const textarea = await screen.findByRole("textbox", { name: /任务内容/ });
    await waitFor(() => expect(textarea).toHaveValue("上次加密保存的草稿"));

    // Mismatched save response keeps edited text and shows safe error without advancing revision
    await user.type(textarea, "（新增）");
    returnMismatchedSave = true;
    await user.click(screen.getByRole("button", { name: "保存本地草稿" }));
    expect(await screen.findByText(/未能确认草稿已保存/)).toBeVisible();
    expect(textarea).toHaveValue("上次加密保存的草稿（新增）");

    // Versioned save succeeds and binds rev1 -> rev2
    returnMismatchedSave = false;
    await user.click(screen.getByRole("button", { name: "保存本地草稿" }));
    expect(await screen.findByText(/草稿已保存到本机/)).toBeVisible();
    expect(ports.workbenchTask.saveDraft).toHaveBeenLastCalledWith({
      expectedRevision: DRAFT_REV_1,
      draft: expect.objectContaining({
        content: "上次加密保存的草稿（新增）",
      }),
    });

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

    // Confirm clear binds rev2 and clears editor after confirmed null draft
    await user.click(screen.getByRole("button", { name: "清空草稿" }));
    const confirmDialog2 = await screen.findByRole("dialog", {
      name: "确认清空草稿",
    });
    await user.click(
      within(confirmDialog2).getByRole("button", { name: "确认清空" }),
    );
    await waitFor(() => expect(textarea).toHaveValue(""));
    expect(ports.workbenchTask.clearDraft).toHaveBeenCalledWith({
      expectedRevision: DRAFT_REV_2,
    });
  });

  it("blocks overwrite when initial draft read fails and recovers only via manual reload", async () => {
    const user = userEvent.setup();
    const getDraft = vi
      .fn<FeaturePorts["workbenchTask"]["getDraft"]>()
      .mockRejectedValueOnce("storage")
      .mockResolvedValueOnce({
        draft: {
          content: "本机已有原始草稿",
          preferredAgentId: "codex",
          updatedAtMs: 1_000,
        },
        revision: DRAFT_REV_1,
      });
    const saveDraft = vi.fn<FeaturePorts["workbenchTask"]["saveDraft"]>(
      async (req) => ({
        draft: req.draft,
        revision: DRAFT_REV_2,
      }),
    );
    const clearDraft = vi.fn<FeaturePorts["workbenchTask"]["clearDraft"]>(
      async () => ({ draft: null, revision: DRAFT_REV_3 }),
    );
    ports.workbenchTask.getSource = vi.fn(async () => verifiedCodexSource);
    ports.workbenchTask.getDraft = getDraft;
    ports.workbenchTask.saveDraft = saveDraft;
    ports.workbenchTask.clearDraft = clearDraft;

    renderGuide();

    expect(await screen.findByText(/暂时无法读取本机草稿/)).toBeVisible();
    const textarea = screen.getByRole("textbox", { name: /任务内容/ });
    await user.type(textarea, "读取失败后输入的内容");

    // Save and clear MUST remain disabled so unread original draft cannot be overwritten
    expect(screen.getByRole("button", { name: "保存本地草稿" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "清空草稿" })).toBeDisabled();
    expect(saveDraft).not.toHaveBeenCalled();
    expect(clearDraft).not.toHaveBeenCalled();

    // Manual reload recovers original draft and binds its revision
    await user.click(screen.getByRole("button", { name: "重新读取草稿" }));
    await waitFor(() => expect(textarea).toHaveValue("本机已有原始草稿"));
    expect(getDraft).toHaveBeenCalledTimes(2);

    await user.type(textarea, "（已核对补充）");
    await user.click(screen.getByRole("button", { name: "保存本地草稿" }));
    await waitFor(() => expect(saveDraft).toHaveBeenCalledTimes(1));
    expect(saveDraft).toHaveBeenCalledWith({
      expectedRevision: DRAFT_REV_1,
      draft: expect.objectContaining({
        content: "本机已有原始草稿（已核对补充）",
      }),
    });
  });

  it("pins clear confirmation to dialog-open revision, protects same-window newer writes from late clear, and keeps input + result on stale without auto-rewriting", async () => {
    const user = userEvent.setup();
    let stored: {
      draft: FirstUseDraftSnapshot | null;
      revision: string | null;
    } = {
      draft: {
        content: "初版草稿",
        preferredAgentId: "codex",
        updatedAtMs: 1_000,
      },
      revision: DRAFT_REV_1,
    };
    const getDraft = vi.fn<FeaturePorts["workbenchTask"]["getDraft"]>(
      async () => stored,
    );
    const saveDraft = vi.fn<FeaturePorts["workbenchTask"]["saveDraft"]>(
      async (req) => {
        if (req.expectedRevision !== stored.revision) {
          throw "stale";
        }
        stored = { draft: req.draft, revision: DRAFT_REV_2 };
        return { draft: req.draft, revision: DRAFT_REV_2 };
      },
    );
    const clearDraft = vi.fn<FeaturePorts["workbenchTask"]["clearDraft"]>(
      async (req) => {
        if (req.expectedRevision !== stored.revision) {
          throw "stale";
        }
        stored = { draft: null, revision: DRAFT_REV_3 };
        return { draft: null, revision: DRAFT_REV_3 };
      },
    );
    ports.workbenchTask.getSource = vi.fn(async () => verifiedCodexSource);
    ports.workbenchTask.getDraft = getDraft;
    ports.workbenchTask.saveDraft = saveDraft;
    ports.workbenchTask.clearDraft = clearDraft;
    ports.workbenchTask.submitTask = vi.fn(async () => ({
      status: "completed" as const,
      outputText: "已生成的真实结果不可丢失",
      modelUsed: "file-model",
      billingDisclosure: verifiedCodexSource.billingDisclosure,
      deliveredAtMs: 2_000,
    }));

    renderGuide();
    const textarea = await screen.findByRole("textbox", { name: /任务内容/ });
    await waitFor(() => expect(textarea).toHaveValue("初版草稿"));
    expect(getDraft).toHaveBeenCalledTimes(1);

    // Produce a real result so we verify stale rejections preserve BOTH input and original result
    await user.click(screen.getByRole("button", { name: "发送任务" }));
    const confirmSend = await screen.findByRole("region", {
      name: "发送前确认",
    });
    await user.click(
      within(confirmSend).getByRole("button", { name: "确认发送" }),
    );
    expect(await screen.findByText("已生成的真实结果不可丢失")).toBeVisible();

    // Open clear dialog at rev1
    await user.click(screen.getByRole("button", { name: "清空草稿" }));
    const clearDialog = await screen.findByRole("dialog", {
      name: "确认清空草稿",
    });

    // Simulate a newer write in the same window while the clear dialog is open
    stored = {
      draft: {
        content: "同窗新版写入草稿",
        preferredAgentId: "codex",
        updatedAtMs: 3_000,
      },
      revision: DRAFT_REV_2,
    };

    // Confirming the earlier dialog MUST send rev1 (NOT rev2), get stale, and never auto-refetch or retry
    await user.click(
      within(clearDialog).getByRole("button", { name: "确认清空" }),
    );
    await waitFor(() => expect(clearDraft).toHaveBeenCalledTimes(1));
    expect(clearDraft).toHaveBeenCalledWith({ expectedRevision: DRAFT_REV_1 });
    expect(getDraft).toHaveBeenCalledTimes(1);
    expect(stored.draft?.content).toBe("同窗新版写入草稿");
    expect(textarea).toHaveValue("初版草稿");
    expect(screen.getByText("已生成的真实结果不可丢失")).toBeVisible();
    expect(screen.getByRole("button", { name: "重新读取草稿" })).toBeVisible();

    // Attempting stale save also fails without auto-refetch/auto-retry, keeping input & result
    await user.type(textarea, "（本地追加）");
    await user.click(screen.getByRole("button", { name: "保存本地草稿" }));
    await waitFor(() => expect(saveDraft).toHaveBeenCalledTimes(1));
    expect(saveDraft).toHaveBeenCalledWith({
      expectedRevision: DRAFT_REV_1,
      draft: expect.objectContaining({ content: "初版草稿（本地追加）" }),
    });
    expect(getDraft).toHaveBeenCalledTimes(1);
    expect(textarea).toHaveValue("初版草稿（本地追加）");
    expect(screen.getByText("已生成的真实结果不可丢失")).toBeVisible();

    // Only manual reload fetches rev2 and displays the newer draft
    await user.click(screen.getByRole("button", { name: "重新读取草稿" }));
    await waitFor(() => expect(textarea).toHaveValue("同窗新版写入草稿"));
    expect(getDraft).toHaveBeenCalledTimes(2);
    expect(screen.getByText("已生成的真实结果不可丢失")).toBeVisible();
  });

  it("looks up local result by original requestId even after source change, keeps pending on null/error without re-submitting, and preserves original timing on confirm", async () => {
    const user = userEvent.setup();
    let nowMs = 20_000;
    const clock: FirstUseClock = { now: () => nowMs };
    let currentSource: WorkbenchSourceSummary | null = verifiedCodexSource;
    ports.workbenchTask.getSource = vi.fn(async () => currentSource);
    ports.workbenchTask.getDraft = vi.fn(async () => ({
      draft: null,
      revision: null,
    }));
    const submitTask = vi
      .fn<FeaturePorts["workbenchTask"]["submitTask"]>()
      .mockRejectedValueOnce("pending_verification");
    const lookupResult = vi
      .fn<FeaturePorts["workbenchTask"]["lookupResult"]>()
      .mockResolvedValueOnce(null)
      .mockRejectedValueOnce("storage")
      .mockResolvedValueOnce({
        status: "completed" as const,
        outputText: "从本机找回的原请求回复",
        modelUsed: "file-model",
        billingDisclosure: verifiedCodexSource.billingDisclosure,
        deliveredAtMs: 26_000,
      });
    const recordMetric = vi.fn<FeaturePorts["workbenchTask"]["recordMetric"]>(
      async () => null,
    );
    ports.workbenchTask.submitTask = submitTask;
    ports.workbenchTask.lookupResult = lookupResult;
    ports.workbenchTask.recordMetric = recordMetric;

    renderGuide({ clock });
    expect(await screen.findByText("已就绪")).toBeVisible();

    await user.type(
      screen.getByRole("textbox", { name: /任务内容/ }),
      "查询原请求结果测试",
    );
    await user.click(screen.getByRole("button", { name: "发送任务" }));
    const confirmSend = await screen.findByRole("region", {
      name: "发送前确认",
    });
    await user.click(
      within(confirmSend).getByRole("button", { name: "确认发送" }),
    );

    const originalRequestId = submitTask.mock.calls[0]![0].requestId;
    expect(
      await screen.findByText(new RegExp(originalRequestId)),
    ).toBeVisible();

    // Change / remove source after pending_verification; lookup must still query ONLY original requestId
    currentSource = null;
    act(() => {
      window.dispatchEvent(new Event("focus"));
    });
    await waitFor(() =>
      expect(ports.workbenchTask.getSource).toHaveBeenCalledTimes(3),
    );

    // 1. lookupResult returns null -> stay pending, NEVER treat as unsent, NEVER re-submit
    await user.click(screen.getByRole("button", { name: "查询本机结果" }));
    expect(await screen.findByText(/不代表上次请求未发出/)).toBeVisible();
    expect(lookupResult).toHaveBeenCalledWith(originalRequestId);
    expect(submitTask).toHaveBeenCalledTimes(1);
    expect(screen.getByRole("button", { name: "发送任务" })).toBeDisabled();
    expect(
      screen.getByRole("button", { name: "我已核对本次请求" }),
    ).toBeEnabled();

    // 2. lookupResult throws command error -> stay pending, NEVER re-submit
    await user.click(screen.getByRole("button", { name: "查询本机结果" }));
    expect(await screen.findByText(/暂时无法查询本机结果/)).toBeVisible();
    expect(submitTask).toHaveBeenCalledTimes(1);
    expect(screen.getByRole("button", { name: "发送任务" })).toBeDisabled();

    // 3. lookupResult finds completed result -> displays reply, still no metric until manual confirm
    await user.click(screen.getByRole("button", { name: "查询本机结果" }));
    expect(await screen.findByText("从本机找回的原请求回复")).toBeVisible();
    expect(submitTask).toHaveBeenCalledTimes(1);
    expect(recordMetric).not.toHaveBeenCalled();

    // 4. Manual confirmation records metric with ORIGINAL requestId & ORIGINAL interactiveAtMs
    nowMs = 35_000;
    await user.click(screen.getByRole("button", { name: "确认结果有效" }));
    await waitFor(() => expect(recordMetric).toHaveBeenCalledTimes(1));
    expect(recordMetric).toHaveBeenCalledWith({
      type: "real_task_confirmed",
      requestId: originalRequestId,
      environment: "ready",
      interactiveAtMs: 20_000,
      confirmedAtMs: 35_000,
    });
  });

  it("handles background late lookup reply and blocks auto-retry on unknown transport error", async () => {
    const user = userEvent.setup();
    let nowMs = 40_000;
    const clock: FirstUseClock = { now: () => nowMs };
    ports.workbenchTask.getSource = vi.fn(async () => verifiedCodexSource);
    ports.workbenchTask.getDraft = vi.fn(async () => ({
      draft: null,
      revision: null,
    }));
    const submitTask = vi
      .fn<FeaturePorts["workbenchTask"]["submitTask"]>()
      .mockRejectedValueOnce(new Error("IPC transport channel closed"));
    const lateLookupGate = deferred<{
      status: "completed";
      outputText: string;
      modelUsed: string;
      billingDisclosure: string;
      deliveredAtMs: number;
    } | null>();
    const lookupResult = vi.fn<FeaturePorts["workbenchTask"]["lookupResult"]>(
      () => lateLookupGate.promise,
    );
    const recordMetric = vi.fn<FeaturePorts["workbenchTask"]["recordMetric"]>(
      async () => null,
    );
    ports.workbenchTask.submitTask = submitTask;
    ports.workbenchTask.lookupResult = lookupResult;
    ports.workbenchTask.recordMetric = recordMetric;

    const view = (active: boolean) => (
      <MemoryRouter initialEntries={["/agents"]}>
        <QueryClientProvider client={queryClient}>
          <FeatureProvider ports={ports}>
            <PersistentSurface active={active}>
              <FirstUseGuide entries={mockCatalogEntries} clock={clock} />
            </PersistentSurface>
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>
    );

    const rendered = render(view(true));
    expect(await screen.findByText("已就绪")).toBeVisible();

    await user.type(
      screen.getByRole("textbox", { name: /任务内容/ }),
      "未知传输错误与退后台迟回包测试",
    );
    await user.click(screen.getByRole("button", { name: "发送任务" }));
    const confirmSend = await screen.findByRole("region", {
      name: "发送前确认",
    });
    await user.click(
      within(confirmSend).getByRole("button", { name: "确认发送" }),
    );

    // Unknown transport error MUST NOT auto-retry, MUST NOT leak raw error, and MUST enter pending verification
    const originalRequestId = submitTask.mock.calls[0]![0].requestId;
    expect(
      await screen.findByText(new RegExp(originalRequestId)),
    ).toBeVisible();
    expect(submitTask).toHaveBeenCalledTimes(1);
    expect(
      screen.queryByText(/IPC transport channel closed/),
    ).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "发送任务" })).toBeDisabled();

    // Start lookup, then switch page to background before response arrives
    await user.click(screen.getByRole("button", { name: "查询本机结果" }));
    expect(lookupResult).toHaveBeenCalledWith(originalRequestId);
    rendered.rerender(view(false));

    // Late response arrives while in background -> must be retained without recording metric
    await act(async () => {
      lateLookupGate.resolve({
        status: "completed",
        outputText: "退后台期间迟到的真实回复",
        modelUsed: "file-model",
        billingDisclosure: verifiedCodexSource.billingDisclosure,
        deliveredAtMs: 48_000,
      });
    });
    expect(recordMetric).not.toHaveBeenCalled();

    // Return to foreground -> late reply is visible and requires explicit confirmation
    rendered.rerender(view(true));
    expect(await screen.findByText("退后台期间迟到的真实回复")).toBeVisible();
    expect(recordMetric).not.toHaveBeenCalled();

    nowMs = 52_000;
    await user.click(screen.getByRole("button", { name: "确认结果有效" }));
    await waitFor(() => expect(recordMetric).toHaveBeenCalledTimes(1));
    expect(recordMetric).toHaveBeenCalledWith({
      type: "real_task_confirmed",
      requestId: originalRequestId,
      environment: "ready",
      interactiveAtMs: 40_000,
      confirmedAtMs: 52_000,
    });
  });

  it("retains late submitTask reply received while backgrounded without premature metric recording", async () => {
    const user = userEvent.setup();
    let nowMs = 60_000;
    const clock: FirstUseClock = { now: () => nowMs };
    ports.workbenchTask.getSource = vi.fn(async () => verifiedCodexSource);
    ports.workbenchTask.getDraft = vi.fn(async () => ({
      draft: null,
      revision: null,
    }));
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
    const recordMetric = vi.fn<FeaturePorts["workbenchTask"]["recordMetric"]>(
      async () => null,
    );
    ports.workbenchTask.submitTask = submitTask;
    ports.workbenchTask.recordMetric = recordMetric;

    const view = (active: boolean) => (
      <MemoryRouter initialEntries={["/agents"]}>
        <QueryClientProvider client={queryClient}>
          <FeatureProvider ports={ports}>
            <PersistentSurface active={active}>
              <FirstUseGuide entries={mockCatalogEntries} clock={clock} />
            </PersistentSurface>
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>
    );

    const rendered = render(view(true));
    expect(await screen.findByText("已就绪")).toBeVisible();

    await user.type(
      screen.getByRole("textbox", { name: /任务内容/ }),
      "退后台提交迟回包测试",
    );
    await user.click(screen.getByRole("button", { name: "发送任务" }));
    const confirmSend = await screen.findByRole("region", {
      name: "发送前确认",
    });
    await user.click(
      within(confirmSend).getByRole("button", { name: "确认发送" }),
    );
    const requestId = submitTask.mock.calls[0]![0].requestId;

    // Move to background while submitTask is still in flight
    rendered.rerender(view(false));

    // Late response resolves in background
    await act(async () => {
      submitGate.resolve({
        status: "completed",
        outputText: "退后台提交后迟到的回复",
        modelUsed: "file-model",
        billingDisclosure: verifiedCodexSource.billingDisclosure,
        deliveredAtMs: 68_000,
      });
    });
    expect(recordMetric).not.toHaveBeenCalled();

    // Return to foreground -> reply is preserved and requires explicit confirmation
    rendered.rerender(view(true));
    expect(await screen.findByText("退后台提交后迟到的回复")).toBeVisible();
    expect(recordMetric).not.toHaveBeenCalled();

    nowMs = 71_000;
    await user.click(screen.getByRole("button", { name: "确认结果有效" }));
    await waitFor(() => expect(recordMetric).toHaveBeenCalledTimes(1));
    expect(recordMetric).toHaveBeenCalledWith({
      type: "real_task_confirmed",
      requestId,
      environment: "ready",
      interactiveAtMs: 60_000,
      confirmedAtMs: 71_000,
    });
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
    ports.workbenchTask.getDraft = vi.fn(async () => ({
      draft: null,
      revision: null,
    }));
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
    ports.workbenchTask.getDraft = vi.fn(async () => ({
      draft: null,
      revision: null,
    }));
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

  interface ObservableWorkbenchTaskPort extends WorkbenchTaskPort {
    observeFirstUse?: (request: {
      environment: FirstUseEnvironmentState;
      interactiveAtMs: number;
    }) => Promise<null>;
  }

  function createProjectBoundTaskPort(
    scope: string,
    overrides: Partial<ObservableWorkbenchTaskPort> = {},
  ): ObservableWorkbenchTaskPort {
    const base = ports.workbenchTask.forProject(scope);
    return {
      ...base,
      getSource: vi.fn(async () => verifiedCodexSource),
      getDraft: vi.fn(async () => ({ draft: null, revision: null })),
      readReview: vi.fn(async () => null),
      acknowledgeReview: vi.fn(async () => undefined),
      lookupResult: vi.fn(async () => null),
      recordMetric: vi.fn(async () => null),
      submitTask: vi.fn(async () => ({
        status: "completed" as const,
        outputText: "项目绑定发送结果",
        modelUsed: "file-model",
        billingDisclosure: verifiedCodexSource.billingDisclosure,
        deliveredAtMs: 90_000,
      })),
      ...overrides,
    };
  }

  it("blocks sending before initial and hidden-resume readReview settle, requires manual retry on native read failure, and leaves browser preview clean", async () => {
    const user = userEvent.setup();
    const initialReviewGate = deferred<WorkbenchReview | null>();
    const resumeReviewGate = deferred<WorkbenchReview | null>();
    const readReview = vi
      .fn<WorkbenchTaskPort["readReview"]>()
      .mockImplementationOnce(() => initialReviewGate.promise)
      .mockRejectedValueOnce("storage")
      .mockResolvedValueOnce(null)
      .mockImplementationOnce(() => resumeReviewGate.promise);
    const submitTask = vi.fn<WorkbenchTaskPort["submitTask"]>();
    ports.workbenchTask = createProjectBoundTaskPort(PROJECT_SCOPE_A, {
      readReview,
      submitTask,
    });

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
      "等待复核读清后再发送",
    );

    // Must remain disabled before initial readReview settles
    expect(readReview).toHaveBeenCalledTimes(1);
    expect(screen.getByRole("button", { name: "发送任务" })).toBeDisabled();
    expect(submitTask).not.toHaveBeenCalled();

    // Fail initial readReview -> must stay blocked until manual retry (focus must NOT auto-clear)
    await act(async () => {
      initialReviewGate.reject(new Error("SQLITE_BUSY /private/secret.db"));
    });
    expect(await screen.findByText(/暂时无法核对上次任务状态/)).toBeVisible();
    expect(
      screen.queryByText(/SQLITE_BUSY|\/private\/secret/),
    ).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "发送任务" })).toBeDisabled();

    act(() => {
      window.dispatchEvent(new Event("focus"));
    });
    expect(readReview).toHaveBeenCalledTimes(1);
    expect(screen.getByRole("button", { name: "发送任务" })).toBeDisabled();

    // Manual retry fails once -> still blocked
    await user.click(screen.getByRole("button", { name: "重新检查任务状态" }));
    await waitFor(() => expect(readReview).toHaveBeenCalledTimes(2));
    expect(screen.getByRole("button", { name: "发送任务" })).toBeDisabled();

    // Second manual retry returns null -> now unlocked
    await user.click(screen.getByRole("button", { name: "重新检查任务状态" }));
    await waitFor(() => expect(readReview).toHaveBeenCalledTimes(3));
    expect(screen.getByRole("button", { name: "发送任务" })).toBeEnabled();

    // Hide & resume -> re-runs readReview and blocks send until settled
    rendered.rerender(view(false));
    rendered.rerender(view(true));
    await waitFor(() => expect(readReview).toHaveBeenCalledTimes(4));
    expect(screen.getByRole("button", { name: "发送任务" })).toBeDisabled();

    await act(async () => {
      resumeReviewGate.resolve(null);
    });
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "发送任务" })).toBeEnabled(),
    );

    // Pure browser preview (forProject without native overrides) stays clean with no scary error notice
    rendered.unmount();
    ports = createBrowserFeaturePorts();
    ports.workbenchTask = ports.workbenchTask.forProject(PROJECT_SCOPE_A);
    renderGuide();
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "发送任务" })).toBeDisabled(),
    );
    expect(
      screen.queryByText(/暂时无法核对上次任务状态/),
    ).not.toBeInTheDocument();
  });

  it("restores unknown pending review after restart, supports lookupResult, and requires verified acknowledgeReview before unlocking without counting real success", async () => {
    const user = userEvent.setup();
    let nowMs = 50_000;
    const clock: FirstUseClock = { now: () => nowMs };
    const recorded: FirstUseMetricEvent[] = [];
    const pendingReview: WorkbenchReview = {
      requestId: RECOVERED_REQ_ID_A,
      interactiveAtMs: 12_000,
      environment: "ready",
      agentId: "codex",
      modelLabel: "file-model",
      billingSource: "personal_api_key",
      billingDisclosure: verifiedCodexSource.billingDisclosure,
      completed: null,
    };
    const lookupResult = vi
      .fn<WorkbenchTaskPort["lookupResult"]>()
      .mockResolvedValueOnce(null);
    const acknowledgeReview = vi
      .fn<WorkbenchTaskPort["acknowledgeReview"]>()
      .mockRejectedValueOnce("storage")
      .mockResolvedValueOnce(undefined);
    const submitTask = vi.fn<WorkbenchTaskPort["submitTask"]>();
    const recordMetric = vi.fn<WorkbenchTaskPort["recordMetric"]>(
      async () => null,
    );

    ports.workbenchTask = createProjectBoundTaskPort(PROJECT_SCOPE_A, {
      readReview: vi.fn(async () => pendingReview),
      lookupResult,
      acknowledgeReview,
      submitTask,
      recordMetric,
    });

    const firstRender = renderGuide({
      clock,
      metricsSink: {
        record: (event) => {
          recorded.push(event);
        },
      },
    });

    expect(await screen.findByText("已就绪")).toBeVisible();
    expect(
      await screen.findByText(new RegExp(RECOVERED_REQ_ID_A)),
    ).toBeVisible();
    expect(submitTask).not.toHaveBeenCalled();

    await user.type(
      screen.getByRole("textbox", { name: /任务内容/ }),
      "重启后不可直接新号重发",
    );
    expect(screen.getByRole("button", { name: "发送任务" })).toBeDisabled();

    // lookupResult uses original requestId
    await user.click(screen.getByRole("button", { name: "查询本机结果" }));
    expect(lookupResult).toHaveBeenCalledWith(RECOVERED_REQ_ID_A);
    expect(await screen.findByText(/不代表上次请求未发出/)).toBeVisible();
    expect(submitTask).not.toHaveBeenCalled();

    // Failed acknowledgeReview MUST NOT unlock
    await user.click(screen.getByRole("button", { name: "我已核对本次请求" }));
    await waitFor(() =>
      expect(acknowledgeReview).toHaveBeenCalledWith(RECOVERED_REQ_ID_A),
    );
    expect(await screen.findByText(/暂时无法确认核对状态/)).toBeVisible();
    expect(screen.getByRole("button", { name: "发送任务" })).toBeDisabled();

    // Verified acknowledgeReview unlocks gate without counting real success
    await user.click(screen.getByRole("button", { name: "我已核对本次请求" }));
    await waitFor(() => expect(acknowledgeReview).toHaveBeenCalledTimes(2));
    expect(
      screen.queryByText(new RegExp(RECOVERED_REQ_ID_A)),
    ).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "发送任务" })).toBeEnabled();
    expect(recordMetric).not.toHaveBeenCalled();
    expect(recorded.some((event) => event.type === "real_task_confirmed")).toBe(
      false,
    );
    firstRender.unmount();

    // Restart where lookupResult DOES find the completed reply -> confirm MUST use original timing
    const lookupFound = vi
      .fn<WorkbenchTaskPort["lookupResult"]>()
      .mockResolvedValueOnce({
        status: "completed" as const,
        outputText: "重启后查回的原请求答复",
        modelUsed: "file-model",
        billingDisclosure: verifiedCodexSource.billingDisclosure,
        deliveredAtMs: 18_000,
      });
    const recordMetricAfterLookup = vi.fn<WorkbenchTaskPort["recordMetric"]>(
      async () => null,
    );
    ports.workbenchTask = createProjectBoundTaskPort(PROJECT_SCOPE_A, {
      readReview: vi.fn(async () => pendingReview),
      lookupResult: lookupFound,
      recordMetric: recordMetricAfterLookup,
    });

    renderGuide({ clock });
    expect(
      await screen.findByText(new RegExp(RECOVERED_REQ_ID_A)),
    ).toBeVisible();
    await user.click(screen.getByRole("button", { name: "查询本机结果" }));
    expect(await screen.findByText("重启后查回的原请求答复")).toBeVisible();
    expect(recordMetricAfterLookup).not.toHaveBeenCalled();

    nowMs = 62_000;
    await user.click(screen.getByRole("button", { name: "确认结果有效" }));
    await waitFor(() =>
      expect(recordMetricAfterLookup).toHaveBeenCalledWith({
        type: "real_task_confirmed",
        requestId: RECOVERED_REQ_ID_A,
        environment: "ready",
        interactiveAtMs: 12_000,
        confirmedAtMs: 62_000,
      }),
    );
  });

  it("restores completed-unconfirmed reply after restart and records confirmation metric with original timing and no sensitive text", async () => {
    const user = userEvent.setup();
    let nowMs = 80_000;
    const clock: FirstUseClock = { now: () => nowMs };
    const recorded: FirstUseMetricEvent[] = [];
    const completedReview: WorkbenchReview = {
      requestId: RECOVERED_REQ_ID_B,
      interactiveAtMs: 15_000,
      environment: "ready",
      agentId: "codex",
      modelLabel: "gateway-model",
      billingSource: "custom_gateway",
      billingDisclosure: "计费源：自定义网关结算",
      completed: {
        status: "completed",
        outputText: "重启前已落盘但未确认的机密回复正文",
        modelUsed: "gateway-model",
        billingDisclosure: "计费源：自定义网关结算",
        deliveredAtMs: 22_000,
      },
    };
    const submitTask = vi.fn<WorkbenchTaskPort["submitTask"]>();
    const lookupResult = vi.fn<WorkbenchTaskPort["lookupResult"]>();
    const recordMetric = vi.fn<WorkbenchTaskPort["recordMetric"]>(
      async () => null,
    );

    ports.workbenchTask = createProjectBoundTaskPort(PROJECT_SCOPE_A, {
      getSource: vi.fn(async () => null),
      readReview: vi.fn(async () => completedReview),
      submitTask,
      lookupResult,
      recordMetric,
    });

    renderGuide({
      clock,
      metricsSink: {
        record: (event) => {
          recorded.push(event);
        },
      },
    });

    expect(
      await screen.findByText("重启前已落盘但未确认的机密回复正文"),
    ).toBeVisible();
    expect(submitTask).not.toHaveBeenCalled();
    expect(lookupResult).not.toHaveBeenCalled();
    expect(recordMetric).not.toHaveBeenCalled();

    nowMs = 85_500;
    await user.click(screen.getByRole("button", { name: "确认结果有效" }));
    await waitFor(() => expect(recordMetric).toHaveBeenCalledTimes(1));
    expect(recordMetric).toHaveBeenCalledWith({
      type: "real_task_confirmed",
      requestId: RECOVERED_REQ_ID_B,
      environment: "ready",
      interactiveAtMs: 15_000,
      confirmedAtMs: 85_500,
    });
    expect(JSON.stringify(recordMetric.mock.calls)).not.toContain(
      "机密回复正文",
    );
    expect(JSON.stringify(recorded)).not.toContain("机密回复正文");
    expect(recorded).toContainEqual({
      type: "real_task_confirmed",
      kind: "real",
      environment: "ready",
      interactiveAtMs: 15_000,
      confirmedAtMs: 85_500,
      elapsedMs: 70_500,
      agentId: "codex",
      billingSource: "custom_gateway",
    });
  });

  it("re-checks readReview without resending when submitTask, acknowledgeReview, or recordMetric returns stale", async () => {
    const user = userEvent.setup();
    const otherWindowReview: WorkbenchReview = {
      requestId: RECOVERED_REQ_ID_A,
      interactiveAtMs: 30_000,
      environment: "ready",
      agentId: "codex",
      modelLabel: "file-model",
      billingSource: "personal_api_key",
      billingDisclosure: verifiedCodexSource.billingDisclosure,
      completed: null,
    };
    const updatedCompletedReview: WorkbenchReview = {
      ...otherWindowReview,
      completed: {
        status: "completed",
        outputText: "另一窗口已落盘的回复",
        modelUsed: "file-model",
        billingDisclosure: verifiedCodexSource.billingDisclosure,
        deliveredAtMs: 36_000,
      },
    };
    const readReview = vi
      .fn<WorkbenchTaskPort["readReview"]>()
      .mockResolvedValueOnce(null)
      .mockResolvedValueOnce(otherWindowReview)
      .mockResolvedValueOnce(updatedCompletedReview)
      .mockResolvedValueOnce(null);
    const submitTask = vi
      .fn<WorkbenchTaskPort["submitTask"]>()
      .mockRejectedValueOnce("stale");
    const acknowledgeReview = vi
      .fn<WorkbenchTaskPort["acknowledgeReview"]>()
      .mockRejectedValueOnce("stale");
    const recordMetric = vi
      .fn<WorkbenchTaskPort["recordMetric"]>()
      .mockRejectedValueOnce("stale");

    ports.workbenchTask = createProjectBoundTaskPort(PROJECT_SCOPE_A, {
      readReview,
      submitTask,
      acknowledgeReview,
      recordMetric,
    });

    renderGuide();
    expect(await screen.findByText("已就绪")).toBeVisible();
    await user.type(
      screen.getByRole("textbox", { name: /任务内容/ }),
      "触发 stale 重查",
    );

    // 1. submitTask returns stale -> MUST NOT resend with new requestId, MUST call readReview and restore otherWindowReview
    await user.click(screen.getByRole("button", { name: "发送任务" }));
    const confirmRegion = await screen.findByRole("region", {
      name: "发送前确认",
    });
    await user.click(
      within(confirmRegion).getByRole("button", { name: "确认发送" }),
    );
    expect(
      await screen.findByText(new RegExp(RECOVERED_REQ_ID_A)),
    ).toBeVisible();
    expect(submitTask).toHaveBeenCalledTimes(1);
    expect(readReview).toHaveBeenCalledTimes(2);
    expect(screen.getByRole("button", { name: "发送任务" })).toBeDisabled();

    // 2. acknowledgeReview returns stale -> MUST re-check readReview instead of blindly unlocking
    await user.click(screen.getByRole("button", { name: "我已核对本次请求" }));
    expect(await screen.findByText("另一窗口已落盘的回复")).toBeVisible();
    expect(readReview).toHaveBeenCalledTimes(3);

    // 3. recordMetric returns stale -> MUST NOT fake confirmed, MUST re-check readReview
    await user.click(screen.getByRole("button", { name: "确认结果有效" }));
    await waitFor(() => expect(readReview).toHaveBeenCalledTimes(4));
    expect(
      screen.queryByText(/已确认首件真实任务有效完成/),
    ).not.toBeInTheDocument();
  });

  it("prevents stale scope switches, late readReview replies, and in-flight submit/confirm races from overwriting newer state", async () => {
    const user = userEvent.setup();
    const slowReviewA = deferred<WorkbenchReview | null>();
    const fastReviewB = deferred<WorkbenchReview | null>();
    const portA = createProjectBoundTaskPort(PROJECT_SCOPE_A, {
      readReview: vi.fn(() => slowReviewA.promise),
    });
    const portB = createProjectBoundTaskPort(PROJECT_SCOPE_B, {
      readReview: vi.fn(() => fastReviewB.promise),
    });

    let currentPorts: FeaturePorts = { ...ports, workbenchTask: portA };
    const makeView = (active: boolean) => (
      <MemoryRouter initialEntries={["/agents"]}>
        <QueryClientProvider client={queryClient}>
          <FeatureProvider ports={currentPorts}>
            <PersistentSurface active={active}>
              <FirstUseGuide entries={mockCatalogEntries} />
            </PersistentSurface>
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>
    );

    const rendered = render(makeView(true));
    expect(await screen.findByText("已就绪")).toBeVisible();

    // Switch to scope B while scope A's readReview is still pending
    currentPorts = { ...ports, workbenchTask: portB };
    rendered.rerender(makeView(true));
    await act(async () => {
      fastReviewB.resolve(null);
    });
    await user.type(
      screen.getByRole("textbox", { name: /任务内容/ }),
      "项目 B 新草稿",
    );
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "发送任务" })).toBeEnabled(),
    );

    // Late readReview from scope A arrives with pending review -> MUST NOT overwrite scope B!
    await act(async () => {
      slowReviewA.resolve({
        requestId: RECOVERED_REQ_ID_A,
        interactiveAtMs: 1_000,
        environment: "ready",
        agentId: "codex",
        modelLabel: "file-model",
        billingSource: "personal_api_key",
        billingDisclosure: verifiedCodexSource.billingDisclosure,
        completed: null,
      });
    });
    expect(
      screen.queryByText(new RegExp(RECOVERED_REQ_ID_A)),
    ).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "发送任务" })).toBeEnabled();

    // Out-of-order readReview on same scope: slow #1 from resume must not overwrite faster #2
    const slowResume1 = deferred<WorkbenchReview | null>();
    const fastResume2 = deferred<WorkbenchReview | null>();
    const readReviewB = vi
      .fn<WorkbenchTaskPort["readReview"]>()
      .mockImplementationOnce(() => slowResume1.promise)
      .mockImplementationOnce(() => fastResume2.promise);
    portB.readReview = readReviewB;
    rendered.rerender(makeView(false));
    rendered.rerender(makeView(true));
    rendered.rerender(makeView(false));
    rendered.rerender(makeView(true));
    expect(readReviewB).toHaveBeenCalledTimes(2);
    await act(async () => {
      fastResume2.resolve(null);
    });
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "发送任务" })).toBeEnabled(),
    );
    await act(async () => {
      slowResume1.resolve({
        requestId: RECOVERED_REQ_ID_A,
        interactiveAtMs: 2_000,
        environment: "ready",
        agentId: "codex",
        modelLabel: "file-model",
        billingSource: "personal_api_key",
        billingDisclosure: verifiedCodexSource.billingDisclosure,
        completed: null,
      });
    });
    expect(
      screen.queryByText(new RegExp(RECOVERED_REQ_ID_A)),
    ).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "发送任务" })).toBeEnabled();

    // Late in-flight submitTask from scope B must not leak into scope C after scope switch
    const lateSubmitB = deferred<{
      status: "completed";
      outputText: string;
      modelUsed: string;
      billingDisclosure: string;
      deliveredAtMs: number;
    }>();
    portB.submitTask = vi.fn(() => lateSubmitB.promise);
    await user.click(screen.getByRole("button", { name: "发送任务" }));
    const confirmB = await screen.findByRole("region", { name: "发送前确认" });
    await user.click(
      within(confirmB).getByRole("button", { name: "确认发送" }),
    );
    expect(portB.submitTask).toHaveBeenCalledTimes(1);

    // Now test in-flight submit vs hidden-resume AND confirm vs submit race on scope C
    const confirmGate = deferred<null>();
    const submitGate = deferred<{
      status: "completed";
      outputText: string;
      modelUsed: string;
      billingDisclosure: string;
      deliveredAtMs: number;
    }>();
    const readReviewC = vi
      .fn<WorkbenchTaskPort["readReview"]>()
      .mockResolvedValueOnce({
        requestId: RECOVERED_REQ_ID_B,
        interactiveAtMs: 10_000,
        environment: "ready",
        agentId: "codex",
        modelLabel: "file-model",
        billingSource: "personal_api_key",
        billingDisclosure: verifiedCodexSource.billingDisclosure,
        completed: {
          status: "completed",
          outputText: "待确认的旧答复",
          modelUsed: "file-model",
          billingDisclosure: verifiedCodexSource.billingDisclosure,
          deliveredAtMs: 12_000,
        },
      })
      .mockResolvedValue(null);
    const portC = createProjectBoundTaskPort(
      "77777777-7777-4777-8777-777777777773",
      {
        readReview: readReviewC,
        recordMetric: vi.fn(() => confirmGate.promise),
        submitTask: vi.fn(() => submitGate.promise),
      },
    );
    currentPorts = { ...ports, workbenchTask: portC };
    rendered.rerender(makeView(true));
    expect(await screen.findByText("待确认的旧答复")).toBeVisible();

    // Resolve late submit from old scope B -> MUST NOT overwrite scope C's recovered result
    await act(async () => {
      lateSubmitB.resolve({
        status: "completed",
        outputText: "来自旧项目 B 的迟到回复",
        modelUsed: "file-model",
        billingDisclosure: verifiedCodexSource.billingDisclosure,
        deliveredAtMs: 55_000,
      });
    });
    expect(
      screen.queryByText("来自旧项目 B 的迟到回复"),
    ).not.toBeInTheDocument();
    expect(screen.getByText("待确认的旧答复")).toBeVisible();
    await user.type(
      screen.getByRole("textbox", { name: /任务内容/ }),
      "竞争测试正文",
    );

    // While confirming result is in flight, send button MUST be disabled
    await user.click(screen.getByRole("button", { name: "确认结果有效" }));
    expect(screen.getByRole("button", { name: "发送任务" })).toBeDisabled();
    await act(async () => {
      confirmGate.resolve(null);
    });
    expect(await screen.findByText(/已确认首件真实任务有效完成/)).toBeVisible();
    expect(screen.getByRole("button", { name: "发送任务" })).toBeEnabled();

    // Start submitTask -> while in flight, hide & return MUST NOT clobber in-flight submit
    await user.click(screen.getByRole("button", { name: "发送任务" }));
    const confirmRegion = await screen.findByRole("region", {
      name: "发送前确认",
    });
    await user.click(
      within(confirmRegion).getByRole("button", { name: "确认发送" }),
    );
    const callsBeforeHide = readReviewC.mock.calls.length;
    rendered.rerender(makeView(false));
    rendered.rerender(makeView(true));
    expect(readReviewC).toHaveBeenCalledTimes(callsBeforeHide);

    await act(async () => {
      submitGate.resolve({
        status: "completed",
        outputText: "提交中返回后的真实新回复",
        modelUsed: "file-model",
        billingDisclosure: verifiedCodexSource.billingDisclosure,
        deliveredAtMs: 99_000,
      });
    });
    expect(await screen.findByText("提交中返回后的真实新回复")).toBeVisible();
  });

  it("exposes draft-from-result ONLY in scoped workbench after native real result is confirmed, never for sample/unconfirmed/mock/switched scopes", async () => {
    const user = userEvent.setup();
    const recordMetric = vi
      .fn<WorkbenchTaskPort["recordMetric"]>()
      .mockRejectedValueOnce("storage")
      .mockResolvedValueOnce(null);
    const submitTask = vi.fn<WorkbenchTaskPort["submitTask"]>(async () => ({
      status: "completed" as const,
      outputText: "仅本机可见的真实任务输出正文 SECRET_BODY_DO_NOT_PASS",
      modelUsed: "file-model",
      billingDisclosure: verifiedCodexSource.billingDisclosure,
      deliveredAtMs: 90_000,
    }));

    const taskPortA = createProjectBoundTaskPort(PROJECT_SCOPE_A, {
      submitTask,
      recordMetric,
    });
    const taskPortB = createProjectBoundTaskPort(PROJECT_SCOPE_B);
    ports.workbenchTask.forProject = (scope: string) =>
      scope === PROJECT_SCOPE_A ? taskPortA : taskPortB;
    ports.workbenchContext.inspect = vi.fn(async (_scope, request) => ({
      digest: "a".repeat(64),
      agentId: "codex" as const,
      sourceRevision: request.sourceRevision,
      modelLabel: "file-model",
      billingDisclosure: verifiedCodexSource.billingDisclosure,
      estimatedTokens: 32,
      toolTokens: 0,
      conflicts: [],
      sensitive: false,
      redactedPrompt: null,
      blocked: false,
      memories: [],
    }));

    const emptyMethods = (scope: string) => ({
      scope,
      items: [],
      reuse: {
        eligibleUsers: 0 as const,
        reusedUsers: 0 as const,
        rate: null,
        pauseTemplateExpansion: true,
      },
    });
    const draftFromResult = vi.fn(async () => ({
      kind: "method" as const,
      title: "整理 {{日期}} 周报草稿",
      inputs: ["日期"],
      steps: ["汇总 {{日期}} 核心成果"],
      checklist: ["确认数据口径一致"],
      contextRefs: [],
      capabilityLockRefs: [],
    }));
    const updateMethods = vi.fn(
      async (scope: string, change: { id: string; content: unknown }) => ({
        scope,
        items: [
          {
            id: change.id,
            currentRevision: 1,
            revisions: [
              {
                revision: 1,
                parentRevision: null,
                restoredFrom: null,
                createdAtMs: 1_760_000_050_000,
                content: change.content as {
                  kind: "method";
                  title: string;
                  inputs: string[];
                  steps: string[];
                  checklist: string[];
                  contextRefs: string[];
                  capabilityLockRefs: string[];
                },
                requiresRebind: false,
                verified: false,
                completedRuns: 0,
              },
            ],
          },
        ],
        reuse: {
          eligibleUsers: 0 as const,
          reusedUsers: 0 as const,
          rate: null,
          pauseTemplateExpansion: true,
        },
      }),
    );
    ports.workbenchMethods = {
      ...ports.workbenchMethods,
      read: vi.fn(async (scope) => emptyMethods(scope)),
      update: updateMethods as typeof ports.workbenchMethods.update,
      draftFromResult,
    };

    const makeWorkbenchView = (scope: string) => (
      <MemoryRouter initialEntries={["/workbench"]}>
        <QueryClientProvider client={queryClient}>
          <FeatureProvider ports={ports}>
            <ProjectTaskScope scope={scope}>
              <FirstUseGuide entries={mockCatalogEntries} inWorkbench />
            </ProjectTaskScope>
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>
    );

    const rendered = render(makeWorkbenchView(PROJECT_SCOPE_A));
    expect(await screen.findByText("已就绪")).toBeVisible();

    // 1) Viewing sample demo MUST NOT expose draft-from-result button
    await user.click(screen.getByRole("button", { name: "查看示例演示" }));
    expect(screen.getByText("非敏感本地示例体验")).toBeVisible();
    await user.click(screen.getByRole("button", { name: "工作方法与指令" }));
    await screen.findByText("还没有保存的工作方法或指令");
    expect(
      screen.queryByRole("button", { name: "从刚确认的成果起草" }),
    ).toBeNull();
    expect(draftFromResult).not.toHaveBeenCalled();
    await user.keyboard("{Escape}");
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );

    // 2) Submit real native task -> unconfirmed result MUST NOT expose draft button
    const draftBox = screen.getByRole("textbox", { name: /任务内容/ });
    await user.type(draftBox, "整理本周交付清单 USER_RAW_DRAFT");
    await user.click(screen.getByRole("button", { name: "发送任务" }));
    const confirmRegion = await screen.findByRole("region", {
      name: "发送前确认",
    });
    const confirmSendBtn = within(confirmRegion).getByRole("button", {
      name: "确认发送",
    });
    await waitFor(() => expect(confirmSendBtn).toBeEnabled());
    await user.click(confirmSendBtn);
    expect(
      await screen.findByDisplayValue(/SECRET_BODY_DO_NOT_PASS/),
    ).toBeVisible();

    const submittedRequestId = submitTask.mock.calls[0]![0].requestId;
    expect(submittedRequestId).toMatch(UUID_REGEX);

    await user.click(screen.getByRole("button", { name: "工作方法与指令" }));
    await screen.findByText("还没有保存的工作方法或指令");
    expect(
      screen.queryByRole("button", { name: "从刚确认的成果起草" }),
    ).toBeNull();
    await user.keyboard("{Escape}");
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );

    // 3) Failed confirmation MUST NOT expose draft button
    await user.click(screen.getByRole("button", { name: "确认结果有效" }));
    expect(await screen.findByText(/暂时无法记录本次确认结果/)).toBeVisible();
    await user.click(screen.getByRole("button", { name: "工作方法与指令" }));
    await screen.findByText("还没有保存的工作方法或指令");
    expect(
      screen.queryByRole("button", { name: "从刚确认的成果起草" }),
    ).toBeNull();
    await user.keyboard("{Escape}");
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );

    // 4) Successful confirmation -> lazy before click, passes ONLY (scope, requestId), saves new method without touching workbench draft
    const readsBeforeConfirm = vi.mocked(ports.workbenchMethods.read).mock.calls
      .length;
    await user.click(screen.getByRole("button", { name: "确认结果有效" }));
    expect(await screen.findByText(/已确认首件真实任务有效完成/)).toBeVisible();
    expect(ports.workbenchMethods.read).toHaveBeenCalledTimes(
      readsBeforeConfirm,
    );
    expect(draftFromResult).not.toHaveBeenCalled();

    await user.click(screen.getByRole("button", { name: "工作方法与指令" }));
    const draftFromResultBtn = await screen.findByRole("button", {
      name: "从刚确认的成果起草",
    });
    expect(draftFromResult).not.toHaveBeenCalled();

    await user.click(draftFromResultBtn);
    expect(draftFromResult).toHaveBeenCalledTimes(1);
    expect(draftFromResult).toHaveBeenCalledWith(
      PROJECT_SCOPE_A,
      submittedRequestId,
    );
    // Ensure only scope & requestId crossed the boundary (never raw draft, output, or account info)
    expect(draftFromResult.mock.calls[0]).toHaveLength(2);
    expect(updateMethods).not.toHaveBeenCalled();

    expect(await screen.findByLabelText("标题")).toHaveValue(
      "整理 {{日期}} 周报草稿",
    );
    await user.click(screen.getByRole("button", { name: "保存新版本" }));
    expect(updateMethods).toHaveBeenCalledTimes(1);
    expect(
      await screen.findByRole("heading", { name: "整理 {{日期}} 周报草稿" }),
    ).toBeVisible();
    await user.keyboard("{Escape}");
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );
    expect(draftBox).toHaveValue("整理本周交付清单 USER_RAW_DRAFT");

    // 5) Switching project scope immediately invalidates previous project's active confirmed result
    rendered.rerender(makeWorkbenchView(PROJECT_SCOPE_B));
    const openInB = await screen.findByRole("button", {
      name: "工作方法与指令",
    });
    await waitFor(() => expect(openInB).toBeEnabled());
    await user.click(openInB);
    await screen.findByText("还没有保存的工作方法或指令");
    expect(
      screen.queryByRole("button", { name: "从刚确认的成果起草" }),
    ).toBeNull();
    await user.keyboard("{Escape}");
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );

    // 6) In Project B, confirming a task exposes the button, then a newer pending_verification invalidates it even after acknowledge
    const draftBoxB = screen.getByRole("textbox", { name: /任务内容/ });
    await user.type(draftBoxB, "项目B任务正文");
    await user.click(screen.getByRole("button", { name: "发送任务" }));
    const confirmRegionB1 = await screen.findByRole("region", {
      name: "发送前确认",
    });
    const confirmSendBtnB1 = within(confirmRegionB1).getByRole("button", {
      name: "确认发送",
    });
    await waitFor(() => expect(confirmSendBtnB1).toBeEnabled());
    await user.click(confirmSendBtnB1);
    expect(await screen.findByDisplayValue("项目绑定发送结果")).toBeVisible();
    await user.click(screen.getByRole("button", { name: "确认结果有效" }));
    expect(await screen.findByText(/已确认首件真实任务有效完成/)).toBeVisible();

    await user.click(screen.getByRole("button", { name: "工作方法与指令" }));
    expect(
      await screen.findByRole("button", { name: "从刚确认的成果起草" }),
    ).toBeVisible();
    await user.keyboard("{Escape}");
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );

    vi.mocked(taskPortB.submitTask).mockRejectedValueOnce(
      "pending_verification",
    );
    await user.click(screen.getByRole("button", { name: "发送任务" }));
    const confirmRegionB2 = await screen.findByRole("region", {
      name: "发送前确认",
    });
    const confirmSendBtnB2 = within(confirmRegionB2).getByRole("button", {
      name: "确认发送",
    });
    await waitFor(() => expect(confirmSendBtnB2).toBeEnabled());
    await user.click(confirmSendBtnB2);
    await user.click(
      await screen.findByRole("button", { name: "我已核对本次请求" }),
    );
    await waitFor(() =>
      expect(
        screen.queryByRole("button", { name: "我已核对本次请求" }),
      ).not.toBeInTheDocument(),
    );
    await user.click(screen.getByRole("button", { name: "工作方法与指令" }));
    await screen.findByText("还没有保存的工作方法或指令");
    expect(
      screen.queryByRole("button", { name: "从刚确认的成果起草" }),
    ).toBeNull();
  });

  it("never exposes workbench methods or draft-from-result for temporary mock taskDelivery or non-workbench guide", async () => {
    const user = userEvent.setup();
    const mockDelivery: FirstUseTaskDeliveryPort = {
      submitTask: vi.fn(async () => ({
        status: "completed" as const,
        outputText: "模拟任务输出",
        modelUsed: "file-model",
        billingDisclosure: verifiedCodexSource.billingDisclosure,
        deliveredAtMs: 90_000,
      })),
    };
    ports.workbenchTask.forProject = () => ports.workbenchTask;
    ports.workbenchTask.getSource = vi.fn(async () => verifiedCodexSource);
    ports.workbenchTask.getDraft = vi.fn(async () => ({
      draft: null,
      revision: null,
    }));

    render(
      <MemoryRouter initialEntries={["/workbench"]}>
        <QueryClientProvider client={queryClient}>
          <FeatureProvider ports={ports}>
            <ProjectTaskScope scope={PROJECT_SCOPE_A}>
              <FirstUseGuide
                entries={mockCatalogEntries}
                inWorkbench
                taskDelivery={mockDelivery}
              />
            </ProjectTaskScope>
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>,
    );

    expect(await screen.findByText("已就绪")).toBeVisible();
    await user.type(
      screen.getByRole("textbox", { name: /任务内容/ }),
      "临时模拟任务",
    );
    await user.click(screen.getByRole("button", { name: "发送任务" }));
    const confirmRegion = await screen.findByRole("region", {
      name: "发送前确认",
    });
    await user.click(
      within(confirmRegion).getByRole("button", { name: "确认发送" }),
    );
    expect(await screen.findByDisplayValue("模拟任务输出")).toBeVisible();
    await user.click(screen.getByRole("button", { name: "确认结果有效" }));
    expect(await screen.findByText(/已确认首件真实任务有效完成/)).toBeVisible();
    expect(screen.queryByRole("button", { name: "工作方法与指令" })).toBeNull();
    expect(
      screen.queryByRole("button", { name: "从刚确认的成果起草" }),
    ).toBeNull();
  });

  it("inspects TaskToolPicker toolIds, re-checks digest, and submits once without raw description or schema", async () => {
    const user = userEvent.setup();
    const docsId = "11111111-1111-4111-8111-111111111111";
    const diffId = "22222222-2222-4222-8222-222222222222";
    const [initialDigest, selectedDigest] = ["1".repeat(64), "2".repeat(64)];
    const expiresAt = Date.now() + 3_600_000;
    const docsSchema =
      '{"name":"search_docs","description":"RAW_DESC_NO_ECHO","inputSchema":{"type":"object","properties":{"RAW_KEY_NO_ECHO":{"type":"string"}}}}';
    const catalog = [
      [docsId, "docs-mcp", "search_docs", 45, docsSchema],
      [diffId, "git-mcp", "read_diff", 30, '{"name":"read_diff"}'],
    ] as const;

    const inspect = vi.fn<FeaturePorts["workbenchContext"]["inspect"]>(
      async (_scope, req) => {
        const picked = new Set(req.toolIds ?? []);
        let toolTokens = 0;
        const availableTools = catalog.map(([id, srv, name, tok, sc]) => {
          const selected = picked.has(id);
          if (selected) toolTokens += tok;
          return {
            id,
            serverId: srv,
            toolName: name,
            estimatedTokens: tok,
            expiresAt,
            selected,
            schema: selected ? sc : null,
          };
        });
        const digest =
          picked.size === 0
            ? initialDigest
            : picked.size === 1 && picked.has(docsId)
              ? selectedDigest
              : "3".repeat(64);
        return contextView.parse({
          digest,
          agentId: "codex" as const,
          sourceRevision: req.sourceRevision,
          modelLabel: "file-model",
          billingDisclosure: verifiedCodexSource.billingDisclosure,
          estimatedTokens: 32 + toolTokens,
          toolTokens,
          conflicts: [],
          sensitive: false,
          redactedPrompt: null,
          blocked: false,
          memories: [],
          availableTools,
        });
      },
    );
    const taskPort = createProjectBoundTaskPort(PROJECT_SCOPE_A);
    const submitTask = vi.mocked(taskPort.submitTask);
    ports.workbenchTask.forProject = () => taskPort;
    ports.workbenchContext.inspect = inspect;

    render(
      <MemoryRouter initialEntries={["/workbench"]}>
        <QueryClientProvider client={queryClient}>
          <FeatureProvider ports={ports}>
            <ProjectTaskScope scope={PROJECT_SCOPE_A}>
              <FirstUseGuide entries={mockCatalogEntries} inWorkbench />
            </ProjectTaskScope>
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>,
    );

    expect(await screen.findByText("已就绪")).toBeVisible();
    const input = screen.getByRole("textbox", { name: /任务内容/ });
    await user.type(input, "请整理本周交付风险");
    await user.click(screen.getByRole("button", { name: "发送任务" }));

    const confirm = within(
      await screen.findByRole("region", { name: "发送前确认" }),
    );
    const picker = await confirm.findByRole("group", {
      name: "本次附带的 MCP 工具说明",
    });
    expect(confirm.getByText(/本次不附带工具说明/)).toBeVisible();
    expect(inspect.mock.calls[0]?.[1].toolIds ?? []).toEqual([]);
    expect(submitTask).not.toHaveBeenCalled();

    const docsName = /docs-mcp · search_docs/;
    const diffName = /git-mcp · read_diff/;
    const choice = { excludedIds: [], preferProject: [], toolIds: [docsId] };
    await user.click(within(picker).getByRole("checkbox", { name: docsName }));
    expect(await confirm.findByText(/工具说明约 45 个 Token/)).toBeVisible();
    expect(confirm.getByRole("checkbox", { name: docsName })).toBeChecked();
    expect(confirm.getByRole("checkbox", { name: diffName })).not.toBeChecked();
    expect(
      confirm.getByText("查看实际发送的说明（docs-mcp · search_docs）"),
    ).toBeVisible();
    expect(inspect).toHaveBeenLastCalledWith(
      PROJECT_SCOPE_A,
      expect.objectContaining(choice),
    );
    expect(submitTask).not.toHaveBeenCalled();

    const confirmSend = confirm.getByRole("button", { name: "确认发送" });
    await waitFor(() => expect(confirmSend).toBeEnabled());
    await user.click(confirmSend);

    expect(await screen.findByDisplayValue("项目绑定发送结果")).toBeVisible();
    expect(submitTask).toHaveBeenCalledTimes(1);
    const submitted = submitTask.mock.calls[0]![0];
    expect(submitted).toMatchObject({
      requestId: expect.stringMatching(UUID_REGEX),
      promptText: "请整理本周交付风险",
      sourceRevision: verifiedCodexSource.revision,
      explicitUserDispatch: true,
      context: { digest: selectedDigest, ...choice },
    });
    expect(submitted.context?.digest).not.toBe(initialDigest);
    expect(contextApproval.parse(submitted.context)).toEqual(submitted.context);
    for (const [, req] of inspect.mock.calls) inspectInput.parse(req);
    const sent = JSON.stringify([inspect.mock.calls, submitTask.mock.calls]);
    expect(sent).not.toMatch(
      /RAW_DESC_NO_ECHO|RAW_KEY_NO_ECHO|description|schema|availableTools|search_docs|docs-mcp/i,
    );
  });

  it.each([
    ["ready", "已就绪", true],
    ["missing_account", "缺账号/模型", true],
    ["not_installed", "未检测到已装软件", true],
    ["offline", "离线模式", false],
  ] as const)(
    "AC-5E observes real first-use intent on first non-whitespace input in %s environment without completion, prompt text, or extra keys",
    async (expectedEnv, badgeLabel, online) => {
      const user = userEvent.setup();
      let nowMs = 10_000;
      const clock: FirstUseClock = { now: () => nowMs };
      const network = createControllableNetwork(online);
      const observeFirstUse = vi.fn<
        NonNullable<ObservableWorkbenchTaskPort["observeFirstUse"]>
      >(async () => null);

      ports.agentInstallReadiness.get = vi.fn(async (agentId) => {
        if (expectedEnv === "not_installed") {
          return makeReadiness(agentId, "not_installed");
        }
        return agentId === "codex"
          ? makeReadiness("codex", "installed")
          : makeReadiness(agentId, "not_installed");
      });
      ports.providers.getSummary = vi.fn(async (app) => ({
        currentId: "",
        providers: {},
        writeTargets: [],
        live:
          expectedEnv === "ready" && app === "codex"
            ? configuredLive
            : missingLive(app),
      }));

      const boundPort = createProjectBoundTaskPort(PROJECT_SCOPE_A, {
        getSource: vi.fn(async () =>
          expectedEnv === "ready" ? verifiedCodexSource : null,
        ),
        observeFirstUse,
      });
      ports.workbenchTask.forProject = () => boundPort;

      render(
        <MemoryRouter initialEntries={["/workbench"]}>
          <QueryClientProvider client={queryClient}>
            <FeatureProvider ports={ports}>
              <ProjectTaskScope scope={PROJECT_SCOPE_A}>
                <FirstUseGuide
                  entries={mockCatalogEntries}
                  inWorkbench
                  clock={clock}
                  networkMonitor={network.monitor}
                />
              </ProjectTaskScope>
            </FeatureProvider>
          </QueryClientProvider>
        </MemoryRouter>,
      );

      expect(await screen.findByText(badgeLabel)).toBeVisible();
      // Auto-mount & idle probe settle MUST NOT trigger observeFirstUse
      expect(observeFirstUse).not.toHaveBeenCalled();

      const textarea = screen.getByRole("textbox", { name: /任务内容/ });
      nowMs = 14_000;
      // Whitespace-only input MUST NOT trigger observeFirstUse
      await user.type(textarea, "   \n  ");
      expect(observeFirstUse).not.toHaveBeenCalled();

      nowMs = 18_500;
      await user.type(textarea, "机密任务正文 SECRET_OBSERVE_BODY");
      await waitFor(() => expect(observeFirstUse).toHaveBeenCalledTimes(1));

      const payload = observeFirstUse.mock.calls[0]![0];
      expect(payload).toEqual({
        environment: expectedEnv,
        interactiveAtMs: 10_000,
      });
      expect(Object.keys(payload).sort()).toEqual([
        "environment",
        "interactiveAtMs",
      ]);
      expect(JSON.stringify(observeFirstUse.mock.calls)).not.toContain(
        "SECRET_OBSERVE_BODY",
      );

      // Subsequent edits in the same session are deduplicated
      nowMs = 22_000;
      await user.type(textarea, " 继续补充");
      expect(observeFirstUse).toHaveBeenCalledTimes(1);
    },
  );

  it("AC-5E preserves initial missing_account/not_installed probe environment even after rescan becomes ready", async () => {
    const user = userEvent.setup();
    let nowMs = 30_000;
    const clock: FirstUseClock = { now: () => nowMs };
    let stage: "missing_account" | "ready" = "missing_account";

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
        stage === "ready" && app === "codex"
          ? configuredLive
          : missingLive(app),
    }));

    const observeFirstUse = vi.fn<
      NonNullable<ObservableWorkbenchTaskPort["observeFirstUse"]>
    >(async () => null);
    const boundPort = createProjectBoundTaskPort(PROJECT_SCOPE_A, {
      getSource: vi.fn(async () =>
        stage === "ready" ? verifiedCodexSource : null,
      ),
      observeFirstUse,
    });
    ports.workbenchTask.forProject = () => boundPort;

    const makeView = (active: boolean) => (
      <MemoryRouter initialEntries={["/workbench"]}>
        <QueryClientProvider client={queryClient}>
          <FeatureProvider ports={ports}>
            <PersistentSurface active={active}>
              <ProjectTaskScope scope={PROJECT_SCOPE_A}>
                <FirstUseGuide
                  entries={mockCatalogEntries}
                  inWorkbench
                  clock={clock}
                />
              </ProjectTaskScope>
            </PersistentSurface>
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>
    );

    const rendered = render(makeView(true));
    expect(await screen.findByText("缺账号/模型")).toBeVisible();
    expect(observeFirstUse).not.toHaveBeenCalled();

    // User leaves to configure model (surface hidden), finishes setup, returns -> rescan becomes ready
    rendered.rerender(makeView(false));
    stage = "ready";
    nowMs = 45_000;
    rendered.rerender(makeView(true));
    expect(await screen.findByText("已就绪")).toBeVisible();
    expect(observeFirstUse).not.toHaveBeenCalled();

    // First real input AFTER rescan -> MUST still report initial "missing_account" & original interactiveAtMs
    nowMs = 52_000;
    await user.type(
      screen.getByRole("textbox", { name: /任务内容/ }),
      "接通后的首条任务",
    );
    await waitFor(() => expect(observeFirstUse).toHaveBeenCalledTimes(1));
    expect(observeFirstUse).toHaveBeenCalledWith({
      environment: "missing_account",
      interactiveAtMs: 30_000,
    });
  });

  it("AC-5E waits for initial probe when typing during probing and never substitutes probing or unconfirmed", async () => {
    const user = userEvent.setup();
    let nowMs = 5_000;
    const clock: FirstUseClock = { now: () => nowMs };
    const probeGate = deferred<AgentInstallReadiness>();
    let failFirstProbe = false;

    ports.agentInstallReadiness.get = vi.fn((agentId) => {
      if (failFirstProbe) {
        return Promise.reject(new Error("probe temporary failure"));
      }
      if (agentId === "codex") {
        return probeGate.promise;
      }
      return Promise.resolve(makeReadiness(agentId, "not_installed"));
    });

    const observeFirstUse = vi.fn<
      NonNullable<ObservableWorkbenchTaskPort["observeFirstUse"]>
    >(async () => null);
    const boundPort = createProjectBoundTaskPort(PROJECT_SCOPE_A, {
      getSource: vi.fn(async () => null),
      observeFirstUse,
    });
    ports.workbenchTask.forProject = () => boundPort;

    const firstRender = render(
      <MemoryRouter initialEntries={["/workbench"]}>
        <QueryClientProvider client={queryClient}>
          <FeatureProvider ports={ports}>
            <ProjectTaskScope scope={PROJECT_SCOPE_A}>
              <FirstUseGuide
                entries={mockCatalogEntries}
                inWorkbench
                clock={clock}
              />
            </ProjectTaskScope>
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>,
    );

    expect(screen.getByText("探测中")).toBeVisible();
    nowMs = 5_800;
    await user.type(
      screen.getByRole("textbox", { name: /任务内容/ }),
      "探测未完先写的任务",
    );
    // Must wait for probe settlement; never submit "probing"
    expect(observeFirstUse).not.toHaveBeenCalled();

    nowMs = 6_400;
    await act(async () => {
      probeGate.resolve(makeReadiness("codex", "not_installed"));
    });
    expect(await screen.findByText("未检测到已装软件")).toBeVisible();
    await waitFor(() => expect(observeFirstUse).toHaveBeenCalledTimes(1));
    expect(observeFirstUse).toHaveBeenCalledWith({
      environment: "not_installed",
      interactiveAtMs: 5_000,
    });
    firstRender.unmount();

    // Unconfirmed probe MUST NOT trigger observeFirstUse until a subsequent confirmed probe settles
    failFirstProbe = true;
    nowMs = 20_000;
    const observeUnconfirmed = vi.fn<
      NonNullable<ObservableWorkbenchTaskPort["observeFirstUse"]>
    >(async () => null);
    const unconfirmedPort = createProjectBoundTaskPort(PROJECT_SCOPE_B, {
      getSource: vi.fn(async () => null),
      observeFirstUse: observeUnconfirmed,
    });
    ports.workbenchTask.forProject = () => unconfirmedPort;

    render(
      <MemoryRouter initialEntries={["/workbench"]}>
        <QueryClientProvider client={queryClient}>
          <FeatureProvider ports={ports}>
            <ProjectTaskScope scope={PROJECT_SCOPE_B}>
              <FirstUseGuide
                entries={mockCatalogEntries}
                inWorkbench
                clock={clock}
              />
            </ProjectTaskScope>
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>,
    );

    expect(await screen.findByText("状态待确认")).toBeVisible();
    nowMs = 21_500;
    await user.type(
      screen.getByRole("textbox", { name: /任务内容/ }),
      "待确认状态输入的正文",
    );
    expect(observeUnconfirmed).not.toHaveBeenCalled();

    // Rescan now succeeds with missing_account -> records first confirmed environment
    failFirstProbe = false;
    ports.agentInstallReadiness.get = vi.fn(async (agentId) =>
      agentId === "codex"
        ? makeReadiness("codex", "installed")
        : makeReadiness(agentId, "not_installed"),
    );
    nowMs = 25_000;
    await user.click(screen.getByRole("button", { name: "重新探测" }));
    expect(await screen.findByText("缺账号/模型")).toBeVisible();
    await waitFor(() => expect(observeUnconfirmed).toHaveBeenCalledTimes(1));
    expect(observeUnconfirmed).toHaveBeenCalledWith({
      environment: "missing_account",
      interactiveAtMs: 20_000,
    });
  });

  it("AC-5E ignores sample demos, restored drafts, revisit, injected taskDelivery, and unbound scope, but observes explicit real dispatch of a restored draft", async () => {
    const user = userEvent.setup();
    let nowMs = 40_000;
    const clock: FirstUseClock = { now: () => nowMs };

    // 1. Restored draft + sample demo switching + idle MUST NOT observe; clicking "发送任务" (even if cancelled) MUST observe
    const observeRestored = vi.fn<
      NonNullable<ObservableWorkbenchTaskPort["observeFirstUse"]>
    >(async () => null);
    const restoredPort = createProjectBoundTaskPort(PROJECT_SCOPE_A, {
      getDraft: vi.fn(async () => ({
        draft: {
          content: "上次保存的旧草稿内容",
          updatedAtMs: 1_000,
          preferredAgentId: "codex" as const,
        },
        revision: DRAFT_REV_1,
      })),
      observeFirstUse: observeRestored,
    });
    ports.workbenchTask.forProject = () => restoredPort;

    const restoredView = render(
      <MemoryRouter initialEntries={["/workbench"]}>
        <QueryClientProvider client={queryClient}>
          <FeatureProvider ports={ports}>
            <ProjectTaskScope scope={PROJECT_SCOPE_A}>
              <FirstUseGuide
                entries={mockCatalogEntries}
                inWorkbench
                clock={clock}
              />
            </ProjectTaskScope>
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>,
    );

    expect(await screen.findByText("已就绪")).toBeVisible();
    const textarea = screen.getByRole("textbox", { name: /任务内容/ });
    await waitFor(() => expect(textarea).toHaveValue("上次保存的旧草稿内容"));
    expect(observeRestored).not.toHaveBeenCalled();

    // Open sample demo & switch sample scenarios -> MUST NOT observe
    await user.click(screen.getByRole("button", { name: "查看示例演示" }));
    const sampleRegion = await screen.findByRole("region", {
      name: "示例演示预览",
    });
    const sampleButtons = within(
      within(sampleRegion).getByRole("group", { name: "选择示例演示场景" }),
    ).getAllByRole("button");
    if (sampleButtons[1]) {
      await user.click(sampleButtons[1]);
    }
    expect(observeRestored).not.toHaveBeenCalled();

    // User initiates real dispatch on restored draft without editing, then cancels confirmation (incomplete task)
    nowMs = 49_000;
    await user.click(screen.getByRole("button", { name: "发送任务" }));
    const confirmRegion = await screen.findByRole("region", {
      name: "发送前确认",
    });
    await user.click(
      within(confirmRegion).getByRole("button", { name: "取消" }),
    );
    await waitFor(() => expect(observeRestored).toHaveBeenCalledTimes(1));
    expect(observeRestored).toHaveBeenCalledWith({
      environment: "ready",
      interactiveAtMs: 40_000,
    });
    restoredView.unmount();

    // 2. revisit=true MUST NEVER observe
    const observeRevisit = vi.fn<
      NonNullable<ObservableWorkbenchTaskPort["observeFirstUse"]>
    >(async () => null);
    const revisitPort = createProjectBoundTaskPort(PROJECT_SCOPE_A, {
      observeFirstUse: observeRevisit,
    });
    ports.workbenchTask.forProject = () => revisitPort;
    const revisitView = render(
      <MemoryRouter initialEntries={["/workbench"]}>
        <QueryClientProvider client={queryClient}>
          <FeatureProvider ports={ports}>
            <ProjectTaskScope scope={PROJECT_SCOPE_A}>
              <FirstUseGuide
                entries={mockCatalogEntries}
                inWorkbench
                revisit
                clock={clock}
              />
            </ProjectTaskScope>
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>,
    );
    expect(await screen.findByText("已就绪")).toBeVisible();
    await user.type(
      screen.getByRole("textbox", { name: /任务内容/ }),
      "回访模式任务",
    );
    await user.click(screen.getByRole("button", { name: "发送任务" }));
    expect(observeRevisit).not.toHaveBeenCalled();
    revisitView.unmount();

    // 3. Injected taskDelivery MUST NEVER observe
    const observeInjected = vi.fn<
      NonNullable<ObservableWorkbenchTaskPort["observeFirstUse"]>
    >(async () => null);
    const injectedPort = createProjectBoundTaskPort(PROJECT_SCOPE_A, {
      observeFirstUse: observeInjected,
    });
    ports.workbenchTask.forProject = () => injectedPort;
    const injectedView = render(
      <MemoryRouter initialEntries={["/workbench"]}>
        <QueryClientProvider client={queryClient}>
          <FeatureProvider ports={ports}>
            <ProjectTaskScope scope={PROJECT_SCOPE_A}>
              <FirstUseGuide
                entries={mockCatalogEntries}
                inWorkbench
                clock={clock}
                taskDelivery={{
                  submitTask: vi.fn(async () => ({
                    status: "completed" as const,
                    outputText: "测试注入结果",
                    modelUsed: "file-model",
                    billingDisclosure: verifiedCodexSource.billingDisclosure,
                    deliveredAtMs: 55_000,
                  })),
                }}
              />
            </ProjectTaskScope>
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>,
    );
    expect(await screen.findByText("已就绪")).toBeVisible();
    await user.type(
      screen.getByRole("textbox", { name: /任务内容/ }),
      "测试注入模式任务",
    );
    await user.click(screen.getByRole("button", { name: "发送任务" }));
    expect(observeInjected).not.toHaveBeenCalled();
    injectedView.unmount();

    // 4. Unbound root port (isProjectBound=false) MUST NEVER observe
    const observeUnbound = vi.fn<
      NonNullable<ObservableWorkbenchTaskPort["observeFirstUse"]>
    >(async () => null);
    const unboundPort: ObservableWorkbenchTaskPort = {
      ...ports.workbenchTask,
      isProjectBound: false,
      getSource: vi.fn(async () => verifiedCodexSource),
      getDraft: vi.fn(async () => ({ draft: null, revision: null })),
      observeFirstUse: observeUnbound,
    };
    ports.workbenchTask = unboundPort;
    renderGuide({ clock });
    expect(await screen.findByText("已就绪")).toBeVisible();
    await user.type(
      screen.getByRole("textbox", { name: /任务内容/ }),
      "无项目作用域正文",
    );
    await user.click(screen.getByRole("button", { name: "发送任务" }));
    expect(observeUnbound).not.toHaveBeenCalled();
  });

  it("AC-5E prevents cross-session leaks across hide/late-probe, project switch, and StrictMode remounts", async () => {
    const user = userEvent.setup();
    const nowMs = 60_000;
    const clock: FirstUseClock = { now: () => nowMs };

    // 1. Typing during probing -> hide before probe settles -> late probe MUST NOT fire while hidden or leak on return
    const hiddenProbeGate = deferred<AgentInstallReadiness>();
    let probeCallCount = 0;
    ports.agentInstallReadiness.get = vi.fn((agentId) => {
      if (agentId === "codex") {
        probeCallCount += 1;
        if (probeCallCount === 1) return hiddenProbeGate.promise;
        return Promise.resolve(makeReadiness("codex", "installed"));
      }
      return Promise.resolve(makeReadiness(agentId, "not_installed"));
    });

    const observeHidden = vi.fn<
      NonNullable<ObservableWorkbenchTaskPort["observeFirstUse"]>
    >(async () => null);
    const hiddenPort = createProjectBoundTaskPort(PROJECT_SCOPE_A, {
      getSource: vi.fn(async () => null),
      observeFirstUse: observeHidden,
    });
    ports.workbenchTask.forProject = () => hiddenPort;

    const makeHiddenView = (active: boolean) => (
      <MemoryRouter initialEntries={["/workbench"]}>
        <QueryClientProvider client={queryClient}>
          <FeatureProvider ports={ports}>
            <PersistentSurface active={active}>
              <ProjectTaskScope scope={PROJECT_SCOPE_A}>
                <FirstUseGuide
                  entries={mockCatalogEntries}
                  inWorkbench
                  clock={clock}
                />
              </ProjectTaskScope>
            </PersistentSurface>
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>
    );

    const hiddenRendered = render(makeHiddenView(true));
    expect(screen.getByText("探测中")).toBeVisible();
    await user.type(
      screen.getByRole("textbox", { name: /任务内容/ }),
      "隐藏前输入的内容",
    );
    expect(observeHidden).not.toHaveBeenCalled();

    // Hide before initial probe settles, then let late probe resolve while hidden
    hiddenRendered.rerender(makeHiddenView(false));
    await act(async () => {
      hiddenProbeGate.resolve(makeReadiness("codex", "not_installed"));
    });
    expect(observeHidden).not.toHaveBeenCalled();

    // Return to visible -> new probe settles as missing_account; MUST NOT fire without fresh real user action
    hiddenRendered.rerender(makeHiddenView(true));
    expect(await screen.findByText("缺账号/模型")).toBeVisible();
    expect(observeHidden).not.toHaveBeenCalled();

    // Fresh user edit now records the visible session's confirmed environment
    await user.type(
      screen.getByRole("textbox", { name: /任务内容/ }),
      " 返回后继续写",
    );
    await waitFor(() => expect(observeHidden).toHaveBeenCalledTimes(1));
    expect(observeHidden).toHaveBeenCalledWith({
      environment: "missing_account",
      interactiveAtMs: 60_000,
    });
    hiddenRendered.unmount();

    // 2. Project switch during slow probe A -> late probe A MUST NOT fire on portA or leak into portB
    const slowProbeA = deferred<AgentInstallReadiness>();
    let activeProject: "A" | "B" = "A";
    ports.agentInstallReadiness.get = vi.fn((agentId) => {
      if (agentId === "codex" && activeProject === "A") {
        return slowProbeA.promise;
      }
      return Promise.resolve(makeReadiness(agentId, "not_installed"));
    });

    const observeA = vi.fn<
      NonNullable<ObservableWorkbenchTaskPort["observeFirstUse"]>
    >(async () => null);
    const observeB = vi.fn<
      NonNullable<ObservableWorkbenchTaskPort["observeFirstUse"]>
    >(async () => null);
    const portA = createProjectBoundTaskPort(PROJECT_SCOPE_A, {
      getSource: vi.fn(async () => null),
      observeFirstUse: observeA,
    });
    const portB = createProjectBoundTaskPort(PROJECT_SCOPE_B, {
      getSource: vi.fn(async () => verifiedCodexSource),
      observeFirstUse: observeB,
    });
    ports.workbenchTask.forProject = (scope: string) =>
      scope === PROJECT_SCOPE_A ? portA : portB;

    const makeProjectView = (scope: string) => (
      <MemoryRouter initialEntries={["/workbench"]}>
        <QueryClientProvider client={queryClient}>
          <FeatureProvider ports={ports}>
            <ProjectTaskScope scope={scope}>
              <FirstUseGuide
                entries={mockCatalogEntries}
                inWorkbench
                clock={clock}
              />
            </ProjectTaskScope>
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>
    );

    const switchedView = render(makeProjectView(PROJECT_SCOPE_A));
    expect(screen.getByText("探测中")).toBeVisible();
    await user.type(
      screen.getByRole("textbox", { name: /任务内容/ }),
      "项目A未结算先输入",
    );
    expect(observeA).not.toHaveBeenCalled();

    activeProject = "B";
    switchedView.rerender(makeProjectView(PROJECT_SCOPE_B));
    expect(await screen.findByText("已就绪")).toBeVisible();

    // Late probe A settles after switching to B -> MUST NOT call portA or portB
    await act(async () => {
      slowProbeA.resolve(makeReadiness("codex", "not_installed"));
    });
    expect(observeA).not.toHaveBeenCalled();
    expect(observeB).not.toHaveBeenCalled();

    // User types in project B -> observes only on portB with project B's "ready" environment
    await user.type(
      screen.getByRole("textbox", { name: /任务内容/ }),
      "项目B新输入",
    );
    await waitFor(() => expect(observeB).toHaveBeenCalledTimes(1));
    expect(observeB).toHaveBeenCalledWith({
      environment: "ready",
      interactiveAtMs: 60_000,
    });
    expect(observeA).not.toHaveBeenCalled();
    switchedView.unmount();

    // 3. StrictMode double-mount deduplicates cleanly to a single observation
    const observeStrict = vi.fn<
      NonNullable<ObservableWorkbenchTaskPort["observeFirstUse"]>
    >(async () => null);
    const strictPort = createProjectBoundTaskPort(PROJECT_SCOPE_A, {
      getSource: vi.fn(async () => verifiedCodexSource),
      observeFirstUse: observeStrict,
    });
    ports.workbenchTask.forProject = () => strictPort;
    ports.agentInstallReadiness.get = vi.fn(async (agentId) =>
      makeReadiness(agentId, "not_installed"),
    );

    render(
      <StrictMode>
        <MemoryRouter initialEntries={["/workbench"]}>
          <QueryClientProvider client={queryClient}>
            <FeatureProvider ports={ports}>
              <ProjectTaskScope scope={PROJECT_SCOPE_A}>
                <FirstUseGuide
                  entries={mockCatalogEntries}
                  inWorkbench
                  clock={clock}
                />
              </ProjectTaskScope>
            </FeatureProvider>
          </QueryClientProvider>
        </MemoryRouter>
      </StrictMode>,
    );
    expect(await screen.findByText("已就绪")).toBeVisible();
    await user.type(
      screen.getByRole("textbox", { name: /任务内容/ }),
      "严格模式多次键入去重",
    );
    await waitFor(() => expect(observeStrict).toHaveBeenCalledTimes(1));
  });

  it("AC-5E never blocks task dispatch when observeFirstUse fails, retries on subsequent real actions, deduplicates after success, and preserves recordMetric", async () => {
    const user = userEvent.setup();
    let nowMs = 70_000;
    const clock: FirstUseClock = { now: () => nowMs };

    const observeFirstUse = vi
      .fn<NonNullable<ObservableWorkbenchTaskPort["observeFirstUse"]>>()
      .mockRejectedValueOnce("storage")
      .mockRejectedValueOnce(new Error("transient write lock"))
      .mockResolvedValueOnce(null);
    const recordMetric = vi.fn<WorkbenchTaskPort["recordMetric"]>(
      async () => null,
    );
    const submitTask = vi.fn<WorkbenchTaskPort["submitTask"]>(async () => ({
      status: "completed" as const,
      outputText: "写入失败不阻断的真实结果",
      modelUsed: "file-model",
      billingDisclosure: verifiedCodexSource.billingDisclosure,
      deliveredAtMs: 79_000,
    }));

    const taskPort = createProjectBoundTaskPort(PROJECT_SCOPE_A, {
      observeFirstUse,
      submitTask,
      recordMetric,
    });
    ports.workbenchTask.forProject = () => taskPort;
    ports.workbenchContext.inspect = vi.fn(async (_scope, request) => ({
      digest: "a".repeat(64),
      agentId: "codex" as const,
      sourceRevision: request.sourceRevision,
      modelLabel: "file-model",
      billingDisclosure: verifiedCodexSource.billingDisclosure,
      estimatedTokens: 32,
      toolTokens: 0,
      conflicts: [],
      sensitive: false,
      redactedPrompt: null,
      blocked: false,
      memories: [],
    }));

    render(
      <MemoryRouter initialEntries={["/workbench"]}>
        <QueryClientProvider client={queryClient}>
          <FeatureProvider ports={ports}>
            <ProjectTaskScope scope={PROJECT_SCOPE_A}>
              <FirstUseGuide
                entries={mockCatalogEntries}
                inWorkbench
                clock={clock}
              />
            </ProjectTaskScope>
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>,
    );

    expect(await screen.findByText("已就绪")).toBeVisible();
    const textarea = screen.getByRole("textbox", { name: /任务内容/ });

    // 1. First real input -> observeFirstUse attempt #1 fails without blocking or showing raw error
    nowMs = 72_000;
    fireEvent.change(textarea, { target: { value: "整理季度目标" } });
    await waitFor(() => expect(observeFirstUse).toHaveBeenCalledTimes(1));
    expect(screen.queryByText(/transient write lock/)).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "发送任务" })).toBeEnabled();

    // 2. Clicking "发送任务" retries observeFirstUse (attempt #2 fails) and STILL opens confirmation
    nowMs = 74_000;
    await user.click(screen.getByRole("button", { name: "发送任务" }));
    await waitFor(() => expect(observeFirstUse).toHaveBeenCalledTimes(2));
    const confirmRegion = await screen.findByRole("region", {
      name: "发送前确认",
    });
    const confirmSend = within(confirmRegion).getByRole("button", {
      name: "确认发送",
    });
    await waitFor(() => expect(confirmSend).toBeEnabled());

    // 3. Clicking "确认发送" retries observeFirstUse (attempt #3 succeeds) and submits task normally
    nowMs = 76_000;
    await user.click(confirmSend);
    expect(
      await screen.findByDisplayValue("写入失败不阻断的真实结果"),
    ).toBeVisible();
    await waitFor(() => expect(observeFirstUse).toHaveBeenCalledTimes(3));
    expect(observeFirstUse).toHaveBeenNthCalledWith(1, {
      environment: "ready",
      interactiveAtMs: 70_000,
    });
    expect(observeFirstUse).toHaveBeenNthCalledWith(2, {
      environment: "ready",
      interactiveAtMs: 70_000,
    });
    expect(observeFirstUse).toHaveBeenNthCalledWith(3, {
      environment: "ready",
      interactiveAtMs: 70_000,
    });

    // 4. Subsequent edits & real confirmation do NOT call observeFirstUse again; recordMetric remains intact
    fireEvent.change(textarea, { target: { value: "整理季度目标（修订）" } });
    expect(observeFirstUse).toHaveBeenCalledTimes(3);

    nowMs = 83_000;
    await user.click(screen.getByRole("button", { name: "确认结果有效" }));
    await waitFor(() => expect(recordMetric).toHaveBeenCalledTimes(1));
    const submittedRequestId = submitTask.mock.calls[0]![0].requestId;
    expect(recordMetric).toHaveBeenCalledWith({
      type: "real_task_confirmed",
      requestId: submittedRequestId,
      environment: "ready",
      interactiveAtMs: 70_000,
      confirmedAtMs: 83_000,
    });
    expect(observeFirstUse).toHaveBeenCalledTimes(3);
  });

  it.each(["success", "failure"] as const)(
    "AC-5E coalesces later real input during an in-flight observation (%s) without resending a task",
    async (outcome) => {
      const user = userEvent.setup();
      const clock: FirstUseClock = { now: () => 88_000 };
      const observeGate = deferred<null>();
      const observeFirstUse = vi
        .fn<
          NonNullable<ObservableWorkbenchTaskPort["observeFirstUse"]>
        >(async () => null)
        .mockImplementationOnce(() => observeGate.promise);
      const submitTask = vi.fn<WorkbenchTaskPort["submitTask"]>(async () => ({
        status: "completed" as const,
        outputText: "并发观察不阻塞的真实输出",
        modelUsed: "file-model",
        billingDisclosure: verifiedCodexSource.billingDisclosure,
        deliveredAtMs: 91_000,
      }));

      const taskPort = createProjectBoundTaskPort(PROJECT_SCOPE_A, {
        observeFirstUse,
        submitTask,
      });
      ports.workbenchTask.forProject = () => taskPort;
      ports.workbenchContext.inspect = vi.fn(async (_scope, request) => ({
        digest: "b".repeat(64),
        agentId: "codex" as const,
        sourceRevision: request.sourceRevision,
        modelLabel: "file-model",
        billingDisclosure: verifiedCodexSource.billingDisclosure,
        estimatedTokens: 20,
        toolTokens: 0,
        conflicts: [],
        sensitive: false,
        redactedPrompt: null,
        blocked: false,
        memories: [],
      }));

      render(
        <MemoryRouter initialEntries={["/workbench"]}>
          <QueryClientProvider client={queryClient}>
            <FeatureProvider ports={ports}>
              <ProjectTaskScope scope={PROJECT_SCOPE_A}>
                <FirstUseGuide
                  entries={mockCatalogEntries}
                  inWorkbench
                  clock={clock}
                />
              </ProjectTaskScope>
            </FeatureProvider>
          </QueryClientProvider>
        </MemoryRouter>,
      );

      expect(await screen.findByText("已就绪")).toBeVisible();
      const textarea = screen.getByRole("textbox", { name: /任务内容/ });
      await user.type(textarea, "第一行继续输入");
      expect(observeFirstUse).toHaveBeenCalledTimes(1);

      // While observeFirstUse is still pending, user can prepare and confirm submit without waiting or duplicating
      await user.click(screen.getByRole("button", { name: "发送任务" }));
      const confirmRegion = await screen.findByRole("region", {
        name: "发送前确认",
      });
      const confirmSend = within(confirmRegion).getByRole("button", {
        name: "确认发送",
      });
      await waitFor(() => expect(confirmSend).toBeEnabled());
      await user.click(confirmSend);

      expect(
        await screen.findByDisplayValue("并发观察不阻塞的真实输出"),
      ).toBeVisible();
      expect(submitTask).toHaveBeenCalledTimes(1);
      expect(observeFirstUse).toHaveBeenCalledTimes(1);

      await act(async () => {
        if (outcome === "failure") observeGate.reject(new Error("storage"));
        else observeGate.resolve(null);
      });
      const expected = outcome === "failure" ? 2 : 1;
      expect(observeFirstUse).toHaveBeenCalledTimes(expected);
      expect(observeFirstUse).toHaveBeenLastCalledWith({
        interactiveAtMs: 88_000,
        environment: "ready",
      });
      fireEvent.change(textarea, { target: { value: "完成后再编辑" } });
      expect(observeFirstUse).toHaveBeenCalledTimes(expected);
      expect(submitTask).toHaveBeenCalledTimes(1);
    },
  );

  it("AC-5E keeps initial offline/not_installed/missing_account environment across network reconnect, install rescan, and retry after failure", async () => {
    const user = userEvent.setup();
    let nowMs = 100_000;
    const clock: FirstUseClock = { now: () => nowMs };
    const network = createControllableNetwork(false);

    // 1. Offline initial probe -> reconnect becomes ready -> first input still reports "offline"
    const observeOffline = vi.fn<
      NonNullable<ObservableWorkbenchTaskPort["observeFirstUse"]>
    >(async () => null);
    const offlinePort = createProjectBoundTaskPort(PROJECT_SCOPE_A, {
      getSource: vi.fn(async () => verifiedCodexSource),
      observeFirstUse: observeOffline,
    });
    ports.workbenchTask.forProject = () => offlinePort;

    const offlineView = render(
      <MemoryRouter initialEntries={["/workbench"]}>
        <QueryClientProvider client={queryClient}>
          <FeatureProvider ports={ports}>
            <ProjectTaskScope scope={PROJECT_SCOPE_A}>
              <FirstUseGuide
                entries={mockCatalogEntries}
                inWorkbench
                clock={clock}
                networkMonitor={network.monitor}
              />
            </ProjectTaskScope>
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>,
    );
    expect(await screen.findByText("离线模式")).toBeVisible();
    act(() => {
      network.setOnline(true);
    });
    expect(await screen.findByText("已就绪")).toBeVisible();
    expect(observeOffline).not.toHaveBeenCalled();

    nowMs = 115_000;
    await user.type(
      screen.getByRole("textbox", { name: /任务内容/ }),
      "恢复联网后的首条真实任务",
    );
    await waitFor(() => expect(observeOffline).toHaveBeenCalledTimes(1));
    expect(observeOffline).toHaveBeenCalledWith({
      environment: "offline",
      interactiveAtMs: 100_000,
    });
    offlineView.unmount();

    // 2. missing_account initial input fails -> user connects model & rescans to ready -> retry on send still reports "missing_account"
    nowMs = 120_000;
    let connected = false;
    ports.agentInstallReadiness.get = vi.fn(async (agentId) =>
      agentId === "codex"
        ? makeReadiness("codex", "installed")
        : makeReadiness(agentId, "not_installed"),
    );
    ports.providers.getSummary = vi.fn(async (app) => ({
      currentId: "",
      providers: {},
      writeTargets: [],
      live: connected && app === "codex" ? configuredLive : missingLive(app),
    }));
    const observeRetry = vi
      .fn<NonNullable<ObservableWorkbenchTaskPort["observeFirstUse"]>>()
      .mockRejectedValueOnce("storage")
      .mockResolvedValueOnce(null);
    const retryPort = createProjectBoundTaskPort(PROJECT_SCOPE_B, {
      getSource: vi.fn(async () => (connected ? verifiedCodexSource : null)),
      observeFirstUse: observeRetry,
    });
    ports.workbenchTask.forProject = () => retryPort;

    render(
      <MemoryRouter initialEntries={["/workbench"]}>
        <QueryClientProvider client={queryClient}>
          <FeatureProvider ports={ports}>
            <ProjectTaskScope scope={PROJECT_SCOPE_B}>
              <FirstUseGuide
                entries={mockCatalogEntries}
                inWorkbench
                clock={clock}
              />
            </ProjectTaskScope>
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>,
    );
    expect(await screen.findByText("缺账号/模型")).toBeVisible();

    fireEvent.change(screen.getByRole("textbox", { name: /任务内容/ }), {
      target: { value: "先写草稿但首次观测写入失败" },
    });
    await waitFor(() => expect(observeRetry).toHaveBeenCalledTimes(1));
    expect(observeRetry).toHaveBeenNthCalledWith(1, {
      environment: "missing_account",
      interactiveAtMs: 120_000,
    });

    // Connect model & rescan -> becomes ready; rescan itself MUST NOT auto-retry without user action
    connected = true;
    await user.click(screen.getByRole("button", { name: "重新探测" }));
    expect(await screen.findByText("已就绪")).toBeVisible();
    expect(observeRetry).toHaveBeenCalledTimes(1);

    // Subsequent real dispatch retries and MUST preserve initial "missing_account"
    await user.click(screen.getByRole("button", { name: "发送任务" }));
    await waitFor(() => expect(observeRetry).toHaveBeenCalledTimes(2));
    expect(observeRetry).toHaveBeenNthCalledWith(2, {
      environment: "missing_account",
      interactiveAtMs: 120_000,
    });
  });

  it("AC-5E isolates in-flight observeFirstUse across project switches and waits for initial visibility before stamping interactiveAtMs", async () => {
    const user = userEvent.setup();
    let nowMs = 200_000;
    const clock: FirstUseClock = { now: () => nowMs };

    // 1. In-flight observeFirstUse on project A resolves after switching to project B -> MUST NOT deduplicate project B
    const inFlightA = deferred<null>();
    const observeA = vi.fn<
      NonNullable<ObservableWorkbenchTaskPort["observeFirstUse"]>
    >(() => inFlightA.promise);
    const observeB = vi.fn<
      NonNullable<ObservableWorkbenchTaskPort["observeFirstUse"]>
    >(async () => null);
    const portA = createProjectBoundTaskPort(PROJECT_SCOPE_A, {
      observeFirstUse: observeA,
    });
    const portB = createProjectBoundTaskPort(PROJECT_SCOPE_B, {
      observeFirstUse: observeB,
    });
    ports.workbenchTask.forProject = (scope: string) =>
      scope === PROJECT_SCOPE_A ? portA : portB;

    const makeScoped = (scope: string, active: boolean) => (
      <MemoryRouter initialEntries={["/workbench"]}>
        <QueryClientProvider client={queryClient}>
          <FeatureProvider ports={ports}>
            <PersistentSurface active={active}>
              <ProjectTaskScope scope={scope}>
                <FirstUseGuide
                  entries={mockCatalogEntries}
                  inWorkbench
                  clock={clock}
                />
              </ProjectTaskScope>
            </PersistentSurface>
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>
    );

    const view = render(makeScoped(PROJECT_SCOPE_A, false));
    // Hidden initial mount MUST NOT observe or stamp interactiveAtMs early
    expect(observeA).not.toHaveBeenCalled();

    nowMs = 212_000;
    view.rerender(makeScoped(PROJECT_SCOPE_A, true));
    expect(await screen.findByText("已就绪")).toBeVisible();

    await user.type(
      screen.getByRole("textbox", { name: /任务内容/ }),
      "项目A开始输入",
    );
    expect(observeA).toHaveBeenCalledTimes(1);
    expect(observeA).toHaveBeenCalledWith({
      environment: "ready",
      interactiveAtMs: 212_000,
    });

    // Switch to project B while A's observeFirstUse is still in flight, then settle A
    view.rerender(makeScoped(PROJECT_SCOPE_B, true));
    expect(await screen.findByText("已就绪")).toBeVisible();
    await act(async () => {
      inFlightA.resolve(null);
    });
    expect(observeB).not.toHaveBeenCalled();

    await user.type(
      screen.getByRole("textbox", { name: /任务内容/ }),
      "项目B独立首次输入",
    );
    await waitFor(() => expect(observeB).toHaveBeenCalledTimes(1));
    expect(observeB).toHaveBeenCalledWith({
      environment: "ready",
      interactiveAtMs: 212_000,
    });
  });
});
