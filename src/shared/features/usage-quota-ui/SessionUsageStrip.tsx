import { useQuery } from "@tanstack/react-query";
import { useMemo } from "react";

import { usePersistentVisibility } from "../../ui/PersistentSurface";
import { useFeatures } from "../provider";
import { featureKeys } from "../queries";
import {
  formatCacheHitRate,
  formatExactCount,
  formatTokenCount,
  formatUsdCost,
  isStaleTimestamp,
  sanitizeUsageReasonMessage,
  UNAVAILABLE_LABEL,
} from "./formatters";
import { useFreshnessClock } from "./useFreshnessClock";
import "./usage-quota.css";

export interface SessionUsageStripProps {
  appType: string;
  sessionId: string;
}

export function SessionUsageStrip({
  appType,
  sessionId,
}: SessionUsageStripProps) {
  const { ports } = useFeatures();
  const visible = usePersistentVisibility();
  const enabled = visible && Boolean(appType && sessionId);

  const query = useQuery({
    queryKey: featureKeys.usageQuotaSession(appType, sessionId),
    queryFn: () => ports.usageQuota.session(appType, sessionId),
    enabled,
    retry: false,
    refetchOnWindowFocus: false,
  });

  const sourceTimestamps = useMemo(
    () => (query.data?.sources ?? []).map((s) => s.lastSyncCompletedAt),
    [query.data],
  );
  const { nowMs } = useFreshnessClock(sourceTimestamps, enabled);

  if (!enabled) return null;

  if (query.isPending) {
    return (
      <div
        className="fy-uq-session-strip is-loading"
        data-testid="session-usage-strip"
      >
        <span className="fy-uq-session-strip-label">会话用量</span>
        <span className="fy-uq-session-strip-muted">正在读取…</span>
      </div>
    );
  }

  if (query.isError) {
    return (
      <div
        className="fy-uq-session-strip is-unavailable"
        data-testid="session-usage-strip"
      >
        <span className="fy-uq-session-strip-label">会话用量</span>
        <span className="fy-uq-unavailable-inline">{UNAVAILABLE_LABEL}</span>
      </div>
    );
  }

  const { metrics, sources } = query.data;
  const hasAnyValue =
    metrics.totalTokens.value !== null ||
    metrics.inputTokens.value !== null ||
    metrics.outputTokens.value !== null ||
    metrics.cacheHitRate.value !== null ||
    metrics.estimatedCostUsd.value !== null;

  if (!hasAnyValue) {
    const reasonText = sanitizeUsageReasonMessage(
      metrics.totalTokens.value === null
        ? metrics.totalTokens.reason
        : sources.find((s) => s.reason)?.reason,
      "未找到此会话的本地用量明细",
    );
    return (
      <div
        className="fy-uq-session-strip is-unavailable"
        data-testid="session-usage-strip"
      >
        <span className="fy-uq-session-strip-label">会话用量</span>
        <span className="fy-uq-unavailable-inline">{UNAVAILABLE_LABEL}</span>
        <span className="fy-uq-session-strip-reason" title={reasonText}>
          {reasonText}
        </span>
      </div>
    );
  }

  const hasStaleSource = sources.some(
    (s) =>
      s.availability === "stale" ||
      (s.availability === "available" &&
        isStaleTimestamp(s.lastSyncCompletedAt, nowMs)),
  );

  return (
    <div className="fy-uq-session-strip" data-testid="session-usage-strip">
      <span className="fy-uq-session-strip-label">会话用量</span>

      <span className="fy-uq-session-metric" data-testid="session-usage-total">
        <span className="fy-uq-session-metric-key">总 Token</span>
        {metrics.totalTokens.value !== null ? (
          <strong
            className="fy-uq-num"
            title={formatExactCount(metrics.totalTokens.value)}
          >
            {formatTokenCount(metrics.totalTokens.value)}
          </strong>
        ) : (
          <span
            className="fy-uq-unavailable-inline"
            title={sanitizeUsageReasonMessage(
              metrics.totalTokens.reason,
              UNAVAILABLE_LABEL,
            )}
          >
            {UNAVAILABLE_LABEL}
          </span>
        )}
      </span>

      <span className="fy-uq-session-sep" aria-hidden="true">
        ·
      </span>

      <span className="fy-uq-session-metric" data-testid="session-usage-io">
        <span className="fy-uq-session-metric-key">输入/输出</span>
        <span className="fy-uq-num">
          {metrics.inputTokens.value !== null
            ? formatTokenCount(metrics.inputTokens.value)
            : UNAVAILABLE_LABEL}
          {" / "}
          {metrics.outputTokens.value !== null
            ? formatTokenCount(metrics.outputTokens.value)
            : UNAVAILABLE_LABEL}
        </span>
      </span>

      <span className="fy-uq-session-sep" aria-hidden="true">
        ·
      </span>

      <span className="fy-uq-session-metric" data-testid="session-usage-cache">
        <span className="fy-uq-session-metric-key">缓存命中</span>
        {metrics.cacheHitRate.value !== null ? (
          <strong className="fy-uq-num">
            {formatCacheHitRate(metrics.cacheHitRate.value)}
          </strong>
        ) : (
          <span
            className="fy-uq-unavailable-inline"
            title={sanitizeUsageReasonMessage(
              metrics.cacheHitRate.reason,
              UNAVAILABLE_LABEL,
            )}
          >
            {UNAVAILABLE_LABEL}
          </span>
        )}
      </span>

      <span className="fy-uq-session-sep" aria-hidden="true">
        ·
      </span>

      <span className="fy-uq-session-metric" data-testid="session-usage-cost">
        <span className="fy-uq-session-metric-key">估算费用</span>
        {metrics.estimatedCostUsd.value !== null ? (
          <strong className="fy-uq-num">
            {formatUsdCost(metrics.estimatedCostUsd.value)}
          </strong>
        ) : (
          <span
            className="fy-uq-unavailable-inline"
            title={sanitizeUsageReasonMessage(
              metrics.estimatedCostUsd.reason,
              UNAVAILABLE_LABEL,
            )}
          >
            {UNAVAILABLE_LABEL}
          </span>
        )}
      </span>

      {hasStaleSource ? (
        <span className="fy-uq-stale-badge" data-testid="session-usage-stale">
          读数已过期
        </span>
      ) : null}
    </div>
  );
}
