import type {
  ManagedAuthAccountSummary,
  ManagedAuthConnectionSummary,
  ManagedAuthConsumer,
  ManagedAuthLoginMethod,
  ManagedAuthProvider,
  ManagedAuthProviderSummary,
} from "../../shared/features/managed-auth";
import {
  managedAuthConsumerLabel,
  managedAuthProviderLabel,
} from "./presentation";

export type LoginDraftPhase =
  | "loading_providers"
  | "providers_error"
  | "reauth_unavailable"
  | "unsupported_consumer"
  | "select_provider"
  | "configure_use"
  | "confirm_launch";

export interface LoginDraftEntry {
  initialConsumer: ManagedAuthConsumer | null;
  initialProvider?: ManagedAuthProvider | null;
  reauthenticateAccount: ManagedAuthAccountSummary | null;
}

export interface LoginDraftContext {
  providers: readonly ManagedAuthProviderSummary[];
  connections: readonly ManagedAuthConnectionSummary[];
  providersLoading?: boolean;
  providersError?: string | null;
}

export interface LoginDraftState {
  draftGeneration: number;
  phase: LoginDraftPhase;
  provider: ManagedAuthProvider | null;
  consumer: ManagedAuthConsumer | null;
  saveOnly: boolean;
  confirmConnectionOnComplete: boolean;
  method: ManagedAuthLoginMethod;
  incompatibilityNotice: string | null;
  entryConsumer: ManagedAuthConsumer | null;
  reauthAccountId: string | null;
  reauthProvider: ManagedAuthProvider | null;
  saveOnlyFromUnsupported: boolean;
}

export function preferredMethodForProvider(
  provider: ManagedAuthProvider,
  summary: ManagedAuthProviderSummary | undefined,
): ManagedAuthLoginMethod {
  if (
    provider === "openai" &&
    summary?.loginMethods.includes("browser_loopback")
  ) {
    return "browser_loopback";
  }
  return summary?.loginMethods[0] ?? "device_code";
}

export function consumerSupportsConnectionHandoff(
  consumer: ManagedAuthConsumer | null,
  provider: ManagedAuthProvider | null,
  connections: readonly ManagedAuthConnectionSummary[],
): boolean {
  if (!consumer || !provider) return false;
  if (consumer === "fyagent_proxy" || consumer === "grokbuild") return false;
  const match = connections.find(
    (item) =>
      item.consumer === consumer &&
      (item.provider === null || item.provider === provider),
  );
  if (
    match &&
    (match.reasonCodes.includes("native_projection_unavailable") ||
      match.reasonCodes.includes("connection_unavailable"))
  ) {
    return false;
  }
  return true;
}

function isUsableProvider(
  summary: ManagedAuthProviderSummary | undefined,
): summary is ManagedAuthProviderSummary {
  return Boolean(
    summary && summary.available && summary.loginMethods.length > 0,
  );
}

export function createLoginDraft(
  entry: LoginDraftEntry,
  context: LoginDraftContext,
  draftGeneration = 1,
): LoginDraftState {
  const {
    providers,
    providersLoading = false,
    providersError = null,
  } = context;
  const base: LoginDraftState = {
    draftGeneration,
    phase: "select_provider",
    provider: null,
    consumer: null,
    saveOnly: true,
    confirmConnectionOnComplete: false,
    method: "device_code",
    incompatibilityNotice: null,
    entryConsumer: entry.reauthenticateAccount ? null : entry.initialConsumer,
    reauthAccountId: entry.reauthenticateAccount?.accountId ?? null,
    reauthProvider: entry.reauthenticateAccount?.provider ?? null,
    saveOnlyFromUnsupported: false,
  };

  if (providersLoading && providers.length === 0) {
    return {
      ...base,
      phase: "loading_providers",
    };
  }

  if (entry.reauthenticateAccount) {
    const summary = providers.find(
      (item) => item.provider === entry.reauthenticateAccount?.provider,
    );
    if (!isUsableProvider(summary)) {
      return {
        ...base,
        phase: "reauth_unavailable",
        provider: entry.reauthenticateAccount.provider,
        saveOnly: false,
      };
    }
    return {
      ...base,
      phase: "configure_use",
      provider: summary.provider,
      saveOnly: false,
      method: preferredMethodForProvider(summary.provider, summary),
    };
  }

  const availableProviders = providers.filter(isUsableProvider);
  if (
    availableProviders.length === 0 ||
    (providersError && providers.length === 0)
  ) {
    return {
      ...base,
      phase: "providers_error",
    };
  }

  if (entry.initialConsumer !== null) {
    if (entry.initialProvider !== undefined && entry.initialProvider !== null) {
      const requestedProvider = availableProviders.find(
        (item) => item.provider === entry.initialProvider,
      );
      if (
        requestedProvider &&
        requestedProvider.consumers.includes(entry.initialConsumer)
      ) {
        return {
          ...base,
          phase: "configure_use",
          provider: requestedProvider.provider,
          consumer: entry.initialConsumer,
          saveOnly: false,
          method: preferredMethodForProvider(
            requestedProvider.provider,
            requestedProvider,
          ),
        };
      }
      const fallback = requestedProvider ?? availableProviders[0];
      return {
        ...base,
        phase: "select_provider",
        provider: fallback.provider,
        consumer: null,
        saveOnly: true,
        method: preferredMethodForProvider(fallback.provider, fallback),
        incompatibilityNotice: requestedProvider
          ? `当前 ${managedAuthProviderLabel(entry.initialProvider)} 账号暂不支持直接用于 ${managedAuthConsumerLabel(entry.initialConsumer)}，已切换为仅保存账号。`
          : `${managedAuthProviderLabel(entry.initialProvider)} 官方登录暂不可用，请重新选择账号提供商。`,
      };
    }

    const matched = availableProviders.find((item) =>
      item.consumers.includes(entry.initialConsumer!),
    );
    if (!matched) {
      return {
        ...base,
        phase: "unsupported_consumer",
        provider: null,
        consumer: null,
        saveOnly: true,
      };
    }
    return {
      ...base,
      phase: "configure_use",
      provider: matched.provider,
      consumer: entry.initialConsumer,
      saveOnly: false,
      method: preferredMethodForProvider(matched.provider, matched),
    };
  }

  const first = availableProviders[0];
  return {
    ...base,
    phase: "select_provider",
    provider: first.provider,
    consumer: null,
    saveOnly: true,
    method: preferredMethodForProvider(first.provider, first),
  };
}

export function resetLoginDraft(
  current: LoginDraftState,
  entry: LoginDraftEntry,
  context: LoginDraftContext,
): LoginDraftState {
  return createLoginDraft(entry, context, current.draftGeneration + 1);
}

export function chooseSaveOnlyFromUnsupported(
  state: LoginDraftState,
  providers: readonly ManagedAuthProviderSummary[],
): LoginDraftState {
  const availableProviders = providers.filter(isUsableProvider);
  if (availableProviders.length === 0) {
    return {
      ...state,
      draftGeneration: state.draftGeneration + 1,
      phase: "providers_error",
      provider: null,
      consumer: null,
      saveOnly: true,
      confirmConnectionOnComplete: false,
      incompatibilityNotice: null,
      saveOnlyFromUnsupported: true,
    };
  }
  const first = availableProviders[0];
  return {
    ...state,
    draftGeneration: state.draftGeneration + 1,
    phase: "select_provider",
    provider: first.provider,
    consumer: null,
    saveOnly: true,
    confirmConnectionOnComplete: false,
    method: preferredMethodForProvider(first.provider, first),
    incompatibilityNotice: null,
    saveOnlyFromUnsupported: true,
  };
}

export function switchDraftProvider(
  state: LoginDraftState,
  nextProvider: ManagedAuthProvider,
  providers: readonly ManagedAuthProviderSummary[],
): LoginDraftState {
  if (state.reauthAccountId !== null || state.provider === nextProvider) {
    return state;
  }
  const summary = providers.find((item) => item.provider === nextProvider);
  if (!isUsableProvider(summary)) {
    return state;
  }
  const nextMethod = preferredMethodForProvider(nextProvider, summary);
  const nextGeneration = state.draftGeneration + 1;

  if (state.saveOnlyFromUnsupported) {
    return {
      ...state,
      draftGeneration: nextGeneration,
      provider: nextProvider,
      consumer: null,
      saveOnly: true,
      confirmConnectionOnComplete: false,
      method: nextMethod,
      incompatibilityNotice: null,
    };
  }

  const targetToCheck = state.consumer ?? state.entryConsumer;
  if (targetToCheck !== null) {
    if (summary.consumers.includes(targetToCheck)) {
      return {
        ...state,
        draftGeneration: nextGeneration,
        provider: nextProvider,
        consumer: state.saveOnly ? null : targetToCheck,
        saveOnly: state.saveOnly,
        confirmConnectionOnComplete: false,
        method: nextMethod,
        incompatibilityNotice: null,
      };
    }
    return {
      ...state,
      draftGeneration: nextGeneration,
      provider: nextProvider,
      consumer: null,
      saveOnly: true,
      confirmConnectionOnComplete: false,
      method: nextMethod,
      incompatibilityNotice: `原目标 ${managedAuthConsumerLabel(targetToCheck)} 不支持 ${managedAuthProviderLabel(nextProvider)}，已切换为仅保存账号。`,
    };
  }

  return {
    ...state,
    draftGeneration: nextGeneration,
    provider: nextProvider,
    consumer: null,
    saveOnly: true,
    confirmConnectionOnComplete: false,
    method: nextMethod,
    incompatibilityNotice: null,
  };
}

export function selectDraftConsumer(
  state: LoginDraftState,
  consumer: ManagedAuthConsumer | null,
): LoginDraftState {
  if (state.reauthAccountId !== null) return state;
  if (consumer === null) {
    return {
      ...state,
      consumer: null,
      saveOnly: true,
      confirmConnectionOnComplete: false,
    };
  }
  return {
    ...state,
    consumer,
    saveOnly: false,
    confirmConnectionOnComplete:
      state.consumer === consumer ? state.confirmConnectionOnComplete : false,
  };
}

export function selectDraftMethod(
  state: LoginDraftState,
  method: ManagedAuthLoginMethod,
): LoginDraftState {
  return {
    ...state,
    method,
  };
}

export function setDraftConfirmConnection(
  state: LoginDraftState,
  checked: boolean,
): LoginDraftState {
  return {
    ...state,
    confirmConnectionOnComplete: checked,
  };
}

export function setDraftPhase(
  state: LoginDraftState,
  phase: LoginDraftPhase,
): LoginDraftState {
  return {
    ...state,
    phase,
  };
}

/**
 * Applies an asynchronous provider list update only when its captured
 * draftGeneration still matches the active draft. Late responses from an older
 * draft generation (e.g. g1 after switching to g2) are discarded unchanged.
 */
export function applyProvidersForGeneration(
  state: LoginDraftState,
  expectedGeneration: number,
  entry: LoginDraftEntry,
  context: LoginDraftContext,
): LoginDraftState {
  if (expectedGeneration !== state.draftGeneration) {
    return state;
  }
  if (
    state.phase === "loading_providers" ||
    state.phase === "providers_error" ||
    state.phase === "reauth_unavailable"
  ) {
    return createLoginDraft(entry, context, state.draftGeneration);
  }

  const availableProviders = context.providers.filter(isUsableProvider);
  if (state.reauthAccountId !== null && state.reauthProvider !== null) {
    const summary = context.providers.find(
      (item) => item.provider === state.reauthProvider,
    );
    if (!isUsableProvider(summary)) {
      return {
        ...state,
        phase: "reauth_unavailable",
      };
    }
    const method = summary.loginMethods.includes(state.method)
      ? state.method
      : preferredMethodForProvider(summary.provider, summary);
    return method === state.method ? state : { ...state, method };
  }

  if (availableProviders.length === 0) {
    return {
      ...state,
      phase: "providers_error",
      provider: null,
      consumer: null,
      saveOnly: true,
      confirmConnectionOnComplete: false,
    };
  }

  if (state.phase === "unsupported_consumer") {
    if (
      state.entryConsumer !== null &&
      availableProviders.some((item) =>
        item.consumers.includes(state.entryConsumer!),
      )
    ) {
      return createLoginDraft(entry, context, state.draftGeneration);
    }
    return state;
  }

  const currentSummary = context.providers.find(
    (item) => item.provider === state.provider,
  );
  if (!isUsableProvider(currentSummary)) {
    const fallback = availableProviders[0];
    return {
      ...state,
      phase: "select_provider",
      provider: fallback.provider,
      consumer: null,
      saveOnly: true,
      confirmConnectionOnComplete: false,
      method: preferredMethodForProvider(fallback.provider, fallback),
    };
  }

  let next = state;
  if (!currentSummary.loginMethods.includes(state.method)) {
    next = {
      ...next,
      method: preferredMethodForProvider(
        currentSummary.provider,
        currentSummary,
      ),
    };
  }
  if (
    !next.saveOnly &&
    next.consumer !== null &&
    !currentSummary.consumers.includes(next.consumer)
  ) {
    next = {
      ...next,
      consumer: null,
      saveOnly: true,
      confirmConnectionOnComplete: false,
      incompatibilityNotice: `原目标 ${managedAuthConsumerLabel(next.consumer)} 不支持 ${managedAuthProviderLabel(currentSummary.provider)}，已切换为仅保存账号。`,
    };
  }
  return next;
}

/**
 * Hard zero-blank-body invariant: never allows configure_use or confirm_launch
 * to render without an available provider and valid login method.
 */
export function resolveSafeDraftPhase(
  state: LoginDraftState,
  providers: readonly ManagedAuthProviderSummary[],
  providersLoading = false,
): LoginDraftPhase {
  if (providersLoading && providers.length === 0) {
    return "loading_providers";
  }
  if (
    state.phase === "loading_providers" ||
    state.phase === "providers_error" ||
    state.phase === "reauth_unavailable" ||
    state.phase === "unsupported_consumer"
  ) {
    return state.phase;
  }
  if (state.phase === "configure_use" || state.phase === "confirm_launch") {
    const summary = providers.find((item) => item.provider === state.provider);
    if (
      !isUsableProvider(summary) ||
      !summary.loginMethods.includes(state.method)
    ) {
      if (state.reauthAccountId !== null) {
        return "reauth_unavailable";
      }
      return providers.some(isUsableProvider)
        ? "select_provider"
        : "providers_error";
    }
  }
  return state.phase;
}
