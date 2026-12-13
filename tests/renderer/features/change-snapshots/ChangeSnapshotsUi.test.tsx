import { readFileSync } from "node:fs";
import path from "node:path";
import { useQueryClient } from "@tanstack/react-query";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createMemoryRouter, RouterProvider } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { executeBatchAssignmentWithSnapshot } from "@/shared/features/bulk-assignment";
import type {
  ChangeSnapshotSummary,
  UndoChangeSnapshotResult,
} from "@/shared/features/change-snapshots";
import { ChangeHistoryDialog } from "@/shared/features/change-snapshots-ui/ChangeHistoryDialog";
import { formatSnapshotActionLabel } from "@/shared/features/change-snapshots-ui/formatters";
import { UndoToastRegion } from "@/shared/features/change-snapshots-ui/UndoToastRegion";
import {
  notifyUndoableChange,
  resetUndoToastStore,
} from "@/shared/features/change-snapshots-ui/undoToastStore";
import { FeatureProvider } from "@/shared/features/provider";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { AppShell } from "@/widgets/app-shell/AppShell";
import { TopBar } from "@/widgets/app-shell/TopBar";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

const SNAPSHOT_A = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaa1";
const SNAPSHOT_B = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbb2";

function makeSnapshot(
  overrides: Partial<ChangeSnapshotSummary> = {},
): ChangeSnapshotSummary {
  return {
    snapshotId: SNAPSHOT_A,
    createdAt: "2026-12-02T01:40:00.000Z",
    actionType: "model_switch",
    summary: "切换 Codex 模型为 DeepSeek",
    apps: ["codex"],
    affectedPaths: ["~/.codex/config.toml", "~/.codex/model_catalog.json"],
    canUndo: true,
    undoneAt: null,
    ...overrides,
  };
}

function setDocumentHidden(hidden: boolean) {
  Object.defineProperty(document, "hidden", {
    configurable: true,
    get: () => hidden,
  });
  Object.defineProperty(document, "visibilityState", {
    configurable: true,
    get: () => (hidden ? "hidden" : "visible"),
  });
  document.dispatchEvent(new Event("visibilitychange"));
}

beforeEach(() => {
  invoke.mockReset();
  resetUndoToastStore();
  setDocumentHidden(false);
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.unstubAllGlobals();
  resetUndoToastStore();
  setDocumentHidden(false);
});

describe("UndoToastRegion", () => {
  it("shows toast, pauses 10s countdown on hover, focus and document.hidden, and auto-dismisses when resumed", () => {
    // Only the toast deadline is simulated. Dialog focus returns on a real animation frame.
    vi.useFakeTimers({ toFake: ["Date", "setTimeout", "clearTimeout"] });
    const ports = createBrowserFeaturePorts();

    render(
      <FeatureProvider ports={ports}>
        <UndoToastRegion />
      </FeatureProvider>,
    );

    act(() => {
      notifyUndoableChange({
        snapshotId: SNAPSHOT_A,
        summary: "切换 Codex 模型为 DeepSeek",
        apps: ["codex"],
      });
    });

    const toast = screen.getByTestId("undo-toast");
    expect(toast).toBeVisible();
    expect(toast).toHaveTextContent("已应用：切换 Codex 模型为 DeepSeek");
    expect(toast).toHaveTextContent("Codex");

    // 4 seconds pass — still visible
    act(() => {
      vi.advanceTimersByTime(4_000);
    });
    expect(screen.getByTestId("undo-toast")).toBeInTheDocument();

    // Hover pauses timer indefinitely
    fireEvent.mouseEnter(toast);
    act(() => {
      vi.advanceTimersByTime(15_000);
    });
    expect(screen.getByTestId("undo-toast")).toBeInTheDocument();

    // Unhover resumes remaining 6s; advance 3s (3s left)
    fireEvent.mouseLeave(toast);
    act(() => {
      vi.advanceTimersByTime(3_000);
    });
    expect(screen.getByTestId("undo-toast")).toBeInTheDocument();

    // Keyboard focus pauses timer
    const undoBtn = within(toast).getByRole("button", { name: "撤销" });
    fireEvent.focus(undoBtn);
    act(() => {
      vi.advanceTimersByTime(15_000);
    });
    expect(screen.getByTestId("undo-toast")).toBeInTheDocument();

    // Blur resumes remaining 3s; advance 1s (2s left)
    fireEvent.blur(undoBtn);
    act(() => {
      vi.advanceTimersByTime(1_000);
    });
    expect(screen.getByTestId("undo-toast")).toBeInTheDocument();

    // Hidden document pauses timer
    act(() => {
      setDocumentHidden(true);
    });
    act(() => {
      vi.advanceTimersByTime(15_000);
    });
    expect(screen.getByTestId("undo-toast")).toBeInTheDocument();

    // Returning visible completes remaining 2s and dismisses toast
    act(() => {
      setDocumentHidden(false);
    });
    act(() => {
      vi.advanceTimersByTime(2_100);
    });
    expect(screen.queryByTestId("undo-toast")).not.toBeInTheDocument();
  });

  it("executes one-click undo, shows confirmation, invalidates queries, and handles already_undone", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    const undoneSnapshot = makeSnapshot({
      canUndo: false,
      undoneAt: "2026-12-02T01:45:00.000Z",
    });
    const undoMock = vi
      .fn<typeof ports.changeSnapshots.undo>()
      .mockResolvedValueOnce({
        status: "undone",
        snapshot: undoneSnapshot,
        conflictPaths: [],
      })
      .mockResolvedValueOnce({
        status: "already_undone",
        snapshot: makeSnapshot({
          snapshotId: SNAPSHOT_B,
          summary: "保存 Claude Code 模型配置",
          canUndo: false,
          undoneAt: "2026-12-02T01:46:00.000Z",
        }),
        conflictPaths: [],
      });
    ports.changeSnapshots.undo = undoMock;

    let capturedInvalidate: ReturnType<typeof vi.spyOn> | null = null;
    function QuerySpy() {
      const client = useQueryClient();
      if (!capturedInvalidate) {
        capturedInvalidate = vi.spyOn(client, "invalidateQueries");
      }
      return null;
    }

    render(
      <FeatureProvider ports={ports}>
        <QuerySpy />
        <UndoToastRegion />
      </FeatureProvider>,
    );

    act(() => {
      notifyUndoableChange({
        snapshotId: SNAPSHOT_A,
        summary: "切换 Codex 模型为 DeepSeek",
        apps: ["codex"],
      });
    });

    await user.click(screen.getByRole("button", { name: "撤销" }));
    expect(undoMock).toHaveBeenCalledExactlyOnceWith(SNAPSHOT_A, false);
    expect(await screen.findByText("已撤销并恢复原配置")).toBeVisible();
    expect(capturedInvalidate).toHaveBeenCalled();

    const invalidatedKeys = (capturedInvalidate!.mock.calls as unknown[][]).map(
      (call) => (call[0] as { queryKey?: unknown[] })?.queryKey,
    );
    expect(invalidatedKeys).toContainEqual(["fyagent", "providers"]);
    expect(invalidatedKeys).toContainEqual(["fyagent", "skills"]);
    expect(invalidatedKeys).toContainEqual(["fyagent", "mcp"]);
    expect(invalidatedKeys).toContainEqual(["fyagent", "agents"]);
    expect(invalidatedKeys).toContainEqual(["fyagent", "settings"]);
    expect(invalidatedKeys).toContainEqual(["fyagent", "first-use-guide"]);

    act(() => {
      notifyUndoableChange({
        snapshotId: SNAPSHOT_B,
        summary: "保存 Claude Code 模型配置",
        apps: ["claude"],
      });
    });

    const toasts = screen.getAllByTestId("undo-toast");
    await user.click(
      within(toasts[toasts.length - 1]).getByRole("button", { name: "撤销" }),
    );
    expect(await screen.findByText("该变更已撤销")).toBeVisible();
  });

  it("opens conflict confirmation on external modification: cancel writes nothing, confirm passes expectedConflictPaths and re-confirms newly detected conflicts", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    const snapshot = makeSnapshot({
      snapshotId: SNAPSHOT_B,
      summary: "保存 Claude Code 模型配置",
      apps: ["claude"],
    });
    const undoMock = vi.fn<typeof ports.changeSnapshots.undo>(
      async (snapshotId, forceOverwriteExternal = false, expectedPaths) => {
        if (!forceOverwriteExternal) {
          return {
            status: "conflict",
            snapshot,
            conflictPaths: ["~/.claude/settings.json"],
          } satisfies UndoChangeSnapshotResult;
        }
        if (!expectedPaths?.includes("~/.claude.json")) {
          return {
            status: "conflict",
            snapshot,
            conflictPaths: ["~/.claude/settings.json", "~/.claude.json"],
          } satisfies UndoChangeSnapshotResult;
        }
        return {
          status: "undone",
          snapshot: {
            ...snapshot,
            snapshotId,
            canUndo: false,
            undoneAt: "2026-12-02T01:50:00.000Z",
          },
          conflictPaths: [],
        } satisfies UndoChangeSnapshotResult;
      },
    );
    ports.changeSnapshots.undo = undoMock;

    render(
      <FeatureProvider ports={ports}>
        <UndoToastRegion />
      </FeatureProvider>,
    );

    act(() => {
      notifyUndoableChange({
        snapshotId: SNAPSHOT_B,
        summary: "保存 Claude Code 模型配置",
        apps: ["claude"],
      });
    });

    await user.click(screen.getByRole("button", { name: "撤销" }));
    await act(async () => {
      await vi.dynamicImportSettled();
    });

    const conflictDialog = await screen.findByRole("dialog", {
      name: "检测到外部修改",
    });
    expect(
      within(conflictDialog).getByText("~/.claude/settings.json"),
    ).toBeVisible();
    expect(undoMock).toHaveBeenCalledTimes(1);
    expect(undoMock).toHaveBeenLastCalledWith(SNAPSHOT_B, false);

    // Cancel must perform zero writes
    await user.click(
      within(conflictDialog).getByRole("button", { name: "取消" }),
    );
    await waitFor(() =>
      expect(
        screen.queryByRole("dialog", { name: "检测到外部修改" }),
      ).not.toBeInTheDocument(),
    );
    expect(undoMock).toHaveBeenCalledTimes(1);

    // Retry and confirm force overwrite with initial conflict list
    await user.click(screen.getByRole("button", { name: "撤销" }));
    const reopenedDialog = await screen.findByRole("dialog", {
      name: "检测到外部修改",
    });
    await user.click(
      within(reopenedDialog).getByRole("button", { name: "仍要恢复" }),
    );

    expect(undoMock).toHaveBeenLastCalledWith(SNAPSHOT_B, true, [
      "~/.claude/settings.json",
    ]);

    // Backend detected a newly modified file during confirmation -> stay open with updated list
    expect(
      await within(reopenedDialog).findByText("~/.claude.json"),
    ).toBeVisible();
    expect(
      within(reopenedDialog).getByText(
        "确认期间检测到新的外部修改，请核对更新后的文件列表后再决定是否恢复。",
      ),
    ).toBeVisible();

    // Re-confirm with full updated conflict list
    await user.click(
      within(reopenedDialog).getByRole("button", { name: "仍要恢复" }),
    );
    expect(undoMock).toHaveBeenLastCalledWith(SNAPSHOT_B, true, [
      "~/.claude/settings.json",
      "~/.claude.json",
    ]);

    await waitFor(() =>
      expect(
        screen.queryByRole("dialog", { name: "检测到外部修改" }),
      ).not.toBeInTheDocument(),
    );
    expect(await screen.findByText("已撤销并恢复原配置")).toBeVisible();
  });

  it("serializes concurrent undo requests across stacked toasts so conflict dialog cannot be hijacked", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    let resolveFirst!: (value: UndoChangeSnapshotResult) => void;
    const firstPending = new Promise<UndoChangeSnapshotResult>((resolve) => {
      resolveFirst = resolve;
    });
    const snapshotA = makeSnapshot({
      snapshotId: SNAPSHOT_A,
      summary: "切换 Codex 模型为 DeepSeek",
    });
    const undoMock = vi.fn<typeof ports.changeSnapshots.undo>(
      (snapshotId, force = false, expectedPaths) => {
        if (snapshotId === SNAPSHOT_A && !force) {
          return firstPending;
        }
        return Promise.resolve({
          status: "undone",
          snapshot: {
            ...snapshotA,
            snapshotId,
            canUndo: false,
            undoneAt: "2026-12-02T01:55:00.000Z",
          },
          conflictPaths: expectedPaths ? [] : [],
        });
      },
    );
    ports.changeSnapshots.undo = undoMock;

    render(
      <FeatureProvider ports={ports}>
        <UndoToastRegion />
      </FeatureProvider>,
    );

    act(() => {
      notifyUndoableChange({
        snapshotId: SNAPSHOT_A,
        summary: "切换 Codex 模型为 DeepSeek",
        apps: ["codex"],
      });
      notifyUndoableChange({
        snapshotId: SNAPSHOT_B,
        summary: "保存 Claude Code 模型配置",
        apps: ["claude"],
      });
    });

    const toasts = screen.getAllByTestId("undo-toast");
    expect(toasts).toHaveLength(2);
    const firstUndoBtn = within(toasts[0]).getByRole("button", {
      name: "撤销",
    });
    const secondUndoBtn = within(toasts[1]).getByRole("button", {
      name: "撤销",
    });

    await user.click(firstUndoBtn);
    expect(undoMock).toHaveBeenCalledTimes(1);
    expect(secondUndoBtn).toBeDisabled();

    // Resolving first undo into conflict keeps second toast locked while modal is open
    await act(async () => {
      resolveFirst({
        status: "conflict",
        snapshot: snapshotA,
        conflictPaths: ["~/.codex/config.toml"],
      });
      await firstPending;
      await vi.dynamicImportSettled();
    });

    const conflictDialog = await screen.findByRole("dialog", {
      name: "检测到外部修改",
    });
    expect(secondUndoBtn).toBeDisabled();

    await user.click(
      within(conflictDialog).getByRole("button", { name: "仍要恢复" }),
    );
    expect(undoMock).toHaveBeenLastCalledWith(SNAPSHOT_A, true, [
      "~/.codex/config.toml",
    ]);
    await waitFor(() =>
      expect(
        screen.queryByRole("dialog", { name: "检测到外部修改" }),
      ).not.toBeInTheDocument(),
    );
    await waitFor(() => expect(secondUndoBtn).toBeEnabled());
  });

  it("pauses all undo toast countdowns while ChangeHistoryDialog has an open conflict modal", async () => {
    vi.useFakeTimers({ toFake: ["Date", "setTimeout", "clearTimeout"] });
    const ports = createBrowserFeaturePorts();
    const conflictSnapshot = makeSnapshot({
      snapshotId: SNAPSHOT_B,
      summary: "保存 Claude Code 模型配置",
      apps: ["claude"],
    });
    ports.changeSnapshots.list = vi.fn(async () => [conflictSnapshot]);
    ports.changeSnapshots.undo = vi.fn(async () => ({
      status: "conflict" as const,
      snapshot: conflictSnapshot,
      conflictPaths: ["~/.claude/settings.json"],
    }));

    render(
      <FeatureProvider ports={ports}>
        <ChangeHistoryDialog open onClose={vi.fn()} />
        <UndoToastRegion />
      </FeatureProvider>,
    );

    act(() => {
      notifyUndoableChange({
        snapshotId: SNAPSHOT_A,
        summary: "切换 Codex 模型为 DeepSeek",
        apps: ["codex"],
      });
    });

    // Wait for list query to populate ChangeHistoryDialog
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });

    // 5 seconds pass on toast
    act(() => {
      vi.advanceTimersByTime(5_000);
    });
    expect(screen.getByTestId("undo-toast")).toBeInTheDocument();

    // Open conflict modal from ChangeHistoryDialog
    const historyDialog = screen.getByRole("dialog", {
      name: "变更历史",
    });
    const historyUndoBtn = within(historyDialog).getByRole("button", {
      name: "撤销",
    });
    await act(async () => {
      fireEvent.click(historyUndoBtn);
      await Promise.resolve();
      await Promise.resolve();
    });

    const conflictDialog = screen.getByRole("dialog", {
      name: "检测到外部修改",
    });

    // Even after 15 seconds, the toast countdown remains paused
    act(() => {
      vi.advanceTimersByTime(15_000);
    });
    expect(screen.getByTestId("undo-toast")).toBeInTheDocument();

    // Close conflict modal -> remaining 5s resumes and dismisses toast
    await act(async () => {
      fireEvent.click(
        within(conflictDialog).getByRole("button", { name: "取消" }),
      );
      await Promise.resolve();
    });
    act(() => {
      vi.advanceTimersByTime(5_100);
    });
    expect(screen.queryByTestId("undo-toast")).not.toBeInTheDocument();
  });
});

describe("ChangeHistoryDialog and shell integration", () => {
  it("区分不能自动撤销与已撤销，筛选只保留可操作记录", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.changeSnapshots.list = vi.fn(async () => [
      makeSnapshot({ summary: "旧记录", canUndo: false }),
      makeSnapshot({ snapshotId: SNAPSHOT_B, summary: "新记录" }),
    ]);
    render(
      <FeatureProvider ports={ports}>
        <ChangeHistoryDialog open onClose={vi.fn()} />
      </FeatureProvider>,
    );
    const old = (await screen.findByText("旧记录")).closest("article")!;
    expect(old).not.toHaveTextContent("已撤销");
    expect(old).toHaveTextContent("无法自动撤销");
    expect(within(old).queryByRole("button", { name: "撤销" })).toBeNull();
    expect(screen.getByText("共 2 条记录 · 可撤销 1 条")).toBeVisible();
    await user.click(screen.getByRole("checkbox", { name: "仅看可撤销" }));
    expect(screen.queryByText("旧记录")).toBeNull();
    expect(screen.getByText("新记录")).toBeVisible();
    expect(screen.getByRole("button", { name: "撤销" })).toBeEnabled();
  });

  it("展开时只有受影响路径能显示已确认的文件变化，缺失或歧义只列路径", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    const affectedPaths = [
      "~/old",
      "~/new",
      "~/edited",
      "~/path-only",
      "~/ambiguous",
    ];
    ports.changeSnapshots.list = vi.fn(async () => [
      makeSnapshot({
        affectedPaths,
        fileChanges: [
          { path: "~/edited", kind: "updated" },
          { path: "~/outside", kind: "removed" },
          { path: "~/new", kind: "created" },
          { path: "~/old", kind: "removed" },
          { path: "~/ambiguous", kind: "created" },
          { path: "~/ambiguous", kind: "removed" },
        ],
      }),
    ]);
    render(
      <FeatureProvider ports={ports}>
        <ChangeHistoryDialog open onClose={vi.fn()} />
      </FeatureProvider>,
    );
    const expand = await screen.findByRole("button", {
      name: "查看涉及文件（5）",
    });
    expect(screen.queryByText("~/new")).toBeNull();
    await user.click(expand);
    expect(screen.queryByText("~/outside")).toBeNull();
    expect(
      affectedPaths.map((p) =>
        screen.getByText(p).closest("li")!.textContent?.trim(),
      ),
    ).toEqual([
      "删除 ~/old",
      "新增 ~/new",
      "修改 ~/edited",
      "~/path-only",
      "~/ambiguous",
    ]);
    await user.click(expand);
    expect(screen.queryByText("~/edited")).toBeNull();
  });

  it("renders timeline, expands affected paths, filters undoable items, handles undo and conflict, without offering database recovery", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    render(
      <FeatureProvider ports={ports}>
        <ChangeHistoryDialog open onClose={vi.fn()} />
      </FeatureProvider>,
    );

    const dialog = await screen.findByRole("dialog", {
      name: "变更历史",
    });
    expect(
      within(dialog).getByText(
        "当前为浏览器预览演示记录，刷新后将重置；桌面端将展示本机真实变更快照。",
      ),
    ).toBeVisible();
    const entries = await within(dialog).findAllByTestId(
      "change-snapshot-entry",
    );
    expect(entries).toHaveLength(4);

    // Reverse chronological order and badges
    expect(entries[0]).toHaveTextContent("模型切换");
    expect(entries[0]).toHaveTextContent("Codex");
    expect(entries[0]).toHaveTextContent("切换 Codex 模型为 DeepSeek");
    expect(entries[3]).toHaveTextContent("MCP 批量分配");
    expect(entries[3]).toHaveTextContent("已撤销");

    // Expand and collapse affected paths
    const pathToggle = within(entries[0]).getByRole("button", {
      name: "查看涉及文件（2）",
    });
    await user.click(pathToggle);
    expect(within(entries[0]).getByText("~/.codex/config.toml")).toBeVisible();
    expect(
      within(entries[0]).getByText("~/.codex/model_catalog.json"),
    ).toBeVisible();
    await user.click(
      within(entries[0]).getByRole("button", { name: "收起涉及文件（2）" }),
    );
    expect(
      within(entries[0]).queryByText("~/.codex/config.toml"),
    ).not.toBeInTheDocument();

    // Filter only undoable items
    const filterCheckbox = within(dialog).getByRole("checkbox", {
      name: "仅看可撤销",
    });
    await user.click(filterCheckbox);
    expect(within(dialog).getAllByTestId("change-snapshot-entry")).toHaveLength(
      3,
    );
    await user.click(filterCheckbox);
    expect(within(dialog).getAllByTestId("change-snapshot-entry")).toHaveLength(
      4,
    );

    // Undo first record directly
    await user.click(within(entries[0]).getByRole("button", { name: "撤销" }));
    expect(
      await within(dialog).findByText(
        "已撤销「切换 Codex 模型为 DeepSeek」并恢复原配置。",
      ),
    ).toBeVisible();
    await waitFor(() =>
      expect(
        within(
          within(dialog).getAllByTestId("change-snapshot-entry")[0],
        ).queryByRole("button", { name: "撤销" }),
      ).not.toBeInTheDocument(),
    );

    // Trigger simulated external conflict on second browser-preview record
    const secondEntry = within(dialog).getAllByTestId(
      "change-snapshot-entry",
    )[1];
    await user.click(within(secondEntry).getByRole("button", { name: "撤销" }));
    const conflictDialog = await screen.findByRole("dialog", {
      name: "检测到外部修改",
    });
    expect(
      within(conflictDialog).getByText("~/.claude/settings.json"),
    ).toBeVisible();
    await user.click(
      within(conflictDialog).getByRole("button", { name: "仍要恢复" }),
    );
    expect(
      await within(dialog).findByText(
        "已撤销「保存 Claude Code 模型配置」并恢复原配置。",
      ),
    ).toBeVisible();

    expect(dialog).not.toHaveTextContent(/整库|数据库|\.db/u);
  });

  it("opens ChangeHistoryDialog directly from UndoToastRegion [历史] button via TopBar", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    render(
      <FeatureProvider ports={ports}>
        <TopBar />
        <UndoToastRegion />
      </FeatureProvider>,
    );

    act(() => {
      notifyUndoableChange({
        snapshotId: SNAPSHOT_A,
        summary: "切换 Codex 模型为 DeepSeek",
        apps: ["codex"],
      });
    });

    await user.click(screen.getByRole("button", { name: "历史" }));
    await act(async () => {
      await vi.dynamicImportSettled();
    });

    const dialog = await screen.findByRole("dialog", {
      name: "变更历史",
    });
    expect(dialog).toBeVisible();
    expect(
      await within(dialog).findByText("切换 Codex 模型为 DeepSeek"),
    ).toBeVisible();
  });

  it("opens ChangeHistoryDialog from the main navigation's 系统与安全 drawer", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    const router = createMemoryRouter(
      [{ path: "/workbench", element: <AppShell /> }],
      {
        initialEntries: ["/workbench"],
      },
    );

    render(
      <FeatureProvider ports={ports}>
        <RouterProvider router={router} />
      </FeatureProvider>,
    );

    const nav = screen.getByRole("navigation", { name: "主导航" });
    const safety = within(nav).getByRole("button", { name: "系统与安全" });
    await user.click(safety);
    const drawer = await screen.findByRole("dialog", { name: "系统与安全" });
    const history = within(drawer).getByRole("button", { name: "变更历史" });
    expect(history).toBe(screen.getByTestId("change-history-trigger"));
    await user.click(history);
    await act(async () => {
      await vi.dynamicImportSettled();
    });

    const dialog = (
      await screen.findByTestId("change-history-dialog")
    ).closest<HTMLElement>('[role="dialog"]')!;
    expect(dialog).toBeVisible();
    expect(within(dialog).queryByRole("button", { name: /恢复/u })).toBeNull();
    expect(dialog).toHaveAccessibleName("变更历史");
    expect(dialog).not.toHaveTextContent(/整库|数据库|\.db/u);
    await waitFor(() =>
      expect(
        within(dialog).getByRole("button", { name: "关闭" }),
      ).toHaveFocus(),
    );
    const close = within(dialog).getByRole("button", { name: "关闭" });
    for (const modifier of ["ctrlKey", "metaKey", "shiftKey"]) {
      expect(
        fireEvent.keyDown(close, {
          key: "Tab",
          altKey: true,
          [modifier]: true,
        }),
      ).toBe(true);
    }
    expect(close).toHaveFocus();
    await user.keyboard("{Alt>}{Tab}{/Alt}");
    const filter = within(dialog).getByRole("checkbox", { name: "仅看可撤销" });
    expect(filter).toHaveFocus();
    expect(filter).not.toBeChecked();
    await user.keyboard("{Escape}");
    await waitFor(() => expect(safety).toHaveFocus());
  });

  it("formats both singular and plural skill batch assignment action types and keeps undo toasts stacked above dialogs without blocking clicks", () => {
    expect(formatSnapshotActionLabel("skill_batch_assign")).toEqual({
      label: "Skills 批量分配",
      tone: "neutral",
    });
    expect(formatSnapshotActionLabel("skills_batch_assign")).toEqual({
      label: "Skills 批量分配",
      tone: "neutral",
    });

    const css = readFileSync(
      path.resolve(
        process.cwd(),
        "src",
        "shared",
        "features",
        "change-snapshots-ui",
        "change-snapshots.css",
      ),
      "utf8",
    );
    expect(css).toMatch(
      /\.fy-undo-toast-region\s*\{[^}]*z-index:\s*320;[^}]*bottom:\s*84px;[^}]*pointer-events:\s*none;/s,
    );
    expect(css).toMatch(/\.fy-undo-toast\s*\{[^}]*pointer-events:\s*auto;/s);
  });
});

describe("ChangeSnapshots deferred port and atomic batch assignment", () => {
  it("invokes change snapshot and batch assignment Tauri commands cleanly", async () => {
    const { createTauriFeaturePorts } = await import(
      "@/shared/platform/tauri/features"
    );
    const summary = makeSnapshot();
    invoke
      .mockResolvedValueOnce([summary])
      .mockResolvedValueOnce({
        status: "undone",
        snapshot: { ...summary, canUndo: false, undoneAt: summary.createdAt },
        conflictPaths: [],
      })
      .mockResolvedValueOnce({ snapshotId: SNAPSHOT_A })
      .mockResolvedValueOnce({ snapshotId: SNAPSHOT_B });

    const ports = createTauriFeaturePorts();
    expect(await ports.changeSnapshots.list(30)).toEqual([summary]);
    expect(
      await ports.changeSnapshots.undo(SNAPSHOT_A, true, [
        "~/.codex/config.toml",
      ]),
    ).toMatchObject({
      status: "undone",
    });
    expect(
      await ports.changeSnapshots.batchToggleSkillApp({
        ids: ["skill-1"],
        target: "claude",
        enabled: true,
      }),
    ).toEqual({ snapshotId: SNAPSHOT_A });
    expect(
      await ports.changeSnapshots.batchToggleMcpApp({
        ids: ["mcp-1"],
        target: "codex",
        enabled: false,
      }),
    ).toEqual({ snapshotId: SNAPSHOT_B });

    expect(invoke.mock.calls).toEqual([
      ["list_change_snapshots", { limit: 30 }],
      [
        "undo_change_snapshot",
        {
          snapshotId: SNAPSHOT_A,
          forceOverwriteExternal: true,
          expectedConflictPaths: ["~/.codex/config.toml"],
        },
      ],
      [
        "batch_toggle_skill_app",
        { ids: ["skill-1"], target: "claude", enabled: true },
      ],
      [
        "batch_toggle_mcp_app",
        { ids: ["mcp-1"], target: "codex", enabled: false },
      ],
    ]);
  });

  it("executes atomic batch assignment once and returns snapshotId after readback confirmation", async () => {
    let live = [
      {
        id: "skill-1",
        name: "Skill 1",
        identity: "id-1",
        apps: { claude: false },
      },
      {
        id: "skill-2",
        name: "Skill 2",
        identity: "id-2",
        apps: { claude: true },
      },
    ];
    const mutateBatch = vi.fn(async () => {
      live = live.map((item) => ({
        ...item,
        apps: { ...item.apps, claude: true },
      }));
      return { snapshotId: SNAPSHOT_A };
    });

    const outcome = await executeBatchAssignmentWithSnapshot(
      {
        target: "claude",
        enabled: true,
        items: structuredClone(live),
      },
      async () => structuredClone(live),
      mutateBatch,
    );

    expect(mutateBatch).toHaveBeenCalledExactlyOnceWith({
      ids: ["skill-1"],
      target: "claude",
      enabled: true,
    });
    expect(outcome.snapshotId).toBe(SNAPSHOT_A);
    expect(outcome.changedCount).toBe(1);
    expect(outcome.results).toEqual([
      { id: "skill-1", name: "Skill 1", target: "claude", status: "confirmed" },
      { id: "skill-2", name: "Skill 2", target: "claude", status: "unchanged" },
    ]);
  });
});

it("cleans legacy records only after a local preview and a separate confirmation", async () => {
  const user = userEvent.setup();
  const ports = createBrowserFeaturePorts();
  const preview = {
    previewId: SNAPSHOT_A,
    legacySnapshots: 3,
    affectedFiles: 4,
    bytes: 1024,
    pendingCleanup: false,
  };
  ports.changeSnapshots.previewLegacyCleanup = vi.fn(async () => preview);
  const confirm = vi.fn(async () => ({
    status: "stale" as const,
    removedSnapshots: 0,
    removedFiles: 0,
  }));
  ports.changeSnapshots.confirmLegacyCleanup = confirm;
  const { LegacyCleanup } = await import(
    "@/shared/features/change-snapshots-ui/LegacyCleanup"
  );
  render(
    <FeatureProvider ports={ports}>
      <LegacyCleanup onChange={vi.fn()} disabled={false} />
    </FeatureProvider>,
  );
  expect(confirm).not.toHaveBeenCalled();
  await user.click(screen.getByRole("button", { name: "检查旧版记录" }));
  expect(await screen.findByText(/3 条旧版记录/u)).toBeVisible();
  await user.click(screen.getByRole("button", { name: "取消" }));
  expect(confirm).not.toHaveBeenCalled();
  await user.click(screen.getByRole("button", { name: "检查旧版记录" }));
  await user.click(await screen.findByRole("button", { name: "确认清理" }));
  expect(confirm).toHaveBeenCalledExactlyOnceWith(SNAPSHOT_A);
  expect(await screen.findByText(/请重新检查/u)).toBeVisible();
  expect(screen.queryByRole("button", { name: "确认清理" })).toBeNull();
});

it.each([false, true])(
  "键盘检查旧版记录，默认可取消且完成后回到入口（断点续清 %s）",
  async (pendingCleanup) => {
    // jsdom 25 lacks the pointer events generated by Motion on Enter.
    vi.stubGlobal("PointerEvent", MouseEvent);
    vi.stubGlobal("isTauri", true);
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.changeSnapshots.list = vi.fn(async () => []);
    const preview = vi.fn(async () => ({
      previewId: SNAPSHOT_A,
      legacySnapshots: pendingCleanup ? 0 : 2,
      affectedFiles: 4,
      bytes: 1024,
      pendingCleanup,
    }));
    let finish!: () => void;
    const pending = new Promise<void>((resolve) => {
      finish = resolve;
    });
    const confirm = vi.fn(async () => {
      await pending;
      return {
        status: "cleaned" as const,
        removedSnapshots: 2,
        removedFiles: 4,
      };
    });
    ports.changeSnapshots.previewLegacyCleanup = preview;
    ports.changeSnapshots.confirmLegacyCleanup = confirm;
    render(
      <FeatureProvider ports={ports}>
        <ChangeHistoryDialog open onClose={vi.fn()} />
      </FeatureProvider>,
    );
    const close = screen.getByRole("button", { name: "关闭" });
    await waitFor(() => expect(close).toHaveFocus());
    await user.tab({ shift: true });
    const check = () => screen.getByRole("button", { name: "检查旧版记录" });
    const area = screen.getByRole("region", { name: "本机旧版记录" });
    const reveal = vi.fn();
    area.scrollIntoView = reveal;
    expect(check()).toHaveFocus();
    await user.keyboard("{Enter}");
    const cancel = await screen.findByRole("button", { name: "取消" });
    expect(cancel).toHaveFocus();
    expect(reveal).toHaveBeenCalledWith({ block: "nearest" });
    expect(screen.getByText(/已自行导出/u)).toHaveTextContent(/无法清理/u);
    expect(screen.getByText(/无法再用/u)).toBeVisible();
    expect(confirm).not.toHaveBeenCalled();
    await user.keyboard("{Enter}");
    expect(check()).toHaveFocus();
    expect(confirm).not.toHaveBeenCalled();
    expect(ports.changeSnapshots.list).toHaveBeenCalledOnce();
    await user.keyboard("{Enter}");
    expect(await screen.findByRole("button", { name: "取消" })).toHaveFocus();
    await user.tab();
    const action = screen.getByRole("button", {
      name: pendingCleanup ? "继续清理" : "确认清理",
    });
    expect(action).toHaveFocus();
    expect(action).toHaveClass("fy-control-button-danger");
    expect(confirm).not.toHaveBeenCalled();
    reveal.mockClear();
    await user.keyboard(" ");
    expect(screen.getByRole("button", { name: "处理中…" })).toBeDisabled();
    await act(async () => finish());
    expect(await screen.findByRole("status")).toHaveTextContent(
      "本机已清理 2 条旧版记录",
    );
    expect(check()).toHaveFocus();
    expect(reveal).toHaveBeenCalledWith({ block: "nearest" });
    expect(confirm).toHaveBeenCalledExactlyOnceWith(SNAPSHOT_A);
    expect(ports.changeSnapshots.list).toHaveBeenCalledTimes(2);
    expect(preview).toHaveBeenCalledTimes(2);
  },
);

it("旧版记录预览迟到时不抢回用户已移走的焦点", async () => {
  vi.stubGlobal("PointerEvent", MouseEvent);
  vi.stubGlobal("isTauri", true);
  const user = userEvent.setup();
  const ports = createBrowserFeaturePorts();
  ports.changeSnapshots.list = vi.fn(async () => []);
  let finish!: () => void;
  const pending = new Promise<void>((resolve) => {
    finish = resolve;
  });
  ports.changeSnapshots.previewLegacyCleanup = vi.fn(async () => {
    await pending;
    return {
      previewId: SNAPSHOT_A,
      legacySnapshots: 1,
      affectedFiles: 1,
      bytes: 512,
      pendingCleanup: false,
    };
  });
  render(
    <FeatureProvider ports={ports}>
      <ChangeHistoryDialog open onClose={vi.fn()} />
    </FeatureProvider>,
  );
  const close = screen.getByRole("button", { name: "关闭" });
  await waitFor(() => expect(close).toHaveFocus());
  await user.tab({ shift: true });
  await user.keyboard("{Enter}");
  expect(screen.getByRole("button", { name: "处理中…" })).toBeDisabled();
  close.focus();
  await act(async () => finish());
  expect(await screen.findByRole("button", { name: "取消" })).toBeVisible();
  expect(close).toHaveFocus();
});

it("rejects bad tickets and discards untrusted cleanup responses", async () => {
  const { createTauriFeaturePorts } = await import(
    "@/shared/platform/tauri/features"
  );
  const port = createTauriFeaturePorts().changeSnapshots;
  await expect(port.confirmLegacyCleanup("../other")).rejects.toThrow();
  expect(invoke).not.toHaveBeenCalled();
  invoke.mockResolvedValueOnce({
    previewId: SNAPSHOT_A,
    legacySnapshots: -1,
    affectedFiles: 4,
    bytes: 1,
    pendingCleanup: false,
  });
  await expect(port.previewLegacyCleanup()).rejects.toThrow();
  invoke.mockResolvedValueOnce({
    status: "ok",
    removedSnapshots: 1,
    removedFiles: 1,
  });
  await expect(port.confirmLegacyCleanup(SNAPSHOT_A)).rejects.toThrow();
  expect(invoke).toHaveBeenLastCalledWith("confirm_legacy_snapshot_cleanup", {
    previewId: SNAPSHOT_A,
  });
});

describe("撤销确认只对应用户看到的那次外部修改", () => {
  const reviewX = "cccccccc-cccc-4ccc-8ccc-ccccccccccc1";
  const reviewY = "cccccccc-cccc-4ccc-8ccc-ccccccccccc2";
  const paths = ["~/.claude/skills/fixture/SKILL.md"];
  const snapshot = makeSnapshot({
    apps: ["claude"],
    actionType: "skills_batch_assign",
    summary: "分配 Skill",
    affectedPaths: paths,
  });
  const conflict = (conflictReviewId: string) => ({
    status: "conflict",
    snapshot,
    conflictPaths: paths,
    conflictReviewId,
  });
  const restored = {
    status: "undone",
    snapshot: { ...snapshot, canUndo: false, undoneAt: snapshot.createdAt },
    conflictPaths: [],
  };

  it.each(["变更历史", "撤销通知"])(
    "%s 在同一文件被再次修改、回复丢失后仍只确认旧提示，收到新提示后才切换",
    async (entry) => {
      const { createTauriFeaturePorts } = await import(
        "@/shared/platform/tauri/features"
      );
      const ports = createBrowserFeaturePorts();
      ports.changeSnapshots.list = vi.fn(async () => [snapshot]);
      const undo = vi.fn(createTauriFeaturePorts().changeSnapshots.undo);
      ports.changeSnapshots.undo = undo;
      invoke
        .mockResolvedValueOnce(conflict(reviewX))
        .mockRejectedValueOnce(new Error("LOST-REPLY-Y"))
        .mockResolvedValueOnce(conflict(reviewY))
        .mockResolvedValueOnce(restored);
      const user = userEvent.setup();
      render(
        <FeatureProvider ports={ports}>
          {entry === "变更历史" ? (
            <ChangeHistoryDialog open onClose={vi.fn()} />
          ) : (
            <UndoToastRegion />
          )}
        </FeatureProvider>,
      );
      if (entry === "撤销通知") {
        act(() => {
          notifyUndoableChange({
            snapshotId: SNAPSHOT_A,
            summary: snapshot.summary,
            apps: snapshot.apps,
          });
        });
      }
      await user.click(await screen.findByRole("button", { name: "撤销" }));
      await act(async () => {
        await vi.dynamicImportSettled();
      });
      const modal = within(
        await screen.findByRole("dialog", { name: "检测到外部修改" }),
      );
      const confirm = () =>
        user.click(modal.getByRole("button", { name: "仍要恢复" }));
      expect(modal.getByText(paths[0])).toBeVisible();
      await confirm();
      expect(await modal.findByRole("alert")).toBeVisible();
      expect(document.body).not.toHaveTextContent("LOST-REPLY-Y");
      expect(invoke).toHaveBeenCalledTimes(2);
      await confirm();
      expect(
        await modal.findByText(/确认期间检测到新的外部修改/),
      ).toBeVisible();
      expect(modal.getByText(paths[0])).toBeVisible();
      expect(document.body).not.toHaveTextContent(reviewY);
      await confirm();
      await waitFor(() =>
        expect(
          screen.queryByRole("dialog", { name: "检测到外部修改" }),
        ).toBeNull(),
      );
      expect(undo.mock.calls).toEqual([
        [SNAPSHOT_A, false],
        [SNAPSHOT_A, true, paths, reviewX],
        [SNAPSHOT_A, true, paths, reviewX],
        [SNAPSHOT_A, true, paths, reviewY],
      ]);
      expect(invoke.mock.calls.slice(1)).toEqual(
        [reviewX, reviewX, reviewY].map((expectedConflictReviewId) => [
          "undo_change_snapshot",
          {
            snapshotId: SNAPSHOT_A,
            forceOverwriteExternal: true,
            expectedConflictPaths: paths,
            expectedConflictReviewId,
          },
        ]),
      );
    },
  );

  it("拒绝伪造编号、错误快照和已带编号后缺失编号的冲突回复", async () => {
    const { createTauriFeaturePorts } = await import(
      "@/shared/platform/tauri/features"
    );
    const { undo } = createTauriFeaturePorts().changeSnapshots;
    await expect(
      undo(SNAPSHOT_A, true, paths, "../not-a-review"),
    ).rejects.toThrow();
    await expect(undo(SNAPSHOT_A, false, paths, reviewX)).rejects.toThrow();
    await expect(undo(SNAPSHOT_A, true, undefined, reviewX)).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
    for (const response of [
      conflict("bad"),
      { ...restored, conflictReviewId: reviewX },
      {
        ...conflict(reviewX),
        snapshot: { ...snapshot, snapshotId: SNAPSHOT_B },
      },
      { status: "conflict", snapshot, conflictPaths: paths },
    ]) {
      invoke.mockResolvedValueOnce(response);
      await expect(undo(SNAPSHOT_A, true, paths, reviewX)).rejects.toThrow();
    }
    expect(invoke).toHaveBeenCalledTimes(4);
  });

  it("浏览器演示的旧编号不能恢复同一路径的下一次冲突", async () => {
    const port = createBrowserFeaturePorts().changeSnapshots;
    const id = (await port.list())[1].snapshotId;
    const first = await port.undo(id, false);
    expect(first.conflictReviewId).toEqual(expect.any(String));
    const next = await port.undo(id, false);
    expect(next.conflictReviewId).not.toBe(first.conflictReviewId);
    const stale = await port.undo(
      id,
      true,
      first.conflictPaths,
      first.conflictReviewId,
    );
    expect(stale.status).toBe("conflict");
    expect(
      (await port.undo(id, true, stale.conflictPaths, stale.conflictReviewId))
        .status,
    ).toBe("undone");
  });
});
