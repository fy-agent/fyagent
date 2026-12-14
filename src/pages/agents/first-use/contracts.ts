import type { ReactNode } from "react";

import type {
  FirstUseClock,
  FirstUseNetworkMonitor,
  SelectionRewriteHostProps,
} from "../../../shared/features/workbench-task";

export {
  FIRST_USE_ENVIRONMENTS,
  FIRST_USE_PROBE_START_BUDGET_MS,
  WORKBENCH_REVIEW_BILLING_SOURCES,
  WORKBENCH_SOURCE_BILLING_SOURCES,
  WORKBENCH_TASK_ENVIRONMENTS,
  type CanvasTextSelectionRange,
  type FirstUseBillingSource,
  type FirstUseClock,
  type FirstUseDraftSnapshot,
  type FirstUseDraftStoragePort,
  type FirstUseEnvironmentState,
  type FirstUseInteractiveEvent,
  type FirstUseMetricEvent,
  type FirstUseMetricsSink,
  type FirstUseModelEndpointSummary,
  type FirstUseNetworkMonitor,
  type FirstUseProbePhase,
  type FirstUseRealTaskConfirmedEvent,
  type FirstUseSampleDemoEvent,
  type FirstUseTaskDeliveryPort,
  type FirstUseTaskDeliveryRequest,
  type FirstUseTaskDeliveryResult,
  type SelectionRewriteHostProps,
  type WorkbenchDraftClearRequest,
  type WorkbenchDraftClearResult,
  type WorkbenchDraftRecord,
  type WorkbenchDraftSaveRequest,
  type WorkbenchDraftSaveResult,
  type WorkbenchRealTaskConfirmedMetricRequest,
  type WorkbenchReview,
  type WorkbenchReviewAcknowledgeRequest,
  type WorkbenchReviewAcknowledgeResult,
  type WorkbenchReviewBillingSource,
  type WorkbenchSourceBillingSource,
  type WorkbenchSourceSummary,
  type WorkbenchTaskCompletedResult,
  type WorkbenchTaskEnvironment,
  type WorkbenchTaskLookupRequest,
  type WorkbenchTaskSubmitRequest,
} from "../../../shared/features/workbench-task";

export type FirstUseSelectionRewriteSlot = (
  props: SelectionRewriteHostProps,
) => ReactNode;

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
