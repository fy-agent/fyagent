import { useCallback, useMemo, useState } from "react";
import { classNames } from "../../design-system/classNames";
import { Button } from "../../ui/Button";
import { FeatureSearch } from "../../ui/FeatureSearch";
import { Badge, Checkbox, InlineNotice, Tooltip } from "../../ui/primitives";
import "./resource-assignment-matrix.css";

export interface ResourceMatrixTarget {
  readonly id: string;
  readonly label: string;
  readonly installed?: boolean;
}

export interface ResourceMatrixItem {
  readonly id: string;
  readonly name: string;
  readonly subtitle?: string;
  readonly identity?: string;
  readonly apps: Readonly<Record<string, boolean | undefined>>;
  readonly readOnlyTargets?: readonly string[];
  readonly unsupportedTargets?: readonly string[];
}

export interface ResourceMatrixDraftEntry {
  readonly enabled: boolean;
  readonly identity?: string;
}

export type ResourceMatrixDraft = Readonly<
  Record<string, ResourceMatrixDraftEntry>
>;

export interface ResourceMatrixChange {
  readonly itemId: string;
  readonly itemName: string;
  readonly targetId: string;
  readonly targetLabel: string;
  readonly enabled: boolean;
  readonly identity?: string;
}

export interface ResourceMatrixFailedChange {
  readonly itemId: string;
  readonly itemName?: string;
  readonly targetId: string;
  readonly targetLabel?: string;
  readonly reason?: string;
  readonly drifted?: boolean;
}

export interface ResourceMatrixSkippedChange {
  readonly itemId: string;
  readonly itemName?: string;
  readonly targetId: string;
  readonly targetLabel?: string;
  readonly reason?: string;
}

export interface ResourceMatrixApplyOutcome {
  readonly applied: number;
  readonly failed: readonly ResourceMatrixFailedChange[];
  readonly skippedReadOnly?: number;
  readonly skippedItems?: readonly ResourceMatrixSkippedChange[];
}

type MatrixFilterMode = "all" | "partial";

interface MatrixFeedbackDetail {
  readonly key: string;
  readonly itemName: string;
  readonly targetLabel: string;
  readonly kind: "failed" | "skipped";
  readonly reason: string;
}

interface MatrixFeedback {
  readonly tone: "info" | "warning" | "error";
  readonly summary: string;
  readonly details: readonly MatrixFeedbackDetail[];
}

function cellKey(itemId: string, targetId: string): string {
  return `${itemId}\u0000${targetId}`;
}

export function resolvePendingMatrixChanges(
  draft: ResourceMatrixDraft,
  items: readonly ResourceMatrixItem[],
  targets: readonly ResourceMatrixTarget[],
): ResourceMatrixChange[] {
  const list: ResourceMatrixChange[] = [];
  for (const item of items) {
    for (const target of targets) {
      const key = cellKey(item.id, target.id);
      if (!(key in draft)) continue;
      if (
        item.readOnlyTargets?.includes(target.id) ||
        item.unsupportedTargets?.includes(target.id)
      ) {
        continue;
      }
      const entry = draft[key];
      const currentEnabled = Boolean(item.apps[target.id]);
      if (currentEnabled === entry.enabled) continue;
      const identity = entry.identity ?? item.identity;
      list.push({
        itemId: item.id,
        itemName: item.name,
        targetId: target.id,
        targetLabel: target.label,
        enabled: entry.enabled,
        ...(identity !== undefined ? { identity } : {}),
      });
    }
  }
  return list;
}

export function ResourceAssignmentMatrix({
  kind,
  items,
  targets,
  busy = false,
  emptyTitle,
  emptyDescription,
  draft: controlledDraft,
  onDraftChange,
  onSelectItem,
  onApplyChanges,
}: {
  kind: "Skills" | "MCP";
  items: readonly ResourceMatrixItem[];
  targets: readonly ResourceMatrixTarget[];
  busy?: boolean;
  emptyTitle?: string;
  emptyDescription?: string;
  draft?: ResourceMatrixDraft;
  onDraftChange?: (
    updater:
      | ResourceMatrixDraft
      | ((current: ResourceMatrixDraft) => ResourceMatrixDraft),
  ) => void;
  onSelectItem?: (itemId: string) => void;
  onApplyChanges: (
    changes: readonly ResourceMatrixChange[],
  ) => Promise<ResourceMatrixApplyOutcome>;
}) {
  const [search, setSearch] = useState("");
  const [filterMode, setFilterMode] = useState<MatrixFilterMode>("all");
  const [installedOnly, setInstalledOnly] = useState(false);
  const [uncontrolledDraft, setUncontrolledDraft] =
    useState<ResourceMatrixDraft>({});
  const [previewOpen, setPreviewOpen] = useState(false);
  const [applying, setApplying] = useState(false);
  const [feedback, setFeedback] = useState<MatrixFeedback | null>(null);

  const isControlled = controlledDraft !== undefined && onDraftChange != null;
  const draft = isControlled ? controlledDraft : uncontrolledDraft;
  const updateDraft = useCallback(
    (
      updater:
        | ResourceMatrixDraft
        | ((current: ResourceMatrixDraft) => ResourceMatrixDraft),
    ) => {
      if (isControlled) {
        onDraftChange(updater);
      } else {
        setUncontrolledDraft(updater);
      }
    },
    [isControlled, onDraftChange],
  );

  const hasInstallSignal = useMemo(
    () => targets.some((target) => target.installed !== undefined),
    [targets],
  );

  const visibleTargets = useMemo(() => {
    if (!installedOnly || !hasInstallSignal) return targets;
    return targets.filter((target) => target.installed === true);
  }, [targets, installedOnly, hasInstallSignal]);

  const itemById = useMemo(
    () => new Map(items.map((item) => [item.id, item])),
    [items],
  );
  const targetById = useMemo(
    () => new Map(targets.map((target) => [target.id, target])),
    [targets],
  );

  const pendingChanges = useMemo(
    () => resolvePendingMatrixChanges(draft, items, targets),
    [draft, items, targets],
  );

  const preDriftedKeys = useMemo(() => {
    const keys = new Set<string>();
    for (const change of pendingChanges) {
      const key = cellKey(change.itemId, change.targetId);
      const entry = draft[key];
      const item = itemById.get(change.itemId);
      if (
        entry?.identity !== undefined &&
        item?.identity !== undefined &&
        entry.identity !== item.identity
      ) {
        keys.add(key);
      }
    }
    return keys;
  }, [pendingChanges, draft, itemById]);

  const enableCount = useMemo(
    () => pendingChanges.filter((change) => change.enabled).length,
    [pendingChanges],
  );
  const disableCount = pendingChanges.length - enableCount;

  const visibleItems = useMemo(() => {
    const query = search.trim().toLocaleLowerCase();
    return items.filter((item) => {
      if (query) {
        const hay =
          `${item.name} ${item.id} ${item.subtitle ?? ""}`.toLocaleLowerCase();
        if (!hay.includes(query)) return false;
      }
      if (filterMode === "partial") {
        const editableTargets = visibleTargets.filter(
          (target) => !item.unsupportedTargets?.includes(target.id),
        );
        if (editableTargets.length === 0) return false;
        const enabledTargets = editableTargets.filter((target) => {
          const key = cellKey(item.id, target.id);
          return key in draft
            ? draft[key].enabled
            : Boolean(item.apps[target.id]);
        }).length;
        // Show rows that are not enabled across all editable targets (either partial or unassigned).
        return enabledTargets < editableTargets.length;
      }
      return true;
    });
  }, [items, search, filterMode, visibleTargets, draft]);

  const hiddenPendingKeys = useMemo(() => {
    const visibleItemIds = new Set(visibleItems.map((item) => item.id));
    const visibleTargetIds = new Set(visibleTargets.map((target) => target.id));
    const hidden = new Set<string>();
    for (const change of pendingChanges) {
      if (
        !visibleItemIds.has(change.itemId) ||
        !visibleTargetIds.has(change.targetId)
      ) {
        hidden.add(cellKey(change.itemId, change.targetId));
      }
    }
    return hidden;
  }, [pendingChanges, visibleItems, visibleTargets]);

  const showPreview = previewOpen && pendingChanges.length > 0;
  const locked = busy || applying;

  const toggleCell = (
    item: ResourceMatrixItem,
    target: ResourceMatrixTarget,
    nextEnabled: boolean,
  ) => {
    if (locked) return;
    if (
      item.readOnlyTargets?.includes(target.id) ||
      item.unsupportedTargets?.includes(target.id)
    ) {
      return;
    }
    const key = cellKey(item.id, target.id);
    const baseline = Boolean(item.apps[target.id]);
    setFeedback(null);
    updateDraft((current) => {
      const next: Record<string, ResourceMatrixDraftEntry> = { ...current };
      if (nextEnabled === baseline) {
        delete next[key];
      } else {
        next[key] =
          item.identity !== undefined
            ? { enabled: nextEnabled, identity: item.identity }
            : { enabled: nextEnabled };
      }
      return next;
    });
  };

  const removeDraftKey = (key: string) => {
    if (locked) return;
    setFeedback(null);
    updateDraft((current) => {
      const next: Record<string, ResourceMatrixDraftEntry> = { ...current };
      delete next[key];
      return next;
    });
  };

  const handleApply = async () => {
    if (locked || pendingChanges.length === 0) return;
    setApplying(true);
    setFeedback(null);
    const submittedByKey = new Map(
      pendingChanges.map((change) => [
        cellKey(change.itemId, change.targetId),
        change,
      ]),
    );
    const preDriftedFailures: ResourceMatrixFailedChange[] = [];
    const eligibleChanges: ResourceMatrixChange[] = [];
    for (const change of pendingChanges) {
      const key = cellKey(change.itemId, change.targetId);
      if (preDriftedKeys.has(key)) {
        preDriftedFailures.push({
          itemId: change.itemId,
          itemName: change.itemName,
          targetId: change.targetId,
          targetLabel: change.targetLabel,
          reason: "资源内容已变化，未应用更改，请核对后重新选择",
          drifted: true,
        });
      } else {
        eligibleChanges.push(change);
      }
    }

    try {
      const outcome: ResourceMatrixApplyOutcome =
        eligibleChanges.length > 0
          ? await onApplyChanges(eligibleChanges)
          : { applied: 0, failed: [], skippedReadOnly: 0, skippedItems: [] };

      const allFailed = [...preDriftedFailures, ...outcome.failed];
      const retryableFailedKeys = new Set(
        allFailed
          .filter((entry) => !entry.drifted)
          .map((entry) => cellKey(entry.itemId, entry.targetId)),
      );
      const driftedCount = allFailed.filter((entry) => entry.drifted).length;
      const skippedItems = outcome.skippedItems ?? [];
      const skippedCount = Math.max(
        outcome.skippedReadOnly ?? 0,
        skippedItems.length,
      );

      updateDraft((current) => {
        if (retryableFailedKeys.size === 0) return {};
        const retained: Record<string, ResourceMatrixDraftEntry> = {};
        for (const [key, value] of Object.entries(current)) {
          if (retryableFailedKeys.has(key)) retained[key] = value;
        }
        return retained;
      });
      setPreviewOpen(false);

      const resolveLabel = (
        itemId: string,
        targetId: string,
        itemName?: string,
        targetLabel?: string,
      ) => {
        const submitted = submittedByKey.get(cellKey(itemId, targetId));
        return {
          itemName:
            itemName ??
            submitted?.itemName ??
            itemById.get(itemId)?.name ??
            itemId,
          targetLabel:
            targetLabel ??
            submitted?.targetLabel ??
            targetById.get(targetId)?.label ??
            targetId,
        };
      };

      const details: MatrixFeedbackDetail[] = [
        ...allFailed.map((entry, index) => {
          const resolved = resolveLabel(
            entry.itemId,
            entry.targetId,
            entry.itemName,
            entry.targetLabel,
          );
          return {
            key: `failed:${entry.itemId}:${entry.targetId}:${index}`,
            itemName: resolved.itemName,
            targetLabel: resolved.targetLabel,
            kind: "failed" as const,
            reason:
              entry.reason ??
              (entry.drifted
                ? "资源内容已变化，未应用更改"
                : "写入或状态确认失败"),
          };
        }),
        ...skippedItems.map((entry, index) => {
          const resolved = resolveLabel(
            entry.itemId,
            entry.targetId,
            entry.itemName,
            entry.targetLabel,
          );
          return {
            key: `skipped:${entry.itemId}:${entry.targetId}:${index}`,
            itemName: resolved.itemName,
            targetLabel: resolved.targetLabel,
            kind: "skipped" as const,
            reason: entry.reason ?? "目标为只读，已跳过",
          };
        }),
      ];

      if (allFailed.length > 0) {
        const parts = [
          `已应用 ${outcome.applied} 项`,
          `${allFailed.length} 项未完成`,
        ];
        if (skippedCount > 0) {
          parts.push(`${skippedCount} 项因目标只读已跳过`);
        }
        const suffix =
          retryableFailedKeys.size > 0 && driftedCount > 0
            ? "可重试项已保留在草稿中，已变化资源请核对后重新选择。"
            : retryableFailedKeys.size > 0
              ? "已保留在草稿中可重试。"
              : "资源已变化，未自动应用，请核对后重新选择。";
        setFeedback({
          tone: "warning",
          summary: `${parts.join("，")}，${suffix}`,
          details,
        });
      } else if (skippedCount > 0) {
        setFeedback({
          tone: "warning",
          summary:
            outcome.applied > 0
              ? `已应用 ${outcome.applied} 项 ${kind} 分配变更，${skippedCount} 项因目标只读已跳过。`
              : `未执行写入，${skippedCount} 项因目标只读已跳过。`,
          details,
        });
      } else {
        setFeedback({
          tone: "info",
          summary: `已完成 ${outcome.applied} 项 ${kind} 分配变更。`,
          details: [],
        });
      }
    } catch {
      setFeedback({
        tone: "error",
        summary: "应用分配变更失败，草稿已保留，请刷新状态后重试。",
        details: [],
      });
    } finally {
      setApplying(false);
    }
  };

  const noInstalledTargets =
    installedOnly && hasInstallSignal && visibleTargets.length === 0;

  return (
    <section
      className="fy-matrix-root"
      aria-label={`${kind} 跨软件分配矩阵`}
      data-testid="resource-assignment-matrix"
    >
      <div className="fy-matrix-toolbar">
        <div className="fy-matrix-search">
          <FeatureSearch
            ariaLabel={`筛选 ${kind}`}
            placeholder={`按名称或标识筛选 ${kind}`}
            value={search}
            onValueChange={setSearch}
          />
        </div>
        <div className="fy-matrix-filters" role="group" aria-label="矩阵筛选">
          <Button
            className={classNames(
              filterMode === "all" && "fy-matrix-filter-active",
            )}
            aria-pressed={filterMode === "all"}
            onClick={() => setFilterMode("all")}
          >
            全部 ({items.length})
          </Button>
          <Button
            className={classNames(
              filterMode === "partial" && "fy-matrix-filter-active",
            )}
            aria-pressed={filterMode === "partial"}
            onClick={() => setFilterMode("partial")}
          >
            仅看未全部分配
          </Button>
          {hasInstallSignal ? (
            <Button
              className={classNames(installedOnly && "fy-matrix-filter-active")}
              aria-pressed={installedOnly}
              onClick={() => setInstalledOnly((prev) => !prev)}
            >
              仅看已安装软件
            </Button>
          ) : null}
        </div>
      </div>

      {pendingChanges.length > 0 ? (
        <div
          className="fy-matrix-draft-bar"
          role="region"
          aria-label="待提交分配草稿"
          aria-live="polite"
          data-testid="matrix-draft-bar"
        >
          <div className="fy-matrix-draft-head">
            <div className="fy-matrix-draft-summary">
              <strong>待变更 {pendingChanges.length} 项</strong>
              <span className="fy-matrix-draft-counts">
                启用 {enableCount} · 停用 {disableCount}
              </span>
              {hiddenPendingKeys.size > 0 ? (
                <Badge tone="warning">
                  含 {hiddenPendingKeys.size} 项当前已筛选隐藏
                </Badge>
              ) : null}
            </div>
            <div className="fy-matrix-draft-actions">
              <Button
                disabled={locked}
                aria-expanded={showPreview}
                onClick={() => setPreviewOpen((prev) => !prev)}
              >
                {showPreview ? "收起明细" : "查看明细"}
              </Button>
              <Button
                disabled={locked}
                onClick={() => {
                  updateDraft({});
                  setPreviewOpen(false);
                  setFeedback(null);
                }}
              >
                放弃更改
              </Button>
              {showPreview ? (
                <Button
                  className="fy-control-button-primary"
                  disabled={locked}
                  onClick={() => void handleApply()}
                >
                  {applying
                    ? "正在应用…"
                    : `确认应用 (${pendingChanges.length})`}
                </Button>
              ) : (
                <Button
                  className="fy-control-button-primary"
                  disabled={locked}
                  onClick={() => setPreviewOpen(true)}
                >
                  应用更改 ({pendingChanges.length})
                </Button>
              )}
            </div>
          </div>

          {showPreview ? (
            <div
              className="fy-matrix-draft-preview"
              data-testid="matrix-draft-preview"
              aria-label="待提交变更明细"
            >
              <p className="fy-matrix-draft-preview-note">
                {hiddenPendingKeys.size > 0
                  ? `以下共 ${pendingChanges.length} 项变更（其中 ${hiddenPendingKeys.size} 项被当前筛选条件隐藏，也将一并提交），核对无误后点击“确认应用”写入：`
                  : `以下共 ${pendingChanges.length} 项变更，核对无误后点击“确认应用”写入：`}
              </p>
              <ul className="fy-matrix-draft-list">
                {pendingChanges.map((change) => {
                  const key = cellKey(change.itemId, change.targetId);
                  const isHidden = hiddenPendingKeys.has(key);
                  const isDrifted = preDriftedKeys.has(key);
                  return (
                    <li key={key} className="fy-matrix-draft-item">
                      <div className="fy-matrix-draft-item-main">
                        <span className="fy-matrix-draft-item-name">
                          {change.itemName}
                        </span>
                        <span
                          className="fy-matrix-draft-item-sep"
                          aria-hidden="true"
                        >
                          ·
                        </span>
                        <span className="fy-matrix-draft-item-target">
                          {change.targetLabel}
                        </span>
                      </div>
                      <div className="fy-matrix-draft-item-tags">
                        <Badge tone={change.enabled ? "accent" : "neutral"}>
                          {change.enabled ? "启用" : "停用"}
                        </Badge>
                        {isHidden ? (
                          <Badge tone="warning">当前已筛选隐藏</Badge>
                        ) : null}
                        {isDrifted ? (
                          <Badge tone="warning">资源已变化</Badge>
                        ) : null}
                        <button
                          type="button"
                          className="fy-matrix-draft-remove"
                          disabled={locked}
                          aria-label={`移除 ${change.itemName} · ${change.targetLabel} 草稿`}
                          onClick={() => removeDraftKey(key)}
                        >
                          移除
                        </button>
                      </div>
                    </li>
                  );
                })}
              </ul>
            </div>
          ) : null}
        </div>
      ) : null}

      {feedback ? (
        <InlineNotice tone={feedback.tone}>
          <div className="fy-matrix-feedback">
            <p className="fy-matrix-feedback-summary">{feedback.summary}</p>
            {feedback.details.length > 0 ? (
              <ul className="fy-matrix-feedback-list" aria-label="变更执行明细">
                {feedback.details.map((detail) => (
                  <li key={detail.key} className="fy-matrix-feedback-item">
                    <strong>
                      {detail.itemName} · {detail.targetLabel}
                    </strong>
                    <span>：{detail.reason}</span>
                  </li>
                ))}
              </ul>
            ) : null}
          </div>
        </InlineNotice>
      ) : null}

      {visibleTargets.length === 0 ? (
        <div className="fy-matrix-empty">
          <strong>
            {noInstalledTargets
              ? "未检测到已安装的软件"
              : "暂无可分配的目标软件"}
          </strong>
          <p>
            {noInstalledTargets
              ? "当前没有已安装的目标软件。可关闭“仅看已安装软件”以查看全部目标。"
              : "当前没有可配置的目标软件。"}
          </p>
          {noInstalledTargets ? (
            <div className="fy-matrix-empty-actions">
              <Button onClick={() => setInstalledOnly(false)}>
                显示全部软件
              </Button>
            </div>
          ) : null}
        </div>
      ) : visibleItems.length === 0 ? (
        <div className="fy-matrix-empty">
          <strong>{emptyTitle ?? `暂无可显示的 ${kind}`}</strong>
          <p>
            {search.trim() || filterMode === "partial"
              ? "调整筛选条件即可查看其余条目。"
              : (emptyDescription ??
                `安装或添加 ${kind} 后可在此一屏查看与分配。`)}
          </p>
        </div>
      ) : (
        <div className="fy-matrix-scroll" tabIndex={0}>
          <table className="fy-matrix-table">
            <thead>
              <tr>
                <th
                  scope="col"
                  className="fy-matrix-sticky-col fy-matrix-head-name"
                >
                  {kind} 名称
                </th>
                {visibleTargets.map((target) => (
                  <th
                    key={target.id}
                    scope="col"
                    className="fy-matrix-target-col"
                  >
                    <div className="fy-matrix-target-head">
                      <span className="fy-matrix-target-label">
                        {target.label}
                      </span>
                      {target.installed !== undefined ? (
                        <Badge tone={target.installed ? "accent" : "neutral"}>
                          {target.installed ? "已安装" : "未安装"}
                        </Badge>
                      ) : null}
                    </div>
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {visibleItems.map((item) => (
                <tr key={item.id}>
                  <th
                    scope="row"
                    className="fy-matrix-sticky-col fy-matrix-row-head"
                  >
                    <div className="fy-matrix-item-meta">
                      {onSelectItem ? (
                        <button
                          type="button"
                          className="fy-matrix-item-link"
                          title={item.name}
                          onClick={() => onSelectItem(item.id)}
                        >
                          {item.name}
                        </button>
                      ) : (
                        <span className="fy-matrix-item-name" title={item.name}>
                          {item.name}
                        </span>
                      )}
                      {item.subtitle ? (
                        <span
                          className="fy-matrix-item-subtitle"
                          title={item.subtitle}
                        >
                          {item.subtitle}
                        </span>
                      ) : null}
                    </div>
                  </th>
                  {visibleTargets.map((target) => {
                    const unsupported = item.unsupportedTargets?.includes(
                      target.id,
                    );
                    const readOnly = item.readOnlyTargets?.includes(target.id);
                    const key = cellKey(item.id, target.id);
                    const baseline = Boolean(item.apps[target.id]);
                    const isDirty =
                      key in draft && draft[key].enabled !== baseline;
                    const checked = isDirty ? draft[key].enabled : baseline;

                    if (unsupported) {
                      return (
                        <td
                          key={target.id}
                          className="fy-matrix-cell fy-matrix-cell-unsupported"
                        >
                          <span
                            aria-label={`${item.name} 不支持 ${target.label}`}
                          >
                            —
                          </span>
                        </td>
                      );
                    }

                    if (readOnly) {
                      return (
                        <td
                          key={target.id}
                          className="fy-matrix-cell fy-matrix-cell-readonly"
                        >
                          <Tooltip label="只读链接资源，请在原来源管理，不可在此修改">
                            <span
                              className="fy-matrix-readonly-pill"
                              tabIndex={0}
                              aria-label={`${item.name} 在 ${target.label} 为只读链接`}
                            >
                              {baseline ? "只读" : "锁定"}
                            </span>
                          </Tooltip>
                        </td>
                      );
                    }

                    return (
                      <td
                        key={target.id}
                        className={classNames(
                          "fy-matrix-cell",
                          isDirty && "fy-matrix-cell-dirty",
                        )}
                      >
                        <div className="fy-matrix-cell-inner">
                          <Checkbox
                            checked={checked}
                            disabled={locked}
                            label={`${item.name} · ${target.label}`}
                            onCheckedChange={(next) =>
                              toggleCell(item, target, next)
                            }
                          />
                        </div>
                      </td>
                    );
                  })}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </section>
  );
}
