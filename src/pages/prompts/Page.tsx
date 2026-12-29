import { useQueryClient } from "@tanstack/react-query";
import { useCallback, useMemo, useRef, useState, type MouseEvent } from "react";
import { type BlockerFunction } from "react-router-dom";

import { getPromptAppBrand } from "../../shared/assets/apps";
import { extractConfigWriteSnapshotId } from "../../shared/features/config-write-receipt";
import { notifyUndoableChange } from "../../shared/features/change-snapshots-ui/undoToastStore";
import {
  errorMessage,
  isNativeOnlyError,
  UserFacingError,
} from "../../shared/features/helpers";
import type { ConfigWriteReceipt } from "../../shared/features/ports";
import { useFeatures } from "../../shared/features/provider";
import {
  featureKeys,
  usePromptLibraries,
  usePromptLiveFile,
  usePrompts,
} from "../../shared/features/queries";
import {
  PRODUCT_DIRECTORY,
  PROMPT_ONLY_DIRECTORY,
} from "../../shared/features/directory";
import {
  PROMPT_APP_IDS,
  type ManagedPrompt,
  type PromptAppId,
} from "../../shared/features/types";
import { Button, PressableButton } from "../../shared/ui/Button";
import { ConfirmDialog } from "../../shared/ui/Dialog";
import {
  captureDialogOrigin,
  type DialogOriginRef,
} from "../../shared/ui/dialogOrigin";
import { AnimatePresence } from "../../shared/ui/motion";
import {
  Badge,
  EmptyState,
  InlineNotice,
  Spinner,
  Switch,
} from "../../shared/ui/primitives";
import {
  usePrimaryBlocker,
  usePrimaryBlockerOrigin,
} from "../../shared/ui/PrimaryBlocker";
import { FeatureList, FeatureListItem } from "../../shared/ui/FeatureList";
import { FeatureSearch } from "../../shared/ui/FeatureSearch";
import {
  FeatureTabs,
  FeatureTabPanel,
  featureTabTriggerId,
} from "../../shared/ui/FeatureTabs";
import { SplitPanes } from "../../shared/ui/split";
import { useDialogState } from "../../shared/ui/useDialogState";
import {
  usePersistentSearchParams,
  useStickyVisibleValue,
} from "../../shared/ui/usePersistentSearchParams";

import { PresetBrowser } from "./PresetBrowser";
import {
  PromptEditorDialog,
  type PromptDraft,
  type PromptSaveAction,
} from "./PromptEditorDialog";
import type { PromptPreset } from "./presets";

import "./page.css";

const APP_LABELS = {
  ...Object.fromEntries(
    PRODUCT_DIRECTORY.flatMap((entry) =>
      entry.promptAppId ? [[entry.promptAppId, entry.displayName]] : [],
    ),
  ),
  ...Object.fromEntries(
    PROMPT_ONLY_DIRECTORY.map((entry) => [
      entry.promptAppId,
      entry.displayName,
    ]),
  ),
} as Record<PromptAppId, string>;

const REFRESH_WARNING = "写入可能已完成，但状态刷新失败";
const PROMPT_SPLIT_LABELS = ["调整列表与详情的宽度"];
const PROMPT_TABS_ID = "prompt-views";
const PROMPT_VIEWS = [
  { id: "library", label: "我的提示词" },
  { id: "presets", label: "项目交付模板" },
] as const;
type PromptView = (typeof PROMPT_VIEWS)[number]["id"];

type EditorSeed =
  | { mode: "new"; fromPreset: false }
  | { mode: "new"; fromPreset: true; preset: PromptPreset }
  | { mode: "edit"; prompt: ManagedPrompt };

type DiscardIntent =
  | { kind: "close-editor" }
  | { kind: "preset"; preset: PromptPreset }
  | { kind: "route" }
  | null;

const EMPTY_DRAFT: PromptDraft = { name: "", description: "", content: "" };

function toDraft(prompt: ManagedPrompt): PromptDraft {
  return {
    name: prompt.name,
    description: prompt.description ?? "",
    content: prompt.content,
  };
}

function isSameDraft(first: PromptDraft, second: PromptDraft): boolean {
  return (
    first.name === second.name &&
    first.description === second.description &&
    first.content === second.content
  );
}

function isSameTargets(
  first: readonly PromptAppId[],
  second: readonly PromptAppId[],
): boolean {
  return (
    first.length === second.length &&
    first.every((item, index) => item === second[index])
  );
}

function createPromptId(): string {
  // Opaque IDs need uniqueness, not UUID syntax. Avoid a new dependency on
  // randomUUID's secure-context/WebView availability for native library saves.
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  return `prompt-${Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("")}`;
}

function formatTimestamp(timestamp: number | undefined): string {
  if (timestamp === undefined) return "—";
  const milliseconds =
    timestamp > 10_000_000_000 ? timestamp : timestamp * 1000;
  const date = new Date(milliseconds);
  return Number.isNaN(date.getTime()) ? "—" : date.toLocaleString();
}

function searchPrompts(
  prompts: readonly ManagedPrompt[],
  query: string,
): ManagedPrompt[] {
  const normalized = query.trim().toLocaleLowerCase();
  if (!normalized) return [...prompts];
  return prompts.filter((prompt) =>
    [prompt.name, prompt.description, prompt.content, prompt.id]
      .filter((value): value is string => typeof value === "string")
      .some((value) => value.toLocaleLowerCase().includes(normalized)),
  );
}

function explicitPromptTarget(search: URLSearchParams): PromptAppId | null {
  const targets = search.getAll("target");
  return targets.length === 1
    ? (PROMPT_APP_IDS.find((id) => id === targets[0]) ?? null)
    : null;
}

export function PromptsPage() {
  const { visible, searchParams, setSearchParams } =
    usePersistentSearchParams();
  const app = useStickyVisibleValue(
    visible,
    explicitPromptTarget(searchParams),
    "claude",
  );
  const [view, setView] = useState<PromptView>("library");

  return (
    <PromptsWorkspace
      key={app}
      app={app}
      view={view}
      setView={setView}
      onAppChange={(nextApp) =>
        setSearchParams(
          (current) => {
            const next = new URLSearchParams(current);
            next.set("target", nextApp);
            return next;
          },
          { replace: true },
        )
      }
    />
  );
}

function PromptsWorkspace({
  app,
  view,
  setView,
  onAppChange,
}: {
  app: PromptAppId;
  view: PromptView;
  setView: (value: PromptView) => void;
  onAppChange: (value: PromptAppId) => void;
}) {
  const dialogOriginRef = useRef<HTMLElement | null>(null);
  const discardOriginRef = useRef<HTMLElement | null>(null);
  const editorContentRef = useRef<HTMLTextAreaElement | null>(null);
  const sessionTargetsRef = useRef<
    Map<
      PromptAppId,
      {
        id: string;
        completedAction: PromptSaveAction | null;
        enabledInSession: boolean;
      }
    >
  >(new Map());
  const queryClient = useQueryClient();
  const { ports, notify } = useFeatures();
  const promptsQuery = usePrompts(app);
  const promptLibraries = usePromptLibraries();
  const liveFileQuery = usePromptLiveFile(app);
  const [search, setSearch] = useState("");
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [editorSeed, setEditorSeed, editorSessionKey] =
    useDialogState<EditorSeed>();
  const [editorDraft, setEditorDraft] = useState<PromptDraft>(EMPTY_DRAFT);
  const [editorBaseline, setEditorBaseline] =
    useState<PromptDraft>(EMPTY_DRAFT);
  const [editorTargets, setEditorTargets] = useState<PromptAppId[]>([app]);
  const [editorBaselineTargets, setEditorBaselineTargets] = useState<
    PromptAppId[]
  >([app]);
  const [dialogError, setDialogError] = useState<string | null>(null);
  const [deleteTarget, setDeleteTarget] = useState<ManagedPrompt | null>(null);
  const [discardIntent, setDiscardIntent] = useState<DiscardIntent>(null);
  const [busy, setBusy] = useState(false);
  const [writeError, setWriteError] = useState<string | null>(null);
  const [refreshWarning, setRefreshWarning] = useState(false);
  const writeLock = useRef(false);

  const prompts = useMemo(() => promptsQuery.data ?? [], [promptsQuery.data]);
  const filtered = useMemo(
    () => searchPrompts(prompts, search),
    [prompts, search],
  );
  const selected = selectedId
    ? (prompts.find((prompt) => prompt.id === selectedId) ??
      filtered[0] ??
      null)
    : (filtered[0] ?? null);
  const enabledByApp = useMemo(() => {
    const counts = {} as Record<PromptAppId, number | null>;
    for (const [index, id] of PROMPT_APP_IDS.entries()) {
      const query = promptLibraries[index];
      counts[id] = query?.data
        ? query.data.filter((prompt) => prompt.enabled).length
        : query?.isPending
          ? null
          : 0;
    }
    return counts;
  }, [promptLibraries]);

  const liveEditingPrompt =
    editorSeed?.mode === "edit"
      ? (prompts.find((item) => item.id === editorSeed.prompt.id) ??
        editorSeed.prompt)
      : null;

  const editorDirty =
    editorSeed !== null &&
    ((editorSeed.mode === "new" && editorSeed.fromPreset) ||
      !isSameDraft(editorDraft, editorBaseline) ||
      !isSameTargets(editorTargets, editorBaselineTargets));
  const shouldBlockNavigation = useCallback<BlockerFunction>(
    ({ currentLocation, nextLocation }) =>
      editorDirty &&
      (currentLocation.pathname !== nextLocation.pathname ||
        (explicitPromptTarget(new URLSearchParams(nextLocation.search)) ??
          app) !== app),
    [app, editorDirty],
  );
  const blocker = usePrimaryBlocker(shouldBlockNavigation);
  const navigationOriginRef = usePrimaryBlockerOrigin();
  const activeDiscardIntent: DiscardIntent =
    discardIntent ?? (blocker.state === "blocked" ? { kind: "route" } : null);

  const refresh = async (targetApp: PromptAppId): Promise<boolean> => {
    // A write's readback must not reuse a snapshot requested before it finished.
    await Promise.all([
      queryClient.cancelQueries(
        { queryKey: featureKeys.prompts(targetApp), exact: true },
        { revert: true },
      ),
      queryClient.cancelQueries(
        { queryKey: featureKeys.promptLiveFile(targetApp), exact: true },
        { revert: true },
      ),
    ]);
    await Promise.all([
      queryClient.invalidateQueries({
        queryKey: featureKeys.prompts(targetApp),
        exact: true,
        refetchType: "none",
      }),
      queryClient.invalidateQueries({
        queryKey: featureKeys.promptLiveFile(targetApp),
        exact: true,
        refetchType: "none",
      }),
    ]);
    const results = await Promise.allSettled([
      queryClient.fetchQuery({
        queryKey: featureKeys.prompts(targetApp),
        queryFn: () => ports.prompts.getAll(targetApp),
      }),
      queryClient.fetchQuery({
        queryKey: featureKeys.promptLiveFile(targetApp),
        queryFn: () => ports.prompts.getCurrentFileContent(targetApp),
      }),
    ]);
    return results.every((result) => result.status === "fulfilled");
  };

  const write = async (
    title: string,
    operation: () => Promise<void>,
    failureTitle = `${title}失败`,
    notifyFailure = true,
  ): Promise<"failed" | "refreshed" | "refresh-failed"> => {
    if (writeLock.current) return "failed";
    writeLock.current = true;
    setBusy(true);
    setWriteError(null);
    setRefreshWarning(false);
    const targetApp = app;
    try {
      try {
        await operation();
      } catch (error) {
        const message = errorMessage(error);
        setWriteError(`${failureTitle}：${message}`);
        if (notifyFailure)
          notify({ tone: "error", title: failureTitle, description: message });
        return "failed";
      }

      const refreshed = await refresh(targetApp);
      if (!refreshed) {
        setRefreshWarning(true);
        notify({ tone: "error", title: REFRESH_WARNING });
        return "refresh-failed";
      }
      notify({ tone: "success", title });
      return "refreshed";
    } finally {
      setBusy(false);
      writeLock.current = false;
    }
  };

  const nativeUnavailable =
    promptsQuery.data === undefined && isNativeOnlyError(promptsQuery.error);
  const readFailed = promptsQuery.error && promptsQuery.data === undefined;

  const requestAppChange = (nextApp: PromptAppId) => {
    if (nextApp === app || busy) return;
    onAppChange(nextApp);
  };

  const requestSelect = (id: string) => {
    if (busy || id === selected?.id) return;
    setSelectedId(id);
  };

  const requestNew = () => {
    if (busy || nativeUnavailable) return;
    sessionTargetsRef.current.clear();
    setDialogError(null);
    setWriteError(null);
    setEditorDraft({ ...EMPTY_DRAFT });
    setEditorBaseline({ ...EMPTY_DRAFT });
    setEditorTargets([app]);
    setEditorBaselineTargets([app]);
    setEditorSeed({ mode: "new", fromPreset: false });
  };

  const requestEdit = (prompt: ManagedPrompt) => {
    if (busy || nativeUnavailable) return;
    const draft = toDraft(prompt);
    sessionTargetsRef.current.clear();
    setDialogError(null);
    setWriteError(null);
    setEditorDraft({ ...draft });
    setEditorBaseline({ ...draft });
    setEditorTargets([app]);
    setEditorBaselineTargets([app]);
    setEditorSeed({ mode: "edit", prompt });
  };

  const requestEditorClose = () => {
    if (busy) return;
    if (editorDirty) {
      const active = document.activeElement;
      const inDialog =
        active instanceof HTMLElement &&
        active.closest('[role="dialog"]') !== null;
      discardOriginRef.current = inDialog ? active : editorContentRef.current;
      setDiscardIntent({ kind: "close-editor" });
      return;
    }
    sessionTargetsRef.current.clear();
    setDialogError(null);
    setEditorSeed(null);
  };

  const applyPreset = (preset: PromptPreset) => {
    sessionTargetsRef.current.clear();
    setDialogError(null);
    setWriteError(null);
    setView("library");
    setEditorDraft({
      name: preset.name,
      description: preset.description,
      content: preset.content,
    });
    setEditorBaseline({ ...EMPTY_DRAFT });
    setEditorTargets([app]);
    setEditorBaselineTargets([app]);
    setEditorSeed({ mode: "new", fromPreset: true, preset });
  };

  const requestPreset = (
    preset: PromptPreset,
    event: MouseEvent<HTMLButtonElement>,
  ) => {
    if (busy || promptsQuery.data === undefined) return;
    captureDialogOrigin(
      dialogOriginRef,
      event.currentTarget,
      document.getElementById(featureTabTriggerId(PROMPT_TABS_ID, "presets")),
    );
    if (editorDirty) {
      setDiscardIntent({ kind: "preset", preset });
      return;
    }
    applyPreset(preset);
  };

  const cancelDiscard = () => {
    if (activeDiscardIntent?.kind === "route" && blocker.state === "blocked") {
      blocker.reset();
    }
    setDiscardIntent(null);
  };

  const confirmDiscard = () => {
    const intent = activeDiscardIntent;
    setDiscardIntent(null);
    if (intent?.kind === "preset") {
      applyPreset(intent.preset);
    } else if (intent?.kind === "close-editor") {
      sessionTargetsRef.current.clear();
      setDialogError(null);
      setEditorSeed(null);
    } else if (intent?.kind === "route" && blocker.state === "blocked") {
      sessionTargetsRef.current.clear();
      setDialogError(null);
      setEditorSeed(null);
      blocker.proceed();
    }
  };

  const updateDraft = (field: keyof PromptDraft, value: string) => {
    setEditorDraft((current) => ({ ...current, [field]: value }));
    // Keep generated IDs for this session so retries update in place instead of
    // creating duplicates, while marking completed targets dirty for re-sync.
    for (const [targetId, entry] of sessionTargetsRef.current.entries()) {
      sessionTargetsRef.current.set(targetId, {
        ...entry,
        completedAction: null,
      });
    }
    setDialogError(null);
  };

  const updateTargets = (targets: PromptAppId[]) => {
    setEditorTargets(targets);
    setDialogError(null);
  };

  const saveEditor = async (action: PromptSaveAction) => {
    if (
      !editorSeed ||
      busy ||
      !editorDraft.name.trim() ||
      editorTargets.length === 0 ||
      writeLock.current
    ) {
      return;
    }

    const targets = [...editorTargets];
    const trimmedName = editorDraft.name.trim();
    const trimmedDesc = editorDraft.description.trim() || undefined;
    const trimmedContent = editorDraft.content.trim();
    const editingPrompt = editorSeed.mode === "edit" ? editorSeed.prompt : null;

    if (!trimmedContent) {
      setDialogError("请填写正文后再保存。");
      editorContentRef.current?.focus();
      return;
    }

    writeLock.current = true;
    setBusy(true);
    setWriteError(null);
    setDialogError(null);
    setRefreshWarning(false);

    const attemptedTargets = new Set<PromptAppId>();
    const succeeded: PromptAppId[] = [];
    const preservedEnabledTargets: PromptAppId[] = [];
    const undoableSaves: Array<{
      snapshotId: string;
      targetApp: PromptAppId;
      enabled: boolean;
    }> = [];
    const failed: Array<{ target: PromptAppId; message: string }> = [];
    let savedCurrentPromptId: string | null = null;
    let allRefreshed = true;

    try {
      // Check live enabled state on the current app right before saving so a
      // stale dialog-open snapshot never re-enables this prompt over a newer one.
      let liveEnabledOnCurrent = false;
      if (editingPrompt !== null && targets.includes(app)) {
        try {
          const freshList = await ports.prompts.getAll(app);
          const freshCurrent = freshList.find(
            (item) => item.id === editingPrompt.id,
          );
          liveEnabledOnCurrent = Boolean(freshCurrent?.enabled);
        } catch {
          setDialogError("无法确认当前启用状态，请稍后重试保存。");
          return;
        }
      }

      const now = Math.floor(Date.now() / 1000);

      for (const targetApp of targets) {
        const existingSession = sessionTargetsRef.current.get(targetApp);
        // An unchanged draft already saved and enabled on this target in this
        // session must not be downgraded by a later draft-only retry.
        if (
          existingSession?.completedAction === action ||
          existingSession?.completedAction === "save-and-enable"
        ) {
          if (
            existingSession.completedAction === "save-and-enable" ||
            existingSession.enabledInSession
          ) {
            preservedEnabledTargets.push(targetApp);
          }
          succeeded.push(targetApp);
          if (targetApp === app) savedCurrentPromptId = existingSession.id;
          continue;
        }

        const isCurrentEdit = targetApp === app && editingPrompt !== null;
        const targetId =
          existingSession?.id ??
          (isCurrentEdit ? editingPrompt.id : createPromptId());
        const targetCreatedAt = isCurrentEdit
          ? (editingPrompt.createdAt ?? now)
          : now;
        let preserveEnabled = isCurrentEdit && liveEnabledOnCurrent;
        // If this target was enabled earlier in this session and the user then
        // edited the draft, check live state before writing so a draft-only
        // retry updates content in place without disabling the live prompt.
        if (!preserveEnabled && existingSession?.enabledInSession) {
          try {
            const freshTargetList = await ports.prompts.getAll(targetApp);
            preserveEnabled = Boolean(
              freshTargetList.find((item) => item.id === targetId)?.enabled,
            );
          } catch (error) {
            failed.push({ target: targetApp, message: errorMessage(error) });
            continue;
          }
        }
        sessionTargetsRef.current.set(targetApp, {
          id: targetId,
          completedAction: null,
          enabledInSession: preserveEnabled,
        });
        attemptedTargets.add(targetApp);

        try {
          if (action === "save-current" || action === "save-draft") {
            const receipt = await ports.prompts.upsert(targetApp, {
              id: targetId,
              name: trimmedName,
              description: trimmedDesc,
              content: trimmedContent,
              enabled: preserveEnabled,
              createdAt: targetCreatedAt,
              updatedAt: now,
            });
            const snapshotId = extractConfigWriteSnapshotId(receipt);
            if (snapshotId) {
              undoableSaves.push({ snapshotId, targetApp, enabled: false });
            }
            sessionTargetsRef.current.set(targetApp, {
              id: targetId,
              completedAction: preserveEnabled ? "save-and-enable" : action,
              enabledInSession: preserveEnabled,
            });
            if (preserveEnabled) preservedEnabledTargets.push(targetApp);
          } else {
            if (preserveEnabled) {
              const receipt = await ports.prompts.upsert(targetApp, {
                id: targetId,
                name: trimmedName,
                description: trimmedDesc,
                content: trimmedContent,
                enabled: true,
                createdAt: targetCreatedAt,
                updatedAt: now,
              });
              const snapshotId = extractConfigWriteSnapshotId(receipt);
              if (snapshotId) {
                undoableSaves.push({ snapshotId, targetApp, enabled: false });
              }
            } else {
              const upsertReceipt = await ports.prompts.upsert(targetApp, {
                id: targetId,
                name: trimmedName,
                description: trimmedDesc,
                content: trimmedContent,
                enabled: false,
                createdAt: targetCreatedAt,
                updatedAt: now,
              });
              const enableReceipt = await ports.prompts.enable(
                targetApp,
                targetId,
              );
              const enableSnapshotId =
                extractConfigWriteSnapshotId(enableReceipt);
              const upsertSnapshotId =
                extractConfigWriteSnapshotId(upsertReceipt);
              if (enableSnapshotId) {
                undoableSaves.push({
                  snapshotId: enableSnapshotId,
                  targetApp,
                  enabled: true,
                });
              } else if (upsertSnapshotId) {
                undoableSaves.push({
                  snapshotId: upsertSnapshotId,
                  targetApp,
                  enabled: false,
                });
              }
            }
            sessionTargetsRef.current.set(targetApp, {
              id: targetId,
              completedAction: "save-and-enable",
              enabledInSession: true,
            });
            preservedEnabledTargets.push(targetApp);
          }
          succeeded.push(targetApp);
          if (targetApp === app) savedCurrentPromptId = targetId;
        } catch (error) {
          failed.push({ target: targetApp, message: errorMessage(error) });
        }
      }

      // Refresh EVERY touched target (including targets where upsert succeeded
      // before enable failed) so cached libraries stay truthful.
      const targetsToRefresh = [...attemptedTargets];
      if (targetsToRefresh.length > 0) {
        const refreshResults = await Promise.all(
          targetsToRefresh.map((targetApp) => refresh(targetApp)),
        );
        allRefreshed = refreshResults.every(Boolean);
      }
    } finally {
      setBusy(false);
      writeLock.current = false;
    }

    if (failed.length > 0) {
      const failedLabels = failed
        .map((item) => APP_LABELS[item.target])
        .join("、");
      const message =
        succeeded.length > 0
          ? `部分软件同步失败（失败：${failedLabels}；已完成：${succeeded.map((id) => APP_LABELS[id]).join("、")}），草稿已保留，请检查后重试。`
          : targets.length === 1
            ? `${editorSeed.mode === "new" ? "提示词创建失败" : "提示词保存失败"}：${failed[0].message}`
            : `提示词保存失败（${failedLabels}）：${failed[0].message}`;
      setDialogError(message);
      if (savedCurrentPromptId) setSelectedId(savedCurrentPromptId);
      return;
    }

    sessionTargetsRef.current.clear();

    if (!allRefreshed) {
      setRefreshWarning(true);
      notify({ tone: "error", title: REFRESH_WARNING });
      if (savedCurrentPromptId) setSelectedId(savedCurrentPromptId);
      setEditorSeed(null);
      return;
    }

    if (savedCurrentPromptId) setSelectedId(savedCurrentPromptId);
    setDialogError(null);
    setEditorSeed(null);

    const multi = targets.length > 1;
    const targetSummary = targets.map((id) => APP_LABELS[id]).join("、");
    const preservedEnabledSummary = preservedEnabledTargets
      .map((id) => APP_LABELS[id])
      .join("、");
    const successTitle =
      action === "save-current"
        ? "提示词已保存"
        : action === "save-and-enable"
          ? multi
            ? `提示词已保存并启用（${targetSummary}）`
            : "提示词已保存并启用"
          : multi &&
              preservedEnabledTargets.length > 0 &&
              preservedEnabledTargets.length < targets.length
            ? `已保存 ${preservedEnabledSummary} 提示词，其余软件已存为草稿`
            : multi && preservedEnabledTargets.length === targets.length
              ? "提示词已保存"
              : multi
                ? `提示词草稿已保存到 ${targetSummary}`
                : editorSeed.mode === "new"
                  ? "提示词已创建"
                  : "提示词已保存";
    notify({ tone: "success", title: successTitle });
    for (const saved of undoableSaves) {
      const verb = saved.enabled
        ? "保存并启用"
        : editorSeed.mode === "new"
          ? "创建"
          : "更新";
      notifyUndoableChange({
        snapshotId: saved.snapshotId,
        summary: multi
          ? `${verb} ${APP_LABELS[saved.targetApp]} 提示词「${trimmedName}」`
          : `${verb}提示词「${trimmedName}」`,
        apps: [saved.targetApp],
      });
    }
  };

  const importFromFile = async () => {
    let importedId = "";
    const result = await write(
      "提示词已从文件导入",
      async () => {
        try {
          importedId = await ports.prompts.importFromFile(app);
        } catch (error) {
          const message = error instanceof Error ? error.message : error;
          const safeMessages = [
            "提示词文件不存在，未导入。请先确认目标应用已创建提示词文件。",
            "提示词文件不是有效 UTF-8，未导入。请保留原文件，将副本转换为 UTF-8 后重试。",
            "无法读取提示词文件，未导入。请检查文件类型和读取权限后重试。",
            "无法读取提示词文件，未导入。请检查文件是否可读后重试。",
            "无法确认提示词是否已导入。请先刷新管理列表核对结果，再决定是否重试。",
          ];
          if (typeof message === "string" && safeMessages.includes(message))
            throw new UserFacingError(message);
          if (isNativeOnlyError(error)) throw error;
          throw new UserFacingError(
            "无法确认提示词是否已导入。请先刷新管理列表核对结果，再决定是否重试。",
          );
        }
      },
      "提示词导入遇到问题",
      false,
    );
    if (result !== "failed" && importedId) {
      setSelectedId(importedId);
    }
  };

  const togglePrompt = async (prompt: ManagedPrompt, enabled: boolean) => {
    let writeReceipt: ConfigWriteReceipt | void = undefined;
    const result = await write(
      enabled ? "提示词已启用" : "提示词已停用",
      async () => {
        writeReceipt = enabled
          ? await ports.prompts.enable(app, prompt.id)
          : await ports.prompts.upsert(app, { ...prompt, enabled: false });
      },
    );
    if (result === "refreshed") {
      const snapshotId = extractConfigWriteSnapshotId(writeReceipt);
      if (snapshotId) {
        notifyUndoableChange({
          snapshotId,
          summary: `${enabled ? "启用" : "停用"}提示词「${prompt.name}」`,
          apps: [app],
        });
      }
    }
  };

  const requestDelete = (prompt: ManagedPrompt) => {
    if (prompt.enabled) {
      setWriteError("已启用提示词不能删除，请先停用后再删除");
      return;
    }
    setWriteError(null);
    setDeleteTarget(prompt);
  };

  const workspaceBody = nativeUnavailable ? (
    <EmptyState
      title="请使用 FyAgent 桌面应用"
      description="网页版不能管理提示词。"
    />
  ) : promptsQuery.isPending && promptsQuery.data === undefined ? (
    <EmptyState title={`正在加载 ${APP_LABELS[app]} 提示词`}>
      <Spinner />
    </EmptyState>
  ) : readFailed ? (
    <EmptyState
      title={`无法加载 ${APP_LABELS[app]} 提示词`}
      description={errorMessage(promptsQuery.error)}
      actions={
        <Button onClick={() => void promptsQuery.refetch()}>重试</Button>
      }
    />
  ) : prompts.length === 0 ? (
    <EmptyState
      title={`${APP_LABELS[app]} 还没有提示词`}
      description="创建一条系统提示词并启用，或从当前文件导入。"
      actions={
        <Button
          className="fy-control-button-primary"
          disabled={busy || nativeUnavailable}
          dialogOriginRef={dialogOriginRef}
          onClick={requestNew}
        >
          新建提示词
        </Button>
      }
    />
  ) : filtered.length === 0 && !selected ? (
    <EmptyState
      title="没有匹配的提示词"
      actions={<Button onClick={() => setSearch("")}>清空搜索</Button>}
    />
  ) : (
    <div className="fy-prompts-split-wrapper">
      <SplitPanes
        className="fy-prompts-split"
        maxWidths={[340]}
        minWidths={[220, 360]}
        separatorLabels={PROMPT_SPLIT_LABELS}
      >
        <section
          className="fy-feature-panel fy-prompts-library-pane"
          aria-label="提示词列表"
        >
          <div className="fy-prompts-library-head">
            <h2>提示词库 · {prompts.length}</h2>
          </div>
          {selected &&
          search.trim() &&
          !filtered.some((prompt) => prompt.id === selected.id) ? (
            <p className="fy-feature-description">
              当前查看的提示词不在搜索结果中。
            </p>
          ) : null}
          <FeatureList id="prompts-list" className="fy-prompts-library-list">
            {filtered.length === 0 ? (
              <p className="fy-feature-description">没有匹配的提示词</p>
            ) : null}
            {filtered.map((prompt) => (
              <FeatureListItem
                originRef={dialogOriginRef}
                key={prompt.id}
                selected={prompt.id === selected?.id}
                title={prompt.name}
                onSelect={() => requestSelect(prompt.id)}
              >
                {prompt.enabled || prompt.description ? (
                  <span className="fy-prompts-card-desc">
                    {[prompt.enabled ? "已启用" : null, prompt.description]
                      .filter(Boolean)
                      .join(" · ")}
                  </span>
                ) : null}
              </FeatureListItem>
            ))}
          </FeatureList>
        </section>
        {selected ? (
          <PromptDetailPane
            originRef={dialogOriginRef}
            appLabel={APP_LABELS[app]}
            busy={busy}
            prompt={selected}
            liveError={liveFileQuery.error}
            livePending={
              liveFileQuery.isPending && liveFileQuery.data === undefined
            }
            liveValue={liveFileQuery.data}
            onEdit={() => requestEdit(selected)}
            onDelete={() => requestDelete(selected)}
            onToggle={(enabled) => void togglePrompt(selected, enabled)}
          />
        ) : (
          <section
            className="fy-feature-panel fy-prompts-editor-pane"
            aria-label="提示词详情"
          >
            <EmptyState title="选择一条提示词" />
          </section>
        )}
      </SplitPanes>
    </div>
  );

  return (
    <div
      className="fy-feature-page fy-split-page fy-prompts-page"
      data-testid="prompts-page"
      data-data-source="native"
      aria-label="提示词"
    >
      <header className="fy-feature-header">
        <h1 className="fy-prompts-page-title">提示词管理</h1>
        <FeatureTabs<PromptView>
          id={PROMPT_TABS_ID}
          label="提示词来源"
          value={view}
          options={PROMPT_VIEWS}
          onChange={setView}
        />
        {view === "library" && (
          <div className="fy-feature-actions">
            <Button
              disabled={busy || nativeUnavailable}
              onClick={() => void importFromFile()}
            >
              从文件导入
            </Button>
            {prompts.length > 0 && (
              <Button
                className="fy-control-button-primary"
                disabled={busy || nativeUnavailable}
                onClick={requestNew}
                dialogOriginRef={dialogOriginRef}
              >
                新建提示词
              </Button>
            )}
          </div>
        )}
      </header>

      <nav className="fy-prompts-app-switcher" aria-label="提示词应用">
        <div className="fy-prompts-app-strip">
          {PROMPT_APP_IDS.map((id) => {
            const active = id === app;
            const brand = getPromptAppBrand(id);
            const count = enabledByApp[id];
            return (
              <PressableButton
                key={id}
                type="button"
                className="fy-prompts-app-pill"
                aria-current={active ? "true" : undefined}
                data-testid={`prompt-app-${id}`}
                disabled={busy}
                dialogOriginRef={dialogOriginRef}
                onClick={() => requestAppChange(id)}
              >
                <img
                  className="fy-prompts-app-pill-icon"
                  src={brand.iconUrl}
                  alt=""
                  aria-hidden="true"
                />
                <span className="fy-prompts-app-pill-name">
                  {APP_LABELS[id]}
                </span>
                {count !== null && count > 0 ? (
                  <span
                    className="fy-prompts-app-pill-count"
                    data-active-count="true"
                    aria-label={`${count} 条已启用`}
                  >
                    {count}
                  </span>
                ) : null}
              </PressableButton>
            );
          })}
        </div>
      </nav>

      {writeError && <InlineNotice tone="error">{writeError}</InlineNotice>}
      {refreshWarning && (
        <InlineNotice tone="warning">
          {REFRESH_WARNING}
          。已保留上一次成功读取的数据，请重试刷新后再继续操作。
        </InlineNotice>
      )}
      {promptsQuery.error && promptsQuery.data !== undefined && (
        <InlineNotice tone="error">
          提示词刷新失败，正在显示上一次成功数据：
          {errorMessage(promptsQuery.error)}
        </InlineNotice>
      )}

      <FeatureTabPanel
        tabsId={PROMPT_TABS_ID}
        value="library"
        active={view === "library"}
        layout="workspace"
      >
        <div className="fy-feature-workspace fy-prompts-workspace">
          {prompts.length > 0 && (
            <div className="fy-feature-toolbar fy-prompts-search-toolbar">
              <FeatureSearch
                ariaLabel="搜索提示词"
                placeholder="搜索名称、描述、内容或 ID"
                value={search}
                disabled={nativeUnavailable}
                onValueChange={setSearch}
              />
            </div>
          )}
          {workspaceBody}
        </div>
      </FeatureTabPanel>
      <FeatureTabPanel
        tabsId={PROMPT_TABS_ID}
        value="presets"
        active={view === "presets"}
        layout="workspace"
        unmountOnExit
      >
        <PresetBrowser
          appLabel={APP_LABELS[app]}
          canUse={!busy && promptsQuery.data !== undefined}
          originRef={dialogOriginRef}
          onUse={requestPreset}
        />
      </FeatureTabPanel>

      <AnimatePresence>
        {editorSeed !== null && (
          <PromptEditorDialog
            key={editorSessionKey}
            open
            originRef={dialogOriginRef}
            contentInputRef={editorContentRef}
            mode={editorSeed.mode}
            currentApp={app}
            appLabels={APP_LABELS}
            prompt={liveEditingPrompt}
            draft={editorDraft}
            selectedTargets={editorTargets}
            busy={busy}
            error={dialogError}
            onDraftChange={updateDraft}
            onTargetsChange={updateTargets}
            onRequestClose={requestEditorClose}
            onSubmit={(action) => void saveEditor(action)}
          />
        )}
      </AnimatePresence>

      <ConfirmDialog
        originRef={dialogOriginRef}
        open={deleteTarget !== null}
        title={`删除 ${deleteTarget?.name ?? "提示词"}`}
        description="删除后无法从提示词库恢复；只有未启用的提示词可以删除。"
        pending={busy}
        onCancel={() => setDeleteTarget(null)}
        onConfirm={async () => {
          const target = deleteTarget;
          if (!target) return;
          let writeReceipt: ConfigWriteReceipt | void = undefined;
          const result = await write("提示词已删除", async () => {
            writeReceipt = await ports.prompts.delete(app, target.id);
          });
          if (result === "refreshed") {
            const snapshotId = extractConfigWriteSnapshotId(writeReceipt);
            if (snapshotId) {
              notifyUndoableChange({
                snapshotId,
                summary: `删除提示词「${target.name}」`,
                apps: [app],
              });
            }
          }
          if (result !== "failed") setDeleteTarget(null);
        }}
      />

      <ConfirmDialog
        originRef={
          activeDiscardIntent?.kind === "close-editor"
            ? discardOriginRef
            : activeDiscardIntent?.kind === "preset"
              ? dialogOriginRef
              : navigationOriginRef
        }
        open={activeDiscardIntent !== null}
        title="放弃未保存的提示词更改"
        description="未保存的更改将丢失。"
        pending={busy}
        onCancel={cancelDiscard}
        onConfirm={confirmDiscard}
      />
    </div>
  );
}

function PromptDetailPane({
  originRef,
  appLabel,
  busy,
  prompt,
  liveError,
  livePending,
  liveValue,
  onEdit,
  onDelete,
  onToggle,
}: {
  originRef: DialogOriginRef;
  appLabel: string;
  busy: boolean;
  prompt: ManagedPrompt;
  liveError: unknown;
  livePending: boolean;
  liveValue: string | null | undefined;
  onEdit: () => void;
  onDelete: () => void;
  onToggle: (enabled: boolean) => void;
}) {
  return (
    <section
      className="fy-feature-panel fy-prompts-editor-pane"
      aria-label="提示词详情"
    >
      <header className="fy-prompts-editor-head">
        <div className="fy-prompts-editor-header-info">
          <div className="fy-prompts-editor-title-row">
            <h2 title={prompt.name}>{prompt.name}</h2>
            {prompt.enabled && <Badge tone="accent">已启用</Badge>}
          </div>
          <div className="fy-prompts-editor-toggle-row">
            <Switch
              checked={prompt.enabled}
              disabled={busy}
              label={`${prompt.enabled ? "停用" : "启用"}${prompt.name}`}
              onCheckedChange={onToggle}
            />
            <span className="fy-prompts-editor-meta">
              {appLabel} · 更新于 {formatTimestamp(prompt.updatedAt)}
            </span>
          </div>
          {prompt.description ? (
            <p className="fy-prompts-detail-desc">{prompt.description}</p>
          ) : null}
        </div>
        <div className="fy-feature-actions fy-prompts-editor-actions">
          <Button
            className="fy-control-button-primary"
            disabled={busy}
            onClick={onEdit}
            dialogOriginRef={originRef}
            type="button"
          >
            编辑
          </Button>
          <Button
            className="fy-control-button-danger"
            disabled={busy}
            onClick={onDelete}
            dialogOriginRef={originRef}
            type="button"
          >
            删除
          </Button>
        </div>
      </header>
      <div className="fy-prompts-detail-body">
        <textarea
          className="fy-control-textarea fy-prompts-editor-content"
          aria-label="内容"
          value={prompt.content}
          readOnly
          spellCheck={false}
        />
      </div>
      <details className="fy-prompts-live">
        <summary>当前使用的内容 · {appLabel}</summary>
        {livePending ? (
          <Spinner label="正在读取当前使用的内容" />
        ) : liveError && liveValue === undefined ? (
          <InlineNotice tone="error">
            暂时无法读取当前使用的内容：{errorMessage(liveError)}
          </InlineNotice>
        ) : liveValue === null || liveValue === undefined ? (
          <p className="fy-feature-description">当前没有使用中的内容。</p>
        ) : (
          <textarea
            className="fy-control-textarea fy-prompts-live-content"
            aria-label="当前使用的内容"
            value={liveValue}
            readOnly
            spellCheck={false}
          />
        )}
        {liveError != null && liveValue !== undefined && (
          <InlineNotice tone="error">
            当前内容刷新失败，正在显示已加载内容：
            {errorMessage(liveError)}
          </InlineNotice>
        )}
      </details>
    </section>
  );
}
