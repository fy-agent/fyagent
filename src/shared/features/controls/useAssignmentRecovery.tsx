import { useCallback, useEffect, useRef, useState } from "react";

import {
  bulkAssignmentPendingLockKey,
  getBulkAssignmentPendingLocksSnapshot,
  isBulkAssignmentOperationInFlight,
  releaseBulkAssignmentPendingLocks,
  upsertBulkAssignmentPendingLocks,
  type BatchAssignmentOutcome,
  type BulkAssignmentItem,
  type BulkAssignmentKind,
  type BulkAssignmentPlan,
  type BulkAssignmentResult,
} from "../bulk-assignment";
import {
  isChangeSnapshotId,
  type ChangeSnapshotsPort,
  type PendingAssignment,
} from "../change-snapshots";
import { SKILL_TARGET_IDS } from "../directory";
import { Button } from "../../ui/Button";
import { usePersistentVisibility } from "../../ui/PersistentSurface";
import { InlineNotice } from "../../ui/primitives";

type State = PendingAssignment["state"];
type ReadPage = () => Promise<BulkAssignmentItem[]>;
const pending = "pending_verification";

// The native check covers identities and projections. Confirm the same cells in
// the newly read page, including repeated resource IDs on different targets.
function matches(
  record: PendingAssignment,
  items: readonly BulkAssignmentItem[],
) {
  const byId = new Map(items.map((item) => [item.id, item]));
  if (byId.size !== items.length || !record.operations.length) return false;
  if (record.state === "confirmed" && !isChangeSnapshotId(record.snapshotId))
    return false;
  return record.operations.every(({ id, target, enabled }) => {
    const item = byId.get(id);
    return (
      item &&
      (record.preconfigureOnly
        ? Boolean(item.preconfiguredTargets?.some((t) => t === target))
        : item.apps[target]) === enabled
    );
  });
}

function sameAssignment(
  before: PendingAssignment | undefined,
  next: PendingAssignment,
) {
  return (
    !before ||
    (before.targetId === next.targetId &&
      before.preconfigureOnly === next.preconfigureOnly &&
      before.operations.length === next.operations.length &&
      before.operations.every((cell) =>
        next.operations.some(
          (other) =>
            other.id === cell.id &&
            other.target === cell.target &&
            other.enabled === cell.enabled,
        ),
      ))
  );
}

function lockCells(kind: BulkAssignmentKind, record: PendingAssignment) {
  return record.operations.flatMap(({ id, target, enabled }) => {
    const visible = SKILL_TARGET_IDS.find((t) => t === target);
    if (!visible) return [];
    return [
      {
        kind,
        key: bulkAssignmentPendingLockKey(kind, visible, id),
        target: visible,
        itemId: id,
        operationId: record.operationId,
        enabled,
        preconfigureOnly: record.preconfigureOnly,
        reason: "response_lost" as const,
        baselineApps: {},
      },
    ];
  });
}

export function useAssignmentRecovery(
  kind: BulkAssignmentKind,
  port: ChangeSnapshotsPort,
  readPage: ReadPage,
) {
  const visible = usePersistentVisibility();
  const tracked = useRef(new Map<string, PendingAssignment>());
  const revision = useRef(0);
  const activePage = useRef(false);
  const [checking, setChecking] = useState(true);
  const [unavailable, setUnavailable] = useState(false);
  const [count, setCount] = useState(0);
  const [report, setReport] = useState<"conflict" | "checked" | null>(null);
  const [ackFailed, setAckFailed] = useState(false);
  const ack = useCallback(
    async (operationId: string) => {
      if (!activePage.current) return;
      try {
        await port.acknowledgeAssignment(operationId);
      } catch {
        setAckFailed(true);
      }
    },
    [port],
  );

  const scan = useCallback(
    async ({
      local,
      defer,
      only,
      received,
    }: {
      local?: PendingAssignment;
      defer?: string;
      only?: string;
      received?: boolean;
    } = {}) => {
      const generation = ++revision.current;
      const current = () =>
        activePage.current && generation === revision.current;
      const states = new Map<string, State>();
      if (!current()) return states;
      setChecking(true);
      setReport(null);
      if (local) tracked.current.set(local.operationId, local);
      try {
        const records = await port.pendingAssignments(
          kind === "MCP" ? "mcp" : "skill",
        );
        if (!current()) return states;
        setUnavailable(false);
        setAckFailed(false);
        // A returned write and a readable mismatch can be reviewed again if
        // the native list has no outstanding operation. Lost replies stay locked.
        if (
          local &&
          received &&
          !records.some((r) => r.operationId === local.operationId)
        ) {
          tracked.current.delete(local.operationId);
        }
        const observed = records.filter(
          (record) =>
            (!only || record.operationId === only) &&
            sameAssignment(tracked.current.get(record.operationId), record) &&
            (!isBulkAssignmentOperationInFlight(record.operationId) ||
              record.operationId === defer),
        );
        for (const record of observed)
          tracked.current.set(record.operationId, record);
        const needsPage = observed.some(
          (r) => r.operationId !== defer && r.state !== pending,
        );
        const fresh = needsPage ? await readPage().catch(() => null) : null;
        if (!current()) return states;
        let conflicts = 0,
          checked = 0;
        for (const record of observed) {
          const { operationId, state } = record;
          if (
            operationId === defer ||
            state === pending ||
            !fresh ||
            ((state === "confirmed" || state === "unchanged") &&
              !matches(record, fresh))
          )
            continue;
          const keys = lockCells(kind, record).map((lock) => lock.key);
          releaseBulkAssignmentPendingLocks(keys, operationId);
          tracked.current.delete(operationId);
          states.set(operationId, state);
          if (state === "conflict" || state === "failed") conflicts++;
          else checked++;
        }
        if (conflicts) setReport("conflict");
        else if (checked) setReport("checked");
        for (const id of states.keys()) {
          if (!current()) break;
          await ack(id);
        }
      } catch {
        if (current()) setUnavailable(true);
      } finally {
        if (current()) {
          const locks = [...tracked.current.values()].flatMap((record) =>
            lockCells(kind, record),
          );
          // Keep richer same-session baselines intact. A recovered operation is
          // always rechecked by its full native receipt, never by an ID-only map.
          const existing = getBulkAssignmentPendingLocksSnapshot();
          upsertBulkAssignmentPendingLocks(
            locks.filter((lock) => !existing[lock.key]),
          );
          setCount(tracked.current.size);
          setChecking(false);
        }
      }
      return states;
    },
    [ack, kind, port, readPage],
  );

  const cancelScan = useCallback(() => {
    revision.current++;
  }, []);
  useEffect(() => {
    // Do not start a duplicate native read for a discarded StrictMode mount.
    let active = visible;
    activePage.current = visible;
    queueMicrotask(() => {
      if (active) void scan();
    });
    return () => {
      active = false;
      activePage.current = false;
      cancelScan();
    };
  }, [visible, scan, cancelScan]);

  const afterBatch = useCallback(
    async (outcome: BatchAssignmentOutcome, received: boolean) => {
      const id = outcome.operationId;
      if (!id) return;
      // The execution tracker owns same-session pending locks until it settles.
      if (outcome.pendingVerificationCount) await scan({ defer: id, only: id });
      else if (received) await ack(id);
    },
    [ack, scan],
  );

  const owns = useCallback(
    (operationId: string) => tracked.current.has(operationId),
    [],
  );
  const verify = useCallback(
    async (
      plan: BulkAssignmentPlan,
      ids: readonly string[],
    ): Promise<BulkAssignmentResult[]> => {
      const id = plan.operationId ?? "";
      const record = tracked.current.get(id);
      const state = (await scan({ only: id })).get(id) ?? pending;
      return ids.map((itemId) => {
        const known = record?.operations.some(
          (o) =>
            o.id === itemId &&
            o.target === plan.target &&
            o.enabled === plan.enabled,
        );
        return {
          id: itemId,
          name: plan.items.find((item) => item.id === itemId)?.name ?? itemId,
          target: plan.target,
          status: known ? state : pending,
          ...(record?.preconfigureOnly ? { preconfiguredOnly: true } : {}),
        };
      });
    },
    [scan],
  );

  const recoverMatrix = async (
    operationId: string,
    snapshotId: string | null,
    cells: readonly {
      target: PendingAssignment["operations"][number]["target"];
      change: { itemId: string; enabled: boolean };
    }[],
    received: boolean,
  ) => {
    const result = await scan({
      local: {
        operationId,
        snapshotId,
        targetId: kind === "MCP" ? "mcp.bulk" : "skill.bulk",
        state: pending,
        preconfigureOnly: false,
        operations: cells.map(({ change, target }) => ({
          id: change.itemId,
          target,
          enabled: change.enabled,
        })),
      },
      only: operationId,
      received,
    });
    return (
      result.get(operationId) ??
      (received && !tracked.current.has(operationId) ? null : pending)
    );
  };

  const retry = unavailable || count > 0 || ackFailed;
  const notice =
    retry || report ? (
      <InlineNotice tone={retry || report === "conflict" ? "warning" : "info"}>
        {report === "conflict" && (
          <p>上次分配有冲突或未完成，请核对最新状态后重新预览。</p>
        )}
        {report === "checked" && <p>已核对上次分配，页面已更新。</p>}
        {unavailable ? (
          <p>暂时无法读取上次的分配结果，已暂停分配。请重新读取后再操作。</p>
        ) : count > 0 ? (
          <p>
            上次有 {count}{" "}
            次分配仍待核对，相关开关已锁定。重新读取不会重复提交。
          </p>
        ) : ackFailed ? (
          <p>未能保存核对结果，请重新读取。</p>
        ) : null}
        {retry && (
          <Button disabled={checking} onClick={() => void scan()}>
            重新读取分配结果
          </Button>
        )}
      </InlineNotice>
    ) : null;
  return {
    blocked: !visible || checking || unavailable,
    notice,
    recoverMatrix,
    scan,
    ack,
    afterBatch,
    owns,
    verify,
  };
}

export type AssignmentRecovery = ReturnType<typeof useAssignmentRecovery>;
