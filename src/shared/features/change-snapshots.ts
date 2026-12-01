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

export function isChangeSnapshotId(value: unknown): value is string {
  return (
    typeof value === "string" &&
    /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/u.test(
      value,
    )
  );
}
