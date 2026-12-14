import { invalidateAfterSnapshotUndo } from "@/shared/features/change-snapshots-ui/invalidateAfterUndo";
import { featureKeys } from "@/shared/features/queries";
import {
  QueryClient,
  QueryClientProvider,
  useQueryClient,
} from "@tanstack/react-query";
import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router-dom";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { reconcileTargetAuthority } from "@/pages/models/writeReconcile";
import { ModelsPage } from "@/pages/models/Page";
import { OmpModelsPanel } from "@/pages/models/OmpModelsPanel";
import { OpenCodeModelsPanel } from "@/pages/models/OpenCodeModelsPanel";
import { PresetBatchDrawer } from "@/pages/models/PresetBatchDrawer";
import {
  describeBatchTargetOutcome,
  describeReceiptOutcome,
} from "@/pages/models/writeReceipts";
import {
  getUndoToastsSnapshot,
  resetUndoToastStore,
} from "@/shared/features/change-snapshots-ui/undoToastStore";
import {
  classifyBatchSetupCommandError,
  type BatchProviderApplyRequest,
  type BatchProviderPreviewRequest,
  type BatchProviderPreviewResult,
  type OpenCodeModelSnapshot,
} from "@/shared/features/models";
import {
  OmpPortError,
  type OmpConfigRead,
  type OmpSavePreview,
  type OmpSaveRequest,
} from "@/shared/features/omp";
import { FeatureProvider } from "@/shared/features/provider";
import {
  WorkspacePackExportError,
  ensureWorkspacePackExtension,
  hasWorkspacePackExtension,
  type WorkspacePackExportOutcome,
  type WorkspacePackExportPreview,
} from "@/shared/features/workspace-transfer";
import { WorkspaceTransferDialog } from "@/shared/features/workspace-transfer-ui/WorkspaceTransferDialog";
import {
  WriteReceiptCommandError,
  type TargetReceipt,
  type WriteRequest,
} from "@/shared/features/write-receipts";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { TooltipProvider } from "@/shared/ui/primitives";
import { mockReadiness, readinessFixture } from "../mcp/assignmentReadiness";

const SNAPSHOT_ID = "cccccccc-cccc-4ccc-8ccc-ccccccccccc9";

function makeExportPreview(): WorkspacePackExportPreview {
  return {
    counts: {
      models: 1,
      customTemplates: 0,
      mcpServers: 0,
      prompts: 0,
      skills: 0,
      sessionsIncluded: 0,
      sessionsExcluded: 0,
    },
    apiKeyCount: 1,
    breakdown: {
      modelsBytes: 512,
      templatesBytes: 0,
      mcpBytes: 0,
      promptsBytes: 0,
      skillsBytes: 0,
      sessionsBytes: 0,
      totalUncompressedBytes: 512,
      estimatedCompressedBytes: 256,
      softWarningBytes: 80 * 1024 * 1024,
      hardLimitBytes: 100 * 1024 * 1024,
      withinHardLimit: true,
    },
    warnings: [],
  };
}

function makeOmpRead(overrides: Partial<OmpConfigRead> = {}): OmpConfigRead {
  return {
    profile: "default",
    modelsPath: "~/.omp/agent/models.yml",
    configPath: "~/.omp/agent/config.yml",
    modelsRevision: "rev-m1",
    configRevision: "rev-c1",
    providers: [],
    defaultModel: null,
    modelsFileStatus: "notFound",
    configFileStatus: "notFound",
    ...overrides,
  };
}

describe("#500 independent review audit reproductions", () => {
  beforeEach(() => {
    resetUndoToastStore();
  });

  it("[Issue #1] preserves unresolved target A and API key when retrying only retryable target B in PresetBatchDrawer, and editing key does not clear block", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { "claude-code": "installed", codex: "installed" });

    let previewSeq = 0;
    ports.providers.previewBatchSetup = vi.fn(
      async (req: BatchProviderPreviewRequest) => {
        previewSeq += 1;
        return {
          previewId: `native-repro-1-${previewSeq}`,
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

    let call = 0;
    ports.providers.applyBatchSetup = vi.fn(
      async (req: BatchProviderApplyRequest) => {
        call += 1;
        if (call === 1) {
          return {
            outcomes: req.targets.map((t) => {
              if (t.target === "claude") {
                return {
                  target: t.target,
                  status: "failed" as const,
                  message: "rollback failed",
                  paths: ["~/.claude/settings.json"],
                  receipt: {
                    targetId: t.target,
                    stage: "Rollback" as const,
                    reason: "rollback_failed",
                    outcome: "rollback_failed" as const,
                    beforeRevision: "unversioned",
                  },
                };
              }
              if (t.target === "codex") {
                return {
                  target: t.target,
                  status: "failed" as const,
                  message: "not written",
                  paths: ["~/.codex/config.toml"],
                  receipt: {
                    targetId: t.target,
                    stage: "Lock" as const,
                    reason: "lock_unavailable",
                    outcome: "not_written" as const,
                    beforeRevision: "unversioned",
                  },
                };
              }
              return {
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
              };
            }),
          };
        }
        return {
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

    const keyInput = screen.getByPlaceholderText(/粘贴 .* API Key/);
    await user.type(keyInput, "sk-preserve-on-partial-block");
    await user.click(screen.getByRole("checkbox", { name: "Claude Code" }));
    await user.click(screen.getByRole("checkbox", { name: "Codex" }));
    await user.click(screen.getByRole("button", { name: "预览改动范围" }));
    await screen.findByText("即将改动的配置文件");
    await user.click(screen.getByRole("button", { name: "确认一键写入" }));

    expect(await screen.findByText("恢复失败")).toBeVisible();
    expect(screen.getByText("本次未写入")).toBeVisible();

    // Retry only codex (B): re-display preview first, then confirm
    await user.click(
      screen.getByRole("button", { name: "重新预览失败项 (1)" }),
    );
    expect(await screen.findByText("即将改动的配置文件")).toBeVisible();
    await user.click(screen.getByRole("button", { name: "确认一键写入" }));
    await waitFor(() =>
      expect(ports.providers.applyBatchSetup).toHaveBeenCalledTimes(2),
    );

    // Claude's unresolved rollback_failed MUST still be preserved and API key MUST NOT be wiped
    expect(screen.getByText("恢复失败")).toBeVisible();
    expect(keyInput).toHaveValue("sk-preserve-on-partial-block");

    // Editing API key must NOT clear unresolved block on claude
    await user.type(keyInput, "-edited");
    expect(
      screen.getByText("以下应用状态待确认或恢复未完成，已暂停写入："),
    ).toBeVisible();
    expect(screen.getByText("恢复失败，已暂停写入")).toBeVisible();
  });

  it("[Issue #1 + #6] closing and reopening PresetBatchDrawer inside ModelsPage does not clear blocked targets", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { "claude-code": "installed", codex: "installed" });
    ports.providers.getSummary = vi.fn(async () => ({
      providers: {},
      currentId: "",
      writeTargets: [
        {
          path: "~/.claude/settings.json",
          backupPath: "~/.claude/settings.json.backup",
          exists: true,
        },
      ],
    }));
    ports.providers.listCustomGatewayTemplates = vi.fn(async () => []);
    ports.providers.previewBatchSetup = vi.fn(
      async (req: BatchProviderPreviewRequest) => ({
        previewId: "native-repro-reopen-1",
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
          status:
            t.target === "claude" ? ("failed" as const) : ("applied" as const),
          message: "unknown",
          paths: [`~/.config/${t.target}/config`],
          receipt:
            t.target === "claude"
              ? {
                  targetId: "claude",
                  stage: "Readback" as const,
                  reason: "readback_failed",
                  outcome: "unknown" as const,
                  beforeRevision: "unversioned",
                }
              : {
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
      <MemoryRouter initialEntries={["/models?target=claude"]}>
        <QueryClientProvider client={queryClient}>
          <TooltipProvider delayDuration={0} skipDelayDuration={0}>
            <FeatureProvider ports={ports}>
              <ModelsPage />
            </FeatureProvider>
          </TooltipProvider>
        </QueryClientProvider>
      </MemoryRouter>,
    );

    await user.click(
      await screen.findByRole("button", { name: "一键配置主流大模型" }),
    );
    await user.type(
      await screen.findByPlaceholderText(/粘贴 .* API Key/),
      "sk-close-reopen-test",
    );
    await user.click(screen.getByRole("checkbox", { name: "Claude Code" }));
    await user.click(screen.getByRole("checkbox", { name: "Codex" }));
    await user.click(screen.getByRole("button", { name: "预览改动范围" }));
    await screen.findByText("即将改动的配置文件");
    await user.click(screen.getByRole("button", { name: "确认一键写入" }));
    expect(await screen.findByText("结果待确认")).toBeVisible();

    // Close and reopen drawer -> claude block must STILL persist in ModelsPage AND inside reopened drawer
    await user.click(screen.getByRole("button", { name: "关闭" }));
    expect(
      await screen.findByRole("button", { name: "暂时无法确认当前设置" }),
    ).toBeDisabled();

    await user.click(
      screen.getByRole("button", { name: "一键配置主流大模型" }),
    );
    expect(
      await screen.findByText("以下应用状态待确认或恢复未完成，已暂停写入："),
    ).toBeVisible();
    expect(screen.getByText("结果待确认，已暂停写入")).toBeVisible();
  });

  it("[Issue #2] manual retry after deterministic not_written/rollback_verified uses a NEW operationId (and fresh OMP preview) instead of replaying cached failure", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    let previewCount = 0;
    let currentRead = makeOmpRead();
    ports.ompModels.readConfig = vi.fn(async () => currentRead);
    ports.ompModels.discoverCli = vi.fn(async () => ({
      detected: true,
      version: "18.12.5",
      executablePath: "~/.bun/bin/omp",
    }));
    ports.ompModels.previewSave = vi.fn(
      async (req: OmpSaveRequest): Promise<OmpSavePreview> => {
        previewCount += 1;
        return {
          planId: `omp-plan:${previewCount}`,
          planDigest: `digest-${previewCount}`,
          profile: "default",
          modelsPath: "~/.omp/agent/models.yml",
          configPath: "~/.omp/agent/config.yml",
          provider: {
            id: req.provider.id,
            baseUrl: req.provider.baseUrl,
            api: req.provider.api,
            auth: req.provider.auth ?? "apiKey",
            hasApiKey: true,
            hasCommandKey: false,
            models: req.provider.models.map((m) => ({
              id: m.id,
              name: m.name ?? null,
            })),
          },
          defaultModel: req.defaultModel ?? null,
          changedFiles: ["models"],
          warnings: [],
        };
      },
    );
    const notWritten: TargetReceipt = {
      targetId: "omp",
      stage: "Lock",
      reason: "lock_unavailable",
      outcome: "not_written",
      beforeRevision: "rev-m1|rev-c1",
    };
    ports.ompModels.applySave = vi
      .fn()
      .mockRejectedValueOnce(new OmpPortError("unknown", notWritten))
      .mockImplementationOnce(async () => {
        currentRead = makeOmpRead({
          modelsRevision: "rev-m2",
          configRevision: "rev-c1",
          modelsFileStatus: "ok",
          providers: [
            {
              id: "fyagent-fresh",
              baseUrl: "https://api.deepseek.com/v1",
              api: "openai-completions",
              auth: "apiKey",
              hasApiKey: true,
              hasCommandKey: false,
              models: [{ id: "deepseek-chat", name: null }],
            },
          ],
        });
        return {
          snapshotId: SNAPSHOT_ID,
          modelsPath: "~/.omp/agent/models.yml",
          configPath: "~/.omp/agent/config.yml",
          modelsRevision: "rev-m2",
          configRevision: "rev-c1",
          provider: currentRead.providers[0]!,
          defaultModel: null,
          modelsWritten: true,
          configWritten: false,
          receipt: {
            targetId: "omp",
            stage: "Readback",
            reason: "confirmed",
            outcome: "confirmed",
            beforeRevision: "rev-m1|rev-c1",
            afterRevision: "rev-m2|rev-c1",
            snapshotId: SNAPSHOT_ID,
          },
        };
      });

    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    render(
      <MemoryRouter>
        <QueryClientProvider client={queryClient}>
          <FeatureProvider ports={ports}>
            <OmpModelsPanel active />
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>,
    );

    const idInput = await screen.findByPlaceholderText("例如 fyagent-deepseek");
    await user.clear(idInput);
    await user.type(idInput, "fyagent-fresh");
    await user.type(
      screen.getByPlaceholderText("https://api.deepseek.com/v1"),
      "https://api.deepseek.com/v1",
    );
    await user.type(
      screen.getByPlaceholderText("例如 DEEPSEEK_API_KEY"),
      "FRESH_KEY_ENV",
    );
    await user.type(
      screen.getByPlaceholderText(/输入模型 ID/),
      "deepseek-chat{enter}",
    );

    await user.click(screen.getByRole("button", { name: "保存并应用" }));
    expect(await screen.findByText("本次未写入")).toBeVisible();

    await user.click(screen.getByRole("button", { name: "重试" }));
    expect(await screen.findByText("已写入 omp 配置文件")).toBeVisible();

    expect(ports.ompModels.previewSave).toHaveBeenCalledTimes(2);
    const firstWrite = vi.mocked(ports.ompModels.applySave).mock
      .calls[0]?.[1] as WriteRequest;
    const secondWrite = vi.mocked(ports.ompModels.applySave).mock
      .calls[1]?.[1] as WriteRequest;
    expect(secondWrite.operationId).not.toBe(firstWrite.operationId);
    expect(secondWrite.previewId).toBe("omp-plan:2");

    // Also verify OpenCode manual retry uses a NEW operationId after not_written
    const ocPorts = createBrowserFeaturePorts();
    const ocSnapshot: OpenCodeModelSnapshot = {
      providers: [
        {
          id: "gw",
          name: "GW",
          editable: true,
          modelIds: ["m1"],
        },
      ],
      revision: "oc-r1",
      path: "~/.config/opencode/opencode.json",
      backupPath: "~/.config/opencode/opencode.json.backup",
      exists: true,
    };
    ocPorts.opencodeModels.getSnapshot = vi.fn(async () => ocSnapshot);
    ocPorts.opencodeModels.saveModels = vi
      .fn()
      .mockRejectedValueOnce(
        new WriteReceiptCommandError({
          code: "OPENCODE_WRITE_FAILED",
          receipt: {
            targetId: "opencode",
            stage: "Lock",
            reason: "lock_unavailable",
            outcome: "not_written",
            beforeRevision: "oc-r1",
          },
        }),
      )
      .mockResolvedValueOnce({
        state: "saved" as const,
        revision: "oc-r2",
        modelCount: 2,
        createdEntries: 1,
        updatedEntries: 0,
      });

    render(
      <MemoryRouter>
        <QueryClientProvider
          client={
            new QueryClient({ defaultOptions: { queries: { retry: false } } })
          }
        >
          <TooltipProvider delayDuration={0} skipDelayDuration={0}>
            <FeatureProvider ports={ocPorts}>
              <OpenCodeModelsPanel
                active
                writesBlocked={false}
                onBlockWrites={vi.fn()}
              />
            </FeatureProvider>
          </TooltipProvider>
        </QueryClientProvider>
      </MemoryRouter>,
    );
    await waitFor(() =>
      expect(screen.getByLabelText("供应商")).toHaveValue("existing:gw"),
    );
    await user.type(screen.getByLabelText("自定义模型 ID"), "m2");
    await user.click(screen.getAllByRole("button", { name: "保存并应用" })[1]);
    expect(await screen.findByText("本次未写入")).toBeVisible();
    await user.click(screen.getByRole("button", { name: "重试" }));
    await waitFor(() =>
      expect(ocPorts.opencodeModels.saveModels).toHaveBeenCalledTimes(2),
    );
    const ocFirst = vi.mocked(ocPorts.opencodeModels.saveModels).mock
      .calls[0]?.[1] as WriteRequest;
    const ocSecond = vi.mocked(ocPorts.opencodeModels.saveModels).mock
      .calls[1]?.[1] as WriteRequest;
    expect(ocSecond.operationId).not.toBe(ocFirst.operationId);
  });

  it("[Issue #3] classifies descriptions by outcome BEFORE reason and supports batch_stopped, no_change, reconciliation_required", () => {
    const unknownExternal = describeReceiptOutcome(
      {
        targetId: "omp",
        stage: "Readback",
        reason: "external_change",
        outcome: "unknown",
        beforeRevision: "rev-1",
      },
      { targetLabel: "omp" },
    );
    expect(unknownExternal.outcome).toBe("unknown");
    expect(unknownExternal.notice.description).not.toContain("本次未写入");
    expect(unknownExternal.notice.description).not.toContain("保存前");

    const rollbackFailedExternal = describeReceiptOutcome(
      {
        targetId: "omp",
        stage: "Rollback",
        reason: "external_change",
        outcome: "rollback_failed",
        beforeRevision: "rev-1",
      },
      { targetLabel: "omp" },
    );
    expect(rollbackFailedExternal.outcome).toBe("rollback_failed");
    expect(rollbackFailedExternal.notice.description).not.toContain(
      "本次未写入",
    );
    expect(rollbackFailedExternal.notice.description).not.toContain("保存前");

    const reconView = describeReceiptOutcome(
      {
        targetId: "omp",
        stage: "Readback",
        reason: "reconciliation_required",
        outcome: "unknown",
        beforeRevision: "rev-1",
      },
      { targetLabel: "omp" },
    );
    expect(reconView.blocksWrites).toBe(true);
    expect(reconView.notice.description).toMatch(/重启|核对|重新检查/);

    const batchStoppedNotWritten = describeBatchTargetOutcome({
      target: "omp",
      status: "failed",
      message: "raw",
      paths: ["~/.omp/agent/models.yml"],
      receipt: {
        targetId: "omp",
        stage: "Write",
        reason: "batch_stopped",
        outcome: "not_written",
        beforeRevision: "rev-1",
      },
    });
    expect(batchStoppedNotWritten.summary).toMatch(/其他应用|停止/);

    const batchNoChange = describeBatchTargetOutcome({
      target: "codex",
      status: "failed",
      message: "raw",
      paths: ["~/.codex/config.toml"],
      receipt: {
        targetId: "codex",
        stage: "Rollback",
        reason: "no_change",
        outcome: "rollback_verified",
        beforeRevision: "unversioned",
      },
    });
    expect(batchNoChange.summary).toMatch(/未.*改动|保持/);
    expect(batchNoChange.badgeLabel).toBe("本地配置未变化");
    expect(batchNoChange.canRetry).toBe(false);

    const unchanged = describeBatchTargetOutcome({
      target: "omp",
      status: "failed",
      message: "已生效",
      paths: [],
      receipt: {
        targetId: "omp",
        stage: "Rollback",
        reason: "no_change",
        outcome: "not_written",
        beforeRevision: "same",
        afterRevision: "same",
      },
    });
    expect(unchanged).toMatchObject({
      confirmed: false,
      effectiveOutcome: "not_written",
      badgeLabel: "本地配置未变化",
      canRetry: false,
      blocksRetry: false,
    });
    expect(unchanged.summary).not.toContain("已生效");

    expect(classifyBatchSetupCommandError("reconciliation_required")).toBe(
      "reconciliation_required",
    );
  });

  it("[Issue #5] discards stale preview response when targets change mid-flight and rejects missing target rows instead of defaulting ready to true", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { "claude-code": "installed", codex: "installed" });

    let resolveStalePreview!: (value: BatchProviderPreviewResult) => void;
    ports.providers.previewBatchSetup = vi.fn(
      () =>
        new Promise<BatchProviderPreviewResult>((resolve) => {
          resolveStalePreview = resolve;
        }),
    );
    ports.providers.applyBatchSetup = vi.fn();

    let queryClient!: QueryClient;
    function Probe() {
      queryClient = useQueryClient();
      return null;
    }
    render(
      <MemoryRouter>
        <FeatureProvider ports={ports}>
          <Probe />
          <PresetBatchDrawer open onOpenChange={vi.fn()} />
        </FeatureProvider>
      </MemoryRouter>,
    );

    const claude = screen.getByRole("checkbox", { name: "Claude Code" });
    await waitFor(() => expect(claude).toBeEnabled());
    await user.click(claude);
    await user.type(
      screen.getByPlaceholderText(/粘贴 .* API Key/),
      "sk-stale-preview-race",
    );

    await user.click(screen.getByRole("button", { name: "预览改动范围" }));
    await waitFor(() =>
      expect(ports.providers.previewBatchSetup).toHaveBeenCalledTimes(1),
    );

    // User toggles are locked, but installation evidence can still change mid-flight.
    expect(screen.getByRole("checkbox", { name: "Codex" })).toBeDisabled();
    const readinessKey = featureKeys.agentInstallReadiness("claude-code");
    queryClient.setQueryData(
      readinessKey,
      readinessFixture("claude-code", "not_installed"),
    );
    await waitFor(() => expect(claude).not.toBeChecked());

    // Stale preview containing ONLY A resolves -> must be discarded!
    await act(async () => {
      resolveStalePreview({
        previewId: "stale-ticket-a",
        items: [
          {
            target: "claude",
            paths: ["~/.claude/settings.json"],
            baseUrl: "https://api.deepseek.com/anthropic",
            modelId: "deepseek-chat",
            ready: true,
          },
        ],
      });
    });

    expect(screen.queryByRole("button", { name: "确认一键写入" })).toBeNull();
    queryClient.setQueryData(
      readinessKey,
      readinessFixture("claude-code", "installed"),
    );
    await waitFor(() => expect(claude).toBeEnabled());
    expect(claude).not.toBeChecked();
    expect(screen.queryByRole("button", { name: "确认一键写入" })).toBeNull();
    expect(ports.providers.applyBatchSetup).not.toHaveBeenCalled();
  });

  it("[Issue #6] OmpModelsPanel does not emit undo toast, clear draft, or claim saved when post-save readConfig returns externally modified revision", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    let readCount = 0;
    ports.ompModels.readConfig = vi.fn(async () => {
      readCount += 1;
      if (readCount === 1) return makeOmpRead();
      // Simulate external modification after applySave returned rev-m2
      return makeOmpRead({
        modelsRevision: "rev-external-999",
        configRevision: "rev-c1",
        modelsFileStatus: "ok",
        providers: [],
      });
    });
    ports.ompModels.discoverCli = vi.fn(async () => ({
      detected: true,
      version: "18.12.5",
      executablePath: "~/.bun/bin/omp",
    }));
    ports.ompModels.previewSave = vi.fn(
      async (req: OmpSaveRequest): Promise<OmpSavePreview> => ({
        planId: "omp-plan:ext",
        planDigest: "digest-ext",
        profile: "default",
        modelsPath: "~/.omp/agent/models.yml",
        configPath: "~/.omp/agent/config.yml",
        provider: {
          id: req.provider.id,
          baseUrl: req.provider.baseUrl,
          api: req.provider.api,
          auth: "apiKey",
          hasApiKey: true,
          hasCommandKey: false,
          models: [{ id: "deepseek-chat", name: null }],
        },
        defaultModel: null,
        changedFiles: ["models"],
        warnings: [],
      }),
    );
    ports.ompModels.applySave = vi.fn(async () => ({
      snapshotId: SNAPSHOT_ID,
      modelsPath: "~/.omp/agent/models.yml",
      configPath: "~/.omp/agent/config.yml",
      modelsRevision: "rev-m2",
      configRevision: "rev-c1",
      provider: {
        id: "fyagent-ext",
        baseUrl: "https://api.deepseek.com/v1",
        api: "openai-completions",
        auth: "apiKey",
        hasApiKey: true,
        hasCommandKey: false,
        models: [{ id: "deepseek-chat", name: null }],
      },
      defaultModel: null,
      modelsWritten: true,
      configWritten: false,
      receipt: {
        targetId: "omp",
        stage: "Readback" as const,
        reason: "confirmed",
        outcome: "confirmed" as const,
        beforeRevision: "rev-m1|rev-c1",
        afterRevision: "rev-m2|rev-c1",
        snapshotId: SNAPSHOT_ID,
      },
    }));

    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    render(
      <MemoryRouter>
        <QueryClientProvider client={queryClient}>
          <FeatureProvider ports={ports}>
            <OmpModelsPanel active />
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>,
    );

    const idInput = await screen.findByPlaceholderText("例如 fyagent-deepseek");
    await user.clear(idInput);
    await user.type(idInput, "fyagent-ext");
    await user.type(
      screen.getByPlaceholderText("https://api.deepseek.com/v1"),
      "https://api.deepseek.com/v1",
    );
    await user.type(
      screen.getByPlaceholderText("例如 DEEPSEEK_API_KEY"),
      "EXT_KEY_ENV",
    );
    await user.type(
      screen.getByPlaceholderText(/输入模型 ID/),
      "deepseek-chat{enter}",
    );

    await user.click(screen.getByRole("button", { name: "保存并应用" }));

    expect(await screen.findByText("结果待确认")).toBeVisible();
    expect(screen.queryByText("已写入 omp 配置文件")).toBeNull();
    expect(getUndoToastsSnapshot()).toEqual([]);
    expect(screen.getByDisplayValue("EXT_KEY_ENV")).toBeVisible();
  });

  it("[Issue #7] aligns dotfile .fyagent-pack with Rust Path::extension, validates full export outcome, and keeps unresolved export path across edits/repick", async () => {
    expect(hasWorkspacePackExtension("/tmp/.fyagent-pack")).toBe(false);
    expect(ensureWorkspacePackExtension("/tmp/.fyagent-pack")).toBe(
      "/tmp/.fyagent-pack.fyagent-pack",
    );

    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.workspaceTransfer.previewExport = vi.fn(async () =>
      makeExportPreview(),
    );
    ports.workspaceTransfer.pickExportPath = vi
      .fn()
      .mockResolvedValueOnce("/tmp/incomplete-pack.fyagent-pack")
      .mockResolvedValueOnce("/tmp/incomplete-pack.fyagent-pack");
    // Malformed outcome containing only path must NOT crash or clear passphrase
    ports.workspaceTransfer.exportPack = vi.fn(
      async () =>
        ({
          path: "/tmp/incomplete-pack.fyagent-pack",
        }) as unknown as WorkspacePackExportOutcome,
    );

    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    render(
      <MemoryRouter>
        <QueryClientProvider client={queryClient}>
          <FeatureProvider ports={ports}>
            <WorkspaceTransferDialog open onOpenChange={vi.fn()} />
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>,
    );

    await user.click(
      screen.getByRole("checkbox", {
        name: "包含 API Key（使用个人口令加密）",
      }),
    );
    const passInput = screen.getByPlaceholderText("输入不少于 6 位的迁移口令");
    await user.type(passInput, "secret-pass-2026");
    await user.click(screen.getByRole("button", { name: "生成换机迁移包" }));

    expect(await screen.findByTestId("export-unknown-state")).toBeVisible();
    expect(passInput).toHaveValue("secret-pass-2026");

    // Editing passphrase or toggling option must NOT clear unresolved export warning
    await user.type(passInput, "x");
    await user.click(screen.getByRole("checkbox", { name: "我的自定义模板" }));
    expect(screen.getByTestId("export-unknown-state")).toBeVisible();

    // Choosing "换个位置重新导出" and picking the SAME unresolved path must NOT call exportPack again
    await user.click(
      within(screen.getByTestId("export-unknown-state")).getByRole("button", {
        name: "换个位置重新导出",
      }),
    );
    await waitFor(() =>
      expect(ports.workspaceTransfer.pickExportPath).toHaveBeenCalledTimes(2),
    );
    expect(ports.workspaceTransfer.exportPack).toHaveBeenCalledTimes(1);
    expect(screen.getByTestId("export-unknown-state")).toBeVisible();
  });

  it.each([
    "omp",
    "opencode",
    "workbuddy",
    "claude",
    "codex",
    "grokbuild",
  ] as const)(
    "keeps %s blocked after unrelated undo until the actual baseline matches or the user reviews it",
    async (target) => {
      const ports = createBrowserFeaturePorts();
      const file = {
        path: "sample/config.json",
        backupPath: "sample/config.json.backup",
        exists: true,
      };
      ports.ompModels.readConfig = async () => makeOmpRead();
      ports.opencodeModels.getSnapshot = async () => ({
        ...file,
        providers: [],
        revision: "oc-1",
      });
      ports.workbuddy.getStatus = async () => ({
        ...file,
        modelCount: 1,
        revision: "wb-1",
        backupExists: true,
        format: "objectRoot",
      });
      ports.workbuddy.getModelIds = async () => ({
        ids: ["m1"],
        revision: "wb-1",
      });
      ports.providers.getSummary = async (app) => ({
        live: {
          target: app,
          state: "missing",
          exists: false,
          connection: null,
        },
        recoveryRevision: "b".repeat(64),
        providers: {},
        currentId: "",
        writeTargets: [file],
      });
      const queryClient = new QueryClient();
      const record = {
        target,
        outcome: "rollback_failed" as const,
        beforeRevision: "another-revision",
      };
      const read = await reconcileTargetAuthority(
        ports,
        queryClient,
        target,
        record,
      );
      expect(read).toMatchObject({ ok: false, requiresExplicitConfirm: true });
      await invalidateAfterSnapshotUndo(queryClient, {
        actionType: "prompt.upsert",
        apps: ["claude"],
      });
      expect(
        await reconcileTargetAuthority(ports, queryClient, target, record),
      ).toEqual(read);
      if (target === "omp" || target === "opencode" || target === "workbuddy") {
        expect(read.currentRevision).toBeTruthy();
        const restored = { ...record, beforeRevision: read.currentRevision };
        expect(
          await reconcileTargetAuthority(ports, queryClient, target, restored),
        ).toMatchObject({ ok: true });
        expect(
          await reconcileTargetAuthority(ports, queryClient, target, {
            ...restored,
            target: "codex",
          }),
        ).toMatchObject({ ok: false });
      }
      queryClient.clear();
    },
  );

  it.each(["invalid", "diverged", "unchanged"] as const)(
    "rereads a reviewed OMP revision before batch recovery when the file is %s",
    async (state) => {
      const user = userEvent.setup();
      const ports = createBrowserFeaturePorts();
      const modelRead = vi.fn(async () => makeOmpRead());
      ports.ompModels.readConfig = modelRead;
      const release = vi.fn();
      const blocked = {
        omp: {
          target: "omp",
          outcome: "rollback_failed",
          beforeRevision: "not-the-actual-file",
        },
      } as const;
      render(
        <MemoryRouter>
          <FeatureProvider ports={ports}>
            <PresetBatchDrawer
              open
              onOpenChange={vi.fn()}
              blockedTargets={blocked}
              onRecoverTargets={release}
            />
          </FeatureProvider>
        </MemoryRouter>,
      );
      await user.click(await screen.findByRole("button", { name: "重新检查" }));
      const approve = await screen.findByRole("button", {
        name: /已核对.*解除限制/,
      });
      const reads = modelRead.mock.calls.length;
      if (state === "invalid")
        modelRead.mockResolvedValue(
          makeOmpRead({ modelsFileStatus: "invalidYaml" }),
        );
      if (state === "diverged")
        modelRead.mockResolvedValue(
          makeOmpRead({ modelsRevision: "external-edit" }),
        );
      await user.click(approve);
      expect(modelRead.mock.calls.length).toBeGreaterThan(reads);
      if (state === "unchanged") {
        await waitFor(() => expect(release).toHaveBeenCalledWith(["omp"]));
      } else {
        expect(release).not.toHaveBeenCalled();
        expect(
          screen.queryByRole("button", { name: /已核对.*解除限制/ }),
        ).toBeNull();
      }
    },
  );

  it("[Issue #8] OmpModelsPanel exposes recovery entry on rollback_failed and does NOT clear block when recheck reads a divergent partial file", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    let readCount = 0;
    ports.ompModels.readConfig = vi.fn(async () => {
      readCount += 1;
      if (readCount === 1) return makeOmpRead();
      // Divergent partial write still on disk (does not match beforeRevision rev-m1|rev-c1)
      return makeOmpRead({
        modelsRevision: "rev-m-partial",
        configRevision: "rev-c1",
        modelsFileStatus: "ok",
        configFileStatus: "notFound",
      });
    });
    ports.ompModels.discoverCli = vi.fn(async () => ({
      detected: true,
      version: "18.12.5",
      executablePath: "~/.bun/bin/omp",
    }));
    ports.ompModels.previewSave = vi.fn(
      async (req: OmpSaveRequest): Promise<OmpSavePreview> => ({
        planId: "omp-plan:rb",
        planDigest: "digest-rb",
        profile: "default",
        modelsPath: "~/.omp/agent/models.yml",
        configPath: "~/.omp/agent/config.yml",
        provider: {
          id: req.provider.id,
          baseUrl: req.provider.baseUrl,
          api: req.provider.api,
          auth: "apiKey",
          hasApiKey: true,
          hasCommandKey: false,
          models: [{ id: "deepseek-chat", name: null }],
        },
        defaultModel: null,
        changedFiles: ["models", "config"],
        warnings: [],
      }),
    );
    ports.ompModels.applySave = vi.fn().mockRejectedValueOnce(
      new OmpPortError("unknown", {
        targetId: "omp",
        stage: "Rollback",
        reason: "rollback_failed",
        outcome: "rollback_failed",
        beforeRevision: "rev-m1|rev-c1",
      }),
    );

    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    render(
      <MemoryRouter>
        <QueryClientProvider client={queryClient}>
          <FeatureProvider ports={ports}>
            <OmpModelsPanel active />
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>,
    );

    const idInput = await screen.findByPlaceholderText("例如 fyagent-deepseek");
    await user.clear(idInput);
    await user.type(idInput, "fyagent-rb");
    await user.type(
      screen.getByPlaceholderText("https://api.deepseek.com/v1"),
      "https://api.deepseek.com/v1",
    );
    await user.type(
      screen.getByPlaceholderText("例如 DEEPSEEK_API_KEY"),
      "RB_KEY_ENV",
    );
    await user.type(
      screen.getByPlaceholderText(/输入模型 ID/),
      "deepseek-chat{enter}",
    );

    await user.click(screen.getByRole("button", { name: "保存并应用" }));
    expect(await screen.findByText("恢复失败")).toBeVisible();
    expect(screen.getByRole("button", { name: "进入恢复" })).toBeVisible();

    // A successful prompt undo has no authority over this partial model write.
    await act(async () => {
      await invalidateAfterSnapshotUndo(queryClient, {
        actionType: "prompt.upsert",
        apps: ["claude"],
      });
    });

    // Recheck reads divergent partial revision -> MUST NOT auto-unblock!
    await user.click(screen.getByRole("button", { name: "重新检查" }));
    await waitFor(() =>
      expect(ports.ompModels.readConfig).toHaveBeenCalledTimes(2),
    );
    expect(screen.getByRole("button", { name: "请先重新检查" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "进入恢复" })).toBeVisible();

    // Clicking "进入恢复" opens the real ChangeHistoryDialog backed by changeSnapshots.list
    ports.changeSnapshots.list = vi.fn(async () => []);
    await user.click(screen.getByRole("button", { name: "进入恢复" }));
    await waitFor(() =>
      expect(ports.changeSnapshots.list).toHaveBeenCalledTimes(1),
    );
  });

  it("[Issue #5] rejects batch preview when any selected target row is missing instead of defaulting ready to true", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { "claude-code": "installed", codex: "installed" });
    ports.providers.previewBatchSetup = vi.fn(async () => ({
      previewId: "native-repro-missing-row-1",
      items: [
        {
          target: "claude" as const,
          paths: ["~/.claude/settings.json"],
          baseUrl: "https://api.deepseek.com/anthropic",
          modelId: "deepseek-chat",
          ready: true,
        },
      ],
    }));
    ports.providers.applyBatchSetup = vi.fn();

    render(
      <MemoryRouter>
        <QueryClientProvider
          client={
            new QueryClient({ defaultOptions: { queries: { retry: false } } })
          }
        >
          <FeatureProvider ports={ports}>
            <PresetBatchDrawer open onOpenChange={vi.fn()} />
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>,
    );

    const claude = screen.getByRole("checkbox", { name: "Claude Code" });
    await waitFor(() => expect(claude).toBeEnabled());
    await user.click(claude);
    await user.click(screen.getByRole("checkbox", { name: "Codex" }));
    await user.type(
      screen.getByPlaceholderText(/粘贴 .* API Key/),
      "sk-missing-row-guard",
    );
    await user.click(screen.getByRole("button", { name: "预览改动范围" }));
    expect(
      await screen.findByText(/预览结果缺少部分所选目标，已拒绝继续写入/),
    ).toBeVisible();
    expect(screen.queryByRole("button", { name: "确认一键写入" })).toBeNull();
    expect(ports.providers.applyBatchSetup).not.toHaveBeenCalled();
  });

  it("[Issue #6] propagates OpenCode block into PresetBatchDrawer and unlocks after authoritative OpenCode reconciliation", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    const ocSnapshot: OpenCodeModelSnapshot = {
      providers: [
        {
          id: "gw",
          name: "GW",
          editable: true,
          modelIds: ["m1"],
        },
      ],
      revision: "oc-r1",
      path: "~/.config/opencode/opencode.json",
      backupPath: "~/.config/opencode/opencode.json.backup",
      exists: true,
    };
    ports.opencodeModels.getSnapshot = vi.fn(async () => ocSnapshot);
    ports.opencodeModels.saveModels = vi.fn().mockRejectedValueOnce(
      new WriteReceiptCommandError({
        code: "OPENCODE_WRITE_FAILED",
        receipt: {
          targetId: "opencode",
          stage: "Readback",
          reason: "reconciliation_required",
          outcome: "unknown",
          beforeRevision: "oc-r1",
        },
      }),
    );
    ports.providers.listCustomGatewayTemplates = vi.fn(async () => []);

    render(
      <MemoryRouter initialEntries={["/models?target=opencode"]}>
        <QueryClientProvider
          client={
            new QueryClient({ defaultOptions: { queries: { retry: false } } })
          }
        >
          <TooltipProvider delayDuration={0} skipDelayDuration={0}>
            <FeatureProvider ports={ports}>
              <ModelsPage />
            </FeatureProvider>
          </TooltipProvider>
        </QueryClientProvider>
      </MemoryRouter>,
    );

    await waitFor(() =>
      expect(screen.getByLabelText("供应商")).toHaveValue("existing:gw"),
    );
    await user.type(screen.getByLabelText("自定义模型 ID"), "m2");
    await user.click(screen.getByRole("button", { name: "保存并应用" }));
    expect(await screen.findByText("结果待确认")).toBeVisible();
    expect(screen.getByRole("button", { name: "保存并应用" })).toBeDisabled();

    // Open PresetBatchDrawer -> OpenCode block is propagated from ModelsPage!
    await user.click(
      screen.getByRole("button", { name: "一键配置主流大模型" }),
    );
    expect(
      await screen.findByText("以下应用状态待确认或恢复未完成，已暂停写入："),
    ).toBeVisible();
    expect(screen.getByRole("checkbox", { name: "OpenCode" })).toBeDisabled();
    await user.click(screen.getByRole("button", { name: "关闭" }));

    // Reconcile OpenCode directly -> authoritative reread succeeds and unlocks!
    const recheckBtns = screen.getAllByRole("button", { name: "重新检查" });
    await user.click(recheckBtns[0]!);
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "保存并应用" })).toBeEnabled(),
    );
  });

  it("[Issue #7] handles dotfile /tmp/.fyagent-pack overwrite confirmation cleanly without looping", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.workspaceTransfer.previewExport = vi.fn(async () =>
      makeExportPreview(),
    );
    ports.workspaceTransfer.pickExportPath = vi
      .fn()
      .mockResolvedValueOnce("/tmp/.fyagent-pack")
      .mockResolvedValueOnce("/tmp/.fyagent-pack.fyagent-pack");
    ports.workspaceTransfer.exportPack = vi
      .fn()
      .mockRejectedValueOnce(
        new WorkspacePackExportError(
          "workspace_pack_overwrite_confirmation_required",
        ),
      )
      .mockResolvedValueOnce({
        path: "/tmp/.fyagent-pack.fyagent-pack",
        packId: "fypk-dotfile-1",
        compressedBytes: 1024,
        uncompressedBytes: 2048,
        fileSha256: "a".repeat(64),
        hasEncryptedSecrets: false,
        counts: makeExportPreview().counts,
        warnings: [],
      });

    render(
      <MemoryRouter>
        <QueryClientProvider
          client={
            new QueryClient({ defaultOptions: { queries: { retry: false } } })
          }
        >
          <FeatureProvider ports={ports}>
            <WorkspaceTransferDialog open onOpenChange={vi.fn()} />
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>,
    );

    await user.click(screen.getByRole("button", { name: "生成换机迁移包" }));
    const confirmCard = await screen.findByTestId("export-overwrite-confirm");
    expect(
      within(confirmCard).getAllByText(".fyagent-pack.fyagent-pack").length,
    ).toBeGreaterThan(0);
    expect(confirmCard.textContent).not.toContain("/tmp/");

    await user.click(
      within(confirmCard).getByRole("button", {
        name: "重新选择并确认保存位置",
      }),
    );
    await waitFor(() =>
      expect(ports.workspaceTransfer.pickExportPath).toHaveBeenLastCalledWith(
        ".fyagent-pack.fyagent-pack",
      ),
    );
    await waitFor(() =>
      expect(ports.workspaceTransfer.exportPack).toHaveBeenLastCalledWith(
        expect.objectContaining({
          targetPath: "/tmp/.fyagent-pack.fyagent-pack",
        }),
      ),
    );
    expect(await screen.findByTestId("export-result-receipt")).toBeVisible();
  });

  it("[Round 2 #1] requires native previewId, blocks apply when any item is ready=false, and requires re-displaying new preview before retrying preview_stale", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { codex: "installed", omp: "installed" });

    let previewCall = 0;
    ports.providers.previewBatchSetup = vi.fn(
      async (req: BatchProviderPreviewRequest) => {
        previewCall += 1;
        if (previewCall === 1) {
          // Preview without native previewId must be rejected (no frontend ticket fabrication)
          return {
            items: req.targets.map((t) => ({
              target: t.target,
              paths: [`~/.config/${t.target}/config`],
              baseUrl: t.baseUrl,
              modelId: t.modelId,
              ready: true,
            })),
          };
        }
        if (previewCall === 2) {
          // One target ready: false -> MUST NOT submit partial targets!
          return {
            previewId: "native-ticket-not-ready",
            items: req.targets.map((t) => ({
              target: t.target,
              paths: [`~/.config/${t.target}/config`],
              baseUrl: t.baseUrl,
              modelId: t.modelId,
              ready: t.target !== "omp",
              ...(t.target === "omp"
                ? { warning: "omp 存在旧版 models.json，需先迁移" }
                : {}),
            })),
          };
        }
        return {
          previewId: `native-ticket-${previewCall}`,
          items: req.targets.map((t) => ({
            target: t.target,
            paths: [`~/.config/${t.target}/config`],
            baseUrl: t.baseUrl,
            modelId: t.modelId,
            ready: true,
            warning:
              previewCall === 4
                ? "检测到同名配置，本次将更新地址和密钥"
                : undefined,
          })),
        };
      },
    );

    let applyCall = 0;
    ports.providers.applyBatchSetup = vi.fn(
      async (req: BatchProviderApplyRequest) => {
        applyCall += 1;
        if (applyCall === 1) {
          return {
            outcomes: req.targets.map((t) => ({
              target: t.target,
              status: "failed" as const,
              message: "配置或预览已变化，本次未写入，请重新预览",
              paths: [],
              receipt: {
                targetId: t.target,
                stage: "Readback" as const,
                reason: "preview_stale",
                outcome: "not_written" as const,
                beforeRevision: "unversioned",
              },
            })),
          };
        }
        return {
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
        };
      },
    );

    render(
      <MemoryRouter>
        <QueryClientProvider
          client={
            new QueryClient({ defaultOptions: { queries: { retry: false } } })
          }
        >
          <FeatureProvider ports={ports}>
            <PresetBatchDrawer open onOpenChange={vi.fn()} />
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>,
    );

    await user.type(
      screen.getByPlaceholderText(/粘贴 .* API Key/),
      "sk-round2-ticket-key",
    );
    await user.click(screen.getByRole("checkbox", { name: "Codex" }));
    await user.click(screen.getByRole("checkbox", { name: "Oh My Pi (omp)" }));

    // 1. Missing native previewId -> rejected, no confirm button
    await user.click(screen.getByRole("button", { name: "预览改动范围" }));
    expect(await screen.findByText(/预览标识缺失或无效/)).toBeVisible();
    expect(screen.queryByRole("button", { name: "确认一键写入" })).toBeNull();

    // 2. Any target ready=false -> confirm disabled, cannot silently submit subset
    await user.click(screen.getByRole("button", { name: "预览改动范围" }));
    expect(
      await screen.findByText("omp 存在旧版 models.json，需先迁移"),
    ).toBeVisible();
    expect(screen.getByRole("button", { name: "确认一键写入" })).toBeDisabled();
    expect(ports.providers.applyBatchSetup).not.toHaveBeenCalled();

    // Uncheck omp and re-preview -> all selected targets ready with native-ticket-3
    await user.click(screen.getByRole("checkbox", { name: "Oh My Pi (omp)" }));
    await user.click(screen.getByRole("button", { name: "预览改动范围" }));
    const confirmBtn = await screen.findByRole("button", {
      name: "确认一键写入",
    });
    expect(confirmBtn).toBeEnabled();
    await user.click(confirmBtn);

    await waitFor(() =>
      expect(ports.providers.applyBatchSetup).toHaveBeenCalledTimes(1),
    );
    const firstWrite = vi.mocked(ports.providers.applyBatchSetup).mock
      .calls[0]?.[1] as WriteRequest;
    expect(firstWrite.previewId).toBe("native-ticket-3");
    expect(firstWrite.previewId).not.toBe(firstWrite.operationId);

    // 3. preview_stale -> prompts re-preview; clicking re-preview displays new warning and waits for second confirmation (NO auto-write!)
    expect(
      (await screen.findAllByText(/配置或预览已变化，本次未写入，请重新预览/))
        .length,
    ).toBeGreaterThan(0);
    await user.click(screen.getByRole("button", { name: /重新预览/ }));

    expect(
      await screen.findAllByText("检测到同名配置，本次将更新地址和密钥"),
    ).not.toHaveLength(0);
    // MUST NOT have written yet before user confirms the new preview!
    expect(ports.providers.applyBatchSetup).toHaveBeenCalledTimes(1);

    await user.click(screen.getByRole("button", { name: "确认一键写入" }));
    await waitFor(() =>
      expect(ports.providers.applyBatchSetup).toHaveBeenCalledTimes(2),
    );
    const secondWrite = vi.mocked(ports.providers.applyBatchSetup).mock
      .calls[1]?.[1] as WriteRequest;
    expect(secondWrite.previewId).toBe("native-ticket-4");
    expect(secondWrite.operationId).not.toBe(firstWrite.operationId);
  });

  it("[Round 2 #2] re-opens native save picker on workspace_pack_overwrite_confirmation_required without exposing raw paths or bypassing native confirmation", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.workspaceTransfer.previewExport = vi.fn(async () =>
      makeExportPreview(),
    );
    ports.workspaceTransfer.pickExportPath = vi
      .fn()
      .mockResolvedValueOnce("/Users/private-secret-dir/my-archive")
      .mockResolvedValueOnce(
        "/Users/private-secret-dir/my-archive.fyagent-pack",
      );
    ports.workspaceTransfer.exportPack = vi
      .fn()
      .mockRejectedValueOnce(
        new WorkspacePackExportError(
          "workspace_pack_overwrite_confirmation_required",
        ),
      )
      .mockResolvedValueOnce({
        path: "/Users/private-secret-dir/my-archive.fyagent-pack",
        packId: "fypk-round2-1",
        compressedBytes: 1024,
        uncompressedBytes: 2048,
        fileSha256: "b".repeat(64),
        hasEncryptedSecrets: false,
        counts: makeExportPreview().counts,
        warnings: [],
      });

    render(
      <MemoryRouter>
        <QueryClientProvider
          client={
            new QueryClient({ defaultOptions: { queries: { retry: false } } })
          }
        >
          <FeatureProvider ports={ports}>
            <WorkspaceTransferDialog open onOpenChange={vi.fn()} />
          </FeatureProvider>
        </QueryClientProvider>
      </MemoryRouter>,
    );

    await user.click(screen.getByRole("button", { name: "生成换机迁移包" }));
    const confirmCard = await screen.findByTestId("export-overwrite-confirm");

    // Must NOT leak raw full filesystem path in overwrite prompt, and must NOT offer direct export bypassing picker
    expect(confirmCard.textContent).not.toContain("/Users/private-secret-dir");
    expect(
      within(confirmCard).queryByRole("button", { name: "确认覆盖并导出" }),
    ).toBeNull();
    expect(ports.workspaceTransfer.exportPack).toHaveBeenCalledTimes(1);

    // User clicks re-select -> opens native save dialog again with .fyagent-pack filename, then exports chosen path
    await user.click(
      within(confirmCard).getByRole("button", {
        name: "重新选择并确认保存位置",
      }),
    );
    await waitFor(() =>
      expect(ports.workspaceTransfer.pickExportPath).toHaveBeenCalledTimes(2),
    );
    expect(ports.workspaceTransfer.pickExportPath).toHaveBeenLastCalledWith(
      "my-archive.fyagent-pack",
    );
    await waitFor(() =>
      expect(ports.workspaceTransfer.exportPack).toHaveBeenCalledTimes(2),
    );
    expect(await screen.findByTestId("export-result-receipt")).toBeVisible();
  });
});
