import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import {
  PERSONA_APPS,
  PERSONA_APP_LABELS,
  PERSONA_SCOPES,
  PERSONA_SCOPE_LABELS,
  computePersonaLineDiff,
  createPersonaDocId,
  extractPersonaErrorCode,
  formatPersonaSource,
  personaErrorMessage,
  type PersonaApp,
  type PersonaDoc,
  type PersonaDocUsage,
  type PersonaDocCategory,
  PERSONA_CONDITION_MAX_BYTES,
  type PersonaFileResult,
  type PersonaFileStatus,
  type PersonaId,
  type PersonaReport,
  type PersonaScope,
  type PersonaState,
} from "../../shared/features/persona";
import { isNativeOnlyError } from "../../shared/features/helpers";
import { useFeatures } from "../../shared/features/provider";
import type { ManagedPrompt, PromptAppId } from "../../shared/features/types";
import { Button } from "../../shared/ui/Button";
import { ConfirmDialog, Dialog } from "../../shared/ui/Dialog";
import type { DialogOriginRef } from "../../shared/ui/dialogOrigin";
import { FeatureTabs } from "../../shared/ui/FeatureTabs";
import {
  Badge,
  Checkbox,
  EmptyState,
  InlineNotice,
  Input,
  Spinner,
} from "../../shared/ui/primitives";

import {
  usePersonaWrite,
  writeBranches,
  recordedFrames,
} from "./persona-progress";
import { PersonaWriteTree } from "./PersonaWriteTree";

export type PersonaIntent = { scope: PersonaScope } & (
  | { kind: "manage" }
  | { kind: "new" }
  | { kind: "edit"; id: string }
  | { kind: "import"; candidate: PersonaPromptCandidate }
  | { kind: "assign"; ids: string[] }
  | { kind: "preview"; targets: PersonaApp[] }
);

export interface PersonaPromptCandidate {
  readonly app: PromptAppId;
  readonly appLabel: string;
  readonly prompt: ManagedPrompt;
}

export interface PersonaDialogProps {
  open: boolean;
  initial?: PersonaIntent;
  originRef: DialogOriginRef;
  promptCandidates: readonly PersonaPromptCandidate[];
  lastReceipts: Readonly<Partial<Record<PersonaScope, PersonaId>>>;
  onReceiptChange: (scope: PersonaScope, receipt: PersonaId | null) => void;
  onClose: () => void;
}

type DocEditorState = {
  usage?: PersonaDocUsage;
  condition?: string;
  category?: PersonaDocCategory;
} & (
  | {
      readonly mode: "new";
      readonly title: string;
      readonly body: string;
      readonly targets: PersonaApp[];
    }
  | {
      readonly mode: "edit";
      readonly doc: PersonaDoc;
      readonly title: string;
      readonly body: string;
      readonly targets: PersonaApp[];
    }
  | {
      readonly mode: "import";
      readonly candidate: PersonaPromptCandidate;
      readonly title: string;
      readonly body: string;
      readonly targets: PersonaApp[];
    }
);

type NoticeState = {
  readonly tone: "info" | "warning" | "error";
  readonly text: string;
} | null;

const PERSONA_SCOPE_TABS_ID = "persona-scope";
const SCOPE_OPTIONS = PERSONA_SCOPES.map((id) => ({
  id,
  label: PERSONA_SCOPE_LABELS[id],
}));

const FILE_STATUS_META: Readonly<
  Record<
    PersonaFileStatus,
    {
      readonly label: string;
      readonly tone: "neutral" | "accent" | "warning" | "ok" | "danger";
    }
  >
> = {
  ready: { label: "可写入", tone: "accent" },
  incomplete: { label: "缺少依赖", tone: "warning" },
  conflict: { label: "存在冲突", tone: "danger" },
  unchanged: { label: "无变更", tone: "neutral" },
  written: { label: "已写入", tone: "ok" },
  undone: { label: "已撤回", tone: "ok" },
  failed: { label: "执行失败", tone: "danger" },
  stopped: { label: "已停止", tone: "neutral" },
  restored: { label: "已恢复原状", tone: "neutral" },
  unverified: { label: "结果待核对", tone: "danger" },
};

function toggleAppSelection(
  current: readonly PersonaApp[],
  app: PersonaApp,
  checked: boolean,
): PersonaApp[] {
  return checked
    ? PERSONA_APPS.filter((item) => item === app || current.includes(item))
    : current.filter((item) => item !== app);
}

function summarizeReport(
  kind: "preview" | "apply" | "undo",
  report: PersonaReport,
): NoticeState {
  if (kind === "preview") {
    if (report.files.length === 0) {
      return { tone: "info", text: "未返回可预览的目标文件。" };
    }
    const readyCount = report.files.filter((f) => f.status === "ready").length;
    const conflictCount = report.files.filter(
      (f) => f.status === "conflict",
    ).length;
    const incompleteCount = report.files.filter(
      (f) => f.status === "incomplete",
    ).length;
    if (conflictCount > 0) {
      return {
        tone: "warning",
        text: `检测到 ${conflictCount} 项冲突，请查看下方差异对比并在处理后重新预览。`,
      };
    }
    if (incompleteCount > 0 && readyCount === 0) {
      return {
        tone: "warning",
        text: "所选目标缺少依赖，请按下方安装提示词配置环境后再复扫预览。",
      };
    }
    if (readyCount > 0 && report.token !== null) {
      return {
        tone: "info",
        text:
          incompleteCount > 0
            ? `有 ${readyCount} 项可写入，另有 ${incompleteCount} 项缺少依赖。核对下方差异后可确认写入。`
            : `有 ${readyCount} 项可写入，核对下方差异后请点击“确认写入”。`,
      };
    }
    return { tone: "info", text: "所选目标当前无需写入。" };
  }

  if (kind === "apply") {
    if (report.files.some((file) => file.status === "unverified"))
      return {
        tone: "warning",
        text: "部分文件的结果还无法确认。请检查文件内容，再重新预览。",
      };
    if (
      report.files.some(
        (file) => file.status === "stopped" || file.status === "restored",
      )
    )
      return {
        tone: "info",
        text: report.files.some((file) => file.status === "restored")
          ? "已停止，已恢复本次写入的内容。"
          : "已停止，没有继续写入。",
      };
    const writtenCount = report.files.filter(
      (f) => f.status === "written",
    ).length;
    const failedOrBlocked = report.files.some(
      (f) =>
        f.status === "failed" ||
        f.status === "conflict" ||
        f.status === "incomplete",
    );
    if (writtenCount > 0 && !failedOrBlocked) {
      return {
        tone: "info",
        text: `已写入 ${writtenCount} 项目标文件。请在对应软件中新开会话检查效果。`,
      };
    }
    if (writtenCount > 0) {
      return {
        tone: "warning",
        text: `已写入 ${writtenCount} 项目标文件，其余项未完成，请查看下方状态。`,
      };
    }
    if (
      report.files.length > 0 &&
      report.files.every((f) => f.status === "unchanged")
    ) {
      return { tone: "info", text: "目标文件内容已经一致，无需重复写入。" };
    }
    return {
      tone: "warning",
      text: "未写入目标文件，请查看下方状态与差异。",
    };
  }

  const undoneCount = report.files.filter((f) => f.status === "undone").length;
  const blocked = report.files.some(
    (f) => f.status === "failed" || f.status === "conflict",
  );
  if (blocked) {
    return {
      tone: "warning",
      text: "部分目标未能撤回，请查看下方差异与状态。",
    };
  }
  if (undoneCount > 0) {
    return {
      tone: "info",
      text: `已撤回 ${undoneCount} 项目标文件写入。`,
    };
  }
  return { tone: "info", text: "目标文件无需撤回。" };
}

function editDocument(doc: PersonaDoc): DocEditorState {
  return {
    mode: "edit",
    doc,
    title: doc.title,
    body: doc.body,
    targets: [...doc.targets],
    usage: doc.usage,
    category: doc.category,
    condition: doc.condition,
  };
}

export function PersonaDialog({
  open,
  initial,
  originRef,
  promptCandidates,
  lastReceipts,
  onReceiptChange,
  onClose,
}: PersonaDialogProps) {
  const { ports } = useFeatures();
  const [scope, setScope] = useState<PersonaScope>(
    initial?.scope ?? "personal",
  );
  const seed = useRef(initial);
  const write = usePersonaWrite(ports.persona);
  const [assignIds, setAssignIds] = useState<string[]>(
    initial?.kind === "assign" ? initial.ids : [],
  );
  const [assignApps, setAssignApps] = useState<PersonaApp[]>([]);
  const [focusedWrite, setFocusedWrite] = useState(initial?.kind === "preview");

  const [state, setState] = useState<PersonaState | null>(null);
  const [loading, setLoading] = useState(true);
  const [nativeUnavailable, setNativeUnavailable] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);

  const [editor, setEditor] = useState<DocEditorState | null>(null);
  const [showImportPicker, setShowImportPicker] = useState(false);
  const [importFilter, setImportFilter] = useState("");
  const [deleteTarget, setDeleteTarget] = useState<PersonaDoc | null>(null);
  const [confirmUndoOpen, setConfirmUndoOpen] = useState(false);

  const [selectedPreviewTargets, setSelectedPreviewTargets] = useState<
    PersonaApp[]
  >(initial?.kind === "preview" ? initial.targets : []);
  const [report, setReport] = useState<PersonaReport | null>(null);
  const [reportKind, setReportKind] = useState<
    "preview" | "apply" | "undo" | null
  >(null);
  const [notice, setNotice] = useState<NoticeState>(null);
  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const actionLockRef = useRef(false);
  const loadSeqRef = useRef(0);
  const mountedRef = useRef(true);
  const deleteOriginRef = useRef<HTMLElement | null>(null);
  const undoOriginRef = useRef<HTMLElement | null>(null);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const fetchScope = useCallback(
    async (targetScope: PersonaScope, seq: number) => {
      try {
        const next = await ports.persona.read({ scope: targetScope });
        if (!mountedRef.current || loadSeqRef.current !== seq) return;
        setState(next);
        const intent = seed.current;
        seed.current = undefined;
        if (intent && intent.scope === targetScope) {
          if (intent.kind === "new")
            setEditor({ mode: "new", title: "", body: "", targets: [] });
          if (intent.kind === "edit") {
            const doc = next.documents.find((d) => d.id === intent.id);
            if (doc) setEditor(editDocument(doc));
            else
              setNotice({
                tone: "warning",
                text: "这条内容已变化，请刷新列表。",
              });
          }
          if (intent.kind === "import") {
            const { candidate } = intent;
            setEditor({
              mode: "import",
              candidate,
              title: candidate.prompt.name.replace(/[\r\n]+/g, " ").trim(),
              body: candidate.prompt.content,
              targets: [],
            });
          }
        }
        if (next.lastReceipt !== undefined) {
          onReceiptChange(targetScope, next.lastReceipt);
        }
        setLoadError(null);
        setNativeUnavailable(false);
      } catch (error) {
        if (!mountedRef.current || loadSeqRef.current !== seq) return;
        setState(null);
        if (
          extractPersonaErrorCode(error) === "native_only" ||
          isNativeOnlyError(error)
        ) {
          setNativeUnavailable(true);
        } else {
          setLoadError(personaErrorMessage(error));
        }
      } finally {
        if (mountedRef.current && loadSeqRef.current === seq) {
          setLoading(false);
        }
      }
    },
    [ports.persona, onReceiptChange],
  );

  const reloadScope = useCallback(
    (targetScope: PersonaScope) => {
      const seq = ++loadSeqRef.current;
      setLoading(true);
      setLoadError(null);
      setNativeUnavailable(false);
      void fetchScope(targetScope, seq);
    },
    [fetchScope],
  );

  useEffect(() => {
    if (!open) return;
    const seq = ++loadSeqRef.current;
    void fetchScope(scope, seq);
  }, [open, scope, fetchScope]);

  const filteredCandidates = useMemo(() => {
    const normalized = importFilter.trim().toLocaleLowerCase();
    if (!normalized) return promptCandidates;
    return promptCandidates.filter((item) =>
      [item.appLabel, item.prompt.name, item.prompt.description ?? ""]
        .join(" ")
        .toLocaleLowerCase()
        .includes(normalized),
    );
  }, [promptCandidates, importFilter]);

  const docTitleById = useMemo(() => {
    const map = new Map<string, string>();
    for (const doc of state?.documents ?? []) {
      map.set(doc.id, doc.title);
    }
    return map;
  }, [state]);

  const activeReceipt = lastReceipts[scope] ?? null;

  const canApply =
    !busy &&
    state !== null &&
    reportKind === "preview" &&
    report !== null &&
    report.token !== null &&
    report.revision === state.revision &&
    report.files.some((file) => file.status === "ready");

  const handleScopeChange = (nextScope: PersonaScope) => {
    if (busy || nextScope === scope) return;
    seed.current = undefined;
    write.clear();
    setAssignIds([]);
    setFocusedWrite(false);
    setEditor(null);
    setShowImportPicker(false);
    setImportFilter("");
    setDeleteTarget(null);
    setConfirmUndoOpen(false);
    setReport(null);
    setReportKind(null);
    setNotice(null);
    setState(null);
    setLoading(true);
    setLoadError(null);
    setNativeUnavailable(false);
    setScope(nextScope);
  };

  const runLocked = async (task: () => Promise<void>) => {
    if (actionLockRef.current) return;
    actionLockRef.current = true;
    setBusy(true);
    try {
      await task();
    } finally {
      if (mountedRef.current) {
        setBusy(false);
      }
      actionLockRef.current = false;
    }
  };

  const saveDocumentsAndReload = async (
    nextDocuments: PersonaDoc[],
    successText: string,
    onSuccess: () => void,
  ) => {
    if (!state) return;
    const currentScope = scope;
    const currentRevision = state.revision;
    try {
      await ports.persona.save({
        scope: currentScope,
        revision: currentRevision,
        documents: nextDocuments,
      });
    } catch (error) {
      if (!mountedRef.current) return;
      if (extractPersonaErrorCode(error) === "stale") {
        setReport(null);
        setReportKind(null);
      }
      setNotice({ tone: "error", text: personaErrorMessage(error) });
      return;
    }

    if (!mountedRef.current) return;
    setReport(null);
    setReportKind(null);
    onSuccess();

    try {
      const fresh = await ports.persona.read({ scope: currentScope });
      if (!mountedRef.current) return;
      setState(fresh);
      setNotice({ tone: "info", text: successText });
    } catch {
      if (!mountedRef.current) return;
      setNotice({
        tone: "warning",
        text: "保存可能已完成，但刷新列表失败，请点击“重新加载”后再继续。",
      });
    }
  };

  const handleEditorSubmit = async () => {
    if (!editor || !state) return;
    const trimmedTitle = editor.title.trim();
    const trimmedBody = editor.body.trim();
    if (!trimmedTitle) {
      setNotice({ tone: "error", text: "请填写文档标题后再保存。" });
      return;
    }
    if (!trimmedBody) {
      setNotice({ tone: "error", text: "请填写文档正文后再保存。" });
      return;
    }

    const condition =
      editor.usage === "conditional" ? editor.condition?.trim() : undefined;
    if (
      editor.usage === "conditional" &&
      (!condition ||
        new TextEncoder().encode(condition).length >
          PERSONA_CONDITION_MAX_BYTES)
    ) {
      setNotice({ tone: "error", text: "请用一句简短的话说明什么时候使用。" });
      return;
    }
    const policy = {
      ...(editor.usage ? { usage: editor.usage } : {}),
      ...(editor.category ? { category: editor.category } : {}),
      ...(condition ? { condition } : {}),
    };
    let nextDocs: PersonaDoc[];
    let successText: string;

    if (editor.mode === "new") {
      const created: PersonaDoc = {
        id: createPersonaDocId(),
        title: trimmedTitle,
        body: trimmedBody,
        source: "manual",
        version: 0,
        targets: [...editor.targets],
        ...policy,
      };
      nextDocs = [...state.documents, created];
      successText = "文档已保存。点击“预览变更”可检查并写入目标软件。";
    } else if (editor.mode === "edit") {
      nextDocs = state.documents.map((doc) =>
        doc.id === editor.doc.id
          ? {
              ...doc,
              condition: undefined,
              title: trimmedTitle,
              body: trimmedBody,
              targets: [...editor.targets],
              ...policy,
            }
          : doc,
      );
      successText = "文档修改已保存。点击“预览变更”可检查并写入目标软件。";
    } else {
      const sourceRef = `prompt:${editor.candidate.prompt.id.trim()}`;
      const imported: PersonaDoc = {
        id: createPersonaDocId(),
        title: trimmedTitle,
        body: trimmedBody,
        source: sourceRef,
        version: 0,
        targets: [...editor.targets],
        ...policy,
      };
      nextDocs = [...state.documents, imported];
      successText =
        "候选提示词已确认导入。点击“预览变更”可检查并写入目标软件。";
    }

    if (editor.usage === "manual")
      successText =
        "已保存为主动选择。需要时可复制正文。已写入的旧内容需另行预览并收回。";
    await runLocked(() =>
      saveDocumentsAndReload(nextDocs, successText, () => {
        const targets = PERSONA_APPS.filter(
          (app) =>
            editor.targets.includes(app) ||
            (editor.mode === "edit" && editor.doc.targets.includes(app)),
        );
        if (targets.length > 0) {
          setSelectedPreviewTargets([...targets]);
          if (initial) setFocusedWrite(true);
        }
        setEditor(null);
      }),
    );
  };

  const handleAssign = async () => {
    if (!state || !assignIds.length || !assignApps.length) return;
    const selected = state.documents.filter((doc) =>
      assignIds.includes(doc.id),
    );
    if (
      selected.length !== assignIds.length ||
      selected.some((doc) => doc.usage === "manual")
    ) {
      setNotice({
        tone: "error",
        text: "所选内容已变化，请返回列表重新选择。",
      });
      return;
    }
    const next = state.documents.map((doc) =>
      assignIds.includes(doc.id)
        ? {
            ...doc,
            targets: PERSONA_APPS.filter(
              (app) => doc.targets.includes(app) || assignApps.includes(app),
            ),
          }
        : doc,
    );
    await runLocked(() =>
      saveDocumentsAndReload(
        next,
        "已保留分配选择。请预览目标文件中的全部改动，再确认写入。",
        () => {
          setSelectedPreviewTargets(assignApps);
          setAssignIds([]);
          setFocusedWrite(true);
        },
      ),
    );
  };

  const handleConfirmDelete = async () => {
    const target = deleteTarget;
    if (!target || !state) return;
    const nextDocs = state.documents.filter((doc) => doc.id !== target.id);
    await runLocked(() =>
      saveDocumentsAndReload(
        nextDocs,
        "文档已删除。如需同步目标软件，请重新预览并写入。",
        () => {
          setDeleteTarget(null);
          if (editor?.mode === "edit" && editor.doc.id === target.id) {
            setEditor(null);
          }
        },
      ),
    );
  };

  const handlePreview = async (rescan = false) => {
    if (!state || selectedPreviewTargets.length === 0) return;
    const currentScope = scope;
    write.clear();
    setFocusedWrite(true);
    const targets = [...selectedPreviewTargets];

    await runLocked(async () => {
      setNotice(null);
      let revision = state.revision;
      if (rescan) {
        setReport(null);
        setReportKind(null);
        try {
          const fresh = await ports.persona.read({ scope: currentScope });
          if (!mountedRef.current) return;
          setState(fresh);
          revision = fresh.revision;
        } catch (error) {
          if (!mountedRef.current) return;
          setNotice({ tone: "error", text: personaErrorMessage(error) });
          return;
        }
      }

      try {
        const previewReport = await ports.persona.preview({
          scope: currentScope,
          revision,
          targets,
        });
        if (!mountedRef.current) return;
        setReport(previewReport);
        setReportKind("preview");
        setNotice(summarizeReport("preview", previewReport));
      } catch (error) {
        if (!mountedRef.current) return;
        setReport(null);
        setReportKind(null);
        const code = extractPersonaErrorCode(error);
        setNotice({
          tone: code === "cancelled" ? "info" : "error",
          text: personaErrorMessage(error),
        });
      }
    });
  };

  const handleApply = async () => {
    if (!canApply || !report?.token) return;
    const currentScope = scope;
    await runLocked(async () => {
      setNotice(null);
      try {
        const applied = await write.apply(report);
        if (!mountedRef.current) return;
        setReport(applied);
        setReportKind("apply");
        if (applied.receipt !== null) {
          onReceiptChange(currentScope, applied.receipt);
        }
        setNotice(summarizeReport("apply", applied));
      } catch (error) {
        if (!mountedRef.current) return;
        setReport(null);
        setReportKind(null);
        setNotice({ tone: "error", text: personaErrorMessage(error) });
      }
    });
  };

  const handleConfirmUndo = async () => {
    if (!activeReceipt) return;
    const currentScope = scope;
    write.clear();
    const receipt = activeReceipt;
    await runLocked(async () => {
      setNotice(null);
      try {
        const undone = await ports.persona.undo({
          scope: currentScope,
          receipt,
        });
        if (!mountedRef.current) return;
        setConfirmUndoOpen(false);
        setReport(undone);
        setReportKind("undo");
        const hasBlocking = undone.files.some(
          (file) => file.status === "failed" || file.status === "conflict",
        );
        if (!hasBlocking) {
          onReceiptChange(currentScope, null);
        }
        setNotice(summarizeReport("undo", undone));
      } catch (error) {
        if (!mountedRef.current) return;
        setConfirmUndoOpen(false);
        setNotice({ tone: "error", text: personaErrorMessage(error) });
      }
    });
  };

  const handleCopyInstallPrompt = async (key: string, text: string) => {
    try {
      await navigator.clipboard.writeText(text);
      if (mountedRef.current) setCopiedKey(key);
    } catch {
      if (mountedRef.current) {
        setNotice({
          tone: "warning",
          text: "无法自动复制，请手动全选下方安装提示词后复制。",
        });
      }
    }
  };

  const togglePreviewTarget = (app: PersonaApp, checked: boolean) => {
    write.clear();
    setSelectedPreviewTargets((current) =>
      toggleAppSelection(current, app, checked),
    );
    setReport(null);
    setReportKind(null);
    setNotice(null);
  };

  const branches = write.run
    ? writeBranches(write.run, docTitleById, write.time)
    : [];
  const intentTargets = Array.from(
    new Set(
      write.run?.preview.files.flatMap((f) =>
        f.targets.map((app) => PERSONA_APP_LABELS[app]),
      ) ?? [],
    ),
  );
  const hasIncompleteFiles =
    report?.files.some((file) => file.status === "incomplete") ?? false;

  return (
    <>
      <Dialog
        open={open}
        originRef={originRef}
        size={write.run ? "comfortable" : "wide"}
        dismissible={!busy}
        onOpenChange={(next) => {
          if (!next && !busy) onClose();
        }}
        title="数字人格"
        description={
          write.run
            ? "写入文件后，可在对应软件的新会话中检查实际效果。"
            : "保存只更新芙柚中的内容。先预览差异，再决定是否写入软件。"
        }
        actions={
          <div className="fy-prompts-dialog-footer">
            <div className="fy-prompts-dialog-footer-buttons">
              {activeReceipt !== null && !nativeUnavailable && (
                <Button
                  disabled={busy}
                  dialogOriginRef={undoOriginRef}
                  onClick={() => setConfirmUndoOpen(true)}
                  type="button"
                >
                  撤回上次写入
                </Button>
              )}
              {(focusedWrite || write.run) && (
                <Button
                  disabled={busy}
                  onClick={() => {
                    write.clear();
                    setFocusedWrite(false);
                    setReport(null);
                    setReportKind(null);
                    setNotice(null);
                  }}
                >
                  返回文档
                </Button>
              )}
              <Button disabled={busy} onClick={onClose} type="button">
                关闭
              </Button>
            </div>
          </div>
        }
      >
        <div className="fy-persona-dialog-body">
          {!write.run && (
            <div className="fy-persona-topbar">
              <FeatureTabs<PersonaScope>
                id={PERSONA_SCOPE_TABS_ID}
                label="人格作用范围"
                value={scope}
                options={SCOPE_OPTIONS}
                onChange={handleScopeChange}
              />
              {!nativeUnavailable && (
                <div className="fy-persona-topbar-actions">
                  <Button
                    disabled={busy || loading}
                    onClick={() => {
                      setReport(null);
                      setReportKind(null);
                      setNotice(null);
                      reloadScope(scope);
                    }}
                    type="button"
                  >
                    重新加载
                  </Button>
                </div>
              )}
            </div>
          )}
          {write.run && (
            <>
              <PersonaWriteTree
                branches={branches}
                totalElapsedMs={write.run.duration ?? write.time}
                replayFrames={() =>
                  write.run ? recordedFrames(write.run, docTitleById) : []
                }
                intent={`把 ${branches.length} 项配置更新到 ${intentTargets.join("、")}`}
                phase={write.run.phase}
                onStop={() => void write.stop()}
                onRetry={() => void handlePreview(true)}
              />
              {write.stopError && busy && (
                <InlineNotice tone="warning">
                  停止请求未送达，可再次点击停止。
                </InlineNotice>
              )}
            </>
          )}
          {notice && (
            <InlineNotice tone={notice.tone}>{notice.text}</InlineNotice>
          )}

          {nativeUnavailable ? (
            <EmptyState
              title="请使用 FyAgent 桌面应用"
              description="此功能仅在 FyAgent 桌面应用中可用。"
            />
          ) : loading && state === null ? (
            <EmptyState
              title={`正在加载${PERSONA_SCOPE_LABELS[scope]}数字人格`}
            >
              <Spinner label="正在加载数字人格" />
            </EmptyState>
          ) : loadError && state === null ? (
            <EmptyState
              title="无法加载数字人格"
              description={loadError}
              actions={
                <Button onClick={() => reloadScope(scope)} type="button">
                  重试
                </Button>
              }
            />
          ) : state !== null ? (
            <>
              {assignIds.length > 0 && (
                <section className="fy-persona-section" aria-label="分配内容">
                  <h3>把这 {assignIds.length} 条内容分配给哪些软件？</h3>
                  <ul className="fy-persona-assign-list">
                    {assignIds.map((id) => (
                      <li key={id}>{docTitleById.get(id) ?? "内容已变化"}</li>
                    ))}
                  </ul>
                  <div className="fy-persona-target-row">
                    {PERSONA_APPS.map((app) => (
                      <label
                        key={app}
                        className="fy-prompts-target-chip"
                        data-selected={assignApps.includes(app) || undefined}
                      >
                        <Checkbox
                          checked={assignApps.includes(app)}
                          disabled={busy}
                          label={PERSONA_APP_LABELS[app]}
                          onCheckedChange={(checked) =>
                            setAssignApps((prev) =>
                              toggleAppSelection(prev, app, checked),
                            )
                          }
                        />
                        {PERSONA_APP_LABELS[app]}
                      </label>
                    ))}
                  </div>
                  <p className="fy-prompts-dialog-hint">
                    保留已选的其他软件。这里只保存分配选择，不会立即写入文件。
                  </p>
                  <div className="fy-persona-editor-actions">
                    <Button disabled={busy} onClick={() => setAssignIds([])}>
                      取消
                    </Button>
                    <Button
                      className="fy-control-button-primary"
                      disabled={busy || !assignApps.length}
                      onClick={() => void handleAssign()}
                    >
                      保存分配选择
                    </Button>
                  </div>
                </section>
              )}
              {!assignIds.length && !focusedWrite && !write.run && (
                <section
                  className="fy-persona-section"
                  aria-label="数字人格文档"
                >
                  <div className="fy-persona-section-head">
                    <h3>
                      {PERSONA_SCOPE_LABELS[scope]}文档 ·{" "}
                      {state.documents.length}
                    </h3>
                    <div className="fy-persona-section-actions">
                      <Button
                        disabled={busy}
                        onClick={() => {
                          setEditor(null);
                          setShowImportPicker((current) => !current);
                        }}
                        type="button"
                      >
                        从提示词导入
                      </Button>
                      <Button
                        className="fy-control-button-primary"
                        disabled={busy}
                        onClick={() => {
                          setShowImportPicker(false);
                          setNotice(null);
                          setEditor({
                            mode: "new",
                            title: "",
                            body: "",
                            targets: [],
                          });
                        }}
                        type="button"
                      >
                        新增文档
                      </Button>
                    </div>
                  </div>

                  {showImportPicker && (
                    <div
                      className="fy-persona-subpanel"
                      aria-label="已有提示词候选"
                    >
                      <div className="fy-persona-subpanel-head">
                        <span>选择已有提示词作为候选，确认后才会保存</span>
                        <Input
                          aria-label="筛选已有提示词"
                          placeholder="按名称或应用筛选…"
                          value={importFilter}
                          disabled={busy}
                          onChange={(event) =>
                            setImportFilter(event.target.value)
                          }
                        />
                      </div>
                      {filteredCandidates.length === 0 ? (
                        <p className="fy-prompts-dialog-hint">
                          当前没有可导入的已有提示词。
                        </p>
                      ) : (
                        <ul className="fy-persona-candidate-list">
                          {filteredCandidates.map((candidate) => (
                            <li
                              key={`${candidate.app}:${candidate.prompt.id}`}
                              className="fy-persona-candidate-row"
                            >
                              <div className="fy-persona-candidate-info">
                                <div className="fy-persona-row-title">
                                  <strong>{candidate.prompt.name}</strong>
                                  <Badge tone="neutral">
                                    {candidate.appLabel}
                                  </Badge>
                                </div>
                                <p className="fy-persona-doc-excerpt">
                                  {candidate.prompt.content}
                                </p>
                              </div>
                              <Button
                                disabled={busy}
                                onClick={() => {
                                  setShowImportPicker(false);
                                  setNotice(null);
                                  setEditor({
                                    mode: "import",
                                    candidate,
                                    title: candidate.prompt.name
                                      .replace(/\r\n?|\n/g, " ")
                                      .trim(),
                                    body: candidate.prompt.content,
                                    targets: [],
                                  });
                                }}
                                type="button"
                              >
                                选为候选
                              </Button>
                            </li>
                          ))}
                        </ul>
                      )}
                    </div>
                  )}

                  {editor && (
                    <div
                      className="fy-persona-subpanel"
                      aria-label="文档编辑区"
                    >
                      <div className="fy-persona-subpanel-head">
                        <strong>
                          {editor.mode === "new"
                            ? "新增数字人格文档"
                            : editor.mode === "edit"
                              ? `编辑文档：${editor.doc.title}`
                              : `确认导入候选：${editor.candidate.appLabel} · ${editor.candidate.prompt.name}`}
                        </strong>
                      </div>
                      <label className="fy-control-field">
                        标题
                        <Input
                          aria-label="文档标题"
                          placeholder="例如：代码审查风格"
                          value={editor.title}
                          disabled={busy}
                          onChange={(event) =>
                            setEditor((current) =>
                              current
                                ? { ...current, title: event.target.value }
                                : null,
                            )
                          }
                        />
                      </label>
                      <label className="fy-control-field">
                        正文
                        <textarea
                          className="fy-control-textarea fy-persona-doc-textarea"
                          aria-label="文档正文"
                          placeholder="输入此人格文档的正文内容…"
                          value={editor.body}
                          disabled={busy}
                          spellCheck={false}
                          onChange={(event) =>
                            setEditor((current) =>
                              current
                                ? { ...current, body: event.target.value }
                                : null,
                            )
                          }
                        />
                      </label>
                      <div className="fy-persona-policy">
                        <label>
                          分类
                          <select
                            value={
                              editor.category ??
                              (scope === "project" ? "rule" : "instruction")
                            }
                            disabled={busy}
                            onChange={(e) => {
                              const category = e.target
                                .value as PersonaDocCategory;
                              setEditor({ ...editor, category });
                            }}
                          >
                            <option value="instruction">指令</option>
                            <option value="role">角色设定</option>
                            <option value="method">工作方式</option>
                            <option value="memory">长期记忆</option>
                            {scope === "project" && (
                              <option value="rule">项目规则</option>
                            )}
                          </select>
                        </label>
                        <label>
                          使用方式
                          <select
                            value={editor.usage ?? "always"}
                            disabled={busy}
                            onChange={(e) => {
                              const usage = e.target.value as PersonaDocUsage;
                              setEditor({
                                ...editor,
                                usage,
                                targets:
                                  usage === "manual" ? [] : editor.targets,
                              });
                            }}
                          >
                            <option value="always">始终使用</option>
                            <option value="conditional">按需使用</option>
                            <option value="manual">主动选择</option>
                          </select>
                        </label>
                      </div>
                      {editor.usage === "conditional" && (
                        <label className="fy-control-field">
                          什么时候用
                          <Input
                            value={editor.condition ?? ""}
                            disabled={busy}
                            placeholder="例如，整理调研报告时"
                            onChange={(event) =>
                              setEditor({
                                ...editor,
                                condition: event.target.value,
                              })
                            }
                          />
                          <span className="fy-prompts-dialog-hint">
                            使用条件会和正文一起写入，由接收软件判断当前任务是否符合。
                          </span>
                        </label>
                      )}
                      {editor.usage === "manual" ? (
                        <p className="fy-prompts-dialog-hint">
                          留在芙柚里，需要时复制给助手。不会写入常驻配置。
                        </p>
                      ) : (
                        <div
                          className="fy-persona-target-row"
                          role="group"
                          aria-label="文档适用目标"
                        >
                          <span className="fy-prompts-dialog-targets-label">
                            适用目标：
                          </span>
                          {PERSONA_APPS.map((targetApp) => {
                            const checked = editor.targets.includes(targetApp);
                            return (
                              <label
                                key={targetApp}
                                className="fy-prompts-target-chip"
                                data-selected={checked ? "true" : undefined}
                              >
                                <Checkbox
                                  checked={checked}
                                  disabled={busy}
                                  label={`适用 ${PERSONA_APP_LABELS[targetApp]}`}
                                  onCheckedChange={(nextChecked) =>
                                    setEditor((current) =>
                                      current
                                        ? {
                                            ...current,
                                            targets: toggleAppSelection(
                                              current.targets,
                                              targetApp,
                                              nextChecked,
                                            ),
                                          }
                                        : null,
                                    )
                                  }
                                />
                                <span>{PERSONA_APP_LABELS[targetApp]}</span>
                              </label>
                            );
                          })}
                        </div>
                      )}
                      <div className="fy-persona-editor-actions">
                        <Button
                          disabled={busy}
                          onClick={() => setEditor(null)}
                          type="button"
                        >
                          取消
                        </Button>
                        <Button
                          className="fy-control-button-primary"
                          disabled={
                            busy || !editor.title.trim() || !editor.body.trim()
                          }
                          onClick={() => void handleEditorSubmit()}
                          type="button"
                        >
                          {busy
                            ? "保存中…"
                            : editor.mode === "import"
                              ? "确认导入"
                              : "保存文档"}
                        </Button>
                      </div>
                    </div>
                  )}

                  {state.documents.length === 0 ? (
                    <p className="fy-prompts-dialog-hint">
                      当前{PERSONA_SCOPE_LABELS[scope]}
                      范围还没有数字人格文档。可新增独立文档，或从已有提示词导入候选后确认。
                    </p>
                  ) : (
                    <ul className="fy-persona-doc-list">
                      {state.documents.map((doc) => (
                        <li key={doc.id} className="fy-persona-doc-card">
                          <div className="fy-persona-doc-main">
                            <div className="fy-persona-row-title">
                              <strong>{doc.title}</strong>
                              <Badge tone="neutral">
                                {formatPersonaSource(doc.source)}
                              </Badge>
                              {doc.targets.length > 0 ? (
                                doc.targets.map((targetApp) => (
                                  <Badge key={targetApp} tone="accent">
                                    {PERSONA_APP_LABELS[targetApp]}
                                  </Badge>
                                ))
                              ) : (
                                <Badge tone="neutral">未选目标</Badge>
                              )}
                            </div>
                            <p className="fy-persona-doc-excerpt">{doc.body}</p>
                          </div>
                          <div className="fy-persona-doc-actions">
                            <Button
                              disabled={busy}
                              onClick={() => {
                                setShowImportPicker(false);
                                setNotice(null);
                                setEditor(editDocument(doc));
                              }}
                              type="button"
                            >
                              编辑
                            </Button>
                            <Button
                              className="fy-control-button-danger"
                              disabled={busy}
                              dialogOriginRef={deleteOriginRef}
                              onClick={() => setDeleteTarget(doc)}
                              type="button"
                            >
                              删除
                            </Button>
                          </div>
                        </li>
                      ))}
                    </ul>
                  )}
                </section>
              )}

              {!assignIds.length &&
                !editor &&
                (!write.run || write.run.phase === "finished") && (
                  <section
                    className="fy-persona-section"
                    aria-label="目标预览与写入"
                  >
                    {!write.run && (
                      <>
                        {" "}
                        <div className="fy-persona-section-head">
                          <h3>预览与写入目标</h3>
                        </div>
                        <div className="fy-persona-preview-controls">
                          <div
                            className="fy-persona-target-row"
                            role="group"
                            aria-label="选择目标软件"
                          >
                            {PERSONA_APPS.map((targetApp) => {
                              const checked =
                                selectedPreviewTargets.includes(targetApp);
                              return (
                                <label
                                  key={targetApp}
                                  className="fy-prompts-target-chip"
                                  data-selected={checked ? "true" : undefined}
                                >
                                  <Checkbox
                                    checked={checked}
                                    disabled={busy}
                                    label={PERSONA_APP_LABELS[targetApp]}
                                    onCheckedChange={(nextChecked) =>
                                      togglePreviewTarget(
                                        targetApp,
                                        nextChecked,
                                      )
                                    }
                                  />
                                  <span>{PERSONA_APP_LABELS[targetApp]}</span>
                                </label>
                              );
                            })}
                          </div>
                          <div className="fy-persona-preview-actions">
                            <Button
                              disabled={
                                busy || selectedPreviewTargets.length === 0
                              }
                              onClick={() => void handlePreview(false)}
                              type="button"
                            >
                              {busy
                                ? "处理中…"
                                : scope === "project"
                                  ? "选择项目目录并预览"
                                  : "预览变更"}
                            </Button>
                            {hasIncompleteFiles && (
                              <Button
                                disabled={
                                  busy || selectedPreviewTargets.length === 0
                                }
                                onClick={() => void handlePreview(true)}
                                type="button"
                              >
                                复扫并重新预览
                              </Button>
                            )}
                            {canApply && (
                              <Button
                                className="fy-control-button-primary"
                                disabled={busy}
                                onClick={() => void handleApply()}
                                type="button"
                              >
                                {busy ? "写入中…" : "确认写入"}
                              </Button>
                            )}
                          </div>
                        </div>
                      </>
                    )}
                    {report && report.files.length > 0 && (
                      <div
                        className="fy-persona-report-list"
                        aria-label="目标文件预览结果"
                      >
                        {report.files.map((file, index) => (
                          <PersonaFileCard
                            key={`${file.instance}:${file.path}:${index}`}
                            file={file}
                            docTitleById={docTitleById}
                            busy={busy}
                            copied={
                              copiedKey ===
                              `${file.instance}:${file.path}:${index}`
                            }
                            onCopyInstallPrompt={(promptText) =>
                              void handleCopyInstallPrompt(
                                `${file.instance}:${file.path}:${index}`,
                                promptText,
                              )
                            }
                            onRescan={() => void handlePreview(true)}
                          />
                        ))}
                      </div>
                    )}
                  </section>
                )}
            </>
          ) : null}
        </div>
      </Dialog>

      <ConfirmDialog
        originRef={deleteOriginRef}
        open={deleteTarget !== null}
        title={`删除 ${deleteTarget?.title ?? "文档"}`}
        description="将从当前范围的数字人格列表中移除此文档；不会直接改动已写入的外部文件。"
        pending={busy}
        onCancel={() => setDeleteTarget(null)}
        onConfirm={() => void handleConfirmDelete()}
      />

      <ConfirmDialog
        originRef={undoOriginRef}
        open={confirmUndoOpen}
        title="撤回上次写入"
        description={`将尝试恢复${PERSONA_SCOPE_LABELS[scope]}范围最近一次写入的目标文件。`}
        pending={busy}
        confirmLabel="确认撤回"
        onCancel={() => setConfirmUndoOpen(false)}
        onConfirm={() => void handleConfirmUndo()}
      />
    </>
  );
}

function PersonaFileCard({
  file,
  docTitleById,
  busy,
  copied,
  onCopyInstallPrompt,
  onRescan,
}: {
  file: PersonaFileResult;
  docTitleById: ReadonlyMap<string, string>;
  busy: boolean;
  copied: boolean;
  onCopyInstallPrompt: (text: string) => void;
  onRescan: () => void;
}) {
  const statusMeta = FILE_STATUS_META[file.status];
  const diffLines = useMemo(
    () => computePersonaLineDiff(file.before, file.after),
    [file.before, file.after],
  );
  const hasChanges = diffLines.some((line) => line.kind !== "context");
  const matchedTitles = file.documentIds
    .map((id) => docTitleById.get(id))
    .filter((title): title is string => Boolean(title));
  const defaultOpenDiff =
    file.status === "ready" ||
    file.status === "conflict" ||
    file.status === "unverified" ||
    file.status === "undone";

  return (
    <article className="fy-persona-file-card" data-status={file.status}>
      <header className="fy-persona-file-head">
        <div className="fy-persona-row-title">
          {file.targets.map((targetApp) => (
            <Badge key={targetApp} tone="neutral">
              {PERSONA_APP_LABELS[targetApp]}
            </Badge>
          ))}
          <Badge tone={statusMeta.tone}>{statusMeta.label}</Badge>
        </div>
        {file.path && <code className="fy-persona-file-path">{file.path}</code>}
        {matchedTitles.length > 0 && (
          <p className="fy-prompts-dialog-hint">
            包含文档：{matchedTitles.join("、")}
          </p>
        )}
      </header>

      {file.status === "conflict" && (
        <InlineNotice tone="warning">
          目标文件存在外部修改冲突，请核对下方差异并在处理后重新预览。
        </InlineNotice>
      )}

      {file.status === "incomplete" && (
        <div className="fy-persona-missing-box">
          <InlineNotice tone="warning">
            缺少依赖：{file.missing.join("、")}
            。请先安装对应软件环境，再点击“复扫并重新预览”重新确认。
          </InlineNotice>
          {file.installPrompt && (
            <div className="fy-persona-install-prompt">
              <div className="fy-persona-install-head">
                <span className="fy-prompts-dialog-targets-label">
                  仅安装环境提示词
                </span>
                <div className="fy-persona-install-actions">
                  <Button
                    disabled={busy}
                    onClick={() => onCopyInstallPrompt(file.installPrompt!)}
                    type="button"
                  >
                    {copied ? "已复制" : "复制提示词"}
                  </Button>
                  <Button disabled={busy} onClick={onRescan} type="button">
                    复扫并重新预览
                  </Button>
                </div>
              </div>
              <textarea
                className="fy-control-textarea fy-persona-readonly-box"
                aria-label="仅安装环境提示词"
                value={file.installPrompt}
                readOnly
                spellCheck={false}
              />
            </div>
          )}
        </div>
      )}

      <details className="fy-persona-diff" open={defaultOpenDiff}>
        <summary>
          {file.status === "restored" ||
          file.status === "stopped" ||
          file.status === "unverified"
            ? "查看原计划差异"
            : "查看差异对比"}
        </summary>
        <div className="fy-persona-diff-body">
          {diffLines.length === 0 ? (
            <p className="fy-prompts-dialog-hint">当前与拟写入内容均为空。</p>
          ) : !hasChanges ? (
            <p className="fy-prompts-dialog-hint">当前内容与拟写入内容一致。</p>
          ) : (
            <pre className="fy-persona-diff-lines" aria-label="差异对比">
              {diffLines.map((line, lineIndex) => (
                <span
                  key={lineIndex}
                  className="fy-persona-diff-line"
                  data-diff-kind={line.kind}
                >
                  {line.kind === "added"
                    ? "+ "
                    : line.kind === "removed"
                      ? "- "
                      : "  "}
                  {line.text}
                </span>
              ))}
            </pre>
          )}
          <div className="fy-persona-before-after">
            <label className="fy-control-field">
              当前内容
              <textarea
                className="fy-control-textarea fy-persona-readonly-box"
                aria-label="当前内容"
                value={file.before}
                placeholder="（当前为空）"
                readOnly
                spellCheck={false}
              />
            </label>
            <label className="fy-control-field">
              拟写入内容
              <textarea
                className="fy-control-textarea fy-persona-readonly-box"
                aria-label="拟写入内容"
                value={file.after}
                placeholder="（将清空受管内容）"
                readOnly
                spellCheck={false}
              />
            </label>
          </div>
        </div>
      </details>
    </article>
  );
}
