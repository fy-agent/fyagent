import { invoke } from "@tauri-apps/api/core";

import type { WorkBuddySaveModelsRequest } from "../../../features/models";
import { assertUpsertRequest } from "../../../features/credential-vault";
import {
  parseApplyChangePlanOutcome,
  parseCancelChangeJobOutcome,
  parseChangeJobSnapshot,
  parseChangePlan,
  parseRecoverableChangeJobs,
  parseChangePlanReceiptQuery,
  parseChangePlanReceiptPage,
  isChangePlanOpaqueId,
  type ChangePlan,
  type ChangePlanOperation,
  type ChangePlansPort,
} from "../../../features/change-plans";
import {
  assertHeaderApply,
  assertHeaderDraft,
} from "../../../features/provider-headers";

const DIGEST = /^[0-9a-f]{64}$/u;

function assertOpaqueId(value: string, label: string): string {
  if (!isChangePlanOpaqueId(value)) throw new Error(`${label} is invalid`);
  return value;
}

function checkedPlan(
  plan: ChangePlan,
  operation: ChangePlanOperation,
  targetProviderId?: string,
): ChangePlan {
  if (
    plan.operation !== operation ||
    (targetProviderId !== undefined &&
      plan.targetProviderId !== targetProviderId)
  )
    throw new Error("Change Plan is unavailable");
  return plan;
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

export function createChangePlansPort(): ChangePlansPort {
  return {
    createCodexProviderSwitchPlan: async (targetProviderId) =>
      checkedPlan(
        parseChangePlan(
          await invoke<unknown>("create_codex_provider_switch_plan", {
            targetProviderId: assertOpaqueId(
              targetProviderId,
              "Change Plan target",
            ),
          }),
        ),
        "codex_provider_switch",
        targetProviderId,
      ),
    createCodexProviderUpsertPlan: async (
      request,
      requestHeaderDraft,
      storage,
    ) => {
      if (
        storage !== undefined &&
        (!storage ||
          typeof storage !== "object" ||
          Array.isArray(storage) ||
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
      return checkedPlan(
        parseChangePlan(
          await invoke<unknown>("create_codex_provider_upsert_plan", {
            request: checkedRequest,
            ...(checkedDraft ? { requestHeaderDraft: checkedDraft } : {}),
            ...(storage ? { credentialStorage: storage } : {}),
          }),
        ),
        "codex_provider_upsert_and_switch",
      );
    },
    createWorkBuddySubscriptionPlan: async (request) => {
      const { invokeCreateWorkBuddySubscriptionPlan } = await import(
        "./experimentalSubscriptions"
      );
      return checkedPlan(
        await invokeCreateWorkBuddySubscriptionPlan(request),
        "workbuddy_subscription_save",
      );
    },
    createWorkBuddySavePlan: async (request, previous) => {
      if (previous && !DIGEST.test(previous.planDigest)) {
        throw new Error("Change Plan reference is invalid");
      }
      const previousPlan = previous && {
        planId: assertOpaqueId(previous.planId, "Change Plan ID"),
        planDigest: previous.planDigest,
      };
      return checkedPlan(
        parseChangePlan(
          await invoke<unknown>("create_workbuddy_save_plan", {
            request: assertWorkBuddySaveRequest(request),
            ...(previousPlan ? { previousPlan } : {}),
          }),
        ),
        "workbuddy_models_save",
      );
    },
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
      const outcome = parseApplyChangePlanOutcome(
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
      if (outcome.kind !== "rejected" && outcome.job.planId !== planId)
        throw new Error("Change Plan Apply is unavailable");
      return outcome;
    },
    cancelChangeJob: async (jobId) => {
      const outcome = parseCancelChangeJobOutcome(
        await invoke<unknown>("cancel_change_job", {
          jobId: assertOpaqueId(jobId, "Change Job ID"),
        }),
      );
      if (outcome.jobId !== jobId)
        throw new Error("Change Job Cancel is unavailable");
      return outcome;
    },
    getChangeJob: async (jobId) => {
      const job = parseChangeJobSnapshot(
        await invoke<unknown>("get_change_job", {
          jobId: assertOpaqueId(jobId, "Change Job ID"),
        }),
      );
      if (job.jobId !== jobId) throw new Error("Change Job is unavailable");
      return job;
    },
    listRecoverableChangeJobs: async () =>
      parseRecoverableChangeJobs(
        await invoke<unknown>("list_recoverable_change_jobs"),
      ),
    readChangePlanReceipts: async (query) => {
      const input = parseChangePlanReceiptQuery(query);
      return parseChangePlanReceiptPage(
        await invoke<unknown>("read_change_plan_receipts", { input }),
        input,
      );
    },
  };
}
