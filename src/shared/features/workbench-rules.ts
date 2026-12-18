import {
  containsSuspectedSensitiveContent,
  countUnicodeChars,
  isLowercaseUuid,
  type Item,
  type WorkbenchMemorySnapshot,
} from "./workbench-memory";

export const WORKBENCH_RULES_FILENAMES = ["AGENTS.md", "CLAUDE.md"] as const;
export type WorkbenchRulesFilename = (typeof WORKBENCH_RULES_FILENAMES)[number];

export const WORKBENCH_RULES_PREVIEW_STATUSES = [
  "bind",
  "adopt",
  "update",
  "unchanged",
  "import",
  "conflict",
] as const;
export type WorkbenchRulesPreviewStatus =
  (typeof WORKBENCH_RULES_PREVIEW_STATUSES)[number];

export const WORKBENCH_RULES_DECISIONS = ["bind", "sync", "import"] as const;
export type WorkbenchRulesDecision = (typeof WORKBENCH_RULES_DECISIONS)[number];

export const WORKBENCH_RULES_CONFIRM_STATUSES = [
  "verified",
  "captured",
] as const;
export type WorkbenchRulesConfirmStatus =
  (typeof WORKBENCH_RULES_CONFIRM_STATUSES)[number];

export const WORKBENCH_RULES_MAX_CURRENT_CHARS = 16_000 as const;
export const WORKBENCH_RULES_MAX_PROPOSED_CHARS = 16_000 as const;
export const WORKBENCH_RULES_MAX_FOLDER_CHARS = 255 as const;
export const WORKBENCH_RULES_REQUEST_TIMEOUT_MS = 60_000 as const;
export const WORKBENCH_RULES_PREVIEW_TTL_MS = 120_000 as const;

export const WORKBENCH_RULES_ERRORS = [
  "unsafe_input",
  "not_eligible",
  "not_found",
  "stale",
  "expired",
  "conflict",
  "sensitive_content",
  "too_long",
  "permission_denied",
  "unsafe_path",
  "busy",
  "unavailable",
  "storage",
  "pending_verification",
  "invalid_result",
  "failed",
] as const;

export type WorkbenchRulesError = (typeof WORKBENCH_RULES_ERRORS)[number];

export interface WorkbenchRulesPreviewRequest {
  expectedRevision: string;
  itemId: string;
  version: number;
  filename: WorkbenchRulesFilename;
}

export interface WorkbenchRulesPreview {
  scope: string;
  token: string;
  itemId: string;
  filename: WorkbenchRulesFilename;
  folder: string;
  status: WorkbenchRulesPreviewStatus;
  current: string | null;
  proposed: string;
}

export interface WorkbenchRulesConfirmRequest {
  token: string;
  decision: WorkbenchRulesDecision;
}

export interface WorkbenchRulesConfirmResult {
  scope: string;
  token: string;
  status: WorkbenchRulesConfirmStatus;
}

export interface WorkbenchRulesPort {
  preview(
    scope: string,
    request: WorkbenchRulesPreviewRequest,
  ): Promise<WorkbenchRulesPreview | null>;
  confirm(
    scope: string,
    request: WorkbenchRulesConfirmRequest,
  ): Promise<WorkbenchRulesConfirmResult>;
}

export type RulesParseOutcome<
  T,
  E extends WorkbenchRulesError = WorkbenchRulesError,
> =
  | { readonly ok: true; readonly value: T }
  | { readonly ok: false; readonly error: E };

const PREVIEW_REQUEST_KEYS = [
  "expectedRevision",
  "itemId",
  "version",
  "filename",
] as const;

const PREVIEW_RESPONSE_KEYS = [
  "scope",
  "token",
  "itemId",
  "filename",
  "folder",
  "status",
  "current",
  "proposed",
] as const;

const CONFIRM_REQUEST_KEYS = ["token", "decision"] as const;
const CONFIRM_RESULT_KEYS = ["scope", "token", "status"] as const;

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

function isPositiveSafeInt(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 1;
}

function isOneOf<T extends string>(
  value: unknown,
  candidates: readonly T[],
): value is T {
  return typeof value === "string" && candidates.some((item) => item === value);
}

function hasLoneSurrogate(text: string): boolean {
  for (let i = 0; i < text.length; i += 1) {
    const code = text.charCodeAt(i);
    if (code >= 0xd800 && code <= 0xdbff) {
      const next = text.charCodeAt(i + 1);
      if (!(next >= 0xdc00 && next <= 0xdfff)) return true;
      i += 1;
    } else if (code >= 0xdc00 && code <= 0xdfff) {
      return true;
    }
  }
  return false;
}

function hasUnsafeStringScalar(text: string): boolean {
  return text.includes("\u0000") || hasLoneSurrogate(text);
}

function hasControlChar(text: string): boolean {
  for (let i = 0; i < text.length; i += 1) {
    const code = text.charCodeAt(i);
    if (code <= 0x1f || (code >= 0x7f && code <= 0x9f)) {
      return true;
    }
  }
  return false;
}

function isSafeFolderName(value: unknown): value is string {
  if (
    typeof value !== "string" ||
    value.length === 0 ||
    value.trim() !== value ||
    value === "." ||
    value === ".." ||
    hasUnsafeStringScalar(value) ||
    hasControlChar(value) ||
    /[/\\:]/.test(value) ||
    countUnicodeChars(value) > WORKBENCH_RULES_MAX_FOLDER_CHARS
  ) {
    return false;
  }
  return !containsSuspectedSensitiveContent(value);
}

export function isItemEligibleForRulesFilename(
  item: Item,
  filename: WorkbenchRulesFilename,
): boolean {
  if (
    item.confidence !== "user_confirmed" ||
    item.proposal !== undefined ||
    item.paused ||
    item.expired ||
    item.expiresAtMs !== null ||
    item.scope !== "project"
  ) {
    return false;
  }
  const requiredAgent = filename === "AGENTS.md" ? "codex" : "claude-code";
  return item.allowedAgents.includes(requiredAgent);
}

export function getEligibleRulesFilenames(
  item: Item,
): WorkbenchRulesFilename[] {
  return WORKBENCH_RULES_FILENAMES.filter((filename) =>
    isItemEligibleForRulesFilename(item, filename),
  );
}

export function resolveWorkbenchRulesDecision(
  status: WorkbenchRulesPreviewStatus,
): WorkbenchRulesDecision | null {
  switch (status) {
    case "bind":
    case "adopt":
      return "bind";
    case "update":
    case "unchanged":
      return "sync";
    case "import":
      return "import";
    case "conflict":
      return null;
  }
}

export function expectedConfirmStatusForDecision(
  decision: WorkbenchRulesDecision,
): WorkbenchRulesConfirmStatus {
  return decision === "import" ? "captured" : "verified";
}

export function extractWorkbenchRulesErrorCode(
  error: unknown,
): WorkbenchRulesError | null {
  if (typeof error === "string") {
    const trimmed = error.trim();
    return WORKBENCH_RULES_ERRORS.find((code) => code === trimmed) ?? null;
  }
  if (error instanceof Error) {
    const trimmed = error.message.trim();
    return WORKBENCH_RULES_ERRORS.find((code) => code === trimmed) ?? null;
  }
  if (isPlainRecord(error)) {
    if (typeof error.code === "string") {
      const trimmed = error.code.trim();
      const matched = WORKBENCH_RULES_ERRORS.find((code) => code === trimmed);
      if (matched) return matched;
    }
    if (typeof error.message === "string") {
      const trimmed = error.message.trim();
      const matched = WORKBENCH_RULES_ERRORS.find((code) => code === trimmed);
      if (matched) return matched;
    }
  }
  return null;
}

export function sanitizeWorkbenchRulesPreviewRequest(
  request: unknown,
): RulesParseOutcome<WorkbenchRulesPreviewRequest, "unsafe_input"> {
  if (
    !isPlainRecord(request) ||
    !hasExactOwnKeys(request, PREVIEW_REQUEST_KEYS) ||
    !isLowercaseUuid(request.expectedRevision) ||
    !isLowercaseUuid(request.itemId) ||
    !isPositiveSafeInt(request.version) ||
    !isOneOf(request.filename, WORKBENCH_RULES_FILENAMES)
  ) {
    return { ok: false, error: "unsafe_input" };
  }
  return {
    ok: true,
    value: {
      expectedRevision: request.expectedRevision,
      itemId: request.itemId,
      version: request.version,
      filename: request.filename,
    },
  };
}

export function sanitizeWorkbenchRulesConfirmRequest(
  request: unknown,
): RulesParseOutcome<WorkbenchRulesConfirmRequest, "unsafe_input"> {
  if (
    !isPlainRecord(request) ||
    !hasExactOwnKeys(request, CONFIRM_REQUEST_KEYS) ||
    !isLowercaseUuid(request.token) ||
    !isOneOf(request.decision, WORKBENCH_RULES_DECISIONS)
  ) {
    return { ok: false, error: "unsafe_input" };
  }
  return {
    ok: true,
    value: {
      token: request.token,
      decision: request.decision,
    },
  };
}

export function parseWorkbenchRulesPreview(
  value: unknown,
  expected: {
    readonly scope: string;
    readonly itemId: string;
    readonly filename: WorkbenchRulesFilename;
  },
): RulesParseOutcome<
  WorkbenchRulesPreview | null,
  "invalid_result" | "sensitive_content"
> {
  if (value === null) {
    return { ok: true, value: null };
  }
  if (
    !isPlainRecord(value) ||
    !hasExactOwnKeys(value, PREVIEW_RESPONSE_KEYS) ||
    !isLowercaseUuid(value.scope) ||
    value.scope !== expected.scope ||
    !isLowercaseUuid(value.token) ||
    !isLowercaseUuid(value.itemId) ||
    value.itemId !== expected.itemId ||
    !isOneOf(value.filename, WORKBENCH_RULES_FILENAMES) ||
    value.filename !== expected.filename ||
    !isSafeFolderName(value.folder) ||
    !isOneOf(value.status, WORKBENCH_RULES_PREVIEW_STATUSES)
  ) {
    return { ok: false, error: "invalid_result" };
  }

  if (
    typeof value.proposed !== "string" ||
    hasUnsafeStringScalar(value.proposed) ||
    value.proposed.trim().length === 0 ||
    value.proposed.length > WORKBENCH_RULES_MAX_PROPOSED_CHARS
  ) {
    return { ok: false, error: "invalid_result" };
  }
  if (containsSuspectedSensitiveContent(value.proposed)) {
    return { ok: false, error: "sensitive_content" };
  }

  let parsedCurrent: string | null;
  if (value.status === "bind") {
    if (value.current !== null) {
      return { ok: false, error: "invalid_result" };
    }
    parsedCurrent = null;
  } else {
    if (
      typeof value.current !== "string" ||
      hasUnsafeStringScalar(value.current) ||
      value.current.trim().length === 0 ||
      value.current.length > WORKBENCH_RULES_MAX_CURRENT_CHARS
    ) {
      return { ok: false, error: "invalid_result" };
    }
    if (containsSuspectedSensitiveContent(value.current)) {
      return { ok: false, error: "sensitive_content" };
    }
    parsedCurrent = value.current;
  }

  return {
    ok: true,
    value: {
      scope: value.scope,
      token: value.token,
      itemId: value.itemId,
      filename: value.filename,
      folder: value.folder,
      status: value.status,
      current: parsedCurrent,
      proposed: value.proposed,
    },
  };
}

export function parseWorkbenchRulesConfirmResult(
  value: unknown,
  expected: {
    readonly scope: string;
    readonly token: string;
    readonly expectedStatus: WorkbenchRulesConfirmStatus;
  },
): RulesParseOutcome<WorkbenchRulesConfirmResult, "invalid_result"> {
  if (
    !isPlainRecord(value) ||
    !hasExactOwnKeys(value, CONFIRM_RESULT_KEYS) ||
    !isLowercaseUuid(value.scope) ||
    value.scope !== expected.scope ||
    !isLowercaseUuid(value.token) ||
    value.token !== expected.token ||
    !isOneOf(value.status, WORKBENCH_RULES_CONFIRM_STATUSES) ||
    value.status !== expected.expectedStatus
  ) {
    return { ok: false, error: "invalid_result" };
  }
  return {
    ok: true,
    value: {
      scope: value.scope,
      token: value.token,
      status: value.status,
    },
  };
}

export function isWorkbenchRulesPreviewCurrent(params: {
  readonly preview: WorkbenchRulesPreview;
  readonly expectedRevision: string;
  readonly itemVersion: number;
  readonly snapshot: WorkbenchMemorySnapshot | null;
  readonly nowMs: number;
  readonly expiresAtMs: number;
}): boolean {
  const {
    preview,
    expectedRevision,
    itemVersion,
    snapshot,
    nowMs,
    expiresAtMs,
  } = params;
  if (!snapshot || nowMs >= expiresAtMs) {
    return false;
  }
  if (
    snapshot.scope !== preview.scope ||
    snapshot.revision !== expectedRevision
  ) {
    return false;
  }
  const item = snapshot.items.find((entry) => entry.id === preview.itemId);
  if (!item || item.version !== itemVersion) {
    return false;
  }
  return isItemEligibleForRulesFilename(item, preview.filename);
}
