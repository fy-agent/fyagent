import {
  directoryEntry,
  type AgentCatalogId,
  type ProductDirectoryEntry,
} from "./directory";

export const PROJECT_OUTCOME_STAGES = [
  "saved",
  "adopted",
  "delivered",
  "completed",
  "unknown",
] as const;

export type ProjectOutcomeStage = (typeof PROJECT_OUTCOME_STAGES)[number];

export const PROJECT_SEAT_STATUSES = [
  "ready",
  "needs_attention",
  "unconfigured",
  "offline",
  "unknown",
] as const;

export type ProjectSeatStatus = (typeof PROJECT_SEAT_STATUSES)[number];

export const PROJECT_ITEM_KINDS = [
  "document",
  "change",
  "result",
  "other",
] as const;

export type ProjectItemKind = (typeof PROJECT_ITEM_KINDS)[number];

export const PROJECT_FILE_PRESENCES = [
  "present",
  "missing",
  "unknown",
] as const;

export type ProjectFilePresence = (typeof PROJECT_FILE_PRESENCES)[number];

export const PROJECT_HOME_CANCELLED_CODE = "cancelled" as const;

export interface ProjectSummary {
  id: string;
  name: string;
  updatedAtMs?: number | null;
}

export interface ProjectSeat {
  id: string;
  agentId: AgentCatalogId;
  label?: string;
  status: ProjectSeatStatus;
  modelLabel?: string | null;
  billingIdentity?: string | null;
  memoryScope?: string | null;
  capabilities?: string[];
  pendingCount?: number;
  updatedAtMs?: number | null;
}

export interface ProjectOutcomeItem {
  id: string;
  title: string;
  stage: ProjectOutcomeStage;
  atMs: number;
  kind?: ProjectItemKind;
  taskLabel?: string | null;
  agentId?: AgentCatalogId | null;
  seatId?: string | null;
  fileState?: ProjectFilePresence;
  evidenceNote?: string | null;
  openable?: boolean;
}

export interface ProjectPendingItem {
  id: string;
  title: string;
  atMs: number;
  agentId?: AgentCatalogId | null;
  seatId?: string | null;
  itemId?: string | null;
}

export interface ProjectResumeSummary {
  atMs: number;
  lastCompletedItemId?: string | null;
  lastCompletedTitle?: string | null;
  nextStep?: string | null;
  source: "native" | "ai_inferred";
  pendingCount?: number;
}

export interface ProjectDetail {
  id: string;
  name: string;
  revision: string;
  seats: ProjectSeat[];
  items: ProjectOutcomeItem[];
  updatedAtMs?: number | null;
  resume?: ProjectResumeSummary | null;
  pendingItems?: ProjectPendingItem[];
}

export interface ProjectHomeView {
  projects: ProjectSummary[];
  current: ProjectDetail | null;
  offline?: boolean;
}

export interface RemoveProjectIndexRequest {
  projectId: string;
  itemId: string;
  revision: string;
}

export interface ProjectHomePort {
  read(projectId?: string): Promise<ProjectHomeView>;
  create(name: string): Promise<ProjectHomeView>;
  select(projectId: string): Promise<ProjectHomeView>;
  removeIndex(request: RemoveProjectIndexRequest): Promise<ProjectHomeView>;
  openItem(projectId: string, itemId: string): Promise<void>;
  exportHistory(projectId: string): Promise<void>;
}

export interface ProjectOutcomeStageMeta {
  readonly label: string;
  readonly tone: "neutral" | "accent" | "warning" | "ok";
  readonly evidenceHint: string;
}

export const PROJECT_OUTCOME_STAGE_META: Readonly<
  Record<ProjectOutcomeStage, ProjectOutcomeStageMeta>
> = {
  saved: {
    label: "已保存",
    tone: "neutral",
    evidenceHint: "本地持久化回读一致，尚未进入完成态",
  },
  adopted: {
    label: "已采用",
    tone: "accent",
    evidenceHint: "目标软件已确认加载指定版本，尚未完成",
  },
  delivered: {
    label: "已送达",
    tone: "accent",
    evidenceHint: "接收端已确认收到，不能据此计为完成",
  },
  completed: {
    label: "已完成",
    tone: "ok",
    evidenceHint: "已有原生可核验终态成果或用户明确确认完成",
  },
  unknown: {
    label: "结果未知",
    tone: "warning",
    evidenceHint: "提交后缺少可靠结果，待核对且不计入完成",
  },
};

export interface ProjectSeatStatusMeta {
  readonly label: string;
  readonly tone: "ok" | "warning" | "neutral";
}

export const PROJECT_SEAT_STATUS_META: Readonly<
  Record<ProjectSeatStatus, ProjectSeatStatusMeta>
> = {
  ready: { label: "就绪", tone: "ok" },
  needs_attention: { label: "待处理", tone: "warning" },
  unconfigured: { label: "未配置", tone: "neutral" },
  offline: { label: "离线", tone: "warning" },
  unknown: { label: "状态待确认", tone: "warning" },
};

export const PROJECT_ITEM_KIND_LABELS: Readonly<
  Record<ProjectItemKind, string>
> = {
  document: "文档",
  change: "改动",
  result: "确认结果",
  other: "记录",
};

/** Only direct native `completed` evidence counts toward completion. */
export function isCompletedOutcome(
  item: Pick<ProjectOutcomeItem, "stage">,
): boolean {
  return item.stage === "completed";
}

export function countCompletedOutcomes(
  items: readonly Pick<ProjectOutcomeItem, "stage">[],
): number {
  let count = 0;
  for (const item of items) {
    if (isCompletedOutcome(item)) count += 1;
  }
  return count;
}

export function countUnknownOutcomes(
  items: readonly Pick<ProjectOutcomeItem, "stage">[],
): number {
  let count = 0;
  for (const item of items) {
    if (item.stage === "unknown") count += 1;
  }
  return count;
}

/** Local calendar day key (`YYYY-MM-DD`) in the user's local timezone. */
export function localCalendarDayKey(atMs: number): string {
  if (!Number.isFinite(atMs)) return "";
  const date = new Date(atMs);
  if (Number.isNaN(date.getTime())) return "";
  const year = String(date.getFullYear());
  const month = String(date.getMonth() + 1).padStart(2, "0");
  const day = String(date.getDate()).padStart(2, "0");
  return `${year}-${month}-${day}`;
}

export function formatLocalDateTime(atMs: number | null | undefined): string {
  if (typeof atMs !== "number" || !Number.isFinite(atMs)) return "时间未确认";
  const date = new Date(atMs);
  if (Number.isNaN(date.getTime())) return "时间未确认";
  const day = localCalendarDayKey(atMs);
  const hour = String(date.getHours()).padStart(2, "0");
  const minute = String(date.getMinutes()).padStart(2, "0");
  return `${day} ${hour}:${minute}`;
}

/** Deduplicated local calendar days that have at least one direct `completed` outcome. */
export function collectCompletedLocalDays(
  items: readonly Pick<ProjectOutcomeItem, "stage" | "atMs">[],
): string[] {
  const days = new Set<string>();
  for (const item of items) {
    if (!isCompletedOutcome(item)) continue;
    const key = localCalendarDayKey(item.atMs);
    if (key) days.add(key);
  }
  return Array.from(days).sort((a, b) => b.localeCompare(a));
}

export function findLatestCompletedOutcome(
  items: readonly ProjectOutcomeItem[],
): ProjectOutcomeItem | null {
  let latest: ProjectOutcomeItem | null = null;
  for (const item of items) {
    if (!isCompletedOutcome(item)) continue;
    if (!latest || item.atMs > latest.atMs) {
      latest = item;
    }
  }
  return latest;
}

export function agentDisplayName(agentId: AgentCatalogId): string {
  const entry: ProductDirectoryEntry = directoryEntry(agentId);
  return entry.displayName;
}

export interface ProjectOutcomeFilter {
  query: string;
  agentId: AgentCatalogId | "all";
  dayKey: string;
  taskLabel: string;
  stage: ProjectOutcomeStage | "all";
}

export function filterProjectOutcomes(
  items: readonly ProjectOutcomeItem[],
  filter: ProjectOutcomeFilter,
): ProjectOutcomeItem[] {
  const query = filter.query.trim().toLocaleLowerCase();
  return items.filter((item) => {
    if (filter.agentId !== "all" && item.agentId !== filter.agentId) {
      return false;
    }
    if (filter.stage !== "all" && item.stage !== filter.stage) {
      return false;
    }
    if (filter.dayKey && localCalendarDayKey(item.atMs) !== filter.dayKey) {
      return false;
    }
    if (filter.taskLabel && (item.taskLabel ?? "") !== filter.taskLabel) {
      return false;
    }
    if (!query) return true;
    const searchable = [
      item.title,
      item.taskLabel ?? "",
      item.evidenceNote ?? "",
      item.agentId ? agentDisplayName(item.agentId) : "",
      item.agentId ?? "",
      PROJECT_OUTCOME_STAGE_META[item.stage].label,
      item.kind ? PROJECT_ITEM_KIND_LABELS[item.kind] : "",
      localCalendarDayKey(item.atMs),
    ]
      .join("\n")
      .toLocaleLowerCase();
    return searchable.includes(query);
  });
}

export function isProjectHomeCancelledError(error: unknown): boolean {
  if (!error || typeof error !== "object") {
    return (
      typeof error === "string" &&
      /(?:cancel|canceled|cancelled|abort|取消)/iu.test(error)
    );
  }
  const record = error as {
    name?: unknown;
    code?: unknown;
    cancelled?: unknown;
    canceled?: unknown;
    status?: unknown;
    message?: unknown;
  };
  if (record.cancelled === true || record.canceled === true) return true;
  if (
    typeof record.name === "string" &&
    /^(?:AbortError|CancelError|CancelledError)$/iu.test(record.name)
  ) {
    return true;
  }
  if (
    typeof record.code === "string" &&
    /^(?:cancel|canceled|cancelled|aborted|user_cancelled|user_canceled)$/iu.test(
      record.code,
    )
  ) {
    return true;
  }
  if (
    typeof record.status === "string" &&
    /^(?:cancel|canceled|cancelled)$/iu.test(record.status)
  ) {
    return true;
  }
  if (
    typeof record.message === "string" &&
    /(?:user cancel|cancelled|canceled|aborted|用户取消|已取消)/iu.test(
      record.message,
    )
  ) {
    return true;
  }
  return false;
}

export function isCancelledExportSentinel(value: unknown): boolean {
  if (value === false) return true;
  if (!value || typeof value !== "object") return false;
  const record = value as {
    cancelled?: unknown;
    canceled?: unknown;
    exported?: unknown;
    status?: unknown;
  };
  return (
    record.cancelled === true ||
    record.canceled === true ||
    record.exported === false ||
    record.status === "cancelled" ||
    record.status === "canceled"
  );
}

export function verifyRemoveIndexReadback(
  view: ProjectHomeView,
  request: Pick<RemoveProjectIndexRequest, "projectId" | "itemId">,
): boolean {
  if (!view.current || view.current.id !== request.projectId) return false;
  return !view.current.items.some((item) => item.id === request.itemId);
}
