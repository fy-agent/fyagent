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
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router-dom";
import { describe, expect, it, vi } from "vitest";

import { PresetBatchDrawer } from "@/pages/models/PresetBatchDrawer";
import type { AgentInstallReadiness } from "@/shared/features/agent-install-readiness";
import type { AgentCatalogId } from "@/shared/features/directory";
import { BatchSetupCommandError } from "@/shared/features/models";
import { FeatureProvider } from "@/shared/features/provider";
import { featureKeys } from "@/shared/features/queries";
import type {
  BatchProviderApplyRequest,
  BatchProviderApplyResult,
  BatchProviderPreviewRequest,
  BatchProviderPreviewResult,
} from "@/shared/features/types";
import type {
  TargetReceipt,
  WriteRequest,
} from "@/shared/features/write-receipts";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";

function makeReadiness(
  agentId: AgentCatalogId,
  overrides: Partial<AgentInstallReadiness> = {},
): AgentInstallReadiness {
  const isCli =
    agentId === "claude-code" || agentId === "omp" || agentId === "grokbuild";
  const installState = overrides.installState ?? "installed";
  return {
    configurationEligibility:
      overrides.configurationEligibility ??
      (installState === "installed"
        ? {
            state: "eligible",
            evidence: isCli ? "cli_runnable" : "installation_detected",
          }
        : { state: "not_detected", evidence: "none" }),
    contractVersion: 5,
    agentId,
    reviewedAt: "2026-08-20",
    installState,
    inventoryState: installState === "installed" ? "single" : "not_observed",
    requiresTargetSelection: false,
    updateState: "up_to_date",
    releaseId: null,
    localVersion: installState === "installed" ? "1.0.0" : null,
    remoteVersion: null,
    authOwnership: agentId === "codex" ? "fyagent_managed" : "agent_owned",
    authState: "unknown",
    sourceKind:
      agentId === "codex"
        ? "codex_desktop"
        : isCli
          ? "cli_tooling"
          : "managed_desktop",
    allowedActions: [],
    reasonCodes: [],
    ...overrides,
  };
}

function stubAllInstalledReadiness(
  ports: ReturnType<typeof createBrowserFeaturePorts>,
) {
  ports.agentInstallReadiness.get = vi.fn(async (agentId) =>
    makeReadiness(agentId, { installState: "installed" }),
  );
}

async function selectTargets(
  user: ReturnType<typeof userEvent.setup>,
  labels: readonly string[],
) {
  for (const label of labels) {
    const checkbox = screen.getByRole("checkbox", { name: label });
    await waitFor(() => expect(checkbox).toBeEnabled());
    await user.click(checkbox);
  }
}

describe("PresetBatchDrawer", () => {
  it("previews, trims pasted API key, applies across selected targets, and allows retrying isolated failures", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    stubAllInstalledReadiness(ports);

    let previewSeq = 0;
    ports.providers.previewBatchSetup = vi.fn(
      async (req: BatchProviderPreviewRequest) => {
        previewSeq += 1;
        return {
          previewId: `native-preview-drawer-${previewSeq}`,
          items: req.targets.map((t) => ({
            target: t.target,
            paths: [`~/.config/${t.target}/config`],
            baseUrl: t.baseUrl,
            modelId: t.modelId,
            ready: true,
          })),
        };
      },
    );

    let attempt = 0;
    ports.providers.applyBatchSetup = vi.fn(
      async (req: BatchProviderApplyRequest) => {
        attempt += 1;
        return {
          outcomes: req.targets.map((t) => {
            const failed = attempt === 1 && t.target === "omp";
            const receipt: TargetReceipt = failed
              ? {
                  targetId: t.target,
                  stage: "Write",
                  reason: "write_failed",
                  outcome: "rollback_verified",
                  beforeRevision: "missing|missing",
                  afterRevision: "missing|missing",
                }
              : {
                  targetId: t.target,
                  stage: "Readback",
                  reason: "confirmed",
                  outcome: "confirmed",
                  beforeRevision: "unversioned",
                };
            return {
              target: t.target,
              status: failed ? ("failed" as const) : ("applied" as const),
              message: failed ? "RAW-SECRET-SHOULD-NOT-SHOW" : "已写入并生效",
              paths: [`~/.config/${t.target}/config`],
              receipt,
            };
          }),
        };
      },
    );

    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });

    render(
      <MemoryRouter>
        <QueryClientProvider client={queryClient}>
          <FeatureProvider ports={ports}>
            <PresetBatchDrawer open onOpenChange={vi.fn()} />
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>,
    );

    // Select Zhipu GLM
    await user.click(screen.getByRole("radio", { name: /智谱 GLM/ }));
    await user.type(
      screen.getByPlaceholderText(/粘贴 智谱 GLM/),
      "  sk-zhipu-key-123  ",
    );
    await selectTargets(user, [
      "WorkBuddy",
      "Codex",
      "Claude Code",
      "OpenCode",
      "Oh My Pi (omp)",
    ]);

    await user.click(screen.getByRole("button", { name: "预览改动范围" }));
    expect(await screen.findByText(/即将改动的配置文件/)).toBeVisible();
    expect(screen.getByText(/写入后请在各软件中核对/)).toBeVisible();
    expect(
      screen.getAllByText("https://open.bigmodel.cn/api/paas/v4").length,
    ).toBeGreaterThan(0);

    await user.click(screen.getByRole("button", { name: "确认一键写入" }));
    await waitFor(() =>
      expect(ports.providers.applyBatchSetup).toHaveBeenCalledTimes(1),
    );
    expect(
      vi.mocked(ports.providers.applyBatchSetup).mock.calls[0][0].apiKey,
    ).toBe("sk-zhipu-key-123");

    expect(await screen.findByText("已验证恢复原配置")).toBeVisible();
    const results = screen.getByRole("region", { name: "批量写入结果" });
    expect(screen.getAllByText("已写入本地配置")).toHaveLength(4);
    expect(screen.getAllByText(/待在软件中核对/)).toHaveLength(4);
    expect(results).not.toHaveTextContent(/已生效|已写入并生效|已采用/);
    expect(document.body.textContent).not.toContain(
      "RAW-SECRET-SHOULD-NOT-SHOW",
    );
    const firstBatchWrite = vi.mocked(ports.providers.applyBatchSetup).mock
      .calls[0]?.[1] as WriteRequest;
    expect(firstBatchWrite).toEqual(
      expect.objectContaining({
        operationId: expect.any(String),
        requestDigest: expect.any(String),
        targetId: "batch",
        expectedRevision: "unversioned",
        previewId: "native-preview-drawer-1",
      }),
    );

    const retryPreviewBtn = screen.getByRole("button", {
      name: "重新预览失败项 (1)",
    });
    await user.click(retryPreviewBtn);
    expect(await screen.findByText("即将改动的配置文件")).toBeVisible();
    expect(ports.providers.applyBatchSetup).toHaveBeenCalledTimes(1);

    await user.click(screen.getByRole("button", { name: "确认一键写入" }));

    await waitFor(() =>
      expect(ports.providers.applyBatchSetup).toHaveBeenCalledTimes(2),
    );
    expect(
      vi
        .mocked(ports.providers.applyBatchSetup)
        .mock.calls[1][0].targets.map((t) => t.target),
    ).toEqual(["omp"]);
    // Retrying a subset uses a new native previewId and a new operationId
    const subsetRetryWrite = vi.mocked(ports.providers.applyBatchSetup).mock
      .calls[1]?.[1] as WriteRequest;
    expect(subsetRetryWrite.operationId).not.toBe(firstBatchWrite.operationId);
    expect(subsetRetryWrite.previewId).toBe("native-preview-drawer-2");
  });

  it("distinguishes per-target receipt outcomes, blocks blind retry on rollback_failed/unknown, and requires re-preview with new previewId & operationId on command-level lock_unavailable", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    stubAllInstalledReadiness(ports);

    let previewSeq = 0;
    ports.providers.previewBatchSetup = vi.fn(
      async (req: BatchProviderPreviewRequest) => {
        previewSeq += 1;
        return {
          previewId: `native-preview-lock-${previewSeq}`,
          items: req.targets.map((t) => ({
            target: t.target,
            paths: [`~/.config/${t.target}/config`],
            baseUrl: t.baseUrl,
            modelId: t.modelId,
            ready: true,
          })),
        };
      },
    );

    ports.providers.applyBatchSetup = vi
      .fn()
      .mockRejectedValueOnce(new BatchSetupCommandError("lock_unavailable"))
      .mockResolvedValueOnce({
        outcomes: [
          {
            target: "workbuddy",
            status: "applied" as const,
            message: "ok",
            paths: ["~/.workbuddy/models.json"],
            receipt: {
              targetId: "workbuddy",
              stage: "Readback" as const,
              reason: "confirmed",
              outcome: "confirmed" as const,
              beforeRevision: "unversioned",
            },
          },
          {
            target: "claude",
            status: "applied" as const,
            message: "ok",
            paths: ["~/.claude/settings.json"],
            receipt: {
              targetId: "claude",
              stage: "Readback" as const,
              reason: "confirmed",
              outcome: "confirmed" as const,
              beforeRevision: "unversioned",
            },
          },
          {
            target: "codex",
            status: "failed" as const,
            message: "LEAK-CODEX-SECRET-1",
            paths: ["~/.codex/config.toml"],
            receipt: {
              targetId: "codex",
              stage: "PathPolicy" as const,
              reason: "path_rejected",
              outcome: "not_written" as const,
              beforeRevision: "unversioned",
            },
          },
          {
            target: "opencode",
            status: "failed" as const,
            message: "LEAK-OPENCODE-SECRET-2",
            paths: ["~/.config/opencode/opencode.json"],
            receipt: {
              targetId: "opencode",
              stage: "Rollback" as const,
              reason: "rollback_failed",
              outcome: "rollback_failed" as const,
              beforeRevision: "rev-1",
            },
          },
          {
            target: "omp",
            status: "failed" as const,
            message: "LEAK-LEGACY-NO-RECEIPT-3",
            paths: ["~/.omp/agent/models.yml"],
          },
        ],
      });

    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });

    render(
      <MemoryRouter>
        <QueryClientProvider client={queryClient}>
          <FeatureProvider ports={ports}>
            <PresetBatchDrawer open onOpenChange={vi.fn()} />
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>,
    );

    await user.type(
      screen.getByPlaceholderText(/粘贴 .* API Key/),
      "sk-batch-secret-42",
    );
    await selectTargets(user, [
      "WorkBuddy",
      "Codex",
      "Claude Code",
      "OpenCode",
      "Oh My Pi (omp)",
    ]);
    await user.click(screen.getByRole("button", { name: "预览改动范围" }));
    await screen.findByText("即将改动的配置文件");

    // 1. Command-level lock_unavailable -> honest not_written copy (never claims "原文件未改动")
    await user.click(screen.getByRole("button", { name: "确认一键写入" }));
    expect(
      await screen.findByText(/配置文件正被其他操作占用，本次未写入/),
    ).toBeVisible();
    expect(document.body.textContent).not.toContain("原文件未改动");

    // 2. Manual retry must re-display preview first, then confirm with a NEW previewId & operationId
    await user.click(screen.getByRole("button", { name: "重新预览" }));
    expect(await screen.findByText("即将改动的配置文件")).toBeVisible();
    expect(ports.providers.applyBatchSetup).toHaveBeenCalledTimes(1);

    await user.click(screen.getByRole("button", { name: "确认一键写入" }));
    await screen.findByText("执行结果");

    expect(ports.providers.previewBatchSetup).toHaveBeenCalledTimes(2);
    const firstWrite = vi.mocked(ports.providers.applyBatchSetup).mock
      .calls[0]?.[1] as WriteRequest;
    const secondWrite = vi.mocked(ports.providers.applyBatchSetup).mock
      .calls[1]?.[1] as WriteRequest;
    expect(firstWrite.previewId).toBe("native-preview-lock-1");
    expect(secondWrite.previewId).toBe("native-preview-lock-2");
    expect(secondWrite.operationId).not.toBe(firstWrite.operationId);

    // 3. Honest per-target badges: confirmed, not_written, rollback_failed, and legacy missing-receipt -> unknown
    expect(screen.getAllByText("已写入本地配置")).toHaveLength(2);
    expect(screen.getAllByText(/待在软件中核对/)).toHaveLength(2);
    expect(screen.getByText("本次未写入")).toBeVisible();
    expect(screen.getByText("恢复失败")).toBeVisible();
    expect(screen.getByText("结果待确认")).toBeVisible();
    expect(document.body.textContent).not.toContain("LEAK-CODEX-SECRET-1");
    expect(document.body.textContent).not.toContain("LEAK-OPENCODE-SECRET-2");
    expect(document.body.textContent).not.toContain("LEAK-LEGACY-NO-RECEIPT-3");
    expect(document.body.textContent).not.toContain("失败已回滚");

    // Only codex (not_written) is retryable; rollback_failed & unknown are excluded from blind retry
    expect(
      screen.getByRole("button", { name: "重新预览失败项 (1)" }),
    ).toBeVisible();
    expect(screen.getByRole("button", { name: "重新检查" })).toBeVisible();
  });

  it("blocks further submits on command-level worker_failed and unlocks only targets whose authoritative reread succeeds", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    stubAllInstalledReadiness(ports);

    ports.providers.previewBatchSetup = vi.fn(
      async (req: BatchProviderPreviewRequest) => ({
        previewId: "native-preview-worker-1",
        items: req.targets.map((t) => ({
          target: t.target,
          paths:
            t.target === "omp"
              ? ["~/.omp/agent/models.yml", "~/.omp/agent/config.yml"]
              : t.target === "workbuddy"
                ? ["~/.workbuddy/models.json"]
                : t.target === "opencode"
                  ? ["~/.config/opencode/opencode.json"]
                  : [`~/.config/${t.target}/config`],
          baseUrl: t.baseUrl,
          modelId: t.modelId,
          ready: true,
        })),
      }),
    );
    ports.providers.applyBatchSetup = vi
      .fn()
      .mockRejectedValueOnce(new BatchSetupCommandError("worker_failed"));
    ports.providers.getSummary = vi.fn(async (app) => ({
      providers: {},
      currentId: "",
      writeTargets: [],
      recoveryRevision: "d".repeat(64),
      recoveryPaths: [`~/.config/${app}/config`],
      live: {
        target: app,
        state: "missing" as const,
        exists: false as const,
        connection: null,
      },
    }));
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
    ports.opencodeModels.getSnapshot = vi.fn(async () => ({
      providers: [],
      revision: "oc-r1",
      path: "~/.config/opencode/opencode.json",
      backupPath: "~/.config/opencode/opencode.json.backup",
      exists: true,
    }));
    // Simulate omp read failing on first recheck, then succeeding on second recheck
    ports.ompModels.readConfig = vi
      .fn()
      .mockRejectedValueOnce(new Error("permission denied"))
      .mockResolvedValueOnce({
        profile: "default",
        modelsPath: "~/.omp/agent/models.yml",
        configPath: "~/.omp/agent/config.yml",
        modelsRevision: "rev-m1",
        configRevision: "rev-c1",
        providers: [],
        defaultModel: null,
        modelsFileStatus: "ok" as const,
        configFileStatus: "ok" as const,
      });

    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });

    render(
      <MemoryRouter>
        <QueryClientProvider client={queryClient}>
          <FeatureProvider ports={ports}>
            <PresetBatchDrawer open onOpenChange={vi.fn()} />
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>,
    );

    await user.type(
      screen.getByPlaceholderText(/粘贴 .* API Key/),
      "sk-worker-fail-key",
    );
    await selectTargets(user, [
      "WorkBuddy",
      "Codex",
      "Claude Code",
      "OpenCode",
      "Oh My Pi (omp)",
    ]);
    await user.click(screen.getByRole("button", { name: "预览改动范围" }));
    await screen.findByText("即将改动的配置文件");

    await user.click(screen.getByRole("button", { name: "确认一键写入" }));
    expect(await screen.findByText(/批量保存结果待确认/)).toBeVisible();
    expect(document.body.textContent).not.toContain("原文件未改动");
    expect(screen.queryByRole("button", { name: "确认一键写入" })).toBeNull();

    // First recheck: claude/codex/opencode succeed and unlock, omp fails and stays blocked!
    await user.click(screen.getByRole("button", { name: "重新检查" }));
    expect(
      await screen.findByText(/重新读取该应用配置失败，仍保持写入限制/),
    ).toBeVisible();
    expect(
      screen.getByRole("checkbox", { name: "Oh My Pi (omp)" }),
    ).toBeDisabled();
    expect(screen.getByRole("checkbox", { name: "Claude Code" })).toBeEnabled();

    // Second recheck: omp succeeds and unlocks too -> full preview ready again
    await user.click(screen.getByRole("button", { name: "重新检查" }));
    expect(
      await screen.findByRole("button", { name: "预览改动范围" }),
    ).toBeEnabled();
    expect(
      screen.getByRole("checkbox", { name: "Oh My Pi (omp)" }),
    ).toBeEnabled();
  });

  it("creates, selects, applies, and deletes a custom gateway template without storing API keys", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    stubAllInstalledReadiness(ports);

    let savedTemplates: Awaited<
      ReturnType<typeof ports.providers.listCustomGatewayTemplates>
    > = [];
    ports.providers.listCustomGatewayTemplates = vi.fn(
      async () => savedTemplates,
    );
    ports.providers.saveCustomGatewayTemplate = vi.fn(async (req) => {
      const saved = {
        id: req.id ?? "custom-gw-1",
        name: req.name.trim(),
        summary: req.summary?.trim() || "",
        baseUrl: req.baseUrl.trim(),
        anthropicBaseUrl: req.anthropicBaseUrl?.trim() || null,
        defaultModelId: req.defaultModelId.trim(),
        codexProtocol: req.codexProtocol,
        apiKeyUrl: req.apiKeyUrl?.trim() || null,
        updatedAt: 1763553600000,
      };
      savedTemplates = [saved];
      return saved;
    });
    ports.providers.deleteCustomGatewayTemplate = vi.fn(async (id) => {
      savedTemplates = savedTemplates.filter((item) => item.id !== id);
      return true;
    });
    ports.providers.previewBatchSetup = vi.fn(
      async (req: BatchProviderPreviewRequest) => ({
        previewId: "native-preview-custom-1",
        items: req.targets.map((t) => ({
          target: t.target,
          paths: [`~/.config/${t.target}/config`],
          baseUrl: t.baseUrl,
          modelId: t.modelId,
          ready: true,
        })),
      }),
    );

    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });

    render(
      <MemoryRouter>
        <QueryClientProvider client={queryClient}>
          <FeatureProvider ports={ports}>
            <PresetBatchDrawer
              open
              onOpenChange={vi.fn()}
              initialTemplateDraft={{
                name: "公司中转站",
                baseUrl: "https://gateway.internal.example/v1",
                defaultModelId: "gpt-5.4",
                codexProtocol: "responses",
              }}
            />
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>,
    );

    // Editor opens automatically with seeded draft from ModelHealthDialog handoff.
    expect(screen.getByDisplayValue("公司中转站")).toBeVisible();
    await user.type(
      screen.getByPlaceholderText("https://gateway.example/anthropic"),
      "https://gateway.internal.example/anthropic",
    );
    await user.click(screen.getByRole("button", { name: "保存模板" }));

    await waitFor(() =>
      expect(ports.providers.saveCustomGatewayTemplate).toHaveBeenCalledWith(
        expect.objectContaining({
          name: "公司中转站",
          baseUrl: "https://gateway.internal.example/v1",
          anthropicBaseUrl: "https://gateway.internal.example/anthropic",
          defaultModelId: "gpt-5.4",
          codexProtocol: "responses",
        }),
      ),
    );

    const customRadio = await screen.findByRole("radio", {
      name: /公司中转站/,
    });
    expect(customRadio).toHaveAttribute("aria-checked", "true");

    await user.type(
      screen.getByPlaceholderText("粘贴 公司中转站 的 API Key"),
      "sk-internal-live-1",
    );
    await selectTargets(user, ["Claude Code", "Codex"]);
    await user.click(screen.getByRole("button", { name: "预览改动范围" }));
    expect(await screen.findByText("即将改动的配置文件")).toBeVisible();
    expect(
      screen.getAllByText("https://gateway.internal.example/anthropic").length,
    ).toBeGreaterThan(0);

    await user.click(screen.getByRole("button", { name: "返回修改" }));
    await user.click(
      screen.getByRole("button", { name: "删除模板 公司中转站" }),
    );
    await waitFor(() =>
      expect(ports.providers.deleteCustomGatewayTemplate).toHaveBeenCalledWith(
        "custom-gw-1",
      ),
    );
  });

  it("opens directly into the custom gateway template editor via sourceEntryHint and lists #504 official-only targets as filtered", async () => {
    const ports = createBrowserFeaturePorts();
    ports.providers.previewBatchSetup = vi.fn();
    ports.providers.applyBatchSetup = vi.fn();
    ports.providers.saveCustomGatewayTemplate = vi.fn();

    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });

    render(
      <MemoryRouter>
        <QueryClientProvider client={queryClient}>
          <FeatureProvider ports={ports}>
            <PresetBatchDrawer
              open
              onOpenChange={vi.fn()}
              initialOpenTemplateEditor
              sourceEntryHint="gateway"
            />
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>,
    );

    expect(await screen.findByText("新建自定义网关模板")).toBeVisible();
    expect(screen.getByRole("button", { name: "预览改动范围" })).toBeDisabled();
    expect(
      screen.getByRole("region", { name: "已按目录过滤的官方独享软件" }),
    ).toBeVisible();
    expect(screen.getByText("QoderWork CN")).toBeVisible();
    expect(screen.getByText("TRAE Work CN")).toBeVisible();
    expect(
      screen.queryByRole("checkbox", { name: "QoderWork CN" }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("checkbox", { name: "TRAE Work CN" }),
    ).not.toBeInTheDocument();
    expect(ports.providers.previewBatchSetup).not.toHaveBeenCalled();
    expect(ports.providers.applyBatchSetup).not.toHaveBeenCalled();
    expect(ports.providers.saveCustomGatewayTemplate).not.toHaveBeenCalled();
  });

  it("requires ports.agentInstallReadiness.get confirmation, never pre-checks targets, and blocks uninstalled/unknown/unready targets", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.agentInstallReadiness.get = vi.fn(async (agentId) => {
      if (agentId === "claude-code") {
        return makeReadiness("claude-code", { installState: "installed" });
      }
      if (agentId === "codex") {
        return makeReadiness("codex", { installState: "not_installed" });
      }
      if (agentId === "workbuddy") {
        return makeReadiness("workbuddy", {
          installState: "installed_not_runnable",
        });
      }
      if (agentId === "opencode") {
        return makeReadiness("opencode", {
          installState: "unknown",
          configurationEligibility: { state: "unknown", evidence: "none" },
        });
      }
      if (agentId === "grokbuild") {
        return makeReadiness("grokbuild", {
          installState: "installed",
          configurationEligibility: { state: "unavailable", evidence: "none" },
        });
      }
      throw new Error("readiness probe failed");
    });
    ports.providers.previewBatchSetup = vi.fn(
      async (req: BatchProviderPreviewRequest) => ({
        previewId: "readiness-preview-1",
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

    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    render(
      <MemoryRouter>
        <QueryClientProvider client={queryClient}>
          <FeatureProvider ports={ports}>
            <PresetBatchDrawer open onOpenChange={vi.fn()} />
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>,
    );

    const claudeBox = screen.getByRole("checkbox", { name: "Claude Code" });
    await waitFor(() => expect(claudeBox).toBeEnabled());

    // Never pre-checks even confirmed installed apps until user explicitly selects
    expect(claudeBox).not.toBeChecked();
    expect(screen.getByRole("checkbox", { name: "Codex" })).toBeDisabled();
    expect(screen.getByRole("checkbox", { name: "WorkBuddy" })).toBeDisabled();
    expect(screen.getByRole("checkbox", { name: "OpenCode" })).toBeDisabled();
    expect(
      screen.getByRole("checkbox", { name: "Oh My Pi (omp)" }),
    ).toBeDisabled();
    expect(screen.getByRole("checkbox", { name: "Grok Build" })).toBeDisabled();
    expect(screen.getByText("未安装")).toBeVisible();
    expect(screen.getByText("未就绪")).toBeVisible();
    expect(screen.getAllByText("状态未知").length).toBeGreaterThanOrEqual(2);
    expect(screen.getByText("暂不可配置")).toBeVisible();

    await user.type(
      screen.getByPlaceholderText(/粘贴 .* API Key/),
      "sk-readiness-explicit-1",
    );
    expect(screen.getByRole("button", { name: "预览改动范围" })).toBeDisabled();

    await user.click(claudeBox);
    await user.click(screen.getByRole("button", { name: "预览改动范围" }));
    await screen.findByText("即将改动的配置文件");
    await user.click(screen.getByRole("button", { name: "确认一键写入" }));

    await waitFor(() =>
      expect(ports.providers.applyBatchSetup).toHaveBeenCalledTimes(1),
    );
    expect(
      vi
        .mocked(ports.providers.applyBatchSetup)
        .mock.calls[0][0].targets.map((item) => item.target),
    ).toEqual(["claude"]);
  });

  it("clears sensitive API key and invalidates preview on explicit preset switch, template deletion, and refresh loss without falling back to DeepSeek", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.agentInstallReadiness.get = vi.fn(async (agentId) =>
      makeReadiness(agentId, { installState: "installed" }),
    );
    let templates: Awaited<
      ReturnType<typeof ports.providers.listCustomGatewayTemplates>
    > = [
      {
        id: "custom-gw-team",
        name: "团队网关",
        summary: "内部共享",
        baseUrl: "https://team-gw.example/v1",
        anthropicBaseUrl: "https://team-gw.example/anthropic",
        defaultModelId: "team-model-1",
        codexProtocol: "responses",
        updatedAt: 1763553600000,
      },
    ];
    let failTemplates = false;
    ports.providers.listCustomGatewayTemplates = vi.fn(async () => {
      if (failTemplates) throw new Error("template store unavailable");
      return templates;
    });
    ports.providers.deleteCustomGatewayTemplate = vi.fn(async (id) => {
      templates = templates.filter((item) => item.id !== id);
      return true;
    });
    ports.providers.previewBatchSetup = vi.fn(
      async (req: BatchProviderPreviewRequest) => ({
        previewId: "switch-guard-preview",
        items: req.targets.map((t) => ({
          target: t.target,
          paths: [`~/.config/${t.target}/config`],
          baseUrl: t.baseUrl,
          modelId: t.modelId,
          ready: true,
        })),
      }),
    );

    let activeQueryClient!: QueryClient;
    function CaptureQueryClient() {
      activeQueryClient = useQueryClient();
      return null;
    }

    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    render(
      <MemoryRouter>
        <QueryClientProvider client={queryClient}>
          <FeatureProvider ports={ports}>
            <CaptureQueryClient />
            <PresetBatchDrawer open onOpenChange={vi.fn()} />
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>,
    );

    const claudeBox = screen.getByRole("checkbox", { name: "Claude Code" });
    await waitFor(() => expect(claudeBox).toBeEnabled());
    await user.click(claudeBox);

    // 1. Explicit switch clears API key and invalidates existing preview
    const keyInput = screen.getByPlaceholderText(/粘贴 .* API Key/);
    await user.type(keyInput, "sk-deepseek-old-secret");
    await user.click(screen.getByRole("button", { name: "预览改动范围" }));
    await screen.findByText("即将改动的配置文件");

    await user.click(screen.getByRole("radio", { name: /智谱 GLM/ }));
    expect(screen.getByPlaceholderText(/粘贴 智谱 GLM/)).toHaveValue("");
    expect(
      screen.getByRole("checkbox", { name: "Claude Code" }),
    ).not.toBeChecked();
    expect(screen.queryByText("即将改动的配置文件")).toBeNull();
    expect(screen.queryByRole("button", { name: "确认一键写入" })).toBeNull();

    // 2. Refresh losing selected custom template clears draft & forbids submit without falling back to DeepSeek
    await user.click(await screen.findByRole("radio", { name: /团队网关/ }));
    await user.type(
      screen.getByPlaceholderText(/粘贴 团队网关/),
      "sk-team-secret-must-clear",
    );
    await selectTargets(user, ["Claude Code"]);
    await user.click(screen.getByRole("button", { name: "预览改动范围" }));
    await screen.findByText("即将改动的配置文件");

    templates = [];
    await act(async () => {
      await activeQueryClient.invalidateQueries({
        queryKey: featureKeys.customGatewayTemplates,
      });
    });

    await waitFor(() => {
      expect(screen.queryByText("即将改动的配置文件")).toBeNull();
    });
    expect(screen.getByRole("radio", { name: /DeepSeek/ })).toHaveAttribute(
      "aria-checked",
      "false",
    );
    expect(screen.queryByRole("button", { name: "确认一键写入" })).toBeNull();
    expect(screen.getByRole("button", { name: "预览改动范围" })).toBeDisabled();
    expect(document.body.textContent).not.toContain(
      "sk-team-secret-must-clear",
    );

    // 3. List error while custom template selected forbids submit and never falls back to DeepSeek
    templates = [
      {
        id: "custom-gw-team-2",
        name: "备用网关",
        summary: "内部备用",
        baseUrl: "https://team-gw-2.example/v1",
        anthropicBaseUrl: undefined,
        defaultModelId: "team-model-2",
        codexProtocol: "responses" as const,
        apiKeyUrl: undefined,
        updatedAt: 1763553600001,
      },
    ];
    await act(async () => {
      await activeQueryClient.invalidateQueries({
        queryKey: featureKeys.customGatewayTemplates,
      });
    });
    await user.click(await screen.findByRole("radio", { name: /备用网关/ }));
    await user.type(
      screen.getByPlaceholderText(/粘贴 备用网关/),
      "sk-backup-secret-must-clear",
    );
    failTemplates = true;
    await act(async () => {
      await activeQueryClient.invalidateQueries({
        queryKey: featureKeys.customGatewayTemplates,
      });
    });
    await waitFor(() => {
      expect(
        screen.getByRole("button", { name: "预览改动范围" }),
      ).toBeDisabled();
    });
    expect(screen.getByRole("radio", { name: /DeepSeek/ })).toHaveAttribute(
      "aria-checked",
      "false",
    );
    expect(document.body.textContent).not.toContain(
      "sk-backup-secret-must-clear",
    );

    // 4. Deleting selected custom template clears draft and never falls back to DeepSeek
    failTemplates = false;
    await act(async () => {
      await activeQueryClient.invalidateQueries({
        queryKey: featureKeys.customGatewayTemplates,
      });
    });
    await user.click(await screen.findByRole("radio", { name: /备用网关/ }));
    await user.type(
      screen.getByPlaceholderText(/粘贴 备用网关/),
      "sk-delete-secret-must-clear",
    );
    await user.click(screen.getByRole("button", { name: "删除模板 备用网关" }));
    await waitFor(() =>
      expect(ports.providers.deleteCustomGatewayTemplate).toHaveBeenCalledWith(
        "custom-gw-team-2",
      ),
    );
    expect(screen.getByRole("radio", { name: /DeepSeek/ })).toHaveAttribute(
      "aria-checked",
      "false",
    );
    expect(screen.getByRole("button", { name: "预览改动范围" })).toBeDisabled();
    expect(document.body.textContent).not.toContain(
      "sk-delete-secret-must-clear",
    );
  });

  it("blocks Escape, close, and duplicate actions during delayed applyBatchSetup and still reports unknown/rollback_failed to parent even if unmounted", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.agentInstallReadiness.get = vi.fn(async (agentId) =>
      makeReadiness(agentId, { installState: "installed" }),
    );
    ports.providers.previewBatchSetup = vi.fn(
      async (req: BatchProviderPreviewRequest) => ({
        previewId: "delayed-apply-preview-1",
        items: req.targets.map((t) => ({
          target: t.target,
          paths: [`~/.config/${t.target}/config`],
          baseUrl: t.baseUrl,
          modelId: t.modelId,
          ready: true,
        })),
      }),
    );

    let resolveApply!: (value: BatchProviderApplyResult) => void;
    ports.providers.applyBatchSetup = vi.fn(
      () =>
        new Promise<BatchProviderApplyResult>((resolve) => {
          resolveApply = resolve;
        }),
    );

    const onOpenChange = vi.fn();
    const onBlockTargets = vi.fn();
    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });

    const view = render(
      <MemoryRouter>
        <QueryClientProvider client={queryClient}>
          <FeatureProvider ports={ports}>
            <PresetBatchDrawer
              open
              onOpenChange={onOpenChange}
              onBlockTargets={onBlockTargets}
            />
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>,
    );

    const claudeBox = screen.getByRole("checkbox", { name: "Claude Code" });
    const codexBox = screen.getByRole("checkbox", { name: "Codex" });
    await waitFor(() => expect(claudeBox).toBeEnabled());
    await user.click(claudeBox);
    await user.click(codexBox);
    await user.type(
      screen.getByPlaceholderText(/粘贴 .* API Key/),
      "sk-delayed-apply-1",
    );
    await user.click(screen.getByRole("button", { name: "预览改动范围" }));
    await screen.findByText("即将改动的配置文件");

    await user.click(screen.getByRole("button", { name: "确认一键写入" }));
    await waitFor(() =>
      expect(ports.providers.applyBatchSetup).toHaveBeenCalledTimes(1),
    );

    // While applying, Escape, footer close, and header close must NOT dismiss drawer or trigger duplicate writes
    await user.keyboard("{Escape}");
    expect(onOpenChange).not.toHaveBeenCalledWith(false);
    expect(screen.getByRole("button", { name: "关闭" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "关闭窗口" })).toBeDisabled();
    expect(ports.providers.applyBatchSetup).toHaveBeenCalledTimes(1);

    // Even if forcibly unmounted while applyBatchSetup is still in-flight, delayed unknown/rollback_failed MUST reach parent onBlockTargets
    view.unmount();
    await act(async () => {
      resolveApply({
        outcomes: [
          {
            target: "claude",
            status: "failed",
            message: "unknown",
            paths: ["~/.claude/settings.json"],
            receipt: {
              targetId: "claude",
              stage: "Readback",
              reason: "readback_failed",
              outcome: "unknown",
              beforeRevision: "unversioned",
            },
          },
          {
            target: "codex",
            status: "failed",
            message: "rollback_failed",
            paths: ["~/.codex/config.toml"],
            receipt: {
              targetId: "codex",
              stage: "Rollback",
              reason: "rollback_failed",
              outcome: "rollback_failed",
              beforeRevision: "rev-1",
            },
          },
        ],
      });
    });

    await waitFor(() => expect(onBlockTargets).toHaveBeenCalledTimes(1));
    expect(onBlockTargets).toHaveBeenCalledWith(
      expect.arrayContaining([
        expect.objectContaining({ target: "claude", outcome: "unknown" }),
        expect.objectContaining({
          target: "codex",
          outcome: "rollback_failed",
        }),
      ]),
    );
  });

  it("clears busy and discards stale preview when template refresh invalidates an in-flight preview, allowing a fresh preview and submit", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    stubAllInstalledReadiness(ports);

    let templates: Awaited<
      ReturnType<typeof ports.providers.listCustomGatewayTemplates>
    > = [
      {
        id: "custom-gw-inflight",
        name: "易失网关",
        summary: "测试刷新失效",
        baseUrl: "https://volatile-gw.example/v1",
        anthropicBaseUrl: "https://volatile-gw.example/anthropic",
        defaultModelId: "volatile-model",
        codexProtocol: "responses",
        updatedAt: 1763553600000,
      },
    ];
    ports.providers.listCustomGatewayTemplates = vi.fn(async () => templates);

    let resolvePreview1!: (value: BatchProviderPreviewResult) => void;
    let previewCall = 0;
    ports.providers.previewBatchSetup = vi.fn(
      (req: BatchProviderPreviewRequest) => {
        previewCall += 1;
        if (previewCall === 1) {
          return new Promise<BatchProviderPreviewResult>((resolve) => {
            resolvePreview1 = resolve;
          });
        }
        return Promise.resolve({
          previewId: `fresh-preview-${previewCall}`,
          items: req.targets.map((t) => ({
            target: t.target,
            paths: [`~/.config/${t.target}/fresh-config`],
            baseUrl: t.baseUrl,
            modelId: t.modelId,
            ready: true,
          })),
        });
      },
    );
    ports.providers.applyBatchSetup = vi.fn(
      async (req: BatchProviderApplyRequest) => ({
        outcomes: req.targets.map((t) => ({
          target: t.target,
          status: "applied" as const,
          message: "ok",
          paths: [`~/.config/${t.target}/fresh-config`],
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

    let activeQueryClient!: QueryClient;
    function CaptureQueryClient() {
      activeQueryClient = useQueryClient();
      return null;
    }

    render(
      <MemoryRouter>
        <QueryClientProvider
          client={
            new QueryClient({ defaultOptions: { queries: { retry: false } } })
          }
        >
          <FeatureProvider ports={ports}>
            <CaptureQueryClient />
            <PresetBatchDrawer open onOpenChange={vi.fn()} />
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>,
    );

    const claudeBox = screen.getByRole("checkbox", { name: "Claude Code" });
    await waitFor(() => expect(claudeBox).toBeEnabled());
    await user.click(await screen.findByRole("radio", { name: /易失网关/ }));
    await user.type(
      screen.getByPlaceholderText(/粘贴 易失网关/),
      "sk-volatile-secret-1",
    );
    await user.click(claudeBox);

    await user.click(screen.getByRole("button", { name: "预览改动范围" }));
    await waitFor(() =>
      expect(ports.providers.previewBatchSetup).toHaveBeenCalledTimes(1),
    );
    // Checkboxes stay disabled while preview is in-flight
    expect(claudeBox).toBeDisabled();

    // Template list refreshes and drops the selected custom template while preview #1 is still in-flight
    templates = [];
    await act(async () => {
      await activeQueryClient.invalidateQueries({
        queryKey: featureKeys.customGatewayTemplates,
      });
    });
    expect(
      await screen.findByText(/此前选中的自定义模板已不存在/),
    ).toBeVisible();

    // Resolve stale preview #1 after invalidation
    await act(async () => {
      resolvePreview1({
        previewId: "stale-preview-1",
        items: [
          {
            target: "claude",
            paths: ["~/.claude/stale-settings.json"],
            baseUrl: "https://volatile-gw.example/anthropic",
            modelId: "volatile-model",
            ready: true,
          },
        ],
      });
    });

    // Stale preview #1 must NEVER display or submit, and busy MUST clear so user can re-select and preview again
    expect(screen.queryByText("即将改动的配置文件")).toBeNull();
    expect(screen.queryByText("~/.claude/stale-settings.json")).toBeNull();
    expect(screen.queryByRole("button", { name: "确认一键写入" })).toBeNull();

    const deepseekRadio = screen.getByRole("radio", { name: /DeepSeek/ });
    await waitFor(() => expect(deepseekRadio).toBeEnabled());
    await user.click(deepseekRadio);
    expect(
      screen.getByRole("checkbox", { name: "Claude Code" }),
    ).not.toBeChecked();
    await selectTargets(user, ["Claude Code"]);
    await user.type(
      screen.getByPlaceholderText(/粘贴 DeepSeek/),
      "sk-fresh-deepseek-2",
    );
    await user.click(screen.getByRole("button", { name: "预览改动范围" }));
    expect(await screen.findByText("即将改动的配置文件")).toBeVisible();
    expect(screen.getByText(/fresh-config/)).toBeVisible();

    await user.click(screen.getByRole("button", { name: "确认一键写入" }));
    await waitFor(() =>
      expect(ports.providers.applyBatchSetup).toHaveBeenCalledTimes(1),
    );
    const writeReq = vi.mocked(ports.providers.applyBatchSetup).mock
      .calls[0]?.[1] as WriteRequest;
    expect(writeReq.previewId).toBe("fresh-preview-2");
    expect(writeReq.previewId).not.toBe("stale-preview-1");
  });

  it("clears busy without showing stale preview when input changes or drawer closes during an in-flight preview, and keeps busy active for a newer overlapping preview", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    stubAllInstalledReadiness(ports);

    const deferredPreviews: Array<{
      resolve: (value: BatchProviderPreviewResult) => void;
    }> = [];
    ports.providers.previewBatchSetup = vi.fn(
      () =>
        new Promise<BatchProviderPreviewResult>((resolve) => {
          deferredPreviews.push({ resolve });
        }),
    );

    const onOpenChange = vi.fn();
    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    const { rerender } = render(
      <MemoryRouter>
        <QueryClientProvider client={queryClient}>
          <FeatureProvider ports={ports}>
            <PresetBatchDrawer open onOpenChange={onOpenChange} />
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>,
    );

    const claudeBox = screen.getByRole("checkbox", { name: "Claude Code" });
    await waitFor(() => expect(claudeBox).toBeEnabled());
    await user.click(claudeBox);

    const keyInput = screen.getByPlaceholderText(/粘贴 .* API Key/);
    await user.type(keyInput, "sk-preview-input-1");
    await user.click(screen.getByRole("button", { name: "预览改动范围" }));
    await waitFor(() => expect(deferredPreviews).toHaveLength(1));

    // Simulate input change during in-flight preview -> invalidates gen, must NOT wedge busy
    fireEvent.change(keyInput, { target: { value: "sk-preview-input-2" } });

    // User can immediately start preview #2 even before stale preview #1 settles
    const previewBtn = screen.getByRole("button", { name: "预览改动范围" });
    expect(previewBtn).toBeEnabled();
    await user.click(previewBtn);
    await waitFor(() => expect(deferredPreviews).toHaveLength(2));

    // Stale preview #1 resolves while preview #2 is still in-flight -> ignored AND does not clear busy for preview #2
    await act(async () => {
      deferredPreviews[0]?.resolve({
        previewId: "stale-input-preview-1",
        items: [
          {
            target: "claude",
            paths: ["~/.claude/stale-1.json"],
            baseUrl: "https://stale-1.example",
            modelId: "stale-1",
            ready: true,
          },
        ],
      });
    });
    expect(screen.queryByText("即将改动的配置文件")).toBeNull();
    expect(screen.getByRole("button", { name: "正在检查…" })).toBeDisabled();

    // Fresh preview #2 resolves -> displayed cleanly and busy clears
    await act(async () => {
      deferredPreviews[1]?.resolve({
        previewId: "fresh-input-preview-2",
        items: [
          {
            target: "claude",
            paths: ["~/.claude/fresh-2.json"],
            baseUrl: "https://fresh-2.example",
            modelId: "fresh-2",
            ready: true,
          },
        ],
      });
    });
    expect(await screen.findByText("即将改动的配置文件")).toBeVisible();
    expect(screen.getByText(/fresh-2\.json/)).toBeVisible();
    expect(screen.queryByText(/stale-1\.json/)).toBeNull();

    // Close & reopen same mounted drawer while preview #3 is in-flight -> must NOT wedge busy
    await user.click(screen.getByRole("button", { name: "返回修改" }));
    await user.click(screen.getByRole("button", { name: "预览改动范围" }));
    await waitFor(() => expect(deferredPreviews).toHaveLength(3));
    await user.click(screen.getByRole("button", { name: "关闭" }));
    expect(onOpenChange).toHaveBeenCalledWith(false);

    rerender(
      <MemoryRouter>
        <QueryClientProvider client={queryClient}>
          <FeatureProvider ports={ports}>
            <PresetBatchDrawer open={false} onOpenChange={onOpenChange} />
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>,
    );
    rerender(
      <MemoryRouter>
        <QueryClientProvider client={queryClient}>
          <FeatureProvider ports={ports}>
            <PresetBatchDrawer open onOpenChange={onOpenChange} />
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>,
    );

    await act(async () => {
      deferredPreviews[2]?.resolve({
        previewId: "stale-close-preview-3",
        items: [
          {
            target: "claude",
            paths: ["~/.claude/stale-3.json"],
            baseUrl: "https://stale-3.example",
            modelId: "stale-3",
            ready: true,
          },
        ],
      });
    });
    expect(screen.queryByText("即将改动的配置文件")).toBeNull();
    expect(screen.getByRole("checkbox", { name: "Claude Code" })).toBeEnabled();
    expect(
      screen.getByRole("checkbox", { name: "Claude Code" }),
    ).not.toBeChecked();
    expect(screen.getByRole("button", { name: "预览改动范围" })).toBeDisabled();
    await selectTargets(user, ["Claude Code"]);
    await user.type(
      screen.getByPlaceholderText(/粘贴 .* API Key/),
      "sk-after-reopen",
    );
    expect(screen.getByRole("button", { name: "预览改动范围" })).toBeEnabled();
  });
});

const templateA = {
  id: "demo-a",
  name: "网关甲",
  summary: "合成配置",
  baseUrl: "https://a.example.test/v1",
  defaultModelId: "model-a",
  codexProtocol: "responses" as const,
  updatedAt: 1,
};
const templateB = {
  ...templateA,
  id: "demo-b",
  name: "网关乙",
  baseUrl: "https://b.example.test/v1",
};

function renderTemplateSession(blockCodex = false) {
  const ports = createBrowserFeaturePorts();
  stubAllInstalledReadiness(ports);
  ports.providers.listCustomGatewayTemplates = vi.fn(async () => [
    templateA,
    templateB,
  ]);
  ports.providers.previewBatchSetup = vi.fn(
    async (request: BatchProviderPreviewRequest) => ({
      previewId: "template-preview-1",
      items: request.targets.map(({ target, baseUrl, modelId }) => ({
        target,
        baseUrl,
        modelId,
        ready: true,
        paths: [],
      })),
    }),
  );
  ports.providers.applyBatchSetup = vi.fn(
    async (
      request: BatchProviderApplyRequest,
    ): Promise<BatchProviderApplyResult> => ({
      outcomes: request.targets.map(({ target }) => ({
        target,
        paths: [],
        status: "applied",
        message: "已更新",
        receipt: {
          targetId: target,
          stage: "Readback",
          reason: "confirmed",
          outcome: "confirmed",
          beforeRevision: "unversioned",
        },
      })),
    }),
  );
  let queryClient!: QueryClient;
  function CaptureQueryClient() {
    queryClient = useQueryClient();
    return null;
  }
  const onOpenChange = vi.fn();
  const user = userEvent.setup();
  render(
    <MemoryRouter>
      <FeatureProvider ports={ports}>
        <CaptureQueryClient />
        <PresetBatchDrawer
          open
          onOpenChange={onOpenChange}
          blockedTargets={
            blockCodex
              ? { codex: { target: "codex", outcome: "unknown" } }
              : undefined
          }
        />
      </FeatureProvider>
    </MemoryRouter>,
  );
  return { ports, user, queryClient, onOpenChange };
}

describe("template session", () => {
  it("OpenCode 配置未变化且 omp 预览失效时，只重新预览并提交 omp", async () => {
    const { user, ports } = renderTemplateSession();
    vi.mocked(ports.providers.applyBatchSetup).mockResolvedValueOnce({
      outcomes: [
        {
          target: "opencode",
          status: "failed",
          message: "已生效",
          paths: [],
          receipt: {
            targetId: "opencode",
            stage: "Rollback",
            reason: "no_change",
            outcome: "not_written",
            beforeRevision: "same",
            afterRevision: "same",
          },
        },
        {
          target: "omp",
          status: "failed",
          message: "已写入并生效",
          paths: [],
          receipt: {
            targetId: "omp",
            stage: "Readback",
            reason: "preview_stale",
            outcome: "not_written",
            beforeRevision: "unversioned",
          },
        },
      ],
    });
    await user.click(await screen.findByRole("radio", { name: /网关甲/ }));
    await user.type(screen.getByPlaceholderText(/粘贴 网关甲/), "sample-key-a");
    await selectTargets(user, ["OpenCode", "Oh My Pi (omp)"]);
    await user.click(screen.getByRole("button", { name: "预览改动范围" }));
    await user.click(
      await screen.findByRole("button", { name: "确认一键写入" }),
    );
    const results = await screen.findByRole("region", { name: "批量写入结果" });
    expect(results).toHaveTextContent("本地配置未变化");
    expect(results).not.toHaveTextContent(/已写入本地配置|已生效|已采用/);
    const preview = vi.mocked(ports.providers.previewBatchSetup);
    const apply = vi.mocked(ports.providers.applyBatchSetup);
    expect(apply.mock.calls[0][0].targets.map((t) => t.target)).toEqual([
      "opencode",
      "omp",
    ]);
    await user.click(screen.getByRole("button", { name: "重新预览 (1)" }));
    const confirm = await screen.findByRole("button", { name: "确认一键写入" });
    expect(preview.mock.calls[1][0].targets.map((t) => t.target)).toEqual([
      "omp",
    ]);
    expect(apply).toHaveBeenCalledTimes(1);
    await user.click(confirm);
    expect(apply.mock.calls[1][0].targets.map((t) => t.target)).toEqual([
      "omp",
    ]);
    expect(await screen.findByText("已写入本地配置")).toBeVisible();
  });

  it.each([
    ["缺少回执", undefined],
    ["仅写入未读回", { stage: "Write" }],
    ["核对的不是当前软件", { targetId: "omp" }],
    ["核对失败", { reason: "readback_failed" }],
  ] as const)("返回已提交但%s时保留草稿，暂停重复写入", async (_, change) => {
    const { user, ports } = renderTemplateSession();
    vi.mocked(ports.providers.applyBatchSetup).mockResolvedValueOnce({
      outcomes: [
        {
          target: "codex",
          paths: [],
          status: "applied",
          message: "目标软件已采用",
          receipt: change && {
            targetId: "codex",
            stage: "Readback",
            reason: "confirmed",
            outcome: "confirmed",
            beforeRevision: "unversioned",
            ...change,
          },
        },
      ],
    });
    await user.click(await screen.findByRole("radio", { name: /网关甲/ }));
    const key = screen.getByPlaceholderText(/粘贴 网关甲/);
    await user.type(key, "sample-key-a");
    await selectTargets(user, ["Codex"]);
    await user.click(screen.getByRole("button", { name: "预览改动范围" }));
    await user.click(
      await screen.findByRole("button", { name: "确认一键写入" }),
    );
    const results = await screen.findByRole("region", { name: "批量写入结果" });
    expect(results).toHaveTextContent("结果待确认");
    expect(results).not.toHaveTextContent(/已写入本地配置|已采用|已生效/);
    expect(key).toHaveValue("sample-key-a");
    expect(screen.getByRole("checkbox", { name: "Codex" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "重新检查" })).toBeEnabled();
    expect(screen.queryByRole("button", { name: /重新预览失败项/ })).toBeNull();
  });

  it("unbinds the old key and choices on a same-id endpoint change even when the old preview resolves late", async () => {
    const { user, ports, queryClient } = renderTemplateSession();
    let release!: () => void;
    const delayed = new Promise<void>((resolve) => {
      release = resolve;
    });
    const preview = vi
      .mocked(ports.providers.previewBatchSetup)
      .getMockImplementation()!;
    vi.mocked(ports.providers.previewBatchSetup).mockImplementationOnce(
      async (request) => {
        await delayed;
        return preview(request);
      },
    );
    await user.click(await screen.findByRole("radio", { name: /网关甲/ }));
    const key = screen.getByPlaceholderText(/粘贴 网关甲/);
    await user.type(key, "example-key-a");
    await selectTargets(user, ["Codex", "Claude Code", "Claude Code"]);
    expect(key).toHaveValue("example-key-a");
    await user.click(screen.getByRole("button", { name: "预览改动范围" }));
    await waitFor(() =>
      expect(ports.providers.previewBatchSetup).toHaveBeenCalledTimes(1),
    );
    await act(async () => {
      queryClient.setQueryData(featureKeys.customGatewayTemplates, [
        {
          ...templateA,
          baseUrl: "https://changed.example.test/v1",
          summary: "已切换地址",
        },
        templateB,
      ]);
    });
    await screen.findByRole("radio", { name: /网关甲.*已切换地址/ });
    await act(async () => release());
    await waitFor(() => expect(key).toHaveValue(""));
    expect(screen.getByRole("checkbox", { name: "Codex" })).not.toBeChecked();
    expect(screen.queryByRole("button", { name: "确认一键写入" })).toBeNull();
    expect(ports.providers.applyBatchSetup).not.toHaveBeenCalled();
    await act(async () => {
      queryClient.setQueryData(featureKeys.customGatewayTemplates, [
        templateA,
        templateB,
      ]);
    });
    await screen.findByRole("radio", { name: /网关甲.*合成配置/ });
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "预览改动范围" }),
      ).toBeDisabled(),
    );
    expect(key).toHaveValue("");
    expect(screen.queryByRole("button", { name: "确认一键写入" })).toBeNull();
  });

  it("keeps choices on a metadata refresh but clears them when the selected model or template changes", async () => {
    const { user, queryClient } = renderTemplateSession();
    await user.click(await screen.findByRole("radio", { name: /网关甲/ }));
    await user.type(screen.getByPlaceholderText(/粘贴 网关甲/), "sample-a");
    await selectTargets(user, ["Codex"]);
    await act(async () => {
      queryClient.setQueryData(featureKeys.customGatewayTemplates, [
        { ...templateA, updatedAt: 2 },
        templateB,
      ]);
    });
    const checkbox = screen.getByRole("checkbox", { name: "Codex" });
    expect(checkbox).toBeChecked();
    expect(screen.getByPlaceholderText(/粘贴 网关甲/)).toHaveValue("sample-a");
    await act(async () => {
      queryClient.setQueryData(featureKeys.customGatewayTemplates, [
        { ...templateA, defaultModelId: "other-model" },
        templateB,
      ]);
    });
    await screen.findAllByText("other-model · responses");
    expect(screen.getByPlaceholderText(/粘贴 网关甲/)).toHaveValue("");
    expect(checkbox).not.toBeChecked();
    await selectTargets(user, ["Codex"]);
    await user.click(screen.getByRole("radio", { name: /网关乙/ }));
    expect(screen.getByRole("checkbox", { name: "Codex" })).not.toBeChecked();
  });

  it("previews and applies only selected Claude while Codex still needs reconciliation", async () => {
    const { user, ports } = renderTemplateSession(true);
    await user.click(await screen.findByRole("radio", { name: /网关甲/ }));
    await user.type(
      screen.getByPlaceholderText(/粘贴 网关甲/),
      "example-key-a",
    );
    const blocked = screen.getByRole("checkbox", { name: "Codex" });
    expect(blocked).toBeDisabled();
    await selectTargets(user, ["Claude Code"]);
    expect(screen.getByRole("button", { name: "重新检查" })).toBeEnabled();
    await user.click(screen.getByRole("button", { name: "预览改动范围" }));
    await user.click(
      await screen.findByRole("button", { name: "确认一键写入" }),
    );
    await waitFor(() =>
      expect(ports.providers.applyBatchSetup).toHaveBeenCalledTimes(1),
    );
    expect(
      vi
        .mocked(ports.providers.previewBatchSetup)
        .mock.calls[0][0].targets.map((t) => t.target),
    ).toEqual(["claude"]);
    expect(
      vi
        .mocked(ports.providers.applyBatchSetup)
        .mock.calls[0][0].targets.map((t) => t.target),
    ).toEqual(["claude"]);
    expect(blocked).toBeDisabled();
    expect(
      await screen.findByRole("button", { name: "重新检查" }),
    ).toBeEnabled();
  });

  it("keeps uncertain writes blocked without offering old retry targets after the template changed during apply", async () => {
    const { user, ports, queryClient } = renderTemplateSession();
    let finish!: (result: BatchProviderApplyResult) => void;
    vi.mocked(ports.providers.applyBatchSetup).mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
    );
    await user.click(await screen.findByRole("radio", { name: /网关甲/ }));
    const key = screen.getByPlaceholderText(/粘贴 网关甲/);
    await user.type(key, "sample-key-a");
    await selectTargets(user, ["Codex", "Claude Code"]);
    await user.click(screen.getByRole("button", { name: "预览改动范围" }));
    await user.click(
      await screen.findByRole("button", { name: "确认一键写入" }),
    );
    await waitFor(() =>
      expect(ports.providers.applyBatchSetup).toHaveBeenCalledTimes(1),
    );
    await act(async () => {
      queryClient.setQueryData(featureKeys.customGatewayTemplates, [
        { ...templateA, codexProtocol: "chat" },
        templateB,
      ]);
    });
    await waitFor(() => expect(key).toHaveValue(""));
    await act(async () =>
      finish({
        outcomes: [
          {
            target: "codex",
            status: "failed",
            message: "",
            paths: [],
            receipt: {
              targetId: "codex",
              stage: "Readback",
              reason: "readback_failed",
              outcome: "unknown",
              beforeRevision: "unversioned",
            },
          },
          {
            target: "claude",
            status: "failed",
            message: "",
            paths: [],
            receipt: {
              targetId: "claude",
              stage: "Write",
              reason: "lock_unavailable",
              outcome: "not_written",
              beforeRevision: "unversioned",
            },
          },
        ],
      }),
    );
    expect(await screen.findByText("结果待确认，已暂停写入")).toBeVisible();
    expect(screen.getByRole("checkbox", { name: "Codex" })).toBeDisabled();
    expect(
      screen.getByRole("checkbox", { name: "Claude Code" }),
    ).not.toBeChecked();
    expect(screen.queryByRole("button", { name: /重新预览/ })).toBeNull();
    expect(ports.providers.applyBatchSetup).toHaveBeenCalledTimes(1);
  });

  it("preserves separate new and edit drafts while collapsed or switched until explicitly cancelled", async () => {
    const { user } = renderTemplateSession();
    const create = () => screen.getByRole("button", { name: /新建自定义模板/ });
    const field = () => screen.getByLabelText("模板名称");
    const edit = (name: string) =>
      screen.getByRole("button", { name: "编辑模板 " + name });
    await user.click(create());
    await user.type(field(), "未保存新模板");
    await user.click(screen.getByRole("button", { name: "收起模板编辑" }));
    await user.click(create());
    expect(field()).toHaveValue("未保存新模板");
    await user.click(edit("网关甲"));
    await user.type(field(), "草稿");
    await user.click(edit("网关乙"));
    expect(field()).toHaveValue("网关乙");
    await user.click(edit("网关甲"));
    expect(field()).toHaveValue("网关甲草稿");
    await user.click(screen.getByRole("button", { name: "取消" }));
    await user.click(edit("网关甲"));
    expect(field()).toHaveValue("网关甲");
    await user.click(screen.getByRole("button", { name: "收起模板编辑" }));
    await user.click(create());
    expect(field()).toHaveValue("未保存新模板");
    await user.click(screen.getByRole("button", { name: "取消" }));
    await user.click(create());
    expect(field()).toHaveValue("");
  });

  it("locks editing and every close action until a delayed save fails and keeps the submitted draft", async () => {
    const { user, ports, onOpenChange } = renderTemplateSession();
    let fail!: (error: Error) => void;
    ports.providers.saveCustomGatewayTemplate = vi.fn(
      () =>
        new Promise<never>((_, reject) => {
          fail = reject;
        }),
    );
    await user.click(
      await screen.findByRole("button", { name: "编辑模板 网关甲" }),
    );
    const field = screen.getByLabelText("模板名称");
    await user.type(field, "待保存");
    await user.click(screen.getByRole("button", { name: "保存模板" }));
    await user.keyboard("{Escape}");
    expect(onOpenChange).not.toHaveBeenCalledWith(false);
    expect(field).toBeDisabled();
    expect(
      screen.getByRole("button", { name: "Chat Completions" }),
    ).toBeDisabled();
    expect(screen.getByRole("button", { name: "关闭" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "关闭窗口" })).toBeDisabled();
    await user.type(field, "不会生效");
    await act(async () => fail(new Error("synthetic-only")));
    expect(await screen.findByText(/保存自定义模板失败/)).toBeVisible();
    expect(field).toBeEnabled();
    expect(field).toHaveValue("网关甲待保存");
    expect(ports.providers.saveCustomGatewayTemplate).toHaveBeenCalledTimes(1);
    expect(document.body.textContent).not.toContain("synthetic-only");
    await user.keyboard("{Escape}");
    expect(onOpenChange).toHaveBeenCalledWith(false);
  });

  it("blocks batch write and renders safe Chinese header review details without internal enums or secrets when headers block or have rows, while keeping clean empty headers visually unchanged", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    stubAllInstalledReadiness(ports);

    let previewCall = 0;
    ports.providers.previewBatchSetup = vi.fn(
      async (req: BatchProviderPreviewRequest) => {
        previewCall += 1;
        if (previewCall === 1) {
          return {
            previewId: "44444444-4444-4444-8444-444444444444",
            items: req.targets.map((t) =>
              t.target === "codex"
                ? {
                    target: t.target,
                    paths: ["~/.codex/config.toml"],
                    baseUrl: t.baseUrl,
                    modelId: t.modelId,
                    // Even if ready were erroneously true, UI defense-in-depth must still forbid write!
                    ready: false,
                    headers: {
                      hasCustomHeaders: false,
                      hasManagedTargetHeaders: true,
                      blocker: "external_conflict" as const,
                      rows: [
                        {
                          side: "target" as const,
                          name: "x-team-id",
                          kind: "literal" as const,
                          sensitive: false,
                          action: "conflict" as const,
                        },
                        {
                          side: "target" as const,
                          name: "x-redacted",
                          kind: "external" as const,
                          sensitive: true,
                          action: "conflict" as const,
                          code: "external_conflict" as const,
                        },
                      ],
                    },
                  }
                : {
                    target: t.target,
                    paths: [`~/.config/${t.target}/config`],
                    baseUrl: t.baseUrl,
                    modelId: t.modelId,
                    ready: true,
                    headers: {
                      hasCustomHeaders: false,
                      hasManagedTargetHeaders: false,
                      rows: [],
                    },
                  },
            ),
          };
        }
        return {
          previewId: "55555555-5555-4555-8555-555555555555",
          items: req.targets.map((t) => ({
            target: t.target,
            paths: [`~/.config/${t.target}/config`],
            baseUrl: t.baseUrl,
            modelId: t.modelId,
            ready: true,
            headers: {
              hasCustomHeaders: false,
              hasManagedTargetHeaders: false,
              rows: [],
            },
          })),
        };
      },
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

    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    render(
      <MemoryRouter>
        <QueryClientProvider client={queryClient}>
          <FeatureProvider ports={ports}>
            <PresetBatchDrawer open onOpenChange={vi.fn()} />
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>,
    );

    await user.type(
      screen.getByPlaceholderText(/粘贴 .* API Key/),
      "sk-batch-header-guard-secret",
    );
    await selectTargets(user, ["Claude Code", "Codex"]);
    await user.click(screen.getByRole("button", { name: "预览改动范围" }));

    const preview = await screen.findByRole("region", {
      name: "即将改动的配置文件预览",
    });
    expect(screen.getByRole("button", { name: "确认一键写入" })).toBeDisabled();
    expect(ports.providers.applyBatchSetup).not.toHaveBeenCalled();

    // Displays public header name, redacted placeholder, target context, no-silent-loss & clear next step
    expect(preview).toHaveTextContent("x-team-id");
    expect(preview).toHaveTextContent("已脱敏请求头");
    expect(preview).toHaveTextContent(/目标/);
    expect(preview).toHaveTextContent(/冲突|覆盖/);
    expect(preview).toHaveTextContent(/静默/);
    expect(preview).toHaveTextContent(/下一步|取消勾选|单独核对/);

    // Must NEVER display raw internal enum strings or secret values
    const text = document.body.textContent ?? "";
    for (const forbidden of [
      "external_conflict",
      "unsupported_client",
      "plaintext_confirmation_required",
      "requires_plan",
      "x-redacted",
      "sk-batch-header-guard-secret",
    ]) {
      expect(text).not.toContain(forbidden);
    }

    // Unchecking the blocked Codex target via keyboard clears stale preview; re-previewing clean Claude keeps existing visuals and enables apply
    const codexBox = screen.getByRole("checkbox", { name: "Codex" });
    codexBox.focus();
    await user.keyboard(" ");
    expect(screen.queryByRole("button", { name: "确认一键写入" })).toBeNull();

    await user.click(screen.getByRole("button", { name: "预览改动范围" }));
    const cleanPreview = await screen.findByRole("region", {
      name: "即将改动的配置文件预览",
    });
    expect(cleanPreview).not.toHaveTextContent("自定义请求头");
    expect(cleanPreview).not.toHaveTextContent("已脱敏请求头");
    const applyBtn = screen.getByRole("button", { name: "确认一键写入" });
    expect(applyBtn).toBeEnabled();
    await user.click(applyBtn);

    await waitFor(() =>
      expect(ports.providers.applyBatchSetup).toHaveBeenCalledTimes(1),
    );
    const writeReq = vi.mocked(ports.providers.applyBatchSetup).mock
      .calls[0]?.[1] as WriteRequest;
    expect(writeReq.previewId).toBe("55555555-5555-4555-8555-555555555555");
  });

  it("also forbids batch write when header rows exist without a blocker (retain rows) or even if ready is mistakenly true", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    stubAllInstalledReadiness(ports);

    ports.providers.previewBatchSetup = vi.fn(
      async (req: BatchProviderPreviewRequest) => ({
        previewId: "66666666-6666-4666-8666-666666666666",
        items: req.targets.map((t) => ({
          target: t.target,
          paths: ["~/.codex/config.toml"],
          baseUrl: t.baseUrl,
          modelId: t.modelId,
          ready: true,
          headers: {
            hasCustomHeaders: false,
            hasManagedTargetHeaders: true,
            rows: [
              {
                side: "target" as const,
                name: "x-org-scope",
                kind: "literal" as const,
                sensitive: false,
                action: "retain" as const,
              },
            ],
          },
        })),
      }),
    );
    ports.providers.applyBatchSetup = vi.fn();

    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    render(
      <MemoryRouter>
        <QueryClientProvider client={queryClient}>
          <FeatureProvider ports={ports}>
            <PresetBatchDrawer open onOpenChange={vi.fn()} />
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>,
    );

    await user.type(
      screen.getByPlaceholderText(/粘贴 .* API Key/),
      "sk-retain-block-test",
    );
    await selectTargets(user, ["Codex"]);
    await user.click(screen.getByRole("button", { name: "预览改动范围" }));

    expect(await screen.findByText("x-org-scope")).toBeVisible();
    expect(screen.getByRole("button", { name: "确认一键写入" })).toBeDisabled();
    expect(document.body.textContent).not.toContain("retain");
    expect(ports.providers.applyBatchSetup).not.toHaveBeenCalled();
  });
});
