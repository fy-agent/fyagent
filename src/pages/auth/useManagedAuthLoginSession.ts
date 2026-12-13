import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import type {
  ManagedAuthLoginMethod,
  ManagedAuthLoginSessionSnapshot,
  ManagedAuthOverview,
  ManagedAuthPort,
  StartManagedAuthLoginRequest,
} from "../../shared/features/managed-auth";
import {
  managedAuthCommandErrorCopy,
  managedAuthReasonCopy,
} from "./presentation";

const POLL_INTERVAL_MS = 1_000;

export interface StartLoginOptions {
  draftGeneration?: number;
}

function requestFromSnapshot(
  snapshot: ManagedAuthLoginSessionSnapshot,
): StartManagedAuthLoginRequest {
  return {
    provider: snapshot.provider,
    purpose: snapshot.purpose,
    consumer: snapshot.purpose === "save_only" ? null : snapshot.consumer,
    method: snapshot.method,
    accountId:
      snapshot.purpose === "reauthenticate" ? snapshot.accountId : null,
  };
}

function sameLoginRequest(
  left: StartManagedAuthLoginRequest,
  right: StartManagedAuthLoginRequest,
) {
  return (
    left.provider === right.provider &&
    left.purpose === right.purpose &&
    left.consumer === right.consumer &&
    left.method === right.method &&
    left.accountId === right.accountId
  );
}

function matchesPendingStart(
  session: ManagedAuthLoginSessionSnapshot,
  request: StartManagedAuthLoginRequest,
  overview: ManagedAuthOverview,
) {
  if (!sameLoginRequest(requestFromSnapshot(session), request)) return false;
  if (
    session.accountId !== null &&
    !overview.accounts.some(
      (account) =>
        account.accountId === session.accountId &&
        account.provider === request.provider,
    )
  ) {
    return false;
  }
  if (session.connectionId === null) return true;
  return overview.connections.some(
    (slot) =>
      slot.connectionId === session.connectionId &&
      slot.consumer === request.consumer &&
      slot.provider === request.provider &&
      (request.accountId === null || slot.accountId === request.accountId),
  );
}

function sameSessionSnapshot(
  left: ManagedAuthLoginSessionSnapshot | null,
  right: ManagedAuthLoginSessionSnapshot,
): boolean {
  return (
    left !== null &&
    left.sessionId === right.sessionId &&
    left.stage === right.stage &&
    left.method === right.method &&
    left.userCode === right.userCode &&
    left.verificationUri === right.verificationUri &&
    left.terminal === right.terminal &&
    left.reasonCode === right.reasonCode &&
    left.accountId === right.accountId
  );
}

export function useManagedAuthLoginSession({
  port,
  active,
  onTerminal,
}: {
  port: ManagedAuthPort;
  active: boolean;
  onTerminal?: (snapshot: ManagedAuthLoginSessionSnapshot) => void;
}) {
  const [snapshot, setSnapshot] =
    useState<ManagedAuthLoginSessionSnapshot | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const [needsStartCheck, setNeedsStartCheck] = useState(false);
  const [pollGeneration, setPollGeneration] = useState(0);
  const snapshotRef = useRef<ManagedAuthLoginSessionSnapshot | null>(null);
  const terminalHandled = useRef<string | null>(null);
  const terminalSessionIds = useRef<Set<string>>(new Set());
  const lastRequest = useRef<StartManagedAuthLoginRequest | null>(null);
  // A lost start reply may still have created a native session. Unlike the
  // editable draft, this request survives closing the dialog until checked.
  const uncheckedStart = useRef<StartManagedAuthLoginRequest | null>(null);
  const operationSeqRef = useRef(0);
  const readSeqRef = useRef(0);
  const inFlightReadRef = useRef<{
    sessionId: string;
    opSeq: number;
    readSeq: number;
    promise: Promise<ManagedAuthLoginSessionSnapshot | null>;
  } | null>(null);
  const pendingOpsRef = useRef(0);
  const draftGenerationRef = useRef(0);

  const acceptSnapshot = useCallback(
    (
      next: ManagedAuthLoginSessionSnapshot,
      opSeq?: number,
      options?: { preserveError?: boolean },
    ) => {
      if (!next.terminal && terminalSessionIds.current.has(next.sessionId)) {
        return false;
      }
      if (
        opSeq !== undefined &&
        opSeq !== operationSeqRef.current &&
        !next.terminal
      ) {
        return false;
      }
      if (
        snapshotRef.current?.terminal &&
        snapshotRef.current.sessionId === next.sessionId &&
        !next.terminal
      ) {
        return false;
      }
      const changed = !sameSessionSnapshot(snapshotRef.current, next);
      if (next.terminal) {
        terminalSessionIds.current.add(next.sessionId);
      }
      snapshotRef.current = next;
      lastRequest.current = requestFromSnapshot(next);
      setSnapshot(next);
      if (!options?.preserveError || changed || next.terminal) {
        setError(null);
      }
      if (!next.terminal) return true;
      const key = `${next.sessionId}:${next.stage}`;
      if (terminalHandled.current === key) return true;
      terminalHandled.current = key;
      onTerminal?.(next);
      return true;
    },
    [onTerminal],
  );

  const fetchSessionOnce = useCallback(
    async (
      targetId: string,
      options?: { preserveError?: boolean; suppressError?: boolean },
    ): Promise<ManagedAuthLoginSessionSnapshot | null> => {
      if (
        terminalSessionIds.current.has(targetId) ||
        (snapshotRef.current?.sessionId === targetId &&
          snapshotRef.current.terminal)
      ) {
        return snapshotRef.current;
      }
      const opSeq = operationSeqRef.current;
      const existingRead = inFlightReadRef.current;
      if (
        existingRead &&
        existingRead.sessionId === targetId &&
        existingRead.opSeq === opSeq
      ) {
        return existingRead.promise;
      }
      const readSeq = ++readSeqRef.current;
      const promise = (async () => {
        try {
          const next = await port.getLoginSession(targetId);
          if (
            opSeq !== operationSeqRef.current ||
            readSeq !== readSeqRef.current
          ) {
            return snapshotRef.current;
          }
          acceptSnapshot(next, opSeq, {
            preserveError: options?.preserveError,
          });
          return next;
        } catch (cause) {
          if (
            !options?.suppressError &&
            opSeq === operationSeqRef.current &&
            readSeq === readSeqRef.current
          ) {
            setError(managedAuthCommandErrorCopy(cause));
          }
          return null;
        } finally {
          if (inFlightReadRef.current?.readSeq === readSeq) {
            inFlightReadRef.current = null;
          }
        }
      })();
      inFlightReadRef.current = {
        sessionId: targetId,
        opSeq,
        readSeq,
        promise,
      };
      return promise;
    },
    [acceptSnapshot, port],
  );

  useEffect(() => {
    if (!active || snapshot === null || snapshot.terminal) return;
    let disposed = false;
    let timer: number | null = null;
    const polledSessionId = snapshot.sessionId;
    const pollSeq = operationSeqRef.current;

    const poll = async () => {
      if (disposed || pollSeq !== operationSeqRef.current) return;
      await fetchSessionOnce(polledSessionId);
      if (
        !disposed &&
        pollSeq === operationSeqRef.current &&
        !terminalSessionIds.current.has(polledSessionId) &&
        snapshotRef.current?.sessionId === polledSessionId &&
        !snapshotRef.current.terminal
      ) {
        timer = window.setTimeout(poll, POLL_INTERVAL_MS);
      }
    };

    timer = window.setTimeout(poll, POLL_INTERVAL_MS);
    return () => {
      disposed = true;
      if (timer !== null) window.clearTimeout(timer);
    };
  }, [active, fetchSessionOnce, pollGeneration, snapshot]);

  const refreshSession = useCallback(
    async (
      sessionId?: string,
    ): Promise<ManagedAuthLoginSessionSnapshot | null> => {
      const targetId = sessionId ?? snapshotRef.current?.sessionId ?? null;
      if (!targetId) return null;
      return fetchSessionOnce(targetId);
    },
    [fetchSessionOnce],
  );

  // An empty read can authorize another start, but only while the dialog
  // and its owning page are still current.
  useEffect(() => {
    return () => {
      if (uncheckedStart.current) operationSeqRef.current += 1;
    };
  }, [active, port]);

  const runStart = useCallback(
    async (
      request: StartManagedAuthLoginRequest | null,
      options?: StartLoginOptions,
    ) => {
      if (pendingOpsRef.current > 0) return null;
      const pending = uncheckedStart.current;
      if (!request && !pending) return null;
      const existing = snapshotRef.current;
      if (existing && !existing.terminal) {
        return refreshSession(existing.sessionId);
      }
      if (options?.draftGeneration !== undefined) {
        draftGenerationRef.current = Math.max(
          draftGenerationRef.current,
          options.draftGeneration,
        );
      }
      const capturedDraftGen = options?.draftGeneration;
      const opSeq = ++operationSeqRef.current;
      const isCurrent = () =>
        opSeq === operationSeqRef.current &&
        (capturedDraftGen === undefined ||
          capturedDraftGen === draftGenerationRef.current);
      pendingOpsRef.current += 1;
      setSubmitting(true);
      setError(null);
      if (request) lastRequest.current = request;
      terminalHandled.current = null;
      try {
        if (pending) {
          const overview = await port.getOverview();
          if (!isCurrent()) return null;
          const sessions = overview.activeSessions.filter(
            (session) => !session.terminal,
          );
          if (sessions.length > 0) {
            const matches = sessions.filter((session) =>
              matchesPendingStart(session, pending, overview),
            );
            if (
              matches.length !== 1 ||
              (request && !sameLoginRequest(request, pending)) ||
              !acceptSnapshot(matches[0], opSeq)
            ) {
              setError(managedAuthReasonCopy("operation_conflict"));
              return null;
            }
            uncheckedStart.current = null;
            return matches[0];
          }
          uncheckedStart.current = null;
        }
        // Opening the dialog only reconciles the old request. A fresh login
        // still needs a user action, even after an authoritative empty read.
        if (!request) return null;
        const next = await port.startLogin(request);
        if (next.terminal && !isCurrent()) return null;
        // If backend created a real active session, adopt it even if dialog collapsed
        // so reopening recovers the same sessionId rather than starting a duplicate.
        acceptSnapshot(next, next.terminal ? opSeq : undefined);
        return next;
      } catch (cause) {
        // A failed read must retain the original request even if the user
        // has already selected a different provider in the new draft.
        uncheckedStart.current ??= request;
        if (isCurrent()) {
          setError(managedAuthCommandErrorCopy(cause));
        }
        return null;
      } finally {
        setNeedsStartCheck(uncheckedStart.current !== null);
        pendingOpsRef.current = Math.max(0, pendingOpsRef.current - 1);
        if (pendingOpsRef.current === 0) {
          setSubmitting(false);
        }
      }
    },
    [acceptSnapshot, port, refreshSession],
  );

  const start = useCallback(
    (request: StartManagedAuthLoginRequest, options?: StartLoginOptions) =>
      runStart(request, options),
    [runStart],
  );
  const recoverPendingStart = useCallback(() => runStart(null), [runStart]);

  const resume = useCallback(
    (next: ManagedAuthLoginSessionSnapshot) => {
      if (!next.terminal && terminalSessionIds.current.has(next.sessionId)) {
        return;
      }
      const current = snapshotRef.current;
      // Never let a stale cached overview snapshot overwrite an already-tracked
      // live session; active sessions advance via polling or targeted refreshSession.
      if (
        current !== null &&
        !current.terminal &&
        current.sessionId === next.sessionId
      ) {
        return;
      }
      if (sameSessionSnapshot(current, next)) {
        return;
      }
      const opSeq = ++operationSeqRef.current;
      acceptSnapshot(next, opSeq);
    },
    [acceptSnapshot],
  );

  const invokeSessionAction = useCallback(
    async (
      sessionId: string,
      action: () => Promise<ManagedAuthLoginSessionSnapshot>,
    ): Promise<ManagedAuthLoginSessionSnapshot | null> => {
      const opSeq = ++operationSeqRef.current;
      pendingOpsRef.current += 1;
      setSubmitting(true);
      setError(null);
      try {
        const next = await action();
        if (opSeq !== operationSeqRef.current) {
          return null;
        }
        // A visibility read issued while the action was in flight still
        // describes the previous login method.
        ++readSeqRef.current;
        inFlightReadRef.current = null;
        acceptSnapshot(next, opSeq);
        return next;
      } catch (cause) {
        if (opSeq === operationSeqRef.current) {
          setError(managedAuthCommandErrorCopy(cause));
          // Targeted reread + poll restart so a rejected action IPC never
          // strands background polling on an outdated stage.
          const reread = await fetchSessionOnce(sessionId, {
            preserveError: true,
            suppressError: true,
          });
          if (
            opSeq === operationSeqRef.current &&
            !terminalSessionIds.current.has(sessionId) &&
            (!reread || !reread.terminal)
          ) {
            setPollGeneration((current) => current + 1);
          }
        }
        return null;
      } finally {
        pendingOpsRef.current = Math.max(0, pendingOpsRef.current - 1);
        if (pendingOpsRef.current === 0) {
          setSubmitting(false);
        }
      }
    },
    [acceptSnapshot, fetchSessionOnce],
  );

  const cancel = useCallback(async () => {
    const current = snapshotRef.current;
    if (!current?.canCancel || current.terminal) return null;
    return invokeSessionAction(current.sessionId, () =>
      port.cancelLogin(current.sessionId),
    );
  }, [invokeSessionAction, port]);

  const reopen = useCallback(async () => {
    const current = snapshotRef.current;
    if (!current || current.terminal) return null;
    return invokeSessionAction(current.sessionId, () =>
      port.reopenLogin(current.sessionId),
    );
  }, [invokeSessionAction, port]);

  const confirm = useCallback(
    async (confirmationId: string) => {
      const current = snapshotRef.current;
      if (
        !current?.review?.matchesExpected ||
        current.stage !== "awaiting_confirmation" ||
        current.review.confirmationId !== confirmationId ||
        pendingOpsRef.current > 0
      )
        return null;
      return invokeSessionAction(current.sessionId, () =>
        port.confirmLogin(current.sessionId, confirmationId),
      );
    },
    [invokeSessionAction, port],
  );

  const switchMethod = useCallback(
    async (method: ManagedAuthLoginMethod) => {
      const current = snapshotRef.current;
      if (!current || current.terminal) return null;
      return invokeSessionAction(current.sessionId, () =>
        port.switchLoginMethod(current.sessionId, method),
      );
    },
    [invokeSessionAction, port],
  );

  const retry = useCallback(async () => {
    const current = snapshotRef.current;
    const request = current
      ? requestFromSnapshot(current)
      : lastRequest.current;
    if (!request) return null;
    return start(request);
  }, [start]);

  const invalidateDraft = useCallback((nextGeneration?: number) => {
    if (nextGeneration !== undefined) {
      draftGenerationRef.current = Math.max(
        draftGenerationRef.current,
        nextGeneration,
      );
    } else {
      draftGenerationRef.current += 1;
    }
    if (!snapshotRef.current) {
      operationSeqRef.current += 1;
      lastRequest.current = null;
      setError(null);
    }
  }, []);

  const reset = useCallback((nextGeneration?: number) => {
    const current = snapshotRef.current;
    if (current && !current.terminal) return;
    operationSeqRef.current += 1;
    inFlightReadRef.current = null;
    if (nextGeneration !== undefined) {
      draftGenerationRef.current = Math.max(
        draftGenerationRef.current,
        nextGeneration,
      );
    } else {
      draftGenerationRef.current += 1;
    }
    snapshotRef.current = null;
    lastRequest.current = null;
    setSnapshot(null);
    setError(null);
    terminalHandled.current = null;
  }, []);

  return useMemo(
    () => ({
      snapshot,
      error,
      submitting,
      busy: submitting || (snapshot !== null && !snapshot.terminal),
      needsStartCheck,
      recoverPendingStart,
      start,
      resume,
      refreshSession,
      cancel,
      reopen,
      confirm,
      switchMethod,
      retry,
      invalidateDraft,
      reset,
    }),
    [
      cancel,
      error,
      invalidateDraft,
      needsStartCheck,
      recoverPendingStart,
      refreshSession,
      reopen,
      reset,
      resume,
      retry,
      snapshot,
      start,
      submitting,
      confirm,
      switchMethod,
    ],
  );
}

export type ManagedAuthLoginController = ReturnType<
  typeof useManagedAuthLoginSession
>;
