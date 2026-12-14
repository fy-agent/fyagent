import type { ProviderQuickSetupRequest } from "./models";

export const CREDENTIAL_VAULT_NATIVE_STATES = [
  "ready",
  "unavailable",
  "locked",
  "denied",
  "missing",
] as const;
export type CredentialVaultNativeState =
  (typeof CREDENTIAL_VAULT_NATIVE_STATES)[number];

export const CREDENTIAL_VAULT_STATES = [
  "absent",
  "locked",
  "unlocked",
  "cooldown",
] as const;
export type CredentialVaultState = (typeof CREDENTIAL_VAULT_STATES)[number];

export const CREDENTIAL_VAULT_CONNECTION_STORAGES = [
  "native",
  "localVault",
  "wrapped",
] as const;
export type CredentialVaultConnectionStorage =
  (typeof CREDENTIAL_VAULT_CONNECTION_STORAGES)[number];

export type CredentialVaultConnection = {
  providerId: string;
  name: string;
  storage: CredentialVaultConnectionStorage;
  canMigrate: boolean;
};

export type CredentialVaultResetPreview = {
  confirmationId: string;
  expectedRevision: number;
  providerIds: string[];
  headers: number;
  unmatched: number;
};

export type CredentialVaultPendingMigration = {
  providerId: string;
  revision: number;
  operationId: string;
};

export type CredentialVaultStatus = {
  native: CredentialVaultNativeState;
  vault: {
    state: CredentialVaultState;
    revision: number;
    epoch: number;
    entries: number;
    retryAfterSeconds: number;
    idleSeconds: number;
  };
  wrappingRevision: number | null;
  hasSession: boolean;
  trialRevision?: string;
  connections: Array<CredentialVaultConnection>;
  reset: CredentialVaultResetPreview | null;
  pendingMigration: CredentialVaultPendingMigration | null;
};

export type CredentialVaultAction =
  | {
      kind: "create" | "changePassphrase";
      operationId: string;
      revision: number;
      passphrase: string;
      riskAcknowledged: true;
    }
  | {
      kind: "sessionOnly";
      operationId: string;
      expectedTrialRevision: string;
      baseUrl: string;
      apiKey: string;
    }
  | {
      kind: "saveOnly";
      operationId: string;
      revision: number;
      request: ProviderQuickSetupRequest;
    }
  | { kind: "unlock"; passphrase: string }
  | { kind: "lock" | "prepareReset" }
  | { kind: "clearSession"; expectedOperationId?: string }
  | { kind: "setIdle"; seconds: number }
  | {
      kind: "reset";
      operationId: string;
      revision: number;
      confirmationId: string;
      acknowledged: true;
    }
  | {
      kind: "migrate";
      operationId: string;
      revision: number;
      providerId: string;
    };

export interface CredentialVaultPort {
  status(): Promise<CredentialVaultStatus>;
  perform(request: CredentialVaultAction): Promise<CredentialVaultStatus>;
}

export const CREDENTIAL_VAULT_MIN_PASSPHRASE_LENGTH = 12;
export const CREDENTIAL_VAULT_MIN_IDLE_MINUTES = 1;
export const CREDENTIAL_VAULT_MAX_IDLE_MINUTES = 60;
export const CREDENTIAL_VAULT_MIN_IDLE_SECONDS =
  CREDENTIAL_VAULT_MIN_IDLE_MINUTES * 60;
export const CREDENTIAL_VAULT_MAX_IDLE_SECONDS =
  CREDENTIAL_VAULT_MAX_IDLE_MINUTES * 60;

export const CREDENTIAL_VAULT_ERROR_CODES = [
  "invalid_input",
  "forbidden_purpose",
  "confirmation_required",
  "passphrase_too_short",
  "wrong_passphrase",
  "cooldown",
  "locked",
  "already_exists",
  "missing",
  "stale",
  "integrity",
  "storage",
  "busy",
  "native_locked",
  "native_denied",
  "native_missing",
  "native_unavailable",
  "session_disk_forbidden",
  "wrap_key_missing",
  "migration_pending",
] as const;

export type CredentialVaultErrorCode =
  (typeof CREDENTIAL_VAULT_ERROR_CODES)[number];

export type CredentialVaultFailureCode =
  | CredentialVaultErrorCode
  | "native_only"
  | "unknown";

const CREDENTIAL_VAULT_ERROR_CODE_SET: ReadonlySet<string> = new Set(
  CREDENTIAL_VAULT_ERROR_CODES,
);

const LOWERCASE_UUID_V4_RE =
  /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/u;

const PREFIX_ERROR_CODE_RE = /^([a-z][a-z0-9_]{1,63})(?:\s*[:：]|$)/u;

export class CredentialVaultPortError extends Error {
  readonly code: CredentialVaultFailureCode;

  constructor(code: CredentialVaultFailureCode) {
    super(`credential_vault:${code}`);
    this.name = "CredentialVaultPortError";
    this.code = code;
  }
}

export function isCredentialVaultErrorCode(
  value: unknown,
): value is CredentialVaultErrorCode {
  return (
    typeof value === "string" && CREDENTIAL_VAULT_ERROR_CODE_SET.has(value)
  );
}

export function isLowercaseUuidV4(value: unknown): value is string {
  return typeof value === "string" && LOWERCASE_UUID_V4_RE.test(value);
}

export function createCredentialVaultOperationId(): string {
  const randomUuid = globalThis.crypto?.randomUUID;
  if (typeof randomUuid !== "function") {
    throw new CredentialVaultPortError("unknown");
  }
  const id = randomUuid.call(globalThis.crypto).toLowerCase();
  if (!isLowercaseUuidV4(id)) {
    throw new CredentialVaultPortError("unknown");
  }
  return id;
}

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

function isOneOf<T extends string>(
  value: unknown,
  allowed: readonly T[],
): value is T {
  return typeof value === "string" && allowed.includes(value as T);
}

function isSafeNonNegativeInt(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

function hasControlChars(value: string): boolean {
  for (const ch of value) {
    const code = ch.codePointAt(0) ?? 0;
    if (code <= 0x1f || code === 0x7f) return true;
  }
  return false;
}

function isValidIdentifier(value: unknown): value is string {
  return (
    typeof value === "string" &&
    value.length > 0 &&
    value.length <= 256 &&
    value.trim() === value &&
    !hasControlChars(value)
  );
}

function isStrictHttpUrl(value: string): boolean {
  const trimmed = value.trim();
  if (!trimmed || hasControlChars(trimmed)) return false;
  try {
    const parsed = new URL(trimmed);
    return (
      (parsed.protocol === "http:" || parsed.protocol === "https:") &&
      Boolean(parsed.hostname) &&
      parsed.username === "" &&
      parsed.password === "" &&
      parsed.search === "" &&
      parsed.hash === ""
    );
  } catch {
    return false;
  }
}

const UPSERT_REQUEST_ALLOWED_KEYS: ReadonlySet<string> = new Set([
  "apiKey",
  "baseUrl",
  "codexFeatures",
  "modelId",
  "name",
  "protocol",
]);

const CODEX_FEATURES_ALLOWED_KEYS: ReadonlySet<string> = new Set([
  "imageExtension",
  "websockets",
]);

export function assertUpsertRequest(
  request: ProviderQuickSetupRequest,
): ProviderQuickSetupRequest {
  if (!isPlainRecord(request)) {
    throw new Error("Change Plan upsert request is invalid");
  }
  const keys = Object.keys(request);
  if (
    keys.some((key) => !UPSERT_REQUEST_ALLOWED_KEYS.has(key)) ||
    (request.protocol !== undefined &&
      request.protocol !== "responses" &&
      request.protocol !== "chat") ||
    typeof request.name !== "string" ||
    !request.name.trim() ||
    typeof request.baseUrl !== "string" ||
    !request.baseUrl.trim() ||
    typeof request.apiKey !== "string" ||
    typeof request.modelId !== "string" ||
    !request.modelId.trim()
  ) {
    throw new Error("Change Plan upsert request is invalid");
  }
  let codexFeatures: ProviderQuickSetupRequest["codexFeatures"];
  if (request.codexFeatures !== undefined) {
    if (!isPlainRecord(request.codexFeatures)) {
      throw new Error("Change Plan upsert request is invalid");
    }
    const featureKeys = Object.keys(request.codexFeatures);
    if (
      featureKeys.some((key) => !CODEX_FEATURES_ALLOWED_KEYS.has(key)) ||
      Object.values(request.codexFeatures).some(
        (item) => typeof item !== "boolean",
      )
    ) {
      throw new Error("Change Plan upsert request is invalid");
    }
    const imageExtension = request.codexFeatures.imageExtension as
      | boolean
      | undefined;
    const websockets = request.codexFeatures.websockets as boolean | undefined;
    if (
      request.protocol === "chat" &&
      (imageExtension === true || websockets === true)
    ) {
      throw new Error("Change Plan upsert request is invalid");
    }
    codexFeatures = {
      ...(imageExtension !== undefined ? { imageExtension } : {}),
      ...(websockets !== undefined ? { websockets } : {}),
    };
  }
  return {
    name: request.name,
    baseUrl: request.baseUrl,
    apiKey: request.apiKey,
    modelId: request.modelId,
    ...(request.protocol !== undefined ? { protocol: request.protocol } : {}),
    ...(codexFeatures !== undefined ? { codexFeatures } : {}),
  };
}

function parseConnection(value: unknown): CredentialVaultConnection {
  if (
    !isPlainRecord(value) ||
    !hasExactOwnKeys(value, ["providerId", "name", "storage", "canMigrate"]) ||
    !isValidIdentifier(value.providerId) ||
    typeof value.name !== "string" ||
    hasControlChars(value.name) ||
    !isOneOf(value.storage, CREDENTIAL_VAULT_CONNECTION_STORAGES) ||
    typeof value.canMigrate !== "boolean"
  ) {
    throw new CredentialVaultPortError("unknown");
  }
  return {
    providerId: value.providerId,
    name: value.name,
    storage: value.storage,
    canMigrate: value.canMigrate,
  };
}

function parseResetPreview(value: unknown): CredentialVaultResetPreview | null {
  if (value === null) return null;
  if (
    !isPlainRecord(value) ||
    !hasExactOwnKeys(value, [
      "confirmationId",
      "expectedRevision",
      "providerIds",
      "headers",
      "unmatched",
    ]) ||
    !isValidIdentifier(value.confirmationId) ||
    !isSafeNonNegativeInt(value.expectedRevision) ||
    !Array.isArray(value.providerIds) ||
    !value.providerIds.every((item) => isValidIdentifier(item)) ||
    !isSafeNonNegativeInt(value.headers) ||
    !isSafeNonNegativeInt(value.unmatched)
  ) {
    throw new CredentialVaultPortError("unknown");
  }
  return {
    confirmationId: value.confirmationId,
    expectedRevision: value.expectedRevision,
    providerIds: [...value.providerIds],
    headers: value.headers,
    unmatched: value.unmatched,
  };
}

function parsePendingMigration(
  value: unknown,
): CredentialVaultPendingMigration | null {
  if (value === null) return null;
  if (
    !isPlainRecord(value) ||
    !hasExactOwnKeys(value, ["providerId", "revision", "operationId"]) ||
    !isValidIdentifier(value.providerId) ||
    !isSafeNonNegativeInt(value.revision) ||
    !isLowercaseUuidV4(value.operationId)
  ) {
    throw new CredentialVaultPortError("unknown");
  }
  return {
    providerId: value.providerId,
    revision: value.revision,
    operationId: value.operationId,
  };
}

export function parseCredentialVaultStatus(
  value: unknown,
): CredentialVaultStatus {
  if (
    !isPlainRecord(value) ||
    !hasExactOwnKeys(value, [
      "native",
      "vault",
      "wrappingRevision",
      "hasSession",
      ...("trialRevision" in value ? ["trialRevision"] : []),
      "connections",
      "reset",
      "pendingMigration",
    ]) ||
    !isOneOf(value.native, CREDENTIAL_VAULT_NATIVE_STATES) ||
    !isPlainRecord(value.vault) ||
    !hasExactOwnKeys(value.vault, [
      "state",
      "revision",
      "epoch",
      "entries",
      "retryAfterSeconds",
      "idleSeconds",
    ]) ||
    !isOneOf(value.vault.state, CREDENTIAL_VAULT_STATES) ||
    !isSafeNonNegativeInt(value.vault.revision) ||
    !isSafeNonNegativeInt(value.vault.epoch) ||
    !isSafeNonNegativeInt(value.vault.entries) ||
    !isSafeNonNegativeInt(value.vault.retryAfterSeconds) ||
    !isSafeNonNegativeInt(value.vault.idleSeconds) ||
    (value.wrappingRevision !== null &&
      !isSafeNonNegativeInt(value.wrappingRevision)) ||
    typeof value.hasSession !== "boolean" ||
    ("trialRevision" in value && !isLowercaseUuidV4(value.trialRevision)) ||
    !Array.isArray(value.connections)
  ) {
    throw new CredentialVaultPortError("unknown");
  }

  const connections = value.connections.map(parseConnection);
  if (
    new Set(connections.map((item) => item.providerId)).size !==
    connections.length
  ) {
    throw new CredentialVaultPortError("unknown");
  }

  return {
    native: value.native,
    vault: {
      state: value.vault.state,
      revision: value.vault.revision,
      epoch: value.vault.epoch,
      entries: value.vault.entries,
      retryAfterSeconds: value.vault.retryAfterSeconds,
      idleSeconds: value.vault.idleSeconds,
    },
    wrappingRevision: value.wrappingRevision,
    hasSession: value.hasSession,
    ...(typeof value.trialRevision === "string"
      ? { trialRevision: value.trialRevision }
      : {}),
    connections,
    reset: parseResetPreview(value.reset),
    pendingMigration: parsePendingMigration(value.pendingMigration),
  };
}

export function assertCredentialVaultAction(
  value: unknown,
): CredentialVaultAction {
  if (!isPlainRecord(value) || typeof value.kind !== "string") {
    throw new CredentialVaultPortError("invalid_input");
  }

  switch (value.kind) {
    case "create":
    case "changePassphrase": {
      if (
        !hasExactOwnKeys(value, [
          "kind",
          "operationId",
          "revision",
          "passphrase",
          "riskAcknowledged",
        ]) ||
        typeof value.passphrase !== "string" ||
        value.passphrase.includes("\0")
      ) {
        throw new CredentialVaultPortError("invalid_input");
      }
      if (
        Array.from(value.passphrase).length <
        CREDENTIAL_VAULT_MIN_PASSPHRASE_LENGTH
      ) {
        throw new CredentialVaultPortError("passphrase_too_short");
      }
      if (value.riskAcknowledged !== true) {
        throw new CredentialVaultPortError("confirmation_required");
      }
      if (
        !isLowercaseUuidV4(value.operationId) ||
        !isSafeNonNegativeInt(value.revision)
      ) {
        throw new CredentialVaultPortError("invalid_input");
      }
      return {
        kind: value.kind,
        operationId: value.operationId,
        revision: value.revision,
        passphrase: value.passphrase,
        riskAcknowledged: true,
      };
    }
    case "sessionOnly": {
      if (
        !hasExactOwnKeys(value, [
          "kind",
          "operationId",
          "expectedTrialRevision",
          "baseUrl",
          "apiKey",
        ]) ||
        !isLowercaseUuidV4(value.expectedTrialRevision) ||
        !isLowercaseUuidV4(value.operationId) ||
        typeof value.apiKey !== "string" ||
        !value.apiKey.trim() ||
        typeof value.baseUrl !== "string" ||
        !isStrictHttpUrl(value.baseUrl) ||
        hasControlChars(value.apiKey) ||
        hasControlChars(value.baseUrl)
      ) {
        throw new CredentialVaultPortError("invalid_input");
      }
      return {
        kind: value.kind,
        operationId: value.operationId,
        expectedTrialRevision: value.expectedTrialRevision,
        baseUrl: value.baseUrl,
        apiKey: value.apiKey,
      };
    }
    case "saveOnly": {
      if (
        !hasExactOwnKeys(value, [
          "kind",
          "operationId",
          "revision",
          "request",
        ]) ||
        !isLowercaseUuidV4(value.operationId) ||
        !isSafeNonNegativeInt(value.revision)
      ) {
        throw new CredentialVaultPortError("invalid_input");
      }
      let checkedRequest: ProviderQuickSetupRequest;
      try {
        checkedRequest = assertUpsertRequest(
          value.request as ProviderQuickSetupRequest,
        );
      } catch {
        throw new CredentialVaultPortError("invalid_input");
      }
      if (
        !checkedRequest.apiKey.trim() ||
        !isStrictHttpUrl(checkedRequest.baseUrl) ||
        hasControlChars(checkedRequest.name) ||
        hasControlChars(checkedRequest.baseUrl) ||
        hasControlChars(checkedRequest.apiKey) ||
        hasControlChars(checkedRequest.modelId)
      ) {
        throw new CredentialVaultPortError("invalid_input");
      }
      return {
        kind: "saveOnly",
        operationId: value.operationId,
        revision: value.revision,
        request: checkedRequest,
      };
    }
    case "unlock": {
      if (
        !hasExactOwnKeys(value, ["kind", "passphrase"]) ||
        typeof value.passphrase !== "string" ||
        value.passphrase.length === 0 ||
        value.passphrase.includes("\0")
      ) {
        throw new CredentialVaultPortError("invalid_input");
      }
      return {
        kind: "unlock",
        passphrase: value.passphrase,
      };
    }
    case "clearSession": {
      if (hasExactOwnKeys(value, ["kind"])) return { kind: "clearSession" };
      if (
        !hasExactOwnKeys(value, ["kind", "expectedOperationId"]) ||
        !isLowercaseUuidV4(value.expectedOperationId)
      ) {
        throw new CredentialVaultPortError("invalid_input");
      }
      return {
        kind: "clearSession",
        expectedOperationId: value.expectedOperationId,
      };
    }
    case "lock":
    case "prepareReset": {
      if (!hasExactOwnKeys(value, ["kind"])) {
        throw new CredentialVaultPortError("invalid_input");
      }
      return { kind: value.kind };
    }
    case "setIdle": {
      if (
        !hasExactOwnKeys(value, ["kind", "seconds"]) ||
        !isSafeNonNegativeInt(value.seconds) ||
        value.seconds < CREDENTIAL_VAULT_MIN_IDLE_SECONDS ||
        value.seconds > CREDENTIAL_VAULT_MAX_IDLE_SECONDS
      ) {
        throw new CredentialVaultPortError("invalid_input");
      }
      return {
        kind: "setIdle",
        seconds: value.seconds,
      };
    }
    case "reset": {
      if (
        !hasExactOwnKeys(value, [
          "kind",
          "operationId",
          "revision",
          "confirmationId",
          "acknowledged",
        ])
      ) {
        throw new CredentialVaultPortError("invalid_input");
      }
      if (value.acknowledged !== true) {
        throw new CredentialVaultPortError("confirmation_required");
      }
      if (
        !isLowercaseUuidV4(value.operationId) ||
        !isSafeNonNegativeInt(value.revision) ||
        !isValidIdentifier(value.confirmationId)
      ) {
        throw new CredentialVaultPortError("invalid_input");
      }
      return {
        kind: "reset",
        operationId: value.operationId,
        revision: value.revision,
        confirmationId: value.confirmationId,
        acknowledged: true,
      };
    }
    case "migrate": {
      if (
        !hasExactOwnKeys(value, [
          "kind",
          "operationId",
          "revision",
          "providerId",
        ]) ||
        !isLowercaseUuidV4(value.operationId) ||
        !isSafeNonNegativeInt(value.revision) ||
        !isValidIdentifier(value.providerId)
      ) {
        throw new CredentialVaultPortError("invalid_input");
      }
      return {
        kind: "migrate",
        operationId: value.operationId,
        revision: value.revision,
        providerId: value.providerId,
      };
    }
    default:
      throw new CredentialVaultPortError("invalid_input");
  }
}

function extractCodeFromString(
  text: string,
): CredentialVaultFailureCode | null {
  const trimmed = text.trim();
  if (!trimmed) return null;
  if (trimmed.includes("仅在 FyAgent 桌面应用中可用")) {
    return "native_only";
  }
  if (isCredentialVaultErrorCode(trimmed)) {
    return trimmed;
  }
  if (trimmed.startsWith("credential_vault:")) {
    const suffix = trimmed.slice("credential_vault:".length);
    if (suffix === "native_only" || suffix === "unknown") return suffix;
    if (isCredentialVaultErrorCode(suffix)) return suffix;
  }
  if (trimmed.startsWith("{") && trimmed.endsWith("}")) {
    try {
      const parsed: unknown = JSON.parse(trimmed);
      if (isPlainRecord(parsed)) {
        if (isCredentialVaultErrorCode(parsed.code)) return parsed.code;
        if (isCredentialVaultErrorCode(parsed.error)) return parsed.error;
      }
    } catch {
      return null;
    }
  }
  const match = PREFIX_ERROR_CODE_RE.exec(trimmed);
  if (match && isCredentialVaultErrorCode(match[1])) {
    return match[1];
  }
  return null;
}

export function classifyCredentialVaultError(
  cause: unknown,
): CredentialVaultFailureCode {
  if (cause instanceof CredentialVaultPortError) {
    return cause.code;
  }
  if (isPlainRecord(cause)) {
    if (isCredentialVaultErrorCode(cause.code)) return cause.code;
    if (isCredentialVaultErrorCode(cause.error)) return cause.error;
    if (typeof cause.message === "string") {
      const fromMsg = extractCodeFromString(cause.message);
      if (fromMsg) return fromMsg;
    }
    return "unknown";
  }
  if (typeof cause === "string") {
    return extractCodeFromString(cause) ?? "unknown";
  }
  if (cause instanceof Error) {
    return extractCodeFromString(cause.message) ?? "unknown";
  }
  return "unknown";
}

export type CredentialVaultErrorCopy = {
  readonly title: string;
  readonly description: string;
};

const ERROR_COPY_MAP: Readonly<
  Record<CredentialVaultFailureCode, CredentialVaultErrorCopy>
> = {
  invalid_input: {
    title: "输入内容无效",
    description: "请检查填写项格式后重试。",
  },
  forbidden_purpose: {
    title: "不支持在此保存此类凭据",
    description:
      "本地加密凭据仓仅保存 API Key 和自定义敏感请求头，不支持保存订阅登录令牌。",
  },
  confirmation_required: {
    title: "需要先完成确认",
    description: "请勾选风险确认或先准备重置后再继续。",
  },
  passphrase_too_short: {
    title: "主口令长度不足",
    description: "主口令至少需要 12 个字符，请重新输入后重试。",
  },
  wrong_passphrase: {
    title: "主口令不正确",
    description: "请核对后重新输入；若已忘记主口令，可先准备重置本地加密仓。",
  },
  cooldown: {
    title: "尝试次数过多，正在冷却",
    description: "请等待冷却结束后刷新状态，再重新尝试解锁。",
  },
  locked: {
    title: "本地加密仓当前已锁定",
    description: "请先输入主口令解锁加密仓，再执行此操作。",
  },
  already_exists: {
    title: "本地加密仓已存在",
    description: "请刷新当前状态，直接解锁或管理已有加密仓。",
  },
  missing: {
    title: "未找到本地加密仓",
    description: "请刷新状态确认最新情况，必要时重新创建。",
  },
  stale: {
    title: "凭据仓状态已更新",
    description: "请刷新最新状态后重新确认并操作。",
  },
  integrity: {
    title: "本地加密仓校验失败",
    description:
      "加密仓文件可能已损坏或被外部修改。请勿覆盖原文件，可刷新状态检查，必要时准备重置。",
  },
  storage: {
    title: "无法读写本地加密仓",
    description: "请检查本机磁盘空间与文件权限后刷新重试。",
  },
  busy: {
    title: "凭据仓正在处理其他操作",
    description: "请稍等片刻后刷新状态并重试。",
  },
  native_locked: {
    title: "系统钥匙串已锁定",
    description: "请先在系统中解锁钥匙串，然后刷新状态重试。",
  },
  native_denied: {
    title: "系统钥匙串拒绝访问",
    description: "请在系统设置中允许 FyAgent 访问钥匙串，然后刷新状态重试。",
  },
  native_missing: {
    title: "未检测到系统钥匙串服务",
    description: "当前环境缺少系统钥匙串服务，可刷新检查或改用本地加密仓。",
  },
  native_unavailable: {
    title: "系统钥匙串当前不可用",
    description: "请先检查系统钥匙串服务，或改用本地加密仓保存凭据。",
  },
  session_disk_forbidden: {
    title: "当前连接不能仅在本次运行中生效",
    description:
      "目标软件需要向本地文件写入凭据，请改用系统钥匙串或本地加密仓。",
  },
  wrap_key_missing: {
    title: "系统包装密钥缺失",
    description:
      "未找到系统钥匙串中的包装密钥，旧加密仓未被覆盖。请先检查系统钥匙串，再刷新状态处理。",
  },
  migration_pending: {
    title: "存在未完成的迁移任务",
    description: "请先恢复并完成待续迁移，再执行其他变更操作。",
  },
  native_only: {
    title: "仅支持在桌面应用中使用",
    description: "请在 FyAgent 桌面应用中管理本地加密凭据仓。",
  },
  unknown: {
    title: "无法完成凭据仓操作",
    description: "请刷新当前状态核对结果后再重试。",
  },
};

export function credentialVaultErrorNotice(
  code: CredentialVaultFailureCode,
): CredentialVaultErrorCopy {
  return ERROR_COPY_MAP[code];
}
