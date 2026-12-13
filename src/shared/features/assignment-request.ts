import type {
  BatchAssignmentMutationArgs,
  BulkAssignmentPlan,
  McpAuditTargetId,
} from "./bulk-assignment";
import type { SkillTargetId } from "./directory";

/** One projection for native read-only verification and writes of rechecked rows. */
export function assignmentRequest<
  TTarget extends McpAuditTargetId = SkillTargetId,
>(plan: BulkAssignmentPlan<TTarget>): BatchAssignmentMutationArgs<TTarget> {
  const expectedIdentities: Record<
    string,
    Record<string, unknown>
  > = Object.create(null);
  const expectedVersions: Record<string, string> = Object.create(null);
  for (const item of plan.items) {
    if (item.version !== undefined) expectedVersions[item.id] = item.version;
    if (!item.identity) continue;
    try {
      const parsed: unknown = JSON.parse(item.identity);
      if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
        expectedIdentities[item.id] = parsed as Record<string, unknown>;
      }
    } catch {
      // Legacy opaque identities can only be checked by the client on readback.
    }
  }
  return {
    ids: plan.items.map((item) => item.id),
    target: plan.target,
    enabled: plan.enabled,
    ...(Object.keys(expectedIdentities).length ? { expectedIdentities } : {}),
    ...(Object.keys(expectedVersions).length ? { expectedVersions } : {}),
    ...(plan.operationId ? { operationId: plan.operationId } : {}),
    ...(plan.preconfigureOnly ? { preconfigureOnly: true } : {}),
  };
}
