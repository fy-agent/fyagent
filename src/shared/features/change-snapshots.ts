import type {
  BackendOperationReconciliationReceipt,
  BatchAssignmentMutationArgs,
  BatchAssignmentMutationResponse,
} from "./bulk-assignment";
import { MCP_AUDIT_TARGET_ID_SET, SKILL_TARGET_IDS } from "./directory";

export interface ChangeSnapshotSummary {
  snapshotId: string;
  createdAt: string;
  actionType: string;
  summary: string;
  apps: string[];
  affectedPaths: string[];
  /** Verified differences within affectedPaths. Older records can omit these. */
  fileChanges?: {
    path: string;
    kind: "created" | "updated" | "removed";
  }[];
  /** An incomplete native write awaiting explicit review. It cannot be undone. */
  interrupted?: true;
  canUndo: boolean;
  undoneAt: string | null;
}

export interface UndoChangeSnapshotResult {
  status: "undone" | "conflict" | "already_undone";
  snapshot: ChangeSnapshotSummary;
  conflictPaths: string[];
  conflictReviewId?: string;
}

export type ChangeSnapshotBatchTarget =
  | "claude"
  | "codex"
  | "gemini"
  | "grokbuild"
  | "opencode"
  | "hermes"
  | "workbuddy"
  | "qoderwork"
  | "trae-work";

export interface BatchToggleOperation {
  id: string;
  target: ChangeSnapshotBatchTarget;
  enabled: boolean;
  expectedIdentity?: Record<string, unknown>;
}

export interface BatchToggleAssignmentArgs {
  operationId?: string;
  ids?: string[];
  target?: ChangeSnapshotBatchTarget;
  enabled?: boolean;
  operations?: BatchToggleOperation[];
  expectedIdentities?: Record<string, Record<string, unknown>>;
}

export interface BatchToggleAssignmentResult {
  snapshotId: string | null;
  /** Present for recorded matrix writes, in the submitted cell order. */
  changedIndices?: readonly number[];
}

export interface InterruptedConfigPreview {
  snapshotId: string;
  reviewId: string;
  filesChanged: boolean;
  databaseChanged: boolean;
}

export interface LegacyCleanupPreview {
  previewId: string;
  legacySnapshots: number;
  affectedFiles: number;
  bytes: number;
  pendingCleanup: boolean;
}
export interface LegacyCleanupReceipt {
  status: "cleaned" | "pending" | "empty" | "stale";
  removedSnapshots: number;
  removedFiles: number;
}
export type AssignmentKind = "mcp.bulk" | "mcp.toggle" | "skill.bulk";
export interface PendingAssignment {
  operationId: string;
  targetId: AssignmentKind;
  operations: BatchToggleOperation[];
  changedIndices: number[];
  missingCount: number;
  preconfigureOnly: boolean;
  state:
    | "confirmed"
    | "unchanged"
    | "conflict"
    | "failed"
    | "pending_verification";
  snapshotId: string | null;
}
export interface ChangeSnapshotsPort {
  pendingAssignments(kind: "mcp" | "skill"): Promise<PendingAssignment[]>;
  acknowledgeAssignment(operationId: string): Promise<PendingAssignment | null>;
  /** Only durable ports have an inbox that survives a renderer restart. */
  confirmAssignmentDelivery?(record: PendingAssignment): Promise<void>;
  verifyAssignment(
    ...request:
      | [targetId: AssignmentKind, args: BatchAssignmentMutationArgs]
      | [
          targetId: "mcp.bulk",
          args: BatchAssignmentMutationArgs<ChangeSnapshotBatchTarget>,
        ]
  ): Promise<boolean>;
  assign(
    targetId: AssignmentKind,
    args: BatchAssignmentMutationArgs,
  ): Promise<BatchAssignmentMutationResponse>;
  lookupAssignment(
    operationId: string,
  ): Promise<BackendOperationReconciliationReceipt | null>;
  previewInterruptedConfig(
    snapshotId: string,
  ): Promise<InterruptedConfigPreview>;
  keepInterruptedConfig(
    snapshotId: string,
    reviewId: string,
  ): Promise<{ snapshotId: string; status: "kept" }>;
  previewLegacyCleanup(): Promise<LegacyCleanupPreview>;
  confirmLegacyCleanup(previewId: string): Promise<LegacyCleanupReceipt>;
  list(limit?: number): Promise<ChangeSnapshotSummary[]>;
  undo(
    snapshotId: string,
    forceOverwriteExternal?: boolean,
    expectedConflictPaths?: readonly string[],
    expectedConflictReviewId?: string,
  ): Promise<UndoChangeSnapshotResult>;
  batchToggleSkillApp(
    args: BatchToggleAssignmentArgs,
  ): Promise<BatchToggleAssignmentResult>;
  batchToggleMcpApp(
    args: BatchToggleAssignmentArgs,
  ): Promise<BatchToggleAssignmentResult>;
}

// Keep the paths and review from the displayed reply together. A retry must
// not pick up another review for the same snapshot and paths.
export function confirmUndoConflict(
  port: ChangeSnapshotsPort,
  snapshotId: string,
  {
    conflictPaths,
    conflictReviewId,
  }: Pick<UndoChangeSnapshotResult, "conflictPaths" | "conflictReviewId">,
) {
  return conflictReviewId === undefined
    ? port.undo(snapshotId, true, conflictPaths)
    : port.undo(snapshotId, true, conflictPaths, conflictReviewId);
}

export function isChangeSnapshotId(value: unknown): value is string {
  return (
    typeof value === "string" &&
    /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/u.test(
      value,
    )
  );
}

export function extractConfigWriteSnapshotId(
  receipt: { readonly snapshotId?: string | null } | boolean | void,
): string | null {
  if (
    receipt &&
    typeof receipt === "object" &&
    isChangeSnapshotId(receipt.snapshotId)
  ) {
    return receipt.snapshotId;
  }
  return null;
}

const MAX_PENDING_ASSIGNMENT_OPERATIONS = 512;
const PENDING_ASSIGNMENT_STATES = new Set<string>([
  "pending_verification",
  "confirmed",
  "conflict",
  "failed",
  "unchanged",
]);
const SKILL_TARGETS_SET = new Set<string>(SKILL_TARGET_IDS);

export function isValidPendingAssignment(
  value: unknown,
  kind?: "mcp" | "skill",
): value is PendingAssignment {
  if (!value || typeof value !== "object" || Array.isArray(value)) return false;
  const row = value as Record<string, unknown>;
  if (!isChangeSnapshotId(row.operationId)) return false;
  if (
    row.targetId !== "mcp.bulk" &&
    row.targetId !== "mcp.toggle" &&
    row.targetId !== "skill.bulk"
  ) {
    return false;
  }
  const isSkill = row.targetId === "skill.bulk";
  if (kind !== undefined && (kind === "skill") !== isSkill) return false;
  if (typeof row.preconfigureOnly !== "boolean") return false;
  if (
    typeof row.state !== "string" ||
    !PENDING_ASSIGNMENT_STATES.has(row.state)
  ) {
    return false;
  }
  if (row.state === "confirmed") {
    if (!isChangeSnapshotId(row.snapshotId)) return false;
  } else if (row.snapshotId !== null) {
    return false;
  }
  if (
    typeof row.missingCount !== "number" ||
    !Number.isSafeInteger(row.missingCount) ||
    row.missingCount < 0 ||
    row.missingCount > MAX_PENDING_ASSIGNMENT_OPERATIONS
  ) {
    return false;
  }
  if (row.missingCount > 0 && row.state !== "conflict") return false;
  if (!Array.isArray(row.operations) || !Array.isArray(row.changedIndices)) {
    return false;
  }
  const total = row.operations.length + row.missingCount;
  if (total < 1 || total > MAX_PENDING_ASSIGNMENT_OPERATIONS) return false;
  if (row.targetId === "mcp.toggle" && total !== 1) return false;

  const allowedTargets = isSkill ? SKILL_TARGETS_SET : MCP_AUDIT_TARGET_ID_SET;
  const cells = new Set<string>();
  for (const op of row.operations) {
    if (!op || typeof op !== "object" || Array.isArray(op)) return false;
    const cell = op as Record<string, unknown>;
    if (
      typeof cell.id !== "string" ||
      cell.id.length > 1024 ||
      !cell.id.trim() ||
      typeof cell.target !== "string" ||
      !allowedTargets.has(cell.target) ||
      typeof cell.enabled !== "boolean"
    ) {
      return false;
    }
    const key = JSON.stringify([cell.id, cell.target]);
    if (cells.has(key)) return false;
    cells.add(key);
  }

  if (row.state === "confirmed") {
    if (row.changedIndices.length === 0) return false;
    let previous = -1;
    for (const idx of row.changedIndices) {
      if (
        typeof idx !== "number" ||
        !Number.isSafeInteger(idx) ||
        idx <= previous ||
        idx >= row.operations.length
      ) {
        return false;
      }
      previous = idx;
    }
  } else if (row.changedIndices.length !== 0) {
    return false;
  }
  return true;
}

function samePendingCell(
  a: BatchToggleOperation,
  b: BatchToggleOperation,
): boolean {
  return a.id === b.id && a.target === b.target && a.enabled === b.enabled;
}

/** Compare a native acknowledgement with the returned write, using submitted
 * cell order. Reordering is harmless. Repeating one index for another is not. */
export function matrixChangedIndices(
  submitted: readonly BatchToggleOperation[],
  record: PendingAssignment,
  response: BatchToggleAssignmentResult | undefined,
): Set<number> | null {
  if (
    response &&
    (record.targetId === "mcp.bulk" || response.changedIndices) &&
    record.snapshotId !== response.snapshotId
  )
    return null;
  const changed = new Set<number>();
  for (const index of record.changedIndices) {
    const op = record.operations[index];
    if (!op) return null;
    const requested = submitted.findIndex((cell) => samePendingCell(cell, op));
    if (requested < 0 || changed.has(requested)) return null;
    changed.add(requested);
  }
  const returned = response?.changedIndices;
  if (
    returned &&
    (returned.length !== changed.size ||
      new Set(returned).size !== changed.size ||
      returned.some((i) => !changed.has(i)))
  )
    return null;
  return changed;
}

function sameConfirmedChangeSet(
  before: PendingAssignment,
  next: PendingAssignment,
): boolean {
  if (
    before.snapshotId !== next.snapshotId ||
    before.changedIndices.length !== next.changedIndices.length
  ) {
    return false;
  }
  const changedKey = (record: PendingAssignment, index: number) => {
    const cell = record.operations[index];
    return cell ? JSON.stringify([cell.id, cell.target, cell.enabled]) : null;
  };
  const beforeChanged = new Set<string>();
  for (const index of before.changedIndices) {
    const key = changedKey(before, index);
    if (!key) return false;
    beforeChanged.add(key);
  }
  if (beforeChanged.size !== before.changedIndices.length) return false;
  for (const index of next.changedIndices) {
    const key = changedKey(next, index);
    if (!key || !beforeChanged.has(key)) return false;
  }
  return true;
}

export function isConsistentPendingAssignment(
  before: PendingAssignment | undefined,
  next: PendingAssignment,
): boolean {
  if (!before) return true;
  if (
    before.operationId !== next.operationId ||
    before.targetId !== next.targetId ||
    before.preconfigureOnly !== next.preconfigureOnly
  ) {
    return false;
  }
  if (
    before.state === "confirmed" &&
    next.state === "confirmed" &&
    !sameConfirmedChangeSet(before, next)
  ) {
    return false;
  }
  const beforeTotal = before.operations.length + before.missingCount;
  const nextTotal = next.operations.length + next.missingCount;
  if (beforeTotal !== nextTotal) return false;
  // Two incomplete conflict observations can expose different members
  // of the original batch. They may only settle as conflict. Never expand
  // a complete submission or accept an inverted intent for a known cell.
  if (
    before.missingCount &&
    next.missingCount &&
    before.state === "conflict" &&
    next.state === "conflict"
  ) {
    const seen = new Map<string, boolean>();
    for (const op of [...before.operations, ...next.operations]) {
      const key = JSON.stringify([op.id, op.target]);
      if (seen.has(key) && seen.get(key) !== op.enabled) return false;
      seen.set(key, op.enabled);
    }
    return seen.size <= beforeTotal;
  }
  if (next.missingCount === before.missingCount) {
    return (
      before.operations.length === next.operations.length &&
      before.operations.every((cell) =>
        next.operations.some((other) => samePendingCell(cell, other)),
      )
    );
  }
  return (
    next.state === "conflict" &&
    next.missingCount > before.missingCount &&
    next.operations.every((cell) =>
      before.operations.some((other) => samePendingCell(cell, other)),
    )
  );
}

// The known cells are still present, but a previously missing cell cannot be
// identified by its count. A complete local submission, when available, wins.
export function hasReappearedPendingCells(
  before: PendingAssignment | undefined,
  next: PendingAssignment,
): boolean {
  return Boolean(
    before &&
      before.missingCount > next.missingCount &&
      isConsistentPendingAssignment(next, before),
  );
}
