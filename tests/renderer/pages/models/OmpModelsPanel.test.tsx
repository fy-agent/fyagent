import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { render, screen, waitFor } from "@testing-library/react";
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
  ports.ompModels.readConfig = vi.fn(async () => read);
  ports.ompModels.discoverCli = vi.fn(async () => ({
    detected: true,
    version: "18.12.5",
    executablePath: "~/.bun/bin/omp",
  }));
  ports.ompModels.previewSave = vi.fn(
    async (req: OmpSaveRequest): Promise<OmpSavePreview> => ({
      planId: "omp-plan:1",
      planDigest: "digest-1",
      profile: "default",
      modelsPath: "~/.omp/agent/models.yml",
      configPath: "~/.omp/agent/config.yml",
      provider: {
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
      },
      defaultModel: req.defaultModel ?? null,
      changedFiles: req.defaultModel ? ["models", "config"] : ["models"],
      warnings: [],
    }),
  );
  ports.ompModels.applySave = vi.fn(async () => ({
    snapshotId: OMP_SNAPSHOT_ID,
    modelsPath: "~/.omp/agent/models.yml",
    configPath: "~/.omp/agent/config.yml",
    modelsRevision: "rev-models-2",
    configRevision: "rev-config-2",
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
    modelsWritten: true,
    configWritten: true,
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
  return { ports };
}

describe("OmpModelsPanel", () => {
  beforeEach(() => {
    resetUndoToastStore();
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
      expect(ports.ompModels.applySave).toHaveBeenCalledWith({
        planId: "omp-plan:1",
        planDigest: "digest-1",
      }),
    );
    expect(screen.queryByRole("dialog", { name: "确认写入 omp 配置" })).toBeNull();
    expect(await screen.findByText("已写入 omp 配置文件")).toBeVisible();
    expect(getUndoToastsSnapshot()).toEqual([
      expect.objectContaining({
        snapshotId: OMP_SNAPSHOT_ID,
        apps: ["omp"],
      }),
    ]);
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
    expect(
      screen.getByText("默认模型角色将被替换为新供应商"),
    ).toBeVisible();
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
