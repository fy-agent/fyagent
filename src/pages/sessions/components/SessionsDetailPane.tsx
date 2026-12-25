import { InfoIcon } from "@phosphor-icons/react/dist/csr/Info";
import { PlayIcon } from "@phosphor-icons/react/dist/csr/Play";

import { Button } from "../../../shared/ui/Button";
import type { DialogOriginRef } from "../../../shared/ui/dialogOrigin";
import {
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
import { type SessionFailureFeedback } from "../failure-feedback";
import { SessionReader } from "./SessionReader";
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
  loadingDetail: boolean;
  migratableSession: MigratableSession | null;
  sourceReadError: SessionFailureFeedback | null;
  rawMessages: SessionMessage[];
  readbackError: { attemptId: string; feedback: SessionFailureFeedback } | null;
  reviewingAttempts: boolean;
  verifyingReadback: boolean;
  guideOriginRef: DialogOriginRef;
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
  loadingDetail,
  migratableSession,
  sourceReadError,
  rawMessages,
  readbackError,
  reviewingAttempts,
  verifyingReadback,
  guideOriginRef,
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
        <SessionReader
          key={selectedSession.sourcePath ?? selectedSession.sessionId}
          session={selectedSession}
          preview={migratableSession}
          messages={rawMessages}
          loading={loadingDetail}
          readError={sourceReadError}
          retry={onRetrySource}
        >
          {activeAttempt?.stage === "failed" ? (
            <details className="fy-advanced-diagnostics">
              <summary className="fy-advanced-diagnostics-summary">
                <span>上次恢复未完成</span>
              </summary>
              <StatusBanners
                stage={activeAttempt.stage}
                activeAttempt={activeAttempt}
                failureFeedback={activeReadbackFeedback}
                onReviewRestore={() =>
                  onReviewRestoreWithFeedback(activeAttempt)
                }
                reviewingAttempts={reviewingAttempts}
              />
            </details>
          ) : activeAttempt ? (
            <StatusBanners
              stage={activeAttempt.stage}
              activeAttempt={activeAttempt}
              failureFeedback={activeReadbackFeedback}
              onReviewRestore={() => onReviewRestoreWithFeedback(activeAttempt)}
              reviewingAttempts={reviewingAttempts}
              onVerifyReadback={onVerifyReadback}
              verifyingReadback={verifyingReadback}
            />
          ) : null}
        </SessionReader>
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
