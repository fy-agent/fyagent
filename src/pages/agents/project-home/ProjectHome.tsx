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
  countCompletedOutcomes,
  countUnknownOutcomes,
  filterProjectOutcomes,
  findLatestCompletedOutcome,
  formatLocalDateTime,
  isCancelledExportSentinel,
  isProjectHomeCancelledError,
  localCalendarDayKey,
  PROJECT_ITEM_KIND_LABELS,
  PROJECT_OUTCOME_STAGE_META,
  PROJECT_OUTCOME_STAGES,
  PROJECT_SEAT_STATUS_META,
  verifyRemoveIndexReadback,
  type ProjectHomePort,
  type ProjectHomeView,
  type ProjectOutcomeItem,
  type ProjectOutcomeStage,
  type ProjectPendingItem,
  type ProjectSeat,
} from "../../../shared/features/project-home";
import { Button, PressableButton } from "../../../shared/ui/Button";
import { BrandIconFrame } from "../../../shared/ui/catalog";
import { ConfirmDialog } from "../../../shared/ui/Dialog";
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
import { SeatDrawer } from "./SeatDrawer";

import "./ProjectHome.css";

export interface ProjectHomeProps {
  port: ProjectHomePort;
  active?: boolean;
  onSeatSettings?: (agentId: AgentCatalogId) => void;
  onHandoff?: (projectId: string, seatId: string) => void;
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

export function ProjectHome({
  port,
  active = true,
  onSeatSettings,
  onHandoff,
}: ProjectHomeProps) {
  const rootRef = useRef<HTMLDivElement>(null);
  const searchInputId = useId();
  const createInputId = useId();
  const correctionInputId = useId();

  const seatOriginRef = useRef<HTMLElement | null>(null) as DialogOriginRef;
  const removeOriginRef = useRef<HTMLElement | null>(null) as DialogOriginRef;

  const mountedRef = useRef(true);
  const loadedPortRef = useRef<ProjectHomePort | null>(null);
  const requestSeqRef = useRef(0);
  const actionEpochRef = useRef(0);

  const [view, setView] = useState<ProjectHomeView | null>(null);
  const [loading, setLoading] = useState(true);
  const [busyAction, setBusyAction] = useState<
    "idle" | "select" | "create" | "remove" | "export" | "refresh"
  >("idle");
  const [openingItemId, setOpeningItemId] = useState<string | null>(null);
  const [feedback, setFeedback] = useState<FeedbackMessage | null>(null);

  const [showCreateForm, setShowCreateForm] = useState(false);
  const [newProjectName, setNewProjectName] = useState("");
  const [createError, setCreateError] = useState<string | null>(null);

  const [selectedSeatId, setSelectedSeatId] = useState<string | null>(null);
  const [removeTarget, setRemoveTarget] = useState<ProjectOutcomeItem | null>(
    null,
  );

  const [searchQuery, setSearchQuery] = useState("");
  const [agentFilter, setAgentFilter] = useState<AgentCatalogId | "all">("all");
  const [dayFilter, setDayFilter] = useState("");
  const [taskFilter, setTaskFilter] = useState("");
  const [stageFilter, setStageFilter] = useState<ProjectOutcomeStage | "all">(
    "all",
  );

  const [editingCorrection, setEditingCorrection] = useState(false);
  const [correctionDraft, setCorrectionDraft] = useState("");
  const [summaryCorrection, setSummaryCorrection] =
    useState<SummaryCorrection | null>(null);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const resetProjectScopedUi = useCallback(() => {
    setSelectedSeatId(null);
    setRemoveTarget(null);
    setSearchQuery("");
    setAgentFilter("all");
    setDayFilter("");
    setTaskFilter("");
    setStageFilter("all");
    setEditingCorrection(false);
    setCorrectionDraft("");
    setSummaryCorrection(null);
    setCreateError(null);
  }, []);

  const applyView = useCallback((nextView: ProjectHomeView) => {
    setView(nextView);
    setLoading(false);
  }, []);

  const loadInitialOrRefresh = useCallback(
    async (projectId?: string, isRefresh = false) => {
      const seq = ++requestSeqRef.current;
      if (isRefresh) {
        setBusyAction("refresh");
        setFeedback(null);
      }
      try {
        const nextView = await port.read(projectId);
        if (!mountedRef.current || seq !== requestSeqRef.current) return;
        applyView(nextView);
      } catch (error) {
        if (!mountedRef.current || seq !== requestSeqRef.current) return;
        setLoading(false);
        setFeedback({
          tone: "error",
          text: safeActionError(error, "未能读取本地项目数据，请稍后重试。"),
        });
      } finally {
        if (mountedRef.current && seq === requestSeqRef.current && isRefresh) {
          setBusyAction("idle");
        }
      }
    },
    [applyView, port],
  );

  useEffect(() => {
    if (!active || loadedPortRef.current === port) return;
    loadedPortRef.current = port;
    void loadInitialOrRefresh();
  }, [active, loadInitialOrRefresh, port]);

  const current = view?.current ?? null;
  const projects = view?.projects ?? [];

  const selectedSeat: ProjectSeat | null = useMemo(() => {
    if (!current || !selectedSeatId) return null;
    return current.seats.find((seat) => seat.id === selectedSeatId) ?? null;
  }, [current, selectedSeatId]);

  const hasOpenDialog = selectedSeat !== null || removeTarget !== null;

  useEffect(() => {
    if (!active || hasOpenDialog) return;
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
  }, [active, hasOpenDialog, searchInputId]);

  const handleSelectProject = async (projectId: string) => {
    const seq = ++requestSeqRef.current;
    actionEpochRef.current += 1;
    resetProjectScopedUi();
    setOpeningItemId(null);
    setFeedback(null);
    setBusyAction("select");
    try {
      const nextView = await port.select(projectId);
      if (!mountedRef.current || seq !== requestSeqRef.current) return;
      if (nextView.current && nextView.current.id !== projectId) {
        setFeedback({
          tone: "warning",
          text: "切换结果与目标项目不一致，已保留当前界面，请重试。",
        });
        return;
      }
      applyView(nextView);
    } catch (error) {
      if (!mountedRef.current || seq !== requestSeqRef.current) return;
      setFeedback({
        tone: "error",
        text: safeActionError(error, "未能切换项目，请稍后重试。"),
      });
    } finally {
      if (mountedRef.current && seq === requestSeqRef.current) {
        setBusyAction("idle");
      }
    }
  };

  const handleCreateSubmit = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    const trimmed = newProjectName.trim();
    if (!trimmed) {
      setCreateError("请输入项目名称。");
      return;
    }
    const seq = ++requestSeqRef.current;
    actionEpochRef.current += 1;
    setCreateError(null);
    setFeedback(null);
    setBusyAction("create");
    try {
      const nextView = await port.create(trimmed);
      if (!mountedRef.current || seq !== requestSeqRef.current) return;
      resetProjectScopedUi();
      setNewProjectName("");
      setShowCreateForm(false);
      applyView(nextView);
    } catch (error) {
      if (!mountedRef.current || seq !== requestSeqRef.current) return;
      setCreateError(safeActionError(error, "未能创建项目，请稍后重试。"));
    } finally {
      if (mountedRef.current && seq === requestSeqRef.current) {
        setBusyAction("idle");
      }
    }
  };

  const handleOpenItem = async (item: ProjectOutcomeItem) => {
    if (!current || item.fileState === "missing" || item.openable === false) {
      return;
    }
    const actionProjectId = current.id;
    const actionEpoch = actionEpochRef.current;
    setOpeningItemId(item.id);
    setFeedback(null);
    try {
      await port.openItem(actionProjectId, item.id);
    } catch (error) {
      if (!mountedRef.current || actionEpoch !== actionEpochRef.current) {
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
      if (mountedRef.current && actionEpoch === actionEpochRef.current) {
        setOpeningItemId(null);
      }
    }
  };

  const handleConfirmRemoveIndex = async () => {
    if (!current || !removeTarget) return;
    const request = {
      projectId: current.id,
      itemId: removeTarget.id,
      revision: current.revision,
    };
    const seq = ++requestSeqRef.current;
    setBusyAction("remove");
    setFeedback(null);
    try {
      const nextView = await port.removeIndex(request);
      if (!mountedRef.current || seq !== requestSeqRef.current) return;
      applyView(nextView);
      setRemoveTarget(null);
      if (verifyRemoveIndexReadback(nextView, request)) {
        setFeedback({
          tone: "info",
          text: "已删除该条索引，磁盘原文件未受影响。",
        });
      } else {
        setFeedback({
          tone: "warning",
          text: "索引删除结果未确认，请核对当前记录后重试。",
        });
      }
    } catch (error) {
      if (!mountedRef.current || seq !== requestSeqRef.current) return;
      setRemoveTarget(null);
      setFeedback({
        tone: "error",
        text: safeActionError(
          error,
          "未能删除索引，本地记录和磁盘原文件均未改动，请稍后重试。",
        ),
      });
    } finally {
      if (mountedRef.current && seq === requestSeqRef.current) {
        setBusyAction("idle");
      }
    }
  };

  const handleExportHistory = async () => {
    if (!current) return;
    const actionProjectId = current.id;
    const actionEpoch = actionEpochRef.current;
    setBusyAction("export");
    setFeedback(null);
    try {
      const outcome: unknown = await port.exportHistory(actionProjectId);
      if (!mountedRef.current || actionEpoch !== actionEpochRef.current) {
        return;
      }
      if (isCancelledExportSentinel(outcome)) {
        setFeedback({ tone: "info", text: "已取消导出。" });
        return;
      }
      setFeedback({ tone: "info", text: "本地历史已导出。" });
    } catch (error) {
      if (!mountedRef.current || actionEpoch !== actionEpochRef.current) {
        return;
      }
      if (isProjectHomeCancelledError(error)) {
        setFeedback({ tone: "info", text: "已取消导出。" });
        return;
      }
      setFeedback({
        tone: "error",
        text: safeActionError(error, "未能导出本地历史，请稍后重试。"),
      });
    } finally {
      if (mountedRef.current && actionEpoch === actionEpochRef.current) {
        setBusyAction("idle");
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

  const resumeCompletedItem = useMemo(() => {
    if (!current) return null;
    if (current.resume?.lastCompletedItemId) {
      const matched = current.items.find(
        (item) =>
          item.id === current.resume?.lastCompletedItemId &&
          item.stage === "completed",
      );
      if (matched) return matched;
    }
    return findLatestCompletedOutcome(current.items);
  }, [current]);

  const resumeCompletedTitle = useMemo(() => {
    if (!current) return null;
    if (resumeCompletedItem) return resumeCompletedItem.title;
    if (
      current.resume?.lastCompletedTitle &&
      !current.resume.lastCompletedItemId
    ) {
      return current.resume.lastCompletedTitle;
    }
    return null;
  }, [current, resumeCompletedItem]);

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
    if (!current) return;
    if (pending.seatId) {
      const seat = current.seats.find((entry) => entry.id === pending.seatId);
      if (seat) {
        setSelectedSeatId(seat.id);
        return;
      }
    }
    if (pending.itemId) {
      const item = current.items.find((entry) => entry.id === pending.itemId);
      if (item) {
        void handleOpenItem(item);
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
          disabled={busyAction === "create"}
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
        disabled={busyAction === "create"}
      >
        {busyAction === "create" ? "创建中…" : "创建项目"}
      </Button>
      {!inline ? (
        <Button
          disabled={busyAction === "create"}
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

        {!loading && !view ? (
          <EmptyState
            title="暂未读取到项目数据"
            description="本地记录尚未加载完成，你可以重新读取。"
            actions={
              <Button
                onClick={() => void loadInitialOrRefresh(undefined, true)}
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
          >
            {renderCreateForm(true)}
          </EmptyState>
        ) : null}

        {view && (projects.length > 0 || current) ? (
          <>
            <header className="fy-project-home-topbar">
              <nav className="fy-project-home-switcher" aria-label="切换项目">
                {projects.map((project) => {
                  const isCurrent = project.id === current?.id;
                  return (
                    <Button
                      key={project.id}
                      className="fy-project-home-project-btn"
                      aria-current={isCurrent ? "true" : undefined}
                      disabled={busyAction === "create"}
                      onClick={() => void handleSelectProject(project.id)}
                    >
                      {project.name}
                    </Button>
                  );
                })}
                <Button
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
                  disabled={!current || busyAction === "export"}
                  onClick={() => void handleExportHistory()}
                >
                  {busyAction === "export" ? "导出中…" : "导出本地历史"}
                </Button>
                <Button
                  disabled={busyAction === "refresh"}
                  onClick={() => void loadInitialOrRefresh(current?.id, true)}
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
                      <span className="fy-project-home-stat-value">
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
                      {resumeCompletedItem ? (
                        <div>
                          <Button
                            disabled={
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
                      {editingCorrection ? (
                        <form
                          className="fy-project-home-correction-form"
                          onSubmit={(event) => {
                            event.preventDefault();
                            const nextText = correctionDraft.trim();
                            if (!nextText) return;
                            setSummaryCorrection({
                              projectId: current.id,
                              revision: current.revision,
                              nextStep: nextText,
                            });
                            setEditingCorrection(false);
                          }}
                        >
                          <label
                            htmlFor={correctionInputId}
                            className="fy-project-home-muted"
                          >
                            更正下一步
                          </label>
                          <Input
                            id={correctionInputId}
                            value={correctionDraft}
                            onChange={(event) =>
                              setCorrectionDraft(event.target.value)
                            }
                          />
                          <div className="fy-project-home-chips">
                            <Button
                              type="submit"
                              className="fy-control-button-primary"
                            >
                              应用更正
                            </Button>
                            <Button onClick={() => setEditingCorrection(false)}>
                              取消
                            </Button>
                          </div>
                        </form>
                      ) : (
                        <>
                          <p className="fy-project-home-resume-value">
                            {displayedNextStep ?? "暂无预设下一步"}
                          </p>
                          {current.resume?.source === "ai_inferred" ? (
                            <div>
                              <Button
                                onClick={() => {
                                  setCorrectionDraft(displayedNextStep ?? "");
                                  setEditingCorrection(true);
                                }}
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
                          {current.pendingItems.map((pending) => (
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
                              {pending.seatId || pending.itemId ? (
                                <Button
                                  dialogOriginRef={
                                    pending.seatId ? seatOriginRef : undefined
                                  }
                                  onClick={() => handlePendingAction(pending)}
                                >
                                  {pending.seatId ? "查看席位" : "查看记录"}
                                </Button>
                              ) : null}
                            </li>
                          ))}
                        </ul>
                      ) : (
                        <p className="fy-project-home-muted">
                          {pendingTotal > 0
                            ? `当前有 ${pendingTotal} 项待确认事项。`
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
                      点击任意席位在当前页滑出状态与设置抽屉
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
                        const isOpen = selectedSeatId === seat.id;
                        return (
                          <PressableButton
                            key={seat.id}
                            className="fy-project-home-seat-card"
                            aria-expanded={isOpen}
                            dialogOriginRef={seatOriginRef}
                            onClick={() => setSelectedSeatId(seat.id)}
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

                  <div className="fy-project-home-filters">
                    <FeatureSearch
                      id={searchInputId}
                      value={searchQuery}
                      onValueChange={setSearchQuery}
                      placeholder="按标题、任务、软件或日期检索（按 / 聚焦）"
                      ariaLabel="检索本地成果"
                    />
                    <select
                      className="fy-control-select"
                      aria-label="按软件筛选"
                      value={agentFilter}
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
                      <Button onClick={resetFilters}>重置筛选</Button>
                    ) : null}
                  </div>

                  {current.items.length === 0 ? (
                    <p className="fy-project-home-muted">
                      当前项目还没有本地成果记录。
                    </p>
                  ) : filteredItems.length === 0 ? (
                    <EmptyState
                      title="没有匹配的成果记录"
                      description="尝试放宽关键词或筛选条件。"
                      actions={<Button onClick={resetFilters}>重置筛选</Button>}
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
                        return (
                          <li
                            key={item.id}
                            className="fy-project-home-outcome-item"
                          >
                            <div className="fy-project-home-outcome-main">
                              <div className="fy-project-home-outcome-title-row">
                                <strong>{item.title}</strong>
                                <Badge tone={stageMeta.tone}>
                                  {stageMeta.label}
                                </Badge>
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
                                  {stageMeta.evidenceHint}
                                </p>
                              ) : null}
                            </div>

                            <div className="fy-project-home-outcome-actions">
                              <Button
                                disabled={!canOpen || openingItemId === item.id}
                                onClick={() => void handleOpenItem(item)}
                              >
                                打开原成果
                              </Button>
                              <Button
                                className="fy-control-button-danger"
                                dialogOriginRef={removeOriginRef}
                                disabled={busyAction === "remove"}
                                onClick={() => setRemoveTarget(item)}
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
          onClose={() => setSelectedSeatId(null)}
          onSeatSettings={onSeatSettings}
          onHandoff={onHandoff}
        />

        <ConfirmDialog
          open={removeTarget !== null}
          title="确认删除这条索引？"
          description={
            removeTarget
              ? `仅移除「${removeTarget.title}」的本地索引记录，不会删除磁盘上的原文件。`
              : "仅移除本地索引记录，不会删除磁盘上的原文件。"
          }
          confirmLabel="确认删除索引"
          pending={busyAction === "remove"}
          originRef={removeOriginRef}
          onCancel={() => setRemoveTarget(null)}
          onConfirm={() => void handleConfirmRemoveIndex()}
        />
      </div>
    </PersistentSurface>
  );
}
