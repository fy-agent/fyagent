import { useQueryClient } from "@tanstack/react-query";
import type {
  AssignmentMessage,
  AssignmentPresentation,
  AssignmentRecovery,
} from "./useAssignmentRecovery";
import { assignmentRequest } from "../assignment-request";
import type { AgentInstallReadiness } from "../agent-install-readiness";
import { featureKeys } from "../queries";
import {
  useCallback,
  useRef,
  useState,
  useSyncExternalStore,
  type MutableRefObject,
} from "react";

import {
  bulkAssignmentPendingLockKey,
  createBulkAssignmentOperationId,
  executeBatchAssignmentWithSnapshot,
  getBulkAssignmentInFlightLocksSnapshot,
  getBulkAssignmentPendingLocksSnapshot,
  isBulkAssignmentOperationInFlight,
  mergeVerificationResultsByKey,
  reconcilePendingAssignment,
  reconstructBulkAssignmentVerificationPlans,
  releaseBulkAssignmentPendingLocks,
  resolveUndoToastForBulkAssignment,
  runTrackedBulkAssignmentExecution,
  summarizeBulkAssignmentResults,
  subscribeBulkAssignmentInFlightLocks,
  subscribeBulkAssignmentPendingLocks,
  toAuthoritativeAssignmentStatus,
  upsertBulkAssignmentPendingLocks,
  type BackendOperationReconciliationReceipt,
  type BatchAssignmentMutationArgs,
  type BatchAssignmentMutationResponse,
  type BatchAssignmentOutcome,
  type BulkAssignmentInFlightLock,
  type BulkAssignmentItem,
  type BulkAssignmentKind,
  type BulkAssignmentPendingLock,
  type BulkAssignmentPlan,
  type BulkAssignmentResult,
  type PendingVerificationReason,
} from "../bulk-assignment";
import {
  isChangeSnapshotId,
  type AssignmentKind,
  type PendingAssignment,
} from "../change-snapshots";
import { notifyUndoableChange } from "../change-snapshots-ui/undoToastStore";
import {
  PRODUCT_DIRECTORY,
  SKILL_TARGETS,
  type McpTargetId,
  type SkillTargetId,
} from "../directory";
import { UserFacingError } from "../helpers";
import type { FeaturePorts } from "../ports";
import type { McpServer } from "../types";

export interface UseBulkAssignmentActionsOptions {
  readonly kind: BulkAssignmentKind;
  readonly assignTargetId: "skill.bulk" | "mcp.bulk";
  readonly ports: FeaturePorts;
  readonly recovery?: AssignmentRecovery;
  readonly writeLockRef: MutableRefObject<boolean>;
  readonly setBusy: (busy: boolean) => void;
  readonly readItems: () => Promise<BulkAssignmentItem[]>;
  readonly refresh: () => Promise<void>;
  readonly onConfirmedActiveItems?: (
    confirmedIds: readonly string[],
    plan: BulkAssignmentPlan,
  ) => void;
}

export interface MatrixVerification {
  readonly enabledById: Map<string, boolean>;
  results?: readonly BulkAssignmentResult[];
}

export interface BulkAssignmentDialogActions {
  readonly onExecute: (
    plan: BulkAssignmentPlan,
    onResult: (result: BulkAssignmentResult) => void,
  ) => Promise<void | "installation_changed">;
  readonly onVerifyUnchanged: (plan: BulkAssignmentPlan) => Promise<boolean>;
  readonly onVerifyPending: (
    plan: BulkAssignmentPlan,
    pendingIds: readonly string[],
    matrix?: MatrixVerification,
  ) => Promise<readonly BulkAssignmentResult[]>;
  readonly onRefresh: () => Promise<void>;
}

type SingleResource = {
  id: string;
  name: string;
  preconfiguredTargets?: readonly string[];
};
export type AssignmentIntent = "toggle" | "save" | "revoke" | "apply";

export interface SingleMcpPreconfigurePrompt<
  T extends SingleResource = McpServer,
> {
  readonly server: T;
  readonly app: McpTargetId;
  readonly enabled: boolean;
}

export type SingleMcpFeedback = AssignmentMessage;

export interface UseSingleMcpAssignmentActionOptions<
  T extends SingleResource = McpServer,
> {
  readonly kind?: BulkAssignmentKind;
  readonly ports: FeaturePorts;
  readonly recovery?: AssignmentRecovery;
  readonly writeLockRef: MutableRefObject<boolean>;
  readonly setBusy: (busy: boolean) => void;
  readonly readItems: () => Promise<BulkAssignmentItem[]>;
  readonly toBulkItem: (server: T) => BulkAssignmentItem;
  readonly refresh: () => Promise<void>;
  readonly onWorkBuddyConfirmed?: (serverId: string) => void;
  readonly onConfirmed?: (enabled: boolean) => void;
}

export type ResolvedTargetInstallState =
  | "installed"
  | "uninstalled"
  | "unknown";

export function assignmentTargetLabel(target: SkillTargetId): string {
  return SKILL_TARGETS.find((entry) => entry.id === target)?.label ?? target;
}

function createPendingWriteError(): Error {
  return Object.assign(
    new UserFacingError("另一项操作仍在执行，请稍后重新预览。"),
    { code: "uncommitted" as const },
  );
}

function formatNamedUndoSummary(
  kind: BulkAssignmentKind,
  target: SkillTargetId,
  enabled: boolean,
  confirmedItems: readonly BulkAssignmentResult[],
): string {
  const targetLabel = assignmentTargetLabel(target);
  const actionLabel = enabled ? "启用" : "停用";
  if (confirmedItems.length === 1) {
    return `已为 ${targetLabel} ${actionLabel} ${confirmedItems[0].name}`;
  }
  return `已为 ${targetLabel} ${actionLabel} ${confirmedItems.length} 个 ${kind === "MCP" ? "MCP" : "Skill"}`;
}

function reconcileWithAcknowledgedRecord(
  plan: BulkAssignmentPlan,
  results: readonly BulkAssignmentResult[],
  record: PendingAssignment,
): {
  readonly ok: boolean;
  readonly results: BulkAssignmentResult[];
  readonly snapshotId: string | null;
} {
  if (
    record.operationId !== plan.operationId ||
    record.preconfigureOnly !== Boolean(plan.preconfigureOnly) ||
    record.state === "pending_verification"
  ) {
    return { ok: false, results: [...results], snapshotId: null };
  }
  const changedSet = new Set(record.changedIndices);
  const missingCountInResults = results.filter(
    (entry) =>
      !record.operations.some(
        (op) =>
          op.id === entry.id &&
          op.target === plan.target &&
          op.enabled === plan.enabled,
      ),
  ).length;
  const canResolveMissingAsConflict =
    record.state === "conflict" &&
    record.missingCount > 0 &&
    missingCountInResults <= record.missingCount;
  if (missingCountInResults > 0 && !canResolveMissingAsConflict) {
    return { ok: false, results: [...results], snapshotId: null };
  }
  const next = results.map((entry): BulkAssignmentResult => {
    const opIndex = record.operations.findIndex(
      (op) =>
        op.id === entry.id &&
        op.target === plan.target &&
        op.enabled === plan.enabled,
    );
    if (opIndex < 0) {
      return {
        id: entry.id,
        name: entry.name,
        target: plan.target,
        status: "conflict",
      };
    }
    const existingAuth = toAuthoritativeAssignmentStatus(entry.status);
    if (record.state === "conflict" || record.state === "failed") {
      return {
        id: entry.id,
        name: entry.name,
        target: plan.target,
        status: record.state,
      };
    }
    if (existingAuth === "conflict" || existingAuth === "failed") {
      return entry;
    }
    if (record.state === "confirmed") {
      const changed = changedSet.has(opIndex);
      return {
        id: entry.id,
        name: entry.name,
        target: plan.target,
        status: changed ? "confirmed" : "unchanged",
        ...(changed && record.preconfigureOnly
          ? { preconfiguredOnly: true }
          : {}),
      };
    }
    return {
      id: entry.id,
      name: entry.name,
      target: plan.target,
      status: "unchanged",
    };
  });
  return {
    ok: true,
    results: next,
    snapshotId: record.state === "confirmed" ? record.snapshotId : null,
  };
}

// A single native transaction has one final receipt. Do not publish provisional
// callbacks (or release individual locks) before that receipt is reconciled.
async function executeWithReceipt(
  plan: BulkAssignmentPlan,
  targetId: AssignmentKind,
  readItems: () => Promise<BulkAssignmentItem[]>,
  assign: (
    args: BatchAssignmentMutationArgs,
  ) => Promise<BatchAssignmentMutationResponse>,
  onResult: (result: BulkAssignmentResult) => void,
  recovery: AssignmentRecovery | undefined,
  deferDelivery = false,
): Promise<BatchAssignmentOutcome & { present?: AssignmentPresentation }> {
  const submission: { record?: PendingAssignment; received?: boolean } = {};
  const outcome = await executeBatchAssignmentWithSnapshot(
    plan,
    readItems,
    async (args) => {
      if (args.operationId) {
        submission.record = {
          operationId: args.operationId,
          targetId,
          preconfigureOnly: Boolean(args.preconfigureOnly),
          operations: args.ids.map((id) => ({
            id,
            target: args.target,
            enabled: args.enabled,
          })),
          state: "pending_verification",
          missingCount: 0,
          changedIndices: [],
          snapshotId: null,
        };
      }
      const reply = await assign(args);
      submission.received = reply.operationId === args.operationId;
      return reply;
    },
  );
  const { record, received } = submission;
  let final = outcome;
  let present: AssignmentPresentation | undefined;
  if (record && recovery) {
    const acked = await recovery.afterBatch(
      outcome,
      Boolean(received),
      record,
      deferDelivery,
    );
    const submitted = new Set(record.operations.map((op) => op.id));
    const submittedResults = outcome.results.filter((row) =>
      submitted.has(row.id),
    );
    const reconciled =
      acked?.ok && acked.record
        ? reconcileWithAcknowledgedRecord(plan, submittedResults, acked.record)
        : null;
    const pending =
      outcome.pendingVerificationCount > 0 ||
      acked?.ok === false ||
      reconciled?.ok === false;
    if (!pending && acked?.ok) present = acked.present;
    if (pending || reconciled) {
      const verified = new Map(
        reconciled?.results.map((result) => [result.id, result]),
      );
      const results = outcome.results.map((row): BulkAssignmentResult => {
        if (!submitted.has(row.id)) return row;
        if (!pending) return verified.get(row.id) ?? row;
        return {
          id: row.id,
          name: row.name,
          target: plan.target,
          status: "pending_verification",
          verificationReason:
            outcome.submittedReadbackFailedCount ||
            (received && outcome.committedSnapshotId)
              ? "submitted_readback_failed"
              : "response_lost",
        };
      });
      const counts = summarizeBulkAssignmentResults(results);
      const snapshotId = reconciled?.snapshotId ?? null;
      const canNotifyUndo =
        !pending &&
        !plan.preconfigureOnly &&
        isChangeSnapshotId(snapshotId) &&
        counts.confirmedNetChangedCount > 0 &&
        counts.confirmedNetChangedCount <= outcome.submittedCount;
      final = {
        ...outcome,
        ...counts,
        results,
        changedCount: counts.confirmedNetChangedCount,
        committedSnapshotId: pending ? outcome.committedSnapshotId : snapshotId,
        snapshotId: canNotifyUndo ? snapshotId : null,
        canNotifyUndo,
      };
    }
  }
  for (const row of final.results) onResult(row);
  return present ? { ...final, present } : final;
}

export async function resolveFreshTargetInstallState(
  ports: FeaturePorts,
  target: SkillTargetId,
  onRead?: (state: AgentInstallReadiness) => void,
): Promise<ResolvedTargetInstallState> {
  const entry = PRODUCT_DIRECTORY.find((item) => item.assignmentId === target);
  if (!entry) return "unknown";
  try {
    const readiness = await ports.agentInstallReadiness.get(entry.agentId);
    if (readiness.agentId !== entry.agentId) return "unknown";
    onRead?.(readiness);
    if (
      readiness.installState === "installed" ||
      readiness.installState === "installed_not_runnable"
    ) {
      return "installed";
    }
    if (readiness.installState === "not_installed") {
      return "uninstalled";
    }
    return "unknown";
  } catch {
    return "unknown";
  }
}

export function publishAssignmentUndo(
  kind: BulkAssignmentKind,
  plan: BulkAssignmentPlan,
  outcome: BatchAssignmentOutcome,
) {
  const toast = resolveUndoToastForBulkAssignment(
    plan,
    outcome,
    kind,
    assignmentTargetLabel(plan.target),
  );
  if (toast && isChangeSnapshotId(toast.snapshotId)) {
    notifyUndoableChange({
      snapshotId: toast.snapshotId,
      summary: toast.summary,
      apps: [...toast.apps],
    });
  }
}

export function useBulkAssignmentActions({
  kind,
  assignTargetId,
  ports,
  recovery,
  writeLockRef,
  setBusy,
  readItems,
  refresh,
  onConfirmedActiveItems,
}: UseBulkAssignmentActionsOptions): BulkAssignmentDialogActions {
  const queryClient = useQueryClient();
  const onVerifyUnchanged = useCallback(
    async (plan: BulkAssignmentPlan) => {
      const args = assignmentRequest(plan);
      if (
        !args.ids.length ||
        args.ids.some((id) => args.expectedIdentities?.[id]?.id !== id)
      )
        return false;
      const state = await resolveFreshTargetInstallState(ports, plan.target);
      if (state !== (plan.preconfigureOnly ? "uninstalled" : "installed"))
        return false;
      return ports.changeSnapshots.verifyAssignment(assignTargetId, args);
    },
    [assignTargetId, ports],
  );

  const onExecute = useCallback(
    async (
      plan: BulkAssignmentPlan,
      onResult: (result: BulkAssignmentResult) => void,
    ) => {
      if (writeLockRef.current || recovery?.blocked) {
        throw createPendingWriteError();
      }
      writeLockRef.current = true;
      setBusy(true);
      let readbackFailed = false;
      let installationChanged = false;
      try {
        const outcome = await executeWithReceipt(
          plan,
          assignTargetId,
          readItems,
          async (args) => {
            // Re-read after the resource preflight, immediately before submission.
            // A changed target never converts a live write into a preference or vice versa.
            const state = await resolveFreshTargetInstallState(
              ports,
              plan.target,
              (readiness) => {
                queryClient.setQueryData(
                  featureKeys.agentInstallReadiness(readiness.agentId),
                  readiness,
                );
              },
            );
            if (
              state !== (plan.preconfigureOnly ? "uninstalled" : "installed")
            ) {
              installationChanged = true;
              throw Object.assign(
                new UserFacingError("安装状态已变化，请重新预览。"),
                { outcome: "uncommitted" },
              );
            }
            return ports.changeSnapshots.assign(assignTargetId, args);
          },
          onResult,
          recovery,
        );
        if (installationChanged) return "installation_changed" as const;
        readbackFailed = outcome.submittedReadbackFailedCount > 0;
        publishAssignmentUndo(kind, plan, outcome);
        if (!plan.preconfigureOnly && outcome.confirmedNetChangedCount > 0) {
          const confirmedIds = outcome.results
            .filter((entry) => entry.status === "confirmed")
            .map((entry) => entry.id);
          if (confirmedIds.length > 0) {
            onConfirmedActiveItems?.(confirmedIds, plan);
          }
        }
      } finally {
        try {
          if (readbackFailed) {
            // Do not block the read-only verify button behind a slow query retry backoff after readback failure.
            void refresh().catch(() => {});
          } else {
            await refresh();
          }
        } catch {
          /* Release lock even if refresh fails. */
        } finally {
          setBusy(false);
          writeLockRef.current = false;
        }
      }
    },
    [
      assignTargetId,
      kind,
      onConfirmedActiveItems,
      ports,
      queryClient,
      recovery,
      readItems,
      refresh,
      setBusy,
      writeLockRef,
    ],
  );

  const onVerifyPending = useCallback(
    async (
      plan: BulkAssignmentPlan,
      pendingIds: readonly string[],
      matrix?: MatrixVerification,
    ): Promise<readonly BulkAssignmentResult[]> => {
      if (
        plan.operationId &&
        recovery &&
        (matrix?.results || recovery.owns(plan.operationId))
      ) {
        // One native verification settles the entire operation. Keep the
        // per-direction groups for callbacks such as WorkBuddy enablement.
        const results =
          matrix?.results ??
          (matrix
            ? await recovery.verify(
                plan,
                [...matrix.enabledById.keys()],
                matrix.enabledById,
              )
            : await recovery.verify(plan, pendingIds));
        if (matrix) matrix.results = results;
        const verified = matrix
          ? results.filter(
              (entry) => matrix.enabledById.get(entry.id) === plan.enabled,
            )
          : results;
        if (!plan.preconfigureOnly) {
          const confirmedIds = verified
            .filter((entry) => entry.status === "confirmed")
            .map((entry) => entry.id);
          if (confirmedIds.length > 0) {
            onConfirmedActiveItems?.(confirmedIds, plan);
          }
        }
        return verified;
      }
      const receiptBox: {
        current: BackendOperationReconciliationReceipt | null;
      } = { current: null };
      const lookup = async (
        operationId: string,
      ): Promise<BackendOperationReconciliationReceipt | null> => {
        // Propagate errors so unknown or unprovable status is never treated as uncommitted (null).
        const receipt =
          await ports.changeSnapshots.lookupAssignment(operationId);
        receiptBox.current = receipt;
        return receipt;
      };
      let verified = await reconcilePendingAssignment(
        plan,
        pendingIds,
        readItems,
        lookup,
      );
      const inFlight = Boolean(
        plan.operationId && isBulkAssignmentOperationInFlight(plan.operationId),
      );
      const allSettled =
        !inFlight &&
        Boolean(plan.operationId) &&
        verified.length === pendingIds.length &&
        !verified.some((entry) => entry.status === "pending_verification");
      let ackSnapshotId: string | null | undefined;
      if (allSettled && plan.operationId && recovery) {
        const acked = await recovery.ack(plan.operationId);
        if (!acked.ok) {
          return verified.map((entry) => ({
            id: entry.id,
            name: entry.name,
            target: plan.target,
            status: "pending_verification" as const,
            verificationReason: "response_lost" as const,
          }));
        }
        if (acked.record) {
          const reconciled = reconcileWithAcknowledgedRecord(
            plan,
            verified,
            acked.record,
          );
          if (!reconciled.ok) {
            return verified.map((entry) => ({
              id: entry.id,
              name: entry.name,
              target: plan.target,
              status: "pending_verification" as const,
              verificationReason: "response_lost" as const,
            }));
          }
          verified = reconciled.results;
          ackSnapshotId = reconciled.snapshotId;
        }
      }
      try {
        await refresh();
      } catch {
        /* Preserve reconciled status even if query invalidation fails. */
      }
      if (!plan.preconfigureOnly && !inFlight) {
        const confirmedItems = verified.filter(
          (entry) => entry.status === "confirmed",
        );
        if (confirmedItems.length > 0) {
          const receipt = receiptBox.current;
          const resolvedSnapshotId =
            ackSnapshotId !== undefined
              ? ackSnapshotId
              : receipt !== null && receipt.operationId === plan.operationId
                ? receipt.snapshotId
                : null;
          if (isChangeSnapshotId(resolvedSnapshotId)) {
            notifyUndoableChange({
              snapshotId: resolvedSnapshotId,
              summary: formatNamedUndoSummary(
                kind,
                plan.target,
                plan.enabled,
                confirmedItems,
              ),
              apps: [plan.target],
            });
          }
          onConfirmedActiveItems?.(
            confirmedItems.map((entry) => entry.id),
            plan,
          );
        }
      }
      return verified;
    },
    [kind, onConfirmedActiveItems, ports, readItems, refresh, recovery],
  );

  const onRefresh = useCallback(async () => {
    await refresh();
  }, [refresh]);

  return { onExecute, onVerifyUnchanged, onVerifyPending, onRefresh };
}

/** The caller holds its page write lock. One operation covers all items at a target. */
export async function executeTrackedAssignment(
  kind: BulkAssignmentKind,
  plan: BulkAssignmentPlan,
  ports: FeaturePorts,
  readItems: () => Promise<BulkAssignmentItem[]>,
  recovery?: AssignmentRecovery,
) {
  if (
    recovery?.blocked ||
    plan.items.some(({ id }) => {
      const key = bulkAssignmentPendingLockKey(kind, plan.target, id);
      return (
        getBulkAssignmentPendingLocksSnapshot()[key] ||
        getBulkAssignmentInFlightLocksSnapshot()[key]
      );
    })
  )
    return null;
  const outcomeBox: {
    current: Awaited<ReturnType<typeof executeWithReceipt>> | null;
  } = {
    current: null,
  };
  await runTrackedBulkAssignmentExecution({
    kind,
    plan,
    execute: async (trackedPlan, onResult) => {
      const targetId = kind === "MCP" ? "mcp.toggle" : "skill.bulk";
      outcomeBox.current = await executeWithReceipt(
        trackedPlan,
        targetId,
        readItems,
        (args) => ports.changeSnapshots.assign(targetId, args),
        onResult,
        recovery,
        true,
      );
    },
  });
  return outcomeBox.current;
}

export function useSingleAssignmentAction<T extends SingleResource>({
  kind = "MCP",
  ports,
  recovery,
  writeLockRef,
  setBusy,
  readItems,
  toBulkItem,
  refresh,
  onWorkBuddyConfirmed,
  onConfirmed,
}: UseSingleMcpAssignmentActionOptions<T>) {
  const allPendingLocks = useSyncExternalStore(
    subscribeBulkAssignmentPendingLocks,
    getBulkAssignmentPendingLocksSnapshot,
    getBulkAssignmentPendingLocksSnapshot,
  );
  const allInFlightLocks = useSyncExternalStore(
    subscribeBulkAssignmentInFlightLocks,
    getBulkAssignmentInFlightLocksSnapshot,
    getBulkAssignmentInFlightLocksSnapshot,
  );

  const [preconfigurePrompt, setPreconfigurePrompt] =
    useState<SingleMcpPreconfigurePrompt<T> | null>(null);
  const [preconfigureConsent, setPreconfigureConsent] = useState(false);
  const [verifyingPending, setVerifyingPending] = useState(false);
  const [feedbackByServer, setFeedbackByServer] = useState<
    Readonly<Record<string, SingleMcpFeedback>>
  >({});
  const verifyLockRef = useRef(false);

  const setServerFeedback = useCallback(
    (serverId: string, feedback: SingleMcpFeedback | null) => {
      setFeedbackByServer((current) => {
        if (feedback === null) {
          if (!Object.prototype.hasOwnProperty.call(current, serverId)) {
            return current;
          }
          const next = { ...current };
          delete next[serverId];
          return next;
        }
        return { ...current, [serverId]: feedback };
      });
    },
    [],
  );

  const getPendingLocksForServer = useCallback(
    (serverId: string): BulkAssignmentPendingLock[] =>
      Object.values(allPendingLocks).filter(
        (lock) => lock.kind === kind && lock.itemId === serverId,
      ),
    [allPendingLocks, kind],
  );

  const getInFlightLocksForServer = useCallback(
    (serverId: string): BulkAssignmentInFlightLock[] =>
      Object.values(allInFlightLocks).filter(
        (lock) => lock.kind === kind && lock.itemId === serverId,
      ),
    [allInFlightLocks, kind],
  );

  const getLockedTargetsForServer = useCallback(
    (serverId: string): McpTargetId[] => {
      const targets = new Set<McpTargetId>();
      for (const lock of Object.values(allPendingLocks)) {
        if (lock.kind === kind && lock.itemId === serverId) {
          targets.add(lock.target);
        }
      }
      for (const lock of Object.values(allInFlightLocks)) {
        if (lock.kind === kind && lock.itemId === serverId) {
          targets.add(lock.target);
        }
      }
      return [...targets];
    },
    [allPendingLocks, allInFlightLocks, kind],
  );

  const executeSingleUnderLock = useCallback(
    async (
      server: T,
      app: McpTargetId,
      enabled: boolean,
      preconfigureOnly: boolean,
    ) => {
      const plan: BulkAssignmentPlan = {
        target: app,
        enabled,
        operationId: createBulkAssignmentOperationId(),
        items: [toBulkItem(server)],
        ...(preconfigureOnly ? { preconfigureOnly: true } : {}),
      };
      const outcome = await executeTrackedAssignment(
        kind,
        plan,
        ports,
        readItems,
        recovery,
      );
      if (outcome && outcome.submittedReadbackFailedCount > 0) {
        void refresh().catch(() => {});
      } else {
        try {
          await refresh();
        } catch {
          /* Keep cached data visible if refresh fails. */
        }
      }
      // Refresh may still be pending when the user leaves. Keep the receipt
      // recoverable until this page can publish its feedback and undo action.
      const publish = (): SingleMcpFeedback | null => {
        const itemResult = outcome?.results[0];
        const authStatus = itemResult
          ? toAuthoritativeAssignmentStatus(itemResult.status)
          : "pending_verification";
        const targetLabel = assignmentTargetLabel(app);

        if (authStatus === "confirmed" && outcome) {
          if (preconfigureOnly) {
            if (enabled && !outcome.present) return null;
            return {
              tone: "info",
              text: enabled
                ? `已保存 ${targetLabel} 的预配置，安装后请手动应用。`
                : `已撤销 ${targetLabel} 的预配置，软件中的分配未变。`,
            };
          }
          publishAssignmentUndo(kind, plan, outcome);
          onConfirmed?.(enabled);
          if (app === "workbuddy" && enabled) {
            onWorkBuddyConfirmed?.(server.id);
          }
          return null;
        }

        if (authStatus === "unchanged") {
          return {
            tone: "info",
            text: preconfigureOnly
              ? "预配置已是目标状态，无需更改。"
              : "已保存的配置相同，无需更改。",
          };
        }

        if (authStatus === "pending_verification") return null;

        if (authStatus === "conflict") {
          return {
            tone: "warning",
            text: "配置已变化，未覆盖写入。检测到配置冲突或目标受限，请核对最新状态后再操作。",
          };
        }

        const uncommitted =
          itemResult?.failureReason === "pre_read_failed" ||
          itemResult?.failureReason === "uncommitted";
        return {
          tone: "error",
          text: uncommitted
            ? "分配未完成：尚未写入更改，请刷新后重试。"
            : "分配未完成：操作未完成，请刷新核对最新状态后再试。",
        };
      };
      if (outcome?.present) {
        outcome.present(() => {
          setServerFeedback(server.id, null);
          return publish();
        });
      } else {
        setServerFeedback(server.id, publish());
      }
    },
    [
      kind,
      onConfirmed,
      onWorkBuddyConfirmed,
      ports,
      readItems,
      recovery,
      refresh,
      setServerFeedback,
      toBulkItem,
    ],
  );

  const toggleSingle = useCallback(
    async (
      server: T,
      app: McpTargetId,
      enabled: boolean,
      intent: AssignmentIntent = "toggle",
    ) => {
      const lockKey = bulkAssignmentPendingLockKey(kind, app, server.id);
      if (
        Object.prototype.hasOwnProperty.call(
          getBulkAssignmentPendingLocksSnapshot(),
          lockKey,
        ) ||
        Object.prototype.hasOwnProperty.call(
          getBulkAssignmentInFlightLocksSnapshot(),
          lockKey,
        )
      ) {
        setServerFeedback(server.id, {
          tone: "warning",
          text: `${assignmentTargetLabel(app)} 仍有未结操作，已锁定禁止重复写入；请先点击「刷新核对」。`,
        });
        return;
      }
      if (writeLockRef.current || recovery?.blocked) return;
      writeLockRef.current = true;
      setBusy(true);
      try {
        if (
          intent === "revoke" &&
          !enabled &&
          server.preconfiguredTargets?.includes(app)
        ) {
          setPreconfigureConsent(false);
          setPreconfigurePrompt({ server, app, enabled: false });
          return;
        }
        const installState = await resolveFreshTargetInstallState(ports, app);
        if (installState === "unknown") {
          const targetLabel = assignmentTargetLabel(app);
          setServerFeedback(server.id, {
            tone: "warning",
            text: `${targetLabel} 安装状态未知，暂不可切换。无法确认 ${targetLabel} 是否已安装，未写入任何配置。请等待状态检测完成后再试。`,
          });
          return;
        }
        if (
          (intent === "save" && installState !== "uninstalled") ||
          (intent === "apply" && installState !== "installed") ||
          intent === "revoke" ||
          (!enabled && installState === "uninstalled")
        ) {
          setServerFeedback(server.id, {
            tone: "warning",
            text: "软件状态已变化，请刷新确认后再操作。",
          });
          return;
        }
        if (installState === "uninstalled") {
          setPreconfigureConsent(false);
          setPreconfigurePrompt({ server, app, enabled });
          return;
        }
        await executeSingleUnderLock(server, app, enabled, false);
      } finally {
        setBusy(false);
        writeLockRef.current = false;
      }
    },
    [
      executeSingleUnderLock,
      recovery,
      kind,
      ports,
      setBusy,
      setServerFeedback,
      writeLockRef,
    ],
  );

  const cancelPreconfigurePrompt = useCallback(() => {
    setPreconfigureConsent(false);
    setPreconfigurePrompt(null);
  }, []);

  const confirmPreconfigurePrompt = useCallback(async () => {
    if (
      !preconfigurePrompt ||
      (preconfigurePrompt.enabled && !preconfigureConsent)
    )
      return;
    if (writeLockRef.current || recovery?.blocked) return;
    const { server, app, enabled } = preconfigurePrompt;
    const lockKey = bulkAssignmentPendingLockKey(kind, app, server.id);
    if (
      Object.prototype.hasOwnProperty.call(
        getBulkAssignmentPendingLocksSnapshot(),
        lockKey,
      ) ||
      Object.prototype.hasOwnProperty.call(
        getBulkAssignmentInFlightLocksSnapshot(),
        lockKey,
      )
    ) {
      setPreconfigureConsent(false);
      setPreconfigurePrompt(null);
      return;
    }

    writeLockRef.current = true;
    setBusy(true);
    setPreconfigureConsent(false);
    setPreconfigurePrompt(null);
    try {
      const freshInstallState = enabled
        ? await resolveFreshTargetInstallState(ports, app)
        : null;
      if (enabled && freshInstallState !== "uninstalled") {
        const targetLabel = assignmentTargetLabel(app);
        const text =
          freshInstallState === "unknown"
            ? `${targetLabel} 安装状态未知，当前预配置确认已失效，未写入任何配置。`
            : `${targetLabel} 安装状态已变为已安装，当前预配置确认已失效，请直接重新切换。`;
        setServerFeedback(server.id, { tone: "warning", text });
        return;
      }
      await executeSingleUnderLock(server, app, enabled, true);
    } finally {
      setBusy(false);
      writeLockRef.current = false;
    }
  }, [
    executeSingleUnderLock,
    recovery,
    kind,
    ports,
    preconfigureConsent,
    preconfigurePrompt,
    setBusy,
    setServerFeedback,
    writeLockRef,
  ]);

  const verifyPendingForServer = useCallback(
    async (serverId: string, currentItems: readonly BulkAssignmentItem[]) => {
      if (verifyLockRef.current) return;
      const allPending = Object.values(getBulkAssignmentPendingLocksSnapshot());
      const serverPendingLocks = allPending.filter(
        (lock) => lock.kind === kind && lock.itemId === serverId,
      );
      const inFlightLocks = Object.values(
        getBulkAssignmentInFlightLocksSnapshot(),
      ).filter((lock) => lock.kind === kind && lock.itemId === serverId);

      if (serverPendingLocks.length === 0) {
        if (inFlightLocks.length > 0) {
          setServerFeedback(serverId, {
            tone: "warning",
            text: "当前仍有操作正在后台执行，暂未收到最终结果，已继续锁定禁止重复提交。",
          });
        }
        return;
      }

      if (
        recovery &&
        serverPendingLocks.some((lock) => recovery.owns(lock.operationId))
      ) {
        const settled = await recovery.scan();
        for (const record of settled.values()) {
          if (record.state !== "confirmed" || record.preconfigureOnly) continue;
          const workbuddyConfirmed = record.changedIndices.some((idx) => {
            const op = record.operations[idx];
            return (
              op?.id === serverId &&
              op.target === "workbuddy" &&
              op.enabled === true
            );
          });
          if (workbuddyConfirmed) onWorkBuddyConfirmed?.(serverId);
        }
        return;
      }
      const relevantOperationIds = new Set(
        serverPendingLocks.map((lock) => lock.operationId),
      );
      const locksToVerify = allPending.filter(
        (lock) =>
          lock.kind === kind && relevantOperationIds.has(lock.operationId),
      );

      verifyLockRef.current = true;
      setVerifyingPending(true);
      setServerFeedback(serverId, null);
      try {
        const batches = reconstructBulkAssignmentVerificationPlans(
          locksToVerify,
          currentItems,
        );
        const locksByKey = new Map<string, BulkAssignmentPendingLock>();
        for (const lock of locksToVerify) {
          locksByKey.set(
            `${lock.operationId}\u0000${lock.target}\u0000${lock.itemId}`,
            lock,
          );
        }

        let resolvedConfirmed = 0;
        let resolvedPreconfigured = 0;
        let resolvedUnchanged = 0;
        let resolvedConflict = 0;
        let resolvedFailed = 0;
        let stillPending = 0;

        for (const { plan: lockPlan, pendingIds: lockIds } of batches) {
          const receiptBox: {
            current: BackendOperationReconciliationReceipt | null;
          } = { current: null };
          const lookup = async (
            operationId: string,
          ): Promise<BackendOperationReconciliationReceipt | null> => {
            // Propagate errors so unknown/unprovable lookup is never treated as uncommitted.
            const receipt =
              await ports.changeSnapshots.lookupAssignment(operationId);
            receiptBox.current = receipt;
            return receipt;
          };
          const verified = await reconcilePendingAssignment(
            lockPlan,
            lockIds,
            readItems,
            lookup,
          );
          const merged = mergeVerificationResultsByKey(
            verified,
            lockPlan.target,
            new Set(lockIds),
          );
          const currentInFlight = getBulkAssignmentInFlightLocksSnapshot();
          const candidateKeysToRelease: string[] = [];
          const candidateLocksToRelease: BulkAssignmentPendingLock[] = [];
          const locksToRetain: BulkAssignmentPendingLock[] = [];
          const settledEntries: BulkAssignmentResult[] = [];
          const returnedIds = new Set<string>();
          let batchStillPendingForServer = 0;

          for (const entry of merged.ordered) {
            returnedIds.add(entry.id);
            const lock = locksByKey.get(
              `${lockPlan.operationId ?? ""}\u0000${lockPlan.target}\u0000${entry.id}`,
            );
            if (!lock) continue;

            if (
              Object.prototype.hasOwnProperty.call(currentInFlight, lock.key)
            ) {
              locksToRetain.push(lock);
              if (entry.id === serverId) batchStillPendingForServer += 1;
              continue;
            }

            const authStatus = toAuthoritativeAssignmentStatus(entry.status);
            if (authStatus === "pending_verification") {
              const nextReason: PendingVerificationReason =
                merged.contradictedKeys.size > 0
                  ? "response_lost"
                  : (entry.verificationReason ?? lock.reason);
              locksToRetain.push({ ...lock, reason: nextReason });
              if (entry.id === serverId) batchStillPendingForServer += 1;
              continue;
            }

            candidateKeysToRelease.push(lock.key);
            candidateLocksToRelease.push(lock);
            settledEntries.push(entry);
          }

          for (const lockId of lockIds) {
            if (returnedIds.has(lockId)) continue;
            if (lockId === serverId) batchStillPendingForServer += 1;
          }

          const releaseKeySet = new Set(candidateKeysToRelease);
          const readyToAck = Boolean(
            lockPlan.operationId &&
              candidateKeysToRelease.length === lockIds.length &&
              !isBulkAssignmentOperationInFlight(lockPlan.operationId) &&
              !Object.values(getBulkAssignmentPendingLocksSnapshot()).some(
                (lock) =>
                  lock.operationId === lockPlan.operationId &&
                  !releaseKeySet.has(lock.key),
              ),
          );

          let finalEntries = settledEntries;
          let ackSnapshotId: string | null | undefined;
          let ackFailedForBatch = false;
          if (readyToAck && lockPlan.operationId && recovery) {
            const acked = await recovery.ack(lockPlan.operationId);
            if (!acked.ok) {
              ackFailedForBatch = true;
            } else if (acked.record) {
              const reconciled = reconcileWithAcknowledgedRecord(
                lockPlan,
                settledEntries,
                acked.record,
              );
              if (!reconciled.ok) {
                ackFailedForBatch = true;
              } else {
                finalEntries = reconciled.results;
                ackSnapshotId = reconciled.snapshotId;
              }
            }
          }

          if (ackFailedForBatch) {
            for (const lock of candidateLocksToRelease) {
              locksToRetain.push({ ...lock, reason: "response_lost" });
              if (lock.itemId === serverId) batchStillPendingForServer += 1;
            }
            upsertBulkAssignmentPendingLocks(locksToRetain);
            stillPending += batchStillPendingForServer;
            continue;
          }

          const batchActiveConfirmed: BulkAssignmentResult[] = [];
          for (const entry of finalEntries) {
            const lock = locksByKey.get(
              `${lockPlan.operationId ?? ""}\u0000${lockPlan.target}\u0000${entry.id}`,
            );
            if (!lock) continue;
            const authStatus = toAuthoritativeAssignmentStatus(entry.status);
            if (authStatus === "confirmed") {
              if (lock.preconfigureOnly) {
                if (entry.id === serverId) resolvedPreconfigured += 1;
              } else {
                batchActiveConfirmed.push(entry);
                if (entry.id === serverId) resolvedConfirmed += 1;
              }
            } else if (entry.id === serverId) {
              if (authStatus === "unchanged") {
                resolvedUnchanged += 1;
              } else if (authStatus === "conflict") {
                resolvedConflict += 1;
              } else {
                resolvedFailed += 1;
              }
            }
          }

          stillPending += batchStillPendingForServer;
          releaseBulkAssignmentPendingLocks(
            candidateKeysToRelease,
            lockPlan.operationId,
          );
          upsertBulkAssignmentPendingLocks(locksToRetain);

          if (batchActiveConfirmed.length > 0 && !lockPlan.preconfigureOnly) {
            const receipt = receiptBox.current;
            const resolvedSnapshotId =
              ackSnapshotId !== undefined
                ? ackSnapshotId
                : receipt !== null &&
                    receipt.operationId === lockPlan.operationId
                  ? receipt.snapshotId
                  : null;
            if (isChangeSnapshotId(resolvedSnapshotId)) {
              notifyUndoableChange({
                snapshotId: resolvedSnapshotId,
                summary: formatNamedUndoSummary(
                  kind,
                  lockPlan.target,
                  lockPlan.enabled,
                  batchActiveConfirmed,
                ),
                apps: [lockPlan.target],
              });
            }
            if (lockPlan.target === "workbuddy" && lockPlan.enabled) {
              for (const confirmed of batchActiveConfirmed) {
                onWorkBuddyConfirmed?.(confirmed.id);
              }
            }
          }
        }

        if (stillPending > 0) {
          setServerFeedback(serverId, {
            tone: "warning",
            text: "只读核对已完成，但暂未确认最终状态，相关开关仍保持锁定，请稍后再次点击「刷新核对」。",
          });
        } else if (
          resolvedPreconfigured > 0 &&
          resolvedConflict === 0 &&
          resolvedFailed === 0
        ) {
          setServerFeedback(serverId, {
            tone: "info",
            text: "已核对预配置，未更改软件中的分配。",
          });
        } else if (resolvedConflict > 0) {
          setServerFeedback(serverId, {
            tone: "warning",
            text: "核对完成：配置已变化或目标受限，未覆盖写入，请检查最新状态后再操作。",
          });
        } else if (resolvedFailed > 0) {
          setServerFeedback(serverId, {
            tone: "error",
            text: "核对完成：尚未写入更改，已解除锁定，可重新操作。",
          });
        } else if (resolvedUnchanged > 0 && resolvedConfirmed === 0) {
          setServerFeedback(serverId, {
            tone: "info",
            text: "核对完成：已是目标状态，无需更改。",
          });
        } else {
          setServerFeedback(serverId, null);
        }
      } catch {
        setServerFeedback(serverId, {
          tone: "warning",
          text: "只读核对失败，暂未确认提交状态；相关开关仍保持锁定，请稍后再次点击「刷新核对」，严禁自动重试写入。",
        });
      } finally {
        try {
          await refresh();
        } catch {
          /* Keep reconciled status even if query invalidation fails. */
        } finally {
          verifyLockRef.current = false;
          setVerifyingPending(false);
        }
      }
    },
    [
      kind,
      onWorkBuddyConfirmed,
      ports,
      readItems,
      refresh,
      recovery,
      setServerFeedback,
    ],
  );

  return {
    toggleSingle,
    toggleSingleMcp: toggleSingle,
    preconfigurePrompt,
    preconfigureConsent,
    setPreconfigureConsent,
    cancelPreconfigurePrompt,
    confirmPreconfigurePrompt,
    verifyingPending,
    feedbackByServer,
    getPendingLocksForServer,
    getInFlightLocksForServer,
    getLockedTargetsForServer,
    verifyPendingForServer,
  };
}

export const useSingleMcpAssignmentAction =
  useSingleAssignmentAction<McpServer>;

/** Matrix changes can only affect an installed target, never a stored preference. */
export async function rejectUninstalledMatrixTargets<
  T extends {
    target: SkillTargetId;
    change: { itemId: string; itemName: string; targetLabel: string };
  },
>(
  ports: FeaturePorts,
  pending: T[],
  failed: {
    itemId: string;
    itemName?: string;
    targetId: string;
    targetLabel?: string;
    reason?: string;
  }[],
) {
  const states = new Map(
    await Promise.all(
      [...new Set(pending.map((row) => row.target))].map(
        async (target) =>
          [
            target,
            await resolveFreshTargetInstallState(ports, target),
          ] as const,
      ),
    ),
  );
  return pending.filter(({ target, change }) => {
    const state = states.get(target);
    if (state === "installed") return true;
    failed.push({
      itemId: change.itemId,
      itemName: change.itemName,
      targetId: target,
      targetLabel: change.targetLabel,
      reason:
        state === "uninstalled"
          ? "软件未安装，未写入。请在列表详情中展开未安装软件，选择仅保存预配置。"
          : "无法确认软件是否安装，未写入。请刷新后重试。",
    });
    return false;
  });
}
