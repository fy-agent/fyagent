import { mockReadiness } from "../mcp/assignmentReadiness";
import { QueryClient, useQueryClient } from "@tanstack/react-query";
import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  classifyModelType,
  groupModelIds,
} from "@/domain/configuration/modelFamilies";
import { DESKTOP_PRESET_TEMPLATES } from "@/domain/configuration/presets/desktopPresetTemplates";
import { buildCloneFieldPlans } from "@/pages/models/cloneFieldPlan";
import { GroupedModelChips } from "@/pages/models/modelChips";
import { ModelHealthDialog } from "@/pages/models/ModelHealthDialog";
import { OpenCodeModelsPanel } from "@/pages/models/OpenCodeModelsPanel";
import { ModelsPage } from "@/pages/models/Page";
import { PresetBatchDrawer } from "@/pages/models/PresetBatchDrawer";
import { formatProbeErrorSummary } from "@/pages/models/probePresentation";
import { QUICK_SETUP_PROVIDER_IDS } from "@/pages/models/quickSetup";
import { resolveModelVendorIcon } from "@/shared/assets/models";
import { resetUndoToastStore } from "@/shared/features/change-snapshots-ui/undoToastStore";
import { InlineModelProbeButton } from "@/shared/features/controls/InlineModelProbeButton";
import type { FeaturePorts } from "@/shared/features/ports";
import { FeatureProvider } from "@/shared/features/provider";
import type {
  BatchProviderApplyRequest,
  BatchProviderPreviewRequest,
  CloneModelConfigRequest,
  ModelHealthOverview,
  ModelProbeResult,
  OpenCodeModelSnapshot,
  SavedModelProbeRequest,
} from "@/shared/features/types";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { TooltipProvider } from "@/shared/ui/primitives";

const WRITE_TARGETS = [
  {
    path: "~/.codex/config.toml",
    backupPath: "~/.codex/config.toml.backup",
    exists: true,
  },
] as const;

function renderWithModelsRoute(ports: FeaturePorts, target: string) {
  return render(
    <MemoryRouter initialEntries={[`/models?target=${target}`]}>
      <TooltipProvider delayDuration={0} skipDelayDuration={0}>
        <FeatureProvider ports={ports}>
          <Routes>
            <Route path="/models" element={<ModelsPage />} />
            <Route path="/auth" element={<div>账号与认证</div>} />
          </Routes>
        </FeatureProvider>
      </TooltipProvider>
    </MemoryRouter>,
  );
}

function sampleOverview(codexModel = "deepseek-chat"): ModelHealthOverview {
  return {
    targets: [
      {
        target: "claude",
        configured: true,
        providerId: "p-claude",
        providerName: "DeepSeek",
        baseUrl: "https://api.deepseek.com/anthropic",
        endpointHost: "api.deepseek.com",
        modelId: "deepseek-chat",
        protocol: "anthropic",
        modelCount: 3,
        credentialSource: "api_key",
        canProbe: true,
        canCloneSource: true,
        canRotateKey: true,
      },
      {
        target: "codex",
        configured: true,
        providerId: "p-codex",
        providerName: "Existing Codex",
        baseUrl: "https://codex.old.example/v1",
        endpointHost: "codex.old.example",
        modelId: codexModel,
        protocol: "responses",
        modelCount: 1,
        credentialSource: "api_key",
        canProbe: true,
        canCloneSource: true,
        canRotateKey: true,
      },
      {
        target: "grokbuild",
        configured: false,
        providerId: null,
        providerName: null,
        baseUrl: null,
        endpointHost: null,
        modelId: null,
        protocol: null,
        modelCount: 0,
        credentialSource: "none",
        canProbe: false,
        canCloneSource: false,
        canRotateKey: false,
        statusNote: "尚未配置第三方模型",
      },
      {
        target: "opencode",
        configured: true,
        providerId: "openai",
        providerName: "OpenAI Official",
        baseUrl: null,
        endpointHost: null,
        modelId: "gpt-5.4",
        protocol: "responses",
        modelCount: 2,
        credentialSource: "oauth",
        canProbe: false,
        canCloneSource: false,
        canRotateKey: false,
        statusNote: "官方订阅账号",
      },
      {
        target: "omp",
        configured: true,
        providerId: "custom-gw",
        providerName: "Company GW",
        baseUrl: "https://gw.internal.example/v1",
        endpointHost: "gw.internal.example",
        modelId: "gpt-5.4-mini",
        protocol: "responses",
        modelCount: 1,
        credentialSource: "api_key",
        canProbe: true,
        canCloneSource: true,
        canRotateKey: true,
      },
      {
        target: "workbuddy",
        configured: false,
        providerId: null,
        providerName: null,
        baseUrl: null,
        endpointHost: null,
        modelId: null,
        protocol: null,
        modelCount: 0,
        credentialSource: "none",
        canProbe: false,
        canCloneSource: false,
        canRotateKey: false,
      },
    ],
  };
}

describe("#501 AC-4: model dialogs, presets, chips, icons, and honest copy", () => {
  beforeEach(() => {
    resetUndoToastStore();
  });

  it("maps grok-* to Grok icon even when ownedBy is openai, and partitions gpt-image-* into dedicated image group", () => {
    expect(resolveModelVendorIcon("grok-4", "openai")).toMatch(/grok\.svg$/);
    expect(resolveModelVendorIcon("x-ai/grok-3", "OpenAI")).toMatch(
      /grok\.svg$/,
    );
    expect(resolveModelVendorIcon("custom-router", "OpenAI")).toMatch(
      /openai\.svg$/,
    );

    expect(classifyModelType("gpt-image-1")).toBe("image");
    expect(classifyModelType("openai/gpt-image-1.5")).toBe("image");
    expect(classifyModelType("dall-e-3")).toBe("image");
    expect(classifyModelType("gpt-4o")).toBe("gpt");

    const groups = groupModelIds([
      "gpt-4o",
      "gpt-image-1",
      "claude-sonnet-4",
      "grok-4",
    ]);
    expect(groups.find((g) => g.type === "gpt")?.ids).toEqual(["gpt-4o"]);
    expect(groups.find((g) => g.type === "image")?.ids).toEqual([
      "gpt-image-1",
    ]);

    render(
      <GroupedModelChips ids={["gpt-4o", "gpt-image-1"]} emptyLabel="empty" />,
    );
    expect(screen.getByRole("button", { name: /生图模型 分组/ })).toBeVisible();
  });

  it("collapses 26+ model chips to the first 6 plus selected items and expands via 展开全部 (N)", async () => {
    const user = userEvent.setup();
    const ids = Array.from(
      { length: 28 },
      (_, idx) => `gpt-model-${String(idx + 1).padStart(2, "0")}`,
    );

    render(
      <GroupedModelChips
        ids={ids}
        selectedId="gpt-model-22"
        onSelect={vi.fn()}
        emptyLabel="empty"
      />,
    );

    expect(screen.getByText("gpt-model-01")).toBeVisible();
    expect(screen.getByText("gpt-model-06")).toBeVisible();
    expect(screen.getByText("gpt-model-22")).toBeVisible();
    expect(screen.queryByText("gpt-model-07")).not.toBeInTheDocument();
    expect(screen.queryByText("gpt-model-28")).not.toBeInTheDocument();

    const expandBtn = screen.getByRole("button", { name: "展开全部 (28)" });
    expect(expandBtn).toHaveAttribute("aria-expanded", "false");
    await user.click(expandBtn);

    expect(screen.getByText("gpt-model-07")).toBeVisible();
    expect(screen.getByText("gpt-model-28")).toBeVisible();
    expect(
      screen.getByRole("button", { name: "收起部分模型" }),
    ).toHaveAttribute("aria-expanded", "true");
  });

  it("pre-selects current form model in probe dialog, discloses target/protocol/cost before confirmation, and formats empty HTTP 404: without dangling colon", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.providers.getSummary = vi.fn(async () => ({
      providers: {},
      currentId: "",
      writeTargets: [...WRITE_TARGETS],
    }));
    ports.providers.checkModel = vi.fn(
      async (_req): Promise<ModelProbeResult> => ({
        requestId: _req.requestId,
        terminal: "completed",
        requestCount: 1,
        retryCount: 0,
        inputMode: "compatibility",
        success: false,
        status: "failed",
        message: "HTTP 404:",
        responseTimeMs: 32,
        httpStatus: 404,
        modelUsed: _req.modelId,
        errorCategory: null,
      }),
    );
    ports.providers.probeSavedModel = vi.fn();

    renderWithModelsRoute(ports, "codex");
    await screen.findByTestId("provider-status", undefined, { timeout: 5000 });
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://codex.example/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "sk-probe-ac4-1");
    await user.type(screen.getByLabelText("模型 ID"), "gpt-5.4");

    // Zero implicit probes before user opens & confirms
    expect(ports.providers.checkModel).not.toHaveBeenCalled();
    expect(ports.providers.probeSavedModel).not.toHaveBeenCalled();

    await user.click(screen.getByRole("button", { name: "测试连通" }));
    const dialog = await screen.findByRole("dialog");

    // Pre-selected form model + preflight disclosure of target, protocol, request count & cost
    expect(
      within(dialog).getByRole("button", { name: "开始测试" }),
    ).toBeEnabled();
    expect(dialog).toHaveTextContent("Codex");
    expect(dialog).toHaveTextContent("OpenAI Responses");
    expect(dialog).toHaveTextContent(/最多 2 次/);
    expect(dialog).toHaveTextContent(/费用|用量/);
    expect(ports.providers.checkModel).not.toHaveBeenCalled();

    await user.click(within(dialog).getByRole("button", { name: "开始测试" }));
    expect(ports.providers.checkModel).toHaveBeenCalledTimes(1);
    expect(await within(dialog).findByText("连通测试失败")).toBeVisible();
    // Must not contain dangling "HTTP 404:" empty colon and must cover endpoint/model/protocol
    expect(dialog.textContent).not.toMatch(/HTTP 404:\s*(（|$)/);
    expect(dialog.textContent).toMatch(/接口地址|服务地址/);
    expect(dialog.textContent).toMatch(/模型/);
    expect(dialog.textContent).toMatch(/协议/);
  });

  it("sanitizes trailing empty colon in InlineModelProbeButton HTTP 404 failures", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.providers.probeSavedModel = vi.fn(async () => ({
      ok: false,
      category: "endpoint_or_model_mismatch" as const,
      httpStatus: 404,
      latencyMs: 25,
      message: "HTTP 404:",
      verifiedAtMs: 1700000000000,
      verificationStage: "configured_only" as const,
    }));

    render(
      <FeatureProvider ports={ports}>
        <InlineModelProbeButton
          target="codex"
          providerId="p1"
          modelId="gpt-5.4"
          configRevision="r1"
        />
      </FeatureProvider>,
    );

    await user.click(
      screen.getByRole("button", { name: "测试模型 gpt-5.4 连通性" }),
    );
    const status = await screen.findByRole("status");
    expect(status.textContent).not.toMatch(/HTTP 404:\s*$/);
    expect(status.textContent).toMatch(/地址|模型|协议/);
  });

  it("separates read-only health inspection from clone/rotate, gates batch probe with explicit confirmation, requires lossy clone confirmation, and invalidates preview on overview drift", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, {
      "claude-code": "installed",
      codex: "installed",
      workbuddy: "installed",
      opencode: "installed",
      omp: "installed",
      grokbuild: "installed",
    });
    let overviewVersion = 1;
    ports.providers.getModelHealthOverview = vi.fn(async () =>
      sampleOverview(
        overviewVersion === 1 ? "deepseek-chat" : "gpt-5.4-drifted",
      ),
    );
    ports.providers.probeSavedModel = vi.fn(
      async (req: SavedModelProbeRequest) => ({
        ok: true,
        category: "ok" as const,
        httpStatus: 200,
        latencyMs: 88,
        message: `ok ${req.modelId}`,
        verifiedAtMs: 1700000000000,
        verificationStage: "endpoint_verified" as const,
      }),
    );
    ports.providers.previewCloneModelConfig = vi.fn(
      async (req: CloneModelConfigRequest) => ({
        previewId: "88888888-8888-4888-8888-888888888801",
        items: req.destinationTargets.map((target) => ({
          target,
          paths: [`~/.config/${target}/config`],
          baseUrl: "https://api.deepseek.com/v1",
          modelId: req.modelIdOverride || "deepseek-chat",
          ready: true,
        })),
      }),
    );
    ports.providers.applyCloneModelConfig = vi.fn(
      async (req: CloneModelConfigRequest) => ({
        outcomes: req.destinationTargets.map((target) => ({
          target,
          status: "applied" as const,
          message: "ok",
          paths: [`~/.config/${target}/config`],
          receipt: {
            targetId: target,
            stage: "Readback" as const,
            reason: "confirmed",
            outcome: "confirmed" as const,
            beforeRevision: "unversioned",
          },
        })),
      }),
    );

    let capturedQueryClient: QueryClient | undefined;
    function CaptureClient() {
      capturedQueryClient = useQueryClient();
      return null;
    }
    render(
      <MemoryRouter>
        <FeatureProvider ports={ports}>
          <CaptureClient />
          <ModelHealthDialog
            open
            onOpenChange={vi.fn()}
            onSaveAsTemplate={vi.fn()}
          />
        </FeatureProvider>
      </MemoryRouter>,
    );

    expect(await screen.findByTestId("health-row-claude")).toBeVisible();
    // 1. Read-only health tab separated from clone/rotate; zero implicit probes on open
    expect(ports.providers.probeSavedModel).not.toHaveBeenCalled();
    expect(screen.getByRole("tab", { name: /只读体检/ })).toHaveAttribute(
      "aria-selected",
      "true",
    );
    expect(screen.getByRole("tab", { name: /跨端克隆/ })).toBeVisible();

    // 2. Clicking batch probe shows explicit confirmation with targets & cost before calling probeSavedModel
    await user.click(screen.getByRole("button", { name: "一键全端测速 (3)" }));
    expect(ports.providers.probeSavedModel).not.toHaveBeenCalled();
    expect(
      screen.getByRole("button", { name: "确认发起测速 (3)" }),
    ).toBeVisible();
    await user.click(screen.getByRole("button", { name: "确认发起测速 (3)" }));
    await waitFor(() =>
      expect(ports.providers.probeSavedModel).toHaveBeenCalledTimes(3),
    );

    // 3. Switch to clone: Claude (anthropic, 3 models) -> WorkBuddy (chat) + Codex (configured, responses)
    await user.click(
      within(screen.getByTestId("health-row-claude")).getByRole("button", {
        name: "克隆到其他端",
      }),
    );
    const workbuddyBox = screen.getByRole("checkbox", { name: "WorkBuddy" });
    await waitFor(() => expect(workbuddyBox).toBeEnabled());
    await user.click(workbuddyBox);
    await user.click(screen.getByRole("checkbox", { name: "Codex" }));
    await user.click(screen.getByRole("button", { name: "预览克隆范围" }));

    const previewSection = await screen.findByRole("region", {
      name: "克隆预览",
    });
    expect(previewSection).toHaveTextContent("保留");
    expect(previewSection).toHaveTextContent("转换");
    expect(previewSection).toHaveTextContent("丢弃");
    expect(previewSection).toHaveTextContent("覆盖");
    expect(previewSection).toHaveTextContent(/凭据|API Key/);

    // Lossy conversion / overwrite MUST require explicit confirmation before enabling apply
    const confirmBtn = screen.getByRole("button", { name: "确认克隆写入" });
    expect(confirmBtn).toBeDisabled();
    await user.click(
      screen.getByRole("checkbox", {
        name: /我已知晓上述字段转换、丢弃与覆盖范围/,
      }),
    );
    expect(confirmBtn).toBeEnabled();

    // 4. Overview drift invalidates the stale preview and requires re-preview
    overviewVersion = 2;
    await act(async () => {
      await capturedQueryClient!.refetchQueries();
    });
    await waitFor(() =>
      expect(screen.getByText(/配置状态已变化/)).toBeVisible(),
    );
    expect(
      screen.queryByRole("button", { name: "确认克隆写入" }),
    ).not.toBeInTheDocument();
  });

  it("provides OpenAI, Anthropic, Gemini, DeepSeek, Qwen, xAI, and Ollama presets in PresetBatchDrawer and allows Ollama without manual API key", async () => {
    const user = userEvent.setup();
    const ids = DESKTOP_PRESET_TEMPLATES.map((p) => p.id);
    for (const required of [
      "openai",
      "anthropic",
      "gemini",
      "deepseek",
      "dashscope",
      "xai",
      "ollama",
    ]) {
      expect(ids).toContain(required);
    }

    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { codex: "installed" });
    ports.providers.previewBatchSetup = vi.fn(
      async (req: BatchProviderPreviewRequest) => ({
        previewId: "ollama-preview-1",
        items: req.targets.map((t) => ({
          target: t.target,
          paths: [`~/.config/${t.target}/config`],
          baseUrl: t.baseUrl,
          modelId: t.modelId,
          ready: true,
        })),
      }),
    );
    ports.providers.applyBatchSetup = vi.fn(
      async (req: BatchProviderApplyRequest) => ({
        outcomes: req.targets.map((t) => ({
          target: t.target,
          status: "applied" as const,
          message: "ok",
          paths: [`~/.config/${t.target}/config`],
          receipt: {
            targetId: t.target,
            stage: "Readback" as const,
            reason: "confirmed",
            outcome: "confirmed" as const,
            beforeRevision: "unversioned",
          },
        })),
      }),
    );

    render(
      <MemoryRouter>
        <FeatureProvider ports={ports}>
          <PresetBatchDrawer open onOpenChange={vi.fn()} />
        </FeatureProvider>
      </MemoryRouter>,
    );

    await user.click(screen.getByRole("radio", { name: /Ollama/ }));
    const installed = screen.getByRole("checkbox", { name: "Codex" });
    await waitFor(() => expect(installed).toBeEnabled());
    await user.click(installed);
    // Leave API key blank for local Ollama -> preview & apply must succeed with local placeholder
    await user.click(screen.getByRole("button", { name: "预览改动范围" }));
    expect(await screen.findByText("即将改动的配置文件")).toBeVisible();
    await user.click(screen.getByRole("button", { name: "确认一键写入" }));
    await waitFor(() =>
      expect(ports.providers.applyBatchSetup).toHaveBeenCalledTimes(1),
    );
    expect(
      vi.mocked(ports.providers.applyBatchSetup).mock.calls[0][0].apiKey,
    ).toBe("ollama");
  });

  it("downgrades Codex key hint to neutral tone, removes legacy 账号与来源 naming, makes Grok Build copy honest, and distinguishes OpenCode 已保存 / 待保存 / 新拉取 preview states", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.providers.getSummary = vi.fn<FeaturePorts["providers"]["getSummary"]>(
      async (app) => ({
        providers: {
          [QUICK_SETUP_PROVIDER_IDS[app]]: {
            id: QUICK_SETUP_PROVIDER_IDS[app],
            name: "Saved",
            connection: {
              baseUrl: "https://example.test/v1",
              modelId: "gpt-5",
              protocol:
                app === "claude"
                  ? ("anthropic" as const)
                  : ("responses" as const),
            },
          },
        },
        currentId: QUICK_SETUP_PROVIDER_IDS[app],
        writeTargets: [...WRITE_TARGETS],
      }),
    );

    // 1. Codex: neutral secret hint & no legacy "账号与来源"
    const codexView = renderWithModelsRoute(ports, "codex");
    await screen.findByTestId("provider-status");
    const keyHint = screen.getByText(
      "本地配置文件与备份包内含明文密钥，请勿分享这些文件。",
    );
    expect(keyHint).toHaveAttribute("data-tone", "neutral");
    expect(document.body.textContent).not.toContain("账号与来源");
    expect(
      screen.getByRole("button", { name: "管理 Codex 账号与认证" }),
    ).toBeVisible();
    codexView.unmount();

    // 2. Grok Build: honest copy ("保存后检查是否已采用", never "保存后立即生效")
    const grokView = renderWithModelsRoute(ports, "grokbuild");
    await screen.findByRole("heading", { name: "Grok Build" });
    expect(document.body.textContent).not.toContain("保存后立即生效");
    expect(document.body.textContent).toMatch(/保存后.*检查是否已采用/);
    grokView.unmount();

    // 3. OpenCode: explicit 已保存 / 待保存 / 新拉取 preview distinction (read-only/display check)
    const snapshot: OpenCodeModelSnapshot = {
      providers: [
        {
          id: "gw",
          name: "GW",
          editable: true,
          modelIds: ["saved-model-1"],
        },
      ],
      revision: "rev-1",
      path: "~/.config/opencode/opencode.json",
      backupPath: "~/.config/opencode/opencode.json.backup",
      exists: true,
    };
    const ocPorts = createBrowserFeaturePorts();
    ocPorts.opencodeModels.getSnapshot = vi.fn(async () => snapshot);
    ocPorts.opencodeModels.fetchProviderModels = vi.fn(async () => ({
      models: [
        { id: "saved-model-1", ownedBy: "openai" },
        { id: "fetched-model-2", ownedBy: "openai" },
      ],
      truncated: false,
    }));

    render(
      <MemoryRouter>
        <TooltipProvider delayDuration={0} skipDelayDuration={0}>
          <FeatureProvider ports={ocPorts}>
            <OpenCodeModelsPanel
              active
              writesBlocked={false}
              onBlockWrites={vi.fn()}
            />
          </FeatureProvider>
        </TooltipProvider>
      </MemoryRouter>,
    );

    await waitFor(() =>
      expect(screen.getByLabelText("供应商")).toHaveValue("existing:gw"),
    );
    await user.click(screen.getByRole("button", { name: "拉取模型" }));
    await screen.findByText("fetched-model-2");

    const stateSummary = screen.getByTestId("opencode-model-state-summary");
    expect(stateSummary).toHaveTextContent(/已保存.*1/);
    expect(stateSummary).toHaveTextContent(/待保存.*0/);
    expect(stateSummary).toHaveTextContent(/新拉取.*1/);
  });

  it("formats empty HTTP status colons honestly and distinguishes non-lossy vs lossy clone plans", () => {
    const empty404 = formatProbeErrorSummary({
      httpStatus: 404,
      message: "HTTP 404:",
    });
    expect(empty404).not.toMatch(/HTTP 404:\s*$/);
    expect(empty404).toContain("接口地址");
    expect(empty404).toContain("模型 ID");
    expect(empty404).toContain("API 协议");

    const withDetail404 = formatProbeErrorSummary({
      httpStatus: 404,
      message: "HTTP 404: model not found",
    });
    expect(withDetail404).toContain("model not found");
    expect(withDetail404).toContain("接口地址");

    const overview = sampleOverview();
    const map = new Map(overview.targets.map((t) => [t.target, t]));
    const ompSource = map.get("omp")!;
    const labels = {
      workbuddy: "WorkBuddy",
      codex: "Codex",
      claude: "Claude Code",
      opencode: "OpenCode",
      omp: "Oh My Pi (omp)",
      grokbuild: "Grok Build",
    } as const;
    // omp (responses, 1 model) -> grokbuild (unconfigured, responses): non-lossy new setup
    const nonLossy = buildCloneFieldPlans(
      ompSource,
      map,
      [
        {
          target: "grokbuild",
          paths: ["~/.grok/config.toml"],
          baseUrl: "https://gw.internal.example/v1",
          modelId: "gpt-5.4-mini",
          ready: true,
        },
      ],
      labels,
    );
    expect(nonLossy.hasLossyChanges).toBe(false);
    expect(nonLossy.plans[0].dropped).toEqual([]);
  });
});
