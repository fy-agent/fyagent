import { invoke } from "@tauri-apps/api/core";

import type {
  ProviderQuickSetupRequest,
  WorkBuddySaveModelsRequest,
  WorkBuddySubscriptionPlanRequest,
} from "../../../features/models";
import {
  parseApplyChangePlanOutcome,
  parseCancelChangeJobOutcome,
  parseChangeJobSnapshot,
  parseChangePlan,
  parseRecoverableChangeJobs,
  type ChangePlansPort,
} from "../../../features/change-plans";
import {
  assertHeaderApply,
  assertHeaderDraft,
} from "../../../features/provider-headers";

const OPAQUE_ID = /^[A-Za-z0-9_][A-Za-z0-9_.-]{0,127}$/u;
const DIGEST = /^[0-9a-f]{64}$/u;

function assertOpaqueId(value: string, label: string): string {
  if (!OPAQUE_ID.test(value)) throw new Error(`${label} is invalid`);
  return value;
}

function assertUpsertRequest(
  request: ProviderQuickSetupRequest,
): ProviderQuickSetupRequest {
  if (
    typeof request !== "object" ||
    request === null ||
    Array.isArray(request)
  ) {
    throw new Error("Change Plan upsert request is invalid");
  }
  const keys = Object.keys(request).sort();
  const allowed = new Set([
    "apiKey",
    "baseUrl",
    "codexFeatures",
    "modelId",
    "name",
    "protocol",
  ]);
  if (
    keys.some((key) => !allowed.has(key)) ||
    (request.protocol !== undefined &&
      request.protocol !== "responses" &&
      request.protocol !== "chat") ||
    typeof request.name !== "string" ||
    !request.name ||
    typeof request.baseUrl !== "string" ||
    !request.baseUrl ||
    typeof request.apiKey !== "string" ||
    typeof request.modelId !== "string" ||
    !request.modelId
  ) {
    throw new Error("Change Plan upsert request is invalid");
  }
  return request;
}

function assertWorkBuddySaveRequest(
  request: WorkBuddySaveModelsRequest,
): WorkBuddySaveModelsRequest {
  if (
    typeof request !== "object" ||
    request === null ||
    Array.isArray(request)
  ) {
    throw new Error("Change Plan WorkBuddy save request is invalid");
  }
  const keys = Object.keys(request);
  const allowed = new Set([
    "allowNoApiKey",
    "apiKey",
    "baseUrl",
    "clearExistingApiKeys",
    "expectedRevision",
    "manualModelIds",
    "removedModelIds",
    "selectedModelIds",
  ]);
  if (
    keys.some((key) => !allowed.has(key)) ||
    typeof request.baseUrl !== "string" ||
    !request.baseUrl ||
    typeof request.apiKey !== "string" ||
    typeof request.allowNoApiKey !== "boolean" ||
    !Array.isArray(request.selectedModelIds) ||
    !Array.isArray(request.manualModelIds) ||
    (request.removedModelIds !== undefined &&
      !Array.isArray(request.removedModelIds)) ||
    typeof request.clearExistingApiKeys !== "boolean" ||
    !(
      request.expectedRevision === null ||
      typeof request.expectedRevision === "string"
    )
  ) {
    throw new Error("Change Plan WorkBuddy save request is invalid");
  }
  return request;
}

function assertSubscriptionRequest(
  request: WorkBuddySubscriptionPlanRequest,
): WorkBuddySubscriptionPlanRequest {
  if (
    typeof request !== "object" ||
    request === null ||
    Array.isArray(request) ||
    Object.keys(request).sort().join(",") !==
      "accountId,expectedBindingVersion,expectedRevision,modelId" ||
    typeof request.accountId !== "string" ||
    !/^ma1:[0-9a-f]{32}$/u.test(request.accountId) ||
    typeof request.modelId !== "string" ||
    !/^[A-Za-z0-9][A-Za-z0-9_.:-]{0,127}$/u.test(request.modelId) ||
    !(
      request.expectedRevision === null ||
      (typeof request.expectedRevision === "string" &&
        request.expectedRevision.length > 0)
    ) ||
    !(
      request.expectedBindingVersion === null ||
      (Number.isSafeInteger(request.expectedBindingVersion) &&
        request.expectedBindingVersion > 0)
    )
  ) {
    throw new Error("Change Plan WorkBuddy subscription request is invalid");
  }
  return { ...request };
}

export function createChangePlansPort(): ChangePlansPort {
  return {
    createCodexProviderSwitchPlan: async (targetProviderId) =>
      parseChangePlan(
        await invoke<unknown>("create_codex_provider_switch_plan", {
          targetProviderId: assertOpaqueId(
            targetProviderId,
            "Change Plan target",
          ),
        }),
      ),
    createCodexProviderUpsertPlan: async (
      request,
      requestHeaderDraft,
      storage,
    ) => {
      if (
        storage !== undefined &&
        (!storage ||
          !["localVault", "wrapped"].includes(storage.kind) ||
          storage.plaintextConfirmed !== true ||
          !Number.isSafeInteger(storage.revision) ||
          storage.revision < 0 ||
          Object.keys(storage).sort().join(",") !==
            "kind,plaintextConfirmed,revision")
      ) {
        throw new Error("Invalid credential storage confirmation");
      }
      const checkedRequest = assertUpsertRequest(request);
      const checkedDraft =
        requestHeaderDraft !== undefined
          ? assertHeaderDraft(requestHeaderDraft)
          : undefined;
      return parseChangePlan(
        await invoke<unknown>("create_codex_provider_upsert_plan", {
          request: checkedRequest,
          ...(checkedDraft ? { requestHeaderDraft: checkedDraft } : {}),
          ...(storage ? { credentialStorage: storage } : {}),
        }),
      );
    },
    createWorkBuddySubscriptionPlan: async (request) =>
      parseChangePlan(
        await invoke<unknown>("create_workbuddy_subscription_plan", {
          request: assertSubscriptionRequest(request),
        }),
      ),
    createWorkBuddySavePlan: async (request) =>
      parseChangePlan(
        await invoke<unknown>("create_workbuddy_save_plan", {
          request: assertWorkBuddySaveRequest(request),
        }),
      ),
    applyChangePlan: async (input) => {
      if (
        typeof input !== "object" ||
        input === null ||
        Array.isArray(input) ||
        !Object.prototype.hasOwnProperty.call(input, "planId") ||
        !Object.prototype.hasOwnProperty.call(input, "planDigest") ||
        Object.keys(input).some(
          (key) =>
            key !== "planId" &&
            key !== "planDigest" &&
            key !== "requestHeaderApproval",
        ) ||
        !DIGEST.test(input.planDigest)
      ) {
        throw new Error("Change Plan Apply request is invalid");
      }
      const planId = assertOpaqueId(input.planId, "Change Plan ID");
      const approval =
        input.requestHeaderApproval !== undefined
          ? assertHeaderApply(input.requestHeaderApproval)
          : undefined;
      return parseApplyChangePlanOutcome(
        await invoke<unknown>(
          "apply_change_plan",
          approval !== undefined
            ? {
                planId,
                planDigest: input.planDigest,
                requestHeaderApproval: approval,
              }
            : {
                planId,
                planDigest: input.planDigest,
              },
        ),
      );
    },
    cancelChangeJob: async (jobId) =>
      parseCancelChangeJobOutcome(
        await invoke<unknown>("cancel_change_job", {
          jobId: assertOpaqueId(jobId, "Change Job ID"),
        }),
      ),
    getChangeJob: async (jobId) =>
      parseChangeJobSnapshot(
        await invoke<unknown>("get_change_job", {
          jobId: assertOpaqueId(jobId, "Change Job ID"),
        }),
      ),
    listRecoverableChangeJobs: async () =>
      parseRecoverableChangeJobs(
        await invoke<unknown>("list_recoverable_change_jobs"),
      ),
  };
}
