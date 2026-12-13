import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";

import {
  allowedBulkAssignmentTargets,
  bulkAssignmentPendingLockKey,
  bulkAssignmentTargetLabel,
  fingerprintOpaqueText,
  getBulkAssignmentPendingLocksSnapshot,
  isAllowedBulkAssignmentTarget,
  isBulkAssignmentOperationInFlight,
  releaseBulkAssignmentPendingLocks,
  upsertBulkAssignmentPendingLocks,
  type BatchAssignmentOutcome,
  type BulkAssignmentItem,
  type BulkAssignmentKind,
  type BulkAssignmentPendingLock,
  type BulkAssignmentPlan,
  type BulkAssignmentResult,
  type BulkAssignmentTargetForKind,
  type McpAuditTargetId,
} from "../bulk-assignment";
import {
  hasReappearedPendingCells,
  isChangeSnapshotId,
  isConsistentPendingAssignment,
  isValidPendingAssignment,
  matrixChangedIndices,
  type BatchToggleAssignmentResult,
  type ChangeSnapshotsPort,
  type PendingAssignment,
} from "../change-snapshots";
import { notifyUndoableChange } from "../change-snapshots-ui/undoToastStore";
import type { SkillTargetId } from "../directory";
import { Button } from "../../ui/Button";
import { usePersistentVisibility } from "../../ui/PersistentSurface";
import { InlineNotice } from "../../ui/primitives";

type ReadPage = () => Promise<BulkAssignmentItem[]>;
const pending = "pending_verification" as const;

// Local submission evidence never crosses the IPC boundary. Keep the original
// order across a failed acknowledgement and a later remount.
type Submission = PendingAssignment & {
  readonly matrixResponse?: BatchToggleAssignmentResult;
};

// Retain submitted identities when a directory disappears or the renderer is
// remounted. Native recovery still works after a full process restart.
const awaitingByPort = new WeakMap<
  ChangeSnapshotsPort,
  Record<BulkAssignmentKind, Map<string, Submission>>
>();

function awaitingFor(port: ChangeSnapshotsPort, kind: BulkAssignmentKind) {
  let byKind = awaitingByPort.get(port);
  if (!byKind) {
    byKind = { MCP: new Map(), Skills: new Map() };
    awaitingByPort.set(port, byKind);
  }
  return byKind[kind];
}

export interface AssignmentMessage {
  readonly tone: "info" | "warning" | "error";
  readonly badge?: string;
  readonly text: string;
}

export type AssignmentPresentation = (
  feedback: () => AssignmentMessage | null,
) => void;

export type AssignmentAckOutcome =
  | {
      readonly ok: true;
      readonly record: PendingAssignment | null;
      readonly present?: AssignmentPresentation;
      readonly disputed?: true;
    }
  | { readonly ok: false };

// The native check covers identities and projections. Confirm the same cells in
// the newly read page, including repeated resource IDs on different targets.
function matches(
  kind: BulkAssignmentKind,
  record: PendingAssignment,
  items: readonly BulkAssignmentItem[],
) {
  const expectedKind = kind === "MCP" ? "mcp" : "skill";
  if (!isValidPendingAssignment(record, expectedKind)) return false;
  const byId = new Map(items.map((item) => [item.id, item]));
  if (
    byId.size !== items.length ||
    !record.operations.length ||
    record.missingCount !== 0
  )
    return false;
  if (
    record.state === "confirmed" &&
    (!isChangeSnapshotId(record.snapshotId) || !record.changedIndices.length)
  )
    return false;
  if (
    record.state === "unchanged" &&
    (record.snapshotId !== null || record.changedIndices.length !== 0)
  )
    return false;
  const cellsMatch = record.operations.every(({ id, target, enabled }) => {
    const item = byId.get(id);
    return (
      item &&
      (record.preconfigureOnly
        ? Boolean(item.preconfiguredTargets?.some((t) => t === target))
        : item.apps[target]) === enabled
    );
  });
  if (!cellsMatch) return false;

  const touchedById = new Map<string, Set<string>>();
  for (const op of record.operations) {
    let set = touchedById.get(op.id);
    if (!set) {
      set = new Set();
      touchedById.set(op.id, set);
    }
    set.add(op.target);
  }
  const baselineTargets = allowedBulkAssignmentTargets(kind);
  for (const lock of Object.values(getBulkAssignmentPendingLocksSnapshot())) {
    if (lock.kind !== kind || lock.operationId !== record.operationId) continue;
    if (Object.keys(lock.baselineApps).length === 0) continue;
    const item = byId.get(lock.itemId);
    if (!item) return false;
    if (
      kind === "MCP" &&
      lock.identityDigest &&
      fingerprintOpaqueText(item.identity) !== lock.identityDigest
    )
      return false;
    const touched = touchedById.get(lock.itemId);
    for (const targetId of baselineTargets) {
      if (touched?.has(targetId)) continue;
      if (Object.prototype.hasOwnProperty.call(lock.baselineApps, targetId)) {
        const expected = lock.baselineApps[targetId];
        if (typeof expected === "boolean" && item.apps[targetId] !== expected) {
          return false;
        }
      } else if (kind === "MCP" && item.apps[targetId] !== undefined) {
        return false;
      }
    }
    if (
      kind === "MCP" &&
      Object.keys(item.apps).some(
        (key) =>
          item.apps[key] !== undefined &&
          !isAllowedBulkAssignmentTarget("MCP", key),
      )
    ) {
      return false;
    }
  }
  return true;
}

function lockCells(
  kind: BulkAssignmentKind,
  record: PendingAssignment,
): BulkAssignmentPendingLock<McpAuditTargetId>[] {
  const allowedTargets = allowedBulkAssignmentTargets(kind);
  return record.operations.flatMap(({ id, target, enabled }) => {
    const visible = allowedTargets.find((t) => t === target);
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

function holdLocks(
  kind: BulkAssignmentKind,
  records: Iterable<PendingAssignment>,
) {
  const existing = getBulkAssignmentPendingLocksSnapshot();
  upsertBulkAssignmentPendingLocks(
    [...records]
      .flatMap((record) => lockCells(kind, record))
      .filter((lock) => !existing[lock.key]),
  );
}

function releaseOperationLocks(
  kind: BulkAssignmentKind,
  operationId: string,
  records: readonly (PendingAssignment | undefined)[],
) {
  const keys = new Set<string>();
  for (const record of records) {
    if (!record) continue;
    for (const lock of lockCells(kind, record)) {
      keys.add(lock.key);
    }
  }
  for (const lock of Object.values(getBulkAssignmentPendingLocksSnapshot())) {
    if (lock.kind === kind && lock.operationId === operationId) {
      keys.add(lock.key);
    }
  }
  if (keys.size > 0) {
    releaseBulkAssignmentPendingLocks([...keys], operationId);
  }
}

function formatRecoveredUndoSummary(
  kind: BulkAssignmentKind,
  changedOps: readonly PendingAssignment["operations"][number][],
  items: readonly BulkAssignmentItem[],
): string {
  const byId = new Map(items.map((item) => [item.id, item]));
  const first = changedOps[0];
  const kindLabel = kind === "MCP" ? "MCP" : "Skill";
  if (changedOps.length === 1) {
    const actionLabel = first.enabled ? "启用" : "停用";
    const name = byId.get(first.id)?.name ?? first.id;
    return `已为 ${bulkAssignmentTargetLabel(first.target, kind)} ${actionLabel} ${name}`;
  }
  const sameTarget = changedOps.every((op) => op.target === first.target);
  const sameEnabled = changedOps.every((op) => op.enabled === first.enabled);
  if (sameTarget && sameEnabled) {
    const actionLabel = first.enabled ? "启用" : "停用";
    return `已为 ${bulkAssignmentTargetLabel(first.target, kind)} ${actionLabel} ${changedOps.length} 个 ${kindLabel}`;
  }
  return `批量更新 ${changedOps.length} 项 ${kindLabel} 分配`;
}

type OnRecoveredChanges = (
  changes: readonly PendingAssignment["operations"][number][],
) => void;

function notifyRecoveredChanges(
  kind: BulkAssignmentKind,
  record: PendingAssignment,
  items: readonly BulkAssignmentItem[],
  notifiedOperations: Set<string>,
  onRecoveredChanges?: OnRecoveredChanges,
) {
  if (
    record.state !== "confirmed" ||
    record.preconfigureOnly ||
    !isChangeSnapshotId(record.snapshotId) ||
    record.changedIndices.length === 0 ||
    notifiedOperations.has(record.operationId)
  ) {
    return;
  }
  const changedOps = record.changedIndices
    .map((index) => record.operations[index])
    .filter((op): op is PendingAssignment["operations"][number] => Boolean(op));
  if (
    changedOps.length !== record.changedIndices.length ||
    !changedOps.length
  ) {
    return;
  }
  notifiedOperations.add(record.operationId);
  notifyUndoableChange({
    snapshotId: record.snapshotId,
    summary: formatRecoveredUndoSummary(kind, changedOps, items),
    apps: [...new Set(changedOps.map((op) => op.target))],
  });
  // A view may show a follow-up instruction. Its callback must not mutate
  // the acknowledged record or interrupt delivery and release of the locks.
  try {
    onRecoveredChanges?.(changedOps.map((op) => ({ ...op })));
  } catch {
    // The recorded result remains authoritative if the view cannot display it.
  }
}

export function useAssignmentRecovery<
  TKind extends BulkAssignmentKind = BulkAssignmentKind,
>(
  kind: TKind,
  port: ChangeSnapshotsPort,
  readPage: ReadPage,
  onRecoveredChanges?: OnRecoveredChanges,
) {
  // Changing a view's notification handler must not restart an inbox scan.
  const onRecoveredRef = useRef(onRecoveredChanges);
  useLayoutEffect(() => {
    onRecoveredRef.current = onRecoveredChanges;
  }, [onRecoveredChanges]);
  const expectedKind = kind === "MCP" ? "mcp" : "skill";
  const visible = usePersistentVisibility();
  const awaiting = useMemo(() => awaitingFor(port, kind), [port, kind]);
  const tracked = useRef(new Map(awaiting));
  const notifiedOperations = useRef(new Set<string>());
  const revision = useRef(0);
  const activePage = useRef(false);
  const [checking, setChecking] = useState(true);
  const [unavailable, setUnavailable] = useState(false);
  const [count, setCount] = useState(0);
  const [report, setReport] = useState<
    "conflict" | "checked" | AssignmentMessage | null
  >(null);
  const [ackFailed, setAckFailed] = useState(false);
  // Confirm delivery after React commits the accepted result. An unmounted
  // page, stale scan or invalid reply must leave the native entry intact.
  const accepted = useRef(new Map<string, PendingAssignment>());
  // A direct result waiting for the detail pane may be recovered by the
  // inbox. Only the owner of that specific operation can still present it.
  const presentations = useRef(new Map<string, PendingAssignment>());
  const delivering = useRef(new Set<string>());
  const reading = useRef<Set<string> | null>(null);
  const [deliveryRevision, setDeliveryRevision] = useState(0);
  const deliver = useCallback(
    (record: PendingAssignment) => {
      reading.current?.add(record.operationId);
      if (
        !port.confirmAssignmentDelivery ||
        delivering.current.has(record.operationId)
      )
        return;
      delivering.current.add(record.operationId);
      accepted.current.set(record.operationId, record);
      setDeliveryRevision((n) => n + 1);
    },
    [port],
  );
  useEffect(() => {
    if (!visible || !port.confirmAssignmentDelivery) return;
    const rows = [...accepted.current.values()];
    accepted.current.clear();
    void (async () => {
      for (const row of rows) {
        try {
          if (activePage.current) await port.confirmAssignmentDelivery!(row);
        } catch {
          if (activePage.current) setAckFailed(true);
        } finally {
          delivering.current.delete(row.operationId);
        }
      }
    })();
  }, [deliveryRevision, port, visible]);
  const ack = useCallback(
    async (
      operationId: string,
      expected?: Submission,
      options: {
        trackOnFailure?: boolean;
        allowUnrecorded?: boolean;
        deferDelivery?: boolean;
        scanGeneration?: number;
      } = {},
    ): Promise<AssignmentAckOutcome> => {
      // Only scans replace other scans. A direct write owns its operation
      // while acknowledgement is in flight, so inbox scans skip it.
      const superseded = () =>
        options.scanGeneration !== undefined &&
        revision.current !== options.scanGeneration;
      const page = presentations.current;
      const prior = expected ?? tracked.current.get(operationId);
      const remember = options.trackOnFailure && expected;
      if (remember) awaiting.set(operationId, remember);
      const retry = (): AssignmentAckOutcome => {
        if (superseded()) return { ok: false };
        if (remember && awaiting.get(operationId) === remember) {
          tracked.current.set(operationId, remember);
          holdLocks(kind, [remember]);
        }
        if (activePage.current) {
          setAckFailed(true);
          setCount(tracked.current.size);
        }
        return { ok: false };
      };
      if (!activePage.current || !isChangeSnapshotId(operationId))
        return retry();
      try {
        const reply = await port.acknowledgeAssignment(operationId);
        if (superseded()) return { ok: false };
        if (!activePage.current) return retry();
        // Only browser simulations can lack a ledger entry. Native IPC rejects
        // null; an operation already read from the inbox always needs a record.
        if (reply === null && (!prior || options.allowUnrecorded)) {
          if (remember) awaiting.delete(operationId);
          return { ok: true, record: null };
        }
        if (
          !isValidPendingAssignment(reply, expectedKind) ||
          reply.state === pending ||
          reply.operationId !== operationId ||
          (!isConsistentPendingAssignment(prior, reply) &&
            !hasReappearedPendingCells(prior, reply))
        )
          return retry();
        // A fresh page and inbox can agree with one another but disagree
        // with the original write. Do not announce or deliver that result.
        if (
          prior?.matrixResponse &&
          (reply.state === "confirmed" || reply.state === "unchanged") &&
          !matrixChangedIndices(prior.operations, reply, prior.matrixResponse)
        ) {
          awaiting.set(operationId, prior);
          tracked.current.set(operationId, prior);
          holdLocks(kind, [prior]);
          setCount(tracked.current.size);
          setReport("conflict");
          return { ok: true, record: reply, disputed: true };
        }
        if (remember) awaiting.delete(operationId);
        if (options.deferDelivery) {
          const direct = options.scanGeneration === undefined;
          if (direct && page === presentations.current)
            page.set(operationId, reply);
          return {
            ok: true,
            record: reply,
            present(feedback) {
              if (!activePage.current || superseded()) return;
              if (direct) {
                if (
                  page !== presentations.current ||
                  page.get(operationId) !== reply
                )
                  return;
                page.delete(operationId);
              }
              // The detail pane may have closed during refresh. Its page-level
              // notice stays mounted even if the resource disappeared.
              setReport(feedback());
              // Retrying delivery must not reopen a just-presented trust dialog.
              if (reply.state === "confirmed")
                notifiedOperations.current.add(reply.operationId);
              deliver(reply);
            },
          };
        }
        deliver(reply);
        return { ok: true, record: reply };
      } catch {
        return retry();
      }
    },
    [awaiting, deliver, expectedKind, kind, port],
  );

  const scan = useCallback(
    async ({
      local,
      submitted,
      defer,
      only,
      received,
    }: {
      local?: Submission;
      submitted?: PendingAssignment;
      defer?: string;
      only?: string;
      received?: boolean;
    } = {}) => {
      const generation = ++revision.current;
      const current = () =>
        activePage.current && generation === revision.current;
      const settled = new Map<string, PendingAssignment>();
      if (local && isValidPendingAssignment(local, expectedKind)) {
        // The first inbox read may itself fail, stay pending or outlive this
        // mount. Save the returned snapshot and submitted order before it.
        if (local.matrixResponse) awaiting.set(local.operationId, local);
        tracked.current.set(local.operationId, local);
      }
      if (!current()) return settled;
      setChecking(true);
      setReport(null);
      // Native may have captured a row before its delivery was confirmed.
      // Keep this set only for the lifetime of this inbox read.
      const alreadyPresented = new Set(delivering.current);
      reading.current = alreadyPresented;
      try {
        const records = await port.pendingAssignments(expectedKind);
        if (!current()) return settled;
        const seenIds = new Set<string>();
        for (const record of records) {
          if (
            !isValidPendingAssignment(record, expectedKind) ||
            seenIds.has(record.operationId)
          ) {
            setUnavailable(true);
            return settled;
          }
          seenIds.add(record.operationId);
        }
        setUnavailable(false);
        setAckFailed(false);
        // A returned write absent from the inbox is acknowledged directly
        // by settleMatrix. Do not consume its receipt twice on this scan.
        if (local && received && !seenIds.has(local.operationId)) {
          if (awaiting.get(local.operationId) === local)
            awaiting.delete(local.operationId);
          tracked.current.delete(local.operationId);
        }
        const detached = new Set<string>();
        const candidates = [...records];
        for (const [id, record] of awaiting) {
          if (!seenIds.has(id)) {
            detached.add(id);
            candidates.push(record);
          }
        }
        if (submitted && seenIds.has(submitted.operationId)) {
          tracked.current.set(submitted.operationId, submitted);
        }
        let conflicts = 0;
        const observed = candidates.filter((record) => {
          if (
            alreadyPresented.has(record.operationId) ||
            (only && record.operationId !== only) ||
            (isBulkAssignmentOperationInFlight(record.operationId) &&
              record.operationId !== defer)
          )
            return false;
          presentations.current.delete(record.operationId);
          const before = tracked.current.get(record.operationId);
          if (
            isConsistentPendingAssignment(before, record) ||
            hasReappearedPendingCells(before, record)
          )
            return true;
          conflicts++;
          return false;
        });
        const priors = new Map<string, Submission | undefined>();
        for (const record of observed) {
          const prior = tracked.current.get(record.operationId);
          priors.set(record.operationId, prior);
          // Retain fuller known cells when a newer conflict record has more
          // missing entries so all original locks stay held until ack succeeds.
          if (
            !prior ||
            (!prior.matrixResponse &&
              record.missingCount === prior.missingCount)
          ) {
            tracked.current.set(record.operationId, record);
          }
        }
        const needsPage = observed.some(
          (r) =>
            r.operationId !== defer &&
            (r.state !== pending || detached.has(r.operationId)),
        );
        const fresh = needsPage ? await readPage().catch(() => null) : null;
        if (!current()) return settled;
        const acceptedRows: PendingAssignment[] = [];
        let checked = 0,
          needsPostAckRefresh = false;
        for (const record of observed) {
          const { operationId, state } = record;
          const prior = priors.get(operationId);
          const reference: Submission = prior ?? record;
          const reappeared = hasReappearedPendingCells(prior, record);
          if (operationId === defer || !fresh) continue;
          if (
            !detached.has(operationId) &&
            (state === pending ||
              (!reappeared &&
                (state === "confirmed" || state === "unchanged") &&
                !matches(kind, record, fresh)))
          )
            continue;
          // Register before IPC: the page can unmount after native commit.
          awaiting.set(operationId, reference);
          const allowUnrecorded =
            detached.has(operationId) &&
            reference.targetId === "mcp.bulk" &&
            !!reference.matrixResponse &&
            !reference.matrixResponse.changedIndices;
          const ackResult = await ack(operationId, reference, {
            deferDelivery: true,
            scanGeneration: generation,
            allowUnrecorded,
          });
          if (!current()) return settled;
          if (!ackResult.ok) continue;
          if (!ackResult.record) {
            // The browser port can explicitly report that there is no ledger
            // row. A native error never reaches here. No success or undo.
            if (allowUnrecorded) {
              releaseOperationLocks(kind, operationId, [reference]);
              tracked.current.delete(operationId);
              awaiting.delete(operationId);
              conflicts++;
            }
            continue;
          }
          if (
            !isConsistentPendingAssignment(record, ackResult.record) &&
            !hasReappearedPendingCells(record, ackResult.record)
          ) {
            setAckFailed(true);
            continue;
          }
          if (ackResult.disputed) {
            conflicts++;
            settled.set(operationId, {
              ...ackResult.record,
              state: "conflict",
              changedIndices: [],
              snapshotId: null,
            });
            continue;
          }
          let acked = ackResult.record;
          if (reappeared || hasReappearedPendingCells(reference, acked)) {
            // Without a complete original identity set, a larger reply cannot
            // prove a successful operation. Require a new preview, never undo.
            acked = {
              ...acked,
              state: "conflict",
              changedIndices: [],
              snapshotId: null,
            };
          }
          if (
            (acked.state === "confirmed" || acked.state === "unchanged") &&
            !matches(kind, acked, fresh)
          ) {
            setAckFailed(true);
            continue;
          }
          acceptedRows.push(ackResult.record);
          releaseOperationLocks(kind, operationId, [prior, record, acked]);
          tracked.current.delete(operationId);
          awaiting.delete(operationId);
          settled.set(operationId, acked);
          if (acked.state === "conflict" || acked.state === "failed") {
            conflicts++;
            if (state === "confirmed" || state === "unchanged") {
              needsPostAckRefresh = true;
            }
          } else {
            checked++;
            notifyRecoveredChanges(
              kind,
              acked,
              fresh,
              notifiedOperations.current,
              onRecoveredRef.current,
            );
          }
        }
        if (needsPostAckRefresh) {
          await readPage().catch(() => null);
          if (!current()) return settled;
        }
        if (conflicts) setReport("conflict");
        else if (checked) setReport("checked");
        for (const row of acceptedRows) deliver(row);
      } catch {
        if (current()) setUnavailable(true);
      } finally {
        if (reading.current === alreadyPresented) reading.current = null;
        if (current()) {
          holdLocks(kind, tracked.current.values());
          setCount(tracked.current.size);
          setChecking(false);
        }
      }
      return settled;
    },
    [ack, awaiting, deliver, expectedKind, kind, port, readPage],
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
      presentations.current = new Map();
      cancelScan();
    };
  }, [visible, scan, cancelScan]);

  const afterBatch = useCallback(
    async <TTarget extends BulkAssignmentTargetForKind<TKind> = SkillTargetId>(
      outcome: BatchAssignmentOutcome<TTarget>,
      received: boolean,
      submitted: PendingAssignment,
      deferDelivery = false,
    ) => {
      const id = submitted.operationId;
      if (outcome.pendingVerificationCount) {
        await scan({ defer: id, only: id, submitted });
      } else if (received) {
        return ack(id, submitted, {
          trackOnFailure: true,
          allowUnrecorded: true,
          deferDelivery,
        });
      }
    },
    [ack, scan],
  );

  const owns = useCallback(
    (operationId: string) => tracked.current.has(operationId),
    [],
  );
  const verify = useCallback(
    async <TTarget extends BulkAssignmentTargetForKind<TKind> = SkillTargetId>(
      plan: BulkAssignmentPlan<TTarget>,
      ids: readonly string[],
      enabledById?: ReadonlyMap<string, boolean>,
    ): Promise<BulkAssignmentResult<TTarget>[]> => {
      if (!isAllowedBulkAssignmentTarget(kind, plan.target)) {
        return ids.map((itemId) => ({
          id: itemId,
          name: plan.items.find((item) => item.id === itemId)?.name ?? itemId,
          target: plan.target,
          status: "conflict",
        }));
      }
      const requested = (itemId: string) =>
        enabledById?.get(itemId) ?? plan.enabled;
      const id = plan.operationId ?? "";
      const prior = tracked.current.get(id);
      const planPreconfigure = Boolean(plan.preconfigureOnly);
      const lockedIds = new Set(
        Object.values(getBulkAssignmentPendingLocksSnapshot())
          .filter(
            (lock) =>
              lock.kind === kind &&
              lock.operationId === id &&
              lock.target === plan.target &&
              lock.enabled === requested(lock.itemId) &&
              Boolean(lock.preconfigureOnly) === planPreconfigure,
          )
          .map((lock) => lock.itemId),
      );
      const settled = (await scan({ only: id })).get(id);
      if (!settled || settled.preconfigureOnly !== planPreconfigure) {
        return ids.map((itemId) => ({
          id: itemId,
          name: plan.items.find((item) => item.id === itemId)?.name ?? itemId,
          target: plan.target,
          status: pending,
        }));
      }
      const changedSet = new Set(settled.changedIndices);
      const priorIds = new Set(
        (prior?.preconfigureOnly === planPreconfigure ? prior.operations : [])
          .filter(
            (o) => o.target === plan.target && o.enabled === requested(o.id),
          )
          .map((o) => o.id),
      );
      const missingCandidateIds = new Set(
        ids.filter(
          (itemId) =>
            !settled.operations.some(
              (o) =>
                o.id === itemId &&
                o.target === plan.target &&
                o.enabled === requested(o.id),
            ) &&
            (priorIds.has(itemId) || lockedIds.has(itemId)),
        ),
      );
      const canResolveMissingAsConflict =
        settled.state === "conflict" &&
        settled.missingCount > 0 &&
        missingCandidateIds.size <= settled.missingCount;
      return ids.map((itemId) => {
        const name =
          plan.items.find((item) => item.id === itemId)?.name ?? itemId;
        const opIndex = settled.operations.findIndex(
          (o) =>
            o.id === itemId &&
            o.target === plan.target &&
            o.enabled === requested(o.id),
        );
        let status: BulkAssignmentResult["status"] = pending;
        if (opIndex >= 0) {
          status =
            settled.state === "confirmed"
              ? changedSet.has(opIndex)
                ? "confirmed"
                : "unchanged"
              : settled.state;
        } else if (
          canResolveMissingAsConflict &&
          missingCandidateIds.has(itemId)
        ) {
          status = "conflict";
        }
        return {
          id: itemId,
          name,
          target: plan.target,
          status,
          ...(status === "confirmed" && settled.preconfigureOnly
            ? { preconfiguredOnly: true }
            : {}),
        };
      });
    },
    [kind, scan],
  );

  const recoverMatrix = async (
    operationId: string,
    snapshotId: string | null | undefined,
    cells: readonly {
      readonly target: BulkAssignmentTargetForKind<TKind>;
      readonly change: { itemId: string; enabled: boolean };
    }[],
    received: boolean,
    changedIndices?: readonly number[],
  ): Promise<PendingAssignment | "pending_verification" | null> => {
    const result = await scan({
      local: {
        operationId,
        matrixResponse:
          snapshotId === undefined ? undefined : { snapshotId, changedIndices },
        snapshotId: null,
        targetId: kind === "MCP" ? "mcp.bulk" : "skill.bulk",
        state: pending,
        preconfigureOnly: false,
        changedIndices: [],
        missingCount: 0,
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
  const message = typeof report === "object" ? report : null;
  const notice =
    retry || report ? (
      <InlineNotice
        tone={
          retry || report === "conflict" ? "warning" : (message?.tone ?? "info")
        }
      >
        {message?.text}
        {report === "conflict" && (
          <p>上次分配有冲突或未完成，请核对最新状态后重新预览。</p>
        )}
        {report === "checked" && <p>已核对上次分配，页面已更新。</p>}
        {unavailable ? (
          <p>暂时无法读取上次的分配结果，已暂停分配。请重新读取后再操作。</p>
        ) : (
          <>
            {count > 0 && (
              <p>
                上次有 {count}{" "}
                次分配仍待核对，相关开关已锁定。重新读取不会重复提交。
              </p>
            )}
            {ackFailed && <p>未能保存核对结果，请重新读取。</p>}
          </>
        )}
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

export type AssignmentRecovery<
  TKind extends BulkAssignmentKind = BulkAssignmentKind,
> = ReturnType<typeof useAssignmentRecovery<TKind>>;
