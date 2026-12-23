import type {
  CredentialErrorActionKind,
  SaveReconciliation,
} from "../../../shared/features/change-plans-ui/view-model";
import {
  type RefObject,
  useCallback,
  useEffect,
  useRef,
  useState,
} from "react";

import {
  matchesChangeJob,
  type ChangeJobSnapshot,
  type ChangePlan,
  type ChangePlanErrorCode,
} from "../../../shared/features/change-plans";
import { useFeatures } from "../../../shared/features/provider";
import type { FileWriteTarget } from "../../../shared/features/file-writes";
import { usePersistentVisibility } from "../../../shared/ui/PersistentSurface";
import { ApplyWorkspace } from "../../../shared/features/change-plans-ui/ApplyWorkspace";
import {
  changePlanErrorCode,
  isActiveJobStatus,
  isCredentialChangePlanErrorCode,
  isPreflightRejectionCode,
} from "../../../shared/features/change-plans-ui/changePlanErrors";
import { useChangeJob } from "../../../shared/features/change-plans-ui/useChangeJob";

export interface SavePlanWorkspaceProps<Request> {
  active: boolean;
  saveButtonRef?: RefObject<HTMLButtonElement | null>;
  reconciliation?: SaveReconciliation;
  canApply?: boolean;
  initialJob?: ChangeJobSnapshot | null;
  onApplyStart?: () => void;
  onPlanWriting?: (pending: boolean) => void;
  onApplyError?: (code?: ChangePlanErrorCode) => void;
  // Report unknown admission or a receipt arriving after the form closed.
  // Never send the draft or revive the closed workspace.
  onUnobservedApply?: (job: ChangeJobSnapshot | null) => void;
  onCredentialAction?: (kind: CredentialErrorActionKind) => void;
  writeTargets?: readonly FileWriteTarget[];
  request: Request | null;
  plan: ChangePlan | null;
  previewError: { code: ChangePlanErrorCode; message?: string } | null;
  onPlanChange: (plan: ChangePlan | null) => void;
  onTerminal: (job: ChangeJobSnapshot) => void;
  onDismiss: () => void;
}

export function SavePlanWorkspace<Request>({
  active,
  saveButtonRef,
  reconciliation,
  canApply = true,
  initialJob = null,
  onApplyStart,
  onPlanWriting,
  onApplyError,
  onUnobservedApply,
  onCredentialAction,
  writeTargets,
  request,
  plan,
  previewError,
  onPlanChange,
  onTerminal,
  onDismiss,
  create,
  label,
  title,
  description,
  descriptionTone = "muted",
}: SavePlanWorkspaceProps<Request> & {
  create: (request: Request, previous?: ChangePlan) => Promise<ChangePlan>;
  label: string;
  title: string;
  description: string;
  descriptionTone?: "muted" | "danger";
}) {
  const { ports } = useFeatures();
  const visible = usePersistentVisibility();
  const [error, setError] = useState<{ code: ChangePlanErrorCode } | null>(
    null,
  );
  const [busy, setBusy] = useState(false);
  const [lostPlanId, setLostPlanId] = useState<string | null>(null);
  const busyRef = useRef(false);
  const applyingRef = useRef(false);
  const previousRequestRef = useRef(request);
  const requestRevision = useRef(0);
  const terminalNotified = useRef<string | null>(null);
  const detachRunning = useRef<(() => void) | null>(null);
  useEffect(() => {
    if (previousRequestRef.current === request) return;
    previousRequestRef.current = request;
    if (applyingRef.current || detachRunning.current) return;
    requestRevision.current += 1;
    if (busyRef.current) {
      busyRef.current = false;
      setBusy(false);
    }
    setError(null);
  }, [request]);
  const {
    job,
    error: readError,
    setJob,
  } = useChangeJob(ports.changePlans, active && !busy);
  const receipt = job ?? initialJob;
  const receiptMismatch =
    !!receipt && (!plan || !matchesChangeJob(receipt, plan));
  const effectiveJob = receiptMismatch ? null : receipt;
  const displayError = receiptMismatch
    ? { code: "internal" as const }
    : (error ?? readError ?? previewError);
  const observing =
    !!effectiveJob && isActiveJobStatus(effectiveJob.status) && !displayError;
  const trackRunning = useCallback(
    (next: ChangeJobSnapshot) => {
      detachRunning.current = () => {
        onUnobservedApply?.(next);
        onPlanWriting?.(false);
      };
    },
    [onPlanWriting, onUnobservedApply],
  );

  useEffect(() => {
    if (receiptMismatch || readError) {
      if (terminalNotified.current === "unconfirmed") return;
      terminalNotified.current = "unconfirmed";
      if (onUnobservedApply) onUnobservedApply(null);
      else onApplyError?.("internal");
      detachRunning.current = null;
      onPlanWriting?.(false);
      return;
    }
    if (initialJob && !job) {
      setJob(initialJob);
    }
  }, [
    initialJob,
    job,
    onApplyError,
    onPlanWriting,
    onUnobservedApply,
    readError,
    receiptMismatch,
    setJob,
  ]);

  useEffect(
    () => () => {
      requestRevision.current += 1;
      detachRunning.current?.();
      detachRunning.current = null;
    },
    [],
  );

  const notifyTerminal = useCallback(
    (next: ChangeJobSnapshot) => {
      if (
        isActiveJobStatus(next.status) ||
        terminalNotified.current === `${next.jobId}:${next.revision}`
      )
        return;
      terminalNotified.current = `${next.jobId}:${next.revision}`;
      onTerminal(next);
    },
    [onTerminal],
  );

  useEffect(() => {
    if (!job || busy || error || readError || receiptMismatch) return;
    if (isActiveJobStatus(job.status)) {
      trackRunning(job);
      return;
    }
    notifyTerminal(job);
    if (detachRunning.current) {
      detachRunning.current = null;
      onPlanWriting?.(false);
    }
  }, [
    busy,
    error,
    job,
    notifyTerminal,
    onPlanWriting,
    readError,
    receiptMismatch,
    trackRunning,
  ]);

  const begin = () => {
    if (!active || !visible || busyRef.current) return null;
    busyRef.current = true;
    setBusy(true);
    setError(null);
    return ++requestRevision.current;
  };
  const finish = (revision: number) => {
    if (requestRevision.current !== revision) return;
    busyRef.current = false;
    setBusy(false);
  };

  const createPlan = async () => {
    if (!request || !canApply) return;
    const revision = begin();
    if (revision === null) return;
    setJob(null);
    terminalNotified.current = null;
    try {
      const next = await create(request, plan ?? undefined);
      if (requestRevision.current === revision) onPlanChange(next);
    } catch (cause) {
      if (requestRevision.current === revision) {
        const code = changePlanErrorCode(cause);
        if (
          isCredentialChangePlanErrorCode(code) &&
          onApplyError &&
          onCredentialAction
        ) {
          onApplyError(code);
        } else {
          setError({ code });
        }
      }
    } finally {
      finish(revision);
    }
  };

  const applyPlan = async (input: {
    readonly planId: string;
    readonly planDigest: string;
  }) => {
    if (
      !canApply ||
      !plan ||
      plan.status !== "ready" ||
      input.planId !== plan.planId ||
      input.planDigest !== plan.planDigest
    )
      return;
    const revision = begin();
    if (revision === null) return;
    applyingRef.current = true;
    onApplyStart?.();
    onPlanWriting?.(true);
    try {
      const outcome = await ports.changePlans.applyChangePlan(input);
      if (outcome.kind === "rejected") {
        if (requestRevision.current === revision) {
          onApplyError?.(outcome.errorCode);
          setError({ code: outcome.errorCode });
        } else if (isPreflightRejectionCode(outcome.errorCode)) {
          onApplyError?.(outcome.errorCode);
        } else {
          onUnobservedApply?.(null);
        }
        return;
      }
      if (!matchesChangeJob(outcome.job, plan))
        throw new Error("Change Job is unavailable");
      const admittedJob = outcome.job;
      if (requestRevision.current !== revision) {
        onUnobservedApply?.(admittedJob);
        return;
      }
      onPlanChange(
        plan?.planId === input.planId ? { ...plan, status: "consumed" } : plan,
      );
      setJob(admittedJob);
      // Do not start the owner's success path until the immediate read agrees.
      const refreshed = await ports.changePlans.getChangeJob(admittedJob.jobId);
      if (!matchesChangeJob(refreshed, admittedJob))
        throw new Error("Change Job is unavailable");
      const latest =
        refreshed.revision < admittedJob.revision ? admittedJob : refreshed;
      if (requestRevision.current !== revision) {
        onUnobservedApply?.(latest);
        return;
      }
      setJob(latest);
      if (isActiveJobStatus(latest.status)) trackRunning(latest);
      else notifyTerminal(latest);
    } catch (cause) {
      const code = changePlanErrorCode(cause);
      if (requestRevision.current === revision) {
        setLostPlanId(input.planId);
        setError({ code });
        if (!onUnobservedApply) onApplyError?.(code);
      }
      onUnobservedApply?.(null);
    } finally {
      applyingRef.current = false;
      if (!detachRunning.current) onPlanWriting?.(false);
      finish(revision);
    }
  };

  if (!active || (!request && !plan && !displayError && !effectiveJob))
    return null;

  return (
    <section className="fy-models-section" aria-label={label}>
      <h3>{title}</h3>
      <p
        className={
          descriptionTone === "danger"
            ? "fy-models-secret-warning"
            : "fy-models-muted"
        }
      >
        {description}
      </p>
      {plan || effectiveJob || displayError ? (
        <ApplyWorkspace
          saveButtonRef={visible ? saveButtonRef : undefined}
          offerReceiptLookup={
            !!plan &&
            (lostPlanId === plan.planId ||
              receiptMismatch ||
              !!(effectiveJob && readError))
          }
          reconciliation={
            error || readError
              ? { status: "unconfirmed" }
              : (reconciliation ?? (busy ? { status: "pending" } : undefined))
          }
          writeTargets={writeTargets}
          plan={plan}
          job={effectiveJob}
          busy={busy || observing}
          actionsDisabled={!canApply || receiptMismatch}
          error={displayError}
          onConfirm={applyPlan}
          onRegenerate={() => void createPlan()}
          onCredentialAction={onCredentialAction}
          onClose={() => {
            if (busyRef.current || observing) return;
            requestRevision.current += 1;
            busyRef.current = false;
            setJob(null);
            setError(null);
            setBusy(false);
            const origin = saveButtonRef?.current;
            onDismiss();
            if (origin) {
              requestAnimationFrame(() => {
                if (
                  origin.isConnected &&
                  !origin.disabled &&
                  origin === saveButtonRef.current &&
                  document.activeElement === document.body
                ) {
                  origin.focus({ preventScroll: true });
                  origin.scrollIntoView?.({
                    block: "nearest",
                    inline: "nearest",
                  });
                }
              });
            }
          }}
        />
      ) : null}
    </section>
  );
}
