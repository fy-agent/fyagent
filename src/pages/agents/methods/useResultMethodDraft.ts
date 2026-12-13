import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type RefObject,
} from "react";

import {
  isNonNilLowercaseUuid,
  parseWorkbenchMethodDraftContent,
  type MethodContent,
  type WorkbenchMethodsPort,
} from "../../../shared/features/workbench-methods";
import type { MethodEditorDraft } from "./draft";
import {
  RESULT_DRAFT_LOADING_LABEL,
  RESULT_DRAFT_TIMEOUT_NOTICE,
  createResultDraftPair,
  formatResultDraftError,
  resolveEligibleResultDraftId,
} from "./resultDraft";

const DEFAULT_TIMEOUT_MS = 60_000;

export interface ResultDraftNotice {
  readonly tone: "info" | "warning" | "error";
  readonly text: string;
}

export interface UseResultMethodDraftOptions {
  readonly scope: string;
  readonly port: WorkbenchMethodsPort;
  readonly visible: boolean;
  readonly draftSourceRequestId?: string | null;
  readonly isEditing: boolean;
  readonly canStart: boolean;
  readonly canReturnFocus: boolean;
  readonly triggerRef: RefObject<HTMLButtonElement>;
  readonly fallbackFocusRef: RefObject<HTMLButtonElement>;
  readonly isBlockedNow: () => boolean;
  readonly hasUnsavedDraft: () => boolean;
  readonly onDraftReady: (
    draft: MethodEditorDraft,
    baseline: MethodEditorDraft,
  ) => void;
  readonly onNotice: (notice: ResultDraftNotice | null) => void;
  readonly timeoutMs?: number;
}

export interface UseResultMethodDraftReturn {
  readonly eligibleRequestId: string | null;
  readonly pending: boolean;
  readonly busyLabel: string;
  readonly isPending: () => boolean;
  readonly startDraftFromResult: () => void;
  readonly scheduleReturnFocus: () => void;
}

export function useResultMethodDraft({
  scope,
  port,
  visible,
  draftSourceRequestId,
  isEditing,
  canStart,
  canReturnFocus,
  triggerRef,
  fallbackFocusRef,
  isBlockedNow,
  hasUnsavedDraft,
  onDraftReady,
  onNotice,
  timeoutMs = DEFAULT_TIMEOUT_MS,
}: UseResultMethodDraftOptions): UseResultMethodDraftReturn {
  const eligibleRequestId = resolveEligibleResultDraftId(
    draftSourceRequestId,
    port,
  );
  const [trackedKey, setTrackedKey] = useState({
    scope,
    port,
    requestId: eligibleRequestId,
  });
  const [pending, setPending] = useState(false);

  const mountedRef = useRef(true);
  const epochRef = useRef(0);
  const inFlightTokenRef = useRef<symbol | null>(null);
  const timerRef = useRef<number | null>(null);
  const returnFocusPendingRef = useRef(false);
  const latestContextRef = useRef({
    scope,
    port,
    requestId: eligibleRequestId,
    visible,
  });
  const callbacksRef = useRef({
    isBlockedNow,
    hasUnsavedDraft,
    onDraftReady,
    onNotice,
  });

  if (
    trackedKey.scope !== scope ||
    trackedKey.port !== port ||
    trackedKey.requestId !== eligibleRequestId
  ) {
    setTrackedKey({ scope, port, requestId: eligibleRequestId });
    if (pending) {
      setPending(false);
    }
  } else if (!visible && pending) {
    setPending(false);
  }

  useLayoutEffect(() => {
    latestContextRef.current = {
      scope,
      port,
      requestId: eligibleRequestId,
      visible,
    };
  }, [scope, port, eligibleRequestId, visible]);

  useLayoutEffect(() => {
    callbacksRef.current = {
      isBlockedNow,
      hasUnsavedDraft,
      onDraftReady,
      onNotice,
    };
  }, [hasUnsavedDraft, isBlockedNow, onDraftReady, onNotice]);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      epochRef.current += 1;
      inFlightTokenRef.current = null;
      returnFocusPendingRef.current = false;
      if (timerRef.current !== null) {
        window.clearTimeout(timerRef.current);
        timerRef.current = null;
      }
    };
  }, []);

  // Invalidate any in-flight preview when scope, port, draft source, or visibility changes.
  useEffect(() => {
    epochRef.current += 1;
    inFlightTokenRef.current = null;
    if (timerRef.current !== null) {
      window.clearTimeout(timerRef.current);
      timerRef.current = null;
    }
    return () => {
      epochRef.current += 1;
      inFlightTokenRef.current = null;
      if (timerRef.current !== null) {
        window.clearTimeout(timerRef.current);
        timerRef.current = null;
      }
    };
  }, [scope, port, eligibleRequestId, visible]);

  useEffect(() => {
    returnFocusPendingRef.current = false;
  }, [scope, port]);

  // Restore focus to the trigger (or fallback create button) after cancelling a result draft.
  useEffect(() => {
    if (!returnFocusPendingRef.current) return;
    if (!visible || isEditing || !canReturnFocus) return;
    returnFocusPendingRef.current = false;
    const primary = triggerRef.current;
    const target =
      primary && primary.isConnected && !primary.disabled
        ? primary
        : fallbackFocusRef.current;
    if (target && target.isConnected && !target.disabled) {
      target.focus({ preventScroll: true });
      target.scrollIntoView?.({ block: "nearest" });
    }
  }, [
    visible,
    isEditing,
    canReturnFocus,
    eligibleRequestId,
    triggerRef,
    fallbackFocusRef,
  ]);

  const isPending = useCallback(() => inFlightTokenRef.current !== null, []);

  const scheduleReturnFocus = useCallback(() => {
    returnFocusPendingRef.current = true;
  }, []);

  const startDraftFromResult = useCallback(() => {
    const draftFn = port.draftFromResult;
    if (
      !canStart ||
      !visible ||
      !isNonNilLowercaseUuid(scope) ||
      !eligibleRequestId ||
      typeof draftFn !== "function" ||
      inFlightTokenRef.current !== null ||
      callbacksRef.current.isBlockedNow() ||
      callbacksRef.current.hasUnsavedDraft()
    ) {
      return;
    }

    returnFocusPendingRef.current = false;
    const token = Symbol();
    const startEpoch = epochRef.current;
    const startScope = scope;
    const startPort = port;
    const startRequestId = eligibleRequestId;
    inFlightTokenRef.current = token;
    setPending(true);

    const isCurrent = () =>
      mountedRef.current &&
      inFlightTokenRef.current === token &&
      epochRef.current === startEpoch &&
      latestContextRef.current.visible &&
      latestContextRef.current.scope === startScope &&
      latestContextRef.current.port === startPort &&
      latestContextRef.current.requestId === startRequestId &&
      !callbacksRef.current.hasUnsavedDraft();

    const timer = window.setTimeout(() => {
      if (!isCurrent()) return;
      epochRef.current += 1;
      inFlightTokenRef.current = null;
      timerRef.current = null;
      setPending(false);
      callbacksRef.current.onNotice({
        tone: "warning",
        text: RESULT_DRAFT_TIMEOUT_NOTICE,
      });
    }, timeoutMs);
    timerRef.current = timer;

    let requestPromise: Promise<MethodContent>;
    try {
      requestPromise = Promise.resolve(draftFn(startScope, startRequestId));
    } catch (syncError: unknown) {
      requestPromise = Promise.reject(syncError);
    }

    const finishCurrent = () => {
      window.clearTimeout(timer);
      if (timerRef.current === timer) {
        timerRef.current = null;
      }
      if (inFlightTokenRef.current === token) {
        inFlightTokenRef.current = null;
      }
      if (mountedRef.current) {
        setPending(false);
      }
    };

    void requestPromise
      .then((rawContent) => {
        if (!isCurrent()) return;
        finishCurrent();
        const parsed = parseWorkbenchMethodDraftContent(rawContent);
        if (!parsed.ok) {
          callbacksRef.current.onNotice({
            tone: "error",
            text: formatResultDraftError(parsed.error),
          });
          return;
        }
        const { draft, baseline } = createResultDraftPair(
          parsed.value,
          crypto.randomUUID(),
        );
        callbacksRef.current.onDraftReady(draft, baseline);
      })
      .catch((error: unknown) => {
        if (!isCurrent()) return;
        finishCurrent();
        callbacksRef.current.onNotice({
          tone: "error",
          text: formatResultDraftError(error),
        });
      })
      .finally(() => {
        window.clearTimeout(timer);
        if (timerRef.current === timer) {
          timerRef.current = null;
        }
        if (
          mountedRef.current &&
          inFlightTokenRef.current === token &&
          epochRef.current === startEpoch
        ) {
          inFlightTokenRef.current = null;
          setPending(false);
        }
      });
  }, [canStart, eligibleRequestId, port, scope, timeoutMs, visible]);

  return {
    eligibleRequestId,
    pending,
    busyLabel: pending ? RESULT_DRAFT_LOADING_LABEL : "",
    isPending,
    startDraftFromResult,
    scheduleReturnFocus,
  };
}
