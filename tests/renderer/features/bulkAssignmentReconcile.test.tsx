import { useState } from "react";
import {
  cleanup,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import * as bulkAssignmentApi from "@/shared/features/bulk-assignment";
import type {
  BulkAssignmentItem,
  BulkAssignmentPlan,
  BulkAssignmentResult,
} from "@/shared/features/bulk-assignment";
import { BulkAssignmentDialog } from "@/shared/features/controls/BulkAssignmentDialog";
import type { SkillTargetId } from "@/shared/features/directory";

const {
  createBulkAssignmentResultTracker,
  executeBatchAssignmentWithSnapshot,
  reconcilePendingAssignment,
  recordBulkAssignmentResult,
  resolveUndoToastForBulkAssignment,
  selectRetryableBulkAssignmentIds,
} = bulkAssignmentApi;

const SYNTHETIC_SNAPSHOT_ID = "55555555-5555-4555-8555-555555555555";

afterEach(() => {
  cleanup();
  bulkAssignmentApi.resetBulkAssignmentPendingLocks();
});

interface ReproItemInput {
  preconfiguredTargets?: string[];
  id: string;
  name?: string;
  identity?: string;
  apps?: Record<string, boolean | undefined>;
  readOnly?: boolean;
  readOnlyTargets?: readonly string[];
  verifyLiveState?: boolean;
}

function makeReproItem(input: ReproItemInput): BulkAssignmentItem {
  const name = input.name ?? input.id;
  return {
    id: input.id,
    preconfiguredTargets: input.preconfiguredTargets,
    name,
    identity:
      input.identity ??
      JSON.stringify({
        id: input.id,
        name,
        kind: "synthetic-repro",
      }),
    apps: {
      qoderwork: false,
      codex: false,
      claude: false,
      ...input.apps,
    },
    ...(input.readOnly !== undefined ? { readOnly: input.readOnly } : {}),
    ...(input.readOnlyTargets !== undefined
      ? { readOnlyTargets: [...input.readOnlyTargets] }
      : {}),
    ...(input.verifyLiveState !== undefined
      ? { verifyLiveState: input.verifyLiveState }
      : {}),
  };
}

function makeReproPlan(
  items: BulkAssignmentItem[],
  target: SkillTargetId = "codex",
  enabled = true,
  operationId?: string,
): BulkAssignmentPlan {
  return {
    target,
    enabled,
    items: items.map((item) => ({
      ...item,
      apps: { ...item.apps },
      ...(item.readOnlyTargets
        ? { readOnlyTargets: [...item.readOnlyTargets] }
        : {}),
    })),
    ...(operationId ? { operationId } : {}),
  };
}

function serializeWebStorage(storage: Storage | undefined): string {
  if (!storage) return "";
  return JSON.stringify(
    Array.from({ length: storage.length }, (_, index) => {
      const key = storage.key(index);
      return key ? [key, storage.getItem(key)] : null;
    }),
  );
}

function ReopenableBulkDialogHarness({
  kind,
  items,
  targetInstallStates,
  onExecute,
  onVerifyPending,
}: {
  kind: "Skills" | "MCP";
  items: BulkAssignmentItem[];
  targetInstallStates?: Readonly<Partial<Record<SkillTargetId, boolean>>>;
  onExecute: (
    plan: BulkAssignmentPlan,
    onResult: (result: BulkAssignmentResult) => void,
  ) => Promise<void>;
  onVerifyPending?: (
    plan: BulkAssignmentPlan,
    pendingIds: readonly string[],
  ) => Promise<readonly BulkAssignmentResult[] | void>;
}) {
  const [open, setOpen] = useState(true);
  return (
    <div>
      {!open ? (
        <button type="button" onClick={() => setOpen(true)}>
          重新打开批量分配
        </button>
      ) : (
        <BulkAssignmentDialog
          kind={kind}
          originRef={{ current: null }}
          busy={false}
          items={items}
          targetInstallStates={targetInstallStates}
          onClose={() => setOpen(false)}
          onExecute={onExecute}
          onVerifyPending={onVerifyPending}
        />
      )}
    </div>
  );
}

describe("BulkAssignment #499 independent review round-2 rework regressions", () => {
  it("[Issue 1] keeps unreported item locked across close/reopen with stable operationId, runs read-only queryOperation on reopen without auto-write, and never stores secrets, bodies, or names outside dialog", async () => {
    const user = userEvent.setup();
    const secretToken = "sk-reopen-secret-token-991";
    const secretBody = "private-mcp-config-body-991";
    const itemName = "Private Secret MCP Name 991";
    const initialItems = [
      makeReproItem({
        id: "reopen-lock-a",
        name: itemName,
        identity: JSON.stringify({
          id: "reopen-lock-a",
          env: { API_KEY: secretToken },
          body: secretBody,
        }),
        apps: { codex: false },
      }),
    ];
    let live = structuredClone(initialItems);
    let capturedOperationId: string | undefined;

    const onExecute = vi.fn<
      (
        plan: BulkAssignmentPlan,
        onResult: (result: BulkAssignmentResult) => void,
      ) => Promise<void>
    >(async (plan) => {
      capturedOperationId = plan.operationId;
      // Backend actually committed, but transport returned no row receipt.
      live = live.map((entry) =>
        entry.id === "reopen-lock-a"
          ? { ...entry, apps: { ...entry.apps, codex: true } }
          : entry,
      );
    });

    const queryOperation = vi.fn(async (operationId: string) => ({
      operationId,
      snapshotId: SYNTHETIC_SNAPSHOT_ID,
      items: [{ id: "reopen-lock-a", status: "confirmed" as const }],
    }));

    const onVerifyPending = vi.fn(
      (plan: BulkAssignmentPlan, pendingIds: readonly string[]) =>
        reconcilePendingAssignment(
          plan,
          pendingIds,
          async () => structuredClone(live),
          queryOperation,
        ),
    );

    render(
      <ReopenableBulkDialogHarness
        kind="MCP"
        items={initialItems}
        onExecute={onExecute}
        onVerifyPending={onVerifyPending}
      />,
    );

    await user.selectOptions(
      screen.getByRole("combobox", { name: "目标软件" }),
      "codex",
    );
    await user.click(
      screen.getByRole("checkbox", { name: `选择 ${itemName}` }),
    );
    await user.click(screen.getByRole("button", { name: "预览所选 · 1" }));
    await user.click(screen.getByRole("button", { name: "确认执行 · 1" }));

    await waitFor(() =>
      expect(screen.getByRole("button", { name: "刷新核对" })).toBeEnabled(),
    );
    expect(onExecute).toHaveBeenCalledTimes(1);
    expect(capturedOperationId).toBeTruthy();

    // Close and unmount the dialog while the item is still pending verification.
    await user.click(screen.getByRole("button", { name: "关闭" }));
    expect(
      screen.getByRole("button", { name: "重新打开批量分配" }),
    ).toBeVisible();

    // Verify no secret, config body, or item name was persisted in Web Storage or external lock snapshot.
    const serializedLocal = serializeWebStorage(window.localStorage);
    const serializedSession = serializeWebStorage(window.sessionStorage);
    for (const persisted of [serializedLocal, serializedSession]) {
      expect(persisted).not.toContain(secretToken);
      expect(persisted).not.toContain(secretBody);
      expect(persisted).not.toContain(itemName);
    }

    const snapshotGetter = (bulkAssignmentApi as Record<string, unknown>)
      .getBulkAssignmentPendingLocksSnapshot;
    if (typeof snapshotGetter === "function") {
      const externalSnapshot = JSON.stringify(
        (snapshotGetter as () => unknown)(),
      );
      expect(externalSnapshot).toContain("reopen-lock-a");
      expect(externalSnapshot).toContain(capturedOperationId ?? "");
      expect(externalSnapshot).not.toContain(secretToken);
      expect(externalSnapshot).not.toContain(secretBody);
      expect(externalSnapshot).not.toContain(itemName);
    }

    // Reopen the dialog: the pending item must remain locked (no second confirm, no auto-write).
    await user.click(screen.getByRole("button", { name: "重新打开批量分配" }));
    await user.selectOptions(
      screen.getByRole("combobox", { name: "目标软件" }),
      "codex",
    );

    const reopenedCheckbox = screen.getByRole("checkbox", {
      name: `选择 ${itemName}`,
    });
    expect(reopenedCheckbox).not.toBeChecked();
    expect(reopenedCheckbox).toBeDisabled();
    await user.click(screen.getByRole("button", { name: "选择筛选结果" }));
    expect(reopenedCheckbox).not.toBeChecked();
    expect(screen.getByRole("button", { name: "预览所选 · 0" })).toBeDisabled();
    expect(onExecute).toHaveBeenCalledTimes(1);

    // Read-only verification on reopen must pass the same stable operationId to queryOperation.
    const verifyButton = screen.getByRole("button", { name: "刷新核对" });
    expect(verifyButton).toBeEnabled();
    await user.click(verifyButton);

    await waitFor(() => expect(queryOperation).toHaveBeenCalledTimes(1));
    expect(queryOperation).toHaveBeenCalledWith(capturedOperationId);
    expect(onExecute).toHaveBeenCalledTimes(1);
    await waitFor(() => expect(reopenedCheckbox).toBeEnabled());
  });

  it("[Issue 1] retains all unresolved items outside the dialog and isolates locks by target and domain", async () => {
    const user = userEvent.setup();
    const mcpItems = [
      makeReproItem({
        id: "iso-pending-a",
        apps: { codex: false, claude: false },
      }),
      makeReproItem({
        id: "iso-pending-b",
        apps: { codex: false, claude: false },
      }),
      makeReproItem({
        id: "iso-confirmed-c",
        apps: { codex: false, claude: false },
      }),
    ];
    let mcpOperationId: string | undefined;

    const onExecuteMcp = vi.fn<
      (
        plan: BulkAssignmentPlan,
        onResult: (result: BulkAssignmentResult) => void,
      ) => Promise<void>
    >(async (plan, onResult) => {
      mcpOperationId = plan.operationId;
      onResult({
        id: "iso-confirmed-c",
        name: "iso-confirmed-c",
        status: "confirmed",
        target: plan.target,
      });
      onResult({
        id: "iso-pending-b",
        name: "iso-pending-b",
        status: "pending_verification",
        verificationReason: "response_lost",
        target: plan.target,
      });
      // Omit iso-pending-a so both iso-pending-a and iso-pending-b stay unresolved.
    });

    const onVerifyMcp = vi.fn<
      (
        plan: BulkAssignmentPlan,
        pendingIds: readonly string[],
      ) => Promise<readonly BulkAssignmentResult[]>
    >(async (plan, pendingIds) =>
      pendingIds.map((id) => ({
        id,
        name: id,
        status: "confirmed" as const,
        target: plan.target,
      })),
    );

    const mcpView = render(
      <ReopenableBulkDialogHarness
        kind="MCP"
        items={mcpItems}
        onExecute={onExecuteMcp}
        onVerifyPending={onVerifyMcp}
      />,
    );

    await user.selectOptions(
      screen.getByRole("combobox", { name: "目标软件" }),
      "codex",
    );
    await user.click(screen.getByRole("button", { name: "选择筛选结果" }));
    await user.click(screen.getByRole("button", { name: "预览所选 · 3" }));
    await user.click(screen.getByRole("button", { name: "确认执行 · 3" }));

    await waitFor(() =>
      expect(screen.getByRole("button", { name: "刷新核对" })).toBeEnabled(),
    );
    expect(mcpOperationId).toBeTruthy();

    // Close MCP dialog, then reopen MCP dialog and verify target isolation.
    await user.click(screen.getByRole("button", { name: "关闭" }));
    await user.click(screen.getByRole("button", { name: "重新打开批量分配" }));

    await user.selectOptions(
      screen.getByRole("combobox", { name: "目标软件" }),
      "codex",
    );
    expect(
      screen.getByRole("checkbox", { name: "选择 iso-pending-a" }),
    ).toBeDisabled();
    expect(
      screen.getByRole("checkbox", { name: "选择 iso-pending-b" }),
    ).toBeDisabled();
    expect(
      screen.getByRole("checkbox", { name: "选择 iso-confirmed-c" }),
    ).toBeEnabled();

    // Switching to another target (claude) must NOT lock the same items.
    await user.selectOptions(
      screen.getByRole("combobox", { name: "目标软件" }),
      "claude",
    );
    expect(
      screen.getByRole("checkbox", { name: "选择 iso-pending-a" }),
    ).toBeEnabled();
    expect(
      screen.getByRole("checkbox", { name: "选择 iso-pending-b" }),
    ).toBeEnabled();
    mcpView.unmount();

    // Opening Skills dialog with identical IDs on codex must NOT inherit MCP locks (domain isolation).
    const skillsView = render(
      <BulkAssignmentDialog
        kind="Skills"
        originRef={{ current: null }}
        busy={false}
        items={mcpItems}
        onClose={vi.fn()}
        onExecute={vi.fn(async () => {})}
      />,
    );
    await user.selectOptions(
      screen.getByRole("combobox", { name: "目标软件" }),
      "codex",
    );
    expect(
      screen.getByRole("checkbox", { name: "选择 iso-pending-a" }),
    ).toBeEnabled();
    expect(
      screen.getByRole("checkbox", { name: "选择 iso-pending-b" }),
    ).toBeEnabled();
    skillsView.unmount();

    // Reopen MCP dialog and verify all retained unresolved items together with the original operationId.
    render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={mcpItems}
        onClose={vi.fn()}
        onExecute={onExecuteMcp}
        onVerifyPending={onVerifyMcp}
      />,
    );
    await user.selectOptions(
      screen.getByRole("combobox", { name: "目标软件" }),
      "codex",
    );
    await user.click(screen.getByRole("button", { name: "刷新核对" }));
    await waitFor(() => expect(onVerifyMcp).toHaveBeenCalledTimes(1));
    expect(onVerifyMcp.mock.calls[0]?.[0].operationId).toBe(mcpOperationId);
    expect([...(onVerifyMcp.mock.calls[0]?.[1] ?? [])].sort()).toEqual([
      "iso-pending-a",
      "iso-pending-b",
    ]);
    await waitFor(() => {
      expect(
        screen.getByRole("checkbox", { name: "选择 iso-pending-a" }),
      ).toBeEnabled();
      expect(
        screen.getByRole("checkbox", { name: "选择 iso-pending-b" }),
      ).toBeEnabled();
    });
  });

  it("[Issue 1] merges verification results by key and keeps contradictory [confirmed, pending_verification] and [confirmed, failed] blocked on both result and selection views", async () => {
    const user = userEvent.setup();
    const items = [
      makeReproItem({ id: "contradict-verify-a", apps: { codex: false } }),
    ];

    const onExecute = vi.fn<
      (
        plan: BulkAssignmentPlan,
        onResult: (result: BulkAssignmentResult) => void,
      ) => Promise<void>
    >(async () => {
      // Omit receipt so item locks as pending verification.
    });

    let round = 0;
    const onVerifyPending = vi.fn<
      (
        plan: BulkAssignmentPlan,
        pendingIds: readonly string[],
      ) => Promise<readonly BulkAssignmentResult[]>
    >(async (plan) => {
      round += 1;
      if (round === 1 || round === 2) {
        return [
          {
            id: "contradict-verify-a",
            name: "contradict-verify-a",
            status: "confirmed",
            target: plan.target,
          },
          {
            id: "contradict-verify-a",
            name: "contradict-verify-a",
            status: "pending_verification",
            target: plan.target,
          },
        ];
      }
      if (round === 3) {
        return [
          {
            id: "contradict-verify-a",
            name: "contradict-verify-a",
            status: "confirmed",
            target: plan.target,
          },
          {
            id: "contradict-verify-a",
            name: "contradict-verify-a",
            status: "failed",
            target: plan.target,
          },
        ];
      }
      return [
        {
          id: "contradict-verify-a",
          name: "contradict-verify-a",
          status: "confirmed",
          target: plan.target,
        },
      ];
    });

    render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={items}
        onClose={vi.fn()}
        onExecute={onExecute}
        onVerifyPending={onVerifyPending}
      />,
    );

    await user.selectOptions(
      screen.getByRole("combobox", { name: "目标软件" }),
      "codex",
    );
    await user.click(
      screen.getByRole("checkbox", { name: "选择 contradict-verify-a" }),
    );
    await user.click(screen.getByRole("button", { name: "预览所选 · 1" }));
    await user.click(screen.getByRole("button", { name: "确认执行 · 1" }));
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "刷新核对" })).toBeEnabled(),
    );

    // Round 1 (result view): [confirmed, pending_verification] must stay pending and never unlock.
    await user.click(screen.getByRole("button", { name: "刷新核对" }));
    await waitFor(() => expect(onVerifyPending).toHaveBeenCalledTimes(1));
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "刷新核对" })).toBeEnabled(),
    );
    expect(
      screen.queryByRole("button", { name: "完成" }),
    ).not.toBeInTheDocument();

    // Switch to selection view: item must still be locked.
    await user.click(screen.getByRole("button", { name: "重新选择" }));
    const checkbox = screen.getByRole("checkbox", {
      name: "选择 contradict-verify-a",
    });
    expect(checkbox).toBeDisabled();

    // Round 2 (selection view): [confirmed, pending_verification] must NOT unlock.
    await user.click(screen.getByRole("button", { name: "刷新核对" }));
    await waitFor(() => expect(onVerifyPending).toHaveBeenCalledTimes(2));
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "刷新核对" })).toBeEnabled(),
    );
    expect(checkbox).toBeDisabled();
    expect(screen.getByRole("button", { name: "预览所选 · 0" })).toBeDisabled();

    // Round 3 (selection view): [confirmed, failed] contradiction must ALSO stay blocked.
    await user.click(screen.getByRole("button", { name: "刷新核对" }));
    await waitFor(() => expect(onVerifyPending).toHaveBeenCalledTimes(3));
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "刷新核对" })).toBeEnabled(),
    );
    expect(checkbox).toBeDisabled();

    // Round 4 (selection view): clean unanimous confirmed result unlocks the key.
    await user.click(screen.getByRole("button", { name: "刷新核对" }));
    await waitFor(() => expect(onVerifyPending).toHaveBeenCalledTimes(4));
    await waitFor(() => expect(checkbox).toBeEnabled());
  });

  it("[Issue 2] marks contradictory v2 response counts (submittedCount < confirmed items) as pending_verification with 0 confirmed and non-undoable", async () => {
    // 1. Same op v2: snapshotId=s, submittedCount=0, items=[A confirmed], readback=true.
    {
      const baseline = [
        makeReproItem({ id: "count-contra-a", apps: { codex: false } }),
      ];
      let live = structuredClone(baseline);
      const plan = makeReproPlan(baseline, "codex", true, "op-count-contra-0");

      const outcome = await executeBatchAssignmentWithSnapshot(
        plan,
        async () => structuredClone(live),
        async () => {
          live = [
            makeReproItem({ id: "count-contra-a", apps: { codex: true } }),
          ];
          return {
            contractVersion: 2,
            operationId: "op-count-contra-0",
            snapshotId: SYNTHETIC_SNAPSHOT_ID,
            submittedCount: 0,
            items: [{ id: "count-contra-a", status: "confirmed" }],
          };
        },
      );

      expect(outcome.results[0]).toMatchObject({
        id: "count-contra-a",
        status: "pending_verification",
        verificationReason: "response_lost",
      });
      expect(outcome.submittedCount).toBe(0);
      expect(outcome.confirmedNetChangedCount).toBe(0);
      expect(outcome.changedCount).toBe(0);
      expect(outcome.pendingVerificationCount).toBe(1);
      expect(outcome.snapshotId).toBeNull();
      expect(outcome.committedSnapshotId).toBeNull();
      expect(outcome.canNotifyUndo).toBe(false);
      expect(
        resolveUndoToastForBulkAssignment(plan, outcome, "MCP"),
      ).toBeNull();
    }

    // 2. Same op v2: submittedCount=1 while 2 items claim confirmed.
    {
      const baseline = [
        makeReproItem({ id: "count-contra-b1", apps: { codex: false } }),
        makeReproItem({ id: "count-contra-b2", apps: { codex: false } }),
      ];
      let live = structuredClone(baseline);
      const plan = makeReproPlan(baseline, "codex", true, "op-count-contra-1");

      const outcome = await executeBatchAssignmentWithSnapshot(
        plan,
        async () => structuredClone(live),
        async () => {
          live = baseline.map((item) => ({
            ...item,
            apps: { ...item.apps, codex: true },
          }));
          return {
            contractVersion: 2,
            operationId: "op-count-contra-1",
            snapshotId: SYNTHETIC_SNAPSHOT_ID,
            submittedCount: 1,
            items: [
              { id: "count-contra-b1", status: "confirmed" },
              { id: "count-contra-b2", status: "confirmed" },
            ],
          };
        },
      );

      expect(
        outcome.results.map((entry) => [
          entry.id,
          entry.status,
          entry.verificationReason,
        ]),
      ).toEqual([
        ["count-contra-b1", "pending_verification", "response_lost"],
        ["count-contra-b2", "pending_verification", "response_lost"],
      ]);
      expect(outcome.submittedCount).toBe(0);
      expect(outcome.confirmedNetChangedCount).toBe(0);
      expect(outcome.snapshotId).toBeNull();
      expect(outcome.canNotifyUndo).toBe(false);
    }
  });

  it("[Issue 2] refuses to attribute an external flip to a requested operationId when mutateBatch only returns legacy { snapshotId }", async () => {
    const baseline = [
      makeReproItem({ id: "legacy-op-a", apps: { codex: false } }),
    ];
    let live = structuredClone(baseline);
    const plan = makeReproPlan(baseline, "codex", true, "op-requires-echo");

    const outcome = await executeBatchAssignmentWithSnapshot(
      plan,
      async () => structuredClone(live),
      async () => {
        // External actor flipped live state to true while backend returned legacy payload without operationId.
        live = [makeReproItem({ id: "legacy-op-a", apps: { codex: true } })];
        return {
          snapshotId: SYNTHETIC_SNAPSHOT_ID,
        };
      },
    );

    expect(outcome.results[0]).toMatchObject({
      id: "legacy-op-a",
      status: "pending_verification",
      verificationReason: "response_lost",
    });
    expect(outcome.submittedCount).toBe(0);
    expect(outcome.confirmedNetChangedCount).toBe(0);
    expect(outcome.changedCount).toBe(0);
    expect(outcome.pendingVerificationCount).toBe(1);
    expect(outcome.snapshotId).toBeNull();
    expect(outcome.committedSnapshotId).toBeNull();
    expect(outcome.canNotifyUndo).toBe(false);
    expect(outcome.operationId).toBe("op-requires-echo");
    expect(resolveUndoToastForBulkAssignment(plan, outcome, "MCP")).toBeNull();
  });

  it("[Issue 3] never claims 已生效 from install state + library flag alone and distinguishes installed, uninstalled, and unknown targets in preview", async () => {
    const user = userEvent.setup();
    const items = [
      makeReproItem({
        id: "preview-truth-item",
        apps: { codex: true, claude: false, opencode: true },
        preconfiguredTargets: ["claude"],
      }),
    ];

    render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={items}
        targetInstallStates={{ codex: true, claude: false }}
        onClose={vi.fn()}
        onExecute={vi.fn(async () => {})}
      />,
    );

    const targetSelect = screen.getByRole("combobox", { name: "目标软件" });
    const actionSelect = screen.getByRole("combobox", { name: "分配操作" });

    // 1. Installed target (codex) with apps.codex=true: must NOT say 已生效; must indicate 已记录启用 + 已安装.
    expect(targetSelect).toHaveValue("codex");
    const installedEnableRow = screen
      .getByText("preview-truth-item")
      .closest("label") as HTMLElement;
    expect(installedEnableRow).not.toHaveTextContent("已生效");
    expect(installedEnableRow).toHaveTextContent("已记录启用");
    expect(installedEnableRow).toHaveTextContent("已安装");

    await user.selectOptions(actionSelect, "disable");
    const installedDisableRow = screen
      .getByText("preview-truth-item")
      .closest("label") as HTMLElement;
    expect(installedDisableRow).not.toHaveTextContent("已生效");
    expect(installedDisableRow).toHaveTextContent("已记录启用");
    expect(installedDisableRow).toHaveTextContent("已安装");

    // 2. Unknown target (opencode): must NOT say 已生效; must indicate 已记录启用 + 安装状态未知.
    await user.selectOptions(targetSelect, "opencode");
    const unknownRow = screen
      .getByText("preview-truth-item")
      .closest("label") as HTMLElement;
    expect(unknownRow).not.toHaveTextContent("已生效");
    expect(unknownRow).toHaveTextContent("已记录启用");
    expect(unknownRow).toHaveTextContent("安装状态未知");

    // 3. Uninstalled target (claude): must NOT say 已生效 or 已启用; must indicate 已保存预配置 + 未生效.
    await user.click(screen.getByRole("button", { name: /展开未安装软件/ }));
    await user.selectOptions(targetSelect, "claude");
    const uninstalledRow = screen
      .getByText("preview-truth-item")
      .closest("label") as HTMLElement;
    expect(uninstalledRow).not.toHaveTextContent("已生效");
    expect(uninstalledRow).not.toHaveTextContent("已启用");
    expect(uninstalledRow).toHaveTextContent("已保存预配置");
    expect(uninstalledRow).toHaveTextContent("未生效");
  });

  it("[Issue 4] keeps pending_verification without verificationReason conservative (response_lost, submittedCount 0) consistently across read success, read throw, and reconciliation", async () => {
    const baseline = [
      makeReproItem({ id: "pending-noreason-a", apps: { codex: false } }),
    ];
    const plan = makeReproPlan(baseline, "codex", true, "op-pending-no-reason");

    const mutateReturningNoReason = async () => ({
      contractVersion: 2,
      operationId: "op-pending-no-reason",
      snapshotId: SYNTHETIC_SNAPSHOT_ID,
      items: [
        { id: "pending-noreason-a", status: "pending_verification" as const },
      ],
    });

    // 1. Readback succeeds.
    const readSuccessOutcome = await executeBatchAssignmentWithSnapshot(
      plan,
      async () => structuredClone(baseline),
      mutateReturningNoReason,
    );

    // 2. Readback throws.
    let readCalls = 0;
    const readThrowOutcome = await executeBatchAssignmentWithSnapshot(
      plan,
      async () => {
        readCalls += 1;
        if (readCalls === 1) return structuredClone(baseline);
        throw new Error("readback timeout");
      },
      mutateReturningNoReason,
    );

    expect(readSuccessOutcome.results[0]).toMatchObject({
      id: "pending-noreason-a",
      status: "pending_verification",
      verificationReason: "response_lost",
    });
    expect(readThrowOutcome.results[0]).toMatchObject({
      id: "pending-noreason-a",
      status: "pending_verification",
      verificationReason: "response_lost",
    });
    expect(readSuccessOutcome.submittedCount).toBe(0);
    expect(readThrowOutcome.submittedCount).toBe(0);
    expect(readSuccessOutcome.snapshotId).toBeNull();
    expect(readThrowOutcome.snapshotId).toBeNull();
    expect(readSuccessOutcome.canNotifyUndo).toBe(false);
    expect(readThrowOutcome.canNotifyUndo).toBe(false);

    // 3. Explicit submitted_readback_failed remains consistent across read success and read throw.
    const mutateWithExplicitReason = async () => ({
      contractVersion: 2,
      operationId: "op-pending-no-reason",
      snapshotId: SYNTHETIC_SNAPSHOT_ID,
      items: [
        {
          id: "pending-noreason-a",
          status: "pending_verification" as const,
          verificationReason: "submitted_readback_failed" as const,
        },
      ],
    });
    const explicitSuccess = await executeBatchAssignmentWithSnapshot(
      plan,
      async () => structuredClone(baseline),
      mutateWithExplicitReason,
    );
    let explicitReads = 0;
    const explicitThrow = await executeBatchAssignmentWithSnapshot(
      plan,
      async () => {
        explicitReads += 1;
        if (explicitReads === 1) return structuredClone(baseline);
        throw new Error("readback timeout");
      },
      mutateWithExplicitReason,
    );
    expect(explicitSuccess.results[0]?.verificationReason).toBe(
      "submitted_readback_failed",
    );
    expect(explicitThrow.results[0]?.verificationReason).toBe(
      "submitted_readback_failed",
    );
    expect(explicitSuccess.submittedCount).toBe(1);
    expect(explicitThrow.submittedCount).toBe(1);

    // 4. reconcilePendingAssignment with snapshotId and pending_verification without reason also stays response_lost.
    const reconciled = await reconcilePendingAssignment(
      plan,
      ["pending-noreason-a"],
      async () => structuredClone(baseline),
      async (operationId) => ({
        operationId,
        snapshotId: SYNTHETIC_SNAPSHOT_ID,
        items: [{ id: "pending-noreason-a", status: "pending_verification" }],
      }),
    );
    expect(reconciled[0]).toMatchObject({
      id: "pending-noreason-a",
      status: "pending_verification",
      verificationReason: "response_lost",
    });
  });

  it("[Issue 4] never claims submitted_readback_failed (已提交，待核对) or induces retry for an explicit failed receipt item whose live state flipped externally", async () => {
    const user = userEvent.setup();
    const baseline = [
      makeReproItem({ id: "failed-ext-flip-a", apps: { codex: false } }),
    ];
    let live = structuredClone(baseline);
    const plan = makeReproPlan(baseline, "codex", true, "op-failed-ext-flip");

    // 1. executeBatchAssignmentWithSnapshot: explicit failed receipt + external flip to true.
    const execOutcome = await executeBatchAssignmentWithSnapshot(
      plan,
      async () => structuredClone(live),
      async () => {
        live = [
          makeReproItem({ id: "failed-ext-flip-a", apps: { codex: true } }),
        ];
        return {
          contractVersion: 2,
          operationId: "op-failed-ext-flip",
          snapshotId: null,
          items: [{ id: "failed-ext-flip-a", status: "failed" }],
        };
      },
    );

    expect(execOutcome.results[0]).toMatchObject({
      id: "failed-ext-flip-a",
      status: "pending_verification",
      verificationReason: "response_lost",
    });
    expect(execOutcome.submittedCount).toBe(0);
    expect(execOutcome.confirmedNetChangedCount).toBe(0);
    expect(execOutcome.failedCount).toBe(0);
    expect(execOutcome.pendingVerificationCount).toBe(1);
    expect(execOutcome.canNotifyUndo).toBe(false);

    let tracker = createBulkAssignmentResultTracker(plan);
    tracker = recordBulkAssignmentResult(tracker, execOutcome.results[0]);
    expect(
      selectRetryableBulkAssignmentIds(plan, tracker, "unfinished"),
    ).toEqual([]);
    expect(
      selectRetryableBulkAssignmentIds(plan, tracker, "failed_only"),
    ).toEqual([]);

    // 2. reconcilePendingAssignment: explicit failed receipt + external flip to true.
    const reconciled = await reconcilePendingAssignment(
      plan,
      ["failed-ext-flip-a"],
      async () => [
        makeReproItem({ id: "failed-ext-flip-a", apps: { codex: true } }),
      ],
      async (operationId) => ({
        operationId,
        snapshotId: null,
        items: [{ id: "failed-ext-flip-a", status: "failed" }],
      }),
    );
    expect(reconciled[0]).toMatchObject({
      id: "failed-ext-flip-a",
      status: "pending_verification",
      verificationReason: "response_lost",
    });

    // 3. UI surface must NOT show "已提交，待核对" and must NOT offer retry buttons.
    const onExecuteUi = vi.fn<
      (
        submittedPlan: BulkAssignmentPlan,
        onResult: (result: BulkAssignmentResult) => void,
      ) => Promise<void>
    >(async (_submittedPlan, onResult) => {
      onResult(execOutcome.results[0]);
    });

    render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={baseline}
        onClose={vi.fn()}
        onExecute={onExecuteUi}
      />,
    );

    await user.selectOptions(
      screen.getByRole("combobox", { name: "目标软件" }),
      "codex",
    );
    await user.click(
      screen.getByRole("checkbox", { name: "选择 failed-ext-flip-a" }),
    );
    await user.click(screen.getByRole("button", { name: "预览所选 · 1" }));
    await user.click(screen.getByRole("button", { name: "确认执行 · 1" }));

    const card = screen.getByRole("article");
    expect(await within(card).findByText(/结果待核对/)).toBeInTheDocument();
    expect(within(card).queryByText(/已提交，待核对/)).not.toBeInTheDocument();
    expect(screen.queryByText(/已提交，待核对/)).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "仅重试失败项" }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "选择未完成项重新预览" }),
    ).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "刷新核对" })).toBeEnabled();
  });

  it("[#499 AC2] validates full original batch receipt across close/reopen when unchanged item settles before readback failure and extracts only pending items without storing plaintext identities or bodies", async () => {
    const user = userEvent.setup();
    const secretTokenA = "sk-mixed-batch-secret-a-499";
    const secretBodyA = "private-mixed-batch-body-a-499";
    const itemNameA = "Private Unchanged MCP A 499";
    const secretTokenB = "sk-mixed-batch-secret-b-499";
    const secretBodyB = "private-mixed-batch-body-b-499";
    const itemNameB = "Private Changed MCP B 499";

    const initialItems = [
      makeReproItem({
        id: "mixed-unchanged-a",
        name: itemNameA,
        identity: JSON.stringify({
          id: "mixed-unchanged-a",
          env: { API_KEY: secretTokenA },
          body: secretBodyA,
        }),
        apps: { codex: true },
        verifyLiveState: true,
      }),
      makeReproItem({
        id: "mixed-changed-b",
        name: itemNameB,
        identity: JSON.stringify({
          id: "mixed-changed-b",
          env: { API_KEY: secretTokenB },
          body: secretBodyB,
        }),
        apps: { codex: false },
        verifyLiveState: true,
      }),
    ];

    let live = structuredClone(initialItems);
    let capturedOperationId: string | undefined;
    let mutateReadCalls = 0;

    const mutateBatch = vi.fn(
      async (args: bulkAssignmentApi.BatchAssignmentMutationArgs) => {
        capturedOperationId = args.operationId;
        expect([...args.ids].sort()).toEqual([
          "mixed-changed-b",
          "mixed-unchanged-a",
        ]);
        live = live.map((entry) =>
          entry.id === "mixed-changed-b"
            ? { ...entry, apps: { ...entry.apps, codex: true } }
            : entry,
        );
        return {
          contractVersion: 2,
          operationId: args.operationId,
          snapshotId: SYNTHETIC_SNAPSHOT_ID,
          submittedCount: 1,
          confirmedNetChangedCount: 1,
          pendingVerificationCount: 0,
          conflictCount: 0,
          failedCount: 0,
          items: [
            { id: "mixed-unchanged-a", status: "unchanged" as const },
            { id: "mixed-changed-b", status: "confirmed" as const },
          ],
        };
      },
    );

    const onExecute = vi.fn<
      (
        plan: BulkAssignmentPlan,
        onResult: (result: BulkAssignmentResult) => void,
      ) => Promise<void>
    >(async (plan, onResult) => {
      await executeBatchAssignmentWithSnapshot(
        plan,
        async () => {
          mutateReadCalls += 1;
          if (mutateReadCalls === 2) {
            throw new Error("post-commit frontend readback failed");
          }
          return structuredClone(live);
        },
        mutateBatch,
        onResult,
      );
    });

    const queryOperation = vi.fn(async (operationId: string) => ({
      operationId,
      snapshotId: SYNTHETIC_SNAPSHOT_ID,
      submittedCount: 1,
      confirmedNetChangedCount: 1,
      pendingVerificationCount: 0,
      conflictCount: 0,
      failedCount: 0,
      items: [
        { id: "mixed-unchanged-a", status: "unchanged" as const },
        { id: "mixed-changed-b", status: "confirmed" as const },
      ],
    }));

    const observedVerifiedResults: BulkAssignmentResult[][] = [];
    const onVerifyPending = vi.fn(
      async (plan: BulkAssignmentPlan, pendingIds: readonly string[]) => {
        const verified = await reconcilePendingAssignment(
          plan,
          pendingIds,
          async () => structuredClone(live),
          queryOperation,
        );
        observedVerifiedResults.push(verified);
        return verified;
      },
    );

    render(
      <ReopenableBulkDialogHarness
        kind="MCP"
        items={initialItems}
        onExecute={onExecute}
        onVerifyPending={onVerifyPending}
      />,
    );

    await user.selectOptions(
      screen.getByRole("combobox", { name: "目标软件" }),
      "codex",
    );
    await user.click(screen.getByRole("button", { name: "选择筛选结果" }));
    await user.click(screen.getByRole("button", { name: "预览所选 · 2" }));
    await user.click(screen.getByRole("button", { name: "确认执行 · 1" }));

    await waitFor(() =>
      expect(screen.getByRole("button", { name: "刷新核对" })).toBeEnabled(),
    );
    expect(mutateBatch).toHaveBeenCalledTimes(1);
    expect(capturedOperationId).toBeTruthy();

    // Only B should be locked pending verification; A already settled as unchanged.
    const pendingSnapshot =
      bulkAssignmentApi.getBulkAssignmentPendingLocksSnapshot();
    expect(Object.values(pendingSnapshot).map((lock) => lock.itemId)).toEqual([
      "mixed-changed-b",
    ]);

    // Close and unmount dialog while B is pending verification.
    await user.click(screen.getByRole("button", { name: "关闭" }));
    expect(
      screen.getByRole("button", { name: "重新打开批量分配" }),
    ).toBeVisible();

    // Verify no plaintext identity, secret, body, or name leaked into snapshot or Web Storage.
    const serializedSnapshot = JSON.stringify(pendingSnapshot);
    const serializedLocal = serializeWebStorage(window.localStorage);
    const serializedSession = serializeWebStorage(window.sessionStorage);
    for (const persisted of [
      serializedSnapshot,
      serializedLocal,
      serializedSession,
    ]) {
      expect(persisted).not.toContain(secretTokenA);
      expect(persisted).not.toContain(secretBodyA);
      expect(persisted).not.toContain(itemNameA);
      expect(persisted).not.toContain(secretTokenB);
      expect(persisted).not.toContain(secretBodyB);
      expect(persisted).not.toContain(itemNameB);
      expect(persisted).not.toContain("expectedIdentities");
    }

    // Reopen dialog: A is enabled (already settled), B remains locked pending verification.
    await user.click(screen.getByRole("button", { name: "重新打开批量分配" }));
    await user.selectOptions(
      screen.getByRole("combobox", { name: "目标软件" }),
      "codex",
    );

    const checkboxA = screen.getByRole("checkbox", {
      name: `选择 ${itemNameA}`,
    });
    const checkboxB = screen.getByRole("checkbox", {
      name: `选择 ${itemNameB}`,
    });
    expect(checkboxA).toBeEnabled();
    expect(checkboxB).toBeDisabled();

    // Click read-only reconcile: full backend receipt (A unchanged + B confirmed) must validate
    // against original batch and confirm + unlock B without re-running execution.
    await user.click(screen.getByRole("button", { name: "刷新核对" }));
    await waitFor(() => expect(queryOperation).toHaveBeenCalledTimes(1));
    expect(queryOperation).toHaveBeenCalledWith(capturedOperationId);
    expect(onVerifyPending.mock.calls[0]?.[1]).toEqual(["mixed-changed-b"]);
    expect(observedVerifiedResults).toEqual([
      [
        {
          id: "mixed-changed-b",
          name: itemNameB,
          status: "confirmed",
          target: "codex",
        },
      ],
    ]);
    await waitFor(() => expect(checkboxB).toBeEnabled());
    expect(
      Object.keys(bulkAssignmentApi.getBulkAssignmentPendingLocksSnapshot()),
    ).toHaveLength(0);
    expect(onExecute).toHaveBeenCalledTimes(1);
    expect(mutateBatch).toHaveBeenCalledTimes(1);
  });

  it("[#499 AC2] strictly rejects unexpected extra IDs, omitted batch items, and batch count contradictions during post-reopen reconciliation while still confirming on a valid full receipt", async () => {
    const initialItems = [
      makeReproItem({
        id: "strict-a",
        apps: { codex: true },
        verifyLiveState: true,
      }),
      makeReproItem({
        id: "strict-b",
        apps: { codex: false },
        verifyLiveState: true,
      }),
    ];
    let live = structuredClone(initialItems);
    let readCount = 0;

    const tracked = await bulkAssignmentApi.runTrackedBulkAssignmentExecution({
      kind: "MCP",
      plan: makeReproPlan(initialItems, "codex", true, "op-strict-batch-499"),
      execute: async (plan, onResult) => {
        await executeBatchAssignmentWithSnapshot(
          plan,
          async () => {
            readCount += 1;
            if (readCount === 2) {
              throw new Error("readback timeout");
            }
            return structuredClone(live);
          },
          async (args) => {
            live = live.map((entry) =>
              entry.id === "strict-b"
                ? { ...entry, apps: { ...entry.apps, codex: true } }
                : entry,
            );
            return {
              contractVersion: 2,
              operationId: args.operationId,
              snapshotId: SYNTHETIC_SNAPSHOT_ID,
              submittedCount: 1,
              confirmedNetChangedCount: 1,
              items: [
                { id: "strict-a", status: "unchanged" as const },
                { id: "strict-b", status: "confirmed" as const },
              ],
            };
          },
          onResult,
        );
      },
    });

    expect(tracked.plan.operationId).toBe("op-strict-batch-499");
    const locks = Object.values(
      bulkAssignmentApi.getBulkAssignmentPendingLocksSnapshot(),
    );
    expect(locks.map((lock) => lock.itemId)).toEqual(["strict-b"]);

    const batches =
      bulkAssignmentApi.reconstructBulkAssignmentVerificationPlans(
        locks,
        structuredClone(live),
      );
    expect(batches).toHaveLength(1);
    expect(batches[0]?.pendingIds).toEqual(["strict-b"]);
    expect(batches[0]?.plan.items.map((item) => item.id)).toEqual(["strict-b"]);

    const reconstructed = batches[0]!;
    const readLive = async () => structuredClone(live);

    // 1. Unexpected extra ID in receipt must invalidate the whole receipt.
    const withExtraId = await reconcilePendingAssignment(
      reconstructed.plan,
      reconstructed.pendingIds,
      readLive,
      async (operationId) => ({
        operationId,
        snapshotId: SYNTHETIC_SNAPSHOT_ID,
        submittedCount: 1,
        confirmedNetChangedCount: 1,
        items: [
          { id: "strict-a", status: "unchanged" },
          { id: "strict-b", status: "confirmed" },
          { id: "unexpected-c", status: "unchanged" },
        ],
      }),
    );
    expect(withExtraId).toEqual([
      {
        id: "strict-b",
        name: "strict-b",
        status: "pending_verification",
        target: "codex",
        verificationReason: "response_lost",
      },
    ]);

    // 2. Omitting settled sibling strict-a from the receipt must invalidate the whole receipt.
    const omittedSettled = await reconcilePendingAssignment(
      reconstructed.plan,
      reconstructed.pendingIds,
      readLive,
      async (operationId) => ({
        operationId,
        snapshotId: SYNTHETIC_SNAPSHOT_ID,
        submittedCount: 1,
        confirmedNetChangedCount: 1,
        items: [{ id: "strict-b", status: "confirmed" }],
      }),
    );
    expect(omittedSettled[0]).toMatchObject({
      id: "strict-b",
      status: "pending_verification",
      verificationReason: "response_lost",
    });

    // 3. Omitting pending item strict-b from the receipt must stay pending_verification.
    const omittedPending = await reconcilePendingAssignment(
      reconstructed.plan,
      reconstructed.pendingIds,
      readLive,
      async (operationId) => ({
        operationId,
        snapshotId: SYNTHETIC_SNAPSHOT_ID,
        submittedCount: 0,
        confirmedNetChangedCount: 0,
        items: [{ id: "strict-a", status: "unchanged" }],
      }),
    );
    expect(omittedPending[0]).toMatchObject({
      id: "strict-b",
      status: "pending_verification",
      verificationReason: "response_lost",
    });

    // 4. Swapped batch membership (same length 2, wrong ID) must be rejected.
    const swappedMember = await reconcilePendingAssignment(
      reconstructed.plan,
      reconstructed.pendingIds,
      readLive,
      async (operationId) => ({
        operationId,
        snapshotId: SYNTHETIC_SNAPSHOT_ID,
        submittedCount: 1,
        confirmedNetChangedCount: 1,
        items: [
          { id: "strict-b", status: "confirmed" },
          { id: "other-x", status: "unchanged" },
        ],
      }),
    );
    expect(swappedMember[0]).toMatchObject({
      id: "strict-b",
      status: "pending_verification",
      verificationReason: "response_lost",
    });

    // 5. Empty receipt items must be rejected.
    const emptyReceipt = await reconcilePendingAssignment(
      reconstructed.plan,
      reconstructed.pendingIds,
      readLive,
      async (operationId) => ({
        operationId,
        snapshotId: SYNTHETIC_SNAPSHOT_ID,
        items: [],
      }),
    );
    expect(emptyReceipt[0]).toMatchObject({
      id: "strict-b",
      status: "pending_verification",
      verificationReason: "response_lost",
    });

    // 6. Count contradiction on full batch must be rejected.
    const countContradiction = await reconcilePendingAssignment(
      reconstructed.plan,
      reconstructed.pendingIds,
      readLive,
      async (operationId) => ({
        operationId,
        snapshotId: SYNTHETIC_SNAPSHOT_ID,
        submittedCount: 2,
        confirmedNetChangedCount: 2,
        items: [
          { id: "strict-a", status: "unchanged" },
          { id: "strict-b", status: "confirmed" },
        ],
      }),
    );
    expect(countContradiction[0]).toMatchObject({
      id: "strict-b",
      status: "pending_verification",
      verificationReason: "response_lost",
    });

    // 6b. Contradictory duplicate rows on settled sibling strict-a must invalidate the receipt.
    const contradictoryDuplicate = await reconcilePendingAssignment(
      reconstructed.plan,
      reconstructed.pendingIds,
      readLive,
      async (operationId) => ({
        operationId,
        snapshotId: SYNTHETIC_SNAPSHOT_ID,
        items: [
          { id: "strict-a", status: "unchanged" },
          { id: "strict-a", status: "confirmed" },
          { id: "strict-b", status: "confirmed" },
        ],
      }),
    );
    expect(contradictoryDuplicate[0]).toMatchObject({
      id: "strict-b",
      status: "pending_verification",
      verificationReason: "response_lost",
    });

    // 7. Exact original batch (in either item order) validates cleanly and extracts only pending strict-b.
    const validOrderAB = await reconcilePendingAssignment(
      reconstructed.plan,
      reconstructed.pendingIds,
      readLive,
      async (operationId) => ({
        operationId,
        snapshotId: SYNTHETIC_SNAPSHOT_ID,
        submittedCount: 1,
        confirmedNetChangedCount: 1,
        items: [
          { id: "strict-a", status: "unchanged" },
          { id: "strict-b", status: "confirmed" },
        ],
      }),
    );
    expect(validOrderAB).toEqual([
      {
        id: "strict-b",
        name: "strict-b",
        status: "confirmed",
        target: "codex",
      },
    ]);

    const validOrderBA = await reconcilePendingAssignment(
      reconstructed.plan,
      reconstructed.pendingIds,
      readLive,
      async (operationId) => ({
        operationId,
        snapshotId: SYNTHETIC_SNAPSHOT_ID,
        submittedCount: 1,
        confirmedNetChangedCount: 1,
        items: [
          { id: "strict-b", status: "confirmed" },
          { id: "strict-a", status: "unchanged" },
        ],
      }),
    );
    expect(validOrderBA).toEqual([
      {
        id: "strict-b",
        name: "strict-b",
        status: "confirmed",
        target: "codex",
      },
    ]);
  });

  it("[#499 AC2] tracks exact submitted batch IDs excluding pre-filtered read_only and non-verifyLiveState unchanged items", async () => {
    const initialItems = [
      makeReproItem({
        id: "pre-ro",
        apps: { codex: false },
        readOnlyTargets: ["codex"],
      }),
      makeReproItem({
        id: "pre-same-unverified",
        apps: { codex: true },
        verifyLiveState: false,
      }),
      makeReproItem({
        id: "submitted-same",
        apps: { codex: true },
        verifyLiveState: true,
      }),
      makeReproItem({
        id: "submitted-change",
        apps: { codex: false },
        verifyLiveState: true,
      }),
    ];
    let live = structuredClone(initialItems);
    let readCalls = 0;

    await bulkAssignmentApi.runTrackedBulkAssignmentExecution({
      kind: "MCP",
      plan: makeReproPlan(initialItems, "codex", true, "op-exact-submitted"),
      execute: async (plan, onResult) => {
        await executeBatchAssignmentWithSnapshot(
          plan,
          async () => {
            readCalls += 1;
            if (readCalls === 2) {
              throw new Error("readback error");
            }
            return structuredClone(live);
          },
          async (args) => {
            expect([...args.ids].sort()).toEqual([
              "submitted-change",
              "submitted-same",
            ]);
            live = live.map((entry) =>
              entry.id === "submitted-change"
                ? { ...entry, apps: { ...entry.apps, codex: true } }
                : entry,
            );
            return {
              contractVersion: 2,
              operationId: args.operationId,
              snapshotId: SYNTHETIC_SNAPSHOT_ID,
              submittedCount: 1,
              confirmedNetChangedCount: 1,
              items: [
                { id: "submitted-same", status: "unchanged" as const },
                { id: "submitted-change", status: "confirmed" as const },
              ],
            };
          },
          onResult,
        );
      },
    });

    const locks = Object.values(
      bulkAssignmentApi.getBulkAssignmentPendingLocksSnapshot(),
    );
    expect(locks.map((lock) => lock.itemId)).toEqual(["submitted-change"]);
    const [batch] =
      bulkAssignmentApi.reconstructBulkAssignmentVerificationPlans(
        locks,
        structuredClone(live),
      );
    expect(batch?.pendingIds).toEqual(["submitted-change"]);

    // Receipt containing unsubmitted pre-filtered ID must be rejected as unexpected.
    const withUnsubmittedId = await reconcilePendingAssignment(
      batch!.plan,
      batch!.pendingIds,
      async () => structuredClone(live),
      async (operationId) => ({
        operationId,
        snapshotId: SYNTHETIC_SNAPSHOT_ID,
        submittedCount: 1,
        confirmedNetChangedCount: 1,
        items: [
          { id: "pre-same-unverified", status: "unchanged" },
          { id: "submitted-same", status: "unchanged" },
          { id: "submitted-change", status: "confirmed" },
        ],
      }),
    );
    expect(withUnsubmittedId[0]).toMatchObject({
      id: "submitted-change",
      status: "pending_verification",
      verificationReason: "response_lost",
    });

    // Receipt matching exact submitted subset [submitted-same, submitted-change] succeeds.
    const exactSubmitted = await reconcilePendingAssignment(
      batch!.plan,
      batch!.pendingIds,
      async () => structuredClone(live),
      async (operationId) => ({
        operationId,
        snapshotId: SYNTHETIC_SNAPSHOT_ID,
        submittedCount: 1,
        confirmedNetChangedCount: 1,
        items: [
          { id: "submitted-same", status: "unchanged" },
          { id: "submitted-change", status: "confirmed" },
        ],
      }),
    );
    expect(exactSubmitted).toEqual([
      {
        id: "submitted-change",
        name: "submitted-change",
        status: "confirmed",
        target: "codex",
      },
    ]);
  });

  it("[#499 AC2] preserves full batch IDs across multi-round partial unlock, same-dialog reconciliation without verifyLiveState, and rejects conflicting lock batch metadata", async () => {
    // 1. Multi-round partial unlock across two close/reopen cycles: [a unchanged, b changed, c changed].
    {
      const user = userEvent.setup();
      const initialItems = [
        makeReproItem({
          id: "multi-a",
          apps: { codex: true },
          verifyLiveState: true,
        }),
        makeReproItem({
          id: "multi-b",
          apps: { codex: false },
          verifyLiveState: true,
        }),
        makeReproItem({
          id: "multi-c",
          apps: { codex: false },
          verifyLiveState: true,
        }),
      ];
      let live = structuredClone(initialItems);
      let readCalls = 0;
      let queryRound = 0;

      const onExecute = vi.fn<
        (
          plan: BulkAssignmentPlan,
          onResult: (result: BulkAssignmentResult) => void,
        ) => Promise<void>
      >(async (plan, onResult) => {
        await executeBatchAssignmentWithSnapshot(
          plan,
          async () => {
            readCalls += 1;
            if (readCalls === 2) {
              throw new Error("readback fail");
            }
            return structuredClone(live);
          },
          async (args) => {
            live = live.map((entry) =>
              entry.id === "multi-b" || entry.id === "multi-c"
                ? { ...entry, apps: { ...entry.apps, codex: true } }
                : entry,
            );
            return {
              contractVersion: 2,
              operationId: args.operationId,
              snapshotId: SYNTHETIC_SNAPSHOT_ID,
              submittedCount: 2,
              confirmedNetChangedCount: 2,
              items: [
                { id: "multi-a", status: "unchanged" as const },
                { id: "multi-b", status: "confirmed" as const },
                { id: "multi-c", status: "confirmed" as const },
              ],
            };
          },
          onResult,
        );
      });

      const onVerifyPending = vi.fn(
        (plan: BulkAssignmentPlan, pendingIds: readonly string[]) =>
          reconcilePendingAssignment(
            plan,
            pendingIds,
            async () => structuredClone(live),
            async (operationId) => {
              queryRound += 1;
              if (queryRound === 1) {
                return {
                  operationId,
                  snapshotId: SYNTHETIC_SNAPSHOT_ID,
                  submittedCount: 2,
                  confirmedNetChangedCount: 1,
                  pendingVerificationCount: 1,
                  items: [
                    { id: "multi-a", status: "unchanged" as const },
                    { id: "multi-b", status: "confirmed" as const },
                    {
                      id: "multi-c",
                      status: "pending_verification" as const,
                      verificationReason: "submitted_readback_failed" as const,
                    },
                  ],
                };
              }
              return {
                operationId,
                snapshotId: SYNTHETIC_SNAPSHOT_ID,
                submittedCount: 2,
                confirmedNetChangedCount: 2,
                items: [
                  { id: "multi-a", status: "unchanged" as const },
                  { id: "multi-b", status: "confirmed" as const },
                  { id: "multi-c", status: "confirmed" as const },
                ],
              };
            },
          ),
      );

      render(
        <ReopenableBulkDialogHarness
          kind="MCP"
          items={initialItems}
          onExecute={onExecute}
          onVerifyPending={onVerifyPending}
        />,
      );

      await user.selectOptions(
        screen.getByRole("combobox", { name: "目标软件" }),
        "codex",
      );
      await user.click(screen.getByRole("button", { name: "选择筛选结果" }));
      await user.click(screen.getByRole("button", { name: "预览所选 · 3" }));
      await user.click(screen.getByRole("button", { name: "确认执行 · 2" }));
      await waitFor(() =>
        expect(screen.getByRole("button", { name: "刷新核对" })).toBeEnabled(),
      );

      // Reopen #1: reconcile unlocks multi-b, keeps multi-c locked.
      await user.click(screen.getByRole("button", { name: "关闭" }));
      await user.click(
        screen.getByRole("button", { name: "重新打开批量分配" }),
      );
      await user.selectOptions(
        screen.getByRole("combobox", { name: "目标软件" }),
        "codex",
      );
      await user.click(screen.getByRole("button", { name: "刷新核对" }));
      await waitFor(() => expect(onVerifyPending).toHaveBeenCalledTimes(1));
      await waitFor(() =>
        expect(
          screen.getByRole("checkbox", { name: "选择 multi-b" }),
        ).toBeEnabled(),
      );
      expect(
        screen.getByRole("checkbox", { name: "选择 multi-c" }),
      ).toBeDisabled();

      // Reopen #2: multi-c alone still validates full original [multi-a, multi-b, multi-c] receipt and unlocks.
      await user.click(screen.getByRole("button", { name: "关闭" }));
      await user.click(
        screen.getByRole("button", { name: "重新打开批量分配" }),
      );
      await user.selectOptions(
        screen.getByRole("combobox", { name: "目标软件" }),
        "codex",
      );
      await user.click(screen.getByRole("button", { name: "刷新核对" }));
      await waitFor(() => expect(onVerifyPending).toHaveBeenCalledTimes(2));
      expect(onVerifyPending.mock.calls[1]?.[1]).toEqual(["multi-c"]);
      await waitFor(() =>
        expect(
          screen.getByRole("checkbox", { name: "选择 multi-c" }),
        ).toBeEnabled(),
      );
      expect(
        Object.keys(bulkAssignmentApi.getBulkAssignmentPendingLocksSnapshot()),
      ).toHaveLength(0);
    }

    // 2. Same-dialog reconcile when unchanged item lacked verifyLiveState (never submitted to mutateBatch).
    {
      const sameDialogItems = [
        makeReproItem({
          id: "same-only-local",
          apps: { codex: true },
          verifyLiveState: false,
        }),
        makeReproItem({
          id: "same-submitted-b",
          apps: { codex: false },
        }),
      ];
      let live = structuredClone(sameDialogItems);
      let reads = 0;
      const fullPlan = makeReproPlan(
        sameDialogItems,
        "codex",
        true,
        "op-same-dialog-unverified",
      );
      const outcome = await executeBatchAssignmentWithSnapshot(
        fullPlan,
        async () => {
          reads += 1;
          if (reads === 2) throw new Error("readback fail");
          return structuredClone(live);
        },
        async (args) => {
          expect(args.ids).toEqual(["same-submitted-b"]);
          live = live.map((entry) =>
            entry.id === "same-submitted-b"
              ? { ...entry, apps: { ...entry.apps, codex: true } }
              : entry,
          );
          return {
            contractVersion: 2,
            operationId: args.operationId,
            snapshotId: SYNTHETIC_SNAPSHOT_ID,
            submittedCount: 1,
            confirmedNetChangedCount: 1,
            items: [{ id: "same-submitted-b", status: "confirmed" as const }],
          };
        },
      );
      expect(
        outcome.results.find((entry) => entry.id === "same-submitted-b")
          ?.status,
      ).toBe("pending_verification");

      const validSameDialog = await reconcilePendingAssignment(
        fullPlan,
        ["same-submitted-b"],
        async () => structuredClone(live),
        async (operationId) => ({
          operationId,
          snapshotId: SYNTHETIC_SNAPSHOT_ID,
          submittedCount: 1,
          confirmedNetChangedCount: 1,
          items: [{ id: "same-submitted-b", status: "confirmed" }],
        }),
      );
      expect(validSameDialog).toEqual([
        {
          id: "same-submitted-b",
          name: "same-submitted-b",
          status: "confirmed",
          target: "codex",
        },
      ]);
    }

    // 3. Conflicting batchItemIds between locks in the same operationId group must reject receipt confirmation.
    {
      const itemB = makeReproItem({ id: "conflict-b", apps: { codex: false } });
      const itemC = makeReproItem({ id: "conflict-c", apps: { codex: false } });
      const live = [
        makeReproItem({ id: "conflict-b", apps: { codex: true } }),
        makeReproItem({ id: "conflict-c", apps: { codex: true } }),
      ];
      const lockB: bulkAssignmentApi.BulkAssignmentPendingLock = {
        ...bulkAssignmentApi.createBulkAssignmentPendingLock(
          "MCP",
          makeReproPlan([itemB, itemC], "codex", true, "op-conflict-meta"),
          itemB,
          "submitted_readback_failed",
        ),
        batchItemIds: ["conflict-a", "conflict-b", "conflict-c"],
      };
      const lockC: bulkAssignmentApi.BulkAssignmentPendingLock = {
        ...bulkAssignmentApi.createBulkAssignmentPendingLock(
          "MCP",
          makeReproPlan([itemB, itemC], "codex", true, "op-conflict-meta"),
          itemC,
          "submitted_readback_failed",
        ),
        batchItemIds: ["conflict-b", "conflict-c"],
      };
      const [batch] =
        bulkAssignmentApi.reconstructBulkAssignmentVerificationPlans(
          [lockB, lockC],
          live,
        );
      const reconciled = await reconcilePendingAssignment(
        batch!.plan,
        batch!.pendingIds,
        async () => structuredClone(live),
        async (operationId) => ({
          operationId,
          snapshotId: SYNTHETIC_SNAPSHOT_ID,
          submittedCount: 2,
          confirmedNetChangedCount: 2,
          items: [
            { id: "conflict-b", status: "confirmed" },
            { id: "conflict-c", status: "confirmed" },
          ],
        }),
      );
      expect(
        reconciled.map((entry) => [
          entry.id,
          entry.status,
          entry.verificationReason,
        ]),
      ).toEqual([
        ["conflict-b", "pending_verification", "response_lost"],
        ["conflict-c", "pending_verification", "response_lost"],
      ]);
    }
  });
});
