import { useQuery } from "@tanstack/react-query";
import { useId, useRef, useState } from "react";

import { ExternalLinkButton } from "../../shared/features/controls/ExternalLinkButton";
import {
  EXPERIMENTAL_PROVIDER_LABELS,
  EXPERIMENTAL_TARGET_LABELS,
  formatExperimentalAccountHealth,
  formatExperimentalAccountIdentity,
  resolveVerifiedTermsLinks,
  type EffectiveExperimentalPolicy,
  type ExperimentalSubscriptionProvider,
  type ExperimentalSubscriptionTarget,
} from "../../shared/features/experimental-subscriptions";
import type { ManagedAuthAccountSummary } from "../../shared/features/managed-auth";
import { useFeatures } from "../../shared/features/provider";
import { featureKeys } from "../../shared/features/queries";
import { Button } from "../../shared/ui/Button";
import { Dialog } from "../../shared/ui/Dialog";
import type { DialogOriginRef } from "../../shared/ui/dialogOrigin";
import { usePersistentVisibility } from "../../shared/ui/PersistentSurface";
import { Checkbox, InlineNotice } from "../../shared/ui/primitives";
import { FieldFeedback, type Notice } from "./feedback";

export function ExperimentalPolicyNotice({
  policy,
  provider,
  target,
}: {
  policy: Exclude<
    EffectiveExperimentalPolicy,
    "opt_in_with_consent" | "hidden"
  >;
  provider: ExperimentalSubscriptionProvider;
  target: ExperimentalSubscriptionTarget;
}) {
  const providerLabel = EXPERIMENTAL_PROVIDER_LABELS[provider];
  const targetLabel = EXPERIMENTAL_TARGET_LABELS[target];

  if (policy === "paused_by_maintainer") {
    return (
      <InlineNotice tone="warning">
        {providerLabel} 接入 {targetLabel}{" "}
        的实验性订阅当前已由维护者紧急暂停，新绑定与现有转发均已阻断。若此前已启用订阅，可直接使用退出并恢复原配置，或改用官方原生登录
        / API Key。
      </InlineNotice>
    );
  }
  if (policy === "hard_blocked") {
    return (
      <InlineNotice tone="warning">
        {providerLabel} 订阅暂不支持通过本机转发接入 {targetLabel}
        。请改用官方原生登录或 API Key 配置，正式连接不受影响。
      </InlineNotice>
    );
  }
  return (
    <InlineNotice tone="warning">
      {providerLabel} 接入 {targetLabel}{" "}
      的实验性订阅组合尚未开放，已默认关闭。请改用官方原生登录或 API Key 配置。
    </InlineNotice>
  );
}

export function SelectedAccountIdentityCard({
  account,
  target,
}: {
  account: ManagedAuthAccountSummary;
  target: ExperimentalSubscriptionTarget;
}) {
  return (
    <div className="fy-models-status-grid" aria-label="已选账号与目标信息">
      <div className="fy-models-status-item">
        <span>扣费账号（脱敏）</span>
        <strong>{formatExperimentalAccountIdentity(account)}</strong>
      </div>
      <div className="fy-models-status-item">
        <span>账号状态</span>
        <strong>{formatExperimentalAccountHealth(account.health)}</strong>
      </div>
      <div className="fy-models-status-item">
        <span>套餐与额度</span>
        <strong>
          {[account.planSummary, account.quotaSummary]
            .filter(Boolean)
            .join(" · ") || "未返回套餐信息，请自行核对"}
        </strong>
      </div>
      <div className="fy-models-status-item">
        <span>目标软件</span>
        <strong>{EXPERIMENTAL_TARGET_LABELS[target]}</strong>
      </div>
    </div>
  );
}

export interface ExperimentalSubscriptionRiskGateProps {
  open: boolean;
  originRef: DialogOriginRef;
  account: ManagedAuthAccountSummary | null;
  provider: ExperimentalSubscriptionProvider | null;
  target: ExperimentalSubscriptionTarget;
  riskVersion: string | null;
  submitting: boolean;
  errorNotice: Notice | null;
  onCancel: () => void;
  onConfirm: () => void;
}

export function ExperimentalSubscriptionRiskGate({
  open,
  originRef,
  account,
  provider,
  target,
  riskVersion,
  submitting,
  errorNotice,
  onCancel,
  onConfirm,
}: ExperimentalSubscriptionRiskGateProps) {
  const { ports } = useFeatures();
  const visible = usePersistentVisibility();
  const checkboxId = useId();
  const cancelRef = useRef<HTMLButtonElement>(null);
  const [prevOpen, setPrevOpen] = useState(open);
  const [openEpoch, setOpenEpoch] = useState(0);
  if (prevOpen !== open) {
    setPrevOpen(open);
    if (open) {
      setOpenEpoch((epoch) => epoch + 1);
    }
  }
  const scopeKey = `${openEpoch}|${provider ?? ""}|${target}|${account?.accountId ?? ""}|${riskVersion ?? ""}`;
  const [checkedScope, setCheckedScope] = useState<string | null>(null);
  const checked = checkedScope === scopeKey;

  const catalog = useQuery({
    queryKey: featureKeys.agentCatalog,
    queryFn: ports.catalog.get,
    enabled: open && visible && provider !== null,
    retry: false,
    refetchOnWindowFocus: false,
  });
  const { providerTermsLink, targetTermsLink } = resolveVerifiedTermsLinks(
    catalog.data,
    provider,
    target,
  );
  const canConfirm = Boolean(
    checked && !submitting && account && provider && riskVersion,
  );

  return (
    <Dialog
      open={open}
      onOpenChange={(nextOpen) => {
        if (!nextOpen && !submitting) onCancel();
      }}
      originRef={originRef}
      initialFocusRef={cancelRef}
      size="comfortable"
      title="实验性订阅 · 风险确认"
      description="继续前请核对非官方兼容边界、本机转发依赖、扣费身份与服务商条款风险。"
      actions={
        <>
          <Button ref={cancelRef} disabled={submitting} onClick={onCancel}>
            取消
          </Button>
          <Button disabled={!canConfirm} onClick={onConfirm}>
            {submitting ? "确认中…" : "确认风险并继续"}
          </Button>
        </>
      }
    >
      <div className="fy-models-section">
        <InlineNotice tone="warning">
          此方式属于非官方兼容方案，通过 FyAgent
          本机代理转发订阅请求，不承诺厂商官方支持、永久可用、固定额度或账号免受限制。
        </InlineNotice>
        <ul className="fy-models-muted">
          <li>
            后台运行依赖：使用期间请保持 FyAgent
            在后台运行，退出后本机转发会立即停止。
          </li>
          <li>
            条款与账号受限风险：服务商政策可能随时变更，可能触发限流、中断或账号受限。
          </li>
          <li>
            费用与额度不确定：实际调用支持、计费口径与额度消耗均以服务商返回为准。
          </li>
          <li>
            固定范围：仅用于下方核对的单一账号与目标软件，不做多账号轮换或失败切号。
          </li>
        </ul>

        {account && provider ? (
          <div className="fy-models-status-grid" aria-label="扣费身份核对">
            <div className="fy-models-status-item">
              <span>扣费账号（脱敏）</span>
              <strong>{formatExperimentalAccountIdentity(account)}</strong>
            </div>
            <div className="fy-models-status-item">
              <span>订阅来源</span>
              <strong>{EXPERIMENTAL_PROVIDER_LABELS[provider]}</strong>
            </div>
            <div className="fy-models-status-item">
              <span>套餐 / 工作区说明</span>
              <strong>
                {[account.planSummary, account.quotaSummary]
                  .filter(Boolean)
                  .join(" · ") || "未返回套餐信息，请确认当前登录账号"}
              </strong>
            </div>
            <div className="fy-models-status-item">
              <span>目标软件</span>
              <strong>{EXPERIMENTAL_TARGET_LABELS[target]}</strong>
            </div>
          </div>
        ) : null}

        <div className="fy-models-inline-fields">
          {providerTermsLink ? (
            <ExternalLinkButton url={providerTermsLink.url}>
              {providerTermsLink.label} ↗
            </ExternalLinkButton>
          ) : (
            <p className="fy-models-muted">
              服务商官方条款链接暂未登记，继续前请先自行确认对应服务商的最新使用条款。
            </p>
          )}
          {targetTermsLink ? (
            <ExternalLinkButton url={targetTermsLink.url}>
              {targetTermsLink.label} ↗
            </ExternalLinkButton>
          ) : null}
        </div>

        <div className="fy-models-consent-field">
          <label htmlFor={checkboxId} className="fy-models-checkbox-row">
            <Checkbox
              id={checkboxId}
              checked={checked}
              disabled={submitting}
              onCheckedChange={(next) =>
                setCheckedScope(next ? scopeKey : null)
              }
            />
            <span>
              我已了解上述风险，确认上述扣费身份归本人可用，且不涉及禁止转发的企业受限场景
            </span>
          </label>
          {riskVersion ? (
            <p className="fy-models-muted">确认版本：{riskVersion}</p>
          ) : null}
        </div>

        <FieldFeedback notice={errorNotice} />
      </div>
    </Dialog>
  );
}
