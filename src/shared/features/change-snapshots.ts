import type {
  BackendOperationReconciliationReceipt,
  BatchAssignmentMutationArgs,
  BatchAssignmentMutationResponse,
} from "./bulk-assignment";

export interface ChangeSnapshotSummary {
  snapshotId: string;
  createdAt: string;
  actionType: string;
  summary: string;
  apps: string[];
  affectedPaths: string[];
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
  acknowledgeAssignment(operationId: string): Promise<void>;
  verifyAssignment(
    targetId: AssignmentKind,
    args: BatchAssignmentMutationArgs,
  ): Promise<boolean>;
  assign(
    targetId: AssignmentKind,
    args: BatchAssignmentMutationArgs,
  ): Promise<BatchAssignmentMutationResponse>;
  lookupAssignment(
    operationId: string,
  ): Promise<BackendOperationReconciliationReceipt | null>;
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
