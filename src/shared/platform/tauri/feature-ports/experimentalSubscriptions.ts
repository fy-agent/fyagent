import { invoke } from "@tauri-apps/api/core";

import {
  isChangePlanErrorCode,
  parseChangePlan,
  type ChangePlan,
} from "../../../features/change-plans";
import { isChangeSnapshotId } from "../../../features/change-snapshots";
import {
  assertAcceptExperimentalSubscriptionRequest,
  EXPERIMENTAL_SUBSCRIPTION_TARGETS,
  experimentalSubscriptionErrorCode,
  isConsentId,
  isExperimentalManagedAccountId,
  isExperimentalSubscriptionConflictReasonCode,
  isExperimentalSubscriptionProvider,
  isExperimentalSubscriptionTarget,
  parseExperimentalSubscriptionConsent,
  parseExperimentalSubscriptionsSnapshot,
  type ExperimentalSubscriptionBinding,
  type ExperimentalSubscriptionDisconnectConflict,
  type ExperimentalSubscriptionsPort,
  type XaiManagedModelsScope,
} from "../../../features/experimental-subscriptions";
import type {
  BindManagedProxyRequest,
  BindManagedProxyResult,
  BindOpenCodeManagedRequest,
  BindOpenCodeManagedResult,
  WorkBuddyFetchModelsResult,
  WorkBuddySubscriptionPlanRequest,
} from "../../../features/models";
import {
  isXaiSubscriptionModelId,
  xaiBindErrorCode,
} from "../../../features/xai-subscription";
import {
  hasExactKeys,
  hasRequiredAndOptionalKeys,
  isOneOf,
  isRecord,
} from "./validation";

function parseSubscriptionBindResult<
  T extends BindManagedProxyRequest["app"] | "opencode",
>(value: unknown, app: T): Omit<BindManagedProxyResult, "app"> & { app: T } {
  if (
    !isRecord(value) ||
    !hasRequiredAndOptionalKeys(
      value,
      ["providerId", "providerName", "app", "alreadyBound", "activated"],
      ["snapshotId"],
    ) ||
    (value.snapshotId !== undefined && !isChangeSnapshotId(value.snapshotId)) ||
    typeof value.providerId !== "string" ||
    !/^[A-Za-z0-9][A-Za-z0-9:._-]{0,159}$/u.test(value.providerId) ||
    typeof value.providerName !== "string" ||
    !value.providerName.trim() ||
    value.providerName.length > 200 ||
    /[\r\n\0]/u.test(value.providerName) ||
    value.app !== app ||
    typeof value.alreadyBound !== "boolean" ||
    typeof value.activated !== "boolean" ||
    value.activated !== (app !== "codex")
  ) {
    throw new Error("Subscription bind result is unavailable");
  }
  return {
    ...(value.snapshotId !== undefined ? { snapshotId: value.snapshotId } : {}),
    providerId: value.providerId,
    providerName: value.providerName,
    app,
    alreadyBound: value.alreadyBound,
    activated: value.activated,
  };
}

function normalizeBindFailure(error: unknown): { code: string } {
  return {
    code:
      xaiBindErrorCode(error) ??
      experimentalSubscriptionErrorCode(error) ??
      "rollback_partial_state_unknown",
  };
}

// Keep native plan codes at their original level. Unrecognized IPC failures
// must not leave the port, even as the cause of a new error.
function normalizeReadFailure(error: unknown, operation: "models" | "plan") {
  const code = experimentalSubscriptionErrorCode(error);
  if (code) return { code };
  if (operation === "models") return new Error("xAI models are unavailable");
  if (isChangePlanErrorCode(error)) return error;
  return new Error("Change Plan is unavailable");
}

function parseXaiManagedModels(value: unknown): WorkBuddyFetchModelsResult {
  if (!Array.isArray(value) || value.length > 2_000) {
    throw new Error("xAI models are unavailable");
  }
  const models: string[] = [];
  for (const entry of value) {
    const id =
      typeof entry === "string" ? entry : isRecord(entry) ? entry.id : null;
    if (!isXaiSubscriptionModelId(id)) {
      throw new Error("xAI models are unavailable");
    }
    if (!models.includes(id)) models.push(id);
  }
  return { models, truncated: false };
}

export async function invokeFetchXaiManagedModels(
  accountId: string,
  scope?: XaiManagedModelsScope,
): Promise<WorkBuddyFetchModelsResult> {
  if (!isExperimentalManagedAccountId(accountId)) {
    throw new Error("xAI account selection is invalid");
  }
  let validatedScope: XaiManagedModelsScope | undefined;
  if (scope !== undefined) {
    if (
      !isRecord(scope) ||
      !hasExactKeys(scope, ["target", "consentId"]) ||
      !isExperimentalSubscriptionTarget(scope.target) ||
      !isConsentId(scope.consentId)
    ) {
      throw new Error("xAI models scope is invalid");
    }
    validatedScope = {
      target: scope.target,
      consentId: scope.consentId,
    };
  }
  try {
    const raw = await invoke<unknown>(
      "get_xai_oauth_models",
      validatedScope !== undefined
        ? { accountId, scope: validatedScope }
        : { accountId },
    );
    return parseXaiManagedModels(raw);
  } catch (error) {
    throw normalizeReadFailure(error, "models");
  }
}

export async function invokeBindManagedProxy(
  request: BindManagedProxyRequest,
): Promise<BindManagedProxyResult> {
  if (
    !isRecord(request) ||
    !hasRequiredAndOptionalKeys(
      request,
      ["app", "accountId", "modelId"],
      ["consentId"],
    ) ||
    !isOneOf(request.app, ["claude", "codex", "grokbuild"]) ||
    !isExperimentalManagedAccountId(request.accountId) ||
    !isXaiSubscriptionModelId(request.modelId) ||
    (request.consentId !== undefined && !isConsentId(request.consentId))
  ) {
    throw new Error("Subscription bind request is invalid");
  }
  const payload: BindManagedProxyRequest = {
    app: request.app,
    accountId: request.accountId,
    modelId: request.modelId,
    ...(request.consentId !== undefined
      ? { consentId: request.consentId }
      : {}),
  };
  try {
    return parseSubscriptionBindResult(
      await invoke<unknown>("bind_managed_proxy_provider", {
        request: payload,
      }),
      payload.app,
    );
  } catch (error) {
    throw normalizeBindFailure(error);
  }
}

export async function invokeBindOpenCodeManaged(
  request: BindOpenCodeManagedRequest,
): Promise<BindOpenCodeManagedResult> {
  if (
    !isRecord(request) ||
    !hasRequiredAndOptionalKeys(
      request,
      ["accountId", "modelId", "expectedRevision"],
      ["consentId"],
    ) ||
    !isExperimentalManagedAccountId(request.accountId) ||
    !isXaiSubscriptionModelId(request.modelId) ||
    (request.expectedRevision !== null &&
      (typeof request.expectedRevision !== "string" ||
        !request.expectedRevision ||
        request.expectedRevision.length > 160)) ||
    (request.consentId !== undefined && !isConsentId(request.consentId))
  ) {
    throw new Error("Subscription bind request is invalid");
  }
  const payload: BindOpenCodeManagedRequest = {
    accountId: request.accountId,
    modelId: request.modelId,
    expectedRevision: request.expectedRevision,
    ...(request.consentId !== undefined
      ? { consentId: request.consentId }
      : {}),
  };
  try {
    return parseSubscriptionBindResult(
      await invoke<unknown>("bind_opencode_managed_proxy", {
        request: payload,
      }),
      "opencode",
    );
  } catch (error) {
    throw normalizeBindFailure(error);
  }
}

export async function invokeCreateWorkBuddySubscriptionPlan(
  request: WorkBuddySubscriptionPlanRequest,
): Promise<ChangePlan> {
  if (
    !isRecord(request) ||
    !hasRequiredAndOptionalKeys(
      request,
      ["accountId", "modelId", "expectedRevision", "expectedBindingVersion"],
      ["consentId"],
    ) ||
    !isExperimentalManagedAccountId(request.accountId) ||
    !isXaiSubscriptionModelId(request.modelId) ||
    !(
      request.expectedRevision === null ||
      (typeof request.expectedRevision === "string" &&
        request.expectedRevision.length > 0)
    ) ||
    !(
      request.expectedBindingVersion === null ||
      (typeof request.expectedBindingVersion === "number" &&
        Number.isSafeInteger(request.expectedBindingVersion) &&
        request.expectedBindingVersion > 0)
    ) ||
    (request.consentId !== undefined && !isConsentId(request.consentId))
  ) {
    throw new Error("Change Plan WorkBuddy subscription request is invalid");
  }
  const payload: WorkBuddySubscriptionPlanRequest = {
    accountId: request.accountId,
    modelId: request.modelId,
    expectedRevision: request.expectedRevision,
    expectedBindingVersion: request.expectedBindingVersion,
    ...(request.consentId !== undefined
      ? { consentId: request.consentId }
      : {}),
  };
  try {
    return parseChangePlan(
      await invoke<unknown>("create_workbuddy_subscription_plan", {
        request: payload,
      }),
    );
  } catch (error) {
    throw normalizeReadFailure(error, "plan");
  }
}

export function createExperimentalSubscriptionsPort(): ExperimentalSubscriptionsPort {
  return {
    async listBindings() {
      let result: unknown;
      try {
        result = await invoke<unknown>(
          "list_experimental_subscription_bindings",
        );
      } catch {
        throw new Error("Experimental subscription bindings are unavailable");
      }
      if (
        !Array.isArray(result) ||
        result.length > EXPERIMENTAL_SUBSCRIPTION_TARGETS.length
      ) {
        throw new Error("Invalid experimental subscription bindings");
      }
      const seen = new Set<string>();
      return result.map((entry): ExperimentalSubscriptionBinding => {
        if (
          !isRecord(entry) ||
          !hasExactKeys(entry, ["target", "provider", "status"]) ||
          !isExperimentalSubscriptionTarget(entry.target) ||
          seen.has(entry.target) ||
          !isExperimentalSubscriptionProvider(entry.provider) ||
          !isOneOf(entry.status, ["active", "paused", "unknown"])
        ) {
          throw new Error("Invalid experimental subscription binding");
        }
        seen.add(entry.target);
        return {
          target: entry.target,
          provider: entry.provider,
          status: entry.status,
        };
      });
    },
    async pause(target) {
      if (!isExperimentalSubscriptionTarget(target))
        throw new Error("Invalid experimental subscription target");
      let result: unknown;
      try {
        result = await invoke<unknown>("pause_experimental_subscription", {
          target,
        });
      } catch {
        throw new Error("Experimental subscription pause was not confirmed");
      }
      if (
        !isRecord(result) ||
        !hasExactKeys(result, ["paused"]) ||
        typeof result.paused !== "boolean"
      ) {
        throw new Error("Invalid experimental subscription pause receipt");
      }
      return { paused: result.paused };
    },
    async disconnect(target) {
      if (!isExperimentalSubscriptionTarget(target)) {
        throw new Error("Invalid experimental subscription target");
      }
      let result: unknown;
      try {
        result = await invoke<unknown>("disconnect_experimental_subscription", {
          target,
        });
      } catch {
        throw new Error("Experimental subscription exit was not confirmed");
      }
      if (
        !isRecord(result) ||
        !hasRequiredAndOptionalKeys(
          result,
          ["disconnected", "restored"],
          ["conflict"],
        ) ||
        typeof result.disconnected !== "boolean" ||
        typeof result.restored !== "boolean" ||
        (result.restored && !result.disconnected)
      ) {
        throw new Error("Invalid experimental subscription exit receipt");
      }
      let conflict: ExperimentalSubscriptionDisconnectConflict | undefined;
      if (result.conflict !== undefined) {
        if (
          !result.disconnected ||
          result.restored ||
          !isRecord(result.conflict) ||
          !hasExactKeys(result.conflict, [
            "reasonCode",
            "affectedPaths",
            "guidance",
          ]) ||
          !isExperimentalSubscriptionConflictReasonCode(
            result.conflict.reasonCode,
          ) ||
          !Array.isArray(result.conflict.affectedPaths) ||
          result.conflict.affectedPaths.length > 8 ||
          !result.conflict.affectedPaths.every(
            (entry) =>
              typeof entry === "string" &&
              entry.length > 0 &&
              entry.length <= 512 &&
              !/[\r\n\0]/u.test(entry),
          ) ||
          typeof result.conflict.guidance !== "string" ||
          !result.conflict.guidance.trim() ||
          result.conflict.guidance.length > 240 ||
          /[\r\n\0]/u.test(result.conflict.guidance)
        ) {
          throw new Error("Invalid experimental subscription exit receipt");
        }
        conflict = {
          reasonCode: result.conflict.reasonCode,
          affectedPaths: [...result.conflict.affectedPaths],
          guidance: result.conflict.guidance,
        };
      }
      return {
        disconnected: result.disconnected,
        restored: result.restored,
        ...(conflict ? { conflict } : {}),
      };
    },
    get: async () =>
      parseExperimentalSubscriptionsSnapshot(
        await invoke<unknown>("get_experimental_subscriptions"),
      ),
    setVisible: async (visible) => {
      if (typeof visible !== "boolean") {
        throw new Error("Experimental subscriptions request is invalid");
      }
      return parseExperimentalSubscriptionsSnapshot(
        await invoke<unknown>("set_experimental_subscriptions_visible", {
          visible,
        }),
      );
    },
    accept: async (request) => {
      const validated = assertAcceptExperimentalSubscriptionRequest(request);
      let raw: unknown;
      try {
        raw = await invoke<unknown>("accept_experimental_subscription", {
          request: validated,
        });
      } catch (error) {
        const code = experimentalSubscriptionErrorCode(error);
        if (code) throw { code };
        throw { code: "consent_unavailable" };
      }
      return parseExperimentalSubscriptionConsent(raw, validated.riskVersion);
    },
  };
}
