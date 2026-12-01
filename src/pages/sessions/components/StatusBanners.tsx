import { Button } from "../../../shared/ui/Button";

import { WarningIcon } from "@phosphor-icons/react/dist/csr/Warning";
import { CheckCircleIcon } from "@phosphor-icons/react/dist/csr/CheckCircle";
import { InfoIcon } from "@phosphor-icons/react/dist/csr/Info";
import { XCircleIcon } from "@phosphor-icons/react/dist/csr/XCircle";
import { ClockIcon } from "@phosphor-icons/react/dist/csr/Clock";
import { ArrowsClockwiseIcon } from "@phosphor-icons/react/dist/csr/ArrowsClockwise";

import {
  PROVIDER_LABELS,
  type RestoreAttempt,
  type RestoreStage,
} from "../../../shared/features/session-migration";
import {
  restoreAttemptFeedback,
  type SessionFailureFeedback,
} from "../failure-feedback";
import { FailureFeedback } from "./FailureFeedback";
import { getProviderOpenGuide } from "../provider-guides";

export interface StatusBannerProps {
  stage?: RestoreStage;
  isIndeterminate?: boolean;
  hasIncompleteTurn?: boolean;
  isCapabilityVerified?: boolean;
  capabilityReason?: string;
  activeAttempt?: RestoreAttempt | null;
  sourceReadError?: string | null;
  structuredError?: SessionFailureFeedback | null;
  failureFeedback?: SessionFailureFeedback;
  onRetrySource?: () => void;
  onReviewRestore?: () => void;
  reviewingAttempts?: boolean;
  onVerifyReadback?: () => void;
  verifyingReadback?: boolean;
  /** Keep ordinary local session dialogue clean by folding historical failure
   * details into the collapsible diagnostics section instead of expanding them
   * above the transcript. */
  compactUnresolvedAttempt?: boolean;
}

const VERIFIED_RESTORE_STAGES: ReadonlySet<RestoreStage> = new Set([
  "nativeReadbackVerified",
  "targetOpened",
  "restartReadbackVerified",
  "nextTurnRequestVerified",
  "nextTurnReplyVerified",
]);

const UNRESOLVED_ATTEMPT_STAGES: ReadonlySet<RestoreStage> = new Set([
  "failed",
  "needsReconciliation",
  "ambiguous",
  "nativeWritePending",
  "packageVerified",
]);

export function StatusBanners({
  stage,
  isIndeterminate,
  hasIncompleteTurn,
  isCapabilityVerified = true,
  capabilityReason,
  activeAttempt,
  sourceReadError,
  structuredError,
  failureFeedback,
  onRetrySource,
  onReviewRestore,
  reviewingAttempts,
  onVerifyReadback,
  verifyingReadback,
  compactUnresolvedAttempt = false,
}: StatusBannerProps) {
  const showSourceReadError = Boolean(sourceReadError);
  const showStructuredError = Boolean(structuredError);
  const showFailureFeedback = Boolean(failureFeedback);
  const showIndeterminate = Boolean(isIndeterminate);
  const showIncompleteTurn = !isIndeterminate && Boolean(hasIncompleteTurn);
  const showCapabilityWarning = !isCapabilityVerified;
  const showNativeWrittenVerifying =
    stage === "nativeWritten" && Boolean(verifyingReadback);
  const showNativeWrittenPending =
    stage === "nativeWritten" && !verifyingReadback && !failureFeedback;
  const showLegacyAttestation = Boolean(activeAttempt?.userAttestation);
  const showVerifiedSuccess =
    stage !== undefined && VERIFIED_RESTORE_STAGES.has(stage);
  const showUnresolvedAttempt = Boolean(
    activeAttempt &&
      UNRESOLVED_ATTEMPT_STAGES.has(activeAttempt.stage) &&
      !(compactUnresolvedAttempt && activeAttempt.stage === "failed"),
  );

  if (
    !showSourceReadError &&
    !showStructuredError &&
    !showFailureFeedback &&
    !showIndeterminate &&
    !showIncompleteTurn &&
    !showCapabilityWarning &&
    !showNativeWrittenVerifying &&
    !showNativeWrittenPending &&
    !showLegacyAttestation &&
    !showVerifiedSuccess &&
    !showUnresolvedAttempt
  ) {
    return null;
  }

  const targetProviderLabel = activeAttempt
    ? (PROVIDER_LABELS[activeAttempt.targetProviderId] ??
      activeAttempt.targetProviderId)
    : null;
  const targetOpenGuide = activeAttempt
    ? getProviderOpenGuide(activeAttempt.targetProviderId)
    : null;

  return (
    <div
      className="fy-session-status-banners"
      role="region"
      aria-label="会话状态与验证提示"
    >
      {/* 0. 真实源读取错误 */}
      {showSourceReadError && (
        <div className="fy-status-banner banner-danger" role="alert">
          <div className="fy-status-banner-icon">
            <XCircleIcon size={20} weight="fill" />
          </div>
          <div className="fy-status-banner-content">
            <div className="fy-status-banner-title">无法读取本地会话内容</div>
            <div className="fy-status-banner-desc">{sourceReadError}</div>
            {onRetrySource && (
              <div className="fy-banner-action-row">
                <Button type="button" onClick={onRetrySource}>
                  重新读取
                </Button>
              </div>
            )}
          </div>
        </div>
      )}

      {/* 0b. 结构化错误提示 */}
      {structuredError && (
        <div>
          <FailureFeedback feedback={structuredError} />
          {onRetrySource && (
            <Button type="button" onClick={onRetrySource}>
              重新读取与提取
            </Button>
          )}
        </div>
      )}
      {failureFeedback && (
        <div className="fy-failure-with-retry">
          <FailureFeedback
            feedback={failureFeedback}
            onReview={onReviewRestore}
            reviewing={reviewingAttempts}
          />
          {stage === "nativeWritten" && onVerifyReadback && (
            <div className="fy-banner-action-row">
              <Button
                type="button"
                className="fy-control-button-subtle"
                disabled={verifyingReadback}
                onClick={onVerifyReadback}
              >
                <ArrowsClockwiseIcon
                  size={14}
                  className={verifyingReadback ? "spinning" : ""}
                />
                <span>{verifyingReadback ? "正在校验…" : "重新校验"}</span>
              </Button>
            </div>
          )}
        </div>
      )}

      {/* 1. 最终答复待判定 */}
      {showIndeterminate && (
        <div className="fy-status-banner banner-danger" role="alert">
          <div className="fy-status-banner-icon">
            <XCircleIcon size={20} weight="fill" />
          </div>
          <div className="fy-status-banner-content">
            <div className="fy-status-banner-title">
              最终答复待判定 · 此来源暂不可导出
            </div>
            <div className="fy-status-banner-desc">
              这段会话中有答复尚未完成或状态不明确，无法可靠确定最终答复原文。请等待答复完成后重新预览。
            </div>
          </div>
        </div>
      )}

      {/* 2. 未完成轮次提示 */}
      {showIncompleteTurn && (
        <div className="fy-status-banner banner-warning" role="status">
          <div className="fy-status-banner-icon">
            <ClockIcon size={20} weight="bold" />
          </div>
          <div className="fy-status-banner-content">
            <div className="fy-status-banner-title">
              包含未完成轮次 · 仅保留用户提示词原文
            </div>
            <div className="fy-status-banner-desc">
              会话中部分轮次未获得模型最终答复。目标软件不会自动代跑旧指令或继续生成，迁移后请在目标客户端中主动发送新消息。
            </div>
          </div>
        </div>
      )}

      {/* 3. 软件恢复支持未验证 */}
      {showCapabilityWarning && (
        <div className="fy-status-banner banner-amber" role="status">
          <div className="fy-status-banner-icon">
            <WarningIcon size={20} weight="bold" />
          </div>
          <div className="fy-status-banner-content">
            <div className="fy-status-banner-title">
              当前版本的恢复能力尚未验证
            </div>
            <div className="fy-status-banner-desc">
              当前无法将会话恢复到这个软件版本
              {capabilityReason ? `（原因: ${capabilityReason}）` : ""}。
              请使用同一软件的已支持版本。
            </div>
          </div>
        </div>
      )}

      {/* 4. 正在自动读回校验 */}
      {showNativeWrittenVerifying && (
        <div className="fy-status-banner banner-pending" role="status">
          <div className="fy-status-banner-icon">
            <ArrowsClockwiseIcon size={20} weight="bold" className="spinning" />
          </div>
          <div className="fy-status-banner-content">
            <div className="fy-status-banner-title">
              正在自动校验目标软件存储…
            </div>
            <div className="fy-status-banner-desc">
              已写入目标软件，正在自动核对本地历史记录，请稍候。
            </div>
          </div>
        </div>
      )}

      {/* 5. 写入目标存储待读回（自动校验未触发或外部记录） */}
      {showNativeWrittenPending && (
        <div className="fy-status-banner banner-warning" role="status">
          <div className="fy-status-banner-icon">
            <CheckCircleIcon size={20} weight="bold" />
          </div>
          <div className="fy-status-banner-content">
            <div className="fy-status-banner-title">
              已写入目标存储 · 待读回验证
            </div>
            <div className="fy-status-banner-desc">
              会话已写入目标软件，正在等待完成历史记录核对。
            </div>
          </div>
        </div>
      )}

      {/* 历史持久化的只读备注（不提供填写表单） */}
      {showLegacyAttestation && activeAttempt?.userAttestation && (
        <div className="fy-user-attestation-notice" role="note">
          <InfoIcon size={14} />
          <span>
            历史备注：已于{" "}
            {new Date(
              activeAttempt.userAttestation.attestedAt,
            ).toLocaleString()}{" "}
            标记手动确认续聊。
          </span>
          {activeAttempt.userAttestation.note && (
            <details>
              <summary>备注详情</summary>
              <div>{activeAttempt.userAttestation.note}</div>
            </details>
          )}
        </div>
      )}

      {/* 6. 恢复并自动读回校验通过 */}
      {showVerifiedSuccess && (
        <div className="fy-status-banner banner-success" role="status">
          <div className="fy-status-banner-icon">
            <CheckCircleIcon size={20} weight="fill" />
          </div>
          <div className="fy-status-banner-content">
            <div className="fy-status-banner-title">
              {targetProviderLabel
                ? `已恢复到 ${targetProviderLabel}`
                : "目标历史核验通过"}
            </div>
            <div className="fy-status-banner-desc">
              {targetOpenGuide
                ? targetOpenGuide.nextStepHint
                : "已确认目标软件中包含完整历史记录，可打开目标软件继续对话。"}
            </div>
          </div>
        </div>
      )}

      {showUnresolvedAttempt && activeAttempt && (
        <div className="fy-status-banner banner-danger" role="alert">
          <div className="fy-status-banner-content">
            <div className="fy-status-banner-title">
              {stage === "needsReconciliation"
                ? "写入结果尚未确认"
                : stage === "ambiguous"
                  ? "恢复状态待确认"
                  : stage === "failed"
                    ? "会话恢复未完成"
                    : "恢复处理中"}
            </div>
            {compactUnresolvedAttempt ? (
              <div className="fy-status-banner-desc">
                详细异常与核对操作已收入下方「高级诊断」。
              </div>
            ) : (
              <>
                <div className="fy-status-banner-desc">
                  <div>阶段：{restoreAttemptFeedback(activeAttempt).phase}</div>
                  {restoreAttemptFeedback(activeAttempt).message && (
                    <div>{restoreAttemptFeedback(activeAttempt).message}</div>
                  )}
                  <div>
                    {restoreAttemptFeedback(activeAttempt).writeSummary}
                  </div>
                  <div>{restoreAttemptFeedback(activeAttempt).nextStep}</div>
                </div>
                {onReviewRestore && (
                  <div className="fy-banner-action-row">
                    <Button
                      type="button"
                      disabled={reviewingAttempts}
                      onClick={onReviewRestore}
                    >
                      {reviewingAttempts ? "正在核对…" : "核对恢复回执"}
                    </Button>
                  </div>
                )}
              </>
            )}
          </div>
        </div>
      )}
    </div>
  );
}
