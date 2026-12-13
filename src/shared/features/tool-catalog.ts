export const TOOL_CATALOG_SOURCE_KINDS = [
  "stdio",
  "http",
  "sse",
  "unknown",
] as const;
export type ToolCatalogSourceKind = (typeof TOOL_CATALOG_SOURCE_KINDS)[number];

export const TOOL_CATALOG_STATES = [
  "unverified",
  "verified",
  "expired",
  "source_changed",
  "schema_changed",
  "unknown",
] as const;
export type ToolCatalogState = (typeof TOOL_CATALOG_STATES)[number];

export const TOOL_CATALOG_UNKNOWN_REASONS = [
  "approval_required",
  "approval_changed",
  "unsupported_source",
  "unavailable",
  "timeout",
  "limit_exceeded",
  "invalid_response",
  "repeated_cursor",
] as const;
export type ToolCatalogUnknownReason =
  (typeof TOOL_CATALOG_UNKNOWN_REASONS)[number];

export const TOOL_CATALOG_BUDGET_STATUSES = [
  "unknown",
  "within",
  "warning",
  "requires_confirmation",
] as const;
export type ToolCatalogBudgetStatus =
  (typeof TOOL_CATALOG_BUDGET_STATUSES)[number];

export interface ToolCatalogProbeReport {
  targetId: string;
  sourceDigest: string;
  toolNamesDigest: string | null;
  toolCount: number | null;
  paginationComplete: boolean;
  schemaDigest: string | null;
  estimatedTokens: number | null;
  schemaBytes: number | null;
  estimatorVersion: string;
  verifiedAt: number;
  unknownReason: ToolCatalogUnknownReason | null;
}

export interface ToolCatalogBudgetLine {
  estimatedTokens: number | null;
  limit: number;
  status: ToolCatalogBudgetStatus;
}

export interface ToolCatalogBudget {
  single: number | null;
  project: ToolCatalogBudgetLine;
  global: ToolCatalogBudgetLine;
}

export interface ToolCatalogResponse {
  scope: string;
  serverId: string;
  token: string | null;
  sourceKind: ToolCatalogSourceKind;
  supportsCatalog: boolean;
  destination: string | null;
  state: ToolCatalogState;
  report: ToolCatalogProbeReport | null;
  budget: ToolCatalogBudget;
}

export interface ToolCatalogProbeRequest {
  serverId: string;
  token: string;
  explicitConsent: true;
}

const CATALOG_DRIFT_STATES = ["changed", "current", "unknown"] as const;
export type ToolCatalogDrift = (typeof CATALOG_DRIFT_STATES)[number];

export interface ToolCatalogPort {
  readDrift(scope: string): Promise<ReadonlyMap<string, ToolCatalogDrift>>;
  read(scope: string, serverId: string): Promise<ToolCatalogResponse>;
  probe(
    scope: string,
    request: ToolCatalogProbeRequest,
  ): Promise<ToolCatalogResponse>;
}

const INVALID_REQUEST_ERROR = "Tool catalog request is invalid";
const UNAVAILABLE_RESPONSE_ERROR = "Tool catalog is unavailable";
const UUID_RE =
  /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/iu;
const MAX_U32 = 0xffff_ffff;
const MAX_ID_LENGTH = 256;
const MAX_METADATA_LENGTH = 128;

const RESPONSE_KEYS = [
  "scope",
  "serverId",
  "token",
  "sourceKind",
  "supportsCatalog",
  "destination",
  "state",
  "report",
  "budget",
] as const;

const REPORT_KEYS = [
  "targetId",
  "sourceDigest",
  "toolNamesDigest",
  "toolCount",
  "paginationComplete",
  "schemaDigest",
  "estimatedTokens",
  "schemaBytes",
  "estimatorVersion",
  "verifiedAt",
  "unknownReason",
] as const;

const BUDGET_KEYS = ["single", "project", "global"] as const;
const BUDGET_LINE_KEYS = ["estimatedTokens", "limit", "status"] as const;

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function hasExactKeys(
  value: Record<string, unknown>,
  keys: readonly string[],
): boolean {
  const actual = Object.keys(value).sort();
  const expected = [...keys].sort();
  return (
    actual.length === expected.length &&
    actual.every((key, index) => key === expected[index])
  );
}

function isOneOf<T extends string>(
  value: unknown,
  candidates: readonly T[],
): value is T {
  return typeof value === "string" && candidates.some((item) => item === value);
}

function hasControlChar(value: string): boolean {
  for (let index = 0; index < value.length; index += 1) {
    const code = value.charCodeAt(index);
    if (code <= 0x1f || (code >= 0x7f && code <= 0x9f)) {
      return true;
    }
  }
  return false;
}

function isUuid(value: unknown): value is string {
  return typeof value === "string" && UUID_RE.test(value);
}

function isValidId(value: unknown): value is string {
  return (
    typeof value === "string" &&
    value.length > 0 &&
    value.length <= MAX_ID_LENGTH &&
    value.trim() === value &&
    !hasControlChar(value)
  );
}

function isNonEmptySafeMetadata(value: unknown): value is string {
  return (
    typeof value === "string" &&
    value.length > 0 &&
    value.length <= MAX_METADATA_LENGTH &&
    !hasControlChar(value)
  );
}

function isNullableSafeMetadata(value: unknown): value is string | null {
  return value === null || isNonEmptySafeMetadata(value);
}

function isNonNegativeU32(value: unknown): value is number {
  return (
    typeof value === "number" &&
    Number.isSafeInteger(value) &&
    value >= 0 &&
    value <= MAX_U32
  );
}

function isNullableNonNegativeU32(value: unknown): value is number | null {
  return value === null || isNonNegativeU32(value);
}

function isNonNegativeSafeInt(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

function isNullableNonNegativeSafeInt(value: unknown): value is number | null {
  return value === null || isNonNegativeSafeInt(value);
}

function parseBudgetLine(value: unknown): ToolCatalogBudgetLine {
  if (
    !isRecord(value) ||
    !hasExactKeys(value, BUDGET_LINE_KEYS) ||
    !isNullableNonNegativeSafeInt(value.estimatedTokens) ||
    !isNonNegativeSafeInt(value.limit) ||
    !isOneOf(value.status, TOOL_CATALOG_BUDGET_STATUSES)
  ) {
    throw new Error(UNAVAILABLE_RESPONSE_ERROR);
  }

  const { estimatedTokens, limit, status } = value;
  if (estimatedTokens === null || limit === 0) {
    if (status !== "unknown") {
      throw new Error(UNAVAILABLE_RESPONSE_ERROR);
    }
  } else if (status !== "unknown") {
    const expectedStatus: ToolCatalogBudgetStatus =
      estimatedTokens >= limit
        ? "requires_confirmation"
        : BigInt(estimatedTokens) * BigInt(5) >= BigInt(limit) * BigInt(4)
          ? "warning"
          : "within";
    if (status !== expectedStatus) {
      throw new Error(UNAVAILABLE_RESPONSE_ERROR);
    }
  }

  return { estimatedTokens, limit, status };
}

function parseBudget(value: unknown): ToolCatalogBudget {
  if (
    !isRecord(value) ||
    !hasExactKeys(value, BUDGET_KEYS) ||
    !isNullableNonNegativeSafeInt(value.single)
  ) {
    throw new Error(UNAVAILABLE_RESPONSE_ERROR);
  }

  return {
    single: value.single,
    project: parseBudgetLine(value.project),
    global: parseBudgetLine(value.global),
  };
}

function parseProbeReport(
  value: unknown,
  expectedServerId: string,
): ToolCatalogProbeReport {
  if (
    !isRecord(value) ||
    !hasExactKeys(value, REPORT_KEYS) ||
    value.targetId !== expectedServerId ||
    !isNonEmptySafeMetadata(value.sourceDigest) ||
    !isNullableSafeMetadata(value.toolNamesDigest) ||
    !isNullableNonNegativeU32(value.toolCount) ||
    typeof value.paginationComplete !== "boolean" ||
    !isNullableSafeMetadata(value.schemaDigest) ||
    !isNullableNonNegativeU32(value.estimatedTokens) ||
    !isNullableNonNegativeU32(value.schemaBytes) ||
    !isNonEmptySafeMetadata(value.estimatorVersion) ||
    typeof value.verifiedAt !== "number" ||
    !Number.isSafeInteger(value.verifiedAt) ||
    (value.unknownReason !== null &&
      !isOneOf(value.unknownReason, TOOL_CATALOG_UNKNOWN_REASONS))
  ) {
    throw new Error(UNAVAILABLE_RESPONSE_ERROR);
  }

  if (value.paginationComplete && value.unknownReason !== null) {
    throw new Error(UNAVAILABLE_RESPONSE_ERROR);
  }

  return {
    targetId: value.targetId,
    sourceDigest: value.sourceDigest,
    toolNamesDigest: value.toolNamesDigest,
    toolCount: value.toolCount,
    paginationComplete: value.paginationComplete,
    schemaDigest: value.schemaDigest,
    estimatedTokens: value.estimatedTokens,
    schemaBytes: value.schemaBytes,
    estimatorVersion: value.estimatorVersion,
    verifiedAt: value.verifiedAt,
    unknownReason: value.unknownReason,
  };
}

export function assertToolCatalogScope(scope: string): string {
  if (!isUuid(scope)) {
    throw new Error(INVALID_REQUEST_ERROR);
  }
  return scope;
}

export function assertToolCatalogServerId(serverId: string): string {
  if (!isValidId(serverId)) {
    throw new Error(INVALID_REQUEST_ERROR);
  }
  return serverId;
}

export function assertToolCatalogProbeRequest(
  request: ToolCatalogProbeRequest,
): ToolCatalogProbeRequest {
  if (
    !isRecord(request) ||
    !isValidId(request.serverId) ||
    !isUuid(request.token) ||
    request.explicitConsent !== true
  ) {
    throw new Error(INVALID_REQUEST_ERROR);
  }
  return {
    serverId: request.serverId,
    token: request.token,
    explicitConsent: true,
  };
}

// Only display a canonical native origin. Never render paths, queries,
// user information or arbitrary labels in the consent prompt.
function safeDestination(raw: unknown): raw is string {
  if (typeof raw !== "string" || raw.length > 261) return false;
  if (/^https:\/\/[a-z0-9.-]+\.[a-z]{2,}$/.test(raw)) {
    return raw
      .slice(8)
      .split(".")
      .every(
        (label) =>
          label.length <= 63 && /^[a-z0-9](?:[a-z0-9-]*[a-z0-9])?$/.test(label),
      );
  }
  const match = /^http:\/\/(?:127\.0\.0\.1|\[::1\]):([1-9][0-9]{3,4})$/.exec(
    raw,
  );
  return !!match && Number(match[1]) >= 1024 && Number(match[1]) <= 65535;
}

export function parseToolCatalogResponse(
  value: unknown,
  expected: { scope: string; serverId: string },
): ToolCatalogResponse {
  if (
    !isRecord(value) ||
    !hasExactKeys(value, RESPONSE_KEYS) ||
    !isUuid(value.scope) ||
    value.scope !== expected.scope ||
    !isValidId(value.serverId) ||
    value.serverId !== expected.serverId ||
    (value.token !== null && !isUuid(value.token)) ||
    !isOneOf(value.sourceKind, TOOL_CATALOG_SOURCE_KINDS) ||
    typeof value.supportsCatalog !== "boolean" ||
    !isOneOf(value.state, TOOL_CATALOG_STATES)
  ) {
    throw new Error(UNAVAILABLE_RESPONSE_ERROR);
  }

  const destination = value.destination;
  if (destination !== null && !safeDestination(destination))
    throw new Error(UNAVAILABLE_RESPONSE_ERROR);
  if (
    value.supportsCatalog
      ? destination === null || value.sourceKind !== "http"
      : value.token !== null || destination !== null
  ) {
    throw new Error(UNAVAILABLE_RESPONSE_ERROR);
  }

  const report =
    value.report === null
      ? null
      : parseProbeReport(value.report, expected.serverId);
  const budget = parseBudget(value.budget);

  if (value.state === "expired" && budget.single !== null) {
    throw new Error(UNAVAILABLE_RESPONSE_ERROR);
  }

  if (
    value.state === "verified" &&
    (report === null ||
      !report.paginationComplete ||
      report.unknownReason !== null)
  ) {
    throw new Error(UNAVAILABLE_RESPONSE_ERROR);
  }

  return {
    scope: value.scope,
    serverId: value.serverId,
    token: value.token,
    sourceKind: value.sourceKind,
    supportsCatalog: value.supportsCatalog,
    destination,
    state: value.state,
    report,
    budget,
  };
}

export function parseCatalogDrift(
  value: unknown,
  scope: string,
): ReadonlyMap<string, ToolCatalogDrift> {
  if (
    !isRecord(value) ||
    !hasExactKeys(value, ["scope", "entries"]) ||
    value.scope !== assertToolCatalogScope(scope) ||
    !Array.isArray(value.entries)
  ) {
    throw new Error(UNAVAILABLE_RESPONSE_ERROR);
  }
  const states = new Map<string, ToolCatalogDrift>();
  for (const row of value.entries) {
    if (
      !isRecord(row) ||
      !hasExactKeys(row, ["serverId", "state"]) ||
      !isValidId(row.serverId) ||
      states.has(row.serverId) ||
      !isOneOf(row.state, CATALOG_DRIFT_STATES)
    ) {
      throw new Error(UNAVAILABLE_RESPONSE_ERROR);
    }
    states.set(row.serverId, row.state);
  }
  return states;
}
