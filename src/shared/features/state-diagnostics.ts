import { AGENT_CATALOG_IDS, type AgentCatalogId } from "./directory";

export const STATE_DIAGNOSTICS_LAYERS = [
  "database",
  "configuration",
  "credentials",
  "adoption",
] as const;
export type StateDiagnosticsLayerKey =
  (typeof STATE_DIAGNOSTICS_LAYERS)[number];

export const STATE_DIAGNOSTICS_STATUSES = [
  "normal",
  "error",
  "locked",
  "expired",
  "drift",
  "unknown",
  "not_applicable",
] as const;
export type StateDiagnosticsStatus =
  (typeof STATE_DIAGNOSTICS_STATUSES)[number];

export const STATE_DIAGNOSTICS_EVIDENCE = [
  "unsupported_target",
  "read_failed",
  "no_managed_source",
  "source_present",
  "invalid_record",
  "binding_missing",
  "file_missing",
  "invalid_file",
  "syntax_only",
  "fields_match",
  "fields_changed",
  "metadata_unavailable",
  "credential_missing",
  "credential_revoked",
  "vault_locked",
  "credential_expired",
  "no_managed_credential",
  "pending_reload",
  "no_adoption_proof",
  "state_changed",
] as const;
export type StateDiagnosticsEvidence =
  (typeof STATE_DIAGNOSTICS_EVIDENCE)[number];

export interface StateDiagnosticsLayer {
  readonly status: StateDiagnosticsStatus;
  readonly evidence: StateDiagnosticsEvidence;
  readonly checkedAtMs: number;
}

export interface StateDiagnosticsSnapshot {
  readonly agentId: AgentCatalogId;
  /** Native opaque observation, independent of the time of the check. */
  readonly evidenceRevision?: string;
  readonly database: StateDiagnosticsLayer;
  readonly configuration: StateDiagnosticsLayer;
  readonly credentials: StateDiagnosticsLayer;
  readonly adoption: StateDiagnosticsLayer;
}

export interface StateDiagnosticsPort {
  read(agentId: AgentCatalogId): Promise<StateDiagnosticsSnapshot>;
}

export const STATE_DIAGNOSTICS_ERROR_CODES = [
  "invalid_target",
  "target_mismatch",
  "invalid_timestamp",
  "unknown_status",
  "unknown_evidence",
  "invalid_payload",
  "native_only",
  "read_failed",
  "timeout",
] as const;
export type StateDiagnosticsErrorCode =
  (typeof STATE_DIAGNOSTICS_ERROR_CODES)[number];

export type StateDiagnosticsParseOutcome =
  | { readonly ok: true; readonly value: StateDiagnosticsSnapshot }
  | { readonly ok: false; readonly error: StateDiagnosticsErrorCode };

export class StateDiagnosticsPortError extends Error {
  readonly code: StateDiagnosticsErrorCode;

  constructor(code: StateDiagnosticsErrorCode) {
    super(`state_diagnostics:${code}`);
    this.name = "StateDiagnosticsPortError";
    this.code = code;
  }
}

/** Valid UNIX millisecond bounds (2000-01-01 to 2100-01-01 UTC) to reject 0, seconds, and microseconds. */
export const STATE_DIAGNOSTICS_MIN_TIMESTAMP_MS = Date.UTC(2000, 0, 1);
export const STATE_DIAGNOSTICS_MAX_TIMESTAMP_MS = Date.UTC(2100, 0, 1);

const AGENT_CATALOG_ID_SET: ReadonlySet<string> = new Set(AGENT_CATALOG_IDS);
const STATUS_SET: ReadonlySet<string> = new Set(STATE_DIAGNOSTICS_STATUSES);
const EVIDENCE_SET: ReadonlySet<string> = new Set(STATE_DIAGNOSTICS_EVIDENCE);

const ROOT_KEYS = [
  "agentId",
  "database",
  "configuration",
  "credentials",
  "adoption",
] as const;
const REVISED_KEYS = [...ROOT_KEYS, "evidenceRevision"] as const;
const LAYER_KEYS = ["status", "evidence", "checkedAtMs"] as const;

const RISK_STATUSES: ReadonlySet<StateDiagnosticsStatus> = new Set([
  "error",
  "locked",
  "expired",
  "drift",
]);

const NON_RISK_UNKNOWN_EVIDENCE: ReadonlySet<StateDiagnosticsEvidence> =
  new Set([
    "unsupported_target",
    "no_managed_source",
    "no_managed_credential",
    "no_adoption_proof",
    "pending_reload",
  ]);

function isPlainRecord(value: unknown): value is Record<string, unknown> {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    return false;
  }
  const proto = Object.getPrototypeOf(value) as unknown;
  return proto === Object.prototype || proto === null;
}

function hasExactOwnKeys(
  value: Record<string, unknown>,
  expected: readonly string[],
): boolean {
  const keys = Object.keys(value);
  if (keys.length !== expected.length) return false;
  return expected.every((key) =>
    Object.prototype.hasOwnProperty.call(value, key),
  );
}

export function isAgentCatalogId(value: unknown): value is AgentCatalogId {
  return typeof value === "string" && AGENT_CATALOG_ID_SET.has(value);
}

export function isStateDiagnosticsStatus(
  value: unknown,
): value is StateDiagnosticsStatus {
  return typeof value === "string" && STATUS_SET.has(value);
}

export function isStateDiagnosticsEvidence(
  value: unknown,
): value is StateDiagnosticsEvidence {
  return typeof value === "string" && EVIDENCE_SET.has(value);
}

export function isValidCheckedAtMs(value: unknown): value is number {
  return (
    typeof value === "number" &&
    Number.isSafeInteger(value) &&
    value >= STATE_DIAGNOSTICS_MIN_TIMESTAMP_MS &&
    value <= STATE_DIAGNOSTICS_MAX_TIMESTAMP_MS
  );
}

export function assertStateDiagnosticsTarget(value: unknown): AgentCatalogId {
  if (!isAgentCatalogId(value)) {
    throw new StateDiagnosticsPortError("invalid_target");
  }
  return value;
}

type LayerParseOutcome =
  | { readonly ok: true; readonly value: StateDiagnosticsLayer }
  | { readonly ok: false; readonly error: StateDiagnosticsErrorCode };

function parseLayer(value: unknown): LayerParseOutcome {
  if (!isPlainRecord(value) || !hasExactOwnKeys(value, LAYER_KEYS)) {
    return { ok: false, error: "invalid_payload" };
  }
  if (!isStateDiagnosticsStatus(value.status)) {
    return { ok: false, error: "unknown_status" };
  }
  if (!isStateDiagnosticsEvidence(value.evidence)) {
    return { ok: false, error: "unknown_evidence" };
  }
  if (!isValidCheckedAtMs(value.checkedAtMs)) {
    return { ok: false, error: "invalid_timestamp" };
  }
  return {
    ok: true,
    value: {
      status: value.status,
      evidence: value.evidence,
      checkedAtMs: value.checkedAtMs,
    },
  };
}

export function parseStateDiagnosticsOutcome(
  value: unknown,
  expectedAgentId?: AgentCatalogId,
): StateDiagnosticsParseOutcome {
  if (expectedAgentId !== undefined && !isAgentCatalogId(expectedAgentId)) {
    return { ok: false, error: "invalid_target" };
  }
  if (!isPlainRecord(value)) {
    return { ok: false, error: "invalid_payload" };
  }
  const revised = hasExactOwnKeys(value, REVISED_KEYS);
  const revision = revised ? value.evidenceRevision : undefined;
  if (
    revised
      ? typeof revision !== "string" || !/^[a-f0-9]{64}$/.test(revision)
      : !hasExactOwnKeys(value, ROOT_KEYS)
  ) {
    return { ok: false, error: "invalid_payload" };
  }
  if (!isAgentCatalogId(value.agentId)) {
    return { ok: false, error: "invalid_target" };
  }
  if (expectedAgentId !== undefined && value.agentId !== expectedAgentId) {
    return { ok: false, error: "target_mismatch" };
  }

  const database = parseLayer(value.database);
  if (!database.ok) return database;

  const configuration = parseLayer(value.configuration);
  if (!configuration.ok) return configuration;

  const credentials = parseLayer(value.credentials);
  if (!credentials.ok) return credentials;

  const adoption = parseLayer(value.adoption);
  if (!adoption.ok) return adoption;

  return {
    ok: true,
    value: {
      agentId: value.agentId,
      ...(typeof revision === "string" ? { evidenceRevision: revision } : {}),
      database: database.value,
      configuration: configuration.value,
      credentials: credentials.value,
      adoption: adoption.value,
    },
  };
}

export function parseStateDiagnosticsSnapshot(
  value: unknown,
  expectedAgentId?: AgentCatalogId,
): StateDiagnosticsSnapshot {
  const outcome = parseStateDiagnosticsOutcome(value, expectedAgentId);
  if (!outcome.ok) {
    throw new StateDiagnosticsPortError(outcome.error);
  }
  return outcome.value;
}

export function classifyStateDiagnosticsError(
  cause: unknown,
): StateDiagnosticsErrorCode {
  if (cause instanceof StateDiagnosticsPortError) {
    return cause.code;
  }
  const text =
    typeof cause === "string"
      ? cause
      : cause instanceof Error
        ? cause.message
        : "";
  if (text.includes("仅在 FyAgent 桌面应用中可用")) {
    return "native_only";
  }
  return "read_failed";
}

export function isStateDiagnosticsLayerRisky(
  layer: StateDiagnosticsLayer,
): boolean {
  if (RISK_STATUSES.has(layer.status)) {
    return true;
  }
  if (layer.status === "unknown") {
    return !NON_RISK_UNKNOWN_EVIDENCE.has(layer.evidence);
  }
  return false;
}

export function hasDiagnosticsRisk(
  snapshot: StateDiagnosticsSnapshot,
): boolean {
  return STATE_DIAGNOSTICS_LAYERS.some((layerKey) =>
    isStateDiagnosticsLayerRisky(snapshot[layerKey]),
  );
}
