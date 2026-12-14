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
export const PROJECT_HOME_PENDING_VERIFICATION_CODE =
  "pending_verification" as const;
export const PROJECT_HOME_NOT_WRITTEN_CODE = "not_written" as const;
export const PROJECT_HOME_INVALID_RECEIPT_CODE = "invalid_receipt" as const;
export const PROJECT_HOME_STALE_CODE = "stale" as const;
export const PROJECT_HISTORY_PAGE_LIMIT = 500 as const;

export const PROJECT_NAME_MAX_LENGTH = 80;
export const PROJECT_BILLING_IDENTITY_MAX_LENGTH = 2048;
export const PROJECT_NEXT_STEP_MIN_LENGTH = 1;
export const PROJECT_NEXT_STEP_MAX_LENGTH = 400;
export const PROJECT_OUTCOME_MAX_UTF8_BYTES = 65536;

export const PROJECT_HOME_LIMITS = {
  maxProjects: 500,
  maxSeatsPerProject: 100,
  maxItemsPerProject: 2000,
  maxPendingItemsPerProject: 500,
  maxCapabilitiesPerSeat: 64,
  maxPendingCount: 10_000,
  maxNameChars: PROJECT_NAME_MAX_LENGTH,
  maxLabelChars: 200,
  maxBillingIdentityChars: PROJECT_BILLING_IDENTITY_MAX_LENGTH,
  maxCapabilityChars: 120,
  maxTitleChars: 300,
  maxTaskLabelChars: 200,
  maxEvidenceNoteChars: 1000,
  maxNextStepChars: PROJECT_NEXT_STEP_MAX_LENGTH,
  maxTimestampMs: 253_402_300_799_999,
} as const;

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
  manuallyReviewed?: boolean;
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

export interface ProjectHistoryPage {
  offset: number;
  total: number;
  limit: typeof PROJECT_HISTORY_PAGE_LIMIT;
}

export interface ProjectHomeView {
  projects: ProjectSummary[];
  current: ProjectDetail | null;
  scope?: string | null;
  offline?: boolean;
  historyTruncated?: boolean;
  removedItemId?: string;
  historyPage?: ProjectHistoryPage;
}

export interface RemoveProjectIndexRequest {
  projectId: string;
  itemId: string;
  revision: string;
}

export interface SaveProjectNextStepRequest {
  projectId: string;
  nextStep: string;
  revision: string;
}

export interface ProjectOutcomeContent {
  projectId: string;
  itemId: string;
  outputText: string;
}

export interface ProjectExportReceipt {
  status?: "exported" | "ok" | typeof PROJECT_HOME_CANCELLED_CODE;
  exported?: boolean;
  cancelled?: boolean;
  projectId?: string;
}

export type ProjectExportOutcomeKind = "exported" | "cancelled" | "invalid";

export interface ProjectHomePort {
  read(projectId?: string): Promise<ProjectHomeView>;
  readPage?(offset: number): Promise<ProjectHomeView>;
  create(name: string): Promise<ProjectHomeView>;
  select(projectId: string): Promise<ProjectHomeView>;
  removeIndex(request: RemoveProjectIndexRequest): Promise<ProjectHomeView>;
  saveNextStep?(request: SaveProjectNextStepRequest): Promise<ProjectHomeView>;
  openItem(
    projectId: string,
    itemId: string,
  ): Promise<void | ProjectOutcomeContent>;
  exportHistory(projectId: string): Promise<void | ProjectExportReceipt>;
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
    evidenceHint: "已核对本机保存的内容，任务仍未完成",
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

export function isManuallyReviewedOutcome(
  item: Pick<ProjectOutcomeItem, "manuallyReviewed">,
): boolean {
  return item.manuallyReviewed === true;
}

export function isUnreviewedUnknownOutcome(
  item: Pick<ProjectOutcomeItem, "stage" | "manuallyReviewed">,
): boolean {
  return item.stage === "unknown" && item.manuallyReviewed !== true;
}

export function canRemoveProjectOutcomeIndex(
  item: Pick<ProjectOutcomeItem, "stage" | "manuallyReviewed">,
): boolean {
  return !isUnreviewedUnknownOutcome(item);
}

export function countUnknownOutcomes(
  items: readonly Pick<ProjectOutcomeItem, "stage" | "manuallyReviewed">[],
): number {
  let count = 0;
  for (const item of items) {
    if (isUnreviewedUnknownOutcome(item)) count += 1;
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

/**
 * Resolves the last confirmed completed outcome strictly from directly verified
 * `stage === "completed"` records. AI-inferred resume hints and non-completed
 * (e.g. `delivered`) items are never promoted to confirmed completion.
 */
export function resolveConfirmedCompletedOutcome(
  project: Pick<ProjectDetail, "items" | "resume">,
  options?: { paged?: boolean },
): ProjectOutcomeItem | null {
  if (project.resume?.source === "native") {
    if (project.resume.lastCompletedItemId) {
      const matched = project.items.find(
        (item) =>
          item.id === project.resume?.lastCompletedItemId &&
          isCompletedOutcome(item),
      );
      if (matched) return matched;
      if (options?.paged) return null;
    } else if (options?.paged && project.resume.lastCompletedItemId === null) {
      return null;
    }
  }
  return findLatestCompletedOutcome(project.items);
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
      item.stage === "unknown" && item.manuallyReviewed === true
        ? "已人工核对"
        : "",
      item.kind ? PROJECT_ITEM_KIND_LABELS[item.kind] : "",
      localCalendarDayKey(item.atMs),
    ]
      .join("\n")
      .toLocaleLowerCase();
    return searchable.includes(query);
  });
}

export function hasValidProjectIdentity(
  detail: ProjectDetail | null | undefined,
): detail is ProjectDetail {
  if (!detail || typeof detail !== "object") return false;
  if (typeof detail.id !== "string" || detail.id.trim().length === 0) {
    return false;
  }
  if (typeof detail.name !== "string" || detail.name.trim().length === 0) {
    return false;
  }
  if (
    typeof detail.revision !== "string" ||
    detail.revision.trim().length === 0
  ) {
    return false;
  }
  return Array.isArray(detail.seats) && Array.isArray(detail.items);
}

export function isValidProjectHistoryPage(
  value: unknown,
  currentItemCount: number,
): value is ProjectHistoryPage {
  if (!isPlainObject(value)) return false;
  const keys = Object.keys(value);
  if (
    keys.length !== 3 ||
    !Object.prototype.hasOwnProperty.call(value, "offset") ||
    !Object.prototype.hasOwnProperty.call(value, "total") ||
    !Object.prototype.hasOwnProperty.call(value, "limit")
  ) {
    return false;
  }
  const { offset, total, limit } = value;
  if (
    typeof limit !== "number" ||
    Object.is(limit, -0) ||
    limit !== PROJECT_HISTORY_PAGE_LIMIT
  ) {
    return false;
  }
  if (
    typeof total !== "number" ||
    !Number.isSafeInteger(total) ||
    total <= PROJECT_HISTORY_PAGE_LIMIT
  ) {
    return false;
  }
  if (
    typeof offset !== "number" ||
    !Number.isSafeInteger(offset) ||
    Object.is(offset, -0) ||
    offset < 0 ||
    offset % PROJECT_HISTORY_PAGE_LIMIT !== 0 ||
    offset >= total
  ) {
    return false;
  }
  return (
    Number.isSafeInteger(currentItemCount) &&
    currentItemCount === Math.min(total - offset, PROJECT_HISTORY_PAGE_LIMIT)
  );
}

export function verifySelectProjectReadback(
  view: ProjectHomeView,
  expectedProjectId: string,
): boolean {
  if (!expectedProjectId.trim() || !hasValidProjectIdentity(view.current)) {
    return false;
  }
  if (view.current.id !== expectedProjectId) return false;
  if (
    view.historyPage !== undefined &&
    (!isValidProjectHistoryPage(view.historyPage, view.current.items.length) ||
      view.historyPage.offset !== 0)
  ) {
    return false;
  }
  const listed = view.projects.find(
    (project) => project.id === expectedProjectId,
  );
  if (listed && listed.name.trim() !== view.current.name.trim()) {
    return false;
  }
  return true;
}

export function verifyCreateProjectReadback(
  view: ProjectHomeView,
  expectedName: string,
): boolean {
  const normalized = expectedName.trim();
  if (!normalized || !hasValidProjectIdentity(view.current)) return false;
  if (view.current.name.trim() !== normalized) return false;
  if (
    view.historyPage !== undefined &&
    (!isValidProjectHistoryPage(view.historyPage, view.current.items.length) ||
      view.historyPage.offset !== 0)
  ) {
    return false;
  }
  return view.projects.some(
    (project) =>
      project.id === view.current?.id && project.name.trim() === normalized,
  );
}

/**
 * Only structured `cancelled` errors represent deliberate user cancellation.
 * Transport aborts (e.g. `connection aborted`, `AbortError`, `code: "aborted"`)
 * and plain text strings are treated as real failures.
 */
export function isProjectHomeCancelledError(error: unknown): boolean {
  if (!error || typeof error !== "object" || Array.isArray(error)) {
    return false;
  }
  const record = error as {
    code?: unknown;
    cancelled?: unknown;
    status?: unknown;
  };
  return (
    record.cancelled === true ||
    record.code === PROJECT_HOME_CANCELLED_CODE ||
    record.status === PROJECT_HOME_CANCELLED_CODE
  );
}

const EXPORT_NOT_WRITTEN_CODES = [
  PROJECT_HOME_NOT_WRITTEN_CODE,
  "unsafe_input",
  "stale",
  "unavailable",
  "storage",
] as const;

function matchesExactCode(
  error: unknown,
  candidates: readonly string[],
): boolean {
  if (typeof error === "string") {
    const trimmed = error.trim();
    return candidates.includes(trimmed);
  }
  if (error instanceof Error) {
    const trimmed = error.message.trim();
    if (candidates.includes(trimmed)) return true;
  }
  if (error && typeof error === "object" && !Array.isArray(error)) {
    const record = error as { code?: unknown; status?: unknown };
    if (
      typeof record.code === "string" &&
      candidates.includes(record.code.trim())
    ) {
      return true;
    }
    if (
      typeof record.status === "string" &&
      candidates.includes(record.status.trim())
    ) {
      return true;
    }
  }
  return false;
}

export function isProjectHomePendingVerificationError(error: unknown): boolean {
  if (isProjectHomeCancelledError(error)) return false;
  return matchesExactCode(error, [PROJECT_HOME_PENDING_VERIFICATION_CODE]);
}

export function isProjectHomeInvalidReceiptError(error: unknown): boolean {
  if (!error || typeof error !== "object" || Array.isArray(error)) {
    return false;
  }
  const record = error as { code?: unknown };
  return record.code === PROJECT_HOME_INVALID_RECEIPT_CODE;
}

export function isProjectHomeStaleError(error: unknown): boolean {
  if (isProjectHomeCancelledError(error)) return false;
  return matchesExactCode(error, [PROJECT_HOME_STALE_CODE]);
}

/**
 * True only when the error explicitly proves export failed before writing to
 * the destination file. Transport drops, unknown errors, and
 * `pending_verification` must NEVER be treated as provably not written.
 */
export function isProjectHomeExportNotWrittenError(error: unknown): boolean {
  if (
    isProjectHomeCancelledError(error) ||
    isProjectHomePendingVerificationError(error)
  ) {
    return false;
  }
  return matchesExactCode(error, EXPORT_NOT_WRITTEN_CODES);
}

export function parseExportHistoryReceipt(
  outcome: unknown,
  expectedProjectId: string,
): ProjectExportOutcomeKind {
  if (outcome === undefined) return "exported";
  if (!outcome || typeof outcome !== "object" || Array.isArray(outcome)) {
    return "invalid";
  }
  const record = outcome as Record<string, unknown>;
  const allowedKeys = new Set(["status", "exported", "cancelled", "projectId"]);
  if (Object.keys(record).some((key) => !allowedKeys.has(key))) {
    return "invalid";
  }
  if (record.projectId !== undefined) {
    if (
      typeof record.projectId !== "string" ||
      record.projectId !== expectedProjectId
    ) {
      return "invalid";
    }
  }
  if (record.cancelled !== undefined && typeof record.cancelled !== "boolean") {
    return "invalid";
  }
  if (record.exported !== undefined && typeof record.exported !== "boolean") {
    return "invalid";
  }
  if (
    record.status !== undefined &&
    record.status !== "exported" &&
    record.status !== "ok" &&
    record.status !== PROJECT_HOME_CANCELLED_CODE
  ) {
    return "invalid";
  }

  const isCancelled =
    record.cancelled === true || record.status === PROJECT_HOME_CANCELLED_CODE;
  const isExported =
    record.exported === true ||
    record.status === "exported" ||
    record.status === "ok";

  if (isCancelled && isExported) return "invalid";
  if (isCancelled) {
    if (record.exported === true) return "invalid";
    return "cancelled";
  }
  if (isExported) {
    if (record.exported === false || record.cancelled === true) {
      return "invalid";
    }
    return "exported";
  }
  return "invalid";
}

export function isCancelledExportSentinel(value: unknown): boolean {
  if (!value || typeof value !== "object" || Array.isArray(value)) {
    return false;
  }
  const record = value as Record<string, unknown>;
  if (
    record.error !== undefined ||
    record.canceled !== undefined ||
    record.exported === true
  ) {
    return false;
  }
  if (
    record.status !== undefined &&
    record.status !== PROJECT_HOME_CANCELLED_CODE
  ) {
    return false;
  }
  return (
    record.cancelled === true || record.status === PROJECT_HOME_CANCELLED_CODE
  );
}

export interface VerifyRemoveIndexReadbackOptions {
  wasTruncatedOrPaged?: boolean;
  requireRemovedItemId?: boolean;
}

export function verifyRemoveIndexReadback(
  view: ProjectHomeView,
  request: RemoveProjectIndexRequest,
  options?: VerifyRemoveIndexReadbackOptions,
): boolean {
  if (!hasValidProjectIdentity(view.current)) return false;
  if (
    !request.projectId.trim() ||
    !request.itemId.trim() ||
    !request.revision.trim()
  ) {
    return false;
  }
  if (view.current.id !== request.projectId) return false;
  if (view.current.revision === request.revision) return false;
  if (
    view.historyPage !== undefined &&
    (!isValidProjectHistoryPage(view.historyPage, view.current.items.length) ||
      view.historyPage.offset !== 0)
  ) {
    return false;
  }
  const listed = view.projects.find(
    (project) => project.id === request.projectId,
  );
  if (listed && listed.name.trim() !== view.current.name.trim()) return false;
  if (view.current.items.some((item) => item.id === request.itemId)) {
    return false;
  }
  if (view.removedItemId !== undefined) {
    return view.removedItemId === request.itemId;
  }
  if (options?.requireRemovedItemId) {
    return false;
  }
  const isTruncatedOrPaged =
    options?.wasTruncatedOrPaged === true ||
    view.historyTruncated === true ||
    view.historyPage !== undefined;
  if (isTruncatedOrPaged) {
    return false;
  }
  return true;
}

const LOWERCASE_UUID_PATTERN =
  /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;
const LOWERCASE_HEX64_PATTERN = /^[0-9a-f]{64}$/;
const UTF8_ENCODER = new TextEncoder();

export function isLowercaseUuid(value: unknown): value is string {
  return typeof value === "string" && LOWERCASE_UUID_PATTERN.test(value);
}

export function isRevisionHex64(value: unknown): value is string {
  return typeof value === "string" && LOWERCASE_HEX64_PATTERN.test(value);
}

export function countUnicodeChars(text: string): number {
  return Array.from(text).length;
}

/** Matches Unicode general category `Cc` (C0, DEL, C1), identical to Rust `char::is_control`. */
export function hasControlChar(text: string): boolean {
  for (let i = 0; i < text.length; i += 1) {
    const code = text.charCodeAt(i);
    if (code <= 0x1f || (code >= 0x7f && code <= 0x9f)) {
      return true;
    }
  }
  return false;
}

export function utf8ByteLength(text: string): number {
  return UTF8_ENCODER.encode(text).byteLength;
}

export function normalizeProjectNextStep(value: string): string | null {
  if (typeof value !== "string" || value.includes("\0")) return null;
  const trimmed = value.trim();
  const count = countUnicodeChars(trimmed);
  if (
    count < PROJECT_NEXT_STEP_MIN_LENGTH ||
    count > PROJECT_NEXT_STEP_MAX_LENGTH
  ) {
    return null;
  }
  return trimmed;
}

function isPlainObject(value: unknown): value is Record<string, unknown> {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    return false;
  }
  const proto = Object.getPrototypeOf(value);
  return proto === Object.prototype || proto === null;
}

export function parseProjectOutcomeContent(
  value: unknown,
  expectedProjectId: string,
  expectedItemId: string,
): ProjectOutcomeContent | null {
  if (!isPlainObject(value)) return null;
  const keys = Object.keys(value);
  if (
    keys.length !== 3 ||
    !Object.prototype.hasOwnProperty.call(value, "projectId") ||
    !Object.prototype.hasOwnProperty.call(value, "itemId") ||
    !Object.prototype.hasOwnProperty.call(value, "outputText")
  ) {
    return null;
  }
  if (
    typeof value.projectId !== "string" ||
    value.projectId !== expectedProjectId ||
    typeof value.itemId !== "string" ||
    value.itemId !== expectedItemId ||
    typeof value.outputText !== "string"
  ) {
    return null;
  }
  if (utf8ByteLength(value.outputText) > PROJECT_OUTCOME_MAX_UTF8_BYTES) {
    return null;
  }
  return {
    projectId: value.projectId,
    itemId: value.itemId,
    outputText: value.outputText,
  };
}

function areStringArraysEqual(
  a: readonly string[] | undefined,
  b: readonly string[] | undefined,
): boolean {
  if (a === b) return true;
  if (!a || !b || a.length !== b.length) return false;
  return a.every((item, index) => item === b[index]);
}

function isEqualSeat(a: ProjectSeat, b: ProjectSeat): boolean {
  return (
    a.id === b.id &&
    a.agentId === b.agentId &&
    a.label === b.label &&
    a.status === b.status &&
    a.modelLabel === b.modelLabel &&
    a.billingIdentity === b.billingIdentity &&
    a.memoryScope === b.memoryScope &&
    areStringArraysEqual(a.capabilities, b.capabilities) &&
    a.pendingCount === b.pendingCount &&
    a.updatedAtMs === b.updatedAtMs
  );
}

function isEqualItem(a: ProjectOutcomeItem, b: ProjectOutcomeItem): boolean {
  return (
    a.id === b.id &&
    a.title === b.title &&
    a.stage === b.stage &&
    a.atMs === b.atMs &&
    a.kind === b.kind &&
    a.taskLabel === b.taskLabel &&
    a.agentId === b.agentId &&
    a.seatId === b.seatId &&
    a.fileState === b.fileState &&
    a.evidenceNote === b.evidenceNote &&
    a.openable === b.openable &&
    a.manuallyReviewed === b.manuallyReviewed
  );
}

function isEqualPending(a: ProjectPendingItem, b: ProjectPendingItem): boolean {
  return (
    a.id === b.id &&
    a.title === b.title &&
    a.atMs === b.atMs &&
    a.agentId === b.agentId &&
    a.seatId === b.seatId &&
    a.itemId === b.itemId
  );
}

function isEqualResume(
  a: ProjectResumeSummary | null | undefined,
  b: ProjectResumeSummary | null | undefined,
): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  return (
    a.atMs === b.atMs &&
    a.lastCompletedItemId === b.lastCompletedItemId &&
    a.lastCompletedTitle === b.lastCompletedTitle &&
    a.nextStep === b.nextStep &&
    a.source === b.source &&
    a.pendingCount === b.pendingCount
  );
}

export function isEqualProjectDetail(
  a: ProjectDetail,
  b: ProjectDetail,
): boolean {
  if (
    a.id !== b.id ||
    a.name !== b.name ||
    a.revision !== b.revision ||
    a.updatedAtMs !== b.updatedAtMs ||
    !isEqualResume(a.resume, b.resume) ||
    a.seats.length !== b.seats.length ||
    a.items.length !== b.items.length
  ) {
    return false;
  }
  const aPending = a.pendingItems;
  const bPending = b.pendingItems;
  if (aPending === undefined || bPending === undefined) {
    if (aPending !== bPending) return false;
  } else {
    if (aPending.length !== bPending.length) return false;
    for (let i = 0; i < aPending.length; i += 1) {
      if (!isEqualPending(aPending[i], bPending[i])) return false;
    }
  }
  for (let i = 0; i < a.seats.length; i += 1) {
    if (!isEqualSeat(a.seats[i], b.seats[i])) return false;
  }
  for (let i = 0; i < a.items.length; i += 1) {
    if (!isEqualItem(a.items[i], b.items[i])) return false;
  }
  return true;
}

export function verifySaveNextStepReadback(
  view: ProjectHomeView,
  request: SaveProjectNextStepRequest,
  previousCurrent?: ProjectDetail | null,
): boolean {
  if (!hasValidProjectIdentity(view.current)) return false;
  const normalizedNextStep = normalizeProjectNextStep(request.nextStep);
  if (
    !normalizedNextStep ||
    !request.projectId.trim() ||
    !request.revision.trim()
  ) {
    return false;
  }
  if (view.current.id !== request.projectId) return false;
  if (
    view.historyPage !== undefined &&
    (!isValidProjectHistoryPage(view.historyPage, view.current.items.length) ||
      view.historyPage.offset !== 0)
  ) {
    return false;
  }
  const listed = view.projects.find(
    (project) => project.id === request.projectId,
  );
  if (!listed || listed.name.trim() !== view.current.name.trim()) return false;
  if (view.current.resume?.nextStep !== normalizedNextStep) return false;

  // Verify seats, items, and resume references stay consistent within this project.
  const seatMap = new Map<string, ProjectSeat>();
  for (const seat of view.current.seats) {
    if (seatMap.has(seat.id)) return false;
    seatMap.set(seat.id, seat);
  }
  const itemIds = new Set<string>();
  for (const item of view.current.items) {
    if (itemIds.has(item.id)) return false;
    itemIds.add(item.id);
    if (item.seatId) {
      const seat = seatMap.get(item.seatId);
      if (!seat) return false;
      if (item.agentId && seat.agentId !== item.agentId) return false;
    }
  }
  if (
    view.current.resume.lastCompletedItemId &&
    !itemIds.has(view.current.resume.lastCompletedItemId)
  ) {
    return false;
  }

  if (view.current.revision === request.revision) {
    return Boolean(
      previousCurrent && isEqualProjectDetail(previousCurrent, view.current),
    );
  }
  return true;
}
