import { invoke } from "@tauri-apps/api/core";

import type {
  BatchToggleAssignmentArgs,
  BatchToggleAssignmentResult,
  ChangeSnapshotsPort,
  ChangeSnapshotSummary,
  UndoChangeSnapshotResult,
} from "../../../features/change-snapshots";

export function listChangeSnapshots(limit?: number) {
  return invoke<ChangeSnapshotSummary[]>("list_change_snapshots", { limit });
}

export function undoChangeSnapshot(
  snapshotId: string,
  forceOverwriteExternal = false,
  expectedConflictPaths?: readonly string[],
) {
  return invoke<UndoChangeSnapshotResult>("undo_change_snapshot", {
    snapshotId,
    forceOverwriteExternal,
    ...(expectedConflictPaths !== undefined
      ? { expectedConflictPaths: [...expectedConflictPaths] }
      : {}),
  });
}

export function batchToggleSkillApp(args: BatchToggleAssignmentArgs) {
  return invoke<BatchToggleAssignmentResult>("batch_toggle_skill_app", {
    ...args,
  });
}

export function batchToggleMcpApp(args: BatchToggleAssignmentArgs) {
  return invoke<BatchToggleAssignmentResult>("batch_toggle_mcp_app", {
    ...args,
  });
}

export function createChangeSnapshotsPort(): ChangeSnapshotsPort {
  return {
    list: listChangeSnapshots,
    undo: undoChangeSnapshot,
    batchToggleSkillApp,
    batchToggleMcpApp,
  };
}
