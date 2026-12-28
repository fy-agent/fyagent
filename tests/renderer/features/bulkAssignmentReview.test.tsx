import {
  act,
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
  analyzeBulkAssignmentPlan,
  executeBatchAssignmentWithSnapshot,
  executeBulkAssignment,
  getBulkAssignmentPendingLocksSnapshot,
  reconcilePendingAssignment,
  resetBulkAssignmentPendingLocks,
  resolveUndoToastForBulkAssignment,
} = bulkAssignmentApi;

const SYNTHETIC_SNAPSHOT_ID = "66666666-6666-4666-8666-666666666666";

afterEach(() => {
  cleanup();
  resetBulkAssignmentPendingLocks();
});

interface SyntheticItemInput {
  preconfiguredTargets?: string[];
  id: string;
  name?: string;
  identity?: string;
  version?: string;
  apps?: Record<string, boolean | undefined>;
  readOnly?: boolean;
  readOnlyTargets?: readonly string[];
  allowAdoption?: boolean;
  readbackIdentity?: string;
}

function makeItem(input: SyntheticItemInput): BulkAssignmentItem {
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
        kind: "synthetic-review",
      }),
    ...(input.version !== undefined ? { version: input.version } : {}),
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
    ...(input.allowAdoption !== undefined
      ? { allowAdoption: input.allowAdoption }
      : {}),
    ...(input.readbackIdentity !== undefined
      ? { readbackIdentity: input.readbackIdentity }
      : {}),
  };
}

function makePlan(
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

function createDeferred<T>() {
  let resolve!: (value: T | PromiseLike<T>) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((nextResolve, nextReject) => {
    resolve = nextResolve;
    reject = nextReject;
  });
  return { promise, resolve, reject };
}

describe("BulkAssignment #499 independent review Batch 1", () => {
  it("[B1-1] marks initial pre-read throw before mutate as uncommitted failed, leaves zero pending locks, and allows immediate retry", async () => {
    const user = userEvent.setup();
    const planned = [makeItem({ id: "pre-read-a", apps: { codex: false } })];
    const plan = makePlan(planned, "codex", true, "op-pre-read-fail");
    const mutateBatch = vi.fn(async () => ({
      contractVersion: 2,
      operationId: "op-pre-read-fail",
      snapshotId: SYNTHETIC_SNAPSHOT_ID,
      items: [{ id: "pre-read-a", status: "confirmed" as const }],
    }));

    // 1. Pure batch helper catches initial pre-read throw before mutateBatch.
    const outcome = await executeBatchAssignmentWithSnapshot(
      plan,
      async () => {
        throw new Error("initial pre-read failed");
      },
      mutateBatch,
    );
    expect(mutateBatch).not.toHaveBeenCalled();
    expect(outcome.submittedCount).toBe(0);
    expect(outcome.confirmedNetChangedCount).toBe(0);
    expect(outcome.pendingVerificationCount).toBe(0);
    expect(outcome.failedCount).toBe(1);
    expect(outcome.snapshotId).toBeNull();
    expect(outcome.committedSnapshotId).toBeNull();
    expect(outcome.canNotifyUndo).toBe(false);
    expect(outcome.results[0]).toMatchObject({
      id: "pre-read-a",
      status: "failed",
    });

    // 2. Sequential helper also catches initial pre-read throw before mutate.
    const mutateSingle = vi.fn(async () => true);
    const seqResults = await executeBulkAssignment(
      plan,
      async () => {
        throw new Error("initial pre-read failed");
      },
      mutateSingle,
    );
    expect(mutateSingle).not.toHaveBeenCalled();
    expect(seqResults[0]).toMatchObject({
      id: "pre-read-a",
      status: "failed",
    });

    // 3. Dialog wired to executeBatchAssignmentWithSnapshot shows uncommitted text, does not lock, and allows retry.
    let attempt = 0;
    let live = structuredClone(planned);
    const onExecute = vi.fn(
      async (
        submittedPlan: BulkAssignmentPlan,
        onResult: (result: BulkAssignmentResult) => void,
      ) => {
        attempt += 1;
        await executeBatchAssignmentWithSnapshot(
          submittedPlan,
          async () => {
            if (attempt === 1) {
              throw new Error("initial pre-read transient error");
            }
            return structuredClone(live);
          },
          async (args) => {
            live = live.map((entry) =>
              args.ids.includes(entry.id)
                ? {
                    ...entry,
                    apps: { ...entry.apps, [args.target]: args.enabled },
                  }
                : entry,
            );
            return {
              contractVersion: 2,
              operationId: args.operationId,
              snapshotId: SYNTHETIC_SNAPSHOT_ID,
              items: args.ids.map((id) => ({
                id,
                status: "confirmed" as const,
              })),
            };
          },
          onResult,
        );
      },
    );

    render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={planned}
        onClose={vi.fn()}
        onExecute={onExecute}
      />,
    );

    await user.selectOptions(
      screen.getByRole("combobox", { name: "目标软件" }),
      "codex",
    );
    await user.click(screen.getByRole("checkbox", { name: "选择 pre-read-a" }));
    await user.click(screen.getByRole("button", { name: "预览所选 · 1" }));
    await user.click(screen.getByRole("button", { name: "确认执行 · 1" }));

    const card = screen.getByRole("article");
    expect(await within(card).findByText(/未提交/)).toBeInTheDocument();
    expect(screen.queryByText(/待核对/)).not.toBeInTheDocument();
    expect(Object.keys(getBulkAssignmentPendingLocksSnapshot())).toHaveLength(
      0,
    );

    // Retry must be enabled and pre-select the uncommitted row cleanly.
    const retryButton = screen.getByRole("button", {
      name: "选择未完成项重新预览",
    });
    expect(retryButton).toBeEnabled();
    await user.click(retryButton);

    const retryCheckbox = screen.getByRole("checkbox", {
      name: "选择 pre-read-a",
    });
    expect(retryCheckbox).toBeEnabled();
    expect(retryCheckbox).toBeChecked();

    await user.click(screen.getByRole("button", { name: "预览所选 · 1" }));
    await user.click(screen.getByRole("button", { name: "确认执行 · 1" }));
    expect(await screen.findByRole("button", { name: "完成" })).toBeEnabled();
    expect(onExecute).toHaveBeenCalledTimes(2);
  });

  it("[B1-2] locks only net-change rows while in-flight and after lost execution, never locking unchanged or read-only rows", async () => {
    const user = userEvent.setup();
    const items = [
      makeItem({ id: "net-row", apps: { codex: false } }),
      makeItem({ id: "same-row", apps: { codex: true } }),
      makeItem({
        id: "ro-row",
        apps: { codex: false },
        readOnlyTargets: ["codex"],
      }),
    ];
    const gate = createDeferred<void>();
    const onExecute = vi.fn(async () => {
      await gate.promise;
      throw new Error("transport dropped");
    });
    const onVerifyPending = vi.fn(
      async (plan: BulkAssignmentPlan, pendingIds: readonly string[]) =>
        pendingIds.map((id) => ({
          id,
          name: id,
          status: "confirmed" as const,
          target: plan.target,
        })),
    );

    const firstView = render(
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
    await user.click(screen.getByRole("button", { name: "选择筛选结果" }));
    await user.click(screen.getByRole("button", { name: "预览所选 · 3" }));
    await user.click(screen.getByRole("button", { name: "确认执行 · 1" }));

    // Unmount and remount while still in-flight: ONLY net-row is locked.
    firstView.unmount();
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

    expect(
      screen.getByRole("checkbox", { name: "选择 net-row" }),
    ).toBeDisabled();
    expect(
      screen.getByRole("checkbox", { name: "选择 same-row" }),
    ).toBeEnabled();
    expect(screen.getByRole("checkbox", { name: "选择 ro-row" })).toBeEnabled();

    // Now let onExecute reject without row callbacks: ONLY net-row transitions to pending lock.
    await act(async () => {
      gate.resolve();
      await Promise.resolve();
      await Promise.resolve();
    });

    await waitFor(() =>
      expect(
        Object.values(getBulkAssignmentPendingLocksSnapshot()).map(
          (lock) => lock.itemId,
        ),
      ).toEqual(["net-row"]),
    );
    expect(
      screen.getByRole("checkbox", { name: "选择 net-row" }),
    ).toBeDisabled();
    expect(
      screen.getByRole("checkbox", { name: "选择 same-row" }),
    ).toBeEnabled();
    expect(screen.getByRole("checkbox", { name: "选择 ro-row" })).toBeEnabled();

    await user.click(screen.getByRole("button", { name: "刷新核对" }));
    await waitFor(() => expect(onVerifyPending).toHaveBeenCalledTimes(1));
    expect(onVerifyPending.mock.calls[0]?.[1]).toEqual(["net-row"]);
  });

  it("[B1-3] separates in-flight from unknown in memory, refuses unlock/re-submit when first read hangs across remount and queryOperation returns null, and settles when late post-unmount callbacks complete", async () => {
    const user = userEvent.setup();
    const initial = [makeItem({ id: "hang-a", apps: { codex: false } })];
    let live = structuredClone(initial);
    const firstReadGate = createDeferred<BulkAssignmentItem[]>();
    let capturedOpId: string | undefined;

    const mutateBatch = vi.fn(
      async (args: {
        ids: string[];
        target: SkillTargetId;
        enabled: boolean;
        operationId?: string;
      }) => {
        live = live.map((entry) =>
          args.ids.includes(entry.id)
            ? { ...entry, apps: { ...entry.apps, [args.target]: args.enabled } }
            : entry,
        );
        return {
          contractVersion: 2,
          operationId: args.operationId,
          snapshotId: SYNTHETIC_SNAPSHOT_ID,
          items: args.ids.map((id) => ({ id, status: "confirmed" as const })),
        };
      },
    );

    let readCall = 0;
    const onExecute = vi.fn(
      async (
        plan: BulkAssignmentPlan,
        onResult: (result: BulkAssignmentResult) => void,
      ) => {
        capturedOpId = plan.operationId;
        await executeBatchAssignmentWithSnapshot(
          plan,
          async () => {
            readCall += 1;
            if (readCall === 1) {
              return firstReadGate.promise;
            }
            return structuredClone(live);
          },
          mutateBatch,
          onResult,
        );
      },
    );

    const queryOperation = vi.fn(async () => null);
    const onVerifyPending = vi.fn(
      (plan: BulkAssignmentPlan, pendingIds: readonly string[]) =>
        reconcilePendingAssignment(
          plan,
          pendingIds,
          async () => structuredClone(live),
          queryOperation,
        ),
    );

    const firstView = render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={initial}
        onClose={vi.fn()}
        onExecute={onExecute}
        onVerifyPending={onVerifyPending}
      />,
    );

    await user.selectOptions(
      screen.getByRole("combobox", { name: "目标软件" }),
      "codex",
    );
    await user.click(screen.getByRole("checkbox", { name: "选择 hang-a" }));
    await user.click(screen.getByRole("button", { name: "预览所选 · 1" }));
    await user.click(screen.getByRole("button", { name: "确认执行 · 1" }));

    expect(onExecute).toHaveBeenCalledTimes(1);
    expect(mutateBatch).not.toHaveBeenCalled();
    expect(capturedOpId).toBeTruthy();

    // In-flight must be separated from settled unknown pending locks.
    expect(Object.keys(getBulkAssignmentPendingLocksSnapshot())).toHaveLength(
      0,
    );

    // Unmount old dialog while first read() is still hanging, then mount a fresh dialog window.
    firstView.unmount();
    render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={initial}
        onClose={vi.fn()}
        onExecute={onExecute}
        onVerifyPending={onVerifyPending}
      />,
    );
    await user.selectOptions(
      screen.getByRole("combobox", { name: "目标软件" }),
      "codex",
    );

    const remountedBox = screen.getByRole("checkbox", { name: "选择 hang-a" });
    expect(remountedBox).toBeDisabled();
    expect(screen.getByRole("button", { name: "预览所选 · 0" })).toBeDisabled();

    // Even if read-only verification runs while opId is not yet known on backend (queryOperation -> null),
    // the in-flight item MUST NOT unlock or allow duplicate submission.
    const verifyBtn = screen.queryByRole("button", { name: "刷新核对" });
    if (verifyBtn) {
      await user.click(verifyBtn);
    }
    const directReconcile = await reconcilePendingAssignment(
      makePlan(initial, "codex", true, capturedOpId),
      ["hang-a"],
      async () => structuredClone(live),
      queryOperation,
    );
    expect(directReconcile[0]?.status).toBe("pending_verification");
    expect(remountedBox).toBeDisabled();
    expect(onExecute).toHaveBeenCalledTimes(1);

    // Now unblock the hanging initial read(): onExecute completes AFTER old dialog unmounted.
    // The real receipt must still settle the in-flight lock without leaking into pendingLocks.
    await act(async () => {
      firstReadGate.resolve(structuredClone(initial));
      await Promise.resolve();
      await Promise.resolve();
      await Promise.resolve();
      await Promise.resolve();
    });

    await waitFor(() => expect(remountedBox).toBeEnabled());
    expect(mutateBatch).toHaveBeenCalledTimes(1);
    expect(Object.keys(getBulkAssignmentPendingLocksSnapshot())).toHaveLength(
      0,
    );
    expect(onExecute).toHaveBeenCalledTimes(1);
  });

  it("[B1-4] settles late post-unmount conflict + lost receipts accurately and prevents blind replay during subsequent read-only verification", async () => {
    const user = userEvent.setup();
    const initial = [
      makeItem({ id: "late-conflict", apps: { codex: false } }),
      makeItem({ id: "late-lost", apps: { codex: false } }),
    ];
    const gate = createDeferred<void>();
    let capturedOpId: string | undefined;

    const onExecute = vi.fn(
      async (
        plan: BulkAssignmentPlan,
        onResult: (result: BulkAssignmentResult) => void,
      ) => {
        capturedOpId = plan.operationId;
        await gate.promise;
        // Arrives AFTER the original dialog already unmounted:
        // late-conflict has a real conflict receipt; late-lost is omitted (response lost).
        onResult({
          id: "late-conflict",
          name: "late-conflict",
          status: "conflict",
          target: plan.target,
        });
      },
    );

    const onVerifyPending = vi.fn(
      async (plan: BulkAssignmentPlan, pendingIds: readonly string[]) =>
        reconcilePendingAssignment(
          plan,
          pendingIds,
          async () => [
            makeItem({ id: "late-conflict", apps: { codex: false } }),
            // External drift on late-lost while backend has no receipt for opId.
            makeItem({ id: "late-lost", apps: { codex: true } }),
          ],
          async () => null,
        ),
    );

    const firstView = render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={initial}
        onClose={vi.fn()}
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
    await user.click(screen.getByRole("button", { name: "确认执行 · 2" }));

    firstView.unmount();
    render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={initial}
        onClose={vi.fn()}
        onExecute={onExecute}
        onVerifyPending={onVerifyPending}
      />,
    );
    await user.selectOptions(
      screen.getByRole("combobox", { name: "目标软件" }),
      "codex",
    );

    // Resolve onExecute AFTER unmount.
    await act(async () => {
      gate.resolve();
      await Promise.resolve();
      await Promise.resolve();
    });

    // late-conflict settled -> NOT in pendingLocks; late-lost lost -> moved to pendingLocks.
    await waitFor(() =>
      expect(
        Object.values(getBulkAssignmentPendingLocksSnapshot()).map(
          (lock) => lock.itemId,
        ),
      ).toEqual(["late-lost"]),
    );
    expect(
      screen.getByRole("checkbox", { name: "选择 late-conflict" }),
    ).toBeEnabled();
    expect(
      screen.getByRole("checkbox", { name: "选择 late-lost" }),
    ).toBeDisabled();

    // Read-only verification only checks late-lost with original opId, never replays onExecute.
    await user.click(screen.getByRole("button", { name: "刷新核对" }));
    await waitFor(() => expect(onVerifyPending).toHaveBeenCalledTimes(1));
    expect(onVerifyPending.mock.calls[0]?.[0].operationId).toBe(capturedOpId);
    expect(onVerifyPending.mock.calls[0]?.[1]).toEqual(["late-lost"]);
    expect(onExecute).toHaveBeenCalledTimes(1);
    await waitFor(() =>
      expect(
        screen.getByRole("checkbox", { name: "选择 late-lost" }),
      ).toBeEnabled(),
    );
    expect(
      screen.getByRole("checkbox", { name: "选择 late-lost" }),
    ).not.toBeChecked();
  });

  it("[B1-5] rejects contradictory summary counts (e.g. single confirmed item with conflictCount=1, failedCount=1, or pendingVerificationCount=1) and suppresses completion and undo", async () => {
    for (const extraCounts of [
      { conflictCount: 1 },
      { failedCount: 1 },
      { pendingVerificationCount: 1 },
    ]) {
      const baseline = [makeItem({ id: "row-1", apps: { codex: false } })];
      let live = structuredClone(baseline);
      const plan = makePlan(baseline, "codex", true, "op-summary-contra");

      const outcome = await executeBatchAssignmentWithSnapshot(
        plan,
        async () => structuredClone(live),
        async () => {
          live = [makeItem({ id: "row-1", apps: { codex: true } })];
          return {
            contractVersion: 2,
            operationId: "op-summary-contra",
            snapshotId: SYNTHETIC_SNAPSHOT_ID,
            ...extraCounts,
            items: [{ id: "row-1", status: "confirmed" as const }],
          };
        },
      );

      expect(outcome.results[0]).toMatchObject({
        id: "row-1",
        status: "pending_verification",
        verificationReason: "response_lost",
      });
      expect(outcome.confirmedNetChangedCount).toBe(0);
      expect(outcome.submittedCount).toBe(0);
      expect(outcome.snapshotId).toBeNull();
      expect(outcome.committedSnapshotId).toBeNull();
      expect(outcome.canNotifyUndo).toBe(false);
      expect(
        resolveUndoToastForBulkAssignment(plan, outcome, "MCP"),
      ).toBeNull();
    }

    // Legacy/summary-only response without items carrying conflictCount=1 must also never confirm or notify undo.
    {
      const baseline = [makeItem({ id: "row-legacy", apps: { codex: false } })];
      let live = structuredClone(baseline);
      const plan = makePlan(baseline, "codex", true);
      const outcome = await executeBatchAssignmentWithSnapshot(
        plan,
        async () => structuredClone(live),
        async () => {
          live = [makeItem({ id: "row-legacy", apps: { codex: true } })];
          return {
            snapshotId: SYNTHETIC_SNAPSHOT_ID,
            conflictCount: 1,
          };
        },
      );
      expect(outcome.results[0]?.status).toBe("pending_verification");
      expect(outcome.confirmedNetChangedCount).toBe(0);
      expect(outcome.snapshotId).toBeNull();
      expect(outcome.canNotifyUndo).toBe(false);
    }

    // Reconcile receipt with contradictory conflictCount=1 alongside single confirmed item must stay pending.
    {
      const baseline = [makeItem({ id: "row-rec", apps: { codex: false } })];
      const plan = makePlan(baseline, "codex", true, "op-rec-contra");
      const reconciled = await reconcilePendingAssignment(
        plan,
        ["row-rec"],
        async () => [makeItem({ id: "row-rec", apps: { codex: true } })],
        async (operationId) =>
          ({
            operationId,
            snapshotId: SYNTHETIC_SNAPSHOT_ID,
            conflictCount: 1,
            items: [{ id: "row-rec", status: "confirmed" as const }],
          }) as bulkAssignmentApi.BackendOperationReconciliationReceipt,
      );
      expect(reconciled[0]).toMatchObject({
        id: "row-rec",
        status: "pending_verification",
        verificationReason: "response_lost",
      });
    }
  });

  it("[B1-6] merges duplicate IDs only when completely identical and excludes conflicting duplicates (readOnly/version/identity) as one conflict row across preview, dialog, execute, and reconcile", async () => {
    const user = userEvent.setup();

    // 1. Completely identical duplicates merge cleanly.
    const identicalA = makeItem({
      id: "same-dup",
      version: "v1",
      apps: { codex: false },
    });
    const identicalPreview = analyzeBulkAssignmentPlan(
      [identicalA, structuredClone(identicalA)],
      "codex",
      true,
    );
    expect(identicalPreview.totalCount).toBe(1);
    expect(identicalPreview.netChangeCount).toBe(1);

    // 2. Conflicting duplicates (version, readOnly, identity) collapse into ONE conflict row and are excluded.
    const dupV1 = makeItem({
      id: "dup-ver",
      version: "v1",
      apps: { codex: false },
    });
    const dupV2 = makeItem({
      id: "dup-ver",
      version: "v2",
      apps: { codex: false },
    });
    const dupRo1 = makeItem({
      id: "dup-ro",
      readOnly: false,
      apps: { codex: false },
    });
    const dupRo2 = makeItem({
      id: "dup-ro",
      readOnly: true,
      apps: { codex: false },
    });
    const dupId1 = makeItem({
      id: "dup-ident",
      identity: "id-a",
      apps: { codex: false },
    });
    const dupId2 = makeItem({
      id: "dup-ident",
      identity: "id-b",
      apps: { codex: false },
    });
    const cleanRow = makeItem({
      id: "clean-row",
      version: "v1",
      apps: { codex: false },
    });

    const mixedPreview = analyzeBulkAssignmentPlan(
      [dupV1, dupV2, dupRo1, dupRo2, dupId1, dupId2, cleanRow],
      "codex",
      true,
    );
    expect(mixedPreview.totalCount).toBe(4);
    expect(mixedPreview.netChangeCount).toBe(1);
    expect(
      mixedPreview.entries.map((entry) => [entry.item.id, entry.state]),
    ).toEqual([
      ["dup-ver", "conflict"],
      ["dup-ro", "conflict"],
      ["dup-ident", "conflict"],
      ["clean-row", "net_change"],
    ]);

    // 3. Dialog renders conflicting duplicate once, disabled & excluded from selection.
    const dialogView = render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={[dupV1, dupV2, cleanRow]}
        onClose={vi.fn()}
        onExecute={vi.fn(async () => {})}
      />,
    );
    expect(screen.getAllByText("dup-ver")).toHaveLength(1);
    const conflictCheckbox = screen.getByRole("checkbox", {
      name: "选择 dup-ver",
    });
    expect(conflictCheckbox).toBeDisabled();
    await user.click(screen.getByRole("button", { name: "选择筛选结果" }));
    expect(conflictCheckbox).not.toBeChecked();
    expect(
      screen.getByRole("checkbox", { name: "选择 clean-row" }),
    ).toBeChecked();
    expect(screen.getByRole("button", { name: "预览所选 · 1" })).toBeEnabled();
    dialogView.unmount();

    // 4. executeBatchAssignmentWithSnapshot: conflicting duplicate in read() must NOT take first entry!
    const liveAfter = [
      dupV1,
      dupV2,
      { ...cleanRow, apps: { ...cleanRow.apps, codex: true } },
    ];
    const mutateBatch = vi.fn(
      async (args: { ids: string[]; operationId?: string }) => ({
        contractVersion: 2,
        operationId: args.operationId,
        snapshotId: SYNTHETIC_SNAPSHOT_ID,
        items: args.ids.map((id) => ({ id, status: "confirmed" as const })),
      }),
    );
    let batchReads = 0;
    const batchOutcome = await executeBatchAssignmentWithSnapshot(
      makePlan([dupV1, cleanRow], "codex", true, "op-dup-read"),
      async () => {
        batchReads += 1;
        return batchReads === 1
          ? [dupV1, dupV2, cleanRow]
          : structuredClone(liveAfter);
      },
      mutateBatch,
    );
    expect(mutateBatch).toHaveBeenCalledTimes(1);
    expect(mutateBatch.mock.calls[0]?.[0].ids).toEqual(["clean-row"]);
    expect(batchOutcome.results.map((r) => [r.id, r.status])).toEqual([
      ["dup-ver", "conflict"],
      ["clean-row", "confirmed"],
    ]);

    // 5. Post-write readback with conflicting duplicates must mark conflict, never confirm first entry.
    let rbReads = 0;
    const rbOutcome = await executeBatchAssignmentWithSnapshot(
      makePlan([cleanRow], "codex", true, "op-dup-rb"),
      async () => {
        rbReads += 1;
        if (rbReads === 1) return [cleanRow];
        return [
          { ...cleanRow, apps: { ...cleanRow.apps, codex: true } },
          {
            ...cleanRow,
            apps: { ...cleanRow.apps, codex: true },
            readOnlyTargets: ["codex"],
          },
        ];
      },
      async (args) => ({
        contractVersion: 2,
        operationId: args.operationId,
        snapshotId: SYNTHETIC_SNAPSHOT_ID,
        items: [{ id: "clean-row", status: "confirmed" }],
      }),
    );
    expect(rbOutcome.results[0]?.status).toBe("conflict");
    expect(rbOutcome.confirmedNetChangedCount).toBe(0);
    expect(rbOutcome.canNotifyUndo).toBe(false);

    // 6. reconcilePendingAssignment with conflicting duplicate in fresh read must return conflict.
    const reconciled = await reconcilePendingAssignment(
      makePlan([cleanRow], "codex", true, "op-dup-rec"),
      ["clean-row"],
      async () => [
        { ...cleanRow, apps: { ...cleanRow.apps, codex: true } },
        { ...cleanRow, version: "v2", apps: { ...cleanRow.apps, codex: true } },
      ],
      async (operationId) => ({
        operationId,
        snapshotId: SYNTHETIC_SNAPSHOT_ID,
        items: [{ id: "clean-row", status: "confirmed" }],
      }),
    );
    expect(reconciled[0]?.status).toBe("conflict");

    // 7. executeBulkAssignment with conflicting duplicate in read() must not take first entry or mutate it.
    const seqMutate = vi.fn(async () => true);
    const seqResults = await executeBulkAssignment(
      makePlan([dupV1], "codex", true),
      async () => [dupV1, dupV2],
      seqMutate,
    );
    expect(seqMutate).not.toHaveBeenCalled();
    expect(seqResults).toHaveLength(1);
    expect(seqResults[0]?.status).toBe("conflict");
  });

  it("[B1-7] invalidates preview on parent row identity, version, readOnly, deletion, or install-state change and prunes stale/deleted selections & checks version drift", async () => {
    const user = userEvent.setup();
    const itemA = makeItem({
      id: "alpha",
      version: "v1",
      apps: { codex: false },
    });
    const itemB = makeItem({
      id: "beta",
      version: "v1",
      apps: { codex: false },
    });
    const onExecute = vi.fn(async () => {});

    const { rerender } = render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={[itemA, itemB]}
        targetInstallStates={{ codex: true }}
        onClose={vi.fn()}
        onExecute={onExecute}
      />,
    );

    await user.click(screen.getByRole("button", { name: "选择筛选结果" }));
    await user.click(screen.getByRole("button", { name: "预览所选 · 2" }));
    expect(screen.getByRole("button", { name: "确认执行 · 2" })).toBeEnabled();

    // 1. Version change during preview (v1 -> v2, then flicker back to v1) must invalidate preview.
    rerender(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={[{ ...itemA, version: "v2" }, itemB]}
        targetInstallStates={{ codex: true }}
        onClose={vi.fn()}
        onExecute={onExecute}
      />,
    );
    expect(screen.getByRole("button", { name: "确认执行 · 2" })).toBeDisabled();
    expect(screen.getByText(/当前预览已失效/)).toBeInTheDocument();

    rerender(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={[itemA, itemB]}
        targetInstallStates={{ codex: true }}
        onClose={vi.fn()}
        onExecute={onExecute}
      />,
    );
    expect(screen.getByRole("button", { name: "确认执行 · 2" })).toBeDisabled();
    expect(onExecute).not.toHaveBeenCalled();

    // Returning to selection after version change drops alpha (whose version changed) while keeping beta.
    await user.click(screen.getByRole("button", { name: "重新选择" }));
    expect(
      screen.getByRole("checkbox", { name: "选择 alpha" }),
    ).not.toBeChecked();
    expect(screen.getByRole("checkbox", { name: "选择 beta" })).toBeChecked();

    // 2. Identity change during preview invalidates preview.
    await user.click(screen.getByRole("button", { name: "预览所选 · 1" }));
    expect(screen.getByRole("button", { name: "确认执行 · 1" })).toBeEnabled();
    rerender(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={[itemA, { ...itemB, identity: "identity-changed" }]}
        targetInstallStates={{ codex: true }}
        onClose={vi.fn()}
        onExecute={onExecute}
      />,
    );
    expect(screen.getByRole("button", { name: "确认执行 · 1" })).toBeDisabled();
    expect(screen.getByText(/当前预览已失效/)).toBeInTheDocument();

    // 3. Read-only change during preview invalidates preview.
    const itemBNew = { ...itemB, identity: "identity-changed" };
    await user.click(screen.getByRole("button", { name: "重新选择" }));
    expect(
      screen.getByRole("checkbox", { name: "选择 beta" }),
    ).not.toBeChecked();
    await user.click(screen.getByRole("checkbox", { name: "选择 beta" }));
    await user.click(screen.getByRole("button", { name: "预览所选 · 1" }));
    expect(screen.getByRole("button", { name: "确认执行 · 1" })).toBeEnabled();
    rerender(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={[itemA, { ...itemBNew, readOnly: true }]}
        targetInstallStates={{ codex: true }}
        onClose={vi.fn()}
        onExecute={onExecute}
      />,
    );
    expect(screen.getByRole("button", { name: "确认执行 · 1" })).toBeDisabled();

    // 4. Deletion during preview invalidates preview and removes deleted item from selection even if re-added later.
    await user.click(screen.getByRole("button", { name: "重新选择" }));
    await user.click(screen.getByRole("button", { name: "预览所选 · 1" }));
    rerender(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={[itemA]}
        targetInstallStates={{ codex: true }}
        onClose={vi.fn()}
        onExecute={onExecute}
      />,
    );
    expect(screen.getByRole("button", { name: "确认执行 · 1" })).toBeDisabled();
    await user.click(screen.getByRole("button", { name: "重新选择" }));
    rerender(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={[itemA, { ...itemBNew, readOnly: true }]}
        targetInstallStates={{ codex: true }}
        onClose={vi.fn()}
        onExecute={onExecute}
      />,
    );
    expect(
      screen.getByRole("checkbox", { name: "选择 beta" }),
    ).not.toBeChecked();
    expect(onExecute).not.toHaveBeenCalled();

    // 5. Pure pre-read version drift blocks executeBatchAssignmentWithSnapshot and executeBulkAssignment.
    const mutateBatch = vi.fn(async () => ({
      snapshotId: SYNTHETIC_SNAPSHOT_ID,
    }));
    const driftOutcome = await executeBatchAssignmentWithSnapshot(
      makePlan([itemA], "codex", true, "op-ver-drift"),
      async () => [{ ...itemA, version: "v2" }],
      mutateBatch,
    );
    expect(mutateBatch).not.toHaveBeenCalled();
    expect(driftOutcome.results[0]?.status).toBe("drift");

    // 6. Reconcile with queryOperation -> null and external version drift returns conflict (not failed).
    const recVerDrift = await reconcilePendingAssignment(
      makePlan([itemA], "codex", true, "op-rec-ver-drift"),
      ["alpha"],
      async () => [{ ...itemA, version: "v2" }],
      async () => null,
    );
    expect(recVerDrift[0]?.status).toBe("conflict");
  });
});

describe("BulkAssignment #499 independent review Batch 2", () => {
  it("[B2-1] never silently moves selected item to another target on collapse or async install-state update, clears selection/preconfigure on target switch, and never restores hidden selection on unlock", async () => {
    const user = userEvent.setup();
    const items = [
      makeItem({
        id: "item-x",
        apps: { codex: false, claude: false, opencode: false },
      }),
    ];

    // 1. Expand uninstalled targets, pick claude, check item-x + preconfigure, then collapse -> clears selection & preconfigure.
    const collapseView = render(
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

    await user.click(screen.getByRole("button", { name: /展开未安装软件/ }));
    await user.selectOptions(
      screen.getByRole("combobox", { name: "目标软件" }),
      "claude",
    );
    await user.click(screen.getByRole("checkbox", { name: "选择 item-x" }));
    await user.click(screen.getByRole("checkbox", { name: "仅保存预配置" }));
    expect(screen.getByRole("checkbox", { name: "选择 item-x" })).toBeChecked();

    await user.click(screen.getByRole("button", { name: /收起未安装软件/ }));
    expect(screen.getByRole("combobox", { name: "目标软件" })).toHaveValue(
      "codex",
    );
    expect(
      screen.getByRole("checkbox", { name: "选择 item-x" }),
    ).not.toBeChecked();
    expect(screen.getByRole("button", { name: "预览所选 · 0" })).toBeDisabled();

    // Switching target via select also clears old selection and preconfigure opt-in.
    await user.click(screen.getByRole("checkbox", { name: "选择 item-x" }));
    expect(screen.getByRole("checkbox", { name: "选择 item-x" })).toBeChecked();
    await user.selectOptions(
      screen.getByRole("combobox", { name: "目标软件" }),
      "opencode",
    );
    expect(
      screen.getByRole("checkbox", { name: "选择 item-x" }),
    ).not.toBeChecked();
    expect(screen.getByRole("button", { name: "预览所选 · 0" })).toBeDisabled();

    await user.click(screen.getByRole("button", { name: /展开未安装软件/ }));
    await user.selectOptions(
      screen.getByRole("combobox", { name: "目标软件" }),
      "claude",
    );
    expect(
      screen.getByRole("checkbox", { name: "仅保存预配置" }),
    ).not.toBeChecked();
    collapseView.unmount();

    // 2. Async install-state update (claude unknown -> uninstalled) must NOT silently switch selected item-x to codex.
    const asyncView = render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={items}
        targetInstallStates={{ codex: true }}
        onClose={vi.fn()}
        onExecute={vi.fn(async () => {})}
      />,
    );

    await user.selectOptions(
      screen.getByRole("combobox", { name: "目标软件" }),
      "claude",
    );
    await user.click(screen.getByRole("checkbox", { name: "选择 item-x" }));
    expect(screen.getByRole("checkbox", { name: "选择 item-x" })).toBeChecked();

    asyncView.rerender(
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

    // Target MUST remain claude (not silently switched to codex!).
    expect(screen.getByRole("combobox", { name: "目标软件" })).toHaveValue(
      "claude",
    );
    expect(
      screen.getByRole("checkbox", { name: "仅保存预配置" }),
    ).not.toBeChecked();
    asyncView.unmount();

    // 3. Unlocking a pending lock after verification must NEVER restore a hidden checkbox.
    const onVerifyPending = vi.fn(
      async (plan: BulkAssignmentPlan, pendingIds: readonly string[]) =>
        pendingIds.map((id) => ({
          id,
          name: id,
          status: "confirmed" as const,
          target: plan.target,
        })),
    );
    render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={items}
        onClose={vi.fn()}
        onExecute={vi.fn(async () => {})}
        onVerifyPending={onVerifyPending}
      />,
    );

    await user.selectOptions(
      screen.getByRole("combobox", { name: "目标软件" }),
      "codex",
    );
    await user.click(screen.getByRole("checkbox", { name: "选择 item-x" }));
    await user.click(screen.getByRole("button", { name: "预览所选 · 1" }));
    await user.click(screen.getByRole("button", { name: "确认执行 · 1" }));
    await user.click(await screen.findByRole("button", { name: "刷新核对" }));
    await waitFor(() => expect(onVerifyPending).toHaveBeenCalledTimes(1));
    await user.click(screen.getByRole("button", { name: "重新选择" }));

    const afterUnlockBox = screen.getByRole("checkbox", {
      name: "选择 item-x",
    });
    expect(afterUnlockBox).toBeEnabled();
    expect(afterUnlockBox).not.toBeChecked();
    expect(screen.getByRole("button", { name: "预览所选 · 0" })).toBeDisabled();

    // Also verify external pending lock arriving while checked in selection view never restores hidden check on unlock.
    await user.click(afterUnlockBox);
    expect(afterUnlockBox).toBeChecked();
    act(() => {
      bulkAssignmentApi.upsertBulkAssignmentPendingLocks([
        bulkAssignmentApi.createBulkAssignmentPendingLock(
          "MCP",
          makePlan(items, "codex", true, "op-ext-lock"),
          items[0],
          "response_lost",
        ),
      ]);
    });
    expect(afterUnlockBox).toBeDisabled();
    expect(afterUnlockBox).not.toBeChecked();
    await user.click(screen.getByRole("button", { name: "刷新核对" }));
    await waitFor(() => expect(afterUnlockBox).toBeEnabled());
    expect(afterUnlockBox).not.toBeChecked();
  });

  it("[B2-2] accurately indicates hidden selected count even when filter matches other rows", async () => {
    const user = userEvent.setup();
    const items = [
      makeItem({ id: "alpha", apps: { codex: false } }),
      makeItem({ id: "beta", apps: { codex: false } }),
      makeItem({ id: "gamma", apps: { codex: false } }),
    ];

    render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={items}
        onClose={vi.fn()}
        onExecute={vi.fn(async () => {})}
      />,
    );

    await user.click(screen.getByRole("checkbox", { name: "选择 alpha" }));
    await user.click(screen.getByRole("checkbox", { name: "选择 beta" }));

    const searchInput = screen.getByRole("searchbox", { name: "筛选批量资源" });
    await user.type(searchInput, "beta");
    expect(screen.getByText(/已选 2 项.*隐藏 1 项/)).toBeInTheDocument();

    await user.clear(searchInput);
    await user.type(searchInput, "gamma");
    expect(screen.getByText(/已选 2 项.*隐藏 2 项/)).toBeInTheDocument();

    await user.clear(searchInput);
    expect(screen.queryByText(/隐藏 \d+ 项/)).not.toBeInTheDocument();
  });

  it("[B2-3] independently counts submitted-pending vs unknown, failed vs conflict, and unchanged across outcome and dialog summary", async () => {
    const user = userEvent.setup();
    const items = [
      makeItem({ id: "row-confirmed", apps: { codex: false } }),
      makeItem({ id: "row-unchanged", apps: { codex: true } }),
      makeItem({ id: "row-sub-pending", apps: { codex: false } }),
      makeItem({ id: "row-unknown", apps: { codex: false } }),
      makeItem({ id: "row-conflict", apps: { codex: false } }),
      makeItem({ id: "row-failed", apps: { codex: false } }),
    ];

    // 1. Pure BatchAssignmentOutcome carries independent subtype counts.
    let live = structuredClone(items);
    const outcome = await executeBatchAssignmentWithSnapshot(
      makePlan(items, "codex", true, "op-6-buckets"),
      async () => structuredClone(live),
      async () => {
        live = live.map((entry) =>
          entry.id === "row-confirmed"
            ? { ...entry, apps: { ...entry.apps, codex: true } }
            : entry,
        );
        return {
          contractVersion: 2,
          operationId: "op-6-buckets",
          snapshotId: SYNTHETIC_SNAPSHOT_ID,
          items: [
            { id: "row-confirmed", status: "confirmed" },
            {
              id: "row-sub-pending",
              status: "pending_verification",
              verificationReason: "submitted_readback_failed",
            },
            {
              id: "row-unknown",
              status: "pending_verification",
              verificationReason: "response_lost",
            },
            { id: "row-conflict", status: "conflict" },
            { id: "row-failed", status: "failed" },
          ],
        };
      },
    );
    expect(outcome.confirmedNetChangedCount).toBe(1);
    expect(outcome.unchangedCount).toBe(1);
    expect(outcome.pendingVerificationCount).toBe(2);
    expect(
      (outcome as unknown as Record<string, unknown>)
        .submittedReadbackFailedCount,
    ).toBe(1);
    expect(
      (outcome as unknown as Record<string, unknown>).responseLostCount,
    ).toBe(1);
    expect(outcome.conflictCount).toBe(1);
    expect(outcome.failedCount).toBe(1);

    // 2. Dialog renders all six counts independently (separating submitted-pending from unknown).
    const onExecute = vi.fn(
      async (
        _plan: BulkAssignmentPlan,
        onResult: (result: BulkAssignmentResult) => void,
      ) => {
        for (const result of outcome.results) {
          onResult(result);
        }
      },
    );

    render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={items}
        onClose={vi.fn()}
        onExecute={onExecute}
      />,
    );

    await user.selectOptions(
      screen.getByRole("combobox", { name: "目标软件" }),
      "codex",
    );
    await user.click(screen.getByRole("button", { name: "选择筛选结果" }));
    await user.click(screen.getByRole("button", { name: "预览所选 · 6" }));
    await user.click(screen.getByRole("button", { name: "确认执行 · 5" }));

    expect(await screen.findByText(/已确认净变更 1 项/)).toBeInTheDocument();
    expect(screen.getByText(/无需更改 1 项/)).toBeInTheDocument();
    expect(screen.getByText(/已提交待核对 1 项/)).toBeInTheDocument();
    expect(screen.getByText(/结果未知 1 项/)).toBeInTheDocument();
    expect(screen.getByText(/冲突\/只读 1 项|冲突 1 项/)).toBeInTheDocument();
    expect(screen.getByText(/失败 1 项/)).toBeInTheDocument();
  });

  it("[B2-4] offers 仅重试失败项 for mixed failed+conflict and retains per-row results after reopen verification", async () => {
    const user = userEvent.setup();
    const items = [
      makeItem({ id: "mix-ok", apps: { codex: false } }),
      makeItem({ id: "mix-conflict", apps: { codex: false } }),
      makeItem({ id: "mix-failed", apps: { codex: false } }),
    ];

    // 1. Mixed failed + conflict on result view offers 仅重试失败项 selecting ONLY failed row.
    const mixedView = render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={items}
        onClose={vi.fn()}
        onExecute={async (plan, onResult) => {
          onResult({
            id: "mix-ok",
            name: "mix-ok",
            status: "confirmed",
            target: plan.target,
          });
          onResult({
            id: "mix-conflict",
            name: "mix-conflict",
            status: "conflict",
            target: plan.target,
          });
          onResult({
            id: "mix-failed",
            name: "mix-failed",
            status: "failed",
            target: plan.target,
          });
        }}
      />,
    );

    await user.selectOptions(
      screen.getByRole("combobox", { name: "目标软件" }),
      "codex",
    );
    await user.click(screen.getByRole("button", { name: "选择筛选结果" }));
    await user.click(screen.getByRole("button", { name: "预览所选 · 3" }));
    await user.click(screen.getByRole("button", { name: "确认执行 · 3" }));

    const retryFailedOnly = await screen.findByRole("button", {
      name: "仅重试失败项",
    });
    expect(retryFailedOnly).toBeEnabled();
    await user.click(retryFailedOnly);

    expect(
      screen.getByRole("checkbox", { name: "选择 mix-failed" }),
    ).toBeChecked();
    expect(
      screen.getByRole("checkbox", { name: "选择 mix-conflict" }),
    ).not.toBeChecked();
    expect(
      screen.getByRole("checkbox", { name: "选择 mix-ok" }),
    ).not.toBeChecked();
    mixedView.unmount();

    // 2. Reopen with pending locks, run read-only verification -> retains per-row results & offers 仅重试失败项.
    const firstOpen = render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={items}
        onClose={vi.fn()}
        onExecute={async () => {
          // Drop all row receipts so all 3 lock as pending.
        }}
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
    firstOpen.unmount();

    const onVerifyPending = vi.fn(async (plan: BulkAssignmentPlan) => [
      {
        id: "mix-ok",
        name: "mix-ok",
        status: "confirmed" as const,
        target: plan.target,
      },
      {
        id: "mix-conflict",
        name: "mix-conflict",
        status: "conflict" as const,
        target: plan.target,
      },
      {
        id: "mix-failed",
        name: "mix-failed",
        status: "failed" as const,
        target: plan.target,
      },
    ]);

    const firstReopenView = render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={items}
        onClose={vi.fn()}
        onExecute={vi.fn(async () => {})}
        onVerifyPending={onVerifyPending}
      />,
    );

    await user.selectOptions(
      screen.getByRole("combobox", { name: "目标软件" }),
      "codex",
    );
    await user.click(screen.getByRole("button", { name: "刷新核对" }));
    await waitFor(() => expect(onVerifyPending).toHaveBeenCalledTimes(1));

    const verifiedRegion = await screen.findByRole("region", {
      name: "核对结果",
    });
    expect(
      within(verifiedRegion).getByText("完成：分配已更新"),
    ).toBeInTheDocument();
    expect(
      within(verifiedRegion).getByText(/冲突：配置有变化或目标受限/),
    ).toBeInTheDocument();
    expect(
      within(verifiedRegion).getByText(/失败：可能存在部分写入/),
    ).toBeInTheDocument();

    await user.click(
      within(verifiedRegion).getByRole("button", { name: "仅重试失败项" }),
    );
    expect(
      screen.getByRole("checkbox", { name: "选择 mix-failed" }),
    ).toBeChecked();
    expect(
      screen.getByRole("checkbox", { name: "选择 mix-conflict" }),
    ).not.toBeChecked();
    expect(
      screen.getByRole("checkbox", { name: "选择 mix-ok" }),
    ).not.toBeChecked();

    // Closing and reopening again still preserves the per-row verified results for codex.
    firstReopenView.unmount();
    render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={items}
        onClose={vi.fn()}
        onExecute={vi.fn(async () => {})}
        onVerifyPending={onVerifyPending}
      />,
    );
    await user.selectOptions(
      screen.getByRole("combobox", { name: "目标软件" }),
      "codex",
    );
    const persistedRegion = screen.getByRole("region", { name: "核对结果" });
    expect(
      within(persistedRegion).getByText("完成：分配已更新"),
    ).toBeInTheDocument();
    expect(
      within(persistedRegion).getByText(/冲突：配置有变化或目标受限/),
    ).toBeInTheDocument();
    expect(
      within(persistedRegion).getByText(/失败：可能存在部分写入/),
    ).toBeInTheDocument();
  });

  it("[B2-5] preconfigure summary does not lump unchanged same-value rows into unfinished", async () => {
    const user = userEvent.setup();
    const items = [
      makeItem({ id: "pre-ok", apps: { claude: false } }),
      makeItem({
        id: "pre-same",
        apps: { claude: false },
        preconfiguredTargets: ["claude"],
      }),
      makeItem({ id: "pre-fail", apps: { claude: false } }),
    ];

    render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={items}
        targetInstallStates={{ codex: true, claude: false }}
        onClose={vi.fn()}
        onExecute={async (plan, onResult) => {
          onResult({
            id: "pre-ok",
            name: "pre-ok",
            status: "confirmed",
            target: plan.target,
            preconfiguredOnly: true,
          });
          onResult({
            id: "pre-same",
            name: "pre-same",
            status: "unchanged",
            target: plan.target,
          });
          onResult({
            id: "pre-fail",
            name: "pre-fail",
            status: "failed",
            target: plan.target,
          });
        }}
      />,
    );

    await user.click(screen.getByRole("button", { name: /展开未安装软件/ }));
    await user.selectOptions(
      screen.getByRole("combobox", { name: "目标软件" }),
      "claude",
    );
    await user.click(screen.getByRole("button", { name: "选择筛选结果" }));
    await user.click(screen.getByRole("button", { name: "预览所选 · 3" }));
    await user.click(screen.getByRole("checkbox", { name: "仅保存预配置" }));
    await user.click(screen.getByRole("button", { name: "确认执行 · 2" }));

    expect(
      await screen.findByText(/1 项已是目标状态无需更改，1 项未完成/),
    ).toBeInTheDocument();
    expect(screen.queryByText(/其余项未完成/)).not.toBeInTheDocument();

    // Also verify 0 confirmed + 1 unchanged + 1 failed does not claim 已保存预配置 and separates unchanged from unfinished.
    cleanup();
    render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={[items[1], items[2]]}
        targetInstallStates={{ codex: true, claude: false }}
        onClose={vi.fn()}
        onExecute={async (plan, onResult) => {
          onResult({
            id: "pre-same",
            name: "pre-same",
            status: "unchanged",
            target: plan.target,
          });
          onResult({
            id: "pre-fail",
            name: "pre-fail",
            status: "failed",
            target: plan.target,
          });
        }}
      />,
    );
    await user.click(screen.getByRole("button", { name: /展开未安装软件/ }));
    await user.selectOptions(
      screen.getByRole("combobox", { name: "目标软件" }),
      "claude",
    );
    await user.click(screen.getByRole("button", { name: "选择筛选结果" }));
    await user.click(screen.getByRole("button", { name: "预览所选 · 2" }));
    await user.click(screen.getByRole("checkbox", { name: "仅保存预配置" }));
    await user.click(screen.getByRole("button", { name: "确认执行 · 1" }));
    expect(
      await screen.findByText(/1 项已是目标状态无需更改，1 项未完成/),
    ).toBeInTheDocument();
    expect(screen.queryByText(/已保存预配置/)).not.toBeInTheDocument();
  });

  it("[B2-6] makes onExecute optional: allows preview, disables confirmation, and shows adjacent 当前只能预览，尚未更改分配 notice", async () => {
    const user = userEvent.setup();
    const items = [makeItem({ id: "preview-only-a", apps: { codex: false } })];
    const onClose = vi.fn();

    render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={items}
        targetInstallStates={{ codex: true, claude: false }}
        onClose={onClose}
      />,
    );

    expect(screen.getByText(/当前只能预览，尚未更改分配/)).toBeVisible();

    await user.click(
      screen.getByRole("checkbox", { name: "选择 preview-only-a" }),
    );
    await user.click(screen.getByRole("button", { name: "预览所选 · 1" }));

    expect(
      screen.getAllByText(/当前只能预览，尚未更改分配/).length,
    ).toBeGreaterThanOrEqual(1);
    const confirmBtn = screen.getByRole("button", { name: "确认执行 · 1" });
    expect(confirmBtn).toBeDisabled();

    // Even direct programmatic click must not mutate locks or transition to executed state.
    act(() => {
      confirmBtn.click();
    });
    expect(Object.keys(getBulkAssignmentPendingLocksSnapshot())).toHaveLength(
      0,
    );
    expect(screen.getByRole("button", { name: "确认执行 · 1" })).toBeDisabled();

    // Even on uninstalled target with 仅保存预配置 checked, confirm remains disabled when onExecute is omitted.
    await user.click(screen.getByRole("button", { name: "重新选择" }));
    await user.click(screen.getByRole("button", { name: /展开未安装软件/ }));
    await user.selectOptions(
      screen.getByRole("combobox", { name: "目标软件" }),
      "claude",
    );
    await user.click(
      screen.getByRole("checkbox", { name: "选择 preview-only-a" }),
    );
    await user.click(screen.getByRole("button", { name: "预览所选 · 1" }));
    await user.click(screen.getByRole("checkbox", { name: "仅保存预配置" }));
    expect(screen.getByRole("button", { name: "确认执行 · 1" })).toBeDisabled();

    await user.click(screen.getByRole("button", { name: "关闭" }));
    expect(onClose).toHaveBeenCalledOnce();
  });

  it("promotes 仅重试失败项 to primary CTA when failed items exist without conflicts or pending verification", async () => {
    const user = userEvent.setup();
    const items = [
      makeItem({ id: "ok-item", apps: { codex: false } }),
      makeItem({ id: "fail-item", apps: { codex: false } }),
    ];

    render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={items}
        onClose={vi.fn()}
        onExecute={async (plan, onResult) => {
          onResult({
            id: "ok-item",
            name: "ok-item",
            status: "confirmed",
            target: plan.target,
          });
          onResult({
            id: "fail-item",
            name: "fail-item",
            status: "failed",
            target: plan.target,
          });
        }}
      />,
    );

    await user.selectOptions(
      screen.getByRole("combobox", { name: "目标软件" }),
      "codex",
    );
    await user.click(screen.getByRole("button", { name: "选择筛选结果" }));
    await user.click(screen.getByRole("button", { name: "预览所选 · 2" }));
    await user.click(screen.getByRole("button", { name: "确认执行 · 2" }));

    const retryFailedBtn = await screen.findByRole("button", {
      name: "仅重试失败项",
    });
    expect(retryFailedBtn).toBeEnabled();
    expect(retryFailedBtn).toHaveClass("fy-control-button-primary");

    await user.click(retryFailedBtn);
    expect(
      screen.getByRole("checkbox", { name: "选择 fail-item" }),
    ).toBeChecked();
    expect(
      screen.getByRole("checkbox", { name: "选择 ok-item" }),
    ).not.toBeChecked();
  });
});
