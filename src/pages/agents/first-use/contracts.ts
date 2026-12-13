import type { ReactNode } from "react";

import type { AgentCatalogId } from "../../../shared/features/types";

/** Maximum budget (ms) to initiate read-only local environment probing on first-use mount (#510 AC-5A). */
export const FIRST_USE_PROBE_START_BUDGET_MS = 300 as const;

export type FirstUseEnvironmentState =
  | "ready"
  | "missing_account"
  | "not_installed"
  | "offline";

export type FirstUseProbePhase =
  | "probing"
  | FirstUseEnvironmentState
  | "unconfirmed";

export type FirstUseBillingSource =
  | "existing_live_config"
  | "official_account"
  | "personal_api_key"
  | "custom_gateway"
  | "local_model";

export interface FirstUseModelEndpointSummary {
  readonly agentId: AgentCatalogId;
  readonly displayName: string;
  readonly modelId: string | null;
  readonly baseUrl: string | null;
  readonly summary: string;
  readonly billingSource: FirstUseBillingSource;
  /** Non-secret human-readable billing disclosure shown before any explicit send. */
  readonly billingDisclosure: string;
  /** Confirmed loopback/local model endpoint (usable when network is offline). */
  readonly isLocalModel: boolean;
}

export interface FirstUseTaskDeliveryRequest {
  readonly requestId: string;
  readonly promptText: string;
  readonly target: FirstUseModelEndpointSummary;
  /** Enforces explicit user-triggered dispatch only; never auto-sent on mount or typing. */
  readonly explicitUserDispatch: true;
  readonly offlineMode: boolean;
}

export type FirstUseTaskDeliveryResult =
  | {
      readonly status: "completed";
      readonly outputText: string;
      readonly modelUsed: string;
      readonly billingDisclosure: string;
      readonly deliveredAtMs: number;
    }
  | {
      readonly status: "unavailable";
      readonly reason:
        | "port_unwired"
        | "offline_requires_local_model"
        | "auth_required"
        | "cancelled";
      readonly userMessage: string;
    }
  | {
      readonly status: "failed";
      readonly userMessage: string;
    };

/**
 * Narrow injectable delivery port wired by native Tauri backend (track A).
 * Renderer never fakes a completed real response when this port is unwired.
 */
export interface FirstUseTaskDeliveryPort {
  submitTask(
    request: FirstUseTaskDeliveryRequest,
    signal?: AbortSignal,
  ): Promise<FirstUseTaskDeliveryResult>;
}

export interface FirstUseDraftSnapshot {
  readonly content: string;
  readonly updatedAtMs: number;
  readonly preferredAgentId: AgentCatalogId | null;
}

/**
 * Narrow injectable native draft storage port wired by track A.
 * User draft text is never written to window.localStorage, logs, or analytics.
 */
export interface FirstUseDraftStoragePort {
  loadDraft(): Promise<FirstUseDraftSnapshot | null>;
  saveDraft(snapshot: FirstUseDraftSnapshot): Promise<void>;
  clearDraft(): Promise<void>;
}

export interface FirstUseInteractiveEvent {
  readonly type: "canvas_interactive";
  readonly atMs: number;
  readonly probeStartedWithinMs: number;
}

export interface FirstUseRealTaskConfirmedEvent {
  readonly type: "real_task_confirmed";
  readonly kind: "real";
  readonly environment: FirstUseEnvironmentState;
  readonly interactiveAtMs: number;
  readonly confirmedAtMs: number;
  readonly elapsedMs: number;
  readonly agentId: AgentCatalogId;
  readonly billingSource: FirstUseBillingSource;
}

export interface FirstUseSampleDemoEvent {
  readonly type: "sample_demo_viewed";
  readonly kind: "sample_demo";
  readonly environment: FirstUseEnvironmentState | "unconfirmed" | "probing";
  readonly sampleId: string;
  readonly atMs: number;
}

export type FirstUseMetricEvent =
  | FirstUseInteractiveEvent
  | FirstUseRealTaskConfirmedEvent
  | FirstUseSampleDemoEvent;

/**
 * Metadata-only metrics sink (#510 AC-5E).
 * Must never receive user draft text, model output text, secrets, or paths.
 */
export interface FirstUseMetricsSink {
  record(event: FirstUseMetricEvent): void | Promise<void>;
}

/**
 * Strictly in-canvas UTF-16 text range for future #510 in-workbench selection rewrite (track C).
 * Never captures cross-application or OS-level selection/clipboard state.
 */
export interface CanvasTextSelectionRange {
  readonly surface: "draft_editor" | "real_result";
  readonly start: number;
  readonly end: number;
}

export interface SelectionRewriteHostProps {
  readonly text: string;
  readonly selection: CanvasTextSelectionRange | null;
  readonly canDispatchRealRewrite: boolean;
  readonly isSampleMode: boolean;
  readonly onApplyRangeReplacement: (
    range: CanvasTextSelectionRange,
    replacementText: string,
  ) => void;
}

export type FirstUseSelectionRewriteSlot = (
  props: SelectionRewriteHostProps,
) => ReactNode;

export interface FirstUseNetworkMonitor {
  isOnline(): boolean;
  subscribe(listener: (online: boolean) => void): () => void;
}

export interface FirstUseClock {
  now(): number;
}

export const defaultFirstUseClock: FirstUseClock = {
  now: () => Date.now(),
};

export const browserFirstUseNetworkMonitor: FirstUseNetworkMonitor = {
  isOnline: () =>
    typeof navigator === "undefined" ? true : navigator.onLine !== false,
  subscribe: (listener) => {
    if (typeof window === "undefined") return () => {};
    const handleOnline = () => listener(true);
    const handleOffline = () => listener(false);
    window.addEventListener("online", handleOnline);
    window.addEventListener("offline", handleOffline);
    return () => {
      window.removeEventListener("online", handleOnline);
      window.removeEventListener("offline", handleOffline);
    };
  },
};
