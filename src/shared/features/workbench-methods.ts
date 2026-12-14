export const WORKBENCH_METHODS_MAX_BYTES = 65_536 as const;
export const WORKBENCH_METHODS_MAX_PACKAGE_BYTES =
  3 * WORKBENCH_METHODS_MAX_BYTES;
export const WORKBENCH_METHODS_MAX_TITLE_CHARS = 80 as const;
export const WORKBENCH_METHODS_MAX_INPUT_KEY_CHARS = 64 as const;
export const WORKBENCH_METHODS_MAX_SHORTCUT_TAG_CHARS = 64 as const;
export const WORKBENCH_METHODS_MAX_ITEMS = 64 as const;
export const WORKBENCH_METHODS_MAX_CONTEXT_BINDINGS = 8 as const;
export const WORKBENCH_METHOD_PACKAGE_FORMAT = "fyagent-method-v1" as const;

export const WORKBENCH_METHOD_KINDS = ["method", "instruction"] as const;
export type WorkbenchMethodKind = (typeof WORKBENCH_METHOD_KINDS)[number];

export const WORKBENCH_METHOD_CHANGE_OPS = [
  "save",
  "rollback",
  "bindContext",
] as const;
export type WorkbenchMethodChangeOp =
  (typeof WORKBENCH_METHOD_CHANGE_OPS)[number];

export const WORKBENCH_METHOD_EXPORT_STATUSES = [
  "exported",
  "cancelled",
] as const;
export type WorkbenchMethodExportStatus =
  (typeof WORKBENCH_METHOD_EXPORT_STATUSES)[number];

export const WORKBENCH_METHODS_ERRORS = [
  "invalid",
  "unsafe_input",
  "too_long",
  "unsafe",
  "sensitive_content",
  "stale",
  "not_found",
  "expired",
  "unavailable",
  "storage",
  "pending_verification",
  "invalid_result",
  "failed",
] as const;
export type WorkbenchMethodsError = (typeof WORKBENCH_METHODS_ERRORS)[number];

export interface MethodContent {
  kind: "method";
  title: string;
  inputs: string[];
  steps: string[];
  checklist: string[];
  contextRefs: string[];
  capabilityLockRefs: string[];
}

export interface InstructionContent {
  kind: "instruction";
  title: string;
  inputs: string[];
  template: string;
  shortcutTag: string | null;
}

export type WorkbenchMethodContent = MethodContent | InstructionContent;

export interface WorkbenchMethodContextBinding {
  id: string;
  version: number;
}

export type WorkbenchMethodChange =
  | {
      op: "save";
      id: string;
      expectedRevision: number;
      content: WorkbenchMethodContent;
    }
  | {
      op: "rollback";
      id: string;
      expectedRevision: number;
      targetRevision: number;
    }
  | {
      op: "bindContext";
      id: string;
      expectedRevision: number;
      bindings: WorkbenchMethodContextBinding[];
    };

export interface WorkbenchMethodRevision {
  revision: number;
  parentRevision: number | null;
  restoredFrom: number | null;
  createdAtMs: number;
  content: WorkbenchMethodContent;
  requiresRebind: boolean;
  verified: boolean;
  completedRuns: number;
}

export interface WorkbenchMethodItem {
  id: string;
  currentRevision: number;
  revisions: WorkbenchMethodRevision[];
}

export interface WorkbenchMethodReuseStats {
  eligibleUsers: 0 | 1;
  reusedUsers: 0 | 1;
  rate: null | 0 | 1;
  pauseTemplateExpansion: boolean;
}

export interface WorkbenchMethodsSnapshot {
  scope: string;
  items: WorkbenchMethodItem[];
  reuse: WorkbenchMethodReuseStats;
}

export interface WorkbenchMethodPreviewRequest {
  id: string;
  revision: number;
  values: Record<string, string>;
  sample: boolean;
}

export interface WorkbenchMethodPreview {
  scope: string;
  id: string;
  revision: number;
  text: string;
  sample: boolean;
  requiresRebind: boolean;
  runToken: string | null;
}

export interface WorkbenchMethodDraftFromResultRequest {
  readonly op: "draftFromResult";
  readonly requestId: string;
}

export interface WorkbenchMethodDraftFromResultResponse {
  readonly scope: string;
  readonly requestId: string;
  readonly content: MethodContent;
}

export interface WorkbenchMethodExportPreviewRequest {
  id: string;
  revision: number;
}

export interface WorkbenchMethodExportPreview {
  scope: string;
  id: string;
  revision: number;
  content: string;
  token: string;
}

export interface WorkbenchMethodExportRequest {
  token: string;
}

export interface WorkbenchMethodExportResult {
  scope: string;
  token: string;
  status: WorkbenchMethodExportStatus;
}

export interface WorkbenchMethodUseRun {
  text: string;
  runToken: string;
}

export interface WorkbenchMethodsPort {
  read(scope: string): Promise<WorkbenchMethodsSnapshot>;
  update(
    scope: string,
    request: WorkbenchMethodChange,
  ): Promise<WorkbenchMethodsSnapshot>;
  preview(
    scope: string,
    request: WorkbenchMethodPreviewRequest,
  ): Promise<WorkbenchMethodPreview>;
  draftFromResult?(scope: string, requestId: string): Promise<MethodContent>;
  previewExport(
    scope: string,
    request: WorkbenchMethodExportPreviewRequest,
  ): Promise<WorkbenchMethodExportPreview>;
  export(
    scope: string,
    request: WorkbenchMethodExportRequest,
  ): Promise<WorkbenchMethodExportResult>;
  import(scope: string): Promise<WorkbenchMethodsSnapshot | null>;
}

export type MethodsParseOutcome<
  T,
  E extends WorkbenchMethodsError = WorkbenchMethodsError,
> =
  | { readonly ok: true; readonly value: T }
  | { readonly ok: false; readonly error: E };

const LOWERCASE_UUID_PATTERN =
  /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;
const NIL_UUID = "00000000-0000-0000-0000-000000000000";
const MAX_U32 = 0xffff_ffff;
const METHOD_INPUT_KEY_PATTERN = /^[\p{Alphabetic}\p{Number}_-]+$/u;

const utf8Encoder = new TextEncoder();

const SENSITIVE_PATTERNS: readonly RegExp[] = [
  /\b(?:sk|pk|rk)[-_](?:proj|live|test|ant|svcacct)?[-_a-zA-Z0-9]{12,}\b/,
  /\bsk-[A-Za-z0-9_-]{16,}\b/,
  /\b(?:gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,})\b/,
  /\b(?:AKIA|ASIA|AIDA|AROA)[0-9A-Z]{16}\b/,
  /\bAIza[0-9A-Za-z_-]{35}\b/,
  /\bxox[baprs]-[0-9A-Za-z-]{10,}\b/,
  /\b(?:hf_[A-Za-z0-9]{20,}|glpat-[A-Za-z0-9_-]{20,}|npm_[A-Za-z0-9]{20,}|pypi-[A-Za-z0-9_-]{20,})\b/,
  /\beyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\b/,
  /\b(?:Bearer|Basic)\s+[A-Za-z0-9._~+/=-]{12,}\b/i,
  /-----BEGIN\s+(?:[A-Z0-9 ]+\s+)?PRIVATE KEY-----/,
  /\b[a-z][a-z0-9+.-]*:\/\/[^/\s:@]{1,64}:[^/\s@]{4,}@/i,
  /\b(?:Cookie|Set-Cookie)\s*[:=]\s*[^\s;]{8,}/i,
  /(?:api[_-]?key|access[_-]?token|refresh[_-]?token|secret[_-]?key|client[_-]?secret|app[_-]?secret|private[_-]?key|password|passwd|pwd|auth[_-]?token|session[_-]?token)\s*[:=]\s*["']?[A-Za-z0-9._~+/!@#$%^&*-]{6,}/i,
  /(?:密码|口令|密钥|秘钥|私钥|令牌|验证码)\s*(?:是|为|[:：=])\s*["'“”]?[A-Za-z0-9._~+/!@#$%^&*-]{6,}/,
  /(?:身份证|证件号)\s*(?:是|为|[:：=])?\s*\d{17}[\dXx]\b/,
  /(?:银行卡|信用卡|卡号)\s*(?:是|为|[:：=])?\s*(?:\d[ -]?){13,19}/,
];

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

function isU32(value: unknown): value is number {
  return (
    typeof value === "number" &&
    Number.isSafeInteger(value) &&
    value >= 0 &&
    value <= MAX_U32
  );
}

function isPositiveU32(value: unknown): value is number {
  return isU32(value) && value >= 1;
}

function isNonNegativeSafeInt(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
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

function hasControlChar(
  text: string,
  allowWhitespaceControls: boolean,
): boolean {
  for (let i = 0; i < text.length; i += 1) {
    const code = text.charCodeAt(i);
    if (
      allowWhitespaceControls &&
      (code === 0x09 || code === 0x0a || code === 0x0d)
    ) {
      continue;
    }
    if ((code >= 0x00 && code <= 0x1f) || (code >= 0x7f && code <= 0x9f)) {
      return true;
    }
  }
  return false;
}

export function isNonNilLowercaseUuid(value: unknown): value is string {
  return (
    typeof value === "string" &&
    LOWERCASE_UUID_PATTERN.test(value) &&
    value !== NIL_UUID
  );
}

export function countUnicodeChars(text: string): number {
  let count = 0;
  for (const _char of text) {
    void _char;
    count += 1;
  }
  return count;
}

export function utf8ByteLength(text: string): number {
  return utf8Encoder.encode(text).byteLength;
}

export function containsSuspectedSensitiveContent(text: string): boolean {
  return SENSITIVE_PATTERNS.some((pattern) => pattern.test(text));
}

export function isValidMethodInputKey(value: unknown): value is string {
  return (
    typeof value === "string" &&
    value.length > 0 &&
    !hasLoneSurrogate(value) &&
    countUnicodeChars(value) <= WORKBENCH_METHODS_MAX_INPUT_KEY_CHARS &&
    METHOD_INPUT_KEY_PATTERN.test(value)
  );
}

export function buildMethodBody(content: WorkbenchMethodContent): string {
  if (content.kind === "instruction") {
    return content.template;
  }
  const lines = [content.title];
  for (let i = 0; i < content.steps.length; i += 1) {
    lines.push(`${String(i + 1)}. ${content.steps[i]}`);
  }
  lines.push("");
  lines.push("完成检查");
  for (const item of content.checklist) {
    lines.push(`- ${item}`);
  }
  return lines.join("\n");
}

export function scanMethodPlaceholders(
  body: string,
): MethodsParseOutcome<string[], "invalid" | "too_long"> {
  let rest = body;
  const keys: string[] = [];
  const seen = new Set<string>();
  while (true) {
    const openIdx = rest.indexOf("{{");
    if (openIdx === -1) {
      if (rest.includes("}}")) {
        return { ok: false, error: "invalid" };
      }
      break;
    }
    const literal = rest.slice(0, openIdx);
    if (literal.includes("}}")) {
      return { ok: false, error: "invalid" };
    }
    const tail = rest.slice(openIdx + 2);
    const closeIdx = tail.indexOf("}}");
    if (closeIdx === -1) {
      return { ok: false, error: "invalid" };
    }
    const key = tail.slice(0, closeIdx);
    if (!isValidMethodInputKey(key)) {
      return { ok: false, error: "invalid" };
    }
    if (!seen.has(key)) {
      seen.add(key);
      keys.push(key);
      if (keys.length > WORKBENCH_METHODS_MAX_ITEMS) {
        return { ok: false, error: "too_long" };
      }
    }
    rest = tail.slice(closeIdx + 2);
  }
  return { ok: true, value: keys };
}

function validateTextField(
  value: unknown,
  options: {
    readonly checkSensitive: boolean;
    readonly allowWhitespaceControls: boolean;
    readonly maxChars?: number;
  },
): MethodsParseOutcome<string, "invalid" | "too_long" | "unsafe"> {
  if (
    typeof value !== "string" ||
    hasLoneSurrogate(value) ||
    value.includes("\uFEFF") ||
    value.trim().length === 0 ||
    hasControlChar(value, options.allowWhitespaceControls)
  ) {
    return { ok: false, error: "invalid" };
  }
  if (utf8ByteLength(value) > WORKBENCH_METHODS_MAX_BYTES) {
    return { ok: false, error: "too_long" };
  }
  if (
    options.maxChars !== undefined &&
    countUnicodeChars(value) > options.maxChars
  ) {
    return { ok: false, error: "invalid" };
  }
  if (options.checkSensitive && containsSuspectedSensitiveContent(value)) {
    return { ok: false, error: "unsafe" };
  }
  return { ok: true, value };
}

function parseUniqueInputs(
  value: unknown,
): MethodsParseOutcome<string[], "invalid" | "too_long"> {
  if (!Array.isArray(value)) {
    return { ok: false, error: "invalid" };
  }
  if (value.length > WORKBENCH_METHODS_MAX_ITEMS) {
    return { ok: false, error: "too_long" };
  }
  const seen = new Set<string>();
  const normalized: string[] = [];
  for (const entry of value) {
    if (!isValidMethodInputKey(entry) || seen.has(entry)) {
      return { ok: false, error: "invalid" };
    }
    seen.add(entry);
    normalized.push(entry);
  }
  return { ok: true, value: normalized };
}

function parseUniqueUuidRefs(
  value: unknown,
): MethodsParseOutcome<string[], "unsafe_input"> {
  if (!Array.isArray(value) || value.length > WORKBENCH_METHODS_MAX_ITEMS) {
    return { ok: false, error: "unsafe_input" };
  }
  const seen = new Set<string>();
  const normalized: string[] = [];
  for (const entry of value) {
    if (!isNonNilLowercaseUuid(entry) || seen.has(entry)) {
      return { ok: false, error: "unsafe_input" };
    }
    seen.add(entry);
    normalized.push(entry);
  }
  return { ok: true, value: normalized };
}

const METHOD_CONTENT_KEYS = [
  "kind",
  "title",
  "inputs",
  "steps",
  "checklist",
  "contextRefs",
  "capabilityLockRefs",
] as const;

const INSTRUCTION_CONTENT_KEYS = [
  "kind",
  "title",
  "inputs",
  "template",
  "shortcutTag",
] as const;

function parseContent(
  value: unknown,
  options: { readonly checkSensitive: boolean },
): MethodsParseOutcome<
  WorkbenchMethodContent,
  "invalid" | "unsafe_input" | "too_long" | "unsafe"
> {
  if (!isPlainRecord(value) || typeof value.kind !== "string") {
    return { ok: false, error: "unsafe_input" };
  }

  if (value.kind === "method") {
    if (!hasExactOwnKeys(value, METHOD_CONTENT_KEYS)) {
      return { ok: false, error: "unsafe_input" };
    }
    const title = validateTextField(value.title, {
      checkSensitive: options.checkSensitive,
      allowWhitespaceControls: false,
      maxChars: WORKBENCH_METHODS_MAX_TITLE_CHARS,
    });
    if (!title.ok) return title;

    const inputs = parseUniqueInputs(value.inputs);
    if (!inputs.ok) return inputs;

    const steps: string[] = [];
    if (
      !Array.isArray(value.steps) ||
      value.steps.length === 0 ||
      value.steps.length > WORKBENCH_METHODS_MAX_ITEMS
    ) {
      return { ok: false, error: "invalid" };
    }
    for (const rawStep of value.steps) {
      const step = validateTextField(rawStep, {
        checkSensitive: options.checkSensitive,
        allowWhitespaceControls: true,
      });
      if (!step.ok) return step;
      steps.push(step.value);
    }

    const checklist: string[] = [];
    if (
      !Array.isArray(value.checklist) ||
      value.checklist.length === 0 ||
      value.checklist.length > WORKBENCH_METHODS_MAX_ITEMS
    ) {
      return { ok: false, error: "invalid" };
    }
    for (const rawItem of value.checklist) {
      const item = validateTextField(rawItem, {
        checkSensitive: options.checkSensitive,
        allowWhitespaceControls: true,
      });
      if (!item.ok) return item;
      checklist.push(item.value);
    }

    const contextRefs = parseUniqueUuidRefs(value.contextRefs);
    if (!contextRefs.ok) return contextRefs;

    const capabilityLockRefs = parseUniqueUuidRefs(value.capabilityLockRefs);
    if (!capabilityLockRefs.ok) return capabilityLockRefs;

    const content: MethodContent = {
      kind: "method",
      title: title.value,
      inputs: inputs.value,
      steps,
      checklist,
      contextRefs: contextRefs.value,
      capabilityLockRefs: capabilityLockRefs.value,
    };
    const bodyCheck = validateContentPlaceholdersAndBody(
      content,
      options.checkSensitive,
    );
    if (!bodyCheck.ok) return bodyCheck;
    return { ok: true, value: content };
  }

  if (value.kind === "instruction") {
    if (!hasExactOwnKeys(value, INSTRUCTION_CONTENT_KEYS)) {
      return { ok: false, error: "unsafe_input" };
    }
    const title = validateTextField(value.title, {
      checkSensitive: options.checkSensitive,
      allowWhitespaceControls: false,
      maxChars: WORKBENCH_METHODS_MAX_TITLE_CHARS,
    });
    if (!title.ok) return title;

    const inputs = parseUniqueInputs(value.inputs);
    if (!inputs.ok) return inputs;

    const template = validateTextField(value.template, {
      checkSensitive: options.checkSensitive,
      allowWhitespaceControls: true,
    });
    if (!template.ok) return template;

    let shortcutTag: string | null = null;
    if (value.shortcutTag !== null) {
      const tag = validateTextField(value.shortcutTag, {
        checkSensitive: options.checkSensitive,
        allowWhitespaceControls: false,
        maxChars: WORKBENCH_METHODS_MAX_SHORTCUT_TAG_CHARS,
      });
      if (!tag.ok) return tag;
      shortcutTag = tag.value;
    }

    const content: InstructionContent = {
      kind: "instruction",
      title: title.value,
      inputs: inputs.value,
      template: template.value,
      shortcutTag,
    };
    const bodyCheck = validateContentPlaceholdersAndBody(
      content,
      options.checkSensitive,
    );
    if (!bodyCheck.ok) return bodyCheck;
    return { ok: true, value: content };
  }

  return { ok: false, error: "unsafe_input" };
}

function validateContentPlaceholdersAndBody(
  content: WorkbenchMethodContent,
  checkSensitive: boolean,
): MethodsParseOutcome<true, "invalid" | "too_long" | "unsafe"> {
  const body = buildMethodBody(content);
  const bodyTextCheck = validateTextField(body, {
    checkSensitive,
    allowWhitespaceControls: true,
  });
  if (!bodyTextCheck.ok) return bodyTextCheck;

  const scanned = scanMethodPlaceholders(body);
  if (!scanned.ok) return scanned;

  if (scanned.value.length !== content.inputs.length) {
    return { ok: false, error: "invalid" };
  }
  const declared = new Set(content.inputs);
  for (const usedKey of scanned.value) {
    if (!declared.has(usedKey)) {
      return { ok: false, error: "invalid" };
    }
  }
  return { ok: true, value: true };
}

export function extractWorkbenchMethodsErrorCode(
  error: unknown,
): WorkbenchMethodsError | null {
  if (typeof error === "string") {
    const trimmed = error.trim();
    return WORKBENCH_METHODS_ERRORS.find((code) => code === trimmed) ?? null;
  }
  if (error instanceof Error) {
    const trimmed = error.message.trim();
    return WORKBENCH_METHODS_ERRORS.find((code) => code === trimmed) ?? null;
  }
  if (isPlainRecord(error)) {
    if (typeof error.code === "string") {
      const trimmed = error.code.trim();
      const matched = WORKBENCH_METHODS_ERRORS.find((code) => code === trimmed);
      if (matched) return matched;
    }
    if (typeof error.message === "string") {
      const trimmed = error.message.trim();
      const matched = WORKBENCH_METHODS_ERRORS.find((code) => code === trimmed);
      if (matched) return matched;
    }
  }
  return null;
}

export function sanitizeWorkbenchMethodsScope(
  scope: unknown,
): MethodsParseOutcome<string, "unsafe_input"> {
  if (!isNonNilLowercaseUuid(scope)) {
    return { ok: false, error: "unsafe_input" };
  }
  return { ok: true, value: scope };
}

const SAVE_CHANGE_KEYS = ["op", "id", "expectedRevision", "content"] as const;

const ROLLBACK_CHANGE_KEYS = [
  "op",
  "id",
  "expectedRevision",
  "targetRevision",
] as const;

const BIND_CONTEXT_CHANGE_KEYS = [
  "op",
  "id",
  "expectedRevision",
  "bindings",
] as const;

const CONTEXT_BINDING_KEYS = ["id", "version"] as const;

export function sanitizeWorkbenchMethodChange(
  request: unknown,
): MethodsParseOutcome<
  WorkbenchMethodChange,
  "invalid" | "unsafe_input" | "too_long" | "unsafe"
> {
  if (
    !isPlainRecord(request) ||
    !isOneOf(request.op, WORKBENCH_METHOD_CHANGE_OPS)
  ) {
    return { ok: false, error: "unsafe_input" };
  }

  if (request.op === "save") {
    if (
      !hasExactOwnKeys(request, SAVE_CHANGE_KEYS) ||
      !isNonNilLowercaseUuid(request.id) ||
      !isU32(request.expectedRevision) ||
      request.expectedRevision === MAX_U32
    ) {
      return { ok: false, error: "unsafe_input" };
    }
    const content = parseContent(request.content, { checkSensitive: true });
    if (!content.ok) return content;
    return {
      ok: true,
      value: {
        op: "save",
        id: request.id,
        expectedRevision: request.expectedRevision,
        content: content.value,
      },
    };
  }

  if (request.op === "rollback") {
    if (
      !hasExactOwnKeys(request, ROLLBACK_CHANGE_KEYS) ||
      !isNonNilLowercaseUuid(request.id) ||
      !isPositiveU32(request.expectedRevision) ||
      request.expectedRevision < 2 ||
      request.expectedRevision === MAX_U32 ||
      !isPositiveU32(request.targetRevision) ||
      request.targetRevision >= request.expectedRevision
    ) {
      return { ok: false, error: "unsafe_input" };
    }

    return {
      ok: true,
      value: {
        op: "rollback",
        id: request.id,
        expectedRevision: request.expectedRevision,
        targetRevision: request.targetRevision,
      },
    };
  }

  if (
    !hasExactOwnKeys(request, BIND_CONTEXT_CHANGE_KEYS) ||
    !isNonNilLowercaseUuid(request.id) ||
    !isPositiveU32(request.expectedRevision) ||
    request.expectedRevision === MAX_U32 ||
    !Array.isArray(request.bindings) ||
    request.bindings.length === 0 ||
    request.bindings.length > WORKBENCH_METHODS_MAX_CONTEXT_BINDINGS
  ) {
    return { ok: false, error: "unsafe_input" };
  }

  const seenBindingIds = new Set<string>();
  const bindings: WorkbenchMethodContextBinding[] = [];
  for (const rawBinding of request.bindings) {
    if (
      !isPlainRecord(rawBinding) ||
      !hasExactOwnKeys(rawBinding, CONTEXT_BINDING_KEYS) ||
      !isNonNilLowercaseUuid(rawBinding.id) ||
      !isPositiveSafeInt(rawBinding.version) ||
      seenBindingIds.has(rawBinding.id)
    ) {
      return { ok: false, error: "unsafe_input" };
    }
    seenBindingIds.add(rawBinding.id);
    bindings.push({
      id: rawBinding.id,
      version: rawBinding.version,
    });
  }

  return {
    ok: true,
    value: {
      op: "bindContext",
      id: request.id,
      expectedRevision: request.expectedRevision,
      bindings,
    },
  };
}

const PREVIEW_REQUEST_KEYS = ["id", "revision", "values", "sample"] as const;

export function sanitizeWorkbenchMethodPreviewRequest(
  request: unknown,
): MethodsParseOutcome<
  WorkbenchMethodPreviewRequest,
  "invalid" | "unsafe_input" | "too_long" | "unsafe"
> {
  if (
    !isPlainRecord(request) ||
    !hasExactOwnKeys(request, PREVIEW_REQUEST_KEYS) ||
    !isNonNilLowercaseUuid(request.id) ||
    !isPositiveU32(request.revision) ||
    typeof request.sample !== "boolean" ||
    !isPlainRecord(request.values)
  ) {
    return { ok: false, error: "unsafe_input" };
  }

  const keys = Object.keys(request.values);
  if (keys.length > WORKBENCH_METHODS_MAX_ITEMS) {
    return { ok: false, error: "too_long" };
  }

  const normalizedValues: Record<string, string> = {};
  for (const key of keys) {
    if (!isValidMethodInputKey(key)) {
      return { ok: false, error: "invalid" };
    }
    const rawValue = request.values[key];
    const validated = validateTextField(rawValue, {
      checkSensitive: true,
      allowWhitespaceControls: true,
    });
    if (!validated.ok) return validated;
    Object.defineProperty(normalizedValues, key, {
      value: validated.value,
      enumerable: true,
      writable: true,
      configurable: true,
    });
  }

  return {
    ok: true,
    value: {
      id: request.id,
      revision: request.revision,
      values: normalizedValues,
      sample: request.sample,
    },
  };
}

const EXPORT_PREVIEW_REQUEST_KEYS = ["id", "revision"] as const;

export function sanitizeWorkbenchMethodExportPreviewRequest(
  request: unknown,
): MethodsParseOutcome<WorkbenchMethodExportPreviewRequest, "unsafe_input"> {
  if (
    !isPlainRecord(request) ||
    !hasExactOwnKeys(request, EXPORT_PREVIEW_REQUEST_KEYS) ||
    !isNonNilLowercaseUuid(request.id) ||
    !isPositiveU32(request.revision)
  ) {
    return { ok: false, error: "unsafe_input" };
  }
  return {
    ok: true,
    value: {
      id: request.id,
      revision: request.revision,
    },
  };
}

const EXPORT_REQUEST_KEYS = ["token"] as const;

export function sanitizeWorkbenchMethodExportRequest(
  request: unknown,
): MethodsParseOutcome<WorkbenchMethodExportRequest, "unsafe_input"> {
  if (
    !isPlainRecord(request) ||
    !hasExactOwnKeys(request, EXPORT_REQUEST_KEYS) ||
    !isNonNilLowercaseUuid(request.token)
  ) {
    return { ok: false, error: "unsafe_input" };
  }
  return {
    ok: true,
    value: {
      token: request.token,
    },
  };
}

export function sanitizeWorkbenchMethodDraftFromResultRequest(
  requestId: unknown,
): MethodsParseOutcome<WorkbenchMethodDraftFromResultRequest, "unsafe_input"> {
  if (!isNonNilLowercaseUuid(requestId)) {
    return { ok: false, error: "unsafe_input" };
  }
  return {
    ok: true,
    value: {
      op: "draftFromResult",
      requestId,
    },
  };
}

const SNAPSHOT_KEYS = ["scope", "items", "reuse"] as const;
const ITEM_KEYS = ["id", "currentRevision", "revisions"] as const;
const REVISION_KEYS = [
  "revision",
  "parentRevision",
  "restoredFrom",
  "createdAtMs",
  "content",
  "requiresRebind",
  "verified",
  "completedRuns",
] as const;
const REUSE_KEYS = [
  "eligibleUsers",
  "reusedUsers",
  "rate",
  "pauseTemplateExpansion",
] as const;

function parseReuseStats(value: unknown): WorkbenchMethodReuseStats | null {
  if (!isPlainRecord(value) || !hasExactOwnKeys(value, REUSE_KEYS)) {
    return null;
  }
  if (
    (value.eligibleUsers !== 0 && value.eligibleUsers !== 1) ||
    (value.reusedUsers !== 0 && value.reusedUsers !== 1) ||
    typeof value.pauseTemplateExpansion !== "boolean"
  ) {
    return null;
  }
  if (value.reusedUsers > value.eligibleUsers) {
    return null;
  }
  const expectedRate = value.eligibleUsers === 0 ? null : value.reusedUsers;
  if (value.rate !== expectedRate) {
    return null;
  }
  const expectedPause = value.reusedUsers !== 1;
  if (value.pauseTemplateExpansion !== expectedPause) {
    return null;
  }
  return {
    eligibleUsers: value.eligibleUsers,
    reusedUsers: value.reusedUsers,
    rate: expectedRate,
    pauseTemplateExpansion: value.pauseTemplateExpansion,
  };
}

function parseItem(value: unknown): WorkbenchMethodItem | null {
  if (
    !isPlainRecord(value) ||
    !hasExactOwnKeys(value, ITEM_KEYS) ||
    !isNonNilLowercaseUuid(value.id) ||
    !isPositiveU32(value.currentRevision) ||
    !Array.isArray(value.revisions) ||
    value.revisions.length === 0 ||
    value.revisions.length !== value.currentRevision
  ) {
    return null;
  }

  let expectedKind: WorkbenchMethodKind | null = null;
  let prevCreatedAtMs = 0;
  const revisions: WorkbenchMethodRevision[] = [];

  for (let i = 0; i < value.revisions.length; i += 1) {
    const rawRev = value.revisions[i];
    if (!isPlainRecord(rawRev) || !hasExactOwnKeys(rawRev, REVISION_KEYS)) {
      return null;
    }
    const expectedRev = i + 1;
    const expectedParent = i === 0 ? null : i;
    if (
      rawRev.revision !== expectedRev ||
      rawRev.parentRevision !== expectedParent ||
      !isPositiveSafeInt(rawRev.createdAtMs) ||
      rawRev.createdAtMs < prevCreatedAtMs ||
      typeof rawRev.requiresRebind !== "boolean" ||
      typeof rawRev.verified !== "boolean" ||
      !isNonNegativeSafeInt(rawRev.completedRuns)
    ) {
      return null;
    }
    if (rawRev.restoredFrom !== null) {
      if (
        !isPositiveU32(rawRev.restoredFrom) ||
        rawRev.restoredFrom >= expectedRev
      ) {
        return null;
      }
    }
    if (rawRev.verified !== rawRev.completedRuns >= 2) {
      return null;
    }
    const content = parseContent(rawRev.content, { checkSensitive: false });
    if (!content.ok) {
      return null;
    }
    // A saved local binding can expire after a successful run. Its history
    // remains valid, but an unbound import cannot claim any prior runs.
    if (
      rawRev.requiresRebind &&
      rawRev.completedRuns > 0 &&
      (content.value.kind !== "method" ||
        content.value.contextRefs.length === 0 ||
        content.value.capabilityLockRefs.length > 0)
    ) {
      return null;
    }
    if (expectedKind === null) {
      expectedKind = content.value.kind;
    } else if (content.value.kind !== expectedKind) {
      return null;
    }
    prevCreatedAtMs = rawRev.createdAtMs;
    revisions.push({
      revision: expectedRev,
      parentRevision: expectedParent,
      restoredFrom: rawRev.restoredFrom,
      createdAtMs: rawRev.createdAtMs,
      content: content.value,
      requiresRebind: rawRev.requiresRebind,
      verified: rawRev.verified,
      completedRuns: rawRev.completedRuns,
    });
  }

  return {
    id: value.id,
    currentRevision: value.currentRevision,
    revisions,
  };
}

export function parseWorkbenchMethodsSnapshot(
  value: unknown,
  expectedScope: string,
  expectedChange?: WorkbenchMethodChange,
): MethodsParseOutcome<WorkbenchMethodsSnapshot, "invalid_result"> {
  if (
    !isPlainRecord(value) ||
    !hasExactOwnKeys(value, SNAPSHOT_KEYS) ||
    !isNonNilLowercaseUuid(value.scope) ||
    value.scope !== expectedScope ||
    !Array.isArray(value.items)
  ) {
    return { ok: false, error: "invalid_result" };
  }

  const reuse = parseReuseStats(value.reuse);
  if (!reuse) {
    return { ok: false, error: "invalid_result" };
  }

  const seenIds = new Set<string>();
  const items: WorkbenchMethodItem[] = [];
  for (const rawItem of value.items) {
    const item = parseItem(rawItem);
    if (!item || seenIds.has(item.id)) {
      return { ok: false, error: "invalid_result" };
    }
    seenIds.add(item.id);
    items.push(item);
  }

  if (expectedChange) {
    const updated = items.find((item) => item.id === expectedChange.id);
    if (
      !updated ||
      updated.currentRevision !== expectedChange.expectedRevision + 1
    ) {
      return { ok: false, error: "invalid_result" };
    }
    const latest = updated.revisions[updated.revisions.length - 1];
    if (!latest) {
      return { ok: false, error: "invalid_result" };
    }
    if (expectedChange.op === "save") {
      if (
        latest.restoredFrom !== null ||
        latest.content.kind !== expectedChange.content.kind ||
        latest.content.title !== expectedChange.content.title
      ) {
        return { ok: false, error: "invalid_result" };
      }
    } else if (expectedChange.op === "rollback") {
      if (latest.restoredFrom !== expectedChange.targetRevision) {
        return { ok: false, error: "invalid_result" };
      }
    } else {
      const previous = updated.revisions[updated.revisions.length - 2];
      if (
        latest.restoredFrom !== null ||
        latest.content.kind !== "method" ||
        !previous ||
        previous.content.kind !== "method"
      ) {
        return { ok: false, error: "invalid_result" };
      }
      const expectedIds = new Set(
        expectedChange.bindings.map((binding) => binding.id),
      );
      if (
        expectedIds.size !== expectedChange.bindings.length ||
        latest.content.contextRefs.length !== expectedIds.size ||
        !latest.content.contextRefs.every((id) => expectedIds.has(id))
      ) {
        return { ok: false, error: "invalid_result" };
      }
      const previousLocks = new Set(previous.content.capabilityLockRefs);
      if (
        latest.content.capabilityLockRefs.some((ref) => !previousLocks.has(ref))
      ) {
        return { ok: false, error: "invalid_result" };
      }
    }
  }

  return {
    ok: true,
    value: {
      scope: value.scope,
      items,
      reuse,
    },
  };
}

const PREVIEW_RESPONSE_KEYS = [
  "scope",
  "id",
  "revision",
  "text",
  "sample",
  "requiresRebind",
  "runToken",
] as const;

export function parseWorkbenchMethodPreview(
  value: unknown,
  expectedScope: string,
  request: WorkbenchMethodPreviewRequest,
): MethodsParseOutcome<WorkbenchMethodPreview, "invalid_result"> {
  if (
    !isPlainRecord(value) ||
    !hasExactOwnKeys(value, PREVIEW_RESPONSE_KEYS) ||
    value.scope !== expectedScope ||
    value.id !== request.id ||
    value.revision !== request.revision ||
    value.sample !== request.sample ||
    typeof value.requiresRebind !== "boolean"
  ) {
    return { ok: false, error: "invalid_result" };
  }

  const textCheck = validateTextField(value.text, {
    checkSensitive: false,
    allowWhitespaceControls: true,
  });
  if (!textCheck.ok) {
    return { ok: false, error: "invalid_result" };
  }

  const mustBeTokenless = value.sample || value.requiresRebind;
  let runToken: string | null;
  if (mustBeTokenless) {
    if (value.runToken !== null) {
      return { ok: false, error: "invalid_result" };
    }
    runToken = null;
  } else {
    if (!isNonNilLowercaseUuid(value.runToken)) {
      return { ok: false, error: "invalid_result" };
    }
    runToken = value.runToken;
  }

  return {
    ok: true,
    value: {
      scope: value.scope,
      id: value.id,
      revision: value.revision,
      text: textCheck.value,
      sample: value.sample,
      requiresRebind: value.requiresRebind,
      runToken,
    },
  };
}

const PACKAGE_KEYS = ["format", "content"] as const;
const SHARED_METHOD_KEYS = [
  "kind",
  "title",
  "inputs",
  "steps",
  "checklist",
  "needsContext",
  "needsCapabilities",
] as const;

function isValidSharedExportPackageJson(rawJson: string): boolean {
  if (
    hasLoneSurrogate(rawJson) ||
    rawJson.trim().length === 0 ||
    utf8ByteLength(rawJson) > WORKBENCH_METHODS_MAX_PACKAGE_BYTES
  ) {
    return false;
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(rawJson);
  } catch {
    return false;
  }
  if (
    !isPlainRecord(parsed) ||
    !hasExactOwnKeys(parsed, PACKAGE_KEYS) ||
    parsed.format !== WORKBENCH_METHOD_PACKAGE_FORMAT ||
    !isPlainRecord(parsed.content)
  ) {
    return false;
  }
  const shared = parsed.content;
  if (shared.kind === "method") {
    if (
      !hasExactOwnKeys(shared, SHARED_METHOD_KEYS) ||
      typeof shared.needsContext !== "boolean" ||
      typeof shared.needsCapabilities !== "boolean"
    ) {
      return false;
    }
    const contentCheck = parseContent(
      {
        kind: "method",
        title: shared.title,
        inputs: shared.inputs,
        steps: shared.steps,
        checklist: shared.checklist,
        contextRefs: [],
        capabilityLockRefs: [],
      },
      { checkSensitive: false },
    );
    return contentCheck.ok;
  }
  if (shared.kind === "instruction") {
    const contentCheck = parseContent(shared, { checkSensitive: false });
    return contentCheck.ok;
  }
  return false;
}

const EXPORT_PREVIEW_RESPONSE_KEYS = [
  "scope",
  "id",
  "revision",
  "content",
  "token",
] as const;

export function parseWorkbenchMethodExportPreview(
  value: unknown,
  expectedScope: string,
  request: WorkbenchMethodExportPreviewRequest,
): MethodsParseOutcome<WorkbenchMethodExportPreview, "invalid_result"> {
  if (
    !isPlainRecord(value) ||
    !hasExactOwnKeys(value, EXPORT_PREVIEW_RESPONSE_KEYS) ||
    value.scope !== expectedScope ||
    value.id !== request.id ||
    value.revision !== request.revision ||
    typeof value.content !== "string" ||
    !isNonNilLowercaseUuid(value.token) ||
    !isValidSharedExportPackageJson(value.content)
  ) {
    return { ok: false, error: "invalid_result" };
  }

  return {
    ok: true,
    value: {
      scope: value.scope,
      id: value.id,
      revision: value.revision,
      content: value.content,
      token: value.token,
    },
  };
}

const EXPORT_RESULT_KEYS = ["scope", "token", "status"] as const;

export function parseWorkbenchMethodExportResult(
  value: unknown,
  expectedScope: string,
  request: WorkbenchMethodExportRequest,
): MethodsParseOutcome<WorkbenchMethodExportResult, "invalid_result"> {
  if (
    !isPlainRecord(value) ||
    !hasExactOwnKeys(value, EXPORT_RESULT_KEYS) ||
    value.scope !== expectedScope ||
    value.token !== request.token ||
    !isOneOf(value.status, WORKBENCH_METHOD_EXPORT_STATUSES)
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

const DRAFT_FROM_RESULT_RESPONSE_KEYS = [
  "scope",
  "requestId",
  "content",
] as const;

export function parseWorkbenchMethodDraftContent(
  value: unknown,
): MethodsParseOutcome<MethodContent, "invalid_result" | "unsafe"> {
  if (
    !isPlainRecord(value) ||
    value.kind !== "method" ||
    !hasExactOwnKeys(value, METHOD_CONTENT_KEYS) ||
    !Array.isArray(value.contextRefs) ||
    value.contextRefs.length !== 0 ||
    !Array.isArray(value.capabilityLockRefs) ||
    value.capabilityLockRefs.length !== 0
  ) {
    return { ok: false, error: "invalid_result" };
  }

  const parsed = parseContent(value, { checkSensitive: true });
  if (!parsed.ok) {
    return {
      ok: false,
      error: parsed.error === "unsafe" ? "unsafe" : "invalid_result",
    };
  }
  if (
    parsed.value.kind !== "method" ||
    parsed.value.contextRefs.length !== 0 ||
    parsed.value.capabilityLockRefs.length !== 0
  ) {
    return { ok: false, error: "invalid_result" };
  }

  return {
    ok: true,
    value: {
      kind: "method",
      title: parsed.value.title,
      inputs: [...parsed.value.inputs],
      steps: [...parsed.value.steps],
      checklist: [...parsed.value.checklist],
      contextRefs: [],
      capabilityLockRefs: [],
    },
  };
}

export function parseWorkbenchMethodDraftFromResult(
  value: unknown,
  expectedScope: string,
  expectedRequestId: string,
): MethodsParseOutcome<MethodContent, "invalid_result" | "unsafe"> {
  if (
    !isNonNilLowercaseUuid(expectedScope) ||
    !isNonNilLowercaseUuid(expectedRequestId) ||
    !isPlainRecord(value) ||
    !hasExactOwnKeys(value, DRAFT_FROM_RESULT_RESPONSE_KEYS) ||
    !isNonNilLowercaseUuid(value.scope) ||
    value.scope !== expectedScope ||
    !isNonNilLowercaseUuid(value.requestId) ||
    value.requestId !== expectedRequestId
  ) {
    return { ok: false, error: "invalid_result" };
  }

  return parseWorkbenchMethodDraftContent(value.content);
}
