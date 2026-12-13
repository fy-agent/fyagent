import {
  useCallback,
  useLayoutEffect,
  useMemo,
  useRef,
  type RefObject,
} from "react";

import {
  isValidUuid,
  type FirstUseEnvironmentState,
  type FirstUseProbePhase,
  type WorkbenchTaskPort,
} from "../../../shared/features/workbench-task";

export interface FirstUseProbeToken {
  readonly sessionEpoch: number;
  readonly visibilityEpoch: number;
}

export interface UseFirstUseObservationParams {
  readonly port: WorkbenchTaskPort;
  readonly taskScope: string | null;
  readonly revisit: boolean;
  readonly visible: boolean;
  readonly hasInjectedTaskDelivery: boolean;
  readonly interactiveAtRef: RefObject<number | null>;
}

export interface FirstUseObservationController {
  captureProbeToken(): FirstUseProbeToken;
  recordProbePhase(
    phase: Exclude<FirstUseProbePhase, "probing">,
    token: FirstUseProbeToken,
  ): void;
  notifyRealTaskIntent(): void;
}

interface SessionIdentity {
  readonly port: WorkbenchTaskPort;
  readonly taskScope: string | null;
  readonly eligible: boolean;
}

type ObservationStatus = "idle" | "in_flight" | "recorded";

function isConfirmedEnvironment(
  phase: FirstUseProbePhase,
): phase is FirstUseEnvironmentState {
  return (
    phase === "ready" ||
    phase === "missing_account" ||
    phase === "not_installed" ||
    phase === "offline"
  );
}

/**
 * Tracks a single native project-scoped first-use session's initial confirmed
 * environment and dispatches `workbenchTask.observeFirstUse` once on the first
 * real user task intent (non-whitespace input or explicit task dispatch).
 */
export function useFirstUseObservation({
  port,
  taskScope,
  revisit,
  visible,
  hasInjectedTaskDelivery,
  interactiveAtRef,
}: UseFirstUseObservationParams): FirstUseObservationController {
  const eligible =
    !revisit &&
    !hasInjectedTaskDelivery &&
    port.isProjectBound === true &&
    (taskScope === null || isValidUuid(taskScope));

  const mountedRef = useRef(false);
  const portRef = useRef(port);
  const eligibleRef = useRef(eligible);
  const visibleRef = useRef(visible);
  const interactiveAtRefRef = useRef(interactiveAtRef);
  const identityRef = useRef<SessionIdentity | null>(null);
  const sessionEpochRef = useRef(0);
  const visibilityEpochRef = useRef(0);
  const initialEnvironmentRef = useRef<FirstUseEnvironmentState | null>(null);
  const pendingIntentRef = useRef(false);
  const statusRef = useRef<ObservationStatus>("idle");

  useLayoutEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      identityRef.current = null;
      sessionEpochRef.current += 1;
      visibilityEpochRef.current += 1;
      initialEnvironmentRef.current = null;
      pendingIntentRef.current = false;
      statusRef.current = "idle";
    };
  }, []);

  useLayoutEffect(() => {
    const prev = identityRef.current;
    const identityChanged =
      prev === null ||
      prev.port !== port ||
      prev.taskScope !== taskScope ||
      prev.eligible !== eligible;

    portRef.current = port;
    eligibleRef.current = eligible;
    visibleRef.current = visible;
    interactiveAtRefRef.current = interactiveAtRef;
    identityRef.current = { port, taskScope, eligible };

    if (identityChanged) {
      sessionEpochRef.current += 1;
      visibilityEpochRef.current += 1;
      initialEnvironmentRef.current = null;
      pendingIntentRef.current = false;
      statusRef.current = "idle";
      return;
    }

    if (!visible) {
      visibilityEpochRef.current += 1;
      pendingIntentRef.current = false;
    }
  }, [eligible, interactiveAtRef, port, taskScope, visible]);

  const tryObserve = useCallback(() => {
    if (
      !mountedRef.current ||
      !visibleRef.current ||
      !eligibleRef.current ||
      statusRef.current !== "idle"
    ) {
      return;
    }

    const environment = initialEnvironmentRef.current;
    if (environment === null) {
      return;
    }

    const interactiveAtMs = interactiveAtRefRef.current.current;
    if (
      interactiveAtMs === null ||
      !Number.isSafeInteger(interactiveAtMs) ||
      interactiveAtMs < 0
    ) {
      return;
    }

    const activePort = portRef.current;
    if (typeof activePort.observeFirstUse !== "function") {
      pendingIntentRef.current = false;
      return;
    }

    const callEpoch = sessionEpochRef.current;
    statusRef.current = "in_flight";
    pendingIntentRef.current = false;

    let pending: Promise<null>;
    try {
      pending = activePort.observeFirstUse({
        environment,
        interactiveAtMs,
      });
    } catch {
      if (sessionEpochRef.current === callEpoch) {
        statusRef.current = "idle";
      }
      return;
    }

    void Promise.resolve(pending).then(
      () => {
        if (sessionEpochRef.current === callEpoch) {
          statusRef.current = "recorded";
        }
      },
      () => {
        if (sessionEpochRef.current === callEpoch) {
          statusRef.current = "idle";
        }
      },
    );
  }, []);

  const captureProbeToken = useCallback(
    (): FirstUseProbeToken => ({
      sessionEpoch: sessionEpochRef.current,
      visibilityEpoch: visibilityEpochRef.current,
    }),
    [],
  );

  const recordProbePhase = useCallback(
    (
      phase: Exclude<FirstUseProbePhase, "probing">,
      token: FirstUseProbeToken,
    ) => {
      if (
        !mountedRef.current ||
        !visibleRef.current ||
        !eligibleRef.current ||
        token.sessionEpoch !== sessionEpochRef.current ||
        token.visibilityEpoch !== visibilityEpochRef.current
      ) {
        return;
      }

      if (!isConfirmedEnvironment(phase)) {
        return;
      }

      if (initialEnvironmentRef.current === null) {
        initialEnvironmentRef.current = phase;
      }

      if (pendingIntentRef.current) {
        tryObserve();
      }
    },
    [tryObserve],
  );

  const notifyRealTaskIntent = useCallback(() => {
    if (!mountedRef.current || !visibleRef.current || !eligibleRef.current) {
      return;
    }
    if (statusRef.current !== "idle") {
      return;
    }
    if (initialEnvironmentRef.current === null) {
      pendingIntentRef.current = true;
      return;
    }
    tryObserve();
  }, [tryObserve]);

  return useMemo(
    () => ({
      captureProbeToken,
      recordProbePhase,
      notifyRealTaskIntent,
    }),
    [captureProbeToken, notifyRealTaskIntent, recordProbePhase],
  );
}
