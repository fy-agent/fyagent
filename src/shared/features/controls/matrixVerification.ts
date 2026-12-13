import {
  isConsistentPendingAssignment,
  type BatchToggleAssignmentResult,
  type PendingAssignment,
} from "../change-snapshots";
import type { AssignmentRecovery } from "./useAssignmentRecovery";
import { assignmentRequest } from "../assignment-request";
import type {
  BulkAssignmentItem,
  BulkAssignmentTargetForKind,
} from "../bulk-assignment";
import type { McpAuditTargetId, SkillTargetId } from "../directory";
import type { FeaturePorts } from "../ports";
import type {
  ResourceMatrixChange,
  ResourceMatrixFailedChange,
} from "./ResourceAssignmentMatrix";
import { rejectUninstalledMatrixTargets } from "./useAssignmentActions";

/** A matching library switch does not establish what the target file contains. */
export async function verifyMatrixValue(
  ports: FeaturePorts,
  kind: "mcp.bulk" | "skill.bulk",
  target: SkillTargetId,
  change: ResourceMatrixChange,
  item: BulkAssignmentItem,
): Promise<ResourceMatrixFailedChange | null> {
  const { itemId, itemName, targetLabel, enabled } = change;
  const failure = (reason: string) => ({
    itemId,
    itemName,
    targetId: target,
    targetLabel,
    reason,
    verifyOnly: true,
  });
  const installationFailures: ResourceMatrixFailedChange[] = [];
  const installed = await rejectUninstalledMatrixTargets(
    ports,
    [{ target, change }],
    installationFailures,
  );
  if (!installed.length)
    return { ...installationFailures[0], verifyOnly: true };
  if (item.id !== itemId)
    return failure("分配状态已变化。请移除这项草稿，核对后重新选择。");
  if (kind === "mcp.bulk") {
    const observedFlag = Object.prototype.hasOwnProperty.call(item.apps, target)
      ? item.apps[target]
      : undefined;
    if (typeof observedFlag !== "boolean")
      return failure("缺少目标分配状态，未能确认结果。请刷新后再核对。");
    if (observedFlag !== enabled)
      return failure("分配状态已变化。请移除这项草稿，核对后重新选择。");
  } else if (Boolean(item.apps[target]) !== enabled) {
    return failure("分配状态已变化。请移除这项草稿，核对后重新选择。");
  }
  const args = assignmentRequest({ target, enabled, items: [item] });
  if (args.expectedIdentities?.[itemId]?.id !== itemId)
    return failure("无法核对资源身份。请刷新后再核对。");
  try {
    return (await ports.changeSnapshots.verifyAssignment(kind, args)) === true
      ? null
      : failure("目标配置存在冲突，未改写。请检查后重新核对。");
  } catch {
    return failure("无法核对目标配置，未改写。请检查后重新核对。");
  }
}

type MatrixKindFor<TTargetId extends "mcp.bulk" | "skill.bulk"> = [
  TTargetId,
] extends ["mcp.bulk"]
  ? "MCP"
  : "Skills";

type MatrixCell<TTarget extends McpAuditTargetId = SkillTargetId> = {
  readonly target: TTarget;
  readonly change: Pick<ResourceMatrixChange, "itemId" | "enabled">;
};

/** Only the final acknowledgement can settle a recorded write. Recovery
 * already owns its undo notification. A receipt can use a different order. */
export async function settleMatrix<TTargetId extends "mcp.bulk" | "skill.bulk">(
  recovery: AssignmentRecovery<MatrixKindFor<TTargetId>>,
  targetId: TTargetId,
  operationId: string,
  cells: readonly MatrixCell<
    BulkAssignmentTargetForKind<MatrixKindFor<TTargetId>>
  >[],
  response: BatchToggleAssignmentResult | undefined,
  received: boolean,
  mismatch: boolean,
) {
  let recovering = !received || mismatch;
  let record: PendingAssignment | null = null;
  if (recovering) {
    const reviewed = await recovery.recoverMatrix(
      operationId,
      response?.snapshotId ?? null,
      cells,
      received,
    );
    if (reviewed === "pending_verification") return reviewed;
    record = reviewed;
    // An empty recovery inbox does not establish a commit. For a returned
    // MCP operation still ask for its exact acknowledgement, never resubmit.
    if (!record && received && targetId === "mcp.bulk") recovering = false;
  }
  if (!recovering) {
    const expected: PendingAssignment = {
      operationId,
      targetId,
      state: "pending_verification",
      preconfigureOnly: false,
      changedIndices: [],
      missingCount: 0,
      snapshotId: null,
      operations: cells.map(({ change, target }) => ({
        id: change.itemId,
        target,
        enabled: change.enabled,
      })),
    };
    const ack = response?.changedIndices
      ? await recovery.ack(operationId, expected, { trackOnFailure: true })
      : await recovery.ack(operationId);
    if (!ack.ok) return "pending_verification" as const;
    record = ack.record;
    if (record && !isConsistentPendingAssignment(expected, record))
      return "conflict" as const;
  }
  if (!record) {
    // MCP and its browser preview both record each accepted matrix command.
    return targetId === "mcp.bulk" || response?.changedIndices
      ? ("conflict" as const)
      : null;
  }
  if (record.state !== "confirmed" && record.state !== "unchanged")
    return "conflict" as const;
  if (
    response &&
    (targetId === "mcp.bulk" || response.changedIndices) &&
    record.snapshotId !== response.snapshotId
  )
    return "conflict" as const;
  const changed = new Set<number>();
  for (const index of record.changedIndices) {
    const op = record.operations[index];
    const requested = cells.findIndex(
      ({ target, change }) =>
        op.target === target &&
        op.id === change.itemId &&
        op.enabled === change.enabled,
    );
    if (requested < 0) return "conflict" as const;
    changed.add(requested);
  }
  if (
    response?.changedIndices &&
    (response.changedIndices.length !== changed.size ||
      response.changedIndices.some((i) => !changed.has(i)))
  )
    return "conflict" as const;
  return { changed, recovering, snapshotId: record.snapshotId };
}
