import { useState } from "react";
import { PersistentSurface } from "@/shared/ui/PersistentSurface";
import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router-dom";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { ModelsPage } from "@/pages/models/Page";
import {
  getUndoToastsSnapshot,
  resetUndoToastStore,
} from "@/shared/features/change-snapshots-ui/undoToastStore";
import { FeatureProvider } from "@/shared/features/provider";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { TooltipProvider } from "@/shared/ui/primitives";
import type {
  ClaudeQuickSetupOutcome,
  ClaudeQuickSetupPreview,
} from "@/shared/features/claude-quick-setup";
import type { FeaturePorts } from "@/shared/features/ports";

const previewId = "11111111-1111-4111-8111-111111111111";
const preview: ClaudeQuickSetupPreview = {
  contractVersion: 1,
  previewId,
  writeTargets: [
    {
      path: "~/.claude/settings.json",
      backupPath: "~/.claude/settings.json.fyagent.backup",
      exists: false,
    },
    {
      path: "~/.claude.json",
      backupPath: "~/.claude.json.fyagent.backup",
      exists: true,
    },
  ],
  preservedPaths: [],
};
const CLAUDE_SNAPSHOT_ID = "eeeeeeee-eeee-4eee-8eee-eeeeeeeeeee1";
const applied: ClaudeQuickSetupOutcome = {
  snapshotId: CLAUDE_SNAPSHOT_ID,
  contractVersion: 1,
  overall: "applied",
  providerState: "applied",
  files: [
    { target: "claude_settings", state: "applied" },
    { target: "claude_mcp", state: "applied" },
  ],
};
function setup(configure?: (ports: FeaturePorts) => void) {
  const ports = createBrowserFeaturePorts();
  const id: string = "fyagent-v2-quick-setup-claude";
  let reads = 0;
  ports.providers.getSummary = vi.fn(async () => ({
    providers:
      ++reads > 1
        ? {
            [id]: {
              id: id,
              name: "Fixture",
              connection: {
                baseUrl: "https://claude.example.test",
                modelId: "fixture-model",
                protocol: "anthropic" as const,
              },
            },
          }
        : {},
    currentId: "fyagent-v2-quick-setup-claude",
    writeTargets: [],
  }));
  ports.providers.previewClaudeQuickSetup = vi.fn(async () => preview);
  ports.providers.applyClaudeQuickSetupPreview = vi.fn(async () => applied);
  ports.providers.applyQuickSetupWithResult = vi.fn();
  configure?.(ports);
  let setVisible!: (visible: boolean) => void;
  function Host() {
    const [visible, setState] = useState(true);
    setVisible = setState;
    return (
      <MemoryRouter initialEntries={["/models?target=claude"]}>
        <TooltipProvider>
          <FeatureProvider ports={ports}>
            <PersistentSurface active={visible}>
              <ModelsPage />
            </PersistentSurface>
          </FeatureProvider>
        </TooltipProvider>
      </MemoryRouter>
    );
  }
  const view = render(<Host />);
  return { ports, view, setVisible, user: userEvent.setup() };
}
async function draft(user: ReturnType<typeof userEvent.setup>) {
  await screen.findByRole("heading", { name: "Claude Code" });
  await user.type(
    screen.getByLabelText("服务地址"),
    "https://claude.example.test",
  );
  await user.type(screen.getByLabelText("API Key"), "private-fixture-key");
  await user.type(screen.getByLabelText("模型 ID"), "fixture-model");
}
async function save(user: ReturnType<typeof userEvent.setup>) {
  await user.click(screen.getByRole("button", { name: "保存并设为当前配置" }));
}
describe("Claude Models native silent snapshot apply", () => {
  beforeEach(() => {
    resetUndoToastStore();
  });

  it("refreshes mode and aggregation suppliers after the existing direct save", async () => {
    let saved = false;
    const { ports, user } = setup((ports) => {
      ports.providers.getAll = vi.fn<FeaturePorts["providers"]["getAll"]>(
        async (): ReturnType<FeaturePorts["providers"]["getAll"]> =>
          saved
            ? {
                fresh: {
                  id: "fresh",
                  name: "新直连配置",
                  settingsConfig: { env: { ANTHROPIC_MODEL: "fixture-model" } },
                },
              }
            : {},
      );
      ports.providers.getMode = vi.fn(async () => ({
        mode: "direct" as const,
        attached: false,
        directProviderId: saved ? "fresh" : null,
        routeProviderId: null,
      }));
      ports.providers.getStack = vi.fn(async () => ({
        active: false,
        members: [],
      }));
      ports.providers.applyClaudeQuickSetupPreview = vi.fn(async () => {
        saved = true;
        return applied;
      });
    });
    await draft(user);
    await save(user);
    await screen.findByText("新直连配置");
    await user.click(screen.getByRole("tab", { name: "聚合" }));
    expect(screen.getByRole("button", { name: "加入聚合" })).toBeEnabled();
    expect(ports.providers.getStack).toHaveBeenCalledTimes(2);
  });
  it("applies in one click without a blocking confirmation modal, deduplicates clicks, and notifies undo toast", async () => {
    const { ports, user } = setup();
    await draft(user);
    const submit = screen.getByRole("button", { name: "保存并设为当前配置" });
    fireEvent.click(submit);
    fireEvent.click(submit);
    await screen.findByText("模型设置已保存并设为当前配置");
    expect(screen.queryByRole("dialog", { name: "保存前确认" })).toBeNull();
    expect(ports.providers.previewClaudeQuickSetup).toHaveBeenCalledTimes(1);
    expect(ports.providers.applyClaudeQuickSetupPreview).toHaveBeenCalledTimes(
      1,
    );
    expect(ports.providers.applyClaudeQuickSetupPreview).toHaveBeenCalledWith({
      previewId,
    });
    expect(ports.providers.applyQuickSetupWithResult).not.toHaveBeenCalled();
    expect(getUndoToastsSnapshot()).toEqual([
      expect.objectContaining({
        snapshotId: CLAUDE_SNAPSHOT_ID,
        apps: ["claude"],
      }),
    ]);
  });
  it.each(["edit", "switch", "hide", "unmount"] as const)(
    "discards a late preview after %s",
    async (action) => {
      const { ports, user, view, setVisible } = setup();
      let resolve!: (value: ClaudeQuickSetupPreview) => void;
      ports.providers.previewClaudeQuickSetup = vi.fn(
        () =>
          new Promise<ClaudeQuickSetupPreview>((done) => {
            resolve = done;
          }),
      );
      await draft(user);
      await save(user);
      if (action === "edit")
        fireEvent.change(screen.getByLabelText("模型 ID"), {
          target: { value: "new-model" },
        });
      if (action === "switch")
        await user.click(screen.getByTestId("model-target-codex"));
      if (action === "hide") act(() => setVisible(false));
      if (action === "unmount") view.unmount();
      await act(async () => {
        resolve(preview);
      });
      if (action === "hide") act(() => setVisible(true));
      expect(screen.queryByRole("dialog", { name: "保存前确认" })).toBeNull();
      expect(
        ports.providers.applyClaudeQuickSetupPreview,
      ).not.toHaveBeenCalled();
    },
  );
  it.each(["stale", "rolledBack"] as const)(
    "retains the draft and key after %s and permits a fresh preview",
    async (overall) => {
      const { ports, user } = setup();
      ports.providers.applyClaudeQuickSetupPreview = vi.fn(
        async (): Promise<ClaudeQuickSetupOutcome> => ({
          contractVersion: 1,
          overall,
          providerState: overall === "stale" ? "unchanged" : "rolledBack",
          files: [
            {
              target: "claude_settings",
              state: overall === "stale" ? "notAttempted" : "rolledBack",
            },
            { target: "claude_mcp", state: "unchanged" },
          ],
        }),
      );
      await draft(user);
      await save(user);
      await screen.findByText(
        overall === "stale"
          ? "保存范围已变化，未写入"
          : "未能保存设置，已还原之前的状态",
      );
      expect(screen.getByLabelText("API Key")).toHaveValue(
        "private-fixture-key",
      );
      await waitFor(() =>
        expect(
          screen.getByRole("button", { name: "保存并设为当前配置" }),
        ).toBeEnabled(),
      );
      await save(user);
      await waitFor(() =>
        expect(ports.providers.previewClaudeQuickSetup).toHaveBeenCalledTimes(
          2,
        ),
      );
    },
  );
  it("keeps a partial Claude write restricted until both files are checked and confirmed", async () => {
    let covered = 1;
    const { ports, user } = setup((ports) => {
      ports.providers.getSummary = async () => ({
        providers: {},
        currentId: "fyagent-v2-quick-setup-claude",
        writeTargets: preview.writeTargets.slice(0, 1),
        recoveryRevision: "c".repeat(64),
        recoveryPaths: preview.writeTargets
          .slice(0, covered)
          .map((item) => item.path),
        live: {
          target: "claude",
          state: "not_configured",
          exists: true,
          connection: null,
        },
      });
      ports.providers.applyClaudeQuickSetupPreview = vi.fn(async () => ({
        ...applied,
        overall: "partial" as const,
        files: [
          applied.files[0]!,
          { target: "claude_mcp" as const, state: "conflict" as const },
        ],
      }));
    });
    await draft(user);
    await save(user);
    await screen.findByText("模型条目已保存，部分文件未完成");
    const check = () =>
      user.click(screen.getByRole("button", { name: "重新检查" }));
    await check();
    expect(
      screen.getByRole("button", { name: "暂时无法确认当前设置" }),
    ).toBeDisabled();
    expect(
      screen.queryByRole("button", { name: "我已核对文件，解除限制" }),
    ).toBeNull();
    covered = 2;
    await check();
    await user.click(
      await screen.findByRole("button", { name: "我已核对文件，解除限制" }),
    );
    expect(
      screen.queryByRole("button", { name: "暂时无法确认当前设置" }),
    ).toBeNull();
    expect(ports.providers.applyClaudeQuickSetupPreview).toHaveBeenCalledTimes(
      1,
    );
  });

  it("does not upgrade a partial result from matching currentId", async () => {
    const { ports, user } = setup();
    ports.providers.applyClaudeQuickSetupPreview = vi.fn(
      async (): Promise<ClaudeQuickSetupOutcome> => ({
        ...applied,
        overall: "partial",
        files: [applied.files[0], { target: "claude_mcp", state: "conflict" }],
      }),
    );
    await draft(user);
    await save(user);
    await screen.findByText("模型条目已保存，部分文件未完成");
    expect(screen.queryByText("模型设置已保存并设为当前配置")).toBeNull();
    expect(screen.getByText(/\.claude.json：存在外部改动/)).toBeVisible();
    expect(
      screen.getByRole("button", { name: "暂时无法确认当前设置" }),
    ).toBeDisabled();
  });
  it("releases the write lock when reread fails without upgrading the native result", async () => {
    const { ports, user } = setup();
    await draft(user);
    ports.providers.getSummary = vi.fn(async () => {
      throw new Error("reread failed");
    });
    await save(user);
    await screen.findByText("模型设置已保存，待确认");
    expect(screen.getByLabelText("API Key")).toHaveValue("private-fixture-key");
    expect(getUndoToastsSnapshot()).toEqual([]);
    await screen.findByText("暂时无法读取当前配置，请稍后重试。");
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "保存并设为当前配置" }),
      ).toBeDisabled(),
    );
  });
  it("keeps credentials after a preview failure and permits retry", async () => {
    const { ports, user } = setup();
    ports.providers.previewClaudeQuickSetup = vi
      .fn()
      .mockRejectedValueOnce(new Error("private failure"))
      .mockResolvedValueOnce(preview);
    await draft(user);
    await save(user);
    await screen.findByText("无法读取保存范围");
    expect(screen.getByLabelText("API Key")).toHaveValue("private-fixture-key");
    expect(ports.providers.applyClaudeQuickSetupPreview).not.toHaveBeenCalled();
    await save(user);
    await screen.findByText("模型设置已保存并设为当前配置");
    expect(ports.providers.previewClaudeQuickSetup).toHaveBeenCalledTimes(2);
    expect(ports.providers.applyClaudeQuickSetupPreview).toHaveBeenCalledTimes(
      1,
    );
  });

  it("reports a failed root writer with retained preimage as partial, not unattempted or full rollback", async () => {
    const { ports, user } = setup();
    ports.providers.applyClaudeQuickSetupPreview = vi.fn(
      async (): Promise<ClaudeQuickSetupOutcome> => ({
        ...applied,
        overall: "partial",
        files: [
          applied.files[0],
          { target: "claude_mcp", state: "rolledBack" },
        ],
      }),
    );
    await draft(user);
    await save(user);
    await screen.findByText("模型条目已保存，部分文件未完成");
    expect(
      screen.getByText(/\.claude.json：未完成，已保留或还原此前内容/),
    ).toBeVisible();
    expect(screen.queryByText("未能保存设置，已还原之前的状态")).toBeNull();
    expect(screen.queryByText(/\.claude.json：未写入/)).toBeNull();
  });
  it.each(["unknown", "partial", "reject"] as const)(
    "keeps Claude writes blocked when %s arrives after switching away from the applying panel",
    async (result) => {
      const { ports, user } = setup();
      let resolve!: (outcome: ClaudeQuickSetupOutcome) => void;
      let reject!: (reason: Error) => void;
      ports.providers.applyClaudeQuickSetupPreview = vi.fn(
        () =>
          new Promise<ClaudeQuickSetupOutcome>((done, fail) => {
            resolve = done;
            reject = fail;
          }),
      );
      await draft(user);
      await save(user);
      await waitFor(() =>
        expect(
          ports.providers.applyClaudeQuickSetupPreview,
        ).toHaveBeenCalledTimes(1),
      );
      await user.click(screen.getByTestId("model-target-codex"));
      await screen.findByRole("heading", { name: "Codex" });
      await act(async () => {
        if (result === "reject") reject(new Error("private late failure"));
        else
          resolve({
            ...applied,
            overall: result,
            providerState: result === "unknown" ? "unknown" : "applied",
            files: [
              {
                target: "claude_settings",
                state: result === "unknown" ? "unknown" : "applied",
              },
              { target: "claude_mcp", state: "conflict" },
            ],
          });
      });
      await user.click(screen.getByTestId("model-target-claude"));
      await screen.findByRole("heading", { name: "Claude Code" });
      expect(
        screen.getByRole("button", { name: "暂时无法确认当前设置" }),
      ).toBeDisabled();
      for (const label of ["配置名称", "服务地址", "API Key", "模型 ID"]) {
        expect(screen.getByLabelText(label)).toBeDisabled();
      }
      await user.type(screen.getByLabelText("API Key"), "blocked-fixture-key");
      expect(screen.getByLabelText("API Key")).toHaveValue("");
      await user.click(
        screen.getByRole("button", { name: "暂时无法确认当前设置" }),
      );
      expect(
        ports.providers.applyClaudeQuickSetupPreview,
      ).toHaveBeenCalledTimes(1);
      expect(ports.providers.previewClaudeQuickSetup).toHaveBeenCalledTimes(1);
      expect(ports.providers.applyQuickSetupWithResult).not.toHaveBeenCalled();
    },
  );

  it("settles an uncertain apply after the entire ModelsPage unmounts without restoring its UI", async () => {
    const { ports, user, view } = setup();
    let resolve!: (outcome: ClaudeQuickSetupOutcome) => void;
    ports.providers.applyClaudeQuickSetupPreview = vi.fn(
      () =>
        new Promise<ClaudeQuickSetupOutcome>((done) => {
          resolve = done;
        }),
    );
    await draft(user);
    await save(user);
    await waitFor(() =>
      expect(
        ports.providers.applyClaudeQuickSetupPreview,
      ).toHaveBeenCalledTimes(1),
    );
    view.unmount();
    await act(async () => {
      resolve({
        ...applied,
        overall: "unknown",
        providerState: "unknown",
        files: [
          { target: "claude_settings", state: "unknown" },
          { target: "claude_mcp", state: "unknown" },
        ],
      });
    });
    expect(screen.queryByTestId("models-page")).toBeNull();
    expect(screen.queryByRole("dialog", { name: "保存前确认" })).toBeNull();
    expect(ports.providers.applyClaudeQuickSetupPreview).toHaveBeenCalledTimes(
      1,
    );
  });
});
