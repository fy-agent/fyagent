import { invoke } from "@tauri-apps/api/core";

import type {
  ChangeSnapshotSummary,
  UndoChangeSnapshotResult,
} from "../../../features/change-snapshots";

export function listChangeSnapshots(limit?: number) {
  return invoke<ChangeSnapshotSummary[]>("list_change_snapshots", { limit });
}

export function undoChangeSnapshot(
  snapshotId: string,
  forceOverwriteExternal = false,
) {
  return invoke<UndoChangeSnapshotResult>("undo_change_snapshot", {
    snapshotId,
    forceOverwriteExternal,
  });
}

type AssignmentTarget =
  | "claude"
  | "codex"
  | "gemini"
  | "grokbuild"
  | "opencode"
  | "hermes"
  | "workbuddy"
  | "qoderwork"
  | "trae-work";

interface BatchAssignment {
  ids: string[];
  target: AssignmentTarget;
  enabled: boolean;
}

export function batchToggleSkillApp(args: BatchAssignment) {
  return invoke<{ snapshotId: string | null }>("batch_toggle_skill_app", {
    ...args,
  });
}

export function batchToggleMcpApp(args: BatchAssignment) {
  return invoke<{ snapshotId: string | null }>("batch_toggle_mcp_app", {
    ...args,
  });
}
