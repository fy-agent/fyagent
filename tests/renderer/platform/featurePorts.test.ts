const probeRequestId = "00000000-0000-4000-8000-000000000001";
import {
  codexInstallPreflightFixture,
  confirmationId,
} from "../../fixtures/codexInstallPreflight";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { CODEX_DESKTOP_PAYLOAD_ERROR } from "@/domain/codex-desktop";
import { MCP_IMPORT_SOURCES } from "@/shared/features/mcp";
import type {
  InstallerErrorDto,
  JobSnapshot,
  LocalInstallStatus,
  RemoteReleaseStatus,
} from "@/domain/codex-desktop";
import {
  createBrowserFeaturePorts,
  NATIVE_ONLY_ERROR,
} from "@/shared/platform/browser/features";
import {
  AGENT_CATALOG_CONTRACT_VERSION,
  PROMPT_APP_IDS,
} from "@/shared/features/types";
import type {
  AgentCapabilityId,
  AgentCatalogEntry,
  AgentCatalogId,
  AgentCatalogResult,
  HermesMemoryKind,
  ManagedPrompt,
  McpServer,
  MemoryDocumentId,
  PromptAppId,
  QoderWorkHooksSnapshot,
  SaveQoderWorkHooksRequest,
} from "@/shared/features/types";

const invoke = vi.fn();
function previewFor(targetId: string) {
  return {
    operationId: "04e4085c-e1f8-4835-9ef5-7f800fc37442",
    previewId: "34ce84c2-7937-4028-9a81-3fbdce3acaec",
    requestDigest: "a".repeat(64),
    expectedRevision: "b".repeat(64),
    targetId,
  };
}
function recordedFor(targetId: string) {
  const { operationId, previewId, requestDigest } = previewFor(targetId);
  return {
    operationId,
    previewId,
    requestDigest,
    targetId,
    state: "confirmed",
    submittedCount: 1,
    confirmedNetChangedCount: 1,
    pendingVerificationCount: 0,
    conflictCount: 0,
    failedCount: 0,
    items: [{ index: 0, state: "confirmed", committed: true }],
  };
}
function mockConfigWrite(
  command: string,
  args?: { request?: { targetId: string }; write?: { targetId: string } },
) {
  if (command === "preview_user_config_write" && args?.request)
    return previewFor(args.request.targetId);
  if (args?.write) return recordedFor(args.write.targetId);
}
function expectedConfigCalls(
  targetId: string,
  command: string,
  args: Record<string, unknown>,
) {
  return [
    ["preview_user_config_write", { request: { targetId, ...args } }],
    [command, { ...args, write: previewFor(targetId) }],
  ];
}

const listen = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen }));

const installerReleaseId = `v1:${"a".repeat(64)}`;
const installerRemote: RemoteReleaseStatus = {
  releaseId: installerReleaseId,
  displayVersion: "26.814.1000",
  platformVersion: {
    kind: "windows_msix",
    major: 26,
    minor: 814,
    build: 1000,
    revision: 0,
  },
  downloadSizeHint: 1_048_576,
  checkedAt: "2026-08-14T05:00:00Z",
};
const installerLocal: LocalInstallStatus = {
  state: "not_installed",
  platform: "windows",
  architecture: "x86_64",
};

function installerError(): InstallerErrorDto {
  return {
    code: "DOWNLOAD_FAILED",
    stage: "downloading",
    messageKey: "codexDesktop.error.downloadFailed",
    retryable: true,
    suggestedAction: "retry",
    details: {
      endpointKind: "artifact",
      attempt: 1,
      maxAttempts: 3,
      httpStatus: 503,
      platformErrorCode: null,
      redactedMessage: "Fixture download failed",
      context: { operation: "download" },
    },
  };
}

function installerJob(
  stage: JobSnapshot["stage"] = "checking",
  sequence = 0,
): JobSnapshot {
  return {
    jobId: "fixture-job-001",
    sequence,
    stage,
    release: installerRemote,
    startedAt: "2026-08-14T05:00:01Z",
    updatedAt: "2026-08-14T05:00:02Z",
    progress: null,
    cancellable: stage === "checking",
    result: null,
    error: stage === "failed" ? installerError() : null,
  };
}

const agentCapabilityIds: readonly AgentCapabilityId[] = [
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

const agentVariantById = {
  qoderwork: "qoderwork-cn",
  "trae-work": "trae-work-cn",
  workbuddy: "workbuddy",
  grokbuild: "grokbuild",
  codex: "codex",
  "claude-code": "claude-code",
  opencode: "opencode",
  omp: "omp",
} as const;

function catalogEntry(
  id: AgentCatalogId,
  displayName: string,
  officialLinks: AgentCatalogEntry["officialLinks"],
): AgentCatalogEntry {
  return {
    id,
    variantId: agentVariantById[id],
    displayName,
    description: `${displayName} catalog fixture`,
    officialLinks,
    capabilities: agentCapabilityIds.map((capabilityId) => ({
      id: capabilityId,
      mode:
        capabilityId === "product.open"
          ? "direct"
          : capabilityId === "app.detect" || capabilityId === "app.launch"
            ? "unverified"
            : "direct",
      reasonCode:
        capabilityId === "product.open"
          ? "official_link_reviewed"
          : capabilityId === "app.detect" || capabilityId === "app.launch"
            ? "trusted_runtime_identity_unavailable"
            : "dedicated_native_contract",
      evidenceIds: ["p0_scope"],
    })),
  };
}

function catalogFixture(): AgentCatalogResult {
  return {
    contractVersion: AGENT_CATALOG_CONTRACT_VERSION,
    reviewedAt: "2026-08-18",
    agents: [
      catalogEntry("qoderwork", "QoderWork CN", [
        {
          id: "product",
          label: "打开 QoderWork 官方页面",
          url: "https://qoder.com.cn/qoderwork",
        },
        {
          id: "download",
          label: "打开 QoderWork 官方下载页",
          url: "https://qoder.com.cn/download",
        },
        {
          id: "terms",
          label: "Qoder 产品服务协议",
          url: "https://qoder.com.cn/product-service",
        },
      ]),
      catalogEntry("trae-work", "TRAE Work CN", [
        {
          id: "product",
          label: "打开 TRAE Work CN 官方页面",
          url: "https://www.trae.cn/work",
        },
        {
          id: "download",
          label: "打开 TRAE Work CN 官方下载页",
          url: "https://www.trae.cn/download",
        },
        {
          id: "terms",
          label: "TRAE 用户服务协议",
          url: "https://www.trae.cn/terms-of-service/cn",
        },
      ]),
      catalogEntry("workbuddy", "WorkBuddy", [
        {
          id: "product",
          label: "打开 WorkBuddy 官方页面",
          url: "https://www.workbuddy.cn/home",
        },
        {
          id: "download",
          label: "打开 WorkBuddy 官方下载页",
          url: "https://www.workbuddy.cn/home",
        },
        {
          id: "terms",
          label: "WorkBuddy 软件许可及服务协议",
          url: "https://www.workbuddy.cn/document/term",
        },
      ]),
      catalogEntry("grokbuild", "Grok Build", [
        {
          id: "product",
          label: "打开 Grok Build 官方页面",
          url: "https://x.ai/build",
        },
        {
          id: "docs",
          label: "打开 Grok Build 官方文档",
          url: "https://docs.x.ai/build/overview",
        },
        {
          id: "download",
          label: "Grok Build 源码与安装说明",
          url: "https://github.com/xai-org/grok-build/blob/main/README.md",
        },
        {
          id: "license",
          label: "开源许可证 (Apache-2.0)",
          url: "https://github.com/xai-org/grok-build/blob/main/LICENSE",
        },
      ]),
      catalogEntry("codex", "Codex", [
        {
          id: "product",
          label: "打开 OpenAI Codex 官方主页",
          url: "https://openai.com/codex/",
        },
        {
          id: "desktop",
          label: "Codex Desktop 官方页面",
          url: "https://openai.com/codex/",
        },
        {
          id: "download",
          label: "Codex CLI 安装与使用说明",
          url: "https://help.openai.com/en/articles/11096431",
        },
        {
          id: "terms",
          label: "OpenAI 使用条款",
          url: "https://openai.com/policies/terms-of-use/",
        },
      ]),
      catalogEntry("claude-code", "Claude Code", [
        {
          id: "product",
          label: "打开 Claude Code 官方页面",
          url: "https://code.claude.com/docs/en/setup",
        },
        {
          id: "download",
          label: "Claude Code CLI 安装说明",
          url: "https://code.claude.com/docs/en/setup",
        },
        {
          id: "terms",
          label: "Anthropic 消费者服务条款",
          url: "https://www.anthropic.com/legal/consumer-terms",
        },
      ]),
      catalogEntry("opencode", "OpenCode", [
        {
          id: "product",
          label: "打开 OpenCode 官方页面",
          url: "https://opencode.ai",
        },
        {
          id: "desktop",
          label: "打开 OpenCode 官方下载页",
          url: "https://opencode.ai/download",
        },
        {
          id: "license",
          label: "开源许可证 (MIT)",
          url: "https://github.com/anomalyco/opencode/blob/dev/LICENSE",
        },
        {
          id: "terms",
          label: "OpenCode 服务条款",
          url: "https://opencode.ai/legal/terms-of-service",
        },
      ]),
      catalogEntry("omp", "Oh My Pi (omp)", [
        {
          id: "product",
          label: "打开 Oh My Pi 官方页面",
          url: "https://omp.sh/",
        },
        {
          id: "docs",
          label: "打开 Oh My Pi 模型配置文档",
          url: "https://github.com/can1357/oh-my-pi/blob/main/docs/models.md",
        },
        {
          id: "download",
          label: "打开 Oh My Pi 发布页面",
          url: "https://github.com/can1357/oh-my-pi/releases",
        },
        {
          id: "license",
          label: "Oh My Pi 源码与许可证",
          url: "https://github.com/can1357/oh-my-pi/blob/main/LICENSE",
        },
      ]),
    ],
  };
}

describe("Renderer feature ports", () => {
  it("keeps backup consent native-only and versioned and rejects malformed readbacks", async () => {
    const { createTauriFeaturePorts } = await import(
      "@/shared/platform/tauri/features"
    );
    const port = createTauriFeaturePorts().byokBackup;
    const view = {
      version: null,
      policy: null,
      sources: [],
      activeId: null,
      eligible: false,
      usedUsdMicros: 0,
      attempts: [],
    };
    invoke.mockResolvedValueOnce(view);
    expect(await port.read()).toEqual(view);
    expect(invoke).toHaveBeenLastCalledWith("get_byok_backup");
    const request = { expectedVersion: "current", policy: null };
    invoke.mockResolvedValueOnce({ ...view, version: "revoked" });
    expect((await port.update(request)).version).toBe("revoked");
    expect(invoke).toHaveBeenLastCalledWith("set_byok_backup", { request });
    invoke.mockResolvedValueOnce({ ...view, attempts: [{ outcome: "???" }] });
    await expect(port.read()).rejects.toThrow();
    const demo = createBrowserFeaturePorts().byokBackup;
    await expect(demo.read()).rejects.toThrow(NATIVE_ONLY_ERROR);
    await expect(demo.update(request)).rejects.toThrow(NATIVE_ONLY_ERROR);
  });

  it("uses closed Claude preview/apply commands and refuses new apply authority", async () => {
    const { createTauriFeaturePorts } = await import(
      "@/shared/platform/tauri/features"
    );
    const ports = createTauriFeaturePorts();
    const previewId = "11111111-1111-4111-8111-111111111111";
    const request = {
      name: "Claude",
      baseUrl: "https://claude.example.test",
      apiKey: "private",
      modelId: "fixture",
    };
    const preview = {
      contractVersion: 1,
      previewId,
      writeTargets: [],
      preservedPaths: ["~/.claude/settings.json", "~/.claude.json"],
    };
    invoke.mockResolvedValueOnce(preview);
    expect(await ports.providers.previewClaudeQuickSetup(request)).toEqual(
      preview,
    );
    expect(invoke).toHaveBeenLastCalledWith("preview_claude_quick_setup", {
      request,
    });
    const outcome = {
      contractVersion: 1,
      overall: "stale",
      providerState: "unchanged",
      files: [
        { target: "claude_settings", state: "notAttempted" },
        { target: "claude_mcp", state: "notAttempted" },
      ],
    };
    invoke.mockResolvedValueOnce(outcome);
    expect(
      await ports.providers.applyClaudeQuickSetupPreview({ previewId }),
    ).toEqual(outcome);
    expect(invoke).toHaveBeenLastCalledWith(
      "apply_claude_quick_setup_preview",
      { request: { previewId } },
    );
    invoke.mockClear();
    await expect(
      ports.providers.applyClaudeQuickSetupPreview({
        previewId,
        apiKey: "private",
      } as never),
    ).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
    invoke.mockResolvedValueOnce({ ...outcome, overall: "applied" });
    await expect(
      ports.providers.applyClaudeQuickSetupPreview({ previewId }),
    ).rejects.toThrow();
    invoke.mockClear();
    await expect(
      ports.providers.applyQuickSetupWithResult(request, "claude"),
    ).rejects.toThrow("请通过 Claude Code 模型设置保存配置");
    expect(invoke).not.toHaveBeenCalled();
    const browser = createBrowserFeaturePorts();
    await expect(
      browser.providers.previewClaudeQuickSetup(request),
    ).rejects.toThrow(NATIVE_ONLY_ERROR);
    await expect(
      browser.providers.applyClaudeQuickSetupPreview({ previewId }),
    ).rejects.toThrow(NATIVE_ONLY_ERROR);
  });

  it("wires provider add, update, and switch to *_with_result commands with snapshotId", async () => {
    const { createTauriFeaturePorts } = await import(
      "@/shared/platform/tauri/features"
    );
    const ports = createTauriFeaturePorts();
    const provider = {
      id: "provider-snap",
      name: "Snapshot Provider",
      settingsConfig: { env: { ANTHROPIC_MODEL: "claude-sonnet-4" } },
    };
    const addResult = {
      snapshotId: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaa1",
      value: true,
      liveConfigChanged: false,
      app: "claude" as const,
    };
    const updateResult = {
      snapshotId: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaa2",
      value: true,
      liveConfigChanged: true,
      app: "claude" as const,
    };
    const switchResult = {
      snapshotId: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaa3",
      value: { warnings: [] },
      liveConfigChanged: true,
      app: "claude" as const,
    };
    invoke
      .mockResolvedValueOnce(addResult)
      .mockResolvedValueOnce(updateResult)
      .mockResolvedValueOnce(switchResult);

    expect(await ports.providers.add("claude", provider)).toEqual(addResult);
    expect(await ports.providers.update("claude", provider)).toEqual(
      updateResult,
    );
    expect(await ports.providers.switch("claude", provider.id)).toEqual(
      switchResult,
    );
    expect(invoke.mock.calls).toEqual([
      [
        "add_provider_with_result",
        { app: "claude", provider, addToLive: false },
      ],
      ["update_provider_with_result", { app: "claude", provider }],
      ["switch_provider_with_result", { app: "claude", id: provider.id }],
    ]);
  });

  beforeEach(() => {
    invoke.mockReset();
    listen.mockReset();
  });

  it("partitions Prompt and Memory query keys by authoritative resource", async () => {
    const { featureKeys } = await import("@/shared/features/queries");
    expect(featureKeys.prompts("claude")).toEqual([
      "fyagent",
      "prompts",
      "claude",
      "list",
    ]);
    expect(featureKeys.prompts("codex")).not.toEqual(
      featureKeys.prompts("claude"),
    );
    expect(featureKeys.promptLiveFile("claude")).toEqual([
      "fyagent",
      "prompts",
      "claude",
      "live-file",
    ]);
    expect(featureKeys.memoryDocument("openclaw-memory")).not.toEqual(
      featureKeys.memoryDocument("hermes-memory"),
    );
    expect(featureKeys.dailyMemoryFile("2026-08-14.md")).toEqual([
      "fyagent",
      "memory",
      "daily",
      "file",
      "2026-08-14.md",
    ]);
    expect(featureKeys.dailyMemorySearch("release")).toEqual([
      "fyagent",
      "memory",
      "daily",
      "search",
      "release",
    ]);
  });

  it("keeps native observations unavailable in browsers and rejects writes", async () => {
    const ports = createBrowserFeaturePorts();
    await expect(ports.catalog.get()).rejects.toThrow(NATIVE_ONLY_ERROR);
    await expect(ports.experimentalSubscriptions.get()).rejects.toThrow(
      NATIVE_ONLY_ERROR,
    );
    await expect(
      ports.experimentalSubscriptions.setVisible(true),
    ).rejects.toThrow(NATIVE_ONLY_ERROR);
    await expect(
      ports.experimentalSubscriptions.accept({
        provider: "openai",
        target: "codex",
        accountId: `ma1:${"1".repeat(32)}`,
        riskVersion: "2026-04-v1",
      }),
    ).rejects.toThrow(NATIVE_ONLY_ERROR);
    await expect(ports.agentInstallReadiness.get("codex")).rejects.toThrow(
      NATIVE_ONLY_ERROR,
    );
    await expect(
      ports.changePlans.createCodexProviderSwitchPlan("provider-1"),
    ).rejects.toThrow(NATIVE_ONLY_ERROR);
    await expect(
      ports.changePlans.createCodexProviderUpsertPlan({
        name: "Gateway",
        baseUrl: "https://codex.example/v1",
        apiKey: "secret",
        modelId: "gpt-5",
      }),
    ).rejects.toThrow(NATIVE_ONLY_ERROR);
    await expect(
      ports.changePlans.createWorkBuddySavePlan({
        baseUrl: "https://api.example.test/v1",
        apiKey: "secret",
        allowNoApiKey: false,
        selectedModelIds: ["model-a"],
        manualModelIds: [],
        clearExistingApiKeys: false,
        expectedRevision: null,
      }),
    ).rejects.toThrow(NATIVE_ONLY_ERROR);
    await expect(
      ports.changePlans.applyChangePlan({
        planId: "plan-1",
        planDigest: "a".repeat(64),
      }),
    ).rejects.toThrow(NATIVE_ONLY_ERROR);
    await expect(ports.changePlans.cancelChangeJob("job-1")).rejects.toThrow(
      NATIVE_ONLY_ERROR,
    );
    await expect(ports.changePlans.getChangeJob("job-1")).rejects.toThrow(
      NATIVE_ONLY_ERROR,
    );
    await expect(ports.changePlans.listRecoverableChangeJobs()).rejects.toThrow(
      NATIVE_ONLY_ERROR,
    );
    await expect(
      ports.changePlans.readChangePlanReceipts({
        operation: "codex_provider_switch",
      }),
    ).rejects.toThrow(NATIVE_ONLY_ERROR);
    await expect(
      ports.changePlans.readChangePlanReceipts({
        operation: "workbuddy_models_save",
        planId: "plan-1",
      }),
    ).rejects.toThrow(NATIVE_ONLY_ERROR);
    await expect(ports.externalAgents.getStatus("qoderwork")).resolves.toEqual({
      agentId: "qoderwork",
      detected: null,
      running: null,
      version: null,
      installSource: null,
      capabilities: [
        {
          id: "app.detect",
          state: "unverified",
          reasonCode: "trusted_runtime_identity_unavailable",
        },
        {
          id: "app.launch",
          state: "unverified",
          reasonCode: "trusted_runtime_identity_unavailable",
        },
      ],
    });
    await expect(
      ports.externalAgents.launch("qoderwork", "home"),
    ).resolves.toMatchObject({ state: "unverified" });
    await expect(ports.qoderwork.getHooks()).rejects.toThrow(NATIVE_ONLY_ERROR);
    await expect(
      ports.externalMcp.validate("qoderwork", { mcpServers: {} }),
    ).rejects.toThrow(NATIVE_ONLY_ERROR);
    await expect(
      ports.traeWork.validateModelConfig({
        apiFormat: "openai_chat_completions",
        urlMode: "base_url",
        url: "https://example.test/v1",
        modelId: "model-a",
        apiKey: "secret",
        allowNoApiKey: false,
        allowLoopback: false,
        allowPrivateNetwork: false,
      }),
    ).rejects.toThrow(NATIVE_ONLY_ERROR);
    await expect(ports.traeWork.getModelIds()).rejects.toThrow(
      NATIVE_ONLY_ERROR,
    );
    await expect(ports.opencodeModels.getSnapshot()).rejects.toThrow(
      NATIVE_ONLY_ERROR,
    );
    await expect(ports.codexDesktop.getLocalStatus()).rejects.toThrow(
      NATIVE_ONLY_ERROR,
    );
    await expect(ports.codexDesktop.checkLatest(false)).rejects.toThrow(
      NATIVE_ONLY_ERROR,
    );
    await expect(ports.codexDesktop.getJob()).rejects.toThrow(
      NATIVE_ONLY_ERROR,
    );
    await expect(
      ports.codexDesktop.startInstall(installerReleaseId, confirmationId),
    ).rejects.toThrow(NATIVE_ONLY_ERROR);
    await expect(
      ports.codexDesktop.cancelInstall("fixture-job-001"),
    ).rejects.toThrow(NATIVE_ONLY_ERROR);
    await expect(ports.codexDesktop.launch()).rejects.toThrow(
      NATIVE_ONLY_ERROR,
    );
    await expect(ports.codexDesktop.openLogDirectory()).rejects.toThrow(
      NATIVE_ONLY_ERROR,
    );
    await expect(
      ports.codexDesktop.subscribeJobUpdates(vi.fn()),
    ).rejects.toThrow(NATIVE_ONLY_ERROR);
    await expect(ports.providers.getSummary("codex")).rejects.toThrow(
      NATIVE_ONLY_ERROR,
    );
    await expect(ports.workbuddy.getStatus()).rejects.toThrow(
      NATIVE_ONLY_ERROR,
    );
    await expect(ports.workbuddy.getModelIds()).rejects.toThrow(
      NATIVE_ONLY_ERROR,
    );
    await expect(ports.skills.getInstalled()).resolves.toEqual([]);
    await expect(ports.mcp.getAll()).resolves.toEqual({});
    await expect(ports.prompts.getAll("claude")).rejects.toThrow(
      NATIVE_ONLY_ERROR,
    );
    await expect(ports.prompts.getCurrentFileContent("codex")).rejects.toThrow(
      NATIVE_ONLY_ERROR,
    );
    await expect(
      ports.prompts.upsert("gemini", {
        id: "prompt-a",
        name: "Prompt A",
        content: "content",
        enabled: false,
      }),
    ).rejects.toThrow(NATIVE_ONLY_ERROR);
    await expect(ports.prompts.delete("grokbuild", "prompt-a")).rejects.toThrow(
      NATIVE_ONLY_ERROR,
    );
    await expect(ports.prompts.enable("opencode", "prompt-a")).rejects.toThrow(
      NATIVE_ONLY_ERROR,
    );
    await expect(ports.prompts.importFromFile("openclaw")).rejects.toThrow(
      NATIVE_ONLY_ERROR,
    );
    await expect(ports.memory.readDocument("openclaw-memory")).rejects.toThrow(
      NATIVE_ONLY_ERROR,
    );
    await expect(ports.memory.getHermesLimits()).rejects.toThrow(
      NATIVE_ONLY_ERROR,
    );
    await expect(ports.memory.listDailyFiles()).rejects.toThrow(
      NATIVE_ONLY_ERROR,
    );
    await expect(ports.memory.searchDailyFiles("release")).rejects.toThrow(
      NATIVE_ONLY_ERROR,
    );
    await expect(ports.settings.get()).resolves.toEqual({});
    await expect(
      ports.providers.applyQuickSetupWithResult(
        {
          name: "Draft",
          baseUrl: "https://example.test/v1",
          apiKey: "key",
          modelId: "model",
        },
        "codex",
      ),
    ).rejects.toThrow(NATIVE_ONLY_ERROR);
    await expect(
      ports.workbuddy.fetchModels({
        baseUrl: "https://example.test/v1",
        apiKey: "test-key",
        allowNoApiKey: false,
      }),
    ).rejects.toThrow(NATIVE_ONLY_ERROR);
    await expect(ports.mcp.importFromApps()).rejects.toThrow(NATIVE_ONLY_ERROR);
    await expect(
      ports.providers.checkReachability("https://example.test"),
    ).rejects.toThrow(NATIVE_ONLY_ERROR);
    await expect(
      ports.workbuddy.checkReachability("https://example.test"),
    ).rejects.toThrow(NATIVE_ONLY_ERROR);
    await expect(
      ports.opencodeModels.checkReachability("https://example.test"),
    ).rejects.toThrow(NATIVE_ONLY_ERROR);
    await expect(
      ports.providers.checkModel({
        requestId: probeRequestId,
        app: "claude",
        baseUrl: "https://example.test",
        apiKey: "key",
        modelId: "model",
      }),
    ).rejects.toThrow(NATIVE_ONLY_ERROR);
  });

  it("uses exact Agent, Provider, and WorkBuddy commands and validates Provider summaries", async () => {
    const { createTauriFeaturePorts } = await import(
      "@/shared/platform/tauri/features"
    );
    const sentinelSecret = "SENTINEL-PROVIDER-SECRET";
    invoke.mockImplementation(async (command: string) => {
      if (command === "get_agent_catalog") return catalogFixture();
      if (command === "get_provider_summary") {
        return {
          providers: {
            "provider-a": {
              id: "provider-a",
              name: "Provider A",
              writeTargets: [
                {
                  path: "~/.codex/config.toml",
                  backupPath: "~/.codex/config.toml.fyagent.backup",
                  exists: true,
                },
              ],
            },
          },
          currentId: "provider-a",
          writeTargets: [
            {
              path: "~/.codex/config.toml",
              backupPath: "~/.codex/config.toml.fyagent.backup",
              exists: true,
            },
          ],
        };
      }
      if (command === "get_workbuddy_status") {
        return {
          path: "~/.workbuddy/models.json",
          backupPath: "~/.workbuddy/models.json.backup",
          exists: true,
          modelCount: 1,
          revision: "opaque-revision",
          backupExists: false,
          format: "legacyArray",
        };
      }
      if (command === "get_workbuddy_model_ids") {
        return { ids: ["model-a"], revision: "opaque-revision" };
      }
      if (command === "fetch_workbuddy_models") {
        return { models: ["model-a"], truncated: false };
      }
      if (command === "save_workbuddy_models") {
        return {
          state: "saved",
          revision: "next-revision",
          modelCount: 1,
          createdEntries: 1,
          updatedEntries: 0,
        };
      }
      if (command === "stream_check_url") {
        return {
          status: "operational",
          success: true,
          message: "Reachable",
          responseTimeMs: 12,
          httpStatus: 200,
          modelUsed: "",
          testedAt: 1,
          retryCount: 0,
        };
      }
      if (command === "stream_check_model") {
        return {
          requestId: probeRequestId,
          terminal: "completed",
          requestCount: 1,
          inputMode: "compatibility",
          status: "failed",
          success: false,
          message: "HTTP 401: invalid api key",
          responseTimeMs: 18,
          httpStatus: 401,
          modelUsed: "model-a",
          testedAt: 1,
          retryCount: 0,
        };
      }
      return {
        value: { warnings: [] },
        liveConfigChanged: false,
        app: "codex",
      };
    });

    const ports = createTauriFeaturePorts();
    const request = {
      name: "Quick setup",
      baseUrl: "https://example.test/v1",
      apiKey: "mutation-only-key",
      modelId: "model-a",
    };
    const fetchRequest = {
      baseUrl: "https://example.test/v1",
      apiKey: "workbuddy-key",
      allowNoApiKey: false,
    };
    const saveRequest = {
      ...fetchRequest,
      selectedModelIds: ["model-a"],
      manualModelIds: [],
      clearExistingApiKeys: false,
      expectedRevision: "opaque-revision",
      overwriteToken: "opaque-token",
    };

    await ports.catalog.get();
    const summary = await ports.providers.getSummary("codex");
    await ports.providers.applyQuickSetupWithResult(request, "codex");
    await ports.workbuddy.getStatus();
    await ports.workbuddy.getModelIds();
    await ports.workbuddy.fetchModels(fetchRequest);
    await ports.workbuddy.saveModels(saveRequest);
    await expect(
      ports.providers.checkReachability("https://example.test/v1"),
    ).resolves.toEqual({
      success: true,
      status: "operational",
      message: "Reachable",
      responseTimeMs: 12,
      httpStatus: 200,
    });
    await expect(
      ports.providers.checkModel({
        requestId: probeRequestId,
        app: "codex",
        baseUrl: "https://example.test/v1",
        apiKey: "mutation-only-key",
        modelId: "model-a",
      }),
    ).resolves.toEqual({
      success: false,
      status: "failed",
      message: "HTTP 401: invalid api key",
      responseTimeMs: 18,
      httpStatus: 401,
      modelUsed: "model-a",
      requestId: probeRequestId,
      terminal: "completed",
      requestCount: 1,
      inputMode: "compatibility",
      retryCount: 0,
      errorCategory: null,
    });

    expect(summary.providers).toEqual({
      "provider-a": {
        id: "provider-a",
        name: "Provider A",
        writeTargets: [
          {
            path: "~/.codex/config.toml",
            backupPath: "~/.codex/config.toml.fyagent.backup",
            exists: true,
          },
        ],
      },
    });
    expect(JSON.stringify(summary)).not.toContain(sentinelSecret);
    expect(summary.providers["provider-a"]).not.toHaveProperty(
      "settingsConfig",
    );
    expect(invoke.mock.calls).toEqual([
      ["get_agent_catalog"],
      ["get_provider_summary", { app: "codex" }],
      ["apply_provider_quick_setup_with_result", { request, app: "codex" }],
      ["get_workbuddy_status"],
      ["get_workbuddy_model_ids"],
      ["fetch_workbuddy_models", { request: fetchRequest }],
      ["save_workbuddy_models", { request: saveRequest }],
      ["stream_check_url", { baseUrl: "https://example.test/v1" }],
      [
        "stream_check_model",
        {
          requestId: probeRequestId,
          app: "codex",
          baseUrl: "https://example.test/v1",
          apiKey: "mutation-only-key",
          modelId: "model-a",
        },
      ],
    ]);
  });

  it("rejects OpenCode snapshots without native edit eligibility", async () => {
    const { createTauriFeaturePorts } = await import(
      "@/shared/platform/tauri/features"
    );
    const provider = { id: "builtin", name: "Builtin", modelIds: ["m"] };
    for (const candidate of [provider, { ...provider, editable: "true" }]) {
      invoke.mockResolvedValueOnce({
        providers: [candidate],
        revision: "r1",
        path: "opencode.json",
        backupPath: "opencode.json.backup",
        exists: true,
      });
      await expect(
        createTauriFeaturePorts().opencodeModels.getSnapshot(),
      ).rejects.toThrow("OpenCode model snapshot is unavailable");
    }
  });

  it("uses exact TRAE observation and OpenCode model commands", async () => {
    const { createTauriFeaturePorts } = await import(
      "@/shared/platform/tauri/features"
    );
    invoke.mockImplementation(async (command: string) => {
      if (command === "get_traework_model_ids") {
        return {
          modelIds: ["model-a"],
          revision: "trae-rev",
          truncated: false,
        };
      }
      if (command === "get_opencode_model_snapshot") {
        return {
          canEditProviders: true,
          providers: [
            {
              id: "gateway",
              name: "Gateway",
              modelIds: ["model-a"],
              editable: true,
            },
          ],
          revision: "oc-rev",
          path: "~/.config/opencode/opencode.json",
          backupPath: "~/.config/opencode/opencode.json.backup",
          exists: true,
        };
      }
      if (command === "fetch_opencode_provider_models") {
        return { models: [{ id: "model-a" }], truncated: false };
      }
      if (command === "save_opencode_models") {
        return {
          state: "saved",
          revision: "oc-rev-2",
          snapshotId: "8a763938-8073-4948-9f72-e552ffbed23f",
          modelCount: 1,
          createdEntries: 1,
          updatedEntries: 0,
        };
      }
      if (command === "stream_check_url") {
        return {
          status: "operational",
          success: true,
          message: "Reachable",
          responseTimeMs: 12,
          httpStatus: 200,
          modelUsed: "",
          testedAt: 1,
          retryCount: 0,
        };
      }
      if (command === "stream_check_model") {
        return {
          requestId: probeRequestId,
          terminal: "completed",
          requestCount: 1,
          inputMode: "compatibility",
          status: "failed",
          success: false,
          message: "HTTP 401: invalid api key",
          responseTimeMs: 18,
          httpStatus: 401,
          modelUsed: "model-a",
          testedAt: 1,
          retryCount: 0,
        };
      }
      throw new Error(`unexpected command ${command}`);
    });

    const ports = createTauriFeaturePorts();
    const openCodeFetch = {
      baseUrl: "https://example.test/v1",
      apiKey: "oc-key",
      allowNoApiKey: false,
    };

    await expect(ports.traeWork.getModelIds()).resolves.toEqual({
      modelIds: ["model-a"],
      revision: "trae-rev",
      truncated: false,
    });
    await expect(ports.opencodeModels.getSnapshot()).resolves.toEqual({
      canEditProviders: true,
      providers: [
        {
          id: "gateway",
          name: "Gateway",
          modelIds: ["model-a"],
          editable: true,
        },
      ],
      revision: "oc-rev",
      path: "~/.config/opencode/opencode.json",
      backupPath: "~/.config/opencode/opencode.json.backup",
      exists: true,
    });
    await ports.opencodeModels.fetchProviderModels(openCodeFetch);
    const savedOpenCode = await ports.opencodeModels.saveModels({
      providerId: "gateway",
      providerName: "Gateway",
      baseUrl: openCodeFetch.baseUrl,
      apiKey: openCodeFetch.apiKey,
      selectedModelIds: ["model-a"],
      expectedRevision: "oc-rev",
    });
    expect(savedOpenCode).toMatchObject({
      state: "saved",
      snapshotId: "8a763938-8073-4948-9f72-e552ffbed23f",
    });
    await expect(
      ports.opencodeModels.checkReachability("https://example.test/v1"),
    ).resolves.toEqual({
      success: true,
      status: "operational",
      message: "Reachable",
      responseTimeMs: 12,
      httpStatus: 200,
    });
    await expect(
      ports.opencodeModels.checkModel({
        requestId: probeRequestId,
        app: "opencode",
        baseUrl: "https://example.test/v1",
        apiKey: "oc-key",
        modelId: "model-a",
      }),
    ).resolves.toEqual({
      success: false,
      status: "failed",
      message: "HTTP 401: invalid api key",
      responseTimeMs: 18,
      httpStatus: 401,
      modelUsed: "model-a",
      requestId: probeRequestId,
      terminal: "completed",
      requestCount: 1,
      inputMode: "compatibility",
      retryCount: 0,
      errorCategory: null,
    });

    expect(invoke.mock.calls).toEqual([
      ["get_traework_model_ids"],
      ["get_opencode_model_snapshot"],
      ["fetch_opencode_provider_models", { request: openCodeFetch }],
      [
        "save_opencode_models",
        {
          request: {
            providerId: "gateway",
            providerName: "Gateway",
            baseUrl: openCodeFetch.baseUrl,
            apiKey: openCodeFetch.apiKey,
            selectedModelIds: ["model-a"],
            expectedRevision: "oc-rev",
          },
        },
      ],
      ["stream_check_url", { baseUrl: "https://example.test/v1" }],
      [
        "stream_check_model",
        {
          requestId: probeRequestId,
          app: "opencode",
          baseUrl: "https://example.test/v1",
          apiKey: "oc-key",
          modelId: "model-a",
        },
      ],
    ]);
  });

  it("accepts only saved OpenCode identity and revision fields without exposing saved credentials", async () => {
    const { createTauriFeaturePorts } = await import(
      "@/shared/platform/tauri/features"
    );
    const ports = createTauriFeaturePorts();
    invoke.mockResolvedValue({
      models: [{ id: "grok-4.7" }],
      truncated: false,
    });
    const request = {
      providerId: "vibekey-exact",
      expectedRevision: "revision-1",
      baseUrl: "",
      apiKey: "",
      allowNoApiKey: false,
    };
    await expect(
      ports.opencodeModels.fetchProviderModels(request),
    ).resolves.toEqual({ models: [{ id: "grok-4.7" }], truncated: false });
    expect(invoke).toHaveBeenCalledExactlyOnceWith(
      "fetch_opencode_provider_models",
      { request },
    );
    for (const extra of [
      { providerId: " " },
      { providerId: 42 },
      { expectedRevision: 42 },
      { provider: { options: { apiKey: "private" } } },
      { path: "/private/config.json" },
      { includeApiKey: true },
      { connection: { baseUrl: "https://untrusted.test" } },
    ]) {
      await expect(
        ports.opencodeModels.fetchProviderModels(
          Object.assign({}, request, extra),
        ),
      ).rejects.toThrow("OpenCode model request is invalid");
    }
    expect(invoke).toHaveBeenCalledOnce();
    invoke.mockResolvedValue({
      providers: [
        {
          id: "vibekey-exact",
          name: "VibeKey",
          editable: true,
          modelIds: ["grok-4.6"],
          apiKey: "private-saved-key",
        },
      ],
      revision: "revision-1",
      path: "opencode.json",
      backupPath: "opencode.json.backup",
      exists: true,
    });
    await expect(ports.opencodeModels.getSnapshot()).rejects.toThrow(
      "OpenCode model snapshot is unavailable",
    );
  });

  it("rejects a Provider map whose key and public ID disagree", async () => {
    const { createTauriFeaturePorts } = await import(
      "@/shared/platform/tauri/features"
    );
    invoke.mockResolvedValue({
      providers: {
        "provider-map-key": {
          id: "different-provider-id",
          name: "Mismatched Provider",
        },
      },
      currentId: "provider-map-key",
      writeTargets: [],
    });

    await expect(
      createTauriFeaturePorts().providers.getSummary("codex"),
    ).rejects.toThrow("Provider public summary is unavailable");
  });

  it("decodes only the exact Agent catalog v5 wire contract", async () => {
    const { createTauriFeaturePorts } = await import(
      "@/shared/platform/tauri/features"
    );
    const ports = createTauriFeaturePorts();
    const expected = catalogFixture();
    invoke.mockResolvedValueOnce(expected);
    await expect(ports.catalog.get()).resolves.toEqual(expected);

    const invalidPayloads: unknown[] = [];

    const legacy = structuredClone(expected);
    Object.assign(legacy, { contractVersion: 4 });
    invalidPayloads.push(legacy);

    const future = structuredClone(expected);
    Object.assign(future, {
      contractVersion: AGENT_CATALOG_CONTRACT_VERSION + 1,
    });
    invalidPayloads.push(future);

    const invalidDate = structuredClone(expected);
    Object.assign(invalidDate, { reviewedAt: "2026-02-30" });
    invalidPayloads.push(invalidDate);

    const extraTopLevelKey = structuredClone(expected);
    Object.assign(extraTopLevelKey, { officialUrl: "https://example.test" });
    invalidPayloads.push(extraTopLevelKey);

    const wrongAgentOrder = structuredClone(expected);
    wrongAgentOrder.agents.reverse();
    invalidPayloads.push(wrongAgentOrder);

    const unknownVariant = structuredClone(expected);
    Object.assign(unknownVariant.agents[0], { variantId: "qoderwork-global" });
    invalidPayloads.push(unknownVariant);

    const unknownCapabilityMode = structuredClone(expected);
    Object.assign(unknownCapabilityMode.agents[0].capabilities[0], {
      mode: "available",
    });
    invalidPayloads.push(unknownCapabilityMode);

    const unknownCapability = structuredClone(expected);
    Object.assign(unknownCapability.agents[0].capabilities[0], {
      id: "models.execute",
    });
    invalidPayloads.push(unknownCapability);

    const unknownReason = structuredClone(expected);
    Object.assign(unknownReason.agents[0].capabilities[0], {
      reasonCode: "legacy_reason",
    });
    invalidPayloads.push(unknownReason);

    const unknownEvidence = structuredClone(expected);
    Object.assign(unknownEvidence.agents[0].capabilities[0], {
      evidenceIds: ["unknown_evidence"],
    });
    invalidPayloads.push(unknownEvidence);

    const duplicateEvidence = structuredClone(expected);
    duplicateEvidence.agents[0].capabilities[0].evidenceIds = [
      "p0_scope",
      "p0_scope",
    ];
    invalidPayloads.push(duplicateEvidence);

    const extraEntryKey = structuredClone(expected);
    Object.assign(extraEntryKey.agents[0], { status: "legacy" });
    invalidPayloads.push(extraEntryKey);

    const emptyLabel = structuredClone(expected);
    emptyLabel.agents[0].officialLinks[0].label = "";
    invalidPayloads.push(emptyLabel);

    for (const url of [
      "http://qoder.com.cn/qoderwork",
      "https://user@qoder.com.cn/qoderwork",
      "https://qoder.com.cn/qoderwork?source=test",
      "https://qoder.com.cn/qoderwork#fragment",
    ]) {
      const invalidUrl = structuredClone(expected);
      invalidUrl.agents[0].officialLinks[0].url = url;
      invalidPayloads.push(invalidUrl);
    }

    const duplicateProductLink = structuredClone(expected);
    duplicateProductLink.agents[0].officialLinks.push({
      ...duplicateProductLink.agents[0].officialLinks[0],
    });
    invalidPayloads.push(duplicateProductLink);

    const codexExternalLink = structuredClone(expected);
    codexExternalLink.agents[4].officialLinks.push({
      id: "product",
      label: "Codex product",
      url: "https://example.test/codex",
    });
    invalidPayloads.push(codexExternalLink);

    const reversedOpenCodeLinks = structuredClone(expected);
    reversedOpenCodeLinks.agents[6].officialLinks.reverse();
    invalidPayloads.push(reversedOpenCodeLinks);

    const legacyClaudeCliLinks = structuredClone(expected);
    legacyClaudeCliLinks.agents[5].officialLinks = [
      {
        id: "cli",
        label: "Claude Code CLI",
        url: "https://docs.anthropic.com/en/docs/claude-code/getting-started",
      },
      {
        id: "desktop",
        label: "Claude Desktop",
        url: "https://claude.com/download",
      },
    ];
    invalidPayloads.push(legacyClaudeCliLinks);

    const legacyClaudeDesktopLink = structuredClone(expected);
    legacyClaudeDesktopLink.agents[5].officialLinks = [
      {
        id: "desktop",
        label: "Claude Desktop",
        url: "https://claude.com/download",
      },
    ];
    invalidPayloads.push(legacyClaudeDesktopLink);

    const legacyOpenCodeCliLinks = structuredClone(expected);
    legacyOpenCodeCliLinks.agents[6].officialLinks = [
      {
        id: "product",
        label: "打开 OpenCode 官方页面",
        url: "https://opencode.ai",
      },
      {
        id: "cli",
        label: "OpenCode CLI",
        url: "https://opencode.ai/docs/cli",
      },
    ];
    invalidPayloads.push(legacyOpenCodeCliLinks);

    for (const payload of invalidPayloads) {
      invoke.mockResolvedValueOnce(payload);
      await expect(ports.catalog.get()).rejects.toThrow(
        "Agent catalog is unavailable",
      );
    }
  });

  it("uses exact runtime and Qoder Hooks IPC and rejects excess wire fields", async () => {
    const { createTauriFeaturePorts } = await import(
      "@/shared/platform/tauri/features"
    );
    const status = {
      agentId: "qoderwork",
      detected: null,
      running: null,
      version: null,
      installSource: null,
      capabilities: [
        {
          id: "app.detect",
          state: "unverified",
          reasonCode: "trusted_runtime_identity_unavailable",
        },
        {
          id: "app.launch",
          state: "unverified",
          reasonCode: "trusted_runtime_identity_unavailable",
        },
      ],
    };
    const launch = {
      agentId: "qoderwork",
      destination: "hooks",
      state: "unverified",
      reasonCode: "trusted_runtime_identity_unavailable",
    };
    const snapshot: QoderWorkHooksSnapshot = {
      revision: "opaque-revision",
      exists: true,
      groups: [
        {
          event: "PreToolUse",
          matcher: "Bash",
          hooks: [{ type: "command", command: "review-command", timeout: 30 }],
        },
      ],
      restartRequired: true,
      supportedStructure: true,
    };
    invoke
      .mockResolvedValueOnce(status)
      .mockResolvedValueOnce(launch)
      .mockResolvedValueOnce(snapshot)
      .mockResolvedValueOnce({ state: "saved", snapshot });
    const ports = createTauriFeaturePorts();
    const request: SaveQoderWorkHooksRequest = {
      expectedRevision: "opaque-revision",
      groups: snapshot.groups,
    };

    await expect(ports.externalAgents.getStatus("qoderwork")).resolves.toEqual(
      status,
    );
    await expect(
      ports.externalAgents.launch("qoderwork", "hooks"),
    ).resolves.toEqual(launch);
    await expect(ports.qoderwork.getHooks()).resolves.toEqual(snapshot);
    await expect(ports.qoderwork.saveHooks(request)).resolves.toEqual({
      state: "saved",
      snapshot,
    });
    expect(invoke.mock.calls).toEqual([
      ["get_external_agent_status", { agentId: "qoderwork" }],
      ["launch_external_agent", { agentId: "qoderwork", destination: "hooks" }],
      ["get_qoderwork_hooks"],
      ["save_qoderwork_hooks", { request }],
    ]);

    invoke.mockResolvedValueOnce({ ...status, executable: "QoderWork.exe" });
    await expect(ports.externalAgents.getStatus("qoderwork")).rejects.toThrow(
      "External agent status is unavailable",
    );
    invoke.mockResolvedValueOnce({
      ...snapshot,
      groups: [{ ...snapshot.groups[0], event: "UnknownEvent" }],
    });
    await expect(ports.qoderwork.getHooks()).rejects.toThrow(
      "QoderWork Hooks are unavailable",
    );
  });

  it("uses exact MCP and two-stage TRAE IPC while keeping validation results secret-free", async () => {
    const { createTauriFeaturePorts } = await import(
      "@/shared/platform/tauri/features"
    );
    const requestId = "123e4567-e89b-42d3-a456-426614174000";
    const sentinel = "MCP-SECRET-SENTINEL-814";
    const config = {
      mcpServers: {
        demo: {
          command: "demo",
          env: { DEMO_TOKEN: sentinel },
        },
      },
    };
    const mcpResult = {
      agentId: "trae-work",
      valid: true,
      findings: [
        {
          serverId: "demo",
          transport: "stdio",
          reasonCodes: ["TRAE_MCP_SERVER_VALID"],
          executableAvailable: true,
          hasSecrets: true,
        },
      ],
      redactedTemplate: {
        mcpServers: {
          demo: { command: "demo", env: { DEMO_TOKEN: "<redacted>" } },
        },
      },
    };
    const request = {
      apiFormat: "openai_chat_completions",
      urlMode: "base_url",
      url: "https://gateway.example.test/v1",
      modelId: "model-a",
      apiKey: "short-lived-key",
      allowNoApiKey: false,
      allowLoopback: false,
      allowPrivateNetwork: false,
    } as const;
    const validation = {
      requestId,
      state: "valid",
      reasonCode: "TRAE_MODEL_CONFIG_VALID",
      durationBucket: "lt_1s",
      statusClass: null,
    };
    const probe = {
      requestId,
      state: "reachable",
      reasonCode: "TRAE_ENDPOINT_REACHABLE",
      durationBucket: "1s_to_3s",
      statusClass: "2xx",
    };
    const cancel = { requestId, cancelled: true };
    invoke
      .mockResolvedValueOnce(mcpResult)
      .mockResolvedValueOnce(validation)
      .mockResolvedValueOnce(probe)
      .mockResolvedValueOnce(cancel);
    const ports = createTauriFeaturePorts();

    const sanitized = await ports.externalMcp.validate("trae-work", config);
    await expect(ports.traeWork.validateModelConfig(request)).resolves.toEqual(
      validation,
    );
    await expect(
      ports.traeWork.testModelEndpoint(requestId, request),
    ).resolves.toEqual(probe);
    await expect(
      ports.traeWork.cancelModelEndpoint(requestId),
    ).resolves.toEqual(cancel);
    expect(JSON.stringify(sanitized)).not.toContain(sentinel);
    expect(invoke.mock.calls).toEqual([
      ["validate_external_mcp_config", { agentId: "trae-work", config }],
      ["validate_traework_model_config", { request }],
      ["test_traework_model_endpoint", { requestId, request }],
      ["cancel_traework_model_endpoint", { requestId }],
    ]);

    invoke.mockResolvedValueOnce({
      ...mcpResult,
      redactedTemplate: config,
    });
    await expect(
      ports.externalMcp.validate("trae-work", config),
    ).rejects.toThrow("External MCP validation result is unavailable");

    invoke.mockResolvedValueOnce({ ...probe, state: "future_state" });
    await expect(
      ports.traeWork.testModelEndpoint(requestId, request),
    ).rejects.toThrow("TRAE endpoint result is unavailable");
  });

  it("validates Codex Desktop results and uses only the exact installer IPC", async () => {
    const unlisten = vi.fn();
    let eventHandler: ((event: { payload: unknown }) => void) | undefined;
    listen.mockImplementation(
      async (
        _eventName: string,
        handler: (event: { payload: unknown }) => void,
      ) => {
        eventHandler = handler;
        return unlisten;
      },
    );
    invoke.mockImplementation(async (command: string) => {
      switch (command) {
        case "codex_desktop_get_local_status":
          return installerLocal;
        case "codex_desktop_check_latest":
          return installerRemote;
        case "codex_desktop_get_job":
          return null;
        case "codex_desktop_prepare_install":
          return codexInstallPreflightFixture(installerReleaseId);
        case "codex_desktop_start_install":
          return installerJob("checking", 1);
        case "codex_desktop_cancel_install":
          return installerJob("cancelled", 2);
        case "codex_desktop_launch":
        case "codex_desktop_open_log_directory":
          return undefined;
        default:
          throw new Error(`Unexpected command: ${command}`);
      }
    });

    const { createTauriFeaturePorts } = await import(
      "@/shared/platform/tauri/features"
    );
    const ports = createTauriFeaturePorts();
    await expect(ports.codexDesktop.getLocalStatus()).resolves.toEqual(
      installerLocal,
    );
    await expect(ports.codexDesktop.checkLatest(true)).resolves.toEqual(
      installerRemote,
    );
    await expect(ports.codexDesktop.getJob()).resolves.toBeNull();
    await expect(
      ports.codexDesktop.prepareInstall(installerReleaseId),
    ).resolves.toEqual(codexInstallPreflightFixture(installerReleaseId));
    await expect(
      ports.codexDesktop.startInstall(installerReleaseId, confirmationId),
    ).resolves.toEqual(installerJob("checking", 1));
    await expect(
      ports.codexDesktop.cancelInstall("fixture-job-001"),
    ).resolves.toEqual(installerJob("cancelled", 2));
    await expect(ports.codexDesktop.launch()).resolves.toBeUndefined();
    await expect(
      ports.codexDesktop.openLogDirectory(),
    ).resolves.toBeUndefined();

    expect(invoke.mock.calls).toEqual([
      ["codex_desktop_get_local_status"],
      ["codex_desktop_check_latest", { force: true }],
      ["codex_desktop_get_job"],
      [
        "codex_desktop_prepare_install",
        { request: { expectedReleaseId: installerReleaseId } },
      ],
      [
        "codex_desktop_start_install",
        { request: { expectedReleaseId: installerReleaseId, confirmationId } },
      ],
      ["codex_desktop_cancel_install", { jobId: "fixture-job-001" }],
      ["codex_desktop_launch"],
      ["codex_desktop_open_log_directory"],
    ]);
    expect(JSON.stringify(invoke.mock.calls[3])).not.toMatch(
      /url|path|hash|scope|bypass/i,
    );

    const onSnapshot = vi.fn();
    const cleanup = await ports.codexDesktop.subscribeJobUpdates(onSnapshot);
    expect(listen).toHaveBeenCalledWith(
      "codex-desktop-installer://job-updated",
      expect.any(Function),
    );
    const failedSnapshot = installerJob("failed", 3);
    eventHandler?.({ payload: failedSnapshot });
    expect(onSnapshot).toHaveBeenCalledWith(failedSnapshot);

    const invalidErrorSnapshot = structuredClone(failedSnapshot);
    Object.assign(invalidErrorSnapshot.error?.details ?? {}, {
      redactedMessage: 503,
    });
    expect(() => eventHandler?.({ payload: invalidErrorSnapshot })).toThrow(
      CODEX_DESKTOP_PAYLOAD_ERROR,
    );
    expect(onSnapshot).toHaveBeenCalledTimes(1);
    cleanup();
    expect(unlisten).toHaveBeenCalledTimes(1);
  });

  it("rejects invalid Codex Desktop requests and payloads before React sees them", async () => {
    const { createTauriFeaturePorts } = await import(
      "@/shared/platform/tauri/features"
    );
    const ports = createTauriFeaturePorts();

    await expect(
      ports.codexDesktop.startInstall(
        "https://example.test/release.msix",
        confirmationId,
      ),
    ).rejects.toThrow(CODEX_DESKTOP_PAYLOAD_ERROR);
    await expect(ports.codexDesktop.cancelInstall(" job-001 ")).rejects.toThrow(
      "Codex desktop installer request is invalid",
    );
    expect(invoke).not.toHaveBeenCalled();

    invoke.mockResolvedValueOnce({ ...installerLocal, unexpected: true });
    await expect(ports.codexDesktop.getLocalStatus()).rejects.toThrow(
      CODEX_DESKTOP_PAYLOAD_ERROR,
    );

    invoke.mockResolvedValueOnce({
      ...installerRemote,
      checkedAt: "2026-08-14",
    });
    await expect(ports.codexDesktop.checkLatest(false)).rejects.toThrow(
      CODEX_DESKTOP_PAYLOAD_ERROR,
    );

    invoke.mockResolvedValueOnce({
      ...installerJob("checking"),
      sequence: Number.NaN,
    });
    await expect(ports.codexDesktop.getJob()).rejects.toThrow(
      CODEX_DESKTOP_PAYLOAD_ERROR,
    );
  });

  it("reads discovery previews through native commands and preserves nullable metadata", async () => {
    const { createTauriFeaturePorts } = await import(
      "@/shared/platform/tauri/features"
    );
    const { skills } = createTauriFeaturePorts();
    const request = { sourceType: "skillhub", slug: "example" } as const;
    const preview = {
      name: "Example",
      summary: "",
      sourceType: "skillhub",
      sourceRepo: null,
      sourceUrl: "https://skillhub.cn/skills/example",
      author: null,
      version: null,
      trustLevel: "community",
      compatibleApps: ["gemini", "hermes"],
      previewMarkdown: "Instructions",
      files: ["SKILL.md"],
      contentStatus: "full",
      notice: null,
    };
    invoke
      .mockResolvedValueOnce([])
      .mockResolvedValueOnce(preview)
      .mockResolvedValueOnce({ query: "example", skills: [], totalCount: 0 });
    expect(await skills.getCuratedScenes()).toEqual([]);
    expect(await skills.previewDiscoverableSkill(request)).toEqual(preview);
    expect((await skills.searchSkillsSh("example", 21, 0)).totalCount).toBe(0);
    expect(invoke.mock.calls).toEqual([
      ["get_curated_skill_scenes"],
      ["preview_discoverable_skill", { request }],
      ["search_skills_sh", { query: "example", limit: 21, offset: 0 }],
    ]);
    for (const invalid of [
      { ...preview, sourceType: "unknown" },
      { ...preview, sourceRepo: undefined },
      { ...preview, installed: true },
    ]) {
      invoke.mockResolvedValueOnce(invalid);
      await expect(skills.previewDiscoverableSkill(request)).rejects.toThrow();
    }
    await expect(
      createBrowserFeaturePorts().skills.previewDiscoverableSkill(request),
    ).rejects.toThrow(NATIVE_ONLY_ERROR);
  });

  it("uses exact existing Tauri commands and camelCase payloads", async () => {
    const { createTauriFeaturePorts } = await import(
      "@/shared/platform/tauri/features"
    );
    invoke.mockImplementation(
      async (command: string, args?: Parameters<typeof mockConfigWrite>[1]) => {
        const result = mockConfigWrite(command, args);
        if (result) return result;
        if (command === "get_mcp_servers") return {};
        if (
          command === "get_installed_skills" ||
          command === "scan_unmanaged_skills"
        )
          return [];
        if (command === "import_mcp_from_apps")
          return {
            contractVersion: 1,
            projectionFailed: 0,
            projectionFailures: [],
            sources: MCP_IMPORT_SOURCES.map((source) => ({
              source: source.id,
              added: 0,
              assignmentChanged: 0,
              unchanged: 0,
              disabledSkipped: 0,
              failureCode: null,
            })),
          };
        return undefined;
      },
    );
    const ports = createTauriFeaturePorts();
    const skill = {
      key: "owner/repo:skill-a",
      name: "Skill A",
      description: "A",
      directory: "skill-a",
      repoOwner: "owner",
      repoName: "repo",
      repoBranch: "main",
    };
    const repo = {
      owner: "owner",
      name: "repo",
      branch: "main",
      enabled: true,
    };
    const server = {
      id: "server-a",
      name: "Server A",
      server: { type: "stdio" as const, command: "npx" },
      apps: {
        qoderwork: false,
        "trae-work": false,
        workbuddy: false,
        grokbuild: false,
        codex: false,
        claude: true,
        opencode: false,
      },
    };
    const skillApps = {
      ...server.apps,
      qoderwork: false,
      "trae-work": false,
    };
    await ports.skills.getInstalled();
    await ports.skills.getBackups();
    await ports.skills.deleteBackup("backup-a");
    await ports.skills.install(skill, "claude");
    await ports.skills.uninstall("skill-a");
    await ports.skills.restoreBackup("backup-a", "opencode");
    await ports.skills.toggleApp("skill-a", "codex", true);
    await ports.skills.scanUnmanaged();
    await ports.skills.importFromApps([
      { directory: "skill-a", apps: skillApps },
    ]);
    await ports.skills.discoverPage({
      query: "",
      status: "all",
      limit: 20,
      offset: 0,
    });
    await ports.skills.checkUpdates();
    await ports.skills.update("skill-a");
    await ports.skills.migrateStorage("unified");
    await ports.skills.searchSkillHub("飞书", 21, 42, "office-efficiency");
    await ports.skills.installSkillHub("tencent-docs", "claude");
    await ports.skills.getRepos();
    await ports.skills.addRepo(repo);
    await ports.skills.removeRepo("owner", "repo");
    await ports.skills.pickZip();
    await ports.skills.installFromZip("C:/skill.zip", "workbuddy");
    await ports.mcp.getAll();
    const expected = { original: server, retainOnly: [] };
    await ports.mcp.upsert(server, expected);
    await ports.mcp.delete("server-a");
    await ports.mcp.toggleApp("server-a", "workbuddy", false);
    await ports.mcp.importFromApps();
    await ports.settings.get();
    await ports.settings.save({ skillSyncMethod: "copy" });
    expect(invoke.mock.calls).toEqual([
      ["get_installed_skills"],
      ["get_skill_backups"],
      ["delete_skill_backup", { backupId: "backup-a" }],
      ["install_skill_unified", { skill, currentApp: "claude" }],
      ["uninstall_skill_unified", { id: "skill-a" }],
      [
        "restore_skill_backup",
        { backupId: "backup-a", currentApp: "opencode" },
      ],
      ["toggle_skill_app", { id: "skill-a", app: "codex", enabled: true }],
      ["scan_unmanaged_skills"],
      [
        "import_skills_from_apps",
        { imports: [{ directory: "skill-a", apps: skillApps }] },
      ],
      [
        "discover_available_skills_page",
        {
          query: "",
          repo: null,
          status: "all",
          limit: 20,
          offset: 0,
        },
      ],
      ["check_skill_updates"],
      ["update_skill", { id: "skill-a" }],
      ["migrate_skill_storage", { target: "unified" }],
      [
        "search_skillhub",
        {
          query: "飞书",
          limit: 21,
          offset: 42,
          category: "office-efficiency",
        },
      ],
      ["install_skillhub", { slug: "tencent-docs", currentApp: "claude" }],
      ["get_skill_repos"],
      ["add_skill_repo", { repo }],
      ["remove_skill_repo", { owner: "owner", name: "repo" }],
      ["open_zip_file_dialog"],
      [
        "install_skills_from_zip",
        { filePath: "C:/skill.zip", currentApp: "workbuddy" },
      ],
      ["get_mcp_servers"],
      ...expectedConfigCalls("mcp.upsert", "upsert_mcp_server", {
        server,
        expected,
      }),
      ...expectedConfigCalls("mcp.delete", "delete_mcp_server", {
        id: "server-a",
      }),
      [
        "toggle_mcp_app",
        { serverId: "server-a", app: "workbuddy", enabled: false },
      ],
      ["import_mcp_from_apps"],
      ["get_settings"],
      ["save_settings", { settings: { skillSyncMethod: "copy" } }],
    ]);
  });

  it("keeps whitespace-distinct MCP server IDs when probing and rejects blank IDs", async () => {
    const { createTauriFeaturePorts } = await import(
      "@/shared/platform/tauri/features"
    );
    const { mcp } = createTauriFeaturePorts();
    await expect(mcp.probeRemote("   ")).rejects.toThrow(
      "无效的 MCP 服务器标识",
    );
    expect(invoke).not.toHaveBeenCalled();
    invoke.mockResolvedValue({
      category: "handshake_ok",
      ok: true,
      latencyMs: 10,
      httpStatus: 200,
      message: "远程握手成功",
      serverName: null,
      serverVersion: null,
      protocolVersion: null,
      verifiedAtMs: 1764000000000,
      plaintextHttp: false,
    });
    await mcp.probeRemote("server-a");
    await mcp.probeRemote(" server-a ");
    expect(invoke.mock.calls).toEqual([
      ["probe_remote_mcp_server", { id: "server-a" }],
      ["probe_remote_mcp_server", { id: " server-a " }],
    ]);
  });

  it("validates selected MCP import sources before invoking and parses closed credential-free results", async () => {
    const { createTauriFeaturePorts } = await import(
      "@/shared/platform/tauri/features"
    );
    const ports = createTauriFeaturePorts();
    const report = {
      contractVersion: 1,
      projectionFailed: 0,
      projectionFailures: [],
      sources: [
        {
          source: "qoderwork",
          added: 0,
          assignmentChanged: 1,
          unchanged: 0,
          disabledSkipped: 2,
          failureCode: null,
        },
      ],
    };
    for (const selection of [[], ["qoderwork", "qoderwork"], ["unknown"]]) {
      await expect(
        ports.mcp.importFromApps(selection as never),
      ).rejects.toThrow("请选择有效且不重复的 MCP 导入来源");
    }
    expect(invoke).not.toHaveBeenCalled();
    invoke.mockResolvedValue(report);
    await expect(ports.mcp.importFromApps(["qoderwork"])).resolves.toEqual(
      report,
    );
    expect(invoke).toHaveBeenCalledWith("import_mcp_from_apps", {
      sources: ["qoderwork"],
    });
    const partial = {
      ...report,
      projectionFailed: 1,
      projectionFailures: [
        { target: "qoderwork", serverId: "demo", reason: "io_failed" },
      ],
    };
    invoke.mockResolvedValue(partial);
    await expect(ports.mcp.importFromApps(["qoderwork"])).resolves.toEqual(
      partial,
    );
    for (const bad of [
      0,
      { ...report, contractVersion: 2 },
      { contractVersion: 1, sources: report.sources },
      { ...report, projectionFailed: -1 },
      { ...report, projectionFailed: 0.5 },
      { ...report, projectionFailed: Number.MAX_SAFE_INTEGER + 1 },
      { ...partial, projectionFailed: 0 },
      {
        ...partial,
        sources: [
          {
            ...report.sources[0],
            assignmentChanged: 0,
            disabledSkipped: 0,
            failureCode: "source_failed",
          },
        ],
      },
      { ...report, projectionFailures: null },
      ...[
        null,
        [],
        { target: "unknown", serverId: "demo", reason: "io_failed" },
        { target: "codex", serverId: "demo", reason: "io_failed" },
        { target: "qoderwork", reason: "io_failed" },
        { target: "qoderwork", serverId: "", reason: "io_failed" },
        { target: "qoderwork", serverId: 1, reason: "io_failed" },
        { target: "qoderwork", serverId: "demo", reason: "raw-secret" },
        { ...partial.projectionFailures[0], path: "private-path" },
      ].map((failure) => ({ ...partial, projectionFailures: [failure] })),
      { ...report, path: "private-path" },
      { ...report, sources: [] },
      { ...report, sources: [{ ...report.sources[0], added: -1 }] },
      {
        ...report,
        sources: [{ ...report.sources[0], failureCode: "source_failed" }],
      },
      { ...report, sources: [{ ...report.sources[0], source: "codex" }] },
    ]) {
      invoke.mockResolvedValue(bad);
      await expect(ports.mcp.importFromApps(["qoderwork"])).rejects.toThrow(
        "MCP 导入结果无效",
      );
    }
    for (const reason of ["invalid_config", "io_failed", "projection_failed"]) {
      const collectionFailure = {
        ...partial,
        sources: [{ ...report.sources[0], source: "claude" }],
        projectionFailures: [{ target: "claude", serverId: null, reason }],
      };
      invoke.mockResolvedValue(collectionFailure);
      await expect(ports.mcp.importFromApps(["claude"])).resolves.toEqual(
        collectionFailure,
      );
    }
    invoke.mockResolvedValue({ demo: { sources: ["private-path"] } });
    await expect(ports.mcp.getAll()).rejects.toThrow("MCP 来源记录无效");
  });

  it("uses exact Prompt commands for every supported application and parses authoritative data", async () => {
    const { createTauriFeaturePorts } = await import(
      "@/shared/platform/tauri/features"
    );
    const prompt: ManagedPrompt = {
      id: "prompt-a",
      name: "Prompt A",
      content: "Keep answers concise.",
      description: "Shared fixture",
      enabled: false,
      createdAt: 1_700_000_000,
      updatedAt: 1_700_000_100,
    };
    invoke.mockImplementation(
      async (command: string, args?: Parameters<typeof mockConfigWrite>[1]) => {
        const result = mockConfigWrite(command, args);
        if (result) return result;
        if (command === "get_prompts") return { [prompt.id]: prompt };
        if (command === "get_current_prompt_file_content") return "live prompt";
        if (command === "import_prompt_from_file") return "imported-1";
        return undefined;
      },
    );

    const ports = createTauriFeaturePorts();
    for (const app of PROMPT_APP_IDS) {
      await expect(ports.prompts.getAll(app)).resolves.toEqual([prompt]);
      await expect(ports.prompts.getCurrentFileContent(app)).resolves.toBe(
        "live prompt",
      );
      await ports.prompts.upsert(app, prompt);
      await ports.prompts.delete(app, prompt.id);
      await ports.prompts.enable(app, prompt.id);
      await expect(ports.prompts.importFromFile(app)).resolves.toBe(
        "imported-1",
      );
    }

    expect(invoke.mock.calls).toEqual(
      PROMPT_APP_IDS.flatMap((app) => [
        ["get_prompts", { app }],
        ["get_current_prompt_file_content", { app }],
        ...expectedConfigCalls("prompt.upsert", "upsert_prompt", {
          app,
          id: prompt.id,
          prompt,
        }),
        ...expectedConfigCalls("prompt.delete", "delete_prompt", {
          app,
          id: prompt.id,
        }),
        ...expectedConfigCalls("prompt.enable", "enable_prompt", {
          app,
          id: prompt.id,
        }),
        ["import_prompt_from_file", { app }],
      ]),
    );
  });

  it("ignores extra Prompt fields when reading and upserting", async () => {
    const { createTauriFeaturePorts } = await import(
      "@/shared/platform/tauri/features"
    );
    const prompt: ManagedPrompt = {
      id: "prompt-a",
      name: "Prompt A",
      content: "Keep answers concise.",
      enabled: false,
    };
    const extendedPrompt = { ...prompt, nativeMetadata: { revision: 2 } };
    invoke
      .mockResolvedValueOnce({ [prompt.id]: extendedPrompt })
      .mockResolvedValueOnce(previewFor("prompt.upsert"))
      .mockResolvedValueOnce(recordedFor("prompt.upsert"));
    const ports = createTauriFeaturePorts();

    await expect(ports.prompts.getAll("claude")).resolves.toEqual([prompt]);
    await ports.prompts.upsert("claude", extendedPrompt);
    expect(invoke).toHaveBeenLastCalledWith("upsert_prompt", {
      write: previewFor("prompt.upsert"),
      app: "claude",
      id: prompt.id,
      prompt,
    });
  });

  it("rejects invalid Prompt identifiers and malformed native payloads", async () => {
    const { createTauriFeaturePorts } = await import(
      "@/shared/platform/tauri/features"
    );
    const ports = createTauriFeaturePorts();

    await expect(
      ports.prompts.getAll("claude-desktop" as PromptAppId),
    ).rejects.toThrow("application");
    await expect(ports.prompts.delete("claude", " prompt-a")).rejects.toThrow(
      "identifier",
    );
    await expect(
      ports.prompts.upsert("claude", {
        id: "prompt-a",
        name: "   ",
        content: "content",
        enabled: false,
      }),
    ).rejects.toThrow("name");
    expect(invoke).not.toHaveBeenCalled();

    invoke.mockResolvedValueOnce({
      "prompt-a": {
        id: "different-id",
        name: "Prompt A",
        content: "content",
        enabled: false,
      },
    });
    await expect(ports.prompts.getAll("claude")).rejects.toThrow();

    invoke.mockResolvedValueOnce({
      "prompt-a": {
        id: "prompt-a",
        name: "Prompt A",
        content: "content",
        enabled: false,
        updatedAt: "yesterday",
      },
    });
    await expect(ports.prompts.getAll("claude")).rejects.toThrow("unavailable");

    invoke.mockResolvedValueOnce(42);
    await expect(ports.prompts.getCurrentFileContent("claude")).rejects.toThrow(
      "live file",
    );

    invoke.mockResolvedValueOnce("");
    await expect(ports.prompts.importFromFile("claude")).rejects.toThrow(
      "Imported",
    );
  });

  it("maps the four Memory documents and daily resources to exact existing commands", async () => {
    const { createTauriFeaturePorts } = await import(
      "@/shared/platform/tauri/features"
    );
    invoke.mockImplementation(async (command: string) => {
      if (command === "read_workspace_file") return null;
      if (command === "get_hermes_memory") return "Hermes memory";
      if (command === "get_hermes_memory_limits") {
        return {
          memory: 2200,
          user: 1375,
          memoryEnabled: true,
          userEnabled: false,
        };
      }
      if (command === "list_daily_memory_files") {
        return [
          {
            filename: "2026-08-14.md",
            date: "2026-08-14",
            sizeBytes: 128,
            modifiedAt: 1_700_000_000,
            preview: "Daily preview",
          },
        ];
      }
      if (command === "read_daily_memory_file") return "Daily content";
      if (command === "search_daily_memory_files") {
        return [
          {
            filename: "2026-08-14.md",
            date: "2026-08-14",
            sizeBytes: 128,
            modifiedAt: 1_700_000_000,
            snippet: "Daily result",
            matchCount: 1,
          },
        ];
      }
      if (command === "open_workspace_directory") return true;
      return undefined;
    });

    const ports = createTauriFeaturePorts();
    await expect(
      ports.memory.readDocument("openclaw-memory"),
    ).resolves.toBeNull();
    await expect(
      ports.memory.readDocument("openclaw-user"),
    ).resolves.toBeNull();
    await expect(ports.memory.readDocument("hermes-memory")).resolves.toBe(
      "Hermes memory",
    );
    await expect(ports.memory.readDocument("hermes-user")).resolves.toBe(
      "Hermes memory",
    );
    await ports.memory.writeDocument("openclaw-memory", "OpenClaw M");
    await ports.memory.writeDocument("openclaw-user", "OpenClaw U");
    await ports.memory.writeDocument("hermes-memory", "Hermes M");
    await ports.memory.writeDocument("hermes-user", "Hermes U");
    await expect(ports.memory.getHermesLimits()).resolves.toEqual({
      memory: 2200,
      user: 1375,
      memoryEnabled: true,
      userEnabled: false,
    });
    await ports.memory.setHermesEnabled("memory", false);
    await ports.memory.setHermesEnabled("user", true);
    await expect(ports.memory.listDailyFiles()).resolves.toHaveLength(1);
    await expect(ports.memory.readDailyFile("2026-08-14.md")).resolves.toBe(
      "Daily content",
    );
    await ports.memory.writeDailyFile("2026-08-14.md", "Daily update");
    await ports.memory.deleteDailyFile("2026-08-14.md");
    await expect(ports.memory.searchDailyFiles("Daily")).resolves.toHaveLength(
      1,
    );
    await ports.memory.openOpenClawDirectory("workspace");
    await ports.memory.openOpenClawDirectory("memory");

    expect(invoke.mock.calls).toEqual([
      ["read_workspace_file", { filename: "MEMORY.md" }],
      ["read_workspace_file", { filename: "USER.md" }],
      ["get_hermes_memory", { kind: "memory" }],
      ["get_hermes_memory", { kind: "user" }],
      [
        "write_workspace_file",
        { filename: "MEMORY.md", content: "OpenClaw M" },
      ],
      ["write_workspace_file", { filename: "USER.md", content: "OpenClaw U" }],
      ["set_hermes_memory", { kind: "memory", content: "Hermes M" }],
      ["set_hermes_memory", { kind: "user", content: "Hermes U" }],
      ["get_hermes_memory_limits"],
      ["set_hermes_memory_enabled", { kind: "memory", enabled: false }],
      ["set_hermes_memory_enabled", { kind: "user", enabled: true }],
      ["list_daily_memory_files"],
      ["read_daily_memory_file", { filename: "2026-08-14.md" }],
      [
        "write_daily_memory_file",
        { filename: "2026-08-14.md", content: "Daily update" },
      ],
      ["delete_daily_memory_file", { filename: "2026-08-14.md" }],
      ["search_daily_memory_files", { query: "Daily" }],
      ["open_workspace_directory", { subdir: "workspace" }],
      ["open_workspace_directory", { subdir: "memory" }],
    ]);
  });

  it("rejects invalid Memory resources, dates, and malformed native payloads", async () => {
    const { createTauriFeaturePorts } = await import(
      "@/shared/platform/tauri/features"
    );
    const ports = createTauriFeaturePorts();

    await expect(
      ports.memory.readDocument("codex-memory" as MemoryDocumentId),
    ).rejects.toThrow("document");
    await expect(
      ports.memory.setHermesEnabled("profile" as HermesMemoryKind, true),
    ).rejects.toThrow("kind");
    for (const filename of [
      "../MEMORY.md",
      "2026-2-03.md",
      "2026-02-30.md",
      "0000-01-01.md",
    ]) {
      await expect(ports.memory.readDailyFile(filename)).rejects.toThrow(
        "filename",
      );
      await expect(
        ports.memory.writeDailyFile(filename, "content"),
      ).rejects.toThrow("filename");
      await expect(ports.memory.deleteDailyFile(filename)).rejects.toThrow(
        "filename",
      );
    }
    expect(invoke).not.toHaveBeenCalled();

    invoke.mockResolvedValueOnce({
      memory: 2200,
      user: -1,
      memoryEnabled: true,
      userEnabled: true,
    });
    await expect(ports.memory.getHermesLimits()).rejects.toThrow("limits");

    invoke.mockResolvedValueOnce([
      {
        filename: "2026-02-30.md",
        date: "2026-02-30",
        sizeBytes: 1,
        modifiedAt: 1,
        preview: "bad date",
      },
    ]);
    await expect(ports.memory.listDailyFiles()).rejects.toThrow("filename");

    invoke.mockResolvedValueOnce([
      {
        filename: "2026-08-14.md",
        date: "2026-08-13",
        sizeBytes: 1,
        modifiedAt: 1,
        snippet: "mismatch",
        matchCount: 1,
      },
    ]);
    await expect(ports.memory.searchDailyFiles("query")).rejects.toThrow(
      "search",
    );

    invoke.mockResolvedValueOnce(false);
    await expect(
      ports.memory.openOpenClawDirectory("workspace"),
    ).rejects.toThrow("could not be opened");
  });

  it("rejects non-http external URLs before invoking native code", async () => {
    const { createTauriFeaturePorts } = await import(
      "@/shared/platform/tauri/features"
    );
    const ports = createTauriFeaturePorts();
    await expect(ports.settings.openExternal("file:///secret")).rejects.toThrow(
      "HTTP",
    );
    expect(invoke).not.toHaveBeenCalled();
  });

  it("opens a validated HTTP(S) URL through the exact native command", async () => {
    const { createTauriFeaturePorts } = await import(
      "@/shared/platform/tauri/features"
    );
    invoke.mockResolvedValue(undefined);
    const ports = createTauriFeaturePorts();
    await ports.settings.openExternal("https://qoder.com.cn/qoderwork");
    expect(invoke).toHaveBeenCalledTimes(1);
    expect(invoke).toHaveBeenCalledWith("open_external", {
      url: "https://qoder.com.cn/qoderwork",
    });
  });
});

describe("WorkBuddy subscription source contract", () => {
  beforeEach(() => invoke.mockReset());
  const result = {
    revision: "a".repeat(64),
    bindingVersion: 1,
    source: {
      accountId: `ma1:${"1".repeat(32)}`,
      provider: "openai",
      modelId: "gpt-5",
      bindingVersion: 1,
      localBaseUrl: "http://127.0.0.1:15721/workbuddy/v1",
    },
  };
  it("reads only a redacted source and supports no active subscription", async () => {
    const { createTauriFeaturePorts } = await import(
      "@/shared/platform/tauri/features"
    );
    invoke.mockResolvedValueOnce(result).mockResolvedValueOnce({
      revision: null,
      bindingVersion: null,
      source: null,
    });
    const port = createTauriFeaturePorts().workbuddy;
    expect(await port.getSubscriptionSource()).toEqual(result);
    expect(await port.getSubscriptionSource()).toEqual({
      revision: null,
      bindingVersion: null,
      source: null,
    });
    expect(invoke.mock.calls).toEqual([
      ["get_workbuddy_subscription_source"],
      ["get_workbuddy_subscription_source"],
    ]);
  });
  it.each([
    { ...result, apiKey: "secret" },
    { ...result, bindingVersion: null },
    { ...result, bindingVersion: 2 },
    { ...result, bindingVersion: undefined },
    { ...result, source: null, bindingVersion: -1 },
    { ...result, source: { ...result.source, oauthToken: "secret" } },
    { ...result, source: { ...result.source, provider: "other" } },
    { ...result, source: { ...result.source, bindingVersion: 0 } },
    {
      ...result,
      source: {
        ...result.source,
        localBaseUrl: "https://example.com/workbuddy/v1",
      },
    },
    {
      ...result,
      source: {
        ...result.source,
        localBaseUrl: "http://secret@127.0.0.1:15721/workbuddy/v1",
      },
    },
    {
      ...result,
      source: { ...result.source, localBaseUrl: "http://127.0.0.1:15721/v1" },
    },
    { ...result, revision: null },
    { source: null },
    null,
  ])(
    "rejects malformed or credential-bearing source output",
    async (invalid) => {
      const { createTauriFeaturePorts } = await import(
        "@/shared/platform/tauri/features"
      );
      invoke.mockResolvedValue(invalid);
      await expect(
        createTauriFeaturePorts().workbuddy.getSubscriptionSource(),
      ).rejects.toThrow("WorkBuddy subscription source is unavailable");
    },
  );
  it("keeps subscription operations native-only in the browser", async () => {
    const ports = createBrowserFeaturePorts();
    await expect(ports.workbuddy.getSubscriptionSource()).rejects.toThrow(
      NATIVE_ONLY_ERROR,
    );
    await expect(
      ports.changePlans.createWorkBuddySubscriptionPlan({
        accountId: `ma1:${"1".repeat(32)}`,
        modelId: "gpt-5",
        expectedRevision: null,
        expectedBindingVersion: null,
      }),
    ).rejects.toThrow(NATIVE_ONLY_ERROR);
  });
});

it.each([
  "http://[::1]:15721/workbuddy/v1",
  "http://127.0.0.1/workbuddy/v1",
  "http://127.0.0.1:80/workbuddy/v1",
  "http://127.0.0.2:15721/workbuddy/v1",
])("accepts native loopback subscription address %s", async (localBaseUrl) => {
  const { createTauriFeaturePorts } = await import(
    "@/shared/platform/tauri/features"
  );
  const result = {
    revision: "a".repeat(64),
    bindingVersion: 2,
    source: {
      accountId: `ma1:${"1".repeat(32)}`,
      provider: "xai",
      modelId: "grok-4",
      bindingVersion: 2,
      localBaseUrl,
    },
  };
  invoke.mockResolvedValue(result);
  expect(
    await createTauriFeaturePorts().workbuddy.getSubscriptionSource(),
  ).toEqual(result);
});

it("preserves the binding version after API overwrite without claiming an active subscription", async () => {
  const { createTauriFeaturePorts } = await import(
    "@/shared/platform/tauri/features"
  );
  invoke.mockResolvedValue({
    revision: "b".repeat(64),
    bindingVersion: 2,
    source: null,
  });
  const readback =
    await createTauriFeaturePorts().workbuddy.getSubscriptionSource();
  expect(readback).toEqual({
    revision: "b".repeat(64),
    bindingVersion: 2,
    source: null,
  });
  expect(readback.source).toBeNull();
});

describe("recorded config changes", () => {
  it("resolves a lost acknowledgement using the original operation, without repeating deletion", async () => {
    const { createTauriFeaturePorts } = await import(
      "@/shared/platform/tauri/features"
    );
    const write = previewFor("mcp.delete");
    invoke
      .mockReset()
      .mockResolvedValueOnce(write)
      .mockRejectedValueOnce(new Error("lost"))
      .mockResolvedValueOnce(recordedFor(write.targetId));
    await expect(createTauriFeaturePorts().mcp.delete("demo")).resolves.toEqual(
      { changed: true, snapshotId: null },
    );
    expect(invoke.mock.calls).toEqual([
      ...expectedConfigCalls("mcp.delete", "delete_mcp_server", { id: "demo" }),
      ["get_write_operation_receipt", { operationId: write.operationId }],
    ]);
  });
  it.each([
    { targetId: "prompt.delete" },
    { confirmedNetChangedCount: 0 },
    { items: [{ index: 1, state: "confirmed", committed: true }] },
    { state: "pending_verification" },
    { secret: "untrusted" },
  ])(
    "rejects malformed or foreign receipts and never repeats the writer",
    async (change) => {
      const { createTauriFeaturePorts } = await import(
        "@/shared/platform/tauri/features"
      );
      const receipt = { ...recordedFor("mcp.delete"), ...change };
      invoke
        .mockReset()
        .mockResolvedValueOnce(previewFor("mcp.delete"))
        .mockResolvedValue(receipt);
      await expect(
        createTauriFeaturePorts().mcp.delete("demo"),
      ).rejects.toThrow();
      expect(
        invoke.mock.calls.filter(
          ([command]) => command === "delete_mcp_server",
        ),
      ).toHaveLength(1);
    },
  );
  it("rejects an unrelated preview before writing", async () => {
    const { createTauriFeaturePorts } = await import(
      "@/shared/platform/tauri/features"
    );
    invoke.mockReset().mockResolvedValueOnce(previewFor("prompt.enable"));
    await expect(
      createTauriFeaturePorts().mcp.delete("demo"),
    ).rejects.toThrow();
    expect(invoke).toHaveBeenCalledTimes(1);
  });
  it("preserves snapshotId across MCP and Prompt CRUD writes and returns null when unchanged or absent", async () => {
    const { createTauriFeaturePorts } = await import(
      "@/shared/platform/tauri/features"
    );
    const ports = createTauriFeaturePorts();
    const snap = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaa1";
    const withSnapshot = (targetId: string) => ({
      ...recordedFor(targetId),
      snapshotId: snap,
      items: [
        { index: 0, state: "confirmed", committed: true, snapshotId: snap },
      ],
    });
    const unchanged = (targetId: string) => ({
      ...recordedFor(targetId),
      state: "unchanged",
      confirmedNetChangedCount: 0,
      items: [{ index: 0, state: "unchanged", committed: false }],
    });
    const server: McpServer = {
      id: "demo",
      name: "Demo",
      server: { type: "stdio", command: "npx" },
      apps: {
        claude: true,
        codex: false,
        gemini: false,
        grokbuild: false,
        opencode: false,
        hermes: false,
        workbuddy: false,
        qoderwork: false,
        "trae-work": false,
      },
    };
    const prompt: ManagedPrompt = {
      id: "prompt-a",
      name: "Prompt A",
      content: "body",
      enabled: false,
    };

    invoke
      .mockReset()
      .mockResolvedValueOnce(previewFor("mcp.upsert"))
      .mockResolvedValueOnce(withSnapshot("mcp.upsert"))
      .mockResolvedValueOnce(previewFor("mcp.upsert"))
      .mockResolvedValueOnce(unchanged("mcp.upsert"))
      .mockResolvedValueOnce(previewFor("mcp.delete"))
      .mockResolvedValueOnce(withSnapshot("mcp.delete"))
      .mockResolvedValueOnce(previewFor("prompt.upsert"))
      .mockResolvedValueOnce(withSnapshot("prompt.upsert"))
      .mockResolvedValueOnce(previewFor("prompt.enable"))
      .mockResolvedValueOnce(withSnapshot("prompt.enable"))
      .mockResolvedValueOnce(previewFor("prompt.delete"))
      .mockResolvedValueOnce(recordedFor("prompt.delete"));

    await expect(ports.mcp.create(server)).resolves.toEqual({
      changed: true,
      snapshotId: snap,
    });
    await expect(
      ports.mcp.upsert(server, { original: server, retainOnly: [] }),
    ).resolves.toEqual({
      changed: false,
      snapshotId: null,
    });
    await expect(ports.mcp.delete("demo")).resolves.toEqual({
      changed: true,
      snapshotId: snap,
    });
    await expect(ports.prompts.upsert("claude", prompt)).resolves.toEqual({
      changed: true,
      snapshotId: snap,
    });
    await expect(ports.prompts.enable("claude", prompt.id)).resolves.toEqual({
      changed: true,
      snapshotId: snap,
    });
    await expect(ports.prompts.delete("claude", prompt.id)).resolves.toEqual({
      changed: true,
      snapshotId: null,
    });
  });
});
