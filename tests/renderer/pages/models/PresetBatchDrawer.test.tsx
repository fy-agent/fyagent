import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router-dom";
import { describe, expect, it, vi } from "vitest";

import { PresetBatchDrawer } from "@/pages/models/PresetBatchDrawer";
import { BatchSetupCommandError } from "@/shared/features/models";
import { FeatureProvider } from "@/shared/features/provider";
import type {
  BatchProviderApplyRequest,
  BatchProviderPreviewRequest,
} from "@/shared/features/types";
import type {
  TargetReceipt,
  WriteRequest,
} from "@/shared/features/write-receipts";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";

describe("PresetBatchDrawer", () => {
  it("previews, trims pasted API key, applies across selected targets, and allows retrying isolated failures", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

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

    await user.click(screen.getByRole("button", { name: "预览改动范围" }));
    expect(await screen.findByText(/即将改动的配置文件/)).toBeVisible();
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
    expect(screen.getAllByText("已生效").length).toBeGreaterThanOrEqual(2);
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

    ports.providers.previewBatchSetup = vi.fn(
      async (req: BatchProviderPreviewRequest) => ({
        previewId: "native-preview-worker-1",
        items: req.targets.map((t) => ({
          target: t.target,
          paths: [`~/.config/${t.target}/config`],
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
});
