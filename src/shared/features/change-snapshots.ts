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
  ids?: string[];
  target?: ChangeSnapshotBatchTarget;
  enabled?: boolean;
  operations?: BatchToggleOperation[];
  expectedIdentities?: Record<string, Record<string, unknown>>;
}

export interface BatchToggleAssignmentResult {
  snapshotId: string | null;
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
export interface ChangeSnapshotsPort {
  previewLegacyCleanup(): Promise<LegacyCleanupPreview>;
  confirmLegacyCleanup(previewId: string): Promise<LegacyCleanupReceipt>;
  list(limit?: number): Promise<ChangeSnapshotSummary[]>;
  undo(
    snapshotId: string,
    forceOverwriteExternal?: boolean,
    expectedConflictPaths?: readonly string[],
  ): Promise<UndoChangeSnapshotResult>;
  batchToggleSkillApp(
    args: BatchToggleAssignmentArgs,
  ): Promise<BatchToggleAssignmentResult>;
  batchToggleMcpApp(
    args: BatchToggleAssignmentArgs,
  ): Promise<BatchToggleAssignmentResult>;
}

export function isChangeSnapshotId(value: unknown): value is string {
  return (
    typeof value === "string" &&
    /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/u.test(
      value,
    )
  );
}
