import type { BulkAssignmentItem } from "./bulk-assignment";

export interface ResolvedBulkAssignmentItems {
  /** One representative entry per unique ID in first-seen order (including conflicted IDs). */
  readonly items: readonly BulkAssignmentItem[];
  /** Lookup for unambiguous IDs only; IDs with conflicting duplicate definitions are excluded. */
  readonly unambiguousById: ReadonlyMap<string, BulkAssignmentItem>;
  /** IDs that appeared more than once with differing identity, version, read-only, or app fields. */
  readonly conflictedIds: ReadonlySet<string>;
}

export interface BulkAssignmentSelectionSignature {
  readonly identity: string;
  readonly readbackIdentity?: string;
  readonly version?: string;
}

export function sameStringSet(
  a?: readonly string[],
  b?: readonly string[],
): boolean {
  if (a === b) return true;
  const setA = new Set(a ?? []);
  const setB = new Set(b ?? []);
  if (setA.size !== setB.size) return false;
  for (const item of setA) {
    if (!setB.has(item)) return false;
  }
  return true;
}

export function sameAssignmentApps(
  a?: Record<string, boolean | undefined>,
  b?: Record<string, boolean | undefined>,
): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  const keysA = Object.keys(a).filter((key) => a[key] !== undefined);
  const keysB = Object.keys(b).filter((key) => b[key] !== undefined);
  if (keysA.length !== keysB.length) return false;
  for (const key of keysA) {
    if (
      !Object.prototype.hasOwnProperty.call(b, key) ||
      typeof a[key] !== "boolean" ||
      a[key] !== b[key]
    ) {
      return false;
    }
  }
  return true;
}

/**
 * Exact structural equality for merging duplicate IDs.
 * Duplicates are merged only when every identity, version, read-only, display, and app flag matches.
 */
export function sameBulkAssignmentItem(
  a: BulkAssignmentItem,
  b: BulkAssignmentItem,
): boolean {
  if (a === b) return true;
  return (
    a.id === b.id &&
    a.name === b.name &&
    a.identity === b.identity &&
    a.readbackIdentity === b.readbackIdentity &&
    Boolean(a.allowAdoption) === Boolean(b.allowAdoption) &&
    Boolean(a.readOnly) === Boolean(b.readOnly) &&
    sameStringSet(a.readOnlyTargets, b.readOnlyTargets) &&
    sameStringSet(a.preconfiguredTargets, b.preconfiguredTargets) &&
    sameAssignmentApps(a.apps, b.apps) &&
    a.version === b.version &&
    a.sourceLabel === b.sourceLabel &&
    a.resourceTypeLabel === b.resourceTypeLabel
  );
}

/**
 * Resolves a list of bulk assignment items without blindly picking the first duplicate ID.
 * Identical duplicates merge into one entry; differing duplicates collapse into one row in `items`
 * and are excluded from `unambiguousById` while recorded in `conflictedIds`.
 */
export function resolveBulkAssignmentItems(
  items: readonly BulkAssignmentItem[],
): ResolvedBulkAssignmentItems {
  const firstById = new Map<string, BulkAssignmentItem>();
  const orderedIds: string[] = [];
  const conflictedIds = new Set<string>();

  for (const item of items) {
    const existing = firstById.get(item.id);
    if (!existing) {
      firstById.set(item.id, item);
      orderedIds.push(item.id);
      continue;
    }
    if (conflictedIds.has(item.id)) {
      continue;
    }
    if (!sameBulkAssignmentItem(existing, item)) {
      conflictedIds.add(item.id);
    }
  }

  const orderedItems: BulkAssignmentItem[] = [];
  const unambiguousById = new Map<string, BulkAssignmentItem>();
  for (const id of orderedIds) {
    const item = firstById.get(id);
    if (!item) continue;
    orderedItems.push(item);
    if (!conflictedIds.has(id)) {
      unambiguousById.set(id, item);
    }
  }

  return {
    items: orderedItems,
    unambiguousById,
    conflictedIds,
  };
}

export function createBulkAssignmentSelectionSignature(
  item: BulkAssignmentItem,
): BulkAssignmentSelectionSignature {
  return {
    identity: item.identity,
    ...(item.readbackIdentity !== undefined
      ? { readbackIdentity: item.readbackIdentity }
      : {}),
    ...(item.version !== undefined ? { version: item.version } : {}),
  };
}

export function hasBulkAssignmentItemPreviewDrift(
  planned: BulkAssignmentItem,
  resolved: ResolvedBulkAssignmentItems,
): boolean {
  if (resolved.conflictedIds.has(planned.id)) {
    return true;
  }
  const live = resolved.unambiguousById.get(planned.id);
  if (!live) {
    return true;
  }
  return (
    live.identity !== planned.identity ||
    live.readbackIdentity !== planned.readbackIdentity ||
    Boolean(live.allowAdoption) !== Boolean(planned.allowAdoption) ||
    live.version !== planned.version ||
    Boolean(live.readOnly) !== Boolean(planned.readOnly) ||
    !sameStringSet(live.readOnlyTargets, planned.readOnlyTargets)
  );
}

export function hasBulkAssignmentPlanPreviewDrift(
  planItems: readonly BulkAssignmentItem[],
  resolved: ResolvedBulkAssignmentItems,
): boolean {
  return planItems.some((item) =>
    hasBulkAssignmentItemPreviewDrift(item, resolved),
  );
}

export function pruneStaleBulkAssignmentSelection(
  selected: ReadonlyMap<string, BulkAssignmentSelectionSignature>,
  resolved: ResolvedBulkAssignmentItems,
  lockedIds?: ReadonlySet<string>,
): ReadonlyMap<string, BulkAssignmentSelectionSignature> {
  if (selected.size === 0) return selected;
  let changed = false;
  const next = new Map<string, BulkAssignmentSelectionSignature>();
  for (const [id, signature] of selected.entries()) {
    if (lockedIds?.has(id) || resolved.conflictedIds.has(id)) {
      changed = true;
      continue;
    }
    const live = resolved.unambiguousById.get(id);
    if (
      !live ||
      live.identity !== signature.identity ||
      live.readbackIdentity !== signature.readbackIdentity ||
      live.version !== signature.version
    ) {
      changed = true;
      continue;
    }
    next.set(id, signature);
  }
  return changed ? next : selected;
}

export function countHiddenSelectedItems(
  chosen: readonly BulkAssignmentItem[],
  visible: readonly BulkAssignmentItem[],
): number {
  if (chosen.length === 0) return 0;
  const visibleIds = new Set(visible.map((item) => item.id));
  let hidden = 0;
  for (const item of chosen) {
    if (!visibleIds.has(item.id)) {
      hidden += 1;
    }
  }
  return hidden;
}
