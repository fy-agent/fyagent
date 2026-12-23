import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { useActiveProject } from "../../shared/features/active-project";
import type { AgentCatalogId } from "../../shared/features/directory";
import { useFeatures } from "../../shared/features/provider";
import {
  WORKBENCH_MEMORY_DIRECT_AGENT_ID,
  extractWorkbenchMemoryErrorCode,
  isStrictNonEmptyAgentSubset,
  parseWorkbenchMemorySnapshot,
  sanitizeWorkbenchMemoryScope,
  sanitizeWorkbenchMemoryUpdateRequest,
  type Capture,
  type Item,
  type MemoryChange,
  type WorkbenchMemorySnapshot,
} from "../../shared/features/workbench-memory";
import {
  WORKBENCH_RULES_PREVIEW_TTL_MS,
  WORKBENCH_RULES_REQUEST_TIMEOUT_MS,
  expectedConfirmStatusForDecision,
  extractWorkbenchRulesErrorCode,
  getEligibleRulesFilenames,
  isItemEligibleForRulesFilename,
  isWorkbenchRulesPreviewCurrent,
  parseWorkbenchRulesConfirmResult,
  parseWorkbenchRulesPreview,
  resolveWorkbenchRulesDecision,
  sanitizeWorkbenchRulesConfirmRequest,
  sanitizeWorkbenchRulesPreviewRequest,
  type WorkbenchRulesDecision,
  type WorkbenchRulesFilename,
} from "../../shared/features/workbench-rules";
import { usePersistentVisibility } from "../../shared/ui/PersistentSurface";
import { useDialogState } from "../../shared/ui/useDialogState";
import { type ConfirmCapturePayload } from "../memory/workbench/ConfirmCaptureDialog";
import {
  describeMemoryError,
  describeMemoryOrigin,
  describeRulesError,
  formatExpiryDate,
  getMemoryAgentOption,
} from "../memory/workbench/helpers";
import type {
  CatalogEntry,
  CatalogMode,
  CatalogSource,
} from "./persona-catalog";
import {
  type FeedbackNotice,
  type ActiveRulesPreview,
  CreateMemoryButton,
  CaptureEntryActions,
  CaptureEntryDetail,
  ItemEntryActions,
  ItemEntryDetail,
  PersonaMemoriesOverlay,
} from "./PersonaMemoryDetails";
import "../memory/workbench/workbench-memory.css";
import "./persona-memories.css";

export type PersonaMemoriesSource = CatalogSource & {
  create: ReactNode;
};

const REQUEST_TIMEOUT_MS = 60_000;

function resolveItemUsage(item: Item): CatalogMode {
  if (item.paused || item.expired) {
    return "manual";
  }
  if (
    item.scope === "project" ||
    item.expiresAtMs !== null ||
    !item.allowedAgents.includes(WORKBENCH_MEMORY_DIRECT_AGENT_ID)
  ) {
    return "conditional";
  }
  return "always";
}

function buildItemCondition(item: Item, projectName: string | null): string {
  const scopePart =
    item.scope === "project"
      ? projectName
        ? `仅在项目「${projectName}」内生效`
        : "仅在当前项目内生效"
      : "个人通用（跨项目生效）";
  const statusPart = item.expired
    ? item.expiresAtMs !== null
      ? `已于 ${formatExpiryDate(item.expiresAtMs)} 到期停用`
      : "已到期停用"
    : item.paused
      ? "已暂停使用"
      : item.expiresAtMs !== null
        ? `到期：${formatExpiryDate(item.expiresAtMs)}`
        : "人工管理";
  const agentsPart = `授权软件：${item.allowedAgents
    .map((id) => getMemoryAgentOption(id).badgeLabel)
    .join("、")}`;
  return [scopePart, statusPart, agentsPart].join(" · ");
}

export function usePersonaMemories(enabled: boolean): PersonaMemoriesSource {
  const ancestorVisible = usePersistentVisibility();
  const visible = ancestorVisible && enabled;
  const { ports } = useFeatures();
  const project = useActiveProject(visible);

  const rawScope = project.data?.scope ?? null;
  const projectName = project.data?.name ?? null;
  const scopeValidation =
    rawScope !== null ? sanitizeWorkbenchMemoryScope(rawScope) : null;
  const validScope =
    scopeValidation !== null && scopeValidation.ok
      ? scopeValidation.value
      : null;
  const invalidScopeError =
    scopeValidation !== null && !scopeValidation.ok
      ? "项目标识无效，无法读取或管理该项目的工作台记忆。"
      : null;

  const createOriginRef = useRef<HTMLElement | null>(null);
  const dialogOriginRef = useRef<HTMLElement | null>(null);
  const requestEpochRef = useRef(0);
  const inFlightRef = useRef(false);
  const hasSnapshotRef = useRef(false);
  const activeTimersRef = useRef<Set<number>>(new Set());

  const scheduleTimeout = useCallback(
    (callback: () => void, delayMs: number): number => {
      const id = window.setTimeout(() => {
        activeTimersRef.current.delete(id);
        callback();
      }, delayMs);
      activeTimersRef.current.add(id);
      return id;
    },
    [],
  );

  const clearScheduledTimeout = useCallback((id: number) => {
    window.clearTimeout(id);
    activeTimersRef.current.delete(id);
  }, []);

  const clearAllScheduledTimeouts = useCallback(() => {
    for (const id of activeTimersRef.current) {
      window.clearTimeout(id);
    }
    activeTimersRef.current.clear();
  }, []);

  const [snapshot, setSnapshot] = useState<WorkbenchMemorySnapshot | null>(
    null,
  );
  const [busyLabel, setBusyLabel] = useState<string | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [feedback, setFeedback] = useState<FeedbackNotice | null>(null);
  const [verificationRequired, setVerificationRequired] = useState(false);

  const [createOpen, setCreateOpen, createSessionKey] = useDialogState<true>();
  const [createServerError, setCreateServerError] = useState<string | null>(
    null,
  );
  const [confirmTarget, setConfirmTarget] = useState<Capture | null>(null);
  const [confirmServerError, setConfirmServerError] = useState<string | null>(
    null,
  );
  const [narrowTarget, setNarrowTarget] = useState<Item | null>(null);
  const [withdrawTarget, setWithdrawTarget] = useState<Item | null>(null);
  const [activeRulesPreview, setActiveRulesPreview] =
    useState<ActiveRulesPreview | null>(null);

  const [trackedContext, setTrackedContext] = useState<{
    readonly visible: boolean;
    readonly scope: string | null;
  }>({ visible, scope: validScope });

  if (
    trackedContext.visible !== visible ||
    trackedContext.scope !== validScope
  ) {
    const scopeChanged = trackedContext.scope !== validScope;
    setTrackedContext({ visible, scope: validScope });
    if (!visible || scopeChanged) {
      setCreateOpen(null);
      setCreateServerError(null);
      setConfirmTarget(null);
      setConfirmServerError(null);
      setNarrowTarget(null);
      setWithdrawTarget(null);
      setActiveRulesPreview(null);
      setBusyLabel(null);
    }
    if (scopeChanged) {
      setSnapshot(null);
      setLoadError(null);
      setFeedback(null);
      setVerificationRequired(false);
    }
  }

  const runRead = useCallback(
    async (notifyRefreshed: boolean) => {
      if (!validScope || inFlightRef.current) return;
      const targetScope = validScope;
      const epoch = requestEpochRef.current + 1;
      requestEpochRef.current = epoch;
      inFlightRef.current = true;
      setActiveRulesPreview(null);
      setBusyLabel("正在读取项目记忆…");
      setLoadError(null);
      if (notifyRefreshed) {
        setFeedback(null);
      }

      let timedOut = false;
      const timer = scheduleTimeout(() => {
        if (requestEpochRef.current !== epoch) return;
        timedOut = true;
        inFlightRef.current = false;
        setBusyLabel(null);
        setLoadError("读取超时，请点击刷新再试。");
      }, REQUEST_TIMEOUT_MS);

      try {
        const raw = await ports.workbenchMemory.read(targetScope);
        if (requestEpochRef.current !== epoch || timedOut) return;
        const parsed = parseWorkbenchMemorySnapshot(raw, targetScope, {
          requireRevision: false,
        });
        if (!parsed.ok) {
          const mismatch =
            "返回的数据与当前项目不一致，已拦截显示，请重新读取。";
          setLoadError(mismatch);
          if (hasSnapshotRef.current) {
            setFeedback({ tone: "error", message: mismatch });
          }
          return;
        }
        hasSnapshotRef.current = true;
        setSnapshot(parsed.value);
        setVerificationRequired(false);
        setLoadError(null);
        setCreateServerError(null);
        setConfirmTarget(null);
        setConfirmServerError(null);
        setNarrowTarget(null);
        setWithdrawTarget(null);
        setActiveRulesPreview(null);
        if (notifyRefreshed) {
          setFeedback({ tone: "info", message: "已重新读取当前记忆。" });
        }
      } catch (error) {
        if (requestEpochRef.current !== epoch || timedOut) return;
        const code = extractWorkbenchMemoryErrorCode(error);
        const described = describeMemoryError(code, "read");
        setLoadError(described.message);
        if (hasSnapshotRef.current) {
          setFeedback({ tone: "error", message: described.message });
        }
      } finally {
        clearScheduledTimeout(timer);
        if (requestEpochRef.current === epoch && !timedOut) {
          inFlightRef.current = false;
          setBusyLabel(null);
        }
      }
    },
    [clearScheduledTimeout, ports.workbenchMemory, scheduleTimeout, validScope],
  );

  const runReadRef = useRef(runRead);
  useEffect(() => {
    runReadRef.current = runRead;
  }, [runRead]);

  useEffect(() => {
    if (!visible || validScope === null) {
      clearAllScheduledTimeouts();
      requestEpochRef.current += 1;
      inFlightRef.current = false;
      return;
    }
    const timer = scheduleTimeout(() => {
      void runReadRef.current(false);
    }, 0);
    return () => {
      clearScheduledTimeout(timer);
      clearAllScheduledTimeouts();
      requestEpochRef.current += 1;
      inFlightRef.current = false;
    };
  }, [
    clearAllScheduledTimeouts,
    clearScheduledTimeout,
    scheduleTimeout,
    validScope,
    visible,
  ]);

  useEffect(() => {
    if (!activeRulesPreview || !visible) return;
    const targetToken = activeRulesPreview.preview.token;
    const remainingMs = Math.max(
      0,
      activeRulesPreview.expiresAtMs - Date.now(),
    );
    const timer = scheduleTimeout(() => {
      if (inFlightRef.current) return;
      setActiveRulesPreview((current) =>
        current?.preview.token === targetToken ? null : current,
      );
      setFeedback({
        tone: "warning",
        message: "规则同步预览已超时失效，请重新发起预览。",
      });
    }, remainingMs);
    return () => clearScheduledTimeout(timer);
  }, [activeRulesPreview, clearScheduledTimeout, scheduleTimeout, visible]);

  const runUpdate = useCallback(
    async (
      label: string,
      change: MemoryChange,
      successMessage: string,
      onAccepted?: () => void,
      onRejected?: (message: string, requiresVerification: boolean) => void,
    ) => {
      if (
        !validScope ||
        !snapshot ||
        snapshot.scope !== validScope ||
        inFlightRef.current ||
        verificationRequired
      ) {
        return;
      }
      const request = sanitizeWorkbenchMemoryUpdateRequest({
        expectedRevision: snapshot.revision,
        change,
      });
      if (!request.ok) {
        const described = describeMemoryError(request.error, "update");
        setFeedback({ tone: "error", message: described.message });
        onRejected?.(described.message, false);
        return;
      }

      const targetScope = validScope;
      const epoch = requestEpochRef.current + 1;
      requestEpochRef.current = epoch;
      inFlightRef.current = true;
      setActiveRulesPreview(null);
      setBusyLabel(label);
      setFeedback(null);

      let timedOut = false;
      const timer = scheduleTimeout(() => {
        if (requestEpochRef.current !== epoch) return;
        timedOut = true;
        inFlightRef.current = false;
        setBusyLabel(null);
        setVerificationRequired(true);
        setCreateOpen(null);
        setCreateServerError(null);
        setConfirmTarget(null);
        setConfirmServerError(null);
        setNarrowTarget(null);
        setWithdrawTarget(null);
        setActiveRulesPreview(null);
        setFeedback({
          tone: "error",
          message:
            "等待超时，无法确认本次更改是否已完成，请先重新读取核对，不会自动重发。",
        });
      }, REQUEST_TIMEOUT_MS);

      try {
        const raw = await ports.workbenchMemory.update(
          targetScope,
          request.value,
        );
        if (requestEpochRef.current !== epoch || timedOut) return;
        const parsed = parseWorkbenchMemorySnapshot(raw, targetScope, {
          requireRevision: true,
        });
        if (!parsed.ok) {
          setVerificationRequired(true);
          setCreateOpen(null);
          setCreateServerError(null);
          setConfirmTarget(null);
          setConfirmServerError(null);
          setNarrowTarget(null);
          setWithdrawTarget(null);
          setActiveRulesPreview(null);
          setFeedback({
            tone: "error",
            message: "无法确认本次更改结果，请先重新读取核对，不会自动重发。",
          });
          return;
        }
        setSnapshot(parsed.value);
        setVerificationRequired(false);
        onAccepted?.();
        setFeedback({ tone: "info", message: successMessage });
      } catch (error) {
        if (requestEpochRef.current !== epoch || timedOut) return;
        const code = extractWorkbenchMemoryErrorCode(error);
        const described = describeMemoryError(code, "update");
        if (described.requiresVerification) {
          setVerificationRequired(true);
          setCreateOpen(null);
          setCreateServerError(null);
          setConfirmTarget(null);
          setConfirmServerError(null);
          setNarrowTarget(null);
          setWithdrawTarget(null);
          setActiveRulesPreview(null);
        }
        setFeedback({ tone: "error", message: described.message });
        onRejected?.(described.message, described.requiresVerification);
      } finally {
        clearScheduledTimeout(timer);
        if (requestEpochRef.current === epoch && !timedOut) {
          inFlightRef.current = false;
          setBusyLabel(null);
        }
      }
    },
    [
      clearScheduledTimeout,
      ports.workbenchMemory,
      scheduleTimeout,
      setCreateOpen,
      snapshot,
      validScope,
      verificationRequired,
    ],
  );

  const activeSnapshot =
    snapshot && validScope && snapshot.scope === validScope ? snapshot : null;

  useEffect(() => {
    hasSnapshotRef.current = activeSnapshot !== null;
  }, [activeSnapshot]);

  const captures = useMemo(
    () =>
      (activeSnapshot?.captures ?? []).filter(
        (entry) => entry.confidence === "unknown",
      ),
    [activeSnapshot],
  );

  const items = useMemo(
    () =>
      (activeSnapshot?.items ?? []).filter(
        (entry) => entry.confidence === "user_confirmed",
      ),
    [activeSnapshot],
  );

  const ruleKeyCounts = useMemo(() => {
    const counts = new Map<string, number>();
    for (const item of items) {
      if (item.ruleKey !== null) {
        counts.set(item.ruleKey, (counts.get(item.ruleKey) ?? 0) + 1);
      }
    }
    return counts;
  }, [items]);

  const existingRuleKeys = useMemo(
    () => new Set<string>(ruleKeyCounts.keys()),
    [ruleKeyCounts],
  );

  const isBusy = busyLabel !== null;
  const writesLocked =
    isBusy ||
    verificationRequired ||
    validScope === null ||
    activeSnapshot === null;

  const handleSubmitCapture = useCallback(
    (text: string) => {
      setCreateServerError(null);
      void runUpdate(
        "正在加入待审收件箱…",
        { kind: "capture", text },
        "已加入本项目待审收件箱。",
        () => {
          setCreateOpen(null);
          setCreateServerError(null);
        },
        (message, requiresVerification) => {
          if (!requiresVerification) {
            setCreateServerError(message);
          }
        },
      );
    },
    [runUpdate, setCreateOpen],
  );

  const handleDismiss = useCallback(
    (capture: Capture) => {
      void runUpdate(
        "正在丢弃待审内容…",
        { kind: "dismiss", id: capture.id, version: capture.version },
        "已丢弃该条待审内容。",
      );
    },
    [runUpdate],
  );

  const handleConfirmCapture = useCallback(
    (payload: ConfirmCapturePayload) => {
      setConfirmServerError(null);
      void runUpdate(
        "正在保存确认记忆…",
        {
          kind: "confirm",
          id: payload.id,
          version: payload.version,
          text: payload.text,
          scope: payload.scope,
          allowedAgents: payload.allowedAgents,
          expiresAtMs: payload.expiresAtMs,
          ruleKey: payload.ruleKey,
        },
        "已保存为确认记忆。",
        () => {
          setConfirmTarget(null);
          setConfirmServerError(null);
        },
        (message, requiresVerification) => {
          if (!requiresVerification) {
            setConfirmServerError(message);
          }
        },
      );
    },
    [runUpdate],
  );

  const handleTogglePause = useCallback(
    (item: Item) => {
      if (item.expired) return;
      const nextPaused = !item.paused;
      void runUpdate(
        nextPaused ? "正在暂停记忆…" : "正在恢复记忆…",
        {
          kind: "pause",
          id: item.id,
          version: item.version,
          paused: nextPaused,
        },
        nextPaused
          ? "已暂停这条记忆，并尝试自动清理对应规则文件中的该项受管区段（若文件断开或被手改会持续提示待清理）。"
          : "已恢复这条记忆。",
      );
    },
    [runUpdate],
  );

  const handleNarrowAgents = useCallback(
    (allowedAgents: AgentCatalogId[]) => {
      if (
        !narrowTarget ||
        !isStrictNonEmptyAgentSubset(narrowTarget.allowedAgents, allowedAgents)
      ) {
        return;
      }
      void runUpdate(
        "正在缩小授权范围…",
        {
          kind: "narrow",
          id: narrowTarget.id,
          version: narrowTarget.version,
          allowedAgents,
        },
        "已缩小授权范围。",
        () => setNarrowTarget(null),
      );
    },
    [narrowTarget, runUpdate],
  );

  const handleWithdrawConfirm = useCallback(() => {
    if (!withdrawTarget) return;
    void runUpdate(
      "正在撤回记忆…",
      {
        kind: "withdraw",
        id: withdrawTarget.id,
        version: withdrawTarget.version,
      },
      "已撤回该条记忆。",
      () => setWithdrawTarget(null),
    );
  }, [runUpdate, withdrawTarget]);

  const handleRetryCleanup = useCallback(() => {
    void runUpdate(
      "正在重试本地清理…",
      { kind: "retryCleanup" },
      "已提交本地清理重试。",
    );
  }, [runUpdate]);

  const handleRequestRulesPreview = useCallback(
    async (item: Item, filename: WorkbenchRulesFilename) => {
      if (
        !validScope ||
        !activeSnapshot ||
        activeSnapshot.revision === null ||
        inFlightRef.current ||
        verificationRequired ||
        !isItemEligibleForRulesFilename(item, filename)
      ) {
        return;
      }

      const sanitized = sanitizeWorkbenchRulesPreviewRequest({
        expectedRevision: activeSnapshot.revision,
        itemId: item.id,
        version: item.version,
        filename,
      });
      if (!sanitized.ok) {
        const described = describeRulesError(sanitized.error, "preview");
        setFeedback({ tone: "error", message: described.message });
        return;
      }

      const targetScope = validScope;
      const expectedRevision = activeSnapshot.revision;
      const epoch = requestEpochRef.current + 1;
      requestEpochRef.current = epoch;
      inFlightRef.current = true;
      setActiveRulesPreview(null);
      setBusyLabel(`正在等待选择 ${filename} 文件夹并生成预览…`);
      setFeedback(null);

      let timedOut = false;
      const timer = scheduleTimeout(() => {
        if (requestEpochRef.current !== epoch) return;
        timedOut = true;
        inFlightRef.current = false;
        setBusyLabel(null);
        setActiveRulesPreview(null);
        setFeedback({
          tone: "error",
          message: "等待规则文件预览超时，请重新发起预览。",
        });
      }, WORKBENCH_RULES_REQUEST_TIMEOUT_MS);

      try {
        const raw = await ports.workbenchRules.preview(
          targetScope,
          sanitized.value,
        );
        if (requestEpochRef.current !== epoch || timedOut) return;
        const parsed = parseWorkbenchRulesPreview(raw, {
          scope: targetScope,
          itemId: item.id,
          filename,
        });
        if (!parsed.ok) {
          const described = describeRulesError(parsed.error, "preview");
          setFeedback({ tone: "error", message: described.message });
          return;
        }
        if (parsed.value === null) {
          setFeedback({
            tone: "info",
            message: "已取消选择目录，未改动任何文件。",
          });
          return;
        }
        setActiveRulesPreview({
          preview: parsed.value,
          expectedRevision,
          itemVersion: item.version,
          expiresAtMs: Date.now() + WORKBENCH_RULES_PREVIEW_TTL_MS,
        });
      } catch (error) {
        if (requestEpochRef.current !== epoch || timedOut) return;
        const code = extractWorkbenchRulesErrorCode(error);
        const described = describeRulesError(code, "preview");
        if (described.requiresVerification) {
          setVerificationRequired(true);
        }
        setFeedback({ tone: "error", message: described.message });
      } finally {
        clearScheduledTimeout(timer);
        if (requestEpochRef.current === epoch && !timedOut) {
          inFlightRef.current = false;
          setBusyLabel(null);
        }
      }
    },
    [
      activeSnapshot,
      clearScheduledTimeout,
      ports.workbenchRules,
      scheduleTimeout,
      validScope,
      verificationRequired,
    ],
  );

  const handleConfirmRules = useCallback(
    async (decision: WorkbenchRulesDecision) => {
      if (
        !validScope ||
        !activeSnapshot ||
        !activeRulesPreview ||
        inFlightRef.current ||
        verificationRequired
      ) {
        return;
      }

      if (
        !isWorkbenchRulesPreviewCurrent({
          preview: activeRulesPreview.preview,
          expectedRevision: activeRulesPreview.expectedRevision,
          itemVersion: activeRulesPreview.itemVersion,
          snapshot: activeSnapshot,
          nowMs: Date.now(),
          expiresAtMs: activeRulesPreview.expiresAtMs,
        })
      ) {
        setActiveRulesPreview(null);
        setFeedback({
          tone: "warning",
          message: "规则同步预览已失效，请重新发起预览。",
        });
        return;
      }

      if (
        resolveWorkbenchRulesDecision(activeRulesPreview.preview.status) !==
        decision
      ) {
        setActiveRulesPreview(null);
        return;
      }

      const sanitized = sanitizeWorkbenchRulesConfirmRequest({
        token: activeRulesPreview.preview.token,
        decision,
      });
      if (!sanitized.ok) {
        setActiveRulesPreview(null);
        const described = describeRulesError(sanitized.error, "confirm");
        setFeedback({ tone: "error", message: described.message });
        return;
      }

      const targetScope = validScope;
      const { token, filename, folder } = activeRulesPreview.preview;
      const expectedStatus = expectedConfirmStatusForDecision(decision);
      const epoch = requestEpochRef.current + 1;
      requestEpochRef.current = epoch;
      inFlightRef.current = true;
      setBusyLabel(
        decision === "import"
          ? `正在导入 ${filename} 受管区段到待审…`
          : `正在同步 ${filename} 受管区段…`,
      );
      setFeedback(null);

      let timedOut = false;
      let phase: "confirm" | "refresh" = "confirm";
      let confirmStatus: "verified" | "captured" | null = null;
      let timer = scheduleTimeout(() => {
        if (requestEpochRef.current !== epoch) return;
        timedOut = true;
        inFlightRef.current = false;
        setBusyLabel(null);
        setActiveRulesPreview(null);
        setVerificationRequired(true);
        setFeedback({
          tone: phase === "refresh" ? "warning" : "error",
          message:
            phase === "refresh"
              ? confirmStatus === "captured"
                ? `已将 ${filename} 的受管区段加入待审，但重新读取项目记忆超时，请点击重新读取核对。`
                : `已核实同步到 ${filename}，但重新读取项目记忆超时，请点击重新读取核对。`
              : "等待超时，无法确认本次规则同步是否已完成，请先重新读取核对，不会自动重发。",
        });
      }, WORKBENCH_RULES_REQUEST_TIMEOUT_MS);

      try {
        const rawConfirm = await ports.workbenchRules.confirm(
          targetScope,
          sanitized.value,
        );
        if (requestEpochRef.current !== epoch || timedOut) return;
        const parsedConfirm = parseWorkbenchRulesConfirmResult(rawConfirm, {
          scope: targetScope,
          token,
          expectedStatus,
        });
        if (!parsedConfirm.ok) {
          setActiveRulesPreview(null);
          setVerificationRequired(true);
          setFeedback({
            tone: "error",
            message:
              "无法确认本次规则同步结果，请先重新读取核对，不会自动重发。",
          });
          return;
        }

        confirmStatus = parsedConfirm.value.status;
        setActiveRulesPreview(null);

        phase = "refresh";
        clearScheduledTimeout(timer);
        setBusyLabel("正在重新读取项目记忆…");
        timer = scheduleTimeout(() => {
          if (requestEpochRef.current !== epoch) return;
          timedOut = true;
          inFlightRef.current = false;
          setBusyLabel(null);
          setVerificationRequired(true);
          setFeedback({
            tone: "warning",
            message:
              confirmStatus === "captured"
                ? `已将 ${filename} 的受管区段加入待审，但重新读取项目记忆超时，请点击重新读取核对。`
                : `已核实同步到 ${filename}，但重新读取项目记忆超时，请点击重新读取核对。`,
          });
        }, REQUEST_TIMEOUT_MS);

        try {
          const rawSnapshot = await ports.workbenchMemory.read(targetScope);
          if (requestEpochRef.current !== epoch || timedOut) return;
          const parsedSnapshot = parseWorkbenchMemorySnapshot(
            rawSnapshot,
            targetScope,
            { requireRevision: false },
          );
          if (!parsedSnapshot.ok) {
            setVerificationRequired(true);
            setFeedback({
              tone: "warning",
              message:
                confirmStatus === "captured"
                  ? `已将 ${filename} 的受管区段加入待审，但重新读取项目记忆失败，请点击重新读取核对。`
                  : `已核实同步到 ${filename}，但重新读取项目记忆失败，请点击重新读取核对。`,
            });
            return;
          }
          setSnapshot(parsedSnapshot.value);
          setVerificationRequired(false);
          setLoadError(null);
          setFeedback({
            tone: "info",
            message:
              confirmStatus === "captured"
                ? `已加入待审：已导入「${folder}」中 ${filename} 的受管区段，未改动原文件。`
                : `已核实同步：已更新「${folder}」的 ${filename} 受管区段。`,
          });
        } catch {
          if (requestEpochRef.current !== epoch || timedOut) return;
          setVerificationRequired(true);
          setFeedback({
            tone: "warning",
            message:
              confirmStatus === "captured"
                ? `已将 ${filename} 的受管区段加入待审，但重新读取项目记忆失败，请点击重新读取核对。`
                : `已核实同步到 ${filename}，但重新读取项目记忆失败，请点击重新读取核对。`,
          });
        }
      } catch (error) {
        if (requestEpochRef.current !== epoch || timedOut) return;
        setActiveRulesPreview(null);
        const code = extractWorkbenchRulesErrorCode(error);
        const described = describeRulesError(code, "confirm");
        if (described.requiresVerification) {
          setVerificationRequired(true);
        }
        setFeedback({ tone: "error", message: described.message });
      } finally {
        clearScheduledTimeout(timer);
        if (requestEpochRef.current === epoch && !timedOut) {
          inFlightRef.current = false;
          setBusyLabel(null);
        }
      }
    },
    [
      activeRulesPreview,
      activeSnapshot,
      clearScheduledTimeout,
      ports.workbenchMemory,
      ports.workbenchRules,
      scheduleTimeout,
      validScope,
      verificationRequired,
    ],
  );

  const validRulesPreview =
    visible &&
    activeRulesPreview !== null &&
    isWorkbenchRulesPreviewCurrent({
      preview: activeRulesPreview.preview,
      expectedRevision: activeRulesPreview.expectedRevision,
      itemVersion: activeRulesPreview.itemVersion,
      snapshot: activeSnapshot,
      nowMs: activeRulesPreview.expiresAtMs - 1,
      expiresAtMs: activeRulesPreview.expiresAtMs,
    })
      ? activeRulesPreview
      : null;

  const handleRetryRulesPreview = useCallback(() => {
    if (!validRulesPreview || !activeSnapshot) {
      setActiveRulesPreview(null);
      return;
    }
    const targetItem = activeSnapshot.items.find(
      (entry) => entry.id === validRulesPreview.preview.itemId,
    );
    const filename = validRulesPreview.preview.filename;
    if (!targetItem || !isItemEligibleForRulesFilename(targetItem, filename)) {
      setActiveRulesPreview(null);
      setFeedback({
        tone: "warning",
        message: "当前记忆状态已变化，请重新读取后再发起预览。",
      });
      return;
    }
    void handleRequestRulesPreview(targetItem, filename);
  }, [activeSnapshot, handleRequestRulesPreview, validRulesPreview]);

  const refresh = useCallback(() => {
    if (!visible) return;
    if (validScope === null) {
      void project.refetch();
      return;
    }
    void runRead(true);
  }, [project, runRead, validScope, visible]);

  const entries: CatalogEntry[] = [];

  for (const capture of captures) {
    const originDisplay = describeMemoryOrigin(capture.origin, capture.locator);
    entries.push({
      id: `memory:${capture.id}`,
      kind: "memory",
      title: capture.reviewDue ? "待尽快审核" : "待审候选",
      body: capture.text,
      source: originDisplay.label,
      scope: "project",
      usage: "manual",
      condition: capture.reviewDue
        ? "待尽快审核确认；未确认前不会使用"
        : "待审核确认范围与授权软件后生效；未确认前不会使用",
      targets: [],
      state: "review",
      selectable: false,
      actions: (
        <CaptureEntryActions
          capture={capture}
          originRef={dialogOriginRef}
          disabled={writesLocked}
          onReview={(target) => {
            setConfirmServerError(null);
            setConfirmTarget(target);
          }}
          onDismiss={handleDismiss}
        />
      ),
      detail: (
        <CaptureEntryDetail capture={capture} projectName={projectName} />
      ),
    });
  }

  for (const item of items) {
    const originDisplay = describeMemoryOrigin(item.origin, item.locator);
    const hasRuleConflict =
      item.ruleKey !== null && (ruleKeyCounts.get(item.ruleKey) ?? 0) > 1;
    const eligibleRuleFiles =
      activeSnapshot?.revision !== null ? getEligibleRulesFilenames(item) : [];
    entries.push({
      id: `memory:${item.id}`,
      kind: "memory",
      title: item.ruleKey ?? (item.scope === "project" ? "本项目" : "个人通用"),
      body: item.text,
      source: originDisplay.label,
      scope: item.scope,
      usage: resolveItemUsage(item),
      condition: buildItemCondition(item, projectName),
      targets: [...item.allowedAgents],
      state: item.paused || item.expired ? "shelved" : "assigned",
      selectable: false,
      actions: (
        <ItemEntryActions
          item={item}
          originRef={dialogOriginRef}
          disabled={writesLocked}
          onTogglePause={handleTogglePause}
          onWithdraw={setWithdrawTarget}
        />
      ),
      detail: (
        <ItemEntryDetail
          item={item}
          projectName={projectName}
          hasRuleConflict={hasRuleConflict}
          eligibleRuleFiles={eligibleRuleFiles}
          writesLocked={writesLocked}
          originRef={dialogOriginRef}
          onPreviewRules={(target, filename) => {
            void handleRequestRulesPreview(target, filename);
          }}
          onNarrow={setNarrowTarget}
        />
      ),
    });
  }

  const loading =
    visible &&
    (project.isPending ||
      (validScope !== null && activeSnapshot === null && loadError === null));

  const error = !visible
    ? undefined
    : invalidScopeError !== null
      ? invalidScopeError
      : project.isError
        ? "暂时无法读取当前项目，请刷新后重试。"
        : activeSnapshot === null && loadError !== null
          ? loadError
          : undefined;

  const create = (
    <CreateMemoryButton
      originRef={createOriginRef}
      disabled={!visible || isBusy || invalidScopeError !== null}
      onOpen={() => {
        setCreateServerError(null);
        setCreateOpen(true);
      }}
    />
  );

  const overlay = (
    <PersonaMemoriesOverlay
      visible={visible}
      createOpen={createOpen}
      createSessionKey={createSessionKey}
      createOriginRef={createOriginRef}
      dialogOriginRef={dialogOriginRef}
      projectName={projectName}
      validScope={validScope}
      projectLoading={project.isPending}
      snapshot={activeSnapshot}
      isBusy={isBusy}
      writesLocked={writesLocked}
      verificationRequired={verificationRequired}
      feedback={feedback}
      createServerError={createServerError}
      confirmTarget={confirmTarget}
      confirmServerError={confirmServerError}
      existingRuleKeys={existingRuleKeys}
      narrowTarget={narrowTarget}
      withdrawTarget={withdrawTarget}
      validRulesPreview={validRulesPreview}
      onCloseCreate={() => {
        setCreateOpen(null);
        setCreateServerError(null);
      }}
      onRetryProject={() => {
        void project.refetch();
      }}
      onSubmitCapture={handleSubmitCapture}
      onRefreshVerify={() => {
        void runRead(true);
      }}
      onRetryCleanup={handleRetryCleanup}
      onCloseConfirm={() => {
        setConfirmTarget(null);
        setConfirmServerError(null);
      }}
      onConfirmCapture={handleConfirmCapture}
      onCloseNarrow={() => setNarrowTarget(null)}
      onNarrowAgents={handleNarrowAgents}
      onCloseWithdraw={() => setWithdrawTarget(null)}
      onWithdrawConfirm={handleWithdrawConfirm}
      onCloseRulesPreview={() => setActiveRulesPreview(null)}
      onConfirmRules={(decision) => {
        void handleConfirmRules(decision);
      }}
      onRetryRulesPreview={handleRetryRulesPreview}
    />
  );

  return {
    entries,
    loading,
    ...(error !== undefined ? { error } : {}),
    overlay,
    refresh,
    create,
  };
}
