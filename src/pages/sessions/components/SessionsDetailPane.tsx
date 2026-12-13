import { DownloadSimpleIcon } from "@phosphor-icons/react/dist/csr/DownloadSimple";
import { FolderSimpleIcon } from "@phosphor-icons/react/dist/csr/FolderSimple";
import { InfoIcon } from "@phosphor-icons/react/dist/csr/Info";
import { PlayIcon } from "@phosphor-icons/react/dist/csr/Play";

import { Button } from "../../../shared/ui/Button";
import type { DialogOriginRef } from "../../../shared/ui/dialogOrigin";
import { SessionUsageStrip } from "../../../shared/features/usage-quota-ui/SessionUsageStrip";
import {
  getSessionExtractionCompatibility,
  PROVIDER_LABELS,
  SUPPORTED_PROVIDER_IDS,
  type SupportedProviderId,
  RESTORE_STAGE_LABELS,
  type LocalProviderProbe,
  type MigratableSession,
  type RestoreAttempt,
  type RestoreStage,
  type SessionMessage,
  type SessionMeta,
} from "../../../shared/features/session-migration";
import {
  restoreAttemptFeedback,
  type SessionFailureFeedback,
} from "../failure-feedback";
import {
  ConversationStream,
  type ConversationTurn,
} from "./ConversationStream";
import { SessionEvidenceDetails } from "./SessionEvidenceDetails";
import { SessionStages } from "./SessionStages";
import { StatusBanners } from "./StatusBanners";

// Examples of the native defaults, never evidence of this user's configured roots.
const DEFAULT_SESSION_LOCATIONS: Record<SupportedProviderId, string> = {
  codex: "~/.codex/sessions、~/.codex/archived_sessions",
  opencode:
    "~/.local/share/opencode/opencode.db、~/.local/share/opencode/storage/session",
  hermes: "macOS ~/.hermes，Windows %LOCALAPPDATA%/hermes",
  gemini: "~/.gemini/tmp/*/chats",
  claude: "~/.claude/projects",
  grokbuild: "~/.grok/sessions、~/.grok/archived_sessions",
  openclaw: "~/.openclaw/agents/*/sessions",
};

export interface SessionsDetailPaneProps {
  sessionListState?: "empty" | "filtered" | "error" | "loading" | "ready";
  viewMode: "sessions" | "attempts";
  selectedSession: SessionMeta | null;
  activeAttempt: RestoreAttempt | null;
  activeProviderProbe: LocalProviderProbe | undefined;
  canOpenTarget: boolean;
  isCapabilityVerified: boolean;
  isProbeError?: boolean;
  capabilityReason?: string;
  targetWorkspace: string;
  sourceRead: "pending" | "available" | "failed";
  loadingDetail: boolean;
  migratableSession: MigratableSession | null;
  sourceReadError: SessionFailureFeedback | null;
  extractionError: SessionFailureFeedback | null;
  hasIndeterminate: boolean;
  hasIncomplete: boolean;
  conversationTurns: ConversationTurn[];
  rawMessages: SessionMessage[];
  readbackError: { attemptId: string; feedback: SessionFailureFeedback } | null;
  reviewingAttempts: boolean;
  verifyingReadback: boolean;
  exportOriginRef?: DialogOriginRef;
  remapOriginRef: DialogOriginRef;
  guideOriginRef: DialogOriginRef;
  onExportCurrent?: () => void;
  onOpenRemap: () => void;
  onOpenGuide: () => void;
  onResumeInTarget: () => void;
  onRetrySource: () => void;
  onReviewRestoreWithFeedback: (attempt: RestoreAttempt | null) => void;
  onVerifyReadback: () => void;
}

export function SessionsDetailPane({
  sessionListState = "ready",
  viewMode,
  selectedSession,
  activeAttempt,
  activeProviderProbe,
  canOpenTarget,
  isCapabilityVerified,
  isProbeError = false,
  capabilityReason,
  targetWorkspace,
  sourceRead,
  loadingDetail,
  migratableSession,
  sourceReadError,
  extractionError,
  hasIndeterminate,
  hasIncomplete,
  conversationTurns,
  rawMessages,
  readbackError,
  reviewingAttempts,
  verifyingReadback,
  exportOriginRef,
  remapOriginRef,
  guideOriginRef,
  onExportCurrent,
  onOpenRemap,
  onOpenGuide,
  onResumeInTarget,
  onRetrySource,
  onReviewRestoreWithFeedback,
  onVerifyReadback,
}: SessionsDetailPaneProps) {
  const activeReadbackFeedback =
    activeAttempt && readbackError?.attemptId === activeAttempt.attemptId
      ? readbackError.feedback
      : undefined;

  const hasUnresolvedActiveAttempt = Boolean(
    activeAttempt &&
      [
        "failed",
        "needsReconciliation",
        "ambiguous",
        "nativeWritePending",
        "packageVerified",
      ].includes(activeAttempt.stage),
  );

  const isAttemptAbnormal = Boolean(
    activeAttempt &&
      (["failed", "needsReconciliation", "ambiguous"].includes(
        activeAttempt.stage,
      ) ||
        (activeAttempt.stage === "nativeWritten" &&
          Boolean(activeAttempt.lastError))),
  );

  const hasAttemptDiagnosticAlert = Boolean(
    activeReadbackFeedback || isProbeError || isAttemptAbnormal,
  );

  const hasSessionDiagnosticAlert = Boolean(
    sourceReadError || extractionError || hasAttemptDiagnosticAlert,
  );

  const unresolvedAttemptFeedback =
    !activeReadbackFeedback && hasUnresolvedActiveAttempt && activeAttempt
      ? restoreAttemptFeedback(activeAttempt)
      : null;

  const extractionCompatibility =
    getSessionExtractionCompatibility(migratableSession);

  return (
    <main className="fy-sessions-detail-pane" aria-label="会话详情">
      {viewMode === "attempts" && activeAttempt ? (
        <div className="fy-attempt-detail-view">
          <div className="fy-sessions-detail-header">
            <div className="fy-detail-top-row">
              <div className="fy-detail-title-group">
                <h2 className="fy-detail-title">
                  恢复记录：
                  {PROVIDER_LABELS[activeAttempt.targetProviderId] ??
                    activeAttempt.targetProviderId}
                </h2>
                <div className="fy-detail-meta-tags">
                  <span className="fy-session-item-provider-tag">
                    {PROVIDER_LABELS[activeAttempt.targetProviderId] ??
                      activeAttempt.targetProviderId}
                  </span>
                  <span>
                    状态：
                    {RESTORE_STAGE_LABELS[
                      activeAttempt.stage as RestoreStage
                    ] ?? activeAttempt.stage}
                  </span>
                  <span>•</span>
                  <span>
                    创建于: {new Date(activeAttempt.createdAt).toLocaleString()}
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
              <span
                style={{
                  color: "var(--fy-text-tertiary)",
                  fontWeight: 550,
                  whiteSpace: "nowrap",
                }}
              >
                目标工作区路径:
              </span>
              <span className="fy-workspace-path">
                {activeAttempt.targetWorkspace}
              </span>
            </div>
          </div>

          <div className="fy-sessions-stream-container">
            <StatusBanners
              stage={activeAttempt.stage}
              activeAttempt={activeAttempt}
              failureFeedback={activeReadbackFeedback}
              onReviewRestore={() => onReviewRestoreWithFeedback(activeAttempt)}
              reviewingAttempts={reviewingAttempts}
              isCapabilityVerified={isCapabilityVerified}
              capabilityReason={capabilityReason}
              onVerifyReadback={onVerifyReadback}
              verifyingReadback={verifyingReadback}
            />

            <details className="fy-advanced-diagnostics">
              <summary className="fy-advanced-diagnostics-summary">
                <span>高级诊断</span>
                {hasAttemptDiagnosticAlert && (
                  <span className="fy-diagnostics-badge">存在异常</span>
                )}
              </summary>
              <div className="fy-advanced-diagnostics-body">
                <SessionStages
                  probe={activeProviderProbe}
                  attempt={activeAttempt}
                />
                <SessionEvidenceDetails attempt={activeAttempt} embedded />
              </div>
            </details>
          </div>

          <footer className="fy-sessions-bottom-bar">
            <div className="fy-bottom-info">
              <span>可在上方「高级诊断」中查看导入核对与标识详情。</span>
            </div>
            <div className="fy-bottom-actions">
              <Button dialogOriginRef={guideOriginRef} onClick={onOpenGuide}>
                <InfoIcon size={16} />
                <span>查看启动说明</span>
              </Button>
            </div>
          </footer>
        </div>
      ) : viewMode === "sessions" && selectedSession ? (
        <>
          <div className="fy-sessions-detail-header">
            <div className="fy-detail-top-row">
              <div className="fy-detail-title-group">
                <h2 className="fy-detail-title">
                  {selectedSession.title ||
                    selectedSession.summary ||
                    "未命名会话"}
                </h2>
                <div className="fy-detail-meta-tags">
                  <span className="fy-session-item-provider-tag">
                    {PROVIDER_LABELS[selectedSession.providerId] ??
                      selectedSession.providerId}
                  </span>
                  {extractionCompatibility.mode === "tolerant" &&
                    extractionCompatibility.badgeText && (
                      <span
                        className="fy-session-item-provider-tag"
                        title={extractionCompatibility.detailHint}
                        style={{
                          color: "var(--fy-text-secondary)",
                          textTransform: "none",
                        }}
                      >
                        {extractionCompatibility.badgeText}
                      </span>
                    )}
                  <span>
                    共{" "}
                    {conversationTurns.length > 0
                      ? `${conversationTurns.length} 轮问答`
                      : `${rawMessages.length} 条原始消息`}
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
                  <span>绑定本机目录</span>
                </Button>
                {onExportCurrent && (
                  <Button
                    dialogOriginRef={exportOriginRef}
                    onClick={onExportCurrent}
                  >
                    <DownloadSimpleIcon size={16} />
                    <span>导出会话</span>
                  </Button>
                )}
                <Button
                  className="fy-control-button-primary"
                  disabled={!canOpenTarget}
                  onClick={onResumeInTarget}
                >
                  <PlayIcon size={14} weight="fill" />
                  <span>
                    {activeAttempt ? "打开目标会话" : "查看目标启动说明"}
                  </span>
                </Button>
              </div>
            </div>

            <div className="fy-workspace-bar">
              <div
                style={{
                  display: "flex",
                  alignItems: "center",
                  gap: "8px",
                  overflow: "hidden",
                }}
              >
                <span
                  style={{
                    color: "var(--fy-text-tertiary)",
                    fontWeight: 550,
                    whiteSpace: "nowrap",
                  }}
                >
                  目标本地工作区:
                </span>
                <span className="fy-workspace-path">
                  {targetWorkspace || "尚未指定本地工程目录"}
                </span>
              </div>
              {migratableSession?.workspaceLabel && (
                <span
                  style={{
                    fontSize: "11px",
                    padding: "1px 6px",
                    borderRadius: "4px",
                    background: "var(--fy-surface-inset)",
                    color: "var(--fy-text-tertiary)",
                  }}
                >
                  原标签: {migratableSession.workspaceLabel}
                </span>
              )}
              <span className="fy-workspace-fidelity-hint">
                （对话正文内的历史路径与代码保持原文不变）
              </span>
            </div>
            <SessionUsageStrip
              appType={selectedSession.providerId}
              sessionId={selectedSession.sessionId}
            />
          </div>

          <div className="fy-sessions-stream-container">
            <StatusBanners
              stage={activeAttempt?.stage}
              isIndeterminate={hasIndeterminate}
              hasIncompleteTurn={hasIncomplete}
              isCapabilityVerified={
                Boolean(activeAttempt) || isProbeError
                  ? isCapabilityVerified
                  : true
              }
              capabilityReason={capabilityReason}
              activeAttempt={activeAttempt}
              sourceReadError={
                sourceRead === "failed"
                  ? (sourceReadError?.message ?? "无法读取本地会话内容")
                  : null
              }
              onRetrySource={onRetrySource}
              failureFeedback={activeReadbackFeedback}
              onReviewRestore={() => onReviewRestoreWithFeedback(activeAttempt)}
              reviewingAttempts={reviewingAttempts}
              onVerifyReadback={onVerifyReadback}
              verifyingReadback={verifyingReadback}
              compactUnresolvedAttempt
            />

            {loadingDetail ? (
              <div
                style={{
                  padding: "32px",
                  textAlign: "center",
                  color: "var(--fy-text-tertiary)",
                }}
              >
                正在读取会话问答流…
              </div>
            ) : (
              <ConversationStream
                turns={conversationTurns}
                rawMessages={rawMessages}
                isRawFallback={!migratableSession}
              />
            )}

            <details className="fy-advanced-diagnostics">
              <summary className="fy-advanced-diagnostics-summary">
                <span>高级诊断</span>
                {hasSessionDiagnosticAlert && (
                  <span className="fy-diagnostics-badge">存在异常</span>
                )}
              </summary>
              <div className="fy-advanced-diagnostics-body">
                {extractionError && (
                  <div className="fy-diagnostic-note">
                    <strong>{extractionError.phase}</strong>：
                    {extractionError.message}
                    <div className="fy-banner-action-row">
                      <Button type="button" onClick={onRetrySource}>
                        重新读取与提取
                      </Button>
                    </div>
                  </div>
                )}
                {unresolvedAttemptFeedback && activeAttempt && (
                  <div className="fy-diagnostic-note">
                    <strong>
                      {activeAttempt.stage === "needsReconciliation"
                        ? "写入结果待核对"
                        : activeAttempt.stage === "ambiguous"
                          ? "恢复状态待确认"
                          : activeAttempt.stage === "failed"
                            ? "历史恢复未完成"
                            : "恢复处理中"}
                    </strong>
                    <div>阶段：{unresolvedAttemptFeedback.phase}</div>
                    {unresolvedAttemptFeedback.message && (
                      <div>{unresolvedAttemptFeedback.message}</div>
                    )}
                    <div>{unresolvedAttemptFeedback.writeSummary}</div>
                    <div>{unresolvedAttemptFeedback.nextStep}</div>
                    <div className="fy-banner-action-row">
                      <Button
                        type="button"
                        disabled={reviewingAttempts}
                        onClick={() =>
                          onReviewRestoreWithFeedback(activeAttempt)
                        }
                      >
                        {reviewingAttempts ? "正在核对…" : "重新核对导入结果"}
                      </Button>
                    </div>
                  </div>
                )}
                <SessionStages
                  sourceRead={sourceRead}
                  extraction={
                    loadingDetail
                      ? "pending"
                      : migratableSession
                        ? "available"
                        : "unavailable"
                  }
                  probe={activeProviderProbe}
                  attempt={activeAttempt}
                />
                <SessionEvidenceDetails
                  session={selectedSession}
                  preview={migratableSession}
                  attempt={activeAttempt}
                  embedded
                />
              </div>
            </details>
          </div>

          <footer className="fy-sessions-bottom-bar">
            <div className="fy-bottom-info">
              <span>
                导出保留用户提问与最终答复原文，不包含工具日志、思考过程及工作区文件。
              </span>
            </div>
            <div className="fy-bottom-actions">
              <Button dialogOriginRef={guideOriginRef} onClick={onOpenGuide}>
                <InfoIcon size={16} />
                <span>查看启动说明</span>
              </Button>
            </div>
          </footer>
        </>
      ) : viewMode === "sessions" && sessionListState === "empty" ? (
        <section
          className="fy-sessions-empty-state fy-sessions-locations"
          aria-label="默认扫描位置"
        >
          <h2>默认扫描位置</h2>
          <p>
            如果使用了自定义目录，实际扫描位置可能不同。在软件中保存对话后，可重新扫描。
          </p>
          <dl>
            {SUPPORTED_PROVIDER_IDS.map((id) => (
              <div key={id}>
                <dt>{PROVIDER_LABELS[id]}</dt>
                <dd>
                  <code>{DEFAULT_SESSION_LOCATIONS[id]}</code>
                </dd>
              </div>
            ))}
          </dl>
        </section>
      ) : (
        <div className="fy-sessions-empty-state">
          {viewMode === "attempts"
            ? "导入会话包后，可在这里查看恢复详情。"
            : sessionListState === "filtered"
              ? "切换软件或清除搜索词后再试。"
              : sessionListState === "loading"
                ? "扫描完成后可查看会话内容。"
                : sessionListState === "error"
                  ? "请重新扫描，或导入已有会话包。"
                  : "请从左侧选择一个会话以查看内容。"}
        </div>
      )}
    </main>
  );
}
