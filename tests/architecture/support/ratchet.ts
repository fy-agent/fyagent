export interface RatchetEntry {
  readonly key: string;
  readonly count: number;
  readonly category?: string;
  readonly reason: string;
  readonly trackingIssue?: string;
}

export interface RatchetAuditResult {
  readonly observedTotal: number;
  readonly unratcheted: string[];
  readonly exceeded: string[];
  readonly stale: string[];
  readonly violations: string[];
}

/**
 * Bidirectional exact count-bearing ratchet checker:
 * - Rejects any newly observed key not present in the ratchet.
 * - Rejects any key whose observed occurrence count exceeds its allowed count.
 * - Rejects any stale or shrinkable ratchet entry whose observed count dropped
 *   below its allowed count (forcing technical debt ratchets to tighten).
 */
export function auditExactCountRatchet(
  observedCounts: ReadonlyMap<string, number>,
  ratchetEntries: readonly RatchetEntry[],
  label: string,
): RatchetAuditResult {
  const byKey = new Map<string, RatchetEntry>();
  const duplicateKeys: string[] = [];

  for (const entry of ratchetEntries) {
    if (byKey.has(entry.key)) {
      duplicateKeys.push(entry.key);
    }
    byKey.set(entry.key, entry);
  }

  if (duplicateKeys.length > 0) {
    throw new Error(
      `Duplicate ratchet key(s) in ${label}: ${duplicateKeys.sort().join(", ")}`,
    );
  }

  const unratcheted: string[] = [];
  const exceeded: string[] = [];
  const stale: string[] = [];
  let observedTotal = 0;

  for (const [key, observedCount] of [...observedCounts.entries()].sort(
    ([a], [b]) => a.localeCompare(b),
  )) {
    observedTotal += observedCount;
    const allowed = byKey.get(key);
    if (!allowed) {
      unratcheted.push(
        `${label}: unratcheted violation "${key}" (observed ${observedCount})`,
      );
      continue;
    }
    if (observedCount > allowed.count) {
      exceeded.push(
        `${label}: "${key}" grew from ratcheted ${allowed.count} to ${observedCount}`,
      );
    }
  }

  for (const entry of [...ratchetEntries].sort((a, b) =>
    a.key.localeCompare(b.key),
  )) {
    const observedCount = observedCounts.get(entry.key) ?? 0;
    if (observedCount < entry.count) {
      stale.push(
        `${label}: stale ratchet entry "${entry.key}" expects ${entry.count}, observed ${observedCount} — tighten or remove this entry`,
      );
    }
  }

  return {
    observedTotal,
    unratcheted,
    exceeded,
    stale,
    violations: [...unratcheted, ...exceeded, ...stale],
  };
}

export function countOccurrences(keys: Iterable<string>): Map<string, number> {
  const counts = new Map<string, number>();
  for (const key of keys) {
    counts.set(key, (counts.get(key) ?? 0) + 1);
  }
  return counts;
}
