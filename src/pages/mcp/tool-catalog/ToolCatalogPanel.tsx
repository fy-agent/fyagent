import { CaretDownIcon } from "@phosphor-icons/react/dist/csr/CaretDown";
import { useEffect, useRef, useState } from "react";

import {
  parseToolCatalogResponse,
  type ToolCatalogPort,
  type ToolCatalogResponse,
} from "../../../shared/features/tool-catalog";
import { Button } from "../../../shared/ui/Button";
import {
  Collapsible,
  CollapsibleCaret,
  CollapsibleContent,
  CollapsibleTrigger,
} from "../../../shared/ui/Collapsible";
import { Badge, InlineNotice, Spinner } from "../../../shared/ui/primitives";
import {
  BOUNDARY_NOTE,
  ESTIMATION_NOTE,
  formatBudgetLine,
  formatPagination,
  formatSingleTokens,
  formatToolCount,
  formatVerifiedAt,
  getBudgetThresholdNotice,
  hasUnknownBudget,
  INVALIDATION_NOTICES,
  isApprovalInvalidatedState,
  MISSING_TOKEN_MESSAGE,
  PROBE_FAILURE_MESSAGE,
  READ_FAILURE_MESSAGE,
  SOURCE_KIND_LABELS,
  STATE_META,
  UNKNOWN_REASON_MESSAGES,
} from "./presentation";

import "./tool-catalog.css";

export interface ToolCatalogPanelProps {
  port: ToolCatalogPort;
  scope: string;
  serverId: string;
  active: boolean;
}

type PanelPhase = "idle" | "reading" | "ready" | "probing";

interface PanelState {
  contextKey: string;
  expanded: boolean;
  phase: PanelPhase;
  data: ToolCatalogResponse | null;
  confirming: boolean;
  errorMessage: string | null;
}

function createInitialState(contextKey: string): PanelState {
  return {
    contextKey,
    expanded: false,
    phase: "idle",
    data: null,
    confirming: false,
    errorMessage: null,
  };
}

export function ToolCatalogPanel({
  port,
  scope,
  serverId,
  active,
}: ToolCatalogPanelProps) {
  const contextKey = `${scope}\0${serverId}\0${active ? "1" : "0"}`;
  const [trackedContextKey, setTrackedContextKey] = useState(contextKey);
  const [panelState, setPanelState] = useState<PanelState>(() =>
    createInitialState(contextKey),
  );

  if (trackedContextKey !== contextKey) {
    setTrackedContextKey(contextKey);
    setPanelState(createInitialState(contextKey));
  }

  const mountedRef = useRef(true);
  const requestSeqRef = useRef(0);
  const inFlightRef = useRef<"idle" | "reading" | "probing">("idle");
  const contextRef = useRef({ scope, serverId, active, contextKey });

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      requestSeqRef.current += 1;
      inFlightRef.current = "idle";
    };
  }, []);

  useEffect(() => {
    contextRef.current = { scope, serverId, active, contextKey };
    requestSeqRef.current += 1;
    inFlightRef.current = "idle";
  }, [scope, serverId, active, contextKey]);

  const currentState =
    panelState.contextKey === contextKey
      ? panelState
      : createInitialState(contextKey);
  const { expanded, phase, data, confirming, errorMessage } = currentState;

  const isStale = (
    seq: number,
    reqScope: string,
    reqServerId: string,
    reqContextKey: string,
  ): boolean =>
    !mountedRef.current ||
    requestSeqRef.current !== seq ||
    !contextRef.current.active ||
    contextRef.current.scope !== reqScope ||
    contextRef.current.serverId !== reqServerId ||
    contextRef.current.contextKey !== reqContextKey;

  const runRead = async () => {
    if (!active || inFlightRef.current !== "idle") return;
    const reqScope = scope;
    const reqServerId = serverId;
    const reqContextKey = contextKey;
    const seq = requestSeqRef.current + 1;
    requestSeqRef.current = seq;
    inFlightRef.current = "reading";

    setPanelState((prev) => ({
      ...(prev.contextKey === reqContextKey
        ? prev
        : createInitialState(reqContextKey)),
      expanded: true,
      phase: "reading",
      confirming: false,
      errorMessage: null,
    }));

    try {
      const raw = await port.read(reqScope, reqServerId);
      if (isStale(seq, reqScope, reqServerId, reqContextKey)) return;
      const parsed = parseToolCatalogResponse(raw, {
        scope: reqScope,
        serverId: reqServerId,
      });
      inFlightRef.current = "idle";
      setPanelState({
        contextKey: reqContextKey,
        expanded: true,
        phase: "ready",
        data: parsed,
        confirming: false,
        errorMessage: null,
      });
    } catch {
      if (isStale(seq, reqScope, reqServerId, reqContextKey)) return;
      inFlightRef.current = "idle";
      setPanelState((prev) => ({
        contextKey: reqContextKey,
        expanded: true,
        phase: "ready",
        data:
          prev.contextKey === reqContextKey && prev.data !== null
            ? { ...prev.data, token: null }
            : null,
        confirming: false,
        errorMessage: READ_FAILURE_MESSAGE,
      }));
    }
  };

  const handleOpenChange = (nextOpen: boolean) => {
    if (!active) return;
    if (!nextOpen) {
      requestSeqRef.current += 1;
      inFlightRef.current = "idle";
      setPanelState((prev) => ({
        ...(prev.contextKey === contextKey
          ? prev
          : createInitialState(contextKey)),
        expanded: false,
        phase: prev.data !== null ? "ready" : "idle",
        confirming: false,
      }));
      return;
    }
    void runRead();
  };

  const handleStartConfirm = () => {
    if (
      !active ||
      inFlightRef.current !== "idle" ||
      phase !== "ready" ||
      data === null ||
      !data.supportsCatalog ||
      data.token === null
    ) {
      return;
    }
    setPanelState((prev) => ({
      ...prev,
      confirming: true,
      errorMessage: null,
    }));
  };

  const handleCancelConfirm = () => {
    if (inFlightRef.current !== "idle") return;
    setPanelState((prev) => ({
      ...prev,
      confirming: false,
    }));
  };

  const handleConfirmProbe = async () => {
    if (
      !active ||
      inFlightRef.current !== "idle" ||
      phase !== "ready" ||
      !confirming ||
      data === null ||
      !data.supportsCatalog ||
      data.token === null
    ) {
      return;
    }

    const reqScope = scope;
    const reqServerId = serverId;
    const reqContextKey = contextKey;
    const probeToken = data.token;
    const seq = requestSeqRef.current + 1;
    requestSeqRef.current = seq;
    inFlightRef.current = "probing";

    setPanelState((prev) => ({
      ...prev,
      phase: "probing",
      confirming: false,
      errorMessage: null,
      data: prev.data !== null ? { ...prev.data, token: null } : null,
    }));

    try {
      const raw = await port.probe(reqScope, {
        serverId: reqServerId,
        token: probeToken,
        explicitConsent: true,
      });
      if (isStale(seq, reqScope, reqServerId, reqContextKey)) return;
      const parsed = parseToolCatalogResponse(raw, {
        scope: reqScope,
        serverId: reqServerId,
      });
      inFlightRef.current = "idle";
      setPanelState({
        contextKey: reqContextKey,
        expanded: true,
        phase: "ready",
        data: parsed,
        confirming: false,
        errorMessage: null,
      });
    } catch {
      if (isStale(seq, reqScope, reqServerId, reqContextKey)) return;
      inFlightRef.current = "idle";
      setPanelState((prev) => ({
        contextKey: reqContextKey,
        expanded: true,
        phase: "ready",
        data:
          prev.contextKey === reqContextKey && prev.data !== null
            ? { ...prev.data, token: null }
            : null,
        confirming: false,
        errorMessage: PROBE_FAILURE_MESSAGE,
      }));
    }
  };

  const busy = phase === "reading" || phase === "probing";
  const invalidationNotice =
    data !== null ? (INVALIDATION_NOTICES[data.state] ?? null) : null;
  const thresholdNotice = data !== null ? getBudgetThresholdNotice(data) : null;
  const unknownBudget = data !== null && hasUnknownBudget(data);
  const unknownReasonText =
    data?.report?.unknownReason !== null &&
    data?.report?.unknownReason !== undefined
      ? UNKNOWN_REASON_MESSAGES[data.report.unknownReason]
      : null;
  const projectBudget =
    data !== null ? formatBudgetLine(data.budget.project) : null;
  const globalBudget =
    data !== null ? formatBudgetLine(data.budget.global) : null;
  const requiresBudgetConfirmation =
    data !== null &&
    (data.budget.project.status === "requires_confirmation" ||
      data.budget.global.status === "requires_confirmation");

  return (
    <Collapsible
      open={active && expanded}
      onOpenChange={handleOpenChange}
      asChild
    >
      <section
        className="fy-feature-info-card fy-tool-catalog-card"
        aria-label="工具目录与用量"
      >
        <h3>
          <CollapsibleTrigger asChild>
            <Button tabIndex={0} disabled={!active}>
              工具目录与用量
              <CollapsibleCaret open={active && expanded}>
                <CaretDownIcon size={16} />
              </CollapsibleCaret>
            </Button>
          </CollapsibleTrigger>
        </h3>
        <CollapsibleContent open={active && expanded}>
          {active && expanded ? (
            <div className="fy-tool-catalog-body">
              {phase === "reading" && data === null ? (
                <div className="fy-tool-catalog-loading">
                  <Spinner label="正在读取本地目录状态" />
                  <span>正在读取本地目录状态…</span>
                </div>
              ) : null}

              {phase === "probing" ? (
                <div className="fy-tool-catalog-loading">
                  <Spinner label="正在检查工具目录" />
                  <span>正在检查工具目录…</span>
                </div>
              ) : null}

              {errorMessage !== null ? (
                <InlineNotice tone="error">{errorMessage}</InlineNotice>
              ) : null}

              {data !== null ? (
                <>
                  <div className="fy-tool-catalog-summary">
                    <Badge tone={STATE_META[data.state].tone}>
                      {STATE_META[data.state].label}
                    </Badge>
                    <Badge tone={data.supportsCatalog ? "ok" : "neutral"}>
                      {data.supportsCatalog ? "支持目录检查" : "不支持目录检查"}
                    </Badge>
                  </div>

                  {invalidationNotice !== null ? (
                    <InlineNotice tone={invalidationNotice.tone}>
                      {invalidationNotice.text}
                    </InlineNotice>
                  ) : null}

                  {unknownReasonText !== null ? (
                    <InlineNotice tone="warning">
                      {unknownReasonText}
                    </InlineNotice>
                  ) : null}

                  {thresholdNotice !== null ? (
                    <InlineNotice tone={thresholdNotice.tone}>
                      {thresholdNotice.text}
                    </InlineNotice>
                  ) : null}

                  {unknownBudget ? (
                    <InlineNotice tone="warning">
                      存在未核实或无法估算的目录，未知用量不按 0 计算。
                    </InlineNotice>
                  ) : null}

                  <dl className="fy-feature-definition">
                    <dt>支持情况</dt>
                    <dd>{data.supportsCatalog ? "支持" : "不支持"}</dd>

                    <dt>来源类型</dt>
                    <dd>{SOURCE_KIND_LABELS[data.sourceKind]}</dd>

                    <dt>最近核实时间</dt>
                    <dd>{formatVerifiedAt(data)}</dd>

                    <dt>分页是否完整</dt>
                    <dd>{formatPagination(data)}</dd>

                    <dt>工具数量</dt>
                    <dd>{formatToolCount(data)}</dd>

                    <dt>单项说明 Token</dt>
                    <dd>{formatSingleTokens(data)}</dd>

                    {projectBudget !== null ? (
                      <>
                        <dt>项目预算</dt>
                        <dd>
                          <span className="fy-tool-catalog-value">
                            <span>{projectBudget.text}</span>
                            <Badge tone={projectBudget.badgeTone}>
                              {projectBudget.badgeLabel}
                            </Badge>
                          </span>
                        </dd>
                      </>
                    ) : null}

                    {globalBudget !== null ? (
                      <>
                        <dt>全局预算</dt>
                        <dd>
                          <span className="fy-tool-catalog-value">
                            <span>{globalBudget.text}</span>
                            <Badge tone={globalBudget.badgeTone}>
                              {globalBudget.badgeLabel}
                            </Badge>
                          </span>
                        </dd>
                      </>
                    ) : null}
                  </dl>

                  {data.supportsCatalog && data.token === null && !busy ? (
                    <InlineNotice tone="info">
                      {MISSING_TOKEN_MESSAGE}
                    </InlineNotice>
                  ) : null}

                  {confirming && data.supportsCatalog && data.token !== null ? (
                    <div
                      className="fy-tool-catalog-confirm"
                      role="region"
                      aria-label="确认检查工具目录"
                    >
                      <p className="fy-tool-catalog-confirm-title">
                        确认执行一次只读目录检查？
                      </p>
                      <p className="fy-tool-catalog-note">
                        本次连接目标{" "}
                        <strong style={{ overflowWrap: "anywhere" }}>
                          {data.destination}
                        </strong>
                        {data.destination?.startsWith("https://")
                          ? "。将直接连接远程服务，不经过代理。若项目要求使用代理，请取消。"
                          : "。仅连接本机服务。"}
                      </p>
                      <p className="fy-tool-catalog-note">
                        仅申请一次只读连接并列出工具目录，不执行工具，不附带本机环境或认证信息。此次检查无法核实其他软件会怎样使用工具。
                      </p>
                      {isApprovalInvalidatedState(data.state) ? (
                        <p className="fy-tool-catalog-note">
                          旧批准不能沿用，本次确认仅用于这次目录检查。
                        </p>
                      ) : null}
                      {requiresBudgetConfirmation ? (
                        <p className="fy-tool-catalog-note">
                          当前预算已达到 100%
                          上限，请另行确认后再决定是否继续检查。
                        </p>
                      ) : null}
                      <div className="fy-tool-catalog-actions">
                        <Button
                          tabIndex={0}
                          onClick={() => void handleConfirmProbe()}
                          disabled={busy}
                        >
                          {phase === "probing"
                            ? "正在检查目录…"
                            : "确认检查目录"}
                        </Button>
                        <Button
                          tabIndex={0}
                          onClick={handleCancelConfirm}
                          disabled={busy}
                        >
                          取消
                        </Button>
                      </div>
                    </div>
                  ) : null}
                </>
              ) : null}

              <div className="fy-tool-catalog-actions">
                {data !== null &&
                data.supportsCatalog &&
                data.token !== null &&
                !confirming ? (
                  <Button
                    tabIndex={0}
                    onClick={handleStartConfirm}
                    disabled={busy}
                  >
                    {phase === "probing" ? "正在检查目录…" : "检查工具目录"}
                  </Button>
                ) : null}
                <Button
                  tabIndex={0}
                  onClick={() => void runRead()}
                  disabled={busy}
                >
                  {phase === "reading" ? "正在读取…" : "重新读取"}
                </Button>
              </div>

              <p className="fy-tool-catalog-note">{ESTIMATION_NOTE}</p>
              <p className="fy-tool-catalog-note">{BOUNDARY_NOTE}</p>
            </div>
          ) : null}
        </CollapsibleContent>
      </section>
    </Collapsible>
  );
}
