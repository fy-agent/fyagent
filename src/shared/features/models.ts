import type { FileWriteTarget } from "./file-writes";
import {
  HEADER_NAME_RFC7230_REGEX,
  type HeaderDraft,
} from "./provider-headers";
import {
  isValidWriteMetadataValue,
  type TargetReceipt,
} from "./write-receipts";
import type {
  ApiConfigTarget,
  ApiConnection,
  ApiProtocol,
} from "../../domain/configuration/providerApi";
import {
  BATCH_SETUP_TARGET_IDS,
  type BatchSetupTargetId,
  type BatchSetupTargetSpec,
  type CustomGatewayTemplate,
  type SaveCustomGatewayTemplateRequest,
} from "../../domain/configuration/presets/desktopPresetTemplates";

export {
  BATCH_SETUP_TARGET_IDS,
  type BatchSetupTargetId,
  type BatchSetupTargetSpec,
  type CustomGatewayTemplate,
  type SaveCustomGatewayTemplateRequest,
};

export type ProviderAppId = ApiConfigTarget;

export interface ProviderQuickSetupRequest {
  name: string;
  baseUrl: string;
  apiKey: string;
  modelId: string;
  protocol?: ApiProtocol;
  codexFeatures?: {
    imageExtension?: boolean;
    websockets?: boolean;
  };
}

export interface ProviderSummary {
  id: string;
  name: string;
  modelId?: string;
  connection?: ApiConnection;
  writeTargets?: ModelWriteTarget[];
}

export type ModelWriteTarget = FileWriteTarget;

export type ProviderSummaryMap = Record<string, ProviderSummary>;

export interface ProviderLiveConnection {
  baseUrl: string | null;
  modelId: string | null;
  protocol: ApiProtocol | null;
}

export type ProviderLiveSummary = { target: ProviderAppId } & (
  | { state: "configured"; exists: true; connection: ProviderLiveConnection }
  | { state: "not_configured"; exists: true; connection: null }
  | { state: "missing"; exists: false; connection: null }
  | { state: "unreadable"; exists: boolean | null; connection: null }
);

export interface ProviderSummaryQueryData {
  /** Opaque within the native session. Never reuse across restarts. */
  recoveryRevision?: string;
  /** Display locations covered by the native revision, never write authority. */
  recoveryPaths?: readonly string[];
  providers: ProviderSummaryMap;
  currentId: string;
  writeTargets: ModelWriteTarget[];
  /** Absent on older hosts; absence means unknown, never missing. */
  live?: ProviderLiveSummary;
}

export interface ProviderProxyRestorePreview {
  app: ProviderAppId;
  enabled: boolean;
  canRestore: boolean;
  targets: { path: string; exists: boolean }[];
}

export type CodexProviderMutationWarning =
  | "CODEX_WEBSOCKET_NON_GPT_MODEL"
  | "CODEX_WEBSOCKET_PROXY_MAY_BE_UNSUPPORTED";

export interface ProviderMutationResult<T> {
  snapshotId?: string;
  receipt?: TargetReceipt;
  value: T;
  liveConfigChanged: boolean;
  app: ProviderAppId;
  warningCodes?: CodexProviderMutationWarning[];
}

export interface ProviderSwitchResult {
  warnings: string[];
}

export type ProviderQuickSetupFailureCode =
  | "APPLY_FAILED_ROLLED_BACK"
  | "ROLLBACK_PARTIAL_STATE_UNKNOWN";

export interface ProviderQuickSetupCommandError {
  code: ProviderQuickSetupFailureCode;
  receipt?: TargetReceipt;
}

export interface WorkBuddyStatus {
  path: string;
  backupPath: string;
  exists: boolean;
  modelCount: number;
  revision: string | null;
  backupExists: boolean;
  format: "legacyArray" | "objectRoot" | "missing";
}

export interface WorkBuddyModelIdsResult {
  ids: string[];
  revision: string | null;
}

export interface WorkBuddyFetchModelsRequest {
  baseUrl: string;
  apiKey: string;
  allowNoApiKey: boolean;
}

export interface WorkBuddyFetchModelsResult {
  models: string[];
  truncated: boolean;
}

export type XaiManagedBindApp = "claude" | "claude-desktop" | "codex";

export interface BindXaiManagedRequest {
  app: XaiManagedBindApp;
  accountId: string;
  modelId: string;
}

export interface BindXaiManagedResult {
  snapshotId?: string;
  providerId: string;
  providerName: string;
  app: XaiManagedBindApp;
  alreadyBound: boolean;
  activated: boolean;
}

export interface BindManagedProxyRequest {
  app: "claude" | "codex" | "grokbuild";
  accountId: string;
  modelId: string;
  consentId?: string;
}

export interface BindManagedProxyResult
  extends Omit<BindXaiManagedResult, "app"> {
  app: BindManagedProxyRequest["app"];
}

export interface BindOpenCodeManagedRequest {
  accountId: string;
  modelId: string;
  expectedRevision: string | null;
  consentId?: string;
}

export interface BindOpenCodeManagedResult
  extends Omit<BindXaiManagedResult, "app"> {
  app: "opencode";
}

export interface WorkBuddySaveModelsRequest
  extends WorkBuddyFetchModelsRequest {
  selectedModelIds: string[];
  manualModelIds: string[];
  removedModelIds?: string[];
  clearExistingApiKeys: boolean;
  expectedRevision: string | null;
  overwriteToken?: string;
}

export interface WorkBuddySaveModelsSavedResult {
  snapshotId?: string | null;
  state: "saved";
  revision: string;
  modelCount: number;
  createdEntries: number;
  updatedEntries: number;
}

export interface WorkBuddyOverwriteConfirmationRequiredResult {
  state: "overwrite_confirmation_required";
  token: string;
  existingIds: string[];
}

export interface WorkBuddyConcurrentModificationResult {
  state: "concurrent_modification";
}

export type WorkBuddySaveModelsResult =
  | WorkBuddySaveModelsSavedResult
  | WorkBuddyOverwriteConfirmationRequiredResult
  | WorkBuddyConcurrentModificationResult;

export interface FetchedModelRef {
  id: string;
  ownedBy?: string | null;
}

export interface FetchedModelList {
  models: FetchedModelRef[];
  truncated: boolean;
}

export type ReachabilityStatus = "operational" | "degraded" | "failed";
export interface ReachabilityResult {
  success: boolean;
  status: ReachabilityStatus;
  message: string;
  responseTimeMs: number | null;
  httpStatus: number | null;
}

export type ModelProbeAppId =
  | "claude"
  | "codex"
  | "grokbuild"
  | "workbuddy"
  | "opencode";

export type ModelProbePhase =
  | "running"
  | "retrying"
  | "cancelling"
  | "completed"
  | "cancelled";

export interface ModelProbeSnapshot {
  requestId: string;
  phase: ModelProbePhase;
  requestCount: number;
  retryCount: number;
}

export interface ModelProbeRequest {
  requestId: string;
  app: ModelProbeAppId;
  baseUrl: string;
  apiKey: string;
  modelId: string;
  protocol?: ApiProtocol;
  codexImageExtension?: boolean;
}

export interface ModelProbeResult {
  requestId: string | null;
  terminal: "completed" | "cancelled";
  requestCount: number;
  retryCount: number;
  inputMode: "compatibility";
  success: boolean;
  status: ReachabilityStatus;
  message: string;
  responseTimeMs: number | null;
  httpStatus: number | null;
  modelUsed: string;
  errorCategory: string | null;
}

export interface TraeWorkModelIdsResult {
  modelIds: string[];
  revision: string | null;
  truncated: boolean;
}

export interface OpenCodeProviderSnapshot {
  editable: boolean;
  id: string;
  name: string;
  modelIds: string[];
}

export const isManagedOpenCodeProvider = (id: string) =>
  /^fyagent-(openai|xai)-opencode-/u.test(id);

export interface OpenCodeModelSnapshot {
  canEditProviders?: boolean;
  providers: OpenCodeProviderSnapshot[];
  selectedModel?: string | null;
  revision: string | null;
  path: string;
  backupPath: string;
  exists: boolean;
}

export interface OpenCodeFetchModelsRequest {
  providerId?: string | null;
  expectedRevision?: string | null;
  baseUrl: string;
  apiKey: string;
  allowNoApiKey: boolean;
}

export interface OpenCodeSaveModelsRequest {
  providerId: string | null;
  providerName: string;
  baseUrl: string;
  apiKey: string;
  selectedModelIds: string[];
  removedModelIds?: string[];
  expectedRevision: string | null;
  overwriteToken?: string;
}

export interface OpenCodeSaveModelsSavedResult
  extends WorkBuddySaveModelsSavedResult {
  receipt?: TargetReceipt;
}

export type OpenCodeSaveModelsResult =
  | OpenCodeSaveModelsSavedResult
  | WorkBuddyOverwriteConfirmationRequiredResult
  | WorkBuddyConcurrentModificationResult;

export interface WorkBuddySubscriptionPlanRequest {
  accountId: string;
  modelId: string;
  expectedRevision: string | null;
  expectedBindingVersion: number | null;
  consentId?: string;
}

export interface WorkBuddySubscriptionSourceResult {
  revision: string | null;
  bindingVersion: number | null;
  source: {
    accountId: string;
    provider: "openai" | "xai";
    modelId: string;
    bindingVersion: number;
    localBaseUrl: string;
  } | null;
}

export const MAX_HEADER_PROJECTION_ROWS_PER_SIDE = 64;
export const MAX_HEADER_PROJECTION_NAME_BYTES = 64;

export const HEADER_PROJECTION_SIDES = ["source", "target"] as const;
export type HeaderProjectionSide = (typeof HEADER_PROJECTION_SIDES)[number];

export const HEADER_PROJECTION_KINDS = [
  "literal",
  "env",
  "credential",
  "external",
] as const;
export type HeaderProjectionKind = (typeof HEADER_PROJECTION_KINDS)[number];

export const HEADER_PROJECTION_ACTIONS = [
  "retain",
  "requires_plan",
  "unsupported",
  "conflict",
] as const;
export type HeaderProjectionAction = (typeof HEADER_PROJECTION_ACTIONS)[number];

export const HEADER_PROJECTION_CODES = [
  "invalid_input",
  "ambiguous_headers",
  "too_many_headers",
  "duplicate_id",
  "invalid_name",
  "duplicate_name",
  "invalid_value",
  "reserved_header",
  "authentication_conflict",
  "unsupported_client",
  "invalid_environment",
  "environment_missing",
  "credential_missing",
  "credential_locked",
  "credential_denied",
  "credential_unavailable",
  "origin_confirmation_required",
  "invalid_origin",
  "cross_origin",
  "downgrade_blocked",
  "external_conflict",
  "extension_conflict",
  "plaintext_confirmation_required",
  "stale",
  "preview_expired",
  "storage",
  "unknown",
] as const;
export type HeaderProjectionCode = (typeof HEADER_PROJECTION_CODES)[number];

export interface HeaderProjectionRow {
  side: HeaderProjectionSide;
  name: string;
  kind: HeaderProjectionKind;
  sensitive: boolean;
  action: HeaderProjectionAction;
  code?: HeaderProjectionCode;
}

export interface HeaderProjectionSummary {
  hasCustomHeaders: boolean;
  hasManagedTargetHeaders: boolean;
  rows: HeaderProjectionRow[];
  blocker?: HeaderProjectionCode;
}

export interface HeaderProjectionRowView {
  readonly key: string;
  readonly sideLabel: string;
  readonly displayName: string;
  readonly redacted: boolean;
  readonly kindLabel: string;
  readonly sensitive: boolean;
  readonly actionLabel: string;
  readonly reasonLabel?: string;
}

export interface HeaderProjectionNoticeView {
  readonly title: string;
  readonly affectedScope: string;
  readonly summary: string;
  readonly nextStep: string;
  readonly rows: readonly HeaderProjectionRowView[];
}

export function isValidBatchPreviewId(value: unknown): value is string {
  return isValidWriteMetadataValue(value) && value.trim() === value;
}

export function isSafeHeaderProjectionName(value: unknown): value is string {
  if (
    typeof value !== "string" ||
    value.length === 0 ||
    value.length > MAX_HEADER_PROJECTION_NAME_BYTES ||
    !HEADER_NAME_RFC7230_REGEX.test(value)
  ) {
    return false;
  }
  const lower = value.toLowerCase();
  return !lower.startsWith("hc_") && !lower.startsWith("sk-");
}

export function hasBlockingHeaderProjection(
  headers: HeaderProjectionSummary | undefined,
): boolean {
  return Boolean(
    headers &&
      (headers.blocker !== undefined ||
        headers.rows.length > 0 ||
        headers.hasCustomHeaders),
  );
}

export function formatHeaderProjectionRowName(name: string): {
  readonly text: string;
  readonly redacted: boolean;
} {
  if (
    !isSafeHeaderProjectionName(name) ||
    name.toLowerCase() === "x-redacted"
  ) {
    return { text: "已脱敏请求头", redacted: true };
  }
  return { text: name, redacted: false };
}

export function computeHeaderProjectionDigest(
  headers: HeaderProjectionSummary | undefined,
): string {
  if (!headers) return "";
  const rowDigest = headers.rows
    .map((row) =>
      [
        row.side,
        row.name,
        row.kind,
        row.sensitive ? "1" : "0",
        row.action,
        row.code ?? "",
      ].join(":"),
    )
    .join(",");
  return [
    headers.hasCustomHeaders ? "1" : "0",
    headers.hasManagedTargetHeaders ? "1" : "0",
    headers.blocker ?? "",
    rowDigest,
  ].join("|");
}

const CLONE_PREVIEW_EXPIRED_CODES: ReadonlySet<string> = new Set([
  "preview_expired",
  "preview_stale",
  "stale",
  "preview_not_found",
  "invalid_preview",
]);

export function isClonePreviewExpiredError(cause: unknown): boolean {
  if (
    typeof cause === "object" &&
    cause !== null &&
    "code" in cause &&
    typeof (cause as { code?: unknown }).code === "string" &&
    CLONE_PREVIEW_EXPIRED_CODES.has((cause as { code: string }).code)
  ) {
    return true;
  }
  const raw =
    typeof cause === "string"
      ? cause.trim()
      : cause instanceof Error
        ? cause.message.trim()
        : "";
  if (!raw) return false;
  if (CLONE_PREVIEW_EXPIRED_CODES.has(raw)) return true;
  if (raw.startsWith("{") && raw.endsWith("}")) {
    try {
      const parsed = JSON.parse(raw) as { code?: unknown };
      return (
        typeof parsed?.code === "string" &&
        CLONE_PREVIEW_EXPIRED_CODES.has(parsed.code)
      );
    } catch {
      return false;
    }
  }
  return false;
}

function headerKindLabel(kind: HeaderProjectionKind): string {
  switch (kind) {
    case "literal":
      return "固定值";
    case "env":
      return "环境变量";
    case "credential":
      return "受管凭据";
    case "external":
      return "外部手写配置";
  }
}

function headerActionLabel(action: HeaderProjectionAction): string {
  switch (action) {
    case "retain":
      return "需原端单独核对保留";
    case "requires_plan":
      return "需通过单端请求头流程确认保存";
    case "unsupported":
      return "目标暂不支持，不会静默丢弃";
    case "conflict":
      return "存在冲突，已禁止覆盖";
  }
}

function headerCodeShortReason(code: HeaderProjectionCode): string {
  switch (code) {
    case "unsupported_client":
      return "目标软件不支持自定义请求头";
    case "external_conflict":
      return "与现有受管或外部手写请求头冲突";
    case "plaintext_confirmation_required":
      return "需在单端逐项确认明文或写入范围";
    case "origin_confirmation_required":
      return "服务地址已变更，需在单端重新授权";
    case "cross_origin":
      return "目标地址与原授权地址不同源";
    case "downgrade_blocked":
      return "存在 HTTPS 降级风险";
    case "invalid_origin":
      return "服务地址无效";
    case "credential_locked":
      return "关联凭据存储已锁定";
    case "credential_missing":
      return "关联凭据缺失";
    case "credential_denied":
      return "无权读取关联凭据";
    case "credential_unavailable":
      return "凭据存储暂不可用";
    case "environment_missing":
      return "依赖的环境变量未定义";
    case "invalid_environment":
      return "环境变量名无效";
    case "authentication_conflict":
      return "与默认认证头冲突";
    case "extension_conflict":
      return "与内置扩展请求头冲突";
    case "reserved_header":
      return "包含保留传输头";
    case "ambiguous_headers":
      return "现有请求头定义存在歧义";
    case "too_many_headers":
      return "请求头数量超出上限";
    case "duplicate_id":
    case "duplicate_name":
      return "请求头定义重复";
    case "invalid_name":
      return "请求头名称格式无效";
    case "invalid_value":
      return "请求头值无效";
    case "invalid_input":
      return "请求头参数未通过校验";
    case "stale":
    case "preview_expired":
      return "请求头状态已变更或预览已失效";
    case "storage":
      return "无法读取现有请求头配置";
    case "unknown":
      return "请求头状态暂无法确认";
  }
}

export function describeHeaderProjection(
  headers: HeaderProjectionSummary | undefined,
  context: {
    readonly mode: "batch" | "clone";
    readonly targetLabel: string;
    readonly sourceLabel?: string;
  },
): HeaderProjectionNoticeView | null {
  if (!headers || !hasBlockingHeaderProjection(headers)) {
    return null;
  }

  const sourceLabel = context.sourceLabel
    ? `来源 ${context.sourceLabel}`
    : "来源配置";
  const targetLabel = `目标 ${context.targetLabel}`;
  const hasSource =
    headers.hasCustomHeaders ||
    headers.rows.some((row) => row.side === "source");
  const hasTarget =
    headers.hasManagedTargetHeaders ||
    headers.rows.some((row) => row.side === "target");
  const affectedScope =
    hasSource && hasTarget
      ? `需单独核对：${sourceLabel} 与 ${targetLabel}`
      : hasSource
        ? `需单独核对：${sourceLabel}`
        : `需单独核对：${targetLabel}`;

  const flowLabel = context.mode === "clone" ? "跨端克隆" : "批量模板";

  let title: string;
  let summary: string;
  let nextStep: string;

  switch (headers.blocker) {
    case "unsupported_client":
      title = `${context.targetLabel} 暂不支持自定义请求头，已禁止写入`;
      summary = `${sourceLabel}存在自定义请求头，${context.targetLabel} 暂不支持迁移该项；为防止自定义请求头被静默丢失，已禁止本次${flowLabel}写入。`;
      nextStep =
        "下一步：请取消勾选该目标应用后重新预览其他应用，或前往对应软件的单端模型设置页单独核对请求头配置。";
      break;
    case "external_conflict":
      title = `${context.targetLabel} 已有自定义或外部请求头，已禁止写入`;
      summary = `检测到${targetLabel}存在受管或外部手写自定义请求头，${flowLabel}不会静默覆盖或丢失原有请求头，已禁止本次写入。`;
      nextStep =
        "下一步：请取消勾选该目标应用后重新预览，或先前往该软件的单端模型设置页单独核对并整理请求头。";
      break;
    case "plaintext_confirmation_required":
      title = "自定义请求头需单端确认，已禁止直接写入";
      summary = `${affectedScope}涉及自定义请求头，需在单端请求头预览中逐项确认明文与安全范围，${flowLabel}不会静默迁移或丢弃，已禁止本次写入。`;
      nextStep =
        "下一步：请取消勾选该目标应用，改为前往 Codex 单端模型设置页单独核对并保存自定义请求头。";
      break;
    case "origin_confirmation_required":
      title = "服务地址变化需重新授权敏感请求头，已禁止写入";
      summary = `${targetLabel}服务地址与原授权地址不一致，未重新确认前不会静默迁移或丢失敏感请求头，已禁止本次写入。`;
      nextStep =
        "下一步：请取消勾选该目标应用，前往单端模型设置页核对目标地址并逐项重新授权敏感请求头。";
      break;
    case "cross_origin":
      title = "目标地址跨源，已禁止迁移自定义请求头";
      summary = `${targetLabel}与原请求头所属服务地址不同源，为防止凭据外发或请求头静默丢失已禁止本次写入。`;
      nextStep =
        "下一步：请取消勾选该目标应用，并在单端模型设置页单独核对地址与请求头配置。";
      break;
    case "downgrade_blocked":
      title = "检测到 HTTPS 降级风险，已禁止写入";
      summary = `${targetLabel}相对原地址发生协议降级，为防止请求头泄露或静默丢失已禁止本次写入。`;
      nextStep =
        "下一步：请改用 HTTPS 地址或取消勾选该目标应用，并在单端模型设置页单独核对请求头。";
      break;
    case "credential_locked":
      title = "请求头关联凭据已锁定，已禁止写入";
      summary = `${affectedScope}的自定义请求头凭据存储处于锁定状态，无法安全核对且不会静默跳过，已禁止本次写入。`;
      nextStep =
        "下一步：请先解锁系统凭据库或本地口令仓，在单端模型设置页重试凭据读取并单独核对后再操作。";
      break;
    case "credential_missing":
      title = "请求头关联凭据缺失，已禁止写入";
      summary = `${affectedScope}的自定义请求头缺少关联凭据，为防止配置不完整或静默丢失已禁止本次写入。`;
      nextStep =
        "下一步：请取消勾选该目标应用，前往单端模型设置页补齐或清理缺失凭据的请求头。";
      break;
    case "credential_denied":
      title = "无权访问请求头凭据，已禁止写入";
      summary = `未能获得读取自定义请求头关联凭据的权限，不会静默跳过或覆盖，已禁止本次写入。`;
      nextStep =
        "下一步：请检查系统凭据访问授权，前往单端模型设置页单独核对请求头配置。";
      break;
    case "credential_unavailable":
      title = "请求头凭据存储暂不可用，已禁止写入";
      summary = `当前无法访问自定义请求头所在的凭据存储，为避免静默丢失或覆盖已禁止本次写入。`;
      nextStep =
        "下一步：请稍后在单端模型设置页检查凭据存储状态并单独核对请求头。";
      break;
    case "environment_missing":
    case "invalid_environment":
      title = "请求头环境变量校验未通过，已禁止写入";
      summary = `${affectedScope}的自定义请求头所依赖的环境变量缺失或名称无效，不会静默忽略，已禁止本次写入。`;
      nextStep =
        "下一步：请先在本地环境补齐变量，或前往单端模型设置页修改该请求头配置。";
      break;
    case "authentication_conflict":
    case "extension_conflict":
    case "reserved_header":
    case "ambiguous_headers":
    case "too_many_headers":
    case "duplicate_id":
    case "duplicate_name":
    case "invalid_name":
    case "invalid_value":
    case "invalid_input":
    case "invalid_origin":
      title = `${headerCodeShortReason(headers.blocker)}，已禁止写入`;
      summary = `${affectedScope}的自定义请求头未通过安全校验，为避免冲突覆盖或静默丢失已禁止本次${flowLabel}写入。`;
      nextStep =
        "下一步：请取消勾选该目标应用，前往单端模型设置页单独核对并清理冲突或异常请求头。";
      break;
    case "stale":
    case "preview_expired":
      title = "请求头状态已变更或预览已失效，已禁止写入";
      summary = `检测到${affectedScope}的请求头配置状态已更新，当前预览不可用于写入。`;
      nextStep = "下一步：请重新生成预览并在单端模型设置页核对最新请求头状态。";
      break;
    case "storage":
      title = "无法读取现有请求头配置，已禁止写入";
      summary = `读取${affectedScope}的本地请求头状态失败，为防止原有请求头静默丢失或被覆盖已禁止本次写入。`;
      nextStep =
        "下一步：请检查配置文件与数据目录权限，再前往单端模型设置页单独核对。";
      break;
    case "unknown":
      title = "请求头状态暂无法确认，已禁止写入";
      summary = `当前无法确认${affectedScope}的自定义请求头安全写入范围，为防止静默丢失或覆盖已禁止本次写入。`;
      nextStep =
        "下一步：请取消勾选该目标应用，前往单端模型设置页单独核对请求头配置。";
      break;
    case undefined:
      title = "检测到自定义请求头，需单独核对并已禁止直接写入";
      summary = `${affectedScope}存在自定义请求头；为防止请求头被静默丢失或意外改动，${flowLabel}不会直接写入该目标。`;
      nextStep =
        "下一步：请取消勾选该目标应用后重新预览其他应用，或前往对应软件的单端模型设置页单独核对并保存请求头。";
      break;
  }

  const rows: HeaderProjectionRowView[] = headers.rows.map((row, index) => {
    const formattedName = formatHeaderProjectionRowName(row.name);
    return {
      key: `${row.side}-${row.name}-${row.kind}-${row.action}-${index}`,
      sideLabel: row.side === "source" ? sourceLabel : targetLabel,
      displayName: formattedName.text,
      redacted: formattedName.redacted,
      kindLabel: headerKindLabel(row.kind),
      sensitive: row.sensitive,
      actionLabel: headerActionLabel(row.action),
      ...(row.code !== undefined
        ? { reasonLabel: headerCodeShortReason(row.code) }
        : {}),
    };
  });

  return {
    title,
    affectedScope,
    summary,
    nextStep,
    rows,
  };
}

export interface BatchProviderPreviewRequest {
  targets: BatchSetupTargetSpec[];
}

export interface BatchProviderPreviewItem {
  target: BatchSetupTargetId;
  paths: string[];
  baseUrl: string;
  modelId: string;
  ready: boolean;
  warning?: string;
  headers?: HeaderProjectionSummary;
}

export interface BatchProviderPreviewResult {
  previewId?: string;
  items: BatchProviderPreviewItem[];
}

export interface BatchProviderApplyRequest {
  apiKey: string;
  targets: BatchSetupTargetSpec[];
}

export interface BatchTargetOutcome {
  target: BatchSetupTargetId;
  status: "applied" | "failed";
  message: string;
  paths: string[];
  receipt?: TargetReceipt;
}

export interface BatchProviderApplyResult {
  outcomes: BatchTargetOutcome[];
}

export const BATCH_SETUP_COMMAND_ERROR_CODES = [
  "invalid_request",
  "operation_conflict",
  "lock_unavailable",
  "worker_failed",
  "reconciliation_required",
  "unknown",
] as const;
export type BatchSetupCommandErrorCode =
  (typeof BATCH_SETUP_COMMAND_ERROR_CODES)[number];

export class BatchSetupCommandError extends Error {
  constructor(readonly code: BatchSetupCommandErrorCode) {
    super(`batch_setup:${code}`);
    this.name = "BatchSetupCommandError";
  }
}

export function classifyBatchSetupCommandError(
  cause: unknown,
): BatchSetupCommandErrorCode {
  if (cause instanceof BatchSetupCommandError) {
    return cause.code;
  }
  const raw =
    typeof cause === "string"
      ? cause.trim()
      : cause instanceof Error
        ? cause.message.trim()
        : "";
  switch (raw) {
    case "invalid_request":
    case "operation_conflict":
    case "lock_unavailable":
    case "worker_failed":
    case "reconciliation_required":
      return raw;
    default:
      return "unknown";
  }
}

export const SAVED_MODEL_PROBE_CATEGORIES = [
  "ok",
  "remote_unauthorized",
  "remote_forbidden",
  "invalid_key",
  "quota_exhausted",
  "endpoint_or_model_mismatch",
  "network_unreachable",
] as const;
export type SavedModelProbeCategory =
  (typeof SAVED_MODEL_PROBE_CATEGORIES)[number];

export interface SavedModelProbeRequest {
  target: BatchSetupTargetId;
  providerId?: string | null;
  modelId: string;
}

export const SAVED_MODEL_VERIFICATION_STAGES = [
  "configured_only",
  "endpoint_verified",
] as const;
export type SavedModelVerificationStage =
  (typeof SAVED_MODEL_VERIFICATION_STAGES)[number];

export interface SavedModelProbeResult {
  category: SavedModelProbeCategory;
  ok: boolean;
  latencyMs: number | null;
  httpStatus: number | null;
  message: string;
  verifiedAtMs: number | null;
  verificationStage: SavedModelVerificationStage;
}

export type ModelCredentialSource =
  | "api_key"
  | "oauth"
  | "env_or_command"
  | "none";

export interface TargetModelSnapshot {
  target: BatchSetupTargetId;
  configured: boolean;
  providerId: string | null;
  providerName: string | null;
  baseUrl: string | null;
  endpointHost: string | null;
  modelId: string | null;
  protocol: ApiProtocol | null;
  modelCount: number;
  credentialSource: ModelCredentialSource;
  canProbe: boolean;
  canCloneSource: boolean;
  canRotateKey: boolean;
  statusNote?: string;
}

export interface ModelHealthOverview {
  targets: TargetModelSnapshot[];
}

export interface CloneModelConfigRequest {
  sourceTarget: BatchSetupTargetId;
  destinationTargets: BatchSetupTargetId[];
  modelIdOverride?: string;
  baseUrlOverrides?: Partial<Record<BatchSetupTargetId, string>>;
}

export interface ApiKeyRotationPreviewRequest {
  targets: BatchSetupTargetId[];
}

export interface FetchModelsOptions {
  readonly useSession?: true;
  readonly requestHeaders?: Readonly<Record<string, string>>;
  readonly requestHeaderDraft?: HeaderDraft;
}

export interface CodexDraftProbeRequest {
  readonly useSession?: true;
  readonly baseUrl: string;
  readonly apiKey: string;
  readonly modelId: string;
  readonly protocol: Extract<ApiProtocol, "responses" | "chat">;
  readonly requestHeaderDraft: HeaderDraft;
}

export interface ApiKeyRotationApplyRequest {
  apiKey: string;
  targets: BatchSetupTargetId[];
}
