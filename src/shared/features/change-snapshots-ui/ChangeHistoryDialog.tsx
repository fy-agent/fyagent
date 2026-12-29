import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { classNames } from "../../design-system/classNames";
import { detectRuntime } from "../../platform/runtime";
import { Button } from "../../ui/Button";
import { Dialog } from "../../ui/Dialog";
import type { DialogOriginRef } from "../../ui/dialogOrigin";
import {
  Badge,
  Checkbox,
  EmptyState,
  InlineNotice,
  Spinner,
} from "../../ui/primitives";
import {
  confirmUndoConflict,
  type ChangeSnapshotSummary,
} from "../change-snapshots";
import { useFeatures } from "../provider";
import {
  formatFullTimestamp,
  formatRelativeTime,
  formatSnapshotActionLabel,
  formatSnapshotAppLabel,
  formatUndoErrorMessage,
  resolveSnapshotDomain,
  resolveSnapshotStatus,
  SNAPSHOT_DOMAIN_OPTIONS,
  SNAPSHOT_STATUS_OPTIONS,
  type SnapshotDomainKey,
  type SnapshotStatusKey,
} from "./formatters";
import {
  InterruptedConfigAction,
  useReviewResult,
  type ReviewOutcome,
} from "./InterruptedConfigAction";
import { LegacyCleanup } from "./LegacyCleanup";
import { invalidateAfterSnapshotUndo } from "./invalidateAfterUndo";
import {
  enterConflictModalPause,
  markSnapshotUndoneInToasts,
} from "./undoToastStore";
import "./change-history.css";

const SNAPSHOT_LIMIT = 30;
const SNAPSHOT_LIST_KEY = [
  "fyagent",
  "change-snapshots",
  SNAPSHOT_LIMIT,
] as const;

export interface UndoConflictDialogProps {
  open: boolean;
  summary: string;
  conflictPaths: readonly string[];
  conflictNotice?: string | null;
  pending?: boolean;
  errorMessage?: string | null;
  originRef?: DialogOriginRef;
  onCancel: () => void;
  onConfirmForce: () => void;
}

export function UndoConflictDialog({
  open,
  summary,
  conflictPaths,
  conflictNotice = null,
  pending = false,
  errorMessage = null,
  originRef,
  onCancel,
  onConfirmForce,
}: UndoConflictDialogProps) {
  const cancelRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (!open) return;
    return enterConflictModalPause();
  }, [open]);

  return (
    <Dialog
      open={open}
      originRef={originRef}
      initialFocusRef={cancelRef}
      onOpenChange={(next) => {
        if (!next && !pending) onCancel();
      }}
      size="comfortable"
      title="检测到外部修改"
      description="以下文件在变更后又被手工或外部修改，是否仍要恢复为变更前版本？"
      actions={
        <>
          <Button ref={cancelRef} disabled={pending} onClick={onCancel}>
            取消
          </Button>
          <Button
            className="fy-control-button-danger"
            disabled={pending}
            onClick={onConfirmForce}
          >
            {pending ? "正在恢复…" : "仍要恢复"}
          </Button>
        </>
      }
    >
      <div className="fy-change-history-conflict-body">
        <p>
          待撤销变更：<strong>{summary}</strong>
        </p>
        {conflictPaths.length > 0 ? (
          <ul className="fy-snapshot-path-list" aria-label="存在外部修改的文件">
            {conflictPaths.map((filePath) => (
              <li key={filePath}>
                <code>{filePath}</code>
              </li>
            ))}
          </ul>
        ) : null}
        {conflictNotice ? (
          <InlineNotice tone="warning">{conflictNotice}</InlineNotice>
        ) : null}
        <InlineNotice tone="warning">
          选择「仍要恢复」会覆盖上述文件的外部修改；选择「取消」不会修改任何文件。
        </InlineNotice>
        {errorMessage ? (
          <InlineNotice tone="error">{errorMessage}</InlineNotice>
        ) : null}
      </div>
    </Dialog>
  );
}

interface PendingConflict {
  snapshot: ChangeSnapshotSummary;
  conflictPaths: string[];
  conflictReviewId?: string;
  notice: string | null;
}

function canUndo(item: ChangeSnapshotSummary) {
  return !item.interrupted && item.canUndo && item.undoneAt === null;
}

function fileChangeLabel(item: ChangeSnapshotSummary, path: string) {
  const matches = item.fileChanges?.filter((entry) => entry.path === path);
  if (matches?.length !== 1) return "";
  switch (matches[0].kind) {
    case "created":
      return "新增 ";
    case "updated":
      return "修改 ";
    case "removed":
      return "删除 ";
  }
}

export interface ChangeHistoryDialogProps {
  open: boolean;
  originRef?: DialogOriginRef;
  onClose: () => void;
}

export function ChangeHistoryDialog({
  open,
  originRef,
  onClose,
}: ChangeHistoryDialogProps) {
  const { ports } = useFeatures();
  const isBrowserPreview = !detectRuntime().isNative;
  const queryClient = useQueryClient();
  const closeRef = useRef<HTMLButtonElement>(null);
  const filterRef = useRef<HTMLInputElement>(null);
  const conflictOriginRef = useRef<HTMLElement | null>(null);
  const [domainFilter, setDomainFilter] = useState<"all" | SnapshotDomainKey>(
    "all",
  );
  const [statusFilter, setStatusFilter] = useState<"all" | SnapshotStatusKey>(
    "all",
  );
  const onlyUndoable = statusFilter === "undoable";
  const hasActiveFilter = domainFilter !== "all" || statusFilter !== "all";
  const [expandedIds, setExpandedIds] = useState<ReadonlySet<string>>(
    () => new Set(),
  );
  const [undoingId, setUndoingId] = useState<string | null>(null);
  const [feedback, setFeedback] = useState<{
    tone: "info" | "warning" | "error";
    text: string;
    reviewSource?: HTMLElement | null;
  } | null>(null);
  const resultRef = useReviewResult(feedback?.reviewSource);
  const [conflict, setConflict] = useState<PendingConflict | null>(null);
  const [forcePending, setForcePending] = useState(false);
  const [conflictError, setConflictError] = useState<string | null>(null);
  const [wasOpen, setWasOpen] = useState(open);
  if (open !== wasOpen) {
    setWasOpen(open);
    setFeedback(null);
    if (!open) {
      setDomainFilter("all");
      setStatusFilter("all");
      setConflict(null);
      setConflictError(null);
    }
  }
  const canDismiss = undoingId === null && !forcePending && conflict === null;

  const snapshotsQuery = useQuery({
    queryKey: SNAPSHOT_LIST_KEY,
    queryFn: () => ports.changeSnapshots.list(SNAPSHOT_LIMIT),
    enabled: open,
    staleTime: 0,
    retry: false,
  });

  const allItems = useMemo(() => {
    const raw = snapshotsQuery.data ?? [];
    return [...raw].sort((left, right) => {
      const rightTime = Date.parse(right.createdAt);
      const leftTime = Date.parse(left.createdAt);
      if (!Number.isFinite(leftTime) || !Number.isFinite(rightTime)) return 0;
      return rightTime - leftTime;
    });
  }, [snapshotsQuery.data]);

  const undoableCount = useMemo(
    () => allItems.filter(canUndo).length,
    [allItems],
  );

  const visibleItems = useMemo(
    () =>
      allItems.filter((item) => {
        if (
          domainFilter !== "all" &&
          resolveSnapshotDomain(item.actionType) !== domainFilter
        ) {
          return false;
        }
        if (
          statusFilter !== "all" &&
          resolveSnapshotStatus(item).key !== statusFilter
        ) {
          return false;
        }
        return true;
      }),
    [allItems, domainFilter, statusFilter],
  );

  const patchSnapshotInCache = useCallback(
    (updated: ChangeSnapshotSummary) => {
      queryClient.setQueryData<ChangeSnapshotSummary[]>(
        SNAPSHOT_LIST_KEY,
        (current) =>
          current
            ? current.map((entry) =>
                entry.snapshotId === updated.snapshotId ? updated : entry,
              )
            : current,
      );
    },
    [queryClient],
  );

  const applyUndoOutcome = useCallback(
    async (
      status: "undone" | "already_undone",
      updated: ChangeSnapshotSummary,
    ) => {
      patchSnapshotInCache(updated);
      markSnapshotUndoneInToasts(updated.snapshotId, status);
      setFeedback({
        tone: status === "undone" ? "info" : "warning",
        text:
          status === "undone"
            ? `已撤销「${updated.summary}」并恢复原配置。`
            : `「${updated.summary}」已撤销，无需重复操作。`,
      });
      await invalidateAfterSnapshotUndo(queryClient, updated);
    },
    [patchSnapshotInCache, queryClient],
  );

  const handleUndo = useCallback(
    async (item: ChangeSnapshotSummary) => {
      if (undoingId !== null) return;
      setUndoingId(item.snapshotId);
      setFeedback(null);
      try {
        const result = await ports.changeSnapshots.undo(item.snapshotId, false);
        if (result.status === "undone" || result.status === "already_undone") {
          await applyUndoOutcome(result.status, result.snapshot);
          return;
        }
        setConflictError(null);
        setConflict({
          snapshot: result.snapshot,
          conflictPaths: result.conflictPaths,
          conflictReviewId: result.conflictReviewId,
          notice: null,
        });
      } catch (error) {
        setFeedback({
          tone: "error",
          text: formatUndoErrorMessage(error),
        });
      } finally {
        setUndoingId(null);
      }
    },
    [applyUndoOutcome, ports.changeSnapshots, undoingId],
  );

  const handleConfirmForce = useCallback(async () => {
    if (!conflict || forcePending) return;
    setForcePending(true);
    setConflictError(null);
    try {
      const result = await confirmUndoConflict(
        ports.changeSnapshots,
        conflict.snapshot.snapshotId,
        conflict,
      );
      if (result.status === "undone" || result.status === "already_undone") {
        setConflict(null);
        await applyUndoOutcome(result.status, result.snapshot);
        return;
      }
      setConflict({
        snapshot: result.snapshot,
        conflictPaths: result.conflictPaths,
        conflictReviewId: result.conflictReviewId,
        notice:
          "确认期间检测到新的外部修改，请核对更新后的文件列表后再决定是否恢复。",
      });
    } catch (error) {
      setConflictError(formatUndoErrorMessage(error));
    } finally {
      setForcePending(false);
    }
  }, [applyUndoOutcome, conflict, forcePending, ports.changeSnapshots]);

  const refreshAfterReview = async (
    snapshotId: string,
    outcome: ReviewOutcome,
    reviewSource: HTMLElement | null,
  ) => {
    const fresh = await snapshotsQuery.refetch();
    const kept =
      outcome === "kept" &&
      fresh.isSuccess &&
      !fresh.data.some(
        (row) => row.snapshotId === snapshotId && row.interrupted,
      );
    setFeedback({
      reviewSource,
      tone: kept ? "info" : "warning",
      text: kept
        ? "已保留当前配置，只解除了这条记录的限制。"
        : outcome === "unavailable"
          ? "暂时无法核对当前配置，请刷新变更历史后重新核对。"
          : "无法确认处理结果。请查看最新记录，如仍有中断，请重新核对。",
    });
  };

  const toggleExpanded = (snapshotId: string) => {
    setExpandedIds((current) => {
      const next = new Set(current);
      if (next.has(snapshotId)) next.delete(snapshotId);
      else next.add(snapshotId);
      return next;
    });
  };

  return (
    <>
      <Dialog
        open={open}
        originRef={originRef}
        initialFocusRef={closeRef}
        dismissible={canDismiss}
        onOpenChange={(next) => {
          if (!next && canDismiss) onClose();
        }}
        size="wide"
        title="变更历史"
        description="按时间查看最近的配置变更。撤销只恢复相关配置和记录，不影响云端登录、已发出的请求和已产生的费用。"
        actions={
          <Button
            ref={closeRef}
            onKeyDown={(event) => {
              // WebKit can loop Option+Tab back to this same footer button.
              if (
                event.key === "Tab" &&
                event.altKey &&
                !event.shiftKey &&
                !event.ctrlKey &&
                !event.metaKey &&
                !event.defaultPrevented
              ) {
                filterRef.current?.focus();
                if (filterRef.current === document.activeElement)
                  event.preventDefault();
              }
            }}
            disabled={!canDismiss}
            onClick={() => {
              if (canDismiss) onClose();
            }}
          >
            关闭
          </Button>
        }
      >
        <div className="fy-change-history" data-testid="change-history-dialog">
          {isBrowserPreview ? (
            <InlineNotice tone="info">
              当前为浏览器预览演示记录，刷新后将重置；桌面端将展示本机真实变更快照。
            </InlineNotice>
          ) : null}
          <div className="fy-change-history-toolbar">
            <div className="fy-change-history-toolbar-left">
              <label className="fy-snapshot-filter-toggle">
                <Checkbox
                  ref={filterRef}
                  checked={onlyUndoable}
                  onCheckedChange={(checked) =>
                    setStatusFilter(checked ? "undoable" : "all")
                  }
                  label="仅看可撤销"
                />
                <span>仅看可撤销</span>
              </label>
              {allItems.length > 0 || hasActiveFilter ? (
                <div className="fy-change-history-filters">
                  <select
                    className="fy-control-select fy-change-history-select"
                    aria-label="按领域筛选"
                    value={domainFilter}
                    onChange={(event) =>
                      setDomainFilter(
                        event.target.value as "all" | SnapshotDomainKey,
                      )
                    }
                  >
                    {SNAPSHOT_DOMAIN_OPTIONS.map((option) => (
                      <option key={option.value} value={option.value}>
                        {option.label}
                      </option>
                    ))}
                  </select>
                  <select
                    className="fy-control-select fy-change-history-select"
                    aria-label="按状态筛选"
                    value={statusFilter}
                    onChange={(event) =>
                      setStatusFilter(
                        event.target.value as "all" | SnapshotStatusKey,
                      )
                    }
                  >
                    {SNAPSHOT_STATUS_OPTIONS.map((option) => (
                      <option key={option.value} value={option.value}>
                        {option.label}
                      </option>
                    ))}
                  </select>
                </div>
              ) : null}
              <span className="fy-change-history-count">
                {hasActiveFilter
                  ? `显示 ${visibleItems.length} / 共 ${allItems.length} 条记录 · 可撤销 ${undoableCount} 条`
                  : `共 ${allItems.length} 条记录 · 可撤销 ${undoableCount} 条`}
              </span>
            </div>
            <Button
              disabled={snapshotsQuery.isFetching || undoingId !== null}
              onClick={() => void snapshotsQuery.refetch()}
            >
              {snapshotsQuery.isFetching ? "刷新中…" : "刷新"}
            </Button>
          </div>

          <div
            ref={resultRef}
            tabIndex={-1}
            hidden={!feedback}
            onFocus={(event) =>
              event.currentTarget.scrollIntoView?.({ block: "nearest" })
            }
          >
            {feedback ? (
              <InlineNotice tone={feedback.tone}>{feedback.text}</InlineNotice>
            ) : null}
          </div>

          {snapshotsQuery.isLoading ? (
            <div
              className="fy-change-history-loading"
              role="status"
              aria-live="polite"
            >
              <Spinner label="正在读取变更历史" />
              <span>正在读取变更历史…</span>
            </div>
          ) : snapshotsQuery.isError ? (
            <InlineNotice tone="warning">
              无法读取变更历史，请点击「刷新」重试。
            </InlineNotice>
          ) : visibleItems.length === 0 ? (
            <EmptyState
              title={
                allItems.length === 0
                  ? "暂无变更记录"
                  : onlyUndoable && domainFilter === "all"
                    ? "当前没有可撤销的变更"
                    : "当前筛选条件下没有匹配记录"
              }
              description={
                allItems.length === 0
                  ? "保存模型配置、切换模型或批量分配后，变更记录会自动出现在这里。"
                  : onlyUndoable && domainFilter === "all"
                    ? "取消勾选「仅看可撤销」可查看全部记录。"
                    : "切换领域或状态筛选，或重置筛选查看全部记录。"
              }
              actions={
                allItems.length > 0 && hasActiveFilter ? (
                  <Button
                    onClick={() => {
                      setDomainFilter("all");
                      setStatusFilter("all");
                    }}
                  >
                    重置筛选
                  </Button>
                ) : undefined
              }
            />
          ) : (
            <div
              className="fy-change-history-list"
              role="list"
              aria-label="最近变更记录"
            >
              {visibleItems.map((item) => {
                const action = formatSnapshotActionLabel(item.actionType);
                const status = resolveSnapshotStatus(item);
                const { undoneAt } = item;
                const isUndone = undoneAt !== null;
                const isExpanded = expandedIds.has(item.snapshotId);
                const isBusy = undoingId === item.snapshotId;
                const fullTime = formatFullTimestamp(item.createdAt);
                const relativeTime = formatRelativeTime(item.createdAt);

                return (
                  <article
                    key={item.snapshotId}
                    role="listitem"
                    className={classNames(
                      "fy-snapshot-entry",
                      isUndone && "fy-snapshot-entry-undone",
                    )}
                    data-testid="change-snapshot-entry"
                    data-snapshot-status={status.key}
                  >
                    <div className="fy-snapshot-entry-main">
                      <div className="fy-snapshot-entry-info">
                        <div className="fy-snapshot-meta">
                          <Badge tone={action.tone}>{action.label}</Badge>
                          <Badge tone={status.tone}>{status.label}</Badge>
                          {item.apps.map((app) => (
                            <Badge key={app} tone="neutral">
                              {formatSnapshotAppLabel(app)}
                            </Badge>
                          ))}
                          <time
                            className="fy-snapshot-time"
                            dateTime={item.createdAt}
                            title={fullTime}
                          >
                            {relativeTime} · {fullTime}
                          </time>
                        </div>
                        <p className="fy-snapshot-summary">{item.summary}</p>
                      </div>
                      <div className="fy-snapshot-entry-action">
                        {status.key === "pending_review" ? (
                          <InterruptedConfigAction
                            item={item}
                            disabled={
                              snapshotsQuery.isFetching ||
                              undoingId !== null ||
                              forcePending
                            }
                            resultRef={resultRef}
                            onStart={() => setFeedback(null)}
                            onResult={(outcome, source) =>
                              void refreshAfterReview(
                                item.snapshotId,
                                outcome,
                                source,
                              )
                            }
                          />
                        ) : canUndo(item) ? (
                          <Button
                            disabled={undoingId !== null || forcePending}
                            dialogOriginRef={conflictOriginRef}
                            onClick={() => void handleUndo(item)}
                          >
                            {isBusy ? "撤销中…" : "撤销"}
                          </Button>
                        ) : isUndone ? (
                          <span className="fy-snapshot-undone-tag">
                            撤销于 {formatFullTimestamp(undoneAt)}
                          </span>
                        ) : null}
                      </div>
                    </div>
                    {item.affectedPaths.length > 0 ? (
                      <div className="fy-snapshot-paths-block">
                        <button
                          type="button"
                          className="fy-snapshot-paths-toggle"
                          aria-expanded={isExpanded}
                          onClick={() => toggleExpanded(item.snapshotId)}
                        >
                          {isExpanded ? "收起涉及文件" : "查看涉及文件"}（
                          {item.affectedPaths.length}）
                        </button>
                        {isExpanded ? (
                          <ul className="fy-snapshot-path-list">
                            {item.affectedPaths.map((filePath) => (
                              <li key={filePath}>
                                {fileChangeLabel(item, filePath)}
                                <code>{filePath}</code>
                              </li>
                            ))}
                          </ul>
                        ) : null}
                      </div>
                    ) : null}
                  </article>
                );
              })}
            </div>
          )}

          {open && !isBrowserPreview ? (
            <LegacyCleanup
              disabled={undoingId !== null || forcePending}
              onChange={() =>
                void queryClient.invalidateQueries({
                  queryKey: SNAPSHOT_LIST_KEY,
                })
              }
            />
          ) : null}
        </div>
      </Dialog>

      {conflict !== null ? (
        <UndoConflictDialog
          open
          originRef={conflictOriginRef}
          summary={conflict.snapshot.summary}
          conflictPaths={conflict.conflictPaths}
          conflictNotice={conflict.notice}
          pending={forcePending}
          errorMessage={conflictError}
          onCancel={() => {
            if (forcePending) return;
            setConflictError(null);
            setConflict(null);
          }}
          onConfirmForce={() => {
            void handleConfirmForce();
          }}
        />
      ) : null}
    </>
  );
}

export default ChangeHistoryDialog;
