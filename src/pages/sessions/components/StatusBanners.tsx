import { Button } from "../../../shared/ui/Button";

import { WarningIcon } from "@phosphor-icons/react/dist/csr/Warning";
import { CheckCircleIcon } from "@phosphor-icons/react/dist/csr/CheckCircle";
import { XCircleIcon } from "@phosphor-icons/react/dist/csr/XCircle";
import { ClockIcon } from "@phosphor-icons/react/dist/csr/Clock";
import { ArrowsClockwiseIcon } from "@phosphor-icons/react/dist/csr/ArrowsClockwise";

import {
  type RestoreAttempt,
  type RestoreStage,
} from "../../../shared/features/session-migration";
import {
  restoreAttemptFeedback,
  type SessionFailureFeedback,
} from "../failure-feedback";
import { FailureFeedback } from "./FailureFeedback";

export interface StatusBannerProps {
  stage?: RestoreStage;
  isIndeterminate?: boolean;
  hasIncompleteTurn?: boolean;
  isCapabilityVerified?: boolean;
  capabilityReason?: string;
  activeAttempt?: RestoreAttempt | null;
  structuredError?: SessionFailureFeedback | null;
  failureFeedback?: SessionFailureFeedback;
  onRetrySource?: () => void;
  onReviewRestore?: () => void;
  reviewingAttempts?: boolean;
  onVerifyReadback?: () => void;
  verifyingReadback?: boolean;
}

export function StatusBanners({
  stage,
  isIndeterminate,
  hasIncompleteTurn,
  isCapabilityVerified = true,
  capabilityReason,
  activeAttempt,
  structuredError,
  failureFeedback,
  onRetrySource,
  onReviewRestore,
  reviewingAttempts,
  onVerifyReadback,
  verifyingReadback,
}: StatusBannerProps) {
  const showFailedAttempt =
    activeAttempt &&
    [
      "failed",
      "needsReconciliation",
      "ambiguous",
      "nativeWritePending",
      "packageVerified",
    ].includes(activeAttempt.stage);

  const hasAnyBanner =
    Boolean(structuredError) ||
    Boolean(failureFeedback) ||
    Boolean(isIndeterminate) ||
    Boolean(!isIndeterminate && hasIncompleteTurn) ||
    !isCapabilityVerified ||
    stage === "nativeWritten" ||
    stage === "nativeReadbackVerified" ||
    Boolean(showFailedAttempt);

  if (!hasAnyBanner) {
    return null;
  }

  return (
    <div
      className="fy-session-status-banners"
      role="region"
      aria-label="会话状态提示"
    >
      {structuredError && (
        <div>
          <FailureFeedback feedback={structuredError} />
          {onRetrySource && (
            <Button type="button" onClick={onRetrySource}>
              重试读取
            </Button>
          )}
        </div>
      )}
      {failureFeedback && (
        <FailureFeedback
          feedback={failureFeedback}
          onReview={onReviewRestore}
          reviewing={reviewingAttempts}
        />
      )}

      {isIndeterminate && (
        <div className="fy-status-banner banner-danger" role="alert">
          <div className="fy-status-banner-icon">
            <XCircleIcon size={20} weight="fill" />
          </div>
          <div className="fy-status-banner-content">
            <div className="fy-status-banner-title">
              包含未结束的回复，暂不可导出
            </div>
            <div className="fy-status-banner-desc">
              请等待该轮对话完成后再尝试导出迁移包。
            </div>
          </div>
        </div>
      )}

      {!isIndeterminate && hasIncompleteTurn && (
        <div className="fy-status-banner banner-warning" role="status">
          <div className="fy-status-banner-icon">
            <ClockIcon size={20} weight="bold" />
          </div>
          <div className="fy-status-banner-content">
            <div className="fy-status-banner-title">包含未完成轮次</div>
            <div className="fy-status-banner-desc">
              部分提问尚未收到回复，导出时将保留提问原文。
            </div>
          </div>
        </div>
      )}

      {!isCapabilityVerified && (
        <div className="fy-status-banner banner-amber" role="status">
          <div className="fy-status-banner-icon">
            <WarningIcon size={20} weight="bold" />
          </div>
          <div className="fy-status-banner-content">
            <div className="fy-status-banner-title">
              当前版本的恢复能力暂不支持
            </div>
            <div className="fy-status-banner-desc">
              无法直接写入此版本客户端
              {capabilityReason ? `（${capabilityReason}）` : ""}。
            </div>
          </div>
        </div>
      )}

      {stage === "nativeWritten" && (
        <div className="fy-status-banner banner-warning" role="status">
          <div className="fy-status-banner-icon">
            <CheckCircleIcon size={20} weight="bold" />
          </div>
          <div className="fy-status-banner-content">
            <div className="fy-status-banner-title">已写入，待校验</div>
            <div className="fy-status-banner-desc">
              尚未确认目标软件已识别该会话，可点击重新校验。
            </div>
            {onVerifyReadback && (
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
        </div>
      )}

      {stage === "nativeReadbackVerified" && (
        <div className="fy-status-banner banner-success" role="status">
          <div className="fy-status-banner-icon">
            <CheckCircleIcon size={20} weight="fill" />
          </div>
          <div className="fy-status-banner-content">
            <div className="fy-status-banner-title">会话已恢复</div>
            <div className="fy-status-banner-desc">
              已确认目标软件可读取这段历史，打开软件即可继续对话。
            </div>
          </div>
        </div>
      )}

      {showFailedAttempt && activeAttempt && (
        <div className="fy-status-banner banner-danger" role="alert">
          <div className="fy-status-banner-content">
            <div className="fy-status-banner-title">
              {stage === "needsReconciliation"
                ? "写入结果待核对"
                : stage === "ambiguous"
                  ? "恢复状态待确认"
                  : stage === "failed"
                    ? "会话恢复未完成"
                    : "恢复处理中"}
            </div>
            <div className="fy-status-banner-desc">
              <div>{restoreAttemptFeedback(activeAttempt).message}</div>
              <div>{restoreAttemptFeedback(activeAttempt).writeSummary}</div>
              <div>{restoreAttemptFeedback(activeAttempt).nextStep}</div>
            </div>
            {onReviewRestore && (
              <div className="fy-banner-action-row">
                <Button
                  type="button"
                  disabled={reviewingAttempts}
                  onClick={onReviewRestore}
                >
                  {reviewingAttempts ? "正在核对…" : "刷新恢复状态"}
                </Button>
              </div>
            )}
          </div>
        </div>
      )}
    </div>
  );
}
