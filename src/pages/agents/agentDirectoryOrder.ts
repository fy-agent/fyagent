import {
  AGENT_CATALOG_IDS,
  AGENT_DISPLAY_ORDER,
  agentDirectoryPriority,
  isOfficialOnlyAgent,
  type AgentCatalogId,
} from "../../shared/features/directory";

import {
  isAgentExistenceProven,
  type AgentDirectoryScanView,
} from "./agentDirectoryScanProjection";

export type AgentDirectoryGroupId = "installed" | "installable" | "pending";

export const AGENT_DIRECTORY_GROUPS: ReadonlyArray<{
  id: AgentDirectoryGroupId;
  label: string;
}> = [
  { id: "installed", label: "已安装" },
  { id: "installable", label: "可安装" },
  { id: "pending", label: "待确认" },
];

export type AgentDirectoryOrderBucket =
  | "installed_domestic"
  | "installed_other"
  | "official_only_installed"
  | "not_installed"
  | "official_only_other"
  | "unresolved"
  | "official_only_unresolved";

const BUCKET_RANK: Record<AgentDirectoryOrderBucket, number> = {
  installed_domestic: 0,
  installed_other: 1,
  official_only_installed: 2,
  not_installed: 3,
  official_only_other: 4,
  unresolved: 5,
  official_only_unresolved: 6,
};

export type CommittedAgentDirectoryLayout = {
  orderIds: AgentCatalogId[];
  groupById: Record<AgentCatalogId, AgentDirectoryGroupId>;
};

export type AgentDirectoryGroupSection<T extends { id: AgentCatalogId }> = {
  id: AgentDirectoryGroupId;
  label: string;
  entries: T[];
};

function canonicalIndex(agentId: AgentCatalogId): number {
  const index = AGENT_DISPLAY_ORDER.indexOf(agentId);
  return index === -1 ? AGENT_DISPLAY_ORDER.length : index;
}

export function classifyAgentDirectoryGroup(
  agentId: AgentCatalogId,
  scan: AgentDirectoryScanView,
): AgentDirectoryGroupId {
  if (scan.currentFailureIds.includes(agentId)) {
    return "pending";
  }

  const installState = scan.results[agentId]?.installState;
  if (isAgentExistenceProven(installState)) {
    return "installed";
  }
  if (installState === "not_installed") {
    return "installable";
  }
  return "pending";
}

export function classifyAgentDirectoryOrderBucket(
  agentId: AgentCatalogId,
  scan: AgentDirectoryScanView,
): AgentDirectoryOrderBucket {
  const group = classifyAgentDirectoryGroup(agentId, scan);
  if (isOfficialOnlyAgent(agentId)) {
    if (group === "installed") return "official_only_installed";
    if (group === "installable") return "official_only_other";
    return "official_only_unresolved";
  }

  if (group === "installed") {
    return agentDirectoryPriority(agentId) === "domestic"
      ? "installed_domestic"
      : "installed_other";
  }
  if (group === "installable") {
    return "not_installed";
  }
  return "unresolved";
}

export function orderAgentDirectoryEntries<T extends { id: AgentCatalogId }>(
  entries: readonly T[],
  scan: AgentDirectoryScanView,
): T[] {
  return [...entries].sort((left, right) => {
    const bucketDelta =
      BUCKET_RANK[classifyAgentDirectoryOrderBucket(left.id, scan)] -
      BUCKET_RANK[classifyAgentDirectoryOrderBucket(right.id, scan)];
    if (bucketDelta !== 0) return bucketDelta;
    return canonicalIndex(left.id) - canonicalIndex(right.id);
  });
}

export function committedAgentDirectoryOrderIds(
  scan: AgentDirectoryScanView,
): AgentCatalogId[] {
  return orderAgentDirectoryEntries(
    AGENT_CATALOG_IDS.map((id) => ({ id })),
    scan,
  ).map((entry) => entry.id);
}

export function initialCommittedAgentDirectoryLayout(): CommittedAgentDirectoryLayout {
  const groupById = {} as Record<AgentCatalogId, AgentDirectoryGroupId>;
  for (const id of AGENT_DISPLAY_ORDER) {
    groupById[id] = "pending";
  }
  return {
    orderIds: [...AGENT_DISPLAY_ORDER],
    groupById,
  };
}

export function buildCommittedAgentDirectoryLayout(
  scan: AgentDirectoryScanView,
): CommittedAgentDirectoryLayout {
  const orderIds = committedAgentDirectoryOrderIds(scan);
  const groupById = {} as Record<AgentCatalogId, AgentDirectoryGroupId>;
  for (const id of AGENT_CATALOG_IDS) {
    groupById[id] = classifyAgentDirectoryGroup(id, scan);
  }
  return { orderIds, groupById };
}

export function nextCommittedAgentDirectoryOrderIds(
  scan: AgentDirectoryScanView,
  previousCommittedIds: readonly AgentCatalogId[] | null | undefined,
  allowReorder = false,
): AgentCatalogId[] | null {
  if (scan.status !== "complete" || !allowReorder) {
    return previousCommittedIds ? [...previousCommittedIds] : null;
  }
  return committedAgentDirectoryOrderIds(scan);
}

export function applyCommittedAgentDirectoryOrder<
  T extends { id: AgentCatalogId },
>(
  entries: readonly T[],
  committedOrderIds: readonly AgentCatalogId[] | null | undefined,
): T[] {
  if (!committedOrderIds || committedOrderIds.length === 0) {
    return [...entries].sort(
      (left, right) => canonicalIndex(left.id) - canonicalIndex(right.id),
    );
  }

  const remaining = new Map(entries.map((entry) => [entry.id, entry]));
  const ordered: T[] = [];
  for (const id of committedOrderIds) {
    const entry = remaining.get(id);
    if (!entry) continue;
    ordered.push(entry);
    remaining.delete(id);
  }
  const rest = [...remaining.values()].sort(
    (left, right) => canonicalIndex(left.id) - canonicalIndex(right.id),
  );
  ordered.push(...rest);
  return ordered;
}

export function groupAgentDirectoryEntries<T extends { id: AgentCatalogId }>(
  entries: readonly T[],
  committedLayout: CommittedAgentDirectoryLayout | null | undefined,
  fallbackCommittedOrderIds?: readonly AgentCatalogId[] | null,
): AgentDirectoryGroupSection<T>[] {
  const orderIds = committedLayout?.orderIds ?? fallbackCommittedOrderIds;
  const ordered = applyCommittedAgentDirectoryOrder(entries, orderIds);
  const buckets: Record<AgentDirectoryGroupId, T[]> = {
    installed: [],
    installable: [],
    pending: [],
  };
  for (const entry of ordered) {
    const groupId = committedLayout?.groupById[entry.id] ?? "pending";
    buckets[groupId].push(entry);
  }
  return AGENT_DIRECTORY_GROUPS.map((group) => ({
    id: group.id,
    label: group.label,
    entries: buckets[group.id],
  }));
}

export function hasPendingAgentDirectoryReorder(
  scan: AgentDirectoryScanView,
  committedLayout: CommittedAgentDirectoryLayout | null | undefined,
): boolean {
  if (scan.status !== "complete") return false;
  const current = committedLayout ?? initialCommittedAgentDirectoryLayout();
  const next = buildCommittedAgentDirectoryLayout(scan);
  if (current.orderIds.length !== next.orderIds.length) return true;
  for (let index = 0; index < next.orderIds.length; index += 1) {
    if (current.orderIds[index] !== next.orderIds[index]) return true;
  }
  for (const id of AGENT_CATALOG_IDS) {
    if (current.groupById[id] !== next.groupById[id]) return true;
  }
  return false;
}
