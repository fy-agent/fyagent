import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import type { AgentCatalogId } from "../../../shared/features/directory";
import {
  WORKBENCH_MEMORY_MAX_TEXT_CHARS,
  containsSuspectedSensitiveContent,
  countUnicodeChars,
  extractWorkbenchMemoryErrorCode,
  isStrictNonEmptyAgentSubset,
  parseWorkbenchMemorySnapshot,
  sanitizeWorkbenchMemoryScope,
  sanitizeWorkbenchMemoryUpdateRequest,
  validateMemoryText,
  type Capture,
  type Item,
  type MemoryChange,
  type WorkbenchMemoryPort,
  type WorkbenchMemorySnapshot,
} from "../../../shared/features/workbench-memory";
import { Button } from "../../../shared/ui/Button";
import { ConfirmDialog } from "../../../shared/ui/Dialog";
import { usePersistentVisibility } from "../../../shared/ui/PersistentSurface";
import {
  Badge,
  EmptyState,
  InlineNotice,
  Spinner,
} from "../../../shared/ui/primitives";

import {
  ConfirmCaptureDialog,
  type ConfirmCapturePayload,
} from "./ConfirmCaptureDialog";
import {
  describeMemoryError,
  excerptUnicode,
  formatExpiryDate,
  formatMemoryTimestamp,
  getMemoryAgentOption,
} from "./helpers";
import { NarrowAgentsDialog } from "./NarrowAgentsDialog";
import "./workbench-memory.css";

export interface WorkbenchMemoryProps {
  readonly port: WorkbenchMemoryPort;
  readonly scope: string;
  readonly active: boolean;
  readonly onDirtyChange?: (dirty: boolean) => void;
}

type FeedbackNotice = {
  readonly tone: "info" | "warning" | "error";
  readonly message: string;
};

const REQUEST_TIMEOUT_MS = 60_000;

function WorkbenchMemoryWorkspace({
  port,
  scope,
  visible,
  onDirtyChange,
}: {
  readonly onDirtyChange?: (dirty: boolean) => void;
  readonly port: WorkbenchMemoryPort;
  readonly scope: string;
  readonly visible: boolean;
}) {
  const dialogOriginRef = useRef<HTMLElement | null>(null);
  const requestEpochRef = useRef(0);
  const inFlightRef = useRef(false);

  const [snapshot, setSnapshot] = useState<WorkbenchMemorySnapshot | null>(
    null,
  );
  const [busyLabel, setBusyLabel] = useState<string | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [feedback, setFeedback] = useState<FeedbackNotice | null>(null);
  const [verificationRequired, setVerificationRequired] = useState(false);

  const [captureDraft, setCaptureDraft] = useState("");
  const hasDraft = captureDraft.length > 0;
  useEffect(() => {
    onDirtyChange?.(hasDraft);
  }, [onDirtyChange, hasDraft]);
  useEffect(() => () => onDirtyChange?.(false), [onDirtyChange]);
  const [confirmTarget, setConfirmTarget] = useState<Capture | null>(null);
  const [confirmServerError, setConfirmServerError] = useState<string | null>(
    null,
  );
  const [narrowTarget, setNarrowTarget] = useState<Item | null>(null);
  const [withdrawTarget, setWithdrawTarget] = useState<Item | null>(null);

  const [prevVisible, setPrevVisible] = useState(visible);
  if (prevVisible !== visible) {
    setPrevVisible(visible);
    if (!visible) {
      setConfirmTarget(null);
      setConfirmServerError(null);
      setNarrowTarget(null);
      setWithdrawTarget(null);
      setBusyLabel(null);
    }
  }

  const runRead = useCallback(
    async (notifyRefreshed: boolean) => {
      if (inFlightRef.current) return;
      const epoch = requestEpochRef.current + 1;
      requestEpochRef.current = epoch;
      inFlightRef.current = true;
      setBusyLabel("正在读取项目记忆…");
      setLoadError(null);
      if (notifyRefreshed) {
        setFeedback(null);
      }

      let timedOut = false;
      const timer = window.setTimeout(() => {
        if (requestEpochRef.current !== epoch) return;
        timedOut = true;
        inFlightRef.current = false;
        setBusyLabel(null);
        setLoadError("读取超时，请点击重新读取再试。");
      }, REQUEST_TIMEOUT_MS);

      try {
        const raw = await port.read(scope);
        if (requestEpochRef.current !== epoch || timedOut) return;
        const parsed = parseWorkbenchMemorySnapshot(raw, scope, {
          requireRevision: false,
        });
        if (!parsed.ok) {
          setLoadError(
            "返回的数据与当前项目不一致，已拦截显示，请点击重新读取。",
          );
          setFeedback({
            tone: "error",
            message: "返回的数据与当前项目不一致，已拦截显示，请重新读取。",
          });
          return;
        }
        setSnapshot(parsed.value);
        setVerificationRequired(false);
        setLoadError(null);
        setConfirmTarget(null);
        setConfirmServerError(null);
        setNarrowTarget(null);
        setWithdrawTarget(null);
        if (notifyRefreshed) {
          setFeedback({ tone: "info", message: "已重新读取当前记忆。" });
        }
      } catch (error) {
        if (requestEpochRef.current !== epoch || timedOut) return;
        const code = extractWorkbenchMemoryErrorCode(error);
        const described = describeMemoryError(code, "read");
        setLoadError(described.message);
        setFeedback({ tone: "error", message: described.message });
      } finally {
        window.clearTimeout(timer);
        if (requestEpochRef.current === epoch && !timedOut) {
          inFlightRef.current = false;
          setBusyLabel(null);
        }
      }
    },
    [port, scope],
  );

  useEffect(() => {
    if (!visible) {
      requestEpochRef.current += 1;
      inFlightRef.current = false;
      return;
    }
    const timer = window.setTimeout(() => {
      void runRead(false);
    }, 0);
    return () => {
      window.clearTimeout(timer);
      requestEpochRef.current += 1;
      inFlightRef.current = false;
    };
  }, [visible, runRead]);

  const runUpdate = useCallback(
    async (
      label: string,
      change: MemoryChange,
      successMessage: string,
      onAccepted?: () => void,
      onRejected?: (message: string, requiresVerification: boolean) => void,
    ) => {
      if (!snapshot || inFlightRef.current || verificationRequired) return;
      const request = sanitizeWorkbenchMemoryUpdateRequest({
        expectedRevision: snapshot.revision,
        change,
      });
      if (!request.ok) {
        const described = describeMemoryError(request.error, "update");
        setFeedback({ tone: "error", message: described.message });
        onRejected?.(described.message, false);
        return;
      }

      const epoch = requestEpochRef.current + 1;
      requestEpochRef.current = epoch;
      inFlightRef.current = true;
      setBusyLabel(label);
      setFeedback(null);

      let timedOut = false;
      const timer = window.setTimeout(() => {
        if (requestEpochRef.current !== epoch) return;
        timedOut = true;
        inFlightRef.current = false;
        setBusyLabel(null);
        setVerificationRequired(true);
        setConfirmTarget(null);
        setConfirmServerError(null);
        setNarrowTarget(null);
        setWithdrawTarget(null);
        setFeedback({
          tone: "error",
          message:
            "等待超时，无法确认本次更改是否已完成，请先重新读取核对，不会自动重发。",
        });
      }, REQUEST_TIMEOUT_MS);

      try {
        const raw = await port.update(scope, request.value);
        if (requestEpochRef.current !== epoch || timedOut) return;
        const parsed = parseWorkbenchMemorySnapshot(raw, scope, {
          requireRevision: true,
        });
        if (!parsed.ok) {
          setVerificationRequired(true);
          setConfirmTarget(null);
          setConfirmServerError(null);
          setNarrowTarget(null);
          setWithdrawTarget(null);
          setFeedback({
            tone: "error",
            message: "无法确认本次更改结果，请先重新读取核对，不会自动重发。",
          });
          return;
        }
        setSnapshot(parsed.value);
        setVerificationRequired(false);
        onAccepted?.();
        setFeedback({ tone: "info", message: successMessage });
      } catch (error) {
        if (requestEpochRef.current !== epoch || timedOut) return;
        const code = extractWorkbenchMemoryErrorCode(error);
        const described = describeMemoryError(code, "update");
        if (described.requiresVerification) {
          setVerificationRequired(true);
          setConfirmTarget(null);
          setConfirmServerError(null);
          setNarrowTarget(null);
          setWithdrawTarget(null);
        }
        setFeedback({ tone: "error", message: described.message });
        onRejected?.(described.message, described.requiresVerification);
      } finally {
        window.clearTimeout(timer);
        if (requestEpochRef.current === epoch && !timedOut) {
          inFlightRef.current = false;
          setBusyLabel(null);
        }
      }
    },
    [port, scope, snapshot, verificationRequired],
  );

  const captures = useMemo(
    () =>
      (snapshot?.captures ?? []).filter(
        (entry) => entry.confidence === "unknown",
      ),
    [snapshot],
  );

  const items = useMemo(
    () =>
      (snapshot?.items ?? []).filter(
        (entry) => entry.confidence === "user_confirmed",
      ),
    [snapshot],
  );

  const ruleKeyCounts = useMemo(() => {
    const counts = new Map<string, number>();
    for (const item of items) {
      if (item.ruleKey !== null) {
        counts.set(item.ruleKey, (counts.get(item.ruleKey) ?? 0) + 1);
      }
    }
    return counts;
  }, [items]);

  const existingRuleKeys = useMemo(
    () => new Set<string>(ruleKeyCounts.keys()),
    [ruleKeyCounts],
  );

  const reviewDueCount = useMemo(
    () => captures.filter((entry) => entry.reviewDue).length,
    [captures],
  );

  const captureChars = countUnicodeChars(captureDraft);
  const captureSensitive = containsSuspectedSensitiveContent(captureDraft);
  const captureValidation =
    captureDraft.length > 0 ? validateMemoryText(captureDraft) : null;
  const captureDraftError =
    captureDraft.length === 0
      ? null
      : captureChars > WORKBENCH_MEMORY_MAX_TEXT_CHARS
        ? `正文不能超过 ${WORKBENCH_MEMORY_MAX_TEXT_CHARS} 个字符。`
        : captureSensitive
          ? "检测到疑似密钥、口令或敏感信息，请先删除后再保存。"
          : captureDraft.trim().length > 0 &&
              captureValidation &&
              !captureValidation.ok
            ? "正文包含不受支持的字符，请检查后再试。"
            : null;

  const isBusy = busyLabel !== null;
  const writesLocked = isBusy || verificationRequired || snapshot === null;
  const canSubmitCapture =
    !writesLocked &&
    captureDraft.trim().length > 0 &&
    captureDraftError === null;

  const handleCaptureSubmit = () => {
    if (!canSubmitCapture) return;
    void runUpdate(
      "正在加入待审收件箱…",
      { kind: "capture", text: captureDraft },
      "已加入本项目待审收件箱。",
      () => setCaptureDraft(""),
    );
  };

  const handleDismiss = (capture: Capture) => {
    void runUpdate(
      "正在丢弃待审内容…",
      { kind: "dismiss", id: capture.id, version: capture.version },
      "已丢弃该条待审内容。",
    );
  };

  const handleConfirmCapture = (payload: ConfirmCapturePayload) => {
    setConfirmServerError(null);
    void runUpdate(
      "正在保存确认记忆…",
      {
        kind: "confirm",
        id: payload.id,
        version: payload.version,
        text: payload.text,
        scope: payload.scope,
        allowedAgents: payload.allowedAgents,
        expiresAtMs: payload.expiresAtMs,
        ruleKey: payload.ruleKey,
      },
      "已保存为确认记忆。",
      () => {
        setConfirmTarget(null);
        setConfirmServerError(null);
      },
      (message, requiresVerification) => {
        if (!requiresVerification) {
          setConfirmServerError(message);
        }
      },
    );
  };

  const handleTogglePause = (item: Item) => {
    if (item.expired) return;
    const nextPaused = !item.paused;
    void runUpdate(
      nextPaused ? "正在暂停记忆…" : "正在恢复记忆…",
      { kind: "pause", id: item.id, version: item.version, paused: nextPaused },
      nextPaused ? "已暂停这条记忆。" : "已恢复这条记忆。",
    );
  };

  const handleNarrowAgents = (allowedAgents: AgentCatalogId[]) => {
    if (
      !narrowTarget ||
      !isStrictNonEmptyAgentSubset(narrowTarget.allowedAgents, allowedAgents)
    ) {
      return;
    }
    void runUpdate(
      "正在缩小授权范围…",
      {
        kind: "narrow",
        id: narrowTarget.id,
        version: narrowTarget.version,
        allowedAgents,
      },
      "已缩小授权范围。",
      () => setNarrowTarget(null),
    );
  };

  const handleWithdrawConfirm = () => {
    if (!withdrawTarget) return;
    void runUpdate(
      "正在撤回记忆…",
      {
        kind: "withdraw",
        id: withdrawTarget.id,
        version: withdrawTarget.version,
      },
      "已撤回该条记忆。",
      () => setWithdrawTarget(null),
    );
  };

  const handleRetryCleanup = () => {
    void runUpdate(
      "正在重试本地清理…",
      { kind: "retryCleanup" },
      "已提交本地清理重试。",
    );
  };

  if (!visible) {
    return null;
  }

  if (snapshot === null && isBusy) {
    return (
      <div className="fy-workbench-memory">
        <EmptyState title="正在读取工作台记忆">
          <Spinner label="正在读取工作台记忆" />
        </EmptyState>
      </div>
    );
  }

  if (snapshot === null && loadError) {
    return (
      <div className="fy-workbench-memory">
        <InlineNotice tone="error">{loadError}</InlineNotice>
        <EmptyState
          title="暂时无法加载项目记忆"
          description="请重新读取后再继续查看或管理记忆权限。"
          actions={
            <Button
              className="fy-control-button-primary"
              onClick={() => void runRead(true)}
            >
              重新读取
            </Button>
          }
        />
      </div>
    );
  }

  return (
    <div className="fy-workbench-memory" data-testid="workbench-memory">
      <div className="fy-wm-toolbar">
        <div className="fy-wm-summary">
          <Badge tone={captures.length > 0 ? "warning" : "neutral"}>
            待审 {captures.length}
          </Badge>
          <Badge tone="accent">已确认 {items.length}</Badge>
          {reviewDueCount > 0 ? (
            <Badge tone="danger">待尽快审核 {reviewDueCount}</Badge>
          ) : null}
          {isBusy ? (
            <span className="fy-wm-busy-inline">
              <Spinner label={busyLabel} />
              <span>{busyLabel}</span>
            </span>
          ) : null}
        </div>
        <div className="fy-wm-toolbar-actions">
          <Button disabled={isBusy} onClick={() => void runRead(true)}>
            重新读取
          </Button>
        </div>
      </div>

      {feedback ? (
        <InlineNotice tone={feedback.tone}>
          <div className="fy-wm-notice-row">
            <span>{feedback.message}</span>
            {verificationRequired ? (
              <Button
                className="fy-control-button-primary"
                disabled={isBusy}
                onClick={() => void runRead(true)}
              >
                重新读取核对
              </Button>
            ) : null}
          </div>
        </InlineNotice>
      ) : null}

      {snapshot && snapshot.cleanupPending > 0 ? (
        <InlineNotice tone="warning">
          <div className="fy-wm-notice-row">
            <span>
              有 {snapshot.cleanupPending}{" "}
              项本地清理待完成，不影响已撤回记忆的停用状态。
            </span>
            <Button disabled={writesLocked} onClick={handleRetryCleanup}>
              重试清理
            </Button>
          </div>
        </InlineNotice>
      ) : null}

      <section className="fy-wm-panel" aria-labelledby="wm-capture-heading">
        <div className="fy-wm-section-head">
          <h2 id="wm-capture-heading">记录待审记忆</h2>
          <span
            className={
              captureChars > WORKBENCH_MEMORY_MAX_TEXT_CHARS
                ? "fy-wm-counter fy-wm-counter-over"
                : "fy-wm-counter"
            }
          >
            {captureChars} / {WORKBENCH_MEMORY_MAX_TEXT_CHARS}
          </span>
        </div>
        <form
          className="fy-wm-capture-form"
          onSubmit={(event) => {
            event.preventDefault();
            handleCaptureSubmit();
          }}
        >
          <textarea
            id="wm-capture-input"
            aria-label="待审记忆正文"
            className="fy-control-textarea fy-wm-textarea"
            rows={3}
            value={captureDraft}
            disabled={writesLocked}
            aria-invalid={captureDraftError !== null}
            placeholder="输入想记住的项目约定或偏好，例如输出格式、术语约束"
            onChange={(event) => setCaptureDraft(event.target.value)}
          />
          {captureDraftError ? (
            <InlineNotice tone="error">{captureDraftError}</InlineNotice>
          ) : null}
          <div className="fy-wm-capture-footer">
            <p className="fy-wm-hint">
              仅加入本项目待审收件箱，审核确认前绝不会自动使用。请勿记录密钥、口令或隐私证件号。
            </p>
            <Button
              type="submit"
              className="fy-control-button-primary"
              disabled={!canSubmitCapture}
            >
              加入待审
            </Button>
          </div>
        </form>
      </section>

      <section className="fy-wm-panel" aria-labelledby="wm-inbox-heading">
        <div className="fy-wm-section-head">
          <h2 id="wm-inbox-heading">待审收件箱</h2>
          <Badge tone={captures.length > 0 ? "warning" : "neutral"}>
            {captures.length} 条
          </Badge>
        </div>
        {captures.length === 0 ? (
          <p className="fy-wm-empty-text">暂无待审记忆。</p>
        ) : (
          <div className="fy-wm-list">
            {captures.map((capture) => (
              <article key={capture.id} className="fy-wm-card">
                <div className="fy-wm-card-head">
                  <div className="fy-wm-badges">
                    <Badge tone="warning">待审核（未使用）</Badge>
                    {capture.reviewDue ? (
                      <Badge tone="danger">需要尽快审核</Badge>
                    ) : null}
                  </div>
                  <span className="fy-wm-meta">
                    手动记录 · {formatMemoryTimestamp(capture.capturedAtMs)}
                  </span>
                </div>
                <p className="fy-wm-card-text">{capture.text}</p>
                <div className="fy-wm-card-actions">
                  <Button
                    className="fy-control-button-primary"
                    dialogOriginRef={dialogOriginRef}
                    disabled={writesLocked}
                    onClick={() => {
                      setConfirmServerError(null);
                      setConfirmTarget(capture);
                    }}
                  >
                    审核并确认
                  </Button>
                  <Button
                    disabled={writesLocked}
                    onClick={() => handleDismiss(capture)}
                  >
                    丢弃
                  </Button>
                </div>
              </article>
            ))}
          </div>
        )}
      </section>

      <section className="fy-wm-panel" aria-labelledby="wm-items-heading">
        <div className="fy-wm-section-head">
          <h2 id="wm-items-heading">已确认记忆</h2>
          <Badge tone="accent">{items.length} 条</Badge>
        </div>
        {items.length === 0 ? (
          <p className="fy-wm-empty-text">
            暂无已确认记忆。只有经你审核确认后的内容才会出现在这里。
          </p>
        ) : (
          <div className="fy-wm-list">
            {items.map((item) => {
              const hasRuleConflict =
                item.ruleKey !== null &&
                (ruleKeyCounts.get(item.ruleKey) ?? 0) > 1;
              const canNarrow = !writesLocked && item.allowedAgents.length > 1;
              return (
                <article
                  key={item.id}
                  className={
                    item.paused || item.expired
                      ? "fy-wm-card fy-wm-card-muted"
                      : "fy-wm-card"
                  }
                >
                  <div className="fy-wm-card-head">
                    <div className="fy-wm-badges">
                      <Badge
                        tone={item.scope === "project" ? "accent" : "neutral"}
                      >
                        {item.scope === "project" ? "本项目" : "个人通用"}
                      </Badge>
                      {item.expired ? (
                        <Badge tone="warning">已到期（停用）</Badge>
                      ) : item.paused ? (
                        <Badge tone="warning">已暂停</Badge>
                      ) : (
                        <Badge tone="ok">生效中</Badge>
                      )}
                      {item.ruleKey !== null ? (
                        <Badge tone="neutral">规则键：{item.ruleKey}</Badge>
                      ) : null}
                      {hasRuleConflict ? (
                        <Badge tone="warning">同名规则键</Badge>
                      ) : null}
                    </div>
                    <span className="fy-wm-meta">
                      {item.expiresAtMs === null
                        ? "人工管理"
                        : item.expired
                          ? `已于 ${formatExpiryDate(item.expiresAtMs)} 到期`
                          : `到期：${formatExpiryDate(item.expiresAtMs)}`}
                    </span>
                  </div>

                  <p className="fy-wm-card-text">{item.text}</p>

                  <div className="fy-wm-agents-line">
                    <span className="fy-wm-meta">授权软件：</span>
                    <div className="fy-wm-badges">
                      {item.allowedAgents.map((agentId) => (
                        <Badge
                          key={agentId}
                          tone={agentId === "codex" ? "accent" : "neutral"}
                        >
                          {getMemoryAgentOption(agentId).badgeLabel}
                        </Badge>
                      ))}
                    </div>
                  </div>

                  <div className="fy-wm-card-actions">
                    {!item.expired ? (
                      <Button
                        disabled={writesLocked}
                        onClick={() => handleTogglePause(item)}
                      >
                        {item.paused ? "恢复使用" : "暂停使用"}
                      </Button>
                    ) : null}
                    <Button
                      dialogOriginRef={dialogOriginRef}
                      disabled={!canNarrow}
                      title={
                        item.allowedAgents.length <= 1
                          ? "仅剩 1 个授权软件，无法继续缩小"
                          : undefined
                      }
                      onClick={() => setNarrowTarget(item)}
                    >
                      缩小授权
                    </Button>
                    <Button
                      className="fy-control-button-danger"
                      dialogOriginRef={dialogOriginRef}
                      disabled={writesLocked}
                      onClick={() => setWithdrawTarget(item)}
                    >
                      撤回
                    </Button>
                  </div>
                </article>
              );
            })}
          </div>
        )}
      </section>

      <ConfirmCaptureDialog
        capture={visible ? confirmTarget : null}
        existingRuleKeys={existingRuleKeys}
        pending={isBusy}
        serverError={confirmServerError}
        originRef={dialogOriginRef}
        onCancel={() => {
          setConfirmTarget(null);
          setConfirmServerError(null);
        }}
        onConfirm={handleConfirmCapture}
      />

      <NarrowAgentsDialog
        item={visible ? narrowTarget : null}
        pending={isBusy}
        originRef={dialogOriginRef}
        onCancel={() => setNarrowTarget(null)}
        onConfirm={handleNarrowAgents}
      />

      <ConfirmDialog
        open={visible && withdrawTarget !== null}
        originRef={dialogOriginRef}
        pending={isBusy}
        danger
        title="撤回这条记忆？"
        description="撤回后工作台将停止使用并清理本地记录。撤回不会删除已发送到外部软件的历史记录。"
        confirmLabel="确认撤回"
        onCancel={() => setWithdrawTarget(null)}
        onConfirm={handleWithdrawConfirm}
      >
        {withdrawTarget ? (
          <p className="fy-wm-excerpt">
            {excerptUnicode(withdrawTarget.text, 140)}
          </p>
        ) : null}
      </ConfirmDialog>
    </div>
  );
}

export function WorkbenchMemory({
  port,
  scope,
  active,
  onDirtyChange,
}: WorkbenchMemoryProps) {
  const visible = usePersistentVisibility() && active;
  const validatedScope = sanitizeWorkbenchMemoryScope(scope);

  if (!validatedScope.ok) {
    if (!visible) return null;
    return (
      <div className="fy-workbench-memory" data-testid="workbench-memory">
        <InlineNotice tone="error">
          项目标识无效，无法读取或管理该项目的工作台记忆。
        </InlineNotice>
      </div>
    );
  }

  return (
    <WorkbenchMemoryWorkspace
      key={validatedScope.value}
      port={port}
      scope={validatedScope.value}
      visible={visible}
      onDirtyChange={onDirtyChange}
    />
  );
}
