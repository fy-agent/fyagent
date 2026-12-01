import { useQueryClient } from "@tanstack/react-query";
import {
  useCallback,
  useMemo,
  useRef,
  useState,
  type ChangeEvent,
  type FormEvent,
  type MouseEvent,
} from "react";
import { type BlockerFunction } from "react-router-dom";

import { getPromptAppBrand } from "../../shared/assets/apps";
import {
  errorMessage,
  isNativeOnlyError,
  UserFacingError,
} from "../../shared/features/helpers";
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
import { CatalogDetail } from "../../shared/ui/catalog";
import { Button, PressableButton } from "../../shared/ui/Button";
import { ConfirmDialog } from "../../shared/ui/Dialog";
import {
  captureDialogOrigin,
  type DialogOriginRef,
} from "../../shared/ui/dialogOrigin";
import {
  Badge,
  EmptyState,
  InlineNotice,
  Input,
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
import {
  usePersistentSearchParams,
  useStickyVisibleValue,
} from "../../shared/ui/usePersistentSearchParams";

import { PresetBrowser } from "./PresetBrowser";
import { FDE_PROMPT_PRESETS, type PromptPreset } from "./presets";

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
const PROMPT_SPLIT_LABELS = ["调整列表与编辑的宽度"];
const PROMPT_TABS_ID = "prompt-views";
const PROMPT_VIEWS = [
  { id: "library", label: "我的提示词" },
  { id: "presets", label: `FDE 预设 · ${FDE_PROMPT_PRESETS.length}` },
] as const;
type PromptView = (typeof PROMPT_VIEWS)[number]["id"];

interface PromptDraft {
  name: string;
  description: string;
  content: string;
}

interface EditorState {
  mode: "new" | "edit";
  prompt: ManagedPrompt | null;
  draft: PromptDraft;
  baseline: PromptDraft | null;
}

type DiscardIntent =
  | { kind: "close-editor" }
  | { kind: "select"; id: string }
  | { kind: "new" }
  | { kind: "preset"; preset: PromptPreset }
  | { kind: "route" }
  | null;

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

function createPromptId(): string {
  // Opaque IDs need uniqueness, not UUID syntax. Avoid a new dependency on
  // randomUUID's secure-context/WebView availability for native library saves.
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  return `prompt-${Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("")}`;
}

function createNewEditor(): EditorState {
  return {
    mode: "new",
    prompt: null,
    draft: { name: "", description: "", content: "" },
    baseline: null,
  };
}

function createEditEditor(prompt: ManagedPrompt): EditorState {
  const draft = toDraft(prompt);
  return {
    mode: "edit",
    prompt,
    draft,
    baseline: { ...draft },
  };
}

function resolveEditor(
  editor: EditorState | null,
  selected: ManagedPrompt | null,
): EditorState | null {
  if (editor?.mode === "new") return editor;
  const dirty =
    editor !== null &&
    (editor.baseline === null || !isSameDraft(editor.draft, editor.baseline));
  if (dirty) {
    // Keep the user's text, but refresh lifecycle metadata from the selected
    // query row so a stale editor snapshot cannot undo a recent toggle.
    return selected && editor?.prompt?.id === selected.id
      ? { ...editor, prompt: selected }
      : editor;
  }
  if (!selected) return null;
  if (
    editor?.prompt?.id === selected.id &&
    editor.baseline !== null &&
    isSameDraft(editor.baseline, toDraft(selected))
  ) {
    return editor;
  }
  return createEditEditor(selected);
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
  const queryClient = useQueryClient();
  const { ports, notify } = useFeatures();
  const promptsQuery = usePrompts(app);
  const promptLibraries = usePromptLibraries();
  const liveFileQuery = usePromptLiveFile(app);
  const [search, setSearch] = useState("");
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [editor, setEditor] = useState<EditorState | null>(null);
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
  const selected =
    editor?.mode === "new"
      ? null
      : selectedId
        ? (prompts.find((prompt) => prompt.id === selectedId) ?? null)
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

  const editorDirty =
    editor !== null &&
    (editor.baseline === null || !isSameDraft(editor.draft, editor.baseline));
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
  const activeEditor = resolveEditor(editor, selected);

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
      await operation();
    } catch (error) {
      const message = errorMessage(error);
      setWriteError(`${failureTitle}：${message}`);
      if (notifyFailure)
        notify({ tone: "error", title: failureTitle, description: message });
      setBusy(false);
      writeLock.current = false;
      return "failed";
    }

    const refreshed = await refresh(targetApp);
    setBusy(false);
    writeLock.current = false;
    if (!refreshed) {
      setRefreshWarning(true);
      notify({ tone: "error", title: REFRESH_WARNING });
      return "refresh-failed";
    }
    notify({ tone: "success", title });
    return "refreshed";
  };

  const requestAppChange = (nextApp: PromptAppId) => {
    if (nextApp === app || busy) return;
    onAppChange(nextApp);
  };

  const requestSelect = (id: string) => {
    if (busy || id === selected?.id) return;
    if (editorDirty) {
      setDiscardIntent({ kind: "select", id });
      return;
    }
    setEditor(null);
    setSelectedId(id);
  };

  const requestNew = () => {
    if (busy || nativeUnavailable) return;
    if (editor?.mode === "new" && !editorDirty) return;
    if (editorDirty) {
      setDiscardIntent({ kind: "new" });
      return;
    }
    setSelectedId(null);
    setEditor(createNewEditor());
  };

  const requestEditorClose = () => {
    if (busy) return;
    if (editorDirty) {
      setDiscardIntent({ kind: "close-editor" });
      return;
    }
    setEditor(selected ? createEditEditor(selected) : null);
  };

  const applyPreset = (preset: PromptPreset) => {
    setSelectedId(null);
    setEditor({
      mode: "new",
      prompt: null,
      draft: {
        name: preset.name,
        description: preset.description,
        content: preset.content,
      },
      baseline: null,
    });
    setWriteError(null);
    setView("library");
  };

  const requestPreset = (
    preset: PromptPreset,
    event: MouseEvent<HTMLButtonElement>,
  ) => {
    if (busy || promptsQuery.data === undefined) return;
    if (editorDirty) {
      // The preview button unmounts after confirmation. The shared dialog
      // returns to the active tab if this persistent source tab changed.
      captureDialogOrigin(
        dialogOriginRef,
        event.currentTarget,
        document.getElementById(featureTabTriggerId(PROMPT_TABS_ID, "presets")),
      );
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
    if (intent?.kind === "select") {
      setEditor(null);
      setSelectedId(intent.id);
    } else if (intent?.kind === "new") {
      setSelectedId(null);
      setEditor(createNewEditor());
    } else if (intent?.kind === "preset") {
      applyPreset(intent.preset);
    } else if (intent?.kind === "close-editor") {
      setEditor(selected ? createEditEditor(selected) : null);
    } else if (intent?.kind === "route" && blocker.state === "blocked") {
      setEditor(null);
      blocker.proceed();
    }
  };

  const updateDraft =
    (field: keyof PromptDraft) =>
    (event: ChangeEvent<HTMLInputElement | HTMLTextAreaElement>) => {
      const value = event.target.value;
      setEditor((current) => {
        const base = current ?? (selected ? createEditEditor(selected) : null);
        return base
          ? { ...base, draft: { ...base.draft, [field]: value } }
          : current;
      });
      setWriteError(null);
    };

  const persistEditor = async (enableAfterSave: boolean) => {
    if (!activeEditor || busy || !activeEditor.draft.name.trim()) return;
    const now = Math.floor(Date.now() / 1000);
    const prompt: ManagedPrompt = {
      id: activeEditor.prompt?.id ?? createPromptId(),
      name: activeEditor.draft.name.trim(),
      description: activeEditor.draft.description.trim() || undefined,
      content: activeEditor.draft.content.trim(),
      enabled:
        selected &&
        activeEditor.prompt &&
        selected.id === activeEditor.prompt.id
          ? selected.enabled
          : (activeEditor.prompt?.enabled ?? false),
      createdAt: activeEditor.prompt?.createdAt ?? now,
      updatedAt: now,
    };
    const result = await write(
      enableAfterSave
        ? "提示词已保存并启用"
        : activeEditor.mode === "new"
          ? "提示词已创建"
          : "提示词已保存",
      async () => {
        await ports.prompts.upsert(app, prompt);
        if (enableAfterSave) {
          await ports.prompts.enable(app, prompt.id);
        }
      },
    );
    if (result !== "failed") {
      const savedPrompt = enableAfterSave
        ? { ...prompt, enabled: true }
        : prompt;
      setSelectedId(savedPrompt.id);
      setEditor(createEditEditor(savedPrompt));
    }
  };

  const saveEditor = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    await persistEditor(false);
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
            "提示词导入未确认完成。请先刷新管理列表核对结果，再决定是否重试。",
          ];
          if (typeof message === "string" && safeMessages.includes(message))
            throw new UserFacingError(message);
          if (isNativeOnlyError(error)) throw error;
          throw new UserFacingError(
            "提示词导入未确认完成。请先刷新管理列表核对结果，再决定是否重试。",
          );
        }
      },
      "提示词导入遇到问题",
      false,
    );
    if (result !== "failed" && importedId) {
      setSelectedId(importedId);
      setEditor(null);
    }
  };

  const togglePrompt = async (prompt: ManagedPrompt, enabled: boolean) => {
    await write(enabled ? "提示词已启用" : "提示词已停用", () =>
      enabled
        ? ports.prompts.enable(app, prompt.id)
        : ports.prompts.upsert(app, { ...prompt, enabled: false }),
    );
  };

  const requestDelete = (prompt: ManagedPrompt) => {
    if (prompt.enabled) {
      setWriteError("已启用提示词不能删除，请先停用后再删除");
      return;
    }
    setWriteError(null);
    setDeleteTarget(prompt);
  };

  const nativeUnavailable =
    promptsQuery.data === undefined && isNativeOnlyError(promptsQuery.error);
  const readFailed = promptsQuery.error && promptsQuery.data === undefined;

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
  ) : prompts.length === 0 && activeEditor?.mode !== "new" ? (
    <EmptyState
      title={`${APP_LABELS[app]} 还没有提示词`}
      description="可以新建提示词，或从当前文件导入。"
    />
  ) : filtered.length === 0 && activeEditor?.mode !== "new" && !selected ? (
    <EmptyState
      title="没有匹配的提示词"
      actions={<Button onClick={() => setSearch("")}>清空搜索</Button>}
    />
  ) : prompts.length === 0 && activeEditor?.mode === "new" ? (
    <div className="fy-prompts-split-wrapper">
      <PromptEditorPane
        originRef={dialogOriginRef}
        appLabel={APP_LABELS[app]}
        busy={busy}
        editor={activeEditor}
        enabled={false}
        liveError={liveFileQuery.error}
        livePending={
          liveFileQuery.isPending && liveFileQuery.data === undefined
        }
        liveValue={liveFileQuery.data}
        onCloseNew={requestEditorClose}
        onDraftChange={updateDraft}
        onSave={saveEditor}
        onSaveAndEnable={() => void persistEditor(true)}
      />
    </div>
  ) : (
    <div className="fy-prompts-split-wrapper">
      <SplitPanes
        className="fy-prompts-split"
        maxWidths={[280]}
        minWidths={[200, 380]}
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
              当前编辑的提示词不在搜索结果中。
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
                {prompt.description && (
                  <span className="fy-prompts-card-desc">
                    {prompt.description}
                  </span>
                )}
              </FeatureListItem>
            ))}
          </FeatureList>
        </section>
        {activeEditor ? (
          <PromptEditorPane
            originRef={dialogOriginRef}
            appLabel={APP_LABELS[app]}
            busy={busy}
            editor={activeEditor}
            enabled={selected?.enabled ?? false}
            liveError={liveFileQuery.error}
            livePending={
              liveFileQuery.isPending && liveFileQuery.data === undefined
            }
            liveValue={liveFileQuery.data}
            onCloseNew={requestEditorClose}
            onDelete={selected ? () => requestDelete(selected) : undefined}
            onDraftChange={updateDraft}
            onSave={saveEditor}
            onSaveAndEnable={
              activeEditor.mode === "new"
                ? () => void persistEditor(true)
                : undefined
            }
            onToggle={
              selected
                ? (enabled) => void togglePrompt(selected, enabled)
                : undefined
            }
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
      className="fy-feature-page fy-split-page fy-catalog-page fy-prompts-page"
      data-testid="prompts-page"
      data-data-source="native"
      aria-label="提示词"
    >
      <header className="fy-feature-header">
        <h1 className="fy-prompts-page-title">提示词管理</h1>
        {view === "library" && (
          <div className="fy-feature-actions">
            <Button
              disabled={busy || nativeUnavailable}
              onClick={() => void importFromFile()}
            >
              从文件导入
            </Button>
            <Button
              className="fy-control-button-primary"
              disabled={busy || nativeUnavailable}
              onClick={requestNew}
              dialogOriginRef={dialogOriginRef}
            >
              新建提示词
            </Button>
          </div>
        )}
      </header>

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

      <div className="fy-feature-workspace fy-prompts-workspace">
        <nav
          aria-label="提示词应用"
          className="fy-prompts-app-bar"
          role="navigation"
        >
          <div className="fy-prompts-app-pills" role="list">
            {PROMPT_APP_IDS.map((id) => {
              const count = enabledByApp[id];
              const brand = getPromptAppBrand(id);
              return (
                <div key={id} role="listitem">
                  <PressableButton
                    type="button"
                    className="fy-prompts-app-pill"
                    data-testid={`prompt-app-${id}`}
                    aria-current={id === app ? "true" : undefined}
                    disabled={busy}
                    onClick={() => requestAppChange(id)}
                  >
                    <img
                      className="fy-prompts-app-pill-icon"
                      src={brand.iconUrl}
                      alt=""
                      aria-hidden="true"
                    />
                    <span className="fy-prompts-app-pill-label">
                      {APP_LABELS[id]}
                    </span>
                    {count === null ? (
                      <span className="fy-prompts-app-pill-count">…</span>
                    ) : count > 0 ? (
                      <span className="fy-prompts-app-pill-count">{count}</span>
                    ) : null}
                  </PressableButton>
                </div>
              );
            })}
          </div>
        </nav>
        <CatalogDetail
          ariaLabel={`${APP_LABELS[app]} 提示词工作区`}
          className="fy-prompts-main-detail"
        >
          <div className="fy-prompts-topbar-row">
            <FeatureTabs<PromptView>
              id={PROMPT_TABS_ID}
              label="提示词来源"
              value={view}
              options={PROMPT_VIEWS}
              onChange={setView}
            />
            {view === "library" && (
              <div className="fy-prompts-search-inline">
                <FeatureSearch
                  ariaLabel="搜索提示词"
                  placeholder="搜索名称、描述、内容或 ID"
                  value={search}
                  disabled={nativeUnavailable}
                  onValueChange={setSearch}
                />
              </div>
            )}
          </div>
          <FeatureTabPanel
            tabsId={PROMPT_TABS_ID}
            value="library"
            active={view === "library"}
            layout="workspace"
          >
            {workspaceBody}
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
        </CatalogDetail>
      </div>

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
          const result = await write("提示词已删除", () =>
            ports.prompts.delete(app, target.id),
          );
          if (result !== "failed") setDeleteTarget(null);
        }}
      />

      <ConfirmDialog
        originRef={
          activeDiscardIntent && activeDiscardIntent.kind !== "route"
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

function PromptIdentityFields({
  autoFocusName = false,
  busy,
  description,
  name,
  onDraftChange,
}: {
  autoFocusName?: boolean;
  busy: boolean;
  description: string;
  name: string;
  onDraftChange: (
    field: keyof PromptDraft,
  ) => (event: ChangeEvent<HTMLInputElement | HTMLTextAreaElement>) => void;
}) {
  return (
    <div className="fy-prompts-editor-identity">
      <label className="fy-control-field">
        名称
        <Input
          autoFocus={autoFocusName}
          aria-label="名称"
          value={name}
          disabled={busy}
          onChange={onDraftChange("name")}
        />
      </label>
      <label className="fy-control-field">
        描述
        <textarea
          className="fy-control-textarea fy-prompts-editor-description"
          aria-label="描述"
          rows={2}
          value={description}
          disabled={busy}
          onChange={onDraftChange("description")}
        />
      </label>
    </div>
  );
}

function PromptEditorPane({
  originRef,
  appLabel,
  busy,
  editor,
  enabled,
  liveError,
  livePending,
  liveValue,
  onCloseNew,
  onDelete,
  onDraftChange,
  onSave,
  onSaveAndEnable,
  onToggle,
}: {
  originRef?: DialogOriginRef;
  appLabel: string;
  busy: boolean;
  editor: EditorState;
  enabled: boolean;
  liveError: unknown;
  livePending: boolean;
  liveValue: string | null | undefined;
  onCloseNew: () => void;
  onDelete?: () => void;
  onDraftChange: (
    field: keyof PromptDraft,
  ) => (event: ChangeEvent<HTMLInputElement | HTMLTextAreaElement>) => void;
  onSave: (event: FormEvent<HTMLFormElement>) => void;
  onSaveAndEnable?: () => void;
  onToggle?: (enabled: boolean) => void;
}) {
  const title =
    editor.mode === "new"
      ? `新建 ${appLabel} 提示词`
      : (editor.prompt?.name ?? "提示词");

  return (
    <section
      className="fy-feature-panel fy-prompts-editor-pane"
      aria-label="提示词详情"
    >
      <form
        id="fy-prompts-editor-form"
        className="fy-prompts-editor-form"
        onSubmit={onSave}
      >
        <header className="fy-prompts-editor-head">
          <div className="fy-prompts-editor-header-info">
            <div className="fy-prompts-editor-title-row">
              <h2 title={title}>{title}</h2>
              {editor.mode === "edit" && enabled && (
                <Badge tone="accent">已启用</Badge>
              )}
            </div>
            {editor.prompt && onToggle ? (
              <div className="fy-prompts-editor-toggle-row">
                <Switch
                  checked={enabled}
                  disabled={busy}
                  label={`${enabled ? "停用" : "启用"}${editor.prompt.name}`}
                  onCheckedChange={onToggle}
                />
              </div>
            ) : null}
            <div className="fy-prompts-editor-meta">
              {appLabel} ·{" "}
              {editor.mode === "new"
                ? "未保存草稿"
                : `更新于 ${formatTimestamp(editor.prompt?.updatedAt)}`}
            </div>
          </div>
          <div className="fy-feature-actions fy-prompts-editor-actions">
            {editor.mode === "new" && onSaveAndEnable ? (
              <Button
                className="fy-control-button-primary"
                disabled={busy || !editor.draft.name.trim()}
                onClick={onSaveAndEnable}
                type="button"
              >
                {busy ? "保存中…" : "保存并启用"}
              </Button>
            ) : null}
            <Button
              className={
                editor.mode === "new" && onSaveAndEnable
                  ? undefined
                  : "fy-control-button-primary"
              }
              disabled={busy || !editor.draft.name.trim()}
              type="submit"
            >
              {busy ? "保存中…" : "保存"}
            </Button>
            {editor.mode === "new" ? (
              <Button
                dialogOriginRef={originRef}
                disabled={busy}
                onClick={onCloseNew}
                type="button"
              >
                取消
              </Button>
            ) : (
              <Button
                className="fy-control-button-danger"
                disabled={busy}
                onClick={onDelete}
                dialogOriginRef={originRef}
                type="button"
              >
                删除
              </Button>
            )}
          </div>
        </header>
        <PromptIdentityFields
          autoFocusName={editor.mode === "new"}
          busy={busy}
          description={editor.draft.description}
          name={editor.draft.name}
          onDraftChange={onDraftChange}
        />
        <label className="fy-control-field fy-prompts-editor-content-field">
          内容
          <textarea
            className="fy-control-textarea fy-prompts-editor-content"
            aria-label="内容"
            value={editor.draft.content}
            disabled={busy}
            spellCheck={false}
            onChange={onDraftChange("content")}
          />
        </label>
      </form>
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
