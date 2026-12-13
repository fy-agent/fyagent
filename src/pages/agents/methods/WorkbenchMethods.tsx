import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type FocusEvent,
  type KeyboardEvent,
} from "react";

import {
  containsSuspectedSensitiveContent,
  extractWorkbenchMethodsErrorCode,
  isNonNilLowercaseUuid,
  type WorkbenchMethodExportPreview,
  type WorkbenchMethodItem,
  type WorkbenchMethodKind,
  type WorkbenchMethodPreview,
  type WorkbenchMethodsError,
  type WorkbenchMethodsPort,
  type WorkbenchMethodsSnapshot,
  type WorkbenchMethodUseRun,
} from "../../../shared/features/workbench-methods";
import { Button } from "../../../shared/ui/Button";
import type { DialogOriginRef } from "../../../shared/ui/dialogOrigin";
import { usePersistentVisibility } from "../../../shared/ui/PersistentSurface";
import {
  Badge,
  EmptyState,
  InlineNotice,
  Spinner,
} from "../../../shared/ui/primitives";
import {
  describeReuseStats,
  formatMethodsError,
  isUncertainOutcomeError,
} from "./copy";
import {
  buildChangeFromDraft,
  createEditDraft,
  createNewDraft,
  isDraftDirty,
  type MethodEditorDraft,
} from "./draft";
import { ExportReviewDialog } from "./ExportReviewDialog";
import { MethodEditorForm } from "./MethodEditorForm";
import { MethodHistoryList } from "./MethodHistoryList";
import { MethodPreviewPanel } from "./MethodPreviewPanel";
import "./WorkbenchMethods.css";

export interface WorkbenchMethodsProps {
  scope: string;
  active: boolean;
  port: WorkbenchMethodsPort;
  onUse: (run: WorkbenchMethodUseRun) => void;
  onDirtyChange?: (dirty: boolean) => void;
}

interface NoticeState {
  readonly tone: "info" | "warning" | "error";
  readonly text: string;
}

const OPERATION_TIMEOUT_MS = 60_000;

export function WorkbenchMethods({
  scope,
  active,
  port,
  onUse,
  onDirtyChange,
}: WorkbenchMethodsProps) {
  const isVisible = usePersistentVisibility() && active;
  const scopeValid = isNonNilLowercaseUuid(scope);

  const [trackedSource, setTrackedSource] = useState({ scope, port });
  const [snapshot, setSnapshot] = useState<WorkbenchMethodsSnapshot | null>(
    null,
  );
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [selectedRevisionNumber, setSelectedRevisionNumber] = useState<
    number | null
  >(null);
  const [editorDraft, setEditorDraft] = useState<MethodEditorDraft | null>(
    null,
  );
  const [editorBaseline, setEditorBaseline] =
    useState<MethodEditorDraft | null>(null);
  const [editorError, setEditorError] = useState("");
  const [varValues, setVarValues] = useState<Record<string, string>>({});
  const [varError, setVarError] = useState("");
  const [activePreview, setActivePreview] =
    useState<WorkbenchMethodPreview | null>(null);
  const [exportPreview, setExportPreview] =
    useState<WorkbenchMethodExportPreview | null>(null);
  const [busy, setBusy] = useState("");
  const [notice, setNotice] = useState<NoticeState | null>(null);
  const [unverified, setUnverified] = useState(false);
  const [loadFailed, setLoadFailed] = useState(false);

  const scopeEpochRef = useRef(0);
  const inFlightRef = useRef<symbol | null>(null);
  const loadedSourceRef = useRef<{
    scope: string;
    port: WorkbenchMethodsPort;
  } | null>(null);
  const consumedRunTokensRef = useRef<Set<string>>(new Set());
  const onDirtyChangeRef = useRef(onDirtyChange);
  const lastReportedDirtyRef = useRef(false);
  const exportOriginRef = useRef<HTMLElement | null>(null) as DialogOriginRef;
  const listRefs = useRef<Array<HTMLButtonElement | null>>([]);

  // Reset UI state synchronously when switching project scope or port instance.
  if (trackedSource.scope !== scope || trackedSource.port !== port) {
    setTrackedSource({ scope, port });
    setSnapshot(null);
    setSelectedId(null);
    setSelectedRevisionNumber(null);
    setEditorDraft(null);
    setEditorBaseline(null);
    setEditorError("");
    setVarValues({});
    setVarError("");
    setActivePreview(null);
    setExportPreview(null);
    setBusy("");
    setNotice(null);
    setUnverified(false);
    setLoadFailed(false);
  }

  // Immediately revoke transient preview/export tokens when panel goes inactive.
  if (!isVisible && (activePreview !== null || exportPreview !== null)) {
    setActivePreview(null);
    setExportPreview(null);
  }

  const dirty = isDraftDirty(editorDraft, editorBaseline);

  useEffect(() => {
    onDirtyChangeRef.current = onDirtyChange;
  }, [onDirtyChange]);

  useEffect(() => {
    if (dirty !== lastReportedDirtyRef.current) {
      lastReportedDirtyRef.current = dirty;
      onDirtyChangeRef.current?.(dirty);
    }
  }, [dirty]);

  useEffect(
    () => () => {
      if (lastReportedDirtyRef.current) {
        lastReportedDirtyRef.current = false;
        onDirtyChangeRef.current?.(false);
      }
    },
    [],
  );

  // Invalidate any in-flight operations when scope, port, or mount changes.
  useEffect(() => {
    scopeEpochRef.current += 1;
    inFlightRef.current = null;
    loadedSourceRef.current = null;
    return () => {
      scopeEpochRef.current += 1;
      inFlightRef.current = null;
      loadedSourceRef.current = null;
    };
  }, [scope, port]);

  // Revoke active preview runToken and export preview token on window blur / tab hide.
  useEffect(() => {
    if (!isVisible) return;
    const revokeTokens = () => {
      setActivePreview(null);
      setExportPreview(null);
    };
    const handleVisibility = () => {
      if (document.visibilityState === "hidden") {
        revokeTokens();
      }
    };
    window.addEventListener("blur", revokeTokens);
    document.addEventListener("visibilitychange", handleVisibility);
    return () => {
      window.removeEventListener("blur", revokeTokens);
      document.removeEventListener("visibilitychange", handleVisibility);
    };
  }, [isVisible]);

  const runOperation = useCallback(
    async <T,>(options: {
      readonly label: string;
      readonly mutating: boolean;
      readonly fallbackError: WorkbenchMethodsError;
      readonly execute: () => Promise<T>;
      readonly onSuccess: (result: T) => void;
      readonly onError?: (code: WorkbenchMethodsError | null) => void;
    }) => {
      if (inFlightRef.current !== null) return;
      const opToken = Symbol();
      const epoch = scopeEpochRef.current;
      inFlightRef.current = opToken;
      setBusy(options.label);

      const timer = window.setTimeout(() => {
        if (
          inFlightRef.current !== opToken ||
          scopeEpochRef.current !== epoch
        ) {
          return;
        }
        inFlightRef.current = null;
        setBusy("");
        setActivePreview(null);
        setExportPreview(null);
        if (options.mutating) {
          setUnverified(true);
          setNotice({
            tone: "warning",
            text: "等待响应时间较长，本次写入结果不明确。已暂停后续修改，请先重新核对本机内容。",
          });
        } else {
          setNotice({
            tone: "warning",
            text: "等待响应时间较长，请重试或重新核对本机内容。",
          });
        }
      }, OPERATION_TIMEOUT_MS);

      try {
        const result = await options.execute();
        if (
          inFlightRef.current !== opToken ||
          scopeEpochRef.current !== epoch
        ) {
          return;
        }
        options.onSuccess(result);
      } catch (error) {
        if (
          inFlightRef.current !== opToken ||
          scopeEpochRef.current !== epoch
        ) {
          return;
        }
        const code = extractWorkbenchMethodsErrorCode(error);
        if (options.mutating) {
          setActivePreview(null);
          setExportPreview(null);
          if (isUncertainOutcomeError(code)) {
            setUnverified(true);
          }
        }
        setNotice({
          tone:
            options.mutating && isUncertainOutcomeError(code)
              ? "warning"
              : "error",
          text: formatMethodsError(error, options.fallbackError),
        });
        options.onError?.(code);
      } finally {
        window.clearTimeout(timer);
        if (
          inFlightRef.current === opToken &&
          scopeEpochRef.current === epoch
        ) {
          inFlightRef.current = null;
          setBusy("");
        }
      }
    },
    [],
  );

  const loadSnapshot = useCallback(
    (options?: { readonly isRecheck?: boolean }) => {
      if (!scopeValid) return;
      void runOperation({
        label: "正在读取本机工作方法…",
        mutating: false,
        fallbackError: "storage",
        execute: () => port.read(scope),
        onSuccess: (next) => {
          if (next.scope !== scope) {
            setLoadFailed(true);
            setNotice({
              tone: "error",
              text: formatMethodsError("invalid_result", "invalid_result"),
            });
            return;
          }
          setLoadFailed(false);
          setUnverified(false);
          setSnapshot(next);
          setActivePreview(null);
          setExportPreview(null);
          setSelectedId((prev) => {
            if (prev && next.items.some((item) => item.id === prev)) {
              return prev;
            }
            return next.items[0]?.id ?? null;
          });
          setSelectedRevisionNumber(null);
          if (options?.isRecheck) {
            setNotice({
              tone: "info",
              text: "已重新核对本机工作方法。如正在编辑，请核对版本后再保存。",
            });
          } else {
            setNotice(null);
          }
        },
        onError: () => {
          setLoadFailed(true);
        },
      });
    },
    [port, runOperation, scope, scopeValid],
  );

  useEffect(() => {
    if (!isVisible || !scopeValid) return;
    if (
      loadedSourceRef.current?.scope === scope &&
      loadedSourceRef.current?.port === port
    ) {
      return;
    }
    loadedSourceRef.current = { scope, port };
    loadSnapshot();
  }, [isVisible, loadSnapshot, port, scope, scopeValid]);

  const items = useMemo(() => snapshot?.items ?? [], [snapshot]);
  const selectedItem: WorkbenchMethodItem | null = useMemo(() => {
    if (items.length === 0) return null;
    return items.find((item) => item.id === selectedId) ?? items[0] ?? null;
  }, [items, selectedId]);

  const selectedRevision = useMemo(() => {
    if (!selectedItem) return null;
    if (selectedRevisionNumber !== null) {
      const found = selectedItem.revisions.find(
        (rev) => rev.revision === selectedRevisionNumber,
      );
      if (found) return found;
    }
    return selectedItem.revisions[selectedItem.revisions.length - 1] ?? null;
  }, [selectedItem, selectedRevisionNumber]);

  const isBusy = Boolean(busy);
  const actionsBlocked =
    !isVisible ||
    !scopeValid ||
    !snapshot ||
    unverified ||
    loadFailed ||
    isBusy;

  const selectItem = (item: WorkbenchMethodItem) => {
    setSelectedId(item.id);
    setSelectedRevisionNumber(item.currentRevision);
    setEditorDraft(null);
    setEditorBaseline(null);
    setEditorError("");
    setVarValues({});
    setVarError("");
    setActivePreview(null);
    setExportPreview(null);
  };

  const handleStartCreate = (kind: WorkbenchMethodKind) => {
    if (actionsBlocked) return;
    const draft = createNewDraft(kind, crypto.randomUUID());
    setEditorDraft(draft);
    setEditorBaseline(draft);
    setEditorError("");
    setActivePreview(null);
    setExportPreview(null);
    setNotice(null);
  };

  const handleStartEdit = () => {
    if (actionsBlocked || !selectedItem) return;
    const draft = createEditDraft(selectedItem);
    setEditorDraft(draft);
    setEditorBaseline(draft);
    setEditorError("");
    setActivePreview(null);
    setExportPreview(null);
    setNotice(null);
  };

  const handleCancelEdit = () => {
    setEditorDraft(null);
    setEditorBaseline(null);
    setEditorError("");
  };

  const handleSaveDraft = () => {
    if (actionsBlocked || !editorDraft) return;
    const built = buildChangeFromDraft(editorDraft);
    if (!built.ok) {
      setEditorError(built.message);
      return;
    }
    setEditorError("");
    const change = built.change;
    void runOperation({
      label: "正在保存新版本…",
      mutating: true,
      fallbackError: "pending_verification",
      execute: () => port.update(scope, change),
      onSuccess: (next) => {
        if (next.scope !== scope) {
          setUnverified(true);
          setNotice({
            tone: "warning",
            text: formatMethodsError("invalid_result", "invalid_result"),
          });
          return;
        }
        setSnapshot(next);
        setSelectedId(change.id);
        const savedItem = next.items.find((item) => item.id === change.id);
        setSelectedRevisionNumber(savedItem?.currentRevision ?? null);
        setEditorDraft(null);
        setEditorBaseline(null);
        setEditorError("");
        setVarValues({});
        setVarError("");
        setActivePreview(null);
        setNotice({
          tone: "info",
          text: `已保存为 v${String(savedItem?.currentRevision ?? change.expectedRevision + 1)}。`,
        });
      },
    });
  };

  const handleRollback = (targetRevision: number) => {
    if (actionsBlocked || !selectedItem) return;
    const change = {
      op: "rollback" as const,
      id: selectedItem.id,
      expectedRevision: selectedItem.currentRevision,
      targetRevision,
    };
    void runOperation({
      label: "正在回退为新版本…",
      mutating: true,
      fallbackError: "pending_verification",
      execute: () => port.update(scope, change),
      onSuccess: (next) => {
        if (next.scope !== scope) {
          setUnverified(true);
          setNotice({
            tone: "warning",
            text: formatMethodsError("invalid_result", "invalid_result"),
          });
          return;
        }
        setSnapshot(next);
        setSelectedId(selectedItem.id);
        const updated = next.items.find((item) => item.id === selectedItem.id);
        const latestRev = updated?.revisions[updated.revisions.length - 1];
        setSelectedRevisionNumber(updated?.currentRevision ?? null);
        setEditorDraft(null);
        setEditorBaseline(null);
        setVarValues({});
        setVarError("");
        setActivePreview(null);
        setNotice({
          tone: latestRev?.requiresRebind ? "warning" : "info",
          text: latestRev?.requiresRebind
            ? `已回退 v${String(targetRevision)} 为新版本 v${String(latestRev.revision)}。原绑定不会自动恢复，重新绑定前仅支持样例试算。`
            : `已将 v${String(targetRevision)} 回退为新版本 v${String(updated?.currentRevision ?? selectedItem.currentRevision + 1)}。`,
        });
      },
    });
  };

  const handlePreview = (sample: boolean) => {
    if (actionsBlocked || !selectedItem || !selectedRevision) return;
    if (!sample && selectedRevision.requiresRebind) {
      setVarError("该版本需重新绑定后才可正式使用，当前仅支持样例预览。");
      return;
    }

    const values: Record<string, string> = {};
    for (const key of selectedRevision.content.inputs) {
      const rawValue = varValues[key] ?? "";
      if (!rawValue.trim()) {
        setVarError(`请填写变量「${key}」后再预览。`);
        return;
      }
      if (containsSuspectedSensitiveContent(rawValue)) {
        setVarError(
          `变量「${key}」包含疑似敏感信息，请移除密钥、口令或隐私资料后再预览。`,
        );
        return;
      }
      Object.defineProperty(values, key, {
        value: rawValue,
        enumerable: true,
        writable: true,
        configurable: true,
      });
    }

    setVarError("");
    setActivePreview(null);
    const targetId = selectedItem.id;
    const targetRevision = selectedRevision.revision;

    void runOperation({
      label: sample ? "正在生成样例预览…" : "正在生成正式预览…",
      mutating: false,
      fallbackError: "unavailable",
      execute: () =>
        port.preview(scope, {
          id: targetId,
          revision: targetRevision,
          values,
          sample,
        }),
      onSuccess: (preview) => {
        if (
          preview.scope !== scope ||
          preview.id !== targetId ||
          preview.revision !== targetRevision ||
          preview.sample !== sample
        ) {
          setNotice({
            tone: "error",
            text: formatMethodsError("invalid_result", "invalid_result"),
          });
          return;
        }
        setActivePreview(preview);
        setNotice(null);
      },
    });
  };

  const handleUsePreview = () => {
    if (
      actionsBlocked ||
      !activePreview ||
      activePreview.sample ||
      activePreview.requiresRebind ||
      activePreview.runToken === null ||
      activePreview.scope !== scope
    ) {
      return;
    }
    const token = activePreview.runToken;
    if (consumedRunTokensRef.current.has(token)) {
      return;
    }
    consumedRunTokensRef.current.add(token);
    const run: WorkbenchMethodUseRun = {
      text: activePreview.text,
      runToken: token,
    };
    setActivePreview(null);
    onUse(run);
    setNotice({
      tone: "info",
      text: "已带到工作台草稿，请在工作台确认后再运行。",
    });
  };

  const handleRequestExportPreview = () => {
    if (actionsBlocked || !selectedItem || !selectedRevision) return;
    const targetId = selectedItem.id;
    const targetRevision = selectedRevision.revision;
    setActivePreview(null);
    void runOperation({
      label: "正在准备导出预览…",
      mutating: false,
      fallbackError: "failed",
      execute: () =>
        port.previewExport(scope, {
          id: targetId,
          revision: targetRevision,
        }),
      onSuccess: (preview) => {
        if (
          preview.scope !== scope ||
          preview.id !== targetId ||
          preview.revision !== targetRevision
        ) {
          setNotice({
            tone: "error",
            text: formatMethodsError("invalid_result", "invalid_result"),
          });
          return;
        }
        setExportPreview(preview);
        setNotice(null);
      },
    });
  };

  const handleConfirmExport = () => {
    if (
      !isVisible ||
      !exportPreview ||
      exportPreview.scope !== scope ||
      unverified ||
      isBusy
    ) {
      return;
    }
    const { token } = exportPreview;
    void runOperation({
      label: "正在导出分享文件…",
      mutating: true,
      fallbackError: "pending_verification",
      execute: () => port.export(scope, { token }),
      onSuccess: (result) => {
        setExportPreview(null);
        if (result.scope !== scope || result.token !== token) {
          setUnverified(true);
          setNotice({
            tone: "warning",
            text: formatMethodsError("invalid_result", "invalid_result"),
          });
          return;
        }
        setNotice({
          tone: "info",
          text:
            result.status === "exported" ? "已导出分享文件。" : "已取消导出。",
        });
      },
    });
  };

  const handleImport = () => {
    if (actionsBlocked) return;
    const previousIds = new Set(items.map((item) => item.id));
    setActivePreview(null);
    setExportPreview(null);
    void runOperation({
      label: "正在导入离线分享包…",
      mutating: true,
      fallbackError: "pending_verification",
      execute: () => port.import(scope),
      onSuccess: (next) => {
        if (next === null) {
          setNotice({ tone: "info", text: "已取消导入。" });
          return;
        }
        if (next.scope !== scope) {
          setUnverified(true);
          setNotice({
            tone: "warning",
            text: formatMethodsError("invalid_result", "invalid_result"),
          });
          return;
        }
        setSnapshot(next);
        setEditorDraft(null);
        setEditorBaseline(null);
        setEditorError("");
        setVarValues({});
        setVarError("");
        const imported =
          next.items.find((item) => !previousIds.has(item.id)) ??
          next.items[next.items.length - 1] ??
          null;
        if (imported) {
          setSelectedId(imported.id);
          setSelectedRevisionNumber(imported.currentRevision);
          const rev = imported.revisions[imported.revisions.length - 1];
          setNotice({
            tone: rev?.requiresRebind ? "warning" : "info",
            text: rev?.requiresRebind
              ? "已作为新草稿导入，不会恢复原权限或关联引用；重新绑定前仅支持样例试算。"
              : "已作为新草稿导入，不会恢复原权限。",
          });
        } else {
          setNotice({ tone: "info", text: "导入已完成。" });
        }
      },
    });
  };

  const handleSectionBlur = (event: FocusEvent<HTMLElement>) => {
    const next = event.relatedTarget;
    if (
      next instanceof Node &&
      !event.currentTarget.contains(next) &&
      !(
        next instanceof Element &&
        next.closest('[role="dialog"], [data-workbench-methods-dialog="true"]')
      )
    ) {
      setActivePreview(null);
    }
  };

  const handleListKeyDown = (
    event: KeyboardEvent<HTMLButtonElement>,
    index: number,
  ) => {
    if (items.length <= 1) return;
    let nextIndex: number | null = null;
    if (event.key === "ArrowDown") {
      nextIndex = (index + 1) % items.length;
    } else if (event.key === "ArrowUp") {
      nextIndex = (index - 1 + items.length) % items.length;
    } else if (event.key === "Home") {
      nextIndex = 0;
    } else if (event.key === "End") {
      nextIndex = items.length - 1;
    }
    if (nextIndex !== null) {
      event.preventDefault();
      listRefs.current[nextIndex]?.focus();
    }
  };

  const reuseSummary = snapshot ? describeReuseStats(snapshot.reuse) : null;

  return (
    <section
      className="fy-workbench-methods"
      aria-label="个人工作方法与指令"
      aria-busy={isBusy}
      onBlur={handleSectionBlur}
    >
      <header className="fy-methods-topbar">
        <div className="fy-methods-title-group">
          <h2>个人工作方法与指令</h2>
          <p className="fy-methods-muted">
            仅保存在本机，用于沉淀可复用的工作步骤与常用指令。
          </p>
        </div>

        <div className="fy-methods-actions">
          <Button
            className="fy-control-button-primary"
            disabled={actionsBlocked}
            onClick={() => handleStartCreate("method")}
          >
            新建工作方法
          </Button>
          <Button
            disabled={actionsBlocked}
            onClick={() => handleStartCreate("instruction")}
          >
            新建个人指令
          </Button>
          <Button disabled={actionsBlocked} onClick={handleImport}>
            导入分享包
          </Button>
          {(loadFailed || unverified) && (
            <Button
              disabled={isBusy || !scopeValid}
              onClick={() => loadSnapshot({ isRecheck: true })}
            >
              重新核对本机内容
            </Button>
          )}
        </div>
      </header>

      {reuseSummary && (
        <div className="fy-methods-reuse-banner" aria-label="七日复用统计">
          <strong className="fy-methods-reuse-metric">
            {reuseSummary.summary}
          </strong>
          <span className="fy-methods-muted">{reuseSummary.guidance}</span>
        </div>
      )}

      {unverified ? (
        <InlineNotice tone="warning">
          {notice?.text ??
            "上次写入的结果不明确，已暂停后续写入以避免重复修改。请先重新核对本机内容。"}
        </InlineNotice>
      ) : (
        notice && <InlineNotice tone={notice.tone}>{notice.text}</InlineNotice>
      )}

      {busy && (
        <div className="fy-methods-loading-bar" role="status">
          <Spinner label={busy} />
          <span>{busy}</span>
        </div>
      )}

      {!scopeValid ? (
        <EmptyState
          title="无法读取当前项目的工作方法"
          description="请先选择有效项目后再打开个人工作方法与指令。"
        />
      ) : !snapshot && loadFailed ? (
        <EmptyState
          title="暂时无法读取本机工作方法"
          description="请检查本机存储后重试。"
          actions={
            <Button disabled={isBusy} onClick={() => loadSnapshot()}>
              重新核对本机内容
            </Button>
          }
        />
      ) : !snapshot ? (
        <div className="fy-methods-loading-box">
          <Spinner label="正在读取本机工作方法" />
        </div>
      ) : (
        <div className="fy-methods-layout">
          <aside className="fy-methods-sidebar" aria-label="方法与指令列表">
            {items.length === 0 ? (
              <EmptyState
                title="还没有保存的工作方法或指令"
                description="可新建纯文本工作方法、个人指令，或离线导入分享包。"
              />
            ) : (
              <ul className="fy-methods-list">
                {items.map((item, index) => {
                  const latest = item.revisions[item.revisions.length - 1];
                  const isSelected = selectedItem?.id === item.id;
                  return (
                    <li key={item.id}>
                      <button
                        ref={(el) => {
                          listRefs.current[index] = el;
                        }}
                        type="button"
                        className="fy-methods-list-btn"
                        aria-current={isSelected ? "true" : undefined}
                        onKeyDown={(event) => handleListKeyDown(event, index)}
                        onClick={() => selectItem(item)}
                      >
                        <div className="fy-methods-list-head">
                          <strong>{latest?.content.title ?? "未命名"}</strong>
                          <Badge tone="neutral">
                            {latest?.content.kind === "method"
                              ? "工作方法"
                              : "个人指令"}
                          </Badge>
                        </div>
                        <div className="fy-methods-list-meta">
                          <span>{`v${String(item.currentRevision)}`}</span>
                          {latest?.content.kind === "instruction" &&
                            latest.content.shortcutTag && (
                              <span>{`#${latest.content.shortcutTag}`}</span>
                            )}
                          {latest?.requiresRebind && (
                            <Badge tone="warning">需重新绑定</Badge>
                          )}
                          {latest?.verified && (
                            <Badge tone="ok">已稳定复用</Badge>
                          )}
                        </div>
                      </button>
                    </li>
                  );
                })}
              </ul>
            )}
          </aside>

          <div className="fy-methods-detail">
            {editorDraft ? (
              <MethodEditorForm
                draft={editorDraft}
                disabled={actionsBlocked}
                validationError={editorError}
                onChange={(next) => {
                  setEditorDraft(next);
                  setEditorError("");
                }}
                onSubmit={handleSaveDraft}
                onCancel={handleCancelEdit}
              />
            ) : selectedItem && selectedRevision ? (
              <>
                <section className="fy-methods-card" aria-label="内容详情">
                  <div className="fy-methods-detail-head">
                    <div className="fy-methods-title-group">
                      <div className="fy-methods-chips">
                        <h3>{selectedRevision.content.title}</h3>
                        <Badge tone="neutral">
                          {selectedRevision.content.kind === "method"
                            ? "工作方法"
                            : "个人指令"}
                        </Badge>
                        <Badge tone="accent">
                          {`v${String(selectedRevision.revision)}`}
                        </Badge>
                        {selectedRevision.content.kind === "instruction" &&
                          selectedRevision.content.shortcutTag && (
                            <Badge tone="neutral">
                              {selectedRevision.content.shortcutTag}
                            </Badge>
                          )}
                        {selectedRevision.requiresRebind && (
                          <Badge tone="warning">需重新绑定</Badge>
                        )}
                        {selectedRevision.verified && (
                          <Badge tone="ok">已稳定复用</Badge>
                        )}
                      </div>
                      <p className="fy-methods-muted">
                        {`当前版本已完成 ${String(selectedRevision.completedRuns)} 次`}
                      </p>
                    </div>

                    <div className="fy-methods-actions">
                      <Button
                        disabled={actionsBlocked}
                        onClick={handleStartEdit}
                      >
                        编辑为新版本
                      </Button>
                      <Button
                        dialogOriginRef={exportOriginRef}
                        disabled={actionsBlocked}
                        onClick={handleRequestExportPreview}
                      >
                        导出分享包
                      </Button>
                    </div>
                  </div>

                  {selectedRevision.content.kind === "method" ? (
                    <div className="fy-methods-content-body">
                      <div>
                        <h4 className="fy-methods-subhead">执行步骤</h4>
                        <ol className="fy-methods-steps">
                          {selectedRevision.content.steps.map((step, i) => (
                            <li key={`${String(i)}-${step}`}>{step}</li>
                          ))}
                        </ol>
                      </div>
                      <div>
                        <h4 className="fy-methods-subhead">完成检查</h4>
                        <ul className="fy-methods-checklist">
                          {selectedRevision.content.checklist.map(
                            (check, i) => (
                              <li key={`${String(i)}-${check}`}>{check}</li>
                            ),
                          )}
                        </ul>
                      </div>
                    </div>
                  ) : (
                    <div className="fy-methods-content-body">
                      <h4 className="fy-methods-subhead">指令正文</h4>
                      <pre className="fy-methods-pre">
                        {selectedRevision.content.template}
                      </pre>
                    </div>
                  )}
                </section>

                <MethodPreviewPanel
                  revision={selectedRevision}
                  values={varValues}
                  disabled={actionsBlocked}
                  formalDisabled={unverified}
                  validationError={varError}
                  activePreview={activePreview}
                  onValueChange={(key, value) => {
                    setVarValues((prev) => ({ ...prev, [key]: value }));
                    setVarError("");
                    setActivePreview(null);
                  }}
                  onPreview={handlePreview}
                  onUsePreview={handleUsePreview}
                />

                <MethodHistoryList
                  item={selectedItem}
                  selectedRevisionNumber={selectedRevision.revision}
                  disabled={actionsBlocked}
                  rollbackDisabled={Boolean(editorDraft)}
                  onSelectRevision={(rev) => {
                    setSelectedRevisionNumber(rev);
                    setVarValues({});
                    setVarError("");
                    setActivePreview(null);
                  }}
                  onRollback={handleRollback}
                />
              </>
            ) : (
              <EmptyState
                title="选择或新建工作方法"
                description="点击左上角新建工作方法或个人指令，或导入离线分享包开始使用。"
              />
            )}
          </div>
        </div>
      )}

      <ExportReviewDialog
        visible={isVisible}
        exportPreview={exportPreview}
        busy={isBusy}
        originRef={exportOriginRef}
        onCancel={() => setExportPreview(null)}
        onConfirm={handleConfirmExport}
      />
    </section>
  );
}
