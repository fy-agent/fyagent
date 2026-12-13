import { createAssignmentWrites, submitMatrix } from "./assignmentWrites";
import { invoke } from "@tauri-apps/api/core";

import { isChangeSnapshotId } from "../../../features/change-snapshots";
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
  if (args.operations) return submitMatrix("skill.bulk", args.operations);
  return invoke<BatchToggleAssignmentResult>("batch_toggle_skill_app", {
    ...args,
  });
}

export function batchToggleMcpApp(args: BatchToggleAssignmentArgs) {
  if (args.operations) return submitMatrix("mcp.bulk", args.operations);
  return invoke<BatchToggleAssignmentResult>("batch_toggle_mcp_app", {
    ...args,
  });
}

function count(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}
function invalid(): never {
  throw new Error("无法核对本机旧版记录，请重新检查。");
}
function fields(value: unknown): Record<string, unknown> {
  if (!value || typeof value !== "object" || Array.isArray(value)) invalid();
  return value as Record<string, unknown>;
}

export function createChangeSnapshotsPort(): ChangeSnapshotsPort {
  return {
    ...createAssignmentWrites(),
    previewLegacyCleanup: async () => {
      const {
        previewId,
        legacySnapshots,
        affectedFiles,
        bytes,
        pendingCleanup,
      } = fields(await invoke<unknown>("preview_legacy_snapshot_cleanup"));
      if (
        !isChangeSnapshotId(previewId) ||
        !count(legacySnapshots) ||
        !count(affectedFiles) ||
        !count(bytes) ||
        typeof pendingCleanup !== "boolean"
      )
        invalid();
      return {
        previewId,
        legacySnapshots,
        affectedFiles,
        bytes,
        pendingCleanup,
      };
    },
    confirmLegacyCleanup: async (previewId) => {
      if (!isChangeSnapshotId(previewId)) invalid();
      const { status, removedSnapshots, removedFiles } = fields(
        await invoke<unknown>("confirm_legacy_snapshot_cleanup", { previewId }),
      );
      if (
        (status !== "cleaned" &&
          status !== "pending" &&
          status !== "empty" &&
          status !== "stale") ||
        !count(removedSnapshots) ||
        !count(removedFiles)
      )
        invalid();
      return { status, removedSnapshots, removedFiles };
    },
    list: listChangeSnapshots,
    undo: undoChangeSnapshot,
    batchToggleSkillApp,
    batchToggleMcpApp,
  };
}
