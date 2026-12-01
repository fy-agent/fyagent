import type {
  MigratableSession,
  RestoreAttempt,
  SessionMeta,
} from "../../../shared/features/session-migration";
import { RESTORE_STAGE_LABELS } from "../../../shared/features/session-migration";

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
  const body = (
    <div className="fy-summary-details">
      {session && <div>源会话 ID：{session.sessionId}</div>}
      {preview && (
        <>
          <div>来源 ID：{preview.origin.originId}</div>
          <div>快照 ID：{preview.snapshotId}</div>
          <div>内容 digest：{preview.contentDigest}</div>
          <div>提取规则：{preview.extraction.ruleId}</div>
        </>
      )}
      {attempt && (
        <>
          <div>恢复尝试 ID：{attempt.attemptId}</div>
          <div>来源 ID：{attempt.origin.originId}</div>
          <div>快照 ID：{attempt.snapshotId}</div>
          <div>内容 digest：{attempt.contentDigest}</div>
          <div>目标原生 ID：{attempt.targetNativeId || "待分配"}</div>
          <div>系统回执阶段：{RESTORE_STAGE_LABELS[attempt.stage]}</div>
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
