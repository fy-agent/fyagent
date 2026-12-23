import type { ChangePlanErrorCode } from "./change-plans";

export const MAX_HEADER_RULES = 64;
export const MAX_HEADER_VALUE_BYTES = 2480;

export const HEADER_ROW_ID_REGEX = /^[A-Za-z0-9_-]{1,80}$/u;
export const HEADER_NAME_RFC7230_REGEX = /^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$/u;
export function hasHeaderControlChars(value: string): boolean {
  for (let index = 0; index < value.length; index += 1) {
    const code = value.charCodeAt(index);
    if (code <= 0x1f || code === 0x7f) {
      return true;
    }
  }
  return false;
}
export const HEADER_CREDENTIAL_REF_REGEX = /^hc_[A-Za-z0-9_.-]{1,128}$/u;
export const HEADER_ENV_VAR_REGEX = /^[A-Za-z_][A-Za-z0-9_]{0,127}$/u;
export const HEADER_UUID_V4_LOWER_REGEX =
  /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/u;
const HEADER_PREVIEW_ID_REGEX = /^[A-Za-z0-9_.:-]{1,128}$/u;
const HEADER_TARGET_REGEX = /^[a-z0-9_-]{1,40}$/u;
const HEADER_PROVIDER_ID_REGEX = /^[A-Za-z0-9_][A-Za-z0-9_.-]{0,127}$/u;
const HEADER_ERROR_CODE_REGEX = /^[a-z][a-z0-9_]{1,63}$/u;

export const RESERVED_TRANSPORT_HEADERS: ReadonlySet<string> = new Set([
  "host",
  "content-length",
  "transfer-encoding",
  "connection",
  "te",
  "trailer",
  "upgrade",
]);

export const DEFAULT_AUTH_CONFLICT_HEADERS: ReadonlySet<string> = new Set([
  "authorization",
  "x-api-key",
]);

export const SENSITIVE_EXACT_HEADERS: ReadonlySet<string> = new Set([
  "authorization",
  "proxy-authorization",
  "x-api-key",
  "api-key",
  "cookie",
  "set-cookie",
  "cf-access-client-secret",
  "x-openai-actor-authorization",
]);

export const SENSITIVE_HEADER_NAME_PATTERN =
  /(?:token|secret|auth|key|cookie|password|passwd|credential|bearer)/iu;

export const CLOSED_HEADER_ERROR_CODES = [
  "unsupported_client",
  "origin_confirmation_required",
  "stale",
  "preview_expired",
  "preview_not_found",
  "preview_required",
  "repreview_required",
  "invalid_preview",
  "unknown",
  "invalid_row_id",
  "duplicate_row_id",
  "invalid_header_name",
  "control_character_not_allowed",
  "invalid_control_character",
  "reserved_header_name",
  "reserved_header",
  "duplicate_header_name",
  "duplicate_header",
  "auth_header_conflict",
  "default_auth_conflict",
  "extension_conflict",
  "image_extension_header_conflict",
  "legacy_extension_conflict",
  "external_conflict",
  "external_header_conflict",
  "unmanaged_header_conflict",
  "empty_header_value",
  "invalid_header_value",
  "header_value_too_long",
  "too_many_headers",
  "max_headers_exceeded",
  "conflicting_header_inputs",
  "invalid_header_draft",
  "invalid_credential_ref",
  "credential_ref_mismatch",
  "credential_missing",
  "missing_credential",
  "credential_locked",
  "vault_locked",
  "credential_denied",
  "credential_unavailable",
  "credential_store_unavailable",
  "local_vault_unavailable",
  "environment_missing",
  "env_var_missing",
  "missing_env_var",
  "invalid_environment",
  "invalid_env_var",
  "invalid_env_variable",
  "invalid_origin",
  "invalid_base_url",
  "https_downgrade_blocked",
  "insecure_downgrade",
  "protocol_downgrade",
  "cross_origin_redirect_blocked",
  "redirect_blocked",
  "plaintext_confirmation_required",
  "external_redirect_risk_confirmation_required",
  "redirect_risk_confirmation_required",
  "version_conflict",
  "concurrent_modification",
  "invalid_operation_id",
] as const;

const CLOSED_HEADER_ERROR_CODE_SET: ReadonlySet<string> = new Set(
  CLOSED_HEADER_ERROR_CODES,
);

export type HeaderSourceInput =
  | { readonly kind: "literal"; readonly value: string }
  | { readonly kind: "credential"; readonly refId: string }
  | { readonly kind: "env"; readonly variable: string };

export type HeaderRuleInput = {
  readonly id: string;
  readonly name: string;
  readonly source: HeaderSourceInput;
  readonly userMarkedSensitive?: boolean;
};

export type HeaderOriginAuthorization = {
  readonly id: string;
  readonly origin: string;
};

export type HeaderCredentialStore = "native" | "localVault";

export type HeaderDraft = {
  readonly target: string;
  readonly providerId: string;
  readonly expectedVersion: number;
  readonly rules: readonly HeaderRuleInput[];
  readonly authorizedForOrigin?: readonly HeaderOriginAuthorization[];
  readonly credentialStore?: HeaderCredentialStore;
};

export type HeaderError = {
  readonly code: string;
  readonly rowId?: string;
};

export type HeaderRuleState = "ready" | "missing" | "locked" | "unavailable";

export type HeaderSummaryRule = {
  readonly id: string;
  readonly name: string;
  readonly sensitive: boolean;
  readonly source: HeaderSourceInput;
  readonly state: HeaderRuleState;
};

export type HeaderSummary = {
  readonly version: number;
  readonly origin: string;
  readonly rules: readonly HeaderSummaryRule[];
};

export type HeaderPlaintextItem = {
  readonly id: string;
  readonly name: string;
};

export type HeaderPreview = {
  readonly previewId: string;
  readonly expectedVersion: number;
  readonly origin: string;
  readonly client: "codex";
  readonly file: "config.toml";
  readonly added: readonly string[];
  readonly changed: readonly string[];
  readonly removed: readonly string[];
  readonly preserved: readonly string[];
  readonly plaintext: readonly HeaderPlaintextItem[];
  readonly externalRedirectRisk: boolean;
};

export type HeaderApply = {
  readonly operationId: string;
  readonly previewId: string;
  readonly draft: HeaderDraft;
  readonly plaintextConfirmedIds: readonly string[];
  readonly externalRedirectRiskConfirmed: boolean;
};

const utf8Encoder = new TextEncoder();

export function utf8ByteLength(value: string): number {
  return utf8Encoder.encode(value).length;
}

export function isSensitiveHeaderName(name: string): boolean {
  const normalized = name.trim().toLowerCase();
  if (!normalized) return false;
  return (
    SENSITIVE_EXACT_HEADERS.has(normalized) ||
    SENSITIVE_HEADER_NAME_PATTERN.test(normalized)
  );
}

export function normalizeHttpOrigin(value: string): string | null {
  const trimmed = value.trim();
  if (!trimmed || hasHeaderControlChars(trimmed)) return null;
  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    return null;
  }
  if (
    (parsed.protocol !== "http:" && parsed.protocol !== "https:") ||
    !parsed.hostname ||
    parsed.username !== "" ||
    parsed.password !== "" ||
    parsed.search !== "" ||
    parsed.hash !== ""
  ) {
    return null;
  }
  return parsed.origin;
}

export function isNormalizedHttpOrigin(value: unknown): value is string {
  return (
    typeof value === "string" &&
    value.length > 0 &&
    normalizeHttpOrigin(value) === value
  );
}

function isPlainRecord(value: unknown): value is Record<string, unknown> {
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

function hasRequiredAndOptionalKeys(
  value: Record<string, unknown>,
  required: readonly string[],
  optional: readonly string[],
): boolean {
  const allowed = new Set([...required, ...optional]);
  return (
    required.every((key) => Object.prototype.hasOwnProperty.call(value, key)) &&
    Object.keys(value).every((key) => allowed.has(key))
  );
}

function isSafeNonNegativeInt(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

function parseHeaderNameList(value: unknown, errorMessage: string): string[] {
  if (
    !Array.isArray(value) ||
    !value.every(
      (item): item is string =>
        typeof item === "string" &&
        item.length > 0 &&
        !hasHeaderControlChars(item),
    )
  ) {
    throw new Error(errorMessage);
  }
  return [...value];
}

function parseHeaderSource(
  value: unknown,
  errorMessage: string,
): HeaderSourceInput {
  if (!isPlainRecord(value) || typeof value.kind !== "string") {
    throw new Error(errorMessage);
  }
  if (value.kind === "literal") {
    if (
      !hasExactKeys(value, ["kind", "value"]) ||
      typeof value.value !== "string" ||
      value.value.length === 0 ||
      hasHeaderControlChars(value.value) ||
      utf8ByteLength(value.value) > MAX_HEADER_VALUE_BYTES
    ) {
      throw new Error(errorMessage);
    }
    return { kind: "literal", value: value.value };
  }
  if (value.kind === "credential") {
    if (
      !hasExactKeys(value, ["kind", "refId"]) ||
      typeof value.refId !== "string" ||
      !HEADER_CREDENTIAL_REF_REGEX.test(value.refId)
    ) {
      throw new Error(errorMessage);
    }
    return { kind: "credential", refId: value.refId };
  }
  if (value.kind === "env") {
    if (
      !hasExactKeys(value, ["kind", "variable"]) ||
      typeof value.variable !== "string" ||
      value.variable.length === 0 ||
      hasHeaderControlChars(value.variable)
    ) {
      throw new Error(errorMessage);
    }
    return { kind: "env", variable: value.variable };
  }
  throw new Error(errorMessage);
}

export function assertHeaderDraft(value: unknown): HeaderDraft {
  const errorMessage = "Provider header draft is invalid";
  if (
    !isPlainRecord(value) ||
    !hasRequiredAndOptionalKeys(
      value,
      ["target", "providerId", "expectedVersion", "rules"],
      ["authorizedForOrigin", "credentialStore"],
    ) ||
    typeof value.target !== "string" ||
    !HEADER_TARGET_REGEX.test(value.target) ||
    typeof value.providerId !== "string" ||
    !HEADER_PROVIDER_ID_REGEX.test(value.providerId) ||
    !isSafeNonNegativeInt(value.expectedVersion) ||
    !Array.isArray(value.rules) ||
    value.rules.length > MAX_HEADER_RULES
  ) {
    throw new Error(errorMessage);
  }

  const seenRowIds = new Set<string>();
  const rules: HeaderRuleInput[] = value.rules.map((item) => {
    if (
      !isPlainRecord(item) ||
      !hasRequiredAndOptionalKeys(
        item,
        ["id", "name", "source"],
        ["userMarkedSensitive"],
      ) ||
      typeof item.id !== "string" ||
      !HEADER_ROW_ID_REGEX.test(item.id) ||
      seenRowIds.has(item.id) ||
      typeof item.name !== "string" ||
      item.name.length === 0 ||
      hasHeaderControlChars(item.name) ||
      (item.userMarkedSensitive !== undefined &&
        typeof item.userMarkedSensitive !== "boolean")
    ) {
      throw new Error(errorMessage);
    }
    seenRowIds.add(item.id);
    const source = parseHeaderSource(item.source, errorMessage);
    return {
      id: item.id,
      name: item.name,
      source,
      ...(item.userMarkedSensitive !== undefined
        ? { userMarkedSensitive: item.userMarkedSensitive }
        : {}),
    };
  });

  let authorizedForOrigin: HeaderOriginAuthorization[] | undefined;
  if (value.authorizedForOrigin !== undefined) {
    if (!Array.isArray(value.authorizedForOrigin)) {
      throw new Error(errorMessage);
    }
    authorizedForOrigin = value.authorizedForOrigin.map((entry) => {
      if (
        !isPlainRecord(entry) ||
        !hasExactKeys(entry, ["id", "origin"]) ||
        typeof entry.id !== "string" ||
        !HEADER_ROW_ID_REGEX.test(entry.id) ||
        !isNormalizedHttpOrigin(entry.origin)
      ) {
        throw new Error(errorMessage);
      }
      return { id: entry.id, origin: entry.origin };
    });
  }

  let credentialStore: HeaderCredentialStore | undefined;
  if (value.credentialStore !== undefined) {
    if (
      value.credentialStore !== "native" &&
      value.credentialStore !== "localVault"
    ) {
      throw new Error(errorMessage);
    }
    credentialStore = value.credentialStore;
  }

  return {
    target: value.target,
    providerId: value.providerId,
    expectedVersion: value.expectedVersion,
    rules,
    ...(authorizedForOrigin !== undefined ? { authorizedForOrigin } : {}),
    ...(credentialStore !== undefined ? { credentialStore } : {}),
  };
}

export function parseHeaderSummary(value: unknown): HeaderSummary {
  const errorMessage = "Provider header summary is unavailable";
  if (
    !isPlainRecord(value) ||
    !hasExactKeys(value, ["version", "origin", "rules"]) ||
    !isSafeNonNegativeInt(value.version) ||
    typeof value.origin !== "string" ||
    !(value.origin === "" || isNormalizedHttpOrigin(value.origin)) ||
    !Array.isArray(value.rules) ||
    value.rules.length > MAX_HEADER_RULES
  ) {
    throw new Error(errorMessage);
  }

  const seenRowIds = new Set<string>();
  const rules: HeaderSummaryRule[] = value.rules.map((item) => {
    if (
      !isPlainRecord(item) ||
      !hasExactKeys(item, ["id", "name", "sensitive", "source", "state"]) ||
      typeof item.id !== "string" ||
      !HEADER_ROW_ID_REGEX.test(item.id) ||
      seenRowIds.has(item.id) ||
      typeof item.name !== "string" ||
      item.name.length === 0 ||
      hasHeaderControlChars(item.name) ||
      typeof item.sensitive !== "boolean" ||
      !(
        item.state === "ready" ||
        item.state === "missing" ||
        item.state === "locked" ||
        item.state === "unavailable"
      )
    ) {
      throw new Error(errorMessage);
    }
    seenRowIds.add(item.id);
    const source = parseHeaderSource(item.source, errorMessage);
    if (item.sensitive && source.kind === "literal") {
      throw new Error(errorMessage);
    }
    return {
      id: item.id,
      name: item.name,
      sensitive: item.sensitive,
      source,
      state: item.state,
    };
  });

  return {
    version: value.version,
    origin: value.origin,
    rules,
  };
}

export function parseHeaderPreview(value: unknown): HeaderPreview {
  const errorMessage = "Provider header preview is unavailable";
  if (
    !isPlainRecord(value) ||
    !hasExactKeys(value, [
      "previewId",
      "expectedVersion",
      "origin",
      "client",
      "file",
      "added",
      "changed",
      "removed",
      "preserved",
      "plaintext",
      "externalRedirectRisk",
    ]) ||
    typeof value.previewId !== "string" ||
    !HEADER_PREVIEW_ID_REGEX.test(value.previewId) ||
    !isSafeNonNegativeInt(value.expectedVersion) ||
    !isNormalizedHttpOrigin(value.origin) ||
    value.client !== "codex" ||
    value.file !== "config.toml" ||
    !Array.isArray(value.plaintext) ||
    typeof value.externalRedirectRisk !== "boolean"
  ) {
    throw new Error(errorMessage);
  }

  const seenPlaintextIds = new Set<string>();
  const plaintext: HeaderPlaintextItem[] = value.plaintext.map((item) => {
    if (
      !isPlainRecord(item) ||
      !hasExactKeys(item, ["id", "name"]) ||
      typeof item.id !== "string" ||
      !HEADER_ROW_ID_REGEX.test(item.id) ||
      seenPlaintextIds.has(item.id) ||
      typeof item.name !== "string" ||
      item.name.length === 0 ||
      hasHeaderControlChars(item.name)
    ) {
      throw new Error(errorMessage);
    }
    seenPlaintextIds.add(item.id);
    return { id: item.id, name: item.name };
  });

  return {
    previewId: value.previewId,
    expectedVersion: value.expectedVersion,
    origin: value.origin,
    client: "codex",
    file: "config.toml",
    added: parseHeaderNameList(value.added, errorMessage),
    changed: parseHeaderNameList(value.changed, errorMessage),
    removed: parseHeaderNameList(value.removed, errorMessage),
    preserved: parseHeaderNameList(value.preserved, errorMessage),
    plaintext,
    externalRedirectRisk: value.externalRedirectRisk,
  };
}

export function assertHeaderApply(value: unknown): HeaderApply {
  const errorMessage = "Provider header apply request is invalid";
  if (
    !isPlainRecord(value) ||
    !hasExactKeys(value, [
      "operationId",
      "previewId",
      "draft",
      "plaintextConfirmedIds",
      "externalRedirectRiskConfirmed",
    ]) ||
    typeof value.operationId !== "string" ||
    !HEADER_UUID_V4_LOWER_REGEX.test(value.operationId) ||
    typeof value.previewId !== "string" ||
    !HEADER_PREVIEW_ID_REGEX.test(value.previewId) ||
    !Array.isArray(value.plaintextConfirmedIds) ||
    typeof value.externalRedirectRiskConfirmed !== "boolean"
  ) {
    throw new Error(errorMessage);
  }

  const seenIds = new Set<string>();
  const plaintextConfirmedIds: string[] = value.plaintextConfirmedIds.map(
    (id) => {
      if (
        typeof id !== "string" ||
        !HEADER_ROW_ID_REGEX.test(id) ||
        seenIds.has(id)
      ) {
        throw new Error(errorMessage);
      }
      seenIds.add(id);
      return id;
    },
  );

  return {
    operationId: value.operationId,
    previewId: value.previewId,
    draft: assertHeaderDraft(value.draft),
    plaintextConfirmedIds,
    externalRedirectRiskConfirmed: value.externalRedirectRiskConfirmed,
  };
}

type NonHeaderChangePlanErrorCode = Exclude<
  ChangePlanErrorCode,
  "stale" | "repreview_required"
>;

const NON_HEADER_CHANGE_PLAN_ERROR_RECORD: Record<
  NonHeaderChangePlanErrorCode,
  true
> = {
  unsupported_operation: true,
  invalid_target: true,
  target_not_found: true,
  target_already_current: true,
  proxy_route_required: true,
  credential_read_failed: true,
  managed_binding_unavailable: true,
  invalid_configuration: true,
  missing_api_key: true,
  secret_dependency_unavailable: true,
  invalid_digest: true,
  expired: true,
  consumed: true,
  plan_not_found: true,
  job_not_found: true,
  internal: true,
};

const NON_HEADER_CHANGE_PLAN_ERROR_CODES: ReadonlySet<string> = new Set(
  Object.keys(NON_HEADER_CHANGE_PLAN_ERROR_RECORD),
);

function parseHeaderErrorObject(value: unknown): HeaderError | null {
  if (
    !isPlainRecord(value) ||
    !hasRequiredAndOptionalKeys(value, ["code"], ["rowId"]) ||
    typeof value.code !== "string" ||
    !HEADER_ERROR_CODE_REGEX.test(value.code) ||
    NON_HEADER_CHANGE_PLAN_ERROR_CODES.has(value.code)
  ) {
    return null;
  }
  if (value.rowId === undefined || value.rowId === null) {
    return { code: value.code };
  }
  if (
    typeof value.rowId !== "string" ||
    !HEADER_ROW_ID_REGEX.test(value.rowId)
  ) {
    return null;
  }
  return { code: value.code, rowId: value.rowId };
}

export function parseHeaderError(cause: unknown): HeaderError | null {
  const fromObject = parseHeaderErrorObject(cause);
  if (fromObject) return fromObject;

  const rawString =
    typeof cause === "string"
      ? cause.trim()
      : cause instanceof Error
        ? cause.message.trim()
        : "";
  if (!rawString) return null;

  if (CLOSED_HEADER_ERROR_CODE_SET.has(rawString)) {
    return { code: rawString };
  }

  if (rawString.startsWith("{") && rawString.endsWith("}")) {
    try {
      return parseHeaderErrorObject(JSON.parse(rawString));
    } catch {
      return null;
    }
  }

  return null;
}

export function isClosedHeaderErrorCode(code: string): boolean {
  return CLOSED_HEADER_ERROR_CODE_SET.has(code);
}
