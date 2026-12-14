import { parseBackupOverview } from "../../../features/byok-backup";
import { isChangeSnapshotId } from "../../../features/change-snapshots";
import {
  BatchSetupCommandError,
  HEADER_PROJECTION_ACTIONS,
  HEADER_PROJECTION_CODES,
  HEADER_PROJECTION_KINDS,
  HEADER_PROJECTION_SIDES,
  MAX_HEADER_PROJECTION_ROWS_PER_SIDE,
  classifyBatchSetupCommandError,
  hasBlockingHeaderProjection,
  isSafeHeaderProjectionName,
  isValidBatchPreviewId,
  type CodexDraftProbeRequest,
  type FetchModelsOptions,
  type HeaderProjectionCode,
  type HeaderProjectionRow,
  type HeaderProjectionSummary,
  type OpenCodeSaveModelsResult,
  type ProviderMutationResult,
  type ProviderQuickSetupFailureCode,
  type ProviderSwitchResult,
  type WorkBuddySubscriptionSourceResult,
} from "../../../features/models";
import {
  assertHeaderDraft,
  hasHeaderControlChars,
  parseHeaderSummary,
} from "../../../features/provider-headers";
import {
  WriteReceiptCommandError,
  type WriteRequest,
} from "../../../features/write-receipts";
import { providerAggregationPorts } from "./providerAggregation";
import {
  parseClaudeQuickSetupApplyRequest,
  parseClaudeQuickSetupPreview,
  parseClaudeQuickSetupOutcome,
} from "../../../features/claude-quick-setup";
import {
  apiProtocolsForTarget,
  isApiProtocol,
  type ApiConnection,
} from "../../../../domain/configuration/providerApi";
import { invoke } from "@tauri-apps/api/core";
import {
  parseFileDisplayPath,
  parseFileWriteTarget as parseModelWriteTarget,
} from "../../../features/file-writes";
import { createOmpModelsPort } from "./ompModels";
import { parseProviderLiveSummary } from "./providerLiveSummary";

import type { FeaturePorts } from "../../../features/ports";
import {
  BATCH_SETUP_TARGET_IDS,
  SAVED_MODEL_PROBE_CATEGORIES,
  SAVED_MODEL_VERIFICATION_STAGES,
  type ApiKeyRotationApplyRequest,
  type ApiKeyRotationPreviewRequest,
  type BatchProviderApplyRequest,
  type BatchProviderApplyResult,
  type BatchProviderPreviewRequest,
  type BatchProviderPreviewResult,
  type CloneModelConfigRequest,
  type CustomGatewayTemplate,
  type FetchedModelList,
  type FetchedModelRef,
  type ModelCredentialSource,
  type ModelHealthOverview,
  type ModelProbeRequest,
  type ModelProbeResult,
  type ModelProbeSnapshot,
  type OpenCodeFetchModelsRequest,
  type OpenCodeModelSnapshot,
  type OpenCodeSaveModelsRequest,
  type ProviderAppId,
  type ProviderQuickSetupRequest,
  type ProviderSummaryQueryData,
  type ReachabilityResult,
  type SaveCustomGatewayTemplateRequest,
  type SavedModelProbeRequest,
  type SavedModelProbeResult,
  type TargetModelSnapshot,
} from "../../../features/types";
import {
  hasExactKeys,
  hasRequiredAndOptionalKeys,
  isOneOf,
  isRecord,
  isStringArray,
} from "./validation";
import {
  assertBatchWriteRequest,
  assertUnversionedWriteRequest,
  assertWriteRequest,
  parseRejectionReceipt,
  parseTargetReceipt,
} from "./writeReceipts";

function parseSubscriptionSource(
  value: unknown,
): WorkBuddySubscriptionSourceResult {
  const fail = () => new Error("WorkBuddy subscription source is unavailable");
  if (
    !isRecord(value) ||
    !hasExactKeys(value, ["revision", "bindingVersion", "source"]) ||
    !(
      value.bindingVersion === null ||
      (typeof value.bindingVersion === "number" &&
        Number.isSafeInteger(value.bindingVersion) &&
        value.bindingVersion > 0)
    ) ||
    !(
      value.revision === null ||
      (typeof value.revision === "string" && value.revision.length > 0)
    )
  )
    throw fail();
  if (value.source === null)
    return {
      revision: value.revision,
      bindingVersion: value.bindingVersion,
      source: null,
    };
  const source = value.source;
  if (
    !isRecord(source) ||
    !hasExactKeys(source, [
      "accountId",
      "provider",
      "modelId",
      "bindingVersion",
      "localBaseUrl",
    ]) ||
    typeof source.accountId !== "string" ||
    !/^ma1:[0-9a-f]{32}$/u.test(source.accountId) ||
    !isOneOf(source.provider, ["openai", "xai"] as const) ||
    typeof source.modelId !== "string" ||
    !/^[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}$/u.test(source.modelId) ||
    typeof source.bindingVersion !== "number" ||
    !Number.isSafeInteger(source.bindingVersion) ||
    source.bindingVersion < 1 ||
    source.bindingVersion !== value.bindingVersion ||
    typeof source.localBaseUrl !== "string" ||
    value.revision === null
  )
    throw fail();
  let url: URL;
  try {
    url = new URL(source.localBaseUrl);
  } catch {
    throw fail();
  }
  if (
    url.protocol !== "http:" ||
    !(
      url.hostname === "[::1]" ||
      /^127\.\d{1,3}\.\d{1,3}\.\d{1,3}$/u.test(url.hostname)
    ) ||
    url.port === "0" ||
    url.username ||
    url.password ||
    url.search ||
    url.hash ||
    url.pathname !== "/workbuddy/v1"
  )
    throw fail();
  return {
    revision: value.revision,
    bindingVersion: value.bindingVersion,
    source: {
      accountId: source.accountId,
      provider: source.provider,
      modelId: source.modelId,
      bindingVersion: source.bindingVersion,
      localBaseUrl: source.localBaseUrl,
    },
  };
}

function assertOpenCodeFetchRequest(
  request: OpenCodeFetchModelsRequest,
): OpenCodeFetchModelsRequest {
  if (
    !isRecord(request) ||
    !hasRequiredAndOptionalKeys(
      request,
      ["baseUrl", "apiKey", "allowNoApiKey"],
      ["providerId", "expectedRevision"],
    ) ||
    (request.providerId !== undefined &&
      request.providerId !== null &&
      (typeof request.providerId !== "string" ||
        request.providerId.trim().length === 0)) ||
    (request.expectedRevision !== undefined &&
      request.expectedRevision !== null &&
      typeof request.expectedRevision !== "string") ||
    typeof request.baseUrl !== "string" ||
    typeof request.apiKey !== "string" ||
    typeof request.allowNoApiKey !== "boolean"
  )
    throw new Error("OpenCode model request is invalid");
  return { ...request };
}

function assertOpenCodeSaveRequest(
  request: OpenCodeSaveModelsRequest,
): OpenCodeSaveModelsRequest {
  if (
    !isRecord(request) ||
    !hasRequiredAndOptionalKeys(
      request,
      [
        "providerId",
        "providerName",
        "baseUrl",
        "apiKey",
        "selectedModelIds",
        "expectedRevision",
      ],
      ["removedModelIds", "overwriteToken"],
    ) ||
    (request.providerId !== null &&
      (typeof request.providerId !== "string" ||
        request.providerId.trim().length === 0)) ||
    typeof request.providerName !== "string" ||
    typeof request.baseUrl !== "string" ||
    typeof request.apiKey !== "string" ||
    !isStringArray(request.selectedModelIds) ||
    (request.removedModelIds !== undefined &&
      !isStringArray(request.removedModelIds)) ||
    (request.expectedRevision !== null &&
      typeof request.expectedRevision !== "string") ||
    (request.overwriteToken !== undefined &&
      typeof request.overwriteToken !== "string")
  )
    throw new Error("OpenCode model request is invalid");
  return { ...request };
}

function parseFetchedModelRef(value: unknown): FetchedModelRef {
  if (
    !isRecord(value) ||
    !hasRequiredAndOptionalKeys(value, ["id"], ["ownedBy"]) ||
    typeof value.id !== "string" ||
    value.id.trim().length === 0 ||
    (value.ownedBy !== undefined &&
      value.ownedBy !== null &&
      typeof value.ownedBy !== "string")
  )
    throw new Error("Model list is unavailable");
  return {
    id: value.id,
    ...(value.ownedBy === undefined
      ? {}
      : { ownedBy: value.ownedBy as string | null }),
  };
}

function parseFetchedModelRefs(value: unknown): FetchedModelRef[] {
  if (!Array.isArray(value)) throw new Error("Model list is unavailable");
  return value.map(parseFetchedModelRef);
}

function parseFetchedModelList(value: unknown): FetchedModelList {
  if (
    !isRecord(value) ||
    !hasExactKeys(value, ["models", "truncated"]) ||
    !Array.isArray(value.models) ||
    typeof value.truncated !== "boolean"
  )
    throw new Error("Model list is unavailable");
  return {
    models: value.models.map(parseFetchedModelRef),
    truncated: value.truncated,
  };
}

function parseReachabilityResult(value: unknown): ReachabilityResult {
  if (
    !isRecord(value) ||
    !hasRequiredAndOptionalKeys(
      value,
      ["status", "success", "message"],
      [
        "responseTimeMs",
        "httpStatus",
        "modelUsed",
        "testedAt",
        "retryCount",
        "errorCategory",
      ],
    ) ||
    !isOneOf(value.status, ["operational", "degraded", "failed"]) ||
    typeof value.success !== "boolean" ||
    typeof value.message !== "string" ||
    (value.responseTimeMs !== undefined &&
      value.responseTimeMs !== null &&
      (typeof value.responseTimeMs !== "number" ||
        !Number.isFinite(value.responseTimeMs))) ||
    (value.httpStatus !== undefined &&
      value.httpStatus !== null &&
      (typeof value.httpStatus !== "number" ||
        !Number.isInteger(value.httpStatus)))
  )
    throw new Error("Reachability result is unavailable");
  return {
    success: value.success,
    status: value.status,
    message: value.message,
    responseTimeMs:
      typeof value.responseTimeMs === "number" ? value.responseTimeMs : null,
    httpStatus: typeof value.httpStatus === "number" ? value.httpStatus : null,
  };
}

function isModelProbeRequestId(value: unknown): value is string {
  return (
    typeof value === "string" &&
    /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/u.test(
      value,
    )
  );
}

function hasValidProbeCounts(value: Record<string, unknown>): boolean {
  return (
    typeof value.requestCount === "number" &&
    Number.isInteger(value.requestCount) &&
    value.requestCount >= 0 &&
    value.requestCount <= 2 &&
    typeof value.retryCount === "number" &&
    Number.isInteger(value.retryCount) &&
    value.retryCount === Math.max(0, value.requestCount - 1)
  );
}

function parseModelProbeSnapshot(
  value: unknown,
  requestId: string,
): ModelProbeSnapshot {
  if (
    !isRecord(value) ||
    !hasExactKeys(value, [
      "requestId",
      "phase",
      "requestCount",
      "retryCount",
    ]) ||
    value.requestId !== requestId ||
    !isModelProbeRequestId(value.requestId) ||
    !isOneOf(value.phase, [
      "running",
      "retrying",
      "cancelling",
      "completed",
      "cancelled",
    ]) ||
    !hasValidProbeCounts(value) ||
    (value.phase === "retrying" && value.requestCount !== 2) ||
    (value.phase === "running" && value.requestCount === 2)
  ) {
    throw new Error("Model probe state is unavailable");
  }
  return {
    requestId: value.requestId,
    phase: value.phase,
    requestCount: value.requestCount as number,
    retryCount: value.retryCount as number,
  };
}

async function invokeModelProbeStatus(
  requestId: string,
): Promise<ModelProbeSnapshot> {
  if (!isModelProbeRequestId(requestId))
    throw new Error("Model probe request is invalid");
  return parseModelProbeSnapshot(
    await invoke<unknown>("stream_check_model_status", { requestId }),
    requestId,
  );
}

async function invokeCancelModelProbe(
  requestId: string,
): Promise<ModelProbeSnapshot> {
  if (!isModelProbeRequestId(requestId))
    throw new Error("Model probe request is invalid");
  return parseModelProbeSnapshot(
    await invoke<unknown>("stream_check_model_cancel", { requestId }),
    requestId,
  );
}

function parseModelProbeResult(
  value: unknown,
  requestId: string,
): ModelProbeResult {
  if (
    !isRecord(value) ||
    !hasRequiredAndOptionalKeys(
      value,
      [
        "status",
        "success",
        "message",
        "modelUsed",
        "requestId",
        "terminal",
        "requestCount",
        "retryCount",
        "inputMode",
      ],
      ["responseTimeMs", "httpStatus", "testedAt", "errorCategory"],
    ) ||
    !isOneOf(value.status, ["operational", "degraded", "failed"]) ||
    typeof value.success !== "boolean" ||
    typeof value.message !== "string" ||
    typeof value.modelUsed !== "string" ||
    value.requestId !== requestId ||
    !isModelProbeRequestId(value.requestId) ||
    !isOneOf(value.terminal, ["completed", "cancelled"]) ||
    value.inputMode !== "compatibility" ||
    !hasValidProbeCounts(value) ||
    (value.success &&
      (value.requestCount === 0 ||
        value.terminal !== "completed" ||
        value.status === "failed")) ||
    (value.terminal === "cancelled" &&
      (value.success || value.status !== "failed")) ||
    (value.responseTimeMs !== undefined &&
      value.responseTimeMs !== null &&
      (typeof value.responseTimeMs !== "number" ||
        !Number.isFinite(value.responseTimeMs))) ||
    (value.httpStatus !== undefined &&
      value.httpStatus !== null &&
      (typeof value.httpStatus !== "number" ||
        !Number.isInteger(value.httpStatus))) ||
    (value.errorCategory !== undefined &&
      value.errorCategory !== null &&
      typeof value.errorCategory !== "string")
  )
    throw new Error("Model probe result is unavailable");
  return {
    requestId: value.requestId,
    terminal: value.terminal,
    requestCount: value.requestCount as number,
    retryCount: value.retryCount as number,
    inputMode: "compatibility",
    success: value.success,
    status: value.status,
    message: value.message,
    responseTimeMs:
      typeof value.responseTimeMs === "number" ? value.responseTimeMs : null,
    httpStatus: typeof value.httpStatus === "number" ? value.httpStatus : null,
    modelUsed: value.modelUsed,
    errorCategory:
      typeof value.errorCategory === "string" ? value.errorCategory : null,
  };
}

function assertModelProbeRequest(
  request: ModelProbeRequest,
): ModelProbeRequest {
  if (
    !isRecord(request) ||
    !hasRequiredAndOptionalKeys(
      request,
      ["requestId", "app", "baseUrl", "apiKey", "modelId"],
      ["codexImageExtension", "protocol"],
    ) ||
    !isModelProbeRequestId(request.requestId) ||
    !isOneOf(request.app, [
      "claude",
      "codex",
      "grokbuild",
      "workbuddy",
      "opencode",
    ]) ||
    typeof request.baseUrl !== "string" ||
    typeof request.apiKey !== "string" ||
    typeof request.modelId !== "string" ||
    request.modelId.trim().length === 0 ||
    (request.protocol !== undefined &&
      (!isApiProtocol(request.protocol) ||
        (request.app === "workbuddy" || request.app === "opencode"
          ? request.protocol !== "chat"
          : !apiProtocolsForTarget(request.app).includes(request.protocol)))) ||
    (request.codexImageExtension !== undefined &&
      typeof request.codexImageExtension !== "boolean")
  )
    throw new Error("Model probe request is invalid");
  return request;
}

async function invokeReachability(
  baseUrl: string,
): Promise<ReachabilityResult> {
  return parseReachabilityResult(
    await invoke<unknown>("stream_check_url", { baseUrl }),
  );
}

async function invokeModelProbe(
  request: ModelProbeRequest,
): Promise<ModelProbeResult> {
  const payload = assertModelProbeRequest(request);
  return parseModelProbeResult(
    await invoke<unknown>("stream_check_model", {
      requestId: payload.requestId,
      app: payload.app,
      baseUrl: payload.baseUrl,
      apiKey: payload.apiKey,
      modelId: payload.modelId,
      codexImageExtension: payload.codexImageExtension,
      ...(payload.protocol !== undefined ? { protocol: payload.protocol } : {}),
    }),
    payload.requestId,
  );
}

function parseOpenCodeModelSnapshot(value: unknown): OpenCodeModelSnapshot {
  if (
    !isRecord(value) ||
    !hasRequiredAndOptionalKeys(
      value,
      ["providers", "revision", "path", "backupPath", "exists"],
      ["selectedModel", "canEditProviders"],
    ) ||
    (value.canEditProviders !== undefined &&
      typeof value.canEditProviders !== "boolean") ||
    !Array.isArray(value.providers) ||
    (value.revision !== null && typeof value.revision !== "string") ||
    typeof value.path !== "string" ||
    typeof value.backupPath !== "string" ||
    typeof value.exists !== "boolean"
  )
    throw new Error("OpenCode model snapshot is unavailable");
  const providers = value.providers.map((provider) => {
    if (
      !isRecord(provider) ||
      !hasExactKeys(provider, ["id", "name", "modelIds", "editable"]) ||
      typeof provider.id !== "string" ||
      typeof provider.name !== "string" ||
      typeof provider.editable !== "boolean" ||
      !isStringArray(provider.modelIds)
    )
      throw new Error("OpenCode model snapshot is unavailable");
    return {
      id: provider.id,
      name: provider.name,
      modelIds: provider.modelIds,
      editable: provider.editable,
    };
  });
  if (
    value.selectedModel !== undefined &&
    value.selectedModel !== null &&
    !providers.some((provider) =>
      provider.modelIds.some(
        (model) => value.selectedModel === `${provider.id}/${model}`,
      ),
    )
  )
    throw new Error("OpenCode selected model is unavailable");
  return {
    providers,
    ...(value.canEditProviders === undefined
      ? {}
      : { canEditProviders: value.canEditProviders }),
    ...(value.selectedModel === undefined
      ? {}
      : { selectedModel: value.selectedModel as string | null }),
    revision: value.revision,
    path: value.path,
    backupPath: value.backupPath,
    exists: value.exists,
  };
}

function assertOpenCodeWriteRequest(
  request: OpenCodeSaveModelsRequest,
  write: WriteRequest,
): WriteRequest {
  const checked = assertWriteRequest(write, "opencode");
  const expectedRevision = request.expectedRevision ?? "missing";
  const expectedPreviewId = request.overwriteToken ?? checked.operationId;
  if (
    checked.expectedRevision !== expectedRevision ||
    checked.previewId !== expectedPreviewId
  ) {
    throw new Error("OpenCode model request is invalid");
  }
  return checked;
}

function parseRevisionedSaveResult(
  value: unknown,
  expectedTargetId?: string,
): OpenCodeSaveModelsResult {
  if (!isRecord(value) || typeof value.state !== "string")
    throw new Error("Model save result is unavailable");
  if (value.state === "saved") {
    if (
      !hasRequiredAndOptionalKeys(
        value,
        ["state", "revision", "modelCount", "createdEntries", "updatedEntries"],
        ["snapshotId", "receipt"],
      ) ||
      (value.snapshotId != null && !isChangeSnapshotId(value.snapshotId)) ||
      typeof value.revision !== "string" ||
      typeof value.modelCount !== "number" ||
      typeof value.createdEntries !== "number" ||
      typeof value.updatedEntries !== "number"
    )
      throw new Error("Model save result is unavailable");
    let receipt: ReturnType<typeof parseTargetReceipt> | undefined;
    if (value.receipt !== undefined) {
      receipt = parseTargetReceipt(value.receipt, expectedTargetId);
      if (receipt.outcome !== "confirmed") {
        throw new WriteReceiptCommandError({
          name: "OpenCodeModelsCommandError",
          message: "Model save result is unavailable",
          receipt,
        });
      }
      if (
        typeof value.snapshotId === "string" &&
        receipt.snapshotId !== undefined &&
        receipt.snapshotId !== value.snapshotId
      ) {
        throw new Error("Model save result is unavailable");
      }
    }
    return {
      state: "saved",
      ...(value.snapshotId !== undefined
        ? { snapshotId: value.snapshotId }
        : {}),
      ...(receipt !== undefined ? { receipt } : {}),
      revision: value.revision,
      modelCount: value.modelCount,
      createdEntries: value.createdEntries,
      updatedEntries: value.updatedEntries,
    };
  }
  if (value.state === "overwrite_confirmation_required") {
    if (
      !hasExactKeys(value, ["state", "token", "existingIds"]) ||
      typeof value.token !== "string" ||
      !isStringArray(value.existingIds)
    )
      throw new Error("Model save result is unavailable");
    return {
      state: "overwrite_confirmation_required",
      token: value.token,
      existingIds: value.existingIds,
    };
  }
  if (value.state === "concurrent_modification") {
    if (!hasExactKeys(value, ["state"]))
      throw new Error("Model save result is unavailable");
    return { state: "concurrent_modification" };
  }
  throw new Error("Model save result is unavailable");
}

function normalizeOpenCodeSaveError(error: unknown): Error {
  if (error instanceof WriteReceiptCommandError) return error;
  const code =
    isRecord(error) &&
    typeof error.code === "string" &&
    /^[A-Z0-9_]{1,80}$/u.test(error.code)
      ? error.code
      : undefined;
  const parsed = parseRejectionReceipt(error, "opencode");
  if (parsed.status === "valid") {
    return new WriteReceiptCommandError({
      name: "OpenCodeModelsCommandError",
      message: code ?? "opencode_save_failed",
      code,
      receipt: parsed.receipt,
    });
  }
  if (parsed.status === "invalid") {
    return new WriteReceiptCommandError({
      name: "OpenCodeModelsCommandError",
      message: "opencode_save_unknown",
    });
  }
  return new WriteReceiptCommandError({
    name: "OpenCodeModelsCommandError",
    message: code ?? "opencode_save_unknown",
    code,
  });
}

const PROVIDER_QUICK_SETUP_FAILURE_CODES: readonly ProviderQuickSetupFailureCode[] =
  ["APPLY_FAILED_ROLLED_BACK", "ROLLBACK_PARTIAL_STATE_UNKNOWN"];

function parseProviderQuickSetupResult(
  raw: unknown,
  app: Exclude<ProviderAppId, "claude">,
): ProviderMutationResult<ProviderSwitchResult> {
  if (!isRecord(raw)) {
    throw new WriteReceiptCommandError({
      name: "ProviderQuickSetupPortError",
      message: "ROLLBACK_PARTIAL_STATE_UNKNOWN",
      code: "ROLLBACK_PARTIAL_STATE_UNKNOWN",
    });
  }
  if (
    Object.prototype.hasOwnProperty.call(raw, "receipt") &&
    raw.receipt !== undefined
  ) {
    let receipt: ReturnType<typeof parseTargetReceipt>;
    try {
      receipt = parseTargetReceipt(raw.receipt, app);
    } catch {
      throw new WriteReceiptCommandError({
        name: "ProviderQuickSetupPortError",
        message: "ROLLBACK_PARTIAL_STATE_UNKNOWN",
        code: "ROLLBACK_PARTIAL_STATE_UNKNOWN",
      });
    }
    if (receipt.outcome !== "confirmed") {
      throw new WriteReceiptCommandError({
        name: "ProviderQuickSetupPortError",
        message: "ROLLBACK_PARTIAL_STATE_UNKNOWN",
        code: "ROLLBACK_PARTIAL_STATE_UNKNOWN",
        receipt,
      });
    }
    return {
      ...(raw as unknown as ProviderMutationResult<ProviderSwitchResult>),
      receipt,
    };
  }
  return raw as unknown as ProviderMutationResult<ProviderSwitchResult>;
}

function normalizeProviderQuickSetupError(
  error: unknown,
  app: Exclude<ProviderAppId, "claude">,
): Error {
  if (error instanceof WriteReceiptCommandError) return error;
  const code =
    isRecord(error) && isOneOf(error.code, PROVIDER_QUICK_SETUP_FAILURE_CODES)
      ? error.code
      : undefined;
  const parsed = parseRejectionReceipt(error, [app, "provider"]);
  if (parsed.status === "valid") {
    return new WriteReceiptCommandError({
      name: "ProviderQuickSetupPortError",
      message: code ?? "provider_quick_setup_failed",
      code,
      receipt: parsed.receipt,
    });
  }
  if (parsed.status === "invalid") {
    return new WriteReceiptCommandError({
      name: "ProviderQuickSetupPortError",
      message: "ROLLBACK_PARTIAL_STATE_UNKNOWN",
      code: "ROLLBACK_PARTIAL_STATE_UNKNOWN",
    });
  }
  return new WriteReceiptCommandError({
    name: "ProviderQuickSetupPortError",
    message: code ?? "ROLLBACK_PARTIAL_STATE_UNKNOWN",
    code,
  });
}

function parsePublicConnection(value: unknown): ApiConnection {
  if (
    !isRecord(value) ||
    !hasExactKeys(value, ["baseUrl", "modelId", "protocol"]) ||
    typeof value.baseUrl !== "string" ||
    typeof value.modelId !== "string" ||
    !value.modelId.trim() ||
    value.modelId.length > 256 ||
    !isApiProtocol(value.protocol)
  ) {
    throw new Error("Provider public summary is unavailable");
  }
  try {
    const url = new URL(value.baseUrl);
    if (
      !["http:", "https:"].includes(url.protocol) ||
      !url.hostname ||
      url.username ||
      url.password ||
      url.search ||
      url.hash ||
      value.baseUrl.length > 2048
    )
      throw new Error();
  } catch {
    throw new Error("Provider public summary is unavailable");
  }
  return {
    baseUrl: value.baseUrl,
    modelId: value.modelId,
    protocol: value.protocol,
  };
}

function parseProviderSummary(
  value: unknown,
  app: ProviderAppId,
): ProviderSummaryQueryData {
  if (
    !isRecord(value) ||
    !hasRequiredAndOptionalKeys(
      value,
      ["providers", "currentId", "writeTargets"],
      ["live", "recoveryRevision", "recoveryPaths"],
    )
  )
    throw new Error("Provider public summary is unavailable");
  if (
    !isRecord(value.providers) ||
    typeof value.currentId !== "string" ||
    !Array.isArray(value.writeTargets)
  )
    throw new Error("Provider public summary is unavailable");

  const recoveryRevision = value.recoveryRevision;
  if (
    recoveryRevision !== undefined &&
    (typeof recoveryRevision !== "string" ||
      !/^[a-f0-9]{64}$/.test(recoveryRevision))
  )
    throw new Error("Provider public summary is unavailable");
  const paths = value.recoveryPaths;
  const limit = app === "codex" ? 3 : app === "claude" ? 2 : 1;
  if (
    paths !== undefined &&
    (!recoveryRevision ||
      !Array.isArray(paths) ||
      !paths.length ||
      paths.length > limit ||
      new Set(paths).size !== paths.length)
  )
    throw new Error("Provider public summary is unavailable");
  const recoveryPaths = paths?.map(parseFileDisplayPath);
  const live = parseProviderLiveSummary(value.live, app);
  const providers: ProviderSummaryQueryData["providers"] = {};
  for (const [key, candidate] of Object.entries(value.providers)) {
    if (
      !isRecord(candidate) ||
      !hasRequiredAndOptionalKeys(
        candidate,
        ["id", "name", "writeTargets"],
        ["modelId", "connection"],
      ) ||
      !Array.isArray(candidate.writeTargets) ||
      typeof candidate.id !== "string" ||
      typeof candidate.name !== "string" ||
      (candidate.modelId !== undefined &&
        typeof candidate.modelId !== "string") ||
      candidate.id !== key
    )
      throw new Error("Provider public summary is unavailable");
    providers[key] = {
      id: candidate.id,
      name: candidate.name,
      writeTargets: candidate.writeTargets.map(parseModelWriteTarget),
      ...(candidate.connection !== undefined
        ? { connection: parsePublicConnection(candidate.connection) }
        : {}),
      ...(typeof candidate.modelId === "string" && candidate.modelId
        ? { modelId: candidate.modelId }
        : {}),
    };
  }
  if (value.currentId !== "" && !(value.currentId in providers))
    throw new Error("Provider public summary is unavailable");
  return {
    providers,
    currentId: value.currentId,
    writeTargets: value.writeTargets.map(parseModelWriteTarget),
    live,
    ...(recoveryRevision && live.state !== "unreadable"
      ? { recoveryRevision, ...(recoveryPaths ? { recoveryPaths } : {}) }
      : {}),
  };
}

function isValidCodexFeatures(value: unknown): boolean {
  if (!isRecord(value)) return false;
  return (
    Object.keys(value).every((key) =>
      ["imageExtension", "websockets"].includes(key),
    ) && Object.values(value).every((item) => typeof item === "boolean")
  );
}

function assertQuickSetupRequest(
  request: ProviderQuickSetupRequest,
  app: "claude" | "codex" | "grokbuild",
): ProviderQuickSetupRequest {
  if (
    !isRecord(request) ||
    !hasRequiredAndOptionalKeys(
      request,
      ["name", "baseUrl", "apiKey", "modelId"],
      ["codexFeatures", "protocol"],
    ) ||
    !["name", "baseUrl", "apiKey", "modelId"].every(
      (key) => typeof request[key] === "string",
    ) ||
    (request.protocol !== undefined &&
      (!isApiProtocol(request.protocol) ||
        !apiProtocolsForTarget(app).includes(request.protocol))) ||
    (request.codexFeatures !== undefined &&
      !isValidCodexFeatures(request.codexFeatures))
  )
    throw new Error("Provider quick setup request is invalid");
  return request;
}

function assertBatchSetupTargetSpec(spec: unknown) {
  if (
    !isRecord(spec) ||
    !hasRequiredAndOptionalKeys(
      spec,
      ["target", "providerId", "providerName", "baseUrl", "modelId"],
      ["extraModelIds", "protocol"],
    ) ||
    !isOneOf(spec.target, BATCH_SETUP_TARGET_IDS) ||
    typeof spec.providerId !== "string" ||
    typeof spec.providerName !== "string" ||
    typeof spec.baseUrl !== "string" ||
    typeof spec.modelId !== "string" ||
    (spec.extraModelIds !== undefined && !isStringArray(spec.extraModelIds)) ||
    (spec.protocol !== undefined && !isApiProtocol(spec.protocol))
  ) {
    throw new Error("Batch provider setup request is invalid");
  }
}

function assertBatchPreviewRequest(
  request: BatchProviderPreviewRequest,
): BatchProviderPreviewRequest {
  if (
    !isRecord(request) ||
    !hasExactKeys(request, ["targets"]) ||
    !Array.isArray(request.targets) ||
    request.targets.length === 0
  ) {
    throw new Error("Batch provider setup request is invalid");
  }
  request.targets.forEach(assertBatchSetupTargetSpec);
  return request;
}

function assertBatchApplyRequest(
  request: BatchProviderApplyRequest,
): BatchProviderApplyRequest {
  if (
    !isRecord(request) ||
    !hasExactKeys(request, ["apiKey", "targets"]) ||
    typeof request.apiKey !== "string" ||
    !Array.isArray(request.targets) ||
    request.targets.length === 0
  ) {
    throw new Error("Batch provider setup request is invalid");
  }
  request.targets.forEach(assertBatchSetupTargetSpec);
  return request;
}

const MODEL_CREDENTIAL_SOURCES = [
  "api_key",
  "oauth",
  "env_or_command",
  "none",
] as const;

function parseTargetModelSnapshot(value: unknown): TargetModelSnapshot {
  if (
    !isRecord(value) ||
    !hasRequiredAndOptionalKeys(
      value,
      [
        "target",
        "configured",
        "providerId",
        "providerName",
        "baseUrl",
        "endpointHost",
        "modelId",
        "protocol",
        "modelCount",
        "credentialSource",
        "canProbe",
        "canCloneSource",
        "canRotateKey",
      ],
      ["statusNote"],
    ) ||
    !isOneOf(value.target, BATCH_SETUP_TARGET_IDS) ||
    typeof value.configured !== "boolean" ||
    (value.providerId !== null && typeof value.providerId !== "string") ||
    (value.providerName !== null && typeof value.providerName !== "string") ||
    (value.baseUrl !== null && typeof value.baseUrl !== "string") ||
    (value.endpointHost !== null && typeof value.endpointHost !== "string") ||
    (value.modelId !== null && typeof value.modelId !== "string") ||
    (value.protocol !== null && !isApiProtocol(value.protocol)) ||
    typeof value.modelCount !== "number" ||
    !isOneOf(value.credentialSource, MODEL_CREDENTIAL_SOURCES) ||
    typeof value.canProbe !== "boolean" ||
    typeof value.canCloneSource !== "boolean" ||
    typeof value.canRotateKey !== "boolean" ||
    (value.statusNote !== undefined && typeof value.statusNote !== "string")
  ) {
    throw new Error("Model health overview is unavailable");
  }
  return {
    target: value.target,
    configured: value.configured,
    providerId: value.providerId,
    providerName: value.providerName,
    baseUrl: value.baseUrl,
    endpointHost: value.endpointHost,
    modelId: value.modelId,
    protocol: value.protocol,
    modelCount: value.modelCount,
    credentialSource: value.credentialSource as ModelCredentialSource,
    canProbe: value.canProbe,
    canCloneSource: value.canCloneSource,
    canRotateKey: value.canRotateKey,
    ...(typeof value.statusNote === "string"
      ? { statusNote: value.statusNote }
      : {}),
  };
}

function parseModelHealthOverview(value: unknown): ModelHealthOverview {
  if (
    !isRecord(value) ||
    !hasExactKeys(value, ["targets"]) ||
    !Array.isArray(value.targets)
  ) {
    throw new Error("Model health overview is unavailable");
  }
  return { targets: value.targets.map(parseTargetModelSnapshot) };
}

function parseCustomGatewayTemplate(value: unknown): CustomGatewayTemplate {
  if (
    !isRecord(value) ||
    !hasRequiredAndOptionalKeys(
      value,
      [
        "id",
        "name",
        "summary",
        "baseUrl",
        "defaultModelId",
        "codexProtocol",
        "updatedAt",
      ],
      ["anthropicBaseUrl", "apiKeyUrl"],
    ) ||
    typeof value.id !== "string" ||
    typeof value.name !== "string" ||
    typeof value.summary !== "string" ||
    typeof value.baseUrl !== "string" ||
    typeof value.defaultModelId !== "string" ||
    !isApiProtocol(value.codexProtocol) ||
    typeof value.updatedAt !== "number" ||
    (value.anthropicBaseUrl !== undefined &&
      value.anthropicBaseUrl !== null &&
      typeof value.anthropicBaseUrl !== "string") ||
    (value.apiKeyUrl !== undefined &&
      value.apiKeyUrl !== null &&
      typeof value.apiKeyUrl !== "string")
  ) {
    throw new Error("Custom gateway template is unavailable");
  }
  return {
    id: value.id,
    name: value.name,
    summary: value.summary,
    baseUrl: value.baseUrl,
    defaultModelId: value.defaultModelId,
    codexProtocol: value.codexProtocol,
    updatedAt: value.updatedAt,
    ...(typeof value.anthropicBaseUrl === "string"
      ? { anthropicBaseUrl: value.anthropicBaseUrl }
      : {}),
    ...(typeof value.apiKeyUrl === "string"
      ? { apiKeyUrl: value.apiKeyUrl }
      : {}),
  };
}

function parseCustomGatewayTemplates(value: unknown): CustomGatewayTemplate[] {
  if (!Array.isArray(value)) {
    throw new Error("Custom gateway templates are unavailable");
  }
  return value.map(parseCustomGatewayTemplate);
}

function assertCloneModelConfigRequest(
  request: CloneModelConfigRequest,
): CloneModelConfigRequest {
  if (
    !isRecord(request) ||
    !hasRequiredAndOptionalKeys(
      request,
      ["sourceTarget", "destinationTargets"],
      ["modelIdOverride", "baseUrlOverrides"],
    ) ||
    !isOneOf(request.sourceTarget, BATCH_SETUP_TARGET_IDS) ||
    !Array.isArray(request.destinationTargets) ||
    request.destinationTargets.length === 0 ||
    !request.destinationTargets.every((target) =>
      isOneOf(target, BATCH_SETUP_TARGET_IDS),
    ) ||
    (request.modelIdOverride !== undefined &&
      typeof request.modelIdOverride !== "string")
  ) {
    throw new Error("Clone model config request is invalid");
  }
  if (request.baseUrlOverrides !== undefined) {
    if (!isRecord(request.baseUrlOverrides)) {
      throw new Error("Clone model config request is invalid");
    }
    for (const [key, override] of Object.entries(request.baseUrlOverrides)) {
      if (
        !isOneOf(key, BATCH_SETUP_TARGET_IDS) ||
        (override !== undefined && typeof override !== "string")
      ) {
        throw new Error("Clone model config request is invalid");
      }
    }
  }
  return request;
}

function assertClonePreviewId(previewId: unknown): string {
  if (!isValidBatchPreviewId(previewId)) {
    throw new Error("Clone model config request is invalid");
  }
  return previewId;
}

function parseHeaderProjectionSummary(value: unknown): HeaderProjectionSummary {
  const fail = () => new Error("Batch provider preview result is unavailable");
  if (
    !isRecord(value) ||
    !hasRequiredAndOptionalKeys(
      value,
      ["hasCustomHeaders", "hasManagedTargetHeaders", "rows"],
      ["blocker"],
    ) ||
    typeof value.hasCustomHeaders !== "boolean" ||
    typeof value.hasManagedTargetHeaders !== "boolean" ||
    !Array.isArray(value.rows) ||
    value.rows.length > MAX_HEADER_PROJECTION_ROWS_PER_SIDE * 2
  ) {
    throw fail();
  }

  let blocker: HeaderProjectionCode | undefined;
  if (value.blocker !== undefined && value.blocker !== null) {
    if (!isOneOf(value.blocker, HEADER_PROJECTION_CODES)) {
      throw fail();
    }
    blocker = value.blocker;
  }

  let sourceCount = 0;
  let targetCount = 0;
  const rows: HeaderProjectionRow[] = value.rows.map((entry) => {
    if (
      !isRecord(entry) ||
      !hasRequiredAndOptionalKeys(
        entry,
        ["side", "name", "kind", "sensitive", "action"],
        ["code"],
      ) ||
      !isOneOf(entry.side, HEADER_PROJECTION_SIDES) ||
      !isSafeHeaderProjectionName(entry.name) ||
      !isOneOf(entry.kind, HEADER_PROJECTION_KINDS) ||
      typeof entry.sensitive !== "boolean" ||
      !isOneOf(entry.action, HEADER_PROJECTION_ACTIONS)
    ) {
      throw fail();
    }

    if (entry.side === "source") {
      sourceCount += 1;
      if (sourceCount > MAX_HEADER_PROJECTION_ROWS_PER_SIDE) throw fail();
    } else {
      targetCount += 1;
      if (targetCount > MAX_HEADER_PROJECTION_ROWS_PER_SIDE) throw fail();
    }

    let code: HeaderProjectionCode | undefined;
    if (entry.code !== undefined && entry.code !== null) {
      if (!isOneOf(entry.code, HEADER_PROJECTION_CODES)) {
        throw fail();
      }
      code = entry.code;
    }

    // Enforce distribution.rs invariants on sensitivity, action, and blocker
    if ((entry.kind !== "literal" || code !== undefined) && !entry.sensitive) {
      throw fail();
    }
    if (
      code !== undefined &&
      (blocker === undefined || entry.action !== "conflict")
    ) {
      throw fail();
    }
    if (
      entry.action === "retain" &&
      (!value.hasManagedTargetHeaders ||
        blocker !== undefined ||
        entry.kind === "credential" ||
        entry.kind === "external")
    ) {
      throw fail();
    }
    if (
      entry.kind === "external" &&
      (entry.action !== "conflict" || blocker === undefined || !entry.sensitive)
    ) {
      throw fail();
    }
    if (
      entry.action === "unsupported" &&
      (entry.side !== "source" || blocker === undefined)
    ) {
      throw fail();
    }
    if (
      (entry.action === "requires_plan" || entry.action === "conflict") &&
      blocker === undefined
    ) {
      throw fail();
    }

    return {
      side: entry.side,
      name: entry.name,
      kind: entry.kind,
      sensitive: entry.sensitive,
      action: entry.action,
      ...(code !== undefined ? { code } : {}),
    };
  });

  if (value.hasCustomHeaders !== sourceCount > 0) {
    throw fail();
  }

  return {
    hasCustomHeaders: value.hasCustomHeaders,
    hasManagedTargetHeaders: value.hasManagedTargetHeaders,
    rows,
    ...(blocker !== undefined ? { blocker } : {}),
  };
}

function parseBatchPreviewResult(
  value: unknown,
  options?: { readonly requirePreviewId?: boolean },
): BatchProviderPreviewResult {
  if (
    !isRecord(value) ||
    !hasRequiredAndOptionalKeys(value, ["items"], ["previewId"]) ||
    !Array.isArray(value.items)
  ) {
    throw new Error("Batch provider preview result is unavailable");
  }
  let previewId: string | undefined;
  if (value.previewId !== undefined && value.previewId !== null) {
    if (!isValidBatchPreviewId(value.previewId)) {
      throw new Error("Batch provider preview result is unavailable");
    }
    previewId = value.previewId;
  } else if (options?.requirePreviewId) {
    throw new Error("Batch provider preview result is unavailable");
  }
  const items = value.items.map((item) => {
    if (
      !isRecord(item) ||
      !hasRequiredAndOptionalKeys(
        item,
        ["target", "paths", "baseUrl", "modelId", "ready"],
        ["warning", "headers"],
      ) ||
      !isOneOf(item.target, BATCH_SETUP_TARGET_IDS) ||
      !isStringArray(item.paths) ||
      typeof item.baseUrl !== "string" ||
      typeof item.modelId !== "string" ||
      typeof item.ready !== "boolean" ||
      (item.warning !== undefined &&
        item.warning !== null &&
        typeof item.warning !== "string")
    ) {
      throw new Error("Batch provider preview result is unavailable");
    }
    let headers: HeaderProjectionSummary | undefined;
    if (item.headers !== undefined && item.headers !== null) {
      headers = parseHeaderProjectionSummary(item.headers);
    }
    if (
      headers !== undefined &&
      hasBlockingHeaderProjection(headers) &&
      item.ready
    ) {
      throw new Error("Batch provider preview result is unavailable");
    }
    const warning =
      typeof item.warning === "string" && item.warning.trim().length > 0
        ? item.warning
        : undefined;
    return {
      target: item.target,
      paths: item.paths,
      baseUrl: item.baseUrl,
      modelId: item.modelId,
      ready: item.ready,
      ...(warning !== undefined ? { warning } : {}),
      ...(headers !== undefined ? { headers } : {}),
    };
  });
  return {
    ...(previewId !== undefined ? { previewId } : {}),
    items,
  };
}

function parseBatchApplyResult(
  value: unknown,
  expectedTargets?: readonly (typeof BATCH_SETUP_TARGET_IDS)[number][],
): BatchProviderApplyResult {
  if (
    !isRecord(value) ||
    !hasExactKeys(value, ["outcomes"]) ||
    !Array.isArray(value.outcomes) ||
    value.outcomes.length === 0
  ) {
    throw new Error("Batch provider apply result is unavailable");
  }
  const seenTargets = new Set<string>();
  const outcomes = value.outcomes.map((item) => {
    if (
      !isRecord(item) ||
      !hasRequiredAndOptionalKeys(
        item,
        ["target", "status", "message", "paths"],
        ["receipt"],
      ) ||
      !isOneOf(item.target, BATCH_SETUP_TARGET_IDS) ||
      !isOneOf(item.status, ["applied", "failed"] as const) ||
      typeof item.message !== "string" ||
      !isStringArray(item.paths) ||
      seenTargets.has(item.target)
    ) {
      throw new Error("Batch provider apply result is unavailable");
    }
    seenTargets.add(item.target);
    let receipt: ReturnType<typeof parseTargetReceipt> | undefined;
    if (item.receipt !== undefined) {
      try {
        receipt = parseTargetReceipt(item.receipt, item.target);
      } catch {
        throw new Error("Batch provider apply result is unavailable");
      }
      if (
        (item.status === "applied" && receipt.outcome !== "confirmed") ||
        (item.status === "failed" && receipt.outcome === "confirmed")
      ) {
        throw new Error("Batch provider apply result is unavailable");
      }
    }
    return {
      target: item.target,
      status: item.status,
      message: item.message,
      paths: item.paths,
      ...(receipt !== undefined ? { receipt } : {}),
    };
  });
  if (expectedTargets !== undefined) {
    const expectedSet = new Set(expectedTargets);
    if (
      seenTargets.size !== expectedSet.size ||
      expectedTargets.some((target) => !seenTargets.has(target))
    ) {
      throw new Error("Batch provider apply result is unavailable");
    }
  }
  return { outcomes };
}

const HEADER_PROVIDER_ID_REGEX = /^[A-Za-z0-9_][A-Za-z0-9_.-]{0,127}$/u;

function assertHeaderProviderId(providerId: string): string {
  if (
    typeof providerId !== "string" ||
    !HEADER_PROVIDER_ID_REGEX.test(providerId)
  ) {
    throw new Error("Provider header target is invalid");
  }
  return providerId;
}

function assertLegacyRequestHeaders(headers: unknown): Record<string, string> {
  if (!isRecord(headers)) {
    throw new Error("Request headers are invalid");
  }
  const normalized: Record<string, string> = {};
  for (const [key, value] of Object.entries(headers)) {
    if (
      key.length === 0 ||
      hasHeaderControlChars(key) ||
      typeof value !== "string" ||
      hasHeaderControlChars(value)
    ) {
      throw new Error("Request headers are invalid");
    }
    normalized[key] = value;
  }
  return normalized;
}

function assertCodexDraftProbeRequest(
  request: CodexDraftProbeRequest,
): CodexDraftProbeRequest {
  if (
    !isRecord(request) ||
    !hasRequiredAndOptionalKeys(
      request,
      ["baseUrl", "apiKey", "modelId", "protocol", "requestHeaderDraft"],
      ["useSession"],
    ) ||
    (request.useSession !== undefined &&
      (request.useSession !== true || request.apiKey !== "")) ||
    typeof request.baseUrl !== "string" ||
    request.baseUrl.trim().length === 0 ||
    typeof request.apiKey !== "string" ||
    typeof request.modelId !== "string" ||
    request.modelId.trim().length === 0 ||
    (request.protocol !== "responses" && request.protocol !== "chat")
  ) {
    throw new Error("Codex draft probe request is invalid");
  }
  return {
    baseUrl: request.baseUrl,
    apiKey: request.apiKey,
    modelId: request.modelId.trim(),
    protocol: request.protocol,
    requestHeaderDraft: assertHeaderDraft(request.requestHeaderDraft),
    ...(request.useSession ? { useSession: true as const } : {}),
  };
}

function assertSavedModelProbeRequest(
  request: SavedModelProbeRequest,
): SavedModelProbeRequest {
  if (
    !isRecord(request) ||
    !hasRequiredAndOptionalKeys(
      request,
      ["target", "modelId"],
      ["providerId"],
    ) ||
    !isOneOf(request.target, BATCH_SETUP_TARGET_IDS) ||
    typeof request.modelId !== "string" ||
    request.modelId.trim().length === 0 ||
    (request.providerId !== undefined &&
      request.providerId !== null &&
      typeof request.providerId !== "string")
  ) {
    throw new Error("Saved model probe request is invalid");
  }
  return {
    target: request.target,
    modelId: request.modelId.trim(),
    ...(request.providerId !== undefined
      ? { providerId: request.providerId }
      : {}),
  };
}

function parseSavedModelProbeResult(value: unknown): SavedModelProbeResult {
  if (
    !isRecord(value) ||
    !hasExactKeys(value, [
      "category",
      "ok",
      "latencyMs",
      "httpStatus",
      "message",
      "verifiedAtMs",
      "verificationStage",
    ]) ||
    !isOneOf(value.category, SAVED_MODEL_PROBE_CATEGORIES) ||
    !isOneOf(value.verificationStage, SAVED_MODEL_VERIFICATION_STAGES) ||
    typeof value.ok !== "boolean" ||
    typeof value.message !== "string" ||
    (value.latencyMs !== null &&
      (typeof value.latencyMs !== "number" ||
        !Number.isFinite(value.latencyMs) ||
        value.latencyMs < 0)) ||
    (value.httpStatus !== null &&
      (typeof value.httpStatus !== "number" ||
        !Number.isInteger(value.httpStatus))) ||
    (value.verifiedAtMs !== null &&
      (typeof value.verifiedAtMs !== "number" ||
        !Number.isInteger(value.verifiedAtMs) ||
        value.verifiedAtMs < 0))
  ) {
    throw new Error("Saved model probe result is unavailable");
  }
  return {
    category: value.category,
    ok: value.ok,
    latencyMs: value.latencyMs,
    httpStatus: value.httpStatus,
    message: value.message,
    verifiedAtMs: value.verifiedAtMs,
    verificationStage: value.verificationStage,
  };
}

function backupReadback(raw: unknown) {
  const parsed = parseBackupOverview(raw);
  if (!parsed) throw new Error("backup_readback_unavailable");
  return parsed;
}

export function createModelFeaturePorts(): Pick<
  FeaturePorts,
  "byokBackup" | "providers" | "workbuddy" | "opencodeModels" | "ompModels"
> {
  return {
    ompModels: createOmpModelsPort(),
    byokBackup: {
      read: async () =>
        backupReadback(await invoke<unknown>("get_byok_backup")),
      update: async (request) =>
        backupReadback(await invoke<unknown>("set_byok_backup", { request })),
    },
    providers: {
      ...providerAggregationPorts,
      previewClaudeQuickSetup: async (request) =>
        parseClaudeQuickSetupPreview(
          await invoke<unknown>("preview_claude_quick_setup", {
            request: assertQuickSetupRequest(request, "claude"),
          }),
        ),
      applyClaudeQuickSetupPreview: async (request) =>
        parseClaudeQuickSetupOutcome(
          await invoke<unknown>("apply_claude_quick_setup_preview", {
            request: parseClaudeQuickSetupApplyRequest(request),
          }),
        ),
      previewBatchSetup: async (request: BatchProviderPreviewRequest) =>
        parseBatchPreviewResult(
          await invoke<unknown>("preview_batch_provider_setup", {
            request: assertBatchPreviewRequest(request),
          }),
          { requirePreviewId: true },
        ),
      applyBatchSetup: async (
        request: BatchProviderApplyRequest,
        write?: WriteRequest,
      ) => {
        const checkedRequest = assertBatchApplyRequest(request);
        const checkedWrite =
          write !== undefined ? assertBatchWriteRequest(write) : undefined;
        try {
          const raw = await invoke<unknown>(
            "apply_batch_provider_setup",
            checkedWrite
              ? { request: checkedRequest, write: checkedWrite }
              : { request: checkedRequest },
          );
          return parseBatchApplyResult(
            raw,
            checkedRequest.targets.map((item) => item.target),
          );
        } catch (error) {
          if (
            error instanceof Error &&
            error.message === "Batch provider apply result is unavailable"
          ) {
            throw error;
          }
          throw new BatchSetupCommandError(
            classifyBatchSetupCommandError(error),
          );
        }
      },
      getModelHealthOverview: async () =>
        parseModelHealthOverview(
          await invoke<unknown>("get_model_health_overview"),
        ),
      previewCloneModelConfig: async (request: CloneModelConfigRequest) =>
        parseBatchPreviewResult(
          await invoke<unknown>("preview_clone_model_config", {
            request: assertCloneModelConfigRequest(request),
          }),
          { requirePreviewId: true },
        ),
      applyCloneModelConfig: async (
        request: CloneModelConfigRequest,
        previewId: string,
      ) => {
        const checkedRequest = assertCloneModelConfigRequest(request);
        const checkedPreviewId = assertClonePreviewId(previewId);
        return parseBatchApplyResult(
          await invoke<unknown>("apply_clone_model_config", {
            request: checkedRequest,
            previewId: checkedPreviewId,
          }),
          checkedRequest.destinationTargets,
        );
      },
      previewApiKeyRotation: async (request: ApiKeyRotationPreviewRequest) =>
        parseBatchPreviewResult(
          await invoke<unknown>("preview_api_key_rotation", { request }),
        ),
      applyApiKeyRotation: async (request: ApiKeyRotationApplyRequest) =>
        parseBatchApplyResult(
          await invoke<unknown>("apply_api_key_rotation", { request }),
          request.targets,
        ),
      listCustomGatewayTemplates: async () =>
        parseCustomGatewayTemplates(
          await invoke<unknown>("list_custom_gateway_templates"),
        ),
      saveCustomGatewayTemplate: async (
        request: SaveCustomGatewayTemplateRequest,
      ) =>
        parseCustomGatewayTemplate(
          await invoke<unknown>("save_custom_gateway_template", { request }),
        ),
      deleteCustomGatewayTemplate: async (id: string) => {
        const result = await invoke<unknown>("delete_custom_gateway_template", {
          id,
        });
        if (typeof result !== "boolean") {
          throw new Error("Delete custom gateway template result is invalid");
        }
        return result;
      },
      getProviderHeaderSummary: async (providerId: string) =>
        parseHeaderSummary(
          await invoke<unknown>("get_provider_header_summary", {
            providerId: assertHeaderProviderId(providerId),
          }),
        ),
      retryProviderHeaders: async () =>
        parseHeaderSummary(await invoke<unknown>("retry_provider_headers", {})),
      probeCodexDraft: async (request: CodexDraftProbeRequest) => {
        const checked = assertCodexDraftProbeRequest(request);
        return parseSavedModelProbeResult(
          await invoke<unknown>("probe_codex_draft", {
            baseUrl: checked.baseUrl,
            apiKey: checked.apiKey,
            modelId: checked.modelId,
            protocol: checked.protocol,
            requestHeaderDraft: checked.requestHeaderDraft,
            ...(checked.useSession ? { useSession: true } : {}),
          }),
        );
      },
      probeSavedModel: async (
        request: SavedModelProbeRequest,
        requestHeaderDraft,
      ) => {
        const checkedRequest = assertSavedModelProbeRequest(request);
        const checkedDraft =
          requestHeaderDraft !== undefined
            ? assertHeaderDraft(requestHeaderDraft)
            : undefined;
        return parseSavedModelProbeResult(
          await invoke<unknown>(
            "probe_saved_model",
            checkedDraft !== undefined
              ? { request: checkedRequest, requestHeaderDraft: checkedDraft }
              : { request: checkedRequest },
          ),
        );
      },
      getSummary: async (app) =>
        parseProviderSummary(
          await invoke("get_provider_summary", { app }),
          app,
        ),
      getProxyRestorePreview: async (app) =>
        (
          await import("./managedSubscriptions")
        ).managedProviderPorts.getProxyRestorePreview(app),
      restoreManagedProxy: async (app) =>
        (
          await import("./managedSubscriptions")
        ).managedProviderPorts.restoreManagedProxy(app),
      applyQuickSetupWithResult: (request, app, write) => {
        if (app === "claude")
          throw new Error("请通过 Claude Code 模型设置保存配置");
        const checkedRequest = assertQuickSetupRequest(request, app);
        const checkedWrite =
          write !== undefined
            ? assertUnversionedWriteRequest(write, app)
            : undefined;
        return invoke<unknown>(
          "apply_provider_quick_setup_with_result",
          checkedWrite
            ? { request: checkedRequest, app, write: checkedWrite }
            : { request: checkedRequest, app },
        ).then(
          (raw) => parseProviderQuickSetupResult(raw, app),
          (error) => {
            throw normalizeProviderQuickSetupError(error, app);
          },
        );
      },
      fetchModels: async (
        baseUrl: string,
        apiKey: string,
        options?: FetchModelsOptions,
      ) => {
        if (options !== undefined) {
          if (
            !isRecord(options) ||
            !hasRequiredAndOptionalKeys(
              options,
              [],
              ["requestHeaders", "requestHeaderDraft", "useSession"],
            )
          ) {
            throw new Error("Fetch models options are invalid");
          }
          if (
            options.useSession !== undefined &&
            (options.useSession !== true ||
              apiKey !== "" ||
              options.requestHeaders !== undefined)
          ) {
            throw new Error("Invalid temporary credential");
          }
          if (
            options.requestHeaders !== undefined &&
            options.requestHeaderDraft !== undefined
          ) {
            throw new Error(
              "Cannot provide both requestHeaders and requestHeaderDraft",
            );
          }
          if (options.requestHeaderDraft !== undefined) {
            const checkedDraft = assertHeaderDraft(options.requestHeaderDraft);
            return parseFetchedModelRefs(
              await invoke<unknown>("fetch_models_for_config", {
                baseUrl,
                apiKey,
                requestHeaderDraft: checkedDraft,
                ...(options.useSession ? { useSession: true } : {}),
              }),
            );
          }
          if (options.requestHeaders !== undefined) {
            const checkedHeaders = assertLegacyRequestHeaders(
              options.requestHeaders,
            );
            return parseFetchedModelRefs(
              await invoke<unknown>("fetch_models_for_config", {
                baseUrl,
                apiKey,
                requestHeaders: checkedHeaders,
              }),
            );
          }
        }
        return parseFetchedModelRefs(
          await invoke<unknown>("fetch_models_for_config", {
            baseUrl,
            apiKey,
            ...(options?.useSession ? { useSession: true } : {}),
          }),
        );
      },
      checkReachability: invokeReachability,
      checkModel: invokeModelProbe,
      getModelProbeStatus: invokeModelProbeStatus,
      cancelModelProbe: invokeCancelModelProbe,
      bindXaiManaged: async (request) =>
        (
          await import("./managedSubscriptions")
        ).managedProviderPorts.bindXaiManaged(request),
      bindManagedProxy: async (request) =>
        (await import("./experimentalSubscriptions")).invokeBindManagedProxy(
          request,
        ),
      fetchXaiManagedModels: async (accountId, scope) =>
        (
          await import("./experimentalSubscriptions")
        ).invokeFetchXaiManagedModels(accountId, scope),
    },
    workbuddy: {
      getSubscriptionSource: async () =>
        parseSubscriptionSource(
          await invoke<unknown>("get_workbuddy_subscription_source"),
        ),
      getStatus: () => invoke("get_workbuddy_status"),
      getModelIds: () => invoke("get_workbuddy_model_ids"),
      fetchModels: (request) => invoke("fetch_workbuddy_models", { request }),
      saveModels: (request) => invoke("save_workbuddy_models", { request }),
      checkReachability: invokeReachability,
      checkModel: invokeModelProbe,
      getModelProbeStatus: invokeModelProbeStatus,
      cancelModelProbe: invokeCancelModelProbe,
    },
    opencodeModels: {
      restoreManagedProxy: async () =>
        (
          await import("./managedSubscriptions")
        ).managedOpenCodePorts.restoreManagedProxy(),
      bindManagedProxy: async (request) =>
        (await import("./experimentalSubscriptions")).invokeBindOpenCodeManaged(
          request,
        ),
      getSnapshot: async () =>
        parseOpenCodeModelSnapshot(
          await invoke<unknown>("get_opencode_model_snapshot"),
        ),
      fetchProviderModels: async (request) =>
        parseFetchedModelList(
          await invoke<unknown>("fetch_opencode_provider_models", {
            request: assertOpenCodeFetchRequest(request),
          }),
        ),
      saveModels: async (request, write) => {
        const checkedRequest = assertOpenCodeSaveRequest(request);
        const checkedWrite =
          write !== undefined
            ? assertOpenCodeWriteRequest(checkedRequest, write)
            : undefined;
        try {
          const raw = await invoke<unknown>(
            "save_opencode_models",
            checkedWrite
              ? { request: checkedRequest, write: checkedWrite }
              : { request: checkedRequest },
          );
          return parseRevisionedSaveResult(raw, "opencode");
        } catch (error) {
          if (
            error instanceof Error &&
            error.message === "Model save result is unavailable" &&
            !(error instanceof WriteReceiptCommandError)
          ) {
            throw error;
          }
          throw normalizeOpenCodeSaveError(error);
        }
      },
      checkReachability: invokeReachability,
      checkModel: invokeModelProbe,
      getModelProbeStatus: invokeModelProbeStatus,
      cancelModelProbe: invokeCancelModelProbe,
    },
  };
}
