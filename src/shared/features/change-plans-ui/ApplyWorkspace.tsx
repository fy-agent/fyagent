import {
  type KeyboardEvent,
  type RefObject,
  useId,
  useEffect,
  useRef,
  useState,
} from "react";

import type { ChangeJobSnapshot, ChangePlan } from "../change-plans";
import type { FileWriteTarget } from "../file-writes";
import { FileWriteDisclosure } from "../controls/FileWriteDisclosure";
import { Button } from "../../ui/Button";
import { ChangePlanReceipts } from "./ChangePlanReceipts";
import { ChangePlanThreeLineSummary } from "./ChangePlanThreeLineSummary";
import {
  buildChangePlanThreeLineSummary,
  createApplyViewModel,
  isAuthoritativeNoChangeError,
  sanitizeDisplayLabel,
  type ApplyStepPresentation,
  type ApplyWorkspaceError,
  type CredentialErrorActionKind,
  type SaveReconciliation,
} from "./view-model";
import "./apply-workspace.css";

export type ConfirmChangePlanInput = {
  readonly planId: string;
  readonly planDigest: string;
};

export type ApplyWorkspaceProps = {
  readonly previewButtonRef?: RefObject<HTMLButtonElement | null>;
  readonly saveButtonRef?: RefObject<HTMLButtonElement | null>;
  readonly reconciliation?: SaveReconciliation;
  readonly writeTargets?: readonly FileWriteTarget[];
  readonly plan: ChangePlan | null;
  readonly job: ChangeJobSnapshot | null;
  readonly busy: boolean;
  readonly actionsDisabled?: boolean;
  readonly offerReceiptLookup?: boolean;
  readonly error: ApplyWorkspaceError | null;
  readonly onConfirm: (input: ConfirmChangePlanInput) => void | Promise<void>;
  readonly onRegenerate: () => void;
  readonly onCredentialAction?: (kind: CredentialErrorActionKind) => void;
  readonly onClose: () => void;
};

function ApplyStep({ step }: { readonly step: ApplyStepPresentation }) {
  return (
    <li
      className="fy-apply-step"
      data-status={step.status}
      aria-current={step.current ? "step" : undefined}
    >
      <span className="fy-apply-step-mark" aria-hidden />
      <span>
        <strong>{step.label}</strong>
        <small>{step.detail}</small>
      </span>
    </li>
  );
}

export function ApplyWorkspace({
  previewButtonRef,
  saveButtonRef,
  reconciliation,
  writeTargets,
  plan,
  job,
  busy,
  actionsDisabled = false,
  offerReceiptLookup = false,
  error,
  onConfirm,
  onRegenerate,
  onCredentialAction,
  onClose,
}: ApplyWorkspaceProps) {
  const id = useId();
  const planKey = plan ? `${plan.planId}:${plan.planDigest}` : null;
  const confirmLockRef = useRef<string | null>(null);
  const [lockedPlanKey, setLockedPlanKey] = useState<string | null>(null);
  const confirmLocked = planKey !== null && lockedPlanKey === planKey;
  const admissionUnknown = offerReceiptLookup && !!plan && !job;
  const view = createApplyViewModel(plan, job, {
    busy,
    error,
    reconciliation,
    admissionUnknown,
  });
  const authoritativeNoChange =
    !admissionUnknown && !job && isAuthoritativeNoChangeError(error);
  const codexPlan =
    plan?.operation === "codex_provider_switch" ||
    plan?.operation === "codex_provider_upsert_and_switch";
  const outdated =
    !job &&
    !admissionUnknown &&
    codexPlan &&
    !plan.requestHeaderPreview &&
    view.mode === "regenerate" &&
    (error?.code === "stale" || error?.code === "repreview_required");
  const routeRequired =
    !job &&
    !admissionUnknown &&
    (!plan || codexPlan) &&
    view.mode === "blocked" &&
    error?.code === "proxy_route_required";
  const rejected = outdated || routeRequired;
  // An unresolved switch keeps the writer locked. Its read-only receipt stays reachable.
  const pendingReceipt = admissionUnknown && codexPlan && confirmLocked;
  const compactResult = rejected || pendingReceipt;
  const target =
    rejected && plan ? sanitizeDisplayLabel(plan.targetProviderName) : null;
  const showPreview = view.preview && !job && !rejected;
  const threeLineSummary =
    plan && showPreview && !authoritativeNoChange
      ? buildChangePlanThreeLineSummary(plan)
      : null;

  const workspace = useRef<HTMLElement>(null);
  const interruptedSave =
    plan?.operation === "codex_provider_upsert_and_switch" &&
    job?.planId === plan.planId &&
    job.status === "failed" &&
    job.resultCode === "interrupted_before_write" &&
    view.mode === "failed" &&
    !error;
  const showResult = compactResult || (interruptedSave && confirmLocked);
  const focusId =
    (busy && !pendingReceipt) || (!showResult && (!saveButtonRef || job))
      ? null
      : showResult || error || !threeLineSummary
        ? id + "-title"
        : id + "-summary";
  // The Codex save button follows the preview in DOM order. Its forwarded
  // ref is attached by a sibling layout effect in this same commit.
  useEffect(() => {
    if (!focusId || workspace.current?.closest("[inert], [hidden]")) return;
    const active = document.activeElement;
    if (interruptedSave && active !== document.body) return;
    // A preview may arrive after the user has moved on to a different field.
    if (
      active !== document.body &&
      active !== saveButtonRef?.current &&
      active !== previewButtonRef?.current &&
      !workspace.current?.contains(active)
    )
      return;
    const heading = document.getElementById(focusId);
    heading?.focus({ preventScroll: true });
    const anchor = showResult ? heading?.closest("header") : heading;
    const reveal = () => {
      anchor?.scrollIntoView?.({ block: "start", inline: "nearest" });
    };
    if (!compactResult) {
      reveal();
      return;
    }
    // Releasing the switch lock also changes the controls above this result.
    let frame = requestAnimationFrame(() => {
      frame = requestAnimationFrame(() => {
        if (heading?.isConnected && document.activeElement === heading)
          reveal();
      });
    });
    return () => cancelAnimationFrame(frame);
  }, [
    compactResult,
    focusId,
    interruptedSave,
    planKey,
    previewButtonRef,
    saveButtonRef,
    showResult,
  ]);

  const handleKeyDown = (event: KeyboardEvent<HTMLElement>) => {
    if (
      event.key !== "Escape" ||
      !event.currentTarget.contains(event.target as Node) ||
      event.defaultPrevented ||
      event.nativeEvent.isComposing ||
      busy
    ) {
      return;
    }
    event.preventDefault();
    event.stopPropagation();
    onClose();
  };

  const handleConfirm = () => {
    if (
      actionsDisabled ||
      !plan ||
      !planKey ||
      !view.canConfirm ||
      confirmLockRef.current === planKey
    )
      return;
    confirmLockRef.current = planKey;
    setLockedPlanKey(planKey);
    void onConfirm({
      planId: plan.planId,
      planDigest: plan.planDigest,
    });
  };

  return (
    <section
      ref={workspace}
      className="fy-apply-workspace"
      data-mode={view.mode}
      data-compact-result={routeRequired || pendingReceipt || undefined}
      data-tone={view.tone}
      aria-labelledby={`${id}-title`}
      aria-busy={busy && !pendingReceipt}
      onKeyDown={handleKeyDown}
    >
      <header className="fy-apply-header">
        <div>
          {!compactResult ? <p className="fy-apply-eyebrow">配置确认</p> : null}
          <h2
            id={`${id}-title`}
            tabIndex={saveButtonRef || showResult ? -1 : undefined}
            aria-describedby={showResult ? `${id}-description` : undefined}
          >
            {view.title}
          </h2>
          <p
            id={`${id}-description`}
            aria-live={
              view.mode === "blocked" || error || authoritativeNoChange
                ? "polite"
                : undefined
            }
          >
            {target ? <span>目标配置为「{target}」。</span> : null}
            {view.description}
          </p>
        </div>
        {!compactResult ? (
          <span className="fy-apply-status" data-tone={view.tone}>
            {view.statusLabel}
          </span>
        ) : null}
      </header>
      {offerReceiptLookup && plan ? (
        <div className="fy-source-switch-notice-actions">
          <ChangePlanReceipts
            active
            operation={plan.operation}
            current={job ?? plan}
          />
        </div>
      ) : null}

      {threeLineSummary ? (
        <ChangePlanThreeLineSummary
          headingId={`${id}-summary`}
          focusableHeading={saveButtonRef !== undefined}
          summary={threeLineSummary}
        />
      ) : null}

      {showPreview && writeTargets ? (
        <section className="fy-apply-pane" aria-label="文件与备份">
          <h3>文件与备份</h3>
          <FileWriteDisclosure targets={writeTargets} />
        </section>
      ) : null}
      {showPreview ? (
        <div className="fy-apply-preview" aria-label="配置更改预览">
          <section className="fy-apply-pane" aria-labelledby={`${id}-semantic`}>
            <h3 id={`${id}-semantic`}>将要更改</h3>
            <p>{view.preview.semantic.summary}</p>
            <dl className="fy-apply-plan-details">
              <div>
                <dt>会修改</dt>
                <dd>{view.preview.scope.writeLabels.join("、")}</dd>
              </div>
            </dl>
          </section>
          {!view.preview.risk.empty || view.preview.risk.restartLabel ? (
            <section className="fy-apply-pane" aria-labelledby={`${id}-risk`}>
              <h3 id={`${id}-risk`}>需要注意</h3>
              {view.preview.risk.restartLabel ? (
                <dl className="fy-apply-plan-details">
                  <div>
                    <dt>应用后</dt>
                    <dd>{view.preview.risk.restartLabel}</dd>
                  </div>
                </dl>
              ) : null}
              {!view.preview.risk.empty ? (
                <ul className="fy-apply-risk-list">
                  {view.preview.risk.items.map((item) => (
                    <li key={item.key}>
                      {item.label}（{item.levelLabel}）
                    </li>
                  ))}
                </ul>
              ) : null}
            </section>
          ) : null}
          <details className="fy-apply-pane fy-apply-details">
            <summary>配置详情</summary>
            <dl className="fy-apply-plan-details">
              <div>
                <dt>会检查</dt>
                <dd>{view.preview.scope.readLabels.join("、")}</dd>
              </div>
              <div>
                <dt>登录凭据</dt>
                <dd>{view.preview.scope.secretLabel}</dd>
              </div>
              <div>
                <dt>预览有效期</dt>
                <dd>{view.preview.scope.expiresLabel}</dd>
              </div>
              <div>
                <dt>保存失败</dt>
                <dd>{view.preview.recovery.rollbackLabel}</dd>
              </div>
              <div>
                <dt>操作中断</dt>
                <dd>{view.preview.recovery.interruptionLabel}</dd>
              </div>
            </dl>
          </details>
        </div>
      ) : !job && authoritativeNoChange ? (
        <p className="fy-apply-empty fy-apply-no-change" role="status">
          当前配置已与目标一致，没有需要写入的净变化。
        </p>
      ) : !job && !rejected ? (
        <p className="fy-apply-empty">还没有可确认的配置预览。</p>
      ) : null}

      {job ? (
        <div className="fy-apply-grid">
          <section className="fy-apply-pane" aria-labelledby={`${id}-progress`}>
            <h3 id={`${id}-progress`}>执行进度</h3>
            {view.steps.length > 0 ? (
              <ol className="fy-apply-step-list" aria-label="配置应用步骤">
                {view.steps.map((step) => (
                  <ApplyStep key={step.key} step={step} />
                ))}
              </ol>
            ) : (
              <p className="fy-apply-empty">确认前不会修改配置。</p>
            )}
          </section>

          <section
            className="fy-apply-pane fy-apply-result"
            aria-labelledby={`${id}-result`}
          >
            <h3 id={`${id}-result`}>应用结果</h3>
            <p className="fy-apply-live" aria-live="polite">
              {view.statusLabel}
            </p>
            {view.resources.length > 0 ? (
              <ul className="fy-apply-resource-list">
                {view.resources.map((resource) => (
                  <li key={resource.key} data-tone={resource.tone}>
                    <span>{resource.label}</span>
                    <strong>{resource.statusLabel}</strong>
                  </li>
                ))}
              </ul>
            ) : (
              <p className="fy-apply-empty">应用后会在这里显示检查结果。</p>
            )}
            {view.partialTruth ? (
              <dl className="fy-apply-partial" aria-label="部分应用结果">
                <div>
                  <dt>已完成</dt>
                  <dd>{view.partialTruth.succeededCount}</dd>
                </div>
                <div>
                  <dt>已恢复</dt>
                  <dd>{view.partialTruth.compensatedCount}</dd>
                </div>
                <div>
                  <dt>待核对</dt>
                  <dd>{view.partialTruth.unverifiedCount}</dd>
                </div>
                <div>
                  <dt>仍有更改</dt>
                  <dd>
                    {view.partialTruth.remainingEffects.length > 0
                      ? view.partialTruth.remainingEffects.join("、")
                      : view.partialTruth.unconfirmed
                        ? "待核对，请检查当前配置"
                        : "没有检测到残留更改"}
                  </dd>
                </div>
                <div>
                  <dt>建议操作</dt>
                  <dd>
                    {view.partialTruth.manualActions.length > 0
                      ? view.partialTruth.manualActions.join("、")
                      : view.partialTruth.unconfirmed
                        ? "检查当前配置后再继续"
                        : "无需额外操作"}
                  </dd>
                </div>
              </dl>
            ) : null}
            {view.usageEvidenceCopy ? (
              <p className="fy-apply-usage">{view.usageEvidenceCopy}</p>
            ) : null}
          </section>
        </div>
      ) : null}

      <footer className="fy-apply-actions">
        <Button onClick={onClose} disabled={busy}>
          关闭
        </Button>
        {view.credentialAction &&
        onCredentialAction &&
        view.credentialAction.kind !== "recheck_credential" ? (
          <Button
            disabled={actionsDisabled}
            onClick={() => onCredentialAction(view.credentialAction!.kind)}
          >
            {view.credentialAction.label}
          </Button>
        ) : null}
        {view.canRegenerate ? (
          <Button
            className="fy-control-button-primary"
            disabled={actionsDisabled}
            onClick={onRegenerate}
          >
            {view.regenerateLabel}
          </Button>
        ) : null}
        {!job &&
        !rejected &&
        !view.canRegenerate &&
        !authoritativeNoChange &&
        plan ? (
          <Button
            className="fy-control-button-primary"
            onClick={handleConfirm}
            disabled={actionsDisabled || !view.canConfirm || confirmLocked}
          >
            {view.confirmLabel}
          </Button>
        ) : null}
      </footer>
    </section>
  );
}
