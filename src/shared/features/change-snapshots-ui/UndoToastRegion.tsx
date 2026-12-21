import { useQueryClient } from "@tanstack/react-query";
import {
  lazy,
  Suspense,
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";

import { classNames } from "../../design-system/classNames";
import { Button } from "../../ui/Button";
import {
  getBlockingModalOpenSnapshot,
  subscribeBlockingModalOpen,
} from "../../ui/blockingModalPresence";
import type { DialogOriginRef } from "../../ui/dialogOrigin";
import { ToastViewport } from "../../ui/ToastViewport";
import { confirmUndoConflict } from "../change-snapshots";
import {
  useOptionalFeatures,
  useOptionalToastHostStore,
  type ToastHostSnapshot,
} from "../provider";
import {
  formatAppliedSummary,
  formatSnapshotAppLabel,
  formatUndoErrorMessage,
} from "./formatters";
import { invalidateAfterSnapshotUndo } from "./invalidateAfterUndo";
import {
  dismissUndoToast,
  getConflictModalPauseSnapshot,
  getUndoToastsSnapshot,
  markSnapshotUndoneInToasts,
  openChangeHistory,
  subscribeConflictModalPause,
  subscribeUndoToasts,
  updateUndoToast,
  type UndoToastItem,
} from "./undoToastStore";
import "./change-snapshots.css";

const CONFIRMED_DURATION_MS = 3_200;
const ERROR_DURATION_MS = 8_000;
const EXIT_TRANSITION_MS = 180;
const MIN_RESUME_MS = 800;

const EMPTY_TOAST_HOST_SNAPSHOT: ToastHostSnapshot = {
  toasts: [],
  hostOwner: null,
};

function noopSubscribe(): () => void {
  return () => {};
}

function getEmptyToastHostSnapshot(): ToastHostSnapshot {
  return EMPTY_TOAST_HOST_SNAPSHOT;
}

const LazyUndoConflictDialog = lazy(async () => {
  const { UndoConflictDialog } = await import("./ChangeHistoryDialog");
  return { default: UndoConflictDialog };
});

interface ConflictState {
  sessionId: number;
  toastId: string;
  snapshotId: string;
  summary: string;
  conflictPaths: string[];
  conflictReviewId?: string;
  notice: string | null;
}

function durationForToast(toast: UndoToastItem): number {
  if (toast.status === "undone" || toast.status === "already_undone") {
    return CONFIRMED_DURATION_MS;
  }
  if (toast.status === "error") {
    return ERROR_DURATION_MS;
  }
  return toast.durationMs;
}

function UndoToastCard({
  toast,
  externallyPaused,
  modalBlocked,
  undoLocked,
  conflictOriginRef,
  onUndo,
}: {
  toast: UndoToastItem;
  externallyPaused: boolean;
  modalBlocked: boolean;
  undoLocked: boolean;
  conflictOriginRef: DialogOriginRef;
  onUndo: (toast: UndoToastItem) => void;
}) {
  const [hovered, setHovered] = useState(false);
  const [focused, setFocused] = useState(false);
  const [leavingPhase, setLeavingPhase] = useState<string | null>(null);
  const phaseKey = `${toast.createdAt}:${toast.status}`;
  const phaseDuration = durationForToast(toast);
  const lastPhaseRef = useRef<string>(phaseKey);
  const remainingRef = useRef<number>(phaseDuration);
  const startedAtRef = useRef<number | null>(null);

  // Clear hover/focus latches only when a blocking modal hides the region
  // (display: none skips mouseleave/blur). Document visibility loss leaves the
  // card in layout, so active hover/focus pause must survive tab switching.
  if (modalBlocked) {
    if (hovered) setHovered(false);
    if (focused) setFocused(false);
  }
  const paused =
    externallyPaused || hovered || focused || toast.status === "undoing";
  if ((paused || leavingPhase !== phaseKey) && leavingPhase !== null) {
    setLeavingPhase(null);
  }
  const leaving = !paused && leavingPhase === phaseKey;

  useEffect(() => {
    if (lastPhaseRef.current !== phaseKey) {
      lastPhaseRef.current = phaseKey;
      remainingRef.current = phaseDuration;
      startedAtRef.current = null;
    }

    if (paused) {
      if (startedAtRef.current !== null) {
        const elapsed = Math.max(0, Date.now() - startedAtRef.current);
        remainingRef.current = Math.max(0, remainingRef.current - elapsed);
        startedAtRef.current = null;
      }
      // Reserve full MIN_RESUME_MS of interactive ("open") time before the
      // final EXIT_TRANSITION_MS pointer-disabled fade begins.
      remainingRef.current = Math.max(
        MIN_RESUME_MS + EXIT_TRANSITION_MS,
        remainingRef.current,
      );
      return;
    }

    const remaining = remainingRef.current;
    if (remaining <= 0) {
      dismissUndoToast(toast.id);
      return;
    }

    startedAtRef.current = Date.now();
    const exitDelay = Math.max(0, remaining - EXIT_TRANSITION_MS);
    const exitTimer = window.setTimeout(() => {
      setLeavingPhase(phaseKey);
    }, exitDelay);
    const removeTimer = window.setTimeout(() => {
      startedAtRef.current = null;
      remainingRef.current = 0;
      dismissUndoToast(toast.id);
    }, remaining);

    return () => {
      window.clearTimeout(exitTimer);
      window.clearTimeout(removeTimer);
      if (startedAtRef.current !== null) {
        const elapsed = Math.max(0, Date.now() - startedAtRef.current);
        remainingRef.current = Math.max(0, remainingRef.current - elapsed);
        startedAtRef.current = null;
      }
    };
  }, [paused, toast.id, phaseKey, phaseDuration]);

  const isUndoing = toast.status === "undoing";
  const isCompleted =
    toast.status === "undone" || toast.status === "already_undone";

  const title =
    toast.status === "undone"
      ? (toast.statusMessage ?? "已撤销并恢复原配置")
      : toast.status === "already_undone"
        ? (toast.statusMessage ?? "该变更已撤销")
        : toast.status === "error"
          ? (toast.statusMessage ??
            "无法安全撤销这次变更，请刷新后检查当前配置")
          : formatAppliedSummary(toast.summary);

  const subtitle =
    isCompleted || toast.status === "error" ? toast.summary : null;

  return (
    <div
      className={classNames("fy-undo-toast", `fy-undo-toast-${toast.status}`)}
      data-state={leaving ? "leaving" : "open"}
      data-testid="undo-toast"
      role="status"
      aria-live="polite"
      onMouseEnter={() => setHovered(true)}
      onMouseLeave={() => setHovered(false)}
      onFocus={() => setFocused(true)}
      onBlur={(event) => {
        if (!event.currentTarget.contains(event.relatedTarget as Node | null)) {
          setFocused(false);
        }
      }}
    >
      <div className="fy-undo-toast-head">
        <div className="fy-undo-toast-copy">
          <p className="fy-undo-toast-title">{title}</p>
          {subtitle ? (
            <p className="fy-undo-toast-subtitle">{subtitle}</p>
          ) : null}
        </div>
        <button
          type="button"
          className="fy-undo-toast-close"
          aria-label="关闭撤销提示"
          disabled={isUndoing}
          onClick={() => dismissUndoToast(toast.id)}
        >
          ×
        </button>
      </div>
      <div className="fy-undo-toast-footer">
        {toast.apps.length > 0 ? (
          <div className="fy-undo-toast-apps">
            {toast.apps.map((app) => (
              <span key={app} className="fy-undo-toast-chip">
                {formatSnapshotAppLabel(app)}
              </span>
            ))}
          </div>
        ) : null}
        <div className="fy-undo-toast-actions">
          {!isCompleted ? (
            <Button
              className="fy-control-button-primary fy-undo-toast-btn"
              disabled={isUndoing || undoLocked}
              dialogOriginRef={conflictOriginRef}
              onClick={() => onUndo(toast)}
            >
              {isUndoing
                ? "撤销中…"
                : toast.status === "error"
                  ? "重试撤销"
                  : "撤销"}
            </Button>
          ) : null}
          <Button
            className="fy-undo-toast-btn"
            disabled={isUndoing}
            onClick={(event) => openChangeHistory(event.currentTarget)}
          >
            历史
          </Button>
        </div>
      </div>
    </div>
  );
}

export function UndoToastRegion() {
  const features = useOptionalFeatures();
  const toastHostStore = useOptionalToastHostStore();
  const queryClient = useQueryClient();
  const toasts = useSyncExternalStore(
    subscribeUndoToasts,
    getUndoToastsSnapshot,
    getUndoToastsSnapshot,
  );
  const globalConflictModalOpen = useSyncExternalStore(
    subscribeConflictModalPause,
    getConflictModalPauseSnapshot,
    getConflictModalPauseSnapshot,
  );
  const blockingModalOpen = useSyncExternalStore(
    subscribeBlockingModalOpen,
    getBlockingModalOpenSnapshot,
    getBlockingModalOpenSnapshot,
  );
  const [hostOwner] = useState(() => Symbol("undo-toast-stack"));
  useLayoutEffect(() => {
    if (!toastHostStore) return;
    return toastHostStore.claimHost(hostOwner);
  }, [toastHostStore, hostOwner]);
  const toastHostSnapshot = useSyncExternalStore(
    toastHostStore ? toastHostStore.subscribe : noopSubscribe,
    toastHostStore ? toastHostStore.getSnapshot : getEmptyToastHostSnapshot,
    toastHostStore ? toastHostStore.getSnapshot : getEmptyToastHostSnapshot,
  );
  const ownsToastViewport =
    toastHostStore !== null && toastHostSnapshot.hostOwner === hostOwner;
  const [documentHidden, setDocumentHidden] = useState(
    () => typeof document !== "undefined" && document.hidden,
  );
  const [conflict, setConflict] = useState<ConflictState | null>(null);
  const [activeUndoSnapshotId, setActiveUndoSnapshotId] = useState<
    string | null
  >(null);
  const [forcePending, setForcePending] = useState(false);
  const [conflictError, setConflictError] = useState<string | null>(null);
  const activeUndoRef = useRef<string | null>(null);
  const conflictOriginRef = useRef<HTMLElement | null>(null);
  const conflictOpenRef = useRef(false);
  const conflictSessionRef = useRef(0);

  useEffect(() => {
    conflictOpenRef.current = conflict !== null;
  }, [conflict]);

  useEffect(() => {
    if (typeof document === "undefined") return;
    const handleVisibility = () => {
      setDocumentHidden(document.hidden);
    };
    document.addEventListener("visibilitychange", handleVisibility);
    return () => {
      document.removeEventListener("visibilitychange", handleVisibility);
    };
  }, []);

  const handleUndo = useCallback(
    async (toast: UndoToastItem) => {
      if (
        !features ||
        activeUndoRef.current !== null ||
        conflictOpenRef.current
      ) {
        return;
      }
      activeUndoRef.current = toast.snapshotId;
      setActiveUndoSnapshotId(toast.snapshotId);
      updateUndoToast(toast.id, {
        status: "undoing",
        statusMessage: undefined,
      });
      try {
        const result = await features.ports.changeSnapshots.undo(
          toast.snapshotId,
          false,
        );
        if (result.status === "undone" || result.status === "already_undone") {
          markSnapshotUndoneInToasts(toast.snapshotId, result.status);
          await invalidateAfterSnapshotUndo(queryClient, result.snapshot);
          return;
        }
        updateUndoToast(toast.id, { status: "ready" });
        setConflictError(null);
        const sessionId = ++conflictSessionRef.current;
        conflictOpenRef.current = true;
        setConflict({
          sessionId,
          toastId: toast.id,
          snapshotId: toast.snapshotId,
          summary: result.snapshot.summary || toast.summary,
          conflictPaths: result.conflictPaths,
          conflictReviewId: result.conflictReviewId,
          notice: null,
        });
      } catch (error) {
        updateUndoToast(toast.id, {
          status: "error",
          statusMessage: formatUndoErrorMessage(error),
        });
      } finally {
        if (activeUndoRef.current === toast.snapshotId) {
          activeUndoRef.current = null;
          setActiveUndoSnapshotId(null);
        }
      }
    },
    [features, queryClient],
  );

  const handleConfirmForce = useCallback(async () => {
    if (!features || !conflict || forcePending) return;
    const currentConflict = conflict;
    setForcePending(true);
    setConflictError(null);
    try {
      const result = await confirmUndoConflict(
        features.ports.changeSnapshots,
        currentConflict.snapshotId,
        currentConflict,
      );
      if (conflictSessionRef.current !== currentConflict.sessionId) return;
      if (result.status === "undone" || result.status === "already_undone") {
        markSnapshotUndoneInToasts(currentConflict.snapshotId, result.status);
        conflictOpenRef.current = false;
        setConflict(null);
        await invalidateAfterSnapshotUndo(queryClient, result.snapshot);
        return;
      }
      setConflict({
        ...currentConflict,
        summary: result.snapshot.summary || currentConflict.summary,
        conflictPaths: result.conflictPaths,
        conflictReviewId: result.conflictReviewId,
        notice:
          "确认期间检测到新的外部修改，请核对更新后的文件列表后再决定是否恢复。",
      });
    } catch (error) {
      if (conflictSessionRef.current === currentConflict.sessionId) {
        setConflictError(formatUndoErrorMessage(error));
      }
    } finally {
      setForcePending(false);
    }
  }, [conflict, features, forcePending, queryClient]);

  const modalBlocked =
    blockingModalOpen || globalConflictModalOpen || conflict !== null;
  const externallyPaused = documentHidden || modalBlocked;
  const undoLocked = activeUndoSnapshotId !== null || conflict !== null;

  return (
    <>
      <div className="fy-toast-stack" data-testid="toast-stack">
        <div
          className="fy-undo-toast-region"
          aria-label="可撤销操作提示"
          data-testid="undo-toast-region"
          data-modal-blocked={modalBlocked ? "true" : undefined}
          aria-hidden={modalBlocked || undefined}
        >
          {toasts.map((toast) => (
            <UndoToastCard
              key={toast.id}
              toast={toast}
              externallyPaused={externallyPaused}
              modalBlocked={modalBlocked}
              undoLocked={undoLocked}
              conflictOriginRef={conflictOriginRef}
              onUndo={(item) => {
                void handleUndo(item);
              }}
            />
          ))}
        </div>
        {ownsToastViewport ? (
          <ToastViewport messages={toastHostSnapshot.toasts} />
        ) : null}
      </div>
      {conflict !== null ? (
        <Suspense fallback={null}>
          <LazyUndoConflictDialog
            open
            originRef={conflictOriginRef}
            summary={conflict.summary}
            conflictPaths={conflict.conflictPaths}
            conflictNotice={conflict.notice}
            pending={forcePending}
            errorMessage={conflictError}
            onCancel={() => {
              if (forcePending) return;
              conflictSessionRef.current += 1;
              conflictOpenRef.current = false;
              setConflictError(null);
              setConflict(null);
            }}
            onConfirmForce={() => {
              void handleConfirmForce();
            }}
          />
        </Suspense>
      ) : null}
    </>
  );
}
