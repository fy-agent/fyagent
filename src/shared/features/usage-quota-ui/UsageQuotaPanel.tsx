import { ArrowsClockwiseIcon } from "@phosphor-icons/react/dist/csr/ArrowsClockwise";
import { CaretDownIcon } from "@phosphor-icons/react/dist/csr/CaretDown";
import { CaretUpIcon } from "@phosphor-icons/react/dist/csr/CaretUp";
import { WarningCircleIcon } from "@phosphor-icons/react/dist/csr/WarningCircle";
import { XIcon } from "@phosphor-icons/react/dist/csr/X";
import { useIsFetching, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  useCallback,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
} from "react";

import { classNames } from "../../design-system/classNames";
import { detectRuntime } from "../../platform/runtime";
import { Button } from "../../ui/Button";
import { Badge, InlineNotice, Input, Spinner } from "../../ui/primitives";
import { useFeatures } from "../provider";
import { featureKeys } from "../queries";
import type {
  QuotaChannel,
  UsageDashboard,
  UsageDayBreakdown,
  UsageMetrics,
} from "../usage-quota";
import {
  formatAppLabel,
  formatCacheHitRate,
  formatChannelKind,
  formatExactCount,
  formatQuotaItemName,
  formatQuotaRemaining,
  formatResetTime,
  formatShortDate,
  formatTimestampFull,
  formatTimestampShort,
  formatTokenCount,
  formatUsageQuotaError,
  formatUsageSourceLabel,
  formatUsageSyncSourceErrors,
  formatUsdCost,
  getUsageSourceKind,
  isStaleTimestamp,
  pickDefaultTrendDate,
  quotaChannelIdentity,
  sanitizeUsageReasonMessage,
  UNAVAILABLE_LABEL,
  USAGE_APP_OPTIONS,
  USAGE_RANGE_OPTIONS,
  type UsageRangeDays,
} from "./formatters";
import { useFreshnessClock } from "./useFreshnessClock";
import "./usage-quota.css";

type ChartMetric = "tokens" | "cost";

type QuotaChannelDescriptor = QuotaChannel & { label: string };

interface SyncFeedback {
  tone: "info" | "warning" | "error";
  message: string;
  errors?: string[];
}

const NO_LOG_SOURCE_CODES = new Set([
  "no_log_source",
  "no_local_logs",
  "no_usage_records",
]);

function isNoLogSourceReason(
  reason: { code: string } | null | undefined,
): boolean {
  return Boolean(reason && NO_LOG_SOURCE_CODES.has(reason.code));
}

let nextPanelOpenSessionId = 0;
function allocatePanelOpenSessionId(): number {
  nextPanelOpenSessionId += 1;
  return nextPanelOpenSessionId;
}

function MetricText({
  metric,
  format,
  titleFormat,
}: {
  metric: UsageMetrics["totalTokens"];
  format: (value: number) => string;
  titleFormat?: (value: number) => string;
}) {
  if (metric.value === null) {
    return (
      <span
        className="fy-uq-unavailable-inline"
        title={sanitizeUsageReasonMessage(metric.reason, UNAVAILABLE_LABEL)}
        data-unavailable="true"
      >
        {UNAVAILABLE_LABEL}
      </span>
    );
  }
  return (
    <span
      className="fy-uq-num"
      title={titleFormat ? titleFormat(metric.value) : undefined}
    >
      {format(metric.value)}
    </span>
  );
}

function QuotaChannelCard({
  descriptor,
  openSessionId,
  globalRefreshEpoch,
  enabled,
  onNativeQuotaStart,
}: {
  descriptor: QuotaChannelDescriptor;
  openSessionId: number;
  globalRefreshEpoch: number;
  enabled: boolean;
  onNativeQuotaStart: () => () => void;
}) {
  const { ports } = useFeatures();
  const queryClient = useQueryClient();
  const [localRefreshEpoch, setLocalRefreshEpoch] = useState(0);

  const queryKey = useMemo(
    () =>
      featureKeys.usageQuotaChannel(
        descriptor.kind,
        descriptor.appType,
        descriptor.providerId,
        openSessionId,
        globalRefreshEpoch,
        localRefreshEpoch,
      ),
    [
      descriptor.kind,
      descriptor.appType,
      descriptor.providerId,
      openSessionId,
      globalRefreshEpoch,
      localRefreshEpoch,
    ],
  );

  const query = useQuery({
    queryKey,
    queryFn: async ({ signal }) => {
      const finishNativeQuota = onNativeQuotaStart();
      try {
        const reading = await ports.usageQuota.quota({
          kind: descriptor.kind,
          appType: descriptor.appType,
          providerId: descriptor.providerId,
        });
        if (signal.aborted) {
          throw new DOMException("Quota request superseded", "AbortError");
        }
        return reading;
      } finally {
        finishNativeQuota();
      }
    },
    enabled,
    retry: false,
    staleTime: Infinity,
    gcTime: 0,
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
  });

  useEffect(() => {
    if (!enabled) return;
    return () => {
      void queryClient.cancelQueries({ queryKey });
      queryClient.removeQueries({ queryKey });
    };
  }, [enabled, queryClient, queryKey]);

  const reading = query.data;
  const { nowMs, markFreshNow } = useFreshnessClock(
    [reading?.queriedAt],
    enabled,
  );
  const prevGlobalEpochRef = useRef(globalRefreshEpoch);
  useEffect(() => {
    if (prevGlobalEpochRef.current !== globalRefreshEpoch) {
      prevGlobalEpochRef.current = globalRefreshEpoch;
      markFreshNow();
    }
  }, [globalRefreshEpoch, markFreshNow]);
  const stale = reading ? isStaleTimestamp(reading.queriedAt, nowMs) : false;
  const appLabel = formatAppLabel(descriptor.appType);
  const showAppBadge = appLabel !== descriptor.label;
  const queriedShort = reading ? formatTimestampShort(reading.queriedAt) : null;
  const queriedFull = reading
    ? formatTimestampFull(reading.queriedAt)
    : undefined;

  return (
    <article
      className="fy-uq-quota-card"
      data-testid={`uq-quota-card-${quotaChannelIdentity(descriptor)}`}
    >
      <header className="fy-uq-quota-card-head">
        <div className="fy-uq-quota-title-group">
          <h4 className="fy-uq-quota-title" title={descriptor.label}>
            {descriptor.label}
          </h4>
          <div className="fy-uq-quota-tags">
            <Badge tone="neutral">{formatChannelKind(descriptor.kind)}</Badge>
            {showAppBadge ? <Badge tone="accent">{appLabel}</Badge> : null}
          </div>
        </div>
        <Button
          className="fy-uq-icon-btn"
          aria-label={`刷新 ${descriptor.label} 额度`}
          disabled={query.isFetching}
          onClick={() => {
            markFreshNow();
            setLocalRefreshEpoch((n) => n + 1);
          }}
        >
          <ArrowsClockwiseIcon
            size={14}
            className={classNames(query.isFetching && "fy-uq-spin")}
            aria-hidden="true"
          />
          <span>刷新</span>
        </Button>
      </header>

      <div className="fy-uq-quota-card-body">
        {query.isPending ? (
          <div className="fy-uq-quota-loading">
            <Spinner label={`正在查询 ${descriptor.label} 额度`} />
            <span>正在查询额度…</span>
          </div>
        ) : query.isError ? (
          <div className="fy-uq-quota-unavailable" role="status">
            <span className="fy-uq-quota-unavailable-title">
              {UNAVAILABLE_LABEL}
            </span>
            <p className="fy-uq-quota-reason">
              {formatUsageQuotaError(query.error, "quota")}
            </p>
          </div>
        ) : !reading || reading.availability === "unavailable" ? (
          <div className="fy-uq-quota-unavailable" role="status">
            <span className="fy-uq-quota-unavailable-title">
              {UNAVAILABLE_LABEL}
            </span>
            <p className="fy-uq-quota-reason">
              {sanitizeUsageReasonMessage(
                reading?.reason,
                "该渠道暂未返回可读取的额度数据",
                "quota",
              )}
            </p>
          </div>
        ) : reading.items.length === 0 ? (
          <div className="fy-uq-quota-unavailable" role="status">
            <span className="fy-uq-quota-unavailable-title">
              {UNAVAILABLE_LABEL}
            </span>
            <p className="fy-uq-quota-reason">该渠道未返回具体额度项</p>
          </div>
        ) : (
          <ul className="fy-uq-quota-items">
            {reading.items.map((item, idx) => {
              const isPercent = item.unit === "%";
              const hasFiniteRemaining = Number.isFinite(item.remaining);
              const clampedPercent =
                isPercent && hasFiniteRemaining
                  ? Math.max(0, Math.min(100, item.remaining))
                  : 0;
              const exhausted = hasFiniteRemaining && item.remaining <= 0;
              const low =
                isPercent &&
                hasFiniteRemaining &&
                item.remaining > 0 &&
                item.remaining <= 15;
              const resetLabel = formatResetTime(item.resetsAt);
              const itemLabel = formatQuotaItemName(item.name);

              return (
                <li key={`${item.name}-${idx}`} className="fy-uq-quota-item">
                  <div className="fy-uq-quota-item-row">
                    <span className="fy-uq-quota-item-name" title={itemLabel}>
                      {itemLabel}
                    </span>
                    <div className="fy-uq-quota-item-right">
                      {exhausted ? (
                        <span
                          className="fy-uq-exhausted-pill"
                          data-testid="uq-quota-exhausted"
                        >
                          已满
                        </span>
                      ) : null}
                      <span
                        className={classNames(
                          "fy-uq-quota-item-value fy-uq-num",
                          exhausted && "is-danger",
                          low && "is-warning",
                        )}
                      >
                        {formatQuotaRemaining(item.remaining, item.unit)}
                      </span>
                    </div>
                  </div>
                  {isPercent && hasFiniteRemaining ? (
                    <div
                      className="fy-uq-meter"
                      role="progressbar"
                      aria-label={`${itemLabel}剩余比例`}
                      aria-valuenow={Math.round(clampedPercent)}
                      aria-valuemin={0}
                      aria-valuemax={100}
                    >
                      <div
                        className="fy-uq-meter-fill"
                        data-tone={
                          exhausted ? "danger" : low ? "warning" : "normal"
                        }
                        style={{
                          transform: `scaleX(${clampedPercent / 100})`,
                        }}
                      />
                    </div>
                  ) : null}
                  {resetLabel ? (
                    <div
                      className="fy-uq-quota-reset fy-uq-num"
                      data-testid="uq-quota-reset"
                    >
                      重置于 {resetLabel}
                    </div>
                  ) : null}
                </li>
              );
            })}
          </ul>
        )}
      </div>

      {reading ? (
        <footer className="fy-uq-quota-card-foot">
          <span className="fy-uq-quota-updated fy-uq-num" title={queriedFull}>
            {queriedShort ? `更新于 ${queriedShort}` : "已查询"}
          </span>
          {stale ? (
            <span
              className="fy-uq-stale-badge"
              data-testid="uq-quota-stale"
              title="距上次查询已超过 15 分钟，点击刷新获取最新额度"
            >
              已过期（超过 15 分钟）
            </span>
          ) : null}
        </footer>
      ) : null}
    </article>
  );
}

function BreakdownSection({
  breakdown,
  loading,
  error,
  selectedDate,
  activeModel,
  onSelectModel,
}: {
  breakdown: UsageDayBreakdown | undefined;
  loading: boolean;
  error: unknown;
  selectedDate: string | null;
  activeModel: string;
  onSelectModel: (model: string) => void;
}) {
  const matchedBreakdown =
    breakdown && selectedDate && breakdown.date === selectedDate
      ? breakdown
      : undefined;

  const maxAppTokens = useMemo(() => {
    if (!matchedBreakdown) return 0;
    return matchedBreakdown.byApp.reduce((max, item) => {
      const value = item.metrics.totalTokens.value;
      return value !== null && Number.isFinite(value)
        ? Math.max(max, value)
        : max;
    }, 0);
  }, [matchedBreakdown]);

  const maxModelTokens = useMemo(() => {
    if (!matchedBreakdown) return 0;
    return matchedBreakdown.byModel.reduce((max, item) => {
      const value = item.metrics.totalTokens.value;
      return value !== null && Number.isFinite(value)
        ? Math.max(max, value)
        : max;
    }, 0);
  }, [matchedBreakdown]);

  if (!selectedDate) return null;

  return (
    <section
      className="fy-uq-breakdown"
      aria-label="单日下钻明细"
      data-testid="uq-day-breakdown"
    >
      <header className="fy-uq-breakdown-head">
        <div className="fy-uq-breakdown-title-row">
          <h3 className="fy-uq-section-title">
            <span className="fy-uq-num">{selectedDate}</span> 当日明细
          </h3>
          {matchedBreakdown ? (
            <div className="fy-uq-breakdown-summary-pills">
              <span className="fy-uq-mini-pill">
                Token：
                <MetricText
                  metric={matchedBreakdown.summary.totalTokens}
                  format={formatTokenCount}
                  titleFormat={formatExactCount}
                />
              </span>
              <span className="fy-uq-mini-pill">
                缓存命中：
                <MetricText
                  metric={matchedBreakdown.summary.cacheHitRate}
                  format={formatCacheHitRate}
                />
              </span>
              <span className="fy-uq-mini-pill">
                估算费用：
                <MetricText
                  metric={matchedBreakdown.summary.estimatedCostUsd}
                  format={formatUsdCost}
                />
              </span>
            </div>
          ) : null}
        </div>
      </header>

      {error ? (
        <InlineNotice tone="error">
          {formatUsageQuotaError(error, "breakdown")}
        </InlineNotice>
      ) : loading || !matchedBreakdown ? (
        <div
          className="fy-uq-inline-loading"
          data-testid="uq-breakdown-loading"
        >
          <Spinner label="正在加载当日明细" />
          <span>正在加载 {selectedDate} 明细…</span>
        </div>
      ) : (
        <div className="fy-uq-breakdown-grid">
          <div className="fy-uq-breakdown-col" data-testid="uq-breakdown-apps">
            <h4 className="fy-uq-col-title">按软件分布</h4>
            {matchedBreakdown.byApp.length === 0 ? (
              <p className="fy-uq-empty-hint">当日暂无按软件分布记录</p>
            ) : (
              <ul className="fy-uq-rank-list">
                {matchedBreakdown.byApp.map((row) => {
                  const tokenValue = row.metrics.totalTokens.value;
                  const ratio =
                    maxAppTokens > 0 &&
                    tokenValue !== null &&
                    Number.isFinite(tokenValue) &&
                    tokenValue > 0
                      ? Math.max(0.03, Math.min(1, tokenValue / maxAppTokens))
                      : 0;
                  return (
                    <li key={row.appType} className="fy-uq-rank-item">
                      {ratio > 0 ? (
                        <span
                          className="fy-uq-rank-bar"
                          aria-hidden="true"
                          style={{ transform: `scaleX(${ratio})` }}
                        />
                      ) : null}
                      <div className="fy-uq-rank-main">
                        <span
                          className="fy-uq-rank-name"
                          title={formatAppLabel(row.appType)}
                        >
                          {formatAppLabel(row.appType)}
                        </span>
                        <span className="fy-uq-rank-primary">
                          <MetricText
                            metric={row.metrics.totalTokens}
                            format={formatTokenCount}
                            titleFormat={formatExactCount}
                          />
                        </span>
                      </div>
                      <div className="fy-uq-rank-sub">
                        <span>
                          命中{" "}
                          <MetricText
                            metric={row.metrics.cacheHitRate}
                            format={formatCacheHitRate}
                          />
                        </span>
                        <span>
                          费用{" "}
                          <MetricText
                            metric={row.metrics.estimatedCostUsd}
                            format={formatUsdCost}
                          />
                        </span>
                      </div>
                    </li>
                  );
                })}
              </ul>
            )}
          </div>

          <div
            className="fy-uq-breakdown-col"
            data-testid="uq-breakdown-models"
          >
            <h4 className="fy-uq-col-title">按模型分布</h4>
            {matchedBreakdown.byModel.length === 0 ? (
              <p className="fy-uq-empty-hint">当日暂无按模型分布记录</p>
            ) : (
              <ul className="fy-uq-rank-list">
                {matchedBreakdown.byModel.map((row) => {
                  const tokenValue = row.metrics.totalTokens.value;
                  const ratio =
                    maxModelTokens > 0 &&
                    tokenValue !== null &&
                    Number.isFinite(tokenValue) &&
                    tokenValue > 0
                      ? Math.max(0.03, Math.min(1, tokenValue / maxModelTokens))
                      : 0;
                  const isActive = activeModel.trim() === row.model;
                  return (
                    <li
                      key={row.model}
                      className={classNames(
                        "fy-uq-rank-item fy-uq-rank-item-interactive",
                        isActive && "is-selected",
                      )}
                    >
                      {ratio > 0 ? (
                        <span
                          className="fy-uq-rank-bar"
                          aria-hidden="true"
                          style={{ transform: `scaleX(${ratio})` }}
                        />
                      ) : null}
                      <button
                        type="button"
                        className="fy-uq-rank-button"
                        aria-pressed={isActive}
                        onClick={() => onSelectModel(isActive ? "" : row.model)}
                      >
                        <div className="fy-uq-rank-main">
                          <span
                            className="fy-uq-rank-name fy-uq-mono"
                            title={row.model}
                          >
                            {row.model}
                          </span>
                          <span className="fy-uq-rank-primary">
                            <MetricText
                              metric={row.metrics.totalTokens}
                              format={formatTokenCount}
                              titleFormat={formatExactCount}
                            />
                          </span>
                        </div>
                        <div className="fy-uq-rank-sub">
                          <span>
                            命中{" "}
                            <MetricText
                              metric={row.metrics.cacheHitRate}
                              format={formatCacheHitRate}
                            />
                          </span>
                          <span>
                            费用{" "}
                            <MetricText
                              metric={row.metrics.estimatedCostUsd}
                              format={formatUsdCost}
                            />
                          </span>
                        </div>
                      </button>
                    </li>
                  );
                })}
              </ul>
            )}
          </div>

          <div
            className="fy-uq-breakdown-col"
            data-testid="uq-breakdown-sessions"
          >
            <h4 className="fy-uq-col-title">Top 消耗会话</h4>
            {matchedBreakdown.sessionCoverageReason ? (
              <p
                className="fy-uq-coverage-note"
                data-testid="uq-session-coverage-reason"
              >
                {sanitizeUsageReasonMessage(
                  matchedBreakdown.sessionCoverageReason,
                  "仅包含具备会话 ID 的明细记录",
                )}
              </p>
            ) : null}
            {matchedBreakdown.topSessions.length === 0 ? (
              <p className="fy-uq-empty-hint">当日暂无可归属会话记录</p>
            ) : (
              <ul className="fy-uq-rank-list">
                {matchedBreakdown.topSessions.map((item) => (
                  <li
                    key={`${item.appType}:${item.sessionId}`}
                    className="fy-uq-rank-item"
                  >
                    <div className="fy-uq-rank-main">
                      <span className="fy-uq-session-id-wrap">
                        <span className="fy-uq-app-tag">
                          {formatAppLabel(item.appType)}
                        </span>
                        <span
                          className="fy-uq-rank-name fy-uq-mono"
                          title={item.sessionId}
                        >
                          {item.sessionId}
                        </span>
                      </span>
                      <span className="fy-uq-rank-primary">
                        <MetricText
                          metric={item.metrics.totalTokens}
                          format={formatTokenCount}
                          titleFormat={formatExactCount}
                        />
                      </span>
                    </div>
                    <div className="fy-uq-rank-sub">
                      <span>
                        命中{" "}
                        <MetricText
                          metric={item.metrics.cacheHitRate}
                          format={formatCacheHitRate}
                        />
                      </span>
                      <span>
                        费用{" "}
                        <MetricText
                          metric={item.metrics.estimatedCostUsd}
                          format={formatUsdCost}
                        />
                      </span>
                    </div>
                  </li>
                ))}
              </ul>
            )}
          </div>
        </div>
      )}
    </section>
  );
}

export interface UsageQuotaPanelProps {
  enabled?: boolean;
  defaultDays?: UsageRangeDays;
}

export function UsageQuotaPanel({
  enabled = true,
  defaultDays = 7,
}: UsageQuotaPanelProps) {
  const { ports } = useFeatures();
  const queryClient = useQueryClient();
  const modelListId = useId();
  const barRefs = useRef<Array<HTMLButtonElement | null>>([]);
  const isBrowserPreview = !detectRuntime().isNative;

  const [openSessionId, setOpenSessionId] = useState(
    allocatePanelOpenSessionId,
  );
  const [prevEnabled, setPrevEnabled] = useState(enabled);
  if (enabled !== prevEnabled) {
    setPrevEnabled(enabled);
    if (enabled) {
      setOpenSessionId(allocatePanelOpenSessionId());
    }
  }

  const [days, setDays] = useState<UsageRangeDays>(defaultDays);
  const [appType, setAppType] = useState("");
  const [modelInput, setModelInput] = useState("");
  const [debouncedModelInput, setDebouncedModelInput] = useState("");
  const [chartMetric, setChartMetric] = useState<ChartMetric>("tokens");
  const [selectedDate, setSelectedDate] = useState<string | null>(null);
  const [hoveredDate, setHoveredDate] = useState<string | null>(null);
  const [sourcesExpanded, setSourcesExpanded] = useState(false);
  const [syncBusy, setSyncBusy] = useState(false);
  const [syncFeedback, setSyncFeedback] = useState<SyncFeedback | null>(null);
  const [quotaRefreshEpoch, setQuotaRefreshEpoch] = useState(0);
  const [inFlightNativeQuotaCount, setInFlightNativeQuotaCount] = useState(0);
  const inFlightNativeQuotaRef = useRef(0);
  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);
  const beginNativeQuota = useCallback(() => {
    inFlightNativeQuotaRef.current += 1;
    if (mountedRef.current) {
      setInFlightNativeQuotaCount(inFlightNativeQuotaRef.current);
    }
    let ended = false;
    return () => {
      if (ended) return;
      ended = true;
      inFlightNativeQuotaRef.current = Math.max(
        0,
        inFlightNativeQuotaRef.current - 1,
      );
      if (mountedRef.current) {
        setInFlightNativeQuotaCount(inFlightNativeQuotaRef.current);
      }
    };
  }, []);
  const refreshAllLockRef = useRef(false);
  const fetchingChannelCount = useIsFetching({
    queryKey: featureKeys.usageQuotaChannelPrefix,
  });
  const [discoveredModelsByApp, setDiscoveredModelsByApp] = useState<
    Record<string, string[]>
  >({});
  const [lastModelSnapshot, setLastModelSnapshot] =
    useState<UsageDayBreakdown | null>(null);

  useEffect(() => {
    if (modelInput === debouncedModelInput) return;
    const timer = window.setTimeout(() => {
      setDebouncedModelInput(modelInput);
    }, 250);
    return () => window.clearTimeout(timer);
  }, [modelInput, debouncedModelInput]);

  const applyModelImmediately = (nextModel: string) => {
    setModelInput(nextModel);
    setDebouncedModelInput(nextModel);
  };

  const handleModelInputChange = (nextModel: string) => {
    if (nextModel.trim() === "") {
      applyModelImmediately(nextModel);
    } else {
      setModelInput(nextModel);
    }
  };

  const normalizedApp = appType.trim() || null;
  const normalizedModel = debouncedModelInput.trim() || null;
  const appScopeKey = normalizedApp ?? "__all__";
  const discoveredModels = discoveredModelsByApp[appScopeKey] ?? [];

  const dashboardQuery = useQuery({
    queryKey: featureKeys.usageQuotaDashboard(
      days,
      normalizedApp,
      normalizedModel,
    ),
    queryFn: () =>
      ports.usageQuota.dashboard({
        days,
        appType: normalizedApp,
        model: normalizedModel,
      }),
    enabled,
    retry: false,
    refetchOnWindowFocus: false,
  });

  const dashboard: UsageDashboard | undefined = dashboardQuery.data;
  const trends = useMemo(() => dashboard?.trends ?? [], [dashboard]);
  const summary = dashboard?.summary;

  const sourceSyncTimestamps = useMemo(
    () => (dashboard?.sources ?? []).map((s) => s.lastSyncCompletedAt),
    [dashboard],
  );
  const { nowMs, markFreshNow } = useFreshnessClock(
    sourceSyncTimestamps,
    enabled,
  );

  const sourceStats = useMemo(() => {
    const rawSources = dashboard?.sources ?? [];
    let available = 0;
    let stale = 0;
    let unavailable = 0;
    let latestSync: number | null = null;
    const sources: UsageDashboard["sources"] = [];
    for (const src of rawSources) {
      let availability = src.availability;
      let reason = src.reason;
      if (
        availability === "available" &&
        isStaleTimestamp(src.lastSyncCompletedAt, nowMs)
      ) {
        availability = "stale";
        reason = reason ?? {
          code: "stale_reading",
          message: "距上次成功同步已超过 15 分钟",
        };
      }
      if (availability === "available") available += 1;
      else if (availability === "stale") stale += 1;
      else unavailable += 1;
      if (
        src.lastSyncCompletedAt !== null &&
        (latestSync === null || src.lastSyncCompletedAt > latestSync)
      ) {
        latestSync = src.lastSyncCompletedAt;
      }
      sources.push({
        ...src,
        availability,
        reason,
      });
    }
    const allUnavailable = sources.length > 0 && available === 0 && stale === 0;
    return {
      sources,
      available,
      stale,
      unavailable,
      latestSync,
      allUnavailable,
      primaryUnavailableReason: allUnavailable
        ? sanitizeUsageReasonMessage(
            sources.find((s) => s.reason)?.reason,
            "暂未检测到可用的本机用量来源",
          )
        : null,
    };
  }, [dashboard, nowMs]);

  const isPureNoLogEmpty = useMemo(() => {
    if (
      dashboardQuery.isPending ||
      dashboardQuery.isError ||
      !summary ||
      normalizedApp !== null ||
      normalizedModel !== null
    ) {
      return false;
    }
    if (
      syncFeedback &&
      (syncFeedback.tone === "error" || syncFeedback.tone === "warning")
    ) {
      return false;
    }
    const sources = sourceStats.sources;
    const allSourcesNoLog =
      sources.length > 0
        ? sources.every(
            (src) =>
              src.availability === "unavailable" &&
              src.lastRecordedAt === null &&
              isNoLogSourceReason(src.reason),
          )
        : summary.totalTokens.value === null &&
          isNoLogSourceReason(summary.totalTokens.reason);
    if (!allSourcesNoLog) return false;

    const summaryHasUsage =
      (summary.requests.value !== null && summary.requests.value > 0) ||
      (summary.totalTokens.value !== null && summary.totalTokens.value > 0);
    if (summaryHasUsage) return false;

    const summaryReasonIsError =
      (summary.totalTokens.value === null &&
        !isNoLogSourceReason(summary.totalTokens.reason)) ||
      (summary.requests.value === null &&
        !isNoLogSourceReason(summary.requests.reason));
    if (summaryReasonIsError) return false;

    return !trends.some((point) => {
      const hasUsage =
        (point.metrics.totalTokens.value !== null &&
          point.metrics.totalTokens.value > 0) ||
        (point.metrics.requests.value !== null &&
          point.metrics.requests.value > 0);
      const hasError =
        point.metrics.totalTokens.value === null &&
        !isNoLogSourceReason(point.metrics.totalTokens.reason);
      return hasUsage || hasError;
    });
  }, [
    dashboardQuery.isPending,
    dashboardQuery.isError,
    summary,
    normalizedApp,
    normalizedModel,
    syncFeedback,
    sourceStats.sources,
    trends,
  ]);

  const allTrendPointsUnavailable = useMemo(
    () =>
      trends.length > 0 &&
      trends.every((point) => {
        const metric =
          chartMetric === "tokens"
            ? point.metrics.totalTokens
            : point.metrics.estimatedCostUsd;
        return metric.value === null;
      }),
    [trends, chartMetric],
  );

  const effectiveSelectedDate = useMemo(() => {
    if (isPureNoLogEmpty || allTrendPointsUnavailable) return null;
    if (selectedDate && trends.some((point) => point.date === selectedDate)) {
      return selectedDate;
    }
    return pickDefaultTrendDate(trends);
  }, [isPureNoLogEmpty, allTrendPointsUnavailable, selectedDate, trends]);

  const dayBreakdownQuery = useQuery({
    queryKey: featureKeys.usageQuotaDayBreakdown(
      effectiveSelectedDate ?? "",
      normalizedApp,
      normalizedModel,
    ),
    queryFn: () =>
      ports.usageQuota.dayBreakdown({
        date: effectiveSelectedDate!,
        appType: normalizedApp,
        model: normalizedModel,
      }),
    enabled:
      enabled &&
      !isPureNoLogEmpty &&
      !allTrendPointsUnavailable &&
      effectiveSelectedDate !== null,
    retry: false,
    refetchOnWindowFocus: false,
  });

  if (
    dayBreakdownQuery.data &&
    dayBreakdownQuery.data !== lastModelSnapshot &&
    dayBreakdownQuery.data.byModel.length > 0
  ) {
    setLastModelSnapshot(dayBreakdownQuery.data);
    const existing = discoveredModelsByApp[appScopeKey] ?? [];
    const nextModels = new Set(existing);
    let changed = false;
    for (const item of dayBreakdownQuery.data.byModel) {
      if (!nextModels.has(item.model)) {
        nextModels.add(item.model);
        changed = true;
      }
    }
    if (changed) {
      setDiscoveredModelsByApp((prev) => ({
        ...prev,
        [appScopeKey]: Array.from(nextModels).sort(),
      }));
    }
  }

  const channelsQueryKey = useMemo(
    () => featureKeys.usageQuotaChannels(openSessionId),
    [openSessionId],
  );

  const channelsQuery = useQuery({
    queryKey: channelsQueryKey,
    queryFn: () => ports.usageQuota.listQuotaChannels(),
    enabled,
    retry: false,
    gcTime: 0,
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
  });

  useEffect(() => {
    if (!enabled) return;
    return () => {
      void queryClient.cancelQueries({ queryKey: channelsQueryKey });
      queryClient.removeQueries({ queryKey: channelsQueryKey });
    };
  }, [enabled, queryClient, channelsQueryKey]);

  const handleSync = async () => {
    setSyncBusy(true);
    setSyncFeedback(null);
    try {
      const result = await ports.usageQuota.sync();
      markFreshNow();
      await Promise.all([
        queryClient.invalidateQueries({
          queryKey: featureKeys.usageQuotaDashboardPrefix,
        }),
        queryClient.invalidateQueries({
          queryKey: featureKeys.usageQuotaDayBreakdownPrefix,
        }),
        queryClient.invalidateQueries({
          queryKey: featureKeys.usageQuotaSessionPrefix,
        }),
      ]);
      const warnings: string[] = [];
      if (result.deferredFiles > 0) {
        warnings.push(
          `有 ${result.deferredFiles} 个写入中的日志文件待下次补读`,
        );
      }
      if (result.errors.length > 0) {
        warnings.push(`有 ${result.errors.length} 项来源未能完整读取`);
      }
      if (warnings.length > 0) {
        const safeErrors = formatUsageSyncSourceErrors(result.errors);
        setSyncFeedback({
          tone: "warning",
          message: `已同步本机日志（新增 ${result.imported} 条，扫描 ${result.filesScanned} 个文件），${warnings.join("，")}。`,
          ...(safeErrors.length > 0 ? { errors: safeErrors } : {}),
        });
      } else {
        setSyncFeedback({
          tone: "info",
          message: `已同步本机日志：新增 ${result.imported} 条记录（扫描 ${result.filesScanned} 个文件，跳过 ${result.skipped} 条）。`,
        });
      }
    } catch (error) {
      setSyncFeedback({
        tone: "error",
        message: formatUsageQuotaError(error, "sync"),
      });
    } finally {
      setSyncBusy(false);
    }
  };

  const maxChartValue = useMemo(() => {
    let max = 0;
    for (const point of trends) {
      const raw =
        chartMetric === "tokens"
          ? point.metrics.totalTokens.value
          : point.metrics.estimatedCostUsd.value;
      if (raw !== null && Number.isFinite(raw) && raw > max) max = raw;
    }
    return max;
  }, [trends, chartMetric]);

  const activePoint = useMemo(() => {
    if (isPureNoLogEmpty || allTrendPointsUnavailable) return null;
    const targetDate = hoveredDate ?? effectiveSelectedDate;
    if (!targetDate) return null;
    return trends.find((point) => point.date === targetDate) ?? null;
  }, [
    isPureNoLogEmpty,
    allTrendPointsUnavailable,
    hoveredDate,
    effectiveSelectedDate,
    trends,
  ]);

  const sourcesDrawerNode =
    sourcesExpanded && sourceStats.sources.length > 0 ? (
      <div className="fy-uq-sources-drawer" data-testid="uq-sources-detail">
        <ul className="fy-uq-sources-list">
          {sourceStats.sources.map((src) => {
            const syncText = formatTimestampShort(src.lastSyncCompletedAt);
            const recordText = formatTimestampShort(src.lastRecordedAt);
            const statusLabel =
              src.availability === "available"
                ? "可用"
                : src.availability === "stale"
                  ? "已过期"
                  : "不可用";
            const statusTone =
              src.availability === "available"
                ? "accent"
                : src.availability === "stale"
                  ? "warning"
                  : "neutral";
            const sourceKind = getUsageSourceKind(src.sourceId);
            const timingText =
              sourceKind === "proxy"
                ? recordText
                  ? `实时记录 · 最新记录 ${recordText}`
                  : "实时记录"
                : sourceKind === "daily_rollup"
                  ? recordText
                    ? `按日归档 · 最新记录 ${recordText}`
                    : "按日归档"
                  : `${syncText ? `同步 ${syncText}` : "未同步"}${recordText ? ` · 最新记录 ${recordText}` : ""}`;
            return (
              <li key={src.sourceId} className="fy-uq-source-row">
                <div className="fy-uq-source-main">
                  <span className="fy-uq-source-app">
                    {formatUsageSourceLabel(src.appType, src.sourceId)}
                  </span>
                  <Badge tone={statusTone}>{statusLabel}</Badge>
                  <span className="fy-uq-source-times fy-uq-num">
                    {timingText}
                  </span>
                </div>
                {src.reason ? (
                  <p className="fy-uq-source-reason">
                    {sanitizeUsageReasonMessage(src.reason, "该来源暂不可用")}
                  </p>
                ) : null}
              </li>
            );
          })}
        </ul>
      </div>
    ) : null;

  return (
    <div className="fy-uq-panel" data-testid="usage-quota-panel">
      {isBrowserPreview ? (
        <InlineNotice tone="info">
          <span data-testid="uq-browser-preview-notice">
            当前为浏览器预览演示数据，桌面端将读取本机日志与账号额度。
          </span>
        </InlineNotice>
      ) : null}

      {/* ── Filter & Sync Toolbar (hidden when purely no_log_source empty) ── */}
      {!isPureNoLogEmpty ? (
        <div className="fy-uq-toolbar">
          <div
            className="fy-uq-range-group"
            role="group"
            aria-label="统计时间范围"
          >
            {USAGE_RANGE_OPTIONS.map((option) => (
              <button
                key={option.days}
                type="button"
                className={classNames(
                  "fy-uq-segment-btn",
                  days === option.days && "is-active",
                )}
                aria-pressed={days === option.days}
                onClick={() => setDays(option.days)}
              >
                {option.label}
              </button>
            ))}
          </div>

          <div className="fy-uq-filters">
            <select
              className="fy-control-select fy-uq-select"
              aria-label="软件筛选"
              value={appType}
              onChange={(event) => setAppType(event.target.value)}
            >
              {USAGE_APP_OPTIONS.map((opt) => (
                <option key={opt.value || "all"} value={opt.value}>
                  {opt.label}
                </option>
              ))}
            </select>

            <div className="fy-uq-model-input-wrap">
              <Input
                aria-label="模型筛选"
                list={modelListId}
                value={modelInput}
                placeholder="全部模型（可输入筛选）"
                onChange={(event) => handleModelInputChange(event.target.value)}
                className="fy-uq-model-input"
              />
              {modelInput.length > 0 ? (
                <button
                  type="button"
                  className="fy-uq-clear-btn"
                  aria-label="清除模型筛选"
                  onClick={() => applyModelImmediately("")}
                >
                  <XIcon size={12} aria-hidden="true" />
                </button>
              ) : null}
              <datalist id={modelListId}>
                {discoveredModels.map((item) => (
                  <option key={item} value={item} />
                ))}
              </datalist>
            </div>
          </div>

          <Button
            className="fy-uq-sync-btn"
            disabled={syncBusy}
            onClick={() => void handleSync()}
          >
            <ArrowsClockwiseIcon
              size={15}
              className={classNames(syncBusy && "fy-uq-spin")}
              aria-hidden="true"
            />
            <span>{syncBusy ? "同步中…" : "同步本机日志"}</span>
          </Button>
        </div>
      ) : null}

      {syncFeedback ? (
        <InlineNotice tone={syncFeedback.tone}>
          <div className="fy-uq-notice-stack">
            <span>{syncFeedback.message}</span>
            {syncFeedback.errors && syncFeedback.errors.length > 0 ? (
              <ul className="fy-uq-error-list">
                {syncFeedback.errors.map((err, index) => (
                  <li key={index}>{err}</li>
                ))}
              </ul>
            ) : null}
          </div>
        </InlineNotice>
      ) : null}

      {dashboardQuery.isError ? (
        <InlineNotice tone="error">
          {formatUsageQuotaError(dashboardQuery.error, "dashboard")}
        </InlineNotice>
      ) : null}

      {normalizedApp &&
      sourceStats.allUnavailable &&
      sourceStats.primaryUnavailableReason ? (
        <InlineNotice tone="warning">
          <div className="fy-uq-notice-inline">
            <WarningCircleIcon size={15} aria-hidden="true" />
            <span>
              {formatAppLabel(normalizedApp)}：
              {sourceStats.primaryUnavailableReason}
            </span>
          </div>
        </InlineNotice>
      ) : null}

      {/* ── KPI Row ── */}
      {dashboardQuery.isPending ? (
        <div
          className="fy-uq-inline-loading"
          data-testid="uq-dashboard-loading"
        >
          <Spinner label="正在加载用量总览" />
          <span>正在加载本机用量总览…</span>
        </div>
      ) : isPureNoLogEmpty ? (
        <section
          className="fy-uq-no-log-empty"
          data-testid="uq-no-log-empty"
          aria-label="暂无本机用量日志"
        >
          <div className="fy-uq-no-log-copy">
            <h3 className="fy-uq-section-title">暂无本机用量日志</h3>
            <p className="fy-uq-no-log-desc">
              当前未检测到已记录的本机 AI 软件日志。使用支持的 AI
              软件产生对话后，点击「同步本机日志」即可查看用量趋势与明细。
            </p>
          </div>
          <div className="fy-uq-no-log-actions">
            <Button
              className="fy-control-button-primary fy-uq-sync-btn"
              disabled={syncBusy}
              onClick={() => void handleSync()}
            >
              <ArrowsClockwiseIcon
                size={15}
                className={classNames(syncBusy && "fy-uq-spin")}
                aria-hidden="true"
              />
              <span>{syncBusy ? "同步中…" : "同步本机日志"}</span>
            </Button>
            {sourceStats.sources.length > 0 ? (
              <button
                type="button"
                className="fy-uq-link-btn"
                aria-expanded={sourcesExpanded}
                onClick={() => setSourcesExpanded((prev) => !prev)}
              >
                <span>{sourcesExpanded ? "收起明细" : "来源明细"}</span>
                {sourcesExpanded ? (
                  <CaretUpIcon size={12} aria-hidden="true" />
                ) : (
                  <CaretDownIcon size={12} aria-hidden="true" />
                )}
              </button>
            ) : null}
          </div>
          {sourcesDrawerNode}
        </section>
      ) : summary ? (
        <>
          <section className="fy-uq-kpi-grid" aria-label="核心用量指标">
            {/* KPI 1: Total Tokens */}
            <article className="fy-uq-kpi-card" data-testid="uq-kpi-tokens">
              <div className="fy-uq-kpi-head">
                <span className="fy-uq-kpi-label">总 Token</span>
                {summary.requests.value !== null ? (
                  <span className="fy-uq-kpi-meta fy-uq-num">
                    {formatExactCount(summary.requests.value)} 次请求
                  </span>
                ) : null}
              </div>
              {summary.totalTokens.value !== null ? (
                <div
                  className="fy-uq-kpi-value fy-uq-num"
                  title={formatExactCount(summary.totalTokens.value)}
                >
                  {formatTokenCount(summary.totalTokens.value)}
                </div>
              ) : (
                <>
                  <div className="fy-uq-kpi-value is-unavailable">
                    {UNAVAILABLE_LABEL}
                  </div>
                  <p className="fy-uq-kpi-reason">
                    {sanitizeUsageReasonMessage(
                      summary.totalTokens.reason,
                      UNAVAILABLE_LABEL,
                    )}
                  </p>
                </>
              )}
              <div className="fy-uq-token-split">
                <span className="fy-uq-split-cell">
                  <span className="fy-uq-split-label">输入</span>
                  <MetricText
                    metric={summary.inputTokens}
                    format={formatTokenCount}
                    titleFormat={formatExactCount}
                  />
                </span>
                <span className="fy-uq-split-cell">
                  <span className="fy-uq-split-label">输出</span>
                  <MetricText
                    metric={summary.outputTokens}
                    format={formatTokenCount}
                    titleFormat={formatExactCount}
                  />
                </span>
                <span className="fy-uq-split-cell">
                  <span className="fy-uq-split-label">缓存写入</span>
                  <MetricText
                    metric={summary.cacheCreationTokens}
                    format={formatTokenCount}
                    titleFormat={formatExactCount}
                  />
                </span>
                <span className="fy-uq-split-cell">
                  <span className="fy-uq-split-label">缓存读取</span>
                  <MetricText
                    metric={summary.cacheReadTokens}
                    format={formatTokenCount}
                    titleFormat={formatExactCount}
                  />
                </span>
              </div>
            </article>

            {/* KPI 2: Input Cache Hit Rate */}
            <article className="fy-uq-kpi-card" data-testid="uq-kpi-cache-hit">
              <div className="fy-uq-kpi-head">
                <span className="fy-uq-kpi-label">输入缓存命中率</span>
              </div>
              {summary.cacheHitRate.value !== null &&
              Number.isFinite(summary.cacheHitRate.value) ? (
                <>
                  <div className="fy-uq-kpi-value fy-uq-num">
                    {formatCacheHitRate(summary.cacheHitRate.value)}
                  </div>
                  <div
                    className="fy-uq-meter"
                    role="progressbar"
                    aria-label="输入缓存命中率"
                    aria-valuenow={Math.min(
                      100,
                      Math.max(0, Math.round(summary.cacheHitRate.value * 100)),
                    )}
                    aria-valuemin={0}
                    aria-valuemax={100}
                  >
                    <div
                      className="fy-uq-meter-fill"
                      data-tone="cache"
                      style={{
                        transform: `scaleX(${Math.max(0, Math.min(1, summary.cacheHitRate.value))})`,
                      }}
                    />
                  </div>
                  <p className="fy-uq-kpi-caption">缓存读取占总输入比例</p>
                </>
              ) : (
                <>
                  <div className="fy-uq-kpi-value is-unavailable">
                    {UNAVAILABLE_LABEL}
                  </div>
                  {summary.cacheHitRate.value === null ? (
                    <p className="fy-uq-kpi-reason">
                      {sanitizeUsageReasonMessage(
                        summary.cacheHitRate.reason,
                        UNAVAILABLE_LABEL,
                      )}
                    </p>
                  ) : null}
                </>
              )}
            </article>

            {/* KPI 3: Estimated Cost */}
            <article className="fy-uq-kpi-card" data-testid="uq-kpi-cost">
              <div className="fy-uq-kpi-head">
                <span className="fy-uq-kpi-label">估算费用</span>
              </div>
              {summary.estimatedCostUsd.value !== null ? (
                <>
                  <div className="fy-uq-kpi-value fy-uq-num">
                    {formatUsdCost(summary.estimatedCostUsd.value)}
                  </div>
                  <p className="fy-uq-kpi-caption">
                    本地估算，实际费用请核对网关账单
                  </p>
                </>
              ) : (
                <>
                  <div className="fy-uq-kpi-value is-unavailable">
                    {UNAVAILABLE_LABEL}
                  </div>
                  <p className="fy-uq-kpi-reason">
                    {sanitizeUsageReasonMessage(
                      summary.estimatedCostUsd.reason,
                      UNAVAILABLE_LABEL,
                    )}
                  </p>
                </>
              )}
            </article>

            {/* KPI 4: Data Sources & Freshness */}
            <article className="fy-uq-kpi-card" data-testid="uq-kpi-sources">
              <div className="fy-uq-kpi-head">
                <span className="fy-uq-kpi-label">数据来源与时效</span>
              </div>
              <div className="fy-uq-kpi-value fy-uq-num">
                {sourceStats.available} / {sourceStats.sources.length} 可用
              </div>
              <p
                className="fy-uq-kpi-caption fy-uq-num"
                title={formatTimestampFull(sourceStats.latestSync)}
              >
                {sourceStats.latestSync
                  ? `最近同步 ${formatTimestampShort(sourceStats.latestSync)}`
                  : "尚未完成日志同步"}
              </p>
              <div className="fy-uq-source-badges">
                {sourceStats.stale > 0 ? (
                  <Badge tone="warning">{sourceStats.stale} 个已过期</Badge>
                ) : null}
                {sourceStats.unavailable > 0 ? (
                  <Badge tone="neutral">
                    {sourceStats.unavailable} 个不可用
                  </Badge>
                ) : null}
                {sourceStats.sources.length > 0 ? (
                  <button
                    type="button"
                    className="fy-uq-link-btn"
                    aria-expanded={sourcesExpanded}
                    onClick={() => setSourcesExpanded((prev) => !prev)}
                  >
                    <span>{sourcesExpanded ? "收起明细" : "来源明细"}</span>
                    {sourcesExpanded ? (
                      <CaretUpIcon size={12} aria-hidden="true" />
                    ) : (
                      <CaretDownIcon size={12} aria-hidden="true" />
                    )}
                  </button>
                ) : null}
              </div>
            </article>
          </section>

          {sourcesDrawerNode}

          {/* ── Daily Trends Bar Chart ── */}
          <section className="fy-uq-trend-section" aria-label="每日趋势">
            <header className="fy-uq-section-head">
              <div className="fy-uq-trend-title-block">
                <h3 className="fy-uq-section-title">每日趋势</h3>
                {activePoint ? (
                  <div
                    className="fy-uq-chart-readout"
                    data-testid="uq-chart-readout"
                  >
                    <span className="fy-uq-num">{activePoint.date}</span>
                    <span>·</span>
                    <span>
                      Token{" "}
                      <MetricText
                        metric={activePoint.metrics.totalTokens}
                        format={formatTokenCount}
                        titleFormat={formatExactCount}
                      />
                    </span>
                    <span>·</span>
                    <span>
                      缓存{" "}
                      <MetricText
                        metric={activePoint.metrics.cacheHitRate}
                        format={formatCacheHitRate}
                      />
                    </span>
                    <span>·</span>
                    <span>
                      费用{" "}
                      <MetricText
                        metric={activePoint.metrics.estimatedCostUsd}
                        format={formatUsdCost}
                      />
                    </span>
                  </div>
                ) : null}
              </div>
              <div
                className="fy-uq-range-group"
                role="group"
                aria-label="趋势指标切换"
              >
                <button
                  type="button"
                  className={classNames(
                    "fy-uq-segment-btn",
                    chartMetric === "tokens" && "is-active",
                  )}
                  aria-pressed={chartMetric === "tokens"}
                  onClick={() => setChartMetric("tokens")}
                >
                  Token
                </button>
                <button
                  type="button"
                  className={classNames(
                    "fy-uq-segment-btn",
                    chartMetric === "cost" && "is-active",
                  )}
                  aria-pressed={chartMetric === "cost"}
                  onClick={() => setChartMetric("cost")}
                >
                  估算费用
                </button>
              </div>
            </header>

            {trends.length === 0 ? (
              <p className="fy-uq-empty-hint">所选范围内暂无趋势数据</p>
            ) : allTrendPointsUnavailable ? (
              <p
                className="fy-uq-empty-hint"
                data-testid="uq-trend-unavailable-hint"
              >
                当前所选指标暂未采集到可用趋势数据，请查看上方来源明细或点击「同步本机日志」重试。
              </p>
            ) : (
              <div
                className="fy-uq-chart"
                data-density={trends.length > 14 ? "compact" : "regular"}
                onMouseLeave={() => setHoveredDate(null)}
              >
                {trends.map((point, index) => {
                  const metric =
                    chartMetric === "tokens"
                      ? point.metrics.totalTokens
                      : point.metrics.estimatedCostUsd;
                  const isSelected = point.date === effectiveSelectedDate;
                  const isUnavailable =
                    metric.value === null || !Number.isFinite(metric.value);
                  const numericValue = isUnavailable ? 0 : (metric.value ?? 0);
                  const heightPercent =
                    isUnavailable || numericValue <= 0 || maxChartValue <= 0
                      ? 0
                      : Math.max(
                          6,
                          Math.min(100, (numericValue / maxChartValue) * 100),
                        );
                  const cacheShare =
                    chartMetric === "tokens" &&
                    point.metrics.totalTokens.value !== null &&
                    Number.isFinite(point.metrics.totalTokens.value) &&
                    point.metrics.totalTokens.value > 0 &&
                    point.metrics.cacheReadTokens.value !== null &&
                    Number.isFinite(point.metrics.cacheReadTokens.value)
                      ? Math.max(
                          0,
                          Math.min(
                            1,
                            point.metrics.cacheReadTokens.value /
                              point.metrics.totalTokens.value,
                          ),
                        )
                      : 0;
                  const compactTickStep =
                    trends.length > 10
                      ? Math.max(5, Math.ceil(trends.length / 5))
                      : 1;
                  const compactTailGap = Math.max(
                    4,
                    Math.ceil(compactTickStep * 0.7),
                  );
                  const showAxisLabel =
                    trends.length <= 10 ||
                    index === 0 ||
                    index === trends.length - 1 ||
                    (index % compactTickStep === 0 &&
                      trends.length - 1 - index >= compactTailGap);
                  const valueDescription =
                    metric.value === null
                      ? `${UNAVAILABLE_LABEL}（${sanitizeUsageReasonMessage(metric.reason, UNAVAILABLE_LABEL)}）`
                      : chartMetric === "tokens"
                        ? `${formatExactCount(metric.value)} Token`
                        : formatUsdCost(metric.value);

                  return (
                    <button
                      key={point.date}
                      ref={(node) => {
                        barRefs.current[index] = node;
                      }}
                      type="button"
                      className={classNames(
                        "fy-uq-bar-col",
                        isSelected && "is-selected",
                        isUnavailable && "is-unavailable",
                      )}
                      data-date={point.date}
                      data-testid={`uq-trend-bar-${point.date}`}
                      aria-pressed={isSelected}
                      aria-label={`${point.date}：${valueDescription}`}
                      onMouseEnter={() => setHoveredDate(point.date)}
                      onFocus={() => setHoveredDate(point.date)}
                      onBlur={() => setHoveredDate(null)}
                      onClick={() => setSelectedDate(point.date)}
                      onKeyDown={(event) => {
                        if (event.key === "ArrowRight") {
                          event.preventDefault();
                          const next = Math.min(trends.length - 1, index + 1);
                          barRefs.current[next]?.focus();
                          setSelectedDate(trends[next].date);
                        } else if (event.key === "ArrowLeft") {
                          event.preventDefault();
                          const prev = Math.max(0, index - 1);
                          barRefs.current[prev]?.focus();
                          setSelectedDate(trends[prev].date);
                        }
                      }}
                    >
                      <span className="fy-uq-bar-track" aria-hidden="true">
                        {isUnavailable ? (
                          <span className="fy-uq-bar-missing" />
                        ) : heightPercent > 0 ? (
                          <span
                            className="fy-uq-bar-fill"
                            style={{ height: `${heightPercent}%` }}
                          >
                            {cacheShare > 0 ? (
                              <span
                                className="fy-uq-bar-cache"
                                style={{ height: `${cacheShare * 100}%` }}
                              />
                            ) : null}
                          </span>
                        ) : (
                          <span className="fy-uq-bar-zero" />
                        )}
                      </span>
                      <span
                        className={classNames(
                          "fy-uq-bar-label fy-uq-num",
                          !showAxisLabel && "is-hidden",
                        )}
                      >
                        {formatShortDate(point.date)}
                      </span>
                    </button>
                  );
                })}
              </div>
            )}
            {chartMetric === "tokens" &&
            trends.length > 0 &&
            !allTrendPointsUnavailable ? (
              <div className="fy-uq-chart-legend" aria-hidden="true">
                <span className="fy-uq-legend-item">
                  <span className="fy-uq-legend-swatch is-total" />
                  <span>总 Token</span>
                </span>
                <span className="fy-uq-legend-item">
                  <span className="fy-uq-legend-swatch is-cache" />
                  <span>其中缓存读取</span>
                </span>
              </div>
            ) : null}
          </section>

          {/* ── Single Day Breakdown ── */}
          <BreakdownSection
            breakdown={dayBreakdownQuery.data}
            loading={dayBreakdownQuery.isPending}
            error={dayBreakdownQuery.isError ? dayBreakdownQuery.error : null}
            selectedDate={effectiveSelectedDate}
            activeModel={modelInput}
            onSelectModel={applyModelImmediately}
          />
        </>
      ) : null}

      {/* ── Quota & Balance Channels (Concurrent Independent Loading) ── */}
      <section
        className="fy-uq-quota-section"
        aria-label="套餐额度与余额"
        data-testid="uq-quota-section"
      >
        <header className="fy-uq-section-head">
          <div className="fy-uq-quota-section-title">
            <h3 className="fy-uq-section-title">套餐额度与余额</h3>
            <span className="fy-uq-section-hint">
              订阅窗口显示剩余额度，网关账单以服务商为准
            </span>
          </div>
          <Button
            className="fy-uq-icon-btn"
            disabled={
              channelsQuery.isFetching ||
              fetchingChannelCount > 0 ||
              inFlightNativeQuotaCount > 0
            }
            onClick={() => {
              if (
                refreshAllLockRef.current ||
                channelsQuery.isFetching ||
                fetchingChannelCount > 0 ||
                inFlightNativeQuotaRef.current > 0
              ) {
                return;
              }
              refreshAllLockRef.current = true;
              markFreshNow();
              setQuotaRefreshEpoch((n) => n + 1);
              void channelsQuery.refetch().finally(() => {
                refreshAllLockRef.current = false;
              });
            }}
          >
            <ArrowsClockwiseIcon
              size={14}
              className={classNames(
                (channelsQuery.isFetching ||
                  fetchingChannelCount > 0 ||
                  inFlightNativeQuotaCount > 0) &&
                  "fy-uq-spin",
              )}
              aria-hidden="true"
            />
            <span>全部刷新</span>
          </Button>
        </header>

        {channelsQuery.isError ? (
          <InlineNotice tone="error">
            {formatUsageQuotaError(channelsQuery.error, "channels")}
          </InlineNotice>
        ) : null}

        {channelsQuery.isPending ? (
          <div className="fy-uq-inline-loading">
            <Spinner label="正在加载额度渠道列表" />
            <span>正在加载额度渠道…</span>
          </div>
        ) : channelsQuery.data === undefined ? null : channelsQuery.data
            .length === 0 ? (
          <p className="fy-uq-empty-hint">当前未检测到已配置的额度渠道。</p>
        ) : (
          <div className="fy-uq-quota-grid">
            {channelsQuery.data.map((descriptor) => (
              <QuotaChannelCard
                key={quotaChannelIdentity(descriptor)}
                descriptor={descriptor}
                openSessionId={openSessionId}
                globalRefreshEpoch={quotaRefreshEpoch}
                enabled={enabled}
                onNativeQuotaStart={beginNativeQuota}
              />
            ))}
          </div>
        )}
      </section>
    </div>
  );
}
