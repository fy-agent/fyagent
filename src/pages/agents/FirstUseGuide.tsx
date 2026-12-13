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

import { useFeatures } from "../../shared/features/provider";
import { featureKeys } from "../../shared/features/queries";
import type {
  AgentCatalogEntry,
  AgentCatalogId,
} from "../../shared/features/types";
import { useFrontendReady } from "../../shared/platform/useFrontendReady";
import { Button } from "../../shared/ui/Button";
import { Dialog } from "../../shared/ui/Dialog";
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
  entries: readonly AgentCatalogEntry[];
  onConfigure?: FirstUseGuideConfigureHandler;
  /** Narrow real delivery port wired by track A. Unwired refuses to fake success. */
  taskDelivery?: FirstUseTaskDeliveryPort;
  /** Narrow native draft storage port wired by track A. Never writes to localStorage. */
  draftStorage?: FirstUseDraftStoragePort;
  /** Metadata-only AC-5E KPI sink. Never receives draft/output text or secrets. */
  metricsSink?: FirstUseMetricsSink;
  /** Clear React slot boundary for future #510 in-canvas selection rewrite (track C). */
  renderSelectionRewrite?: FirstUseSelectionRewriteSlot;
  /** Injectable network status monitor for deterministic offline verification. */
  networkMonitor?: FirstUseNetworkMonitor;
  /** Injectable clock for deterministic 300ms probe & AC-5E timing verification. */
  clock?: FirstUseClock;
}

type DismissalState = "idle" | "pending" | "error";

interface ExistingConfigState {
  entry: AgentCatalogEntry;
  status: "configured" | "unknown";
  summary?: string;
  message?: string;
}

interface RealTaskOutputState {
  readonly outputText: string;
  readonly modelUsed: string;
  readonly billingDisclosure: string;
  readonly agentId: AgentCatalogId;
  readonly billingSource: FirstUseBillingSource;
  readonly environment: FirstUseEnvironmentState;
  readonly confirmed: boolean;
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
  onConfigure,
  taskDelivery,
  draftStorage,
  metricsSink,
  renderSelectionRewrite,
  networkMonitor = browserFirstUseNetworkMonitor,
  clock = defaultFirstUseClock,
}: FirstUseGuideProps) {
  const { ports } = useFeatures();
  const queryClient = useQueryClient();
  const navigate = useNavigate();
  const visible = usePersistentVisibility();
  const { setSearchParams } = usePersistentSearchParams();
  useFrontendReady();

  const guideId = useId();
  const headingRef = useRef<HTMLHeadingElement>(null);
  const originRef = useRef<HTMLElement | null>(null);
  const mountedRef = useRef(true);
  const visibleRef = useRef(visible);
  const dismissalRef = useRef<DismissalState>("idle");
  const selectingRef = useRef(false);
  const submittingRef = useRef(false);
  const probeInFlightRef = useRef(false);
  const probeEpochRef = useRef(0);
  const interactiveAtRef = useRef<number | null>(null);
  const interactiveLoggedRef = useRef(false);
  const draftDirtyRef = useRef(false);
  const wasVisibleRef = useRef(visible);
  const deliveryAbortRef = useRef<AbortController | null>(null);
  const requestSeqRef = useRef(0);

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
  const [awaitingInstallReturn, setAwaitingInstallReturn] = useState(false);

  const [draft, setDraft] = useState("");
  const [draftNotice, setDraftNotice] = useState<{
    tone: "info" | "warning" | "error";
    text: string;
  } | null>(null);
  const [preferredAgentId, setPreferredAgentId] =
    useState<AgentCatalogId | null>(null);

  const [connectDrawerOpen, setConnectDrawerOpen] = useState(false);
  const [showSampleDemo, setShowSampleDemo] = useState(false);
  const [activeSampleId, setActiveSampleId] = useState<string>(
    FIRST_USE_SAMPLE_DEMOS[0]!.id,
  );

  const [submitting, setSubmitting] = useState(false);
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

  const isPending = dismissal === "pending" || checkingAgentId !== null;
  const phase: FirstUseProbePhase =
    probeSnapshot === null
      ? "probing"
      : !isOnline
        ? "offline"
        : probeSnapshot.phase;

  const availableEndpoints = useMemo<
    readonly FirstUseModelEndpointSummary[]
  >(() => {
    if (!probeSnapshot) return [];
    if (!isOnline) return probeSnapshot.localReadyEndpoints;
    return probeSnapshot.readyEndpoints;
  }, [isOnline, probeSnapshot]);

  const activeEndpoint = useMemo<FirstUseModelEndpointSummary | null>(() => {
    if (availableEndpoints.length === 0) return null;
    if (preferredAgentId) {
      const matched = availableEndpoints.find(
        (endpoint) => endpoint.agentId === preferredAgentId,
      );
      if (matched) return matched;
    }
    return availableEndpoints[0] ?? null;
  }, [availableEndpoints, preferredAgentId]);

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

  const runReadOnlyProbe = useCallback(
    async (onlineOverride?: boolean) => {
      if (!mountedRef.current || probeInFlightRef.current) return;
      const effectiveOnline = onlineOverride ?? networkMonitor.isOnline();
      const epoch = ++probeEpochRef.current;
      probeInFlightRef.current = true;
      if (mountedRef.current) setIsProbing(true);
      try {
        const snapshot = await probeFirstUseEnvironment(ports, entries, {
          isOnline: effectiveOnline,
          now: () => clock.now(),
        });
        if (!mountedRef.current || epoch !== probeEpochRef.current) return;
        setProbeSnapshot(snapshot);
        if (snapshot.phase === "ready") {
          setAwaitingInstallReturn(false);
        }
      } finally {
        if (epoch === probeEpochRef.current) {
          probeInFlightRef.current = false;
          if (mountedRef.current) setIsProbing(false);
        }
      }
    },
    [clock, entries, networkMonitor, ports],
  );

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      deliveryAbortRef.current?.abort();
    };
  }, []);

  useEffect(() => {
    visibleRef.current = visible;
    if (visible) {
      setDismissal(dismissalRef.current);
      headingRef.current?.focus({ preventScroll: true });
    }
  }, [visible]);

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

  // Hydrate lossless native draft if storage port is injected (never localStorage)
  useEffect(() => {
    if (!draftStorage) return;
    let active = true;
    void draftStorage
      .loadDraft()
      .then((snapshot) => {
        if (!active || !mountedRef.current || !snapshot) return;
        if (!draftDirtyRef.current && snapshot.content.length > 0) {
          setDraft(snapshot.content);
        }
        if (snapshot.preferredAgentId) {
          setPreferredAgentId(
            (current) => current ?? snapshot.preferredAgentId,
          );
        }
      })
      .catch(() => {
        if (!active || !mountedRef.current) return;
        setDraftNotice({
          tone: "warning",
          text: "暂时无法读取上次保存的本地草稿，你可以直接开始输入。",
        });
      });
    return () => {
      active = false;
    };
  }, [draftStorage]);

  // Subscribe to online/offline transitions
  useEffect(() => {
    return networkMonitor.subscribe((online) => {
      if (!mountedRef.current) return;
      setIsOnline(online);
      void runReadOnlyProbe(online);
    });
  }, [networkMonitor, runReadOnlyProbe]);

  // Auto re-scan on window return after #467 handoff or while waiting for setup (AC-5D)
  useEffect(() => {
    if (!visible) return;
    const shouldAutoRescan =
      awaitingInstallReturn ||
      phase === "not_installed" ||
      phase === "missing_account" ||
      phase === "unconfirmed";
    if (!shouldAutoRescan) return;

    const triggerRescan = () => {
      if (!mountedRef.current || !visibleRef.current) return;
      void runReadOnlyProbe(networkMonitor.isOnline());
    };
    const handleVisibilityChange = () => {
      if (document.visibilityState === "visible") {
        triggerRescan();
      }
    };
    window.addEventListener("focus", triggerRescan);
    document.addEventListener("visibilitychange", handleVisibilityChange);
    return () => {
      window.removeEventListener("focus", triggerRescan);
      document.removeEventListener("visibilitychange", handleVisibilityChange);
    };
  }, [awaitingInstallReturn, networkMonitor, phase, runReadOnlyProbe, visible]);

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

  const handleSaveLocalDraft = async () => {
    if (!draft.trim()) {
      setDraftNotice({
        tone: "info",
        text: "请先输入任务内容，再保存本地草稿。",
      });
      return;
    }
    if (!draftStorage) {
      setDraftNotice({
        tone: "warning",
        text: "当前草稿已在本次会话内存中保留；桌面端本地草稿落盘通道接通后将支持重启无损恢复。",
      });
      return;
    }
    try {
      await draftStorage.saveDraft({
        content: draft,
        updatedAtMs: clock.now(),
        preferredAgentId: activeEndpoint?.agentId ?? preferredAgentId,
      });
      if (!mountedRef.current) return;
      setDraftNotice({
        tone: "info",
        text: "草稿已保存到桌面本地存储（不写入浏览器缓存或云端）。",
      });
    } catch {
      if (!mountedRef.current) return;
      setDraftNotice({
        tone: "error",
        text: "暂时无法保存本地草稿，原文仍保留在当前画布中，请重试。",
      });
    }
  };

  const handleExplicitSubmitTask = async () => {
    if (submittingRef.current || !visibleRef.current) return;
    const trimmed = draft.trim();
    if (!trimmed) {
      setDeliveryNotice({
        tone: "info",
        text: "请先输入你想交给 AI 处理的真实任务内容。",
      });
      return;
    }
    if (!activeEndpoint) {
      setDeliveryNotice({
        tone: "warning",
        text: !isOnline
          ? "当前处于离线状态且未检测到可用的本机模型，请先保存本地草稿或接通本地模型地址。"
          : "当前尚未检测到已就绪的模型或账号，请先完成接通后再发送。",
      });
      return;
    }
    if (!isOnline && !activeEndpoint.isLocalModel) {
      setDeliveryNotice({
        tone: "warning",
        text: "离线状态下不允许外发云端请求，请选择本机模型或先保存本地草稿。",
      });
      return;
    }
    if (!taskDelivery) {
      setDeliveryNotice({
        tone: "warning",
        text: "当前桌面端画布的实时投递通道尚未接通，你的原文草稿已完整保留，可点击「查看全部软件」在已装软件中继续。",
      });
      return;
    }

    submittingRef.current = true;
    setSubmitting(true);
    setDeliveryNotice(null);
    const controller = new AbortController();
    deliveryAbortRef.current = controller;
    const requestId = `first-use-${++requestSeqRef.current}-${clock.now()}`;
    const dispatchEnvironment: FirstUseEnvironmentState = !isOnline
      ? "offline"
      : "ready";

    try {
      const outcome = await taskDelivery.submitTask(
        {
          requestId,
          promptText: draft,
          target: activeEndpoint,
          explicitUserDispatch: true,
          offlineMode: !isOnline,
        },
        controller.signal,
      );
      if (!mountedRef.current || controller.signal.aborted) return;

      if (outcome.status === "completed") {
        setRealResult({
          outputText: outcome.outputText,
          modelUsed: outcome.modelUsed,
          billingDisclosure: outcome.billingDisclosure,
          agentId: activeEndpoint.agentId,
          billingSource: activeEndpoint.billingSource,
          environment: dispatchEnvironment,
          confirmed: false,
        });
        setDeliveryNotice(null);
        return;
      }

      setDeliveryNotice({
        tone: outcome.status === "unavailable" ? "warning" : "error",
        text: outcome.userMessage,
      });
    } catch {
      if (!mountedRef.current || controller.signal.aborted) return;
      setDeliveryNotice({
        tone: "error",
        text: "本次任务未能送达，你的原文草稿已完整保留，请稍后重试。",
      });
    } finally {
      if (deliveryAbortRef.current === controller) {
        deliveryAbortRef.current = null;
      }
      submittingRef.current = false;
      if (mountedRef.current) setSubmitting(false);
    }
  };

  const handleConfirmRealResult = () => {
    if (!realResult || realResult.confirmed) return;
    const confirmedAtMs = clock.now();
    const interactiveAtMs = interactiveAtRef.current ?? confirmedAtMs;
    setRealResult({ ...realResult, confirmed: true });
    emitMetric({
      type: "real_task_confirmed",
      kind: "real",
      environment: realResult.environment,
      interactiveAtMs,
      confirmedAtMs,
      elapsedMs: Math.max(0, confirmedAtMs - interactiveAtMs),
      agentId: realResult.agentId,
      billingSource: realResult.billingSource,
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
        setDraft((current) =>
          applyRangeEdit(current, range.start, range.end, replacementText),
        );
      } else if (range.surface === "real_result") {
        setRealResult((current) =>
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
    [],
  );

  const selectionRewriteProps: SelectionRewriteHostProps = {
    text:
      selection?.surface === "real_result" && realResult
        ? realResult.outputText
        : draft,
    selection,
    canDispatchRealRewrite: activeEndpoint !== null,
    isSampleMode: showSampleDemo,
    onApplyRangeReplacement: handleApplyRangeReplacement,
  };

  const badgeMeta = PHASE_BADGE_MAP[phase];
  const canDispatchRealTask =
    !isPending &&
    !submitting &&
    visible &&
    phase !== "probing" &&
    activeEndpoint !== null &&
    draft.trim().length > 0;
  const submitButtonLabel = submitting
    ? "正在处理…"
    : !isOnline
      ? "使用本机模型处理"
      : "发送任务";

  return (
    <section
      className="fy-first-use-guide"
      data-phase={phase}
      aria-label="首次使用引导"
      aria-busy={isPending || submitting}
    >
      <header className="fy-first-use-header">
        <div className="fy-first-use-title-group">
          <div className="fy-first-use-title-row">
            <h1 ref={headingRef} tabIndex={-1}>
              直接开始你的第一件任务
            </h1>
            <Badge tone={badgeMeta.tone}>{badgeMeta.label}</Badge>
          </div>
          <p className="fy-first-use-subtitle">
            先写下你想处理的内容；FyAgent 只读探测本机 AI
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
            className="fy-first-use-skip"
            disabled={isPending || !visible}
            onClick={() => void dismiss("/workbench")}
          >
            {dismissal === "pending" ? "正在保存…" : "跳过，进入工作台"}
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
        ) : phase === "ready" && activeEndpoint ? (
          <div className="fy-first-use-env-ready">
            <div className="fy-first-use-env-summary">
              <p className="fy-first-use-env-primary">
                已就绪（只读接入）：
                <strong>{activeEndpoint.displayName}</strong>
                {activeEndpoint.summary ? ` · ${activeEndpoint.summary}` : ""}
              </p>
              <p className="fy-first-use-env-hint">
                已沿用你本机现有配置，未经确认不会改动任何文件；发送前可随时切换来源。
              </p>
            </div>
            <div className="fy-first-use-env-controls">
              {availableEndpoints.length > 1 ? (
                <div
                  className="fy-first-use-source-switcher"
                  role="group"
                  aria-label="一键切换已就绪来源"
                >
                  {availableEndpoints.map((endpoint) => {
                    const selected =
                      endpoint.agentId === activeEndpoint.agentId;
                    return (
                      <Button
                        key={endpoint.agentId}
                        className={
                          selected ? "fy-control-button-primary" : undefined
                        }
                        aria-pressed={selected}
                        disabled={isPending || submitting}
                        onClick={() => setPreferredAgentId(endpoint.agentId)}
                      >
                        {endpoint.displayName}
                      </Button>
                    );
                  })}
                </div>
              ) : null}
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
                ），但尚未确认可用的模型或账号连接。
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
              {activeEndpoint ? (
                <p className="fy-first-use-billing-line">
                  检测到可用本机模型：
                  <strong>{activeEndpoint.displayName}</strong>
                  {activeEndpoint.modelId
                    ? `（${activeEndpoint.modelId}）`
                    : ""}
                  。{activeEndpoint.billingDisclosure}
                </p>
              ) : (
                <p className="fy-first-use-env-hint">
                  暂未检测到已配置的本机回环模型；你可以继续编辑并保存本地草稿，联网后会自动复扫恢复。
                </p>
              )}
            </div>
            <div className="fy-first-use-env-controls">
              <Button
                disabled={isPending || !visible}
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
          placeholder="例如：把这段会议记录整理成 3 条行动项，标出负责人和截止日期…"
          onChange={(event) => {
            draftDirtyRef.current = true;
            setDraft(event.target.value);
            if (draftNotice) setDraftNotice(null);
          }}
          onSelect={handleSurfaceSelect("draft_editor")}
        />

        {/* Explicit React slot boundary for #510 track C in-canvas selection rewrite */}
        {renderSelectionRewrite ? (
          <div
            className="fy-first-use-selection-slot"
            data-slot="selection-rewrite-boundary"
          >
            {renderSelectionRewrite(selectionRewriteProps)}
          </div>
        ) : null}

        <div className="fy-first-use-canvas-bar">
          <div className="fy-first-use-canvas-disclosure">
            {activeEndpoint ? (
              <span>{activeEndpoint.billingDisclosure}</span>
            ) : (
              <span>
                仅在你主动点击发送后才会提交请求；未就绪前不会外发任何原文。
              </span>
            )}
          </div>

          <div className="fy-first-use-canvas-actions">
            {phase !== "offline" ? (
              <Button
                disabled={isPending || !visible}
                onClick={() => void handleSaveLocalDraft()}
              >
                保存本地草稿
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
              disabled={!canDispatchRealTask}
              onClick={() => void handleExplicitSubmitTask()}
            >
              {submitButtonLabel}
            </Button>
          </div>
        </div>

        {draftNotice ? (
          <InlineNotice tone={draftNotice.tone}>
            {draftNotice.text}
          </InlineNotice>
        ) : null}
        {deliveryNotice ? (
          <InlineNotice tone={deliveryNotice.tone}>
            {deliveryNotice.text}
          </InlineNotice>
        ) : null}
      </section>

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
                  disabled={isPending || !visible}
                  onClick={handleConfirmRealResult}
                >
                  确认结果有效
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
            onClick={() => void dismiss()}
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
