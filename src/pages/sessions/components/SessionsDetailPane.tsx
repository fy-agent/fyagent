import { FolderSimpleIcon } from "@phosphor-icons/react/dist/csr/FolderSimple";
import { InfoIcon } from "@phosphor-icons/react/dist/csr/Info";
import { PlayIcon } from "@phosphor-icons/react/dist/csr/Play";

import { Button } from "../../../shared/ui/Button";
import type { DialogOriginRef } from "../../../shared/ui/dialogOrigin";
import {
  PROVIDER_LABELS,
  RESTORE_STAGE_LABELS,
  type LocalProviderProbe,
  type MigratableSession,
  type RestoreAttempt,
  type RestoreStage,
  type SessionMessage,
  type SessionMeta,
} from "../../../shared/features/session-migration";
import type { SessionFailureFeedback } from "../failure-feedback";
import {
  ConversationStream,
  type ConversationTurn,
} from "./ConversationStream";
import { SessionEvidenceDetails } from "./SessionEvidenceDetails";
import { SessionStages } from "./SessionStages";
import { StatusBanners } from "./StatusBanners";

export interface SessionsDetailPaneProps {
  viewMode: "sessions" | "attempts";
  selectedSession: SessionMeta | null;
  activeAttempt: RestoreAttempt | null;
  activeProviderProbe: LocalProviderProbe | undefined;
  canOpenTarget: boolean;
  isCapabilityVerified: boolean;
  capabilityReason?: string;
  targetWorkspace: string;
  sourceRead: "pending" | "available" | "failed";
  loadingDetail: boolean;
  migratableSession: MigratableSession | null;
  structuredError: SessionFailureFeedback | null;
  hasIndeterminate: boolean;
  hasIncomplete: boolean;
  conversationTurns: ConversationTurn[];
  rawMessages: SessionMessage[];
  readbackError: { attemptId: string; feedback: SessionFailureFeedback } | null;
  reviewingAttempts: boolean;
  verifyingReadback: boolean;
  remapOriginRef: DialogOriginRef;
  guideOriginRef: DialogOriginRef;
  onOpenRemap: () => void;
  onOpenGuide: () => void;
  onResumeInTarget: () => void;
  onRetrySource: () => void;
  onReviewRestoreWithFeedback: (attempt: RestoreAttempt | null) => void;
  onVerifyReadback: () => void;
}

const EXTRACTION_SOFT_CODES = new Set([
  "extractionRuleUnavailable",
  "extractionRuleVersionMismatch",
  "finalAnswerIndeterminate",
  "runtimeInjectionUnclassified",
]);

export function SessionsDetailPane({
  viewMode,
  selectedSession,
  activeAttempt,
  activeProviderProbe,
  canOpenTarget,
  isCapabilityVerified,
  capabilityReason,
  targetWorkspace,
  sourceRead,
  loadingDetail,
  migratableSession,
  structuredError,
  hasIndeterminate,
  hasIncomplete,
  conversationTurns,
  rawMessages,
  readbackError,
  reviewingAttempts,
  verifyingReadback,
  remapOriginRef,
  guideOriginRef,
  onOpenRemap,
  onOpenGuide,
  onResumeInTarget,
  onRetrySource,
  onReviewRestoreWithFeedback,
  onVerifyReadback,
}: SessionsDetailPaneProps) {
  const showHardSourceError =
    structuredError !== null &&
    (sourceRead === "failed" ||
      rawMessages.length === 0 ||
      !EXTRACTION_SOFT_CODES.has(structuredError.code ?? ""));

  return (
    <main className="fy-sessions-detail-pane" aria-label="会话详情">
      {viewMode === "attempts" && activeAttempt ? (
        <div className="fy-attempt-detail-view">
          <div className="fy-sessions-detail-header">
            <div className="fy-detail-top-row">
              <div className="fy-detail-title-group">
                <h1 className="fy-detail-title">
                  恢复记录：
                  {PROVIDER_LABELS[activeAttempt.targetProviderId] ??
                    activeAttempt.targetProviderId}
                </h1>
                <div className="fy-detail-meta-tags">
                  <span className="fy-session-item-provider-tag">
                    {PROVIDER_LABELS[activeAttempt.targetProviderId] ??
                      activeAttempt.targetProviderId}
                  </span>
                  <span>
                    {RESTORE_STAGE_LABELS[
                      activeAttempt.stage as RestoreStage
                    ] ?? activeAttempt.stage}
                  </span>
                  <span>•</span>
                  <span>
                    {new Date(activeAttempt.createdAt).toLocaleString()}
                  </span>
                </div>
              </div>

              <div className="fy-detail-actions">
                <Button
                  className="fy-control-button-primary"
                  disabled={!canOpenTarget}
                  onClick={onResumeInTarget}
                >
                  <PlayIcon size={14} weight="fill" />
                  <span>打开目标会话</span>
                </Button>
              </div>
            </div>

            <div className="fy-workspace-bar">
              <span className="fy-workspace-label">工作区：</span>
              <span className="fy-workspace-path">
                {activeAttempt.targetWorkspace || "默认"}
              </span>
            </div>
          </div>

          <div className="fy-sessions-stream-container">
            <StatusBanners
              stage={activeAttempt.stage}
              activeAttempt={activeAttempt}
              failureFeedback={
                readbackError?.attemptId === activeAttempt.attemptId
                  ? readbackError.feedback
                  : undefined
              }
              onReviewRestore={() => onReviewRestoreWithFeedback(activeAttempt)}
              reviewingAttempts={reviewingAttempts}
              isCapabilityVerified={isCapabilityVerified}
              capabilityReason={capabilityReason}
              onVerifyReadback={onVerifyReadback}
              verifyingReadback={verifyingReadback}
            />

            <details className="fy-session-evidence-details">
              <summary>诊断与验证详情</summary>
              <SessionStages
                probe={activeProviderProbe}
                attempt={activeAttempt}
              />
              <SessionEvidenceDetails attempt={activeAttempt} />
            </details>
          </div>

          <footer className="fy-sessions-bottom-bar">
            <div className="fy-bottom-info" />
            <div className="fy-bottom-actions">
              <Button dialogOriginRef={guideOriginRef} onClick={onOpenGuide}>
                <InfoIcon size={16} />
                <span>查看启动说明</span>
              </Button>
            </div>
          </footer>
        </div>
      ) : selectedSession ? (
        <>
          <div className="fy-sessions-detail-header">
            <div className="fy-detail-top-row">
              <div className="fy-detail-title-group">
                <h1 className="fy-detail-title">
                  {selectedSession.title ||
                    selectedSession.summary ||
                    "未命名会话"}
                </h1>
                <div className="fy-detail-meta-tags">
                  <span className="fy-session-item-provider-tag">
                    {PROVIDER_LABELS[selectedSession.providerId] ??
                      selectedSession.providerId}
                  </span>
                  <span>
                    共{" "}
                    {conversationTurns.length > 0
                      ? `${conversationTurns.length} 轮问答`
                      : `${rawMessages.length} 条消息`}
                  </span>
                  {selectedSession.lastActiveAt && (
                    <>
                      <span>•</span>
                      <span>
                        {new Date(
                          selectedSession.lastActiveAt,
                        ).toLocaleString()}
                      </span>
                    </>
                  )}
                </div>
              </div>

              <div className="fy-detail-actions">
                <Button dialogOriginRef={remapOriginRef} onClick={onOpenRemap}>
                  <FolderSimpleIcon size={16} />
                  <span>绑定目录</span>
                </Button>
                <Button
                  className="fy-control-button-primary"
                  disabled={!canOpenTarget}
                  onClick={onResumeInTarget}
                >
                  <PlayIcon size={14} weight="fill" />
                  <span>{activeAttempt ? "打开目标会话" : "查看启动说明"}</span>
                </Button>
              </div>
            </div>

            <div className="fy-workspace-bar">
              <div className="fy-workspace-bar-main">
                <span className="fy-workspace-label">工作区：</span>
                <span className="fy-workspace-path">
                  {targetWorkspace || "未指定本地目录"}
                </span>
              </div>
              {migratableSession?.workspaceLabel && (
                <span className="fy-workspace-origin-tag">
                  原标签: {migratableSession.workspaceLabel}
                </span>
              )}
            </div>
          </div>

          <div className="fy-sessions-stream-container">
            <StatusBanners
              stage={activeAttempt?.stage}
              isIndeterminate={hasIndeterminate}
              hasIncompleteTurn={hasIncomplete}
              isCapabilityVerified={
                activeAttempt ||
                activeProviderProbe?.reasonCode === "probeUnavailable" ||
                activeProviderProbe?.reasonCode === "probe_error"
                  ? isCapabilityVerified
                  : true
              }
              capabilityReason={capabilityReason}
              activeAttempt={activeAttempt}
              structuredError={showHardSourceError ? structuredError : null}
              onRetrySource={onRetrySource}
              failureFeedback={
                readbackError?.attemptId === activeAttempt?.attemptId
                  ? readbackError?.feedback
                  : undefined
              }
              onReviewRestore={() => onReviewRestoreWithFeedback(activeAttempt)}
              reviewingAttempts={reviewingAttempts}
              onVerifyReadback={onVerifyReadback}
              verifyingReadback={verifyingReadback}
            />

            {loadingDetail ? (
              <div
                style={{
                  padding: "32px",
                  textAlign: "center",
                  color: "var(--fy-text-tertiary)",
                }}
              >
                正在读取会话内容…
              </div>
            ) : (
              <ConversationStream
                turns={conversationTurns}
                rawMessages={rawMessages}
                isRawFallback={!migratableSession}
              />
            )}
          </div>

          {(migratableSession || activeAttempt) && (
            <footer className="fy-sessions-bottom-bar">
              <div className="fy-bottom-info">
                <SessionEvidenceDetails
                  session={selectedSession}
                  preview={migratableSession}
                  attempt={activeAttempt}
                />
              </div>
              {activeAttempt && (
                <div className="fy-bottom-actions">
                  <Button
                    dialogOriginRef={guideOriginRef}
                    onClick={onOpenGuide}
                  >
                    <InfoIcon size={16} />
                    <span>查看启动说明</span>
                  </Button>
                </div>
              )}
            </footer>
          )}
        </>
      ) : (
        <div className="fy-sessions-empty-state">
          请从左侧选择一个会话查看内容
        </div>
      )}
    </main>
  );
}
