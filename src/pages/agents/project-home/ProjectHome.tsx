import {
  useCallback,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type FormEvent,
} from "react";

import { getAgentBrand } from "../../../shared/assets/agents";
import type { AgentCatalogId } from "../../../shared/features/directory";
import { isNativeOnlyError } from "../../../shared/features/helpers";
import {
  agentDisplayName,
  canRemoveProjectOutcomeIndex,
  countCompletedOutcomes,
  countUnicodeChars,
  countUnknownOutcomes,
  filterProjectOutcomes,
  formatLocalDateTime,
  hasControlChar,
  hasValidProjectIdentity,
  isCompletedOutcome,
  isProjectHomeCancelledError,
  isProjectHomeExportNotWrittenError,
  isProjectHomeInvalidReceiptError,
  isProjectHomeStaleError,
  isUnreviewedUnknownOutcome,
  isValidProjectHistoryPage,
  localCalendarDayKey,
  parseExportHistoryReceipt,
  parseProjectOutcomeContent,
  PROJECT_HOME_LIMITS,
  PROJECT_ITEM_KIND_LABELS,
  PROJECT_NAME_MAX_LENGTH,
  PROJECT_NEXT_STEP_MAX_LENGTH,
  PROJECT_NEXT_STEP_MIN_LENGTH,
  PROJECT_OUTCOME_STAGE_META,
  PROJECT_OUTCOME_STAGES,
  PROJECT_SEAT_STATUS_META,
  resolveConfirmedCompletedOutcome,
  verifyCreateProjectReadback,
  verifyRemoveIndexReadback,
  verifySaveNextStepReadback,
  verifySelectProjectReadback,
  type ProjectDetail,
  type ProjectHomePort,
  type ProjectHomeView,
  type ProjectOutcomeItem,
  type ProjectOutcomeStage,
  type ProjectPendingItem,
  type ProjectSeat,
  type RemoveProjectIndexRequest,
  type SaveProjectNextStepRequest,
} from "../../../shared/features/project-home";
import { useFrontendReady } from "../../../shared/platform/useFrontendReady";
import { Button, PressableButton } from "../../../shared/ui/Button";
import { BrandIconFrame } from "../../../shared/ui/catalog";
import { ConfirmDialog, Dialog } from "../../../shared/ui/Dialog";
import type { DialogOriginRef } from "../../../shared/ui/dialogOrigin";
import { FeatureSearch } from "../../../shared/ui/FeatureSearch";
import { PersistentSurface } from "../../../shared/ui/PersistentSurface";
import {
  Badge,
  EmptyState,
  InlineNotice,
  Input,
  Spinner,
} from "../../../shared/ui/primitives";
import type { WorkbenchHandoffPort } from "../handoff";
import { SeatDrawer } from "./SeatDrawer";

import "./ProjectHome.css";

export interface ProjectHomeProps {
  port: ProjectHomePort;
  active?: boolean;
  protectDraft?: boolean;
  onView?: (view: ProjectHomeView) => void;
  onSeatSettings?: (agentId: AgentCatalogId) => void;
  handoff?: WorkbenchHandoffPort;
  onHandoff?: (projectId: string, seatId: string) => void;
  onReviewTask?: (requestId: string) => void;
  onReviewRewrite?: (requestId: string) => void;
}

interface FeedbackMessage {
  tone: "info" | "warning" | "error";
  text: string;
}

interface SummaryCorrection {
  projectId: string;
  revision: string;
  nextStep: string;
}

interface CorrectionEditorState {
  projectId: string;
  revision: string;
  draft: string;
}

interface PendingRemoveTarget {
  projectId: string;
  revision: string;
  item: ProjectOutcomeItem;
}

interface SelectedSeatTarget {
  projectId: string;
  seatId: string;
}

interface OutcomeViewerState {
  projectId: string;
  revision: string;
  itemId: string;
  title: string;
  outputText: string;
}

interface UnverifiedExportState {
  projectId: string;
  kind: "pending_verification" | "invalid_receipt";
}

type PendingResolution =
  | { kind: "seat"; seat: ProjectSeat }
  | { kind: "open_item"; item: ProjectOutcomeItem }
  | { kind: "review_task"; item: ProjectOutcomeItem; requestId: string }
  | { kind: "review_rewrite"; item: ProjectOutcomeItem; requestId: string }
  | { kind: "locate_item"; item: ProjectOutcomeItem }
  | { kind: "unreachable"; label: string; tone: "warning" | "neutral" };

let nextPortKey = 1;
const portKeys = new WeakMap<ProjectHomePort, number>();

function getPortKey(port: ProjectHomePort): number {
  let key = portKeys.get(port);
  if (key === undefined) {
    key = nextPortKey;
    nextPortKey += 1;
    portKeys.set(port, key);
  }
  return key;
}

function isEditableOrDialogContext(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  if (
    target.isContentEditable ||
    target.closest(
      'input, textarea, select, [contenteditable=""], [contenteditable="true"]',
    )
  ) {
    return true;
  }
  return Boolean(target.closest('[role="dialog"], [role="alertdialog"]'));
}

function safeActionError(error: unknown, fallback: string): string {
  if (isNativeOnlyError(error)) {
    return "此功能仅在 FyAgent 桌面应用中可用。";
  }
  return fallback;
}

function resolvePendingTarget(
  pending: ProjectPendingItem,
  current: ProjectDetail,
  reviewCallbacks?: {
    onReviewTask?: (requestId: string) => void;
    onReviewRewrite?: (requestId: string) => void;
  },
): PendingResolution {
  if (pending.seatId) {
    const seat = current.seats.find((entry) => entry.id === pending.seatId);
    if (seat) {
      return { kind: "seat", seat };
    }
  }
  if (pending.itemId) {
    const item = current.items.find((entry) => entry.id === pending.itemId);
    if (item) {
      const isCodexOrUnspecified =
        (pending.agentId === undefined ||
          pending.agentId === null ||
          pending.agentId === "codex") &&
        (item.agentId === undefined ||
          item.agentId === null ||
          item.agentId === "codex");
      if (
        isCodexOrUnspecified &&
        isUnreviewedUnknownOutcome(item) &&
        item.openable === false &&
        item.fileState !== "missing"
      ) {
        if (item.taskLabel === "工作台任务" && reviewCallbacks?.onReviewTask) {
          return { kind: "review_task", item, requestId: item.id };
        }
        if (item.taskLabel === "选区改写" && reviewCallbacks?.onReviewRewrite) {
          return { kind: "review_rewrite", item, requestId: item.id };
        }
      }
      const canOpen = item.fileState !== "missing" && item.openable !== false;
      return canOpen
        ? { kind: "open_item", item }
        : { kind: "locate_item", item };
    }
  }
  if (pending.seatId && pending.itemId) {
    return { kind: "unreachable", label: "关联目标不可达", tone: "warning" };
  }
  if (pending.seatId) {
    return { kind: "unreachable", label: "关联席位不可达", tone: "warning" };
  }
  if (pending.itemId) {
    return { kind: "unreachable", label: "关联记录不可达", tone: "warning" };
  }
  return { kind: "unreachable", label: "未关联可跳转目标", tone: "neutral" };
}

function buildEntryHint(
  title: string,
  atMs: number,
  duplicateCount: number,
): string {
  if (duplicateCount > 1) {
    return `${title}（${formatLocalDateTime(atMs)}）`;
  }
  return title;
}

export function ProjectHome(props: ProjectHomeProps) {
  // Keying by port identity tears down the entire old workspace scope atomically
  // whenever the host port changes, preventing any cross-port residue or late writes.
  return <ProjectHomeWorkspace key={getPortKey(props.port)} {...props} />;
}

function ProjectHomeWorkspace({
  port,
  active = true,
  protectDraft = false,
  onView,
  onSeatSettings,
  onHandoff,
  handoff,
  onReviewTask,
  onReviewRewrite,
}: ProjectHomeProps) {
  const rootRef = useRef<HTMLDivElement>(null);
  const searchInputId = useId();
  const createInputId = useId();
  const correctionInputId = useId();

  const seatOriginRef = useRef<HTMLElement | null>(null) as DialogOriginRef;
  const removeOriginRef = useRef<HTMLElement | null>(null) as DialogOriginRef;
  const outcomeOriginRef = useRef<HTMLElement | null>(null) as DialogOriginRef;
  const onViewRef = useRef(onView);

  const mountedRef = useRef(true);
  const hasLoadedRef = useRef(false);
  const wasActiveRef = useRef(false);

  // Independent concurrency & scope tokens so no operation's finally can unlock another.
  const viewRequestIdRef = useRef(0);
  const scopeEpochRef = useRef(0);
  const createTokenRef = useRef(0);
  const removeTokenRef = useRef(0);
  const saveNextStepTokenRef = useRef(0);
  const exportTokenRef = useRef(0);
  const openTokenRef = useRef(0);
  const pageTokenRef = useRef(0);

  const switchingProjectIdRef = useRef<string | null>(null);
  const isRefreshingRef = useRef(false);
  const isPagingRef = useRef(false);
  const isCreatingRef = useRef(false);
  const isRemovingRef = useRef(false);
  const isSavingNextStepRef = useRef(false);
  const isExportingRef = useRef(false);
  const needsTargetlessReadRef = useRef(false);
  const activeProjectIdRef = useRef<string | null>(null);
  const currentRevisionRef = useRef<string | null>(null);
  const currentOffsetRef = useRef<number | null>(null);
  const removeTargetRef = useRef<PendingRemoveTarget | null>(null);
  const correctionEditorRef = useRef<CorrectionEditorState | null>(null);

  const [view, setView] = useState<ProjectHomeView | null>(null);
  const [loading, setLoading] = useState(true);
  useFrontendReady(active && !loading);
  const [switchingProjectId, setSwitchingProjectId] = useState<string | null>(
    null,
  );
  const [isRefreshing, setIsRefreshing] = useState(false);
  const [isPaging, setIsPaging] = useState(false);
  const [isCreating, setIsCreating] = useState(false);
  const [isRemoving, setIsRemoving] = useState(false);
  const [isSavingNextStep, setIsSavingNextStep] = useState(false);
  const [isExporting, setIsExporting] = useState(false);
  const [needsTargetlessRead, setNeedsTargetlessRead] = useState(false);
  const exportsInFlight = useRef(new Set<string>());
  const [exportWarnings, setExportWarnings] = useState(
    new Map<string, UnverifiedExportState>(),
  );
  const [openingItemId, setOpeningItemId] = useState<string | null>(null);
  const [feedback, setFeedback] = useState<FeedbackMessage | null>(null);

  const [showCreateForm, setShowCreateForm] = useState(false);
  const [newProjectName, setNewProjectName] = useState("");
  const [createError, setCreateError] = useState<string | null>(null);

  const [selectedSeatTarget, setSelectedSeatTarget] =
    useState<SelectedSeatTarget | null>(null);
  const [removeTarget, setRemoveTarget] = useState<PendingRemoveTarget | null>(
    null,
  );
  const [outcomeViewer, setOutcomeViewer] = useState<OutcomeViewerState | null>(
    null,
  );
  const [locatedItemId, setLocatedItemId] = useState<string | null>(null);

  const [searchQuery, setSearchQuery] = useState("");
  const [agentFilter, setAgentFilter] = useState<AgentCatalogId | "all">("all");
  const [dayFilter, setDayFilter] = useState("");
  const [taskFilter, setTaskFilter] = useState("");
  const [stageFilter, setStageFilter] = useState<ProjectOutcomeStage | "all">(
    "all",
  );

  const [correctionEditor, setCorrectionEditor] =
    useState<CorrectionEditorState | null>(null);
  const [correctionError, setCorrectionError] = useState<string | null>(null);
  const [summaryCorrection, setSummaryCorrection] =
    useState<SummaryCorrection | null>(null);

  const [prevActive, setPrevActive] = useState(active);
  if (prevActive !== active) {
    setPrevActive(active);
    if (!active) {
      setOpeningItemId(null);
      setOutcomeViewer(null);
      setIsPaging(false);
    }
  }

  useEffect(() => {
    onViewRef.current = onView;
  }, [onView]);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const updateNeedsTargetlessRead = useCallback((next: boolean) => {
    needsTargetlessReadRef.current = next;
    setNeedsTargetlessRead(next);
  }, []);

  const updateRemoveTarget = useCallback((next: PendingRemoveTarget | null) => {
    removeTargetRef.current = next;
    setRemoveTarget(next);
  }, []);

  const updateCorrectionEditor = useCallback(
    (next: CorrectionEditorState | null) => {
      correctionEditorRef.current = next;
      setCorrectionEditor(next);
    },
    [],
  );

  const resetProjectScopedUi = useCallback(() => {
    setSelectedSeatTarget(null);
    updateRemoveTarget(null);
    setOutcomeViewer(null);
    setLocatedItemId(null);
    setSearchQuery("");
    setAgentFilter("all");
    setDayFilter("");
    setTaskFilter("");
    setStageFilter("all");
    updateCorrectionEditor(null);
    setCorrectionError(null);
    setSummaryCorrection(null);
    setCreateError(null);
  }, [updateCorrectionEditor, updateRemoveTarget]);

  const applyView = useCallback(
    (nextView: ProjectHomeView) => {
      const prevProjectId = activeProjectIdRef.current;
      const prevRevision = currentRevisionRef.current;
      const prevOffset = currentOffsetRef.current;
      const nextCurrent = nextView.current;
      const nextProjectId = nextCurrent?.id ?? null;
      const nextRevision = nextCurrent?.revision ?? null;
      const nextOffset = nextView.historyPage?.offset ?? null;
      const projectChanged = nextProjectId !== prevProjectId;
      const revisionChanged =
        !projectChanged &&
        prevRevision !== null &&
        nextRevision !== prevRevision;
      const pageChanged = !projectChanged && prevOffset !== nextOffset;

      updateNeedsTargetlessRead(false);
      activeProjectIdRef.current = nextProjectId;
      currentRevisionRef.current = nextRevision;
      currentOffsetRef.current = nextOffset;

      if (projectChanged) {
        scopeEpochRef.current += 1;
        saveNextStepTokenRef.current += 1;
        exportTokenRef.current += 1;
        openTokenRef.current += 1;
        pageTokenRef.current += 1;
        isPagingRef.current = false;
        isSavingNextStepRef.current = false;
        isExportingRef.current =
          nextProjectId !== null && exportsInFlight.current.has(nextProjectId);
        setIsPaging(false);
        setIsSavingNextStep(false);
        setIsExporting(isExportingRef.current);
        setOpeningItemId(null);
        resetProjectScopedUi();
      } else if (nextCurrent) {
        const validAgents = new Set<AgentCatalogId>();
        for (const seat of nextCurrent.seats) validAgents.add(seat.agentId);
        const validDays = new Set<string>();
        const validTasks = new Set<string>();
        for (const item of nextCurrent.items) {
          if (item.agentId) validAgents.add(item.agentId);
          const dayKey = localCalendarDayKey(item.atMs);
          if (dayKey) validDays.add(dayKey);
          if (item.taskLabel?.trim()) validTasks.add(item.taskLabel);
        }

        setAgentFilter((prev) =>
          prev !== "all" && !validAgents.has(prev) ? "all" : prev,
        );
        setDayFilter((prev) => (prev && !validDays.has(prev) ? "" : prev));
        setTaskFilter((prev) => (prev && !validTasks.has(prev) ? "" : prev));

        if (revisionChanged || pageChanged) {
          openTokenRef.current += 1;
          setOpeningItemId(null);
          setOutcomeViewer(null);
        } else {
          setOutcomeViewer((prev) =>
            prev &&
            (prev.projectId !== nextCurrent.id ||
              prev.revision !== nextCurrent.revision ||
              !nextCurrent.items.some((item) => item.id === prev.itemId))
              ? null
              : prev,
          );
        }

        const boundRemove = removeTargetRef.current;
        const boundMatchedItem = boundRemove
          ? nextCurrent.items.find((item) => item.id === boundRemove.item.id)
          : undefined;
        if (
          boundRemove &&
          (boundRemove.projectId !== nextCurrent.id ||
            boundRemove.revision !== nextCurrent.revision ||
            pageChanged ||
            !boundMatchedItem ||
            !canRemoveProjectOutcomeIndex(boundMatchedItem))
        ) {
          updateRemoveTarget(null);
          if (revisionChanged && !isRemovingRef.current) {
            setFeedback({
              tone: "warning",
              text: "当前项目已更新到新版本，原删除确认已失效，请核对后重新操作。",
            });
          }
        }

        const boundCorrection = correctionEditorRef.current;
        if (
          boundCorrection &&
          (boundCorrection.projectId !== nextCurrent.id ||
            boundCorrection.revision !== nextCurrent.revision)
        ) {
          updateCorrectionEditor(null);
          setCorrectionError(null);
        }

        setSummaryCorrection((prev) =>
          prev &&
          (prev.projectId !== nextCurrent.id ||
            prev.revision !== nextCurrent.revision)
            ? null
            : prev,
        );

        setSelectedSeatTarget((prev) =>
          prev &&
          (prev.projectId !== nextCurrent.id ||
            !nextCurrent.seats.some((seat) => seat.id === prev.seatId))
            ? null
            : prev,
        );

        setLocatedItemId((prev) =>
          prev && !nextCurrent.items.some((item) => item.id === prev)
            ? null
            : prev,
        );
      } else {
        openTokenRef.current += 1;
        setOpeningItemId(null);
        setOutcomeViewer(null);
        updateCorrectionEditor(null);
        setCorrectionError(null);
      }

      setView(nextView);
      setLoading(false);
      onViewRef.current?.(nextView);
    },
    [
      resetProjectScopedUi,
      updateCorrectionEditor,
      updateNeedsTargetlessRead,
      updateRemoveTarget,
    ],
  );

  const loadView = useCallback(
    async (
      projectId: string | undefined,
      kind: "initial" | "refresh" | "reverify",
    ) => {
      if (
        kind !== "initial" &&
        (isCreatingRef.current ||
          isRemovingRef.current ||
          isSavingNextStepRef.current ||
          isExportingRef.current ||
          switchingProjectIdRef.current !== null)
      ) {
        return;
      }
      const reqId = ++viewRequestIdRef.current;
      pageTokenRef.current += 1;
      isPagingRef.current = false;
      setIsPaging(false);
      if (kind !== "initial") {
        isRefreshingRef.current = true;
        setIsRefreshing(true);
      }
      if (kind === "refresh") {
        setFeedback(null);
      }
      try {
        const nextView = await port.read(projectId);
        if (!mountedRef.current || reqId !== viewRequestIdRef.current) return;
        if (
          (nextView.current && !hasValidProjectIdentity(nextView.current)) ||
          (nextView.historyPage !== undefined &&
            (!nextView.current ||
              !isValidProjectHistoryPage(
                nextView.historyPage,
                nextView.current.items.length,
              ) ||
              nextView.historyPage.offset !== 0))
        ) {
          setLoading(false);
          setFeedback({
            tone: "warning",
            text: "读取到的项目数据结构不完整，已保留当前界面，请稍后重试。",
          });
          return;
        }
        if (
          projectId &&
          nextView.current?.id !== projectId &&
          nextView.projects.some((project) => project.id === projectId)
        ) {
          setLoading(false);
          setFeedback({
            tone: "warning",
            text: "读取结果与当前项目不一致，已保留当前界面，请稍后重试。",
          });
          return;
        }
        const wasUnverified = needsTargetlessReadRef.current;
        const prevProjectId = activeProjectIdRef.current;
        applyView(nextView);
        if (wasUnverified) {
          setCreateError(null);
          if (kind === "reverify") {
            setFeedback(null);
          }
          if ((nextView.current?.id ?? null) !== prevProjectId) {
            setShowCreateForm(false);
            setNewProjectName("");
          }
        }
      } catch (error) {
        if (!mountedRef.current || reqId !== viewRequestIdRef.current) return;
        setLoading(false);
        setFeedback({
          tone: "error",
          text: safeActionError(
            error,
            kind === "reverify"
              ? "未能重新核对本地项目数据，请稍后重试。"
              : "未能读取本地项目数据，请稍后重试。",
          ),
        });
      } finally {
        if (
          mountedRef.current &&
          reqId === viewRequestIdRef.current &&
          kind !== "initial"
        ) {
          isRefreshingRef.current = false;
          setIsRefreshing(false);
        }
      }
    },
    [applyView, port],
  );

  useEffect(() => {
    const prevActive = wasActiveRef.current;
    wasActiveRef.current = active;
    if (!active) {
      openTokenRef.current += 1;
      pageTokenRef.current += 1;
      isPagingRef.current = false;
      if (!isRemovingRef.current) {
        updateRemoveTarget(null);
      }
      return;
    }

    if (!hasLoadedRef.current) {
      hasLoadedRef.current = true;
      void loadView(undefined, "initial");
      return;
    }

    if (
      !prevActive &&
      !isCreatingRef.current &&
      !isRemovingRef.current &&
      !isSavingNextStepRef.current &&
      !isExportingRef.current &&
      switchingProjectIdRef.current === null
    ) {
      void loadView(
        needsTargetlessReadRef.current
          ? undefined
          : (activeProjectIdRef.current ?? undefined),
        "reverify",
      );
    }
  }, [active, loadView, updateRemoveTarget]);

  useEffect(() => {
    if (!locatedItemId || !rootRef.current) return;
    const rows = rootRef.current.querySelectorAll<HTMLLIElement>(
      "li[data-outcome-item-id]",
    );
    for (const row of rows) {
      if (row.dataset.outcomeItemId === locatedItemId) {
        row.scrollIntoView?.({ block: "nearest" });
        row.focus({ preventScroll: true });
        break;
      }
    }
  }, [locatedItemId]);

  const current = view?.current ?? null;
  const unverifiedExport = current ? exportWarnings.get(current.id) : undefined;
  const projects = view?.projects ?? [];

  const isSwitching = switchingProjectId !== null;
  const isOperationLocked =
    isSwitching || isCreating || isRemoving || isSavingNextStep;
  const isWorkspaceLocked = isOperationLocked || needsTargetlessRead;
  const isMutationLocked =
    isWorkspaceLocked || isExporting || isRefreshing || isPaging;
  const isRefreshDisabled = isOperationLocked || isExporting || isRefreshing;
  const isProjectLimitReached =
    projects.length >= PROJECT_HOME_LIMITS.maxProjects;

  const rawHistoryPage = view?.historyPage;
  const historyPage = useMemo(() => {
    if (!current || !rawHistoryPage) return null;
    return isValidProjectHistoryPage(rawHistoryPage, current.items.length)
      ? rawHistoryPage
      : null;
  }, [current, rawHistoryPage]);

  const historyPageMeta = useMemo(() => {
    if (!current || !historyPage) return null;
    const currentPage = Math.floor(historyPage.offset / historyPage.limit) + 1;
    const totalPages = Math.ceil(historyPage.total / historyPage.limit);
    const rangeStart = historyPage.offset + 1;
    const rangeEnd = historyPage.offset + current.items.length;
    return {
      currentPage,
      totalPages,
      rangeStart,
      rangeEnd,
      hasPrev: historyPage.offset > 0,
      hasNext: historyPage.offset + historyPage.limit < historyPage.total,
    };
  }, [current, historyPage]);

  const selectedSeat: ProjectSeat | null = useMemo(() => {
    if (!current || !selectedSeatTarget || isWorkspaceLocked) return null;
    if (selectedSeatTarget.projectId !== current.id) return null;
    return (
      current.seats.find((seat) => seat.id === selectedSeatTarget.seatId) ??
      null
    );
  }, [current, isWorkspaceLocked, selectedSeatTarget]);

  const activeRemoveTarget = useMemo(() => {
    if (
      !active ||
      !current ||
      !removeTarget ||
      isSwitching ||
      isPaging ||
      needsTargetlessRead
    )
      return null;
    if (
      removeTarget.projectId !== current.id ||
      removeTarget.revision !== current.revision
    ) {
      return null;
    }
    const matched = current.items.find(
      (item) => item.id === removeTarget.item.id,
    );
    if (!matched || !canRemoveProjectOutcomeIndex(matched)) {
      return null;
    }
    return removeTarget;
  }, [
    active,
    current,
    isPaging,
    isSwitching,
    needsTargetlessRead,
    removeTarget,
  ]);

  const activeCorrectionEditor = useMemo(() => {
    if (
      !current ||
      !correctionEditor ||
      isSwitching ||
      isCreating ||
      isRemoving ||
      needsTargetlessRead
    ) {
      return null;
    }
    if (
      correctionEditor.projectId !== current.id ||
      correctionEditor.revision !== current.revision
    ) {
      return null;
    }
    return correctionEditor;
  }, [
    correctionEditor,
    current,
    isCreating,
    isRemoving,
    isSwitching,
    needsTargetlessRead,
  ]);

  const activeOutcomeViewer = useMemo(() => {
    if (!active || !current || !outcomeViewer || isWorkspaceLocked) return null;
    if (
      outcomeViewer.projectId !== current.id ||
      outcomeViewer.revision !== current.revision
    ) {
      return null;
    }
    if (!current.items.some((item) => item.id === outcomeViewer.itemId)) {
      return null;
    }
    return outcomeViewer;
  }, [active, current, isWorkspaceLocked, outcomeViewer]);

  const hasOpenDialog =
    selectedSeat !== null ||
    activeRemoveTarget !== null ||
    activeOutcomeViewer !== null;

  useEffect(() => {
    if (!active || hasOpenDialog || isSwitching) return;
    const handleKeyDown = (event: KeyboardEvent) => {
      if (
        event.defaultPrevented ||
        event.isComposing ||
        event.repeat ||
        event.ctrlKey ||
        event.metaKey ||
        event.altKey ||
        event.key !== "/"
      ) {
        return;
      }
      if (
        isEditableOrDialogContext(event.target) ||
        isEditableOrDialogContext(document.activeElement)
      ) {
        return;
      }
      if (document.querySelector('[role="dialog"], [role="alertdialog"]')) {
        return;
      }
      const root = rootRef.current;
      const activeElement = document.activeElement;
      if (
        root &&
        activeElement instanceof HTMLElement &&
        activeElement !== document.body &&
        activeElement !== document.documentElement &&
        !root.contains(activeElement)
      ) {
        return;
      }
      const searchElement = document.getElementById(searchInputId);
      if (
        !(searchElement instanceof HTMLInputElement) ||
        searchElement.disabled
      ) {
        return;
      }
      event.preventDefault();
      searchElement.focus();
    };
    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [active, hasOpenDialog, isSwitching, searchInputId]);

  const handleSelectProject = async (projectId: string) => {
    if (protectDraft) return;
    if (
      switchingProjectIdRef.current !== null ||
      isCreatingRef.current ||
      isRemovingRef.current ||
      isSavingNextStepRef.current ||
      needsTargetlessReadRef.current
    ) {
      return;
    }
    const prevProjectId = activeProjectIdRef.current;
    const reqId = ++viewRequestIdRef.current;
    scopeEpochRef.current += 1;
    saveNextStepTokenRef.current += 1;
    exportTokenRef.current += 1;
    openTokenRef.current += 1;
    pageTokenRef.current += 1;

    switchingProjectIdRef.current = projectId;
    setSwitchingProjectId(projectId);
    isRefreshingRef.current = false;
    setIsRefreshing(false);
    isPagingRef.current = false;
    setIsPaging(false);
    isSavingNextStepRef.current = false;
    setIsSavingNextStep(false);
    setOpeningItemId(null);
    setShowCreateForm(false);
    setFeedback(null);
    resetProjectScopedUi();

    try {
      const nextView = await port.select(projectId);
      if (!mountedRef.current || reqId !== viewRequestIdRef.current) return;
      if (!verifySelectProjectReadback(nextView, projectId)) {
        setFeedback({
          tone: "warning",
          text: "切换结果与目标项目不一致，已保留当前界面，请重试。",
        });
        return;
      }
      applyView(nextView);
    } catch (error) {
      if (!mountedRef.current || reqId !== viewRequestIdRef.current) return;
      if (isNativeOnlyError(error)) {
        setFeedback({
          tone: "error",
          text: "此功能仅在 FyAgent 桌面应用中可用。",
        });
        return;
      }
      try {
        const readback = await port.read();
        if (!mountedRef.current || reqId !== viewRequestIdRef.current) return;
        if (readback.current && !hasValidProjectIdentity(readback.current)) {
          updateNeedsTargetlessRead(true);
          setFeedback({
            tone: "warning",
            text: "还不能确定是否已切换，读取到的信息不完整，请点击刷新核对。",
          });
          return;
        }
        if (verifySelectProjectReadback(readback, projectId)) {
          applyView(readback);
          setFeedback({
            tone: "info",
            text: "已重新核对，当前项目已切换。",
          });
          return;
        }
        applyView(readback);
        setFeedback({
          tone: "warning",
          text:
            readback.current?.id === prevProjectId
              ? "未能切换到目标项目，已核对本地记录仍停留在当前项目，你可以重试。"
              : "无法确认是否已切换。已刷新本地项目列表，请核对后再试。",
        });
      } catch {
        if (!mountedRef.current || reqId !== viewRequestIdRef.current) return;
        updateNeedsTargetlessRead(true);
        setFeedback({
          tone: "error",
          text: "还不能确定是否已切换，且未能重新核对本地项目状态，请点击刷新核对。",
        });
      }
    } finally {
      if (mountedRef.current && reqId === viewRequestIdRef.current) {
        switchingProjectIdRef.current = null;
        setSwitchingProjectId(null);
      }
    }
  };

  const handleCreateSubmit = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (protectDraft) return;
    if (
      isCreatingRef.current ||
      isRemovingRef.current ||
      isSavingNextStepRef.current ||
      isExportingRef.current ||
      isRefreshingRef.current ||
      isPagingRef.current ||
      switchingProjectIdRef.current !== null ||
      needsTargetlessReadRef.current
    ) {
      return;
    }
    if (projects.length >= PROJECT_HOME_LIMITS.maxProjects) {
      setCreateError(
        `项目数量已达上限（最多 ${PROJECT_HOME_LIMITS.maxProjects} 个），无法继续新建项目。`,
      );
      return;
    }
    const trimmed = newProjectName.trim();
    if (!trimmed) {
      setCreateError("请输入项目名称。");
      return;
    }
    if (hasControlChar(newProjectName)) {
      setCreateError("项目名称不能包含控制字符，请修改后再试。");
      return;
    }
    if (countUnicodeChars(trimmed) > PROJECT_NAME_MAX_LENGTH) {
      setCreateError(
        `项目名称最多 ${PROJECT_NAME_MAX_LENGTH} 字，请精简后再试。`,
      );
      return;
    }

    const previousProjectIds = new Set(projects.map((project) => project.id));
    const createToken = ++createTokenRef.current;
    const reqId = ++viewRequestIdRef.current;
    scopeEpochRef.current += 1;
    openTokenRef.current += 1;
    isCreatingRef.current = true;
    setIsCreating(true);
    updateRemoveTarget(null);
    setOpeningItemId(null);
    setOutcomeViewer(null);
    setCreateError(null);
    setFeedback(null);

    try {
      const nextView = await port.create(trimmed);
      if (
        !mountedRef.current ||
        createToken !== createTokenRef.current ||
        reqId !== viewRequestIdRef.current
      ) {
        return;
      }
      if (!verifyCreateProjectReadback(nextView, trimmed)) {
        setCreateError("当前显示的项目与刚创建的不一致，请刷新核对后再试。");
        return;
      }
      resetProjectScopedUi();
      setNewProjectName("");
      setShowCreateForm(false);
      applyView(nextView);
    } catch (error) {
      if (
        !mountedRef.current ||
        createToken !== createTokenRef.current ||
        reqId !== viewRequestIdRef.current
      ) {
        return;
      }
      if (isNativeOnlyError(error)) {
        setCreateError("此功能仅在 FyAgent 桌面应用中可用。");
        return;
      }
      try {
        const readback = await port.read();
        if (
          !mountedRef.current ||
          createToken !== createTokenRef.current ||
          reqId !== viewRequestIdRef.current
        ) {
          return;
        }
        if (readback.current && !hasValidProjectIdentity(readback.current)) {
          updateNeedsTargetlessRead(true);
          setCreateError(null);
          setFeedback({
            tone: "warning",
            text: "还不能确定是否已创建，读取到的信息不完整，请点击刷新核对。",
          });
          return;
        }
        if (
          verifyCreateProjectReadback(readback, trimmed) &&
          readback.current &&
          !previousProjectIds.has(readback.current.id)
        ) {
          resetProjectScopedUi();
          setNewProjectName("");
          setShowCreateForm(false);
          applyView(readback);
          setFeedback({
            tone: "info",
            text: "已重新核对，新项目已创建并打开。",
          });
          return;
        }
        if (
          readback.projects.some(
            (project) =>
              !previousProjectIds.has(project.id) &&
              project.name.trim() === trimmed,
          )
        ) {
          setNewProjectName("");
          setShowCreateForm(false);
          setCreateError(null);
          applyView(readback);
          setFeedback({
            tone: "info",
            text: "已重新核对，新建项目已在列表中。",
          });
          return;
        }
        applyView(readback);
        setCreateError(
          readback.projects.length >= PROJECT_HOME_LIMITS.maxProjects
            ? `项目数量已达上限（最多 ${PROJECT_HOME_LIMITS.maxProjects} 个），无法继续新建项目。`
            : "未能创建项目，已核对当前项目列表，请稍后重试。",
        );
      } catch {
        if (
          !mountedRef.current ||
          createToken !== createTokenRef.current ||
          reqId !== viewRequestIdRef.current
        ) {
          return;
        }
        updateNeedsTargetlessRead(true);
        setCreateError(null);
        setFeedback({
          tone: "error",
          text: "还不能确定是否已创建，且未能重新核对本地项目列表，请点击刷新核对。",
        });
      }
    } finally {
      if (mountedRef.current && createToken === createTokenRef.current) {
        isCreatingRef.current = false;
        setIsCreating(false);
      }
    }
  };

  const previousPageButton = useRef<HTMLButtonElement>(null);
  const nextPageButton = useRef<HTMLButtonElement>(null);
  const pageOrigin = useRef<{ id: string; button: HTMLButtonElement } | null>(
    null,
  );
  useEffect(() => {
    const origin = pageOrigin.current;
    if (!origin || isPaging) return;
    pageOrigin.current = null;
    if (
      !active ||
      origin.id !== current?.id ||
      !historyPageMeta ||
      isMutationLocked
    )
      return;
    const focused = document.activeElement;
    if (focused !== document.body && focused !== origin.button) return;
    const button = origin.button.disabled
      ? origin.button === nextPageButton.current
        ? previousPageButton.current
        : nextPageButton.current
      : origin.button;
    if (button?.isConnected && !button.disabled) button.focus();
  }, [active, current?.id, historyPageMeta, isMutationLocked, isPaging]);

  const handleReadHistoryPage = async (targetOffset: number) => {
    if (
      !current ||
      !historyPage ||
      typeof port.readPage !== "function" ||
      isPagingRef.current ||
      isCreatingRef.current ||
      isRemovingRef.current ||
      isSavingNextStepRef.current ||
      isExportingRef.current ||
      isRefreshingRef.current ||
      switchingProjectIdRef.current !== null ||
      needsTargetlessReadRef.current
    ) {
      return;
    }
    if (
      !Number.isSafeInteger(targetOffset) ||
      targetOffset < 0 ||
      targetOffset % historyPage.limit !== 0 ||
      targetOffset >= historyPage.total ||
      targetOffset === historyPage.offset
    ) {
      return;
    }

    const actionProjectId = current.id;
    const actionRevision = current.revision;
    const actionScope = view?.scope;
    const actionTotal = historyPage.total;
    const reqId = ++viewRequestIdRef.current;
    const pageToken = ++pageTokenRef.current;
    const scopeEpoch = scopeEpochRef.current;

    const focused = document.activeElement;
    pageOrigin.current =
      focused instanceof HTMLButtonElement &&
      (focused === previousPageButton.current ||
        focused === nextPageButton.current)
        ? { id: current.id, button: focused }
        : null;
    isPagingRef.current = true;
    setIsPaging(true);
    openTokenRef.current += 1;
    setOpeningItemId(null);
    setOutcomeViewer(null);
    updateRemoveTarget(null);
    setLocatedItemId(null);
    setFeedback(null);

    try {
      const nextView = await port.readPage(targetOffset);
      if (
        !mountedRef.current ||
        reqId !== viewRequestIdRef.current ||
        pageToken !== pageTokenRef.current ||
        scopeEpoch !== scopeEpochRef.current ||
        activeProjectIdRef.current !== actionProjectId ||
        currentRevisionRef.current !== actionRevision ||
        switchingProjectIdRef.current !== null
      ) {
        return;
      }
      if (!nextView.current || !hasValidProjectIdentity(nextView.current)) {
        setFeedback({
          tone: "warning",
          text: "翻页读取返回的数据不完整，已保留当前页，请稍后重试或点击刷新。",
        });
        return;
      }
      if (
        nextView.current.id !== actionProjectId ||
        (actionScope !== undefined && nextView.scope !== actionScope)
      ) {
        setFeedback({
          tone: "warning",
          text: "翻页结果与当前项目不一致，已保留当前页，请点击刷新重新读取。",
        });
        return;
      }
      if (nextView.current.revision !== actionRevision) {
        setFeedback({
          tone: "warning",
          text: "当前项目历史已更新，版本不一致，请点击刷新回到第一页查看最新记录。",
        });
        return;
      }
      if (
        !isValidProjectHistoryPage(
          nextView.historyPage,
          nextView.current.items.length,
        ) ||
        nextView.historyPage.offset !== targetOffset ||
        nextView.historyPage.total !== actionTotal
      ) {
        setFeedback({
          tone: "warning",
          text: "翻页结果与目标页码不一致，已保留当前页，请点击刷新核对。",
        });
        return;
      }
      applyView(nextView);
    } catch (error) {
      if (
        !mountedRef.current ||
        reqId !== viewRequestIdRef.current ||
        pageToken !== pageTokenRef.current ||
        scopeEpoch !== scopeEpochRef.current ||
        activeProjectIdRef.current !== actionProjectId ||
        currentRevisionRef.current !== actionRevision ||
        switchingProjectIdRef.current !== null
      ) {
        return;
      }
      if (isProjectHomeStaleError(error)) {
        setFeedback({
          tone: "warning",
          text: "当前项目历史已更新，版本不一致，请点击刷新回到第一页查看最新记录。",
        });
        return;
      }
      setFeedback({
        tone: "error",
        text: safeActionError(
          error,
          "未能读取目标历史页，已保留当前页，请稍后重试或点击刷新。",
        ),
      });
    } finally {
      if (mountedRef.current && pageToken === pageTokenRef.current) {
        isPagingRef.current = false;
        setIsPaging(false);
      }
    }
  };

  const handleOpenItem = async (item: ProjectOutcomeItem) => {
    if (
      !current ||
      isPagingRef.current ||
      isCreatingRef.current ||
      isRemovingRef.current ||
      isSavingNextStepRef.current ||
      switchingProjectIdRef.current !== null ||
      needsTargetlessReadRef.current ||
      item.fileState === "missing" ||
      item.openable === false
    ) {
      return;
    }
    if (!current.items.some((entry) => entry.id === item.id)) {
      return;
    }
    const actionProjectId = current.id;
    const actionRevision = current.revision;
    const actionItemId = item.id;
    const actionItemTitle = item.title;
    const scopeEpoch = scopeEpochRef.current;
    const openToken = ++openTokenRef.current;
    setOutcomeViewer(null);
    setOpeningItemId(actionItemId);
    setFeedback(null);
    try {
      const outcome: unknown = await port.openItem(
        actionProjectId,
        actionItemId,
      );
      if (
        !mountedRef.current ||
        openToken !== openTokenRef.current ||
        scopeEpoch !== scopeEpochRef.current ||
        activeProjectIdRef.current !== actionProjectId ||
        currentRevisionRef.current !== actionRevision ||
        switchingProjectIdRef.current !== null
      ) {
        return;
      }
      if (outcome !== undefined) {
        const parsed = parseProjectOutcomeContent(
          outcome,
          actionProjectId,
          actionItemId,
        );
        if (!parsed) {
          setFeedback({
            tone: "error",
            text: "读取到的成果正文无效，无法展示，请稍后重试。",
          });
          return;
        }
        setOutcomeViewer({
          projectId: parsed.projectId,
          revision: actionRevision,
          itemId: parsed.itemId,
          title: actionItemTitle,
          outputText: parsed.outputText,
        });
      }
    } catch (error) {
      if (
        !mountedRef.current ||
        openToken !== openTokenRef.current ||
        scopeEpoch !== scopeEpochRef.current ||
        activeProjectIdRef.current !== actionProjectId ||
        currentRevisionRef.current !== actionRevision ||
        switchingProjectIdRef.current !== null
      ) {
        return;
      }
      setFeedback({
        tone: "error",
        text: safeActionError(
          error,
          "未能打开该原成果，请确认原文件位置后重试。",
        ),
      });
    } finally {
      if (mountedRef.current && openToken === openTokenRef.current) {
        setOpeningItemId(null);
      }
    }
  };

  const verifyRemovedViaReadback = async (
    request: RemoveProjectIndexRequest,
    removeToken: number,
    scopeEpoch: number,
    reason: "dropped_receipt" | "mismatch",
    wasTruncatedOrPaged: boolean,
  ) => {
    try {
      const readback = await port.read();
      if (
        !mountedRef.current ||
        removeToken !== removeTokenRef.current ||
        scopeEpoch !== scopeEpochRef.current
      ) {
        return;
      }
      if (
        (readback.current && !hasValidProjectIdentity(readback.current)) ||
        (readback.historyPage !== undefined &&
          (!readback.current ||
            !isValidProjectHistoryPage(
              readback.historyPage,
              readback.current.items.length,
            ) ||
            readback.historyPage.offset !== 0))
      ) {
        setFeedback({
          tone: "warning",
          text: "项目信息不完整，无法确认记录是否已移除，请刷新核对。",
        });
        return;
      }
      const isSameValidProject = Boolean(
        readback.current && readback.current.id === request.projectId,
      );
      if (
        isSameValidProject &&
        readback.current?.items.some((entry) => entry.id === request.itemId)
      ) {
        applyView(readback);
        setFeedback({
          tone: "warning",
          text:
            reason === "dropped_receipt"
              ? "重新读取当前项目后，该条记录仍在列表中，请核对后重试。"
              : "无法确认索引是否已删除。请先核对当前记录，再决定是否重试。",
        });
        return;
      }
      const isReadbackTruncatedOrPaged = Boolean(
        wasTruncatedOrPaged ||
          readback.historyTruncated === true ||
          readback.historyPage !== undefined,
      );
      if (isSameValidProject && isReadbackTruncatedOrPaged) {
        applyView(readback);
        setFeedback({
          tone: "warning",
          text: "无法确认是否移除，请查历史记录。",
        });
        return;
      }
      if (
        verifyRemoveIndexReadback(readback, request, {
          wasTruncatedOrPaged,
        })
      ) {
        applyView(readback);
        setFeedback({
          tone: "info",
          text:
            reason === "dropped_receipt"
              ? "已重新读取当前项目，确认该条记录已移除，磁盘原文件未受影响。"
              : "返回结果异常，已重新读取当前项目并确认该条索引已移除，磁盘原文件未受影响。",
        });
        return;
      }
      setFeedback({
        tone: "warning",
        text: "未能获取该项目的最新记录，无法确认是否已移除，请刷新核对。",
      });
    } catch {
      if (
        !mountedRef.current ||
        removeToken !== removeTokenRef.current ||
        scopeEpoch !== scopeEpochRef.current
      ) {
        return;
      }
      setFeedback({
        tone: "error",
        text: "未能重新读取当前项目，无法确认记录是否已移除，请刷新核对后再试。",
      });
    }
  };

  const handleRequestRemoveIndex = (item: ProjectOutcomeItem) => {
    if (
      !current ||
      !canRemoveProjectOutcomeIndex(item) ||
      isPagingRef.current ||
      isCreatingRef.current ||
      isRemovingRef.current ||
      isSavingNextStepRef.current ||
      isExportingRef.current ||
      isRefreshingRef.current ||
      switchingProjectIdRef.current !== null ||
      needsTargetlessReadRef.current
    ) {
      return;
    }
    updateRemoveTarget({
      projectId: current.id,
      revision: current.revision,
      item,
    });
  };

  const handleConfirmRemoveIndex = async () => {
    const target = removeTargetRef.current;
    if (
      !current ||
      !target ||
      isPagingRef.current ||
      isCreatingRef.current ||
      isRemovingRef.current ||
      isSavingNextStepRef.current ||
      isExportingRef.current ||
      switchingProjectIdRef.current !== null ||
      needsTargetlessReadRef.current
    ) {
      return;
    }
    if (isRefreshingRef.current) {
      setFeedback({
        tone: "warning",
        text: "正在重新核对当前项目版本，请稍后再确认。",
      });
      return;
    }
    const latestTargetItem = current.items.find(
      (entry) => entry.id === target.item.id,
    );
    if (
      current.id !== target.projectId ||
      current.revision !== target.revision ||
      !latestTargetItem ||
      !canRemoveProjectOutcomeIndex(latestTargetItem)
    ) {
      updateRemoveTarget(null);
      setFeedback({
        tone: "warning",
        text: "当前项目已更新，原删除确认已失效，请核对后重新操作。",
      });
      return;
    }

    const request: RemoveProjectIndexRequest = {
      projectId: target.projectId,
      itemId: target.item.id,
      revision: target.revision,
    };
    const wasTruncatedOrPaged = Boolean(
      view?.historyTruncated === true || view?.historyPage !== undefined,
    );
    const removeToken = ++removeTokenRef.current;
    const scopeEpoch = scopeEpochRef.current;
    isRemovingRef.current = true;
    setIsRemoving(true);
    setFeedback(null);

    try {
      const nextView = await port.removeIndex(request);
      if (
        !mountedRef.current ||
        removeToken !== removeTokenRef.current ||
        scopeEpoch !== scopeEpochRef.current
      ) {
        return;
      }
      updateRemoveTarget(null);

      // Verify same project, new revision, and removedItemId/single-page rules BEFORE applyView!
      if (
        verifyRemoveIndexReadback(nextView, request, { wasTruncatedOrPaged })
      ) {
        applyView(nextView);
        setFeedback({
          tone: "info",
          text: "已删除该条索引，磁盘原文件未受影响。",
        });
        return;
      }

      const isSameValidProject =
        hasValidProjectIdentity(nextView.current) &&
        nextView.current.id === request.projectId;
      const itemStillPresent = Boolean(
        isSameValidProject &&
          nextView.current?.items.some((entry) => entry.id === request.itemId),
      );
      if (isSameValidProject && itemStillPresent && nextView.current) {
        if (nextView.current.revision !== request.revision) {
          applyView(nextView);
        }
        setFeedback({
          tone: "warning",
          text: "无法确认索引是否已删除。请先核对当前记录，再决定是否重试。",
        });
        return;
      }

      // Wrong project, invalid identity, missing/mismatched removedItemId, or same-revision missing row:
      // NEVER applyView the unverified response; read back via targetless read().
      await verifyRemovedViaReadback(
        request,
        removeToken,
        scopeEpoch,
        "mismatch",
        wasTruncatedOrPaged,
      );
    } catch (error) {
      if (
        !mountedRef.current ||
        removeToken !== removeTokenRef.current ||
        scopeEpoch !== scopeEpochRef.current
      ) {
        return;
      }
      updateRemoveTarget(null);
      if (isNativeOnlyError(error)) {
        setFeedback({
          tone: "error",
          text: "此功能仅在 FyAgent 桌面应用中可用。",
        });
        return;
      }
      await verifyRemovedViaReadback(
        request,
        removeToken,
        scopeEpoch,
        "dropped_receipt",
        wasTruncatedOrPaged,
      );
    } finally {
      if (mountedRef.current && removeToken === removeTokenRef.current) {
        isRemovingRef.current = false;
        setIsRemoving(false);
      }
    }
  };

  const handleExportHistory = async () => {
    if (
      !current ||
      isExportingRef.current ||
      isPagingRef.current ||
      isCreatingRef.current ||
      isRemovingRef.current ||
      isSavingNextStepRef.current ||
      isRefreshingRef.current ||
      switchingProjectIdRef.current !== null ||
      needsTargetlessReadRef.current
    ) {
      return;
    }
    const actionProjectId = current.id;
    const scopeEpoch = scopeEpochRef.current;
    const exportToken = ++exportTokenRef.current;
    if (exportsInFlight.current.has(actionProjectId)) return;
    exportsInFlight.current.add(actionProjectId);
    isExportingRef.current = true;
    setIsExporting(true);
    setFeedback(null);
    // The native save dialog may outlive a switch attempt. Keep an uncertain
    // outcome on its originating project, even if the switch failed or the
    // user returned before the dialog finished. Never post notices across tabs.
    const currentAction = () =>
      mountedRef.current &&
      exportToken === exportTokenRef.current &&
      scopeEpoch === scopeEpochRef.current &&
      activeProjectIdRef.current === actionProjectId &&
      switchingProjectIdRef.current === null;
    const remember = (kind: UnverifiedExportState["kind"] | null) => {
      if (!mountedRef.current) return;
      setExportWarnings((previous) => {
        const next = new Map(previous);
        if (kind)
          next.set(actionProjectId, { projectId: actionProjectId, kind });
        else next.delete(actionProjectId);
        return next;
      });
    };
    try {
      const outcome: unknown = await port.exportHistory(actionProjectId);
      const receiptKind = parseExportHistoryReceipt(outcome, actionProjectId);
      if (receiptKind === "invalid") {
        remember("invalid_receipt");
        return;
      }
      if (receiptKind === "cancelled") {
        if (currentAction())
          setFeedback({ tone: "info", text: "已取消导出。" });
        return;
      }
      remember(null);
      if (currentAction())
        setFeedback({ tone: "info", text: "本地历史已导出。" });
    } catch (error) {
      if (isProjectHomeCancelledError(error)) {
        if (currentAction())
          setFeedback({ tone: "info", text: "已取消导出。" });
      } else if (isNativeOnlyError(error)) {
        if (currentAction())
          setFeedback({
            tone: "error",
            text: "此功能仅在 FyAgent 桌面应用中可用。",
          });
      } else if (isProjectHomeExportNotWrittenError(error)) {
        if (currentAction())
          setFeedback({
            tone: "error",
            text: "未能导出本地历史，未写入目标文件，请稍后重试。",
          });
      } else {
        remember(
          isProjectHomeInvalidReceiptError(error)
            ? "invalid_receipt"
            : "pending_verification",
        );
      }
    } finally {
      exportsInFlight.current.delete(actionProjectId);
      if (
        mountedRef.current &&
        activeProjectIdRef.current === actionProjectId
      ) {
        isExportingRef.current = false;
        setIsExporting(false);
      }
    }
  };

  const completedCount = useMemo(
    () => (current ? countCompletedOutcomes(current.items) : 0),
    [current],
  );
  const unknownCount = useMemo(
    () => (current ? countUnknownOutcomes(current.items) : 0),
    [current],
  );

  const pendingTotal = useMemo(() => {
    if (!current) return 0;
    if (current.pendingItems) return current.pendingItems.length;
    if (typeof current.resume?.pendingCount === "number") {
      return current.resume.pendingCount;
    }
    return current.seats.reduce(
      (total, seat) => total + (seat.pendingCount ?? 0),
      0,
    );
  }, [current]);

  const availableAgents = useMemo(() => {
    if (!current) return [];
    const ids = new Set<AgentCatalogId>();
    for (const seat of current.seats) ids.add(seat.agentId);
    for (const item of current.items) {
      if (item.agentId) ids.add(item.agentId);
    }
    return Array.from(ids);
  }, [current]);

  const availableDays = useMemo(() => {
    if (!current) return [];
    const days = new Set<string>();
    for (const item of current.items) {
      const key = localCalendarDayKey(item.atMs);
      if (key) days.add(key);
    }
    return Array.from(days).sort((a, b) => b.localeCompare(a));
  }, [current]);

  const availableTasks = useMemo(() => {
    if (!current) return [];
    const tasks = new Set<string>();
    for (const item of current.items) {
      if (item.taskLabel?.trim()) tasks.add(item.taskLabel);
    }
    return Array.from(tasks);
  }, [current]);

  const filteredItems = useMemo(() => {
    if (!current) return [];
    return filterProjectOutcomes(current.items, {
      query: searchQuery,
      agentId: agentFilter,
      dayKey: dayFilter,
      taskLabel: taskFilter,
      stage: stageFilter,
    });
  }, [agentFilter, current, dayFilter, searchQuery, stageFilter, taskFilter]);

  const outcomeTitleCounts = useMemo(() => {
    const counts = new Map<string, number>();
    for (const item of filteredItems) {
      counts.set(item.title, (counts.get(item.title) ?? 0) + 1);
    }
    return counts;
  }, [filteredItems]);

  const pendingTitleCounts = useMemo(() => {
    const counts = new Map<string, number>();
    if (!current?.pendingItems) return counts;
    for (const pending of current.pendingItems) {
      counts.set(pending.title, (counts.get(pending.title) ?? 0) + 1);
    }
    return counts;
  }, [current]);

  const hasActiveFilter = Boolean(
    searchQuery.trim() ||
      agentFilter !== "all" ||
      dayFilter ||
      taskFilter ||
      stageFilter !== "all",
  );

  const resetFilters = () => {
    setSearchQuery("");
    setAgentFilter("all");
    setDayFilter("");
    setTaskFilter("");
    setStageFilter("all");
  };

  const resumeCompletedItem = useMemo(
    () =>
      current
        ? resolveConfirmedCompletedOutcome(current, {
            paged: historyPage !== null,
          })
        : null,
    [current, historyPage],
  );
  const resumeOffPageNativeTitle = useMemo(() => {
    if (
      !current ||
      !historyPage ||
      resumeCompletedItem ||
      current.resume?.source !== "native" ||
      current.resume.lastCompletedItemId !== null
    ) {
      return null;
    }
    return current.resume.lastCompletedTitle?.trim() || null;
  }, [current, historyPage, resumeCompletedItem]);
  const resumeCompletedTitle = useMemo(() => {
    if (resumeCompletedItem) return resumeCompletedItem.title;
    if (resumeOffPageNativeTitle) return resumeOffPageNativeTitle;
    if (
      current &&
      historyPage &&
      current.resume?.source === "native" &&
      current.resume.lastCompletedItemId === null
    ) {
      return current.items.some(isCompletedOutcome)
        ? "最新已完成成果不在当前历史页"
        : "当前页暂无最新确认成果";
    }
    return null;
  }, [current, historyPage, resumeCompletedItem, resumeOffPageNativeTitle]);

  const activeCorrection =
    current &&
    summaryCorrection &&
    summaryCorrection.projectId === current.id &&
    summaryCorrection.revision === current.revision
      ? summaryCorrection.nextStep
      : null;

  const displayedNextStep =
    activeCorrection ?? current?.resume?.nextStep ?? null;

  const handlePendingAction = (pending: ProjectPendingItem) => {
    if (
      !current ||
      isPagingRef.current ||
      isCreatingRef.current ||
      isRemovingRef.current ||
      isSavingNextStepRef.current ||
      switchingProjectIdRef.current !== null ||
      needsTargetlessReadRef.current
    ) {
      return;
    }
    const resolution = resolvePendingTarget(pending, current, {
      onReviewTask,
      onReviewRewrite,
    });
    if (resolution.kind === "seat") {
      setSelectedSeatTarget({
        projectId: current.id,
        seatId: resolution.seat.id,
      });
      return;
    }
    if (resolution.kind === "open_item") {
      void handleOpenItem(resolution.item);
      return;
    }
    if (resolution.kind === "review_task") {
      onReviewTask?.(resolution.requestId);
      return;
    }
    if (resolution.kind === "review_rewrite") {
      onReviewRewrite?.(resolution.requestId);
      return;
    }
    if (resolution.kind === "locate_item") {
      if (!filteredItems.some((entry) => entry.id === resolution.item.id)) {
        resetFilters();
      }
      setLocatedItemId(resolution.item.id);
      setFeedback({
        tone: "info",
        text:
          resolution.item.fileState === "missing"
            ? `已在本地成果列表中定位「${resolution.item.title}」，原文件已缺失，仅保留本地记录。`
            : isUnreviewedUnknownOutcome(resolution.item)
              ? `已在本地成果列表中定位「${resolution.item.title}」，该条请求结果尚未核实，请先核对服务记录。`
              : resolution.item.stage === "unknown" &&
                  resolution.item.manuallyReviewed === true
                ? `已在本地成果列表中定位「${resolution.item.title}」，已人工核对这条记录，但仍无法确认任务是否完成。`
                : `已在本地成果列表中定位「${resolution.item.title}」，该条记录暂不支持直接查看正文。`,
      });
      return;
    }
    setFeedback({
      tone: "warning",
      text: "该待处理事项关联的目标当前不可达，请刷新核对。",
    });
  };

  const handleOpenSeatDrawer = (seat: ProjectSeat) => {
    if (
      !current ||
      isPagingRef.current ||
      isCreatingRef.current ||
      isRemovingRef.current ||
      isSavingNextStepRef.current ||
      switchingProjectIdRef.current !== null ||
      needsTargetlessReadRef.current
    ) {
      return;
    }
    setSelectedSeatTarget({ projectId: current.id, seatId: seat.id });
  };

  const handleStartCorrection = () => {
    if (
      !current ||
      isPagingRef.current ||
      isCreatingRef.current ||
      isRemovingRef.current ||
      isSavingNextStepRef.current ||
      isExportingRef.current ||
      isRefreshingRef.current ||
      switchingProjectIdRef.current !== null ||
      needsTargetlessReadRef.current
    ) {
      return;
    }
    setCorrectionError(null);
    updateCorrectionEditor({
      projectId: current.id,
      revision: current.revision,
      draft: displayedNextStep ?? "",
    });
  };

  const handleSubmitCorrection = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    const editor = correctionEditorRef.current;
    if (
      !current ||
      !editor ||
      isPagingRef.current ||
      isCreatingRef.current ||
      isRemovingRef.current ||
      isSavingNextStepRef.current ||
      isExportingRef.current ||
      isRefreshingRef.current ||
      switchingProjectIdRef.current !== null ||
      needsTargetlessReadRef.current
    ) {
      return;
    }
    if (
      editor.projectId !== current.id ||
      editor.revision !== current.revision
    ) {
      updateCorrectionEditor(null);
      setCorrectionError(null);
      setFeedback({
        tone: "warning",
        text: "当前项目已更新，原摘要更正草稿已失效，请重新核对。",
      });
      return;
    }

    const nextText = editor.draft.trim();
    const charCount = countUnicodeChars(nextText);
    if (charCount < PROJECT_NEXT_STEP_MIN_LENGTH) {
      setCorrectionError("请输入下一步内容（1–400 字）。");
      return;
    }
    if (charCount > PROJECT_NEXT_STEP_MAX_LENGTH) {
      setCorrectionError("下一步内容最多 400 字，请精简后再试。");
      return;
    }
    if (nextText.includes("\0")) {
      setCorrectionError("下一步内容包含无效字符，请修改后再试。");
      return;
    }

    // Legacy mock port without real saveNextStep: local view correction only, never claim saved.
    if (typeof port.saveNextStep !== "function") {
      setCorrectionError(null);
      setSummaryCorrection({
        projectId: editor.projectId,
        revision: editor.revision,
        nextStep: nextText,
      });
      updateCorrectionEditor(null);
      return;
    }

    const request: SaveProjectNextStepRequest = {
      projectId: editor.projectId,
      nextStep: nextText,
      revision: editor.revision,
    };
    const previousCurrent = current;
    const saveToken = ++saveNextStepTokenRef.current;
    const scopeEpoch = scopeEpochRef.current;
    openTokenRef.current += 1;
    isSavingNextStepRef.current = true;
    setIsSavingNextStep(true);
    setOutcomeViewer(null);
    setOpeningItemId(null);
    setCorrectionError(null);
    setFeedback(null);

    try {
      const nextView = await port.saveNextStep(request);
      if (
        !mountedRef.current ||
        saveToken !== saveNextStepTokenRef.current ||
        scopeEpoch !== scopeEpochRef.current ||
        activeProjectIdRef.current !== request.projectId ||
        switchingProjectIdRef.current !== null
      ) {
        return;
      }
      if (!verifySaveNextStepReadback(nextView, request, previousCurrent)) {
        setCorrectionError(
          "还不能确定新内容是否已保存，已保留当前编辑，请核对后重试。",
        );
        return;
      }
      setCorrectionError(null);
      setSummaryCorrection(null);
      updateCorrectionEditor(null);
      applyView(nextView);
      setFeedback({ tone: "info", text: "下一步已保存。" });
    } catch (error) {
      if (
        !mountedRef.current ||
        saveToken !== saveNextStepTokenRef.current ||
        scopeEpoch !== scopeEpochRef.current ||
        activeProjectIdRef.current !== request.projectId ||
        switchingProjectIdRef.current !== null
      ) {
        return;
      }
      setCorrectionError(
        safeActionError(error, "未能保存下一步，已保留当前编辑，请稍后重试。"),
      );
    } finally {
      if (mountedRef.current && saveToken === saveNextStepTokenRef.current) {
        isSavingNextStepRef.current = false;
        setIsSavingNextStep(false);
      }
    }
  };

  const renderCreateForm = (inline: boolean) => (
    <form
      className="fy-project-home-create-form"
      onSubmit={handleCreateSubmit}
      noValidate
    >
      <div className="fy-project-home-create-field">
        <label htmlFor={createInputId}>新项目名称</label>
        <Input
          id={createInputId}
          value={newProjectName}
          disabled={isMutationLocked || isProjectLimitReached}
          placeholder="例如：首页重构"
          aria-invalid={createError ? "true" : undefined}
          onChange={(event) => {
            setNewProjectName(event.target.value);
            if (createError) setCreateError(null);
          }}
        />
      </div>
      <Button
        type="submit"
        className="fy-control-button-primary"
        disabled={protectDraft || isMutationLocked || isProjectLimitReached}
      >
        {isCreating ? "创建中…" : "创建项目"}
      </Button>
      {!inline ? (
        <Button
          disabled={isCreating}
          onClick={() => {
            setShowCreateForm(false);
            setCreateError(null);
          }}
        >
          取消
        </Button>
      ) : null}
      {createError ? (
        <p className="fy-project-home-create-error" role="alert">
          {createError}
        </p>
      ) : null}
    </form>
  );

  return (
    <PersistentSurface active={active} className="fy-project-home-surface">
      <div ref={rootRef} className="fy-project-home">
        {loading && !view ? (
          <div className="fy-project-home-loading">
            <Spinner label="正在读取本地项目" />
            <span>正在读取本地项目…</span>
          </div>
        ) : null}

        {feedback ? (
          <InlineNotice tone={feedback.tone}>{feedback.text}</InlineNotice>
        ) : null}

        {current && unverifiedExport?.projectId === current.id ? (
          <InlineNotice tone="warning">
            {unverifiedExport.kind === "invalid_receipt"
              ? "导出结果不完整，无法确认本地历史是否已导出，请先核对目标文件。"
              : "还不能确定是否已导出，请先核对目标文件是否已写入。"}
          </InlineNotice>
        ) : null}

        {!loading && !view ? (
          <EmptyState
            title="暂未读取到项目数据"
            description="本地记录尚未加载完成，你可以重新读取。"
            actions={
              <Button
                disabled={isRefreshing}
                onClick={() => void loadView(undefined, "refresh")}
              >
                重新读取
              </Button>
            }
          />
        ) : null}

        {view && projects.length === 0 && !current ? (
          <EmptyState
            title="还没有项目"
            description="创建一个项目后，可以把软件席位、跨日续作摘要与本地成果索引集中管理。"
            actions={
              needsTargetlessRead ? (
                <Button
                  disabled={isRefreshDisabled}
                  onClick={() => void loadView(undefined, "refresh")}
                >
                  刷新
                </Button>
              ) : undefined
            }
          >
            {renderCreateForm(true)}
          </EmptyState>
        ) : null}

        {view && (projects.length > 0 || current) ? (
          <>
            {protectDraft && (
              <InlineNotice tone="warning">
                切换或新建项目前，请先保存正在编辑的草稿，或等当前操作完成。
              </InlineNotice>
            )}
            {isProjectLimitReached ? (
              <InlineNotice tone="warning">
                项目数量已达上限（最多 {PROJECT_HOME_LIMITS.maxProjects}{" "}
                个），无法继续新建项目。
              </InlineNotice>
            ) : null}
            <header className="fy-project-home-topbar">
              <nav className="fy-project-home-switcher" aria-label="切换项目">
                {projects.map((project) => {
                  const isCurrent = project.id === current?.id;
                  return (
                    <Button
                      key={project.id}
                      className="fy-project-home-project-btn"
                      aria-current={isCurrent ? "true" : undefined}
                      disabled={
                        protectDraft ||
                        isSwitching ||
                        isCreating ||
                        isRemoving ||
                        isSavingNextStep ||
                        needsTargetlessRead
                      }
                      onClick={() => void handleSelectProject(project.id)}
                    >
                      {project.name}
                    </Button>
                  );
                })}
                <Button
                  disabled={
                    protectDraft || isMutationLocked || isProjectLimitReached
                  }
                  onClick={() => {
                    setShowCreateForm((open) => !open);
                    setCreateError(null);
                  }}
                >
                  新建项目
                </Button>
              </nav>

              <div className="fy-project-home-top-actions">
                <Button
                  disabled={!current || isMutationLocked}
                  onClick={() => void handleExportHistory()}
                >
                  {isExporting ? "导出中…" : "导出本地历史"}
                </Button>
                <Button
                  disabled={isRefreshDisabled}
                  onClick={() => void loadView(undefined, "refresh")}
                >
                  刷新
                </Button>
              </div>
            </header>

            {showCreateForm ? renderCreateForm(false) : null}

            {!current ? (
              <EmptyState
                title="尚未选择项目"
                description="请从上方选择一个项目查看其席位与本地成果记录。"
              />
            ) : (
              <>
                <section className="fy-project-home-hero" aria-label="项目概览">
                  <div className="fy-project-home-hero-head">
                    <div className="fy-project-home-hero-title">
                      <h1>{current.name}</h1>
                      <div className="fy-project-home-hero-meta">
                        <span>
                          最近更新：{formatLocalDateTime(current.updatedAtMs)}
                        </span>
                        {view.offline ? (
                          <Badge tone="warning">
                            离线模式 · 本地记录可读可导出
                          </Badge>
                        ) : null}
                      </div>
                    </div>
                  </div>

                  <div className="fy-project-home-stats">
                    <div className="fy-project-home-stat">
                      <span className="fy-project-home-stat-label">
                        已确认完成
                      </span>
                      <span
                        className="fy-project-home-stat-value"
                        data-testid="project-completed-count"
                      >
                        {completedCount}
                      </span>
                    </div>
                    <div className="fy-project-home-stat">
                      <span className="fy-project-home-stat-label">
                        结果未知待核对
                      </span>
                      <span
                        className="fy-project-home-stat-value"
                        data-testid="project-unknown-count"
                      >
                        {unknownCount}
                      </span>
                    </div>
                    <div className="fy-project-home-stat">
                      <span className="fy-project-home-stat-label">
                        绑定软件席位
                      </span>
                      <span className="fy-project-home-stat-value">
                        {current.seats.length}
                      </span>
                    </div>
                    <div className="fy-project-home-stat">
                      <span className="fy-project-home-stat-label">
                        待确认事项
                      </span>
                      <span className="fy-project-home-stat-value">
                        {pendingTotal}
                      </span>
                    </div>
                  </div>
                </section>

                <section
                  className="fy-project-home-section"
                  aria-label="跨日续作摘要"
                >
                  <div className="fy-project-home-section-head">
                    <h2>跨日续作摘要</h2>
                    <div className="fy-project-home-chips">
                      {current.resume ? (
                        <span className="fy-project-home-muted">
                          来源时间：{formatLocalDateTime(current.resume.atMs)}
                        </span>
                      ) : null}
                      {current.resume?.source === "ai_inferred" ? (
                        <Badge tone={activeCorrection ? "ok" : "warning"}>
                          {activeCorrection
                            ? "已由你更正（仅当前视图）"
                            : "AI 推断 · 待核对"}
                        </Badge>
                      ) : null}
                    </div>
                  </div>

                  <div className="fy-project-home-resume-grid">
                    <div className="fy-project-home-resume-block">
                      <h3>上次确认成果</h3>
                      <p className="fy-project-home-resume-value">
                        {resumeCompletedTitle ?? "暂无已确认成果"}
                      </p>
                      {resumeOffPageNativeTitle ? (
                        <p className="fy-project-home-muted">
                          该成果不在当前历史页
                        </p>
                      ) : null}
                      {resumeCompletedItem ? (
                        <div>
                          <Button
                            aria-label={`直达原成果：${resumeCompletedItem.title}`}
                            title={`直达原成果：${resumeCompletedItem.title}`}
                            dialogOriginRef={outcomeOriginRef}
                            disabled={
                              isWorkspaceLocked ||
                              isPaging ||
                              resumeCompletedItem.fileState === "missing" ||
                              resumeCompletedItem.openable === false ||
                              openingItemId === resumeCompletedItem.id
                            }
                            onClick={() =>
                              void handleOpenItem(resumeCompletedItem)
                            }
                          >
                            直达原成果
                          </Button>
                        </div>
                      ) : null}
                    </div>

                    <div className="fy-project-home-resume-block">
                      <h3>下一步</h3>
                      {activeCorrectionEditor ? (
                        <form
                          className="fy-project-home-correction-form"
                          onSubmit={(event) =>
                            void handleSubmitCorrection(event)
                          }
                          noValidate
                        >
                          <label
                            htmlFor={correctionInputId}
                            className="fy-project-home-muted"
                          >
                            更正下一步
                          </label>
                          <Input
                            id={correctionInputId}
                            value={activeCorrectionEditor.draft}
                            disabled={isMutationLocked}
                            aria-invalid={correctionError ? "true" : undefined}
                            onChange={(event) => {
                              const nextDraft = event.target.value;
                              if (correctionError) setCorrectionError(null);
                              updateCorrectionEditor({
                                ...activeCorrectionEditor,
                                draft: nextDraft,
                              });
                            }}
                          />
                          {correctionError ? (
                            <p
                              className="fy-project-home-correction-error"
                              role="alert"
                            >
                              {correctionError}
                            </p>
                          ) : null}
                          <div className="fy-project-home-chips">
                            <Button
                              type="submit"
                              className="fy-control-button-primary"
                              disabled={isMutationLocked}
                            >
                              {isSavingNextStep ? "保存中…" : "应用更正"}
                            </Button>
                            <Button
                              disabled={isSavingNextStep}
                              onClick={() => {
                                setCorrectionError(null);
                                updateCorrectionEditor(null);
                              }}
                            >
                              取消
                            </Button>
                          </div>
                        </form>
                      ) : (
                        <>
                          <p className="fy-project-home-resume-value">
                            {displayedNextStep ?? "暂无预设下一步"}
                          </p>
                          {current.resume?.source === "ai_inferred" ||
                          typeof port.saveNextStep === "function" ? (
                            <div>
                              <Button
                                disabled={isMutationLocked}
                                onClick={handleStartCorrection}
                              >
                                纠正摘要
                              </Button>
                            </div>
                          ) : null}
                        </>
                      )}
                    </div>

                    <div className="fy-project-home-resume-block">
                      <h3>待处理事项</h3>
                      {current.pendingItems &&
                      current.pendingItems.length > 0 ? (
                        <ul className="fy-project-home-pending-list">
                          {current.pendingItems.map((pending) => {
                            const resolution = resolvePendingTarget(
                              pending,
                              current,
                              { onReviewTask, onReviewRewrite },
                            );
                            const pendingHint = buildEntryHint(
                              pending.title,
                              pending.atMs,
                              pendingTitleCounts.get(pending.title) ?? 1,
                            );
                            const pendingActionText =
                              resolution.kind === "seat"
                                ? "查看席位"
                                : resolution.kind === "open_item"
                                  ? "查看记录"
                                  : resolution.kind === "review_task" ||
                                      resolution.kind === "review_rewrite"
                                    ? "核对请求"
                                    : "定位本地记录";
                            return (
                              <li
                                key={pending.id}
                                className="fy-project-home-pending-item"
                              >
                                <div>
                                  <div className="fy-project-home-resume-value">
                                    {pending.title}
                                  </div>
                                  <span className="fy-project-home-muted">
                                    {formatLocalDateTime(pending.atMs)}
                                  </span>
                                </div>
                                {resolution.kind === "unreachable" ? (
                                  <Badge tone={resolution.tone}>
                                    {resolution.label}
                                  </Badge>
                                ) : (
                                  <Button
                                    aria-label={`${pendingActionText}：${pendingHint}`}
                                    title={`${pendingActionText}：${pendingHint}`}
                                    dialogOriginRef={
                                      resolution.kind === "seat"
                                        ? seatOriginRef
                                        : resolution.kind === "open_item"
                                          ? outcomeOriginRef
                                          : undefined
                                    }
                                    disabled={
                                      isWorkspaceLocked ||
                                      isPaging ||
                                      (resolution.kind === "open_item" &&
                                        openingItemId === resolution.item.id)
                                    }
                                    onClick={() => handlePendingAction(pending)}
                                  >
                                    {pendingActionText}
                                  </Button>
                                )}
                              </li>
                            );
                          })}
                        </ul>
                      ) : (
                        <p className="fy-project-home-muted">
                          {pendingTotal > 0
                            ? `当前有 ${pendingTotal} 项待确认事项。`
                            : historyPage
                              ? "当前页暂无待处理事项。"
                              : "暂无待处理事项。"}
                        </p>
                      )}
                    </div>
                  </div>
                </section>

                <section
                  className="fy-project-home-section"
                  aria-label="绑定软件席位"
                >
                  <div className="fy-project-home-section-head">
                    <h2>绑定软件席位</h2>
                    <span className="fy-project-home-muted">
                      点击任意席位在当前页滑出状态抽屉
                    </span>
                  </div>

                  {current.seats.length === 0 ? (
                    <p className="fy-project-home-muted">
                      当前项目尚未绑定软件席位。
                    </p>
                  ) : (
                    <div className="fy-project-home-seat-grid">
                      {current.seats.map((seat) => {
                        const displayName =
                          seat.label?.trim() || agentDisplayName(seat.agentId);
                        const statusMeta =
                          PROJECT_SEAT_STATUS_META[seat.status];
                        const seatPending = seat.pendingCount ?? 0;
                        const isOpen = selectedSeat?.id === seat.id;
                        return (
                          <PressableButton
                            key={seat.id}
                            className="fy-project-home-seat-card"
                            aria-expanded={isOpen}
                            dialogOriginRef={seatOriginRef}
                            disabled={isWorkspaceLocked || isPaging}
                            onClick={() => handleOpenSeatDrawer(seat)}
                          >
                            <div className="fy-project-home-seat-head">
                              <BrandIconFrame
                                asset={getAgentBrand(seat.agentId)}
                                size="list"
                              />
                              <span className="fy-project-home-seat-title">
                                <strong>{displayName}</strong>
                                <span className="fy-project-home-muted">
                                  {seat.modelLabel?.trim() || "未配置模型"}
                                </span>
                              </span>
                              <Badge tone={statusMeta.tone}>
                                {statusMeta.label}
                              </Badge>
                            </div>
                            <div className="fy-project-home-seat-meta">
                              <span>
                                计费：{seat.billingIdentity?.trim() || "未确认"}
                              </span>
                              <span>
                                记忆：{seat.memoryScope?.trim() || "未配置"}
                              </span>
                              <span>
                                待确认：
                                {seatPending > 0 ? `${seatPending} 项` : "无"}
                              </span>
                            </div>
                            {seat.capabilities &&
                            seat.capabilities.length > 0 ? (
                              <div className="fy-project-home-chips">
                                {seat.capabilities.map((cap) => (
                                  <Badge key={cap} tone="neutral">
                                    {cap}
                                  </Badge>
                                ))}
                              </div>
                            ) : null}
                          </PressableButton>
                        );
                      })}
                    </div>
                  )}
                </section>

                <section
                  className="fy-project-home-section"
                  aria-label="本地成果与索引"
                >
                  <div className="fy-project-home-section-head">
                    <h2>本地成果与索引</h2>
                    <span className="fy-project-home-muted">
                      仅原生直接确认的“已完成”计入完成，删除索引不影响磁盘原文件
                    </span>
                  </div>

                  {view.historyTruncated ? (
                    <InlineNotice tone="info">
                      {historyPage && historyPageMeta
                        ? `共 ${historyPage.total} 条本地历史记录，当前第 ${historyPageMeta.currentPage} / ${historyPageMeta.totalPages} 页（第 ${historyPageMeta.rangeStart}–${historyPageMeta.rangeEnd} 条），统计、待处理与筛选仅针对当前页，导出历史可查看全部。`
                        : "这里只显示最近的记录，导出历史可查看全部。"}
                    </InlineNotice>
                  ) : null}

                  <div className="fy-project-home-filters">
                    <FeatureSearch
                      id={searchInputId}
                      value={searchQuery}
                      disabled={isSwitching || isPaging}
                      onValueChange={setSearchQuery}
                      placeholder="按标题、任务、软件或日期检索（按 / 聚焦）"
                      ariaLabel="检索本地成果"
                    />
                    <select
                      className="fy-control-select"
                      aria-label="按软件筛选"
                      value={agentFilter}
                      disabled={isSwitching || isPaging}
                      onChange={(event) =>
                        setAgentFilter(
                          event.target.value as AgentCatalogId | "all",
                        )
                      }
                    >
                      <option value="all">全部软件</option>
                      {availableAgents.map((agentId) => (
                        <option key={agentId} value={agentId}>
                          {agentDisplayName(agentId)}
                        </option>
                      ))}
                    </select>
                    <select
                      className="fy-control-select"
                      aria-label="按日期筛选"
                      value={dayFilter}
                      disabled={isSwitching || isPaging}
                      onChange={(event) => setDayFilter(event.target.value)}
                    >
                      <option value="">全部日期</option>
                      {availableDays.map((day) => (
                        <option key={day} value={day}>
                          {day}
                        </option>
                      ))}
                    </select>
                    <select
                      className="fy-control-select"
                      aria-label="按任务筛选"
                      value={taskFilter}
                      disabled={isSwitching || isPaging}
                      onChange={(event) => setTaskFilter(event.target.value)}
                    >
                      <option value="">全部任务</option>
                      {availableTasks.map((task) => (
                        <option key={task} value={task}>
                          {task}
                        </option>
                      ))}
                    </select>
                    <select
                      className="fy-control-select"
                      aria-label="按状态筛选"
                      value={stageFilter}
                      disabled={isSwitching || isPaging}
                      onChange={(event) =>
                        setStageFilter(
                          event.target.value as ProjectOutcomeStage | "all",
                        )
                      }
                    >
                      <option value="all">全部状态</option>
                      {PROJECT_OUTCOME_STAGES.map((stage) => (
                        <option key={stage} value={stage}>
                          {PROJECT_OUTCOME_STAGE_META[stage].label}
                        </option>
                      ))}
                    </select>
                    {hasActiveFilter ? (
                      <Button
                        disabled={isSwitching || isPaging}
                        onClick={resetFilters}
                      >
                        重置筛选
                      </Button>
                    ) : null}
                  </div>

                  {historyPage && historyPageMeta ? (
                    <>
                      <p
                        className="fy-project-home-muted"
                        data-testid="project-history-filter-scope"
                      >
                        当前筛选仅作用于本页记录（第{" "}
                        {historyPageMeta.rangeStart}–{historyPageMeta.rangeEnd}{" "}
                        条，共 {historyPage.total}{" "}
                        条）；翻页或导出可查看其余记录。
                      </p>
                      <nav
                        className="fy-project-home-pagination"
                        aria-label="历史记录翻页"
                      >
                        <span className="fy-project-home-muted">
                          第 {historyPageMeta.currentPage} /{" "}
                          {historyPageMeta.totalPages} 页 · 第{" "}
                          {historyPageMeta.rangeStart}–
                          {historyPageMeta.rangeEnd} 条（共 {historyPage.total}{" "}
                          条）
                        </span>
                        <div className="fy-project-home-pagination-actions">
                          <Button
                            ref={previousPageButton}
                            disabled={
                              typeof port.readPage !== "function" ||
                              !historyPageMeta.hasPrev ||
                              isMutationLocked
                            }
                            onClick={() =>
                              void handleReadHistoryPage(
                                Math.max(
                                  0,
                                  historyPage.offset - historyPage.limit,
                                ),
                              )
                            }
                          >
                            上一页
                          </Button>
                          <Button
                            ref={nextPageButton}
                            disabled={
                              typeof port.readPage !== "function" ||
                              !historyPageMeta.hasNext ||
                              isMutationLocked
                            }
                            onClick={() =>
                              void handleReadHistoryPage(
                                historyPage.offset + historyPage.limit,
                              )
                            }
                          >
                            下一页
                          </Button>
                        </div>
                      </nav>
                    </>
                  ) : null}

                  {current.items.length === 0 ? (
                    <p className="fy-project-home-muted">
                      当前项目还没有本地成果记录。
                    </p>
                  ) : filteredItems.length === 0 ? (
                    <EmptyState
                      title="没有匹配的成果记录"
                      description="尝试放宽关键词或筛选条件。"
                      actions={
                        <Button disabled={isSwitching} onClick={resetFilters}>
                          重置筛选
                        </Button>
                      }
                    />
                  ) : (
                    <ul
                      className="fy-project-home-outcome-list"
                      aria-label="成果列表"
                    >
                      {filteredItems.map((item) => {
                        const stageMeta =
                          PROJECT_OUTCOME_STAGE_META[item.stage];
                        const isMissing = item.fileState === "missing";
                        const canOpen = !isMissing && item.openable !== false;
                        const isManuallyReviewedUnknown =
                          item.stage === "unknown" &&
                          item.manuallyReviewed === true;
                        const isUnreviewedUnknown =
                          isUnreviewedUnknownOutcome(item);
                        const itemHint = buildEntryHint(
                          item.title,
                          item.atMs,
                          outcomeTitleCounts.get(item.title) ?? 1,
                        );
                        const isLocated = locatedItemId === item.id;
                        return (
                          <li
                            key={item.id}
                            data-outcome-item-id={item.id}
                            data-located={isLocated ? "true" : undefined}
                            tabIndex={isLocated ? -1 : undefined}
                            className="fy-project-home-outcome-item"
                          >
                            <div className="fy-project-home-outcome-main">
                              <div className="fy-project-home-outcome-title-row">
                                <strong>{item.title}</strong>
                                <Badge tone={stageMeta.tone}>
                                  {stageMeta.label}
                                </Badge>
                                {isManuallyReviewedUnknown ? (
                                  <Badge tone="neutral">已人工核对</Badge>
                                ) : null}
                                {item.kind ? (
                                  <Badge tone="neutral">
                                    {PROJECT_ITEM_KIND_LABELS[item.kind]}
                                  </Badge>
                                ) : null}
                                {isMissing ? (
                                  <Badge tone="danger">原文件已缺失</Badge>
                                ) : item.fileState === "unknown" ? (
                                  <Badge tone="warning">文件状态待确认</Badge>
                                ) : null}
                              </div>
                              <div className="fy-project-home-hero-meta">
                                <span>{formatLocalDateTime(item.atMs)}</span>
                                {item.agentId ? (
                                  <span>{agentDisplayName(item.agentId)}</span>
                                ) : null}
                                {item.taskLabel ? (
                                  <span>任务：{item.taskLabel}</span>
                                ) : null}
                              </div>
                              {isMissing ? (
                                <p className="fy-project-home-muted">
                                  原文件已被外部移动或删除，仅保留本地历史记录。
                                </p>
                              ) : null}
                              {item.evidenceNote ? (
                                <p className="fy-project-home-muted">
                                  {item.evidenceNote}
                                </p>
                              ) : item.stage === "unknown" ? (
                                <p className="fy-project-home-muted">
                                  {isManuallyReviewedUnknown
                                    ? "已人工核对，但不计为已完成"
                                    : stageMeta.evidenceHint}
                                </p>
                              ) : null}
                            </div>

                            <div className="fy-project-home-outcome-actions">
                              <Button
                                aria-label={`打开原成果：${itemHint}`}
                                title={`打开原成果：${itemHint}`}
                                dialogOriginRef={outcomeOriginRef}
                                disabled={
                                  !canOpen ||
                                  isWorkspaceLocked ||
                                  isPaging ||
                                  openingItemId === item.id
                                }
                                onClick={() => void handleOpenItem(item)}
                              >
                                打开原成果
                              </Button>
                              <Button
                                className="fy-control-button-danger"
                                aria-label={`删除索引：${itemHint}`}
                                title={
                                  isUnreviewedUnknown
                                    ? "结果未知且尚未人工核对，核对后才能移除索引"
                                    : `删除索引：${itemHint}`
                                }
                                dialogOriginRef={removeOriginRef}
                                disabled={
                                  isMutationLocked || isUnreviewedUnknown
                                }
                                onClick={() => handleRequestRemoveIndex(item)}
                              >
                                删除索引
                              </Button>
                            </div>
                          </li>
                        );
                      })}
                    </ul>
                  )}
                </section>
              </>
            )}
          </>
        ) : null}

        <SeatDrawer
          projectId={current?.id ?? null}
          seat={selectedSeat}
          originRef={seatOriginRef}
          disabled={isWorkspaceLocked || isPaging}
          onClose={() => setSelectedSeatTarget(null)}
          onSeatSettings={onSeatSettings}
          onHandoff={onHandoff}
          handoff={
            handoff && view?.scope && active
              ? { scope: view.scope, port: handoff }
              : undefined
          }
        />

        <ConfirmDialog
          open={activeRemoveTarget !== null}
          title="确认删除这条索引？"
          description={
            activeRemoveTarget
              ? `仅移除「${activeRemoveTarget.item.title}」的本地索引记录，不会删除磁盘上的原文件。`
              : "仅移除本地索引记录，不会删除磁盘上的原文件。"
          }
          confirmLabel="确认删除索引"
          pending={isRemoving}
          originRef={removeOriginRef}
          onCancel={() => {
            if (!isRemovingRef.current) updateRemoveTarget(null);
          }}
          onConfirm={() => void handleConfirmRemoveIndex()}
        />

        <Dialog
          open={activeOutcomeViewer !== null}
          onOpenChange={(open) => {
            if (!open) setOutcomeViewer(null);
          }}
          title={
            activeOutcomeViewer
              ? `成果只读预览：${activeOutcomeViewer.title}`
              : "成果只读预览"
          }
          description="原生核验返回的纯文本正文，关闭弹窗或切换项目后立即清除。"
          size="wide"
          originRef={outcomeOriginRef}
          presentationKey={
            activeOutcomeViewer
              ? `${activeOutcomeViewer.projectId}:${activeOutcomeViewer.itemId}`
              : undefined
          }
          exitContent="clear"
          actions={<Button onClick={() => setOutcomeViewer(null)}>关闭</Button>}
        >
          {activeOutcomeViewer ? (
            activeOutcomeViewer.outputText.length > 0 ? (
              <pre className="fy-project-home-outcome-preview">
                {activeOutcomeViewer.outputText}
              </pre>
            ) : (
              <p className="fy-project-home-muted">该成果正文为空。</p>
            )
          ) : null}
        </Dialog>
      </div>
    </PersistentSurface>
  );
}
