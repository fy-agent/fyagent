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
}: {
  session?: SessionMeta;
  preview?: MigratableSession | null;
  attempt?: RestoreAttempt | null;
}) {
  return (
    <details className="fy-session-evidence-details">
      <summary>诊断详情</summary>
      <div className="fy-summary-details">
        {session && <div>源会话 ID：{session.sessionId}</div>}
        {preview && (
          <>
            <div>来源 ID：{preview.origin.originId}</div>
            <div>快照 ID：{preview.snapshotId}</div>
            <div>提取规则：{preview.extraction.ruleId}</div>
          </>
        )}
        {attempt && (
          <>
            <div>恢复记录 ID：{attempt.attemptId}</div>
            <div>目标会话 ID：{attempt.targetNativeId || "待分配"}</div>
            <div>当前状态：{RESTORE_STAGE_LABELS[attempt.stage]}</div>
          </>
        )}
      </div>
    </details>
  );
}
