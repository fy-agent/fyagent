import {
  pendingAssignments,
  confirmAssignmentDelivery,
  acknowledgeAssignment,
} from "./pendingAssignments";
import { createAssignmentWrites, submitMatrix } from "./assignmentWrites";
import { invoke } from "@tauri-apps/api/core";
import * as z from "zod/mini";

import { isChangeSnapshotId } from "../../../features/change-snapshots";
import type {
  BatchToggleAssignmentArgs,
  BatchToggleAssignmentResult,
  ChangeSnapshotsPort,
  ChangeSnapshotSummary,
  UndoChangeSnapshotResult,
} from "../../../features/change-snapshots";

function withVerifiedFileChanges(
  item: ChangeSnapshotSummary,
): ChangeSnapshotSummary {
  const { fileChanges, ...base } = item;
  if (
    !Array.isArray(fileChanges) ||
    !fileChanges.length ||
    !Array.isArray(item.affectedPaths)
  )
    return base;
  const paths = new Set(item.affectedPaths);
  const verified: NonNullable<ChangeSnapshotSummary["fileChanges"]> = [];
  for (const change of fileChanges) {
    if (
      !change ||
      typeof change !== "object" ||
      Object.keys(change).length !== 2 ||
      typeof change.path !== "string" ||
      !paths.delete(change.path) ||
      !["created", "updated", "removed"].includes(change.kind)
    )
      return base;
    verified.push({ path: change.path, kind: change.kind });
  }
  return { ...base, fileChanges: verified };
}

export async function listChangeSnapshots(limit?: number) {
  const items = await invoke<ChangeSnapshotSummary[]>("list_change_snapshots", {
    limit,
  });
  return items.map(withVerifiedFileChanges);
}

export async function undoChangeSnapshot(
  snapshotId: string,
  forceOverwriteExternal = false,
  expectedConflictPaths?: readonly string[],
  expectedConflictReviewId?: string,
) {
  if (
    expectedConflictReviewId !== undefined &&
    (!forceOverwriteExternal ||
      !isChangeSnapshotId(expectedConflictReviewId) ||
      !Array.isArray(expectedConflictPaths) ||
      !expectedConflictPaths.every((path) => typeof path === "string"))
  ) {
    throw new Error("Invalid conflict review");
  }
  const result = await invoke<UndoChangeSnapshotResult>(
    "undo_change_snapshot",
    {
      snapshotId,
      forceOverwriteExternal,
      ...(expectedConflictPaths !== undefined
        ? { expectedConflictPaths: [...expectedConflictPaths] }
        : {}),
      ...(expectedConflictReviewId !== undefined
        ? { expectedConflictReviewId }
        : {}),
    },
  );
  if (
    result?.snapshot?.snapshotId !== snapshotId ||
    !Array.isArray(result.conflictPaths) ||
    !result.conflictPaths.every((path) => typeof path === "string") ||
    (result.status !== "conflict" &&
      result.status !== "undone" &&
      result.status !== "already_undone") ||
    (result.conflictReviewId !== undefined &&
      (result.status !== "conflict" ||
        !isChangeSnapshotId(result.conflictReviewId))) ||
    (result.status === "conflict" &&
      expectedConflictReviewId !== undefined &&
      result.conflictReviewId === undefined)
  ) {
    throw new Error("Invalid undo receipt");
  }
  return result;
}

export function batchToggleSkillApp(args: BatchToggleAssignmentArgs) {
  if (args.operations)
    return submitMatrix("skill.bulk", args.operations, args.operationId);
  return invoke<BatchToggleAssignmentResult>("batch_toggle_skill_app", {
    ...args,
  });
}

export function batchToggleMcpApp(args: BatchToggleAssignmentArgs) {
  if (args.operations)
    return submitMatrix("mcp.bulk", args.operations, args.operationId);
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

const reviewUuid = z.string().check(z.refine(isChangeSnapshotId));
const interruptedPreview = z.strictObject({
  snapshotId: reviewUuid,
  reviewId: reviewUuid,
  filesChanged: z.boolean(),
  databaseChanged: z.boolean(),
});
const interruptedReceipt = z.strictObject({
  snapshotId: reviewUuid,
  status: z.literal("kept"),
});

// A missing reply only permits another read. Never retry the native action here.
async function interruptedReply(pending: Promise<unknown>) {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const deadline = new Promise<never>((_, reject) => {
    timer = setTimeout(
      () => reject(new Error("Unconfirmed config review")),
      15_000,
    );
  });
  try {
    return await Promise.race([pending, deadline]);
  } finally {
    clearTimeout(timer);
  }
}

export function createChangeSnapshotsPort(): ChangeSnapshotsPort {
  return {
    ...createAssignmentWrites(),
    pendingAssignments,
    confirmAssignmentDelivery,
    acknowledgeAssignment,
    previewInterruptedConfig: async (snapshotId) => {
      if (!isChangeSnapshotId(snapshotId))
        throw new Error("Invalid config review");
      const result = interruptedPreview.safeParse(
        await interruptedReply(
          invoke<unknown>("preview_interrupted_config", { snapshotId }),
        ),
      );
      if (!result.success || result.data.snapshotId !== snapshotId)
        throw new Error("Invalid config review");
      return result.data;
    },
    keepInterruptedConfig: async (snapshotId, reviewId) => {
      if (!isChangeSnapshotId(snapshotId) || !isChangeSnapshotId(reviewId))
        throw new Error("Invalid config review");
      const result = interruptedReceipt.safeParse(
        await interruptedReply(
          invoke<unknown>("keep_interrupted_config", { snapshotId, reviewId }),
        ),
      );
      if (!result.success || result.data.snapshotId !== snapshotId)
        throw new Error("Invalid config receipt");
      return result.data;
    },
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
