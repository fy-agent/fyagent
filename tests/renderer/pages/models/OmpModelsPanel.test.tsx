import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router-dom";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { OmpModelsPanel } from "@/pages/models/OmpModelsPanel";
import {
  getUndoToastsSnapshot,
  resetUndoToastStore,
} from "@/shared/features/change-snapshots-ui/undoToastStore";
import {
  OmpPortError,
  type OmpConfigRead,
  type OmpSavePreview,
  type OmpSaveRequest,
} from "@/shared/features/omp";
import type {
  TargetReceipt,
  WriteRequest,
} from "@/shared/features/write-receipts";
import { FeatureProvider } from "@/shared/features/provider";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";

const OMP_SNAPSHOT_ID = "cccccccc-cccc-4ccc-8ccc-ccccccccccc1";

function emptyOmpRead(overrides: Partial<OmpConfigRead> = {}): OmpConfigRead {
  return {
    profile: "default",
    modelsPath: "~/.omp/agent/models.yml",
    configPath: "~/.omp/agent/config.yml",
    modelsRevision: "rev-models-1",
    configRevision: "rev-config-1",
    providers: [],
    defaultModel: null,
    modelsFileStatus: "notFound",
    configFileStatus: "notFound",
    ...overrides,
  };
}

function renderPanel(read: OmpConfigRead = emptyOmpRead()) {
  const ports = createBrowserFeaturePorts();
  let currentRead = read;
  let lastPreviewProvider: OmpSavePreview["provider"] | null = null;
  let lastPreviewDefaultModel: string | null = null;
  let planCounter = 0;

  ports.ompModels.readConfig = vi.fn(async () => currentRead);
  ports.ompModels.discoverCli = vi.fn(async () => ({
    detected: true,
    version: "18.12.5",
    executablePath: "~/.bun/bin/omp",
  }));
  ports.ompModels.previewSave = vi.fn(
    async (req: OmpSaveRequest): Promise<OmpSavePreview> => {
      planCounter += 1;
      const provider = {
        id: req.provider.id,
        baseUrl: req.provider.baseUrl,
        api: req.provider.api,
        auth: req.provider.auth ?? "apiKey",
        hasApiKey: Boolean(req.provider.apiKey),
        hasCommandKey: Boolean(req.provider.apiKey?.startsWith("!")),
        models: req.provider.models.map((m) => ({
          id: m.id,
          name: m.name ?? null,
        })),
      };
      lastPreviewProvider = provider;
      lastPreviewDefaultModel = req.defaultModel ?? null;
      return {
        planId: `omp-plan:${planCounter}`,
        planDigest: `digest-${planCounter}`,
        profile: "default",
        modelsPath: "~/.omp/agent/models.yml",
        configPath: "~/.omp/agent/config.yml",
        provider,
        defaultModel: req.defaultModel ?? null,
        changedFiles: req.defaultModel ? ["models", "config"] : ["models"],
        warnings: [],
      };
    },
  );
  ports.ompModels.applySave = vi.fn(async () => {
    const provider = lastPreviewProvider ?? {
      id: "fyagent-deepseek",
      baseUrl: "https://api.deepseek.com/v1",
      api: "openai-completions",
      auth: "apiKey",
      hasApiKey: true,
      hasCommandKey: false,
      models: [{ id: "deepseek-chat", name: null }],
    };
    const defaultModel =
      lastPreviewDefaultModel ?? "fyagent-deepseek/deepseek-chat";
    currentRead = {
      ...currentRead,
      modelsRevision: "rev-models-2",
      configRevision: "rev-config-2",
      modelsFileStatus: "ok",
      configFileStatus: "ok",
      providers: [
        ...currentRead.providers.filter((item) => item.id !== provider.id),
        provider,
      ],
      defaultModel,
    };
    return {
      snapshotId: OMP_SNAPSHOT_ID,
      modelsPath: "~/.omp/agent/models.yml",
      configPath: "~/.omp/agent/config.yml",
      modelsRevision: "rev-models-2",
      configRevision: "rev-config-2",
      provider,
      defaultModel,
      modelsWritten: true,
      configWritten: true,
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
  return {
    ports,
    setCurrentRead: (next: OmpConfigRead) => {
      currentRead = next;
    },
  };
}

describe("OmpModelsPanel", () => {
  beforeEach(() => {
    resetUndoToastStore();
  });

  it("#495 admits one recheck when 重新读取 is activated twice in the same tick", async () => {
    const { ports } = renderPanel();
    const recheck = await screen.findByRole("button", { name: "重新读取" });
    await waitFor(() => expect(recheck).toBeEnabled());
    const readsBefore = vi.mocked(ports.ompModels.readConfig).mock.calls.length;
    act(() => {
      recheck.click();
      recheck.click();
    });
    expect(vi.mocked(ports.ompModels.readConfig).mock.calls.length).toBe(
      readsBefore + 1,
    );
    await waitFor(() => expect(recheck).toBeEnabled());
    expect(vi.mocked(ports.ompModels.readConfig).mock.calls.length).toBe(
      readsBefore + 1,
    );
  });

  it("#495 admits one save when 保存并应用 is activated twice in the same tick", async () => {
    const user = userEvent.setup();
    const { ports } = renderPanel();
    const idInput = await screen.findByPlaceholderText("例如 fyagent-deepseek");
    await user.clear(idInput);
    await user.type(idInput, "fyagent-deepseek");
    await user.type(
      screen.getByPlaceholderText("https://api.deepseek.com/v1"),
      "https://api.deepseek.com/v1",
    );
    await user.type(
      screen.getByPlaceholderText("例如 DEEPSEEK_API_KEY"),
      "DEEPSEEK_API_KEY",
    );
    await user.type(
      screen.getByPlaceholderText(/输入模型 ID/),
      "deepseek-chat{enter}",
    );
    const save = screen.getByRole("button", { name: "保存并应用" });
    act(() => {
      save.click();
      save.click();
    });
    expect(await screen.findByText("已写入 omp 配置文件")).toBeVisible();
    expect(ports.ompModels.previewSave).toHaveBeenCalledTimes(1);
    expect(ports.ompModels.applySave).toHaveBeenCalledTimes(1);
  });

  it("#495 admits one confirm apply on same-tick double-click and releases write lock after preview errors", async () => {
    const user = userEvent.setup();
    const { ports } = renderPanel();
    const idInput = await screen.findByPlaceholderText("例如 fyagent-deepseek");
    await user.clear(idInput);
    await user.type(idInput, "fyagent-deepseek");
    await user.type(
      screen.getByPlaceholderText("https://api.deepseek.com/v1"),
      "https://api.deepseek.com/v1",
    );
    await user.type(
      screen.getByPlaceholderText("例如 DEEPSEEK_API_KEY"),
      "DEEPSEEK_API_KEY",
    );
    await user.type(
      screen.getByPlaceholderText(/输入模型 ID/),
      "deepseek-chat{enter}",
    );

    // 1. Preview throws -> write lock must be released cleanly so retry works.
    vi.mocked(ports.ompModels.previewSave).mockRejectedValueOnce(
      new Error("preview unavailable"),
    );
    await user.click(screen.getByRole("button", { name: "保存并应用" }));
    expect(await screen.findByText("保存 omp 配置前校验失败")).toBeVisible();

    // 2. Preview returns a warning -> opens confirmation dialog -> double-click 确认写入.
    let resolveApply!: (
      value: Awaited<ReturnType<typeof ports.ompModels.applySave>>,
    ) => void;
    vi.mocked(ports.ompModels.previewSave).mockResolvedValueOnce({
      planId: "plan-warn",
      planDigest: "digest-warn",
      profile: "default",
      modelsPath: "~/.omp/agent/models.yml",
      configPath: "~/.omp/agent/config.yml",
      changedFiles: ["models", "config"],
      provider: {
        id: "fyagent-deepseek",
        baseUrl: "https://api.deepseek.com/v1",
        api: "openai-completions",
        auth: "apiKey",
        hasApiKey: true,
        hasCommandKey: false,
        models: [{ id: "deepseek-chat", name: null }],
      },
      defaultModel: "fyagent-deepseek/deepseek-chat",
      warnings: ["将新建 models.yml 与 config.yml"],
    });
    vi.mocked(ports.ompModels.applySave).mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          resolveApply = resolve;
        }),
    );

    await user.click(screen.getByRole("button", { name: "保存并应用" }));
    const confirm = await screen.findByRole("button", { name: "确认写入" });
    act(() => {
      confirm.click();
      confirm.click();
    });
    expect(ports.ompModels.applySave).toHaveBeenCalledTimes(1);

    await act(async () =>
      resolveApply({
        modelsPath: "~/.omp/agent/models.yml",
        configPath: "~/.omp/agent/config.yml",
        modelsWritten: true,
        configWritten: true,
        modelsRevision: "m-2",
        configRevision: "c-2",
        provider: {
          id: "fyagent-deepseek",
          baseUrl: "https://api.deepseek.com/v1",
          api: "openai-completions",
          auth: "apiKey",
          hasApiKey: true,
          hasCommandKey: false,
          models: [{ id: "deepseek-chat", name: null }],
        },
        defaultModel: "fyagent-deepseek/deepseek-chat",
        snapshotId: "11111111-1111-4111-8111-111111111199",
      }),
    );
    expect(ports.ompModels.applySave).toHaveBeenCalledTimes(1);
  });

  it("blocks saving when legacy models.json is detected", async () => {
    renderPanel(emptyOmpRead({ modelsFileStatus: "legacyJsonOnly" }));
    expect(await screen.findByText("检测到旧版 models.json")).toBeVisible();
    expect(screen.getByRole("button", { name: "保存并应用" })).toBeDisabled();
  });

  it("applies a clean omp provider save in one click with silent snapshot and undo toast", async () => {
    const user = userEvent.setup();
    const { ports } = renderPanel();

    const idInput = await screen.findByPlaceholderText("例如 fyagent-deepseek");
    await user.clear(idInput);
    await user.type(idInput, "fyagent-deepseek");
    await user.type(
      screen.getByPlaceholderText("https://api.deepseek.com/v1"),
      "https://api.deepseek.com/v1",
    );
    await user.type(
      screen.getByPlaceholderText("例如 DEEPSEEK_API_KEY"),
      "DEEPSEEK_API_KEY",
    );
    await user.type(
      screen.getByPlaceholderText(/输入模型 ID/),
      "deepseek-chat{enter}",
    );
    await user.click(
      screen.getByRole("checkbox", {
        name: "设为 omp 默认模型",
      }),
    );

    await user.click(screen.getByRole("button", { name: "保存并应用" }));
    await waitFor(() =>
      expect(ports.ompModels.applySave).toHaveBeenCalledWith(
        {
          planId: "omp-plan:1",
          planDigest: "digest-1",
        },
        expect.objectContaining({
          operationId: expect.any(String),
          requestDigest: "digest-1",
          targetId: "omp",
          expectedRevision: "rev-models-1|rev-config-1",
          previewId: "omp-plan:1",
        }),
      ),
    );
    expect(
      screen.queryByRole("dialog", { name: "确认写入 omp 配置" }),
    ).toBeNull();
    expect(await screen.findByText("已写入 omp 配置文件")).toBeVisible();
    expect(getUndoToastsSnapshot()).toEqual([
      expect.objectContaining({
        snapshotId: OMP_SNAPSHOT_ID,
        apps: ["omp"],
      }),
    ]);
  });

  it("guides first-time creation when YAML files are missing and sends missing|missing revision", async () => {
    const user = userEvent.setup();
    const { ports } = renderPanel(
      emptyOmpRead({
        modelsRevision: "missing",
        configRevision: "missing",
        modelsFileStatus: "notFound",
        configFileStatus: "notFound",
      }),
    );

    expect(
      await screen.findByText(/当前尚未创建 models\.yml 和 config\.yml/),
    ).toBeVisible();

    const idInput = screen.getByPlaceholderText("例如 fyagent-deepseek");
    await user.clear(idInput);
    await user.type(idInput, "fyagent-first");
    await user.type(
      screen.getByPlaceholderText("https://api.deepseek.com/v1"),
      "https://api.deepseek.com/v1",
    );
    await user.type(
      screen.getByPlaceholderText("例如 DEEPSEEK_API_KEY"),
      "FIRST_KEY_ENV",
    );
    await user.type(
      screen.getByPlaceholderText(/输入模型 ID/),
      "deepseek-chat{enter}",
    );

    await user.click(screen.getByRole("button", { name: "保存并应用" }));
    await waitFor(() =>
      expect(ports.ompModels.applySave).toHaveBeenCalledWith(
        { planId: "omp-plan:1", planDigest: "digest-1" },
        expect.objectContaining({
          targetId: "omp",
          expectedRevision: "missing|missing",
          previewId: "omp-plan:1",
          requestDigest: "digest-1",
        }),
      ),
    );
  });

  it("honestly displays not_written and rollback_verified outcomes, preserves drafts, re-previews with a new operationId on manual retry", async () => {
    const user = userEvent.setup();
    const { ports, setCurrentRead } = renderPanel(
      emptyOmpRead({
        modelsRevision: "missing",
        configRevision: "missing",
      }),
    );

    const notWrittenReceipt: TargetReceipt = {
      targetId: "omp",
      stage: "Lock",
      reason: "lock_unavailable",
      outcome: "not_written",
      beforeRevision: "missing|missing",
    };
    const rollbackVerifiedReceipt: TargetReceipt = {
      targetId: "omp",
      stage: "Write",
      reason: "write_failed",
      outcome: "rollback_verified",
      beforeRevision: "missing|missing",
      afterRevision: "missing|missing",
    };
    ports.ompModels.applySave = vi
      .fn()
      .mockRejectedValueOnce(new OmpPortError("unknown", notWrittenReceipt))
      .mockRejectedValueOnce(
        new OmpPortError("unknown", rollbackVerifiedReceipt),
      )
      .mockImplementationOnce(async () => {
        const provider = {
          id: "fyagent-retry",
          baseUrl: "https://api.deepseek.com/v1",
          api: "openai-completions",
          auth: "apiKey",
          hasApiKey: true,
          hasCommandKey: false,
          models: [
            { id: "deepseek-chat", name: null },
            { id: "deepseek-reasoner", name: null },
          ],
        };
        setCurrentRead(
          emptyOmpRead({
            modelsRevision: "rev-models-2",
            configRevision: "rev-config-2",
            modelsFileStatus: "ok",
            configFileStatus: "ok",
            providers: [provider],
          }),
        );
        return {
          snapshotId: OMP_SNAPSHOT_ID,
          modelsPath: "~/.omp/agent/models.yml",
          configPath: "~/.omp/agent/config.yml",
          modelsRevision: "rev-models-2",
          configRevision: "rev-config-2",
          provider,
          defaultModel: null,
          modelsWritten: true,
          configWritten: false,
        };
      });

    const idInput = await screen.findByPlaceholderText("例如 fyagent-deepseek");
    await user.clear(idInput);
    await user.type(idInput, "fyagent-retry");
    await user.type(
      screen.getByPlaceholderText("https://api.deepseek.com/v1"),
      "https://api.deepseek.com/v1",
    );
    await user.type(
      screen.getByPlaceholderText("例如 DEEPSEEK_API_KEY"),
      "RETRY_SECRET_ENV",
    );
    await user.type(
      screen.getByPlaceholderText(/输入模型 ID/),
      "deepseek-chat{enter}",
    );

    // 1. not_written -> honest copy, draft preserved, manual retry re-previews and mints a fresh operationId
    await user.click(screen.getByRole("button", { name: "保存并应用" }));
    expect(await screen.findByText("本次未写入")).toBeVisible();
    expect(document.body.textContent).not.toContain("原文件已保持不变");
    expect(screen.getByDisplayValue("RETRY_SECRET_ENV")).toBeVisible();

    await user.click(screen.getByRole("button", { name: "重试" }));
    expect(await screen.findByText("已验证恢复原配置")).toBeVisible();
    expect(await screen.findByText("未能保存设置，已恢复原配置")).toBeVisible();

    expect(ports.ompModels.previewSave).toHaveBeenCalledTimes(2);
    const firstWrite = vi.mocked(ports.ompModels.applySave).mock
      .calls[0]?.[1] as WriteRequest;
    const retryWrite = vi.mocked(ports.ompModels.applySave).mock
      .calls[1]?.[1] as WriteRequest;
    expect(retryWrite.operationId).not.toBe(firstWrite.operationId);
    expect(retryWrite.previewId).toBe("omp-plan:2");

    // 2. User edits draft -> starts another fresh preview & operationId on next save
    await user.type(
      screen.getByPlaceholderText(/输入模型 ID/),
      "deepseek-reasoner{enter}",
    );
    await user.click(screen.getByRole("button", { name: "保存并应用" }));
    expect(await screen.findByText("已写入 omp 配置文件")).toBeVisible();
    const afterEditWrite = vi.mocked(ports.ompModels.applySave).mock
      .calls[2]?.[1] as WriteRequest;
    expect(afterEditWrite.operationId).not.toBe(retryWrite.operationId);
  });

  it("blocks blind retries on rollback_failed and unknown outcomes until rechecked without leaking raw error text", async () => {
    const user = userEvent.setup();
    const { ports } = renderPanel();

    const rollbackFailedReceipt: TargetReceipt = {
      targetId: "omp",
      stage: "Rollback",
      reason: "rollback_failed",
      outcome: "rollback_failed",
      beforeRevision: "rev-models-1|rev-config-1",
    };
    ports.ompModels.applySave = vi
      .fn()
      .mockRejectedValueOnce(new OmpPortError("unknown", rollbackFailedReceipt))
      .mockRejectedValueOnce(new Error("RAW-OMP-INTERNAL-SECRET-999"));

    const idInput = await screen.findByPlaceholderText("例如 fyagent-deepseek");
    await user.clear(idInput);
    await user.type(idInput, "fyagent-fail");
    await user.type(
      screen.getByPlaceholderText("https://api.deepseek.com/v1"),
      "https://api.deepseek.com/v1",
    );
    await user.type(
      screen.getByPlaceholderText("例如 DEEPSEEK_API_KEY"),
      "FAIL_KEY_ENV",
    );
    await user.type(
      screen.getByPlaceholderText(/输入模型 ID/),
      "deepseek-chat{enter}",
    );

    // rollback_failed -> blocks save, no retry button, offers affected files + recheck
    await user.click(screen.getByRole("button", { name: "保存并应用" }));
    expect(await screen.findByText("恢复失败")).toBeVisible();
    expect(screen.getByText("保存失败，且恢复原配置未完成")).toBeVisible();
    expect(document.body.textContent).not.toContain("原文件已保持不变");
    expect(screen.queryByRole("button", { name: "重试" })).toBeNull();
    expect(screen.getByRole("button", { name: "请先重新检查" })).toBeDisabled();

    await user.click(screen.getByRole("button", { name: "查看受影响文件" }));
    expect(screen.getByText(/中断阶段：恢复原配置/)).toBeVisible();

    await user.click(screen.getByRole("button", { name: "重新检查" }));
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "保存并应用" })).toBeEnabled(),
    );

    // Unparseable error -> unknown outcome, blocks writes, never leaks raw error text
    await user.click(screen.getByRole("button", { name: "保存并应用" }));
    expect(await screen.findByText("结果待确认")).toBeVisible();
    expect(screen.getByText("无法确认当前设置")).toBeVisible();
    expect(document.body.textContent).not.toContain(
      "RAW-OMP-INTERNAL-SECRET-999",
    );
    expect(document.body.textContent).not.toContain("原文件已保持不变");
    expect(screen.queryByRole("button", { name: "重试" })).toBeNull();
    expect(screen.getByRole("button", { name: "请先重新检查" })).toBeDisabled();
    expect(ports.ompModels.applySave).toHaveBeenCalledTimes(2);
  });

  it("requires explicit confirmation when preview reports warnings and blocks stale external modifications", async () => {
    const user = userEvent.setup();
    const { ports } = renderPanel();
    const originalPreview = ports.ompModels.previewSave;
    ports.ompModels.previewSave = vi.fn(async (req) => ({
      ...(await originalPreview(req)),
      warnings: ["默认模型角色将被替换为新供应商"],
    }));

    const idInput = await screen.findByPlaceholderText("例如 fyagent-deepseek");
    await user.clear(idInput);
    await user.type(idInput, "fyagent-deepseek");
    await user.type(
      screen.getByPlaceholderText("https://api.deepseek.com/v1"),
      "https://api.deepseek.com/v1",
    );
    await user.type(
      screen.getByPlaceholderText("例如 DEEPSEEK_API_KEY"),
      "DEEPSEEK_API_KEY",
    );
    await user.type(
      screen.getByPlaceholderText(/输入模型 ID/),
      "deepseek-chat{enter}",
    );

    await user.click(screen.getByRole("button", { name: "保存并应用" }));
    expect(await screen.findByText("确认写入 omp 配置")).toBeVisible();
    expect(screen.getByText("默认模型角色将被替换为新供应商")).toBeVisible();
    expect(ports.ompModels.applySave).not.toHaveBeenCalled();

    ports.ompModels.applySave = vi.fn(async () => {
      throw new OmpPortError("stale");
    });
    await user.click(screen.getByRole("button", { name: "确认写入" }));
    expect(
      await screen.findByText("保存前检测到外部并发修改，未覆盖文件"),
    ).toBeVisible();
  });
});
