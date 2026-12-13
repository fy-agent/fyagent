import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type MouseEvent,
} from "react";
import { Button } from "../../../shared/ui/Button";
import { usePersistentVisibility } from "../../../shared/ui/PersistentSurface";
import { InlineNotice } from "../../../shared/ui/primitives";
import { InlineDiff } from "./InlineDiff";
import {
  REWRITE_ERRORS,
  type ConfirmRequest,
  type Review,
  type RewriteError,
  type SelectionRewritePort,
  type Snapshot,
} from "./types";
import "./selection-rewrite.css";

type Permission = ConfirmRequest & Review;
type Receipt = NonNullable<Snapshot["receipt"]>;
type Verification = {
  kind: Receipt["kind"];
  actionId: string;
  expected: string;
  revision: number;
};

const checkingLabel = "正在检查选区…";
const errors: Record<RewriteError, string> = {
  unsafe_input: "仅支持在此处的普通正文框内改写，请结束安全输入后再试。",
  not_focused: "窗口已切换，请重新选择正文。已有的改写结果仍可复制。",
  invalid_selection: "请在正文框内选中需要改写的文字。",
  too_long: "正文过长，请缩短后再试。",
  stale: "正文或选区已变化，请核对本机草稿后重新选择。",
  expired: "选区已过期，请重新选择。已有的改写结果仍可复制。",
  source_changed: "模型或计费身份已变化，请重新检查选区。",
  unavailable: "暂无可用的改写模型，仍可在本机保存草稿。",
  offline: "当前离线，请使用已接通的本地模型或保存草稿。",
  needs_auth: "改写需要登录，请先保存草稿，再检查账号连接。",
  failed: "本次改写未完成，请检查模型连接后再试。",
  pending_verification: "还不能确定上次请求的结果，请核对后再继续。",
  storage: "无法确认本机草稿，请检查存储空间后重新核对。",
  invalid_result: "没有收到有效的改写结果，请检查模型后再试。",
};

function errorCode(error: unknown) {
  return REWRITE_ERRORS.find((code) => code === error);
}

function checked(snapshot: Snapshot, proof: Verification) {
  return (
    snapshot.receipt?.actionId === proof.actionId &&
    snapshot.receipt.kind === proof.kind &&
    snapshot.receipt.confirmedVersion === snapshot.documentRevision &&
    snapshot.documentRevision === proof.revision + 1 &&
    snapshot.text === proof.expected
  );
}

function ordinaryInput(
  body: HTMLTextAreaElement | null,
  composing: boolean,
  acknowledging = false,
) {
  if (
    !body ||
    !body.isConnected ||
    body.matches(":disabled, [aria-disabled=true], [aria-readonly=true]") ||
    (body.readOnly && !acknowledging) ||
    composing ||
    body.hasAttribute("type") ||
    body.getAttribute("autocomplete") !== "off" ||
    body.closest("[inert], [hidden], [aria-hidden=true]")
  )
    return false;
  const focused = body.ownerDocument.activeElement;
  if (
    focused !== body &&
    focused?.closest(
      "input, textarea, [contenteditable]:not([contenteditable=false])",
    )
  )
    return false;
  const security = getComputedStyle(body).getPropertyValue(
    "-webkit-text-security",
  );
  return !security || security === "none";
}

function isBoundary(text: string, index: number) {
  const unit = text.charCodeAt(index);
  return !(unit >= 0xdc00 && unit <= 0xdfff);
}

export function SelectionRewritePanel({
  port,
  active = true,
}: {
  port: SelectionRewritePort;
  active?: boolean;
}) {
  const visible = usePersistentVisibility() && active;
  const input = useRef<HTMLTextAreaElement>(null);
  const composing = useRef(false);
  const selectedHere = useRef(false);
  const selectionEpoch = useRef(0);
  const loadedPort = useRef<SelectionRewritePort | null>(null);
  const ticket = useRef<symbol | null>(null);
  const [local, setLocal] = useState<Snapshot | null>(null);
  const [text, setText] = useState("");
  const [permission, setPermission] = useState<Permission | null>(null);
  const livePermission = useRef(permission);
  const [keyboardCheck, setKeyboardCheck] = useState(false);
  const checkOrigin = useRef<{
    button: HTMLButtonElement;
    top: number;
  } | null>(null);
  const [undoText, setUndoText] = useState<string | null>(null);
  const [busy, setBusy] = useState("");
  const [notice, setNotice] = useState("");
  const [unverified, setUnverified] = useState<Verification | true | null>(
    null,
  );
  const [loadFailed, setLoadFailed] = useState(false);
  const [invalidated, setInvalidated] = useState(false);
  if (!visible && (permission || undoText !== null)) {
    setPermission(null);
    setUndoText(null);
  }

  const run = useCallback(
    async <T,>(
      label: string,
      invoke: () => Promise<T>,
      accept: (result: T) => void,
      reject?: (code?: RewriteError) => void,
    ) => {
      if (ticket.current) return;
      const id = Symbol();
      ticket.current = id;
      setBusy(label);
      setNotice("");
      // A timeout leaves the native operation unresolved. Only a fresh read
      // may settle it; a late reply must not re-arm replacement.
      const timer = window.setTimeout(() => {
        if (ticket.current !== id) return;
        ticket.current = null;
        setBusy("");
        setNotice("等待时间较长，请先重新核对本机草稿。");
        reject?.();
      }, 60_000);
      try {
        const result = await invoke();
        if (ticket.current === id) accept(result);
      } catch (error) {
        if (ticket.current !== id) return;
        const code = errorCode(error);
        setNotice(code ? errors[code] : "没有收到确认，请先重新核对本机草稿。");
        reject?.(code);
      } finally {
        window.clearTimeout(timer);
        if (ticket.current === id) {
          ticket.current = null;
          setBusy("");
        }
      }
    },
    [],
  );

  const read = useCallback(
    (proof?: Verification | true | null, unsaved?: string) => {
      void run(
        "正在读取本机草稿…",
        () => port.read(),
        (snapshot) => {
          setLoadFailed(false);
          setLocal(snapshot);
          setPermission(null);
          setUndoText(null);
          setUnverified(null);
          if (
            proof === true &&
            unsaved !== undefined &&
            unsaved !== snapshot.text
          ) {
            setText(unsaved);
            setNotice(
              "本机草稿与编辑内容不同，已保留你的输入。请核对后再保存。",
            );
          } else setText(snapshot.text);
          if (proof && proof !== true)
            setNotice(
              checked(snapshot, proof)
                ? "已核对本次更改。"
                : "未能确认本次更改，请检查当前正文。",
            );
        },
        () => setLoadFailed(true),
      );
    },
    [port, run],
  );

  useEffect(
    () => () => {
      ticket.current = null;
      loadedPort.current = null;
    },
    [port],
  );
  useEffect(() => {
    if (!visible) {
      selectedHere.current = false;
      selectionEpoch.current++;
    } else if (loadedPort.current !== port) {
      loadedPort.current = port;
      read();
    }
  }, [visible, port, read]);

  const pending = Boolean(local?.pendingId);
  const blocked =
    !visible || !local || pending || unverified !== null || loadFailed;
  const paused = blocked || Boolean(busy);
  const holdCheck = !blocked && keyboardCheck && busy === checkingLabel;
  const draft = local?.draft;
  const generated = Boolean(
    permission &&
      draft &&
      draft.draftId === permission.draftId &&
      draft.draftVersion === permission.draftVersion,
  );
  const reviewing = permission && !generated;

  useLayoutEffect(() => {
    livePermission.current = permission;
  }, [permission]);

  const invalidate = useCallback(() => {
    selectionEpoch.current++;
    if (livePermission.current) setInvalidated(true);
    setPermission(null);
    setUndoText(null);
  }, []);

  useLayoutEffect(() => {
    if (!checkOrigin.current || busy) return;
    const { button, top } = checkOrigin.current;
    checkOrigin.current = null;
    if (
      !visible ||
      button !== document.activeElement ||
      Math.abs(button.getBoundingClientRect().top - top) > 1 ||
      (!reviewing && !notice)
    )
      return;
    // The whole review can be taller than the dialog. Reveal its first line only.
    button
      .closest(".fy-selection-rewrite")
      ?.querySelector<HTMLElement>(
        notice ? ':scope > [role="status"]' : ":scope > section > strong",
      )
      ?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  });

  const checkedBody = (acknowledging = false) => {
    const body = input.current;
    if (!ordinaryInput(body, composing.current, acknowledging)) {
      selectedHere.current = false;
      invalidate();
      setNotice(errors.unsafe_input);
      return null;
    }
    return body;
  };
  const matchesText = (body: HTMLTextAreaElement | null) => {
    if (!body) return false;
    const current = body.value;
    if (current !== text) {
      setText(current);
      invalidate();
      setNotice(errors.stale);
      return false;
    }
    return true;
  };
  const currentSelection = () => {
    const body = checkedBody();
    if (!body) return null;
    if (!selectedHere.current) {
      setNotice(errors.invalid_selection);
      return null;
    }
    const { selectionStart: start, selectionEnd: end } = body;
    if (
      start >= end ||
      !isBoundary(text, start) ||
      !isBoundary(text, end) ||
      !text.slice(start, end).trim()
    ) {
      invalidate();
      setNotice(errors.invalid_selection);
      return null;
    }
    return matchesText(body) ? { start, end } : null;
  };
  const requirePermission = () => {
    const selected = currentSelection();
    if (
      !permission ||
      !selected ||
      permission.start !== selected.start ||
      permission.end !== selected.end ||
      text.slice(selected.start, selected.end) !== permission.original
    ) {
      invalidate();
      return null;
    }
    const { draftId, draftVersion, documentRevision, start, end } = permission;
    return { draftId, draftVersion, documentRevision, start, end };
  };

  const failure = (code?: RewriteError, proof?: Verification) => {
    invalidate();
    if (
      !code ||
      code === "storage" ||
      code === "pending_verification" ||
      code === "stale"
    )
      setUnverified(proof ?? true);
  };
  const save = () => {
    if (!local || !visible || unverified) return;
    const { documentRevision, pendingId } = local;
    // Acknowledgement uses the stored snapshot and never reads the locked field.
    const body = checkedBody(Boolean(pendingId));
    if (!body || (!pendingId && !matchesText(body))) return;
    const submitted = pendingId ? local.text : text;
    void run(
      "正在保存…",
      () =>
        port.save({
          text: submitted,
          documentRevision,
          ...(pendingId ? { acknowledgePendingId: pendingId } : {}),
        }),
      (saved) => {
        if (saved.text !== submitted || saved.pendingId) throw new Error();
        invalidate();
        setLocal(saved);
        setNotice(pendingId ? "已记录核对结果。" : "草稿已保存在本机。");
      },
      failure,
    );
  };
  const prepare = (event: MouseEvent<HTMLButtonElement>) => {
    if (!local || paused) return;
    const button = event.currentTarget;
    const keyboard = event.detail === 0 && button === document.activeElement;
    setKeyboardCheck(keyboard);
    checkOrigin.current = keyboard
      ? { button, top: button.getBoundingClientRect().top }
      : null;
    const selected = currentSelection();
    if (!selected) return;
    invalidate();
    const epoch = selectionEpoch.current;
    void run(
      checkingLabel,
      () =>
        port.prepare({
          text,
          documentRevision: local.documentRevision,
          ...selected,
        }),
      (review) => {
        if (review.original !== text.slice(selected.start, selected.end))
          throw new Error();
        setLocal({
          ...local,
          text,
          documentRevision: review.documentRevision,
          receipt: null,
        });
        if (epoch !== selectionEpoch.current) return;
        setInvalidated(false);
        setPermission({ ...review, ...selected });
      },
      failure,
    );
  };
  const generate = () => {
    if (!permission || paused || !reviewing) return;
    const request = requirePermission();
    if (!request) return;
    void run(
      "正在改写选中文字…",
      () => port.generate(request),
      (saved) => {
        if (
          saved.text !== text ||
          saved.documentRevision !== request.documentRevision ||
          saved.draft?.draftId !== request.draftId ||
          saved.draft.draftVersion !== request.draftVersion ||
          saved.draft.original !== permission.original ||
          saved.pendingId
        )
          throw new Error();
        setLocal(saved);
      },
      failure,
    );
  };
  const replace = () => {
    if (paused || !draft || !generated) return;
    const request = requirePermission();
    if (!request) return;
    const actionId = crypto.randomUUID();
    const proof: Verification = {
      kind: "replace",
      actionId,
      revision: request.documentRevision,
      expected:
        text.slice(0, request.start) + draft.proposed + text.slice(request.end),
    };
    void run(
      "正在替换…",
      () => port.replace({ ...request, actionId }),
      (saved) => {
        if (!checked(saved, proof)) throw new Error();
        setPermission(null);
        setLocal(saved);
        setUndoText(text);
        setText(saved.text);
        setNotice("已替换正文中的选区。");
      },
      (code) => failure(code, proof),
    );
  };
  const undo = () => {
    const replaceActionId = local?.receipt?.actionId;
    if (
      paused ||
      !local ||
      !replaceActionId ||
      undoText === null ||
      !matchesText(checkedBody())
    )
      return;
    const actionId = crypto.randomUUID();
    const proof: Verification = {
      kind: "undo",
      actionId,
      revision: local.documentRevision,
      expected: undoText,
    };
    void run(
      "正在撤销…",
      () =>
        port.undo({
          actionId,
          replaceActionId,
          documentRevision: local.documentRevision,
        }),
      (saved) => {
        if (!checked(saved, proof)) throw new Error();
        setUndoText(null);
        setLocal(saved);
        setText(saved.text);
        setNotice("已撤销本次替换。");
      },
      (code) => failure(code, proof),
    );
  };

  // React reconciles a controlled textarea by reading its DOM value, even on
  // unrelated notices. Keep the field stable when rejecting unsafe actions.
  const editor = useMemo(
    () => (
      <textarea
        className="fy-control-textarea"
        ref={input}
        value={text}
        rows={6}
        autoComplete="off"
        spellCheck={false}
        readOnly={paused}
        placeholder="输入正文，再选中要改写的文字"
        onFocus={({ currentTarget }) => {
          if (visible)
            currentTarget.scrollIntoView?.({
              block: "nearest",
              inline: "nearest",
            });
        }}
        onCompositionStart={() => {
          composing.current = true;
          invalidate();
        }}
        onCompositionEnd={() => {
          composing.current = false;
        }}
        onChange={({ currentTarget }) => {
          invalidate();
          // Normal IME editing stays local. Only explicit actions check composition.
          if (!ordinaryInput(currentTarget, false)) {
            selectedHere.current = false;
            setNotice(errors.unsafe_input);
            return;
          }
          setText(currentTarget.value);
          setNotice("");
        }}
        onSelect={({ currentTarget: el }) => {
          if (paused) return;
          const selection = livePermission.current;
          selectedHere.current = ordinaryInput(el, composing.current);
          if (
            selection &&
            (!selectedHere.current ||
              el.selectionStart !== selection.start ||
              el.selectionEnd !== selection.end)
          )
            invalidate();
        }}
      />
    ),
    [invalidate, paused, text, visible],
  );

  return (
    <section
      className="fy-selection-rewrite"
      aria-label="划词改写"
      aria-busy={Boolean(busy)}
      onBlur={(event) => {
        const next = event.relatedTarget;
        if (next instanceof Node && !event.currentTarget.contains(next)) {
          selectedHere.current = false;
          invalidate();
        }
      }}
    >
      <label className="fy-control-field">
        正文
        {editor}
      </label>
      <p>检查选区时，正文保存在本机。确认发送后，只有选中的文字会交给模型。</p>
      <div className="fy-selection-rewrite-actions">
        <Button
          disabled={paused && !holdCheck}
          aria-disabled={holdCheck || undefined}
          onBlur={() => {
            checkOrigin.current = null;
          }}
          onClick={prepare}
        >
          检查选区
        </Button>
        <Button disabled={paused} onClick={save}>
          保存草稿
        </Button>
        {undoText !== null && (
          <Button disabled={paused} onClick={undo}>
            撤销替换
          </Button>
        )}
        {(loadFailed || unverified) && (
          <Button
            disabled={Boolean(busy)}
            onClick={() => read(unverified, text)}
          >
            重新核对
          </Button>
        )}
      </div>
      {pending && (
        <InlineNotice tone="warning">
          还不能确定上次请求的结果。请核对模型记录，避免重复计费。
          <Button
            disabled={Boolean(busy) || Boolean(unverified)}
            onClick={save}
          >
            我已核对本次请求
          </Button>
        </InlineNotice>
      )}
      {busy && <p role="status">{busy}</p>}
      {notice && <InlineNotice>{notice}</InlineNotice>}
      {invalidated && !notice && <p>原文或选区已变化，请重新选择。</p>}
      {reviewing && (
        <section aria-label="发送前确认">
          <strong>仅发送以下选中文字</strong>
          <p>{permission.original}</p>
          <p>
            目标模型 <bdi>{permission.model}</bdi>
          </p>
          <p>
            计费身份 <bdi>{permission.billing}</bdi>
          </p>
          <div className="fy-selection-rewrite-actions">
            <Button disabled={paused} onClick={() => setPermission(null)}>
              取消
            </Button>
            <Button
              className="fy-control-button-primary"
              disabled={paused}
              onClick={generate}
            >
              确认发送
            </Button>
          </div>
        </section>
      )}
      {!reviewing && draft && (
        <section aria-label="改写结果">
          <strong>改写结果</strong>
          <InlineDiff original={draft.original} proposed={draft.proposed} />
          {draft.original === draft.proposed && <p>改写结果与原文相同。</p>}
          <div className="fy-selection-rewrite-actions">
            <Button
              disabled={Boolean(busy)}
              onClick={() =>
                void run(
                  "正在复制…",
                  () => port.copy(draft.proposed),
                  () => setNotice("已复制改写结果。"),
                  () => setNotice("复制失败，请重新尝试。"),
                )
              }
            >
              复制结果
            </Button>
            {generated && draft.original !== draft.proposed && (
              <Button
                className="fy-control-button-primary"
                disabled={paused}
                onClick={replace}
              >
                确认替换
              </Button>
            )}
          </div>
        </section>
      )}
    </section>
  );
}
