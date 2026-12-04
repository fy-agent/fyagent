import type {
  MigratableSession,
  RestoreAttempt,
  SessionMeta,
} from "../../../shared/features/session-migration";
import {
  getSessionExtractionCompatibility,
  RESTORE_STAGE_LABELS,
} from "../../../shared/features/session-migration";

export function SessionEvidenceDetails({
  session,
  preview,
  attempt,
  embedded = false,
}: {
  session?: SessionMeta;
  preview?: MigratableSession | null;
  attempt?: RestoreAttempt | null;
  embedded?: boolean;
}) {
  const compatibility = getSessionExtractionCompatibility(preview);
  const body = (
    <div className="fy-summary-details">
      {session && <div>源会话 ID：{session.sessionId}</div>}
      {preview && (
        <>
          <div>来源 ID：{preview.origin.originId}</div>
          <div>快照 ID：{preview.snapshotId}</div>
          <div>内容 digest：{preview.contentDigest}</div>
          <div>提取规则：{preview.extraction.ruleId}</div>
          {preview.origin.cliVersion && (
            <div>来源 CLI 版本：{preview.origin.cliVersion}</div>
          )}
          {compatibility.mode === "tolerant" && compatibility.badgeText && (
            <div>兼容提取标记：{compatibility.badgeText}</div>
          )}
        </>
      )}
      {attempt && (
        <>
          <div>恢复尝试 ID：{attempt.attemptId}</div>
          <div>来源 ID：{attempt.origin.originId}</div>
          <div>快照 ID：{attempt.snapshotId}</div>
          <div>内容 digest：{attempt.contentDigest}</div>
          <div>目标原生 ID：{attempt.targetNativeId || "待分配"}</div>
          <div>导入结果状态：{RESTORE_STAGE_LABELS[attempt.stage]}</div>
          {attempt.userAttestation?.note?.trim() ? (
            <div>历史备注：{attempt.userAttestation.note}</div>
          ) : null}
        </>
      )}
    </div>
  );

  if (embedded) {
    return <div className="fy-session-evidence-embedded">{body}</div>;
  }

  return (
    <details className="fy-session-evidence-details">
      <summary>高级诊断</summary>
      {body}
    </details>
  );
}
