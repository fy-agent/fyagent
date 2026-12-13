import { useCallback, useEffect, useId, useRef, useState } from "react";

import {
  PALETTE_IMPORT_CANONICAL_HOST,
  PALETTE_IMPORT_TTL_MS,
  classifyPaletteImportError,
  isPaletteImportPreviewCurrent,
  parsePaletteImportApplyResult,
  parsePaletteImportPreview,
  parsePaletteImportTicket,
  type PaletteImportApplyStatus,
  type PaletteImportModel,
  type PaletteImportPort,
  type PaletteImportPreview,
} from "../../shared/features/palette-import";
import { Button } from "../../shared/ui/Button";
import { InlineNotice, Spinner } from "../../shared/ui/primitives";
import { PaletteImportReview } from "./PaletteImportReview";

type NoticeReason = "rejected" | "expired" | "blurred";
type SubmittedOutcome = PaletteImportApplyStatus | "disconnected";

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
    };

const PRE_CLICK_DISCLOSURE =
  "仅识别 OpenAI 官方地址的 .env 三项（OPENAI_API_KEY、OPENAI_BASE_URL、OPENAI_MODEL），仅在本机处理，不发送任何内容。";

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
  const previewButtonRef = useRef<HTMLButtonElement>(null);
  const cancelButtonRef = useRef<HTMLButtonElement>(null);
  const dismissButtonRef = useRef<HTMLButtonElement>(null);
  const resultActionRef = useRef<HTMLButtonElement>(null);
  const generationRef = useRef(0);
  const activeTicketRef = useRef<string | null>(null);
  const releasedTicketsRef = useRef(new Set<string>());
  const applyDispatchedRef = useRef(false);
  const restorePreviewFocusRef = useRef(false);
  const [state, setState] = useState<ImportState>({ phase: "idle" });
  const [prevOpen, setPrevOpen] = useState(open);
  const [prevPort, setPrevPort] = useState(port);

  if (prevOpen !== open || prevPort !== port) {
    setPrevOpen(open);
    setPrevPort(port);
    if (!open || prevPort !== port) {
      setState({ phase: "idle" });
    }
  }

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
  }, [open, releaseTicket, state.phase]);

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
      releaseTicket(preview.ticket);
      restorePreviewFocusRef.current = true;
      setState({ phase: "notice", reason: "expired" });
    }, remainingMs);
    return () => window.clearTimeout(timer);
  }, [open, releaseTicket, state]);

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
      previewButtonRef.current?.focus();
      previewButtonRef.current?.scrollIntoView?.({ block: "nearest" });
    }
  }, [open, state.phase, summaryHeadingId]);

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
    releaseTicket(activeTicketRef.current);
    restorePreviewFocusRef.current = true;
    setState({ phase: "idle" });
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
      releaseTicket(preview.ticket);
      restorePreviewFocusRef.current = true;
      setState({ phase: "notice", reason: "expired" });
      return;
    }

    applyDispatchedRef.current = true;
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
      });
      return;
    }

    setState({
      phase: "submitted",
      outcome: parsed.status,
      model: preview.model,
    });
  };

  const showTrigger = state.phase !== "submitted";

  return (
    <section
      className="fy-system-safety-section"
      aria-label="本机剪贴板 Codex 配置预览"
      data-testid="palette-import-section"
      onFocusCapture={(event) => {
        if (event.target instanceof HTMLButtonElement) {
          event.target.scrollIntoView?.({
            block: "nearest",
            behavior: "instant",
          });
        }
      }}
    >
      {showTrigger ? (
        <>
          <div className="fy-system-safety-head">
            <Button
              ref={previewButtonRef}
              tabIndex={0}
              aria-describedby={disclosureId}
              aria-busy={
                state.phase === "loading" || state.phase === "applying"
              }
              disabled={state.phase === "loading" || state.phase === "applying"}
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
        <InlineNotice tone={noticeCopy(state.reason).tone}>
          {noticeCopy(state.reason).text}
        </InlineNotice>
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
          {onInspectModels || onInspectChangeHistory ? (
            <div className="fy-system-safety-row">
              {onInspectModels ? (
                <Button
                  ref={resultActionRef}
                  tabIndex={0}
                  onClick={onInspectModels}
                >
                  前往模型配置核对
                </Button>
              ) : null}
              {onInspectChangeHistory ? (
                <Button
                  ref={!onInspectModels ? resultActionRef : undefined}
                  tabIndex={0}
                  onClick={onInspectChangeHistory}
                >
                  查看变更历史
                </Button>
              ) : null}
            </div>
          ) : null}
        </div>
      ) : null}
    </section>
  );
}
