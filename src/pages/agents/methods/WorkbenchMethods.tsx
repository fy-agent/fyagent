import {
  useCallback,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type FocusEvent,
  type KeyboardEvent,
} from "react";

import {
  parseWorkbenchMemorySnapshot,
  type Item as WorkbenchMemoryItem,
  type WorkbenchMemoryPort,
} from "../../../shared/features/workbench-memory";
import {
  WORKBENCH_METHODS_MAX_CONTEXT_BINDINGS,
  containsSuspectedSensitiveContent,
  extractWorkbenchMethodsErrorCode,
  isNonNilLowercaseUuid,
  parseWorkbenchMethodsSnapshot,
  sanitizeWorkbenchMethodChange,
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
  formatBindContextError,
  formatMemoryReadError,
  formatMethodsError,
  isUncertainOutcomeError,
} from "./copy";
import {
  buildBindContextBindings,
  filterEligibleContextItems,
  isEligibleBindContextItem,
} from "./bindContext";
import { BindContextDialog } from "./BindContextDialog";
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
import { RESULT_DRAFT_BUTTON_LABEL } from "./resultDraft";
import { useResultMethodDraft } from "./useResultMethodDraft";
import "./WorkbenchMethods.css";

export interface WorkbenchMethodsProps {
  formalPreviewRef?: React.RefObject<HTMLButtonElement>;
  scope: string;
  active: boolean;
  port: WorkbenchMethodsPort;
  memoryPort?: WorkbenchMemoryPort;
  draftSourceRequestId?: string | null;
  onUse: (run: WorkbenchMethodUseRun) => void;
  onDirtyChange?: (dirty: boolean) => void;
}

interface NoticeState {
  readonly bindingResult?: boolean;
  readonly draftResult?: boolean;
  readonly tone: "info" | "warning" | "error";
  readonly text: string;
}

interface BindContextSession {
  readonly itemId: string;
  readonly expectedRevision: number;
  readonly methodTitle: string;
  readonly loading: boolean;
  readonly loadError: string;
  readonly submitError: string;
  readonly eligibleItems: readonly WorkbenchMemoryItem[];
  readonly filteredOutCount: number;
  readonly selectedIds: readonly string[];
}

type BusyOperation =
  | "load"
  | "save"
  | "rollback"
  | "bind_context"
  | "preview"
  | "export_preview"
  | "export"
  | "import";

const OPERATION_TIMEOUT_MS = 60_000;

export function WorkbenchMethods({
  scope,
  active,
  port,
  memoryPort,
  draftSourceRequestId,
  onUse,
  formalPreviewRef,
  onDirtyChange,
}: WorkbenchMethodsProps) {
  const isVisible = usePersistentVisibility() && active;
  const scopeValid = isNonNilLowercaseUuid(scope);
  const listLockHintId = useId();

  const [trackedSource, setTrackedSource] = useState({ scope, port });
  const [trackedMemoryPort, setTrackedMemoryPort] = useState(memoryPort);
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
  const [bindSession, setBindSession] = useState<BindContextSession | null>(
    null,
  );
  const [busy, setBusy] = useState("");
  const [busyOperation, setBusyOperation] = useState<BusyOperation | null>(
    null,
  );
  const [notice, setNotice] = useState<NoticeState | null>(null);
  const [unverified, setUnverified] = useState(false);
  const [loadFailed, setLoadFailed] = useState(false);

  const scopeEpochRef = useRef(0);
  const selectionEpochRef = useRef(0);
  const previewEpochRef = useRef(0);
  const bindReadEpochRef = useRef(0);
  const inFlightRef = useRef<symbol | null>(null);
  const loadedSourceRef = useRef<{
    scope: string;
    port: WorkbenchMethodsPort;
  } | null>(null);
  const currentSelectionRef = useRef<{
    itemId: string | null;
    revision: number | null;
    editing: boolean;
  }>({
    itemId: null,
    revision: null,
    editing: false,
  });
  const currentDraftRef = useRef<MethodEditorDraft | null>(null);
  const currentBaselineRef = useRef<MethodEditorDraft | null>(null);
  const exportPreviewRef = useRef<WorkbenchMethodExportPreview | null>(null);
  const bindSessionRef = useRef<BindContextSession | null>(null);
  const consumedRunTokensRef = useRef<Set<string>>(new Set());
  const onDirtyChangeRef = useRef(onDirtyChange);
  const lastReportedDirtyRef = useRef(false);
  const exportOriginRef = useRef<HTMLElement | null>(null) as DialogOriginRef;
  const bindContextOriginRef = useRef<HTMLElement | null>(
    null,
  ) as DialogOriginRef;
  const listRefs = useRef<Array<HTMLButtonElement | null>>([]);
  const resultDraftTriggerRef = useRef<HTMLButtonElement>(null);
  const newMethodButtonRef = useRef<HTMLButtonElement>(null);
  const resultDraftPendingRef = useRef<() => boolean>(() => false);

  // Reset UI state synchronously when switching project scope or port instance.
  if (trackedSource.scope !== scope || trackedSource.port !== port) {
    setTrackedSource({ scope, port });
    setTrackedMemoryPort(memoryPort);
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
    setBindSession(null);
    setBusy("");
    setBusyOperation(null);
    setNotice(null);
    setUnverified(false);
    setLoadFailed(false);
  } else if (trackedMemoryPort !== memoryPort) {
    setTrackedMemoryPort(memoryPort);
    setBindSession(null);
  }

  // Immediately revoke transient preview/export tokens and close bind picker when panel goes inactive.
  if (
    !isVisible &&
    (activePreview !== null || exportPreview !== null || bindSession !== null)
  ) {
    setActivePreview(null);
    setExportPreview(null);
    setBindSession(null);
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
    selectionEpochRef.current += 1;
    previewEpochRef.current += 1;
    bindReadEpochRef.current += 1;
    inFlightRef.current = null;
    loadedSourceRef.current = null;
    currentSelectionRef.current = {
      itemId: null,
      revision: null,
      editing: false,
    };
    currentDraftRef.current = null;
    currentBaselineRef.current = null;
    exportPreviewRef.current = null;
    bindSessionRef.current = null;
    return () => {
      scopeEpochRef.current += 1;
      selectionEpochRef.current += 1;
      previewEpochRef.current += 1;
      bindReadEpochRef.current += 1;
      inFlightRef.current = null;
      loadedSourceRef.current = null;
      bindSessionRef.current = null;
    };
  }, [scope, port]);

  useEffect(() => {
    bindReadEpochRef.current += 1;
    bindSessionRef.current = null;
  }, [memoryPort]);

  useEffect(() => {
    if (!isVisible) {
      previewEpochRef.current += 1;
      bindReadEpochRef.current += 1;
      exportPreviewRef.current = null;
      bindSessionRef.current = null;
    }
  }, [isVisible]);

  // Revoke active preview runToken and export preview token on window blur / tab hide.
  useEffect(() => {
    if (!isVisible) return;
    const revokeTokens = () => {
      previewEpochRef.current += 1;
      exportPreviewRef.current = null;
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
      readonly operation: BusyOperation;
      readonly label: string;
      readonly mutating: boolean;
      readonly fallbackError: WorkbenchMethodsError;
      readonly formatError?: (error: unknown) => string;
      readonly execute: () => Promise<T>;
      readonly onSuccess: (result: T) => void;
      readonly onError?: (
        code: WorkbenchMethodsError | null,
        error: unknown,
      ) => void;
    }) => {
      if (inFlightRef.current !== null || resultDraftPendingRef.current())
        return;
      const opToken = Symbol();
      const epoch = scopeEpochRef.current;
      inFlightRef.current = opToken;
      setBusy(options.label);
      setBusyOperation(options.operation);

      const timer = window.setTimeout(() => {
        if (
          inFlightRef.current !== opToken ||
          scopeEpochRef.current !== epoch
        ) {
          return;
        }
        inFlightRef.current = null;
        exportPreviewRef.current = null;
        bindReadEpochRef.current += 1;
        bindSessionRef.current = null;
        setBusy("");
        setBusyOperation(null);
        setActivePreview(null);
        setExportPreview(null);
        setBindSession(null);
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
          exportPreviewRef.current = null;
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
          text: options.formatError
            ? options.formatError(error)
            : formatMethodsError(error, options.fallbackError),
        });
        options.onError?.(code, error);
      } finally {
        window.clearTimeout(timer);
        if (
          inFlightRef.current === opToken &&
          scopeEpochRef.current === epoch
        ) {
          inFlightRef.current = null;
          setBusy("");
          setBusyOperation(null);
        }
      }
    },
    [],
  );

  const loadSnapshot = useCallback(
    (options?: { readonly isRecheck?: boolean }) => {
      if (!scopeValid) return;
      void runOperation({
        operation: "load",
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
          const prevSelectedId = currentSelectionRef.current.itemId;
          const nextSelectedItem =
            (prevSelectedId
              ? next.items.find((item) => item.id === prevSelectedId)
              : undefined) ??
            next.items[0] ??
            null;
          const nextRevision =
            nextSelectedItem?.revisions[nextSelectedItem.revisions.length - 1]
              ?.revision ?? null;
          selectionEpochRef.current += 1;
          exportPreviewRef.current = null;
          bindReadEpochRef.current += 1;
          bindSessionRef.current = null;
          currentSelectionRef.current = {
            itemId: nextSelectedItem?.id ?? null,
            revision: nextRevision,
            editing: currentDraftRef.current !== null,
          };
          setLoadFailed(false);
          setUnverified(false);
          setSnapshot(next);
          setActivePreview(null);
          setExportPreview(null);
          setBindSession(null);
          setSelectedId(nextSelectedItem?.id ?? null);
          setSelectedRevisionNumber(nextRevision);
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

  const matchedActivePreview = useMemo(() => {
    if (
      !activePreview ||
      !selectedItem ||
      !selectedRevision ||
      editorDraft !== null
    ) {
      return null;
    }
    if (
      activePreview.scope !== scope ||
      activePreview.id !== selectedItem.id ||
      activePreview.revision !== selectedRevision.revision
    ) {
      return null;
    }
    return activePreview;
  }, [activePreview, editorDraft, scope, selectedItem, selectedRevision]);

  const matchedExportPreview = useMemo(() => {
    if (
      !exportPreview ||
      !selectedItem ||
      !selectedRevision ||
      editorDraft !== null
    ) {
      return null;
    }
    if (
      exportPreview.scope !== scope ||
      exportPreview.id !== selectedItem.id ||
      exportPreview.revision !== selectedRevision.revision
    ) {
      return null;
    }
    return exportPreview;
  }, [editorDraft, exportPreview, scope, selectedItem, selectedRevision]);

  const matchedBindSession = useMemo(() => {
    if (
      !bindSession ||
      !memoryPort ||
      !selectedItem ||
      !selectedRevision ||
      editorDraft !== null ||
      selectedRevision.content.kind !== "method" ||
      selectedRevision.revision !== selectedItem.currentRevision
    ) {
      return null;
    }
    if (
      bindSession.itemId !== selectedItem.id ||
      bindSession.expectedRevision !== selectedRevision.revision
    ) {
      return null;
    }
    return bindSession;
  }, [bindSession, editorDraft, memoryPort, selectedItem, selectedRevision]);

  const editorLatestRevision = useMemo(() => {
    if (!editorDraft || editorDraft.mode !== "edit") return null;
    return (
      items.find((item) => item.id === editorDraft.id)?.currentRevision ?? null
    );
  }, [editorDraft, items]);

  useEffect(() => {
    currentSelectionRef.current = {
      itemId: selectedItem?.id ?? null,
      revision: selectedRevision?.revision ?? null,
      editing: editorDraft !== null,
    };
  }, [selectedItem, selectedRevision, editorDraft]);

  useEffect(() => {
    currentDraftRef.current = editorDraft;
    currentBaselineRef.current = editorBaseline;
  }, [editorDraft, editorBaseline]);

  useEffect(() => {
    exportPreviewRef.current = exportPreview;
  }, [exportPreview]);

  useEffect(() => {
    bindSessionRef.current = bindSession;
  }, [bindSession]);

  const hasExportReviewOpen = matchedExportPreview !== null;
  const hasBindDialogOpen = matchedBindSession !== null;
  const baseActionsBlocked =
    !isVisible ||
    !scopeValid ||
    !snapshot ||
    unverified ||
    loadFailed ||
    Boolean(busy);
  const canStartResultDraft =
    !baseActionsBlocked && !dirty && !hasExportReviewOpen && !hasBindDialogOpen;

  const applyResultDraft = useCallback(
    (draft: MethodEditorDraft, baseline: MethodEditorDraft) => {
      if (
        inFlightRef.current !== null ||
        exportPreviewRef.current !== null ||
        bindSessionRef.current !== null ||
        isDraftDirty(currentDraftRef.current, currentBaselineRef.current)
      ) {
        return;
      }
      selectionEpochRef.current += 1;
      currentDraftRef.current = draft;
      currentBaselineRef.current = baseline;
      exportPreviewRef.current = null;
      currentSelectionRef.current = {
        itemId: currentSelectionRef.current.itemId,
        revision: currentSelectionRef.current.revision,
        editing: true,
      };
      setEditorDraft(draft);
      setEditorBaseline(baseline);
      setEditorError("");
      setActivePreview(null);
      setExportPreview(null);
      setNotice(null);
    },
    [],
  );

  const resultFeedback = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (isVisible && notice?.draftResult) {
      const feedback = resultFeedback.current;
      feedback?.focus({ preventScroll: true });
      feedback?.scrollIntoView?.({ block: "center", inline: "nearest" });
    }
  }, [isVisible, notice]);

  const resultDraft = useResultMethodDraft({
    scope,
    port,
    visible: isVisible,
    draftSourceRequestId,
    isEditing: editorDraft !== null,
    canStart: canStartResultDraft,
    canReturnFocus: canStartResultDraft,
    triggerRef: resultDraftTriggerRef,
    fallbackFocusRef: newMethodButtonRef,
    isBlockedNow: () =>
      inFlightRef.current !== null ||
      exportPreviewRef.current !== null ||
      bindSessionRef.current !== null,
    hasUnsavedDraft: () =>
      isDraftDirty(currentDraftRef.current, currentBaselineRef.current),
    onDraftReady: applyResultDraft,
    onNotice: (feedback) =>
      setNotice(feedback && { ...feedback, draftResult: true }),
    timeoutMs: OPERATION_TIMEOUT_MS,
  });

  useEffect(() => {
    resultDraftPendingRef.current = resultDraft.isPending;
  }, [resultDraft.isPending]);

  const busyText = busy || resultDraft.busyLabel;
  const isBusy = Boolean(busyText);
  const isSaving = busyOperation === "save";
  const isBindingContext = busyOperation === "bind_context";
  const actionsBlocked = baseActionsBlocked || resultDraft.pending;
  const detailActionsBlocked =
    actionsBlocked || hasExportReviewOpen || hasBindDialogOpen;
  const topbarActionsBlocked =
    actionsBlocked || dirty || hasExportReviewOpen || hasBindDialogOpen;
  const listSwitchBlocked =
    !isVisible ||
    !scopeValid ||
    !snapshot ||
    isBusy ||
    hasExportReviewOpen ||
    hasBindDialogOpen ||
    dirty;

  const listLockReason = isBusy
    ? `${busyText}，完成后可切换条目。`
    : hasExportReviewOpen
      ? "请先完成或取消导出检查后再切换条目。"
      : hasBindDialogOpen
        ? "请先完成或取消本机资料绑定后再切换条目。"
        : dirty
          ? "当前有未保存修改，请先保存或取消编辑后再切换条目。"
          : "";

  const topbarLockReason = isBusy
    ? busyText
    : hasExportReviewOpen
      ? "请先完成或取消导出检查"
      : hasBindDialogOpen
        ? "请先完成或取消本机资料绑定"
        : dirty
          ? "当前有未保存修改，请先保存或取消编辑"
          : unverified
            ? "上次写入结果不明确，请先点击“重新核对本机内容”"
            : loadFailed
              ? "请先重新核对本机内容"
              : "";

  const selectItem = (item: WorkbenchMethodItem) => {
    if (
      listSwitchBlocked ||
      inFlightRef.current !== null ||
      resultDraft.isPending() ||
      exportPreviewRef.current !== null ||
      bindSessionRef.current !== null ||
      isDraftDirty(currentDraftRef.current, currentBaselineRef.current)
    ) {
      return;
    }
    selectionEpochRef.current += 1;
    currentDraftRef.current = null;
    currentBaselineRef.current = null;
    exportPreviewRef.current = null;
    currentSelectionRef.current = {
      itemId: item.id,
      revision: item.currentRevision,
      editing: false,
    };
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

  const handleSelectRevision = (rev: number) => {
    if (
      detailActionsBlocked ||
      inFlightRef.current !== null ||
      resultDraft.isPending() ||
      exportPreviewRef.current !== null ||
      bindSessionRef.current !== null ||
      currentDraftRef.current !== null ||
      !selectedItem
    ) {
      return;
    }
    selectionEpochRef.current += 1;
    currentSelectionRef.current = {
      itemId: selectedItem.id,
      revision: rev,
      editing: false,
    };
    setSelectedRevisionNumber(rev);
    setVarValues({});
    setVarError("");
    setActivePreview(null);
  };

  const handleStartCreate = (kind: WorkbenchMethodKind) => {
    if (
      topbarActionsBlocked ||
      inFlightRef.current !== null ||
      resultDraft.isPending() ||
      exportPreviewRef.current !== null ||
      bindSessionRef.current !== null ||
      isDraftDirty(currentDraftRef.current, currentBaselineRef.current)
    ) {
      return;
    }
    const draft = createNewDraft(kind, crypto.randomUUID());
    selectionEpochRef.current += 1;
    currentDraftRef.current = draft;
    currentBaselineRef.current = draft;
    exportPreviewRef.current = null;
    currentSelectionRef.current = {
      itemId: currentSelectionRef.current.itemId,
      revision: currentSelectionRef.current.revision,
      editing: true,
    };
    setEditorDraft(draft);
    setEditorBaseline(draft);
    setEditorError("");
    setActivePreview(null);
    setExportPreview(null);
    setNotice(null);
  };

  const handleStartEdit = () => {
    if (
      detailActionsBlocked ||
      inFlightRef.current !== null ||
      resultDraft.isPending() ||
      exportPreviewRef.current !== null ||
      bindSessionRef.current !== null ||
      isDraftDirty(currentDraftRef.current, currentBaselineRef.current) ||
      !selectedItem
    ) {
      return;
    }
    const draft = createEditDraft(selectedItem);
    selectionEpochRef.current += 1;
    currentDraftRef.current = draft;
    currentBaselineRef.current = draft;
    exportPreviewRef.current = null;
    currentSelectionRef.current = {
      itemId: selectedItem.id,
      revision: selectedItem.currentRevision,
      editing: true,
    };
    setEditorDraft(draft);
    setEditorBaseline(draft);
    setEditorError("");
    setActivePreview(null);
    setExportPreview(null);
    setNotice(null);
  };

  const handleDraftChange = (next: MethodEditorDraft) => {
    if (
      actionsBlocked ||
      inFlightRef.current !== null ||
      resultDraft.isPending()
    ) {
      return;
    }
    currentDraftRef.current = next;
    setEditorDraft(next);
    setEditorError("");
  };

  const handleCancelEdit = () => {
    if (isBusy || inFlightRef.current !== null || resultDraft.isPending()) {
      return;
    }
    const cancelledResultDraft =
      currentDraftRef.current?.fromConfirmedResult === true;
    selectionEpochRef.current += 1;
    currentDraftRef.current = null;
    currentBaselineRef.current = null;
    currentSelectionRef.current = {
      itemId: selectedItem?.id ?? null,
      revision: selectedRevision?.revision ?? null,
      editing: false,
    };
    setEditorDraft(null);
    setEditorBaseline(null);
    setEditorError("");
    if (cancelledResultDraft) {
      resultDraft.scheduleReturnFocus();
    }
  };

  const handleSaveDraft = () => {
    if (
      actionsBlocked ||
      inFlightRef.current !== null ||
      resultDraft.isPending() ||
      !editorDraft
    ) {
      return;
    }
    const built = buildChangeFromDraft(editorDraft);
    if (!built.ok) {
      setEditorError(built.message);
      return;
    }
    setEditorError("");
    const change = built.change;
    const expectedNextRevision = change.expectedRevision + 1;
    const opSelectionEpoch = selectionEpochRef.current;
    void runOperation({
      operation: "save",
      label: "正在保存新版本…",
      mutating: true,
      fallbackError: "pending_verification",
      execute: () => port.update(scope, change),
      onSuccess: (next) => {
        if (
          selectionEpochRef.current !== opSelectionEpoch ||
          currentDraftRef.current?.id !== change.id ||
          currentDraftRef.current?.expectedRevision !== change.expectedRevision
        ) {
          return;
        }
        const savedItem = next.items.find((item) => item.id === change.id);
        if (
          next.scope !== scope ||
          !savedItem ||
          savedItem.currentRevision !== expectedNextRevision
        ) {
          setUnverified(true);
          setNotice({
            tone: "warning",
            text: formatMethodsError("invalid_result", "invalid_result"),
          });
          return;
        }
        selectionEpochRef.current += 1;
        currentDraftRef.current = null;
        currentBaselineRef.current = null;
        exportPreviewRef.current = null;
        currentSelectionRef.current = {
          itemId: savedItem.id,
          revision: savedItem.currentRevision,
          editing: false,
        };
        setSnapshot(next);
        setSelectedId(savedItem.id);
        setSelectedRevisionNumber(savedItem.currentRevision);
        setEditorDraft(null);
        setEditorBaseline(null);
        setEditorError("");
        setVarValues({});
        setVarError("");
        setActivePreview(null);
        setNotice({
          tone: "info",
          draftResult: editorDraft.fromConfirmedResult === true,
          text: `已保存为 v${String(savedItem.currentRevision)}。`,
        });
      },
    });
  };

  const handleRollback = (targetRevision: number) => {
    if (
      detailActionsBlocked ||
      inFlightRef.current !== null ||
      resultDraft.isPending() ||
      exportPreviewRef.current !== null ||
      bindSessionRef.current !== null ||
      currentDraftRef.current !== null ||
      !selectedItem
    ) {
      return;
    }
    const targetId = selectedItem.id;
    const expectedRevision = selectedItem.currentRevision;
    const expectedNextRevision = expectedRevision + 1;
    const opSelectionEpoch = selectionEpochRef.current;
    const change = {
      op: "rollback" as const,
      id: targetId,
      expectedRevision,
      targetRevision,
    };
    void runOperation({
      operation: "rollback",
      label: "正在回退为新版本…",
      mutating: true,
      fallbackError: "pending_verification",
      execute: () => port.update(scope, change),
      onSuccess: (next) => {
        if (
          selectionEpochRef.current !== opSelectionEpoch ||
          currentSelectionRef.current.itemId !== targetId ||
          currentSelectionRef.current.editing
        ) {
          return;
        }
        const updated = next.items.find((item) => item.id === targetId);
        if (
          next.scope !== scope ||
          !updated ||
          updated.currentRevision !== expectedNextRevision
        ) {
          setUnverified(true);
          setNotice({
            tone: "warning",
            text: formatMethodsError("invalid_result", "invalid_result"),
          });
          return;
        }
        const latestRev = updated.revisions[updated.revisions.length - 1];
        selectionEpochRef.current += 1;
        currentDraftRef.current = null;
        currentBaselineRef.current = null;
        exportPreviewRef.current = null;
        currentSelectionRef.current = {
          itemId: updated.id,
          revision: updated.currentRevision,
          editing: false,
        };
        setSnapshot(next);
        setSelectedId(updated.id);
        setSelectedRevisionNumber(updated.currentRevision);
        setEditorDraft(null);
        setEditorBaseline(null);
        setVarValues({});
        setVarError("");
        setActivePreview(null);
        setNotice({
          tone: latestRev?.requiresRebind ? "warning" : "info",
          text: latestRev?.requiresRebind
            ? `已回退 v${String(targetRevision)} 为新版本 v${String(latestRev.revision)}。原绑定不会自动恢复，重新绑定前仅支持样例试算。`
            : `已将 v${String(targetRevision)} 回退为新版本 v${String(updated.currentRevision)}。`,
        });
      },
    });
  };

  const handlePreview = (sample: boolean) => {
    if (
      detailActionsBlocked ||
      inFlightRef.current !== null ||
      resultDraft.isPending() ||
      exportPreviewRef.current !== null ||
      bindSessionRef.current !== null ||
      currentDraftRef.current !== null ||
      !selectedItem ||
      !selectedRevision
    ) {
      return;
    }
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
    const opSelectionEpoch = selectionEpochRef.current;
    const opPreviewEpoch = previewEpochRef.current;

    void runOperation({
      operation: "preview",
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
          selectionEpochRef.current !== opSelectionEpoch ||
          previewEpochRef.current !== opPreviewEpoch ||
          currentSelectionRef.current.itemId !== targetId ||
          currentSelectionRef.current.revision !== targetRevision ||
          currentSelectionRef.current.editing
        ) {
          return;
        }
        if (
          preview.scope !== scope ||
          preview.id !== targetId ||
          preview.revision !== targetRevision ||
          preview.sample !== sample
        ) {
          setActivePreview(null);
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
      detailActionsBlocked ||
      inFlightRef.current !== null ||
      resultDraft.isPending() ||
      !matchedActivePreview ||
      matchedActivePreview.sample ||
      matchedActivePreview.requiresRebind ||
      matchedActivePreview.runToken === null
    ) {
      return;
    }
    const token = matchedActivePreview.runToken;
    if (consumedRunTokensRef.current.has(token)) {
      return;
    }
    consumedRunTokensRef.current.add(token);
    const run: WorkbenchMethodUseRun = {
      text: matchedActivePreview.text,
      runToken: token,
    };
    setActivePreview(null);
    onUse(run);
    setNotice({
      tone: "info",
      text: "请在工作台核对草稿并确认。",
    });
  };

  const handleRequestExportPreview = () => {
    if (
      detailActionsBlocked ||
      inFlightRef.current !== null ||
      resultDraft.isPending() ||
      exportPreviewRef.current !== null ||
      bindSessionRef.current !== null ||
      currentDraftRef.current !== null ||
      !selectedItem ||
      !selectedRevision
    ) {
      return;
    }
    const targetId = selectedItem.id;
    const targetRevision = selectedRevision.revision;
    const opSelectionEpoch = selectionEpochRef.current;
    const opPreviewEpoch = previewEpochRef.current;
    setActivePreview(null);
    void runOperation({
      operation: "export_preview",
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
          selectionEpochRef.current !== opSelectionEpoch ||
          previewEpochRef.current !== opPreviewEpoch ||
          currentSelectionRef.current.itemId !== targetId ||
          currentSelectionRef.current.revision !== targetRevision ||
          currentSelectionRef.current.editing
        ) {
          return;
        }
        if (
          preview.scope !== scope ||
          preview.id !== targetId ||
          preview.revision !== targetRevision
        ) {
          exportPreviewRef.current = null;
          setExportPreview(null);
          setNotice({
            tone: "error",
            text: formatMethodsError("invalid_result", "invalid_result"),
          });
          return;
        }
        exportPreviewRef.current = preview;
        setExportPreview(preview);
        setNotice(null);
      },
    });
  };

  const handleCloseExportDialog = () => {
    if (isBusy || inFlightRef.current !== null) return;
    exportPreviewRef.current = null;
    setExportPreview(null);
  };

  const handleConfirmExport = () => {
    if (
      !isVisible ||
      !matchedExportPreview ||
      unverified ||
      isBusy ||
      inFlightRef.current !== null
    ) {
      return;
    }
    const {
      token,
      id: targetId,
      revision: targetRevision,
    } = matchedExportPreview;
    const opSelectionEpoch = selectionEpochRef.current;
    void runOperation({
      operation: "export",
      label: "正在导出分享文件…",
      mutating: true,
      fallbackError: "pending_verification",
      execute: () => port.export(scope, { token }),
      onSuccess: (result) => {
        exportPreviewRef.current = null;
        setExportPreview(null);
        if (
          selectionEpochRef.current !== opSelectionEpoch ||
          currentSelectionRef.current.itemId !== targetId ||
          currentSelectionRef.current.revision !== targetRevision ||
          currentSelectionRef.current.editing
        ) {
          return;
        }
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
    if (
      topbarActionsBlocked ||
      inFlightRef.current !== null ||
      resultDraft.isPending() ||
      exportPreviewRef.current !== null ||
      bindSessionRef.current !== null ||
      isDraftDirty(currentDraftRef.current, currentBaselineRef.current)
    ) {
      return;
    }
    const previousIds = new Set(items.map((item) => item.id));
    setActivePreview(null);
    exportPreviewRef.current = null;
    setExportPreview(null);
    void runOperation({
      operation: "import",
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
        if (isDraftDirty(currentDraftRef.current, currentBaselineRef.current)) {
          setNotice({
            tone: "info",
            text: "已导入分享包，当前未保存的编辑草稿已保留。",
          });
          return;
        }
        selectionEpochRef.current += 1;
        currentDraftRef.current = null;
        currentBaselineRef.current = null;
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
          currentSelectionRef.current = {
            itemId: imported.id,
            revision: imported.currentRevision,
            editing: false,
          };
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

  const loadBindContextMemory = useCallback(
    (target: {
      readonly itemId: string;
      readonly expectedRevision: number;
      readonly methodTitle: string;
    }) => {
      if (!memoryPort || !scopeValid || !isVisible) return;
      const readEpoch = ++bindReadEpochRef.current;
      const opScopeEpoch = scopeEpochRef.current;
      const opSelectionEpoch = selectionEpochRef.current;
      const readScope = scope;
      const activeMemoryPort = memoryPort;

      const openingSession: BindContextSession = {
        itemId: target.itemId,
        expectedRevision: target.expectedRevision,
        methodTitle: target.methodTitle,
        loading: true,
        loadError: "",
        submitError: "",
        eligibleItems: [],
        filteredOutCount: 0,
        selectedIds: [],
      };
      bindSessionRef.current = openingSession;
      setBindSession(openingSession);

      const isCurrentRead = () =>
        bindReadEpochRef.current === readEpoch &&
        scopeEpochRef.current === opScopeEpoch &&
        selectionEpochRef.current === opSelectionEpoch &&
        !currentSelectionRef.current.editing &&
        currentSelectionRef.current.itemId === target.itemId &&
        currentSelectionRef.current.revision === target.expectedRevision;

      const timer = window.setTimeout(() => {
        if (!isCurrentRead()) return;
        bindReadEpochRef.current += 1;
        const timedOutSession: BindContextSession = {
          ...openingSession,
          loading: false,
          loadError: "读取本机资料超时，请点击“重新读取资料”重试。",
        };
        bindSessionRef.current = timedOutSession;
        setBindSession(timedOutSession);
      }, OPERATION_TIMEOUT_MS);

      void activeMemoryPort
        .read(readScope)
        .then((raw) => {
          if (!isCurrentRead()) return;
          const parsed = parseWorkbenchMemorySnapshot(raw, readScope, {
            requireRevision: false,
          });
          if (!parsed.ok) {
            const invalidSession: BindContextSession = {
              ...openingSession,
              loading: false,
              loadError: formatMemoryReadError("invalid_result"),
            };
            bindSessionRef.current = invalidSession;
            setBindSession(invalidSession);
            return;
          }
          const { eligibleItems, filteredOutCount } =
            filterEligibleContextItems(parsed.value, Date.now());
          const loadedSession: BindContextSession = {
            ...openingSession,
            loading: false,
            loadError: "",
            submitError: "",
            eligibleItems,
            filteredOutCount,
            selectedIds: [],
          };
          bindSessionRef.current = loadedSession;
          setBindSession(loadedSession);
        })
        .catch((error: unknown) => {
          if (!isCurrentRead()) return;
          const failedSession: BindContextSession = {
            ...openingSession,
            loading: false,
            loadError: formatMemoryReadError(error),
          };
          bindSessionRef.current = failedSession;
          setBindSession(failedSession);
        })
        .finally(() => {
          window.clearTimeout(timer);
        });
    },
    [isVisible, memoryPort, scope, scopeValid],
  );

  const handleOpenBindContext = () => {
    if (
      !memoryPort ||
      detailActionsBlocked ||
      inFlightRef.current !== null ||
      resultDraft.isPending() ||
      exportPreviewRef.current !== null ||
      bindSessionRef.current !== null ||
      currentDraftRef.current !== null ||
      isDraftDirty(currentDraftRef.current, currentBaselineRef.current) ||
      !selectedItem ||
      !selectedRevision ||
      selectedRevision.content.kind !== "method" ||
      selectedRevision.revision !== selectedItem.currentRevision
    ) {
      return;
    }
    // A result is the return target only for the save that produced it.
    // A later cancellation belongs to the new trigger.
    setNotice((old) => (old?.bindingResult ? null : old));
    bindContextOriginRef.returnTarget = null;
    bindContextOriginRef.revealOnReturn = true;
    setActivePreview(null);
    loadBindContextMemory({
      itemId: selectedItem.id,
      expectedRevision: selectedItem.currentRevision,
      methodTitle: selectedRevision.content.title,
    });
  };

  const handleReloadBindContext = () => {
    if (
      !matchedBindSession ||
      matchedBindSession.loading ||
      isBusy ||
      inFlightRef.current !== null
    ) {
      return;
    }
    loadBindContextMemory({
      itemId: matchedBindSession.itemId,
      expectedRevision: matchedBindSession.expectedRevision,
      methodTitle: matchedBindSession.methodTitle,
    });
  };

  const handleToggleBindContextItem = (id: string, checked: boolean) => {
    if (
      !matchedBindSession ||
      matchedBindSession.loading ||
      isBusy ||
      inFlightRef.current !== null
    ) {
      return;
    }
    setBindSession((prev) => {
      if (!prev || prev.loading) return prev;
      if (!prev.eligibleItems.some((item) => item.id === id)) {
        return prev;
      }
      let nextSelected: readonly string[];
      if (checked) {
        if (
          prev.selectedIds.includes(id) ||
          prev.selectedIds.length >= WORKBENCH_METHODS_MAX_CONTEXT_BINDINGS
        ) {
          return prev;
        }
        nextSelected = [...prev.selectedIds, id];
      } else {
        nextSelected = prev.selectedIds.filter((entry) => entry !== id);
      }
      const nextSession: BindContextSession = {
        ...prev,
        submitError: "",
        selectedIds: nextSelected,
      };
      bindSessionRef.current = nextSession;
      return nextSession;
    });
  };

  const handleCloseBindDialog = () => {
    if (isBusy || inFlightRef.current !== null) return;
    bindReadEpochRef.current += 1;
    bindSessionRef.current = null;
    setBindSession(null);
  };

  const handleConfirmBindContext = () => {
    if (
      !isVisible ||
      !scopeValid ||
      unverified ||
      isBusy ||
      inFlightRef.current !== null ||
      !matchedBindSession ||
      matchedBindSession.loading ||
      Boolean(matchedBindSession.loadError) ||
      currentDraftRef.current !== null ||
      !selectedItem ||
      !selectedRevision ||
      selectedRevision.content.kind !== "method" ||
      selectedRevision.revision !== selectedItem.currentRevision
    ) {
      return;
    }

    const nowMs = Date.now();
    const built = buildBindContextBindings(
      matchedBindSession.eligibleItems,
      matchedBindSession.selectedIds,
      nowMs,
    );
    if (!built.ok) {
      const message =
        built.reason === "expired"
          ? "部分所选本机资料已过期，本次未保存。请重新读取资料后再选择。"
          : built.reason === "empty"
            ? "请至少选择 1 条本机资料。"
            : built.reason === "too_many"
              ? `单次最多绑定 ${String(WORKBENCH_METHODS_MAX_CONTEXT_BINDINGS)} 条本机资料，请取消多余选项后再保存。`
              : "所选本机资料状态已失效，本次未保存。请重新读取资料后再选择。";
      setBindSession((prev) => {
        if (!prev) return prev;
        const stillValid =
          built.reason === "expired"
            ? prev.eligibleItems.filter((item) =>
                isEligibleBindContextItem(item, nowMs),
              )
            : prev.eligibleItems;
        const validSet = new Set(stillValid.map((item) => item.id));
        const nextSession: BindContextSession = {
          ...prev,
          eligibleItems: stillValid,
          filteredOutCount:
            prev.filteredOutCount +
            (prev.eligibleItems.length - stillValid.length),
          selectedIds: prev.selectedIds.filter((id) => validSet.has(id)),
          submitError: message,
        };
        bindSessionRef.current = nextSession;
        return nextSession;
      });
      return;
    }

    const targetId = matchedBindSession.itemId;
    const expectedRevision = matchedBindSession.expectedRevision;
    const sanitized = sanitizeWorkbenchMethodChange({
      op: "bindContext",
      id: targetId,
      expectedRevision,
      bindings: built.bindings,
    });
    if (!sanitized.ok) {
      setBindSession((prev) => {
        if (!prev) return prev;
        const nextSession: BindContextSession = {
          ...prev,
          submitError: formatBindContextError(sanitized.error, "unsafe_input"),
        };
        bindSessionRef.current = nextSession;
        return nextSession;
      });
      return;
    }

    const change = sanitized.value;
    const boundCount = built.bindings.length;
    const opSelectionEpoch = selectionEpochRef.current;

    void runOperation({
      operation: "bind_context",
      label: "正在保存本机资料绑定…",
      mutating: true,
      fallbackError: "pending_verification",
      formatError: (error) =>
        formatBindContextError(error, "pending_verification"),
      execute: () => port.update(scope, change),
      onSuccess: (next) => {
        if (
          selectionEpochRef.current !== opSelectionEpoch ||
          currentSelectionRef.current.itemId !== targetId ||
          currentSelectionRef.current.revision !== expectedRevision ||
          currentSelectionRef.current.editing
        ) {
          return;
        }
        const verified = parseWorkbenchMethodsSnapshot(next, scope, change);
        const updated = verified.ok
          ? verified.value.items.find((item) => item.id === targetId)
          : undefined;
        const latestRev = updated?.revisions[updated.revisions.length - 1];
        if (!verified.ok || !updated || !latestRev) {
          bindReadEpochRef.current += 1;
          bindSessionRef.current = null;
          setBindSession(null);
          setUnverified(true);
          setNotice({
            tone: "warning",
            text: formatMethodsError("invalid_result", "invalid_result"),
          });
          return;
        }
        selectionEpochRef.current += 1;
        bindReadEpochRef.current += 1;
        exportPreviewRef.current = null;
        bindSessionRef.current = null;
        currentSelectionRef.current = {
          itemId: updated.id,
          revision: updated.currentRevision,
          editing: false,
        };
        setSnapshot(verified.value);
        setSelectedId(updated.id);
        setSelectedRevisionNumber(updated.currentRevision);
        setBindSession(null);
        setVarValues({});
        setVarError("");
        setActivePreview(null);
        setExportPreview(null);
        setNotice({
          bindingResult: true,
          tone: latestRev.requiresRebind ? "warning" : "info",
          text: latestRev.requiresRebind
            ? `已保存为新版本 v${String(latestRev.revision)}。请核对这 ${String(boundCount)} 条资料是否仍可用，以及工具是否已获授权。目前只能试算。`
            : `已保存为新版本 v${String(latestRev.revision)}（已绑定 ${String(boundCount)} 条本机资料）。运行前仍需在工作台核对上下文，不会恢复原有工具权限。`,
        });
      },
      onError: (code, error) => {
        if (isUncertainOutcomeError(code)) {
          bindReadEpochRef.current += 1;
          bindSessionRef.current = null;
          setBindSession(null);
          return;
        }
        const message = formatBindContextError(error, "failed");
        setBindSession((prev) => {
          if (!prev) return prev;
          const nextSession: BindContextSession = {
            ...prev,
            submitError: message,
          };
          bindSessionRef.current = nextSession;
          return nextSession;
        });
      },
    });
  };

  const handleVarValueChange = (key: string, value: string) => {
    if (
      detailActionsBlocked ||
      inFlightRef.current !== null ||
      resultDraft.isPending()
    ) {
      return;
    }
    previewEpochRef.current += 1;
    setVarValues((prev) => ({ ...prev, [key]: value }));
    setVarError("");
    setActivePreview(null);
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
      previewEpochRef.current += 1;
      setActivePreview(null);
    }
  };

  const handleListKeyDown = (
    event: KeyboardEvent<HTMLButtonElement>,
    index: number,
  ) => {
    if (listSwitchBlocked || items.length <= 1) return;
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
            ref={newMethodButtonRef}
            className="fy-control-button-primary"
            disabled={topbarActionsBlocked}
            title={topbarLockReason || undefined}
            onClick={() => handleStartCreate("method")}
          >
            新建工作方法
          </Button>
          {resultDraft.eligibleRequestId && (
            <Button
              ref={resultDraftTriggerRef}
              disabled={topbarActionsBlocked}
              title={topbarLockReason || undefined}
              onClick={resultDraft.startDraftFromResult}
            >
              {RESULT_DRAFT_BUTTON_LABEL}
            </Button>
          )}
          <Button
            disabled={topbarActionsBlocked}
            title={topbarLockReason || undefined}
            onClick={() => handleStartCreate("instruction")}
          >
            新建个人指令
          </Button>
          <Button
            disabled={topbarActionsBlocked}
            title={topbarLockReason || undefined}
            onClick={handleImport}
          >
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

      {!unverified && notice?.draftResult ? (
        <div tabIndex={-1} ref={resultFeedback}>
          <InlineNotice tone={notice.tone}>{notice.text}</InlineNotice>
        </div>
      ) : unverified || notice?.bindingResult ? (
        <div
          tabIndex={-1}
          ref={(node) => {
            bindContextOriginRef.returnTarget = node;
          }}
        >
          <InlineNotice tone={unverified ? "warning" : notice?.tone}>
            {notice?.text ??
              "上次写入的结果不明确，已暂停后续写入以避免重复修改。请先重新核对本机内容。"}
          </InlineNotice>
        </div>
      ) : (
        notice && <InlineNotice tone={notice.tone}>{notice.text}</InlineNotice>
      )}

      {busyText && (
        <div className="fy-methods-loading-bar" role="status">
          <Spinner label={busyText} />
          <span>{busyText}</span>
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
            {items.length > 0 && listLockReason && (
              <p
                id={listLockHintId}
                className="fy-methods-muted fy-methods-lock-hint"
              >
                {listLockReason}
              </p>
            )}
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
                        disabled={listSwitchBlocked}
                        title={listLockReason || undefined}
                        aria-describedby={
                          listLockReason ? listLockHintId : undefined
                        }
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
                dirty={dirty}
                disabled={actionsBlocked}
                saving={isSaving}
                cancelDisabled={isBusy}
                unverified={unverified}
                latestRevision={editorLatestRevision}
                validationError={editorError}
                onChange={handleDraftChange}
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
                        {selectedRevision.content.kind === "method" &&
                          !selectedRevision.requiresRebind &&
                          selectedRevision.content.contextRefs.length > 0 && (
                            <Badge tone="neutral">
                              {`已绑定 ${String(selectedRevision.content.contextRefs.length)} 条本机资料`}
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
                      {memoryPort &&
                        selectedRevision.content.kind === "method" &&
                        selectedRevision.revision ===
                          selectedItem.currentRevision && (
                          <Button
                            className={
                              selectedRevision.requiresRebind
                                ? "fy-control-button-primary"
                                : undefined
                            }
                            key={selectedRevision.revision}
                            dialogOriginRef={bindContextOriginRef}
                            disabled={detailActionsBlocked}
                            title={topbarLockReason || undefined}
                            onClick={handleOpenBindContext}
                          >
                            绑定本机资料
                          </Button>
                        )}
                      <Button
                        disabled={detailActionsBlocked}
                        title={topbarLockReason || undefined}
                        onClick={handleStartEdit}
                      >
                        编辑为新版本
                      </Button>
                      <Button
                        dialogOriginRef={exportOriginRef}
                        disabled={detailActionsBlocked}
                        title={topbarLockReason || undefined}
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
                  formalPreviewRef={formalPreviewRef}
                  revision={selectedRevision}
                  values={varValues}
                  disabled={detailActionsBlocked}
                  formalDisabled={unverified}
                  validationError={varError}
                  activePreview={matchedActivePreview}
                  onValueChange={handleVarValueChange}
                  onPreview={handlePreview}
                  onUsePreview={handleUsePreview}
                />

                <MethodHistoryList
                  item={selectedItem}
                  selectedRevisionNumber={selectedRevision.revision}
                  disabled={detailActionsBlocked}
                  rollbackDisabled={Boolean(editorDraft)}
                  onSelectRevision={handleSelectRevision}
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
        exportPreview={matchedExportPreview}
        busy={isBusy}
        originRef={exportOriginRef}
        onCancel={handleCloseExportDialog}
        onConfirm={handleConfirmExport}
      />

      <BindContextDialog
        visible={isVisible}
        open={hasBindDialogOpen}
        methodTitle={matchedBindSession?.methodTitle ?? ""}
        nextRevision={(matchedBindSession?.expectedRevision ?? 0) + 1}
        loading={matchedBindSession?.loading ?? false}
        submitting={isBindingContext}
        loadError={matchedBindSession?.loadError ?? ""}
        submitError={matchedBindSession?.submitError ?? ""}
        eligibleItems={matchedBindSession?.eligibleItems ?? []}
        filteredOutCount={matchedBindSession?.filteredOutCount ?? 0}
        selectedIds={matchedBindSession?.selectedIds ?? []}
        originRef={bindContextOriginRef}
        onToggleItem={handleToggleBindContextItem}
        onReload={handleReloadBindContext}
        onCancel={handleCloseBindDialog}
        onConfirm={handleConfirmBindContext}
      />
    </section>
  );
}
