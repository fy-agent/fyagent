import { useLayoutEffect, useMemo, useRef, type RefObject } from "react";
import {
  isValidUuid,
  type FirstUseEnvironmentState,
  type FirstUseProbePhase,
  type WorkbenchTaskPort,
} from "../../../shared/features/workbench-task";

interface ObservationOptions {
  port: WorkbenchTaskPort;
  taskScope: string | null;
  revisit: boolean;
  visible: boolean;
  hasInjectedTaskDelivery: boolean;
  interactiveAtRef: RefObject<number | null>;
}

interface Session {
  environment?: FirstUseEnvironmentState;
  intent: boolean;
  status: "idle" | "pending" | "saved";
  visibility?: symbol;
}

// Probing is read-only. A real edit may arrive before a confirmed environment
// or after a rescan. Join the two events once within the same visible session.
export function useFirstUseObservation({
  port,
  taskScope,
  revisit,
  visible,
  hasInjectedTaskDelivery,
  interactiveAtRef,
}: ObservationOptions) {
  const current = useRef<Session | null>(null);
  const enabled =
    !revisit &&
    !hasInjectedTaskDelivery &&
    port.isProjectBound === true &&
    (taskScope === null || isValidUuid(taskScope));

  useLayoutEffect(() => {
    if (!enabled) return;
    current.current = { intent: false, status: "idle" };
    return () => {
      current.current = null;
    };
  }, [enabled, port, taskScope]);

  useLayoutEffect(() => {
    const session = current.current;
    if (!session || !visible) return;
    session.visibility = Symbol();
    return () => {
      session.visibility = undefined;
      session.intent = false;
    };
  }, [enabled, port, taskScope, visible]);

  return useMemo(() => {
    async function observe(session: Session) {
      const interactiveAtMs = interactiveAtRef.current;
      if (
        !session.visibility ||
        !session.intent ||
        session.status !== "idle" ||
        !session.environment ||
        !port.observeFirstUse ||
        interactiveAtMs === null ||
        interactiveAtMs <= 0 ||
        !Number.isSafeInteger(interactiveAtMs)
      )
        return;
      session.status = "pending";
      session.intent = false;
      try {
        await port.observeFirstUse({
          environment: session.environment,
          interactiveAtMs,
        });
        session.status = "saved";
        session.intent = false;
      } catch {
        session.status = "idle";
        // Coalesce later edits made during this write. A failure by itself
        // never triggers a retry or holds up delivery of the user's task.
        if (session.intent && session.visibility && current.current === session)
          void observe(session);
      }
    }
    return {
      captureProbeToken: () => current.current?.visibility,
      recordProbePhase(phase: FirstUseProbePhase, token: symbol | undefined) {
        const session = current.current;
        if (
          !token ||
          token !== session?.visibility ||
          phase === "probing" ||
          phase === "unconfirmed"
        )
          return;
        session.environment ??= phase;
        void observe(session);
      },
      notifyRealTaskIntent() {
        const session = current.current;
        if (!session?.visibility || session.status === "saved") return;
        session.intent = true;
        void observe(session);
      },
    };
  }, [interactiveAtRef, port]);
}
