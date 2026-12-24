import { AGENT_CATALOG_IDS, type AgentCatalogId } from "./directory";

export const WORKBENCH_MEMORY_MAX_TEXT_CHARS = 4000 as const;
export const WORKBENCH_MEMORY_MAX_RULE_KEY_CHARS = 80 as const;
export const WORKBENCH_MEMORY_DIRECT_AGENT_ID: AgentCatalogId = "codex";

const MEMORY_PROPOSALS = ["lead", "check"] as const;
type MemoryProposal = (typeof MEMORY_PROPOSALS)[number];
export const MEMORY_PROPOSAL_TEXT: Readonly<Record<MemoryProposal, string>> = {
  lead: "开头先给出是否建议合作的判断。",
  check: "单列没有官方依据的优惠。",
};

export const WORKBENCH_MEMORY_SCOPES = ["project", "personal"] as const;
export type MemoryScope = (typeof WORKBENCH_MEMORY_SCOPES)[number];

export const WORKBENCH_MEMORY_ORIGINS = [
  "manual",
  "repository",
  "conversation",
] as const;
export type MemoryOrigin = (typeof WORKBENCH_MEMORY_ORIGINS)[number];
export const CODEX_CONVERSATION_LOCATOR = "Codex 本人发言";

export const WORKBENCH_MEMORY_MAX_LOCATOR_CHARS = 256 as const;

export const WORKBENCH_MEMORY_ERRORS = [
  "unsafe_input",
  "too_long",
  "sensitive_content",
  "stale",
  "not_found",
  "invalid_subset",
  "unavailable",
  "storage",
  "pending_verification",
  "invalid_result",
  "failed",
] as const;

export type WorkbenchMemoryError = (typeof WORKBENCH_MEMORY_ERRORS)[number];

export interface Capture {
  id: string;
  version: number;
  text: string;
  origin: MemoryOrigin;
  locator: string;
  capturedAtMs: number;
  confidence: "unknown";
  reviewDue: boolean;
  proposal?: MemoryProposal;
  proposalSource?: string;
}

export interface Item {
  id: string;
  version: number;
  text: string;
  origin: MemoryOrigin;
  locator: string;
  capturedAtMs: number;
  confidence: "user_confirmed";
  scope: MemoryScope;
  allowedAgents: AgentCatalogId[];
  expiresAtMs: number | null;
  ruleKey: string | null;
  paused: boolean;
  expired: boolean;
  proposal?: MemoryProposal;
}

export type MemoryChange =
  | {
      kind: "adoptProposal";
      id: string;
      version: number;
      proposal: MemoryProposal;
      proposalSource: string;
    }
  | {
      kind: "capture";
      text: string;
    }
  | {
      kind: "dismiss";
      id: string;
      version: number;
    }
  | {
      kind: "confirm";
      id: string;
      version: number;
      text: string;
      scope: MemoryScope;
      allowedAgents: AgentCatalogId[];
      expiresAtMs: number | null;
      ruleKey: string | null;
    }
  | {
      kind: "pause";
      id: string;
      version: number;
      paused: boolean;
    }
  | {
      kind: "withdraw";
      id: string;
      version: number;
    }
  | {
      kind: "narrow";
      id: string;
      version: number;
      allowedAgents: AgentCatalogId[];
    }
  | {
      kind: "retryCleanup";
    };

export interface WorkbenchMemoryUpdateRequest {
  expectedRevision: string | null;
  change: MemoryChange;
}

export interface WorkbenchMemorySnapshot {
  scope: string;
  revision: string | null;
  captures: Capture[];
  items: Item[];
  cleanupPending: number;
  cleanupTargets?: {
    targetId: string;
    filename: "AGENTS.md" | "CLAUDE.md";
    folder: string;
    status: "offline" | "changed" | "unverified" | "cleared";
  }[];
}

export interface WorkbenchMemoryPort {
  read(scope: string): Promise<WorkbenchMemorySnapshot>;
  update(
    scope: string,
    request: WorkbenchMemoryUpdateRequest,
  ): Promise<WorkbenchMemorySnapshot>;
}

export type MemoryParseOutcome<
  T,
  E extends WorkbenchMemoryError = WorkbenchMemoryError,
> =
  | { readonly ok: true; readonly value: T }
  | { readonly ok: false; readonly error: E };

const LOWERCASE_UUID_PATTERN =
  /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;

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

function isValidMemoryLocator(value: unknown): value is string {
  return (
    typeof value === "string" &&
    value.length > 0 &&
    value.trim() === value &&
    !hasUnsafeStringScalar(value) &&
    !hasControlChar(value) &&
    countUnicodeChars(value) <= WORKBENCH_MEMORY_MAX_LOCATOR_CHARS
  );
}

function isProposalSource(value: unknown): value is string {
  return (
    typeof value === "string" &&
    value.length > 0 &&
    !/\s/u.test(value) &&
    !hasUnsafeStringScalar(value) &&
    !hasControlChar(value) &&
    countUnicodeChars(value) <= 256
  );
}

function permitsProposal(value: Record<string, unknown>): boolean {
  return (
    value.origin === "manual" ||
    (value.origin === "conversation" &&
      value.locator === CODEX_CONVERSATION_LOCATOR)
  );
}

export function isLowercaseUuid(value: unknown): value is string {
  return typeof value === "string" && LOWERCASE_UUID_PATTERN.test(value);
}

export function countUnicodeChars(text: string): number {
  let count = 0;
  for (const _char of text) {
    void _char;
    count += 1;
  }
  return count;
}

export function containsSuspectedSensitiveContent(text: string): boolean {
  return SENSITIVE_PATTERNS.some((pattern) => pattern.test(text));
}

export function validateMemoryText(
  value: unknown,
): MemoryParseOutcome<
  string,
  "unsafe_input" | "too_long" | "sensitive_content"
> {
  if (
    typeof value !== "string" ||
    hasUnsafeStringScalar(value) ||
    value.trim().length === 0
  ) {
    return { ok: false, error: "unsafe_input" };
  }
  if (countUnicodeChars(value) > WORKBENCH_MEMORY_MAX_TEXT_CHARS) {
    return { ok: false, error: "too_long" };
  }
  if (containsSuspectedSensitiveContent(value)) {
    return { ok: false, error: "sensitive_content" };
  }
  return { ok: true, value };
}

export function normalizeRuleKey(
  value: unknown,
): MemoryParseOutcome<
  string | null,
  "unsafe_input" | "too_long" | "sensitive_content"
> {
  if (value === null) {
    return { ok: true, value: null };
  }
  if (
    typeof value !== "string" ||
    hasUnsafeStringScalar(value) ||
    /[\r\n]/.test(value)
  ) {
    return { ok: false, error: "unsafe_input" };
  }
  const trimmed = value.trim();
  if (trimmed.length === 0) {
    return { ok: true, value: null };
  }
  if (countUnicodeChars(trimmed) > WORKBENCH_MEMORY_MAX_RULE_KEY_CHARS) {
    return { ok: false, error: "too_long" };
  }
  if (containsSuspectedSensitiveContent(trimmed)) {
    return { ok: false, error: "sensitive_content" };
  }
  return { ok: true, value: trimmed };
}

function parseUniqueAllowedAgents(value: unknown): AgentCatalogId[] | null {
  if (!Array.isArray(value) || value.length === 0) return null;
  const seen = new Set<AgentCatalogId>();
  const normalized: AgentCatalogId[] = [];
  for (const entry of value) {
    if (!isOneOf(entry, AGENT_CATALOG_IDS) || seen.has(entry)) {
      return null;
    }
    seen.add(entry);
    normalized.push(entry);
  }
  return normalized;
}

export function isStrictNonEmptyAgentSubset(
  current: readonly AgentCatalogId[],
  next: readonly AgentCatalogId[],
): boolean {
  if (next.length === 0 || next.length >= current.length) {
    return false;
  }
  const currentSet = new Set(current);
  const nextSet = new Set<AgentCatalogId>();
  for (const agent of next) {
    if (!currentSet.has(agent) || nextSet.has(agent)) {
      return false;
    }
    nextSet.add(agent);
  }
  return nextSet.size > 0 && nextSet.size < currentSet.size;
}

export function extractWorkbenchMemoryErrorCode(
  error: unknown,
): WorkbenchMemoryError | null {
  if (typeof error === "string") {
    const trimmed = error.trim();
    return WORKBENCH_MEMORY_ERRORS.find((code) => code === trimmed) ?? null;
  }
  if (error instanceof Error) {
    const trimmed = error.message.trim();
    return WORKBENCH_MEMORY_ERRORS.find((code) => code === trimmed) ?? null;
  }
  if (isPlainRecord(error)) {
    if (typeof error.code === "string") {
      const trimmed = error.code.trim();
      const matched = WORKBENCH_MEMORY_ERRORS.find((code) => code === trimmed);
      if (matched) return matched;
    }
    if (typeof error.message === "string") {
      const trimmed = error.message.trim();
      const matched = WORKBENCH_MEMORY_ERRORS.find((code) => code === trimmed);
      if (matched) return matched;
    }
  }
  return null;
}

export function sanitizeWorkbenchMemoryScope(
  scope: unknown,
): MemoryParseOutcome<string, "unsafe_input"> {
  if (!isLowercaseUuid(scope)) {
    return { ok: false, error: "unsafe_input" };
  }
  return { ok: true, value: scope };
}

const UPDATE_REQUEST_KEYS = ["expectedRevision", "change"] as const;
const CAPTURE_CHANGE_KEYS = ["kind", "text"] as const;
const DISMISS_CHANGE_KEYS = ["kind", "id", "version"] as const;
const ADOPT_CHANGE_KEYS = [
  "kind",
  "id",
  "version",
  "proposal",
  "proposalSource",
] as const;
const CONFIRM_CHANGE_KEYS = [
  "kind",
  "id",
  "version",
  "text",
  "scope",
  "allowedAgents",
  "expiresAtMs",
  "ruleKey",
] as const;
const PAUSE_CHANGE_KEYS = ["kind", "id", "version", "paused"] as const;
const WITHDRAW_CHANGE_KEYS = ["kind", "id", "version"] as const;
const NARROW_CHANGE_KEYS = ["kind", "id", "version", "allowedAgents"] as const;
const RETRY_CLEANUP_CHANGE_KEYS = ["kind"] as const;

function sanitizeMemoryChange(
  value: unknown,
): MemoryParseOutcome<
  MemoryChange,
  "unsafe_input" | "too_long" | "sensitive_content"
> {
  if (!isPlainRecord(value) || typeof value.kind !== "string") {
    return { ok: false, error: "unsafe_input" };
  }
  switch (value.kind) {
    case "adoptProposal": {
      if (
        !hasExactOwnKeys(value, ADOPT_CHANGE_KEYS) ||
        !isLowercaseUuid(value.id) ||
        !isPositiveSafeInt(value.version) ||
        !isOneOf(value.proposal, MEMORY_PROPOSALS) ||
        !isProposalSource(value.proposalSource)
      ) {
        return { ok: false, error: "unsafe_input" };
      }
      return {
        ok: true,
        value: {
          kind: "adoptProposal",
          id: value.id,
          version: value.version,
          proposal: value.proposal,
          proposalSource: value.proposalSource,
        },
      };
    }
    case "capture": {
      if (!hasExactOwnKeys(value, CAPTURE_CHANGE_KEYS)) {
        return { ok: false, error: "unsafe_input" };
      }
      const text = validateMemoryText(value.text);
      if (!text.ok) return text;
      return { ok: true, value: { kind: "capture", text: text.value } };
    }
    case "dismiss": {
      if (
        !hasExactOwnKeys(value, DISMISS_CHANGE_KEYS) ||
        !isLowercaseUuid(value.id) ||
        !isPositiveSafeInt(value.version)
      ) {
        return { ok: false, error: "unsafe_input" };
      }
      return {
        ok: true,
        value: { kind: "dismiss", id: value.id, version: value.version },
      };
    }
    case "confirm": {
      if (
        !hasExactOwnKeys(value, CONFIRM_CHANGE_KEYS) ||
        !isLowercaseUuid(value.id) ||
        !isPositiveSafeInt(value.version) ||
        !isOneOf(value.scope, WORKBENCH_MEMORY_SCOPES)
      ) {
        return { ok: false, error: "unsafe_input" };
      }
      if (
        value.expiresAtMs !== null &&
        !isNonNegativeSafeInt(value.expiresAtMs)
      ) {
        return { ok: false, error: "unsafe_input" };
      }
      const allowedAgents = parseUniqueAllowedAgents(value.allowedAgents);
      if (!allowedAgents) {
        return { ok: false, error: "unsafe_input" };
      }
      const text = validateMemoryText(value.text);
      if (!text.ok) return text;
      const ruleKey = normalizeRuleKey(value.ruleKey);
      if (!ruleKey.ok) return ruleKey;
      return {
        ok: true,
        value: {
          kind: "confirm",
          id: value.id,
          version: value.version,
          text: text.value,
          scope: value.scope,
          allowedAgents,
          expiresAtMs: value.expiresAtMs,
          ruleKey: ruleKey.value,
        },
      };
    }
    case "pause": {
      if (
        !hasExactOwnKeys(value, PAUSE_CHANGE_KEYS) ||
        !isLowercaseUuid(value.id) ||
        !isPositiveSafeInt(value.version) ||
        typeof value.paused !== "boolean"
      ) {
        return { ok: false, error: "unsafe_input" };
      }
      return {
        ok: true,
        value: {
          kind: "pause",
          id: value.id,
          version: value.version,
          paused: value.paused,
        },
      };
    }
    case "withdraw": {
      if (
        !hasExactOwnKeys(value, WITHDRAW_CHANGE_KEYS) ||
        !isLowercaseUuid(value.id) ||
        !isPositiveSafeInt(value.version)
      ) {
        return { ok: false, error: "unsafe_input" };
      }
      return {
        ok: true,
        value: { kind: "withdraw", id: value.id, version: value.version },
      };
    }
    case "narrow": {
      if (
        !hasExactOwnKeys(value, NARROW_CHANGE_KEYS) ||
        !isLowercaseUuid(value.id) ||
        !isPositiveSafeInt(value.version)
      ) {
        return { ok: false, error: "unsafe_input" };
      }
      const allowedAgents = parseUniqueAllowedAgents(value.allowedAgents);
      if (!allowedAgents) {
        return { ok: false, error: "unsafe_input" };
      }
      return {
        ok: true,
        value: {
          kind: "narrow",
          id: value.id,
          version: value.version,
          allowedAgents,
        },
      };
    }
    case "retryCleanup": {
      if (!hasExactOwnKeys(value, RETRY_CLEANUP_CHANGE_KEYS)) {
        return { ok: false, error: "unsafe_input" };
      }
      return { ok: true, value: { kind: "retryCleanup" } };
    }
    default:
      return { ok: false, error: "unsafe_input" };
  }
}

export function sanitizeWorkbenchMemoryUpdateRequest(
  request: unknown,
): MemoryParseOutcome<
  WorkbenchMemoryUpdateRequest,
  "unsafe_input" | "too_long" | "sensitive_content"
> {
  if (
    !isPlainRecord(request) ||
    !hasExactOwnKeys(request, UPDATE_REQUEST_KEYS) ||
    (request.expectedRevision !== null &&
      !isLowercaseUuid(request.expectedRevision))
  ) {
    return { ok: false, error: "unsafe_input" };
  }
  const change = sanitizeMemoryChange(request.change);
  if (!change.ok) return change;
  if (
    change.value.kind === "adoptProposal" &&
    request.expectedRevision === null
  ) {
    return { ok: false, error: "unsafe_input" };
  }
  return {
    ok: true,
    value: {
      expectedRevision: request.expectedRevision,
      change: change.value,
    },
  };
}

const SNAPSHOT_KEYS = [
  "scope",
  "revision",
  "captures",
  "items",
  "cleanupPending",
] as const;

const CAPTURE_KEYS = [
  "id",
  "version",
  "text",
  "origin",
  "locator",
  "capturedAtMs",
  "confidence",
  "reviewDue",
] as const;

const ITEM_KEYS = [
  "id",
  "version",
  "text",
  "origin",
  "locator",
  "capturedAtMs",
  "confidence",
  "scope",
  "allowedAgents",
  "expiresAtMs",
  "ruleKey",
  "paused",
  "expired",
] as const;

function parseCapture(value: unknown): Capture | null {
  if (!isPlainRecord(value)) return null;
  const { proposal, proposalSource } = value;
  let suggestion: Pick<Capture, "proposal" | "proposalSource"> | undefined;
  if (proposal === undefined) {
    if (
      value.origin === "conversation" ||
      !hasExactOwnKeys(value, CAPTURE_KEYS)
    )
      return null;
  } else if (
    !hasExactOwnKeys(value, [...CAPTURE_KEYS, "proposal", "proposalSource"]) ||
    !permitsProposal(value) ||
    !isOneOf(proposal, MEMORY_PROPOSALS) ||
    !isProposalSource(proposalSource)
  ) {
    return null;
  } else {
    suggestion = { proposal, proposalSource };
  }
  if (
    !isLowercaseUuid(value.id) ||
    !isPositiveSafeInt(value.version) ||
    typeof value.text !== "string" ||
    hasUnsafeStringScalar(value.text) ||
    value.text.trim().length === 0 ||
    countUnicodeChars(value.text) > WORKBENCH_MEMORY_MAX_TEXT_CHARS ||
    !isOneOf(value.origin, WORKBENCH_MEMORY_ORIGINS) ||
    !isValidMemoryLocator(value.locator) ||
    !isNonNegativeSafeInt(value.capturedAtMs) ||
    value.confidence !== "unknown" ||
    typeof value.reviewDue !== "boolean"
  ) {
    return null;
  }
  return {
    id: value.id,
    version: value.version,
    text: value.text,
    origin: value.origin,
    locator: value.locator,
    capturedAtMs: value.capturedAtMs,
    confidence: "unknown",
    reviewDue: value.reviewDue,
    ...suggestion,
  };
}

function parseItem(value: unknown): Item | null {
  if (
    !isPlainRecord(value) ||
    !hasExactOwnKeys(
      value,
      value.proposal === undefined ? ITEM_KEYS : [...ITEM_KEYS, "proposal"],
    )
  ) {
    return null;
  }
  if (
    !isLowercaseUuid(value.id) ||
    !isPositiveSafeInt(value.version) ||
    typeof value.text !== "string" ||
    hasUnsafeStringScalar(value.text) ||
    value.text.trim().length === 0 ||
    countUnicodeChars(value.text) > WORKBENCH_MEMORY_MAX_TEXT_CHARS ||
    !isOneOf(value.origin, WORKBENCH_MEMORY_ORIGINS) ||
    !isValidMemoryLocator(value.locator) ||
    !isNonNegativeSafeInt(value.capturedAtMs) ||
    value.confidence !== "user_confirmed" ||
    !isOneOf(value.scope, WORKBENCH_MEMORY_SCOPES) ||
    typeof value.paused !== "boolean" ||
    typeof value.expired !== "boolean"
  ) {
    return null;
  }
  if (value.expiresAtMs !== null && !isNonNegativeSafeInt(value.expiresAtMs)) {
    return null;
  }
  if (value.expiresAtMs === null && value.expired) {
    return null;
  }
  let parsedRuleKey: string | null = null;
  if (value.ruleKey !== null) {
    if (
      typeof value.ruleKey !== "string" ||
      hasUnsafeStringScalar(value.ruleKey) ||
      /[\r\n]/.test(value.ruleKey) ||
      value.ruleKey.trim().length === 0 ||
      value.ruleKey.trim() !== value.ruleKey ||
      countUnicodeChars(value.ruleKey) > WORKBENCH_MEMORY_MAX_RULE_KEY_CHARS
    ) {
      return null;
    }
    parsedRuleKey = value.ruleKey;
  }
  const allowedAgents = parseUniqueAllowedAgents(value.allowedAgents);
  if (!allowedAgents) {
    return null;
  }
  const { proposal } = value;
  if (value.origin === "conversation" && proposal === undefined) return null;
  if (
    proposal !== undefined &&
    (!isOneOf(proposal, MEMORY_PROPOSALS) ||
      !permitsProposal(value) ||
      value.text !== MEMORY_PROPOSAL_TEXT[proposal] ||
      value.scope !== "project" ||
      allowedAgents.length !== 1 ||
      allowedAgents[0] !== WORKBENCH_MEMORY_DIRECT_AGENT_ID ||
      value.expiresAtMs !== null ||
      parsedRuleKey !== null)
  ) {
    return null;
  }
  return {
    id: value.id,
    version: value.version,
    text: value.text,
    origin: value.origin,
    locator: value.locator,
    capturedAtMs: value.capturedAtMs,
    confidence: "user_confirmed",
    scope: value.scope,
    allowedAgents,
    expiresAtMs: value.expiresAtMs,
    ruleKey: parsedRuleKey,
    paused: value.paused,
    expired: value.expired,
    ...(proposal !== undefined ? { proposal } : {}),
  };
}

export function parseWorkbenchMemorySnapshot(
  value: unknown,
  expectedScope: string,
  options: {
    readonly requireRevision: boolean;
    readonly update?: WorkbenchMemoryUpdateRequest;
    readonly priorCapture?: Capture;
  },
): MemoryParseOutcome<WorkbenchMemorySnapshot, "invalid_result"> {
  if (
    !isPlainRecord(value) ||
    !hasExactOwnKeys(
      value,
      value.cleanupTargets === undefined
        ? SNAPSHOT_KEYS
        : [...SNAPSHOT_KEYS, "cleanupTargets"],
    ) ||
    !isLowercaseUuid(value.scope) ||
    value.scope !== expectedScope ||
    !Array.isArray(value.captures) ||
    !Array.isArray(value.items) ||
    !isNonNegativeSafeInt(value.cleanupPending)
  ) {
    return { ok: false, error: "invalid_result" };
  }

  const details: NonNullable<WorkbenchMemorySnapshot["cleanupTargets"]> = [];
  if (value.cleanupTargets !== undefined) {
    if (
      !Array.isArray(value.cleanupTargets) ||
      value.cleanupPending === 0 ||
      !value.cleanupTargets.length
    )
      return { ok: false, error: "invalid_result" };
    for (const row of value.cleanupTargets as unknown[]) {
      if (
        !isPlainRecord(row) ||
        !hasExactOwnKeys(row, ["targetId", "filename", "folder", "status"]) ||
        !isLowercaseUuid(row.targetId) ||
        !isOneOf(row.filename, ["AGENTS.md", "CLAUDE.md"] as const) ||
        !isOneOf(row.status, [
          "offline",
          "changed",
          "unverified",
          "cleared",
        ] as const) ||
        typeof row.folder !== "string" ||
        !row.folder.trim() ||
        row.folder.length > 512 ||
        hasUnsafeStringScalar(row.folder) ||
        row.folder.includes("/") ||
        row.folder.includes("\\") ||
        containsSuspectedSensitiveContent(row.folder)
      ) {
        return { ok: false, error: "invalid_result" };
      }
      details.push({
        targetId: row.targetId,
        filename: row.filename,
        folder: row.folder,
        status: row.status,
      });
    }
  }
  let revision: string | null;
  if (value.revision === null) {
    if (
      options.requireRevision ||
      value.captures.length > 0 ||
      value.items.length > 0 ||
      value.cleanupPending > 0
    ) {
      return { ok: false, error: "invalid_result" };
    }
    revision = null;
  } else if (isLowercaseUuid(value.revision)) {
    revision = value.revision;
  } else {
    return { ok: false, error: "invalid_result" };
  }

  const seenIds = new Set<string>();
  const captures: Capture[] = [];
  for (const rawCapture of value.captures) {
    const capture = parseCapture(rawCapture);
    if (!capture || seenIds.has(capture.id)) {
      return { ok: false, error: "invalid_result" };
    }
    seenIds.add(capture.id);
    captures.push(capture);
  }

  const items: Item[] = [];
  for (const rawItem of value.items) {
    const item = parseItem(rawItem);
    if (!item || seenIds.has(item.id)) {
      return { ok: false, error: "invalid_result" };
    }
    seenIds.add(item.id);
    items.push(item);
  }

  // The update response is the native post-write readback. A valid snapshot
  // alone cannot establish that the displayed proposal was actually adopted.
  const change = options.update?.change;
  if (change?.kind === "adoptProposal") {
    const adopted = items.find((item) => item.id === change.id);
    if (
      revision === options.update?.expectedRevision ||
      adopted?.proposal !== change.proposal ||
      (options.priorCapture !== undefined &&
        adopted.origin !== options.priorCapture.origin) ||
      adopted.version !== change.version + 1 ||
      adopted.paused
    ) {
      return { ok: false, error: "invalid_result" };
    }
  }

  return {
    ok: true,
    value: {
      scope: value.scope,
      revision,
      captures,
      items,
      cleanupPending: value.cleanupPending,
      ...(details.length ? { cleanupTargets: details } : {}),
    },
  };
}
