import { assignmentRequest } from "./assignment-request";
import {
  MCP_AUDIT_TARGETS,
  MCP_AUDIT_TARGET_IDS,
  MCP_AUDIT_TARGET_ID_SET,
  MCP_EXTENDED_TARGET_IDS,
  type McpAuditTargetId,
  type McpExtendedTargetId,
  SKILL_TARGETS,
  SKILL_TARGET_IDS,
  type SkillTargetId,
} from "./directory";
import {
  countHiddenSelectedItems,
  createBulkAssignmentSelectionSignature,
  hasBulkAssignmentItemPreviewDrift,
  hasBulkAssignmentPlanPreviewDrift,
  pruneStaleBulkAssignmentSelection,
  resolveBulkAssignmentItems,
  sameAssignmentApps,
  sameBulkAssignmentItem,
  sameStringSet,
  type BulkAssignmentSelectionSignature,
  type ResolvedBulkAssignmentItems,
} from "./bulk-assignment-matching";

export {
  countHiddenSelectedItems,
  createBulkAssignmentSelectionSignature,
  hasBulkAssignmentItemPreviewDrift,
  hasBulkAssignmentPlanPreviewDrift,
  pruneStaleBulkAssignmentSelection,
  resolveBulkAssignmentItems,
  sameBulkAssignmentItem,
  type BulkAssignmentSelectionSignature,
  type ResolvedBulkAssignmentItems,
};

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
 * Distinguishes proven pre-write / uncommitted failures from failures where
 * partial writes cannot be ruled out.
 */
export type BulkAssignmentFailureReason = "pre_read_failed" | "uncommitted";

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

export type BulkAssignmentKind = "Skills" | "MCP";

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
  preconfiguredTargets?: readonly string[];
  verifyLiveState?: boolean;
  /** Optional display source label (e.g. "本地" / "远程"). */
  sourceLabel?: string;
  /** Optional resource kind label override for row context. */
  resourceTypeLabel?: string;
  /** Optional version digest for future versioned backend conflict checks. */
  version?: string;
}

export interface BulkAssignmentPlan<
  TTarget extends McpAuditTargetId = SkillTargetId,
> {
  target: TTarget;
  enabled: boolean;
  items: BulkAssignmentItem[];
  /** Optional idempotency key for backend read-only operation reconciliation. */
  operationId?: string;
  /** True when targeting an uninstalled app after explicit preconfigure-only opt-in. */
  preconfigureOnly?: boolean;
  /**
   * Optional non-sensitive ordered item IDs of the original batch (never plaintext
   * identities, display names, or request bodies) used to validate full backend
   * operation receipts when only a subset of items remains pending verification.
   */
  batchItemIds?: readonly string[];
}

export interface BulkAssignmentResult<
  TTarget extends McpAuditTargetId = SkillTargetId,
> {
  id: string;
  name: string;
  status: BulkAssignmentResultStatus;
  /** Optional target scope for `(resourceId, target)` deduplication. */
  target?: TTarget;
  /** Distinguishes commit-evidence readback failure vs lost-response unknown commit. */
  verificationReason?: PendingVerificationReason;
  /** Identifies failures proven not to have mutated backend state (safe to retry). */
  failureReason?: BulkAssignmentFailureReason;
  /** Marks a confirmed write as uninstalled pre-provisioning only (not active in vendor app). */
  preconfiguredOnly?: boolean;
}

export interface BulkAssignmentInFlightLock<
  TTarget extends McpAuditTargetId = SkillTargetId,
> {
  readonly key: string;
  readonly kind: BulkAssignmentKind;
  readonly target: TTarget;
  readonly itemId: string;
  readonly operationId: string;
  readonly enabled: boolean;
  readonly preconfigureOnly?: boolean;
  /** Non-secret baseline target booleans only (never secrets, config bodies, or names). */
  readonly baselineApps: Readonly<Partial<Record<McpAuditTargetId, boolean>>>;
  readonly baselinePreferences?: readonly SkillTargetId[];
  readonly baselineReadOnly?: boolean;
  readonly baselineReadOnlyTargets?: readonly McpAuditTargetId[];
  readonly allowAdoption?: boolean;
  /** Opaque non-reversible digests for drift detection across dialog remount. */
  readonly identityDigest?: string;
  readonly readbackIdentityDigest?: string;
  readonly versionDigest?: string;
  /** Non-sensitive ordered item IDs of the original batch for full-receipt validation. */
  readonly batchItemIds?: readonly string[];
}

export interface BulkAssignmentPendingLock<
  TTarget extends McpAuditTargetId = SkillTargetId,
> {
  readonly key: string;
  readonly kind: BulkAssignmentKind;
  readonly target: TTarget;
  readonly itemId: string;
  readonly operationId: string;
  readonly enabled: boolean;
  readonly preconfigureOnly?: boolean;
  readonly reason: PendingVerificationReason;
  /** Non-secret baseline target booleans only (never secrets, config bodies, or names). */
  readonly baselineApps: Readonly<Partial<Record<McpAuditTargetId, boolean>>>;
  readonly baselinePreferences?: readonly SkillTargetId[];
  readonly baselineReadOnly?: boolean;
  readonly baselineReadOnlyTargets?: readonly McpAuditTargetId[];
  readonly allowAdoption?: boolean;
  /** Opaque non-reversible digest of item identity for drift detection across dialog reopen. */
  readonly identityDigest?: string;
  readonly readbackIdentityDigest?: string;
  readonly versionDigest?: string;
  /** Non-sensitive ordered item IDs of the original batch for full-receipt validation. */
  readonly batchItemIds?: readonly string[];
}

export type BulkAssignmentTargetForKind<
  TKind extends BulkAssignmentKind = BulkAssignmentKind,
> = [TKind] extends ["MCP"] ? McpAuditTargetId : SkillTargetId;

export interface TrackedBulkAssignmentExecutionOptions<
  TTarget extends McpAuditTargetId = SkillTargetId,
  TKind extends BulkAssignmentKind = BulkAssignmentKind,
> {
  readonly kind: TKind;
  readonly plan: BulkAssignmentPlan<TTarget>;
  readonly execute: (
    plan: BulkAssignmentPlan<TTarget>,
    onResult: (result: BulkAssignmentResult<TTarget>) => void,
  ) => Promise<void>;
  readonly onTrackerUpdate?: (
    tracker: BulkAssignmentResultTracker<TTarget>,
  ) => void;
}

export interface TrackedBulkAssignmentExecutionOutcome<
  TTarget extends McpAuditTargetId = SkillTargetId,
> {
  readonly plan: BulkAssignmentPlan<TTarget>;
  readonly tracker: BulkAssignmentResultTracker<TTarget>;
  readonly executionThrew: boolean;
  readonly summary: BulkAssignmentExecutionSummary;
}

export interface MergedVerificationResults<
  TTarget extends McpAuditTargetId = SkillTargetId,
> {
  readonly byKey: Readonly<Record<string, BulkAssignmentResult<TTarget>>>;
  readonly ordered: readonly BulkAssignmentResult<TTarget>[];
  readonly contradictedKeys: ReadonlySet<string>;
}

export interface ReconstructedVerificationBatch<
  TTarget extends McpAuditTargetId = SkillTargetId,
> {
  readonly plan: BulkAssignmentPlan<TTarget>;
  readonly pendingIds: readonly string[];
}

export type BulkAssignmentPreviewState =
  | "net_change"
  | "unchanged"
  | "read_only"
  | "conflict";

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
  readonly conflictCount: number;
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

export interface BulkAssignmentResultTracker<
  TTarget extends McpAuditTargetId = SkillTargetId,
> {
  readonly target: TTarget;
  readonly plannedKeys: ReadonlySet<string>;
  readonly byKey: Readonly<Record<string, BulkAssignmentResult<TTarget>>>;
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
  verifiedProjection?: boolean;
}

export interface BatchAssignmentMutationArgs<
  TTarget extends McpAuditTargetId = SkillTargetId,
> {
  ids: string[];
  target: TTarget;
  enabled: boolean;
  expectedIdentities?: Record<string, Record<string, unknown>>;
  expectedVersions?: Record<string, string>;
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
  submittedCount?: number;
  confirmedNetChangedCount?: number;
  pendingVerificationCount?: number;
  conflictCount?: number;
  failedCount?: number;
}

export interface BulkAssignmentRetainedResult {
  readonly id: string;
  readonly target: SkillTargetId;
  readonly status: BulkAssignmentResultStatus;
  readonly verificationReason?: PendingVerificationReason;
  readonly failureReason?: BulkAssignmentFailureReason;
  readonly preconfiguredOnly?: boolean;
}

export interface BulkAssignmentCountsSummary {
  readonly confirmedNetChangedCount: number;
  readonly unchangedCount: number;
  readonly pendingVerificationCount: number;
  readonly submittedReadbackFailedCount: number;
  readonly responseLostCount: number;
  readonly conflictCount: number;
  readonly failedCount: number;
}

export interface BatchAssignmentOutcome<
  TTarget extends McpAuditTargetId = SkillTargetId,
> {
  results: BulkAssignmentResult<TTarget>[];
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
  submittedReadbackFailedCount: number;
  responseLostCount: number;
  conflictCount: number;
  failedCount: number;
  canNotifyUndo: boolean;
}

export interface BulkAssignmentUndoToastPayload<
  TTarget extends McpAuditTargetId = SkillTargetId,
> {
  readonly snapshotId: string;
  readonly summary: string;
  readonly apps: readonly TTarget[];
  readonly confirmedCount: number;
}

export type { McpAuditTargetId } from "./directory";

const SKILL_TARGET_ID_SET: ReadonlySet<string> = new Set<string>(
  SKILL_TARGET_IDS,
);
const MCP_EXTENDED_TARGET_ID_SET: ReadonlySet<string> = new Set<string>(
  MCP_EXTENDED_TARGET_IDS,
);

export function allowedBulkAssignmentTargets(
  kind: "Skills",
): readonly SkillTargetId[];
export function allowedBulkAssignmentTargets(
  kind: "MCP",
): readonly McpAuditTargetId[];
export function allowedBulkAssignmentTargets(
  kind: BulkAssignmentKind,
): readonly McpAuditTargetId[];
export function allowedBulkAssignmentTargets(
  kind: BulkAssignmentKind,
): readonly McpAuditTargetId[] {
  return kind === "MCP" ? MCP_AUDIT_TARGET_IDS : SKILL_TARGET_IDS;
}

function allowedTargetSetForKind(
  kind: BulkAssignmentKind,
): ReadonlySet<string> {
  return kind === "MCP" ? MCP_AUDIT_TARGET_ID_SET : SKILL_TARGET_ID_SET;
}

export function isPrimaryBulkAssignmentTarget(
  target: string,
): target is SkillTargetId {
  return SKILL_TARGET_ID_SET.has(target);
}

export function isMcpExtendedBulkAssignmentTarget(
  target: string,
): target is McpExtendedTargetId {
  return MCP_EXTENDED_TARGET_ID_SET.has(target);
}

export function isAllowedBulkAssignmentTarget(
  kind: "Skills",
  target: string,
): target is SkillTargetId;
export function isAllowedBulkAssignmentTarget(
  kind: "MCP",
  target: string,
): target is McpAuditTargetId;
export function isAllowedBulkAssignmentTarget(
  kind: BulkAssignmentKind,
  target: string,
): target is McpAuditTargetId;
export function isAllowedBulkAssignmentTarget(
  kind: BulkAssignmentKind,
  target: string,
): target is McpAuditTargetId {
  return allowedTargetSetForKind(kind).has(target);
}

export function bulkAssignmentTargetLabel(
  target: McpAuditTargetId,
  kind?: BulkAssignmentKind,
): string {
  const targets = kind === "Skills" ? SKILL_TARGETS : MCP_AUDIT_TARGETS;
  return targets.find((entry) => entry.id === target)?.label ?? target;
}

function isExecutableAssignmentTarget(
  target: string,
  enabled: boolean,
  preconfigureOnly: boolean | undefined,
  kind?: BulkAssignmentKind,
): boolean {
  const allowed = kind
    ? allowedTargetSetForKind(kind).has(target)
    : MCP_AUDIT_TARGET_ID_SET.has(target);
  if (!allowed) return false;
  if (MCP_EXTENDED_TARGET_ID_SET.has(target)) {
    return !enabled && !preconfigureOnly;
  }
  return true;
}

const UNCOMMITTED_ERROR_CODES = new Set([
  "uncommitted",
  "rolled_back",
  "rejected_before_write",
  "validation_rejected",
]);

const CONFLICT_ERROR_CODES = new Set(["conflict", "drift", "read_only"]);

type PendingLockListener = () => void;

let pendingLocksSnapshot: Readonly<
  Record<string, BulkAssignmentPendingLock<McpAuditTargetId>>
> = Object.freeze({});
let inFlightLocksSnapshot: Readonly<
  Record<string, BulkAssignmentInFlightLock<McpAuditTargetId>>
> = Object.freeze({});
let verifiedResultsSnapshot: Readonly<
  Record<string, readonly BulkAssignmentRetainedResult[]>
> = Object.freeze({});
const pendingLockListeners = new Set<PendingLockListener>();
const inFlightLockListeners = new Set<PendingLockListener>();
const verifiedResultsListeners = new Set<PendingLockListener>();
const activeInFlightOperations = new Set<string>();
const MAX_RETAINED_OPERATION_BATCH_IDS = 512;
const operationBatchItemIds = new Map<string, readonly string[]>();

function bulkAssignmentOperationScopeKey(
  operationId: string,
  target: McpAuditTargetId,
  enabled: boolean,
  preconfigureOnly?: boolean,
): string {
  return `${operationId}\u0000${target}\u0000${enabled ? "1" : "0"}\u0000${preconfigureOnly ? "1" : "0"}`;
}

function normalizeOrderedBatchItemIds(
  ids: readonly string[] | undefined,
): readonly string[] | undefined {
  if (ids === undefined) return undefined;
  const seen = new Set<string>();
  const normalized: string[] = [];
  for (const id of ids) {
    if (typeof id !== "string" || seen.has(id)) continue;
    seen.add(id);
    normalized.push(id);
  }
  return Object.freeze(normalized);
}

function sameOrderedStrings(
  a: readonly string[] | undefined,
  b: readonly string[] | undefined,
): boolean {
  if (a === b) return true;
  if (!a || !b || a.length !== b.length) return false;
  for (let i = 0; i < a.length; i += 1) {
    if (a[i] !== b[i]) return false;
  }
  return true;
}

function recordOperationBatchItemIds(
  operationId: string | undefined,
  target: McpAuditTargetId,
  enabled: boolean,
  preconfigureOnly: boolean | undefined,
  ids: readonly string[] | undefined,
): readonly string[] | undefined {
  const normalized = normalizeOrderedBatchItemIds(ids);
  if (!operationId || !normalized || normalized.length === 0) {
    return normalized;
  }
  const scopeKey = bulkAssignmentOperationScopeKey(
    operationId,
    target,
    enabled,
    preconfigureOnly,
  );
  if (operationBatchItemIds.has(scopeKey)) {
    operationBatchItemIds.delete(scopeKey);
  }
  operationBatchItemIds.set(scopeKey, normalized);
  while (operationBatchItemIds.size > MAX_RETAINED_OPERATION_BATCH_IDS) {
    const oldestKey = operationBatchItemIds.keys().next().value;
    if (oldestKey === undefined) break;
    operationBatchItemIds.delete(oldestKey);
  }
  return normalized;
}

function getRecordedOperationBatchItemIds(
  operationId: string | undefined,
  target: McpAuditTargetId,
  enabled: boolean,
  preconfigureOnly: boolean | undefined,
): readonly string[] | undefined {
  if (!operationId) return undefined;
  return operationBatchItemIds.get(
    bulkAssignmentOperationScopeKey(
      operationId,
      target,
      enabled,
      preconfigureOnly,
    ),
  );
}

function isOperationReferencedByLocks(operationId: string): boolean {
  if (activeInFlightOperations.has(operationId)) return true;
  for (const lock of Object.values(inFlightLocksSnapshot)) {
    if (lock.operationId === operationId) return true;
  }
  for (const lock of Object.values(pendingLocksSnapshot)) {
    if (lock.operationId === operationId) return true;
  }
  return false;
}

function pruneUnreferencedOperationBatchItemIds(
  candidateOperationIds?: Iterable<string>,
): void {
  const candidates = candidateOperationIds
    ? new Set(candidateOperationIds)
    : null;
  for (const scopeKey of operationBatchItemIds.keys()) {
    const sep = scopeKey.indexOf("\u0000");
    const opId = sep >= 0 ? scopeKey.slice(0, sep) : scopeKey;
    if (candidates && !candidates.has(opId)) continue;
    if (!isOperationReferencedByLocks(opId)) {
      operationBatchItemIds.delete(scopeKey);
    }
  }
}

function emitPendingLocks(): void {
  for (const listener of pendingLockListeners) {
    listener();
  }
}

function emitInFlightLocks(): void {
  for (const listener of inFlightLockListeners) {
    listener();
  }
}

function emitVerifiedResults(): void {
  for (const listener of verifiedResultsListeners) {
    listener();
  }
}

export function bulkAssignmentScopeKey(
  kind: "Skills",
  target: SkillTargetId,
): string;
export function bulkAssignmentScopeKey(
  kind: "MCP",
  target: McpAuditTargetId,
): string;
export function bulkAssignmentScopeKey(
  kind: BulkAssignmentKind,
  target: McpAuditTargetId,
): string;
export function bulkAssignmentScopeKey(
  kind: BulkAssignmentKind,
  target: McpAuditTargetId,
): string {
  return `${kind}\u0000${target}`;
}

export function getBulkAssignmentVerifiedResultsSnapshot(): Readonly<
  Record<string, readonly BulkAssignmentRetainedResult[]>
> {
  return verifiedResultsSnapshot;
}

export function subscribeBulkAssignmentVerifiedResults(
  listener: PendingLockListener,
): () => void {
  verifiedResultsListeners.add(listener);
  return () => {
    verifiedResultsListeners.delete(listener);
  };
}

function clearBulkAssignmentVerifiedResults(
  kind: BulkAssignmentKind,
  target: McpAuditTargetId,
): void {
  const scopeKey = bulkAssignmentScopeKey(kind, target);
  if (
    !Object.prototype.hasOwnProperty.call(verifiedResultsSnapshot, scopeKey)
  ) {
    return;
  }
  const next = { ...verifiedResultsSnapshot };
  delete next[scopeKey];
  verifiedResultsSnapshot = Object.freeze(next);
  emitVerifiedResults();
}

export function setBulkAssignmentVerifiedResults(
  kind: BulkAssignmentKind,
  target: SkillTargetId,
  results: readonly BulkAssignmentResult[],
): void {
  if (results.length === 0) {
    clearBulkAssignmentVerifiedResults(kind, target);
    return;
  }
  const scopeKey = bulkAssignmentScopeKey(kind, target);
  const sanitized: BulkAssignmentRetainedResult[] = results.map((entry) => ({
    id: entry.id,
    target: entry.target ?? target,
    status: entry.status,
    ...(entry.verificationReason
      ? { verificationReason: entry.verificationReason }
      : {}),
    ...(entry.failureReason ? { failureReason: entry.failureReason } : {}),
    ...(entry.preconfiguredOnly ? { preconfiguredOnly: true } : {}),
  }));
  verifiedResultsSnapshot = Object.freeze({
    ...verifiedResultsSnapshot,
    [scopeKey]: Object.freeze(sanitized),
  });
  emitVerifiedResults();
}

export function fingerprintOpaqueText(input: string): string {
  let h1 = 0x811c9dc5;
  let h2 = 0x9e3779b1;
  let h3 = 0x85ebca6b;
  let h4 = 0xc2b2ae35;
  for (let i = 0; i < input.length; i += 1) {
    const code = input.charCodeAt(i);
    h1 = Math.imul(h1 ^ code, 0x01000193);
    h2 = Math.imul(h2 ^ (code + i), 0x85ebca6b);
    h3 = Math.imul(h3 ^ (code ^ (i << 1)), 0xc2b2ae35);
    h4 = Math.imul(h4 ^ ((code << 5) ^ i), 0x27d4eb2f);
  }
  const finalize = (value: number): string => {
    let x = value >>> 0;
    x ^= x >>> 16;
    x = Math.imul(x, 0x85ebca6b) >>> 0;
    x ^= x >>> 13;
    x = Math.imul(x, 0xc2b2ae35) >>> 0;
    x ^= x >>> 16;
    return (x >>> 0).toString(16).padStart(8, "0");
  };
  return [
    finalize(h1 ^ Math.imul(h2, 0x27d4eb2f)),
    finalize(h2 ^ Math.imul(h3, 0x165667b1)),
    finalize(h3 ^ Math.imul(h4, 0x9e3779b1)),
    finalize(h4 ^ Math.imul(h1, 0x85ebca6b)),
  ].join("");
}

export function createBulkAssignmentOperationId(): string {
  return globalThis.crypto.randomUUID();
}

export function bulkAssignmentPendingLockKey(
  kind: "Skills",
  target: SkillTargetId,
  itemId: string,
): string;
export function bulkAssignmentPendingLockKey(
  kind: "MCP",
  target: McpAuditTargetId,
  itemId: string,
): string;
export function bulkAssignmentPendingLockKey(
  kind: BulkAssignmentKind,
  target: McpAuditTargetId,
  itemId: string,
): string;
export function bulkAssignmentPendingLockKey(
  kind: BulkAssignmentKind,
  target: McpAuditTargetId,
  itemId: string,
): string {
  return `${kind}\u0000${target}\u0000${itemId}`;
}

function createLockBaseFields<TTarget extends McpAuditTargetId>(
  kind: BulkAssignmentKind,
  plan: BulkAssignmentPlan<TTarget>,
  item: BulkAssignmentItem,
): Omit<BulkAssignmentInFlightLock<TTarget>, "operationId"> & {
  readonly operationId: string;
} {
  const operationId =
    plan.operationId && plan.operationId.length > 0
      ? plan.operationId
      : createBulkAssignmentOperationId();
  const targetIds = allowedBulkAssignmentTargets(kind);
  const targetIdSet = allowedTargetSetForKind(kind);
  const baselineApps: Partial<Record<McpAuditTargetId, boolean>> = {};
  for (const targetId of targetIds) {
    const value = item.apps[targetId];
    if (typeof value === "boolean") {
      baselineApps[targetId] = value;
    }
  }
  const baselineReadOnlyTargets = item.readOnlyTargets
    ? item.readOnlyTargets.filter((entry): entry is McpAuditTargetId =>
        targetIdSet.has(entry),
      )
    : undefined;
  const identityDigest =
    item.identity.length > 0 ? fingerprintOpaqueText(item.identity) : undefined;
  const readbackIdentityDigest =
    item.readbackIdentity !== undefined
      ? fingerprintOpaqueText(item.readbackIdentity)
      : undefined;
  const versionDigest =
    item.version !== undefined
      ? fingerprintOpaqueText(item.version)
      : undefined;
  const recordedBatchItemIds = getRecordedOperationBatchItemIds(
    operationId,
    plan.target,
    plan.enabled,
    plan.preconfigureOnly,
  );
  const planBatchItemIds = normalizeOrderedBatchItemIds(plan.batchItemIds);
  const fallbackPlanItemIds = normalizeOrderedBatchItemIds(
    resolveBulkAssignmentItems(plan.items).items.map((entry) => entry.id),
  );
  const batchItemIds =
    recordedBatchItemIds && recordedBatchItemIds.includes(item.id)
      ? recordedBatchItemIds
      : planBatchItemIds && planBatchItemIds.includes(item.id)
        ? planBatchItemIds
        : fallbackPlanItemIds && fallbackPlanItemIds.includes(item.id)
          ? fallbackPlanItemIds
          : undefined;

  return {
    key: bulkAssignmentPendingLockKey(kind, plan.target, item.id),
    kind,
    target: plan.target,
    itemId: item.id,
    operationId,
    enabled: plan.enabled,
    ...(plan.preconfigureOnly ? { preconfigureOnly: true } : {}),
    baselineApps,
    ...(plan.preconfigureOnly
      ? {
          baselinePreferences: SKILL_TARGET_IDS.filter((t) =>
            item.preconfiguredTargets?.includes(t),
          ),
        }
      : {}),
    ...(item.readOnly !== undefined ? { baselineReadOnly: item.readOnly } : {}),
    ...(baselineReadOnlyTargets !== undefined
      ? { baselineReadOnlyTargets }
      : {}),
    ...(item.allowAdoption ? { allowAdoption: true } : {}),
    ...(identityDigest !== undefined ? { identityDigest } : {}),
    ...(readbackIdentityDigest !== undefined ? { readbackIdentityDigest } : {}),
    ...(versionDigest !== undefined ? { versionDigest } : {}),
    ...(batchItemIds !== undefined ? { batchItemIds } : {}),
  };
}

export function createBulkAssignmentInFlightLock<
  TTarget extends McpAuditTargetId = SkillTargetId,
>(
  kind: BulkAssignmentKind,
  plan: BulkAssignmentPlan<TTarget>,
  item: BulkAssignmentItem,
): BulkAssignmentInFlightLock<TTarget> {
  return createLockBaseFields(kind, plan, item);
}

export function createBulkAssignmentPendingLock<
  TTarget extends McpAuditTargetId = SkillTargetId,
>(
  kind: BulkAssignmentKind,
  plan: BulkAssignmentPlan<TTarget>,
  item: BulkAssignmentItem,
  reason: PendingVerificationReason,
): BulkAssignmentPendingLock<TTarget> {
  return {
    ...createLockBaseFields(kind, plan, item),
    reason,
  };
}

function sameLockBase(
  a: BulkAssignmentInFlightLock<McpAuditTargetId> | undefined,
  b: BulkAssignmentInFlightLock<McpAuditTargetId>,
): boolean {
  if (!a) return false;
  return (
    a.key === b.key &&
    a.kind === b.kind &&
    a.target === b.target &&
    a.itemId === b.itemId &&
    a.operationId === b.operationId &&
    a.enabled === b.enabled &&
    a.preconfigureOnly === b.preconfigureOnly &&
    a.baselineReadOnly === b.baselineReadOnly &&
    a.allowAdoption === b.allowAdoption &&
    a.identityDigest === b.identityDigest &&
    a.readbackIdentityDigest === b.readbackIdentityDigest &&
    a.versionDigest === b.versionDigest &&
    sameOrderedStrings(a.batchItemIds, b.batchItemIds) &&
    sameStringSet(a.baselinePreferences, b.baselinePreferences) &&
    sameStringSet(a.baselineReadOnlyTargets, b.baselineReadOnlyTargets) &&
    sameAssignmentApps(
      a.baselineApps as Record<string, boolean | undefined>,
      b.baselineApps as Record<string, boolean | undefined>,
    )
  );
}

function samePendingLock(
  a: BulkAssignmentPendingLock<McpAuditTargetId> | undefined,
  b: BulkAssignmentPendingLock<McpAuditTargetId>,
): boolean {
  return sameLockBase(a, b) && a?.reason === b.reason;
}

export function getBulkAssignmentInFlightLocksSnapshot(): Readonly<
  Record<string, BulkAssignmentInFlightLock<McpAuditTargetId>>
> {
  return inFlightLocksSnapshot;
}

export function subscribeBulkAssignmentInFlightLocks(
  listener: PendingLockListener,
): () => void {
  inFlightLockListeners.add(listener);
  return () => {
    inFlightLockListeners.delete(listener);
  };
}

export function isBulkAssignmentOperationInFlight(
  operationId: string,
): boolean {
  return activeInFlightOperations.has(operationId);
}

function upsertBulkAssignmentInFlightLocks(
  operationId: string,
  locks: readonly BulkAssignmentInFlightLock<McpAuditTargetId>[],
): void {
  activeInFlightOperations.add(operationId);
  if (locks.length === 0) return;
  let changed = false;
  const next: Record<string, BulkAssignmentInFlightLock<McpAuditTargetId>> = {
    ...inFlightLocksSnapshot,
  };
  for (const lock of locks) {
    if (
      !isExecutableAssignmentTarget(
        lock.target,
        lock.enabled,
        lock.preconfigureOnly,
        lock.kind,
      )
    )
      continue;
    if (!sameLockBase(next[lock.key], lock)) {
      next[lock.key] = lock;
      changed = true;
    }
  }
  if (changed) {
    inFlightLocksSnapshot = Object.freeze(next);
    emitInFlightLocks();
  }
}

function releaseBulkAssignmentInFlightLocks(
  operationId: string,
  keys: readonly string[],
): void {
  activeInFlightOperations.delete(operationId);
  if (keys.length === 0) return;
  let changed = false;
  const next: Record<string, BulkAssignmentInFlightLock<McpAuditTargetId>> = {
    ...inFlightLocksSnapshot,
  };
  for (const key of keys) {
    const existing = next[key];
    if (!existing || existing.operationId !== operationId) continue;
    delete next[key];
    changed = true;
  }
  if (changed) {
    inFlightLocksSnapshot = Object.freeze(next);
    emitInFlightLocks();
  }
}

export function getBulkAssignmentPendingLocksSnapshot(): Readonly<
  Record<string, BulkAssignmentPendingLock<McpAuditTargetId>>
> {
  return pendingLocksSnapshot;
}

export function subscribeBulkAssignmentPendingLocks(
  listener: PendingLockListener,
): () => void {
  pendingLockListeners.add(listener);
  return () => {
    pendingLockListeners.delete(listener);
  };
}

export function upsertBulkAssignmentPendingLocks(
  locks: readonly BulkAssignmentPendingLock<McpAuditTargetId>[],
): void {
  if (locks.length === 0) return;
  let changed = false;
  const next: Record<string, BulkAssignmentPendingLock<McpAuditTargetId>> = {
    ...pendingLocksSnapshot,
  };
  for (const lock of locks) {
    if (!allowedTargetSetForKind(lock.kind).has(lock.target)) continue;
    if (!samePendingLock(next[lock.key], lock)) {
      next[lock.key] = lock;
      changed = true;
    }
  }
  if (changed) {
    pendingLocksSnapshot = Object.freeze(next);
    const scopeBatchCandidates = new Map<
      string,
      {
        operationId: string;
        target: McpAuditTargetId;
        enabled: boolean;
        preconfigureOnly?: boolean;
        batchItemIds: readonly string[] | null;
      }
    >();
    for (const lock of Object.values(pendingLocksSnapshot)) {
      const normalized = normalizeOrderedBatchItemIds(lock.batchItemIds);
      if (!normalized || normalized.length === 0) continue;
      const scopeKey = bulkAssignmentOperationScopeKey(
        lock.operationId,
        lock.target,
        lock.enabled,
        lock.preconfigureOnly,
      );
      if (operationBatchItemIds.has(scopeKey)) continue;
      const existing = scopeBatchCandidates.get(scopeKey);
      if (!existing) {
        scopeBatchCandidates.set(scopeKey, {
          operationId: lock.operationId,
          target: lock.target,
          enabled: lock.enabled,
          preconfigureOnly: lock.preconfigureOnly,
          batchItemIds: normalized,
        });
      } else if (
        existing.batchItemIds !== null &&
        !sameOrderedStrings(existing.batchItemIds, normalized)
      ) {
        existing.batchItemIds = null;
      }
    }
    for (const candidate of scopeBatchCandidates.values()) {
      if (candidate.batchItemIds !== null) {
        recordOperationBatchItemIds(
          candidate.operationId,
          candidate.target,
          candidate.enabled,
          candidate.preconfigureOnly,
          candidate.batchItemIds,
        );
      }
    }
    emitPendingLocks();
  }
}

export function releaseBulkAssignmentPendingLocks(
  keys: readonly string[],
  expectedOperationId?: string,
): void {
  if (keys.length === 0) return;
  let changed = false;
  const releasedOperationIds = new Set<string>();
  const next: Record<string, BulkAssignmentPendingLock<McpAuditTargetId>> = {
    ...pendingLocksSnapshot,
  };
  for (const key of keys) {
    const existing = next[key];
    if (!existing) continue;
    if (
      expectedOperationId !== undefined &&
      existing.operationId !== expectedOperationId
    ) {
      continue;
    }
    delete next[key];
    releasedOperationIds.add(existing.operationId);
    changed = true;
  }
  if (changed) {
    pendingLocksSnapshot = Object.freeze(next);
    pruneUnreferencedOperationBatchItemIds(releasedOperationIds);
    emitPendingLocks();
  }
}

export function resetBulkAssignmentPendingLocks(): void {
  activeInFlightOperations.clear();
  operationBatchItemIds.clear();
  if (Object.keys(inFlightLocksSnapshot).length > 0) {
    inFlightLocksSnapshot = Object.freeze({});
    emitInFlightLocks();
  }
  if (Object.keys(pendingLocksSnapshot).length > 0) {
    pendingLocksSnapshot = Object.freeze({});
    emitPendingLocks();
  }
  if (Object.keys(verifiedResultsSnapshot).length > 0) {
    verifiedResultsSnapshot = Object.freeze({});
    emitVerifiedResults();
  }
}

/**
 * Tracks an in-flight bulk execution outside any single React dialog mount:
 * - Only net-change rows are locked in `inFlightLocksSnapshot` while executing.
 * - `onResult` callbacks arriving after dialog unmount (before settlement) are still
 *   recorded and settled into exact locks/releases in `finally`.
 * - Once `execute` settles, late leaked callbacks are ignored.
 */
export async function runTrackedBulkAssignmentExecution<
  TKind extends BulkAssignmentKind = BulkAssignmentKind,
  TTarget extends BulkAssignmentTargetForKind<TKind> = SkillTargetId,
>(
  options: TrackedBulkAssignmentExecutionOptions<TTarget, TKind>,
): Promise<TrackedBulkAssignmentExecutionOutcome<TTarget>> {
  const { kind, execute, onTrackerUpdate } = options;
  const operationId =
    options.plan.operationId && options.plan.operationId.length > 0
      ? options.plan.operationId
      : createBulkAssignmentOperationId();
  const planToExecute: BulkAssignmentPlan<TTarget> =
    options.plan.operationId === operationId
      ? options.plan
      : { ...options.plan, operationId };

  const resolvedPlan = resolveBulkAssignmentItems(planToExecute.items);
  if (
    !isExecutableAssignmentTarget(
      planToExecute.target,
      planToExecute.enabled,
      planToExecute.preconfigureOnly,
      kind,
    )
  ) {
    let invalidTracker = createBulkAssignmentResultTracker(planToExecute);
    for (const item of resolvedPlan.items) {
      invalidTracker = recordBulkAssignmentResult(invalidTracker, {
        id: item.id,
        name: item.name,
        status: "conflict",
        target: planToExecute.target,
      });
    }
    onTrackerUpdate?.(invalidTracker);
    return {
      plan: planToExecute,
      tracker: invalidTracker,
      executionThrew: false,
      summary: summarizeBulkAssignmentExecution(
        planToExecute,
        invalidTracker,
        false,
      ),
    };
  }

  const preview = analyzeBulkAssignmentPlan(
    planToExecute.items,
    planToExecute.target,
    planToExecute.enabled,
    planToExecute.preconfigureOnly,
  );
  const netChangeItems = preview.entries
    .filter((entry) => entry.state === "net_change")
    .map((entry) => entry.item);
  const netChangeIdSet = new Set(netChangeItems.map((item) => item.id));
  const inFlightLocks = netChangeItems.map((item) =>
    createBulkAssignmentInFlightLock(kind, planToExecute, item),
  );
  const inFlightKeys = inFlightLocks.map((lock) => lock.key);

  let currentTracker = createBulkAssignmentResultTracker(planToExecute);
  onTrackerUpdate?.(currentTracker);
  clearBulkAssignmentVerifiedResults(kind, planToExecute.target);
  upsertBulkAssignmentInFlightLocks(operationId, inFlightLocks);

  let acceptingResults = true;
  let executionThrew = false;

  try {
    await execute(planToExecute, (result) => {
      if (!acceptingResults) {
        return;
      }
      currentTracker = recordBulkAssignmentResult(currentTracker, result);
      onTrackerUpdate?.(currentTracker);
    });
  } catch (error) {
    if (
      currentTracker.totalCallbacks === 0 &&
      classifyMutationThrowStatus(error) === "failed"
    ) {
      for (const item of resolvedPlan.items) {
        const isConflicted = resolvedPlan.conflictedIds.has(item.id);
        currentTracker = recordBulkAssignmentResult(currentTracker, {
          id: item.id,
          name: item.name,
          status: isConflicted ? "conflict" : "failed",
          target: planToExecute.target,
          ...(!isConflicted ? { failureReason: "uncommitted" as const } : {}),
        });
      }
      onTrackerUpdate?.(currentTracker);
    } else {
      executionThrew = true;
    }
  } finally {
    acceptingResults = false;
    releaseBulkAssignmentInFlightLocks(operationId, inFlightKeys);

    const keysToRelease: string[] = [];
    const locksToUpsert: BulkAssignmentPendingLock<TTarget>[] = [];
    for (const item of resolvedPlan.items) {
      const resultKey = bulkAssignmentResultKey(item.id, planToExecute.target);
      const entry = currentTracker.byKey[resultKey];
      const lockKey = bulkAssignmentPendingLockKey(
        kind,
        planToExecute.target,
        item.id,
      );
      if (entry) {
        if (
          toAuthoritativeAssignmentStatus(entry.status) ===
          "pending_verification"
        ) {
          const reason: PendingVerificationReason =
            entry.verificationReason === "submitted_readback_failed"
              ? "submitted_readback_failed"
              : "response_lost";
          locksToUpsert.push(
            createBulkAssignmentPendingLock(kind, planToExecute, item, reason),
          );
        } else {
          keysToRelease.push(lockKey);
        }
      } else if (netChangeIdSet.has(item.id)) {
        locksToUpsert.push(
          createBulkAssignmentPendingLock(
            kind,
            planToExecute,
            item,
            "response_lost",
          ),
        );
      }
    }

    releaseBulkAssignmentPendingLocks(keysToRelease, operationId);
    upsertBulkAssignmentPendingLocks(locksToUpsert);
    pruneUnreferencedOperationBatchItemIds([operationId]);
  }

  const summary = summarizeBulkAssignmentExecution(
    planToExecute,
    currentTracker,
    executionThrew,
  );
  return {
    plan: planToExecute,
    tracker: currentTracker,
    executionThrew,
    summary,
  };
}

export function reconstructBulkAssignmentVerificationPlans<
  TTarget extends McpAuditTargetId = SkillTargetId,
>(
  locks: readonly (
    | BulkAssignmentPendingLock<TTarget>
    | BulkAssignmentInFlightLock<TTarget>
  )[],
  currentItems: readonly BulkAssignmentItem[],
): ReconstructedVerificationBatch<TTarget>[] {
  const currentResolved = resolveBulkAssignmentItems(currentItems);
  const groups = new Map<
    string,
    {
      kind: BulkAssignmentKind;
      operationId: string;
      target: TTarget;
      enabled: boolean;
      preconfigureOnly: boolean;
      locks: (
        | BulkAssignmentPendingLock<TTarget>
        | BulkAssignmentInFlightLock<TTarget>
      )[];
    }
  >();

  for (const lock of locks) {
    if (!allowedTargetSetForKind(lock.kind).has(lock.target)) continue;
    const groupKey = `${lock.kind}\u0000${bulkAssignmentOperationScopeKey(
      lock.operationId,
      lock.target,
      lock.enabled,
      lock.preconfigureOnly,
    )}`;
    let group = groups.get(groupKey);
    if (!group) {
      group = {
        kind: lock.kind,
        operationId: lock.operationId,
        target: lock.target,
        enabled: lock.enabled,
        preconfigureOnly: Boolean(lock.preconfigureOnly),
        locks: [],
      };
      groups.set(groupKey, group);
    }
    group.locks.push(lock);
  }

  const batches: ReconstructedVerificationBatch<TTarget>[] = [];
  for (const group of groups.values()) {
    const items: BulkAssignmentItem[] = [];
    const pendingIds: string[] = [];
    for (const lock of group.locks) {
      const liveItem = currentResolved.unambiguousById.get(lock.itemId);
      const reconstructedApps: Record<string, boolean | undefined> =
        lock.kind === "MCP" ? {} : liveItem ? { ...liveItem.apps } : {};
      for (const targetId of allowedBulkAssignmentTargets(lock.kind)) {
        if (Object.prototype.hasOwnProperty.call(lock.baselineApps, targetId)) {
          const value = lock.baselineApps[targetId];
          if (typeof value === "boolean") {
            reconstructedApps[targetId] = value;
          } else {
            delete reconstructedApps[targetId];
          }
        } else {
          delete reconstructedApps[targetId];
        }
      }

      const identityMatchesLock = Boolean(
        liveItem &&
          (lock.identityDigest === undefined
            ? liveItem.identity.length === 0
            : fingerprintOpaqueText(liveItem.identity) === lock.identityDigest),
      );
      const readbackIdentityMatchesLock = Boolean(
        liveItem &&
          liveItem.readbackIdentity !== undefined &&
          lock.readbackIdentityDigest !== undefined &&
          fingerprintOpaqueText(liveItem.readbackIdentity) ===
            lock.readbackIdentityDigest,
      );
      const versionMatchesLock = Boolean(
        liveItem &&
          liveItem.version !== undefined &&
          lock.versionDigest !== undefined &&
          fingerprintOpaqueText(liveItem.version) === lock.versionDigest,
      );

      const resolvedName = liveItem?.name.trim() ? liveItem.name : lock.itemId;
      const resolvedIdentity =
        identityMatchesLock && liveItem
          ? liveItem.identity
          : `__pending_identity_mismatch__:${lock.identityDigest ?? ""}`;
      const resolvedVersion =
        lock.versionDigest === undefined
          ? undefined
          : versionMatchesLock && liveItem?.version !== undefined
            ? liveItem.version
            : `__pending_version_mismatch__:${lock.versionDigest}`;

      items.push({
        id: lock.itemId,
        name: resolvedName,
        identity: resolvedIdentity,
        apps: reconstructedApps,
        ...(lock.baselinePreferences
          ? { preconfiguredTargets: lock.baselinePreferences }
          : {}),
        ...(resolvedVersion !== undefined ? { version: resolvedVersion } : {}),
        ...(lock.allowAdoption ? { allowAdoption: true } : {}),
        ...(readbackIdentityMatchesLock &&
        liveItem?.readbackIdentity !== undefined
          ? { readbackIdentity: liveItem.readbackIdentity }
          : {}),
        ...(lock.baselineReadOnly !== undefined
          ? { readOnly: lock.baselineReadOnly }
          : {}),
        ...(lock.baselineReadOnlyTargets !== undefined
          ? { readOnlyTargets: [...lock.baselineReadOnlyTargets] }
          : {}),
      });
      pendingIds.push(lock.itemId);
    }

    const recordedBatchItemIds = getRecordedOperationBatchItemIds(
      group.operationId,
      group.target,
      group.enabled,
      group.preconfigureOnly,
    );
    let groupBatchItemIds: readonly string[] | undefined;
    let batchMetadataConflict = false;
    for (const lock of group.locks) {
      const lockBatchItemIds = normalizeOrderedBatchItemIds(lock.batchItemIds);
      if (lockBatchItemIds === undefined) continue;
      if (lockBatchItemIds.length === 0) {
        batchMetadataConflict = true;
        break;
      }
      if (groupBatchItemIds === undefined) {
        groupBatchItemIds = lockBatchItemIds;
      } else if (!sameOrderedStrings(groupBatchItemIds, lockBatchItemIds)) {
        batchMetadataConflict = true;
        break;
      }
    }

    let resolvedBatchItemIds: readonly string[] | undefined;
    if (batchMetadataConflict) {
      resolvedBatchItemIds = Object.freeze([]);
    } else if (recordedBatchItemIds !== undefined) {
      if (
        groupBatchItemIds === undefined ||
        isBulkAssignmentOperationInFlight(group.operationId) ||
        sameOrderedStrings(recordedBatchItemIds, groupBatchItemIds)
      ) {
        resolvedBatchItemIds = recordedBatchItemIds;
      } else {
        resolvedBatchItemIds = Object.freeze([]);
      }
    } else {
      resolvedBatchItemIds = groupBatchItemIds;
    }

    if (resolvedBatchItemIds !== undefined && resolvedBatchItemIds.length > 0) {
      const batchIdSet = new Set(resolvedBatchItemIds);
      if (!pendingIds.every((id) => batchIdSet.has(id))) {
        resolvedBatchItemIds = Object.freeze([]);
      }
    }

    batches.push({
      plan: {
        target: group.target,
        enabled: group.enabled,
        items,
        operationId: group.operationId,
        ...(group.preconfigureOnly ? { preconfigureOnly: true } : {}),
        ...(resolvedBatchItemIds !== undefined
          ? { batchItemIds: resolvedBatchItemIds }
          : {}),
      },
      pendingIds,
    });
  }
  return batches;
}

export function mergeVerificationResultsByKey<
  TTarget extends McpAuditTargetId = SkillTargetId,
>(
  results: readonly BulkAssignmentResult<TTarget>[],
  target: TTarget,
  allowedItemIds: ReadonlySet<string>,
): MergedVerificationResults<TTarget> {
  const byKey: Record<string, BulkAssignmentResult<TTarget>> = {};
  const keyOrder: string[] = [];
  const contradictedKeys = new Set<string>();

  for (const entry of results) {
    if (!allowedItemIds.has(entry.id)) continue;
    if ((entry.target ?? target) !== target) continue;

    const key = bulkAssignmentResultKey(entry.id, target);
    const normalized: BulkAssignmentResult<TTarget> = { ...entry, target };
    const existing = byKey[key];

    if (!existing) {
      byKey[key] = normalized;
      keyOrder.push(key);
      continue;
    }

    if (contradictedKeys.has(key)) {
      continue;
    }

    const existingAuth = toAuthoritativeAssignmentStatus(existing.status);
    const nextAuth = toAuthoritativeAssignmentStatus(normalized.status);
    if (existing.status !== normalized.status || existingAuth !== nextAuth) {
      contradictedKeys.add(key);
      byKey[key] = {
        id: normalized.id,
        name: normalized.name || existing.name,
        target,
        status: "pending_verification",
        verificationReason: "response_lost",
      };
      continue;
    }

    if (existingAuth === "pending_verification") {
      const agreedReason: PendingVerificationReason =
        existing.verificationReason === "submitted_readback_failed" &&
        normalized.verificationReason === "submitted_readback_failed"
          ? "submitted_readback_failed"
          : "response_lost";
      byKey[key] = {
        ...normalized,
        verificationReason: agreedReason,
      };
    } else {
      byKey[key] = normalized;
    }
  }

  return {
    byKey,
    ordered: keyOrder.map((key) => byKey[key]),
    contradictedKeys,
  };
}

export function toAuthoritativeAssignmentStatus(
  status: BulkAssignmentResultStatus,
): AuthoritativeAssignmentStatus {
  if (status === "drift" || status === "read_only") return "conflict";
  return status;
}

export function bulkAssignmentResultKey(
  resourceId: string,
  target: McpAuditTargetId,
): string {
  return `${resourceId}\u0000${target}`;
}

export function resolveBulkAssignmentTargetInstallState(
  installStates: Readonly<Partial<Record<SkillTargetId, boolean>>> | undefined,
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
  return [...resolveBulkAssignmentItems(items).items];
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

function assignmentView(
  items: readonly BulkAssignmentItem[],
  target: McpAuditTargetId,
  preconfigureOnly: boolean | undefined,
  enabled: boolean,
) {
  if (!preconfigureOnly) return items;
  return items.map((item) => ({
    ...item,
    // Removing a saved preference does not edit an existing read-only
    // projection. Pending operation locks still apply at the action boundary.
    ...(!enabled
      ? { readOnlyTargets: item.readOnlyTargets?.filter((id) => id !== target) }
      : {}),
    apps: {
      ...item.apps,
      [target]: item.preconfiguredTargets?.includes(target) ?? false,
    },
  }));
}

export function analyzeBulkAssignmentPlan(
  items: readonly BulkAssignmentItem[],
  target: McpAuditTargetId,
  enabled: boolean,
  preconfigureOnly = false,
): BulkAssignmentPreviewSummary {
  const resolved = resolveBulkAssignmentItems(
    assignmentView(items, target, preconfigureOnly, enabled),
  );
  const entries: BulkAssignmentPreviewEntry[] = [];
  let netChangeCount = 0;
  let unchangedCount = 0;
  let readOnlyCount = 0;
  let conflictCount = 0;

  for (const item of resolved.items) {
    const currentValue = item.apps[target];
    let state: BulkAssignmentPreviewState;
    if (resolved.conflictedIds.has(item.id)) {
      state = "conflict";
      conflictCount += 1;
    } else if (item.readOnlyTargets?.includes(target)) {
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
    conflictCount,
    hasExecutableChanges: netChangeCount > 0,
    allUnchanged: totalCount > 0 && unchangedCount === totalCount,
    allReadOnly: totalCount > 0 && readOnlyCount === totalCount,
    entries,
  };
}

export function createBulkAssignmentResultTracker<
  TTarget extends McpAuditTargetId = SkillTargetId,
>(plan: BulkAssignmentPlan<TTarget>): BulkAssignmentResultTracker<TTarget> {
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

export function recordBulkAssignmentResult<
  TTarget extends McpAuditTargetId = SkillTargetId,
>(
  tracker: BulkAssignmentResultTracker<TTarget>,
  result: BulkAssignmentResult<TTarget>,
): BulkAssignmentResultTracker<TTarget> {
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

export function summarizeBulkAssignmentExecution<
  TTarget extends McpAuditTargetId = SkillTargetId,
>(
  plan: BulkAssignmentPlan<TTarget>,
  tracker: BulkAssignmentResultTracker<TTarget>,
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

export function selectRetryableBulkAssignmentIds<
  TTarget extends McpAuditTargetId = SkillTargetId,
>(
  plan: BulkAssignmentPlan<TTarget>,
  tracker: BulkAssignmentResultTracker<TTarget> | null,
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

export function resolveUndoToastForBulkAssignment<
  TTarget extends McpAuditTargetId = SkillTargetId,
>(
  plan: BulkAssignmentPlan<TTarget>,
  outcome: BatchAssignmentOutcome<TTarget>,
  kind: BulkAssignmentKind,
  targetLabel?: string,
): BulkAssignmentUndoToastPayload<TTarget> | null {
  if (
    plan.preconfigureOnly ||
    !outcome.canNotifyUndo ||
    outcome.committedSnapshotId === null ||
    outcome.confirmedNetChangedCount <= 0 ||
    outcome.submittedCount < outcome.confirmedNetChangedCount
  ) {
    return null;
  }
  const confirmedItems = outcome.results.filter(
    (entry) => entry.status === "confirmed",
  );
  const resolvedTarget =
    targetLabel ?? bulkAssignmentTargetLabel(plan.target, kind);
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

function unchanged(before: BulkAssignmentItem, current: BulkAssignmentItem) {
  return (
    before.identity === current.identity &&
    before.readbackIdentity === current.readbackIdentity &&
    Boolean(before.allowAdoption) === Boolean(current.allowAdoption) &&
    before.version === current.version &&
    Boolean(before.readOnly) === Boolean(current.readOnly) &&
    sameStringSet(before.readOnlyTargets, current.readOnlyTargets) &&
    sameAssignmentApps(before.apps, current.apps)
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
  const contradicted = new Set<string>();
  for (const entry of items) {
    const existing = map.get(entry.id);
    if (!existing) {
      map.set(entry.id, entry);
      continue;
    }
    if (contradicted.has(entry.id)) {
      continue;
    }
    if (existing.status !== entry.status) {
      contradicted.add(entry.id);
      map.set(entry.id, {
        id: entry.id,
        status: "pending_verification",
        verificationReason: "response_lost",
      });
      continue;
    }
    if (
      existing.status === "pending_verification" &&
      existing.verificationReason !== entry.verificationReason
    ) {
      map.set(entry.id, {
        id: entry.id,
        status: "pending_verification",
        verificationReason: "response_lost",
      });
    }
  }
  return map;
}

function hasContradictoryDuplicateReceiptItems(
  items: readonly BatchAssignmentReceiptItem[],
): boolean {
  const seen = new Map<string, BatchAssignmentReceiptItem>();
  for (const entry of items) {
    const existing = seen.get(entry.id);
    if (!existing) {
      seen.set(entry.id, entry);
      continue;
    }
    if (
      existing.status !== entry.status ||
      (existing.status === "pending_verification" &&
        existing.verificationReason !== entry.verificationReason)
    ) {
      return true;
    }
  }
  return false;
}

function isValidOptionalNonNegativeInt(
  value: unknown,
): value is number | undefined {
  return (
    value === undefined ||
    (typeof value === "number" && Number.isInteger(value) && value >= 0)
  );
}

function hasReceiptCountContradiction(
  response:
    | Pick<
        BatchAssignmentMutationResponse,
        | "submittedCount"
        | "confirmedNetChangedCount"
        | "pendingVerificationCount"
        | "conflictCount"
        | "failedCount"
      >
    | undefined,
  candidateSnapshotId: string | null,
  candidateReceiptItemsById: Map<string, BatchAssignmentReceiptItem> | null,
  allowedItemIds?: ReadonlySet<string>,
  requireAllAllowedIds = false,
): boolean {
  if (
    !isValidOptionalNonNegativeInt(response?.submittedCount) ||
    !isValidOptionalNonNegativeInt(response?.confirmedNetChangedCount) ||
    !isValidOptionalNonNegativeInt(response?.pendingVerificationCount) ||
    !isValidOptionalNonNegativeInt(response?.conflictCount) ||
    !isValidOptionalNonNegativeInt(response?.failedCount)
  ) {
    return true;
  }

  const claimedSubmitted = response?.submittedCount;
  const claimedConfirmed = response?.confirmedNetChangedCount;
  const claimedPending = response?.pendingVerificationCount;
  const claimedConflict = response?.conflictCount;
  const claimedFailed = response?.failedCount;

  if (
    claimedSubmitted !== undefined &&
    claimedConfirmed !== undefined &&
    claimedConfirmed > claimedSubmitted
  ) {
    return true;
  }

  if (candidateReceiptItemsById !== null) {
    let receiptConfirmedCount = 0;
    let receiptSubmittedPendingCount = 0;
    let receiptPendingCount = 0;
    let receiptConflictCount = 0;
    let receiptFailedCount = 0;

    for (const [id, receiptEntry] of candidateReceiptItemsById.entries()) {
      if (allowedItemIds && !allowedItemIds.has(id)) {
        return true;
      }
      const authoritative = toAuthoritativeAssignmentStatus(
        receiptEntry.status,
      );
      if (authoritative === "confirmed") {
        receiptConfirmedCount += 1;
      } else if (authoritative === "pending_verification") {
        receiptPendingCount += 1;
        if (receiptEntry.verificationReason === "submitted_readback_failed") {
          receiptSubmittedPendingCount += 1;
        }
      } else if (authoritative === "conflict") {
        receiptConflictCount += 1;
      } else if (authoritative === "failed") {
        receiptFailedCount += 1;
      }
    }

    if (requireAllAllowedIds && allowedItemIds) {
      if (allowedItemIds.size === 0) {
        return true;
      }
      for (const expectedId of allowedItemIds) {
        if (!candidateReceiptItemsById.has(expectedId)) {
          return true;
        }
      }
    }

    const receiptClaimedSubmitted =
      receiptConfirmedCount + receiptSubmittedPendingCount;

    if (
      claimedSubmitted !== undefined &&
      claimedSubmitted < receiptClaimedSubmitted
    ) {
      return true;
    }
    if (
      claimedConfirmed !== undefined &&
      claimedConfirmed !== receiptConfirmedCount
    ) {
      return true;
    }
    if (
      claimedPending !== undefined &&
      claimedPending !== receiptPendingCount
    ) {
      return true;
    }
    if (
      claimedConflict !== undefined &&
      claimedConflict !== receiptConflictCount
    ) {
      return true;
    }
    if (claimedFailed !== undefined && claimedFailed !== receiptFailedCount) {
      return true;
    }
    return false;
  }

  if (
    (claimedConflict ?? 0) > 0 ||
    (claimedFailed ?? 0) > 0 ||
    (claimedPending ?? 0) > 0
  ) {
    return true;
  }

  if (
    candidateSnapshotId === null &&
    ((claimedConfirmed ?? 0) > 0 || (claimedSubmitted ?? 0) > 0)
  ) {
    return true;
  }

  if (
    candidateSnapshotId !== null &&
    (claimedSubmitted === 0 ||
      (claimedConfirmed === 0 && (claimedPending ?? 0) === 0))
  ) {
    return true;
  }

  return false;
}

export function summarizeBulkAssignmentResults(
  results: readonly Pick<
    BulkAssignmentResult,
    "status" | "verificationReason"
  >[],
): BulkAssignmentCountsSummary {
  let confirmedNetChangedCount = 0;
  let unchangedCount = 0;
  let pendingVerificationCount = 0;
  let submittedReadbackFailedCount = 0;
  let responseLostCount = 0;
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
        if (entry.verificationReason === "submitted_readback_failed") {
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

  return {
    confirmedNetChangedCount,
    unchangedCount,
    pendingVerificationCount,
    submittedReadbackFailedCount,
    responseLostCount,
    conflictCount,
    failedCount,
  };
}

function countAuthoritativeResults(
  results: readonly BulkAssignmentResult<McpAuditTargetId>[],
): BulkAssignmentCountsSummary {
  return summarizeBulkAssignmentResults(results);
}

/** Uses existing domain ports; a command acknowledgement is not readback. */
export async function executeBulkAssignment<
  TTarget extends McpAuditTargetId = SkillTargetId,
>(
  plan: BulkAssignmentPlan<TTarget>,
  read: () => Promise<BulkAssignmentItem[]>,
  mutate: (
    id: string,
    target: TTarget,
    enabled: boolean,
  ) => Promise<boolean | void>,
  onResult?: (result: BulkAssignmentResult<TTarget>) => void,
): Promise<BulkAssignmentResult<TTarget>[]> {
  const planResolved = resolveBulkAssignmentItems(plan.items);
  const results: BulkAssignmentResult<TTarget>[] = [];

  if (
    !isExecutableAssignmentTarget(
      plan.target,
      plan.enabled,
      plan.preconfigureOnly,
    )
  ) {
    for (const item of planResolved.items) {
      const result: BulkAssignmentResult<TTarget> = {
        id: item.id,
        name: item.name,
        status: "conflict",
      };
      results.push(result);
      onResult?.(result);
    }
    return results;
  }

  let fresh: BulkAssignmentItem[];
  try {
    fresh = await read();
  } catch {
    for (const item of planResolved.items) {
      const isConflicted = planResolved.conflictedIds.has(item.id);
      const result: BulkAssignmentResult<TTarget> = {
        id: item.id,
        name: item.name,
        status: isConflicted ? "conflict" : "failed",
        ...(!isConflicted ? { failureReason: "pre_read_failed" as const } : {}),
      };
      results.push(result);
      onResult?.(result);
    }
    return results;
  }

  const freshResolved = resolveBulkAssignmentItems(fresh);
  const preConflictedIds = new Set<string>([
    ...planResolved.conflictedIds,
    ...freshResolved.conflictedIds,
  ]);
  // Fail the whole preview before writing if any non-conflicted selected observation drifted.
  const drifted = planResolved.items.some((item) => {
    if (preConflictedIds.has(item.id)) return false;
    const current = freshResolved.unambiguousById.get(item.id);
    return !current || !unchanged(item, current);
  });

  for (const item of planResolved.items) {
    let status: BulkAssignmentResult["status"] = "failed";
    if (preConflictedIds.has(item.id)) {
      status = "conflict";
    } else if (drifted) {
      status = "drift";
    } else {
      try {
        const preResolved = resolveBulkAssignmentItems(await read());
        if (preResolved.conflictedIds.has(item.id)) {
          status = "conflict";
        } else {
          const current = preResolved.unambiguousById.get(item.id);
          if (!current || !unchanged(item, current)) status = "drift";
          else if (current.readOnlyTargets?.includes(plan.target))
            status = "read_only";
          else if (current.apps[plan.target] === plan.enabled)
            status = "confirmed";
          else {
            const accepted = await mutate(item.id, plan.target, plan.enabled);
            const postResolved = resolveBulkAssignmentItems(await read());
            if (postResolved.conflictedIds.has(item.id)) {
              status = "conflict";
            } else {
              const observed = postResolved.unambiguousById.get(item.id);
              if (
                accepted !== false &&
                observed &&
                identityMatchesAfterWrite(current, observed) &&
                sameAssignmentApps(observed.apps, {
                  ...current.apps,
                  [plan.target]: plan.enabled,
                })
              )
                status = "confirmed";
            }
          }
        }
      } catch {
        // A partial durable write is still a failure; never fabricate rollback.
      }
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
export async function executeBatchAssignmentWithSnapshot<
  TTarget extends McpAuditTargetId = SkillTargetId,
>(
  plan: BulkAssignmentPlan<TTarget>,
  read: () => Promise<BulkAssignmentItem[]>,
  mutateBatch: (
    args: BatchAssignmentMutationArgs<TTarget>,
  ) => Promise<BatchAssignmentMutationResponse>,
  onResult?: (result: BulkAssignmentResult<TTarget>) => void,
): Promise<BatchAssignmentOutcome<TTarget>> {
  const planResolved = resolveBulkAssignmentItems(
    assignmentView(
      plan.items,
      plan.target,
      plan.preconfigureOnly,
      plan.enabled,
    ),
  );
  const plannedItems = planResolved.items;

  if (
    !isExecutableAssignmentTarget(
      plan.target,
      plan.enabled,
      plan.preconfigureOnly,
    )
  ) {
    const results: BulkAssignmentResult<TTarget>[] = plannedItems.map(
      (item) => ({
        id: item.id,
        name: item.name,
        status: "conflict",
        target: plan.target,
      }),
    );
    for (const result of results) onResult?.(result);
    const counts = countAuthoritativeResults(results);
    return {
      results,
      snapshotId: null,
      committedSnapshotId: null,
      changedCount: 0,
      operationId: plan.operationId ?? null,
      submittedCount: 0,
      ...counts,
      canNotifyUndo: false,
    };
  }

  let fresh: BulkAssignmentItem[];
  try {
    fresh = await read();
  } catch {
    // Initial pre-read failed before any mutation started: proven uncommitted, safe to retry.
    const results: BulkAssignmentResult<TTarget>[] = plannedItems.map(
      (item) => {
        const isConflicted = planResolved.conflictedIds.has(item.id);
        return {
          id: item.id,
          name: item.name,
          status: isConflicted ? "conflict" : "failed",
          target: plan.target,
          ...(!isConflicted
            ? { failureReason: "pre_read_failed" as const }
            : {}),
        };
      },
    );
    for (const result of results) onResult?.(result);
    const counts = countAuthoritativeResults(results);
    return {
      results,
      snapshotId: null,
      committedSnapshotId: null,
      changedCount: 0,
      operationId: plan.operationId ?? null,
      submittedCount: 0,
      ...counts,
      canNotifyUndo: false,
    };
  }

  const freshResolved = resolveBulkAssignmentItems(
    assignmentView(fresh, plan.target, plan.preconfigureOnly, plan.enabled),
  );
  const preConflictedIds = new Set<string>([
    ...planResolved.conflictedIds,
    ...freshResolved.conflictedIds,
  ]);
  const drifted = plannedItems.some((item) => {
    if (preConflictedIds.has(item.id)) return false;
    const current = freshResolved.unambiguousById.get(item.id);
    return !current || !unchanged(item, current);
  });

  if (drifted) {
    const results: BulkAssignmentResult<TTarget>[] = plannedItems.map(
      (item) => ({
        id: item.id,
        name: item.name,
        status: preConflictedIds.has(item.id) ? "conflict" : "drift",
        target: plan.target,
      }),
    );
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
      submittedReadbackFailedCount: 0,
      responseLostCount: 0,
      conflictCount: results.length,
      failedCount: 0,
      canNotifyUndo: false,
    };
  }

  const preStatuses = new Map<string, BulkAssignmentResultStatus>();
  const currentById = new Map<string, BulkAssignmentItem>();
  const toMutate: BulkAssignmentItem[] = [];

  for (const item of plannedItems) {
    if (preConflictedIds.has(item.id)) {
      preStatuses.set(item.id, "conflict");
      continue;
    }
    const current = freshResolved.unambiguousById.get(item.id);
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

  // A matching catalogue flag does not establish that the target file still agrees.
  // Include unchanged cells in the native transaction for inspection only.
  if (toMutate.length > 0) {
    for (const item of plannedItems) {
      if (!item.verifyLiveState || preStatuses.get(item.id) !== "unchanged")
        continue;
      const current = freshResolved.unambiguousById.get(item.id);
      if (!current) continue;
      preStatuses.delete(item.id);
      currentById.set(item.id, current);
      toMutate.push(item);
    }
  }

  let committedSnapshotId: string | null = null;
  let responseOperationId: string | null = plan.operationId ?? null;
  let responseReceiptInvalid = false;
  let responseContractVersion: number | undefined;
  let responseSubmittedCount: number | undefined;
  let receiptItemsById: Map<string, BatchAssignmentReceiptItem> | null = null;
  let mutateThrew = false;
  let mutateFailureStatus: "failed" | "conflict" | "pending_verification" =
    "pending_verification";
  let readbackFailed = false;
  let observedAfterResolved: ResolvedBulkAssignmentItems | null = null;

  if (toMutate.length > 0) {
    const toMutateIdSet = new Set(toMutate.map((item) => item.id));
    const orderedSubmittedIds = plannedItems
      .filter((item) => toMutateIdSet.has(item.id))
      .map((item) => item.id);
    if (plan.operationId && plan.operationId.length > 0) {
      recordOperationBatchItemIds(
        plan.operationId,
        plan.target,
        plan.enabled,
        plan.preconfigureOnly,
        orderedSubmittedIds,
      );
    }

    try {
      const response = await mutateBatch(
        assignmentRequest({
          ...plan,
          items: toMutate.map((item) => currentById.get(item.id) ?? item),
        }),
      );
      responseContractVersion = response?.contractVersion;
      const requestedOperationId =
        typeof plan.operationId === "string" && plan.operationId.length > 0
          ? plan.operationId
          : null;
      const operationIdMismatch = Boolean(
        requestedOperationId && response?.operationId !== requestedOperationId,
      );
      const candidateSnapshotId = response?.snapshotId ?? null;
      const candidateReceiptItemsById = response?.items
        ? buildReceiptItemMap(response.items)
        : null;
      const countContradiction = hasReceiptCountContradiction(
        response,
        candidateSnapshotId,
        candidateReceiptItemsById,
        new Set(plannedItems.map((item) => item.id)),
      );

      if (operationIdMismatch || countContradiction) {
        responseReceiptInvalid = true;
      } else {
        committedSnapshotId = candidateSnapshotId;
        if (response?.operationId) {
          responseOperationId = response.operationId;
        }
        if (response?.submittedCount !== undefined) {
          responseSubmittedCount = response.submittedCount;
        }
        if (candidateReceiptItemsById !== null) {
          receiptItemsById = candidateReceiptItemsById;
        }
      }
    } catch (error) {
      mutateThrew = true;
      mutateFailureStatus = classifyMutationThrowStatus(error);
    }

    if (!mutateThrew) {
      try {
        observedAfterResolved = resolveBulkAssignmentItems(
          assignmentView(
            await read(),
            plan.target,
            plan.preconfigureOnly,
            plan.enabled,
          ),
        );
      } catch {
        readbackFailed = true;
        observedAfterResolved = null;
      }
    }
  }

  const hasStructuredReceipt =
    !responseReceiptInvalid &&
    (receiptItemsById !== null || (responseContractVersion ?? 0) >= 2);

  let evidencedSubmittedCount = 0;
  const results: BulkAssignmentResult<TTarget>[] = [];
  for (const item of plannedItems) {
    const preStatus = preStatuses.get(item.id);
    let status: BulkAssignmentResultStatus;
    let verificationReason: PendingVerificationReason | undefined;
    let failureReason: BulkAssignmentFailureReason | undefined;
    let itemHadSubmissionEvidence = false;

    if (preStatus) {
      status = preStatus;
    } else if (mutateThrew) {
      status = mutateFailureStatus;
      if (status === "pending_verification") {
        verificationReason = "response_lost";
      } else if (status === "failed") {
        failureReason = "uncommitted";
      }
    } else {
      const receiptItem = receiptItemsById?.get(item.id);
      const hasItemCommitEvidence =
        !responseReceiptInvalid &&
        (hasStructuredReceipt
          ? receiptItem?.status === "confirmed"
          : committedSnapshotId !== null);
      const hasItemSubmittedReadbackPendingEvidence =
        !responseReceiptInvalid &&
        receiptItem?.status === "pending_verification" &&
        receiptItem.verificationReason === "submitted_readback_failed";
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
            hasItemSubmittedReadbackPendingEvidence || hasItemCommitEvidence
              ? "submitted_readback_failed"
              : "response_lost";
        }
      } else {
        const current = currentById.get(item.id);
        const observedConflicted = Boolean(
          observedAfterResolved?.conflictedIds.has(item.id),
        );
        const observed = observedConflicted
          ? undefined
          : observedAfterResolved?.unambiguousById.get(item.id);
        const identityValid = Boolean(
          current && observed && identityMatchesAfterWrite(current, observed),
        );
        const expectedApps = current
          ? { ...current.apps, [plan.target]: plan.enabled }
          : undefined;
        const appsMatchExpected = Boolean(
          current &&
            observed &&
            sameAssignmentApps(observed.apps, expectedApps),
        );
        const appsStillOriginal = Boolean(
          current &&
            observed &&
            sameAssignmentApps(observed.apps, current.apps),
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
          verificationReason = hasItemSubmittedReadbackPendingEvidence
            ? "submitted_readback_failed"
            : "response_lost";
        } else if (receiptItem?.status === "failed") {
          if (observedConflicted) {
            status = "conflict";
          } else if (identityValid && observedReadOnly) {
            status = "read_only";
          } else if (
            identityValid &&
            appsStillOriginal &&
            current?.version === observed?.version
          ) {
            status = "failed";
          } else {
            // Explicit failure receipt has no submission evidence; keep pending conservatively without inducing retry.
            status = "pending_verification";
            verificationReason = "response_lost";
          }
        } else if (observedConflicted || !observed || !identityValid) {
          status = "conflict";
        } else if (
          observedReadOnly &&
          !(
            receiptItem?.status === "confirmed" &&
            receiptItem.verifiedProjection &&
            appsMatchExpected
          )
        ) {
          // A confirmed managed link is read-only for subsequent operations.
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
          responseReceiptInvalid ||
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
      !responseReceiptInvalid &&
      itemHadSubmissionEvidence &&
      (status === "confirmed" ||
        (status === "pending_verification" &&
          verificationReason === "submitted_readback_failed"))
    ) {
      evidencedSubmittedCount += 1;
    }

    const result: BulkAssignmentResult<TTarget> = {
      id: item.id,
      name: item.name,
      status,
      target: plan.target,
      ...(verificationReason ? { verificationReason } : {}),
      ...(failureReason ? { failureReason } : {}),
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
    submittedCount >= counts.confirmedNetChangedCount &&
    !plan.preconfigureOnly;

  if (
    plan.operationId &&
    plan.operationId.length > 0 &&
    counts.pendingVerificationCount === 0
  ) {
    pruneUnreferencedOperationBatchItemIds([plan.operationId]);
  }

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
    submittedReadbackFailedCount: counts.submittedReadbackFailedCount,
    responseLostCount: counts.responseLostCount,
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
export async function reconcilePendingAssignment<
  TTarget extends McpAuditTargetId = SkillTargetId,
>(
  plan: BulkAssignmentPlan<TTarget>,
  pendingIds: readonly string[],
  read: () => Promise<BulkAssignmentItem[]>,
  queryOperation?: (
    operationId: string,
  ) => Promise<BackendOperationReconciliationReceipt | null>,
): Promise<BulkAssignmentResult<TTarget>[]> {
  const uniquePendingIds = [...new Set(pendingIds)];
  const planResolved = resolveBulkAssignmentItems(
    assignmentView(
      plan.items,
      plan.target,
      plan.preconfigureOnly,
      plan.enabled,
    ),
  );
  const plannedById = new Map(
    planResolved.items.map((item) => [item.id, item]),
  );
  if (!MCP_AUDIT_TARGET_ID_SET.has(plan.target)) {
    const rejected: BulkAssignmentResult<TTarget>[] = [];
    for (const id of uniquePendingIds) {
      const baseline = plannedById.get(id);
      if (!baseline) continue;
      rejected.push({
        id: baseline.id,
        name: baseline.name,
        status: "conflict",
        target: plan.target,
      });
    }
    return rejected;
  }
  const operationInFlight = Boolean(
    plan.operationId && isBulkAssignmentOperationInFlight(plan.operationId),
  );
  const explicitBatchItemIds = normalizeOrderedBatchItemIds(plan.batchItemIds);
  const recordedBatchItemIds = getRecordedOperationBatchItemIds(
    plan.operationId,
    plan.target,
    plan.enabled,
    plan.preconfigureOnly,
  );
  const expectedBatchItemIds =
    explicitBatchItemIds !== undefined
      ? explicitBatchItemIds
      : recordedBatchItemIds !== undefined
        ? recordedBatchItemIds
        : planResolved.items.map((item) => item.id);
  const expectedBatchIdSet = new Set(expectedBatchItemIds);
  const targetPendingIds = uniquePendingIds.filter((id) => plannedById.has(id));
  const expectedBatchCoversPending =
    expectedBatchIdSet.size > 0 &&
    targetPendingIds.every((id) => expectedBatchIdSet.has(id));

  let receipt: BackendOperationReconciliationReceipt | null | undefined;
  if (plan.operationId && queryOperation) {
    receipt = await queryOperation(plan.operationId);
  }
  const candidateReceiptById =
    receipt != null ? buildReceiptItemMap(receipt.items) : null;
  const receiptContradictory =
    receipt != null &&
    (!expectedBatchCoversPending ||
      hasContradictoryDuplicateReceiptItems(receipt.items) ||
      hasReceiptCountContradiction(
        receipt,
        receipt.snapshotId,
        candidateReceiptById,
        expectedBatchIdSet,
        true,
      ));
  const validReceipt =
    receipt != null &&
    !receiptContradictory &&
    Boolean(plan.operationId) &&
    receipt.operationId === plan.operationId
      ? receipt
      : null;
  const receiptById = validReceipt ? candidateReceiptById : null;
  const freshResolved = resolveBulkAssignmentItems(
    assignmentView(
      await read(),
      plan.target,
      plan.preconfigureOnly,
      plan.enabled,
    ),
  );

  const verified: BulkAssignmentResult<TTarget>[] = [];
  for (const id of uniquePendingIds) {
    const baseline = plannedById.get(id);
    if (!baseline) continue;

    if (operationInFlight && receipt === null) {
      verified.push({
        id: baseline.id,
        name: baseline.name,
        status: "pending_verification",
        target: plan.target,
        verificationReason: "response_lost",
      });
      continue;
    }

    if (
      planResolved.conflictedIds.has(id) ||
      freshResolved.conflictedIds.has(id)
    ) {
      verified.push({
        id: baseline.id,
        name: baseline.name,
        status: "conflict",
        target: plan.target,
      });
      continue;
    }

    const observed = freshResolved.unambiguousById.get(id);
    const receiptItem = receiptById?.get(id);
    let status: BulkAssignmentResultStatus;
    let verificationReason: PendingVerificationReason | undefined;

    const identityValid = Boolean(
      observed && identityMatchesAfterWrite(baseline, observed),
    );
    const expectedApps = { ...baseline.apps, [plan.target]: plan.enabled };
    const appsMatchExpected = Boolean(
      observed && sameAssignmentApps(observed.apps, expectedApps),
    );
    const appsStillOriginal = Boolean(
      observed && sameAssignmentApps(observed.apps, baseline.apps),
    );
    const versionStillOriginal = baseline.version === observed?.version;
    const readOnlyStillOriginal = Boolean(
      observed &&
        Boolean(baseline.readOnly) === Boolean(observed.readOnly) &&
        sameStringSet(baseline.readOnlyTargets, observed.readOnlyTargets),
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
        receiptItem.verificationReason === "submitted_readback_failed"
          ? "submitted_readback_failed"
          : "response_lost";
    } else if (receiptItem?.status === "failed") {
      if (identityValid && observedReadOnly) {
        status = "read_only";
      } else if (
        identityValid &&
        appsStillOriginal &&
        versionStillOriginal &&
        readOnlyStillOriginal
      ) {
        status = "failed";
      } else {
        // Explicit failure receipt has no submission evidence; keep pending conservatively without inducing retry.
        status = "pending_verification";
        verificationReason = "response_lost";
      }
    } else if (!observed || !identityValid) {
      status = "conflict";
    } else if (
      observedReadOnly &&
      !(
        receiptItem?.status === "confirmed" &&
        receiptItem.verifiedProjection &&
        appsMatchExpected
      )
    ) {
      // A confirmed managed link is read-only for subsequent operations.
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
      // Backend explicitly confirmed this operationId was never recorded/started.
      // Any external version or read-only change is a conflict; untouched baseline is proven uncommitted (failed).
      status =
        versionStillOriginal && readOnlyStillOriginal ? "failed" : "conflict";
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
