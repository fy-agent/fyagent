import {
  extractTargetReceipt,
  type TargetReceipt,
  type WriteRequest,
} from "./write-receipts";

export const OMP_PROVIDER_APIS = [
  "openai-completions",
  "openai-responses",
] as const;
export type OmpProviderApi = (typeof OMP_PROVIDER_APIS)[number];

export const OMP_AUTH_MODES = ["apiKey", "none", "oauth"] as const;
export type OmpAuthMode = (typeof OMP_AUTH_MODES)[number];

export const OMP_FILE_STATUSES = [
  "ok",
  "notFound",
  "legacyJsonOnly",
  "invalidYaml",
] as const;
export type OmpFileStatus = (typeof OMP_FILE_STATUSES)[number];

export const OMP_CHANGED_FILES = ["models", "config"] as const;
export type OmpChangedFile = (typeof OMP_CHANGED_FILES)[number];

export interface OmpModelSummary {
  id: string;
  name: string | null;
}

/** Redacted provider view. Key material and command text never cross IPC. */
export interface OmpProviderSummary {
  id: string;
  baseUrl: string | null;
  api: string | null;
  auth: string | null;
  hasApiKey: boolean;
  hasCommandKey: boolean;
  models: OmpModelSummary[];
}

export interface OmpConfigRead {
  profile: string;
  modelsPath: string;
  configPath: string;
  modelsRevision: string;
  configRevision: string;
  providers: OmpProviderSummary[];
  defaultModel: string | null;
  modelsFileStatus: OmpFileStatus;
  configFileStatus: OmpFileStatus;
}

export interface OmpModelInput {
  id: string;
  name?: string | null;
}

export interface OmpProviderInput {
  id: string;
  baseUrl: string;
  api: OmpProviderApi;
  /**
   * Environment-variable name or `!command` reference. Absent/null keeps the
   * file value. Private form intent: never cached, previewed, or logged.
   */
  apiKey?: string | null;
  /** Absent/null keeps the file value; new providers default to apiKey. */
  auth?: OmpAuthMode | null;
  /** Merged by model ID; models not listed here are preserved. */
  models: OmpModelInput[];
}

export interface OmpSaveRequest {
  provider: OmpProviderInput;
  /** Absent/null keeps config; `provider/model` updates the default role. */
  defaultModel?: string | null;
  expectedModelsRevision: string;
  expectedConfigRevision: string;
}

export interface OmpSavePreview {
  planId: string;
  planDigest: string;
  profile: string;
  modelsPath: string;
  configPath: string;
  provider: OmpProviderSummary;
  defaultModel: string | null;
  changedFiles: OmpChangedFile[];
  warnings: string[];
}

export interface OmpApplyConfirmation {
  planId: string;
  planDigest: string;
}

export interface OmpSaveResult {
  snapshotId?: string | null;
  receipt?: TargetReceipt;
  modelsPath: string;
  configPath: string;
  modelsRevision: string;
  configRevision: string;
  provider: OmpProviderSummary;
  defaultModel: string | null;
  modelsWritten: boolean;
  configWritten: boolean;
}

export interface OmpCliDiscovery {
  detected: boolean;
  version: string | null;
  /** Read-only display metadata; never executed by FyAgent. */
  executablePath: string | null;
}

export interface OmpModelsPort {
  readConfig(): Promise<OmpConfigRead>;
  discoverCli(): Promise<OmpCliDiscovery>;
  previewSave(request: OmpSaveRequest): Promise<OmpSavePreview>;
  applySave(
    confirmation: OmpApplyConfirmation,
    write?: WriteRequest,
  ): Promise<OmpSaveResult>;
}

export const OMP_ERROR_CODES = [
  "stale",
  "invalid_input",
  "config",
  "unknown",
] as const;
export type OmpErrorCode = (typeof OMP_ERROR_CODES)[number];

export class OmpPortError extends Error {
  constructor(
    readonly code: OmpErrorCode,
    readonly receipt?: TargetReceipt,
  ) {
    super(`omp:${code}`);
    this.name = "OmpPortError";
  }
}

export function ompErrorCode(cause: unknown): OmpErrorCode {
  return cause instanceof OmpPortError ? cause.code : "unknown";
}

export function ompErrorReceipt(cause: unknown): TargetReceipt | null {
  if (cause instanceof OmpPortError && cause.receipt) {
    return cause.receipt;
  }
  return extractTargetReceipt(cause);
}

export function ompErrorCodeFromReceipt(receipt: TargetReceipt): OmpErrorCode {
  if (receipt.reason === "external_change") return "stale";
  if (receipt.reason === "invalid_request") return "invalid_input";
  if (receipt.reason === "path_rejected") return "config";
  return "unknown";
}

/** Maps native `AppError` strings or safe reason codes to a closed code; raw text is dropped. */
export function classifyOmpNativeError(cause: unknown): OmpErrorCode {
  const receipt = extractTargetReceipt(cause);
  if (receipt) {
    return ompErrorCodeFromReceipt(receipt);
  }
  const text =
    typeof cause === "string"
      ? cause.trim()
      : cause instanceof Error
        ? cause.message.trim()
        : "";
  if (
    text.startsWith("并发冲突:") ||
    text.startsWith("omp 配置已在外部变更") ||
    text === "external_change"
  ) {
    return "stale";
  }
  if (
    text.startsWith("无效输入:") ||
    text.startsWith("请检查 omp 配置参数") ||
    text === "invalid_request"
  ) {
    return "invalid_input";
  }
  if (
    text.startsWith("配置错误:") ||
    text.startsWith("无法安全访问 omp 配置") ||
    text.startsWith("无法读取 omp 配置") ||
    text === "path_rejected"
  ) {
    return "config";
  }
  return "unknown";
}

/** Default suggestion for new provider IDs; not a validation requirement. */
export const OMP_SUGGESTED_PROVIDER_PREFIX = "fyagent-";
const PROVIDER_ID_PATTERN = /^[A-Za-z0-9._-]{1,80}$/;
const ENV_NAME_PATTERN = /^[A-Za-z_][A-Za-z0-9_]{0,127}$/;

export function isValidOmpProviderId(value: string): boolean {
  return PROVIDER_ID_PATTERN.test(value);
}

export function isValidOmpEnvName(value: string): boolean {
  return ENV_NAME_PATTERN.test(value);
}

export function hasControlCharacters(value: string): boolean {
  for (const char of value) {
    const code = char.codePointAt(0) ?? 0;
    if (code <= 0x1f || code === 0x7f) return true;
  }
  return false;
}

export function isValidOmpModelId(value: string): boolean {
  return (
    value.trim() === value &&
    value.length > 0 &&
    value.length <= 160 &&
    !hasControlCharacters(value) &&
    !value.startsWith("/") &&
    !value.endsWith("/") &&
    !value.includes("//")
  );
}

export function ompModelSelector(providerId: string, modelId: string): string {
  return `${providerId}/${modelId}`;
}
