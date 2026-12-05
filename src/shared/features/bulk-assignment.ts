import type { SkillTargetId } from "./directory";

export interface BulkAssignmentItem {
  id: string;
  name: string;
  identity: string;
  /** First assignment may adopt an observed Skill into SSOT. */
  allowAdoption?: boolean;
  readbackIdentity?: string;
  apps: Record<string, boolean | undefined>;
  readOnly?: boolean;
  readOnlyTargets?: readonly string[];
}

export interface BulkAssignmentPlan {
  target: SkillTargetId;
  enabled: boolean;
  items: BulkAssignmentItem[];
}

export interface BulkAssignmentResult {
  id: string;
  name: string;
  status: "confirmed" | "failed" | "drift" | "read_only";
}

function sameSets(a?: readonly string[], b?: readonly string[]): boolean {
  if (a === b) return true;
  const setA = new Set(a ?? []);
  const setB = new Set(b ?? []);
  if (setA.size !== setB.size) return false;
  for (const item of setA) {
    if (!setB.has(item)) return false;
  }
  return true;
}

function sameApps(
  a?: Record<string, boolean | undefined>,
  b?: Record<string, boolean | undefined>,
): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  const keysA = Object.keys(a).filter((key) => a[key] !== undefined);
  const keysB = Object.keys(b).filter((key) => b[key] !== undefined);
  if (keysA.length !== keysB.length) return false;
  for (const key of keysA) {
    if (a[key] !== b[key]) return false;
  }
  return true;
}

function unchanged(before: BulkAssignmentItem, current: BulkAssignmentItem) {
  return (
    before.identity === current.identity &&
    before.readOnly === current.readOnly &&
    sameSets(before.readOnlyTargets, current.readOnlyTargets) &&
    sameApps(before.apps, current.apps)
  );
}

/** Uses existing domain ports; a command acknowledgement is not readback. */
export async function executeBulkAssignment(
  plan: BulkAssignmentPlan,
  read: () => Promise<BulkAssignmentItem[]>,
  mutate: (
    id: string,
    target: SkillTargetId,
    enabled: boolean,
  ) => Promise<boolean | void>,
  onResult?: (result: BulkAssignmentResult) => void,
): Promise<BulkAssignmentResult[]> {
  const results: BulkAssignmentResult[] = [];
  // Fail the whole preview before writing if any selected observation drifted.
  const fresh = await read();
  const drifted = plan.items.some((item) => {
    const current = fresh.find((entry) => entry.id === item.id);
    return !current || !unchanged(item, current);
  });
  for (const item of plan.items) {
    let status: BulkAssignmentResult["status"] = "failed";
    try {
      const current = drifted
        ? undefined
        : (await read()).find((entry) => entry.id === item.id);
      if (drifted || !current || !unchanged(item, current)) status = "drift";
      else if (current.readOnlyTargets?.includes(plan.target))
        status = "read_only";
      else if (current.apps[plan.target] === plan.enabled) status = "confirmed";
      else {
        const accepted = await mutate(item.id, plan.target, plan.enabled);
        const observed = (await read()).find((entry) => entry.id === item.id);
        if (
          accepted !== false &&
          observed &&
          (observed.identity === current.identity ||
            (current.allowAdoption &&
              current.readbackIdentity !== undefined &&
              observed.readbackIdentity === current.readbackIdentity)) &&
          sameApps(observed.apps, {
            ...current.apps,
            [plan.target]: plan.enabled,
          })
        )
          status = "confirmed";
      }
    } catch {
      // A partial durable write is still a failure; never fabricate rollback.
    }
    const result = { id: item.id, name: item.name, status };
    results.push(result);
    onResult?.(result);
  }
  return results;
}

export interface BatchAssignmentOutcome {
  results: BulkAssignmentResult[];
  snapshotId: string | null;
  changedCount: number;
}

/** Applies eligible bulk assignment items in one native snapshot transaction and verifies readback. */
export async function executeBatchAssignmentWithSnapshot(
  plan: BulkAssignmentPlan,
  read: () => Promise<BulkAssignmentItem[]>,
  mutateBatch: (args: {
    ids: string[];
    target: SkillTargetId;
    enabled: boolean;
    expectedIdentities?: Record<string, Record<string, unknown>>;
  }) => Promise<{ snapshotId: string | null }>,
  onResult?: (result: BulkAssignmentResult) => void,
): Promise<BatchAssignmentOutcome> {
  const fresh = await read();
  const drifted = plan.items.some((item) => {
    const current = fresh.find((entry) => entry.id === item.id);
    return !current || !unchanged(item, current);
  });

  if (drifted) {
    const results: BulkAssignmentResult[] = plan.items.map((item) => ({
      id: item.id,
      name: item.name,
      status: "drift",
    }));
    for (const result of results) onResult?.(result);
    return { results, snapshotId: null, changedCount: 0 };
  }

  const preStatuses = new Map<string, BulkAssignmentResult["status"]>();
  const currentById = new Map<string, BulkAssignmentItem>();
  const toMutate: BulkAssignmentItem[] = [];

  for (const item of plan.items) {
    const current = fresh.find((entry) => entry.id === item.id);
    if (!current) {
      preStatuses.set(item.id, "drift");
    } else if (current.readOnlyTargets?.includes(plan.target)) {
      preStatuses.set(item.id, "read_only");
    } else if (current.apps[plan.target] === plan.enabled) {
      preStatuses.set(item.id, "confirmed");
    } else {
      currentById.set(item.id, current);
      toMutate.push(item);
    }
  }

  let snapshotId: string | null = null;
  let observedAfter: BulkAssignmentItem[] | null = null;

  if (toMutate.length > 0) {
    try {
      const expectedIdentities: Record<string, Record<string, unknown>> = {};
      for (const item of toMutate) {
        const current = currentById.get(item.id);
        if (!current?.identity) continue;
        try {
          const parsed = JSON.parse(current.identity);
          if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
            expectedIdentities[item.id] = parsed as Record<string, unknown>;
          }
        } catch {
          // Non-JSON identity strings remain validated on client readback.
        }
      }
      const response = await mutateBatch({
        ids: toMutate.map((item) => item.id),
        target: plan.target,
        enabled: plan.enabled,
        ...(Object.keys(expectedIdentities).length > 0
          ? { expectedIdentities }
          : {}),
      });
      snapshotId = response.snapshotId ?? null;
      observedAfter = await read();
    } catch {
      observedAfter = null;
    }
  }

  const results: BulkAssignmentResult[] = [];
  let changedCount = 0;
  for (const item of plan.items) {
    const preStatus = preStatuses.get(item.id);
    let status: BulkAssignmentResult["status"];
    if (preStatus) {
      status = preStatus;
    } else {
      const current = currentById.get(item.id);
      const observed = observedAfter?.find((entry) => entry.id === item.id);
      if (
        current &&
        observed &&
        (observed.identity === current.identity ||
          (current.allowAdoption &&
            current.readbackIdentity !== undefined &&
            observed.readbackIdentity === current.readbackIdentity)) &&
        sameApps(observed.apps, {
          ...current.apps,
          [plan.target]: plan.enabled,
        })
      ) {
        status = "confirmed";
        changedCount += 1;
      } else {
        status = "failed";
      }
    }
    const result: BulkAssignmentResult = {
      id: item.id,
      name: item.name,
      status,
    };
    results.push(result);
    onResult?.(result);
  }

  return { results, snapshotId, changedCount };
}
