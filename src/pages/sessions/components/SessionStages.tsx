import type {
  LocalProviderProbe,
  RestoreAttempt,
} from "../../../shared/features/session-migration";
import { restoreAttemptFeedback } from "../failure-feedback";
import {
  isProviderRestoreSupported,
  RESTORE_STAGE_LABELS,
} from "../../../shared/features/session-migration";

export function SessionStages({
  sourceRead,
  extraction,
  probe,
  attempt,
}: {
  sourceRead?: "pending" | "available" | "failed";
  extraction?: "pending" | "available" | "unavailable";
  probe?: LocalProviderProbe;
  attempt?: RestoreAttempt | null;
}) {
  const writer = isProviderRestoreSupported(probe);
  const stage = attempt?.stage;
  const targetWritten =
    stage !== undefined &&
    [
      "nativeWritten",
      "nativeReadbackVerified",
      "targetOpened",
      "restartReadbackVerified",
      "nextTurnRequestVerified",
      "nextTurnReplyVerified",
    ].includes(stage);
  const targetReadback =
    stage !== undefined &&
    [
      "nativeReadbackVerified",
      "targetOpened",
      "restartReadbackVerified",
      "nextTurnRequestVerified",
      "nextTurnReplyVerified",
    ].includes(stage);
  // Only persisted system stages count. A user claim never advances a fact.
  const nativeLoop =
    stage === "nextTurnReplyVerified"
      ? "系统已验证真实模型回复"
      : stage === "nextTurnRequestVerified"
        ? "系统已验证下一轮请求；真实回复尚未核验"
        : stage === "restartReadbackVerified"
          ? "已核对重启后的本地历史，尚未检查下一轮请求和回复"
          : stage === "targetOpened"
            ? "已记录打开目标软件；重启与续聊尚未核验"
            : "尚未核对软件能否打开、重启后能否查看历史和继续对话";
  return (
    <div
      className="fy-status-banner banner-info"
      role="region"
      aria-label="会话能力与恢复阶段"
    >
      <div className="fy-status-banner-content">
        <dl>
          {sourceRead && (
            <>
              <dt>源读取</dt>
              <dd>
                {sourceRead === "available"
                  ? "原文已读取"
                  : sourceRead === "failed"
                    ? "读取失败"
                    : "正在读取"}
              </dd>
              <dt>提取与导出</dt>
              <dd>
                {extraction === "available"
                  ? "问答预览可用，导出时核验所选会话"
                  : extraction === "unavailable"
                    ? "提取不可用；可用原文仍可查看"
                    : "等待提取预览"}
              </dd>
            </>
          )}
          <dt>目标写入能力</dt>
          <dd>
            {writer.supported
              ? "本机版本支持写入恢复"
              : "本机写入能力待核验或暂不支持"}
            {probe?.detectedVersion ? `（${probe.detectedVersion}）` : ""}
          </dd>
          <dt>包导入</dt>
          <dd>{attempt ? "迁移包已校验" : "暂无导入记录"}</dd>
          <dt>目标写入</dt>
          <dd>
            {targetWritten
              ? "系统已确认写入目标存储"
              : attempt
                ? restoreAttemptFeedback(attempt).writeSummary
                : "目标写入待核对"}
          </dd>
          <dt>目标历史核对</dt>
          <dd>
            {targetReadback ? "系统已核验目标本地历史" : "目标历史尚未核对通过"}
          </dd>
          <dt>打开与续聊</dt>
          <dd>{nativeLoop}</dd>
          <dt>系统恢复确认</dt>
          <dd>
            {attempt ? RESTORE_STAGE_LABELS[attempt.stage] : "暂无导入记录"}
          </dd>
        </dl>
      </div>
    </div>
  );
}
