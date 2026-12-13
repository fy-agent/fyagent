import {
  useEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
} from "react";
import { useInRouterContext, useNavigate } from "react-router-dom";

import { useOptionalFeatures } from "../../shared/features/provider";
import { Button } from "../../shared/ui/Button";
import { Dialog } from "../../shared/ui/Dialog";
import type { DialogOriginRef } from "../../shared/ui/dialogOrigin";
import { InlineNotice } from "../../shared/ui/primitives";
import {
  LOCAL_COMMAND_CATALOG,
  looksLikeSecretPlaintext,
  type CommandPaletteAction,
} from "./commandPaletteCatalog";
import { PaletteImportSection } from "./PaletteImportSection";
import { SearchIcon } from "./ShellIcons";
import type { ShellDialogKind } from "./shellState";

const PASTE_BLOCKED_NOTICE =
  "为防止误粘贴敏感内容，快捷导航已阻止粘贴，请直接键入关键词或用方向键选择。";
const DROP_BLOCKED_NOTICE = "快捷导航已阻止拖放文本，请直接键入关键词。";

type OpenShellDialog = (
  kind: ShellDialogKind,
  origin?: HTMLElement | null,
  initialSection?: CommandPaletteAction["initialSection"],
) => void;

function CommandPaletteWithRouter(props: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  originRef: DialogOriginRef;
  onOpenShellDialog: OpenShellDialog;
}) {
  const routerNavigate = useNavigate();
  return <CommandPaletteInner {...props} routerNavigate={routerNavigate} />;
}

function CommandPaletteRouterBridge(props: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  originRef: DialogOriginRef;
  onOpenShellDialog: OpenShellDialog;
}) {
  const inRouter = useInRouterContext();
  return inRouter ? (
    <CommandPaletteWithRouter {...props} />
  ) : (
    <CommandPaletteInner {...props} routerNavigate={null} />
  );
}

function CommandPaletteInner({
  open,
  onOpenChange,
  originRef,
  onOpenShellDialog,
  routerNavigate,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  originRef: DialogOriginRef;
  onOpenShellDialog: OpenShellDialog;
  routerNavigate: ReturnType<typeof useNavigate> | null;
}) {
  const features = useOptionalFeatures();
  const paletteImport = features?.ports.paletteImport;
  const canImportFromClipboard = Boolean(paletteImport?.isSupported);
  const followSelection = useRef(false);
  const inputRef = useRef<HTMLInputElement>(null);
  const [paletteNode, setPaletteNode] = useState<HTMLDivElement | null>(null);
  const [query, setQuery] = useState("");
  const [activeIndex, setActiveIndex] = useState(0);
  const [securityNotice, setSecurityNotice] = useState<string | null>(null);
  const [prevOpen, setPrevOpen] = useState(open);

  if (prevOpen !== open) {
    setPrevOpen(open);
    if (!open) {
      setQuery("");
      setActiveIndex(0);
      setSecurityNotice(null);
    }
  }

  const filtered = useMemo(() => {
    const q = query.trim().toLocaleLowerCase();
    if (!q) return LOCAL_COMMAND_CATALOG;
    return LOCAL_COMMAND_CATALOG.filter(
      (item) =>
        item.title.toLocaleLowerCase().includes(q) ||
        item.group.toLocaleLowerCase().includes(q) ||
        item.keywords.some((kw) => kw.toLocaleLowerCase().includes(q)),
    );
  }, [query]);

  const safeActiveIndex =
    filtered.length === 0 ? -1 : Math.min(activeIndex, filtered.length - 1);

  const handleClose = () => {
    setQuery("");
    setActiveIndex(0);
    setSecurityNotice(null);
    onOpenChange(false);
  };

  const executeAction = (action: CommandPaletteAction) => {
    setQuery("");
    setActiveIndex(0);
    setSecurityNotice(null);
    if (action.kind === "route" && action.destination && routerNavigate) {
      onOpenChange(false);
      void routerNavigate(action.destination);
      return;
    }
    if (action.kind === "dialog" && action.dialogKind) {
      onOpenShellDialog(
        action.dialogKind,
        originRef.current,
        action.initialSection,
      );
    }
  };

  const handleKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.nativeEvent.isComposing || event.keyCode === 229) return;
    followSelection.current = ["ArrowDown", "ArrowUp", "Home", "End"].includes(
      event.key,
    );
    if (event.key === "ArrowDown") {
      event.preventDefault();
      if (filtered.length > 0) {
        setActiveIndex((prev) => (prev + 1) % filtered.length);
      }
      return;
    }
    if (event.key === "ArrowUp") {
      event.preventDefault();
      if (filtered.length > 0) {
        setActiveIndex(
          (prev) => (prev - 1 + filtered.length) % filtered.length,
        );
      }
      return;
    }
    if (event.key === "Home") {
      event.preventDefault();
      setActiveIndex(0);
      return;
    }
    if (event.key === "End") {
      event.preventDefault();
      if (filtered.length > 0) setActiveIndex(filtered.length - 1);
      return;
    }
    if (event.key === "Enter") {
      event.preventDefault();
      const chosen =
        safeActiveIndex >= 0 ? filtered[safeActiveIndex] : undefined;
      if (chosen) {
        executeAction(chosen);
      }
    }
  };

  const activeOptionId =
    safeActiveIndex >= 0
      ? `fy-cmd-opt-${filtered[safeActiveIndex].id}`
      : undefined;

  useEffect(() => {
    // Do not scroll past search and the import actions when opening or hovering.
    if (!open || !activeOptionId || !followSelection.current) return;
    followSelection.current = false;
    document
      .getElementById(activeOptionId)
      ?.scrollIntoView?.({ block: "nearest" });
  }, [activeOptionId, open]);

  useEffect(() => {
    if (!paletteNode) return;
    const handlePaste = (event: Event) => {
      event.preventDefault();
      event.stopPropagation();
      setQuery("");
      setSecurityNotice(PASTE_BLOCKED_NOTICE);
    };
    const handleDrop = (event: Event) => {
      event.preventDefault();
      event.stopPropagation();
      setQuery("");
      setSecurityNotice(DROP_BLOCKED_NOTICE);
    };
    const handleDragOver = (event: Event) => {
      event.preventDefault();
      event.stopPropagation();
    };
    const handleBeforeInput = (event: Event) => {
      const inputType = (event as InputEvent).inputType;
      if (
        inputType === "insertFromPaste" ||
        inputType === "insertFromPasteAsQuotation"
      ) {
        event.preventDefault();
        event.stopPropagation();
        setQuery("");
        setSecurityNotice(PASTE_BLOCKED_NOTICE);
      } else if (inputType === "insertFromDrop") {
        event.preventDefault();
        event.stopPropagation();
        setQuery("");
        setSecurityNotice(DROP_BLOCKED_NOTICE);
      }
    };
    // Attach native capture listeners directly so neither our code nor React's
    // SyntheticEvent wrapper ever inspects clipboard or drag payloads.
    paletteNode.addEventListener("paste", handlePaste, true);
    paletteNode.addEventListener("drop", handleDrop, true);
    paletteNode.addEventListener("dragover", handleDragOver, true);
    paletteNode.addEventListener("beforeinput", handleBeforeInput, true);
    return () => {
      paletteNode.removeEventListener("paste", handlePaste, true);
      paletteNode.removeEventListener("drop", handleDrop, true);
      paletteNode.removeEventListener("dragover", handleDragOver, true);
      paletteNode.removeEventListener("beforeinput", handleBeforeInput, true);
    };
  }, [paletteNode]);

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (!next) handleClose();
      }}
      originRef={originRef}
      initialFocusRef={inputRef}
      size="comfortable"
      title="全局导航与命令"
      description={
        canImportFromClipboard
          ? "搜索本机页面，或预览 Codex 配置。输入内容不会发送到网络。"
          : "搜索本机页面和软件。输入内容不会发送到网络。"
      }
      actions={
        <Button tabIndex={0} onClick={handleClose}>
          关闭
        </Button>
      }
    >
      <div
        ref={setPaletteNode}
        className="fy-cmd-palette"
        data-testid="command-palette"
      >
        <div className="fy-cmd-input-wrap">
          <SearchIcon size={16} className="fy-cmd-input-icon" />
          <input
            ref={inputRef}
            type="text"
            role="combobox"
            aria-label="输入本地页面或软件名称"
            aria-expanded="true"
            aria-controls="fy-cmd-listbox"
            aria-activedescendant={activeOptionId}
            aria-autocomplete="list"
            autoComplete="off"
            spellCheck={false}
            className="fy-control-input fy-cmd-input"
            placeholder="输入页面或软件名称，如 工作台、Codex、MCP…"
            value={query}
            onChange={(event) => {
              const raw = event.target.value;
              if (looksLikeSecretPlaintext(raw)) {
                setQuery("");
                setActiveIndex(0);
                setSecurityNotice(
                  "检测到疑似密钥或令牌内容，已拦截并清空。请前往「连接与能力 → 来源与账号」专用密钥框填写。",
                );
                return;
              }
              setSecurityNotice(null);
              followSelection.current = raw.length > 0;
              setQuery(raw);
              setActiveIndex(0);
            }}
            onKeyDown={handleKeyDown}
          />
        </div>

        {securityNotice ? (
          <InlineNotice tone="error">{securityNotice}</InlineNotice>
        ) : null}

        {canImportFromClipboard && paletteImport ? (
          <PaletteImportSection
            open={open}
            port={paletteImport}
            onStartPreview={() => setSecurityNotice(null)}
            onInspectModels={
              routerNavigate
                ? () => {
                    handleClose();
                    void routerNavigate(
                      "/connections/sources/models?target=codex",
                    );
                  }
                : undefined
            }
            onInspectChangeHistory={() => {
              setQuery("");
              setActiveIndex(0);
              setSecurityNotice(null);
              onOpenShellDialog("change-history", originRef.current);
            }}
          />
        ) : null}

        <ul
          id="fy-cmd-listbox"
          role="listbox"
          aria-label="本地导航候选项"
          className="fy-cmd-list"
        >
          {filtered.length === 0 ? (
            <li className="fy-cmd-empty" role="presentation">
              没有找到匹配的本地入口，当前仅支持本地页面与系统工具跳转。
            </li>
          ) : (
            filtered.map((item, index) => {
              const active = index === safeActiveIndex;
              return (
                <li
                  key={item.id}
                  id={`fy-cmd-opt-${item.id}`}
                  role="option"
                  aria-selected={active}
                  className={
                    active ? "fy-cmd-item fy-cmd-item-active" : "fy-cmd-item"
                  }
                  onMouseEnter={() => {
                    followSelection.current = false;
                    setActiveIndex(index);
                  }}
                  onClick={() => executeAction(item)}
                >
                  <span className="fy-cmd-item-title">{item.title}</span>
                  <span className="fy-cmd-item-group">{item.group}</span>
                </li>
              );
            })
          )}
        </ul>
      </div>
    </Dialog>
  );
}

export function CommandPaletteDialog(props: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  originRef: DialogOriginRef;
  onOpenShellDialog: OpenShellDialog;
}) {
  return <CommandPaletteRouterBridge {...props} />;
}
