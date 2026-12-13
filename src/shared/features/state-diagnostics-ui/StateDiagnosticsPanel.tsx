import { useCallback, useEffect, useId, useRef, useState } from "react";

import { directoryEntry, type AgentCatalogId } from "../directory";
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
import "./state-diagnostics.css";

export interface StateDiagnosticsPanelProps {
  readonly agentId: AgentCatalogId;
  readonly port: StateDiagnosticsPort;
  readonly active: boolean;
  readonly onPlanRepair?: (agentId: AgentCatalogId) => void;
}

type DiagnosticsPhase = "loading" | "ready" | "error";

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
  onPlanRepair,
}: {
  readonly agentId: AgentCatalogId;
  readonly port: StateDiagnosticsPort;
  readonly onPlanRepair?: (agentId: AgentCatalogId) => void;
}) {
  const headingId = useId();
  const requestEpochRef = useRef(0);
  const inFlightRef = useRef(false);
  const timerRef = useRef<number | null>(null);

  const [phase, setPhase] = useState<DiagnosticsPhase>("loading");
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

  const executeRead = useCallback(() => {
    if (inFlightRef.current) return;
    clearTimer();
    const epoch = requestEpochRef.current + 1;
    requestEpochRef.current = epoch;
    inFlightRef.current = true;

    timerRef.current = window.setTimeout(() => {
      if (requestEpochRef.current !== epoch) return;
      requestEpochRef.current += 1;
      inFlightRef.current = false;
      timerRef.current = null;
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
        if (requestEpochRef.current !== epoch) return;
        clearTimer();
        inFlightRef.current = false;
        const parsed = parseStateDiagnosticsOutcome(raw, agentId);
        if (!parsed.ok) {
          setSnapshot(null);
          setErrorCode(parsed.error);
          setPhase("error");
          return;
        }
        setSnapshot(parsed.value);
        setErrorCode(null);
        setPhase("ready");
      },
      (cause: unknown) => {
        if (requestEpochRef.current !== epoch) return;
        clearTimer();
        inFlightRef.current = false;
        setSnapshot(null);
        setErrorCode(classifyStateDiagnosticsError(cause));
        setPhase("error");
      },
    );
  }, [agentId, clearTimer, port]);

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
    setSnapshot(null);
    setErrorCode(null);
    setPhase("loading");
    executeRead();
  };

  const agentName = directoryEntry(agentId).displayName;
  const activeSnapshot =
    phase === "ready" && snapshot && snapshot.agentId === agentId
      ? snapshot
      : null;
  const risky = activeSnapshot ? hasDiagnosticsRisk(activeSnapshot) : false;
  const showRepairPreview = Boolean(
    activeSnapshot && risky && onPlanRepair !== undefined,
  );
  const pendingReloadOnly = Boolean(
    activeSnapshot &&
      !risky &&
      activeSnapshot.adoption.evidence === "pending_reload",
  );

  return (
    <section
      className="fy-state-diagnostics"
      aria-labelledby={headingId}
      aria-busy={phase === "loading"}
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
            tabIndex={0}
            disabled={phase === "loading"}
            onClick={handleRecheck}
          >
            重新检查
          </Button>
          {showRepairPreview && onPlanRepair && activeSnapshot ? (
            <Button
              tabIndex={0}
              className="fy-control-button-primary"
              onClick={() => onPlanRepair(activeSnapshot.agentId)}
            >
              预览修复方案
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

      {activeSnapshot && risky ? (
        <InlineNotice tone="warning">
          {onPlanRepair
            ? "检测到需要关注的状态项。可点击“预览修复方案”查看下一步处理，诊断本身不会自动修改任何配置。"
            : "检测到需要关注的状态项。当前视图仅作只读检查，不会自动修改任何配置。"}
        </InlineNotice>
      ) : null}

      {pendingReloadOnly ? (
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
  onPlanRepair,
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
      key={`${agentId}:${getPortIdentity(port)}`}
      agentId={agentId}
      port={port}
      onPlanRepair={onPlanRepair}
    />
  );
}
