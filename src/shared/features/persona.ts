import { isValidUuid } from "./workbench-scope";

export const PERSONA_APPS = ["codex", "opencode", "omp"] as const;
export type PersonaApp = (typeof PERSONA_APPS)[number];

export const PERSONA_APP_LABELS: Readonly<Record<PersonaApp, string>> = {
  codex: "Codex",
  opencode: "OpenCode",
  omp: "Oh My Pi (omp)",
};

export const PERSONA_SCOPES = ["personal", "project"] as const;
export type PersonaScope = (typeof PERSONA_SCOPES)[number];

export const PERSONA_SCOPE_LABELS: Readonly<Record<PersonaScope, string>> = {
  personal: "个人",
  project: "项目",
};

export const PERSONA_FILE_STATUSES = [
  "ready",
  "incomplete",
  "conflict",
  "unchanged",
  "written",
  "undone",
  "failed",
  "stopped",
  "restored",
  "unverified",
] as const;
export type PersonaFileStatus = (typeof PERSONA_FILE_STATUSES)[number];

export const PERSONA_DOC_USAGES = ["always", "conditional", "manual"] as const;
export type PersonaDocUsage = (typeof PERSONA_DOC_USAGES)[number];

export const PERSONA_DOC_CATEGORIES = [
  "instruction",
  "role",
  "method",
  "rule",
  "memory",
] as const;
export type PersonaDocCategory = (typeof PERSONA_DOC_CATEGORIES)[number];

export const PERSONA_CONDITION_MAX_BYTES = 1024 as const;

export const PERSONA_PROGRESS_STAGES = [
  "reading",
  "writing",
  "checking",
  "verified",
  "failed",
  "restoring",
  "restored",
  "finalizing",
] as const;
export type PersonaProgressStage = (typeof PERSONA_PROGRESS_STAGES)[number];

export interface PersonaProgress {
  fileIndex: number;
  stage: PersonaProgressStage;
  atMs: number;
}

export const PERSONA_NATIVE_ONLY_MESSAGE =
  "此操作仅在 FyAgent 桌面应用中可用" as const;

export const PERSONA_ERROR_CODES = [
  "native_only",
  "unsafe_input",
  "invalid_result",
  "stale",
  "expired",
  "conflict",
  "not_found",
  "cancelled",
  "permission_denied",
  "unsafe_path",
  "too_long",
  "sensitive_content",
  "busy",
  "unavailable",
  "storage",
  "pending_verification",
  "failed",
] as const;
export type PersonaErrorCode = (typeof PERSONA_ERROR_CODES)[number];

export class PersonaPortError extends Error {
  override readonly name = "PersonaPortError";
  readonly code: PersonaErrorCode;

  constructor(code: PersonaErrorCode, message?: string) {
    super(message ?? code);
    this.code = code;
  }
}

export type PersonaId = string;

export interface PersonaDoc {
  id: PersonaId;
  title: string;
  body: string;
  source: string;
  version: number;
  targets: PersonaApp[];
  usage?: PersonaDocUsage;
  condition?: string;
  category?: PersonaDocCategory;
}

export interface PersonaPublishedEntry {
  id: PersonaId;
  targets: PersonaApp[];
}

export interface PersonaState {
  lastReceipt?: PersonaId | null;
  lastPublished?: PersonaPublishedEntry[];
  scope: PersonaScope;
  revision: PersonaId;
  documents: PersonaDoc[];
}

export interface PersonaFileResult {
  targets: PersonaApp[];
  instance: string;
  path: string;
  status: PersonaFileStatus;
  before: string;
  after: string;
  documentIds: PersonaId[];
  missing: string[];
  installPrompt: string | null;
  startedMs?: number;
  elapsedMs?: number;
}

export interface PersonaReport {
  scope: PersonaScope;
  revision: PersonaId;
  token: PersonaId | null;
  receipt: PersonaId | null;
  files: PersonaFileResult[];
}

export interface PersonaReadRequest {
  scope: PersonaScope;
}

export interface PersonaSaveRequest {
  scope: PersonaScope;
  revision: PersonaId;
  documents: PersonaDoc[];
}

export interface PersonaPreviewRequest {
  scope: PersonaScope;
  revision: PersonaId;
  targets: PersonaApp[];
}

export interface PersonaApplyRequest {
  token: PersonaId;
}

export interface PersonaUndoRequest {
  scope: PersonaScope;
  receipt: PersonaId;
}

export interface PersonaPort {
  read(request: PersonaReadRequest): Promise<PersonaState>;
  save(request: PersonaSaveRequest): Promise<PersonaState>;
  preview(request: PersonaPreviewRequest): Promise<PersonaReport>;
  apply(
    request: PersonaApplyRequest,
    onProgress?: (event: PersonaProgress) => void,
  ): Promise<PersonaReport>;
  cancel(request: PersonaApplyRequest): Promise<boolean>;
  undo(request: PersonaUndoRequest): Promise<PersonaReport>;
}

export type PersonaParseOutcome<
  T,
  E extends PersonaErrorCode = PersonaErrorCode,
> =
  | { readonly ok: true; readonly value: T }
  | { readonly ok: false; readonly error: E };

export type PersonaReportExpectation =
  | {
      readonly kind: "preview";
      readonly scope: PersonaScope;
      readonly revision: PersonaId;
    }
  | {
      readonly kind: "apply";
    }
  | {
      readonly kind: "undo";
      readonly scope: PersonaScope;
      readonly receipt: PersonaId;
    };

export interface PersonaDiffLine {
  readonly kind: "context" | "removed" | "added";
  readonly text: string;
}

const READ_REQUEST_KEYS = ["scope"] as const;
const SAVE_REQUEST_KEYS = ["scope", "revision", "documents"] as const;
const PREVIEW_REQUEST_KEYS = ["scope", "revision", "targets"] as const;
const APPLY_REQUEST_KEYS = ["token"] as const;
const UNDO_REQUEST_KEYS = ["scope", "receipt"] as const;

const DOC_KEYS = [
  "id",
  "title",
  "body",
  "source",
  "version",
  "targets",
] as const;
const DOC_OPTIONAL_KEYS = ["usage", "condition", "category"] as const;
const STATE_KEYS = ["scope", "revision", "documents"] as const;
const STATE_OPTIONAL_KEYS = ["lastReceipt", "lastPublished"] as const;
const PUBLISHED_ENTRY_KEYS = ["id", "targets"] as const;
const REPORT_KEYS = ["scope", "revision", "token", "receipt", "files"] as const;
const FILE_RESULT_KEYS = [
  "targets",
  "instance",
  "path",
  "status",
  "before",
  "after",
  "documentIds",
  "missing",
  "installPrompt",
] as const;
const FILE_RESULT_TIMING_KEYS = ["startedMs", "elapsedMs"] as const;
const PROGRESS_KEYS = ["fileIndex", "stage", "atMs"] as const;

const PREVIEW_ALLOWED_STATUSES: readonly PersonaFileStatus[] = [
  "ready",
  "incomplete",
  "conflict",
  "unchanged",
  "failed",
];
const APPLY_ALLOWED_STATUSES: readonly PersonaFileStatus[] = [
  "written",
  "unchanged",
  "conflict",
  "incomplete",
  "failed",
  "stopped",
  "restored",
  "unverified",
];
const UNDO_ALLOWED_STATUSES: readonly PersonaFileStatus[] = [
  "undone",
  "unchanged",
  "conflict",
  "incomplete",
  "failed",
];
const PATH_REQUIRED_STATUSES: readonly PersonaFileStatus[] = [
  "ready",
  "conflict",
  "unchanged",
  "written",
  "undone",
  "restored",
  "unverified",
];
const MISSING_FORBIDDEN_STATUSES: readonly PersonaFileStatus[] = [
  "ready",
  "written",
  "undone",
  "restored",
  "unverified",
];

const UTF8_ENCODER = new TextEncoder();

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

function hasRequiredAndOptionalOwnKeys(
  record: Record<string, unknown>,
  requiredKeys: readonly string[],
  optionalKeys: readonly string[],
): boolean {
  for (const key of requiredKeys) {
    if (!Object.prototype.hasOwnProperty.call(record, key)) return false;
  }
  for (const key of Object.keys(record)) {
    if (!requiredKeys.includes(key) && !optionalKeys.includes(key)) {
      return false;
    }
  }
  return true;
}

function utf8ByteLength(text: string): number {
  return UTF8_ENCODER.encode(text).byteLength;
}

function hasLineSeparator(text: string): boolean {
  return /[\r\n\u2028\u2029]/.test(text);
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

function isNonNegativeSafeInt(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

function isPositiveSafeInt(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 1;
}

export function isPersonaUuid(value: unknown): value is PersonaId {
  return isValidUuid(value);
}

export function isPersonaApp(value: unknown): value is PersonaApp {
  return isOneOf(value, PERSONA_APPS);
}

export function isPersonaScope(value: unknown): value is PersonaScope {
  return isOneOf(value, PERSONA_SCOPES);
}

export function isPersonaFileStatus(
  value: unknown,
): value is PersonaFileStatus {
  return isOneOf(value, PERSONA_FILE_STATUSES);
}

export function isPersonaDocUsage(value: unknown): value is PersonaDocUsage {
  return isOneOf(value, PERSONA_DOC_USAGES);
}

export function isPersonaDocCategory(
  value: unknown,
): value is PersonaDocCategory {
  return isOneOf(value, PERSONA_DOC_CATEGORIES);
}

export function isPersonaProgressStage(
  value: unknown,
): value is PersonaProgressStage {
  return isOneOf(value, PERSONA_PROGRESS_STAGES);
}

export function effectivePersonaDocUsage(
  doc: Pick<PersonaDoc, "usage">,
): PersonaDocUsage {
  return doc.usage ?? "always";
}

export function createPersonaDocId(): PersonaId {
  const id = crypto.randomUUID();
  if (!isPersonaUuid(id)) {
    throw new PersonaPortError("failed");
  }
  return id;
}

function parseUniqueApps(
  value: unknown,
  options: { readonly allowEmpty: boolean },
): PersonaApp[] | null {
  if (!Array.isArray(value)) return null;
  if (!options.allowEmpty && value.length === 0) return null;
  const seen = new Set<PersonaApp>();
  const apps: PersonaApp[] = [];
  for (const item of value) {
    if (!isPersonaApp(item) || seen.has(item)) {
      return null;
    }
    seen.add(item);
    apps.push(item);
  }
  return apps;
}

function parseUniqueUuids(value: unknown): PersonaId[] | null {
  if (!Array.isArray(value)) return null;
  const seen = new Set<string>();
  const ids: PersonaId[] = [];
  for (const item of value) {
    if (!isPersonaUuid(item)) return null;
    const key = item.toLowerCase();
    if (seen.has(key)) return null;
    seen.add(key);
    ids.push(item);
  }
  return ids;
}

function parseUniqueMissingNames(value: unknown): string[] | null {
  if (!Array.isArray(value)) return null;
  const seen = new Set<string>();
  const missing: string[] = [];
  for (const item of value) {
    if (
      typeof item !== "string" ||
      item.length === 0 ||
      item.trim() !== item ||
      hasUnsafeStringScalar(item) ||
      hasControlChar(item) ||
      seen.has(item)
    ) {
      return null;
    }
    seen.add(item);
    missing.push(item);
  }
  return missing;
}

function parsePersonaDoc(
  value: unknown,
  options: {
    readonly allowZeroVersion: boolean;
    readonly allowUndefinedOptional: boolean;
  },
): PersonaDoc | null {
  if (
    !isPlainRecord(value) ||
    !hasRequiredAndOptionalOwnKeys(value, DOC_KEYS, DOC_OPTIONAL_KEYS)
  ) {
    return null;
  }
  if (
    !isPersonaUuid(value.id) ||
    typeof value.title !== "string" ||
    hasUnsafeStringScalar(value.title) ||
    hasControlChar(value.title) ||
    value.title.trim().length === 0 ||
    typeof value.body !== "string" ||
    hasUnsafeStringScalar(value.body) ||
    value.body.trim().length === 0 ||
    typeof value.source !== "string" ||
    value.source.length === 0 ||
    value.source.trim() !== value.source ||
    hasUnsafeStringScalar(value.source) ||
    hasControlChar(value.source)
  ) {
    return null;
  }
  const versionOk = options.allowZeroVersion
    ? isNonNegativeSafeInt(value.version)
    : isPositiveSafeInt(value.version);
  if (!versionOk) {
    return null;
  }
  const targets = parseUniqueApps(value.targets, { allowEmpty: true });
  if (!targets) {
    return null;
  }

  let parsedUsage: PersonaDocUsage | undefined;
  const hasUsage = Object.prototype.hasOwnProperty.call(value, "usage");
  if (hasUsage) {
    if (value.usage === undefined) {
      if (!options.allowUndefinedOptional) return null;
    } else if (isPersonaDocUsage(value.usage)) {
      parsedUsage = value.usage;
    } else {
      return null;
    }
  }

  const effectiveUsage: PersonaDocUsage = parsedUsage ?? "always";
  if (effectiveUsage === "manual" && targets.length > 0) {
    return null;
  }

  let parsedCondition: string | undefined;
  const hasCondition = Object.prototype.hasOwnProperty.call(value, "condition");
  if (hasCondition) {
    if (value.condition === undefined) {
      if (!options.allowUndefinedOptional) return null;
    } else if (
      typeof value.condition === "string" &&
      !hasUnsafeStringScalar(value.condition) &&
      !hasControlChar(value.condition) &&
      !hasLineSeparator(value.condition) &&
      value.condition.trim().length > 0 &&
      utf8ByteLength(value.condition) <= PERSONA_CONDITION_MAX_BYTES
    ) {
      parsedCondition = value.condition;
    } else {
      return null;
    }
  }

  if (effectiveUsage === "conditional") {
    if (parsedCondition === undefined) return null;
  } else if (parsedCondition !== undefined) {
    return null;
  }

  let parsedCategory: PersonaDocCategory | undefined;
  const hasCategory = Object.prototype.hasOwnProperty.call(value, "category");
  if (hasCategory) {
    if (value.category === undefined) {
      if (!options.allowUndefinedOptional) return null;
    } else if (isPersonaDocCategory(value.category)) {
      parsedCategory = value.category;
    } else {
      return null;
    }
  }

  const doc: PersonaDoc = {
    id: value.id,
    title: value.title,
    body: value.body,
    source: value.source,
    version: value.version as number,
    targets,
  };
  if (parsedUsage !== undefined) doc.usage = parsedUsage;
  if (parsedCondition !== undefined) doc.condition = parsedCondition;
  if (parsedCategory !== undefined) doc.category = parsedCategory;
  return doc;
}

function parseUniqueDocList(
  value: unknown,
  options: {
    readonly allowZeroVersion: boolean;
    readonly allowUndefinedOptional: boolean;
  },
): PersonaDoc[] | null {
  if (!Array.isArray(value)) return null;
  const seenIds = new Set<string>();
  const docs: PersonaDoc[] = [];
  for (const entry of value) {
    const parsed = parsePersonaDoc(entry, options);
    if (!parsed) return null;
    const key = parsed.id.toLowerCase();
    if (seenIds.has(key)) return null;
    seenIds.add(key);
    docs.push(parsed);
  }
  return docs;
}

export function sanitizePersonaReadRequest(
  request: unknown,
): PersonaParseOutcome<PersonaReadRequest, "unsafe_input"> {
  if (
    !isPlainRecord(request) ||
    !hasExactOwnKeys(request, READ_REQUEST_KEYS) ||
    !isPersonaScope(request.scope)
  ) {
    return { ok: false, error: "unsafe_input" };
  }
  return { ok: true, value: { scope: request.scope } };
}

export function sanitizePersonaSaveRequest(
  request: unknown,
): PersonaParseOutcome<PersonaSaveRequest, "unsafe_input"> {
  if (
    !isPlainRecord(request) ||
    !hasExactOwnKeys(request, SAVE_REQUEST_KEYS) ||
    !isPersonaScope(request.scope) ||
    !isPersonaUuid(request.revision)
  ) {
    return { ok: false, error: "unsafe_input" };
  }
  const documents = parseUniqueDocList(request.documents, {
    allowZeroVersion: true,
    allowUndefinedOptional: true,
  });
  if (!documents) {
    return { ok: false, error: "unsafe_input" };
  }
  return {
    ok: true,
    value: {
      scope: request.scope,
      revision: request.revision,
      documents,
    },
  };
}

export function sanitizePersonaPreviewRequest(
  request: unknown,
): PersonaParseOutcome<PersonaPreviewRequest, "unsafe_input"> {
  if (
    !isPlainRecord(request) ||
    !hasExactOwnKeys(request, PREVIEW_REQUEST_KEYS) ||
    !isPersonaScope(request.scope) ||
    !isPersonaUuid(request.revision)
  ) {
    return { ok: false, error: "unsafe_input" };
  }
  const targets = parseUniqueApps(request.targets, { allowEmpty: false });
  if (!targets) {
    return { ok: false, error: "unsafe_input" };
  }
  return {
    ok: true,
    value: {
      scope: request.scope,
      revision: request.revision,
      targets,
    },
  };
}

export function sanitizePersonaApplyRequest(
  request: unknown,
): PersonaParseOutcome<PersonaApplyRequest, "unsafe_input"> {
  if (
    !isPlainRecord(request) ||
    !hasExactOwnKeys(request, APPLY_REQUEST_KEYS) ||
    !isPersonaUuid(request.token)
  ) {
    return { ok: false, error: "unsafe_input" };
  }
  return { ok: true, value: { token: request.token } };
}

export function sanitizePersonaUndoRequest(
  request: unknown,
): PersonaParseOutcome<PersonaUndoRequest, "unsafe_input"> {
  if (
    !isPlainRecord(request) ||
    !hasExactOwnKeys(request, UNDO_REQUEST_KEYS) ||
    !isPersonaScope(request.scope) ||
    !isPersonaUuid(request.receipt)
  ) {
    return { ok: false, error: "unsafe_input" };
  }
  return {
    ok: true,
    value: {
      scope: request.scope,
      receipt: request.receipt,
    },
  };
}

function parseLastPublished(
  value: unknown,
  documents: readonly PersonaDoc[],
): PersonaPublishedEntry[] | null {
  if (!Array.isArray(value)) return null;
  const docsById = new Map<string, PersonaDoc>();
  for (const doc of documents) {
    docsById.set(doc.id, doc);
  }
  const seenIds = new Set<string>();
  const entries: PersonaPublishedEntry[] = [];
  for (const entry of value) {
    if (
      !isPlainRecord(entry) ||
      !hasExactOwnKeys(entry, PUBLISHED_ENTRY_KEYS)
    ) {
      return null;
    }
    if (!isPersonaUuid(entry.id)) return null;
    const doc = docsById.get(entry.id);
    if (!doc) return null;
    const idKey = entry.id.toLowerCase();
    if (seenIds.has(idKey)) return null;
    seenIds.add(idKey);

    const targets = parseUniqueApps(entry.targets, { allowEmpty: false });
    if (!targets) return null;
    const docTargets = new Set(doc.targets);
    if (!targets.every((app) => docTargets.has(app))) {
      return null;
    }
    entries.push({ id: entry.id, targets });
  }
  return entries;
}

export function parsePersonaState(
  value: unknown,
  expectedScope: PersonaScope,
): PersonaParseOutcome<PersonaState, "invalid_result"> {
  if (
    !isPlainRecord(value) ||
    !hasRequiredAndOptionalOwnKeys(value, STATE_KEYS, STATE_OPTIONAL_KEYS) ||
    !isPersonaScope(value.scope) ||
    value.scope !== expectedScope ||
    !isPersonaUuid(value.revision)
  ) {
    return { ok: false, error: "invalid_result" };
  }

  let hasLastReceipt = false;
  let lastReceipt: PersonaId | null | undefined;
  if (Object.prototype.hasOwnProperty.call(value, "lastReceipt")) {
    if (value.lastReceipt !== null && !isPersonaUuid(value.lastReceipt)) {
      return { ok: false, error: "invalid_result" };
    }
    hasLastReceipt = true;
    lastReceipt = value.lastReceipt;
  }

  const documents = parseUniqueDocList(value.documents, {
    allowZeroVersion: false,
    allowUndefinedOptional: false,
  });
  if (!documents) {
    return { ok: false, error: "invalid_result" };
  }

  let hasLastPublished = false;
  let lastPublished: PersonaPublishedEntry[] | undefined;
  if (Object.prototype.hasOwnProperty.call(value, "lastPublished")) {
    const parsedPublished = parseLastPublished(value.lastPublished, documents);
    if (!parsedPublished) {
      return { ok: false, error: "invalid_result" };
    }
    hasLastPublished = true;
    lastPublished = parsedPublished;
  }

  const state: PersonaState = {
    scope: value.scope,
    revision: value.revision,
    documents,
  };
  if (hasLastReceipt) state.lastReceipt = lastReceipt;
  if (hasLastPublished) state.lastPublished = lastPublished;
  return {
    ok: true,
    value: state,
  };
}

export function parsePersonaCancelResult(
  value: unknown,
): PersonaParseOutcome<boolean, "invalid_result"> {
  if (typeof value !== "boolean") {
    return { ok: false, error: "invalid_result" };
  }
  return { ok: true, value };
}

export function parsePersonaProgress(
  value: unknown,
): PersonaParseOutcome<PersonaProgress, "invalid_result"> {
  if (
    !isPlainRecord(value) ||
    !hasExactOwnKeys(value, PROGRESS_KEYS) ||
    !isNonNegativeSafeInt(value.fileIndex) ||
    !isPersonaProgressStage(value.stage) ||
    !isNonNegativeSafeInt(value.atMs)
  ) {
    return { ok: false, error: "invalid_result" };
  }
  return {
    ok: true,
    value: {
      fileIndex: value.fileIndex,
      stage: value.stage,
      atMs: value.atMs,
    },
  };
}

function parsePersonaFileResult(
  value: unknown,
  options: { readonly allowTiming: boolean },
): PersonaFileResult | null {
  if (
    !isPlainRecord(value) ||
    !(options.allowTiming
      ? hasRequiredAndOptionalOwnKeys(
          value,
          FILE_RESULT_KEYS,
          FILE_RESULT_TIMING_KEYS,
        )
      : hasExactOwnKeys(value, FILE_RESULT_KEYS))
  ) {
    return null;
  }
  const targets = parseUniqueApps(value.targets, { allowEmpty: false });
  if (!targets || !isPersonaFileStatus(value.status)) {
    return null;
  }
  const status = value.status;
  if (
    typeof value.instance !== "string" ||
    hasUnsafeStringScalar(value.instance) ||
    hasControlChar(value.instance) ||
    (status !== "failed" && value.instance.trim().length === 0)
  ) {
    return null;
  }
  if (
    typeof value.path !== "string" ||
    hasUnsafeStringScalar(value.path) ||
    hasControlChar(value.path) ||
    (PATH_REQUIRED_STATUSES.includes(status) && value.path.trim().length === 0)
  ) {
    return null;
  }
  if (
    typeof value.before !== "string" ||
    hasUnsafeStringScalar(value.before) ||
    typeof value.after !== "string" ||
    hasUnsafeStringScalar(value.after)
  ) {
    return null;
  }
  const documentIds = parseUniqueUuids(value.documentIds);
  const missing = parseUniqueMissingNames(value.missing);
  if (!documentIds || !missing) {
    return null;
  }
  if (status === "incomplete" && missing.length === 0) {
    return null;
  }
  if (MISSING_FORBIDDEN_STATUSES.includes(status) && missing.length > 0) {
    return null;
  }
  let installPrompt: string | null;
  if (value.installPrompt === null) {
    installPrompt = null;
  } else if (
    typeof value.installPrompt === "string" &&
    !hasUnsafeStringScalar(value.installPrompt) &&
    value.installPrompt.trim().length > 0
  ) {
    installPrompt = value.installPrompt;
  } else {
    return null;
  }

  let startedMs: number | undefined;
  if (Object.prototype.hasOwnProperty.call(value, "startedMs")) {
    if (!isNonNegativeSafeInt(value.startedMs)) return null;
    startedMs = value.startedMs;
  }
  let elapsedMs: number | undefined;
  if (Object.prototype.hasOwnProperty.call(value, "elapsedMs")) {
    if (!isNonNegativeSafeInt(value.elapsedMs)) return null;
    elapsedMs = value.elapsedMs;
  }

  const fileResult: PersonaFileResult = {
    targets,
    instance: value.instance,
    path: value.path,
    status,
    before: value.before,
    after: value.after,
    documentIds,
    missing,
    installPrompt,
  };
  if (startedMs !== undefined) fileResult.startedMs = startedMs;
  if (elapsedMs !== undefined) fileResult.elapsedMs = elapsedMs;
  return fileResult;
}

export function parsePersonaReport(
  value: unknown,
  expected: PersonaReportExpectation,
): PersonaParseOutcome<PersonaReport, "invalid_result"> {
  if (
    !isPlainRecord(value) ||
    !hasExactOwnKeys(value, REPORT_KEYS) ||
    !isPersonaScope(value.scope) ||
    !isPersonaUuid(value.revision) ||
    !Array.isArray(value.files)
  ) {
    return { ok: false, error: "invalid_result" };
  }

  let token: PersonaId | null;
  if (value.token === null) {
    token = null;
  } else if (isPersonaUuid(value.token)) {
    token = value.token;
  } else {
    return { ok: false, error: "invalid_result" };
  }

  let receipt: PersonaId | null;
  if (value.receipt === null) {
    receipt = null;
  } else if (isPersonaUuid(value.receipt)) {
    receipt = value.receipt;
  } else {
    return { ok: false, error: "invalid_result" };
  }

  const files: PersonaFileResult[] = [];
  const allowTiming = expected.kind === "apply";
  for (const rawFile of value.files) {
    const parsedFile = parsePersonaFileResult(rawFile, { allowTiming });
    if (!parsedFile) {
      return { ok: false, error: "invalid_result" };
    }
    files.push(parsedFile);
  }

  if (expected.kind === "preview") {
    if (
      value.scope !== expected.scope ||
      value.revision !== expected.revision ||
      receipt !== null ||
      !files.every((file) => PREVIEW_ALLOWED_STATUSES.includes(file.status))
    ) {
      return { ok: false, error: "invalid_result" };
    }
    const hasReady = files.some((file) => file.status === "ready");
    const hasBlocking = files.some(
      (file) =>
        file.status === "conflict" ||
        file.status === "incomplete" ||
        file.status === "failed",
    );
    if (token !== null && !hasReady) {
      return { ok: false, error: "invalid_result" };
    }
    if (token === null && hasReady && !hasBlocking) {
      return { ok: false, error: "invalid_result" };
    }
  } else if (expected.kind === "apply") {
    if (
      token !== null ||
      !files.every((file) => APPLY_ALLOWED_STATUSES.includes(file.status))
    ) {
      return { ok: false, error: "invalid_result" };
    }
    const hasWritten = files.some((file) => file.status === "written");
    const hasUnverified = files.some((file) => file.status === "unverified");
    if (hasWritten && receipt === null) {
      return { ok: false, error: "invalid_result" };
    }
    if (receipt !== null && !hasWritten && !hasUnverified) {
      return { ok: false, error: "invalid_result" };
    }
  } else {
    if (
      value.scope !== expected.scope ||
      token !== null ||
      (receipt !== null && receipt !== expected.receipt) ||
      !files.every((file) => UNDO_ALLOWED_STATUSES.includes(file.status))
    ) {
      return { ok: false, error: "invalid_result" };
    }
  }

  return {
    ok: true,
    value: {
      scope: value.scope,
      revision: value.revision,
      token,
      receipt,
      files,
    },
  };
}

function matchPersonaErrorText(raw: string): PersonaErrorCode | null {
  const trimmed = raw.trim();
  if (trimmed.includes("仅在 FyAgent 桌面应用中可用")) {
    return "native_only";
  }
  const direct = PERSONA_ERROR_CODES.find((code) => code === trimmed);
  if (direct) return direct;

  const prefixed = /^(?:无效输入|并发冲突|配置错误)\s*:\s*(\S+)$/.exec(trimmed);
  if (prefixed) {
    const matched = PERSONA_ERROR_CODES.find((code) => code === prefixed[1]);
    if (matched) return matched;
  }

  if (trimmed.startsWith("锁获取失败:")) return "busy";
  if (trimmed.startsWith("数据库错误:")) return "storage";
  if (trimmed.startsWith("并发冲突:")) return "conflict";
  if (trimmed.startsWith("无效输入:")) return "unsafe_input";
  return null;
}

export function extractPersonaErrorCode(
  error: unknown,
): PersonaErrorCode | null {
  if (error instanceof PersonaPortError) {
    return error.code;
  }
  if (typeof error === "string") {
    return matchPersonaErrorText(error);
  }
  if (error instanceof Error) {
    return matchPersonaErrorText(error.message);
  }
  if (isPlainRecord(error)) {
    if (typeof error.code === "string") {
      const matched = matchPersonaErrorText(error.code);
      if (matched) return matched;
    }
    if (typeof error.message === "string") {
      const matched = matchPersonaErrorText(error.message);
      if (matched) return matched;
    }
  }
  return null;
}

const PERSONA_ERROR_MESSAGES: Readonly<Record<PersonaErrorCode, string>> = {
  native_only: "此功能仅在 FyAgent 桌面应用中可用。",
  unsafe_input: "提交的内容或目标无效，请检查后重试。",
  invalid_result: "返回结果格式异常，请重新加载后再试。",
  stale: "文档内容已更新，请重新加载最新列表后再操作。",
  expired: "当前预览已过期，请重新预览后再写入。",
  conflict: "目标文件存在外部修改冲突，请查看差异并处理后再重试。",
  not_found: "未找到对应记录，请重新加载后再试。",
  cancelled: "已取消项目目录选择。",
  permission_denied: "缺少目标位置读写权限，请检查权限后重试。",
  unsafe_path: "所选路径不在允许范围内，请重新选择有效目录。",
  too_long: "文档内容过长，请精简后再保存。",
  sensitive_content: "检测到疑似敏感信息，请移除后再保存。",
  busy: "当前有正在进行的操作，请稍后再试。",
  unavailable: "当前无法完成此操作，请稍后重试。",
  storage: "暂时无法读取数字人格文档，请稍后重试。",
  pending_verification:
    "无法确认本次操作是否已完成，请先刷新并检查目标文件后再决定是否重试。",
  failed: "操作未能完成，请稍后重试。",
};

export function personaErrorMessage(error: unknown): string {
  const code = extractPersonaErrorCode(error);
  return code ? PERSONA_ERROR_MESSAGES[code] : PERSONA_ERROR_MESSAGES.failed;
}

export function formatPersonaSource(source: string): string {
  if (source === "manual") return "手动创建";
  if (source.startsWith("prompt:")) return "来自已有提示词";
  return "外部来源";
}

function splitLines(text: string): string[] {
  if (text.length === 0) return [];
  return text.replace(/\r\n/g, "\n").split("\n");
}

export function computePersonaLineDiff(
  before: string,
  after: string,
): PersonaDiffLine[] {
  const a = splitLines(before);
  const b = splitLines(after);
  if (a.length === 0 && b.length === 0) return [];
  if (a.length === 0) {
    return b.map((text) => ({ kind: "added", text }));
  }
  if (b.length === 0) {
    return a.map((text) => ({ kind: "removed", text }));
  }

  let prefix = 0;
  while (prefix < a.length && prefix < b.length && a[prefix] === b[prefix]) {
    prefix += 1;
  }
  let suffix = 0;
  while (
    suffix < a.length - prefix &&
    suffix < b.length - prefix &&
    a[a.length - 1 - suffix] === b[b.length - 1 - suffix]
  ) {
    suffix += 1;
  }

  const head: PersonaDiffLine[] = a
    .slice(0, prefix)
    .map((text) => ({ kind: "context", text }));
  const tail: PersonaDiffLine[] =
    suffix > 0
      ? a.slice(a.length - suffix).map((text) => ({ kind: "context", text }))
      : [];

  const midA = a.slice(prefix, a.length - suffix);
  const midB = b.slice(prefix, b.length - suffix);
  if (midA.length === 0 && midB.length === 0) {
    return [...head, ...tail];
  }

  // Bound LCS memory/time on very large documents while remaining exact for typical files.
  if (midA.length * midB.length > 200_000) {
    return [
      ...head,
      ...midA.map((text): PersonaDiffLine => ({ kind: "removed", text })),
      ...midB.map((text): PersonaDiffLine => ({ kind: "added", text })),
      ...tail,
    ];
  }

  const rows = midA.length + 1;
  const cols = midB.length + 1;
  const dp = new Uint32Array(rows * cols);
  for (let i = midA.length - 1; i >= 0; i -= 1) {
    for (let j = midB.length - 1; j >= 0; j -= 1) {
      if (midA[i] === midB[j]) {
        dp[i * cols + j] = dp[(i + 1) * cols + (j + 1)] + 1;
      } else {
        const down = dp[(i + 1) * cols + j];
        const right = dp[i * cols + (j + 1)];
        dp[i * cols + j] = down >= right ? down : right;
      }
    }
  }

  const middle: PersonaDiffLine[] = [];
  let i = 0;
  let j = 0;
  while (i < midA.length && j < midB.length) {
    if (midA[i] === midB[j]) {
      middle.push({ kind: "context", text: midA[i] });
      i += 1;
      j += 1;
    } else if (dp[(i + 1) * cols + j] >= dp[i * cols + (j + 1)]) {
      middle.push({ kind: "removed", text: midA[i] });
      i += 1;
    } else {
      middle.push({ kind: "added", text: midB[j] });
      j += 1;
    }
  }
  while (i < midA.length) {
    middle.push({ kind: "removed", text: midA[i] });
    i += 1;
  }
  while (j < midB.length) {
    middle.push({ kind: "added", text: midB[j] });
    j += 1;
  }

  return [...head, ...middle, ...tail];
}
