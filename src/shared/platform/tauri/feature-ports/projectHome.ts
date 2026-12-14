import { invoke } from "@tauri-apps/api/core";
import { initialRead } from "./initialRead";

import {
  AGENT_CATALOG_IDS,
  type AgentCatalogId,
} from "../../../features/directory";
import {
  canRemoveProjectOutcomeIndex,
  countUnicodeChars,
  hasControlChar,
  isEqualProjectDetail,
  isLowercaseUuid,
  isProjectHomeCancelledError,
  isProjectHomeExportNotWrittenError,
  isProjectHomePendingVerificationError,
  isProjectHomeStaleError,
  isRevisionHex64,
  isValidProjectHistoryPage,
  normalizeProjectNextStep,
  parseProjectOutcomeContent,
  PROJECT_FILE_PRESENCES,
  PROJECT_HISTORY_PAGE_LIMIT,
  PROJECT_HOME_CANCELLED_CODE,
  PROJECT_HOME_INVALID_RECEIPT_CODE,
  PROJECT_HOME_LIMITS,
  PROJECT_HOME_NOT_WRITTEN_CODE,
  PROJECT_HOME_PENDING_VERIFICATION_CODE,
  PROJECT_HOME_STALE_CODE,
  PROJECT_ITEM_KINDS,
  PROJECT_NAME_MAX_LENGTH,
  PROJECT_OUTCOME_STAGES,
  PROJECT_SEAT_STATUSES,
  type ProjectDetail,
  type ProjectExportReceipt,
  type ProjectFilePresence,
  type ProjectHistoryPage,
  type ProjectHomePort,
  type ProjectHomeView,
  type ProjectItemKind,
  type ProjectOutcomeContent,
  type ProjectOutcomeItem,
  type ProjectOutcomeStage,
  type ProjectPendingItem,
  type ProjectResumeSummary,
  type ProjectSeat,
  type ProjectSeatStatus,
  type ProjectSummary,
  type RemoveProjectIndexRequest,
  type SaveProjectNextStepRequest,
} from "../../../features/project-home";
import {
  hasExactKeys,
  hasRequiredAndOptionalKeys,
  isOneOf,
} from "./validation";

const PROJECT_RESUME_SOURCES = ["native", "ai_inferred"] as const;
const EXPORT_HISTORY_STATUSES = [
  "exported",
  PROJECT_HOME_CANCELLED_CODE,
] as const;

type NativeProjectHomeView = ProjectHomeView & { scope: string | null };

function isPlainRecord(value: unknown): value is Record<string, unknown> {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    return false;
  }
  const proto = Object.getPrototypeOf(value);
  return proto === Object.prototype || proto === null;
}

function isValidTimestampMs(value: unknown): value is number {
  return (
    typeof value === "number" &&
    Number.isSafeInteger(value) &&
    !Object.is(value, -0) &&
    value >= 0 &&
    value <= PROJECT_HOME_LIMITS.maxTimestampMs
  );
}

function isValidCount(value: unknown): value is number {
  return (
    typeof value === "number" &&
    Number.isSafeInteger(value) &&
    !Object.is(value, -0) &&
    value >= 0 &&
    value <= PROJECT_HOME_LIMITS.maxPendingCount
  );
}

function parseRequiredText(value: unknown, maxChars: number): string {
  if (typeof value !== "string" || value.includes("\0")) {
    throw new Error("Project home payload is invalid");
  }
  const trimmed = value.trim();
  if (trimmed.length === 0 || countUnicodeChars(value) > maxChars) {
    throw new Error("Project home payload is invalid");
  }
  return value;
}

function parseProjectName(value: unknown): string {
  const name = parseRequiredText(value, PROJECT_HOME_LIMITS.maxNameChars);
  if (hasControlChar(name)) {
    throw new Error("Project home payload is invalid");
  }
  return name;
}

function parseOptionalNullableText(
  value: unknown,
  maxChars: number,
): string | null | undefined {
  if (value === undefined || value === null) return value;
  if (
    typeof value !== "string" ||
    value.includes("\0") ||
    countUnicodeChars(value) > maxChars
  ) {
    throw new Error("Project home payload is invalid");
  }
  return value;
}

function parseOptionalNullableTimestamp(
  value: unknown,
): number | null | undefined {
  if (value === undefined || value === null) return value;
  if (!isValidTimestampMs(value)) {
    throw new Error("Project home payload is invalid");
  }
  return value;
}

function parseOptionalNullableAgentId(
  value: unknown,
): AgentCatalogId | null | undefined {
  if (value === undefined || value === null) return value;
  if (!isOneOf(value, AGENT_CATALOG_IDS)) {
    throw new Error("Project home payload is invalid");
  }
  return value;
}

function parseOptionalNullableUuid(value: unknown): string | null | undefined {
  if (value === undefined || value === null) return value;
  if (!isLowercaseUuid(value)) {
    throw new Error("Project home payload is invalid");
  }
  return value;
}

function parseProjectSummary(value: unknown): ProjectSummary {
  if (
    !isPlainRecord(value) ||
    !hasRequiredAndOptionalKeys(value, ["id", "name"], ["updatedAtMs"]) ||
    !isLowercaseUuid(value.id)
  ) {
    throw new Error("Project home payload is invalid");
  }
  const name = parseProjectName(value.name);
  const updatedAtMs = parseOptionalNullableTimestamp(value.updatedAtMs);
  return {
    id: value.id,
    name,
    ...(updatedAtMs !== undefined ? { updatedAtMs } : {}),
  };
}

function parseProjectSeat(value: unknown): ProjectSeat {
  if (
    !isPlainRecord(value) ||
    !hasRequiredAndOptionalKeys(
      value,
      ["id", "agentId", "status"],
      [
        "label",
        "modelLabel",
        "billingIdentity",
        "memoryScope",
        "capabilities",
        "pendingCount",
        "updatedAtMs",
      ],
    ) ||
    !isLowercaseUuid(value.id) ||
    !isOneOf<AgentCatalogId>(value.agentId, AGENT_CATALOG_IDS) ||
    !isOneOf<ProjectSeatStatus>(value.status, PROJECT_SEAT_STATUSES)
  ) {
    throw new Error("Project home payload is invalid");
  }

  let label: string | undefined;
  if (value.label !== undefined) {
    label = parseRequiredText(value.label, PROJECT_HOME_LIMITS.maxLabelChars);
  }
  const modelLabel = parseOptionalNullableText(
    value.modelLabel,
    PROJECT_HOME_LIMITS.maxLabelChars,
  );
  const billingIdentity = parseOptionalNullableText(
    value.billingIdentity,
    PROJECT_HOME_LIMITS.maxBillingIdentityChars,
  );
  const memoryScope = parseOptionalNullableText(
    value.memoryScope,
    PROJECT_HOME_LIMITS.maxLabelChars,
  );

  let capabilities: string[] | undefined;
  if (value.capabilities !== undefined) {
    if (
      !Array.isArray(value.capabilities) ||
      value.capabilities.length > PROJECT_HOME_LIMITS.maxCapabilitiesPerSeat
    ) {
      throw new Error("Project home payload is invalid");
    }
    capabilities = value.capabilities.map((entry) =>
      parseRequiredText(entry, PROJECT_HOME_LIMITS.maxCapabilityChars),
    );
  }

  let pendingCount: number | undefined;
  if (value.pendingCount !== undefined) {
    if (!isValidCount(value.pendingCount)) {
      throw new Error("Project home payload is invalid");
    }
    pendingCount = value.pendingCount;
  }

  const updatedAtMs = parseOptionalNullableTimestamp(value.updatedAtMs);

  return {
    id: value.id,
    agentId: value.agentId,
    status: value.status,
    ...(label !== undefined ? { label } : {}),
    ...(modelLabel !== undefined ? { modelLabel } : {}),
    ...(billingIdentity !== undefined ? { billingIdentity } : {}),
    ...(memoryScope !== undefined ? { memoryScope } : {}),
    ...(capabilities !== undefined ? { capabilities } : {}),
    ...(pendingCount !== undefined ? { pendingCount } : {}),
    ...(updatedAtMs !== undefined ? { updatedAtMs } : {}),
  };
}

function parseProjectOutcomeItem(
  value: unknown,
  seatMap: ReadonlyMap<string, ProjectSeat>,
): ProjectOutcomeItem {
  if (
    !isPlainRecord(value) ||
    !hasRequiredAndOptionalKeys(
      value,
      ["id", "title", "stage", "atMs"],
      [
        "kind",
        "taskLabel",
        "agentId",
        "seatId",
        "fileState",
        "evidenceNote",
        "openable",
        "manuallyReviewed",
      ],
    ) ||
    !isLowercaseUuid(value.id) ||
    !isOneOf<ProjectOutcomeStage>(value.stage, PROJECT_OUTCOME_STAGES) ||
    !isValidTimestampMs(value.atMs)
  ) {
    throw new Error("Project home payload is invalid");
  }

  const title = parseRequiredText(
    value.title,
    PROJECT_HOME_LIMITS.maxTitleChars,
  );

  let kind: ProjectItemKind | undefined;
  if (value.kind !== undefined) {
    if (!isOneOf<ProjectItemKind>(value.kind, PROJECT_ITEM_KINDS)) {
      throw new Error("Project home payload is invalid");
    }
    kind = value.kind;
  }

  const taskLabel = parseOptionalNullableText(
    value.taskLabel,
    PROJECT_HOME_LIMITS.maxTaskLabelChars,
  );
  const agentId = parseOptionalNullableAgentId(value.agentId);
  const seatId = parseOptionalNullableUuid(value.seatId);

  if (typeof seatId === "string") {
    const seat = seatMap.get(seatId);
    if (!seat) {
      throw new Error("Project home payload is invalid");
    }
    if (agentId && seat.agentId !== agentId) {
      throw new Error("Project home payload is invalid");
    }
  }

  let fileState: ProjectFilePresence | undefined;
  if (value.fileState !== undefined) {
    if (
      !isOneOf<ProjectFilePresence>(value.fileState, PROJECT_FILE_PRESENCES)
    ) {
      throw new Error("Project home payload is invalid");
    }
    fileState = value.fileState;
  }

  const evidenceNote = parseOptionalNullableText(
    value.evidenceNote,
    PROJECT_HOME_LIMITS.maxEvidenceNoteChars,
  );

  let openable: boolean | undefined;
  if (value.openable !== undefined) {
    if (typeof value.openable !== "boolean") {
      throw new Error("Project home payload is invalid");
    }
    openable = value.openable;
  }

  let manuallyReviewed: boolean | undefined;
  if (value.manuallyReviewed !== undefined) {
    if (typeof value.manuallyReviewed !== "boolean") {
      throw new Error("Project home payload is invalid");
    }
    manuallyReviewed = value.manuallyReviewed;
  }

  return {
    id: value.id,
    title,
    stage: value.stage,
    atMs: value.atMs,
    ...(kind !== undefined ? { kind } : {}),
    ...(taskLabel !== undefined ? { taskLabel } : {}),
    ...(agentId !== undefined ? { agentId } : {}),
    ...(seatId !== undefined ? { seatId } : {}),
    ...(fileState !== undefined ? { fileState } : {}),
    ...(evidenceNote !== undefined ? { evidenceNote } : {}),
    ...(openable !== undefined ? { openable } : {}),
    ...(manuallyReviewed !== undefined ? { manuallyReviewed } : {}),
  };
}

function parseProjectResumeSummary(
  value: unknown,
  itemMap: ReadonlyMap<string, ProjectOutcomeItem>,
): ProjectResumeSummary {
  if (
    !isPlainRecord(value) ||
    !hasRequiredAndOptionalKeys(
      value,
      ["atMs", "source"],
      ["lastCompletedItemId", "lastCompletedTitle", "nextStep", "pendingCount"],
    ) ||
    !isValidTimestampMs(value.atMs) ||
    !isOneOf(value.source, PROJECT_RESUME_SOURCES)
  ) {
    throw new Error("Project home payload is invalid");
  }

  const lastCompletedItemId = parseOptionalNullableUuid(
    value.lastCompletedItemId,
  );
  if (
    typeof lastCompletedItemId === "string" &&
    !itemMap.has(lastCompletedItemId)
  ) {
    throw new Error("Project home payload is invalid");
  }

  const lastCompletedTitle = parseOptionalNullableText(
    value.lastCompletedTitle,
    PROJECT_HOME_LIMITS.maxTitleChars,
  );
  const nextStep = parseOptionalNullableText(
    value.nextStep,
    PROJECT_HOME_LIMITS.maxNextStepChars,
  );

  let pendingCount: number | undefined;
  if (value.pendingCount !== undefined) {
    if (!isValidCount(value.pendingCount)) {
      throw new Error("Project home payload is invalid");
    }
    pendingCount = value.pendingCount;
  }

  return {
    atMs: value.atMs,
    source: value.source,
    ...(lastCompletedItemId !== undefined ? { lastCompletedItemId } : {}),
    ...(lastCompletedTitle !== undefined ? { lastCompletedTitle } : {}),
    ...(nextStep !== undefined ? { nextStep } : {}),
    ...(pendingCount !== undefined ? { pendingCount } : {}),
  };
}

function parseProjectPendingItem(
  value: unknown,
  seatMap: ReadonlyMap<string, ProjectSeat>,
  itemMap: ReadonlyMap<string, ProjectOutcomeItem>,
): ProjectPendingItem {
  if (
    !isPlainRecord(value) ||
    !hasRequiredAndOptionalKeys(
      value,
      ["id", "title", "atMs"],
      ["agentId", "seatId", "itemId"],
    ) ||
    !isLowercaseUuid(value.id) ||
    !isValidTimestampMs(value.atMs)
  ) {
    throw new Error("Project home payload is invalid");
  }

  const title = parseRequiredText(
    value.title,
    PROJECT_HOME_LIMITS.maxTitleChars,
  );
  const agentId = parseOptionalNullableAgentId(value.agentId);
  const seatId = parseOptionalNullableUuid(value.seatId);
  const itemId = parseOptionalNullableUuid(value.itemId);

  if (typeof seatId === "string") {
    const seat = seatMap.get(seatId);
    if (!seat) {
      throw new Error("Project home payload is invalid");
    }
    if (agentId && seat.agentId !== agentId) {
      throw new Error("Project home payload is invalid");
    }
  }

  // Pending items may reference currently unopenable or missing items,
  // but when the item is present in current.items its attribution must stay consistent.
  if (typeof itemId === "string") {
    const item = itemMap.get(itemId);
    if (item) {
      if (seatId && item.seatId && item.seatId !== seatId) {
        throw new Error("Project home payload is invalid");
      }
      if (agentId && item.agentId && item.agentId !== agentId) {
        throw new Error("Project home payload is invalid");
      }
    }
  }

  return {
    id: value.id,
    title,
    atMs: value.atMs,
    ...(agentId !== undefined ? { agentId } : {}),
    ...(seatId !== undefined ? { seatId } : {}),
    ...(itemId !== undefined ? { itemId } : {}),
  };
}

function parseProjectDetail(
  value: unknown,
  projectMap: ReadonlyMap<string, ProjectSummary>,
): ProjectDetail {
  if (
    !isPlainRecord(value) ||
    !hasRequiredAndOptionalKeys(
      value,
      ["id", "name", "revision", "seats", "items"],
      ["updatedAtMs", "resume", "pendingItems"],
    ) ||
    !isLowercaseUuid(value.id) ||
    !isRevisionHex64(value.revision) ||
    !Array.isArray(value.seats) ||
    !Array.isArray(value.items) ||
    value.seats.length > PROJECT_HOME_LIMITS.maxSeatsPerProject ||
    value.items.length > PROJECT_HOME_LIMITS.maxItemsPerProject
  ) {
    throw new Error("Project home payload is invalid");
  }

  const name = parseProjectName(value.name);
  const listed = projectMap.get(value.id);
  if (!listed || listed.name !== name) {
    throw new Error("Project home payload is invalid");
  }

  const updatedAtMs = parseOptionalNullableTimestamp(value.updatedAtMs);

  const seats: ProjectSeat[] = [];
  const seatMap = new Map<string, ProjectSeat>();
  for (const rawSeat of value.seats) {
    const seat = parseProjectSeat(rawSeat);
    if (seatMap.has(seat.id)) {
      throw new Error("Project home payload is invalid");
    }
    seatMap.set(seat.id, seat);
    seats.push(seat);
  }

  const items: ProjectOutcomeItem[] = [];
  const itemMap = new Map<string, ProjectOutcomeItem>();
  for (const rawItem of value.items) {
    const item = parseProjectOutcomeItem(rawItem, seatMap);
    if (itemMap.has(item.id)) {
      throw new Error("Project home payload is invalid");
    }
    itemMap.set(item.id, item);
    items.push(item);
  }

  let resume: ProjectResumeSummary | null | undefined;
  if (value.resume === null) {
    resume = null;
  } else if (value.resume !== undefined) {
    resume = parseProjectResumeSummary(value.resume, itemMap);
  }

  let pendingItems: ProjectPendingItem[] | undefined;
  if (value.pendingItems !== undefined) {
    if (
      !Array.isArray(value.pendingItems) ||
      value.pendingItems.length > PROJECT_HOME_LIMITS.maxPendingItemsPerProject
    ) {
      throw new Error("Project home payload is invalid");
    }
    pendingItems = [];
    const pendingIds = new Set<string>();
    for (const rawPending of value.pendingItems) {
      const pending = parseProjectPendingItem(rawPending, seatMap, itemMap);
      if (pendingIds.has(pending.id)) {
        throw new Error("Project home payload is invalid");
      }
      pendingIds.add(pending.id);
      pendingItems.push(pending);
    }
  }

  return {
    id: value.id,
    name,
    revision: value.revision,
    seats,
    items,
    ...(updatedAtMs !== undefined ? { updatedAtMs } : {}),
    ...(resume !== undefined ? { resume } : {}),
    ...(pendingItems !== undefined ? { pendingItems } : {}),
  };
}

function parseNativeProjectHomeView(
  value: unknown,
  options?: { allowRemovedItemId?: boolean },
): NativeProjectHomeView {
  const optionalRootKeys = options?.allowRemovedItemId
    ? ["offline", "historyTruncated", "removedItemId", "historyPage"]
    : ["offline", "historyTruncated", "historyPage"];
  if (
    !isPlainRecord(value) ||
    !hasRequiredAndOptionalKeys(
      value,
      ["projects", "current", "scope"],
      optionalRootKeys,
    ) ||
    !Array.isArray(value.projects) ||
    value.projects.length > PROJECT_HOME_LIMITS.maxProjects
  ) {
    throw new Error("Project home payload is invalid");
  }

  if (value.scope !== null && !isLowercaseUuid(value.scope)) {
    throw new Error("Project home payload is invalid");
  }
  const scope: string | null = value.scope;

  let offline: boolean | undefined;
  if (value.offline !== undefined) {
    if (typeof value.offline !== "boolean") {
      throw new Error("Project home payload is invalid");
    }
    offline = value.offline;
  }

  let historyTruncated: boolean | undefined;
  if (value.historyTruncated !== undefined) {
    if (typeof value.historyTruncated !== "boolean") {
      throw new Error("Project home payload is invalid");
    }
    historyTruncated = value.historyTruncated;
  }

  let removedItemId: string | undefined;
  if (value.removedItemId !== undefined) {
    if (!isLowercaseUuid(value.removedItemId)) {
      throw new Error("Project home payload is invalid");
    }
    removedItemId = value.removedItemId;
  }

  const projects: ProjectSummary[] = [];
  const projectMap = new Map<string, ProjectSummary>();
  for (const rawProject of value.projects) {
    const project = parseProjectSummary(rawProject);
    if (projectMap.has(project.id)) {
      throw new Error("Project home payload is invalid");
    }
    projectMap.set(project.id, project);
    projects.push(project);
  }

  const current =
    value.current === null
      ? null
      : parseProjectDetail(value.current, projectMap);

  let historyPage: ProjectHistoryPage | undefined;
  if (value.historyPage !== undefined) {
    if (
      !current ||
      historyTruncated !== true ||
      !isValidProjectHistoryPage(value.historyPage, current.items.length)
    ) {
      throw new Error("Project home payload is invalid");
    }
    historyPage = {
      offset: value.historyPage.offset,
      total: value.historyPage.total,
      limit: value.historyPage.limit,
    };
  }

  return {
    projects,
    current,
    scope,
    ...(offline !== undefined ? { offline } : {}),
    ...(historyTruncated !== undefined ? { historyTruncated } : {}),
    ...(removedItemId !== undefined ? { removedItemId } : {}),
    ...(historyPage !== undefined ? { historyPage } : {}),
  };
}

function parseNativeExportReceipt(
  value: unknown,
  expectedProjectId: string,
): ProjectExportReceipt {
  if (
    !isPlainRecord(value) ||
    !hasExactKeys(value, ["projectId", "status"]) ||
    !isLowercaseUuid(value.projectId) ||
    value.projectId !== expectedProjectId ||
    !isOneOf(value.status, EXPORT_HISTORY_STATUSES)
  ) {
    throw Object.assign(
      new Error("Project history export receipt is invalid"),
      { code: PROJECT_HOME_INVALID_RECEIPT_CODE },
    );
  }
  return {
    projectId: value.projectId,
    status: value.status,
  };
}

function cloneView(view: NativeProjectHomeView): NativeProjectHomeView {
  return {
    scope: view.scope,
    ...(view.offline !== undefined ? { offline: view.offline } : {}),
    ...(view.historyTruncated !== undefined
      ? { historyTruncated: view.historyTruncated }
      : {}),
    ...(view.removedItemId !== undefined
      ? { removedItemId: view.removedItemId }
      : {}),
    ...(view.historyPage !== undefined
      ? { historyPage: { ...view.historyPage } }
      : {}),
    projects: view.projects.map((project) => ({ ...project })),
    current: view.current
      ? {
          ...view.current,
          seats: view.current.seats.map((seat) => ({
            ...seat,
            ...(seat.capabilities
              ? { capabilities: [...seat.capabilities] }
              : {}),
          })),
          items: view.current.items.map((item) => ({ ...item })),
          ...(view.current.resume !== undefined
            ? {
                resume: view.current.resume ? { ...view.current.resume } : null,
              }
            : {}),
          ...(view.current.pendingItems !== undefined
            ? {
                pendingItems: view.current.pendingItems.map((pending) => ({
                  ...pending,
                })),
              }
            : {}),
        }
      : null,
  };
}

function stripRemovedItemId(
  view: NativeProjectHomeView,
): NativeProjectHomeView {
  if (view.removedItemId === undefined) return view;
  const copy = cloneView(view);
  delete copy.removedItemId;
  return copy;
}

function isSameRevisionCrossPageReturn(
  baseView: NativeProjectHomeView,
  baseCurrent: ProjectDetail,
  parsed: NativeProjectHomeView,
  parsedCurrent: ProjectDetail,
): boolean {
  if (
    !baseView.historyPage ||
    baseView.historyPage.offset === 0 ||
    !parsed.historyPage ||
    parsed.historyPage.offset !== 0
  ) {
    return false;
  }
  return (
    parsed.scope === baseView.scope &&
    parsed.historyPage.total === baseView.historyPage.total &&
    parsedCurrent.id === baseCurrent.id &&
    parsedCurrent.name === baseCurrent.name &&
    parsedCurrent.updatedAtMs === baseCurrent.updatedAtMs &&
    parsedCurrent.resume?.atMs === baseCurrent.resume?.atMs &&
    parsedCurrent.resume?.nextStep === baseCurrent.resume?.nextStep &&
    parsedCurrent.resume?.source === baseCurrent.resume?.source
  );
}

function normalizeCreateProjectName(name: string): string {
  if (typeof name !== "string" || hasControlChar(name)) {
    throw new Error("Project name is invalid");
  }
  const trimmed = name.trim();
  const chars = countUnicodeChars(trimmed);
  if (chars < 1 || chars > PROJECT_NAME_MAX_LENGTH) {
    throw new Error("Project name is invalid");
  }
  return trimmed;
}

export function createProjectHomePort(): ProjectHomePort {
  let authoritativeView: NativeProjectHomeView | null = null;
  let requestSeq = 0;
  let committedViewSeq = 0;
  let latestMutationSeq = 0;
  let inFlightMutation = false;

  return {
    read: async (projectId?: string): Promise<ProjectHomeView> => {
      let targetProjectId: string | null = null;
      if (projectId !== undefined) {
        if (!isLowercaseUuid(projectId)) {
          throw new Error("Project home request is invalid");
        }
        if (
          authoritativeView?.current &&
          authoritativeView.current.id !== projectId
        ) {
          throw new Error("Project home request is invalid");
        }
        targetProjectId = projectId;
      }

      const seq = ++requestSeq;
      let raw: unknown;
      try {
        const pending = invoke<unknown>("read_workbench_project", {
          request: {
            projectId: targetProjectId,
          },
        });
        raw = await (authoritativeView === null && targetProjectId === null
          ? initialRead(pending)
          : pending);
      } catch {
        throw new Error("Project home read failed");
      }

      const parsed = parseNativeProjectHomeView(raw);
      if (parsed.historyPage !== undefined && parsed.historyPage.offset !== 0) {
        throw new Error("Project home payload is invalid");
      }
      if (
        targetProjectId !== null &&
        (!parsed.current || parsed.current.id !== targetProjectId)
      ) {
        throw new Error("Project home readback mismatch");
      }
      if (seq < committedViewSeq || seq < latestMutationSeq) {
        throw new Error("Project home response is stale");
      }

      committedViewSeq = seq;
      authoritativeView = parsed;
      return cloneView(parsed);
    },

    readPage: async (offset: number): Promise<ProjectHomeView> => {
      const baseView = authoritativeView;
      const baseCurrent = baseView?.current;
      if (!baseView || !baseCurrent) {
        throw new Error("Project home state is not loaded");
      }
      if (inFlightMutation) {
        throw new Error("Project home mutation is already in flight");
      }
      if (
        typeof offset !== "number" ||
        !Number.isSafeInteger(offset) ||
        Object.is(offset, -0) ||
        offset < 0 ||
        offset % PROJECT_HISTORY_PAGE_LIMIT !== 0 ||
        !baseView.historyPage ||
        offset >= baseView.historyPage.total
      ) {
        throw new Error("Project home request is invalid");
      }

      const scope = baseView.scope;
      const projectId = baseCurrent.id;
      const revision = baseCurrent.revision;
      const expectedTotal = baseView.historyPage.total;
      const seq = ++requestSeq;
      const capturedMutationSeq = latestMutationSeq;

      let raw: unknown;
      let invokeOutcome: "ok" | "stale" | "failed" = "ok";
      try {
        raw = await invoke<unknown>("read_workbench_history_page", {
          request: {
            scope,
            projectId,
            revision,
            offset,
          },
        });
      } catch (error) {
        invokeOutcome = isProjectHomeStaleError(error) ? "stale" : "failed";
      }
      if (invokeOutcome === "stale") {
        throw Object.assign(new Error("Project history page is stale"), {
          code: PROJECT_HOME_STALE_CODE,
        });
      }
      if (invokeOutcome !== "ok") {
        throw new Error("Project history page read failed");
      }

      const parsed = parseNativeProjectHomeView(raw);
      if (
        !parsed.current ||
        parsed.current.id !== projectId ||
        parsed.scope !== scope
      ) {
        throw new Error("Project history page readback mismatch");
      }
      if (parsed.current.revision !== revision) {
        throw Object.assign(
          new Error("Project history page revision mismatch"),
          {
            code: PROJECT_HOME_STALE_CODE,
          },
        );
      }
      if (
        !parsed.historyPage ||
        parsed.historyPage.offset !== offset ||
        parsed.historyPage.total !== expectedTotal
      ) {
        throw new Error("Project history page readback mismatch");
      }
      if (
        seq < committedViewSeq ||
        seq < latestMutationSeq ||
        latestMutationSeq !== capturedMutationSeq ||
        authoritativeView?.scope !== scope ||
        authoritativeView?.current?.id !== projectId ||
        authoritativeView?.current?.revision !== revision
      ) {
        throw new Error("Project home response is stale");
      }

      committedViewSeq = seq;
      authoritativeView = parsed;
      return cloneView(parsed);
    },

    create: async (name: string): Promise<ProjectHomeView> => {
      if (!authoritativeView) {
        throw new Error("Project home state is not loaded");
      }
      if (inFlightMutation) {
        throw new Error("Project home mutation is already in flight");
      }
      if (
        authoritativeView.projects.length >= PROJECT_HOME_LIMITS.maxProjects
      ) {
        throw new Error("Project limit reached");
      }
      const trimmedName = normalizeCreateProjectName(name);
      const requestId = crypto.randomUUID();
      if (!isLowercaseUuid(requestId)) {
        throw new Error("Project home request is invalid");
      }

      const baseView = authoritativeView;
      const scope = baseView.scope;
      const revision = baseView.current?.revision ?? null;
      const seq = ++requestSeq;
      latestMutationSeq = seq;
      inFlightMutation = true;

      let raw: unknown;
      try {
        try {
          raw = await invoke<unknown>("create_workbench_project", {
            request: {
              name: trimmedName,
              requestId,
              scope,
              revision,
            },
          });
        } catch {
          throw new Error("Project creation failed");
        }
      } finally {
        inFlightMutation = false;
      }

      const parsed = parseNativeProjectHomeView(raw);
      if (
        !parsed.current ||
        parsed.current.name !== trimmedName ||
        (parsed.historyPage !== undefined && parsed.historyPage.offset !== 0) ||
        baseView.projects.some(
          (project) => project.id === parsed.current?.id,
        ) ||
        (baseView.current &&
          parsed.current.revision === baseView.current.revision)
      ) {
        throw new Error("Project creation readback mismatch");
      }
      if (seq < committedViewSeq || seq < latestMutationSeq) {
        throw new Error("Project home response is stale");
      }

      committedViewSeq = seq;
      authoritativeView = parsed;
      return cloneView(parsed);
    },

    select: async (projectId: string): Promise<ProjectHomeView> => {
      if (!authoritativeView) {
        throw new Error("Project home state is not loaded");
      }
      if (inFlightMutation) {
        throw new Error("Project home mutation is already in flight");
      }
      if (
        !isLowercaseUuid(projectId) ||
        !authoritativeView.projects.some((project) => project.id === projectId)
      ) {
        throw new Error("Project home request is invalid");
      }

      const baseView = authoritativeView;
      const scope = baseView.scope;
      const revision = baseView.current?.revision ?? null;
      const seq = ++requestSeq;
      latestMutationSeq = seq;
      inFlightMutation = true;

      let raw: unknown;
      try {
        try {
          raw = await invoke<unknown>("select_workbench_project", {
            request: {
              projectId,
              scope,
              revision,
            },
          });
        } catch {
          throw new Error("Project selection failed");
        }
      } finally {
        inFlightMutation = false;
      }

      const parsed = parseNativeProjectHomeView(raw);
      if (
        !parsed.current ||
        parsed.current.id !== projectId ||
        (parsed.historyPage !== undefined && parsed.historyPage.offset !== 0)
      ) {
        throw new Error("Project selection readback mismatch");
      }
      if (
        baseView.current &&
        baseView.current.id === projectId &&
        parsed.current.revision === baseView.current.revision &&
        !isEqualProjectDetail(baseView.current, parsed.current) &&
        !isSameRevisionCrossPageReturn(
          baseView,
          baseView.current,
          parsed,
          parsed.current,
        )
      ) {
        throw new Error("Project selection readback mismatch");
      }
      if (seq < committedViewSeq || seq < latestMutationSeq) {
        throw new Error("Project home response is stale");
      }

      committedViewSeq = seq;
      authoritativeView = parsed;
      return cloneView(parsed);
    },

    removeIndex: async (
      request: RemoveProjectIndexRequest,
    ): Promise<ProjectHomeView> => {
      const baseView = authoritativeView;
      const baseCurrent = baseView?.current;
      if (!baseView || !baseCurrent) {
        throw new Error("Project home state is not loaded");
      }
      if (inFlightMutation) {
        throw new Error("Project home mutation is already in flight");
      }
      const targetItem =
        isPlainRecord(request) && isLowercaseUuid(request.itemId)
          ? baseCurrent.items.find((item) => item.id === request.itemId)
          : undefined;
      if (
        !isPlainRecord(request) ||
        !hasExactKeys(request, ["projectId", "itemId", "revision"]) ||
        !isLowercaseUuid(request.projectId) ||
        !isLowercaseUuid(request.itemId) ||
        !isRevisionHex64(request.revision) ||
        request.projectId !== baseCurrent.id ||
        request.revision !== baseCurrent.revision ||
        !targetItem ||
        !canRemoveProjectOutcomeIndex(targetItem)
      ) {
        throw new Error("Project home request is invalid");
      }

      const scope = baseView.scope;
      const revision = baseCurrent.revision;
      const seq = ++requestSeq;
      latestMutationSeq = seq;
      inFlightMutation = true;

      let raw: unknown;
      try {
        try {
          raw = await invoke<unknown>("remove_workbench_index", {
            request: {
              projectId: request.projectId,
              itemId: request.itemId,
              scope,
              revision,
            },
          });
        } catch {
          throw new Error("Project index removal failed");
        }
      } finally {
        inFlightMutation = false;
      }

      const parsed = parseNativeProjectHomeView(raw, {
        allowRemovedItemId: true,
      });
      if (
        !parsed.current ||
        parsed.current.id !== request.projectId ||
        parsed.current.revision === revision ||
        parsed.removedItemId !== request.itemId ||
        (parsed.historyPage !== undefined && parsed.historyPage.offset !== 0) ||
        parsed.current.items.some((item) => item.id === request.itemId)
      ) {
        throw new Error("Project index removal readback mismatch");
      }
      if (seq < committedViewSeq || seq < latestMutationSeq) {
        throw new Error("Project home response is stale");
      }

      committedViewSeq = seq;
      authoritativeView = stripRemovedItemId(parsed);
      return cloneView(parsed);
    },

    saveNextStep: async (
      request: SaveProjectNextStepRequest,
    ): Promise<ProjectHomeView> => {
      const baseView = authoritativeView;
      const baseCurrent = baseView?.current;
      if (!baseView || !baseCurrent) {
        throw new Error("Project home state is not loaded");
      }
      if (inFlightMutation) {
        throw new Error("Project home mutation is already in flight");
      }
      if (
        !isPlainRecord(request) ||
        !hasExactKeys(request, ["projectId", "nextStep", "revision"]) ||
        !isLowercaseUuid(request.projectId) ||
        !isRevisionHex64(request.revision) ||
        request.projectId !== baseCurrent.id ||
        request.revision !== baseCurrent.revision
      ) {
        throw new Error("Project home request is invalid");
      }

      const trimmedNextStep = normalizeProjectNextStep(request.nextStep);
      if (!trimmedNextStep) {
        throw new Error("Project next step is invalid");
      }

      const scope = baseView.scope;
      const revision = baseCurrent.revision;
      const seq = ++requestSeq;
      latestMutationSeq = seq;
      inFlightMutation = true;

      let raw: unknown;
      try {
        try {
          raw = await invoke<unknown>("save_workbench_next_step", {
            request: {
              projectId: request.projectId,
              nextStep: trimmedNextStep,
              scope,
              revision,
            },
          });
        } catch {
          throw new Error("Project next step save failed");
        }
      } finally {
        inFlightMutation = false;
      }

      const parsed = parseNativeProjectHomeView(raw);
      if (
        !parsed.current ||
        parsed.current.id !== request.projectId ||
        parsed.current.resume?.nextStep !== trimmedNextStep ||
        (parsed.historyPage !== undefined && parsed.historyPage.offset !== 0)
      ) {
        throw new Error("Project next step readback mismatch");
      }
      if (
        parsed.current.revision === revision &&
        !isEqualProjectDetail(baseCurrent, parsed.current) &&
        !isSameRevisionCrossPageReturn(
          baseView,
          baseCurrent,
          parsed,
          parsed.current,
        )
      ) {
        throw new Error("Project next step readback mismatch");
      }
      if (seq < committedViewSeq || seq < latestMutationSeq) {
        throw new Error("Project home response is stale");
      }

      committedViewSeq = seq;
      authoritativeView = parsed;
      return cloneView(parsed);
    },

    openItem: async (
      projectId: string,
      itemId: string,
    ): Promise<ProjectOutcomeContent> => {
      if (!authoritativeView?.current) {
        throw new Error("Project home state is not loaded");
      }
      if (
        !isLowercaseUuid(projectId) ||
        !isLowercaseUuid(itemId) ||
        projectId !== authoritativeView.current.id
      ) {
        throw new Error("Project home request is invalid");
      }
      const targetItem = authoritativeView.current.items.find(
        (item) => item.id === itemId,
      );
      if (
        !targetItem ||
        targetItem.fileState === "missing" ||
        targetItem.openable === false
      ) {
        throw new Error("Project home request is invalid");
      }

      const scope = authoritativeView.scope;
      const revision = authoritativeView.current.revision;
      const capturedOffset = authoritativeView.historyPage?.offset;
      const capturedMutationSeq = latestMutationSeq;

      let raw: unknown;
      try {
        raw = await invoke<unknown>("read_workbench_outcome", {
          request: {
            projectId,
            itemId,
            scope,
            revision,
          },
        });
      } catch {
        throw new Error("Project outcome open failed");
      }

      const parsed = parseProjectOutcomeContent(raw, projectId, itemId);
      if (!parsed) {
        throw new Error("Project outcome payload is invalid");
      }
      if (
        latestMutationSeq !== capturedMutationSeq ||
        authoritativeView?.current?.id !== projectId ||
        authoritativeView?.current?.revision !== revision ||
        authoritativeView?.historyPage?.offset !== capturedOffset
      ) {
        throw new Error("Project outcome response is stale");
      }
      return parsed;
    },

    exportHistory: async (projectId: string): Promise<ProjectExportReceipt> => {
      if (!authoritativeView?.current) {
        throw Object.assign(new Error("Project home state is not loaded"), {
          code: PROJECT_HOME_NOT_WRITTEN_CODE,
        });
      }
      if (
        !isLowercaseUuid(projectId) ||
        projectId !== authoritativeView.current.id
      ) {
        throw Object.assign(new Error("Project home request is invalid"), {
          code: PROJECT_HOME_NOT_WRITTEN_CODE,
        });
      }

      const scope = authoritativeView.scope;
      const revision = authoritativeView.current.revision;
      const capturedMutationSeq = latestMutationSeq;

      let raw: unknown;
      let invokeOutcome:
        | "ok"
        | "cancelled"
        | "pending_verification"
        | "not_written"
        | "failed" = "ok";
      try {
        raw = await invoke<unknown>("export_workbench_history", {
          request: {
            projectId,
            scope,
            revision,
          },
        });
      } catch (error) {
        if (isProjectHomeCancelledError(error)) {
          invokeOutcome = "cancelled";
        } else if (isProjectHomePendingVerificationError(error)) {
          invokeOutcome = "pending_verification";
        } else if (isProjectHomeExportNotWrittenError(error)) {
          invokeOutcome = "not_written";
        } else {
          invokeOutcome = "failed";
        }
      }
      const isStale =
        latestMutationSeq !== capturedMutationSeq ||
        authoritativeView?.current?.id !== projectId ||
        authoritativeView?.current?.revision !== revision;
      if (invokeOutcome !== "ok") {
        if (isStale) {
          throw new Error("Project history export response is stale");
        }
        if (invokeOutcome === "cancelled") {
          throw Object.assign(new Error("Project history export cancelled"), {
            code: PROJECT_HOME_CANCELLED_CODE,
          });
        }
        if (invokeOutcome === "pending_verification") {
          throw Object.assign(
            new Error("Project history export pending verification"),
            {
              code: PROJECT_HOME_PENDING_VERIFICATION_CODE,
            },
          );
        }
        if (invokeOutcome === "not_written") {
          throw Object.assign(
            new Error("Project history export did not write"),
            {
              code: PROJECT_HOME_NOT_WRITTEN_CODE,
            },
          );
        }
        throw new Error("Project history export failed");
      }

      if (isStale) {
        throw new Error("Project history export response is stale");
      }
      return parseNativeExportReceipt(raw, projectId);
    },
  };
}
