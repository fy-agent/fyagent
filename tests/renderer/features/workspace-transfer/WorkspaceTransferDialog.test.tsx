import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { MemoryRouter } from "react-router-dom";
import { describe, expect, it, vi } from "vitest";

import { FeatureProvider } from "@/shared/features/provider";
import {
  WorkspacePackExportError,
  type RemotePushApplyResult,
  type RemotePushPreviewResult,
  type WorkspacePackExportOutcome,
  type WorkspacePackExportPreview,
  type WorkspacePackImportOutcome,
  type WorkspacePackImportPreview,
} from "@/shared/features/workspace-transfer";
import { WorkspaceTransferDialog } from "@/shared/features/workspace-transfer-ui/WorkspaceTransferDialog";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";

function renderDialog(ports: ReturnType<typeof createBrowserFeaturePorts>) {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  return render(
    <MemoryRouter>
      <QueryClientProvider client={queryClient}>
        <FeatureProvider ports={ports}>
          <WorkspaceTransferDialog open onOpenChange={vi.fn()} />
        </FeatureProvider>
      </QueryClientProvider>
    </MemoryRouter>,
  );
}

function makeExportPreview(
  overrides: Partial<WorkspacePackExportPreview> = {},
): WorkspacePackExportPreview {
  return {
    counts: {
      models: 2,
      customTemplates: 1,
      mcpServers: 3,
      prompts: 2,
      skills: 4,
      sessionsIncluded: 42,
      sessionsExcluded: 5,
    },
    apiKeyCount: 2,
    breakdown: {
      modelsBytes: 1024,
      templatesBytes: 512,
      mcpBytes: 2048,
      promptsBytes: 4096,
      skillsBytes: 200_000,
      sessionsBytes: 4_000_000,
      totalUncompressedBytes: 4_207_680,
      estimatedCompressedBytes: 620_000,
      softWarningBytes: 80 * 1024 * 1024,
      hardLimitBytes: 100 * 1024 * 1024,
      withinHardLimit: true,
    },
    warnings: ["为控制在 100 MiB 上限内，已排除 5 条较旧会话。"],
    ...overrides,
  };
}

function makeImportPreview(
  path: string,
  counts: WorkspacePackImportPreview["manifest"]["counts"],
  overrides: Partial<WorkspacePackImportPreview> = {},
): WorkspacePackImportPreview {
  return {
    path,
    manifest: {
      schema: "fyagent-workspace-pack/v1",
      packId: `fypk-${path.replace(/[^a-zA-Z0-9]/g, "-")}`,
      exportedAt: 1763550000,
      appVersion: "0.4.18",
      platform: "macos",
      hasEncryptedSecrets: false,
      sessionProjectionMode: "full_dialogue",
      payloadSha256: "c".repeat(64),
      uncompressedBytes: 500_000,
      compressedBytes: 90_000,
      budgetLimitBytes: 100 * 1024 * 1024,
      counts,
      warnings: [],
    },
    secretsLocked: false,
    decryptedApiKeyTargets: [],
    modelTargets: counts.models > 0 ? ["codex"] : [],
    strictSessionCount: Math.min(counts.sessionsIncluded, 7),
    portableSessionCount: Math.max(0, counts.sessionsIncluded - 7),
    warnings: [],
    ...overrides,
  };
}

describe("WorkspaceTransferDialog", () => {
  it("auto-calculates pack size without jargon or manual budget button and exports an encrypted .fyagent-pack", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    ports.workspaceTransfer.previewExport = vi.fn(async () =>
      makeExportPreview(),
    );
    ports.workspaceTransfer.pickExportPath = vi.fn(
      async () => "/tmp/my-pc.fyagent-pack",
    );
    ports.workspaceTransfer.exportPack = vi.fn(async (req) => ({
      path: req.targetPath,
      packId: "fypk-unit-1",
      compressedBytes: 615_000,
      uncompressedBytes: 4_207_680,
      fileSha256: "f".repeat(64),
      hasEncryptedSecrets: Boolean(req.passphrase),
      counts: {
        models: 2,
        customTemplates: 1,
        mcpServers: 3,
        prompts: 2,
        skills: 4,
        sessionsIncluded: 42,
        sessionsExcluded: 5,
      },
      warnings: [],
    }));

    renderDialog(ports);

    // Persistent live-region host is already mounted before export starts (WCAG ARIA22)
    const liveRegionBefore = screen.getByTestId("export-status-live-region");
    expect(liveRegionBefore).toHaveAttribute("role", "status");
    expect(liveRegionBefore).toHaveAttribute("aria-live", "polite");
    expect(liveRegionBefore).toHaveAttribute("aria-atomic", "true");

    // No manual "估算体积预算" button and no engineering jargon
    expect(
      screen.queryByRole("button", { name: "估算体积预算" }),
    ).not.toBeInTheDocument();
    const dialog = screen.getByRole("dialog", { name: "环境迁移与远程推送" });
    expect(dialog.textContent).not.toContain("投影式迁移包");
    expect(dialog.textContent).not.toContain("硬件精简投影");
    expect(dialog.textContent).not.toContain("硬件载体友好");
    expect(dialog.textContent).not.toContain("保留全部问答文字");
    expect(
      screen.getByRole("button", {
        name: "完整对话（保留对话问答正文，单条超长内容自动折叠截断）",
      }),
    ).toBeVisible();

    // Automatically computes estimated pack size on open
    expect(
      await screen.findByText(/预计包大小：.*\/ 100 MiB 上限/),
    ).toBeVisible();
    expect(screen.getByText("大小正常")).toBeVisible();

    // Toggling session mode automatically re-runs previewExport with compact_context
    await user.click(screen.getByRole("button", { name: /仅保留最近 6 轮/ }));
    await waitFor(() =>
      expect(ports.workspaceTransfer.previewExport).toHaveBeenCalledWith(
        expect.objectContaining({ sessionMode: "compact_context" }),
      ),
    );

    await user.click(
      screen.getByRole("checkbox", {
        name: "包含 API Key（使用个人口令加密）",
      }),
    );
    await user.type(
      screen.getByPlaceholderText("输入不少于 6 位的迁移口令"),
      "hardware-pass-2026",
    );
    await user.click(screen.getByRole("button", { name: "生成换机迁移包" }));

    await waitFor(() =>
      expect(ports.workspaceTransfer.exportPack).toHaveBeenCalledWith(
        expect.objectContaining({
          targetPath: "/tmp/my-pc.fyagent-pack",
          passphrase: "hardware-pass-2026",
        }),
      ),
    );

    const receipt = await screen.findByTestId("export-result-receipt");
    expect(receipt).toBeVisible();
    // Exact same persistent live-region DOM node updated in place without unmount/remount
    const liveRegionAfter = screen.getByTestId("export-status-live-region");
    expect(liveRegionAfter).toBe(liveRegionBefore);
    expect(liveRegionAfter).toContainElement(receipt);
    expect(within(receipt).getByText("已生成迁移包")).toBeVisible();
    expect(within(receipt).getByText("my-pc.fyagent-pack")).toBeVisible();
    expect(within(receipt).getByText("/tmp/my-pc.fyagent-pack")).toBeVisible();
  });

  it("keeps export locked while in-flight so option toggles cannot start a concurrent export or lose state", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    ports.workspaceTransfer.previewExport = vi.fn(async () =>
      makeExportPreview(),
    );
    ports.workspaceTransfer.pickExportPath = vi.fn(
      async () => "/tmp/in-flight.fyagent-pack",
    );
    let resolveExport!: (value: WorkspacePackExportOutcome) => void;
    ports.workspaceTransfer.exportPack = vi.fn(
      () =>
        new Promise<WorkspacePackExportOutcome>((resolve) => {
          resolveExport = resolve;
        }),
    );

    renderDialog(ports);

    const exportBtn = screen.getByRole("button", { name: "生成换机迁移包" });
    await user.click(exportBtn);

    await waitFor(() =>
      expect(ports.workspaceTransfer.exportPack).toHaveBeenCalledTimes(1),
    );
    const busyBtn = screen.getByRole("button", { name: "正在生成…" });
    expect(busyBtn).toBeDisabled();

    // Options are locked while export is in-flight so toggling cannot re-enable export
    const modelsCheckbox = screen.getByRole("checkbox", {
      name: "各端模型配置",
    });
    expect(modelsCheckbox).toBeDisabled();
    await user.click(modelsCheckbox);
    expect(modelsCheckbox).toBeChecked();
    expect(busyBtn).toBeDisabled();
    await user.click(busyBtn);
    expect(ports.workspaceTransfer.pickExportPath).toHaveBeenCalledTimes(1);
    expect(ports.workspaceTransfer.exportPack).toHaveBeenCalledTimes(1);

    await act(async () => {
      resolveExport({
        path: "/tmp/in-flight.fyagent-pack",
        packId: "fypk-inflight",
        compressedBytes: 120_000,
        uncompressedBytes: 300_000,
        fileSha256: "b".repeat(64),
        hasEncryptedSecrets: false,
        counts: makeExportPreview().counts,
        warnings: [],
      });
    });

    const receipt = await screen.findByTestId("export-result-receipt");
    expect(within(receipt).getByText("in-flight.fyagent-pack")).toBeVisible();
    expect(
      screen.getByRole("button", { name: "生成换机迁移包" }),
    ).toBeEnabled();
    expect(modelsCheckbox).toBeEnabled();
  });

  it("serializes automatic pack size previews in single-flight mode and coalesces queued option edits", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    let resolveFirst!: (value: WorkspacePackExportPreview) => void;
    let resolveSecond!: (value: WorkspacePackExportPreview) => void;
    let inFlight = 0;
    let maxInFlight = 0;

    ports.workspaceTransfer.previewExport = vi
      .fn()
      .mockImplementationOnce(
        () =>
          new Promise<WorkspacePackExportPreview>((resolve) => {
            inFlight += 1;
            maxInFlight = Math.max(maxInFlight, inFlight);
            resolveFirst = (val) => {
              inFlight -= 1;
              resolve(val);
            };
          }),
      )
      .mockImplementationOnce(
        () =>
          new Promise<WorkspacePackExportPreview>((resolve) => {
            inFlight += 1;
            maxInFlight = Math.max(maxInFlight, inFlight);
            resolveSecond = (val) => {
              inFlight -= 1;
              resolve(val);
            };
          }),
      );

    renderDialog(ports);

    // Wait for first debounced preview to enter flight
    await waitFor(() =>
      expect(ports.workspaceTransfer.previewExport).toHaveBeenCalledTimes(1),
    );

    // Edit two options >100ms apart while the first preview is still pending
    await user.click(screen.getByRole("button", { name: /仅保留最近 6 轮/ }));
    await new Promise((r) => setTimeout(r, 140));
    await user.click(screen.getByRole("button", { name: "最近 30 天" }));
    await new Promise((r) => setTimeout(r, 140));

    // Must NOT launch a concurrent second preview while the first is still running
    expect(ports.workspaceTransfer.previewExport).toHaveBeenCalledTimes(1);
    expect(maxInFlight).toBe(1);

    // Finish first preview -> stale result is discarded and ONLY one coalesced follow-up runs with latest options
    await act(async () => {
      resolveFirst(
        makeExportPreview({
          breakdown: {
            ...makeExportPreview().breakdown,
            estimatedCompressedBytes: 9_999_999,
          },
        }),
      );
    });

    await waitFor(() =>
      expect(ports.workspaceTransfer.previewExport).toHaveBeenCalledTimes(2),
    );
    expect(maxInFlight).toBe(1);
    expect(ports.workspaceTransfer.previewExport).toHaveBeenLastCalledWith(
      expect.objectContaining({
        sessionMode: "compact_context",
        sessionMaxAgeDays: 30,
      }),
    );
    expect(screen.queryByText(/9\.54 MiB/)).toBeNull();

    await act(async () => {
      resolveSecond(
        makeExportPreview({
          breakdown: {
            ...makeExportPreview().breakdown,
            estimatedCompressedBytes: 256 * 1024,
          },
        }),
      );
    });

    expect(
      await screen.findByText(/预计包大小：256\.0 KiB \/ 100 MiB 上限/),
    ).toBeVisible();
  });

  it("reports honest partial-write guidance instead of claiming config is unchanged when applyImport fails", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    ports.workspaceTransfer.pickImportFile = vi.fn(
      async () => "/tmp/partial-fail.fyagent-pack",
    );
    ports.workspaceTransfer.inspectPack = vi.fn(async (req) =>
      makeImportPreview(req.path, {
        models: 0,
        customTemplates: 0,
        mcpServers: 0,
        prompts: 1,
        skills: 0,
        sessionsIncluded: 2,
        sessionsExcluded: 0,
      }),
    );
    // Simulate Tauri rejecting with a plain string error after prompts already wrote
    ports.workspaceTransfer.applyImport = vi.fn(async () => {
      throw "会话归档目录不可写";
    });

    renderDialog(ports);
    await user.click(screen.getByRole("tab", { name: "导入迁移包" }));
    await user.click(
      screen.getByRole("button", { name: "选择 .fyagent-pack 迁移包" }),
    );
    await screen.findByTestId("import-pack-summary");

    await user.click(screen.getByRole("button", { name: "确认导入所选内容" }));
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("会话归档目录不可写");
    expect(alert).toHaveTextContent("部分配置可能已写入，请检查或使用备份恢复");
    expect(alert.textContent).not.toContain("原配置未改动");
  });

  it("shows error feedback and retry control when automatic pack size estimation fails", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    ports.workspaceTransfer.previewExport = vi
      .fn()
      .mockRejectedValueOnce(new Error("读取本地会话目录超时"))
      .mockResolvedValueOnce(makeExportPreview());

    renderDialog(ports);

    expect(await screen.findByRole("alert")).toHaveTextContent(
      "读取本地会话目录超时",
    );
    await user.click(screen.getByRole("button", { name: "重新计算" }));
    expect(
      await screen.findByText(/预计包大小：.*\/ 100 MiB 上限/),
    ).toBeVisible();
    expect(ports.workspaceTransfer.previewExport).toHaveBeenCalledTimes(2);
  });

  it("places export receipt at the top of the panel, supports copying path, and clears stale success on subsequent cancel or write failure", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    const writeText = vi.fn(async () => undefined);
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText },
      configurable: true,
    });

    ports.workspaceTransfer.previewExport = vi.fn(async () =>
      makeExportPreview(),
    );
    const pickExportPath = vi
      .fn<(defaultName: string) => Promise<string | null>>()
      .mockResolvedValueOnce("C:\\Users\\alice\\Desktop\\first.fyagent-pack")
      .mockResolvedValueOnce(null)
      .mockResolvedValueOnce("C:\\Users\\alice\\Desktop\\second.fyagent-pack");
    ports.workspaceTransfer.pickExportPath = pickExportPath;

    const exportPack = vi
      .fn()
      .mockResolvedValueOnce({
        path: "C:\\Users\\alice\\Desktop\\first.fyagent-pack",
        packId: "fypk-1",
        compressedBytes: 120_000,
        uncompressedBytes: 300_000,
        fileSha256: "a".repeat(64),
        hasEncryptedSecrets: false,
        counts: {
          models: 1,
          customTemplates: 0,
          mcpServers: 0,
          prompts: 1,
          skills: 0,
          sessionsIncluded: 0,
          sessionsExcluded: 0,
        },
        warnings: [],
      })
      .mockRejectedValueOnce(
        new WorkspacePackExportError("workspace_pack_export_failed"),
      );
    ports.workspaceTransfer.exportPack = exportPack;

    renderDialog(ports);

    // 1. First export succeeds -> receipt sits at top (before step 1 card)
    await user.click(screen.getByRole("button", { name: "生成换机迁移包" }));
    const receipt = await screen.findByTestId("export-result-receipt");
    const step1Heading = screen.getByText("1. 选择要打包的内容");
    expect(
      Boolean(
        receipt.compareDocumentPosition(step1Heading) &
          Node.DOCUMENT_POSITION_FOLLOWING,
      ),
    ).toBe(true);
    expect(within(receipt).getByText("first.fyagent-pack")).toBeVisible();
    expect(
      within(receipt).getByText(
        "C:\\Users\\alice\\Desktop\\first.fyagent-pack",
      ),
    ).toBeVisible();
    expect(within(receipt).getByText(/模型 1 端 · 提示词 1 条/)).toBeVisible();

    await user.click(
      within(receipt).getByRole("button", { name: "复制保存位置" }),
    );
    expect(writeText).toHaveBeenCalledWith(
      "C:\\Users\\alice\\Desktop\\first.fyagent-pack",
    );
    expect(
      await within(receipt).findByRole("button", { name: "已复制位置" }),
    ).toBeVisible();

    // 2. Second click cancelled -> old success receipt is cleared and distinct cancelled status is shown
    await user.click(screen.getByRole("button", { name: "生成换机迁移包" }));
    expect(
      await screen.findByText("已取消本次导出，未生成新的迁移包。"),
    ).toBeVisible();
    expect(screen.queryByTestId("export-result-receipt")).toBeNull();

    // 3. Third click write fails -> distinct error alert is shown and no stale success receipt exists
    await user.click(screen.getByRole("button", { name: "生成换机迁移包" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "导出迁移包失败，未能写入目标文件",
    );
    expect(screen.queryByTestId("export-result-receipt")).toBeNull();
  });

  it("re-opens native save with the normalized filename when the picker rejects before export", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    ports.workspaceTransfer.previewExport = vi.fn(async () =>
      makeExportPreview(),
    );
    ports.workspaceTransfer.pickExportPath = vi
      .fn()
      .mockRejectedValueOnce({
        code: "workspace_pack_overwrite_confirmation_required",
        suggestedFileName: "my-archive.fyagent-pack",
      })
      .mockResolvedValueOnce("/tmp/my-archive.fyagent-pack");
    ports.workspaceTransfer.exportPack = vi.fn().mockResolvedValueOnce({
      path: "/tmp/my-archive.fyagent-pack",
      packId: "fypk-overwrite-1",
      compressedBytes: 220_000,
      uncompressedBytes: 600_000,
      fileSha256: "e".repeat(64),
      hasEncryptedSecrets: false,
      counts: makeExportPreview().counts,
      warnings: [],
    });

    renderDialog(ports);
    await user.click(screen.getByRole("button", { name: "生成换机迁移包" }));

    expect(ports.workspaceTransfer.pickExportPath).toHaveBeenCalledWith(
      expect.stringMatching(/\.fyagent-pack$/),
    );
    const confirmCard = await screen.findByTestId("export-overwrite-confirm");
    expect(ports.workspaceTransfer.pickExportPath).toHaveBeenCalledTimes(1);
    expect(ports.workspaceTransfer.exportPack).not.toHaveBeenCalled();
    expect(within(confirmCard).getByText("需重新确认保存位置")).toBeVisible();
    expect(
      within(confirmCard).getAllByText("my-archive.fyagent-pack").length,
    ).toBeGreaterThan(0);
    expect(confirmCard.textContent).not.toContain("/tmp/");
    expect(document.body.textContent).not.toContain(
      "workspace_pack_overwrite_confirmation_required",
    );
    expect(
      screen.getByRole("button", { name: "生成换机迁移包" }),
    ).toBeDisabled();

    // Re-opening native save picker with final .fyagent-pack filename binds user confirmation natively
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
      expect(ports.workspaceTransfer.exportPack).toHaveBeenCalledTimes(1),
    );
    expect(ports.workspaceTransfer.exportPack).toHaveBeenLastCalledWith(
      expect.objectContaining({
        targetPath: "/tmp/my-archive.fyagent-pack",
      }),
    );
    const receipt = await screen.findByTestId("export-result-receipt");
    expect(within(receipt).getByText("my-archive.fyagent-pack")).toBeVisible();
  });

  it.each([
    "workspace_pack_overwrite_confirmation_required",
    {
      code: "workspace_pack_overwrite_confirmation_required",
      suggestedFileName: "/private/unsafe.fyagent-pack",
    },
  ])("uses a safe fallback on picker cancellation (%#)", async (error) => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.workspaceTransfer.previewExport = vi.fn(async () =>
      makeExportPreview(),
    );
    const pick = vi
      .fn()
      .mockRejectedValueOnce(error)
      .mockResolvedValueOnce(null);
    ports.workspaceTransfer.pickExportPath = pick;
    ports.workspaceTransfer.exportPack = vi.fn();

    renderDialog(ports);
    await user.click(screen.getByRole("button", { name: "生成换机迁移包" }));
    const card = await screen.findByTestId("export-overwrite-confirm");
    expect(card).not.toHaveTextContent("unsafe");
    await user.click(
      within(card).getByRole("button", { name: "重新选择并确认保存位置" }),
    );
    expect(pick).toHaveBeenLastCalledWith(pick.mock.calls[0]![0]);
    expect(
      await screen.findByText("已取消本次导出，未生成新的迁移包。"),
    ).toBeVisible();
    expect(ports.workspaceTransfer.exportPack).not.toHaveBeenCalled();
  });

  it("requires a new native selection if the destination changes during export", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.workspaceTransfer.previewExport = vi.fn(async () =>
      makeExportPreview(),
    );
    const pick = vi
      .fn()
      .mockResolvedValueOnce("/tmp/changed")
      .mockResolvedValueOnce(null);
    ports.workspaceTransfer.pickExportPath = pick;
    ports.workspaceTransfer.exportPack = vi
      .fn()
      .mockRejectedValueOnce(
        new WorkspacePackExportError(
          "workspace_pack_overwrite_confirmation_required",
        ),
      );

    renderDialog(ports);
    await user.click(screen.getByRole("button", { name: "生成换机迁移包" }));
    const card = await screen.findByTestId("export-overwrite-confirm");
    expect(card).toHaveTextContent("changed.fyagent-pack");
    expect(card).not.toHaveTextContent("/tmp/");
    await user.click(
      within(card).getByRole("button", { name: "重新选择并确认保存位置" }),
    );
    expect(pick).toHaveBeenLastCalledWith("changed.fyagent-pack");
    expect(ports.workspaceTransfer.exportPack).toHaveBeenCalledTimes(1);
  });

  it("routes workspace_pack_export_unknown and unparseable rejections to unknown state without leaking raw errors or auto-retrying", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    ports.workspaceTransfer.previewExport = vi.fn(async () =>
      makeExportPreview(),
    );
    ports.workspaceTransfer.pickExportPath = vi.fn(
      async () => "/tmp/uncertain-pack",
    );
    ports.workspaceTransfer.exportPack = vi
      .fn()
      .mockRejectedValueOnce(
        new Error("RAW-SYNC-ERROR-WITH-PASSPHRASE-SECRET-888"),
      );
    ports.workspaceTransfer.inspectPack = vi.fn(async (req) =>
      makeImportPreview(req.path, makeExportPreview().counts),
    );

    renderDialog(ports);
    await user.click(screen.getByRole("button", { name: "生成换机迁移包" }));

    const unknownCard = await screen.findByTestId("export-unknown-state");
    expect(within(unknownCard).getByText("结果待确认")).toBeVisible();
    expect(
      within(unknownCard).getByText("uncertain-pack.fyagent-pack"),
    ).toBeVisible();
    expect(screen.getByRole("alert")).toHaveTextContent(
      "写入后的目录同步或文件核验未完成",
    );
    expect(document.body.textContent).not.toContain(
      "RAW-SYNC-ERROR-WITH-PASSPHRASE-SECRET-888",
    );
    expect(ports.workspaceTransfer.exportPack).toHaveBeenCalledTimes(1);
    expect(
      screen.getByRole("button", { name: "请先核对导出结果" }),
    ).toBeDisabled();

    // User can directly inspect the target file in the import tab
    await user.click(
      within(unknownCard).getByRole("button", { name: "检查该迁移包" }),
    );
    await waitFor(() =>
      expect(ports.workspaceTransfer.inspectPack).toHaveBeenCalledWith({
        path: "/tmp/uncertain-pack.fyagent-pack",
        passphrase: null,
      }),
    );
  });

  it("clears pack A immediately when reading pack B fails and blocks mouse and keyboard submit (0 applyImport calls)", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    let rejectPackB!: (err: Error) => void;
    const packBPending = new Promise<WorkspacePackImportPreview>(
      (_resolve, reject) => {
        rejectPackB = reject;
      },
    );

    const previewA = makeImportPreview("/tmp/pack-a.fyagent-pack", {
      models: 1,
      customTemplates: 0,
      mcpServers: 0,
      prompts: 1,
      skills: 0,
      sessionsIncluded: 0,
      sessionsExcluded: 0,
    });

    ports.workspaceTransfer.pickImportFile = vi
      .fn()
      .mockResolvedValueOnce("/tmp/pack-a.fyagent-pack")
      .mockResolvedValueOnce("/tmp/pack-b-corrupt.fyagent-pack");
    ports.workspaceTransfer.inspectPack = vi
      .fn()
      .mockResolvedValueOnce(previewA)
      .mockImplementationOnce(() => packBPending);
    ports.workspaceTransfer.applyImport = vi.fn();

    renderDialog(ports);
    await user.click(screen.getByRole("tab", { name: "导入迁移包" }));

    // Load valid pack A
    await user.click(
      screen.getByRole("button", { name: "选择 .fyagent-pack 迁移包" }),
    );
    expect(await screen.findByText("/tmp/pack-a.fyagent-pack")).toBeVisible();
    const confirmBtn = screen.getByRole("button", { name: "确认导入所选内容" });
    expect(confirmBtn).toBeEnabled();

    // Switch to pack B -> immediately enters reading state and clears A's preview/path
    await user.click(
      screen.getByRole("button", { name: "选择 .fyagent-pack 迁移包" }),
    );
    expect(await screen.findByText(/正在读取并校验/)).toBeVisible();
    expect(screen.queryByText("/tmp/pack-a.fyagent-pack")).toBeNull();
    expect(screen.queryByTestId("import-pack-summary")).toBeNull();
    expect(confirmBtn).toBeDisabled();

    // Pack B fails -> stays empty, confirm button is hidden, 0 writes
    await act(async () => {
      rejectPackB(new Error("迁移包校验失败：文件已损坏"));
    });
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "迁移包校验失败：文件已损坏",
    );
    expect(screen.queryByText("/tmp/pack-a.fyagent-pack")).toBeNull();
    expect(screen.queryByTestId("import-pack-summary")).toBeNull();
    expect(
      screen.queryByRole("button", { name: "确认导入所选内容" }),
    ).not.toBeInTheDocument();
    expect(ports.workspaceTransfer.applyImport).not.toHaveBeenCalled();
  });

  it("preserves previously verified pack A when the file picker is cancelled", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    const previewA = makeImportPreview("/tmp/pack-a.fyagent-pack", {
      models: 1,
      customTemplates: 0,
      mcpServers: 0,
      prompts: 1,
      skills: 0,
      sessionsIncluded: 0,
      sessionsExcluded: 0,
    });

    ports.workspaceTransfer.pickImportFile = vi
      .fn()
      .mockResolvedValueOnce("/tmp/pack-a.fyagent-pack")
      .mockResolvedValueOnce(null);
    ports.workspaceTransfer.inspectPack = vi
      .fn()
      .mockResolvedValueOnce(previewA);
    ports.workspaceTransfer.applyImport = vi.fn();

    renderDialog(ports);
    await user.click(screen.getByRole("tab", { name: "导入迁移包" }));

    await user.click(
      screen.getByRole("button", { name: "选择 .fyagent-pack 迁移包" }),
    );
    expect(await screen.findByText("/tmp/pack-a.fyagent-pack")).toBeVisible();
    expect(screen.getByTestId("import-pack-summary")).toHaveTextContent(
      "模型 1 端 · 提示词 1 条",
    );

    // Open picker and cancel -> pack A remains intact and submittable
    await user.click(
      screen.getByRole("button", { name: "选择 .fyagent-pack 迁移包" }),
    );
    await waitFor(() =>
      expect(ports.workspaceTransfer.pickImportFile).toHaveBeenCalledTimes(2),
    );
    expect(screen.getByText("/tmp/pack-a.fyagent-pack")).toBeVisible();
    expect(screen.getByTestId("import-pack-summary")).toHaveTextContent(
      "模型 1 端 · 提示词 1 条",
    );
    expect(
      screen.getByRole("button", { name: "确认导入所选内容" }),
    ).toBeEnabled();
    expect(ports.workspaceTransfer.inspectPack).toHaveBeenCalledTimes(1);
  });

  it("recovers from failed pack B when selecting valid pack C and submits only C once", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    const previewA = makeImportPreview("/tmp/pack-a.fyagent-pack", {
      models: 2,
      customTemplates: 0,
      mcpServers: 0,
      prompts: 0,
      skills: 0,
      sessionsIncluded: 0,
      sessionsExcluded: 0,
    });
    const previewC = makeImportPreview("/tmp/pack-c.fyagent-pack", {
      models: 0,
      customTemplates: 0,
      mcpServers: 1,
      prompts: 3,
      skills: 0,
      sessionsIncluded: 0,
      sessionsExcluded: 0,
    });

    ports.workspaceTransfer.pickImportFile = vi
      .fn()
      .mockResolvedValueOnce("/tmp/pack-a.fyagent-pack")
      .mockResolvedValueOnce("/tmp/pack-b-bad.fyagent-pack")
      .mockResolvedValueOnce("/tmp/pack-c.fyagent-pack");
    ports.workspaceTransfer.inspectPack = vi
      .fn()
      .mockResolvedValueOnce(previewA)
      .mockRejectedValueOnce(new Error("无效的迁移包格式"))
      .mockResolvedValueOnce(previewC);
    ports.workspaceTransfer.applyImport = vi.fn(async () => ({
      modelsApplied: 0,
      modelsSkipped: 0,
      templatesImported: 0,
      mcpImported: 1,
      promptsImported: 3,
      skillsImported: 0,
      sessionsArchived: 0,
      warnings: [],
    }));

    renderDialog(ports);
    await user.click(screen.getByRole("tab", { name: "导入迁移包" }));

    // A -> B fails -> C succeeds
    await user.click(
      screen.getByRole("button", { name: "选择 .fyagent-pack 迁移包" }),
    );
    expect(await screen.findByText("/tmp/pack-a.fyagent-pack")).toBeVisible();

    await user.click(
      screen.getByRole("button", { name: "选择 .fyagent-pack 迁移包" }),
    );
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "无效的迁移包格式",
    );
    expect(
      screen.queryByRole("button", { name: "确认导入所选内容" }),
    ).not.toBeInTheDocument();

    await user.click(
      screen.getByRole("button", { name: "选择 .fyagent-pack 迁移包" }),
    );
    expect(await screen.findByText("/tmp/pack-c.fyagent-pack")).toBeVisible();
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.getByTestId("import-pack-summary")).toHaveTextContent(
      "MCP 1 项 · 提示词 3 条",
    );

    await user.click(screen.getByRole("button", { name: "确认导入所选内容" }));
    await waitFor(() =>
      expect(ports.workspaceTransfer.applyImport).toHaveBeenCalledTimes(1),
    );
    expect(ports.workspaceTransfer.applyImport).toHaveBeenCalledWith(
      expect.objectContaining({
        path: "/tmp/pack-c.fyagent-pack",
        importModels: false,
        importCustomTemplates: false,
        importMcp: true,
        importPrompts: true,
        importSkills: false,
        importSessions: false,
      }),
    );
  });

  it("shows prompt counts in import preview, disables 0-item categories, and blocks submit when all items are unchecked", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    ports.workspaceTransfer.pickImportFile = vi.fn(
      async () => "/tmp/models-and-prompts.fyagent-pack",
    );
    ports.workspaceTransfer.inspectPack = vi.fn(async (req) =>
      makeImportPreview(req.path, {
        models: 1,
        customTemplates: 0,
        mcpServers: 0,
        prompts: 1,
        skills: 0,
        sessionsIncluded: 0,
        sessionsExcluded: 0,
      }),
    );
    ports.workspaceTransfer.applyImport = vi.fn(async () => ({
      modelsApplied: 0,
      modelsSkipped: 0,
      templatesImported: 0,
      mcpImported: 0,
      promptsImported: 1,
      skillsImported: 0,
      sessionsArchived: 0,
      warnings: [],
    }));

    renderDialog(ports);
    await user.click(screen.getByRole("tab", { name: "导入迁移包" }));
    await user.click(
      screen.getByRole("button", { name: "选择 .fyagent-pack 迁移包" }),
    );

    // Summary shows both model and global prompt counts
    const summary = await screen.findByTestId("import-pack-summary");
    expect(summary).toHaveTextContent("模型 1 端 · 提示词 1 条");

    // Non-empty checkboxes are checked & enabled; empty 0-item categories are unchecked & disabled
    const modelsBox = screen.getByRole("checkbox", { name: "导入模型配置" });
    const promptsBox = screen.getByRole("checkbox", { name: "导入全局提示词" });
    const templatesBox = screen.getByRole("checkbox", {
      name: "导入自定义模板",
    });
    const mcpBox = screen.getByRole("checkbox", { name: "导入 MCP 清单" });
    const skillsBox = screen.getByRole("checkbox", { name: "导入 Skills" });
    const sessionsBox = screen.getByRole("checkbox", { name: "导入历史会话" });

    expect(modelsBox).toBeChecked();
    expect(modelsBox).toBeEnabled();
    expect(promptsBox).toBeChecked();
    expect(promptsBox).toBeEnabled();

    for (const emptyBox of [templatesBox, mcpBox, skillsBox, sessionsBox]) {
      expect(emptyBox).not.toBeChecked();
      expect(emptyBox).toBeDisabled();
    }
    expect(screen.getAllByText("0 项")).toHaveLength(4);

    // Switching from "模型 1 + 提示词 1" to "只导入提示词" takes only 1 uncheck click
    await user.click(modelsBox);
    expect(modelsBox).not.toBeChecked();
    expect(promptsBox).toBeChecked();

    // Unchecking the last remaining category shows clear empty-selection hint & disables submit
    await user.click(promptsBox);
    expect(
      screen.getByText("请至少勾选一项要导入的内容，再确认导入。"),
    ).toBeVisible();
    const confirmBtn = screen.getByRole("button", { name: "确认导入所选内容" });
    expect(confirmBtn).toBeDisabled();
    await user.click(confirmBtn);
    expect(ports.workspaceTransfer.applyImport).not.toHaveBeenCalled();

    // Re-check prompts only and submit
    await user.click(promptsBox);
    expect(confirmBtn).toBeEnabled();
    await user.click(confirmBtn);
    await waitFor(() =>
      expect(ports.workspaceTransfer.applyImport).toHaveBeenCalledWith(
        expect.objectContaining({
          path: "/tmp/models-and-prompts.fyagent-pack",
          importModels: false,
          importCustomTemplates: false,
          importMcp: false,
          importPrompts: true,
          importSkills: false,
          importSessions: false,
        }),
      ),
    );
  });

  it("inspects, unlocks passphrase-encrypted secrets, and imports a .fyagent-pack", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    ports.workspaceTransfer.pickImportFile = vi.fn(
      async () => "/tmp/from-old-pc.fyagent-pack",
    );
    ports.workspaceTransfer.inspectPack = vi.fn(async (req) => {
      const unlocked = req.passphrase === "unlock-pass";
      return {
        path: req.path,
        manifest: {
          schema: "fyagent-workspace-pack/v1",
          packId: "fypk-old",
          exportedAt: 1763550000,
          appVersion: "0.4.16",
          platform: "macos",
          hasEncryptedSecrets: true,
          sessionProjectionMode: "full_dialogue" as const,
          payloadSha256: "c".repeat(64),
          uncompressedBytes: 500_000,
          compressedBytes: 90_000,
          budgetLimitBytes: 100 * 1024 * 1024,
          counts: {
            models: 2,
            customTemplates: 1,
            mcpServers: 2,
            prompts: 1,
            skills: 2,
            sessionsIncluded: 12,
            sessionsExcluded: 0,
          },
          warnings: [],
        },
        secretsLocked: !unlocked,
        decryptedApiKeyTargets: unlocked
          ? (["codex", "claude"] as const).slice()
          : [],
        modelTargets: (["codex", "claude"] as const).slice(),
        strictSessionCount: 7,
        portableSessionCount: 5,
        warnings: [],
      };
    });
    ports.workspaceTransfer.applyImport = vi.fn(async () => ({
      modelsApplied: 2,
      modelsSkipped: 0,
      templatesImported: 1,
      mcpImported: 2,
      promptsImported: 1,
      skillsImported: 2,
      sessionsArchived: 12,
      sessionArchiveDir: "~/.fyagent/imported-sessions/fypk-old",
      warnings: [],
    }));

    renderDialog(ports);

    await user.click(screen.getByRole("tab", { name: "导入迁移包" }));
    await user.click(
      screen.getByRole("button", { name: "选择 .fyagent-pack 迁移包" }),
    );

    expect(
      await screen.findByPlaceholderText("输入导出时设置的迁移口令"),
    ).toBeVisible();
    await user.type(
      screen.getByPlaceholderText("输入导出时设置的迁移口令"),
      "unlock-pass",
    );
    await user.click(screen.getByRole("button", { name: "解锁加密密钥" }));
    expect(await screen.findByText(/已解锁 2 端加密 API Key/)).toBeVisible();

    await user.click(screen.getByRole("button", { name: "确认导入所选内容" }));
    await waitFor(() =>
      expect(ports.workspaceTransfer.applyImport).toHaveBeenCalledWith(
        expect.objectContaining({
          path: "/tmp/from-old-pc.fyagent-pack",
          passphrase: "unlock-pass",
        }),
      ),
    );
    expect(await screen.findByText(/导入完成：模型写入 2 端/)).toBeVisible();
  });

  it("discovers SSH config hosts, previews agentless target files, and pushes directly", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    ports.workspaceTransfer.listSshHosts = vi.fn(async () => [
      {
        alias: "dev-box",
        hostName: "10.0.0.12",
        user: "alice",
        port: 2222,
        identityFile: "~/.ssh/id_ed25519",
      },
    ]);
    ports.workspaceTransfer.testSshTarget = vi.fn(async () => ({
      ok: true,
      remoteHome: "/Users/alice",
      message: "SSH 连通正常",
    }));
    ports.workspaceTransfer.previewSshPush = vi.fn(async () => ({
      destination: "alice@dev-box",
      remoteHome: "/Users/alice",
      reachable: true,
      files: [
        {
          remotePath: "~/.codex/config.toml",
          category: "model_config" as const,
          bytes: 380,
          mode: "644",
          containsSecret: false,
          action: "update" as const,
        },
        {
          remotePath: "~/.codex/auth.json",
          category: "model_config" as const,
          bytes: 60,
          mode: "600",
          containsSecret: true,
          action: "create" as const,
        },
      ],
      totalBytes: 440,
      warnings: [],
    }));
    ports.workspaceTransfer.applySshPush = vi.fn(async () => ({
      ok: true,
      backupDir: "/Users/alice/.fyagent-remote-backups/20261119T143000Z",
      outcomes: [
        {
          remotePath: "~/.codex/config.toml",
          ok: true,
          action: "updated",
          message: "已备份原文件并更新生效",
        },
        {
          remotePath: "~/.codex/auth.json",
          ok: true,
          action: "created",
          message: "已创建并生效",
        },
      ],
      warnings: [],
    }));

    renderDialog(ports);

    await user.click(screen.getByRole("tab", { name: "推送到 SSH 远端" }));
    const hostChip = await screen.findByRole("button", {
      name: /dev-box \(10\.0\.0\.12\)/,
    });
    await user.click(hostChip);

    await user.click(screen.getByRole("button", { name: "测试 SSH 连通性" }));
    expect(await screen.findByText(/已连通 · \/Users\/alice/)).toBeVisible();

    await user.click(screen.getByRole("button", { name: "预览远端推送清单" }));
    expect(await screen.findByText("~/.codex/auth.json")).toBeVisible();
    expect(screen.getByText("chmod 600")).toBeVisible();

    await user.click(screen.getByRole("button", { name: "确认推送配置文件" }));
    await waitFor(() =>
      expect(ports.workspaceTransfer.applySshPush).toHaveBeenCalledWith(
        expect.objectContaining({
          target: expect.objectContaining({
            host: "dev-box",
            user: "alice",
            port: 2222,
          }),
        }),
      ),
    );
    expect(screen.queryByTestId("ssh-hostkey-confirmation")).toBeNull();
    expect(await screen.findByText(/推送已完成/)).toBeVisible();
  });

  it("requires explicit SHA-256 fingerprint confirmation for unknown first-time SSH hosts and resets on target edit", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    const fpEd = "SHA256:fixtureEd25519FingerprintValue0123456789";

    ports.workspaceTransfer.listSshHosts = vi.fn(async () => []);
    ports.workspaceTransfer.listSshPushProfiles = vi.fn(async () => []);
    ports.workspaceTransfer.testSshTarget = vi.fn(async () => ({
      ok: false,
      message: "首次连接此 SSH 主机，请先核对并确认主机 SHA-256 指纹。",
      hostKey: {
        status: "unknown_first_time" as const,
        lookupHost: "[10.0.0.20]:2222",
        fingerprints: [
          {
            algorithm: "ssh-ed25519",
            fingerprintSha256: fpEd,
          },
        ],
      },
    }));
    ports.workspaceTransfer.previewSshPush = vi.fn(async () => ({
      destination: "dev@10.0.0.20",
      reachable: false,
      files: [
        {
          remotePath: "~/.codex/config.toml",
          category: "model_config" as const,
          bytes: 200,
          mode: "644",
          containsSecret: false,
          action: "unknown" as const,
        },
      ],
      totalBytes: 200,
      warnings: ["首次连接此主机，请在推送前核对并确认下方主机 SHA-256 指纹。"],
      hostKey: {
        status: "unknown_first_time" as const,
        lookupHost: "[10.0.0.20]:2222",
        fingerprints: [
          {
            algorithm: "ssh-ed25519",
            fingerprintSha256: fpEd,
          },
        ],
      },
    }));
    ports.workspaceTransfer.applySshPush = vi.fn(async () => ({
      ok: true,
      backupDir: "~/.fyagent-remote-backups/20261225T100000Z",
      outcomes: [
        {
          remotePath: "~/.codex/config.toml",
          ok: true,
          action: "created",
          message: "已创建并生效",
        },
      ],
      warnings: [],
    }));

    renderDialog(ports);
    await user.click(screen.getByRole("tab", { name: "推送到 SSH 远端" }));
    const hostInput = screen.getByPlaceholderText("例如 dev-box 或 10.0.0.12");
    await user.type(hostInput, "10.0.0.20");
    await user.type(screen.getByPlaceholderText("例如 dev 或 alice"), "dev");
    await user.type(screen.getByPlaceholderText("22"), "2222");

    await user.click(screen.getByRole("button", { name: "测试 SSH 连通性" }));
    expect(await screen.findByText(fpEd)).toBeVisible();

    await user.click(screen.getByRole("button", { name: "预览远端推送清单" }));
    const confirmBox = await screen.findByTestId("ssh-hostkey-confirmation");
    expect(within(confirmBox).getByText(fpEd)).toBeVisible();
    expect(
      within(confirmBox).getByText("[10.0.0.20]:2222", { exact: false }),
    ).toBeVisible();

    const pushButton = screen.getByRole("button", { name: "确认推送配置文件" });
    expect(pushButton).toBeDisabled();

    const checkbox = within(confirmBox).getByRole("checkbox", {
      name: "我已核对并确认以上主机 SHA-256 指纹，继续推送配置",
    });
    await user.click(checkbox);
    expect(pushButton).toBeEnabled();

    // Editing host resets confirmation and invalidates preview.
    await user.clear(hostInput);
    await user.type(hostInput, "10.0.0.21");
    expect(screen.queryByTestId("ssh-hostkey-confirmation")).toBeNull();
    expect(
      screen.getByRole("button", { name: "预览远端推送清单" }),
    ).toBeVisible();

    // Re-preview requires re-checking the checkbox before push.
    await user.click(screen.getByRole("button", { name: "预览远端推送清单" }));
    const nextConfirmBox = await screen.findByTestId(
      "ssh-hostkey-confirmation",
    );
    const nextPushButton = screen.getByRole("button", {
      name: "确认推送配置文件",
    });
    expect(nextPushButton).toBeDisabled();

    await user.click(
      within(nextConfirmBox).getByRole("checkbox", {
        name: "我已核对并确认以上主机 SHA-256 指纹，继续推送配置",
      }),
    );
    expect(nextPushButton).toBeEnabled();
    await user.click(nextPushButton);

    await waitFor(() =>
      expect(ports.workspaceTransfer.applySshPush).toHaveBeenCalledWith(
        expect.objectContaining({
          target: expect.objectContaining({
            host: "10.0.0.21",
            user: "dev",
            port: 2222,
          }),
          hostKeyConfirmation: {
            confirmed: true,
            expectedFingerprints: [fpEd],
          },
        }),
      ),
    );
    expect(await screen.findByText(/推送已完成/)).toBeVisible();
  });

  it("blocks SSH push when host key probe fails", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    ports.workspaceTransfer.listSshHosts = vi.fn(async () => []);
    ports.workspaceTransfer.listSshPushProfiles = vi.fn(async () => []);
    ports.workspaceTransfer.previewSshPush = vi.fn(async () => ({
      destination: "offline.example",
      reachable: false,
      files: [
        {
          remotePath: "~/.codex/config.toml",
          category: "model_config" as const,
          bytes: 120,
          mode: "644",
          containsSecret: false,
          action: "unknown" as const,
        },
      ],
      totalBytes: 120,
      warnings: [
        "无法连接远端主机获取公钥指纹，请检查主机地址、端口或网络后重试。",
      ],
      hostKey: {
        status: "probe_failed" as const,
        lookupHost: "offline.example",
        message:
          "无法连接远端主机获取公钥指纹，请检查主机地址、端口或网络后重试。",
      },
    }));

    renderDialog(ports);
    await user.click(screen.getByRole("tab", { name: "推送到 SSH 远端" }));
    await user.type(
      screen.getByPlaceholderText("例如 dev-box 或 10.0.0.12"),
      "offline.example",
    );
    await user.click(screen.getByRole("button", { name: "预览远端推送清单" }));

    expect(await screen.findByText("无法核对主机指纹")).toBeVisible();
    expect(screen.queryByTestId("ssh-hostkey-confirmation")).toBeNull();
    expect(
      screen.getByRole("button", { name: "确认推送配置文件" }),
    ).toBeDisabled();
  });

  describe.each(["ssh", "wsl"] as const)("%s preview", (transport) => {
    it.each(["target", "mapping", "selection"])(
      "requires a fresh preview after editing the %s during a pending preview",
      async (edit) => {
        const user = userEvent.setup();
        const ports = createBrowserFeaturePorts();
        const ssh = transport === "ssh";
        ports.workspaceTransfer.listWslDistros = vi.fn(async () => ({
          supported: true,
          available: true,
          distros: [],
        }));
        const result: RemotePushPreviewResult = {
          destination: "current",
          reachable: true,
          files: [
            {
              remotePath: "~/.codex/config.toml",
              category: "model_config",
              bytes: 1,
              mode: "644",
              containsSecret: false,
              action: "create",
            },
          ],
          totalBytes: 1,
          warnings: [],
        };
        let finishOld!: (result: RemotePushPreviewResult) => void;
        const oldPreview = new Promise<RemotePushPreviewResult>((resolve) => {
          finishOld = resolve;
        });
        let finishNew!: (result: RemotePushPreviewResult) => void;
        const newPreview = new Promise<RemotePushPreviewResult>((resolve) => {
          finishNew = resolve;
        });
        const port = ports.workspaceTransfer;
        const preview = vi
          .spyOn(port, ssh ? "previewSshPush" : "previewWslSync")
          .mockReturnValueOnce(oldPreview)
          .mockReturnValueOnce(newPreview);
        const apply = vi
          .spyOn(port, ssh ? "applySshPush" : "applyWslSync")
          .mockResolvedValue({
            ok: true,
            backupDir: "~",
            outcomes: [],
            warnings: [],
          });
        renderDialog(ports);
        await user.click(
          screen.getByRole("tab", {
            name: ssh ? "推送到 SSH 远端" : "同步到 WSL",
          }),
        );
        const panel = within(screen.getByRole("tabpanel"));
        const target = ssh
          ? panel.getByPlaceholderText("例如 dev-box 或 10.0.0.12")
          : panel.getByRole("textbox", { name: "发行版名称" });
        const previewName = ssh ? "预览远端推送清单" : "预览 WSL 同步清单";
        const applyName = ssh ? "确认推送配置文件" : "确认同步到 WSL";
        await user.type(target, "host-a");
        await user.click(screen.getByRole("button", { name: previewName }));

        if (edit === "target") {
          await user.clear(target);
          await user.type(target, "host-b");
        } else if (edit === "mapping") {
          await user.click(panel.getByText(/自定义目录映射/));
          await user.type(
            panel.getByRole("textbox", { name: "目标根目录" }),
            "~/new",
          );
        } else {
          await user.click(
            panel.getByRole("checkbox", { name: /Skills 纯文本目录/ }),
          );
        }

        if (edit === "mapping") {
          await user.click(screen.getByRole("button", { name: previewName }));
        }
        await act(async () => finishOld({ ...result, destination: "stale" }));
        expect(screen.queryByText(/目标 stale/)).toBeNull();
        expect(screen.queryByRole("button", { name: applyName })).toBeNull();
        expect(apply).not.toHaveBeenCalled();
        if (edit === "mapping") {
          expect(
            screen.getByRole("button", { name: "正在探测…" }),
          ).toBeDisabled();
        } else {
          await user.click(screen.getByRole("button", { name: previewName }));
        }
        await act(async () => finishNew(result));
        await user.click(
          await screen.findByRole("button", { name: applyName }),
        );
        expect(preview).toHaveBeenCalledTimes(2);
        const submitted = apply.mock.calls[0]?.[0];
        const expectedHost = edit === "target" ? "host-b" : "host-a";
        expect(submitted).toBe(preview.mock.calls[1]?.[0]);
        expect(submitted).toMatchObject({
          ...(ssh
            ? { target: { host: expectedHost } }
            : { distro: expectedHost }),
          ...(edit === "mapping" ? { pathMapping: { homeRoot: "~/new" } } : {}),
          selection: { includeSkills: edit !== "selection" },
        });
      },
    );
  });

  it("rejects invalid SSH ports instead of silently falling back and renders outcome warnings", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.workspaceTransfer.listSshHosts = vi.fn(async () => []);
    ports.workspaceTransfer.testSshTarget = vi.fn(async () => ({
      ok: true,
      remoteHome: "/Users/dev",
      message: "SSH 连通正常",
    }));

    renderDialog(ports);
    await user.click(screen.getByRole("tab", { name: "推送到 SSH 远端" }));
    await user.type(
      screen.getByPlaceholderText("例如 dev-box 或 10.0.0.12"),
      "dev-box",
    );
    await user.type(screen.getByPlaceholderText("22"), "99999");
    await user.click(screen.getByRole("button", { name: "测试 SSH 连通性" }));

    expect(
      await screen.findByText("SSH 端口必须为 1–65535 之间的正整数。"),
    ).toBeVisible();
    expect(ports.workspaceTransfer.testSshTarget).not.toHaveBeenCalled();
  });

  it("saves SSH host profiles with custom path mapping and previews/applies WSL sync", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    ports.workspaceTransfer.listSshHosts = vi.fn(async () => []);
    ports.workspaceTransfer.listSshPushProfiles = vi.fn(async () => []);
    ports.workspaceTransfer.saveSshPushProfile = vi.fn(async (req) => ({
      id: "ssh-profile-test1",
      name: req.name,
      host: req.host,
      user: req.user ?? undefined,
      port: req.port ?? undefined,
      identityFile: req.identityFile ?? undefined,
      pathMapping: req.pathMapping ?? {},
      updatedAt: 1764000000,
    }));
    ports.workspaceTransfer.listWslDistros = vi.fn(async () => ({
      supported: true,
      available: true,
      distros: [
        {
          name: "DevEnv-24",
          state: "Running",
          version: 2,
          isDefault: true,
        },
      ],
    }));
    ports.workspaceTransfer.previewWslSync = vi.fn(async (req) => ({
      destination: `WSL:${req.distro}`,
      remoteHome: "/Users/dev",
      reachable: true,
      files: [
        {
          remotePath: "~/work-env/.codex/auth.json",
          category: "model_config" as const,
          bytes: 64,
          mode: "600",
          containsSecret: true,
          action: "create" as const,
          summary: "Codex API 凭据 · api.deepseek.com（密钥已隐藏）",
        },
      ],
      totalBytes: 64,
      warnings: [],
    }));
    ports.workspaceTransfer.applyWslSync = vi.fn(async () => ({
      ok: true,
      backupDir: "~/.fyagent-wsl-backups/20261125T180000Z",
      outcomes: [
        {
          remotePath: "~/work-env/.codex/auth.json",
          ok: true,
          action: "created",
          message: "已创建并生效",
        },
      ],
      warnings: [],
    }));

    renderDialog(ports);

    // 1. Save an SSH profile with custom path mapping
    await user.click(screen.getByRole("tab", { name: "推送到 SSH 远端" }));
    const sshPanel = screen.getByRole("tabpanel");
    await user.type(
      within(sshPanel).getByPlaceholderText("例如 dev-box 或 10.0.0.12"),
      "gpu-node",
    );
    await user.click(
      within(sshPanel).getByText(
        /自定义目录映射（选填，留空默认使用 \$HOME 标准目录）/,
      ),
    );
    await user.type(
      within(sshPanel).getByPlaceholderText("留空默认 ~，如 ~/work-env"),
      "~/work-env",
    );
    await user.click(
      within(sshPanel).getByRole("button", { name: "存为常用主机" }),
    );
    await user.clear(within(sshPanel).getByPlaceholderText("例如 GPU 开发机"));
    await user.type(
      within(sshPanel).getByPlaceholderText("例如 GPU 开发机"),
      "GPU 主节点",
    );
    await user.click(
      within(sshPanel).getByRole("button", { name: "保存主机档案" }),
    );

    await waitFor(() =>
      expect(ports.workspaceTransfer.saveSshPushProfile).toHaveBeenCalledWith(
        expect.objectContaining({
          name: "GPU 主节点",
          host: "gpu-node",
          pathMapping: { homeRoot: "~/work-env" },
        }),
      ),
    );

    // 2. Switch to WSL tab, preview with redacted summary, and sync
    await user.click(screen.getByRole("tab", { name: "同步到 WSL" }));
    expect(
      await screen.findByRole("button", { name: /DevEnv-24/ }),
    ).toBeVisible();
    await user.click(screen.getByRole("button", { name: "预览 WSL 同步清单" }));
    expect(
      await screen.findByText(/Codex API 凭据 · api\.deepseek\.com/),
    ).toBeVisible();

    await user.click(screen.getByRole("button", { name: "确认同步到 WSL" }));
    await waitFor(() =>
      expect(ports.workspaceTransfer.applyWslSync).toHaveBeenCalledWith(
        expect.objectContaining({ distro: "DevEnv-24" }),
      ),
    );
    expect(await screen.findByText(/WSL 同步已完成/)).toBeVisible();
  });
});

type Ports = ReturnType<typeof createBrowserFeaturePorts>;

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}

function renderControlledDialog(ports: Ports) {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  function Harness() {
    const [open, setOpen] = useState(true);
    return (
      <>
        <button type="button" onClick={() => setOpen(true)}>
          重新打开环境迁移
        </button>
        <WorkspaceTransferDialog open={open} onOpenChange={setOpen} />
      </>
    );
  }
  return render(
    <MemoryRouter>
      <QueryClientProvider client={queryClient}>
        <FeatureProvider ports={ports}>
          <Harness />
        </FeatureProvider>
      </QueryClientProvider>
    </MemoryRouter>,
  );
}

const UNLOCK_PASS = "unlock-pass";

function encryptedPreview(
  path: string,
  unlocked: boolean,
): WorkspacePackImportPreview {
  return {
    path,
    manifest: {
      schema: "fyagent-workspace-pack/v1",
      packId: "fypk-encrypted",
      exportedAt: 1763550000,
      appVersion: "0.4.19",
      platform: "windows",
      hasEncryptedSecrets: true,
      sessionProjectionMode: "full_dialogue",
      payloadSha256: "c".repeat(64),
      uncompressedBytes: 500_000,
      compressedBytes: 90_000,
      budgetLimitBytes: 100 * 1024 * 1024,
      counts: {
        models: 2,
        customTemplates: 1,
        mcpServers: 2,
        prompts: 1,
        skills: 2,
        sessionsIncluded: 12,
        sessionsExcluded: 0,
      },
      warnings: [],
    },
    secretsLocked: !unlocked,
    decryptedApiKeyTargets: unlocked ? ["codex", "claude"] : [],
    modelTargets: ["codex", "claude"],
    strictSessionCount: 7,
    portableSessionCount: 5,
    warnings: [],
  };
}

const importOutcome: WorkspacePackImportOutcome = {
  modelsApplied: 2,
  modelsSkipped: 0,
  templatesImported: 1,
  mcpImported: 2,
  promptsImported: 1,
  skillsImported: 2,
  sessionsArchived: 12,
  sessionArchiveDir: "~/.fyagent/imported-sessions/fypk-encrypted",
  warnings: [],
};

function encryptedImportPorts() {
  const ports = createBrowserFeaturePorts();
  ports.workspaceTransfer.pickImportFile = vi.fn(
    async () => "C:/packs/from-old-pc.fyagent-pack",
  );
  ports.workspaceTransfer.inspectPack = vi.fn(async (req) =>
    encryptedPreview(req.path, req.passphrase === UNLOCK_PASS),
  );
  ports.workspaceTransfer.applyImport = vi.fn(async () => importOutcome);
  return ports;
}

async function loadAndUnlockEncryptedPack(
  user: ReturnType<typeof userEvent.setup>,
) {
  await user.click(screen.getByRole("tab", { name: "导入迁移包" }));
  await user.click(
    screen.getByRole("button", { name: "选择 .fyagent-pack 迁移包" }),
  );
  await user.type(
    await screen.findByPlaceholderText("输入导出时设置的迁移口令"),
    UNLOCK_PASS,
  );
  await user.click(screen.getByRole("button", { name: "解锁加密密钥" }));
  expect(await screen.findByText(/已解锁 2 端加密 API Key/)).toBeVisible();
}

describe("WorkspaceTransferDialog #495 passphrase lock sync", () => {
  it.each(["close-button", "escape"] as const)(
    "relocks the unlocked pack after %s and keeps the pack and selections for the next attempt",
    async (closeWith) => {
      const user = userEvent.setup();
      const ports = encryptedImportPorts();
      renderControlledDialog(ports);

      await loadAndUnlockEncryptedPack(user);
      const mcp = screen.getByRole("checkbox", { name: /导入 MCP 清单/ });
      expect(mcp).toBeChecked();
      await user.click(mcp);
      expect(mcp).not.toBeChecked();

      if (closeWith === "close-button") {
        await user.click(screen.getByRole("button", { name: "关闭" }));
      } else {
        await user.keyboard("{Escape}");
      }
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

      await user.click(
        screen.getByRole("button", { name: "重新打开环境迁移" }),
      );
      const dialog = await screen.findByRole("dialog");

      // Reopening resets back to the default export tab.
      expect(
        within(dialog).getByRole("tab", { name: "导出迁移包" }),
      ).toHaveAttribute("aria-selected", "true");

      // Switching back to import keeps the same pack and selections; only the passphrase must be entered again.
      await user.click(within(dialog).getByRole("tab", { name: "导入迁移包" }));
      expect(
        within(dialog).getByTestId("import-pack-summary"),
      ).toBeInTheDocument();
      expect(within(dialog).queryByText(/已解锁/)).toBeNull();
      const passphrase =
        within(dialog).getByPlaceholderText("输入导出时设置的迁移口令");
      expect(passphrase).toHaveValue("");
      expect(
        within(dialog).getByRole("checkbox", { name: /导入 MCP 清单/ }),
      ).not.toBeChecked();
      expect(
        within(dialog).getByRole("checkbox", { name: /导入模型配置/ }),
      ).toBeChecked();

      // Applying without re-entering the passphrase is honest about the lock.
      await user.type(passphrase, UNLOCK_PASS);
      await user.click(
        within(dialog).getByRole("button", { name: "解锁加密密钥" }),
      );
      expect(
        await within(dialog).findByText(/已解锁 2 端加密 API Key/),
      ).toBeVisible();
      await user.click(
        within(dialog).getByRole("button", { name: "确认导入所选内容" }),
      );
      await waitFor(() =>
        expect(ports.workspaceTransfer.applyImport).toHaveBeenCalledWith(
          expect.objectContaining({
            path: "C:/packs/from-old-pc.fyagent-pack",
            passphrase: UNLOCK_PASS,
            importMcp: false,
            importModels: true,
          }),
        ),
      );
    },
  );

  it("relocks after a successful import so a repeat import never claims unlocked keys while sending no passphrase", async () => {
    const user = userEvent.setup();
    const ports = encryptedImportPorts();
    renderControlledDialog(ports);

    await loadAndUnlockEncryptedPack(user);
    await user.click(screen.getByRole("button", { name: "确认导入所选内容" }));
    expect(await screen.findByText(/导入完成：模型写入 2 端/)).toBeVisible();
    expect(ports.workspaceTransfer.applyImport).toHaveBeenLastCalledWith(
      expect.objectContaining({ passphrase: UNLOCK_PASS }),
    );

    expect(screen.queryByText(/已解锁 \d+ 端加密 API Key/)).toBeNull();
    expect(screen.getByPlaceholderText("输入导出时设置的迁移口令")).toHaveValue(
      "",
    );
    expect(
      screen.getByRole("checkbox", { name: /导入模型配置/ }),
    ).toBeChecked();
  });

  it("relocks and wipes the passphrase after a failed/partial import while keeping the pack and selections", async () => {
    const user = userEvent.setup();
    const ports = encryptedImportPorts();
    ports.workspaceTransfer.applyImport = vi.fn(async () => {
      throw new Error("partial write failure");
    });
    renderControlledDialog(ports);

    await loadAndUnlockEncryptedPack(user);
    const mcp = screen.getByRole("checkbox", { name: /导入 MCP 清单/ });
    await user.click(mcp);
    expect(mcp).not.toBeChecked();

    await user.click(screen.getByRole("button", { name: "确认导入所选内容" }));
    expect(await screen.findByText(/导入未全部完成/)).toBeVisible();
    expect(screen.queryByText(/已解锁 \d+ 端加密 API Key/)).toBeNull();
    expect(screen.getByPlaceholderText("输入导出时设置的迁移口令")).toHaveValue(
      "",
    );
    expect(screen.getByTestId("import-pack-summary")).toBeInTheDocument();
    expect(
      screen.getByRole("checkbox", { name: /导入 MCP 清单/ }),
    ).not.toBeChecked();
    expect(
      screen.getByRole("checkbox", { name: /导入模型配置/ }),
    ).toBeChecked();
  });

  it("cancels a same-tick unlock when closed immediately so reopening and typing 1 character never falsely shows unlocked", async () => {
    const user = userEvent.setup();
    const ports = encryptedImportPorts();
    const unlockDeferred = deferred<WorkspacePackImportPreview>();
    ports.workspaceTransfer.inspectPack = vi
      .fn()
      .mockImplementationOnce(async (req) => encryptedPreview(req.path, false))
      .mockImplementationOnce(() => unlockDeferred.promise);
    renderControlledDialog(ports);

    await user.click(screen.getByRole("tab", { name: "导入迁移包" }));
    await user.click(
      screen.getByRole("button", { name: "选择 .fyagent-pack 迁移包" }),
    );
    const passphraseInput =
      await screen.findByPlaceholderText("输入导出时设置的迁移口令");
    await user.type(passphraseInput, UNLOCK_PASS);

    const unlockButton = screen.getByRole("button", { name: "解锁加密密钥" });
    const closeButton = screen.getByRole("button", { name: "关闭" });
    // Activate unlock and close in the exact same tick before importBusy commits.
    act(() => {
      unlockButton.click();
      closeButton.click();
    });
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

    // The stale in-flight unlock now resolves with unlocked=true.
    await act(async () =>
      unlockDeferred.resolve(
        encryptedPreview("C:/packs/from-old-pc.fyagent-pack", true),
      ),
    );

    await user.click(screen.getByRole("button", { name: "重新打开环境迁移" }));
    const dialog = await screen.findByRole("dialog");
    expect(
      within(dialog).getByRole("tab", { name: "导出迁移包" }),
    ).toHaveAttribute("aria-selected", "true");
    await user.click(within(dialog).getByRole("tab", { name: "导入迁移包" }));
    const reopenedPassphrase =
      within(dialog).getByPlaceholderText("输入导出时设置的迁移口令");
    expect(reopenedPassphrase).toHaveValue("");
    await user.type(reopenedPassphrase, "x");
    // Must stay locked and never flip to "已解锁" on an unverified keystroke.
    expect(within(dialog).queryByText(/已解锁/)).toBeNull();
    expect(reopenedPassphrase).toBeVisible();
    expect(reopenedPassphrase).toHaveValue("x");
  });

  it("hides the WSL tab when unsupported, discloses export encryption boundary, resets tab on reopen, and hides confirm on apply failure", async () => {
    const user = userEvent.setup();
    const ports = encryptedImportPorts();
    ports.workspaceTransfer.listWslDistros = vi.fn(async () => ({
      supported: false,
      available: false,
      distros: [],
      message: "WSL 同步仅适用于 Windows。",
    }));
    ports.workspaceTransfer.applyImport = vi.fn(async () => {
      throw new Error("partial write failure");
    });

    renderControlledDialog(ports);

    // Non-Windows / unsupported WSL hides the WSL tab and updates description
    await waitFor(() =>
      expect(
        screen.queryByRole("tab", { name: "同步到 WSL" }),
      ).not.toBeInTheDocument(),
    );
    expect(
      screen.getByText(
        /打包换机迁移包带到新电脑，或直接将配置同步到 SSH 远程主机。/,
      ),
    ).toBeVisible();

    // Explicit export encryption boundary disclosure is visible
    const boundary = screen.getByTestId("export-encryption-boundary");
    expect(boundary).toHaveTextContent(/加密口令仅保护 API Key 及敏感连接凭据/);
    expect(boundary).toHaveTextContent(/未加密压缩方式/);

    // Switch to SSH tab, close, and reopen -> resets to default export tab
    await user.click(screen.getByRole("tab", { name: "推送到 SSH 远端" }));
    expect(
      screen.getByRole("tab", { name: "推送到 SSH 远端" }),
    ).toHaveAttribute("aria-selected", "true");
    await user.click(screen.getByRole("button", { name: "关闭" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await user.click(screen.getByRole("button", { name: "重新打开环境迁移" }));
    const reopened = await screen.findByRole("dialog");
    expect(
      within(reopened).getByRole("tab", { name: "导出迁移包" }),
    ).toHaveAttribute("aria-selected", "true");

    // Failed applyImport hides the bottom confirm button in error state
    await loadAndUnlockEncryptedPack(user);
    await user.click(screen.getByRole("button", { name: "确认导入所选内容" }));
    expect(await screen.findByText(/导入未全部完成/)).toBeVisible();
    expect(
      screen.queryByRole("button", { name: "确认导入所选内容" }),
    ).not.toBeInTheDocument();
  });
});

describe("WorkspaceTransferDialog #495 same-tick re-entrancy", () => {
  it("admits only one pickImportFile and one unlock inspectPack on same-tick double-clicks and locks passphrase input during unlock", async () => {
    const user = userEvent.setup();
    const ports = encryptedImportPorts();
    const pickDeferred = deferred<string | null>();
    const unlockDeferred = deferred<WorkspacePackImportPreview>();
    ports.workspaceTransfer.pickImportFile = vi.fn(() => pickDeferred.promise);
    ports.workspaceTransfer.inspectPack = vi
      .fn()
      .mockImplementationOnce(async (req) => encryptedPreview(req.path, false))
      .mockImplementationOnce(() => unlockDeferred.promise);
    renderControlledDialog(ports);

    await user.click(screen.getByRole("tab", { name: "导入迁移包" }));
    const pickButton = screen.getByRole("button", {
      name: "选择 .fyagent-pack 迁移包",
    });
    act(() => {
      pickButton.click();
      pickButton.click();
    });
    expect(ports.workspaceTransfer.pickImportFile).toHaveBeenCalledTimes(1);

    await act(async () =>
      pickDeferred.resolve("C:/packs/from-old-pc.fyagent-pack"),
    );
    const passphraseInput =
      await screen.findByPlaceholderText("输入导出时设置的迁移口令");
    await user.type(passphraseInput, UNLOCK_PASS);
    const unlockButton = screen.getByRole("button", { name: "解锁加密密钥" });
    act(() => {
      unlockButton.click();
      unlockButton.click();
    });
    expect(ports.workspaceTransfer.inspectPack).toHaveBeenCalledTimes(2);
    expect(passphraseInput).toBeDisabled();

    await act(async () =>
      unlockDeferred.resolve(
        encryptedPreview("C:/packs/from-old-pc.fyagent-pack", true),
      ),
    );
    expect(await screen.findByText(/已解锁 2 端加密 API Key/)).toBeVisible();
  });

  it("admits only one SSH profile save when activated twice in one tick", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.workspaceTransfer.listSshHosts = vi.fn(async () => []);
    ports.workspaceTransfer.listSshPushProfiles = vi.fn(async () => []);
    const saveDeferred = deferred<{
      id: string;
      name: string;
      host: string;
      pathMapping: Record<string, never>;
      createdAt: number;
      updatedAt: number;
    }>();
    ports.workspaceTransfer.saveSshPushProfile = vi.fn(
      () => saveDeferred.promise,
    );
    renderControlledDialog(ports);

    await user.click(screen.getByRole("tab", { name: "推送到 SSH 远端" }));
    const panel = within(screen.getByRole("tabpanel"));
    await user.type(
      panel.getByPlaceholderText("例如 dev-box 或 10.0.0.12"),
      "dev-box",
    );
    await user.click(panel.getByRole("button", { name: "存为常用主机" }));
    const saveProfile = panel.getByRole("button", { name: "保存主机档案" });
    act(() => {
      saveProfile.click();
      saveProfile.click();
    });
    expect(ports.workspaceTransfer.saveSshPushProfile).toHaveBeenCalledTimes(1);
    await act(async () =>
      saveDeferred.resolve({
        id: "ssh-profile-1",
        name: "dev-box",
        host: "dev-box",
        pathMapping: {},
        createdAt: 1,
        updatedAt: 1,
      }),
    );
    await waitFor(() =>
      expect(
        panel.queryByRole("button", { name: "保存主机档案" }),
      ).not.toBeInTheDocument(),
    );
  });
  it("admits only one import when the confirm button is activated twice in one tick", async () => {
    const user = userEvent.setup();
    const ports = encryptedImportPorts();
    const pending = deferred<WorkspacePackImportOutcome>();
    ports.workspaceTransfer.applyImport = vi.fn(() => pending.promise);
    renderControlledDialog(ports);

    await loadAndUnlockEncryptedPack(user);
    const confirm = screen.getByRole("button", { name: "确认导入所选内容" });
    act(() => {
      confirm.click();
      confirm.click();
    });
    expect(ports.workspaceTransfer.applyImport).toHaveBeenCalledTimes(1);
    await act(async () => pending.resolve(importOutcome));
    expect(await screen.findByText(/导入完成：模型写入 2 端/)).toBeVisible();
    expect(screen.queryByText(/导入未全部完成/)).toBeNull();
    expect(ports.workspaceTransfer.applyImport).toHaveBeenCalledTimes(1);
  });

  const previewResult: RemotePushPreviewResult = {
    destination: "dev-box",
    remoteHome: "~",
    reachable: true,
    files: [
      {
        remotePath: "~/.codex/config.toml",
        category: "model_config",
        bytes: 10,
        mode: "644",
        containsSecret: false,
        action: "update",
      },
    ],
    totalBytes: 10,
    warnings: [],
  };
  const applyResult: RemotePushApplyResult = {
    ok: true,
    backupDir: "~/.fyagent-remote-backups/20261218T000000Z",
    outcomes: [
      {
        remotePath: "~/.codex/config.toml",
        ok: true,
        action: "updated",
        message: "已备份原文件并更新生效",
      },
    ],
    warnings: [],
  };

  it.each(["ssh", "wsl"] as const)(
    "admits only one %s apply when the confirm button is activated twice in one tick",
    async (transport) => {
      const user = userEvent.setup();
      const ports = createBrowserFeaturePorts();
      const ssh = transport === "ssh";
      ports.workspaceTransfer.listSshHosts = vi.fn(async () => []);
      ports.workspaceTransfer.listSshPushProfiles = vi.fn(async () => []);
      ports.workspaceTransfer.listWslDistros = vi.fn(async () => ({
        supported: true,
        available: true,
        distros: [],
      }));
      ports.workspaceTransfer.previewSshPush = vi.fn(async () => previewResult);
      ports.workspaceTransfer.previewWslSync = vi.fn(async () => previewResult);
      const pending = deferred<RemotePushApplyResult>();
      const apply = vi.fn(() => pending.promise);
      if (ssh) ports.workspaceTransfer.applySshPush = apply;
      else ports.workspaceTransfer.applyWslSync = apply;
      renderControlledDialog(ports);

      await user.click(
        screen.getByRole("tab", {
          name: ssh ? "推送到 SSH 远端" : "同步到 WSL",
        }),
      );
      const panel = within(screen.getByRole("tabpanel"));
      await user.type(
        ssh
          ? panel.getByPlaceholderText("例如 dev-box 或 10.0.0.12")
          : panel.getByRole("textbox", { name: "发行版名称" }),
        "dev-box",
      );
      await user.click(
        screen.getByRole("button", {
          name: ssh ? "预览远端推送清单" : "预览 WSL 同步清单",
        }),
      );
      const confirm = await screen.findByRole("button", {
        name: ssh ? "确认推送配置文件" : "确认同步到 WSL",
      });
      act(() => {
        confirm.click();
        confirm.click();
      });
      expect(apply).toHaveBeenCalledTimes(1);
      await act(async () => pending.resolve(applyResult));
      expect(
        await screen.findByText(ssh ? /推送已完成/ : /WSL 同步已完成/),
      ).toBeVisible();
      expect(apply).toHaveBeenCalledTimes(1);
    },
  );
});
