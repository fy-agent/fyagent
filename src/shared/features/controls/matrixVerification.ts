import { assignmentRequest } from "../assignment-request";
import type { BulkAssignmentItem } from "../bulk-assignment";
import type { SkillTargetId } from "../directory";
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
  if (item.id !== itemId || Boolean(item.apps[target]) !== enabled)
    return failure("分配状态已变化。请移除这项草稿，核对后重新选择。");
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
