import { contextApproval, type ContextApproval } from "./workbench-context";
import { AGENT_CATALOG_IDS, type AgentCatalogId } from "./directory";

import { isValidUuid } from "./workbench-scope";
export { isValidUuid };

/** Maximum budget (ms) to initiate read-only local environment probing on first-use mount (#510 AC-5A). */
export const FIRST_USE_PROBE_START_BUDGET_MS = 300 as const;

export const FIRST_USE_ENVIRONMENTS = [
  "ready",
  "missing_account",
  "not_installed",
  "offline",
] as const;

export type FirstUseEnvironmentState = (typeof FIRST_USE_ENVIRONMENTS)[number];

export type FirstUseProbePhase =
  | "probing"
  | FirstUseEnvironmentState
  | "unconfirmed";

export type FirstUseBillingSource =
  | "existing_live_config"
  | "official_account"
  | "personal_api_key"
  | "custom_gateway"
  | "local_model";

export const WORKBENCH_SOURCE_BILLING_SOURCES = [
  "personal_api_key",
  "custom_gateway",
  "local_model",
] as const;

export type WorkbenchSourceBillingSource =
  (typeof WORKBENCH_SOURCE_BILLING_SOURCES)[number];

export const WORKBENCH_TASK_ENVIRONMENTS = ["ready", "offline"] as const;

export type WorkbenchTaskEnvironment =
  (typeof WORKBENCH_TASK_ENVIRONMENTS)[number];

export const WORKBENCH_REVIEW_BILLING_SOURCES = [
  "personal_api_key",
  "custom_gateway",
] as const;

export type WorkbenchReviewBillingSource =
  (typeof WORKBENCH_REVIEW_BILLING_SOURCES)[number];

export interface FirstUseModelEndpointSummary {
  readonly agentId: AgentCatalogId;
  readonly displayName: string;
  readonly modelId: string | null;
  readonly baseUrl: string | null;
  readonly summary: string;
  readonly billingSource: FirstUseBillingSource;
  /** Non-secret human-readable billing disclosure shown before any explicit send. */
  readonly billingDisclosure: string;
  /** Confirmed loopback/local model endpoint (usable when network is offline). */
  readonly isLocalModel: boolean;
}

/**
 * Verified native direct-dispatch source returned by `get_workbench_source()`.
 * Phase 1 only admits verified Codex BYOK / custom gateway / local model endpoints.
 */
export interface WorkbenchSourceSummary extends FirstUseModelEndpointSummary {
  readonly agentId: "codex";
  readonly billingSource: WorkbenchSourceBillingSource;
  readonly revision: string;
}

export interface WorkbenchTaskSubmitRequest {
  readonly context?: ContextApproval;
  readonly requestId: string;
  readonly promptText: string;
  readonly sourceRevision: string;
  readonly explicitUserDispatch: true;
  readonly interactiveAtMs: number;
  readonly environment: WorkbenchTaskEnvironment;
}

export interface WorkbenchTaskCompletedResult {
  readonly status: "completed";
  readonly outputText: string;
  readonly modelUsed: string;
  readonly billingDisclosure: string;
  readonly deliveredAtMs: number;
}

export interface WorkbenchReview {
  readonly requestId: string;
  readonly interactiveAtMs: number;
  readonly environment: WorkbenchTaskEnvironment;
  readonly agentId: "codex";
  readonly modelLabel: string;
  readonly billingSource: WorkbenchReviewBillingSource;
  readonly billingDisclosure: string;
  readonly completed: WorkbenchTaskCompletedResult | null;
}

export interface WorkbenchReviewAcknowledgeRequest {
  readonly requestId: string;
  readonly explicitUserReview: true;
}

export interface WorkbenchReviewAcknowledgeResult {
  readonly requestId: string;
  readonly acknowledged: true;
}

export interface FirstUseTaskDeliveryRequest {
  readonly requestId: string;
  readonly promptText: string;
  readonly target: FirstUseModelEndpointSummary;
  /** Enforces explicit user-triggered dispatch only; never auto-sent on mount or typing. */
  readonly explicitUserDispatch: true;
  readonly offlineMode: boolean;
}

export type FirstUseTaskDeliveryResult =
  | WorkbenchTaskCompletedResult
  | {
      readonly status: "unavailable";
      readonly reason:
        | "port_unwired"
        | "offline_requires_local_model"
        | "auth_required"
        | "cancelled";
      readonly userMessage: string;
    }
  | {
      readonly status: "failed";
      readonly userMessage: string;
    };

/**
 * Narrow injectable delivery port for isolated component tests.
 * Real desktop delivery uses `FeaturePorts.workbenchTask`.
 */
export interface FirstUseTaskDeliveryPort {
  submitTask(
    request: FirstUseTaskDeliveryRequest,
    signal?: AbortSignal,
  ): Promise<FirstUseTaskDeliveryResult>;
}

export interface FirstUseDraftSnapshot {
  readonly content: string;
  readonly updatedAtMs: number;
  readonly preferredAgentId: AgentCatalogId | null;
}

export interface WorkbenchDraftRecord {
  readonly draft: FirstUseDraftSnapshot | null;
  readonly revision: string | null;
}

export interface WorkbenchDraftSaveResult extends WorkbenchDraftRecord {
  readonly draft: FirstUseDraftSnapshot;
  readonly revision: string;
}

export interface WorkbenchDraftClearResult extends WorkbenchDraftRecord {
  readonly draft: null;
  readonly revision: string;
}

export interface WorkbenchDraftSaveRequest {
  readonly expectedRevision: string | null;
  readonly draft: FirstUseDraftSnapshot;
}

export interface WorkbenchDraftClearRequest {
  readonly expectedRevision: string | null;
}

export interface WorkbenchTaskLookupRequest {
  readonly requestId: string;
}

/**
 * Narrow injectable draft storage port for isolated component tests.
 * User draft text is never written to window.localStorage, logs, or analytics.
 */
export interface FirstUseDraftStoragePort {
  loadDraft(): Promise<FirstUseDraftSnapshot | null>;
  saveDraft(snapshot: FirstUseDraftSnapshot): Promise<void>;
  clearDraft(): Promise<void>;
}

export interface WorkbenchRealTaskConfirmedMetricRequest {
  readonly type: "real_task_confirmed";
  readonly requestId: string;
  readonly environment: FirstUseEnvironmentState;
  readonly interactiveAtMs: number;
  readonly confirmedAtMs: number;
}

export interface WorkbenchFirstUseObservationRequest {
  readonly environment: FirstUseEnvironmentState;
  readonly interactiveAtMs: number;
}

export interface WorkbenchFirstUseSample {
  readonly kind: "real";
  readonly environment: FirstUseEnvironmentState;
  readonly completed: boolean;
  readonly elapsedMs: number | null;
  readonly reusedWithin7Days: boolean | null;
}

export interface FirstUseInteractiveEvent {
  readonly type: "canvas_interactive";
  readonly atMs: number;
  readonly probeStartedWithinMs: number;
}

export interface FirstUseRealTaskConfirmedEvent {
  readonly type: "real_task_confirmed";
  readonly kind: "real";
  readonly environment: FirstUseEnvironmentState;
  readonly interactiveAtMs: number;
  readonly confirmedAtMs: number;
  readonly elapsedMs: number;
  readonly agentId: AgentCatalogId;
  readonly billingSource: FirstUseBillingSource;
}

export interface FirstUseSampleDemoEvent {
  readonly type: "sample_demo_viewed";
  readonly kind: "sample_demo";
  readonly environment: FirstUseEnvironmentState | "unconfirmed" | "probing";
  readonly sampleId: string;
  readonly atMs: number;
}

export type FirstUseMetricEvent =
  | FirstUseInteractiveEvent
  | FirstUseRealTaskConfirmedEvent
  | FirstUseSampleDemoEvent;

/**
 * Metadata-only metrics sink (#510 AC-5E).
 * Must never receive user draft text, model output text, secrets, or paths.
 */
export interface FirstUseMetricsSink {
  record(event: FirstUseMetricEvent): void | Promise<void>;
}

/**
 * Strictly in-canvas UTF-16 text range for in-workbench selection rewrite boundary.
 * Never captures cross-application or OS-level selection/clipboard state.
 */
export interface CanvasTextSelectionRange {
  readonly surface: "draft_editor" | "real_result";
  readonly start: number;
  readonly end: number;
}

export interface SelectionRewriteHostProps {
  readonly text: string;
  readonly selection: CanvasTextSelectionRange | null;
  readonly canDispatchRealRewrite: boolean;
  readonly isSampleMode: boolean;
  readonly onApplyRangeReplacement: (
    range: CanvasTextSelectionRange,
    replacementText: string,
  ) => void;
}

export interface FirstUseNetworkMonitor {
  isOnline(): boolean;
  subscribe(listener: (online: boolean) => void): () => void;
}

export interface FirstUseClock {
  now(): number;
}

/** Local workbench only. No window, focus or provider authority comes from JS. */
export interface SaveRequest {
  text: string;
  documentRevision: number;
  acknowledgePendingId?: string;
}

interface SelectionRange {
  documentRevision: number;
  start: number;
  end: number;
}

export interface SelectionRequest extends SelectionRange {
  text: string;
}

interface DraftVersion {
  draftId: string;
  draftVersion: number;
}

export type ConfirmRequest = SelectionRange & DraftVersion;

export interface ReplaceRequest extends ConfirmRequest {
  actionId: string;
}

export interface UndoRequest {
  documentRevision: number;
  actionId: string;
  replaceActionId: string;
}

export interface Review extends DraftVersion {
  documentRevision: number;
  original: string;
  model: string;
  billing: string;
}

export interface Snapshot {
  text: string;
  documentRevision: number;
  draft: (DraftVersion & { original: string; proposed: string }) | null;
  receipt: {
    kind: "replace" | "undo";
    actionId: string;
    confirmedVersion: number;
  } | null;
  pendingId: string | null;
}

export const REWRITE_ERRORS = [
  "unsafe_input",
  "not_focused",
  "invalid_selection",
  "too_long",
  "stale",
  "expired",
  "source_changed",
  "unavailable",
  "offline",
  "needs_auth",
  "failed",
  "pending_verification",
  "storage",
  "invalid_result",
] as const;

export type RewriteError = (typeof REWRITE_ERRORS)[number];

export interface NativeSelectionRewritePort {
  read(): Promise<Snapshot>;
  save(request: SaveRequest): Promise<Snapshot>;
  prepare(request: SelectionRequest): Promise<Review>;
  generate(request: ConfirmRequest): Promise<Snapshot>;
  replace(request: ReplaceRequest): Promise<Snapshot>;
  undo(request: UndoRequest): Promise<Snapshot>;
}

export interface SelectionRewritePort extends NativeSelectionRewritePort {
  copy(text: string): Promise<void>;
}

export interface WorkbenchTaskPort {
  readonly isProjectBound?: boolean;
  getSource(): Promise<WorkbenchSourceSummary | null>;
  submitTask(
    request: WorkbenchTaskSubmitRequest,
  ): Promise<WorkbenchTaskCompletedResult>;
  lookupResult(requestId: string): Promise<WorkbenchTaskCompletedResult | null>;
  readReview(): Promise<WorkbenchReview | null>;
  acknowledgeReview(requestId: string): Promise<void>;
  getDraft(): Promise<WorkbenchDraftRecord>;
  saveDraft(
    request: WorkbenchDraftSaveRequest,
  ): Promise<WorkbenchDraftSaveResult>;
  clearDraft(
    request: WorkbenchDraftClearRequest,
  ): Promise<WorkbenchDraftClearResult>;
  recordMetric(request: WorkbenchRealTaskConfirmedMetricRequest): Promise<null>;
  observeFirstUse?(request: WorkbenchFirstUseObservationRequest): Promise<null>;
  readFirstUseSample?(): Promise<WorkbenchFirstUseSample | null>;
  selectionRewrite: NativeSelectionRewritePort;
  forProject(scope: string): WorkbenchTaskPort;
}

export type ParseOutcome<T, E extends RewriteError = RewriteError> =
  | { readonly ok: true; readonly value: T }
  | { readonly ok: false; readonly error: E };

function isPlainRecord(value: unknown): value is Record<string, unknown> {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    return false;
  }
  const proto: unknown = Object.getPrototypeOf(value);
  return proto === Object.prototype || proto === null;
}

function hasExactOwnKeys(
  record: Record<string, unknown>,
  expectedKeys: readonly string[],
): boolean {
  const actual = Object.keys(record);
  if (actual.length !== expectedKeys.length) return false;
  return expectedKeys.every((key) =>
    Object.prototype.hasOwnProperty.call(record, key),
  );
}

function isNonNegativeSafeInt(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

function isPositiveSafeInt(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value > 0;
}

function isNonEmptyTrimmedString(value: unknown): value is string {
  return typeof value === "string" && value.trim().length > 0;
}

function isOneOf<T extends string>(
  value: unknown,
  candidates: readonly T[],
): value is T {
  return typeof value === "string" && candidates.some((item) => item === value);
}

export function extractRewriteErrorCode(error: unknown): RewriteError | null {
  if (typeof error === "string") {
    const trimmed = error.trim();
    return REWRITE_ERRORS.find((code) => code === trimmed) ?? null;
  }
  if (error instanceof Error) {
    const trimmed = error.message.trim();
    return REWRITE_ERRORS.find((code) => code === trimmed) ?? null;
  }
  if (isPlainRecord(error)) {
    if (typeof error.code === "string") {
      const trimmed = error.code.trim();
      const matched = REWRITE_ERRORS.find((code) => code === trimmed);
      if (matched) return matched;
    }
    if (typeof error.message === "string") {
      const trimmed = error.message.trim();
      const matched = REWRITE_ERRORS.find((code) => code === trimmed);
      if (matched) return matched;
    }
  }
  return null;
}

const WORKBENCH_SOURCE_KEYS = [
  "agentId",
  "displayName",
  "modelId",
  "baseUrl",
  "summary",
  "billingSource",
  "billingDisclosure",
  "isLocalModel",
  "revision",
] as const;

export function parseWorkbenchSourceResult(
  value: unknown,
): ParseOutcome<WorkbenchSourceSummary | null, "invalid_result"> {
  if (value === null) {
    return { ok: true, value: null };
  }
  if (!isPlainRecord(value) || !hasExactOwnKeys(value, WORKBENCH_SOURCE_KEYS)) {
    return { ok: false, error: "invalid_result" };
  }
  if (
    value.agentId !== "codex" ||
    !isNonEmptyTrimmedString(value.displayName) ||
    (value.modelId !== null && !isNonEmptyTrimmedString(value.modelId)) ||
    (value.baseUrl !== null && !isNonEmptyTrimmedString(value.baseUrl)) ||
    typeof value.summary !== "string" ||
    !isOneOf(value.billingSource, WORKBENCH_SOURCE_BILLING_SOURCES) ||
    !isNonEmptyTrimmedString(value.billingDisclosure) ||
    typeof value.isLocalModel !== "boolean" ||
    (value.billingSource === "local_model" && !value.isLocalModel) ||
    !isNonEmptyTrimmedString(value.revision)
  ) {
    return { ok: false, error: "invalid_result" };
  }
  return {
    ok: true,
    value: {
      agentId: "codex",
      displayName: value.displayName,
      modelId: value.modelId,
      baseUrl: value.baseUrl,
      summary: value.summary,
      billingSource: value.billingSource,
      billingDisclosure: value.billingDisclosure,
      isLocalModel: value.isLocalModel,
      revision: value.revision,
    },
  };
}

const WORKBENCH_SUBMIT_REQUEST_KEYS = [
  "requestId",
  "promptText",
  "sourceRevision",
  "explicitUserDispatch",
  "interactiveAtMs",
  "environment",
] as const;

export function sanitizeWorkbenchTaskSubmitRequest(
  request: WorkbenchTaskSubmitRequest,
): ParseOutcome<WorkbenchTaskSubmitRequest, "unsafe_input" | "stale"> {
  if (
    !isPlainRecord(request) ||
    !hasExactOwnKeys(
      request,
      request.context === undefined
        ? WORKBENCH_SUBMIT_REQUEST_KEYS
        : [...WORKBENCH_SUBMIT_REQUEST_KEYS, "context"],
    )
  ) {
    return { ok: false, error: "unsafe_input" };
  }
  if (
    !isValidUuid(request.requestId) ||
    typeof request.promptText !== "string" ||
    request.promptText.trim().length === 0 ||
    request.explicitUserDispatch !== true ||
    !isPositiveSafeInt(request.interactiveAtMs) ||
    !isOneOf(request.environment, WORKBENCH_TASK_ENVIRONMENTS)
  ) {
    return { ok: false, error: "unsafe_input" };
  }
  const context =
    request.context === undefined
      ? null
      : contextApproval.safeParse(request.context);
  if (context && !context.success) return { ok: false, error: "unsafe_input" };
  if (!isNonEmptyTrimmedString(request.sourceRevision)) {
    return { ok: false, error: "stale" };
  }
  return {
    ok: true,
    value: {
      requestId: request.requestId,
      promptText: request.promptText,
      sourceRevision: request.sourceRevision,
      ...(context?.success ? { context: context.data } : {}),
      explicitUserDispatch: true,
      interactiveAtMs: request.interactiveAtMs,
      environment: request.environment,
    },
  };
}

const WORKBENCH_COMPLETED_KEYS = [
  "status",
  "outputText",
  "modelUsed",
  "billingDisclosure",
  "deliveredAtMs",
] as const;

export function parseWorkbenchTaskCompletedResult(
  value: unknown,
): ParseOutcome<WorkbenchTaskCompletedResult, "invalid_result"> {
  if (
    !isPlainRecord(value) ||
    !hasExactOwnKeys(value, WORKBENCH_COMPLETED_KEYS)
  ) {
    return { ok: false, error: "invalid_result" };
  }
  if (
    value.status !== "completed" ||
    typeof value.outputText !== "string" ||
    value.outputText.length === 0 ||
    !isNonEmptyTrimmedString(value.modelUsed) ||
    !isNonEmptyTrimmedString(value.billingDisclosure) ||
    !isNonNegativeSafeInt(value.deliveredAtMs)
  ) {
    return { ok: false, error: "invalid_result" };
  }
  return {
    ok: true,
    value: {
      status: "completed",
      outputText: value.outputText,
      modelUsed: value.modelUsed,
      billingDisclosure: value.billingDisclosure,
      deliveredAtMs: value.deliveredAtMs,
    },
  };
}

export function parseNullableWorkbenchTaskCompletedResult(
  value: unknown,
): ParseOutcome<WorkbenchTaskCompletedResult | null, "invalid_result"> {
  if (value === null) {
    return { ok: true, value: null };
  }
  return parseWorkbenchTaskCompletedResult(value);
}

export function sanitizeWorkbenchTaskLookupRequest(
  requestId: string,
): ParseOutcome<WorkbenchTaskLookupRequest, "unsafe_input"> {
  if (!isValidUuid(requestId)) {
    return { ok: false, error: "unsafe_input" };
  }
  return { ok: true, value: { requestId } };
}

const WORKBENCH_REVIEW_KEYS = [
  "requestId",
  "interactiveAtMs",
  "environment",
  "agentId",
  "modelLabel",
  "billingSource",
  "billingDisclosure",
  "completed",
] as const;

export function parseWorkbenchReviewResult(
  value: unknown,
): ParseOutcome<WorkbenchReview | null, "invalid_result"> {
  if (value === null) {
    return { ok: true, value: null };
  }
  if (!isPlainRecord(value) || !hasExactOwnKeys(value, WORKBENCH_REVIEW_KEYS)) {
    return { ok: false, error: "invalid_result" };
  }
  if (
    !isValidUuid(value.requestId) ||
    !isPositiveSafeInt(value.interactiveAtMs) ||
    !isOneOf(value.environment, WORKBENCH_TASK_ENVIRONMENTS) ||
    value.agentId !== "codex" ||
    !isNonEmptyTrimmedString(value.modelLabel) ||
    !isOneOf(value.billingSource, WORKBENCH_REVIEW_BILLING_SOURCES) ||
    !isNonEmptyTrimmedString(value.billingDisclosure)
  ) {
    return { ok: false, error: "invalid_result" };
  }
  const parsedCompleted = parseNullableWorkbenchTaskCompletedResult(
    value.completed,
  );
  if (!parsedCompleted.ok) {
    return parsedCompleted;
  }
  return {
    ok: true,
    value: {
      requestId: value.requestId,
      interactiveAtMs: value.interactiveAtMs,
      environment: value.environment,
      agentId: "codex",
      modelLabel: value.modelLabel,
      billingSource: value.billingSource,
      billingDisclosure: value.billingDisclosure,
      completed: parsedCompleted.value,
    },
  };
}

export function sanitizeWorkbenchReviewAcknowledgeRequest(
  requestId: string,
): ParseOutcome<WorkbenchReviewAcknowledgeRequest, "unsafe_input"> {
  if (!isValidUuid(requestId)) {
    return { ok: false, error: "unsafe_input" };
  }
  return {
    ok: true,
    value: {
      requestId,
      explicitUserReview: true,
    },
  };
}

const WORKBENCH_REVIEW_ACKNOWLEDGE_RESULT_KEYS = [
  "requestId",
  "acknowledged",
] as const;

export function parseWorkbenchReviewAcknowledgeResult(
  value: unknown,
  expectedRequestId: string,
): ParseOutcome<WorkbenchReviewAcknowledgeResult, "invalid_result"> {
  if (
    !isPlainRecord(value) ||
    !hasExactOwnKeys(value, WORKBENCH_REVIEW_ACKNOWLEDGE_RESULT_KEYS) ||
    !isValidUuid(value.requestId) ||
    value.requestId !== expectedRequestId ||
    value.acknowledged !== true
  ) {
    return { ok: false, error: "invalid_result" };
  }
  return {
    ok: true,
    value: {
      requestId: value.requestId,
      acknowledged: true,
    },
  };
}

const WORKBENCH_DRAFT_KEYS = [
  "content",
  "preferredAgentId",
  "updatedAtMs",
] as const;

const WORKBENCH_DRAFT_RECORD_KEYS = ["draft", "revision"] as const;
const WORKBENCH_DRAFT_SAVE_REQUEST_KEYS = [
  "expectedRevision",
  "draft",
] as const;
const WORKBENCH_DRAFT_CLEAR_REQUEST_KEYS = ["expectedRevision"] as const;

function isValidExpectedRevision(value: unknown): value is string | null {
  return value === null || isValidUuid(value);
}

export function sanitizeWorkbenchDraftSnapshot(
  request: FirstUseDraftSnapshot,
): ParseOutcome<FirstUseDraftSnapshot, "unsafe_input"> {
  if (
    !isPlainRecord(request) ||
    !hasExactOwnKeys(request, WORKBENCH_DRAFT_KEYS) ||
    typeof request.content !== "string" ||
    (request.preferredAgentId !== null &&
      !isOneOf(request.preferredAgentId, AGENT_CATALOG_IDS)) ||
    !isNonNegativeSafeInt(request.updatedAtMs)
  ) {
    return { ok: false, error: "unsafe_input" };
  }
  return {
    ok: true,
    value: {
      content: request.content,
      preferredAgentId: request.preferredAgentId,
      updatedAtMs: request.updatedAtMs,
    },
  };
}

export function sanitizeWorkbenchDraftSaveRequest(
  request: WorkbenchDraftSaveRequest,
): ParseOutcome<WorkbenchDraftSaveRequest, "unsafe_input"> {
  if (
    !isPlainRecord(request) ||
    !hasExactOwnKeys(request, WORKBENCH_DRAFT_SAVE_REQUEST_KEYS) ||
    !isValidExpectedRevision(request.expectedRevision)
  ) {
    return { ok: false, error: "unsafe_input" };
  }
  const parsedDraft = sanitizeWorkbenchDraftSnapshot(
    request.draft as FirstUseDraftSnapshot,
  );
  if (!parsedDraft.ok) {
    return parsedDraft;
  }
  return {
    ok: true,
    value: {
      expectedRevision: request.expectedRevision,
      draft: parsedDraft.value,
    },
  };
}

export function sanitizeWorkbenchDraftClearRequest(
  request: WorkbenchDraftClearRequest,
): ParseOutcome<WorkbenchDraftClearRequest, "unsafe_input"> {
  if (
    !isPlainRecord(request) ||
    !hasExactOwnKeys(request, WORKBENCH_DRAFT_CLEAR_REQUEST_KEYS) ||
    !isValidExpectedRevision(request.expectedRevision)
  ) {
    return { ok: false, error: "unsafe_input" };
  }
  return {
    ok: true,
    value: {
      expectedRevision: request.expectedRevision,
    },
  };
}

export function parseWorkbenchDraftSnapshotResult(
  value: unknown,
): ParseOutcome<FirstUseDraftSnapshot, "storage"> {
  if (!isPlainRecord(value) || !hasExactOwnKeys(value, WORKBENCH_DRAFT_KEYS)) {
    return { ok: false, error: "storage" };
  }
  if (
    typeof value.content !== "string" ||
    (value.preferredAgentId !== null &&
      !isOneOf(value.preferredAgentId, AGENT_CATALOG_IDS)) ||
    !isNonNegativeSafeInt(value.updatedAtMs)
  ) {
    return { ok: false, error: "storage" };
  }
  return {
    ok: true,
    value: {
      content: value.content,
      preferredAgentId: value.preferredAgentId,
      updatedAtMs: value.updatedAtMs,
    },
  };
}

export function parseWorkbenchDraftRecordResult(
  value: unknown,
): ParseOutcome<WorkbenchDraftRecord, "storage"> {
  if (
    !isPlainRecord(value) ||
    !hasExactOwnKeys(value, WORKBENCH_DRAFT_RECORD_KEYS)
  ) {
    return { ok: false, error: "storage" };
  }
  if (value.draft === null) {
    if (value.revision !== null && !isValidUuid(value.revision)) {
      return { ok: false, error: "storage" };
    }
    return {
      ok: true,
      value: {
        draft: null,
        revision: value.revision,
      },
    };
  }
  if (!isValidUuid(value.revision)) {
    return { ok: false, error: "storage" };
  }
  const parsedDraft = parseWorkbenchDraftSnapshotResult(value.draft);
  if (!parsedDraft.ok) {
    return parsedDraft;
  }
  return {
    ok: true,
    value: {
      draft: parsedDraft.value,
      revision: value.revision,
    },
  };
}

export function parseWorkbenchDraftSaveResult(
  value: unknown,
): ParseOutcome<WorkbenchDraftSaveResult, "storage"> {
  if (
    !isPlainRecord(value) ||
    !hasExactOwnKeys(value, WORKBENCH_DRAFT_RECORD_KEYS) ||
    !isValidUuid(value.revision)
  ) {
    return { ok: false, error: "storage" };
  }
  const parsedDraft = parseWorkbenchDraftSnapshotResult(value.draft);
  if (!parsedDraft.ok) {
    return parsedDraft;
  }
  return {
    ok: true,
    value: {
      draft: parsedDraft.value,
      revision: value.revision,
    },
  };
}

export function parseWorkbenchDraftClearResult(
  value: unknown,
): ParseOutcome<WorkbenchDraftClearResult, "storage"> {
  if (
    !isPlainRecord(value) ||
    !hasExactOwnKeys(value, WORKBENCH_DRAFT_RECORD_KEYS) ||
    value.draft !== null ||
    !isValidUuid(value.revision)
  ) {
    return { ok: false, error: "storage" };
  }
  return {
    ok: true,
    value: {
      draft: null,
      revision: value.revision,
    },
  };
}

const WORKBENCH_METRIC_KEYS = [
  "type",
  "requestId",
  "environment",
  "interactiveAtMs",
  "confirmedAtMs",
] as const;

export function sanitizeWorkbenchMetricRequest(
  request: WorkbenchRealTaskConfirmedMetricRequest,
): ParseOutcome<WorkbenchRealTaskConfirmedMetricRequest, "unsafe_input"> {
  if (
    !isPlainRecord(request) ||
    !hasExactOwnKeys(request, WORKBENCH_METRIC_KEYS) ||
    request.type !== "real_task_confirmed" ||
    !isValidUuid(request.requestId) ||
    !isOneOf(request.environment, FIRST_USE_ENVIRONMENTS) ||
    !isNonNegativeSafeInt(request.interactiveAtMs) ||
    !isNonNegativeSafeInt(request.confirmedAtMs) ||
    request.confirmedAtMs < request.interactiveAtMs
  ) {
    return { ok: false, error: "unsafe_input" };
  }
  return {
    ok: true,
    value: {
      type: "real_task_confirmed",
      requestId: request.requestId,
      environment: request.environment,
      interactiveAtMs: request.interactiveAtMs,
      confirmedAtMs: request.confirmedAtMs,
    },
  };
}

const WORKBENCH_FIRST_USE_OBSERVATION_KEYS = [
  "environment",
  "interactiveAtMs",
] as const;

export function sanitizeWorkbenchFirstUseObservationRequest(
  request: WorkbenchFirstUseObservationRequest,
): ParseOutcome<WorkbenchFirstUseObservationRequest, "unsafe_input"> {
  if (
    !isPlainRecord(request) ||
    !hasExactOwnKeys(request, WORKBENCH_FIRST_USE_OBSERVATION_KEYS) ||
    !isOneOf(request.environment, FIRST_USE_ENVIRONMENTS) ||
    !isPositiveSafeInt(request.interactiveAtMs)
  ) {
    return { ok: false, error: "unsafe_input" };
  }
  return {
    ok: true,
    value: {
      environment: request.environment,
      interactiveAtMs: request.interactiveAtMs,
    },
  };
}

const WORKBENCH_FIRST_USE_SAMPLE_KEYS = [
  "kind",
  "environment",
  "completed",
  "elapsedMs",
  "reusedWithin7Days",
] as const;

export function parseWorkbenchFirstUseSampleResult(
  value: unknown,
): ParseOutcome<WorkbenchFirstUseSample | null, "invalid_result"> {
  if (value === null) {
    return { ok: true, value: null };
  }
  if (
    !isPlainRecord(value) ||
    !hasExactOwnKeys(value, WORKBENCH_FIRST_USE_SAMPLE_KEYS) ||
    value.kind !== "real" ||
    !isOneOf(value.environment, FIRST_USE_ENVIRONMENTS) ||
    typeof value.completed !== "boolean"
  ) {
    return { ok: false, error: "invalid_result" };
  }
  if (!value.completed) {
    if (value.elapsedMs !== null || value.reusedWithin7Days !== null) {
      return { ok: false, error: "invalid_result" };
    }
    return {
      ok: true,
      value: {
        kind: "real",
        environment: value.environment,
        completed: false,
        elapsedMs: null,
        reusedWithin7Days: null,
      },
    };
  }
  if (
    !isNonNegativeSafeInt(value.elapsedMs) ||
    Object.is(value.elapsedMs, -0) ||
    (value.reusedWithin7Days !== null &&
      typeof value.reusedWithin7Days !== "boolean")
  ) {
    return { ok: false, error: "invalid_result" };
  }
  return {
    ok: true,
    value: {
      kind: "real",
      environment: value.environment,
      completed: true,
      elapsedMs: value.elapsedMs,
      reusedWithin7Days: value.reusedWithin7Days,
    },
  };
}

const SELECTION_SAVE_KEYS = ["text", "documentRevision"] as const;
const SELECTION_SAVE_KEYS_WITH_ACK = [
  "text",
  "documentRevision",
  "acknowledgePendingId",
] as const;

export function sanitizeSelectionSaveRequest(
  request: SaveRequest,
): ParseOutcome<SaveRequest, "unsafe_input"> {
  if (!isPlainRecord(request)) {
    return { ok: false, error: "unsafe_input" };
  }
  const hasAck = Object.prototype.hasOwnProperty.call(
    request,
    "acknowledgePendingId",
  );
  const validKeys = hasAck
    ? hasExactOwnKeys(request, SELECTION_SAVE_KEYS_WITH_ACK)
    : hasExactOwnKeys(request, SELECTION_SAVE_KEYS);
  if (
    !validKeys ||
    typeof request.text !== "string" ||
    !isNonNegativeSafeInt(request.documentRevision)
  ) {
    return { ok: false, error: "unsafe_input" };
  }
  if (hasAck && request.acknowledgePendingId !== undefined) {
    if (!isNonEmptyTrimmedString(request.acknowledgePendingId)) {
      return { ok: false, error: "unsafe_input" };
    }
    return {
      ok: true,
      value: {
        text: request.text,
        documentRevision: request.documentRevision,
        acknowledgePendingId: request.acknowledgePendingId,
      },
    };
  }
  return {
    ok: true,
    value: {
      text: request.text,
      documentRevision: request.documentRevision,
    },
  };
}

const SELECTION_PREPARE_KEYS = [
  "text",
  "documentRevision",
  "start",
  "end",
] as const;

export function sanitizeSelectionPrepareRequest(
  request: SelectionRequest,
): ParseOutcome<SelectionRequest, "invalid_selection"> {
  if (
    !isPlainRecord(request) ||
    !hasExactOwnKeys(request, SELECTION_PREPARE_KEYS) ||
    typeof request.text !== "string" ||
    !isNonNegativeSafeInt(request.documentRevision) ||
    !isNonNegativeSafeInt(request.start) ||
    !isNonNegativeSafeInt(request.end) ||
    request.start >= request.end ||
    request.end > request.text.length
  ) {
    return { ok: false, error: "invalid_selection" };
  }
  return {
    ok: true,
    value: {
      text: request.text,
      documentRevision: request.documentRevision,
      start: request.start,
      end: request.end,
    },
  };
}

const SELECTION_CONFIRM_KEYS = [
  "draftId",
  "draftVersion",
  "documentRevision",
  "start",
  "end",
] as const;

export function sanitizeSelectionConfirmRequest(
  request: ConfirmRequest,
): ParseOutcome<ConfirmRequest, "invalid_selection"> {
  if (
    !isPlainRecord(request) ||
    !hasExactOwnKeys(request, SELECTION_CONFIRM_KEYS) ||
    !isNonEmptyTrimmedString(request.draftId) ||
    !isNonNegativeSafeInt(request.draftVersion) ||
    !isNonNegativeSafeInt(request.documentRevision) ||
    !isNonNegativeSafeInt(request.start) ||
    !isNonNegativeSafeInt(request.end) ||
    request.start >= request.end
  ) {
    return { ok: false, error: "invalid_selection" };
  }
  return {
    ok: true,
    value: {
      draftId: request.draftId,
      draftVersion: request.draftVersion,
      documentRevision: request.documentRevision,
      start: request.start,
      end: request.end,
    },
  };
}

const SELECTION_REPLACE_KEYS = [
  "draftId",
  "draftVersion",
  "documentRevision",
  "start",
  "end",
  "actionId",
] as const;

export function sanitizeSelectionReplaceRequest(
  request: ReplaceRequest,
): ParseOutcome<ReplaceRequest, "invalid_selection"> {
  if (
    !isPlainRecord(request) ||
    !hasExactOwnKeys(request, SELECTION_REPLACE_KEYS) ||
    !isNonEmptyTrimmedString(request.draftId) ||
    !isNonNegativeSafeInt(request.draftVersion) ||
    !isNonNegativeSafeInt(request.documentRevision) ||
    !isNonNegativeSafeInt(request.start) ||
    !isNonNegativeSafeInt(request.end) ||
    request.start >= request.end ||
    !isNonEmptyTrimmedString(request.actionId)
  ) {
    return { ok: false, error: "invalid_selection" };
  }
  return {
    ok: true,
    value: {
      draftId: request.draftId,
      draftVersion: request.draftVersion,
      documentRevision: request.documentRevision,
      start: request.start,
      end: request.end,
      actionId: request.actionId,
    },
  };
}

const SELECTION_UNDO_KEYS = [
  "documentRevision",
  "actionId",
  "replaceActionId",
] as const;

export function sanitizeSelectionUndoRequest(
  request: UndoRequest,
): ParseOutcome<UndoRequest, "unsafe_input"> {
  if (
    !isPlainRecord(request) ||
    !hasExactOwnKeys(request, SELECTION_UNDO_KEYS) ||
    !isNonNegativeSafeInt(request.documentRevision) ||
    !isNonEmptyTrimmedString(request.actionId) ||
    !isNonEmptyTrimmedString(request.replaceActionId)
  ) {
    return { ok: false, error: "unsafe_input" };
  }
  return {
    ok: true,
    value: {
      documentRevision: request.documentRevision,
      actionId: request.actionId,
      replaceActionId: request.replaceActionId,
    },
  };
}

const SELECTION_REVIEW_KEYS = [
  "draftId",
  "draftVersion",
  "documentRevision",
  "original",
  "model",
  "billing",
] as const;

export function parseSelectionRewriteReviewResult(
  value: unknown,
): ParseOutcome<Review, "invalid_result"> {
  if (
    !isPlainRecord(value) ||
    !hasExactOwnKeys(value, SELECTION_REVIEW_KEYS) ||
    !isNonEmptyTrimmedString(value.draftId) ||
    !isNonNegativeSafeInt(value.draftVersion) ||
    !isNonNegativeSafeInt(value.documentRevision) ||
    typeof value.original !== "string" ||
    value.original.length === 0 ||
    !isNonEmptyTrimmedString(value.model) ||
    !isNonEmptyTrimmedString(value.billing)
  ) {
    return { ok: false, error: "invalid_result" };
  }
  return {
    ok: true,
    value: {
      draftId: value.draftId,
      draftVersion: value.draftVersion,
      documentRevision: value.documentRevision,
      original: value.original,
      model: value.model,
      billing: value.billing,
    },
  };
}

const SELECTION_SNAPSHOT_KEYS = [
  "text",
  "documentRevision",
  "draft",
  "receipt",
  "pendingId",
] as const;

const SELECTION_DRAFT_KEYS = [
  "draftId",
  "draftVersion",
  "original",
  "proposed",
] as const;

const SELECTION_RECEIPT_KEYS = [
  "kind",
  "actionId",
  "confirmedVersion",
] as const;

export function parseSelectionRewriteSnapshotResult<
  E extends "storage" | "invalid_result",
>(value: unknown, failureCode: E): ParseOutcome<Snapshot, E> {
  if (
    !isPlainRecord(value) ||
    !hasExactOwnKeys(value, SELECTION_SNAPSHOT_KEYS) ||
    typeof value.text !== "string" ||
    !isNonNegativeSafeInt(value.documentRevision)
  ) {
    return { ok: false, error: failureCode };
  }

  let parsedDraft: Snapshot["draft"] = null;
  if (value.draft !== null) {
    if (
      !isPlainRecord(value.draft) ||
      !hasExactOwnKeys(value.draft, SELECTION_DRAFT_KEYS) ||
      !isNonEmptyTrimmedString(value.draft.draftId) ||
      !isNonNegativeSafeInt(value.draft.draftVersion) ||
      typeof value.draft.original !== "string" ||
      value.draft.original.length === 0 ||
      typeof value.draft.proposed !== "string"
    ) {
      return { ok: false, error: failureCode };
    }
    parsedDraft = {
      draftId: value.draft.draftId,
      draftVersion: value.draft.draftVersion,
      original: value.draft.original,
      proposed: value.draft.proposed,
    };
  }

  let parsedReceipt: Snapshot["receipt"] = null;
  if (value.receipt !== null) {
    if (
      !isPlainRecord(value.receipt) ||
      !hasExactOwnKeys(value.receipt, SELECTION_RECEIPT_KEYS) ||
      (value.receipt.kind !== "replace" && value.receipt.kind !== "undo") ||
      !isNonEmptyTrimmedString(value.receipt.actionId) ||
      !isNonNegativeSafeInt(value.receipt.confirmedVersion)
    ) {
      return { ok: false, error: failureCode };
    }
    parsedReceipt = {
      kind: value.receipt.kind,
      actionId: value.receipt.actionId,
      confirmedVersion: value.receipt.confirmedVersion,
    };
  }

  if (value.pendingId !== null && !isNonEmptyTrimmedString(value.pendingId)) {
    return { ok: false, error: failureCode };
  }

  return {
    ok: true,
    value: {
      text: value.text,
      documentRevision: value.documentRevision,
      draft: parsedDraft,
      receipt: parsedReceipt,
      pendingId: value.pendingId,
    },
  };
}
