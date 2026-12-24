import {
  WORKBENCH_MEMORY_DIRECT_AGENT_ID,
  type Item as WorkbenchMemoryItem,
  type WorkbenchMemorySnapshot,
} from "../../../shared/features/workbench-memory";
import {
  WORKBENCH_METHODS_MAX_CONTEXT_BINDINGS,
  isNonNilLowercaseUuid,
  type WorkbenchMethodContextBinding,
} from "../../../shared/features/workbench-methods";

export function isEligibleBindContextItem(
  item: WorkbenchMemoryItem,
  nowMs: number = Date.now(),
): boolean {
  if (
    !isNonNilLowercaseUuid(item.id) ||
    !Number.isSafeInteger(item.version) ||
    item.version < 1 ||
    item.confidence !== "user_confirmed" ||
    item.proposal !== undefined ||
    (item.scope !== "project" && item.scope !== "personal") ||
    item.paused ||
    item.expired
  ) {
    return false;
  }
  if (item.expiresAtMs !== null && item.expiresAtMs <= nowMs) {
    return false;
  }
  return item.allowedAgents.includes(WORKBENCH_MEMORY_DIRECT_AGENT_ID);
}

export function filterEligibleContextItems(
  snapshot: WorkbenchMemorySnapshot,
  nowMs: number = Date.now(),
): {
  readonly eligibleItems: WorkbenchMemoryItem[];
  readonly filteredOutCount: number;
} {
  const seenIds = new Set<string>();
  const eligibleItems: WorkbenchMemoryItem[] = [];
  let filteredOutCount = snapshot.captures.length;

  for (const item of snapshot.items) {
    if (!isEligibleBindContextItem(item, nowMs) || seenIds.has(item.id)) {
      filteredOutCount += 1;
      continue;
    }
    seenIds.add(item.id);
    eligibleItems.push(item);
  }

  return { eligibleItems, filteredOutCount };
}

export function excerptContextItemText(text: string, maxChars = 120): string {
  const compact = text.trim().replace(/\s+/g, " ");
  const chars = Array.from(compact);
  if (chars.length <= maxChars) {
    return compact;
  }
  return `${chars.slice(0, maxChars).join("")}…`;
}

export type BuildBindContextOutcome =
  | { readonly ok: true; readonly bindings: WorkbenchMethodContextBinding[] }
  | {
      readonly ok: false;
      readonly reason: "empty" | "too_many" | "expired" | "invalid";
    };

export function buildBindContextBindings(
  eligibleItems: readonly WorkbenchMemoryItem[],
  selectedIds: readonly string[],
  nowMs: number = Date.now(),
): BuildBindContextOutcome {
  if (selectedIds.length === 0) {
    return { ok: false, reason: "empty" };
  }
  if (selectedIds.length > WORKBENCH_METHODS_MAX_CONTEXT_BINDINGS) {
    return { ok: false, reason: "too_many" };
  }

  const byId = new Map<string, WorkbenchMemoryItem>(
    eligibleItems.map((item) => [item.id, item]),
  );
  const seen = new Set<string>();
  const bindings: WorkbenchMethodContextBinding[] = [];

  for (const id of selectedIds) {
    if (!isNonNilLowercaseUuid(id) || seen.has(id)) {
      return { ok: false, reason: "invalid" };
    }
    const item = byId.get(id);
    if (!item) {
      return { ok: false, reason: "invalid" };
    }
    if (
      item.expired ||
      (item.expiresAtMs !== null && item.expiresAtMs <= nowMs)
    ) {
      return { ok: false, reason: "expired" };
    }
    if (!isEligibleBindContextItem(item, nowMs)) {
      return { ok: false, reason: "invalid" };
    }
    seen.add(id);
    bindings.push({ id: item.id, version: item.version });
  }

  return { ok: true, bindings };
}
