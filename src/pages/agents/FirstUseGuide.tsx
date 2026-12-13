import {
  useCallback,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type SyntheticEvent,
} from "react";
import { useQueryClient } from "@tanstack/react-query";
import { useNavigate } from "react-router-dom";

import {
  useFeatures,
  useReportProjectEditing,
  useTaskScope,
} from "../../shared/features/provider";
import { TaskContextInspector } from "./first-use/TaskContextInspector";
import { useFirstUseObservation } from "./first-use/useFirstUseObservation";
import { useTaskContext } from "./first-use/useTaskContext";
import { featureKeys } from "../../shared/features/queries";
import type {
  AgentCatalogEntry,
  AgentCatalogId,
} from "../../shared/features/types";
import {
  extractRewriteErrorCode,
  isValidUuid,
  parseWorkbenchReviewResult,
  type RewriteError,
  type WorkbenchDraftRecord,
  type WorkbenchSourceSummary,
  type WorkbenchTaskEnvironment,
  type WorkbenchTaskPort,
} from "../../shared/features/workbench-task";
import { useFrontendReady } from "../../shared/platform/useFrontendReady";
import { Button } from "../../shared/ui/Button";
import { MethodsDialog } from "./methods/MethodsDialog";
import {
  isNonNilLowercaseUuid,
  type WorkbenchMethodUseRun,
} from "../../shared/features/workbench-methods";
import { ConfirmDialog, Dialog } from "../../shared/ui/Dialog";
import { Badge, InlineNotice, Spinner } from "../../shared/ui/primitives";
import { usePersistentVisibility } from "../../shared/ui/PersistentSurface";
import { usePersistentSearchParams } from "../../shared/ui/usePersistentSearchParams";
import {
  browserFirstUseNetworkMonitor,
  defaultFirstUseClock,
  type CanvasTextSelectionRange,
  type FirstUseBillingSource,
  type FirstUseClock,
  type FirstUseDraftSnapshot,
  type FirstUseDraftStoragePort,
  type FirstUseEnvironmentState,
  type FirstUseMetricEvent,
  type FirstUseMetricsSink,
  type FirstUseModelEndpointSummary,
  type FirstUseNetworkMonitor,
  type FirstUseProbePhase,
  type FirstUseSelectionRewriteSlot,
  type FirstUseTaskDeliveryPort,
  type FirstUseTaskDeliveryRequest,
  type FirstUseTaskDeliveryResult,
  type SelectionRewriteHostProps,
} from "./first-use/contracts";
import { FirstUseConnectDrawer } from "./first-use/FirstUseConnectDrawer";
import { FirstUseOfficialHandoff } from "./first-use/FirstUseOfficialHandoff";
import {
  inspectExistingAgentConfiguration,
  probeFirstUseEnvironment,
  type AgentConfigInspection,
  type FirstUseEnvironmentSnapshot,
} from "./first-use/probe";
import { FIRST_USE_SAMPLE_DEMOS } from "./first-use/samples";
import { SelectionRewriteDrawer } from "./first-use/SelectionRewriteDrawer";
import "./FirstUseGuide.css";

export type {
  AgentConfigInspection,
  CanvasTextSelectionRange,
  FirstUseBillingSource,
  FirstUseClock,
  FirstUseDraftSnapshot,
  FirstUseDraftStoragePort,
  FirstUseEnvironmentState,
  FirstUseMetricEvent,
  FirstUseMetricsSink,
  FirstUseModelEndpointSummary,
  FirstUseNetworkMonitor,
  FirstUseProbePhase,
  FirstUseSelectionRewriteSlot,
  FirstUseTaskDeliveryPort,
  FirstUseTaskDeliveryRequest,
  FirstUseTaskDeliveryResult,
  SelectionRewriteHostProps,
};

export type AgentConfigIntent = "keep" | "replace" | "inspect";

export interface AgentConfigureRequest {
  agentId: AgentCatalogId;
  intent: AgentConfigIntent;
  existingSummary?: string;
}

export type FirstUseGuideConfigureHandler = (
  request: AgentConfigureRequest,
) => void;

export interface FirstUseGuideProps {
  inWorkbench?: boolean;
  reviewTarget?: { id: string; kind: "task" | "rewrite" } | null;
  revisit?: boolean;
  entries: readonly AgentCatalogEntry[];
  onConfigure?: FirstUseGuideConfigureHandler;
  /** Optional delivery port override for isolated component tests. */
  taskDelivery?: FirstUseTaskDeliveryPort;
  /** Optional draft storage override for isolated component tests. Never writes to localStorage. */
  draftStorage?: FirstUseDraftStoragePort;
  /** Optional metadata-only AC-5E KPI sink. Never receives draft/output text or secrets. */
  metricsSink?: FirstUseMetricsSink;
  /** Clear React slot boundary for isolated in-canvas selection rewrite tests. */
  renderSelectionRewrite?: FirstUseSelectionRewriteSlot;
  /** Injectable network status monitor for deterministic offline verification. */
  networkMonitor?: FirstUseNetworkMonitor;
  /** Injectable clock for deterministic 300ms probe & AC-5E timing verification. */
  clock?: FirstUseClock;
}

type DismissalState = "idle" | "pending" | "error";
type NativeDraftReadState = "loading" | "loaded" | "failed";
type NativeReviewReadState = "loading" | "loaded" | "failed";

interface ClearDraftSnapshot {
  readonly expectedRevision: string | null;
  readonly draftText: string;
}

interface ExistingConfigState {
  entry: AgentCatalogEntry;
  status: "configured" | "unknown";
  summary?: string;
  message?: string;
}

interface PendingSendConfirmation {
  readonly source: WorkbenchSourceSummary;
  readonly promptText: string;
  readonly probeEpoch: number;
  readonly online: boolean;
  readonly sourceUpdated: boolean;
}

interface PendingVerificationState {
  readonly requestId: string;
  readonly modelLabel: string;
  readonly billingDisclosure: string;
  readonly agentId: AgentCatalogId;
  readonly billingSource: FirstUseBillingSource;
  readonly environment: FirstUseEnvironmentState;
  readonly interactiveAtMs: number;
  readonly lookupStatus: "idle" | "checking" | "not_found" | "error";
  readonly lookupMessage?: string;
  readonly fromNativePort: boolean;
}

interface RealTaskOutputState {
  readonly requestId: string;
  readonly outputText: string;
  readonly modelUsed: string;
  readonly billingDisclosure: string;
  readonly agentId: AgentCatalogId;
  readonly billingSource: FirstUseBillingSource;
  readonly environment: FirstUseEnvironmentState;
  readonly interactiveAtMs: number;
  readonly confirmed: boolean;
  readonly fromNativePort: boolean;
  readonly confirmedScope?: string | null;
}

const PHASE_BADGE_MAP: Readonly<
  Record<
    FirstUseProbePhase,
    { label: string; tone: "neutral" | "accent" | "warning" | "ok" | "danger" }
  >
> = {
  probing: { label: "探测中", tone: "accent" },
  ready: { label: "已就绪", tone: "ok" },
  missing_account: { label: "缺账号/模型", tone: "warning" },
  not_installed: { label: "未检测到已装软件", tone: "neutral" },
  offline: { label: "离线模式", tone: "warning" },
  unconfirmed: { label: "状态待确认", tone: "warning" },
};

const WORKBENCH_ERROR_COPY: Readonly<Record<RewriteError, string>> = {
  unsafe_input: "当前输入不满足安全发送条件，请检查正文后再试。",
  not_focused: "窗口已切换，本次未发送。请回到当前窗口后重新确认。",
  invalid_selection: "未能确认发送范围，请重新检查正文后再试。",
  too_long: "当前任务内容过长，请精简后再试。",
  stale: "本机来源状态已更新，请核对最新信息后重新确认发送。",
  expired: "本次发送确认已过期，请重新确认后再发送。",
  source_changed: "模型或计费来源已变化，已刷新最新来源，请重新确认后再发送。",
  unavailable: "当前暂无支持工作台直连发送的 Codex 来源，草稿已保留。",
  offline: "当前处于离线状态，请使用已核实的本机模型或先保存本地草稿。",
  needs_auth: "当前来源需要重新验证凭据或账号，草稿已保留，请先检查配置。",
  failed: "本次任务未能完成，草稿已保留，请检查模型连接后再试。",
  pending_verification:
    "上次请求结果暂未确认，为避免重复计费不会自动重发，请先查询或核对记录。",
  storage: "暂时无法确认本机存储状态，当前内容已保留，请稍后重试。",
  invalid_result: "没有收到有效的模型回复，草稿已保留，请检查模型配置后再试。",
};

function isValidDraftRecord(value: unknown): value is WorkbenchDraftRecord {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    return false;
  }
  const record = value as { draft?: unknown; revision?: unknown };
  if (!("draft" in record) || !("revision" in record)) {
    return false;
  }
  if (record.draft === null) {
    return record.revision === null || isValidUuid(record.revision);
  }
  if (
    typeof record.draft !== "object" ||
    record.draft === null ||
    typeof (record.draft as { content?: unknown }).content !== "string"
  ) {
    return false;
  }
  return isValidUuid(record.revision);
}

function isBrowserPreviewRejection(error: unknown): boolean {
  return (
    error instanceof Error &&
    error.message === "此操作仅在 FyAgent 桌面应用中可用"
  );
}

function sourcesDiffer(
  a: WorkbenchSourceSummary | null,
  b: WorkbenchSourceSummary | null,
): boolean {
  if (a === b) return false;
  if (!a || !b) return true;
  return (
    a.revision !== b.revision ||
    a.agentId !== b.agentId ||
    a.billingSource !== b.billingSource ||
    a.modelId !== b.modelId ||
    a.baseUrl !== b.baseUrl ||
    a.isLocalModel !== b.isLocalModel ||
    a.billingDisclosure !== b.billingDisclosure
  );
}

function applyRangeEdit(
  source: string,
  start: number,
  end: number,
  replacement: string,
): string {
  const safeStart = Math.max(0, Math.min(source.length, start));
  const safeEnd = Math.max(safeStart, Math.min(source.length, end));
  return `${source.slice(0, safeStart)}${replacement}${source.slice(safeEnd)}`;
}

export function FirstUseGuide({
  entries,
  inWorkbench = false,
  reviewTarget,
  revisit = false,
  onConfigure,
  taskDelivery,
  draftStorage,
  metricsSink,
  renderSelectionRewrite: SelectionSlot,
  networkMonitor = browserFirstUseNetworkMonitor,
  clock = defaultFirstUseClock,
}: FirstUseGuideProps) {
  const { ports } = useFeatures();
  const queryClient = useQueryClient();
  const navigate = useNavigate();
  const visible = usePersistentVisibility();
  const { setSearchParams } = usePersistentSearchParams();
  useFrontendReady();

  const requiresNativeReview =
    !taskDelivery && ports.workbenchTask.isProjectBound === true;

  const guideId = useId();
  const headingRef = useRef<HTMLHeadingElement>(null);
  const sendOriginRef = useRef<HTMLButtonElement>(null);
  const confirmationTitle = useRef<HTMLHeadingElement>(null);
  const originRef = useRef<HTMLElement | null>(null);
  const rewriteOriginRef = useRef<HTMLElement | null>(null);
  const clearDraftOriginRef = useRef<HTMLElement | null>(null);
  const methodsOriginRef = useRef<HTMLElement | null>(null);
  const mountedRef = useRef(true);
  const visibleRef = useRef(visible);
  const windowFocusedRef = useRef(true);
  const dismissalRef = useRef<DismissalState>("idle");
  const selectingRef = useRef(false);
  const submittingRef = useRef(false);
  const preparingSendRef = useRef(false);
  const draftBusyRef = useRef(false);
  const draftReadStateRef = useRef<NativeDraftReadState>("loading");
  const draftRevisionRef = useRef<string | null>(null);
  const draftLoadSeqRef = useRef(0);
  const clearDraftSnapshotRef = useRef<ClearDraftSnapshot | null>(null);
  const workbenchTaskRef = useRef(ports.workbenchTask);
  const workbenchPortEpochRef = useRef(0);
  const reviewReadSeqRef = useRef(0);
  const taskMutationSeqRef = useRef(0);
  const lastReviewedPortRef = useRef<WorkbenchTaskPort | null>(null);
  const reviewWasVisibleRef = useRef(visible);
  const reviewReadStateRef = useRef<NativeReviewReadState>(
    requiresNativeReview ? "loading" : "loaded",
  );
  const pendingVerificationRef = useRef<PendingVerificationState | null>(null);
  const realResultRef = useRef<RealTaskOutputState | null>(null);
  const checkingPendingResultRef = useRef(false);
  const acknowledgingPendingRef = useRef(false);
  const confirmingResultRef = useRef(false);
  const probeEpochRef = useRef(0);
  const interactiveAtRef = useRef<number | null>(null);
  const interactiveLoggedRef = useRef(false);
  const draftDirtyRef = useRef(false);
  const draftRef = useRef("");
  const isOnlineRef = useRef(networkMonitor.isOnline());
  const nativeSourceRef = useRef<WorkbenchSourceSummary | null>(null);
  const pendingConfirmationRef = useRef<PendingSendConfirmation | null>(null);
  const wasVisibleRef = useRef(visible);

  const [dismissal, setDismissal] = useState<DismissalState>("idle");
  const [checkingAgentId, setCheckingAgentId] = useState<AgentCatalogId | null>(
    null,
  );
  const [existingConfigState, setExistingConfigState] =
    useState<ExistingConfigState | null>(null);

  const [isOnline, setIsOnline] = useState<boolean>(() =>
    networkMonitor.isOnline(),
  );
  const [isProbing, setIsProbing] = useState<boolean>(true);
  const [probeSnapshot, setProbeSnapshot] =
    useState<FirstUseEnvironmentSnapshot | null>(null);
  const [nativeSource, setNativeSource] =
    useState<WorkbenchSourceSummary | null>(null);
  const [awaitingInstallReturn, setAwaitingInstallReturn] = useState(false);

  const [draft, setDraft] = useState("");
  const [savedText, setSavedText] = useState("");
  const [hasSavedDraft, setHasSavedDraft] = useState(false);
  const [draftBusy, setDraftBusy] = useState(false);
  const [draftReadState, setDraftReadState] =
    useState<NativeDraftReadState>("loading");
  const [draftNeedsReload, setDraftNeedsReload] = useState(false);
  const [clearDraftSnapshot, setClearDraftSnapshot] =
    useState<ClearDraftSnapshot | null>(null);
  const [draftNotice, setDraftNotice] = useState<{
    tone: "info" | "warning" | "error";
    text: string;
  } | null>(null);
  const [preferredAgentId, setPreferredAgentId] =
    useState<AgentCatalogId | null>(null);

  const [connectDrawerOpen, setConnectDrawerOpen] = useState(false);
  const [rewriteOpen, setRewriteOpen] = useState(false);
  const [showSampleDemo, setShowSampleDemo] = useState(false);
  const [activeSampleId, setActiveSampleId] = useState<string>(
    FIRST_USE_SAMPLE_DEMOS[0]!.id,
  );

  const [preparingSend, setPreparingSend] = useState(false);
  const [pendingConfirmation, setPendingConfirmation] =
    useState<PendingSendConfirmation | null>(null);
  const [reviewReadState, setReviewReadState] = useState<NativeReviewReadState>(
    () => (requiresNativeReview ? "loading" : "loaded"),
  );
  const [reviewNotice, setReviewNotice] = useState<string | null>(null);
  const [pendingVerification, setPendingVerification] =
    useState<PendingVerificationState | null>(null);
  const [checkingPendingResult, setCheckingPendingResult] = useState(false);
  const [acknowledgingPending, setAcknowledgingPending] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [confirmingResult, setConfirmingResult] = useState(false);
  const [deliveryNotice, setDeliveryNotice] = useState<{
    tone: "info" | "warning" | "error";
    text: string;
  } | null>(null);
  const [realResult, setRealResult] = useState<RealTaskOutputState | null>(
    null,
  );
  const [selection, setSelection] = useState<CanvasTextSelectionRange | null>(
    null,
  );

  const taskScope = useTaskScope();
  const taskScopeRef = useRef(taskScope);
  useEffect(() => {
    taskScopeRef.current = taskScope;
  }, [taskScope]);
  const methodRun = useRef<(WorkbenchMethodUseRun & { scope: string }) | null>(
    null,
  );
  useEffect(() => {
    if (
      !visible ||
      methodRun.current?.scope !== taskScope ||
      methodRun.current?.text !== draft
    )
      methodRun.current = null;
  }, [taskScope, draft, visible]);
  const context = useTaskContext(
    pendingConfirmation,
    taskDelivery ? null : taskScope,
  );
  const needsContext = taskScope !== null && !taskDelivery;
  const firstUseObservation = useFirstUseObservation({
    port: ports.workbenchTask,
    taskScope,
    revisit,
    visible,
    hasInjectedTaskDelivery: Boolean(taskDelivery),
    interactiveAtRef,
  });
  const appliedReview = useRef<typeof reviewTarget>(null);
  const reviewTargetRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!visible || !reviewTarget || appliedReview.current === reviewTarget)
      return;
    if (reviewTarget.kind === "task") {
      if (pendingVerification?.requestId !== reviewTarget.id) return;
      appliedReview.current = reviewTarget;
      reviewTargetRef.current?.focus();
      return;
    }
    let live = true;
    void ports.workbenchTask.selectionRewrite.read().then(
      (snapshot) => {
        if (!live) return;
        appliedReview.current = reviewTarget;
        if (snapshot.pendingId === reviewTarget.id) setRewriteOpen(true);
        else
          setDeliveryNotice({
            tone: "info",
            text: "改写状态已有变化，请返回项目刷新。",
          });
      },
      () => {
        if (live)
          setDeliveryNotice({
            tone: "warning",
            text: "暂时无法读取上次改写，请返回项目刷新。",
          });
      },
    );
    return () => {
      live = false;
    };
  }, [visible, reviewTarget, pendingVerification, ports.workbenchTask]);

  const updatePendingConfirmation = useCallback(
    (next: PendingSendConfirmation | null) => {
      pendingConfirmationRef.current = next;
      if (mountedRef.current) {
        setPendingConfirmation(next);
      }
    },
    [],
  );

  const updateDraftReadState = useCallback((next: NativeDraftReadState) => {
    draftReadStateRef.current = next;
    if (mountedRef.current) {
      setDraftReadState(next);
    }
  }, []);

  const updateReviewReadState = useCallback((next: NativeReviewReadState) => {
    reviewReadStateRef.current = next;
    if (mountedRef.current) {
      setReviewReadState(next);
    }
  }, []);

  const updateClearDraftSnapshot = useCallback(
    (next: ClearDraftSnapshot | null) => {
      clearDraftSnapshotRef.current = next;
      if (mountedRef.current) {
        setClearDraftSnapshot(next);
      }
    },
    [],
  );

  const updatePendingVerification = useCallback(
    (next: PendingVerificationState | null) => {
      pendingVerificationRef.current = next;
      if (mountedRef.current) {
        setPendingVerification(next);
      }
    },
    [],
  );

  const updateRealResult = useCallback(
    (
      next:
        | RealTaskOutputState
        | null
        | ((current: RealTaskOutputState | null) => RealTaskOutputState | null),
    ) => {
      const resolved =
        typeof next === "function" ? next(realResultRef.current) : next;
      realResultRef.current = resolved;
      if (mountedRef.current) {
        setRealResult(resolved);
      }
    },
    [],
  );

  const updateNativeSource = useCallback(
    (next: WorkbenchSourceSummary | null) => {
      const changed = sourcesDiffer(nativeSourceRef.current, next);
      nativeSourceRef.current = next;
      if (mountedRef.current) {
        setNativeSource(next);
      }
      if (changed && pendingConfirmationRef.current !== null) {
        updatePendingConfirmation(null);
        if (mountedRef.current) {
          setDeliveryNotice({
            tone: "warning",
            text: "模型或计费来源已变更，请重新确认后再发送。",
          });
        }
      }
      return changed;
    },
    [updatePendingConfirmation],
  );

  useReportProjectEditing(
    guideId,
    draftBusy || submitting || (draft !== savedText && draft.length > 0),
  );
  const isPending = dismissal === "pending" || checkingAgentId !== null;
  const phase: FirstUseProbePhase =
    probeSnapshot === null
      ? "probing"
      : !isOnline
        ? "offline"
        : nativeSource !== null || probeSnapshot.readyEndpoints.length > 0
          ? "ready"
          : probeSnapshot.phase;

  const directDispatchSource: WorkbenchSourceSummary | null =
    nativeSource !== null && (isOnline || nativeSource.isLocalModel)
      ? nativeSource
      : null;

  const probedReadyEndpoints = useMemo<
    readonly FirstUseModelEndpointSummary[]
  >(() => {
    if (!probeSnapshot) return [];
    if (!isOnline) return probeSnapshot.localReadyEndpoints;
    return probeSnapshot.readyEndpoints;
  }, [isOnline, probeSnapshot]);

  const otherReadyEndpoints = useMemo<
    readonly FirstUseModelEndpointSummary[]
  >(() => {
    if (directDispatchSource === null) return probedReadyEndpoints;
    return probedReadyEndpoints.filter(
      (endpoint) => endpoint.agentId !== directDispatchSource.agentId,
    );
  }, [directDispatchSource, probedReadyEndpoints]);

  const readyCatalogEntries = useMemo(() => {
    if (!probeSnapshot) return [];
    const ids = new Set(
      probeSnapshot.readyEndpoints.map((item) => item.agentId),
    );
    return entries.filter((entry) => ids.has(entry.id));
  }, [entries, probeSnapshot]);

  const activeSample =
    FIRST_USE_SAMPLE_DEMOS.find((item) => item.id === activeSampleId) ??
    FIRST_USE_SAMPLE_DEMOS[0]!;

  const emitMetric = useCallback(
    (event: FirstUseMetricEvent) => {
      if (!metricsSink) return;
      try {
        void Promise.resolve(metricsSink.record(event)).catch(() => undefined);
      } catch {
        // Telemetry failures must never disrupt the user's task canvas.
      }
    },
    [metricsSink],
  );

  const loadNativeReview = useCallback(
    async (options?: { force?: boolean }) => {
      if (!mountedRef.current) return;
      const activePort = ports.workbenchTask;
      const needsReview = !taskDelivery && activePort.isProjectBound === true;
      if (!needsReview) {
        reviewReadSeqRef.current += 1;
        updateReviewReadState("loaded");
        if (mountedRef.current) setReviewNotice(null);
        return;
      }
      if (
        !options?.force &&
        (submittingRef.current ||
          acknowledgingPendingRef.current ||
          confirmingResultRef.current ||
          checkingPendingResultRef.current)
      ) {
        return;
      }

      const portEpoch = workbenchPortEpochRef.current;
      const seq = ++reviewReadSeqRef.current;
      const startMutationSeq = taskMutationSeqRef.current;
      updateReviewReadState("loading");
      if (mountedRef.current) setReviewNotice(null);

      try {
        const rawReview = await activePort.readReview();
        if (
          !mountedRef.current ||
          portEpoch !== workbenchPortEpochRef.current ||
          seq !== reviewReadSeqRef.current ||
          taskMutationSeqRef.current !== startMutationSeq ||
          submittingRef.current ||
          acknowledgingPendingRef.current ||
          confirmingResultRef.current ||
          checkingPendingResultRef.current
        ) {
          return;
        }
        const parsed = parseWorkbenchReviewResult(rawReview);
        if (!parsed.ok) {
          throw parsed.error;
        }
        const review = parsed.value;
        updateReviewReadState("loaded");
        setReviewNotice(null);

        if (review === null) {
          updatePendingVerification(null);
          if (
            realResultRef.current !== null &&
            realResultRef.current.fromNativePort &&
            !realResultRef.current.confirmed
          ) {
            updateRealResult(null);
          }
          return;
        }

        updatePendingConfirmation(null);
        if (review.completed === null) {
          updateRealResult((current) => {
            if (!current) return null;
            if (current.fromNativePort && !current.confirmed) return null;
            return current.confirmedScope
              ? { ...current, confirmedScope: null }
              : current;
          });
          const existing = pendingVerificationRef.current;
          updatePendingVerification({
            requestId: review.requestId,
            modelLabel: review.modelLabel,
            billingDisclosure: review.billingDisclosure,
            agentId: review.agentId,
            billingSource: review.billingSource,
            environment: review.environment,
            interactiveAtMs: review.interactiveAtMs,
            lookupStatus:
              existing?.requestId === review.requestId
                ? existing.lookupStatus === "checking"
                  ? "idle"
                  : existing.lookupStatus
                : "idle",
            lookupMessage:
              existing?.requestId === review.requestId
                ? existing.lookupMessage
                : undefined,
            fromNativePort: true,
          });
          return;
        }

        updatePendingVerification(null);
        updateRealResult({
          requestId: review.requestId,
          outputText: review.completed.outputText,
          modelUsed: review.completed.modelUsed,
          billingDisclosure: review.completed.billingDisclosure,
          agentId: review.agentId,
          billingSource: review.billingSource,
          environment: review.environment,
          interactiveAtMs: review.interactiveAtMs,
          confirmed: false,
          fromNativePort: true,
        });
      } catch (error: unknown) {
        if (
          !mountedRef.current ||
          portEpoch !== workbenchPortEpochRef.current ||
          seq !== reviewReadSeqRef.current ||
          taskMutationSeqRef.current !== startMutationSeq ||
          submittingRef.current ||
          acknowledgingPendingRef.current ||
          confirmingResultRef.current ||
          checkingPendingResultRef.current
        ) {
          return;
        }
        updateReviewReadState("failed");
        if (!isBrowserPreviewRejection(error)) {
          setReviewNotice(
            "暂时无法核对上次任务状态，为避免重复计费暂不能发送，请重新检查。",
          );
        }
      }
    },
    [
      ports.workbenchTask,
      taskDelivery,
      updatePendingConfirmation,
      updatePendingVerification,
      updateRealResult,
      updateReviewReadState,
    ],
  );

  const runReadOnlyProbe = useCallback(
    async (onlineOverride?: boolean) => {
      if (!mountedRef.current) return;
      const effectiveOnline = onlineOverride ?? networkMonitor.isOnline();
      const epoch = ++probeEpochRef.current;
      const portEpoch = workbenchPortEpochRef.current;
      const probeToken = firstUseObservation.captureProbeToken();
      updatePendingConfirmation(null);
      if (mountedRef.current) setIsProbing(true);
      try {
        const [snapshot, source] = await Promise.all([
          probeFirstUseEnvironment(ports, entries, {
            isOnline: effectiveOnline,
            now: () => clock.now(),
          }),
          ports.workbenchTask.getSource().catch(() => null),
        ]);
        if (
          !mountedRef.current ||
          epoch !== probeEpochRef.current ||
          portEpoch !== workbenchPortEpochRef.current
        ) {
          return;
        }
        setProbeSnapshot(snapshot);
        updateNativeSource(source);
        const resolvedPhase: Exclude<FirstUseProbePhase, "probing"> =
          !snapshot.isOnline
            ? "offline"
            : source !== null || snapshot.readyEndpoints.length > 0
              ? "ready"
              : snapshot.phase;
        firstUseObservation.recordProbePhase(resolvedPhase, probeToken);
        if (snapshot.phase === "ready" || source !== null) {
          setAwaitingInstallReturn(false);
        }
      } finally {
        if (
          epoch === probeEpochRef.current &&
          portEpoch === workbenchPortEpochRef.current &&
          mountedRef.current
        ) {
          setIsProbing(false);
        }
      }
    },
    [
      clock,
      entries,
      firstUseObservation,
      networkMonitor,
      ports,
      updateNativeSource,
      updatePendingConfirmation,
    ],
  );

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      lastReviewedPortRef.current = null;
    };
  }, []);

  // Isolate task/review/draft state when switching to a different project-scoped workbenchTask port
  useEffect(() => {
    if (workbenchTaskRef.current === ports.workbenchTask) {
      return;
    }
    workbenchTaskRef.current = ports.workbenchTask;
    workbenchPortEpochRef.current += 1;
    reviewReadSeqRef.current += 1;
    taskMutationSeqRef.current += 1;
    probeEpochRef.current += 1;
    draftLoadSeqRef.current += 1;
    lastReviewedPortRef.current = null;

    submittingRef.current = false;
    preparingSendRef.current = false;
    checkingPendingResultRef.current = false;
    acknowledgingPendingRef.current = false;
    confirmingResultRef.current = false;
    draftBusyRef.current = false;
    draftRevisionRef.current = null;
    draftDirtyRef.current = false;
    draftRef.current = "";

    setSubmitting(false);
    setPreparingSend(false);
    setCheckingPendingResult(false);
    setAcknowledgingPending(false);
    setConfirmingResult(false);
    setDraftBusy(false);
    setDraft("");
    setSavedText("");
    setHasSavedDraft(false);
    setDraftNeedsReload(false);
    setDraftNotice(null);
    setSelection(null);
    updateClearDraftSnapshot(null);
    updatePendingConfirmation(null);
    updatePendingVerification(null);
    updateRealResult(null);
    setDeliveryNotice(null);
    setReviewNotice(null);
    updateReviewReadState(requiresNativeReview ? "loading" : "loaded");
  }, [
    ports.workbenchTask,
    requiresNativeReview,
    updateClearDraftSnapshot,
    updatePendingConfirmation,
    updatePendingVerification,
    updateRealResult,
    updateReviewReadState,
  ]);

  // Read persisted task review on initial visible mount, scope switch, and return from hidden
  useEffect(() => {
    const returnedToVisible = !reviewWasVisibleRef.current && visible;
    reviewWasVisibleRef.current = visible;

    if (!requiresNativeReview) {
      lastReviewedPortRef.current = null;
      reviewReadStateRef.current = "loaded";
      return;
    }
    if (!visible) {
      return;
    }
    const isInitialForPort =
      lastReviewedPortRef.current !== ports.workbenchTask;
    if (isInitialForPort || returnedToVisible) {
      lastReviewedPortRef.current = ports.workbenchTask;
      void loadNativeReview();
    }
  }, [
    loadNativeReview,
    ports.workbenchTask,
    requiresNativeReview,
    updateReviewReadState,
    visible,
  ]);

  useEffect(() => {
    draftRef.current = draft;
  }, [draft]);

  useEffect(() => {
    pendingConfirmationRef.current = pendingConfirmation;
  }, [pendingConfirmation]);

  useEffect(() => {
    visibleRef.current = visible;
    if (visible) {
      setDismissal(dismissalRef.current);
      headingRef.current?.focus({ preventScroll: true });
    } else {
      updatePendingConfirmation(null);
      setRewriteOpen(false);
      updateClearDraftSnapshot(null);
    }
  }, [updateClearDraftSnapshot, updatePendingConfirmation, visible]);

  // Initiate read-only environment probe synchronously on first visible mount (< 300ms budget)
  useEffect(() => {
    if (!visible) return;
    if (interactiveAtRef.current === null) {
      interactiveAtRef.current = clock.now();
    }
    const probeStartedAt = clock.now();
    if (!interactiveLoggedRef.current) {
      interactiveLoggedRef.current = true;
      emitMetric({
        type: "canvas_interactive",
        atMs: interactiveAtRef.current,
        probeStartedWithinMs: Math.max(
          0,
          probeStartedAt - interactiveAtRef.current,
        ),
      });
    }
    void runReadOnlyProbe(networkMonitor.isOnline());
  }, [clock, emitMetric, networkMonitor, runReadOnlyProbe, visible]);

  // Re-probe non-destructively when returning from another route (e.g. #512 source setup)
  useEffect(() => {
    const returnedToVisible = !wasVisibleRef.current && visible;
    wasVisibleRef.current = visible;
    if (returnedToVisible) {
      void runReadOnlyProbe(networkMonitor.isOnline());
    }
  }, [networkMonitor, runReadOnlyProbe, visible]);

  // Hydrate lossless native draft on mount (never localStorage)
  useEffect(() => {
    let active = true;
    const seq = ++draftLoadSeqRef.current;
    updateDraftReadState("loading");

    const load = async () => {
      try {
        if (draftStorage) {
          const snapshot = await draftStorage.loadDraft();
          if (
            !active ||
            !mountedRef.current ||
            seq !== draftLoadSeqRef.current
          ) {
            return;
          }
          draftRevisionRef.current = null;
          updateDraftReadState("loaded");
          setDraftNeedsReload(false);
          setHasSavedDraft(snapshot !== null && snapshot.content.length > 0);
          if (
            snapshot &&
            !draftDirtyRef.current &&
            snapshot.content.length > 0
          ) {
            draftRef.current = snapshot.content;
            setSavedText(snapshot.content);
            setDraft(snapshot.content);
          }
          if (snapshot?.preferredAgentId) {
            setPreferredAgentId(
              (current) => current ?? snapshot.preferredAgentId,
            );
          }
          return;
        }

        const record = await ports.workbenchTask.getDraft();
        if (!active || !mountedRef.current || seq !== draftLoadSeqRef.current) {
          return;
        }
        if (!isValidDraftRecord(record)) {
          throw "storage";
        }
        const snapshot = record.draft;
        setHasSavedDraft(snapshot !== null && snapshot.content.length > 0);
        if (snapshot?.preferredAgentId) {
          setPreferredAgentId(
            (current) => current ?? snapshot.preferredAgentId,
          );
        }
        if (
          snapshot !== null &&
          snapshot.content.length > 0 &&
          draftDirtyRef.current &&
          draftRef.current !== snapshot.content
        ) {
          draftRevisionRef.current = null;
          updateDraftReadState("failed");
          setDraftNeedsReload(true);
          setDraftNotice({
            tone: "warning",
            text: "检测到本机已有之前保存的草稿。为避免覆盖原内容，请先重新读取草稿。",
          });
          return;
        }
        draftRevisionRef.current = record.revision;
        updateDraftReadState("loaded");
        setDraftNeedsReload(false);
        if (snapshot && !draftDirtyRef.current && snapshot.content.length > 0) {
          draftRef.current = snapshot.content;
          setSavedText(snapshot.content);
          setDraft(snapshot.content);
        }
      } catch (error: unknown) {
        if (!active || !mountedRef.current || seq !== draftLoadSeqRef.current) {
          return;
        }
        draftRevisionRef.current = null;
        updateDraftReadState("failed");
        if (draftStorage || !isBrowserPreviewRejection(error)) {
          setDraftNeedsReload(true);
          setDraftNotice({
            tone: "warning",
            text: "暂时无法读取本机草稿。为避免覆盖原内容，请先重新读取草稿。",
          });
        }
      }
    };

    void load();
    return () => {
      active = false;
    };
  }, [draftStorage, ports.workbenchTask, updateDraftReadState]);

  // Subscribe to online/offline transitions
  useEffect(() => {
    return networkMonitor.subscribe((online) => {
      if (!mountedRef.current) return;
      isOnlineRef.current = online;
      setIsOnline(online);
      updatePendingConfirmation(null);
      void runReadOnlyProbe(online);
    });
  }, [networkMonitor, runReadOnlyProbe, updatePendingConfirmation]);

  // Track window focus & visibility to prevent out-of-focus / background dispatch and auto re-scan on return
  useEffect(() => {
    const handleBlur = () => {
      methodRun.current = null;
      windowFocusedRef.current = false;
      if (pendingConfirmationRef.current !== null) {
        updatePendingConfirmation(null);
        if (mountedRef.current) {
          setDeliveryNotice({
            tone: "warning",
            text: "窗口已切换，本次发送确认已取消，请回到当前窗口后重新确认。",
          });
        }
      }
    };
    const handleFocus = () => {
      windowFocusedRef.current = true;
      if (!mountedRef.current || !visibleRef.current) return;
      void runReadOnlyProbe(networkMonitor.isOnline());
    };
    const handleVisibilityChange = () => {
      if (document.visibilityState !== "visible") {
        if (pendingConfirmationRef.current !== null) {
          updatePendingConfirmation(null);
          if (mountedRef.current) {
            setDeliveryNotice({
              tone: "warning",
              text: "页面已切换，本次发送确认已取消，请回到当前页面后重新确认。",
            });
          }
        }
        return;
      }
      if (!mountedRef.current || !visibleRef.current) return;
      const shouldAutoRescan =
        awaitingInstallReturn ||
        phase === "not_installed" ||
        phase === "missing_account" ||
        phase === "unconfirmed";
      if (shouldAutoRescan) {
        void runReadOnlyProbe(networkMonitor.isOnline());
      }
    };
    window.addEventListener("blur", handleBlur);
    window.addEventListener("focus", handleFocus);
    document.addEventListener("visibilitychange", handleVisibilityChange);
    return () => {
      window.removeEventListener("blur", handleBlur);
      window.removeEventListener("focus", handleFocus);
      document.removeEventListener("visibilitychange", handleVisibilityChange);
    };
  }, [
    awaitingInstallReturn,
    networkMonitor,
    phase,
    runReadOnlyProbe,
    updatePendingConfirmation,
  ]);

  const publishDismissal = (nextState: DismissalState) => {
    dismissalRef.current = nextState;
    if (mountedRef.current && visibleRef.current) setDismissal(nextState);
  };

  const dismiss = async (destination?: string) => {
    if (
      !mountedRef.current ||
      !visibleRef.current ||
      dismissalRef.current === "pending"
    ) {
      return;
    }
    setExistingConfigState(null);
    setConnectDrawerOpen(false);
    setRewriteOpen(false);
    updateClearDraftSnapshot(null);
    updatePendingConfirmation(null);
    publishDismissal("pending");
    try {
      await queryClient.cancelQueries({ queryKey: featureKeys.firstUseGuide });
      const state = await ports.settings.dismissFirstUseGuide();
      const shouldNavigate = mountedRef.current && visibleRef.current;
      // Native persistence remains authoritative even if this route is hidden.
      queryClient.setQueryData(featureKeys.firstUseGuide, state);
      publishDismissal("idle");
      if (shouldNavigate && destination) {
        navigate(destination);
      }
    } catch {
      // Reconcile a hidden failure on return without updating a hidden page.
      publishDismissal("error");
    }
  };

  const enterAgent = useCallback(
    async (
      agentId: AgentCatalogId,
      intent: AgentConfigIntent,
      existingSummary?: string,
    ) => {
      if (
        !mountedRef.current ||
        !visibleRef.current ||
        (dismissalRef.current as DismissalState) === "pending"
      ) {
        return;
      }
      if (intent === "keep") {
        publishDismissal("pending");
        try {
          await queryClient.cancelQueries({
            queryKey: featureKeys.firstUseGuide,
          });
          const state = await ports.settings.dismissFirstUseGuide();
          const shouldContinue = mountedRef.current && visibleRef.current;
          publishDismissal("idle");
          if (shouldContinue) {
            if (onConfigure) {
              onConfigure({ agentId, intent, existingSummary });
            } else {
              setSearchParams({ target: agentId, section: "models", intent });
            }
          }
          queryClient.setQueryData(featureKeys.firstUseGuide, state);
          return;
        } catch {
          publishDismissal("error");
          return;
        }
      }
      if (onConfigure) {
        onConfigure({ agentId, intent, existingSummary });
      } else {
        setSearchParams(
          intent === "inspect"
            ? { target: agentId }
            : { target: agentId, section: "models", intent },
        );
      }
    },
    [onConfigure, ports.settings, queryClient, setSearchParams],
  );

  const handleInspectAndConfigure = async (entry: AgentCatalogEntry) => {
    if (
      selectingRef.current ||
      !mountedRef.current ||
      !visibleRef.current ||
      dismissalRef.current === "pending" ||
      checkingAgentId !== null
    ) {
      return;
    }
    selectingRef.current = true;
    setCheckingAgentId(entry.id);
    try {
      const result = await inspectExistingAgentConfiguration(ports, entry.id);
      if (
        !mountedRef.current ||
        !visibleRef.current ||
        (dismissalRef.current as DismissalState) === "pending"
      ) {
        return;
      }
      setConnectDrawerOpen(false);
      if (result.status === "configured") {
        setExistingConfigState({
          entry,
          status: "configured",
          summary: result.summary,
        });
        return;
      }
      if (result.status === "unknown") {
        setExistingConfigState({
          entry,
          status: "unknown",
          message: result.message,
        });
        return;
      }
      await enterAgent(entry.id, "replace");
    } finally {
      selectingRef.current = false;
      if (mountedRef.current) setCheckingAgentId(null);
    }
  };

  const handleReloadLocalDraft = async () => {
    if (draftBusyRef.current || !mountedRef.current || !visibleRef.current) {
      return;
    }
    const portEpoch = workbenchPortEpochRef.current;
    draftBusyRef.current = true;
    setDraftBusy(true);
    updateClearDraftSnapshot(null);
    const seq = ++draftLoadSeqRef.current;

    try {
      let snapshot: FirstUseDraftSnapshot | null;
      let nextRevision: string | null = null;
      if (draftStorage) {
        snapshot = await draftStorage.loadDraft();
      } else {
        const record = await ports.workbenchTask.getDraft();
        if (!isValidDraftRecord(record)) {
          throw "storage";
        }
        snapshot = record.draft;
        nextRevision = record.revision;
      }
      if (
        !mountedRef.current ||
        seq !== draftLoadSeqRef.current ||
        portEpoch !== workbenchPortEpochRef.current
      ) {
        return;
      }
      draftRevisionRef.current = nextRevision;
      updateDraftReadState("loaded");
      setDraftNeedsReload(false);
      setHasSavedDraft(snapshot !== null && snapshot.content.length > 0);
      if (snapshot !== null) {
        draftDirtyRef.current = false;
        draftRef.current = snapshot.content;
        setSavedText(snapshot.content);
        setDraft(snapshot.content);
        setSelection(null);
        updatePendingConfirmation(null);
        if (snapshot.preferredAgentId) {
          setPreferredAgentId(snapshot.preferredAgentId);
        }
        setDraftNotice({
          tone: "info",
          text: "已重新读取本机最新草稿。",
        });
      } else {
        setDraftNotice({
          tone: "info",
          text:
            draftRef.current.length > 0
              ? "本机暂无已保存草稿，当前输入已保留，现在可以保存。"
              : "本机暂无已保存草稿。",
        });
      }
    } catch {
      if (!mountedRef.current || portEpoch !== workbenchPortEpochRef.current) {
        return;
      }
      setDraftNeedsReload(true);
      setDraftNotice({
        tone: "warning",
        text: "暂时无法读取本机草稿，当前内容已保留，请稍后重试。",
      });
    } finally {
      if (portEpoch === workbenchPortEpochRef.current) {
        draftBusyRef.current = false;
        if (mountedRef.current) setDraftBusy(false);
      }
    }
  };

  const handleSaveLocalDraft = async () => {
    if (draftBusyRef.current || !mountedRef.current || !visibleRef.current) {
      return;
    }
    if (draftReadStateRef.current !== "loaded") {
      setDraftNeedsReload(true);
      setDraftNotice({
        tone: "warning",
        text: "尚未成功读取本机草稿，为避免覆盖原内容，请先重新读取草稿。",
      });
      return;
    }
    if (!draft.trim()) {
      setDraftNotice({
        tone: "info",
        text: "请先输入任务内容，再保存本地草稿。",
      });
      return;
    }
    const portEpoch = workbenchPortEpochRef.current;
    draftBusyRef.current = true;
    setDraftBusy(true);
    const expectedRevision = draftRevisionRef.current;
    const payload: FirstUseDraftSnapshot = {
      content: draft,
      updatedAtMs: clock.now(),
      preferredAgentId: directDispatchSource?.agentId ?? preferredAgentId,
    };
    try {
      if (draftStorage) {
        await draftStorage.saveDraft(payload);
        const readback = await draftStorage.loadDraft();
        if (
          !mountedRef.current ||
          portEpoch !== workbenchPortEpochRef.current
        ) {
          return;
        }
        if (
          !readback ||
          readback.content !== payload.content ||
          readback.preferredAgentId !== payload.preferredAgentId
        ) {
          setDraftNotice({
            tone: "error",
            text: "未能确认草稿已保存，当前输入已保留，请重试。",
          });
          return;
        }
        setSavedText(payload.content);
        setHasSavedDraft(true);
        setDraftNeedsReload(false);
        setDraftNotice({
          tone: "info",
          text: "草稿已保存到本机，不写入浏览器缓存或云端。",
        });
        return;
      }

      const saved = await ports.workbenchTask.saveDraft({
        expectedRevision,
        draft: payload,
      });
      if (!mountedRef.current || portEpoch !== workbenchPortEpochRef.current) {
        return;
      }
      if (
        !isValidDraftRecord(saved) ||
        saved.draft === null ||
        !isValidUuid(saved.revision) ||
        saved.draft.content !== payload.content ||
        saved.draft.preferredAgentId !== payload.preferredAgentId
      ) {
        setDraftNotice({
          tone: "error",
          text: "未能确认草稿已保存，当前输入已保留，请重试。",
        });
        return;
      }
      setSavedText(payload.content);
      draftRevisionRef.current = saved.revision;
      setHasSavedDraft(true);
      setDraftNeedsReload(false);
      setDraftNotice({
        tone: "info",
        text: "草稿已保存到本机，不写入浏览器缓存或云端。",
      });
    } catch (error: unknown) {
      if (!mountedRef.current || portEpoch !== workbenchPortEpochRef.current) {
        return;
      }
      if (extractRewriteErrorCode(error) === "stale") {
        setDraftNeedsReload(true);
        setDraftNotice({
          tone: "warning",
          text: "本机草稿已有更新，本次未覆盖。当前输入已保留，可重新读取最新草稿。",
        });
        return;
      }
      setDraftNotice({
        tone: "error",
        text: "未能确认草稿已保存，当前输入已保留，请重试。",
      });
    } finally {
      if (portEpoch === workbenchPortEpochRef.current) {
        draftBusyRef.current = false;
        if (mountedRef.current) setDraftBusy(false);
      }
    }
  };

  const handleOpenClearDraftDialog = (trigger: HTMLElement | null) => {
    if (draftBusyRef.current || !mountedRef.current || !visibleRef.current) {
      return;
    }
    if (draftReadStateRef.current !== "loaded") {
      setDraftNeedsReload(true);
      setDraftNotice({
        tone: "warning",
        text: "尚未成功读取本机草稿，为避免误删原内容，请先重新读取草稿。",
      });
      return;
    }
    clearDraftOriginRef.current = trigger;
    updateClearDraftSnapshot({
      expectedRevision: draftRevisionRef.current,
      draftText: draftRef.current,
    });
  };

  const handleConfirmClearDraft = async () => {
    const target = clearDraftSnapshotRef.current;
    if (
      !target ||
      draftBusyRef.current ||
      !mountedRef.current ||
      !visibleRef.current
    ) {
      return;
    }
    if (draftReadStateRef.current !== "loaded") {
      updateClearDraftSnapshot(null);
      setDraftNeedsReload(true);
      setDraftNotice({
        tone: "warning",
        text: "尚未成功读取本机草稿，本次未清空，请先重新读取草稿。",
      });
      return;
    }
    if (!draftStorage && draftRevisionRef.current !== target.expectedRevision) {
      updateClearDraftSnapshot(null);
      setDraftNeedsReload(true);
      setDraftNotice({
        tone: "warning",
        text: "本机草稿已有新版本，本次未清空。当前内容已保留，可重新读取最新草稿。",
      });
      return;
    }
    const portEpoch = workbenchPortEpochRef.current;
    draftBusyRef.current = true;
    setDraftBusy(true);
    try {
      if (draftStorage) {
        await draftStorage.clearDraft();
        const readback = await draftStorage.loadDraft();
        if (
          !mountedRef.current ||
          portEpoch !== workbenchPortEpochRef.current
        ) {
          return;
        }
        if (readback !== null) {
          updateClearDraftSnapshot(null);
          setDraftNotice({
            tone: "error",
            text: "未能确认清空本地草稿，当前编辑内容已保留，请重试。",
          });
          return;
        }
        setHasSavedDraft(false);
        setDraftNeedsReload(false);
        updateClearDraftSnapshot(null);
        setSavedText("");
        if (draftRef.current === target.draftText) {
          draftDirtyRef.current = false;
          draftRef.current = "";
          setDraft("");
          setSelection(null);
          updatePendingConfirmation(null);
        }
        setDraftNotice({
          tone: "info",
          text: "已清空本机草稿。",
        });
        return;
      }

      const cleared = await ports.workbenchTask.clearDraft({
        expectedRevision: target.expectedRevision,
      });
      if (!mountedRef.current || portEpoch !== workbenchPortEpochRef.current) {
        return;
      }
      if (
        !isValidDraftRecord(cleared) ||
        cleared.draft !== null ||
        !isValidUuid(cleared.revision)
      ) {
        updateClearDraftSnapshot(null);
        setDraftNotice({
          tone: "error",
          text: "未能确认清空本地草稿，当前编辑内容已保留，请重试。",
        });
        return;
      }
      setSavedText("");
      draftRevisionRef.current = cleared.revision;
      setHasSavedDraft(false);
      setDraftNeedsReload(false);
      updateClearDraftSnapshot(null);
      if (draftRef.current === target.draftText) {
        draftDirtyRef.current = false;
        draftRef.current = "";
        setDraft("");
        setSelection(null);
        updatePendingConfirmation(null);
      }
      setDraftNotice({
        tone: "info",
        text: "已清空本机草稿。",
      });
    } catch (error: unknown) {
      if (!mountedRef.current || portEpoch !== workbenchPortEpochRef.current) {
        return;
      }
      updateClearDraftSnapshot(null);
      if (extractRewriteErrorCode(error) === "stale") {
        setDraftNeedsReload(true);
        setDraftNotice({
          tone: "warning",
          text: "本机草稿已有新版本，本次未清空。当前内容已保留，可重新读取最新草稿。",
        });
        return;
      }
      setDraftNotice({
        tone: "error",
        text: "未能确认清空本地草稿，当前编辑内容已保留，请重试。",
      });
    } finally {
      if (portEpoch === workbenchPortEpochRef.current) {
        draftBusyRef.current = false;
        if (mountedRef.current) setDraftBusy(false);
      }
    }
  };

  const handleRetryReadReview = async () => {
    if (
      reviewReadStateRef.current === "loading" ||
      submittingRef.current ||
      acknowledgingPendingRef.current ||
      confirmingResultRef.current ||
      checkingPendingResultRef.current ||
      !mountedRef.current ||
      !visibleRef.current
    ) {
      return;
    }
    await loadNativeReview();
  };

  const handlePrepareSubmitTask = async () => {
    if (
      submittingRef.current ||
      preparingSendRef.current ||
      confirmingResultRef.current ||
      acknowledgingPendingRef.current ||
      checkingPendingResultRef.current ||
      workbenchTaskRef.current !== ports.workbenchTask ||
      !mountedRef.current ||
      !visibleRef.current ||
      isProbing
    ) {
      return;
    }
    if (requiresNativeReview && reviewReadStateRef.current !== "loaded") {
      return;
    }
    if (
      !windowFocusedRef.current ||
      (typeof document !== "undefined" &&
        document.visibilityState !== "visible")
    ) {
      setDeliveryNotice({
        tone: "warning",
        text: "窗口或页面未处于活动状态，请回到当前窗口后再试。",
      });
      return;
    }
    if (pendingVerificationRef.current !== null) {
      setDeliveryNotice({
        tone: "warning",
        text: "请先核对上一笔待确认请求，再发起新的发送。",
      });
      return;
    }
    const snapshotPrompt = draft;
    if (!snapshotPrompt.trim()) {
      setDeliveryNotice({
        tone: "info",
        text: "请先输入你想交给 AI 处理的真实任务内容。",
      });
      return;
    }
    if (!directDispatchSource) {
      setDeliveryNotice({
        tone: "warning",
        text: !isOnline
          ? "当前处于离线状态且未检测到已核实的本机模型，请先保存本地草稿或接通本机模型。"
          : "第一期工作台内直接发送仅支持已核实的 Codex 自有密钥、自定义网关或本机模型端点；当前暂不可直接发送。",
      });
      return;
    }

    firstUseObservation.notifyRealTaskIntent();

    preparingSendRef.current = true;
    setPreparingSend(true);
    setDeliveryNotice(null);
    const portEpoch = workbenchPortEpochRef.current;
    const startEpoch = probeEpochRef.current;
    const snapshotOnline = isOnlineRef.current;

    try {
      const freshSource = await ports.workbenchTask
        .getSource()
        .catch(() => null);
      if (
        !mountedRef.current ||
        portEpoch !== workbenchPortEpochRef.current ||
        !visibleRef.current ||
        !windowFocusedRef.current ||
        (typeof document !== "undefined" &&
          document.visibilityState !== "visible")
      ) {
        return;
      }
      if (
        (requiresNativeReview && reviewReadStateRef.current !== "loaded") ||
        pendingVerificationRef.current !== null ||
        submittingRef.current ||
        confirmingResultRef.current ||
        acknowledgingPendingRef.current ||
        checkingPendingResultRef.current
      ) {
        return;
      }
      if (
        probeEpochRef.current !== startEpoch ||
        draftRef.current !== snapshotPrompt ||
        isOnlineRef.current !== snapshotOnline
      ) {
        setDeliveryNotice({
          tone: "warning",
          text: "页面状态或正文已变化，请重新点击发送并核对。",
        });
        return;
      }
      if (!freshSource) {
        updateNativeSource(null);
        setDeliveryNotice({
          tone: "warning",
          text: "当前工作台直连发送来源已不可用，请重新探测或检查 Codex 配置。",
        });
        return;
      }
      const changed = updateNativeSource(freshSource);
      if (!snapshotOnline && !freshSource.isLocalModel) {
        setDeliveryNotice({
          tone: "warning",
          text: "离线状态下不允许外发云端请求，请选择已核实的本机模型或先保存本地草稿。",
        });
        return;
      }
      updatePendingConfirmation({
        source: freshSource,
        promptText: snapshotPrompt,
        probeEpoch: startEpoch,
        online: snapshotOnline,
        sourceUpdated: changed,
      });
      if (changed) {
        setDeliveryNotice({
          tone: "warning",
          text: "模型或计费来源已变更，请确认下方最新信息后再发送。",
        });
      }
    } finally {
      if (portEpoch === workbenchPortEpochRef.current) {
        preparingSendRef.current = false;
        if (mountedRef.current) setPreparingSend(false);
      }
    }
  };

  const handleConfirmSubmitTask = async () => {
    if (
      needsContext &&
      (!context?.approval ||
        context.edit.subject !== pendingConfirmationRef.current)
    )
      return;
    const confirmation = pendingConfirmationRef.current;
    if (
      !confirmation ||
      submittingRef.current ||
      preparingSendRef.current ||
      confirmingResultRef.current ||
      acknowledgingPendingRef.current ||
      checkingPendingResultRef.current ||
      pendingVerificationRef.current !== null ||
      workbenchTaskRef.current !== ports.workbenchTask
    ) {
      return;
    }
    if (requiresNativeReview && reviewReadStateRef.current !== "loaded") {
      updatePendingConfirmation(null);
      return;
    }
    if (
      !mountedRef.current ||
      !visibleRef.current ||
      !windowFocusedRef.current ||
      (typeof document !== "undefined" &&
        document.visibilityState !== "visible")
    ) {
      updatePendingConfirmation(null);
      setDeliveryNotice({
        tone: "warning",
        text: "窗口或页面已切换，本次未发送。请回到当前窗口后重新确认。",
      });
      return;
    }
    if (isProbing || probeEpochRef.current !== confirmation.probeEpoch) {
      updatePendingConfirmation(null);
      setDeliveryNotice({
        tone: "warning",
        text: "探测状态已更新，请核对最新信息后重新确认发送。",
      });
      return;
    }
    if (
      draftRef.current !== confirmation.promptText ||
      !confirmation.promptText.trim()
    ) {
      updatePendingConfirmation(null);
      setDeliveryNotice({
        tone: "warning",
        text: "正文内容已修改，请重新确认后再发送。",
      });
      return;
    }
    if (
      isOnlineRef.current !== confirmation.online ||
      (!confirmation.online && !confirmation.source.isLocalModel)
    ) {
      updatePendingConfirmation(null);
      setDeliveryNotice({
        tone: "warning",
        text: "网络状态已变化，请重新确认后再发送。",
      });
      return;
    }
    if (
      !nativeSourceRef.current ||
      sourcesDiffer(nativeSourceRef.current, confirmation.source)
    ) {
      updatePendingConfirmation(null);
      setDeliveryNotice({
        tone: "warning",
        text: "模型或计费来源已变更，请重新确认后再发送。",
      });
      return;
    }

    const portEpoch = workbenchPortEpochRef.current;
    const activePort = ports.workbenchTask;
    firstUseObservation.notifyRealTaskIntent();
    updatePendingConfirmation(null);
    taskMutationSeqRef.current += 1;
    reviewReadSeqRef.current += 1;
    submittingRef.current = true;
    setSubmitting(true);
    setDeliveryNotice({
      tone: "info",
      text: "正在等待本机服务返回结果；请求发出后无法承诺撤回或取消。",
    });

    const requestId = crypto.randomUUID();
    const interactiveAtMs = interactiveAtRef.current ?? clock.now();
    const dispatchEnvironment: WorkbenchTaskEnvironment = !confirmation.online
      ? "offline"
      : "ready";
    let shouldRefreshReviewOnStale = false;

    try {
      if (taskDelivery) {
        const outcome = await taskDelivery.submitTask({
          requestId,
          promptText: confirmation.promptText,
          target: confirmation.source,
          explicitUserDispatch: true,
          offlineMode: !confirmation.online,
        });
        if (
          !mountedRef.current ||
          portEpoch !== workbenchPortEpochRef.current
        ) {
          return;
        }
        taskMutationSeqRef.current += 1;
        if (outcome.status === "completed") {
          updateRealResult({
            requestId,
            outputText: outcome.outputText,
            modelUsed: outcome.modelUsed,
            billingDisclosure: outcome.billingDisclosure,
            agentId: confirmation.source.agentId,
            billingSource: confirmation.source.billingSource,
            environment: dispatchEnvironment,
            interactiveAtMs,
            confirmed: false,
            fromNativePort: false,
          });
          setDeliveryNotice(null);
          return;
        }
        setDeliveryNotice({
          tone: outcome.status === "unavailable" ? "warning" : "error",
          text: outcome.userMessage,
        });
        return;
      }

      const method = methodRun.current;
      methodRun.current = null;
      const runToken =
        method &&
        method.scope === taskScope &&
        method.text === confirmation.promptText
          ? method.runToken
          : undefined;
      const completed = await activePort.submitTask({
        ...(context?.approval
          ? {
              context: runToken
                ? { ...context.approval, runToken }
                : context.approval,
            }
          : {}),
        requestId,
        promptText: confirmation.promptText,
        sourceRevision: confirmation.source.revision,
        explicitUserDispatch: true,
        interactiveAtMs,
        environment: dispatchEnvironment,
      });
      if (!mountedRef.current || portEpoch !== workbenchPortEpochRef.current) {
        return;
      }
      taskMutationSeqRef.current += 1;
      updateRealResult({
        requestId,
        outputText: completed.outputText,
        modelUsed: completed.modelUsed,
        billingDisclosure: completed.billingDisclosure,
        agentId: confirmation.source.agentId,
        billingSource: confirmation.source.billingSource,
        environment: dispatchEnvironment,
        interactiveAtMs,
        confirmed: false,
        fromNativePort: true,
      });
      setDeliveryNotice(null);
    } catch (error: unknown) {
      if (!mountedRef.current || portEpoch !== workbenchPortEpochRef.current) {
        return;
      }
      taskMutationSeqRef.current += 1;
      const code = extractRewriteErrorCode(error);
      if (code === "pending_verification" || code === null) {
        updateRealResult((current) => {
          if (!current) return null;
          if (!current.confirmed) return null;
          return current.confirmedScope
            ? { ...current, confirmedScope: null }
            : current;
        });
        updatePendingVerification({
          requestId,
          modelLabel:
            confirmation.source.modelId ?? confirmation.source.displayName,
          billingDisclosure: confirmation.source.billingDisclosure,
          agentId: confirmation.source.agentId,
          billingSource: confirmation.source.billingSource,
          environment: dispatchEnvironment,
          interactiveAtMs,
          lookupStatus: "idle",
          fromNativePort: !taskDelivery,
        });
        setDeliveryNotice(null);
        return;
      }
      if (code === "stale") {
        if (requiresNativeReview) {
          updateReviewReadState("loading");
          shouldRefreshReviewOnStale = true;
        }
        setDeliveryNotice({
          tone: "warning",
          text: WORKBENCH_ERROR_COPY[code],
        });
        void runReadOnlyProbe(networkMonitor.isOnline());
        return;
      }
      if (code === "source_changed") {
        setDeliveryNotice({
          tone: "warning",
          text: WORKBENCH_ERROR_COPY[code],
        });
        void runReadOnlyProbe(networkMonitor.isOnline());
        return;
      }
      const warningCodes: ReadonlySet<RewriteError> = new Set([
        "not_focused",
        "expired",
        "unavailable",
        "offline",
        "needs_auth",
      ]);
      setDeliveryNotice({
        tone: warningCodes.has(code) ? "warning" : "error",
        text: WORKBENCH_ERROR_COPY[code],
      });
    } finally {
      if (portEpoch === workbenchPortEpochRef.current) {
        submittingRef.current = false;
        if (mountedRef.current) setSubmitting(false);
        if (shouldRefreshReviewOnStale && mountedRef.current) {
          void loadNativeReview({ force: true });
        }
      }
    }
  };

  const handleLookupPendingResult = async () => {
    const target = pendingVerificationRef.current;
    if (
      !target ||
      checkingPendingResultRef.current ||
      acknowledgingPendingRef.current ||
      submittingRef.current ||
      confirmingResultRef.current ||
      (requiresNativeReview && reviewReadStateRef.current !== "loaded") ||
      workbenchTaskRef.current !== ports.workbenchTask ||
      !mountedRef.current ||
      !visibleRef.current
    ) {
      return;
    }
    const portEpoch = workbenchPortEpochRef.current;
    const activePort = ports.workbenchTask;
    taskMutationSeqRef.current += 1;
    reviewReadSeqRef.current += 1;
    checkingPendingResultRef.current = true;
    setCheckingPendingResult(true);
    updatePendingVerification({
      ...target,
      lookupStatus: "checking",
      lookupMessage: undefined,
    });
    let shouldRefreshReviewOnStale = false;
    try {
      const found = await activePort.lookupResult(target.requestId);
      if (!mountedRef.current || portEpoch !== workbenchPortEpochRef.current) {
        return;
      }
      if (pendingVerificationRef.current?.requestId !== target.requestId) {
        return;
      }
      taskMutationSeqRef.current += 1;
      if (found === null) {
        updatePendingVerification({
          ...target,
          lookupStatus: "not_found",
          lookupMessage:
            "暂未查到已保存的回复。这不代表上次请求未发出，请稍后再查或核对服务记录。",
        });
        return;
      }
      updatePendingVerification(null);
      updateRealResult({
        requestId: target.requestId,
        outputText: found.outputText,
        modelUsed: found.modelUsed,
        billingDisclosure: found.billingDisclosure,
        agentId: target.agentId,
        billingSource: target.billingSource,
        environment: target.environment,
        interactiveAtMs: target.interactiveAtMs,
        confirmed: false,
        fromNativePort: true,
      });
      setDeliveryNotice(null);
    } catch (error: unknown) {
      if (!mountedRef.current || portEpoch !== workbenchPortEpochRef.current) {
        return;
      }
      if (pendingVerificationRef.current?.requestId !== target.requestId) {
        return;
      }
      taskMutationSeqRef.current += 1;
      if (extractRewriteErrorCode(error) === "stale" && requiresNativeReview) {
        updateReviewReadState("loading");
        shouldRefreshReviewOnStale = true;
        return;
      }
      updatePendingVerification({
        ...target,
        lookupStatus: "error",
        lookupMessage:
          "暂时无法查询本机结果，请稍后重试，或核对服务记录后再解锁。",
      });
    } finally {
      if (portEpoch === workbenchPortEpochRef.current) {
        checkingPendingResultRef.current = false;
        if (mountedRef.current) setCheckingPendingResult(false);
        if (shouldRefreshReviewOnStale && mountedRef.current) {
          void loadNativeReview({ force: true });
        }
      }
    }
  };

  const handleAcknowledgePendingVerification = async () => {
    const target = pendingVerificationRef.current;
    if (
      !target ||
      acknowledgingPendingRef.current ||
      checkingPendingResultRef.current ||
      submittingRef.current ||
      confirmingResultRef.current ||
      (requiresNativeReview && reviewReadStateRef.current !== "loaded") ||
      workbenchTaskRef.current !== ports.workbenchTask ||
      !mountedRef.current ||
      !visibleRef.current
    ) {
      return;
    }
    if (!target.fromNativePort) {
      updatePendingVerification(null);
      return;
    }

    const portEpoch = workbenchPortEpochRef.current;
    const activePort = ports.workbenchTask;
    taskMutationSeqRef.current += 1;
    reviewReadSeqRef.current += 1;
    acknowledgingPendingRef.current = true;
    setAcknowledgingPending(true);
    let shouldRefreshReviewOnStale = false;

    try {
      await activePort.acknowledgeReview(target.requestId);
      if (!mountedRef.current || portEpoch !== workbenchPortEpochRef.current) {
        return;
      }
      if (pendingVerificationRef.current?.requestId !== target.requestId) {
        return;
      }
      taskMutationSeqRef.current += 1;
      updatePendingVerification(null);
      setDeliveryNotice(null);
    } catch (error: unknown) {
      if (!mountedRef.current || portEpoch !== workbenchPortEpochRef.current) {
        return;
      }
      if (pendingVerificationRef.current?.requestId !== target.requestId) {
        return;
      }
      taskMutationSeqRef.current += 1;
      if (extractRewriteErrorCode(error) === "stale") {
        if (requiresNativeReview) {
          updateReviewReadState("loading");
          shouldRefreshReviewOnStale = true;
          return;
        }
        updatePendingVerification({
          ...target,
          lookupStatus: "error",
          lookupMessage:
            "本机请求状态已更新，请先查询本机结果或重新核对后再继续。",
        });
        return;
      }
      updatePendingVerification({
        ...target,
        lookupStatus: "error",
        lookupMessage:
          "暂时无法确认核对状态，为避免重复计费暂不解锁，请稍后重试。",
      });
    } finally {
      if (portEpoch === workbenchPortEpochRef.current) {
        acknowledgingPendingRef.current = false;
        if (mountedRef.current) setAcknowledgingPending(false);
        if (shouldRefreshReviewOnStale && mountedRef.current) {
          void loadNativeReview({ force: true });
        }
      }
    }
  };

  const handleConfirmRealResult = async () => {
    const target = realResultRef.current;
    if (
      !target ||
      target.confirmed ||
      confirmingResultRef.current ||
      submittingRef.current ||
      acknowledgingPendingRef.current ||
      checkingPendingResultRef.current ||
      (requiresNativeReview && reviewReadStateRef.current !== "loaded") ||
      workbenchTaskRef.current !== ports.workbenchTask ||
      !mountedRef.current ||
      !visibleRef.current
    ) {
      return;
    }
    const interactiveAtMs = target.interactiveAtMs;
    const confirmedAtMs = Math.max(clock.now(), interactiveAtMs);

    if (target.fromNativePort) {
      const portEpoch = workbenchPortEpochRef.current;
      const activePort = ports.workbenchTask;
      const confirmedScope = taskScope;
      taskMutationSeqRef.current += 1;
      reviewReadSeqRef.current += 1;
      confirmingResultRef.current = true;
      setConfirmingResult(true);
      let shouldRefreshReviewOnStale = false;
      try {
        await activePort.recordMetric({
          type: "real_task_confirmed",
          requestId: target.requestId,
          environment: target.environment,
          interactiveAtMs,
          confirmedAtMs,
        });
        if (
          !mountedRef.current ||
          portEpoch !== workbenchPortEpochRef.current
        ) {
          return;
        }
        if (realResultRef.current?.requestId !== target.requestId) {
          return;
        }
        const matchedScope =
          confirmedScope !== null && taskScopeRef.current === confirmedScope
            ? confirmedScope
            : null;
        taskMutationSeqRef.current += 1;
        updateRealResult((current) =>
          current && current.requestId === target.requestId
            ? { ...current, confirmed: true, confirmedScope: matchedScope }
            : current,
        );
        emitMetric({
          type: "real_task_confirmed",
          kind: "real",
          environment: target.environment,
          interactiveAtMs,
          confirmedAtMs,
          elapsedMs: Math.max(0, confirmedAtMs - interactiveAtMs),
          agentId: target.agentId,
          billingSource: target.billingSource,
        });
      } catch (error: unknown) {
        if (
          !mountedRef.current ||
          portEpoch !== workbenchPortEpochRef.current
        ) {
          return;
        }
        taskMutationSeqRef.current += 1;
        if (
          extractRewriteErrorCode(error) === "stale" &&
          requiresNativeReview
        ) {
          updateReviewReadState("loading");
          shouldRefreshReviewOnStale = true;
          setDeliveryNotice({
            tone: "warning",
            text: "本机任务状态已更新，正在重新确认最新记录。",
          });
          return;
        }
        setDeliveryNotice({
          tone: "warning",
          text: "暂时无法记录本次确认结果，你可以稍后重试。",
        });
      } finally {
        if (portEpoch === workbenchPortEpochRef.current) {
          confirmingResultRef.current = false;
          if (mountedRef.current) setConfirmingResult(false);
          if (shouldRefreshReviewOnStale && mountedRef.current) {
            void loadNativeReview({ force: true });
          }
        }
      }
      return;
    }

    updateRealResult({ ...target, confirmed: true });
    emitMetric({
      type: "real_task_confirmed",
      kind: "real",
      environment: target.environment,
      interactiveAtMs,
      confirmedAtMs,
      elapsedMs: Math.max(0, confirmedAtMs - interactiveAtMs),
      agentId: target.agentId,
      billingSource: target.billingSource,
    });
  };

  const handleOpenSampleDemo = (sampleId?: string) => {
    const nextId = sampleId ?? activeSample.id;
    setActiveSampleId(nextId);
    setShowSampleDemo(true);
    emitMetric({
      type: "sample_demo_viewed",
      kind: "sample_demo",
      environment: phase,
      sampleId: nextId,
      atMs: clock.now(),
    });
  };

  const handleSurfaceSelect =
    (surface: CanvasTextSelectionRange["surface"]) =>
    (event: SyntheticEvent<HTMLTextAreaElement>) => {
      const target = event.currentTarget;
      const start = target.selectionStart ?? 0;
      const end = target.selectionEnd ?? 0;
      if (end > start) {
        setSelection({ surface, start, end });
      } else {
        setSelection((current) =>
          current?.surface === surface ? null : current,
        );
      }
    };

  const handleApplyRangeReplacement = useCallback(
    (range: CanvasTextSelectionRange, replacementText: string) => {
      if (range.surface === "draft_editor") {
        draftDirtyRef.current = true;
        setDraft((current) =>
          applyRangeEdit(current, range.start, range.end, replacementText),
        );
        setPendingConfirmation(null);
      } else if (range.surface === "real_result") {
        updateRealResult((current) =>
          current
            ? {
                ...current,
                outputText: applyRangeEdit(
                  current.outputText,
                  range.start,
                  range.end,
                  replacementText,
                ),
              }
            : null,
        );
      }
      setSelection(null);
    },
    [updateRealResult],
  );

  useEffect(() => {
    if (!pendingConfirmation || !visible) return;
    confirmationTitle.current?.focus({ preventScroll: true });
    confirmationTitle.current
      ?.closest("section")
      ?.scrollIntoView?.({ block: "nearest" });
  }, [pendingConfirmation, visible]);

  const selectionRewriteProps: SelectionRewriteHostProps = {
    text:
      selection?.surface === "real_result" && realResult
        ? realResult.outputText
        : draft,
    selection,
    canDispatchRealRewrite: directDispatchSource !== null,
    isSampleMode: showSampleDemo,
    onApplyRangeReplacement: handleApplyRangeReplacement,
  };

  const badgeMeta = PHASE_BADGE_MAP[phase];
  const canWriteDraft = draftReadState === "loaded";
  const reviewLoading = requiresNativeReview && reviewReadState === "loading";
  const reviewReady = !requiresNativeReview || reviewReadState === "loaded";
  const draftSourceRequestId =
    inWorkbench &&
    !taskDelivery &&
    visible &&
    taskScope !== null &&
    isNonNilLowercaseUuid(taskScope) &&
    reviewReady &&
    pendingVerification === null &&
    !submitting &&
    !confirmingResult &&
    realResult !== null &&
    realResult.fromNativePort &&
    realResult.confirmed &&
    realResult.confirmedScope === taskScope &&
    isNonNilLowercaseUuid(realResult.requestId)
      ? realResult.requestId
      : null;
  const canPrepareDispatch =
    !isPending &&
    !submitting &&
    !preparingSend &&
    !confirmingResult &&
    !acknowledgingPending &&
    !checkingPendingResult &&
    !isProbing &&
    reviewReady &&
    visible &&
    phase !== "probing" &&
    directDispatchSource !== null &&
    pendingVerification === null &&
    draft.trim().length > 0;
  const submitButtonLabel = submitting
    ? "正在处理…"
    : preparingSend
      ? "正在核对来源…"
      : !isOnline
        ? "使用本机模型处理"
        : "发送任务";

  return (
    <section
      className="fy-first-use-guide"
      data-phase={phase}
      aria-label="首次使用引导"
      aria-busy={
        isPending ||
        submitting ||
        preparingSend ||
        draftBusy ||
        checkingPendingResult ||
        acknowledgingPending ||
        confirmingResult ||
        reviewLoading
      }
    >
      <header className="fy-first-use-header">
        <div className="fy-first-use-title-group">
          <div className="fy-first-use-title-row">
            <h1 ref={headingRef} tabIndex={-1}>
              {revisit ? "处理文字" : "直接开始你的第一件任务"}
            </h1>
            <Badge tone={badgeMeta.tone}>{badgeMeta.label}</Badge>
          </div>
          <p className="fy-first-use-subtitle">
            先写下你想处理的内容。FyAgent 只读探测本机 AI
            软件与配置，未经确认不会修改现有设置。
          </p>
        </div>

        <div className="fy-first-use-header-actions">
          <Button
            disabled={isPending || !visible || isProbing}
            onClick={() => void runReadOnlyProbe(networkMonitor.isOnline())}
          >
            {isProbing ? "探测中…" : "重新探测"}
          </Button>
          <Button
            disabled={isPending || !visible}
            onClick={(event) => {
              rewriteOriginRef.current = event.currentTarget;
              setRewriteOpen(true);
            }}
          >
            划词改写
          </Button>
          <Button
            className="fy-first-use-skip"
            disabled={isPending || !visible}
            onClick={() =>
              revisit
                ? navigate("/workbench?view=projects")
                : void dismiss("/workbench")
            }
          >
            {dismissal === "pending"
              ? "正在保存…"
              : revisit
                ? "返回项目"
                : "跳过，进入工作台"}
          </Button>
        </div>
      </header>

      {/* Adaptive environment strip */}
      <section className="fy-first-use-env-strip" aria-label="本机环境状态">
        {phase === "probing" ? (
          <div className="fy-first-use-env-probing">
            <Spinner label="正在探测本机环境" />
            <p>
              正在只读探测本机已安装软件与模型连接，不会修改你的既有配置；现在就可以直接输入任务草稿。
            </p>
          </div>
        ) : phase === "ready" && directDispatchSource ? (
          <div className="fy-first-use-env-ready">
            <div className="fy-first-use-env-summary">
              <p className="fy-first-use-env-primary">
                工作台直接发送已就绪：
                <strong>{directDispatchSource.displayName}</strong>
                {directDispatchSource.summary
                  ? ` · ${directDispatchSource.summary}`
                  : directDispatchSource.modelId
                    ? ` · ${directDispatchSource.modelId}`
                    : ""}
              </p>
              <p className="fy-first-use-env-hint">
                {otherReadyEndpoints.length > 0
                  ? `同时检测到其他已就绪软件（${otherReadyEndpoints.map((item) => item.displayName).join("、")}）；第一期工作台内直接发送仅支持已核实的 Codex 自有密钥、自定义网关或本机模型端点，如需配置其他软件可点击右侧入口。`
                  : "发送前会再次展示模型与计费说明；未经确认不会发送。"}
              </p>
            </div>
            <div className="fy-first-use-env-controls">
              <Button
                disabled={isPending || !visible}
                onClick={(event) => {
                  originRef.current = event.currentTarget;
                  setConnectDrawerOpen(true);
                }}
              >
                接通或切换来源
              </Button>
            </div>
          </div>
        ) : phase === "ready" && probedReadyEndpoints.length > 0 ? (
          <div className="fy-first-use-env-ready">
            <div className="fy-first-use-env-summary">
              <p className="fy-first-use-env-primary">
                已检测到已就绪软件：
                <strong>
                  {probedReadyEndpoints
                    .map((item) => item.displayName)
                    .join("、")}
                </strong>
                {probedReadyEndpoints[0]?.summary
                  ? ` · ${probedReadyEndpoints[0].summary}`
                  : ""}
              </p>
              <p className="fy-first-use-env-hint">
                第一期工作台内直接发送仅支持已核实的 Codex
                自有密钥、自定义网关或本机模型端点；当前来源暂不支持直接发送，可点击「接通或切换来源」配置
                Codex 或查看已有软件。
              </p>
            </div>
            <div className="fy-first-use-env-controls">
              <Button
                disabled={isPending || !visible}
                onClick={(event) => {
                  originRef.current = event.currentTarget;
                  setConnectDrawerOpen(true);
                }}
              >
                接通或切换来源
              </Button>
            </div>
          </div>
        ) : phase === "missing_account" ? (
          <div className="fy-first-use-env-missing">
            <div className="fy-first-use-env-summary">
              <p className="fy-first-use-env-primary">
                已检测到本机软件（
                {probeSnapshot?.installedMissingAccount
                  .map((item) => item.entry.displayName)
                  .join("、")}
                ），但还没找到可用的模型或账号连接。
              </p>
              <p className="fy-first-use-env-hint">
                可先写下你的任务草稿，滑出抽屉完成接通；无论配完还是取消，原文都会完整保留。
              </p>
            </div>
            <div className="fy-first-use-env-controls">
              <Button
                className="fy-control-button-primary"
                disabled={isPending || !visible}
                onClick={(event) => {
                  originRef.current = event.currentTarget;
                  setConnectDrawerOpen(true);
                }}
              >
                接通模型或账号
              </Button>
            </div>
          </div>
        ) : phase === "offline" ? (
          <div className="fy-first-use-env-offline">
            <div className="fy-first-use-env-summary">
              <p className="fy-first-use-env-primary">
                当前处于离线状态，已禁止自动外发云端请求。
              </p>
              {directDispatchSource ? (
                <p className="fy-first-use-billing-line">
                  检测到可用本机模型：
                  <strong>{directDispatchSource.displayName}</strong>
                  {directDispatchSource.modelId
                    ? `（${directDispatchSource.modelId}）`
                    : ""}
                  。{directDispatchSource.billingDisclosure}
                </p>
              ) : (
                <p className="fy-first-use-env-hint">
                  暂未检测到已核实的本机直连模型；你可以继续编辑并保存本地草稿，联网后会自动复扫恢复。
                </p>
              )}
            </div>
            <div className="fy-first-use-env-controls">
              <Button
                disabled={isPending || draftBusy || !canWriteDraft || !visible}
                onClick={() => void handleSaveLocalDraft()}
              >
                保存本地草稿
              </Button>
            </div>
          </div>
        ) : phase === "unconfirmed" ? (
          <div className="fy-first-use-env-unconfirmed">
            <div className="fy-first-use-env-summary">
              <p className="fy-first-use-env-primary">
                暂时无法确认本机 AI 软件安装状态（不会误判为未安装）。
              </p>
              <p className="fy-first-use-env-hint">
                请尝试重新探测，或先查看非敏感示例演示与官方获取引导。
              </p>
            </div>
            <div className="fy-first-use-env-controls">
              <Button
                disabled={isPending || !visible}
                onClick={() => handleOpenSampleDemo()}
              >
                体验示例演示
              </Button>
            </div>
          </div>
        ) : (
          <div className="fy-first-use-env-uninstalled">
            <div className="fy-first-use-env-summary">
              <p className="fy-first-use-env-primary">
                未检测到已安装的受支持 AI 软件。
              </p>
              <p className="fy-first-use-env-hint">
                你可以先在下方写下任务草稿、查看带「示例演示」标识的非敏感体验，或通过官方渠道下载安装。
              </p>
            </div>
            <div className="fy-first-use-env-controls">
              <Button
                disabled={isPending || !visible}
                onClick={() => handleOpenSampleDemo()}
              >
                体验示例演示
              </Button>
            </div>
          </div>
        )}
      </section>

      {/* Main task canvas */}
      <section className="fy-first-use-canvas" aria-label="首开任务画布">
        <label
          htmlFor={`${guideId}-draft`}
          className="fy-first-use-canvas-label"
        >
          任务内容（原文仅保留在本机，不会写入浏览器缓存或统计日志）
        </label>
        <textarea
          id={`${guideId}-draft`}
          className="fy-first-use-textarea"
          rows={5}
          value={draft}
          disabled={dismissal === "pending"}
          placeholder="例如，把会议记录整理成三条行动项"
          onFocus={({ currentTarget }) =>
            currentTarget.scrollIntoView?.({
              block: "nearest",
              inline: "nearest",
            })
          }
          onChange={(event) => {
            draftDirtyRef.current = true;
            methodRun.current = null;
            draftRef.current = event.target.value;
            setDraft(event.target.value);
            if (event.target.value.trim().length > 0) {
              firstUseObservation.notifyRealTaskIntent();
            }
            if (pendingConfirmationRef.current !== null) {
              updatePendingConfirmation(null);
            }
            if (draftNotice && !draftNeedsReload) setDraftNotice(null);
          }}
          onSelect={handleSurfaceSelect("draft_editor")}
        />

        {/* Explicit React slot boundary for isolated selection-rewrite tests */}
        {SelectionSlot ? (
          <div
            className="fy-first-use-selection-slot"
            data-slot="selection-rewrite-boundary"
          >
            <SelectionSlot {...selectionRewriteProps} />
          </div>
        ) : null}

        <div className="fy-first-use-canvas-bar">
          <div className="fy-first-use-canvas-disclosure">
            {directDispatchSource ? (
              <span>{directDispatchSource.billingDisclosure}</span>
            ) : !isOnline && nativeSource && !nativeSource.isLocalModel ? (
              <span>
                离线状态下不允许外发云端请求，请选择已核实的本机模型或先保存本地草稿。
              </span>
            ) : probedReadyEndpoints.length > 0 ? (
              <span>未核实可直连来源前，当前画布不会外发任何原文。</span>
            ) : (
              <span>
                仅在你主动确认发送后才会提交请求；未就绪前不会外发任何原文。
              </span>
            )}
          </div>

          <div className="fy-first-use-canvas-actions">
            {inWorkbench && taskScope && !taskDelivery && visible && (
              <MethodsDialog
                key={taskScope}
                originRef={methodsOriginRef}
                scope={taskScope}
                port={ports.workbenchMethods}
                memoryPort={ports.workbenchMemory}
                draftSourceRequestId={draftSourceRequestId}
                draft={draft}
                disabled={
                  isPending || draftBusy || submitting || !canWriteDraft
                }
                onApply={(run) => {
                  updatePendingConfirmation(null);
                  draftDirtyRef.current = true;
                  draftRef.current = run.text;
                  setDraft(run.text);
                  methodRun.current = { ...run, scope: taskScope };
                  setDeliveryNotice({
                    tone: "info",
                    text: "已放入草稿。请核对后再发送。修改正文或切换窗口后，将按普通任务发送。",
                  });
                }}
              />
            )}
            {phase !== "offline" ? (
              <Button
                disabled={isPending || draftBusy || !canWriteDraft || !visible}
                onClick={() => void handleSaveLocalDraft()}
              >
                保存本地草稿
              </Button>
            ) : null}
            {draft.length > 0 || hasSavedDraft ? (
              <Button
                disabled={
                  isPending ||
                  submitting ||
                  draftBusy ||
                  !canWriteDraft ||
                  !visible
                }
                onClick={(event) =>
                  handleOpenClearDraftDialog(event.currentTarget)
                }
              >
                清空草稿
              </Button>
            ) : null}
            <Button
              disabled={isPending || !visible}
              onClick={() => {
                if (showSampleDemo) {
                  setShowSampleDemo(false);
                } else {
                  handleOpenSampleDemo();
                }
              }}
            >
              {showSampleDemo ? "收起示例演示" : "查看示例演示"}
            </Button>
            <Button
              className="fy-control-button-primary"
              ref={sendOriginRef}
              disabled={!canPrepareDispatch}
              onClick={() => void handlePrepareSubmitTask()}
            >
              {submitButtonLabel}
            </Button>
          </div>
        </div>

        {pendingVerification ? (
          <div tabIndex={-1} ref={reviewTargetRef}>
            <InlineNotice tone="warning">
              <span>
                上次请求结果暂未确认，为避免重复计费不会自动重发。请求编号：
                <code>{pendingVerification.requestId}</code>
                {pendingVerification.lookupMessage
                  ? `。${pendingVerification.lookupMessage}`
                  : "。请先查询本机结果，或核对服务记录后再继续。"}
              </span>{" "}
              <Button
                disabled={
                  isPending ||
                  submitting ||
                  checkingPendingResult ||
                  acknowledgingPending ||
                  confirmingResult ||
                  !reviewReady ||
                  !visible
                }
                onClick={() => void handleLookupPendingResult()}
              >
                {checkingPendingResult ? "正在查询…" : "查询本机结果"}
              </Button>{" "}
              <Button
                disabled={
                  isPending ||
                  submitting ||
                  checkingPendingResult ||
                  acknowledgingPending ||
                  confirmingResult ||
                  !reviewReady ||
                  !visible
                }
                onClick={() => void handleAcknowledgePendingVerification()}
              >
                {acknowledgingPending ? "正在核对…" : "我已核对本次请求"}
              </Button>
            </InlineNotice>
          </div>
        ) : null}
        {requiresNativeReview &&
        reviewNotice &&
        reviewReadState !== "loaded" ? (
          <InlineNotice tone="warning">
            <span>{reviewNotice}</span>{" "}
            <Button
              disabled={
                isPending ||
                submitting ||
                acknowledgingPending ||
                confirmingResult ||
                checkingPendingResult ||
                reviewLoading ||
                !visible
              }
              onClick={() => void handleRetryReadReview()}
            >
              {reviewLoading ? "正在检查…" : "重新检查任务状态"}
            </Button>
          </InlineNotice>
        ) : null}
        {draftNotice || draftNeedsReload ? (
          <InlineNotice tone={draftNotice?.tone ?? "warning"}>
            <span>
              {draftNotice?.text ??
                "本机草稿状态需要重新确认，当前输入已保留。"}
            </span>
            {draftNeedsReload ? (
              <>
                {" "}
                <Button
                  disabled={isPending || draftBusy || !visible}
                  onClick={() => void handleReloadLocalDraft()}
                >
                  {draftBusy ? "正在读取…" : "重新读取草稿"}
                </Button>
              </>
            ) : null}
          </InlineNotice>
        ) : null}
        {deliveryNotice ? (
          <InlineNotice tone={deliveryNotice.tone}>
            {deliveryNotice.text}
          </InlineNotice>
        ) : null}
      </section>

      {/* Explicit pre-send confirmation surface with model & billing disclosure */}
      {pendingConfirmation ? (
        <section className="fy-first-use-result" aria-label="发送前确认">
          <div className="fy-first-use-result-header">
            <div className="fy-first-use-result-title">
              <h2 tabIndex={-1} ref={confirmationTitle}>
                发送前确认
              </h2>
              <Badge tone="accent">
                {pendingConfirmation.source.displayName}
              </Badge>
            </div>
            <span className="fy-first-use-result-billing">
              {pendingConfirmation.source.billingDisclosure}
            </span>
          </div>
          <p className="fy-first-use-confirm-hint">
            目标模型：
            {pendingConfirmation.source.modelId ??
              pendingConfirmation.source.summary}
            。仅在点击「确认发送」后提交当前草稿；请求一旦发出，页面无法承诺撤回或取消，原文草稿会继续保留。
          </p>
          {context && (
            <TaskContextInspector
              state={context}
              onRedact={(text) => {
                draftDirtyRef.current = true;
                draftRef.current = text;
                setDraft(text);
                updatePendingConfirmation(null);
                setDeliveryNotice({
                  tone: "info",
                  text: "已移除疑似敏感内容。请核对草稿，再决定是否发送。",
                });
              }}
            />
          )}
          <div className="fy-first-use-result-footer">
            <Button
              disabled={submitting || !visible}
              onClick={() => {
                updatePendingConfirmation(null);
                requestAnimationFrame(() => {
                  if (
                    visibleRef.current &&
                    mountedRef.current &&
                    document.activeElement === document.body
                  )
                    sendOriginRef.current?.focus();
                });
              }}
            >
              取消
            </Button>
            <Button
              className="fy-control-button-primary"
              disabled={
                isPending ||
                submitting ||
                confirmingResult ||
                acknowledgingPending ||
                checkingPendingResult ||
                isProbing ||
                !reviewReady ||
                (needsContext && !context?.approval) ||
                !visible
              }
              onClick={() => void handleConfirmSubmitTask()}
            >
              确认发送
            </Button>
          </div>
        </section>
      ) : null}

      {/* Real task result surface (distinct from sample demos; requires manual confirmation) */}
      {realResult ? (
        <section
          className="fy-first-use-result"
          data-result-kind="real"
          aria-label="真实任务结果"
        >
          <div className="fy-first-use-result-header">
            <div className="fy-first-use-result-title">
              <h2>真实执行结果</h2>
              <Badge tone="ok">{realResult.modelUsed}</Badge>
            </div>
            <span className="fy-first-use-result-billing">
              {realResult.billingDisclosure}
            </span>
          </div>
          <textarea
            className="fy-first-use-result-output"
            aria-label="真实结果文本"
            readOnly
            rows={4}
            value={realResult.outputText}
            onSelect={handleSurfaceSelect("real_result")}
          />
          <div className="fy-first-use-result-footer">
            {realResult.confirmed ? (
              <InlineNotice tone="info">
                已确认首件真实任务有效完成，你可以继续处理新任务或进入工作台。
              </InlineNotice>
            ) : (
              <>
                <span className="fy-first-use-confirm-hint">
                  核对结果符合预期后，请手动确认完成（耗时仅在手动确认真实结果后记录）。
                </span>
                <Button
                  className="fy-control-button-primary"
                  disabled={
                    isPending ||
                    confirmingResult ||
                    submitting ||
                    preparingSend ||
                    acknowledgingPending ||
                    checkingPendingResult ||
                    !reviewReady ||
                    !visible
                  }
                  onClick={() => void handleConfirmRealResult()}
                >
                  {confirmingResult ? "正在确认…" : "确认结果有效"}
                </Button>
              </>
            )}
          </div>
        </section>
      ) : null}

      {/* Sample demo preview surface (explicitly badged and 100% isolated from real drafts & KPIs) */}
      {showSampleDemo ? (
        <section
          className="fy-first-use-sample"
          data-result-kind="sample_demo"
          aria-label="示例演示预览"
        >
          <div className="fy-first-use-sample-header">
            <div className="fy-first-use-sample-title">
              <Badge tone="warning">示例演示</Badge>
              <h2>非敏感本地示例体验</h2>
            </div>
            <Button onClick={() => setShowSampleDemo(false)}>关闭示例</Button>
          </div>
          <p className="fy-first-use-sample-disclaimer">
            以下内容仅用于演示交互效果，不会调用真实模型、不会覆盖你的任务草稿，也不会计入完成率与
            7 日复用率统计。
          </p>
          <div
            className="fy-first-use-sample-tabs"
            role="group"
            aria-label="选择示例演示场景"
          >
            {FIRST_USE_SAMPLE_DEMOS.map((sample) => (
              <Button
                key={sample.id}
                className={
                  sample.id === activeSample.id
                    ? "fy-control-button-primary"
                    : undefined
                }
                aria-pressed={sample.id === activeSample.id}
                onClick={() => handleOpenSampleDemo(sample.id)}
              >
                {sample.title}
              </Button>
            ))}
          </div>
          <div className="fy-first-use-sample-body">
            <div>
              <strong>示例输入</strong>
              <p>{activeSample.samplePrompt}</p>
            </div>
            <div>
              <strong>示例输出</strong>
              <pre>{activeSample.sampleOutput}</pre>
            </div>
          </div>
        </section>
      ) : null}

      {/* #467 official handoff surface when software is not installed or unconfirmed */}
      {phase === "not_installed" || phase === "unconfirmed" ? (
        <FirstUseOfficialHandoff
          entries={entries}
          awaitingReturn={awaitingInstallReturn}
          isProbing={isProbing}
          disabled={isPending || !visible}
          onHandoffTriggered={() => setAwaitingInstallReturn(true)}
          onRescan={() => void runReadOnlyProbe(networkMonitor.isOnline())}
        />
      ) : null}

      {dismissal === "error" ? (
        <InlineNotice tone="error">暂时无法保存引导状态，请重试。</InlineNotice>
      ) : null}

      <footer className="fy-first-use-actions">
        <div className="fy-first-use-completion">
          <Button
            disabled={isPending || !visible}
            onClick={() =>
              revisit
                ? navigate("/connections/software")
                : void dismiss(
                    inWorkbench ? "/connections/software" : undefined,
                  )
            }
          >
            {dismissal === "pending" ? "正在保存…" : "查看全部软件"}
          </Button>
        </div>
      </footer>

      <FirstUseConnectDrawer
        open={connectDrawerOpen}
        onOpenChange={setConnectDrawerOpen}
        originRef={originRef}
        installedEntries={probeSnapshot?.installedMissingAccount ?? []}
        readyEntries={readyCatalogEntries}
        checkingAgentId={checkingAgentId}
        isProbing={isProbing}
        disabled={isPending || !visible}
        onInspectAndConfigure={(entry) => void handleInspectAndConfigure(entry)}
        onNavigateSourceRoute={(destination) => {
          setAwaitingInstallReturn(true);
          navigate(destination);
        }}
        onRescan={() => void runReadOnlyProbe(networkMonitor.isOnline())}
      />

      <SelectionRewriteDrawer
        open={rewriteOpen}
        onOpenChange={setRewriteOpen}
        originRef={rewriteOriginRef}
      />

      <ConfirmDialog
        open={clearDraftSnapshot !== null}
        title="确认清空草稿"
        description="清空后将移除当前画布正文与本机已保存的草稿，此操作不可撤销。"
        confirmLabel="确认清空"
        pending={draftBusy}
        originRef={clearDraftOriginRef}
        onCancel={() => updateClearDraftSnapshot(null)}
        onConfirm={() => void handleConfirmClearDraft()}
      />

      <Dialog
        open={existingConfigState !== null}
        onOpenChange={(open) => {
          if (!open) setExistingConfigState(null);
        }}
        title={
          existingConfigState?.status === "unknown"
            ? `无法确认 ${existingConfigState?.entry.displayName ?? ""} 配置状态`
            : `确认 ${existingConfigState?.entry.displayName ?? ""} 配置方式`
        }
        originRef={originRef}
        actions={
          existingConfigState ? (
            <div className="fy-first-use-dialog-actions">
              <Button onClick={() => setExistingConfigState(null)}>取消</Button>
              {existingConfigState.status === "unknown" ? (
                <>
                  <Button
                    onClick={() => {
                      const entry = existingConfigState.entry;
                      setExistingConfigState(null);
                      void handleInspectAndConfigure(entry);
                    }}
                  >
                    重试
                  </Button>
                  <Button
                    className="fy-control-button-primary"
                    onClick={() => {
                      const state = existingConfigState;
                      setExistingConfigState(null);
                      void enterAgent(state.entry.id, "inspect");
                    }}
                  >
                    进入软件详情查看
                  </Button>
                </>
              ) : (
                <>
                  <Button
                    onClick={() => {
                      const state = existingConfigState;
                      setExistingConfigState(null);
                      void enterAgent(state.entry.id, "replace", state.summary);
                    }}
                  >
                    替换现有配置
                  </Button>
                  <Button
                    className="fy-control-button-primary"
                    onClick={() => {
                      const state = existingConfigState;
                      setExistingConfigState(null);
                      void enterAgent(state.entry.id, "keep", state.summary);
                    }}
                  >
                    保留现有配置
                  </Button>
                </>
              )}
            </div>
          ) : undefined
        }
      >
        {existingConfigState ? (
          existingConfigState.status === "unknown" ? (
            <div className="fy-first-use-existing-config-content">
              <p>
                暂时无法读取 {existingConfigState.entry.displayName}{" "}
                的配置状态。
              </p>
              {existingConfigState.message ? (
                <p className="fy-first-use-keep-notice">
                  原因：{existingConfigState.message}
                </p>
              ) : null}
            </div>
          ) : (
            <div className="fy-first-use-existing-config-content">
              <p>
                已检测到 {existingConfigState.entry.displayName} 的现有配置
                {existingConfigState.summary
                  ? `（${existingConfigState.summary}）`
                  : ""}
                ，要保留还是重新配置？
              </p>
            </div>
          )
        ) : null}
      </Dialog>
    </section>
  );
}
