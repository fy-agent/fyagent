import { mcpMatrixIdentity } from "../../shared/features/assignment-items";
import { assignmentRequest } from "../../shared/features/assignment-request";
import type { BulkAssignmentItem } from "../../shared/features/bulk-assignment";
import {
  isChangeSnapshotId,
  type BatchToggleAssignmentResult,
} from "../../shared/features/change-snapshots";
import type {
  ResourceMatrixChange,
  ResourceMatrixFailedChange,
} from "../../shared/features/controls/ResourceAssignmentMatrix";
import {
  MCP_EXTENDED_TARGET_IDS,
  type McpAuditTargetId,
  type McpExtendedTargetId,
  type SkillTargetId,
} from "../../shared/features/directory";
import type { FeaturePorts } from "../../shared/features/ports";
import type { McpServer } from "../../shared/features/types";

export interface MatrixPendingOp {
  readonly change: ResourceMatrixChange;
  readonly target: McpAuditTargetId;
  readonly currentIdentity: string;
}

export interface InspectedMatrixOp<
  T extends MatrixPendingOp = MatrixPendingOp,
> {
  readonly op: T;
  readonly change: ResourceMatrixChange;
  readonly target: McpAuditTargetId;
  readonly observed: McpServer | undefined;
  readonly identityValid: boolean;
  readonly untouchedValid: boolean;
  readonly flagMatches: boolean;
}

export function isMcpExtendedTargetId(id: string): id is McpExtendedTargetId {
  return (MCP_EXTENDED_TARGET_IDS as readonly string[]).includes(id);
}

/**
 * Verifies that every assignment key NOT included in `submittedTargets` kept
 * its pre-write binding state. Normalizing an omitted false compatibility key
 * (`undefined -> false`) is allowed, whereas dropping an existing binding or
 * explicit boolean flag, or introducing an unauthorized `true` flag, is drift.
 */
export function untouchedBindingsPreserved(
  preApps: Readonly<Record<string, boolean | undefined>> | undefined,
  observedApps: Readonly<Record<string, boolean | undefined>> | undefined,
  submittedTargets: ReadonlySet<string>,
): boolean {
  if (!preApps || !observedApps) return false;
  const keys = new Set([...Object.keys(preApps), ...Object.keys(observedApps)]);
  for (const key of keys) {
    if (submittedTargets.has(key)) continue;
    const before = preApps[key];
    const after = observedApps[key];
    if (before === after) continue;
    if (before === undefined && after === false) continue;
    return false;
  }
  return true;
}

export function inspectMatrixReadback<T extends MatrixPendingOp>(
  pendingOps: readonly T[],
  preWriteServers: Readonly<Record<string, McpServer>>,
  postWriteServers: Readonly<Record<string, McpServer>>,
  readbackOk: boolean,
): {
  readonly inspected: readonly InspectedMatrixOp<T>[];
  readonly hasUntouchedDrift: boolean;
  readonly hasMismatch: boolean;
} {
  const submittedTargetsByItem = new Map<string, Set<string>>();
  for (const op of pendingOps) {
    const set = submittedTargetsByItem.get(op.change.itemId) ?? new Set();
    set.add(op.target);
    submittedTargetsByItem.set(op.change.itemId, set);
  }

  const inspected: InspectedMatrixOp<T>[] = pendingOps.map((op) => {
    const { change, target, currentIdentity } = op;
    const observed = readbackOk ? postWriteServers[change.itemId] : undefined;
    const identityValid =
      observed !== undefined && mcpMatrixIdentity(observed) === currentIdentity;
    // Strict boolean check: `undefined` must never satisfy `enabled === false`.
    const flagMatches =
      observed !== undefined && observed.apps[target] === change.enabled;
    const untouchedValid =
      observed !== undefined &&
      untouchedBindingsPreserved(
        preWriteServers[change.itemId]?.apps,
        observed.apps,
        submittedTargetsByItem.get(change.itemId) ?? new Set(),
      );
    return {
      op,
      change,
      target,
      observed,
      identityValid,
      untouchedValid,
      flagMatches,
    };
  });

  const hasUntouchedDrift =
    readbackOk &&
    inspected.some(
      ({ observed, untouchedValid }) =>
        observed !== undefined && !untouchedValid,
    );
  const hasMismatch = inspected.some(
    ({ identityValid, untouchedValid, flagMatches }) =>
      !identityValid || !untouchedValid || !flagMatches,
  );

  return { inspected, hasUntouchedDrift, hasMismatch };
}

export function hasMatrixCommitEvidence(
  response: BatchToggleAssignmentResult | undefined,
): boolean {
  return isChangeSnapshotId(response?.snapshotId);
}

/**
 * Adapts 9-target MCP audit cells for `settleMatrix` while `matrixVerification.ts`
 * still types `MatrixCell.target` as `SkillTargetId` on the parallel branch.
 */
export function toSettleMatrixCells<
  T extends {
    readonly target: McpAuditTargetId;
    readonly change: Pick<ResourceMatrixChange, "itemId" | "enabled">;
  },
>(
  ops: readonly T[],
): ReadonlyArray<{
  readonly target: SkillTargetId;
  readonly change: Pick<ResourceMatrixChange, "itemId" | "enabled">;
}> {
  return ops.map(({ target, change }) => ({
    target: target as SkillTargetId,
    change,
  }));
}

export async function verifyExtendedMatrixValue(
  ports: FeaturePorts,
  target: McpExtendedTargetId,
  change: ResourceMatrixChange,
  item: BulkAssignmentItem,
): Promise<ResourceMatrixFailedChange | null> {
  const { itemId, itemName, targetLabel, enabled } = change;
  const failure = (reason: string): ResourceMatrixFailedChange => ({
    itemId,
    itemName,
    targetId: target,
    targetLabel,
    reason,
    verifyOnly: true,
  });
  if (item.id !== itemId) {
    return failure("分配状态已变化。请移除这项草稿，核对后重新选择。");
  }
  const observedFlag = Object.prototype.hasOwnProperty.call(item.apps, target)
    ? item.apps[target]
    : undefined;
  if (typeof observedFlag !== "boolean") {
    return failure("缺少目标分配状态，未能确认结果。请刷新后再核对。");
  }
  if (observedFlag !== enabled) {
    return failure("分配状态已变化。请移除这项草稿，核对后重新选择。");
  }
  const args = assignmentRequest({
    target: target as unknown as SkillTargetId,
    enabled,
    items: [item],
  });
  if (args.expectedIdentities?.[itemId]?.id !== itemId) {
    return failure("无法核对资源身份。请刷新后再核对。");
  }
  try {
    return (await ports.changeSnapshots.verifyAssignment("mcp.bulk", args)) ===
      true
      ? null
      : failure("目标配置存在冲突，未改写。请检查后重新核对。");
  } catch {
    return failure("无法核对目标配置，未改写。请检查后重新核对。");
  }
}

export function describeMatrixCellFailure({
  change,
  writeErrorMessage,
  readbackOk,
  observed,
  identityValid,
  untouchedValid,
  flagMatches,
  hasCommitEvidence,
}: {
  readonly change: ResourceMatrixChange;
  readonly writeErrorMessage: string | null;
  readonly readbackOk: boolean;
  readonly observed: McpServer | undefined;
  readonly identityValid: boolean;
  readonly untouchedValid: boolean;
  readonly flagMatches: boolean;
  readonly hasCommitEvidence: boolean;
}): ResourceMatrixFailedChange {
  const driftedAfterWrite =
    writeErrorMessage === null &&
    readbackOk &&
    observed !== undefined &&
    (!identityValid || !untouchedValid);
  const missingFlag =
    writeErrorMessage === null &&
    readbackOk &&
    observed !== undefined &&
    identityValid &&
    untouchedValid &&
    !flagMatches &&
    typeof observed.apps[change.targetId] !== "boolean";
  const reason =
    writeErrorMessage !== null
      ? writeErrorMessage || "写入失败，请刷新状态后重试"
      : !readbackOk
        ? "写入后读取最新状态失败，请刷新确认"
        : !identityValid && observed !== undefined
          ? "写入后资源配置发生变化，请刷新核对"
          : !untouchedValid && observed !== undefined
            ? "分配后未触碰的已有绑定发生变化，未确认完成，请核对最新状态"
            : missingFlag
              ? "写入后读回缺少目标分配状态，未能确认结果，请刷新核对"
              : !flagMatches
                ? "分配状态未生效，请刷新后重试"
                : !hasCommitEvidence
                  ? "缺少有效提交回执，未能确认分配结果，请刷新核对"
                  : "分配状态未生效，请刷新后重试";

  return {
    itemId: change.itemId,
    itemName: change.itemName,
    targetId: change.targetId,
    targetLabel: change.targetLabel,
    reason,
    ...(driftedAfterWrite ? { drifted: true } : {}),
  };
}
