import type { SkillTargetId } from "./directory";

/** Closed five-state protocol status for bulk assignment (#499 AC-2). */
export type AuthoritativeAssignmentStatus =
  | "unchanged"
  | "confirmed"
  | "pending_verification"
  | "conflict"
  | "failed";

/**
 * Distinguishes the two `pending_verification` subtypes:
 * - `submitted_readback_failed`: backend returned commit evidence, but post-commit readback failed/mismatched.
 * - `response_lost`: response was lost or transport threw without proof of non-commit or full rollback.
 */
export type PendingVerificationReason =
  | "submitted_readback_failed"
  | "response_lost";

/**
 * Backward-compatible item status union.
 * Legacy `"drift"` and `"read_only"` remain explicit conflict causes and normalize
 * to `"conflict"` via `toAuthoritativeAssignmentStatus`.
 */
export type BulkAssignmentResultStatus =
  | AuthoritativeAssignmentStatus
  | "drift"
  | "read_only";

/**
 * Explicit four-state install status distinguishing legacy callers without
 * install-state data from callers that report an unknown target install state.
 */
export type BulkAssignmentTargetInstallState =
  | "compat_unprovided"
  | "installed"
  | "uninstalled"
  | "unknown";

export interface BulkAssignmentItem {
  id: string;
  name: string;
  identity: string;
  /** First assignment may adopt an observed Skill into SSOT. */
  allowAdoption?: boolean;
  readbackIdentity?: string;
  apps: Record<string, boolean | undefined>;
  readOnly?: boolean;
  readOnlyTargets?: readonly string[];
  /** Optional display source label (e.g. "本地" / "远程"). */
  sourceLabel?: string;
  /** Optional resource kind label override for row context. */
  resourceTypeLabel?: string;
  /** Optional version digest for future versioned backend conflict checks. */
  version?: string;
}

export interface BulkAssignmentPlan {
  target: SkillTargetId;
  enabled: boolean;
  items: BulkAssignmentItem[];
  /** Optional idempotency key for backend read-only operation reconciliation. */
  operationId?: string;
  /** True when targeting an uninstalled app after explicit preconfigure-only opt-in. */
  preconfigureOnly?: boolean;
}

export interface BulkAssignmentResult {
  id: string;
  name: string;
  status: BulkAssignmentResultStatus;
  /** Optional target scope for `(resourceId, target)` deduplication. */
  target?: SkillTargetId;
  /** Distinguishes commit-evidence readback failure vs lost-response unknown commit. */
  verificationReason?: PendingVerificationReason;
  /** Marks a confirmed write as uninstalled pre-provisioning only (not active in vendor app). */
  preconfiguredOnly?: boolean;
}

export type BulkAssignmentPreviewState =
  | "net_change"
  | "unchanged"
  | "read_only";

export interface BulkAssignmentPreviewEntry {
  readonly item: BulkAssignmentItem;
  readonly state: BulkAssignmentPreviewState;
  readonly currentValue: boolean | undefined;
}

export interface BulkAssignmentPreviewSummary {
  readonly totalCount: number;
  readonly netChangeCount: number;
  readonly unchangedCount: number;
  readonly readOnlyCount: number;
  readonly hasExecutableChanges: boolean;
  readonly allUnchanged: boolean;
  readonly allReadOnly: boolean;
  readonly entries: readonly BulkAssignmentPreviewEntry[];
}

export interface BulkAssignmentTargetPartition<
  T extends { readonly id: SkillTargetId; readonly label: string },
> {
  readonly installed: readonly T[];
  readonly unknown: readonly T[];
  readonly uninstalled: readonly T[];
  readonly primary: readonly T[];
  readonly hasInstallStateData: boolean;
}

export interface BulkAssignmentResultTracker {
  readonly target: SkillTargetId;
  readonly plannedKeys: ReadonlySet<string>;
  readonly byKey: Readonly<Record<string, BulkAssignmentResult>>;
  readonly totalCallbacks: number;
  readonly duplicateCallbackCount: number;
  readonly unexpectedCallbackCount: number;
  readonly duplicateCountsByKey: Readonly<Record<string, number>>;
}

export interface BulkAssignmentExecutionSummary {
  readonly totalPlanned: number;
  readonly reportedCount: number;
  readonly unreportedItemIds: readonly string[];
  readonly unreportedCount: number;
  readonly unchangedCount: number;
  readonly confirmedNetChangedCount: number;
  readonly pendingVerificationCount: number;
  readonly submittedReadbackFailedCount: number;
  readonly responseLostCount: number;
  readonly conflictCount: number;
  readonly failedCount: number;
  readonly duplicateCallbackCount: number;
  readonly unexpectedCallbackCount: number;
  readonly hasError: boolean;
  readonly allSettledComplete: boolean;
}

export interface BatchAssignmentReceiptItem {
  id: string;
  status: BulkAssignmentResultStatus;
  verificationReason?: PendingVerificationReason;
}

export interface BatchAssignmentMutationArgs {
  ids: string[];
  target: SkillTargetId;
  enabled: boolean;
  expectedIdentities?: Record<string, Record<string, unknown>>;
  operationId?: string;
  preconfigureOnly?: boolean;
}

export interface BatchAssignmentMutationResponse {
  snapshotId: string | null;
  contractVersion?: number;
  operationId?: string;
  submittedCount?: number;
  confirmedNetChangedCount?: number;
  pendingVerificationCount?: number;
  conflictCount?: number;
  failedCount?: number;
  items?: readonly BatchAssignmentReceiptItem[];
}

export interface BackendOperationReconciliationReceipt {
  operationId: string;
  snapshotId: string | null;
  items: readonly BatchAssignmentReceiptItem[];
}

export interface BatchAssignmentOutcome {
  results: BulkAssignmentResult[];
  /**
   * Undoable snapshot ID exposed to callers.
   * Non-null only when `committedSnapshotId != null && confirmedNetChangedCount > 0`,
   * preventing contradictory Undo Toasts when zero net changes were confirmed.
   */
  snapshotId: string | null;
  /**
   * Raw backend snapshot ID returned as commit evidence, retained even when
   * post-commit readback fails (`pending_verification`).
   */
  committedSnapshotId: string | null;
  /** Legacy alias equal to `confirmedNetChangedCount`. */
  changedCount: number;
  operationId: string | null;
  submittedCount: number;
  confirmedNetChangedCount: number;
  unchangedCount: number;
  pendingVerificationCount: number;
  conflictCount: number;
  failedCount: number;
  canNotifyUndo: boolean;
}

export interface BulkAssignmentUndoToastPayload {
  readonly snapshotId: string;
  readonly summary: string;
  readonly apps: readonly SkillTargetId[];
  readonly confirmedCount: number;
}

const TARGET_LABEL_FALLBACK: Readonly<Record<SkillTargetId, string>> = {
  qoderwork: "QoderWork CN",
  "trae-work": "TRAE Work CN",
  workbuddy: "WorkBuddy",
  grokbuild: "Grok Build",
  codex: "Codex",
  claude: "Claude Code",
  opencode: "OpenCode",
};

const UNCOMMITTED_ERROR_CODES = new Set([
  "uncommitted",
  "rolled_back",
  "rejected_before_write",
  "validation_rejected",
]);

const CONFLICT_ERROR_CODES = new Set(["conflict", "drift", "read_only"]);

export function toAuthoritativeAssignmentStatus(
  status: BulkAssignmentResultStatus,
): AuthoritativeAssignmentStatus {
  if (status === "drift" || status === "read_only") return "conflict";
  return status;
}

export function bulkAssignmentResultKey(
  resourceId: string,
  target: SkillTargetId,
): string {
  return `${resourceId}\u0000${target}`;
}

export function resolveBulkAssignmentTargetInstallState(
  installStates:
    | Readonly<Partial<Record<SkillTargetId, boolean>>>
    | undefined,
  target: SkillTargetId,
): BulkAssignmentTargetInstallState {
  if (installStates === undefined) return "compat_unprovided";
  const state = installStates[target];
  if (state === true) return "installed";
  if (state === false) return "uninstalled";
  return "unknown";
}

export function dedupeBulkAssignmentItems(
  items: readonly BulkAssignmentItem[],
): BulkAssignmentItem[] {
  const seen = new Set<string>();
  const unique: BulkAssignmentItem[] = [];
  for (const item of items) {
    if (seen.has(item.id)) continue;
    seen.add(item.id);
    unique.push(item);
  }
  return unique;
}

export function partitionBulkAssignmentTargets<
  T extends { readonly id: SkillTargetId; readonly label: string },
>(
  targets: readonly T[],
  installStates?: Readonly<Partial<Record<SkillTargetId, boolean>>>,
): BulkAssignmentTargetPartition<T> {
  const seen = new Set<SkillTargetId>();
  const uniqueTargets: T[] = [];
  for (const target of targets) {
    if (seen.has(target.id)) continue;
    seen.add(target.id);
    uniqueTargets.push(target);
  }
  if (installStates === undefined) {
    return {
      installed: [],
      unknown: [],
      uninstalled: [],
      primary: uniqueTargets,
      hasInstallStateData: false,
    };
  }
  const installed: T[] = [];
  const unknown: T[] = [];
  const uninstalled: T[] = [];
  for (const target of uniqueTargets) {
    const state = installStates[target.id];
    if (state === true) installed.push(target);
    else if (state === false) uninstalled.push(target);
    else unknown.push(target);
  }
  return {
    installed,
    unknown,
    uninstalled,
    primary: [...installed, ...unknown],
    hasInstallStateData: true,
  };
}

export function analyzeBulkAssignmentPlan(
  items: readonly BulkAssignmentItem[],
  target: SkillTargetId,
  enabled: boolean,
): BulkAssignmentPreviewSummary {
  const uniqueItems = dedupeBulkAssignmentItems(items);
  const entries: BulkAssignmentPreviewEntry[] = [];
  let netChangeCount = 0;
  let unchangedCount = 0;
  let readOnlyCount = 0;

  for (const item of uniqueItems) {
    const currentValue = item.apps[target];
    let state: BulkAssignmentPreviewState;
    if (item.readOnlyTargets?.includes(target)) {
      state = "read_only";
      readOnlyCount += 1;
    } else if (currentValue === enabled) {
      state = "unchanged";
      unchangedCount += 1;
    } else {
      state = "net_change";
      netChangeCount += 1;
    }
    entries.push({ item, state, currentValue });
  }

  const totalCount = entries.length;
  return {
    totalCount,
    netChangeCount,
    unchangedCount,
    readOnlyCount,
    hasExecutableChanges: netChangeCount > 0,
    allUnchanged: totalCount > 0 && unchangedCount === totalCount,
    allReadOnly: totalCount > 0 && readOnlyCount === totalCount,
    entries,
  };
}

export function createBulkAssignmentResultTracker(
  plan: BulkAssignmentPlan,
): BulkAssignmentResultTracker {
  const plannedKeys = new Set<string>();
  for (const item of dedupeBulkAssignmentItems(plan.items)) {
    plannedKeys.add(bulkAssignmentResultKey(item.id, plan.target));
  }
  return {
    target: plan.target,
    plannedKeys,
    byKey: {},
    totalCallbacks: 0,
    duplicateCallbackCount: 0,
    unexpectedCallbackCount: 0,
    duplicateCountsByKey: {},
  };
}

export function recordBulkAssignmentResult(
  tracker: BulkAssignmentResultTracker,
  result: BulkAssignmentResult,
): BulkAssignmentResultTracker {
  const target = result.target ?? tracker.target;
  const key = bulkAssignmentResultKey(result.id, target);
  if (!tracker.plannedKeys.has(key)) {
    return {
      ...tracker,
      totalCallbacks: tracker.totalCallbacks + 1,
      unexpectedCallbackCount: tracker.unexpectedCallbackCount + 1,
    };
  }
  const isDuplicate = Object.prototype.hasOwnProperty.call(tracker.byKey, key);
  const previousDuplicates = tracker.duplicateCountsByKey[key] ?? 0;
  return {
    ...tracker,
    byKey: {
      ...tracker.byKey,
      [key]: { ...result, target },
    },
    totalCallbacks: tracker.totalCallbacks + 1,
    duplicateCallbackCount:
      tracker.duplicateCallbackCount + (isDuplicate ? 1 : 0),
    duplicateCountsByKey: isDuplicate
      ? {
          ...tracker.duplicateCountsByKey,
          [key]: previousDuplicates + 1,
        }
      : tracker.duplicateCountsByKey,
  };
}

export function summarizeBulkAssignmentExecution(
  plan: BulkAssignmentPlan,
  tracker: BulkAssignmentResultTracker,
  executionThrew: boolean,
): BulkAssignmentExecutionSummary {
  const uniqueItems = dedupeBulkAssignmentItems(plan.items);
  const unreportedItemIds: string[] = [];
  let reportedCount = 0;
  let unchangedCount = 0;
  let confirmedNetChangedCount = 0;
  let pendingVerificationCount = 0;
  let submittedReadbackFailedCount = 0;
  let responseLostCount = 0;
  let conflictCount = 0;
  let failedCount = 0;

  for (const item of uniqueItems) {
    const key = bulkAssignmentResultKey(item.id, plan.target);
    const result = tracker.byKey[key];
    if (!result) {
      unreportedItemIds.push(item.id);
      pendingVerificationCount += 1;
      responseLostCount += 1;
      continue;
    }
    reportedCount += 1;
    const authoritative = toAuthoritativeAssignmentStatus(result.status);
    switch (authoritative) {
      case "unchanged":
        unchangedCount += 1;
        break;
      case "confirmed":
        confirmedNetChangedCount += 1;
        break;
      case "pending_verification":
        pendingVerificationCount += 1;
        if (result.verificationReason === "submitted_readback_failed") {
          submittedReadbackFailedCount += 1;
        } else {
          responseLostCount += 1;
        }
        break;
      case "conflict":
        conflictCount += 1;
        break;
      case "failed":
        failedCount += 1;
        break;
    }
  }

  const unreportedCount = unreportedItemIds.length;
  const hasError = executionThrew || unreportedCount > 0;
  const allSettledComplete =
    uniqueItems.length > 0 &&
    !hasError &&
    failedCount === 0 &&
    pendingVerificationCount === 0 &&
    conflictCount === 0;

  return {
    totalPlanned: uniqueItems.length,
    reportedCount,
    unreportedItemIds,
    unreportedCount,
    unchangedCount,
    confirmedNetChangedCount,
    pendingVerificationCount,
    submittedReadbackFailedCount,
    responseLostCount,
    conflictCount,
    failedCount,
    duplicateCallbackCount: tracker.duplicateCallbackCount,
    unexpectedCallbackCount: tracker.unexpectedCallbackCount,
    hasError,
    allSettledComplete,
  };
}

export function selectRetryableBulkAssignmentIds(
  plan: BulkAssignmentPlan,
  tracker: BulkAssignmentResultTracker | null,
  mode: "unfinished" | "failed_only" = "unfinished",
): string[] {
  const uniqueItems = dedupeBulkAssignmentItems(plan.items);
  const retryIds: string[] = [];
  for (const item of uniqueItems) {
    const key = bulkAssignmentResultKey(item.id, plan.target);
    const result = tracker?.byKey[key];
    // Unreported items have unknown commit status and must be verified read-only first, never pre-selected for retry.
    if (!result) {
      continue;
    }
    const authoritative = toAuthoritativeAssignmentStatus(result.status);
    // Never auto-select pending_verification items for write retry; they must be verified read-only first.
    if (
      authoritative === "confirmed" ||
      authoritative === "unchanged" ||
      authoritative === "pending_verification"
    ) {
      continue;
    }
    if (mode === "failed_only" && authoritative !== "failed") {
      continue;
    }
    retryIds.push(item.id);
  }
  return retryIds;
}

export function resolveUndoToastForBulkAssignment(
  plan: BulkAssignmentPlan,
  outcome: BatchAssignmentOutcome,
  kind: "Skills" | "MCP",
  targetLabel?: string,
): BulkAssignmentUndoToastPayload | null {
  if (
    plan.preconfigureOnly ||
    outcome.committedSnapshotId === null ||
    outcome.confirmedNetChangedCount <= 0
  ) {
    return null;
  }
  const confirmedItems = outcome.results.filter(
    (entry) => entry.status === "confirmed",
  );
  const resolvedTarget = targetLabel ?? TARGET_LABEL_FALLBACK[plan.target];
  const actionLabel = plan.enabled ? "启用" : "停用";
  const summary =
    outcome.confirmedNetChangedCount === 1 && confirmedItems.length === 1
      ? `已为 ${resolvedTarget} ${actionLabel} ${confirmedItems[0].name}`
      : `已为 ${resolvedTarget} ${actionLabel} ${outcome.confirmedNetChangedCount} 个 ${kind === "MCP" ? "MCP" : "Skill"}`;

  return {
    snapshotId: outcome.committedSnapshotId,
    summary,
    apps: [plan.target],
    confirmedCount: outcome.confirmedNetChangedCount,
  };
}

function sameSets(a?: readonly string[], b?: readonly string[]): boolean {
  if (a === b) return true;
  const setA = new Set(a ?? []);
  const setB = new Set(b ?? []);
  if (setA.size !== setB.size) return false;
  for (const item of setA) {
    if (!setB.has(item)) return false;
  }
  return true;
}

function sameApps(
  a?: Record<string, boolean | undefined>,
  b?: Record<string, boolean | undefined>,
): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  const keysA = Object.keys(a).filter((key) => a[key] !== undefined);
  const keysB = Object.keys(b).filter((key) => b[key] !== undefined);
  if (keysA.length !== keysB.length) return false;
  for (const key of keysA) {
    if (a[key] !== b[key]) return false;
  }
  return true;
}

function unchanged(before: BulkAssignmentItem, current: BulkAssignmentItem) {
  return (
    before.identity === current.identity &&
    before.readOnly === current.readOnly &&
    sameSets(before.readOnlyTargets, current.readOnlyTargets) &&
    sameApps(before.apps, current.apps)
  );
}

function identityMatchesAfterWrite(
  current: BulkAssignmentItem,
  observed: BulkAssignmentItem,
): boolean {
  return (
    observed.identity === current.identity ||
    Boolean(
      current.allowAdoption &&
        current.readbackIdentity !== undefined &&
        observed.readbackIdentity === current.readbackIdentity,
    )
  );
}

function classifyMutationThrowStatus(
  error: unknown,
): "failed" | "conflict" | "pending_verification" {
  if (error && typeof error === "object") {
    const code = (error as { code?: unknown }).code;
    if (typeof code === "string") {
      if (UNCOMMITTED_ERROR_CODES.has(code)) return "failed";
      if (CONFLICT_ERROR_CODES.has(code)) return "conflict";
    }
    const outcome = (error as { outcome?: unknown }).outcome;
    if (outcome === "uncommitted" || outcome === "rolled_back") {
      return "failed";
    }
  }
  return "pending_verification";
}

function buildReceiptItemMap(
  items: readonly BatchAssignmentReceiptItem[],
): Map<string, BatchAssignmentReceiptItem> {
  const map = new Map<string, BatchAssignmentReceiptItem>();
  for (const entry of items) {
    const existing = map.get(entry.id);
    if (!existing) {
      map.set(entry.id, entry);
    } else if (existing.status !== entry.status) {
      map.set(entry.id, {
        id: entry.id,
        status: "pending_verification",
        verificationReason: "response_lost",
      });
    }
  }
  return map;
}

function countAuthoritativeResults(
  results: readonly BulkAssignmentResult[],
): Pick<
  BatchAssignmentOutcome,
  | "confirmedNetChangedCount"
  | "unchangedCount"
  | "pendingVerificationCount"
  | "conflictCount"
  | "failedCount"
> {
  let confirmedNetChangedCount = 0;
  let unchangedCount = 0;
  let pendingVerificationCount = 0;
  let conflictCount = 0;
  let failedCount = 0;

  for (const entry of results) {
    switch (toAuthoritativeAssignmentStatus(entry.status)) {
      case "confirmed":
        confirmedNetChangedCount += 1;
        break;
      case "unchanged":
        unchangedCount += 1;
        break;
      case "pending_verification":
        pendingVerificationCount += 1;
        break;
      case "conflict":
        conflictCount += 1;
        break;
      case "failed":
        failedCount += 1;
        break;
    }
  }

  return {
    confirmedNetChangedCount,
    unchangedCount,
    pendingVerificationCount,
    conflictCount,
    failedCount,
  };
}

/** Uses existing domain ports; a command acknowledgement is not readback. */
export async function executeBulkAssignment(
  plan: BulkAssignmentPlan,
  read: () => Promise<BulkAssignmentItem[]>,
  mutate: (
    id: string,
    target: SkillTargetId,
    enabled: boolean,
  ) => Promise<boolean | void>,
  onResult?: (result: BulkAssignmentResult) => void,
): Promise<BulkAssignmentResult[]> {
  const results: BulkAssignmentResult[] = [];
  // Fail the whole preview before writing if any selected observation drifted.
  const fresh = await read();
  const drifted = plan.items.some((item) => {
    const current = fresh.find((entry) => entry.id === item.id);
    return !current || !unchanged(item, current);
  });
  for (const item of plan.items) {
    let status: BulkAssignmentResult["status"] = "failed";
    try {
      const current = drifted
        ? undefined
        : (await read()).find((entry) => entry.id === item.id);
      if (drifted || !current || !unchanged(item, current)) status = "drift";
      else if (current.readOnlyTargets?.includes(plan.target))
        status = "read_only";
      else if (current.apps[plan.target] === plan.enabled) status = "confirmed";
      else {
        const accepted = await mutate(item.id, plan.target, plan.enabled);
        const observed = (await read()).find((entry) => entry.id === item.id);
        if (
          accepted !== false &&
          observed &&
          identityMatchesAfterWrite(current, observed) &&
          sameApps(observed.apps, {
            ...current.apps,
            [plan.target]: plan.enabled,
          })
        )
          status = "confirmed";
      }
    } catch {
      // A partial durable write is still a failure; never fabricate rollback.
    }
    const result = { id: item.id, name: item.name, status };
    results.push(result);
    onResult?.(result);
  }
  return results;
}

/**
 * Applies eligible net-change bulk assignment items in one native snapshot transaction
 * and emits mutually exclusive authoritative five-state results without contradictory
 * snapshot/failure claims or blind retries.
 */
export async function executeBatchAssignmentWithSnapshot(
  plan: BulkAssignmentPlan,
  read: () => Promise<BulkAssignmentItem[]>,
  mutateBatch: (
    args: BatchAssignmentMutationArgs,
  ) => Promise<BatchAssignmentMutationResponse>,
  onResult?: (result: BulkAssignmentResult) => void,
): Promise<BatchAssignmentOutcome> {
  const plannedItems = dedupeBulkAssignmentItems(plan.items);
  const fresh = await read();
  const drifted = plannedItems.some((item) => {
    const current = fresh.find((entry) => entry.id === item.id);
    return !current || !unchanged(item, current);
  });

  if (drifted) {
    const results: BulkAssignmentResult[] = plannedItems.map((item) => ({
      id: item.id,
      name: item.name,
      status: "drift",
      target: plan.target,
    }));
    for (const result of results) onResult?.(result);
    return {
      results,
      snapshotId: null,
      committedSnapshotId: null,
      changedCount: 0,
      operationId: plan.operationId ?? null,
      submittedCount: 0,
      confirmedNetChangedCount: 0,
      unchangedCount: 0,
      pendingVerificationCount: 0,
      conflictCount: results.length,
      failedCount: 0,
      canNotifyUndo: false,
    };
  }

  const preStatuses = new Map<string, BulkAssignmentResultStatus>();
  const currentById = new Map<string, BulkAssignmentItem>();
  const toMutate: BulkAssignmentItem[] = [];

  for (const item of plannedItems) {
    const current = fresh.find((entry) => entry.id === item.id);
    if (!current) {
      preStatuses.set(item.id, "drift");
    } else if (current.readOnlyTargets?.includes(plan.target)) {
      preStatuses.set(item.id, "read_only");
    } else if (current.apps[plan.target] === plan.enabled) {
      preStatuses.set(item.id, "unchanged");
    } else {
      currentById.set(item.id, current);
      toMutate.push(item);
    }
  }

  let committedSnapshotId: string | null = null;
  let responseOperationId: string | null = plan.operationId ?? null;
  let responseOperationMismatch = false;
  let responseContractVersion: number | undefined;
  let responseSubmittedCount: number | undefined;
  let receiptItemsById: Map<string, BatchAssignmentReceiptItem> | null = null;
  let mutateThrew = false;
  let mutateFailureStatus: "failed" | "conflict" | "pending_verification" =
    "pending_verification";
  let readbackFailed = false;
  let observedAfter: BulkAssignmentItem[] | null = null;

  if (toMutate.length > 0) {
    const expectedIdentities: Record<string, Record<string, unknown>> = {};
    for (const item of toMutate) {
      const current = currentById.get(item.id);
      if (!current?.identity) continue;
      try {
        const parsed = JSON.parse(current.identity);
        if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
          expectedIdentities[item.id] = parsed as Record<string, unknown>;
        }
      } catch {
        // Non-JSON identity strings remain validated on client readback.
      }
    }

    try {
      const response = await mutateBatch({
        ids: toMutate.map((item) => item.id),
        target: plan.target,
        enabled: plan.enabled,
        ...(Object.keys(expectedIdentities).length > 0
          ? { expectedIdentities }
          : {}),
        ...(plan.operationId ? { operationId: plan.operationId } : {}),
        ...(plan.preconfigureOnly ? { preconfigureOnly: true } : {}),
      });
      responseContractVersion = response?.contractVersion;
      const hasStructuredPayload =
        response?.items !== undefined ||
        (response?.contractVersion !== undefined &&
          response.contractVersion >= 2);
      const operationIdMismatch = Boolean(
        plan.operationId &&
          (response?.operationId !== undefined
            ? response.operationId !== plan.operationId
            : hasStructuredPayload),
      );
      if (operationIdMismatch) {
        responseOperationMismatch = true;
      } else {
        committedSnapshotId = response?.snapshotId ?? null;
        if (response?.operationId) {
          responseOperationId = response.operationId;
        }
        if (
          typeof response?.submittedCount === "number" &&
          Number.isFinite(response.submittedCount) &&
          response.submittedCount >= 0
        ) {
          responseSubmittedCount = Math.floor(response.submittedCount);
        }
        if (response?.items) {
          receiptItemsById = buildReceiptItemMap(response.items);
        }
      }
    } catch (error) {
      mutateThrew = true;
      mutateFailureStatus = classifyMutationThrowStatus(error);
    }

    if (!mutateThrew) {
      try {
        observedAfter = await read();
      } catch {
        readbackFailed = true;
        observedAfter = null;
      }
    }
  }

  const hasStructuredReceipt =
    !responseOperationMismatch &&
    (receiptItemsById !== null || (responseContractVersion ?? 0) >= 2);

  let evidencedSubmittedCount = 0;
  const results: BulkAssignmentResult[] = [];
  for (const item of plannedItems) {
    const preStatus = preStatuses.get(item.id);
    let status: BulkAssignmentResultStatus;
    let verificationReason: PendingVerificationReason | undefined;
    let itemHadSubmissionEvidence = false;

    if (preStatus) {
      status = preStatus;
    } else if (mutateThrew) {
      status = mutateFailureStatus;
      if (status === "pending_verification") {
        verificationReason = "response_lost";
      }
    } else {
      const receiptItem = receiptItemsById?.get(item.id);
      const hasItemCommitEvidence =
        !responseOperationMismatch &&
        (hasStructuredReceipt
          ? receiptItem?.status === "confirmed"
          : committedSnapshotId !== null);
      const hasItemSubmittedReadbackPendingEvidence =
        !responseOperationMismatch &&
        receiptItem?.status === "pending_verification" &&
        (receiptItem.verificationReason === "submitted_readback_failed" ||
          (receiptItem.verificationReason === undefined &&
            committedSnapshotId !== null));
      itemHadSubmissionEvidence =
        hasItemCommitEvidence || hasItemSubmittedReadbackPendingEvidence;

      if (readbackFailed) {
        if (
          receiptItem &&
          (receiptItem.status === "conflict" ||
            receiptItem.status === "drift" ||
            receiptItem.status === "read_only" ||
            receiptItem.status === "failed" ||
            receiptItem.status === "unchanged")
        ) {
          status = receiptItem.status;
        } else {
          status = "pending_verification";
          verificationReason =
            receiptItem?.verificationReason ??
            (hasItemCommitEvidence
              ? "submitted_readback_failed"
              : "response_lost");
        }
      } else {
        const current = currentById.get(item.id);
        const observed = observedAfter?.find((entry) => entry.id === item.id);
        const identityValid = Boolean(
          current && observed && identityMatchesAfterWrite(current, observed),
        );
        const expectedApps = current
          ? { ...current.apps, [plan.target]: plan.enabled }
          : undefined;
        const appsMatchExpected = Boolean(
          current && observed && sameApps(observed.apps, expectedApps),
        );
        const appsStillOriginal = Boolean(
          current && observed && sameApps(observed.apps, current.apps),
        );
        const observedReadOnly = Boolean(
          observed?.readOnlyTargets?.includes(plan.target),
        );

        if (
          receiptItem &&
          (receiptItem.status === "conflict" ||
            receiptItem.status === "drift" ||
            receiptItem.status === "read_only")
        ) {
          status = receiptItem.status;
        } else if (receiptItem?.status === "pending_verification") {
          status = "pending_verification";
          verificationReason =
            receiptItem.verificationReason ??
            (committedSnapshotId !== null
              ? "submitted_readback_failed"
              : "response_lost");
        } else if (receiptItem?.status === "failed") {
          if (identityValid && observedReadOnly) {
            status = "read_only";
          } else if (identityValid && appsStillOriginal) {
            status = "failed";
          } else {
            status = "pending_verification";
            verificationReason = "submitted_readback_failed";
          }
        } else if (!observed || !identityValid) {
          status = "conflict";
        } else if (observedReadOnly) {
          // Read-only observation takes priority over target value match.
          status = "read_only";
        } else if (receiptItem?.status === "unchanged") {
          status = appsMatchExpected ? "unchanged" : "conflict";
        } else if (hasItemCommitEvidence && appsMatchExpected) {
          status = "confirmed";
        } else if (appsMatchExpected) {
          // Live value flipped to target without matching operation/item commit evidence.
          status = "pending_verification";
          verificationReason = "response_lost";
        } else if (!appsStillOriginal) {
          status = "conflict";
        } else if (hasItemCommitEvidence) {
          status = "pending_verification";
          verificationReason = "submitted_readback_failed";
        } else if (
          responseOperationMismatch ||
          (hasStructuredReceipt && !receiptItem)
        ) {
          status = "pending_verification";
          verificationReason = "response_lost";
        } else {
          status = "failed";
        }
      }
    }

    if (
      !preStatus &&
      !mutateThrew &&
      !responseOperationMismatch &&
      itemHadSubmissionEvidence &&
      (status === "confirmed" ||
        (status === "pending_verification" &&
          verificationReason === "submitted_readback_failed"))
    ) {
      evidencedSubmittedCount += 1;
    }

    const result: BulkAssignmentResult = {
      id: item.id,
      name: item.name,
      status,
      target: plan.target,
      ...(verificationReason ? { verificationReason } : {}),
      ...(status === "confirmed" && plan.preconfigureOnly
        ? { preconfiguredOnly: true }
        : {}),
    };
    results.push(result);
    onResult?.(result);
  }

  const submittedCount =
    responseSubmittedCount !== undefined
      ? Math.min(evidencedSubmittedCount, responseSubmittedCount)
      : evidencedSubmittedCount;
  const counts = countAuthoritativeResults(results);
  const canNotifyUndo =
    committedSnapshotId !== null &&
    counts.confirmedNetChangedCount > 0 &&
    !plan.preconfigureOnly;

  return {
    results,
    snapshotId: canNotifyUndo ? committedSnapshotId : null,
    committedSnapshotId,
    changedCount: counts.confirmedNetChangedCount,
    operationId: responseOperationId,
    submittedCount,
    confirmedNetChangedCount: counts.confirmedNetChangedCount,
    unchangedCount: counts.unchangedCount,
    pendingVerificationCount: counts.pendingVerificationCount,
    conflictCount: counts.conflictCount,
    failedCount: counts.failedCount,
    canNotifyUndo,
  };
}

/**
 * Read-only reconciliation for `pending_verification` items using optional
 * backend `operationId` receipt lookup plus authoritative readback.
 * Never performs any write or automatic retry.
 */
export async function reconcilePendingAssignment(
  plan: BulkAssignmentPlan,
  pendingIds: readonly string[],
  read: () => Promise<BulkAssignmentItem[]>,
  queryOperation?: (
    operationId: string,
  ) => Promise<BackendOperationReconciliationReceipt | null>,
): Promise<BulkAssignmentResult[]> {
  const uniquePendingIds = [...new Set(pendingIds)];
  const plannedById = new Map(
    dedupeBulkAssignmentItems(plan.items).map((item) => [item.id, item]),
  );

  let receipt: BackendOperationReconciliationReceipt | null | undefined;
  if (plan.operationId && queryOperation) {
    receipt = await queryOperation(plan.operationId);
  }
  const validReceipt =
    receipt != null &&
    Boolean(plan.operationId) &&
    receipt.operationId === plan.operationId
      ? receipt
      : null;
  const receiptById = validReceipt
    ? buildReceiptItemMap(validReceipt.items)
    : null;
  const fresh = await read();

  const verified: BulkAssignmentResult[] = [];
  for (const id of uniquePendingIds) {
    const baseline = plannedById.get(id);
    if (!baseline) continue;
    const observed = fresh.find((entry) => entry.id === id);
    const receiptItem = receiptById?.get(id);
    let status: BulkAssignmentResultStatus;
    let verificationReason: PendingVerificationReason | undefined;

    const identityValid = Boolean(
      observed && identityMatchesAfterWrite(baseline, observed),
    );
    const expectedApps = { ...baseline.apps, [plan.target]: plan.enabled };
    const appsMatchExpected = Boolean(
      observed && sameApps(observed.apps, expectedApps),
    );
    const appsStillOriginal = Boolean(
      observed && sameApps(observed.apps, baseline.apps),
    );
    const observedReadOnly = Boolean(
      observed?.readOnlyTargets?.includes(plan.target),
    );
    const baselineAlreadyTarget = baseline.apps[plan.target] === plan.enabled;
    const hasPerItemCommitEvidence =
      validReceipt !== null && receiptItem?.status === "confirmed";

    if (
      receiptItem &&
      (receiptItem.status === "conflict" ||
        receiptItem.status === "drift" ||
        receiptItem.status === "read_only")
    ) {
      status = receiptItem.status;
    } else if (receiptItem?.status === "pending_verification") {
      status = "pending_verification";
      verificationReason =
        receiptItem.verificationReason ??
        (validReceipt?.snapshotId
          ? "submitted_readback_failed"
          : "response_lost");
    } else if (receiptItem?.status === "failed") {
      if (identityValid && observedReadOnly) {
        status = "read_only";
      } else if (identityValid && appsStillOriginal) {
        status = "failed";
      } else {
        status = "pending_verification";
        verificationReason = "submitted_readback_failed";
      }
    } else if (!observed || !identityValid) {
      status = "conflict";
    } else if (observedReadOnly) {
      // Read-only observation takes priority over target value match.
      status = "read_only";
    } else if (receiptItem?.status === "unchanged") {
      status = appsMatchExpected ? "unchanged" : "conflict";
    } else if (appsMatchExpected) {
      if (baselineAlreadyTarget) {
        status = "unchanged";
      } else if (hasPerItemCommitEvidence) {
        status = "confirmed";
      } else if (receipt === null && plan.operationId && queryOperation) {
        // Backend explicitly confirmed this operation never ran, yet live value changed externally.
        status = "conflict";
      } else {
        status = "pending_verification";
        verificationReason = "response_lost";
      }
    } else if (!appsStillOriginal) {
      status = "conflict";
    } else if (receipt === null && plan.operationId && queryOperation) {
      // Backend explicitly confirmed this operationId was never recorded/started
      // and live authority still matches the pre-operation baseline.
      status = "failed";
    } else {
      status = "pending_verification";
      verificationReason = hasPerItemCommitEvidence
        ? "submitted_readback_failed"
        : "response_lost";
    }

    verified.push({
      id: baseline.id,
      name: baseline.name,
      status,
      target: plan.target,
      ...(verificationReason ? { verificationReason } : {}),
      ...(status === "confirmed" && plan.preconfigureOnly
        ? { preconfiguredOnly: true }
        : {}),
    });
  }
  return verified;
}
