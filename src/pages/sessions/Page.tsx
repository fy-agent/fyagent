import { useState, useMemo, useCallback, useEffect, useRef } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { DesktopIcon } from "@phosphor-icons/react/dist/csr/Desktop";

import { useFeatures } from "../../shared/features/provider";
import { featureKeys } from "../../shared/features/queries";
import { detectRuntime } from "../../shared/platform/runtime";
import { matchesPrimaryShortcutModifier } from "../../shared/platform/shortcuts";
import { SplitPanes } from "../../shared/ui/split/SplitPanes";
import { useDialogState } from "../../shared/ui/useDialogState";
import { usePersistentVisibility } from "../../shared/ui/PersistentSurface";
import type { DialogOriginRef } from "../../shared/ui/dialogOrigin";
import type {
  LocalProviderProbe,
  MigratableSession,
  RestoreAttempt,
  RestoreRequest,
  RestoreStage,
  SessionMessage,
  SessionMeta,
} from "../../shared/features/session-migration";
import {
  classifyRestoreResults,
  getParentDirectory,
  getSessionStableKey,
  isProviderRestoreSupported,
  parseMigrationError,
  PROVIDER_LABELS,
  RESTORE_STAGE_LABELS,
  SUPPORTED_PROVIDER_IDS,
} from "../../shared/features/session-migration";

import {
  canRetryRestoreRequest,
  hasUnconfirmedRestore,
  isCoveredByRestoreRequest,
  isPreClaimRestoreRejection,
  readFailureFeedback,
  receiptsForRestoreRequest,
  restoreAttemptFeedback,
  unresolvedRestoreFeedback,
  type SessionFailureFeedback,
} from "./failure-feedback";
import {
  ExportPreviewDialog,
  type ExportTargetItem,
} from "./components/ExportPreviewDialog";
import {
  ImportPackageDialog,
  type RestoredOpenTarget,
} from "./components/ImportPackageDialog";
import { StartupGuideDialog } from "./components/StartupGuideDialog";
import { getProviderOpenGuide } from "./provider-guides";
import { SessionsDetailPane } from "./components/SessionsDetailPane";
import { SessionsMasterPane } from "./components/SessionsMasterPane";

import "./page.css";
import "./threads.css";

const EMPTY_MESSAGES: SessionMessage[] = [];

const PROBE_ERROR_CODES = new Set([
  "probe_error",
  "probeError",
  "probeFailed",
  "probe_failed",
  "capabilityProbeFailed",
]);

function getAttemptSeverityRank(stage: RestoreStage): number {
  switch (stage) {
    case "needsReconciliation":
      return 1;
    case "failed":
      return 2;
    case "ambiguous":
      return 3;
    case "nativeWritePending":
      return 4;
    case "packageVerified":
      return 5;
    case "nativeWritten":
      return 6;
    case "nativeReadbackVerified":
      return 7;
    default:
      return 99;
  }
}

function mergeRestoreAttempts(
  base: RestoreAttempt[],
  reconciled: RestoreAttempt[],
): RestoreAttempt[] {
  if (reconciled.length === 0) return base;
  const byId = new Map<string, RestoreAttempt>();
  for (const item of base) {
    byId.set(item.attemptId, item);
  }
  for (const item of reconciled) {
    const existing = byId.get(item.attemptId);
    if (!existing || item.updatedAt >= existing.updatedAt) {
      byId.set(item.attemptId, item);
    }
  }
  return Array.from(byId.values());
}

type ActiveRestoreContext = {
  packageKey: string | null;
  request: RestoreRequest;
  unresolved: boolean;
};

function isCoveredByUnresolvedRequest(
  attempt: RestoreAttempt,
  activeContext: ActiveRestoreContext | null,
): boolean {
  if (!activeContext?.unresolved) return false;
  return isCoveredByRestoreRequest(attempt, activeContext.request);
}

function isCompleteRestoreSelection(
  request: RestoreRequest | null,
  returnedAttempts: RestoreAttempt[],
): boolean {
  if (!request || request.snapshotIds.length === 0) return false;
  return request.snapshotIds.every((id) =>
    returnedAttempts.some(
      (attempt) =>
        attempt.snapshotId === id &&
        attempt.targetProviderId === request.targetProviderId,
    ),
  );
}

function isRequestReconciliationResolved(
  request: RestoreRequest | null,
  matchingAttempts: RestoreAttempt[],
): boolean {
  if (!request || !isCompleteRestoreSelection(request, matchingAttempts)) {
    return false;
  }
  const selectedSet = new Set(request.snapshotIds);
  const relevant = matchingAttempts.filter(
    (attempt) =>
      selectedSet.has(attempt.snapshotId) &&
      attempt.targetProviderId === request.targetProviderId,
  );
  return (
    relevant.length > 0 &&
    !hasUnconfirmedRestore(relevant) &&
    !relevant.some((attempt) => attempt.stage === "needsReconciliation")
  );
}

export function SessionsPage() {
  const { isNative } = detectRuntime();
  const { ports, notify, dismissToast } = useFeatures();
  const queryClient = useQueryClient();
  const visible = usePersistentVisibility();
  const pageRef = useRef<HTMLDivElement>(null);

  const [viewMode, setViewMode] = useState<"sessions" | "attempts">("sessions");
  const [selectedSessionKey, setSelectedSessionKey] = useState<string | null>(
    null,
  );
  const [selectedAttemptId, setSelectedAttemptId] = useState<string | null>(
    null,
  );
  const [providerFilter, setProviderFilter] = useState<string>("all");
  const [searchQuery, setSearchQuery] = useState("");
  const {
    data: sessions = [],
    isFetching: loadingSessions,
    isError: sessionsError,
    error: sessionsLoadError,
  } = useQuery<SessionMeta[]>({
    queryKey: ["sessions-list"],
    queryFn: async () => ports.sessions.listSessions(),
    enabled: isNative && visible,
  });

  const [unresolvedContext, setUnresolvedContext] =
    useState<ActiveRestoreContext | null>(null);

  const {
    data: rawAttempts = [],
    isError: attemptsError,
    error: attemptsLoadError,
    refetch: refetchAttempts,
  } = useQuery<RestoreAttempt[]>({
    queryKey: featureKeys.sessionRestoreAttempts,
    queryFn: async () => ports.sessions.listRestoreAttempts(),
    enabled: isNative && visible,
  });

  const attempts = useMemo(
    () =>
      unresolvedContext?.unresolved
        ? rawAttempts.map((item) =>
            item.stage === "failed" &&
            isCoveredByUnresolvedRequest(item, unresolvedContext)
              ? { ...item, stage: "needsReconciliation" as const }
              : item,
          )
        : rawAttempts,
    [rawAttempts, unresolvedContext],
  );

  const { data: localProbes = {}, refetch: refetchLocalProbes } = useQuery<
    Record<string, LocalProviderProbe>
  >({
    queryKey: ["sessions-local-probes"],
    queryFn: async () => {
      const result: Record<string, LocalProviderProbe> = {};
      await Promise.all(
        SUPPORTED_PROVIDER_IDS.map(async (pId) => {
          try {
            result[pId] = await ports.sessions.probeLocalProvider(pId);
          } catch (err) {
            const parsed = parseMigrationError(err);
            result[pId] = {
              providerId: pId,
              installed: false,
              extractionSupported: false,
              writeSupported: false,
              reasonCode:
                parsed.code !== "unknown" ? parsed.code : "probe_error",
            };
          }
        }),
      );
      return result;
    },
    enabled: isNative && visible,
  });

  const filteredSessions = useMemo(() => {
    return sessions.filter((s: SessionMeta) => {
      if (providerFilter !== "all" && s.providerId !== providerFilter) {
        return false;
      }
      if (!searchQuery.trim()) return true;
      const q = searchQuery.trim().toLowerCase();
      const title = (s.title || "").toLowerCase();
      const summary = (s.summary || "").toLowerCase();
      const sId = s.sessionId.toLowerCase();
      const pId = s.providerId.toLowerCase();
      const dir = (s.projectDir || "").toLowerCase();
      return (
        title.includes(q) ||
        summary.includes(q) ||
        sId.includes(q) ||
        pId.includes(q) ||
        dir.includes(q)
      );
    });
  }, [sessions, providerFilter, searchQuery]);

  const selectedSession = useMemo(() => {
    return (
      filteredSessions.find(
        (s) => getSessionStableKey(s) === selectedSessionKey,
      ) ??
      filteredSessions[0] ??
      null
    );
  }, [filteredSessions, selectedSessionKey]);

  const activeStableKey = selectedSession
    ? getSessionStableKey(selectedSession)
    : null;

  const selectedAttempt = useMemo<RestoreAttempt | null>(() => {
    if (attempts.length === 0 || !selectedAttemptId) return null;
    return (
      attempts.find((a: RestoreAttempt) => a.attemptId === selectedAttemptId) ??
      null
    );
  }, [attempts, selectedAttemptId]);

  const { data: sessionDetailData, isLoading: loadingDetail } = useQuery({
    queryKey: [
      "session-detail",
      selectedSession?.providerId,
      selectedSession?.sourcePath,
      selectedSession?.sessionId,
    ],
    queryFn: async () => {
      if (!selectedSession) {
        return {
          rawMessages: EMPTY_MESSAGES,
          sourceRead: "pending" as const,
          migratable: null,
          sourceReadError: null,
          extractionError: null,
        };
      }
      const sourcePath = selectedSession.sourcePath || "";
      let rawMsgs: SessionMessage[];
      let sourceRead: "available" | "failed" = "available";
      let migratable: MigratableSession | null = null;
      let sourceReadError: SessionFailureFeedback | null = null;
      let extractionError: SessionFailureFeedback | null = null;

      try {
        rawMsgs = await ports.sessions.getSessionMessages(
          selectedSession.providerId,
          sourcePath,
        );
      } catch (err) {
        rawMsgs = EMPTY_MESSAGES;
        sourceRead = "failed";
        sourceReadError = readFailureFeedback(err, "source");
      }

      try {
        migratable = await ports.sessions.previewSessionMigration(
          selectedSession.providerId,
          sourcePath,
        );
      } catch (err) {
        extractionError = readFailureFeedback(err, "extraction");
      }

      return {
        rawMessages: rawMsgs,
        sourceRead,
        migratable,
        sourceReadError,
        extractionError,
      };
    },
    enabled: isNative && visible && Boolean(selectedSession),
  });

  const rawMessages = sessionDetailData?.rawMessages ?? EMPTY_MESSAGES;
  const migratableSession = sessionDetailData?.migratable ?? null;
  const sourceReadError = sessionDetailData?.sourceReadError ?? null;

  const targetWorkspace = selectedSession?.projectDir ?? "";

  const [exportTargets, setExportTargets, exportSessionKey] =
    useDialogState<ExportTargetItem[]>();
  const [lastExportDir, setLastExportDir] = useState("");
  const [importOpen, setImportOpen] = useState(false);
  const [importProbes, setImportProbes] = useState<Record<
    string,
    LocalProviderProbe
  > | null>(null);
  const importProbeGeneration = useRef(0);
  const [guideTarget, setGuideTarget, guideSessionKey] =
    useDialogState<RestoredOpenTarget>();

  const [exportOriginRef] = useState<DialogOriginRef>({ current: null });
  const [importOriginRef] = useState<DialogOriginRef>({ current: null });
  const [guideOriginRef] = useState<DialogOriginRef>({ current: null });

  const [verifyingAttemptIds, setVerifyingAttemptIds] = useState<Set<string>>(
    () => new Set(),
  );
  const verifyingAttemptIdsRef = useRef<Set<string>>(new Set());
  const [readbackErrors, setReadbackErrors] = useState<
    Map<string, SessionFailureFeedback>
  >(() => new Map());
  const [reviewingAttempts, setReviewingAttempts] = useState(false);
  const autoVerifiedAttemptIdsRef = useRef<Set<string>>(new Set());

  const refreshSessions = useCallback(async () => {
    await Promise.all([
      queryClient.invalidateQueries({ queryKey: ["sessions-list"] }),
      queryClient.invalidateQueries({ queryKey: ["session-detail"] }),
    ]);
  }, [queryClient]);

  const refreshRestoreAttempts = useCallback(async () => {
    await queryClient.cancelQueries(
      { queryKey: featureKeys.sessionRestoreAttempts, exact: true },
      { revert: true },
    );
    // A clock rollback can put the cached read in the future even with
    // staleTime zero. Mark it stale without starting a second observer read.
    await queryClient.invalidateQueries({
      queryKey: featureKeys.sessionRestoreAttempts,
      exact: true,
      refetchType: "none",
    });
    return queryClient.fetchQuery<RestoreAttempt[]>({
      queryKey: featureKeys.sessionRestoreAttempts,
      queryFn: () => ports.sessions.listRestoreAttempts(),
      staleTime: 0,
    });
  }, [ports.sessions, queryClient]);

  const activeAttempt = useMemo<RestoreAttempt | null>(() => {
    if (viewMode === "attempts") {
      return selectedAttempt;
    }
    if (!selectedSession) return null;

    const targetMatches = attempts.filter(
      (a: RestoreAttempt) =>
        a.targetProviderId === selectedSession.providerId &&
        a.targetNativeId === selectedSession.sessionId,
    );
    if (targetMatches.length > 0) {
      return targetMatches
        .slice()
        .sort(
          (a, b) =>
            getAttemptSeverityRank(a.stage) - getAttemptSeverityRank(b.stage),
        )[0];
    }

    if (migratableSession) {
      const originMatches = attempts.filter(
        (a: RestoreAttempt) =>
          a.origin.originId === migratableSession.origin.originId &&
          a.snapshotId === migratableSession.snapshotId &&
          a.targetProviderId === selectedSession.providerId,
      );
      if (originMatches.length > 0) {
        return originMatches
          .slice()
          .sort(
            (a, b) =>
              getAttemptSeverityRank(a.stage) - getAttemptSeverityRank(b.stage),
          )[0];
      }
    }

    return null;
  }, [viewMode, selectedAttempt, selectedSession, attempts, migratableSession]);

  const activeProviderId =
    viewMode === "attempts"
      ? selectedAttempt?.targetProviderId
      : selectedSession?.providerId;
  const activeProviderProbe = activeProviderId
    ? localProbes[activeProviderId]
    : undefined;

  const restoreSupport = isProviderRestoreSupported(activeProviderProbe);
  const isCapabilityVerified = restoreSupport.supported;
  const isProbeError = Boolean(
    activeProviderProbe?.reasonCode &&
      PROBE_ERROR_CODES.has(activeProviderProbe.reasonCode),
  );

  const canOpenTarget =
    isCapabilityVerified &&
    (!activeAttempt ||
      [
        "nativeReadbackVerified",
        "targetOpened",
        "restartReadbackVerified",
        "nextTurnRequestVerified",
        "nextTurnReplyVerified",
      ].includes(activeAttempt.stage));

  const capabilityReason = restoreSupport.reason;

  const handleOpenExport = useCallback(
    (items?: SessionMeta[], origin?: HTMLElement | null) => {
      const chosen = items ?? (selectedSession ? [selectedSession] : []);
      if (!chosen.length) {
        notify({ tone: "info", title: "请先选择会话" });
        return;
      }
      exportOriginRef.current = origin ?? null;
      setExportTargets(
        chosen.map((s) => ({
          providerId: s.providerId,
          sourcePath: s.sourcePath ?? "",
          sessionId: s.sessionId,
          title: s.title || s.sessionId,
        })),
      );
    },
    [exportOriginRef, notify, selectedSession, setExportTargets],
  );

  const handleOpenImport = useCallback(() => {
    const generation = ++importProbeGeneration.current;
    setImportProbes(null);
    setImportOpen(true);
    // Do not share an in-flight probe that started before this opening.
    void queryClient
      .cancelQueries({ queryKey: ["sessions-local-probes"], exact: true })
      .then(() => {
        if (generation !== importProbeGeneration.current) return;
        return refetchLocalProbes();
      })
      .then((result) => {
        if (generation === importProbeGeneration.current) {
          setImportProbes(result?.isSuccess ? result.data : {});
        }
      });
  }, [queryClient, refetchLocalProbes]);

  const hasOpenDialog = Boolean(exportTargets || importOpen || guideTarget);
  useEffect(() => {
    if (!visible || hasOpenDialog) return;

    const handleKeyDown = (e: KeyboardEvent) => {
      if (
        e.defaultPrevented ||
        e.isComposing ||
        e.repeat ||
        !matchesPrimaryShortcutModifier(e)
      ) {
        return;
      }
      const key = e.key.toLowerCase();
      if (key !== "e" && key !== "i") return;

      const page = pageRef.current;
      if (!page || page.closest("[hidden], [inert]")) return;

      for (const context of [e.target, document.activeElement]) {
        if (
          context === null ||
          context === window ||
          context === document ||
          context === document.body
        ) {
          continue;
        }
        if (!(context instanceof Node) || !page.contains(context)) return;
        const element =
          context instanceof Element ? context : context.parentElement;
        if (
          element?.closest("input, textarea, select") ||
          element?.closest('[contenteditable]:not([contenteditable="false"])')
        ) {
          return;
        }
      }

      const dialogs = document.querySelectorAll(
        '[role="dialog"], [role="alertdialog"]',
      );
      if (
        Array.from(dialogs).some(
          (dialog) =>
            dialog.getAttribute("data-state") !== "closed" &&
            !dialog.closest('[hidden], [inert], [aria-hidden="true"]'),
        )
      ) {
        return;
      }

      if (key === "e") {
        e.preventDefault();
        handleOpenExport();
      } else {
        e.preventDefault();
        handleOpenImport();
      }
    };
    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [visible, hasOpenDialog, handleOpenExport, handleOpenImport]);

  const handleExport = async (
    itemsToExport: Array<{ providerId: string; sourcePath: string }>,
    targetPath: string,
  ) => {
    if (itemsToExport.length === 0) {
      return {
        path: targetPath,
        sessionCount: 0,
        byteLen: 0,
        packageFileDigest: "",
      };
    }

    const result = await ports.sessions.exportSessionPackage(
      itemsToExport,
      targetPath,
    );
    const savedDir = getParentDirectory(result.path);
    if (savedDir) {
      setLastExportDir(savedDir);
    }
    notify({
      tone: "success",
      title: "会话包导出完成",
      description: `已保存 ${result.sessionCount} 个会话至 ${result.path}`,
    });
    void refreshSessions();
    return result;
  };

  const handlePreviewSession = useCallback(
    (pId: string, sPath: string) =>
      ports.sessions.previewSessionMigration(pId, sPath),
    [ports.sessions],
  );

  const handlePickExportPath = useCallback(
    (defaultName: string) => ports.sessions.pickExportPath(defaultName),
    [ports.sessions],
  );

  const currentImportPackageKeyRef = useRef<string | null>(null);
  const lastRestoreToastIdRef = useRef<number | null>(null);
  const lastRestoreContextRef = useRef<ActiveRestoreContext | null>(null);

  const clearLastRestoreToast = useCallback(() => {
    if (lastRestoreContextRef.current) {
      lastRestoreContextRef.current.unresolved = false;
    }
    setUnresolvedContext(null);
    if (lastRestoreToastIdRef.current !== null) {
      dismissToast(lastRestoreToastIdRef.current);
      lastRestoreToastIdRef.current = null;
    }
  }, [dismissToast]);

  // The unresolved toast belongs to one request. Dismiss it as soon as its
  // covering receipts are complete and settled, so it never sits beside the
  // success notice for the same import.
  const dismissResolvedRestoreToast = useCallback(
    (receipts: RestoreAttempt[]) => {
      const activeContext = lastRestoreContextRef.current;
      if (!activeContext?.unresolved) return;
      if (
        isRequestReconciliationResolved(
          activeContext.request,
          receiptsForRestoreRequest(receipts, activeContext.request),
        )
      ) {
        clearLastRestoreToast();
      }
    },
    [clearLastRestoreToast],
  );

  const handleRestore = async (request: RestoreRequest) => {
    clearLastRestoreToast();
    lastRestoreContextRef.current = {
      packageKey: currentImportPackageKeyRef.current,
      request,
      unresolved: false,
    };
    let res: RestoreAttempt[];
    try {
      res = await ports.sessions.restoreSessionPackage(request);
    } catch (err) {
      // A rejection before any receipt was claimed wrote nothing. The dialog
      // keeps the draft editable; there is no request left to reconcile.
      if (isPreClaimRestoreRejection(err)) throw err;
      const nextContext: ActiveRestoreContext = {
        packageKey: currentImportPackageKeyRef.current,
        request,
        unresolved: true,
      };
      lastRestoreContextRef.current = nextContext;
      setUnresolvedContext(nextContext);
      const unresolved = unresolvedRestoreFeedback(err);
      lastRestoreToastIdRef.current = notify({
        tone: "error",
        title: unresolved.phase,
        description: unresolved.nextStep,
      });
      throw err;
    } finally {
      await refreshRestoreAttempts().catch(() => undefined);
      void refreshSessions();
    }
    const hasIncompleteSelection =
      res.length > 0 && !isCompleteRestoreSelection(request, res);
    const canRetryBatch =
      canRetryRestoreRequest(res, request) &&
      isProviderRestoreSupported(importProbes?.[request.targetProviderId])
        .supported;
    const classification = classifyRestoreResults(res, {
      hasIncompleteSelection,
      canRetryBatch,
    });

    if (
      classification.kind === "empty" ||
      classification.kind === "needsReconciliation" ||
      classification.kind === "failed"
    ) {
      lastRestoreToastIdRef.current = notify({
        tone: "error",
        title: classification.summaryTitle,
        description: classification.summaryDescription,
      });
    } else if (
      classification.kind === "ambiguous" ||
      (classification.kind === "pending" &&
        !res.some((attempt) => attempt.stage === "nativeWritten"))
    ) {
      lastRestoreToastIdRef.current = notify({
        tone: "info",
        title: classification.summaryTitle,
        description: classification.summaryDescription,
      });
    } else if (classification.isAllCleanSuccess) {
      const providerLabel =
        PROVIDER_LABELS[request.targetProviderId] ?? request.targetProviderId;
      lastRestoreToastIdRef.current = notify({
        tone: "success",
        title: `已恢复到 ${providerLabel}`,
        description: `已确认保存 ${res.length} 个会话。${getProviderOpenGuide(request.targetProviderId).nextStepHint}`,
      });
    }

    return res;
  };

  const setAttemptReadbackError = useCallback(
    (attemptId: string, feedback: SessionFailureFeedback) => {
      setReadbackErrors((prev) => {
        const next = new Map(prev);
        next.set(attemptId, feedback);
        return next;
      });
    },
    [],
  );

  const clearAttemptReadbackError = useCallback((attemptId: string) => {
    setReadbackErrors((prev) => {
      if (!prev.has(attemptId)) return prev;
      const next = new Map(prev);
      next.delete(attemptId);
      return next;
    });
  }, []);

  const handleVerifyReadback = useCallback(
    async (targetAttempt?: RestoreAttempt) => {
      const attempt = targetAttempt ?? activeAttempt;
      if (!attempt) return;
      if (verifyingAttemptIdsRef.current.has(attempt.attemptId)) return;

      clearAttemptReadbackError(attempt.attemptId);
      verifyingAttemptIdsRef.current.add(attempt.attemptId);
      let reread = false;
      setVerifyingAttemptIds((prev) => {
        const next = new Set(prev);
        next.add(attempt.attemptId);
        return next;
      });
      try {
        const updated = await ports.sessions.verifyNativeReadback(
          attempt.attemptId,
        );
        if (
          isCoveredByUnresolvedRequest(updated, lastRestoreContextRef.current)
        ) {
          let receipts: RestoreAttempt[];
          try {
            receipts = mergeRestoreAttempts(await refreshRestoreAttempts(), [
              updated,
            ]);
            reread = true;
          } catch {
            // Never consult stale cached attempts after a lost reply: only the
            // freshly returned verification receipt is authoritative here.
            receipts = [updated];
          }
          dismissResolvedRestoreToast(receipts);
        }
        if (updated.stage === "nativeReadbackVerified") {
          clearAttemptReadbackError(attempt.attemptId);
          const providerLabel =
            PROVIDER_LABELS[updated.targetProviderId] ??
            updated.targetProviderId;
          notify({
            tone: "success",
            title: `已恢复到 ${providerLabel}`,
            description: getProviderOpenGuide(updated.targetProviderId)
              .nextStepHint,
          });
        } else if (updated.stage === "nativeWritten" && updated.lastError) {
          const feedback: SessionFailureFeedback = {
            ...restoreAttemptFeedback(updated),
            phase: "目标历史核对未通过",
            message: parseMigrationError(updated.lastError).message,
            nextStep: "可点击「重新校验」或重新核对导入结果，不再次写入。",
          };
          setAttemptReadbackError(attempt.attemptId, feedback);
          notify({
            tone: "error",
            title: "无法自动核对目标历史",
            description: feedback.message,
          });
        } else if (updated.stage === "needsReconciliation") {
          clearAttemptReadbackError(attempt.attemptId);
          notify({
            tone: "error",
            title: "目标历史与迁移内容不一致",
            description:
              "目标软件中的本地历史与迁移内容未完全匹配。请先检查目标历史，不要再次导入。",
          });
        } else if (updated.stage === "failed") {
          clearAttemptReadbackError(attempt.attemptId);
          notify({
            tone: "error",
            title: "无法核对目标历史",
            description: restoreAttemptFeedback(updated).writeSummary,
          });
        } else {
          notify({
            tone: "info",
            title: "恢复状态已更新",
            description: `当前状态: ${RESTORE_STAGE_LABELS[updated.stage as RestoreStage] ?? updated.stage}`,
          });
        }
        void refreshSessions();
      } catch (err) {
        const feedback: SessionFailureFeedback = {
          ...restoreAttemptFeedback(attempt),
          phase: "无法读取目标历史",
          message: parseMigrationError(err).message,
          nextStep: "可点击「重新校验」或重新核对导入结果，不再次写入。",
        };
        setAttemptReadbackError(attempt.attemptId, feedback);
        notify({
          tone: "error",
          title: "无法自动核对目标历史",
          description: feedback.message,
        });
      } finally {
        if (!reread) {
          const refreshed = await refreshRestoreAttempts().catch(
            () => undefined,
          );
          if (refreshed) dismissResolvedRestoreToast(refreshed);
        }
        verifyingAttemptIdsRef.current.delete(attempt.attemptId);
        setVerifyingAttemptIds((prev) => {
          if (!prev.has(attempt.attemptId)) return prev;
          const next = new Set(prev);
          next.delete(attempt.attemptId);
          return next;
        });
      }
    },
    [
      activeAttempt,
      clearAttemptReadbackError,
      dismissResolvedRestoreToast,
      notify,
      ports.sessions,
      refreshRestoreAttempts,
      refreshSessions,
      setAttemptReadbackError,
    ],
  );

  // Opening the workbench or filtering can change the preview. Only a
  // deliberate selection may start a native check of a previous import.
  useEffect(() => {
    if (
      !visible ||
      importOpen ||
      (viewMode === "sessions" && activeStableKey !== selectedSessionKey) ||
      !activeAttempt ||
      activeAttempt.stage !== "nativeWritten"
    ) {
      return;
    }
    if (
      verifyingAttemptIds.has(activeAttempt.attemptId) ||
      autoVerifiedAttemptIdsRef.current.has(activeAttempt.attemptId)
    ) {
      return;
    }
    autoVerifiedAttemptIdsRef.current.add(activeAttempt.attemptId);
    void handleVerifyReadback(activeAttempt);
  }, [
    activeAttempt,
    activeStableKey,
    selectedSessionKey,
    viewMode,
    handleVerifyReadback,
    importOpen,
    verifyingAttemptIds,
    visible,
  ]);

  const isActiveAttemptVerifying = Boolean(
    activeAttempt && verifyingAttemptIds.has(activeAttempt.attemptId),
  );

  const activeReadbackError = useMemo(() => {
    if (!activeAttempt) return null;
    const recorded = readbackErrors.get(activeAttempt.attemptId);
    if (recorded) {
      return { attemptId: activeAttempt.attemptId, feedback: recorded };
    }
    if (
      activeAttempt.stage === "nativeWritten" &&
      activeAttempt.lastError &&
      !isActiveAttemptVerifying
    ) {
      return {
        attemptId: activeAttempt.attemptId,
        feedback: {
          ...restoreAttemptFeedback(activeAttempt),
          phase: "目标历史核对未通过",
          message: parseMigrationError(activeAttempt.lastError).message,
          nextStep: "可点击「重新校验」或重新核对导入结果，不再次写入。",
        },
      };
    }
    return null;
  }, [activeAttempt, isActiveAttemptVerifying, readbackErrors]);

  const handleReviewRestore = async () => {
    setReviewingAttempts(true);
    try {
      let reconciled: RestoreAttempt[];
      try {
        reconciled = await ports.sessions.reconcileRestoreAttempts();
      } catch (error) {
        await refreshRestoreAttempts().catch(() => undefined);
        throw error;
      }
      let receipts: RestoreAttempt[];
      try {
        const refreshed = await refreshRestoreAttempts();
        receipts = mergeRestoreAttempts(refreshed, reconciled);
        if (reconciled.length > 0) {
          queryClient.setQueryData(
            featureKeys.sessionRestoreAttempts,
            receipts,
          );
        }
      } catch (refreshError) {
        if (reconciled.length === 0) {
          throw refreshError;
        }
        receipts = reconciled;
        const cached =
          queryClient.getQueryData<RestoreAttempt[]>(
            featureKeys.sessionRestoreAttempts,
          ) ?? rawAttempts;
        queryClient.setQueryData(
          featureKeys.sessionRestoreAttempts,
          mergeRestoreAttempts(cached, reconciled),
        );
      }
      setReadbackErrors((prev) => {
        if (prev.size === 0) return prev;
        let changed = false;
        const next = new Map(prev);
        for (const receipt of receipts) {
          if (
            next.has(receipt.attemptId) &&
            receipt.stage !== "nativeWritten"
          ) {
            next.delete(receipt.attemptId);
            changed = true;
          }
        }
        return changed ? next : prev;
      });
      return receipts;
    } finally {
      setReviewingAttempts(false);
    }
  };

  const openGuideFor = useCallback(
    (target?: RestoredOpenTarget) => {
      if (target) {
        setGuideTarget(target);
        return;
      }
      setGuideTarget({
        providerId: activeAttempt
          ? activeAttempt.targetProviderId
          : (selectedSession?.providerId ?? "codex"),
        nativeSessionId:
          activeAttempt?.targetNativeId || selectedSession?.sessionId,
      });
    },
    [activeAttempt, selectedSession, setGuideTarget],
  );

  const handleOpenRestoredByAttemptId = useCallback(
    async (attemptId: string, target?: RestoredOpenTarget) => {
      const matchedAttempt = attempts.find((a) => a.attemptId === attemptId);
      const resolvedTarget: RestoredOpenTarget | undefined =
        target ??
        (matchedAttempt
          ? {
              providerId: matchedAttempt.targetProviderId,
              nativeSessionId: matchedAttempt.targetNativeId,
            }
          : undefined);
      try {
        const opened = await ports.sessions.openRestoredSession(attemptId);
        if (opened) {
          notify({
            tone: "success",
            title: "已请求打开目标软件",
            description: "已向目标客户端发起唤起请求，请在目标软件中继续对话。",
          });
        } else {
          notify({
            tone: "info",
            title: "未能直接唤起客户端",
            description: "已为您打开对应软件的启动指引。",
          });
          openGuideFor(resolvedTarget);
        }
      } catch (err) {
        notify({
          tone: "error",
          title: "拉起目标客户端失败",
          description: parseMigrationError(err).message,
        });
        openGuideFor(resolvedTarget);
      }
    },
    [attempts, notify, openGuideFor, ports.sessions],
  );

  const handleResumeInTarget = async () => {
    if (!activeAttempt) {
      openGuideFor();
      return;
    }
    await handleOpenRestoredByAttemptId(activeAttempt.attemptId, {
      providerId: activeAttempt.targetProviderId,
      nativeSessionId: activeAttempt.targetNativeId,
    });
  };

  if (!isNative) {
    return (
      <div
        ref={pageRef}
        className="fy-sessions-page"
        data-testid="sessions-page"
      >
        <div className="fy-browser-native-blocker" role="status">
          <div className="fy-blocker-card">
            <DesktopIcon size={44} weight="duotone" />
            <h1>本机会话</h1>
            <p>在 FyAgent 桌面端查看和迁移本机的会话。</p>
          </div>
        </div>
      </div>
    );
  }

  return (
    <div ref={pageRef} className="fy-sessions-page" data-testid="sessions-page">
      <SplitPanes
        className="fy-sessions-split-layout"
        stackedPaneHeight={500}
        minWidths={[392, 360]}
        defaultWidths={[615, 570]}
        flexiblePane={1}
        separatorLabels={["调整会话列表与详情宽度"]}
      >
        <SessionsMasterPane
          viewMode={viewMode}
          onChangeViewMode={setViewMode}
          sessions={sessions}
          filteredSessions={filteredSessions}
          loadingSessions={loadingSessions}
          sessionsError={sessionsError}
          sessionsLoadError={sessionsLoadError}
          onRefetchSessions={() => void refreshSessions()}
          onImport={(origin) => {
            importOriginRef.current = origin;
            handleOpenImport();
          }}
          onExport={handleOpenExport}
          providerFilter={providerFilter}
          onChangeProviderFilter={setProviderFilter}
          searchQuery={searchQuery}
          onChangeSearchQuery={setSearchQuery}
          activeStableKey={activeStableKey}
          onSelectSessionKey={setSelectedSessionKey}
          attempts={attempts}
          attemptsError={attemptsError}
          attemptsLoadError={attemptsLoadError}
          onRefetchAttempts={() => void refetchAttempts()}
          activeAttemptId={activeAttempt?.attemptId}
          onSelectAttemptId={setSelectedAttemptId}
        />

        <SessionsDetailPane
          viewMode={viewMode}
          sessionListState={
            sessionsError
              ? "error"
              : sessions.length === 0
                ? loadingSessions
                  ? "loading"
                  : "empty"
                : filteredSessions.length === 0
                  ? "filtered"
                  : "ready"
          }
          selectedSession={selectedSession}
          activeAttempt={activeAttempt}
          activeProviderProbe={activeProviderProbe}
          canOpenTarget={canOpenTarget}
          isCapabilityVerified={isCapabilityVerified}
          isProbeError={isProbeError}
          capabilityReason={capabilityReason}
          loadingDetail={loadingDetail}
          migratableSession={migratableSession}
          sourceReadError={viewMode === "sessions" ? sourceReadError : null}
          rawMessages={rawMessages}
          readbackError={activeReadbackError}
          reviewingAttempts={reviewingAttempts}
          verifyingReadback={isActiveAttemptVerifying}
          guideOriginRef={guideOriginRef}
          onOpenGuide={() => openGuideFor()}
          onResumeInTarget={() => void handleResumeInTarget()}
          onRetrySource={() => {
            if (!selectedSession) return;
            void queryClient.invalidateQueries({
              queryKey: [
                "session-detail",
                selectedSession.providerId,
                selectedSession.sourcePath,
                selectedSession.sessionId,
              ],
            });
          }}
          onReviewRestoreWithFeedback={(attempt) =>
            void handleReviewRestore()
              .then((receipts) => {
                dismissResolvedRestoreToast(receipts);
              })
              .catch((error) => {
                if (attempt) {
                  const coveredByUnresolved = isCoveredByUnresolvedRequest(
                    attempt,
                    lastRestoreContextRef.current,
                  );
                  const baseFeedback = coveredByUnresolved
                    ? unresolvedRestoreFeedback(error)
                    : restoreAttemptFeedback(attempt);
                  setAttemptReadbackError(attempt.attemptId, {
                    ...baseFeedback,
                    phase: "导入结果核对失败",
                    message: parseMigrationError(error).message,
                  });
                }
              })
          }
          onVerifyReadback={() =>
            void handleVerifyReadback(activeAttempt ?? undefined)
          }
        />
      </SplitPanes>

      {exportTargets && (
        <ExportPreviewDialog
          key={exportSessionKey}
          open={Boolean(exportTargets)}
          onOpenChange={(open) => {
            if (!open) setExportTargets(null);
          }}
          targets={exportTargets}
          onPreviewSession={handlePreviewSession}
          onExport={handleExport}
          onPickExportPath={handlePickExportPath}
          defaultExportDir={lastExportDir || undefined}
          originRef={exportOriginRef}
        />
      )}

      <ImportPackageDialog
        open={importOpen}
        onOpenChange={setImportOpen}
        onReadPackage={async (path) => {
          clearLastRestoreToast();
          const res = await ports.sessions.readSessionPackage(path);
          currentImportPackageKeyRef.current = `${path.trim()}::${res.package.sessions
            .map((s) => s.snapshotId)
            .sort()
            .join(",")}`;
          lastRestoreContextRef.current = null;
          return res;
        }}
        onRestore={handleRestore}
        onReviewRestore={handleReviewRestore}
        onReviewResolved={(resolvedAttempts, resolvedRequestId) => {
          if (
            hasUnconfirmedRestore(resolvedAttempts) ||
            resolvedAttempts.some(
              (attempt) => attempt.stage === "needsReconciliation",
            )
          ) {
            return;
          }
          const activeContext = lastRestoreContextRef.current;
          if (
            !activeContext?.unresolved ||
            (resolvedRequestId !== undefined &&
              activeContext.request.requestId === resolvedRequestId &&
              isRequestReconciliationResolved(
                activeContext.request,
                receiptsForRestoreRequest(
                  resolvedAttempts,
                  activeContext.request,
                ),
              ))
          ) {
            clearLastRestoreToast();
          }
        }}
        onVerifyReadback={async (attemptId) => {
          try {
            return await ports.sessions.verifyNativeReadback(attemptId);
          } finally {
            await refreshRestoreAttempts().catch(() => undefined);
            void refreshSessions();
          }
        }}
        onOpenRestoredSession={handleOpenRestoredByAttemptId}
        onPickPackageFile={() => ports.sessions.pickPackageFile()}
        onPickDirectory={() => ports.sessions.pickDirectory()}
        localProbes={importProbes}
        initialTargetWorkspace={targetWorkspace}
        originRef={importOriginRef}
        onImportSuccess={(verifiedAttempts, meta) => {
          void refreshSessions();
          const activeContext = lastRestoreContextRef.current;
          const matchesActiveRequest =
            activeContext !== null &&
            activeContext.packageKey ===
              (meta?.packageKey ?? currentImportPackageKeyRef.current) &&
            meta?.requestId !== undefined &&
            activeContext.request.requestId === meta.requestId;
          const hasIncompleteSelection =
            meta?.completeSelection === false ||
            (matchesActiveRequest &&
              !isCompleteRestoreSelection(
                activeContext.request,
                verifiedAttempts,
              ));
          const classification = classifyRestoreResults(verifiedAttempts, {
            hasIncompleteSelection,
          });
          if (
            meta?.autoVerified &&
            !hasIncompleteSelection &&
            classification.isAllCleanSuccess &&
            verifiedAttempts.length > 0
          ) {
            clearLastRestoreToast();
            const pId = verifiedAttempts[0].targetProviderId;
            const providerLabel = PROVIDER_LABELS[pId] ?? pId;
            lastRestoreToastIdRef.current = notify({
              tone: "success",
              title: `已恢复到 ${providerLabel}`,
              description: `已确认保存 ${verifiedAttempts.length} 个会话。${getProviderOpenGuide(pId).nextStepHint}`,
            });
          }
        }}
      />

      {guideTarget && (
        <StartupGuideDialog
          key={guideSessionKey}
          open={Boolean(guideTarget)}
          onOpenChange={(open) => {
            if (!open) setGuideTarget(null);
          }}
          providerId={guideTarget.providerId}
          nativeSessionId={guideTarget.nativeSessionId}
          originRef={guideOriginRef}
        />
      )}
    </div>
  );
}
