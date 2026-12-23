import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { useInRouterContext, useLocation, useNavigate } from "react-router-dom";

import {
  agentReturnDescriptorFromManagementSearch,
  appendAgentReturnToPath,
} from "../agent-navigation";
import {
  matchesChangeJob,
  type ChangePlan,
  type ChangePlanErrorCode,
  type ChangeJobSnapshot,
} from "../change-plans";
import { isChangeSnapshotId } from "../change-snapshots";
import { notifyUndoableChange } from "../change-snapshots-ui/undoToastStore";
import { useFeatures } from "../provider";
import { useRecoverableChangeJobs } from "../queries";
import type { ModelWriteTarget, ProviderSummaryMap } from "../models";
import { Button } from "../../ui/Button";
import { InlineNotice } from "../../ui/primitives";
import { ChangePlanReceipts } from "./ChangePlanReceipts";
import { ApplyWorkspace } from "./ApplyWorkspace";
import { changePlanErrorCode, isActiveJobStatus } from "./changePlanErrors";
import { useChangeJob } from "./useChangeJob";
import {
  hasUnconfirmedAuthority,
  type CredentialErrorActionKind,
} from "./view-model";

function WorkspaceRouterBridge({
  navigateRef,
  searchRef,
}: {
  readonly navigateRef: { current: ((to: string) => void) | null };
  readonly searchRef: { current: string };
}) {
  const navigate = useNavigate();
  const { search } = useLocation();
  useLayoutEffect(() => {
    navigateRef.current = (to: string) => {
      navigate(to);
    };
    searchRef.current = search;
    return () => {
      navigateRef.current = null;
    };
  }, [navigate, navigateRef, search, searchRef]);
  return null;
}

export function ChangePlanWorkspace({
  active,
  providers,
  currentId,
  writeTargets,
  disabled = false,
  onBusyChange,
  onTerminal,
}: {
  active: boolean;
  providers: ProviderSummaryMap;
  currentId: string;
  writeTargets: readonly ModelWriteTarget[];
  disabled?: boolean;
  onBusyChange?: (busy: boolean) => void;
  onTerminal?: (job: ChangeJobSnapshot) => Promise<void>;
}) {
  const { ports } = useFeatures();
  const inRouter = useInRouterContext();
  const navigateRef = useRef<((to: string) => void) | null>(null);
  const searchRef = useRef("");
  const targets = useMemo(
    () =>
      Object.values(providers).filter((provider) => provider.id !== currentId),
    [currentId, providers],
  );
  const [targetId, setTargetId] = useState("");
  const [plan, setPlan] = useState<ChangePlan | null>(null);
  const [planWriteTargets, setPlanWriteTargets] = useState(writeTargets);
  const [error, setError] = useState<{
    code: ChangePlanErrorCode;
    message?: string;
  } | null>(null);
  const [busy, setBusy] = useState(false);
  const previewButtonRef = useRef<HTMLButtonElement>(null);
  const busyRef = useRef(false);
  const requestRevision = useRef(0);
  const [writePending, setWritePending] = useState(false);
  const [settlementError, setSettlementError] = useState(false);
  const [admissionUnknown, setAdmissionUnknown] = useState(false);
  const terminalSeen = useRef<string | null>(null);
  const {
    job,
    error: readError,
    setJob,
    refetch,
  } = useChangeJob(ports.changePlans, active && !busy);
  const displayError = error ?? readError;
  const unresolved =
    writePending ||
    admissionUnknown ||
    Boolean(job && isActiveJobStatus(job.status)) ||
    Boolean(readError || settlementError || (error && job));
  const locked = busy || disabled || unresolved || writeTargets.length === 0;

  useEffect(() => {
    onBusyChange?.(unresolved);
  }, [unresolved, onBusyChange]);

  const reconcile = useCallback(
    async (next: ChangeJobSnapshot) => {
      if (isActiveJobStatus(next.status)) return;
      const revision = requestRevision.current;
      try {
        await onTerminal?.(next);
        if (revision !== requestRevision.current) return;
        const unconfirmed = hasUnconfirmedAuthority(next);
        setSettlementError(unconfirmed);
        setWritePending(unconfirmed);
        if (!unconfirmed) {
          setError(null);
          if (
            (next.status === "succeeded" || next.status === "warning") &&
            isChangeSnapshotId(next.snapshotId)
          ) {
            const targetName = providers[next.targetProviderId]?.name;
            notifyUndoableChange({
              snapshotId: next.snapshotId,
              summary: targetName
                ? `切换 Codex 模型为 ${targetName}`
                : "切换 Codex 模型配置",
              apps: ["codex"],
            });
          }
        }
      } catch {
        if (revision === requestRevision.current) setSettlementError(true);
      }
    },
    [onTerminal, providers],
  );

  useEffect(() => {
    if (busy || error || readError || !job || isActiveJobStatus(job.status))
      return;
    const key = `${job.jobId}:${job.revision}`;
    if (terminalSeen.current === key) return;
    terminalSeen.current = key;
    void reconcile(job);
  }, [busy, error, job, readError, reconcile]);
  useEffect(
    () => () => {
      requestRevision.current += 1;
    },
    [],
  );
  const recoverableJobs = useRecoverableChangeJobs(active);
  const effectiveTargetId = targets.some((target) => target.id === targetId)
    ? targetId
    : (targets[0]?.id ?? "");
  // The admitted operation owns its identity even after readback changes currentId.
  const visiblePlan = plan;
  const visibleJob = job;

  const selectTarget = (nextTargetId: string) => {
    if (locked) return;
    requestRevision.current += 1;
    setTargetId(nextTargetId);
    setPlan(null);
    setJob(null);
    setError(null);
  };

  const createPlan = async () => {
    if (!active || !effectiveTargetId || locked || busyRef.current) return;
    busyRef.current = true;
    const revision = ++requestRevision.current;
    setBusy(true);
    setPlan(null);
    setJob(null);
    setError(null);
    setSettlementError(false);
    terminalSeen.current = null;
    try {
      const nextPlan =
        await ports.changePlans.createCodexProviderSwitchPlan(
          effectiveTargetId,
        );
      if (
        nextPlan.operation !== "codex_provider_switch" ||
        nextPlan.targetProviderId !== effectiveTargetId
      )
        throw new Error("Change Plan is unavailable");
      if (requestRevision.current === revision) {
        setPlanWriteTargets(
          providers[effectiveTargetId]?.writeTargets ?? writeTargets,
        );
        setPlan(nextPlan);
      }
    } catch (cause) {
      if (requestRevision.current === revision)
        setError({ code: changePlanErrorCode(cause) });
    } finally {
      if (requestRevision.current === revision) {
        busyRef.current = false;
        setBusy(false);
      }
    }
  };

  const applyPlan = async (input: {
    readonly planId: string;
    readonly planDigest: string;
  }) => {
    if (
      !active ||
      locked ||
      busyRef.current ||
      !plan ||
      plan.status !== "ready" ||
      plan.planId !== input.planId ||
      plan.planDigest !== input.planDigest ||
      plan.targetProviderId !== effectiveTargetId
    )
      return;
    busyRef.current = true;
    const revision = ++requestRevision.current;
    setBusy(true);
    setError(null);
    setWritePending(true);
    onBusyChange?.(true);
    let admitted = false;
    try {
      const outcome = await ports.changePlans.applyChangePlan(input);
      if (requestRevision.current !== revision) return;
      if (outcome.kind === "rejected") {
        if (outcome.errorCode === "target_already_current") {
          setPlan(null);
        }
        setError({ code: outcome.errorCode });
        setWritePending(false);
        onBusyChange?.(false);
        return;
      }
      if (!matchesChangeJob(outcome.job, plan))
        throw new Error("Change Job is unavailable");
      admitted = true;
      setPlan((current) =>
        current?.planId === input.planId
          ? { ...current, status: "consumed" }
          : current,
      );
      setJob(outcome.job);
      const refreshed = await ports.changePlans.getChangeJob(outcome.job.jobId);
      if (!matchesChangeJob(refreshed, outcome.job))
        throw new Error("Change Job is unavailable");
      if (requestRevision.current === revision) setJob(refreshed);
    } catch (cause) {
      if (requestRevision.current === revision) {
        setError({ code: changePlanErrorCode(cause) });
        if (!admitted) setAdmissionUnknown(true);
      }
    } finally {
      if (requestRevision.current === revision) {
        busyRef.current = false;
        setBusy(false);
      }
    }
  };

  const navigateWithReturn = useCallback((basePath: string) => {
    const navigate = navigateRef.current;
    if (!navigate) return;
    const descriptor = agentReturnDescriptorFromManagementSearch(
      searchRef.current,
    );
    navigate(
      descriptor ? appendAgentReturnToPath(basePath, descriptor) : basePath,
    );
  }, []);

  const handleCredentialAction = (kind: CredentialErrorActionKind) => {
    if (locked) return;
    switch (kind) {
      case "open_auth":
        navigateWithReturn("/auth?consumer=codex&view=accounts");
        break;
      case "retry_credential":
      case "focus_configuration":
      case "focus_api_key":
        navigateWithReturn("/models?target=codex");
        break;
      case "recheck_credential":
        void createPlan();
        break;
    }
  };

  return (
    <section className="fy-source-switch" aria-label="切换已保存配置">
      {inRouter ? (
        <WorkspaceRouterBridge
          navigateRef={navigateRef}
          searchRef={searchRef}
        />
      ) : null}
      <div className="fy-source-switch-fields">
        <h3>切换已保存配置</h3>
        <ChangePlanReceipts active={active} operation="codex_provider_switch" />
      </div>
      <p>选择 Codex 已保存的配置，检查后再切换。官方账号登录单独保留。</p>
      {(recoverableJobs.data?.length ?? 0) > 0 ? (
        <InlineNotice tone="warning">
          <p>
            上次有 {recoverableJobs.data?.length ?? 0} 个配置操作未完成。FyAgent
            已检查当前设置，不会自动重复修改。
          </p>
          <div className="fy-source-switch-notice-actions">
            <Button
              disabled={busy || !active || recoverableJobs.isFetching}
              onClick={() => void recoverableJobs.refetch()}
            >
              {recoverableJobs.isFetching ? "正在刷新…" : "刷新恢复状态"}
            </Button>
          </div>
        </InlineNotice>
      ) : null}
      {targets.length > 0 &&
      writeTargets.length === 0 &&
      !busy &&
      !disabled &&
      !unresolved ? (
        <InlineNotice tone="warning">
          暂时无法确定需要修改的配置文件，请稍后重试或前往模型管理检查配置。
        </InlineNotice>
      ) : null}
      {targets.length > 0 ? (
        <div className="fy-source-switch-fields">
          <label className="fy-control-field">
            <span>切换到</span>
            <select
              value={effectiveTargetId}
              onChange={(event) => selectTarget(event.target.value)}
              className="fy-control-select"
              disabled={locked}
            >
              {targets.map((target) => (
                <option key={target.id} value={target.id}>
                  {target.name}
                </option>
              ))}
            </select>
          </label>
          <Button
            ref={previewButtonRef}
            disabled={!effectiveTargetId || locked}
            onClick={() => void createPlan()}
          >
            {busy && !visiblePlan ? "正在生成预览…" : "预览更改"}
          </Button>
        </div>
      ) : (
        <InlineNotice tone="info">
          没有其他已保存配置。可在模型管理中添加。
        </InlineNotice>
      )}

      {(readError || settlementError || (error && job)) && !admissionUnknown ? (
        <InlineNotice tone="warning">
          <p>暂时无法确认当前配置。重新检查前不能继续切换。</p>
          <Button
            disabled={busy || !active}
            onClick={() => {
              void (async () => {
                if (busyRef.current) return;
                busyRef.current = true;
                setBusy(true);
                const revision = requestRevision.current;
                try {
                  const result = await refetch();
                  if (revision !== requestRevision.current) return;
                  if (result.error || !result.data) return;
                  setError(null);
                  terminalSeen.current = isActiveJobStatus(result.data.status)
                    ? null
                    : `${result.data.jobId}:${result.data.revision}`;
                  await reconcile(result.data);
                } finally {
                  if (revision === requestRevision.current) {
                    busyRef.current = false;
                    setBusy(false);
                  }
                }
              })();
            }}
          >
            重新检查切换结果
          </Button>
        </InlineNotice>
      ) : null}

      {visiblePlan || visibleJob || displayError ? (
        <ApplyWorkspace
          previewButtonRef={visiblePlan ? undefined : previewButtonRef}
          offerReceiptLookup={
            active &&
            (admissionUnknown ||
              !!(visibleJob && (readError || settlementError || error)))
          }
          reconciliation={
            displayError || settlementError
              ? { status: "unconfirmed" }
              : busy
                ? { status: "pending" }
                : undefined
          }
          writeTargets={planWriteTargets}
          plan={visiblePlan}
          job={visibleJob}
          busy={locked}
          actionsDisabled={locked}
          error={displayError}
          onConfirm={applyPlan}
          onRegenerate={() => void createPlan()}
          onCredentialAction={handleCredentialAction}
          onClose={() => {
            if (locked) return;
            requestRevision.current += 1;
            busyRef.current = false;
            setPlan(null);
            setJob(null);
            setError(null);
            setBusy(false);
            terminalSeen.current = null;
          }}
        />
      ) : null}
    </section>
  );
}
