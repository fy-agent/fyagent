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
import {
  formatSnapshotActionLabel,
  resolveSnapshotDomain,
  resolveSnapshotStatus,
} from "@/shared/features/change-snapshots-ui/formatters";
import { UndoToastRegion } from "@/shared/features/change-snapshots-ui/UndoToastRegion";
import {
  notifyUndoableChange,
  resetUndoToastStore,
} from "@/shared/features/change-snapshots-ui/undoToastStore";
import { FeatureProvider, useFeatures } from "@/shared/features/provider";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { Dialog, getBlockingModalOpenSnapshot } from "@/shared/ui/Dialog";
import { PopoverPrimitive } from "@/shared/ui/vendor";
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
    expect(invalidatedKeys).toContainEqual(["fyagent", "config-pack"]);
    expect(invalidatedKeys).toContainEqual(["fyagent", "usage-quota"]);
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

  it("pauses all undo toast countdowns while ChangeHistoryDialog and its nested conflict modal remain open", async () => {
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

    const { rerender } = render(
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

    // While ChangeHistoryDialog is open, toast is paused & hidden from modal overlay
    act(() => {
      vi.advanceTimersByTime(5_000);
    });
    expect(screen.getByTestId("undo-toast")).toBeInTheDocument();
    expect(screen.getByTestId("undo-toast-region")).toHaveAttribute(
      "data-modal-blocked",
      "true",
    );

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

    // Closing only the inner conflict modal keeps Undo Toast paused while ChangeHistoryDialog is still open
    await act(async () => {
      fireEvent.click(
        within(conflictDialog).getByRole("button", { name: "取消" }),
      );
      await Promise.resolve();
      await Promise.resolve();
    });
    act(() => {
      vi.advanceTimersByTime(15_000);
    });
    expect(screen.getByTestId("undo-toast")).toBeInTheDocument();
    expect(screen.getByTestId("undo-toast-region")).toHaveAttribute(
      "data-modal-blocked",
      "true",
    );

    // Closing ChangeHistoryDialog too resumes the full 10s countdown and dismisses cleanly
    await act(async () => {
      rerender(
        <FeatureProvider ports={ports}>
          <ChangeHistoryDialog open={false} onClose={vi.fn()} />
          <UndoToastRegion />
        </FeatureProvider>,
      );
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(screen.getByTestId("undo-toast-region")).not.toHaveAttribute(
      "data-modal-blocked",
    );
    act(() => {
      vi.advanceTimersByTime(9_900);
    });
    expect(screen.getByTestId("undo-toast")).toBeInTheDocument();
    act(() => {
      vi.advanceTimersByTime(200);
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
    expect(old).toHaveTextContent("不可撤销");
    expect(within(old).queryByRole("button", { name: "撤销" })).toBeNull();
    expect(screen.getByText("共 2 条记录 · 可撤销 1 条")).toBeVisible();
    await user.click(screen.getByRole("checkbox", { name: "仅看可撤销" }));
    expect(screen.queryByText("旧记录")).toBeNull();
    expect(screen.getByText("新记录")).toBeVisible();
    expect(screen.getByRole("button", { name: "撤销" })).toBeEnabled();
  });

  it("支持按领域与状态筛选并诚实区分 7 类快照状态徽章", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    const id = (suffix: string) =>
      `cccccccc-cccc-4ccc-8ccc-${suffix.padStart(12, "0")}`;
    const snapshots: ChangeSnapshotSummary[] = [
      makeSnapshot({
        snapshotId: id("1"),
        createdAt: "2026-12-02T07:00:00.000Z",
        actionType: "mcp.upsert",
        summary: "添加 MCP 服务",
        apps: ["claude"],
        canUndo: true,
        undoneAt: null,
      }),
      makeSnapshot({
        snapshotId: id("2"),
        createdAt: "2026-12-02T06:00:00.000Z",
        actionType: "prompt.enable",
        summary: "启用提示词",
        apps: ["codex"],
        canUndo: false,
        undoneAt: "2026-12-02T06:10:00.000Z",
      }),
      makeSnapshot({
        snapshotId: id("3"),
        createdAt: "2026-12-02T05:00:00.000Z",
        actionType: "prompt.upsert",
        summary: "保存提示词中途中断",
        apps: ["claude"],
        interrupted: true,
        canUndo: false,
        undoneAt: null,
      }),
      makeSnapshot({
        snapshotId: id("4"),
        createdAt: "2026-12-02T04:00:00.000Z",
        actionType: "mcp.delete",
        summary: "操作中断，结果未知。已保留核对时的配置。",
        apps: ["codex"],
        canUndo: false,
        undoneAt: null,
      }),
      makeSnapshot({
        snapshotId: id("5"),
        createdAt: "2026-12-02T03:00:00.000Z",
        actionType: "skill_batch_assign",
        summary: "操作中断，已保留恢复资料：批量分配 Skill",
        apps: ["claude"],
        canUndo: false,
        undoneAt: null,
      }),
      makeSnapshot({
        snapshotId: id("6"),
        createdAt: "2026-12-02T02:00:00.000Z",
        actionType: "model_save",
        summary: "旧版变更已隔离，不能直接撤销",
        apps: ["codex"],
        affectedPaths: [],
        canUndo: false,
        undoneAt: null,
      }),
      makeSnapshot({
        snapshotId: id("7"),
        createdAt: "2026-12-02T01:00:00.000Z",
        actionType: "custom_other",
        summary: "历史配置变更",
        apps: ["codex"],
        canUndo: false,
        undoneAt: null,
      }),
    ];
    ports.changeSnapshots.list = vi.fn(async () => snapshots);

    render(
      <FeatureProvider ports={ports}>
        <ChangeHistoryDialog open onClose={vi.fn()} />
      </FeatureProvider>,
    );

    const dialog = await screen.findByRole("dialog", { name: "变更历史" });
    const entries = await within(dialog).findAllByTestId(
      "change-snapshot-entry",
    );
    expect(entries).toHaveLength(7);

    // Distinct honest status badges mapped strictly from real snapshot fields
    expect(entries[0]).toHaveAttribute("data-snapshot-status", "undoable");
    expect(within(entries[0]).getByText("MCP 保存")).toBeVisible();
    expect(within(entries[0]).getByText("可撤销")).toBeVisible();

    expect(entries[1]).toHaveAttribute("data-snapshot-status", "undone");
    expect(within(entries[1]).getByText("提示词启用")).toBeVisible();
    expect(within(entries[1]).getByText("已撤销")).toBeVisible();

    expect(entries[2]).toHaveAttribute(
      "data-snapshot-status",
      "pending_review",
    );
    expect(within(entries[2]).getByText("提示词保存")).toBeVisible();
    expect(within(entries[2]).getByText("待核对")).toBeVisible();
    expect(
      within(entries[2]).getByRole("button", { name: "核对中断操作" }),
    ).toBeVisible();

    expect(entries[3]).toHaveAttribute("data-snapshot-status", "unknown");
    expect(within(entries[3]).getByText("MCP 删除")).toBeVisible();
    expect(within(entries[3]).getByText("结果未知")).toBeVisible();

    expect(entries[4]).toHaveAttribute(
      "data-snapshot-status",
      "interrupted_unrecovered",
    );
    expect(within(entries[4]).getByText("中断未恢复")).toBeVisible();

    expect(entries[5]).toHaveAttribute(
      "data-snapshot-status",
      "legacy_quarantined",
    );
    expect(within(entries[5]).getByText("旧版已隔离")).toBeVisible();

    expect(entries[6]).toHaveAttribute("data-snapshot-status", "not_undoable");
    expect(within(entries[6]).getByText("不可撤销")).toBeVisible();

    // Domain filter: MCP -> 2 entries
    const domainSelect = within(dialog).getByRole("combobox", {
      name: "按领域筛选",
    });
    const statusSelect = within(dialog).getByRole("combobox", {
      name: "按状态筛选",
    });
    const onlyUndoableCheckbox = within(dialog).getByRole("checkbox", {
      name: "仅看可撤销",
    });

    await user.selectOptions(domainSelect, "mcp");
    expect(within(dialog).getAllByTestId("change-snapshot-entry")).toHaveLength(
      2,
    );
    expect(within(dialog).getByText("添加 MCP 服务")).toBeVisible();
    expect(
      within(dialog).getByText("操作中断，结果未知。已保留核对时的配置。"),
    ).toBeVisible();

    // Combine domain + status filter: MCP + 结果未知 -> 1 entry
    await user.selectOptions(statusSelect, "unknown");
    expect(within(dialog).getAllByTestId("change-snapshot-entry")).toHaveLength(
      1,
    );
    expect(
      within(dialog).getByText("操作中断，结果未知。已保留核对时的配置。"),
    ).toBeVisible();
    expect(onlyUndoableCheckbox).not.toBeChecked();

    // Status filter syncs with 仅看可撤销 checkbox
    await user.selectOptions(statusSelect, "undoable");
    expect(onlyUndoableCheckbox).toBeChecked();
    expect(within(dialog).getAllByTestId("change-snapshot-entry")).toHaveLength(
      1,
    );
    expect(within(dialog).getByText("添加 MCP 服务")).toBeVisible();

    // Empty combination shows reset filter CTA
    await user.selectOptions(domainSelect, "prompts");
    expect(
      within(dialog).getByText("当前筛选条件下没有匹配记录"),
    ).toBeVisible();
    await user.click(within(dialog).getByRole("button", { name: "重置筛选" }));
    expect(within(dialog).getAllByTestId("change-snapshot-entry")).toHaveLength(
      7,
    );
    expect(onlyUndoableCheckbox).not.toBeChecked();

    // Formatter pure mapping check
    expect(formatSnapshotActionLabel("prompt.delete")).toEqual({
      label: "提示词删除",
      tone: "neutral",
    });
    expect(resolveSnapshotDomain("prompt.upsert")).toBe("prompts");
    expect(resolveSnapshotDomain("mcp.delete")).toBe("mcp");
    expect(resolveSnapshotDomain("model_switch")).toBe("models");
    expect(resolveSnapshotDomain("skill_batch_assign")).toBe("skills");
    expect(resolveSnapshotDomain("unknown_action")).toBe("other");
    expect(
      resolveSnapshotStatus(
        makeSnapshot({ interrupted: true, canUndo: true, undoneAt: null }),
      ).key,
    ).toBe("unknown");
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
    await act(async () => {
      await vi.dynamicImportSettled();
    });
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

describe("Issue #494 Undo Toast modal pause, MIN_RESUME_MS floor, stack coordination & history lifecycle", () => {
  it("reserves full 800ms interactive open window on resume after pausing via document.hidden during final 180ms leaving window", async () => {
    vi.useFakeTimers({ toFake: ["Date", "setTimeout", "clearTimeout"] });
    const ports = createBrowserFeaturePorts();
    const undoMock = vi.fn(async () => ({
      status: "undone" as const,
      snapshot: makeSnapshot({
        snapshotId: SNAPSHOT_A,
        undoneAt: "2026-12-02T01:41:00.000Z",
        canUndo: false,
      }),
      conflictPaths: [],
    }));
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
        durationMs: 1_000,
      });
    });

    const toast = screen.getByTestId("undo-toast");
    expect(toast).toHaveAttribute("data-state", "open");

    // Advance 900ms (inside final 180ms exit window -> leaving state, pointer-events: none)
    act(() => {
      vi.advanceTimersByTime(900);
    });
    expect(screen.getByTestId("undo-toast")).toHaveAttribute(
      "data-state",
      "leaving",
    );

    // Pause via reachable document.hidden trigger (not hovering a pointer-disabled element)
    act(() => {
      setDocumentHidden(true);
    });
    expect(screen.getByTestId("undo-toast")).toHaveAttribute(
      "data-state",
      "open",
    );
    act(() => {
      vi.advanceTimersByTime(5_000);
    });
    expect(screen.getByTestId("undo-toast")).toHaveAttribute(
      "data-state",
      "open",
    );

    // Resume: must stay interactive ("open") for the full 800ms BEFORE entering 180ms leaving fade
    act(() => {
      setDocumentHidden(false);
    });
    expect(screen.getByTestId("undo-toast")).toHaveAttribute(
      "data-state",
      "open",
    );

    act(() => {
      vi.advanceTimersByTime(790);
    });
    expect(screen.getByTestId("undo-toast")).toHaveAttribute(
      "data-state",
      "open",
    );
    const undoBtn = within(screen.getByTestId("undo-toast")).getByRole(
      "button",
      { name: "撤销" },
    );
    expect(undoBtn).toBeEnabled();

    // Advance past 800ms -> enters 180ms leaving phase; still mounted until 980ms
    act(() => {
      vi.advanceTimersByTime(20); // 810ms elapsed
    });
    expect(screen.getByTestId("undo-toast")).toHaveAttribute(
      "data-state",
      "leaving",
    );

    act(() => {
      vi.advanceTimersByTime(180); // 990ms elapsed -> dismissed
    });
    expect(screen.queryByTestId("undo-toast")).toBeNull();

    // Second toast: hover while still open near the end, resume, and verify Undo is clickable at +790ms
    act(() => {
      notifyUndoableChange({
        snapshotId: SNAPSHOT_A,
        summary: "切换 Codex 模型为 DeepSeek",
        apps: ["codex"],
        durationMs: 1_000,
      });
    });
    act(() => {
      vi.advanceTimersByTime(750);
    });
    const secondToast = screen.getByTestId("undo-toast");
    expect(secondToast).toHaveAttribute("data-state", "open");
    fireEvent.mouseEnter(secondToast);
    act(() => {
      vi.advanceTimersByTime(2_000);
    });
    fireEvent.mouseLeave(secondToast);
    act(() => {
      vi.advanceTimersByTime(790);
    });
    expect(screen.getByTestId("undo-toast")).toHaveAttribute(
      "data-state",
      "open",
    );
    await act(async () => {
      fireEvent.click(
        within(screen.getByTestId("undo-toast")).getByRole("button", {
          name: "撤销",
        }),
      );
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(undoMock).toHaveBeenCalledWith(SNAPSHOT_A, false);
  });

  it("pauses and hides Undo Toast across nested modals, ChangeHistoryDialog, and full Dialog exit unmount while keeping ordinary notify() toasts visible above modals", async () => {
    vi.useFakeTimers({ toFake: ["Date", "setTimeout", "clearTimeout"] });
    const ports = createBrowserFeaturePorts();

    function NotifyHarness({
      modalAOpen,
      modalBOpen,
      historyOpen,
    }: {
      modalAOpen: boolean;
      modalBOpen: boolean;
      historyOpen: boolean;
    }) {
      const { notify } = useFeatures();
      return (
        <>
          <button
            type="button"
            onClick={() => {
              notify({ tone: "info", title: "通知 1" });
              notify({ tone: "info", title: "通知 2" });
            }}
          >
            发送通知
          </button>
          <Dialog
            open={modalAOpen}
            originRef={undefined}
            onOpenChange={vi.fn()}
            title="Skills 批量分配"
          >
            <p>逐项分配结果</p>
          </Dialog>
          <Dialog
            open={modalBOpen}
            originRef={undefined}
            onOpenChange={vi.fn()}
            title="二次确认"
          >
            <p>确认细节</p>
          </Dialog>
          <ChangeHistoryDialog open={historyOpen} onClose={vi.fn()} />
          <UndoToastRegion />
        </>
      );
    }

    const { rerender, unmount } = render(
      <FeatureProvider ports={ports}>
        <NotifyHarness modalAOpen modalBOpen={false} historyOpen={false} />
      </FeatureProvider>,
    );

    const dialogA = screen.getByRole("dialog", {
      name: "Skills 批量分配",
    });

    act(() => {
      notifyUndoableChange({
        snapshotId: SNAPSHOT_A,
        summary: "批量更新 3 项 Skill 分配",
        apps: ["claude"],
      });
    });

    // Both UndoToastRegion and blocking modal snapshot reflect pause/suppression
    expect(getBlockingModalOpenSnapshot()).toBe(true);
    expect(screen.getByTestId("undo-toast-region")).toHaveAttribute(
      "data-modal-blocked",
      "true",
    );

    // Open nested Modal B on top of Modal A (blocking modal count 1 -> 2)
    await act(async () => {
      rerender(
        <FeatureProvider ports={ports}>
          <NotifyHarness modalAOpen modalBOpen historyOpen={false} />
        </FeatureProvider>,
      );
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(
      screen.getByRole("dialog", { name: "二次确认" }),
    ).toBeInTheDocument();

    // 15 seconds pass while nested modals A + B are open -> toast must NOT expire
    act(() => {
      vi.advanceTimersByTime(15_000);
    });
    expect(screen.getByTestId("undo-toast")).toBeInTheDocument();

    // Close Modal B only (count 2 -> 1) -> Modal A is still open, so Undo Toast MUST remain paused
    await act(async () => {
      rerender(
        <FeatureProvider ports={ports}>
          <NotifyHarness modalAOpen modalBOpen={false} historyOpen={false} />
        </FeatureProvider>,
      );
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(getBlockingModalOpenSnapshot()).toBe(true);
    expect(screen.getByTestId("undo-toast-region")).toHaveAttribute(
      "data-modal-blocked",
      "true",
    );
    act(() => {
      vi.advanceTimersByTime(15_000);
    });
    expect(screen.getByTestId("undo-toast")).toBeInTheDocument();

    // Close Modal A -> verify blocking presence stays true throughout data-motion-phase="exit"
    // until DialogLayer actually unmounts!
    let blockedDuringExit: boolean | null = null;
    const observer = new MutationObserver(() => {
      if (dialogA.dataset.motionPhase === "exit") {
        blockedDuringExit = getBlockingModalOpenSnapshot();
      }
    });
    observer.observe(dialogA, { attributes: true });
    await act(async () => {
      rerender(
        <FeatureProvider ports={ports}>
          <NotifyHarness
            modalAOpen={false}
            modalBOpen={false}
            historyOpen={false}
          />
        </FeatureProvider>,
      );
      await Promise.resolve();
      await Promise.resolve();
    });
    observer.disconnect();
    expect(blockedDuringExit).toBe(true);
    expect(getBlockingModalOpenSnapshot()).toBe(false);
    expect(screen.getByTestId("undo-toast-region")).not.toHaveAttribute(
      "data-modal-blocked",
    );

    // Opening ChangeHistoryDialog also pauses & hides the Undo Toast (no exemption)
    await act(async () => {
      rerender(
        <FeatureProvider ports={ports}>
          <NotifyHarness modalAOpen={false} modalBOpen={false} historyOpen />
        </FeatureProvider>,
      );
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(
      screen.getByRole("dialog", { name: "变更历史" }),
    ).toBeInTheDocument();
    expect(getBlockingModalOpenSnapshot()).toBe(true);
    expect(screen.getByTestId("undo-toast-region")).toHaveAttribute(
      "data-modal-blocked",
      "true",
    );
    act(() => {
      vi.advanceTimersByTime(15_000);
    });
    expect(screen.getByTestId("undo-toast")).toBeInTheDocument();

    // Ordinary notify() toasts share .fy-toast-stack (z-index: 320, NEVER lowered below modal overlay)
    fireEvent.click(screen.getByText("发送通知", { selector: "button" }));
    const stack = screen.getByTestId("toast-stack");
    expect(stack.querySelectorAll(".fy-toast")).toHaveLength(2);
    expect(document.querySelectorAll(".fy-toast-host")).toHaveLength(1);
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
    expect(css).not.toMatch(/\.fy-toast-stack[^}]*z-index:\s*190/);
    expect(css).toMatch(/\.fy-toast-stack\s*\{[^}]*z-index:\s*320;/s);

    // Close ChangeHistoryDialog -> full 10s countdown runs and expires cleanly
    await act(async () => {
      rerender(
        <FeatureProvider ports={ports}>
          <NotifyHarness
            modalAOpen={false}
            modalBOpen={false}
            historyOpen={false}
          />
        </FeatureProvider>,
      );
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(getBlockingModalOpenSnapshot()).toBe(false);
    act(() => {
      vi.advanceTimersByTime(9_500);
    });
    expect(screen.getByTestId("undo-toast")).toBeInTheDocument();
    act(() => {
      vi.advanceTimersByTime(600);
    });
    expect(screen.queryByTestId("undo-toast")).toBeNull();

    act(() => {
      unmount();
    });
  });

  it("does not re-render unrelated useFeatures() consumers when notify() fires or auto-dismisses", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const ports = createBrowserFeaturePorts();
    let consumerRenders = 0;

    function UnrelatedConsumer() {
      useFeatures();
      consumerRenders += 1;
      return <span data-testid="unrelated-consumer">ok</span>;
    }

    function Notifier() {
      const { notify } = useFeatures();
      return (
        <button
          type="button"
          onClick={() => notify({ tone: "info", title: "独立通知" })}
        >
          触发普通通知
        </button>
      );
    }

    render(
      <FeatureProvider ports={ports}>
        <UnrelatedConsumer />
        <Notifier />
        <UndoToastRegion />
      </FeatureProvider>,
    );

    const baselineRenders = consumerRenders;
    fireEvent.click(screen.getByRole("button", { name: "触发普通通知" }));
    expect(screen.getByText("独立通知")).toBeInTheDocument();
    expect(consumerRenders).toBe(baselineRenders);

    await act(async () => {
      await vi.advanceTimersByTimeAsync(5_000);
    });
    await waitFor(() => {
      expect(screen.queryByText("独立通知")).toBeNull();
    });
    expect(consumerRenders).toBe(baselineRenders);
  });

  it("resets hovered and focused latches when externally paused by a blocking Dialog so closing the modal resumes auto-dismiss", async () => {
    vi.useFakeTimers({ toFake: ["Date", "setTimeout", "clearTimeout"] });
    const ports = createBrowserFeaturePorts();

    const { rerender } = render(
      <FeatureProvider ports={ports}>
        <Dialog
          open={false}
          originRef={undefined}
          onOpenChange={vi.fn()}
          title="确认操作"
        >
          <p>内容</p>
        </Dialog>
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

    // Latch both hover and focus on the toast, then hide it via blocking modal WITHOUT mouseLeave/blur
    const toast = screen.getByTestId("undo-toast");
    fireEvent.mouseEnter(toast);
    fireEvent.focus(toast);

    await act(async () => {
      rerender(
        <FeatureProvider ports={ports}>
          <Dialog
            open
            originRef={undefined}
            onOpenChange={vi.fn()}
            title="确认操作"
          >
            <p>内容</p>
          </Dialog>
          <UndoToastRegion />
        </FeatureProvider>,
      );
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(screen.getByTestId("undo-toast-region")).toHaveAttribute(
      "data-modal-blocked",
      "true",
    );

    // Close the blocking Dialog without dispatching mouseLeave or blur
    await act(async () => {
      rerender(
        <FeatureProvider ports={ports}>
          <Dialog
            open={false}
            originRef={undefined}
            onOpenChange={vi.fn()}
            title="确认操作"
          >
            <p>内容</p>
          </Dialog>
          <UndoToastRegion />
        </FeatureProvider>,
      );
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(screen.getByTestId("undo-toast-region")).not.toHaveAttribute(
      "data-modal-blocked",
    );

    // Countdown must resume (not stay stuck on stale hover/focus latch) and auto-dismiss after 10s
    act(() => {
      vi.advanceTimersByTime(10_100);
    });
    expect(screen.queryByTestId("undo-toast")).toBeNull();
  });

  it("preserves active hover pause across document.hidden tab switches until mouseLeave occurs", () => {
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
    fireEvent.mouseEnter(toast);

    // Hide and restore document visibility without moving the pointer off the toast
    act(() => {
      setDocumentHidden(true);
    });
    act(() => {
      vi.advanceTimersByTime(5_000);
    });
    act(() => {
      setDocumentHidden(false);
    });

    // Hover pause MUST still be active upon returning to the tab
    act(() => {
      vi.advanceTimersByTime(15_000);
    });
    expect(screen.getByTestId("undo-toast")).toBeInTheDocument();

    // Only after mouseLeave does the countdown resume and dismiss
    fireEvent.mouseLeave(toast);
    act(() => {
      vi.advanceTimersByTime(10_100);
    });
    expect(screen.queryByTestId("undo-toast")).toBeNull();
  });

  it("does not hide Undo Toast via CSS when a non-modal Radix Popover (role=dialog) such as Skills 更多 is open", () => {
    vi.useFakeTimers({ toFake: ["Date", "setTimeout", "clearTimeout"] });
    const ports = createBrowserFeaturePorts();

    render(
      <FeatureProvider ports={ports}>
        <PopoverPrimitive.Root defaultOpen>
          <PopoverPrimitive.Trigger asChild>
            <button type="button">更多</button>
          </PopoverPrimitive.Trigger>
          <PopoverPrimitive.Portal>
            <PopoverPrimitive.Content aria-label="更多 Skill 操作">
              <button type="button">备份恢复</button>
            </PopoverPrimitive.Content>
          </PopoverPrimitive.Portal>
        </PopoverPrimitive.Root>
        <UndoToastRegion />
      </FeatureProvider>,
    );

    act(() => {
      notifyUndoableChange({
        snapshotId: SNAPSHOT_A,
        summary: "批量更新 1 项 Skill 分配",
        apps: ["claude"],
      });
    });

    // Non-modal Radix Popover sets role="dialog" without mounting DialogLayer
    const popoverDialog = screen.getByRole("dialog", {
      name: "更多 Skill 操作",
    });
    expect(popoverDialog).toBeVisible();
    expect(getBlockingModalOpenSnapshot()).toBe(false);

    const region = screen.getByTestId("undo-toast-region");
    expect(region).not.toHaveAttribute("data-modal-blocked");
    expect(screen.getByTestId("undo-toast")).toBeVisible();
    expect(window.getComputedStyle(region).display).not.toBe("none");

    // While the non-modal popover stays open, the toast remains visibly rendered as time elapses
    act(() => {
      vi.advanceTimersByTime(5_000);
    });
    expect(screen.getByTestId("undo-toast")).toBeVisible();
    act(() => {
      vi.advanceTimersByTime(5_100);
    });
    expect(screen.queryByTestId("undo-toast")).toBeNull();

    // CSS must gate display: none exclusively on [data-modal-blocked="true"], never generic [role="dialog"]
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
    expect(css).not.toContain('body:has([role="dialog"])');
    expect(css).toMatch(
      /\.fy-undo-toast-region\[data-modal-blocked="true"\]\s*\{[^}]*display:\s*none;/s,
    );
  });

  it("clears stale feedback when ChangeHistoryDialog reopens and prevents dismissing outer dialog while conflict confirmation is open", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    const onClose = vi.fn();

    const { rerender } = render(
      <FeatureProvider ports={ports}>
        <ChangeHistoryDialog open onClose={onClose} />
      </FeatureProvider>,
    );

    const dialog = await screen.findByRole("dialog", { name: "变更历史" });
    const entries = await within(dialog).findAllByTestId(
      "change-snapshot-entry",
    );

    // Undo first entry -> feedback banner appears
    await user.click(within(entries[0]).getByRole("button", { name: "撤销" }));
    expect(
      await within(dialog).findByText(
        "已撤销「切换 Codex 模型为 DeepSeek」并恢复原配置。",
      ),
    ).toBeVisible();

    // Close and reopen while keeping ChangeHistoryDialog mounted (same as TopBar)
    rerender(
      <FeatureProvider ports={ports}>
        <ChangeHistoryDialog open={false} onClose={onClose} />
      </FeatureProvider>,
    );
    rerender(
      <FeatureProvider ports={ports}>
        <ChangeHistoryDialog open onClose={onClose} />
      </FeatureProvider>,
    );

    const reopened = await screen.findByRole("dialog", { name: "变更历史" });
    expect(
      within(reopened).queryByText(
        "已撤销「切换 Codex 模型为 DeepSeek」并恢复原配置。",
      ),
    ).toBeNull();

    // Trigger external conflict on second entry -> outer ChangeHistoryDialog close button is locked
    const reopenedEntries = await within(reopened).findAllByTestId(
      "change-snapshot-entry",
    );
    await user.click(
      within(reopenedEntries[1]).getByRole("button", { name: "撤销" }),
    );
    const conflictDialog = await screen.findByRole("dialog", {
      name: "检测到外部修改",
    });
    expect(
      within(reopened).getByRole("button", { name: "关闭", hidden: true }),
    ).toBeDisabled();
    expect(
      within(reopened).getByRole("button", { name: "关闭窗口", hidden: true }),
    ).toBeDisabled();
    fireEvent.click(
      within(reopened).getByRole("button", { name: "关闭", hidden: true }),
    );
    expect(onClose).not.toHaveBeenCalled();

    // Cancelling inner conflict dialog unlocks outer ChangeHistoryDialog dismissal
    await user.click(
      within(conflictDialog).getByRole("button", { name: "取消" }),
    );
    await waitFor(() =>
      expect(
        screen.queryByRole("dialog", { name: "检测到外部修改" }),
      ).toBeNull(),
    );
    const closeBtn = within(reopened).getByRole("button", { name: "关闭" });
    expect(closeBtn).toBeEnabled();
    await user.click(closeBtn);
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});
