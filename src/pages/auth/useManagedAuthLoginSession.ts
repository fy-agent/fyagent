import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import type {
  ManagedAuthLoginMethod,
  ManagedAuthLoginSessionSnapshot,
  ManagedAuthPort,
  StartManagedAuthLoginRequest,
} from "../../shared/features/managed-auth";
import { managedAuthCommandErrorCopy } from "./presentation";

const POLL_INTERVAL_MS = 1_000;

export interface StartLoginOptions {
  draftGeneration?: number;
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
  const snapshotRef = useRef<ManagedAuthLoginSessionSnapshot | null>(null);
  const terminalHandled = useRef<string | null>(null);
  const terminalSessionIds = useRef<Set<string>>(new Set());
  const lastRequest = useRef<StartManagedAuthLoginRequest | null>(null);
  const operationSeqRef = useRef(0);
  const readSeqRef = useRef(0);
  const pendingOpsRef = useRef(0);
  const draftGenerationRef = useRef(0);

  const acceptSnapshot = useCallback(
    (next: ManagedAuthLoginSessionSnapshot, opSeq?: number) => {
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
      if (next.terminal) {
        terminalSessionIds.current.add(next.sessionId);
      }
      snapshotRef.current = next;
      setSnapshot(next);
      setError(null);
      if (!next.terminal) return true;
      const key = `${next.sessionId}:${next.stage}`;
      if (terminalHandled.current === key) return true;
      terminalHandled.current = key;
      onTerminal?.(next);
      return true;
    },
    [onTerminal],
  );

  useEffect(() => {
    if (!active || snapshot === null || snapshot.terminal) return;
    let disposed = false;
    let timer: number | null = null;
    const polledSessionId = snapshot.sessionId;
    const pollSeq = operationSeqRef.current;

    const poll = async () => {
      const readSeq = ++readSeqRef.current;
      try {
        const next = await port.getLoginSession(polledSessionId);
        if (
          !disposed &&
          pollSeq === operationSeqRef.current &&
          readSeq === readSeqRef.current &&
          !terminalSessionIds.current.has(polledSessionId)
        ) {
          acceptSnapshot(next, pollSeq);
        }
      } catch (cause) {
        if (
          !disposed &&
          pollSeq === operationSeqRef.current &&
          readSeq === readSeqRef.current
        ) {
          setError(managedAuthCommandErrorCopy(cause));
        }
      } finally {
        if (
          !disposed &&
          pollSeq === operationSeqRef.current &&
          !terminalSessionIds.current.has(polledSessionId)
        ) {
          timer = window.setTimeout(poll, POLL_INTERVAL_MS);
        }
      }
    };

    timer = window.setTimeout(poll, POLL_INTERVAL_MS);
    return () => {
      disposed = true;
      if (timer !== null) window.clearTimeout(timer);
    };
  }, [acceptSnapshot, active, port, snapshot]);

  const refreshSession = useCallback(
    async (
      sessionId?: string,
    ): Promise<ManagedAuthLoginSessionSnapshot | null> => {
      const targetId = sessionId ?? snapshotRef.current?.sessionId ?? null;
      if (!targetId) return null;
      if (
        terminalSessionIds.current.has(targetId) ||
        (snapshotRef.current?.sessionId === targetId &&
          snapshotRef.current.terminal)
      ) {
        return snapshotRef.current;
      }
      const opSeq = operationSeqRef.current;
      const readSeq = ++readSeqRef.current;
      try {
        const next = await port.getLoginSession(targetId);
        if (
          opSeq !== operationSeqRef.current ||
          readSeq !== readSeqRef.current
        ) {
          return snapshotRef.current;
        }
        acceptSnapshot(next, opSeq);
        return next;
      } catch (cause) {
        if (
          opSeq === operationSeqRef.current &&
          readSeq === readSeqRef.current
        ) {
          setError(managedAuthCommandErrorCopy(cause));
        }
        return null;
      }
    },
    [acceptSnapshot, port],
  );

  const start = useCallback(
    async (
      request: StartManagedAuthLoginRequest,
      options?: StartLoginOptions,
    ) => {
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
      pendingOpsRef.current += 1;
      setSubmitting(true);
      setError(null);
      lastRequest.current = request;
      terminalHandled.current = null;
      try {
        const next = await port.startLogin(request);
        if (
          capturedDraftGen !== undefined &&
          capturedDraftGen !== draftGenerationRef.current &&
          next.terminal
        ) {
          return null;
        }
        if (opSeq !== operationSeqRef.current && next.terminal) {
          return null;
        }
        // If backend created a real active session, adopt it even if dialog collapsed
        // so reopening recovers the same sessionId rather than starting a duplicate.
        acceptSnapshot(next, next.terminal ? opSeq : undefined);
        return next;
      } catch (cause) {
        const staleDraft =
          capturedDraftGen !== undefined &&
          capturedDraftGen !== draftGenerationRef.current;
        if (opSeq === operationSeqRef.current && !staleDraft) {
          setError(managedAuthCommandErrorCopy(cause));
        }
        return null;
      } finally {
        pendingOpsRef.current = Math.max(0, pendingOpsRef.current - 1);
        if (pendingOpsRef.current === 0) {
          setSubmitting(false);
        }
      }
    },
    [acceptSnapshot, port, refreshSession],
  );

  const resume = useCallback(
    (next: ManagedAuthLoginSessionSnapshot) => {
      if (!next.terminal && terminalSessionIds.current.has(next.sessionId)) {
        return;
      }
      const current = snapshotRef.current;
      if (
        current?.sessionId === next.sessionId &&
        current.stage === next.stage &&
        current.method === next.method &&
        current.userCode === next.userCode
      ) {
        return;
      }
      const opSeq = ++operationSeqRef.current;
      acceptSnapshot(next, opSeq);
    },
    [acceptSnapshot],
  );

  const invokeSessionAction = useCallback(
    async (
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
        acceptSnapshot(next, opSeq);
        return next;
      } catch (cause) {
        if (opSeq === operationSeqRef.current) {
          setError(managedAuthCommandErrorCopy(cause));
        }
        return null;
      } finally {
        pendingOpsRef.current = Math.max(0, pendingOpsRef.current - 1);
        if (pendingOpsRef.current === 0) {
          setSubmitting(false);
        }
      }
    },
    [acceptSnapshot],
  );

  const cancel = useCallback(async () => {
    const current = snapshotRef.current;
    if (!current?.canCancel || current.terminal) return null;
    return invokeSessionAction(() => port.cancelLogin(current.sessionId));
  }, [invokeSessionAction, port]);

  const reopen = useCallback(async () => {
    const current = snapshotRef.current;
    if (!current || current.terminal) return null;
    return invokeSessionAction(() => port.reopenLogin(current.sessionId));
  }, [invokeSessionAction, port]);

  const switchMethod = useCallback(
    async (method: ManagedAuthLoginMethod) => {
      const current = snapshotRef.current;
      if (!current || current.terminal) return null;
      return invokeSessionAction(() =>
        port.switchLoginMethod(current.sessionId, method),
      );
    },
    [invokeSessionAction, port],
  );

  const retry = useCallback(async () => {
    const current = snapshotRef.current;
    const request =
      lastRequest.current ??
      (current
        ? {
            provider: current.provider,
            purpose: current.purpose,
            consumer: current.consumer,
            method: current.method,
            accountId: current.accountId,
          }
        : null);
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
      setError(null);
    }
  }, []);

  const reset = useCallback((nextGeneration?: number) => {
    const current = snapshotRef.current;
    if (current && !current.terminal) return;
    operationSeqRef.current += 1;
    if (nextGeneration !== undefined) {
      draftGenerationRef.current = Math.max(
        draftGenerationRef.current,
        nextGeneration,
      );
    } else {
      draftGenerationRef.current += 1;
    }
    snapshotRef.current = null;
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
      start,
      resume,
      refreshSession,
      cancel,
      reopen,
      switchMethod,
      retry,
      invalidateDraft,
      reset,
    }),
    [
      cancel,
      error,
      invalidateDraft,
      refreshSession,
      reopen,
      reset,
      resume,
      retry,
      snapshot,
      start,
      submitting,
      switchMethod,
    ],
  );
}

export type ManagedAuthLoginController = ReturnType<
  typeof useManagedAuthLoginSession
>;
