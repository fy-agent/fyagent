import {
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
} from "react";

import { directoryEntry, type AgentCatalogId } from "../directory";
import { ChangePlanThreeLineSummary } from "../change-plans-ui/ChangePlanThreeLineSummary";
import "../change-plans-ui/apply-workspace.css";
import {
  classifyStateDiagnosticsError,
  hasDiagnosticsRisk,
  isAgentCatalogId,
  parseStateDiagnosticsOutcome,
  type StateDiagnosticsErrorCode,
  type StateDiagnosticsPort,
  type StateDiagnosticsSnapshot,
} from "../state-diagnostics";
import { Button } from "../../ui/Button";
import { usePersistentVisibility } from "../../ui/PersistentSurface";
import { Badge, InlineNotice, Spinner } from "../../ui/primitives";

import {
  DIAGNOSTICS_LAYER_META,
  describeDiagnosticsError,
  describeLayerBadge,
  describeLayerEvidence,
  formatCheckedAtMs,
} from "./presentation";
import {
  canPreviewRepair,
  reviewRepair,
  type DiagnosticRepairOrder,
} from "./repair";
import "./state-diagnostics.css";

export interface StateDiagnosticsPanelProps {
  readonly agentId: AgentCatalogId;
  readonly port: StateDiagnosticsPort;
  readonly active: boolean;
  readonly allowRepairPreview?: boolean;
}

type DiagnosticsPhase = "loading" | "ready" | "verifying" | "error";

const READ_TIMEOUT_MS = 30_000;

let nextPortIdentity = 1;
const portIdentities = new WeakMap<StateDiagnosticsPort, number>();

function getPortIdentity(port: StateDiagnosticsPort): number {
  let id = portIdentities.get(port);
  if (id === undefined) {
    id = nextPortIdentity;
    nextPortIdentity += 1;
    portIdentities.set(port, id);
  }
  return id;
}

function StateDiagnosticsWorkspace({
  agentId,
  port,
  allowRepairPreview,
}: Omit<StateDiagnosticsPanelProps, "active">) {
  const headingId = useId();
  const orderHeadingId = useId();
  const summaryHeadingId = useId();
  const previewRef = useRef<HTMLButtonElement>(null);
  const recheckRef = useRef<HTMLButtonElement>(null);
  const restoreFocusRef = useRef(false);
  const requestEpochRef = useRef(0);
  const inFlightRef = useRef(false);
  const timerRef = useRef<number | null>(null);

  const [phase, setPhase] = useState<DiagnosticsPhase>("loading");
  const [review, setReview] = useState<
    DiagnosticRepairOrder | "changed" | null
  >(null);
  const [snapshot, setSnapshot] = useState<StateDiagnosticsSnapshot | null>(
    null,
  );
  const [errorCode, setErrorCode] = useState<StateDiagnosticsErrorCode | null>(
    null,
  );

  const clearTimer = useCallback(() => {
    if (timerRef.current !== null) {
      window.clearTimeout(timerRef.current);
      timerRef.current = null;
    }
  }, []);

  const executeRead = useCallback(
    (previous?: StateDiagnosticsSnapshot) => {
      if (inFlightRef.current) return;
      clearTimer();
      const epoch = requestEpochRef.current + 1;
      requestEpochRef.current = epoch;
      inFlightRef.current = true;

      const settle = () => {
        if (requestEpochRef.current !== epoch) return false;
        requestEpochRef.current += 1;
        inFlightRef.current = false;
        clearTimer();
        restoreFocusRef.current = Boolean(
          previous && previewRef.current === document.activeElement,
        );
        return true;
      };

      timerRef.current = window.setTimeout(() => {
        if (!settle()) return;
        setSnapshot(null);
        setErrorCode("timeout");
        setPhase("error");
      }, READ_TIMEOUT_MS);

      let pending: Promise<unknown>;
      try {
        pending = Promise.resolve(port.read(agentId));
      } catch (cause) {
        pending = Promise.reject(cause);
      }

      pending.then(
        (raw) => {
          if (!settle()) return;
          const parsed = parseStateDiagnosticsOutcome(raw, agentId);
          if (
            !parsed.ok ||
            (previous &&
              DIAGNOSTICS_LAYER_META.some(
                ({ key }) =>
                  parsed.value[key].checkedAtMs < previous[key].checkedAtMs,
              ))
          ) {
            setSnapshot(null);
            setErrorCode(parsed.ok ? "invalid_timestamp" : parsed.error);
            setPhase("error");
            return;
          }
          setSnapshot(parsed.value);
          if (previous) {
            setReview(
              reviewRepair(
                previous,
                parsed.value,
                `${orderHeadingId}-${epoch}`,
              ) ?? "changed",
            );
          }
          setErrorCode(null);
          setPhase("ready");
        },
        (cause: unknown) => {
          if (!settle()) return;
          setSnapshot(null);
          setErrorCode(classifyStateDiagnosticsError(cause));
          setPhase("error");
        },
      );
    },
    [agentId, clearTimer, orderHeadingId, port],
  );

  useEffect(() => {
    executeRead();
    return () => {
      clearTimer();
      requestEpochRef.current += 1;
      inFlightRef.current = false;
    };
  }, [clearTimer, executeRead]);

  const handleRecheck = () => {
    if (inFlightRef.current) return;
    setReview(null);
    setSnapshot(null);
    setErrorCode(null);
    setPhase("loading");
    executeRead();
  };

  const agentName = directoryEntry(agentId).displayName;
  const verifying = phase === "verifying";
  const activeSnapshot =
    (phase === "ready" || verifying) && snapshot && snapshot.agentId === agentId
      ? snapshot
      : null;
  const risky = activeSnapshot ? hasDiagnosticsRisk(activeSnapshot) : false;
  const showRepairPreview = Boolean(
    allowRepairPreview && activeSnapshot && canPreviewRepair(activeSnapshot),
  );
  const order = showRepairPreview && review !== "changed" ? review : null;
  useLayoutEffect(() => {
    if (!restoreFocusRef.current) return;
    restoreFocusRef.current = false;
    if (!showRepairPreview && document.activeElement === document.body) {
      recheckRef.current?.focus();
    }
  }, [showRepairPreview, phase, review]);
  const handlePreview = () => {
    if (inFlightRef.current || !showRepairPreview || !activeSnapshot) return;
    setReview(null);
    if (order) return;
    setPhase("verifying");
    executeRead(activeSnapshot);
  };
  const pendingReloadOnly = Boolean(
    activeSnapshot &&
      !risky &&
      activeSnapshot.adoption.evidence === "pending_reload",
  );

  return (
    <section
      className="fy-state-diagnostics"
      aria-labelledby={headingId}
      aria-busy={phase === "loading" || verifying}
    >
      <header className="fy-sd-header">
        <div className="fy-sd-title-group">
          <h2 id={headingId} className="fy-sd-title">
            状态诊断 · {agentName}
          </h2>
          <Badge tone="neutral">只读检查</Badge>
        </div>

        <div className="fy-sd-actions">
          <Button
            ref={recheckRef}
            tabIndex={0}
            disabled={phase === "loading" || verifying}
            onClick={handleRecheck}
          >
            重新检查
          </Button>
          {showRepairPreview ? (
            <Button
              ref={previewRef}
              tabIndex={0}
              aria-disabled={verifying}
              aria-expanded={Boolean(order)}
              className="fy-control-button-primary"
              onClick={handlePreview}
            >
              {order ? "收起修复方案" : "预览修复方案"}
            </Button>
          ) : null}
        </div>
      </header>

      {phase === "loading" ? (
        <div className="fy-sd-loading" role="status" aria-live="polite">
          <Spinner label="正在检查本机状态" />
          <span>正在检查 {agentName} 的四层本机状态…</span>
        </div>
      ) : null}

      {phase === "error" && errorCode ? (
        <InlineNotice tone="error">
          {describeDiagnosticsError(errorCode)}
        </InlineNotice>
      ) : null}

      {verifying ? (
        <InlineNotice>正在重新核对 {agentName} 的四层状态…</InlineNotice>
      ) : review === "changed" ? (
        <InlineNotice tone="warning">
          检查结果有变化，未生成修复方案。请重新查看下方状态。
        </InlineNotice>
      ) : order ? (
        <section
          aria-labelledby={orderHeadingId}
          className="fy-sd-repair"
          tabIndex={0}
        >
          <div className="fy-sd-layer-head">
            <h3 id={orderHeadingId} className="fy-sd-layer-title">
              修复变更单 · {agentName}
            </h3>
            <Badge tone="warning">待确认</Badge>
          </div>
          <ChangePlanThreeLineSummary
            headingId={summaryHeadingId}
            summary={order.humanSummary}
          />
          <ol className="fy-sd-steps" aria-label="建议的处理顺序">
            {order.steps.map((step) => (
              <li key={step.layer}>
                <strong>{step.title}</strong>
                <p>{step.suggestion}</p>
              </li>
            ))}
          </ol>
        </section>
      ) : activeSnapshot && risky ? (
        <InlineNotice tone="warning">
          {showRepairPreview
            ? "检测到需要关注的状态项。可点击“预览修复方案”查看下一步处理，诊断本身不会自动修改任何配置。"
            : "检测到需要关注的状态项。当前视图仅作只读检查，不会自动修改任何配置。"}
        </InlineNotice>
      ) : null}

      {pendingReloadOnly && !review && !verifying ? (
        <InlineNotice tone="info">
          已记录配置变更，请重启 {agentName}{" "}
          加载最新配置；此处仅表示待重启，不能确认目标软件当前正在使用新配置。
        </InlineNotice>
      ) : null}

      {activeSnapshot ? (
        <ol className="fy-sd-layers" aria-label="四层状态诊断">
          {DIAGNOSTICS_LAYER_META.map((meta) => {
            const layer = activeSnapshot[meta.key];
            const badge = describeLayerBadge(meta.key, layer);
            const evidenceText = describeLayerEvidence(meta.key, layer);
            const formattedTime = formatCheckedAtMs(layer.checkedAtMs);
            const isoTime = new Date(layer.checkedAtMs).toISOString();

            return (
              <li
                key={meta.key}
                className="fy-sd-layer"
                data-layer={meta.key}
                data-status={layer.status}
              >
                <div className="fy-sd-layer-head">
                  <h3 className="fy-sd-layer-title">{meta.title}</h3>
                  <Badge tone={badge.tone}>{badge.label}</Badge>
                </div>
                <p className="fy-sd-layer-scope">{meta.scope}</p>
                <p className="fy-sd-evidence">{evidenceText}</p>
                <p className="fy-sd-time">
                  更新时间：<time dateTime={isoTime}>{formattedTime}</time>
                </p>
              </li>
            );
          })}
        </ol>
      ) : null}
    </section>
  );
}

export function StateDiagnosticsPanel({
  agentId,
  port,
  active,
  allowRepairPreview,
}: StateDiagnosticsPanelProps) {
  const visible = usePersistentVisibility() && active;
  if (!visible) return null;

  if (!isAgentCatalogId(agentId)) {
    return (
      <section className="fy-state-diagnostics" aria-label="状态诊断">
        <InlineNotice tone="error">
          {describeDiagnosticsError("invalid_target")}
        </InlineNotice>
      </section>
    );
  }

  return (
    <StateDiagnosticsWorkspace
      key={`${agentId}:${getPortIdentity(port)}:${Boolean(allowRepairPreview)}`}
      agentId={agentId}
      port={port}
      allowRepairPreview={allowRepairPreview}
    />
  );
}
