import type { FileWriteTarget } from "./file-writes";
import type { HeaderDraft } from "./provider-headers";
import type { TargetReceipt } from "./write-receipts";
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
