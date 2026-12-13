import { useCallback, useEffect, useId, useRef, useState } from "react";

import {
  PALETTE_IMPORT_CANONICAL_HOST,
  PALETTE_IMPORT_TTL_MS,
  classifyPaletteImportError,
  isPaletteImportPreviewCurrent,
  parsePaletteImportApplyResult,
  parsePaletteImportPreview,
  parsePaletteImportReceipts,
  parsePaletteImportTicket,
  type PaletteImportApplyStatus,
  type PaletteImportModel,
  type PaletteImportPort,
  type PaletteImportPreview,
  type PaletteImportReceipt,
} from "../../shared/features/palette-import";
import { Button } from "../../shared/ui/Button";
import { Badge, InlineNotice, Spinner } from "../../shared/ui/primitives";
import { PaletteImportReview } from "./PaletteImportReview";

type NoticeReason = "rejected" | "expired" | "blurred";
type SubmittedOutcome = PaletteImportApplyStatus | "disconnected";
type ReceiptErrorReason = "invalid_result" | "failed";

type ImportState =
  | { readonly phase: "idle" }
  | { readonly phase: "loading" }
  | { readonly phase: "ready"; readonly preview: PaletteImportPreview }
  | { readonly phase: "unchanged"; readonly preview: PaletteImportPreview }
  | { readonly phase: "applying"; readonly preview: PaletteImportPreview }
  | { readonly phase: "notice"; readonly reason: NoticeReason }
  | {
      readonly phase: "submitted";
      readonly outcome: SubmittedOutcome;
      readonly model: PaletteImportModel;
      readonly orderId: string;
    };

type ReceiptState =
  | { readonly status: "idle" }
  | { readonly status: "loading" }
  | {
      readonly status: "loaded";
      readonly matchedOrderId: string | null;
      readonly receipts: readonly PaletteImportReceipt[];
    }
  | { readonly status: "error"; readonly reason: ReceiptErrorReason };

const PRE_CLICK_DISCLOSURE =
  "仅识别 OpenAI 官方地址的 .env 三项（OPENAI_API_KEY、OPENAI_BASE_URL、OPENAI_MODEL），仅在本机处理，不发送任何内容。";

const RECEIPT_SCOPE_NOTE =
  "仅展示当前项目该入口最近的 Codex 配置确认结果（不代表当前运行配置），请以「连接与能力 → 模型配置」或 Codex 实际使用为准。";

const RECEIPT_STATUS_META: Readonly<
  Record<
    PaletteImportApplyStatus,
    {
      readonly label: string;
      readonly detail: string;
      readonly badgeTone: "ok" | "warning" | "danger";
    }
  >
> = {
  saved: {
    label: "已确认保存",
    detail:
      "当前项目此入口最近的 Codex 配置确认结果：已保存本机配置（不代表当前运行状态）。",
    badgeTone: "ok",
  },
  rejected: {
    label: "已拒绝",
    detail: "当前项目此入口最近的 Codex 配置确认结果：未保存新配置。",
    badgeTone: "danger",
  },
  review: {
    label: "待核对",
    detail:
      "当前项目此入口最近的 Codex 配置确认结果：结果待核对，请勿重复写入。",
    badgeTone: "warning",
  },
};

function formatReceiptIsoTime(createdAtSeconds: number): string {
  const date = new Date(createdAtSeconds * 1000);
  return Number.isFinite(date.getTime()) ? date.toISOString() : "";
}

function formatReceiptTime(createdAtSeconds: number): string {
  const date = new Date(createdAtSeconds * 1000);
  if (!Number.isFinite(date.getTime())) {
    return "时间未知";
  }
  return date.toLocaleString("zh-CN", { hour12: false });
}

function receiptErrorCopy(reason: ReceiptErrorReason): string {
  return reason === "invalid_result"
    ? "读取到的导入记录格式异常，已忽略该结果且不会自动写入。请前往「连接与能力 → 模型配置」或「变更历史」核对当前配置。"
    : "暂时无法读取导入记录，不会自动重试写入。请稍后再试，或前往「连接与能力 → 模型配置」或「变更历史」核对当前配置。";
}

function noticeCopy(reason: NoticeReason): {
  readonly tone: "error" | "warning";
  readonly text: string;
} {
  switch (reason) {
    case "rejected":
      return {
        tone: "error",
        text: "未能从剪贴板识别可用的 Codex 配置。仅支持 OpenAI 官方地址（api.openai.com/v1）及受支持模型的 .env 三项，请核对剪贴板内容后重试。",
      };
    case "expired":
      return {
        tone: "warning",
        text: "本次预览已过期并已关闭，未写入任何配置。如需导入，请重新点击预览。",
      };
    case "blurred":
      return {
        tone: "warning",
        text: "窗口已失去焦点，本次预览已自动关闭且未写入任何配置。如需导入，请重新点击预览。",
      };
  }
}

function submittedCopy(
  outcome: SubmittedOutcome,
  model: PaletteImportModel,
): {
  readonly tone: "info" | "warning" | "error";
  readonly text: string;
} {
  switch (outcome) {
    case "saved":
      return {
        tone: "info",
        text: `已保存本机 Codex 配置（地址：${PALETTE_IMPORT_CANONICAL_HOST}，模型：${model}）。请前往「连接与能力 → 模型配置」或在 Codex 中新建会话核对实际配置。`,
      };
    case "review":
      return {
        tone: "warning",
        text: "当前无法确认本次 Codex 配置是否已完整更新，已停止再次写入。请前往「连接与能力 → 模型配置」或「变更历史」核对已有记录。",
      };
    case "disconnected":
      return {
        tone: "warning",
        text: "提交期间连接中断，无法确认配置是否已保存，已停止重试。请前往「连接与能力 → 模型配置」或「变更历史」核对已有记录，请勿盲目重复写入。",
      };
    case "rejected":
      return {
        tone: "error",
        text: "本次变更已被拒绝，未保存新配置。请前往「连接与能力 → 模型配置」或「变更历史」核对已有记录后再决定下一步。",
      };
  }
}

export function PaletteImportSection({
  open,
  port,
  onStartPreview,
  onInspectModels,
  onInspectChangeHistory,
}: {
  open: boolean;
  port: PaletteImportPort;
  onStartPreview?: () => void;
  onInspectModels?: () => void;
  onInspectChangeHistory?: () => void;
}) {
  const disclosureId = useId();
  const summaryHeadingId = useId();
  const previewNotice = useRef<HTMLDivElement>(null);
  const receiptNotice = useRef<HTMLDivElement>(null);
  const receiptIntro = useRef<HTMLParagraphElement>(null);
  const previewButtonRef = useRef<HTMLButtonElement>(null);
  const cancelButtonRef = useRef<HTMLButtonElement>(null);
  const dismissButtonRef = useRef<HTMLButtonElement>(null);
  const resultActionRef = useRef<HTMLButtonElement>(null);
  const generationRef = useRef(0);
  const receiptGenerationRef = useRef(0);
  const activeTicketRef = useRef<string | null>(null);
  const releasedTicketsRef = useRef(new Set<string>());
  const applyDispatchedRef = useRef(false);
  const restorePreviewFocusRef = useRef(false);
  const [state, setState] = useState<ImportState>({ phase: "idle" });
  const [receiptState, setReceiptState] = useState<ReceiptState>({
    status: "idle",
  });
  const [prevOpen, setPrevOpen] = useState(open);
  const [prevPort, setPrevPort] = useState(port);

  if (prevOpen !== open || prevPort !== port) {
    setPrevOpen(open);
    setPrevPort(port);
    if (!open || prevPort !== port) {
      setState({ phase: "idle" });
      setReceiptState({ status: "idle" });
    }
  }

  const invalidateReceipts = useCallback(() => {
    receiptGenerationRef.current += 1;
    setReceiptState({ status: "idle" });
  }, []);

  const releaseTicket = useCallback(
    (ticket: string | null) => {
      if (!ticket || releasedTicketsRef.current.has(ticket)) {
        if (ticket && activeTicketRef.current === ticket) {
          activeTicketRef.current = null;
        }
        return;
      }
      releasedTicketsRef.current.add(ticket);
      if (activeTicketRef.current === ticket) {
        activeTicketRef.current = null;
      }
      void port.cancel(ticket).catch(() => {});
    },
    [port],
  );

  // Release any active ticket and invalidate late async arrivals on unmount or port change.
  useEffect(() => {
    const released = releasedTicketsRef.current;
    return () => {
      generationRef.current += 1;
      receiptGenerationRef.current += 1;
      applyDispatchedRef.current = false;
      const ticket = activeTicketRef.current;
      if (ticket && !released.has(ticket)) {
        released.add(ticket);
        activeTicketRef.current = null;
        void port.cancel(ticket).catch(() => {});
      }
    };
  }, [port]);

  // Immediately invalidate and release ticket when dialog closes.
  useEffect(() => {
    if (open) return;
    generationRef.current += 1;
    receiptGenerationRef.current += 1;
    releaseTicket(activeTicketRef.current);
    applyDispatchedRef.current = false;
    restorePreviewFocusRef.current = false;
  }, [open, releaseTicket]);

  // Release ticket and close confirmation on window blur or tab/window hide.
  useEffect(() => {
    if (!open || (state.phase !== "loading" && state.phase !== "ready")) {
      return;
    }
    const abortForFocusLoss = () => {
      generationRef.current += 1;
      invalidateReceipts();
      releaseTicket(activeTicketRef.current);
      restorePreviewFocusRef.current = true;
      setState({ phase: "notice", reason: "blurred" });
    };
    const handleWindowBlur = (event: FocusEvent) => {
      if (event.target !== event.currentTarget) return;
      abortForFocusLoss();
    };
    const handleVisibilityChange = () => {
      if (document.hidden) {
        abortForFocusLoss();
      }
    };
    window.addEventListener("blur", handleWindowBlur);
    document.addEventListener("visibilitychange", handleVisibilityChange);
    return () => {
      window.removeEventListener("blur", handleWindowBlur);
      document.removeEventListener("visibilitychange", handleVisibilityChange);
    };
  }, [invalidateReceipts, open, releaseTicket, state.phase]);

  // Enforce the 60s short-lived confirmation window strictly.
  useEffect(() => {
    if (!open || state.phase !== "ready") return;
    const myGen = generationRef.current;
    const { preview } = state;
    const remainingMs = Math.min(
      PALETTE_IMPORT_TTL_MS,
      Math.max(0, preview.expiresAt - Date.now()),
    );
    const timer = window.setTimeout(() => {
      if (generationRef.current !== myGen) return;
      generationRef.current += 1;
      invalidateReceipts();
      releaseTicket(preview.ticket);
      restorePreviewFocusRef.current = true;
      setState({ phase: "notice", reason: "expired" });
    }, remainingMs);
    return () => window.clearTimeout(timer);
  }, [invalidateReceipts, open, releaseTicket, state]);

  // Keep keyboard focus anchored cleanly across state transitions.
  useEffect(() => {
    if (!open) return;
    if (state.phase === "ready" || state.phase === "unchanged") {
      // Review starts at the summary. The first tab stop is always the
      // non-writing action, even when the details extend below the window.
      const heading = document.getElementById(summaryHeadingId);
      heading?.focus({ preventScroll: true });
      heading?.scrollIntoView?.({ block: "start", behavior: "instant" });
      return;
    }
    if (state.phase === "submitted") {
      resultActionRef.current?.focus();
      resultActionRef.current?.scrollIntoView?.({ block: "nearest" });
      return;
    }
    if (
      (state.phase === "idle" || state.phase === "notice") &&
      restorePreviewFocusRef.current
    ) {
      restorePreviewFocusRef.current = false;
      if (state.phase === "notice") {
        previewNotice.current?.focus({ preventScroll: true });
        previewNotice.current?.scrollIntoView?.({
          block: "start",
          behavior: "instant",
        });
      } else {
        previewButtonRef.current?.focus();
        previewButtonRef.current?.scrollIntoView?.({ block: "nearest" });
      }
    }
  }, [open, state.phase, summaryHeadingId]);

  useEffect(() => {
    if (
      !open ||
      (receiptState.status !== "loaded" && receiptState.status !== "error")
    )
      return;
    const target =
      receiptState.status === "loaded"
        ? receiptIntro.current
        : receiptNotice.current;
    target?.focus({ preventScroll: true });
    target?.scrollIntoView?.({
      block: "start",
      behavior: "instant",
    });
  }, [open, receiptState]);

  const handleStartPreview = async () => {
    if (
      applyDispatchedRef.current ||
      state.phase === "loading" ||
      state.phase === "applying" ||
      state.phase === "submitted"
    ) {
      return;
    }

    onStartPreview?.();
    invalidateReceipts();
    releaseTicket(activeTicketRef.current);
    const myGen = ++generationRef.current;
    setState({ phase: "loading" });

    let ticket: string;
    try {
      const rawTicket = await port.begin();
      const parsedTicket = parsePaletteImportTicket(rawTicket);
      if (parsedTicket === null) {
        if (generationRef.current === myGen) {
          restorePreviewFocusRef.current = true;
          setState({ phase: "notice", reason: "rejected" });
        }
        return;
      }
      ticket = parsedTicket;
    } catch {
      if (generationRef.current === myGen) {
        restorePreviewFocusRef.current = true;
        setState({ phase: "notice", reason: "rejected" });
      }
      return;
    }

    if (generationRef.current !== myGen) {
      releaseTicket(ticket);
      return;
    }
    activeTicketRef.current = ticket;

    let rawPreview: unknown;
    try {
      rawPreview = await port.preview(ticket);
    } catch (error) {
      releaseTicket(ticket);
      if (generationRef.current === myGen) {
        const code = classifyPaletteImportError(error, "rejected");
        restorePreviewFocusRef.current = true;
        setState({
          phase: "notice",
          reason: code === "expired" ? "expired" : "rejected",
        });
      }
      return;
    }

    if (generationRef.current !== myGen) {
      releaseTicket(ticket);
      return;
    }

    const parsed = parsePaletteImportPreview(rawPreview, ticket);
    if (!parsed.ok) {
      releaseTicket(ticket);
      restorePreviewFocusRef.current = true;
      setState({
        phase: "notice",
        reason: parsed.error === "expired" ? "expired" : "rejected",
      });
      return;
    }

    const preview = parsed.value;
    if (preview.disposition === "unchanged") {
      releaseTicket(ticket);
      setState({ phase: "unchanged", preview });
      return;
    }

    setState({ phase: "ready", preview });
  };

  const handleCancel = () => {
    if (applyDispatchedRef.current) return;
    generationRef.current += 1;
    invalidateReceipts();
    releaseTicket(activeTicketRef.current);
    restorePreviewFocusRef.current = true;
    setState({ phase: "idle" });
  };

  const handleCheckReceipts = async () => {
    if (
      state.phase === "loading" ||
      state.phase === "applying" ||
      receiptState.status === "loading"
    ) {
      return;
    }

    const targetOrderId = state.phase === "submitted" ? state.orderId : null;
    const myReceiptGen = ++receiptGenerationRef.current;
    setReceiptState({ status: "loading" });

    let raw: unknown;
    try {
      raw = await port.getReceipts();
    } catch (error) {
      if (receiptGenerationRef.current !== myReceiptGen) return;
      const code = classifyPaletteImportError(error, "unavailable");
      setReceiptState({
        status: "error",
        reason: code === "invalid_result" ? "invalid_result" : "failed",
      });
      return;
    }

    if (receiptGenerationRef.current !== myReceiptGen) return;

    const parsed = parsePaletteImportReceipts(raw);
    if (parsed === null) {
      setReceiptState({ status: "error", reason: "invalid_result" });
      return;
    }

    setReceiptState({
      status: "loaded",
      matchedOrderId: targetOrderId,
      receipts: parsed,
    });
  };

  const handleConfirm = async () => {
    if (
      state.phase !== "ready" ||
      applyDispatchedRef.current ||
      activeTicketRef.current !== state.preview.ticket
    ) {
      return;
    }
    const { preview } = state;
    if (preview.disposition !== "create" && preview.disposition !== "reuse") {
      return;
    }
    if (!isPaletteImportPreviewCurrent(preview)) {
      generationRef.current += 1;
      invalidateReceipts();
      releaseTicket(preview.ticket);
      restorePreviewFocusRef.current = true;
      setState({ phase: "notice", reason: "expired" });
      return;
    }

    applyDispatchedRef.current = true;
    invalidateReceipts();
    const myGen = ++generationRef.current;
    // Ticket is consumed by apply; do not cancel it on subsequent close/unmount.
    releasedTicketsRef.current.add(preview.ticket);
    activeTicketRef.current = null;
    setState({ phase: "applying", preview });

    let rawResult: unknown;
    try {
      rawResult = await port.apply({
        ticket: preview.ticket,
        orderId: preview.orderId,
      });
    } catch {
      if (generationRef.current === myGen) {
        setState({
          phase: "submitted",
          outcome: "disconnected",
          model: preview.model,
          orderId: preview.orderId,
        });
      }
      return;
    }

    if (generationRef.current !== myGen) return;

    const parsed = parsePaletteImportApplyResult(rawResult, preview.orderId);
    if (parsed === null) {
      setState({
        phase: "submitted",
        outcome: "disconnected",
        model: preview.model,
        orderId: preview.orderId,
      });
      return;
    }

    setState({
      phase: "submitted",
      outcome: parsed.status,
      model: preview.model,
      orderId: preview.orderId,
    });
  };

  const showTrigger = state.phase !== "submitted";
  const receiptLoading = receiptState.status === "loading";
  const prioritizeReceiptCheck =
    state.phase === "submitted" &&
    (state.outcome === "disconnected" || state.outcome === "review");
  const matchedReceipt =
    receiptState.status === "loaded" && receiptState.matchedOrderId !== null
      ? (receiptState.receipts.find(
          (item) => item.orderId === receiptState.matchedOrderId,
        ) ?? null)
      : null;
  const historyReceipts =
    receiptState.status === "loaded"
      ? receiptState.matchedOrderId !== null
        ? receiptState.receipts.filter(
            (item) => item.orderId !== receiptState.matchedOrderId,
          )
        : receiptState.receipts
      : [];

  return (
    <section
      className="fy-system-safety-section"
      aria-label="本机剪贴板 Codex 配置预览"
      data-testid="palette-import-section"
      onFocusCapture={(event) => {
        if (event.target instanceof HTMLButtonElement) {
          event.target.scrollIntoView?.({
            block:
              event.target === previewButtonRef.current ? "start" : "nearest",
            behavior: "instant",
          });
        }
      }}
    >
      {showTrigger ? (
        <>
          <div className="fy-system-safety-head">
            <div className="fy-system-safety-row">
              <Button
                ref={previewButtonRef}
                tabIndex={0}
                aria-describedby={disclosureId}
                aria-busy={
                  state.phase === "loading" || state.phase === "applying"
                }
                disabled={
                  state.phase === "loading" || state.phase === "applying"
                }
                onClick={() => {
                  void handleStartPreview();
                }}
              >
                从剪贴板预览 Codex 配置
              </Button>
              {state.phase === "loading" ? (
                <Button tabIndex={0} onClick={handleCancel}>
                  取消
                </Button>
              ) : null}
            </div>
            <Button
              tabIndex={0}
              aria-busy={receiptLoading}
              disabled={
                receiptLoading ||
                state.phase === "loading" ||
                state.phase === "applying"
              }
              onClick={() => {
                void handleCheckReceipts();
              }}
            >
              核对导入记录
            </Button>
          </div>
          <p id={disclosureId}>{PRE_CLICK_DISCLOSURE}</p>
        </>
      ) : null}

      {state.phase === "loading" ? (
        <div role="status" aria-live="polite" className="fy-system-safety-row">
          <Spinner label="正在检查剪贴板中的 Codex 配置" />
          <span>正在本机检查剪贴板中的 Codex 配置…</span>
        </div>
      ) : null}

      {state.phase === "notice" ? (
        <div ref={previewNotice} tabIndex={-1}>
          <InlineNotice tone={noticeCopy(state.reason).tone}>
            {noticeCopy(state.reason).text}
          </InlineNotice>
        </div>
      ) : null}

      {state.phase === "ready" ||
      state.phase === "unchanged" ||
      state.phase === "applying" ? (
        <PaletteImportReview
          summaryHeadingId={summaryHeadingId}
          preview={state.preview}
          applying={state.phase === "applying"}
          cancelButtonRef={cancelButtonRef}
          dismissButtonRef={dismissButtonRef}
          onCancel={handleCancel}
          onConfirm={() => {
            void handleConfirm();
          }}
          onDismiss={handleCancel}
        />
      ) : null}

      {state.phase === "submitted" ? (
        <div
          className="fy-system-safety-body"
          data-testid="palette-import-result"
        >
          <InlineNotice tone={submittedCopy(state.outcome, state.model).tone}>
            {submittedCopy(state.outcome, state.model).text}
          </InlineNotice>
          <div className="fy-system-safety-row">
            <Button
              ref={
                prioritizeReceiptCheck ||
                (!onInspectModels && !onInspectChangeHistory)
                  ? resultActionRef
                  : undefined
              }
              tabIndex={0}
              aria-busy={receiptLoading}
              disabled={receiptLoading}
              onClick={() => {
                void handleCheckReceipts();
              }}
            >
              核对导入记录
            </Button>
            {onInspectModels ? (
              <Button
                ref={!prioritizeReceiptCheck ? resultActionRef : undefined}
                tabIndex={0}
                onClick={onInspectModels}
              >
                前往模型配置核对
              </Button>
            ) : null}
            {onInspectChangeHistory ? (
              <Button
                ref={
                  !prioritizeReceiptCheck && !onInspectModels
                    ? resultActionRef
                    : undefined
                }
                tabIndex={0}
                onClick={onInspectChangeHistory}
              >
                查看变更历史
              </Button>
            ) : null}
          </div>
        </div>
      ) : null}

      {receiptState.status === "loading" ? (
        <div
          role="status"
          aria-live="polite"
          className="fy-system-safety-row"
          data-testid="palette-import-receipts-loading"
        >
          <Spinner label="正在核对最近导入记录" />
          <span>正在读取当前项目此入口的最近导入记录…</span>
        </div>
      ) : null}

      {receiptState.status === "error" ? (
        <div ref={receiptNotice} tabIndex={-1}>
          <InlineNotice tone="error">
            {receiptErrorCopy(receiptState.reason)}
          </InlineNotice>
        </div>
      ) : null}

      {receiptState.status === "loaded" ? (
        <div
          className="fy-system-safety-body"
          data-testid="palette-import-receipts"
        >
          <p ref={receiptIntro} tabIndex={-1}>
            {RECEIPT_SCOPE_NOTE}
          </p>

          {receiptState.matchedOrderId !== null ? (
            matchedReceipt !== null ? (
              <div
                className="fy-project-context-item"
                data-active="true"
                data-testid="palette-import-receipt-matched"
                data-status={matchedReceipt.status}
              >
                <div className="fy-system-safety-head">
                  <div className="fy-system-safety-row">
                    <strong>本次提交确认结果</strong>
                    <Badge
                      tone={
                        RECEIPT_STATUS_META[matchedReceipt.status].badgeTone
                      }
                    >
                      {RECEIPT_STATUS_META[matchedReceipt.status].label}
                    </Badge>
                  </div>
                  <time
                    dateTime={formatReceiptIsoTime(matchedReceipt.createdAt)}
                  >
                    {formatReceiptTime(matchedReceipt.createdAt)}
                  </time>
                </div>
                <p>{RECEIPT_STATUS_META[matchedReceipt.status].detail}</p>
              </div>
            ) : historyReceipts.length === 0 ? (
              <InlineNotice tone="warning">
                当前项目该入口暂无最近导入记录。没有记录不代表本次未提交，请勿直接重复提交，并前往「连接与能力
                → 模型配置」或「变更历史」核对当前配置。
              </InlineNotice>
            ) : (
              <InlineNotice tone="warning">
                {state.phase === "submitted" && state.outcome === "disconnected"
                  ? "最近导入记录中未找到本次提交的对应记录。没有记录不代表本次未提交，也不能将下方其他历史记录视为本次断连提交的结果；请勿重复提交，并前往「连接与能力 → 模型配置」或「变更历史」核对当前配置。"
                  : "最近导入记录中未找到本次提交的对应记录。没有记录不代表本次未提交，也不能将下方其他历史记录视为本次提交的结果；请前往「连接与能力 → 模型配置」或「变更历史」核对当前配置。"}
              </InlineNotice>
            )
          ) : historyReceipts.length === 0 ? (
            <InlineNotice tone="info">
              当前项目该入口暂无最近导入记录。没有记录不代表之前未提交，请前往「连接与能力
              → 模型配置」或「变更历史」核对当前配置。
            </InlineNotice>
          ) : null}

          {historyReceipts.length > 0 ? (
            <div className="fy-project-context-list">
              <p>
                {receiptState.matchedOrderId !== null
                  ? "其他近期历史记录（非本次提交）"
                  : "近期历史记录"}
              </p>
              <ul
                className="fy-apply-risk-list"
                aria-label={
                  receiptState.matchedOrderId !== null
                    ? "其他近期历史记录"
                    : "近期历史记录"
                }
                data-testid="palette-import-receipt-history"
              >
                {historyReceipts.map((item) => (
                  <li
                    key={item.orderId}
                    className="fy-project-context-item"
                    data-status={item.status}
                  >
                    <div className="fy-system-safety-head">
                      <div className="fy-system-safety-row">
                        <span>当前项目此入口 Codex 配置确认（历史）</span>
                        <Badge
                          tone={RECEIPT_STATUS_META[item.status].badgeTone}
                        >
                          {RECEIPT_STATUS_META[item.status].label}
                        </Badge>
                      </div>
                      <time dateTime={formatReceiptIsoTime(item.createdAt)}>
                        {formatReceiptTime(item.createdAt)}
                      </time>
                    </div>
                  </li>
                ))}
              </ul>
            </div>
          ) : null}
        </div>
      ) : null}
    </section>
  );
}
