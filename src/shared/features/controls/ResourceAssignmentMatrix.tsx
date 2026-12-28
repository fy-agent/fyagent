import {
  useCallback,
  useId,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
} from "react";
import { classNames } from "../../design-system/classNames";
import { Button } from "../../ui/Button";
import { FeatureSearch } from "../../ui/FeatureSearch";
import { Badge, Checkbox, InlineNotice, Tooltip } from "../../ui/primitives";
import { revealField, useVisibleFocus } from "../../ui/useVisibleFocus";
import "./resource-assignment-matrix.css";

export interface ResourceMatrixTarget {
  readonly id: string;
  readonly label: string;
  readonly installed?: boolean;
  readonly collapsed?: boolean;
  readonly revokeOnly?: boolean;
}

export type ResourceMatrixPermissionPreset = "write" | "read" | "unknown";
export type ResourceMatrixAuditDrift = "changed" | "current" | "unknown";

export interface ResourceMatrixItem {
  readonly id: string;
  readonly name: string;
  readonly subtitle?: string;
  readonly identity?: string;
  readonly apps: Readonly<Record<string, boolean | undefined>>;
  readonly readOnlyTargets?: readonly string[];
  readonly lockedTargets?: readonly string[];
  readonly unsupportedTargets?: readonly string[];
  readonly permissionPreset?: ResourceMatrixPermissionPreset;
  readonly auditDrift?: ResourceMatrixAuditDrift;
}

export interface ResourceMatrixDraftEntry {
  readonly verifyOnly?: boolean;
  readonly enabled: boolean;
  readonly identity?: string;
}

export type ResourceMatrixDraft = Readonly<
  Record<string, ResourceMatrixDraftEntry>
>;

export interface ResourceMatrixChange {
  readonly verifyOnly?: boolean;
  readonly itemId: string;
  readonly itemName: string;
  readonly targetId: string;
  readonly targetLabel: string;
  readonly enabled: boolean;
  readonly identity?: string;
}

export interface ResourceMatrixFailedChange {
  readonly verifyOnly?: boolean;
  readonly itemId: string;
  readonly itemName?: string;
  readonly targetId: string;
  readonly targetLabel?: string;
  readonly reason?: string;
  readonly drifted?: boolean;
  readonly pendingVerification?: boolean;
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

type MatrixFilterMode = "all" | "enabled" | "disabled" | "partial" | "draft";

type MatrixAuditFilterMode =
  | "all"
  | "write"
  | "read"
  | "permission-unknown"
  | "changed"
  | "drift-unknown";

const MATRIX_AUDIT_FILTER_OPTIONS: readonly {
  readonly value: MatrixAuditFilterMode;
  readonly label: string;
}[] = [
  { value: "all", label: "全部权限与变化" },
  { value: "write", label: "可写或外发预设" },
  { value: "read", label: "只读预设" },
  { value: "permission-unknown", label: "权限未知" },
  { value: "changed", label: "已变化" },
  { value: "drift-unknown", label: "变化待核对" },
];

function parseAuditFilterMode(value: string): MatrixAuditFilterMode {
  switch (value) {
    case "all":
    case "write":
    case "read":
    case "permission-unknown":
    case "changed":
    case "drift-unknown":
      return value;
    default:
      return "all";
  }
}

function getAuditFilterBoundaryNote(
  filter: MatrixAuditFilterMode,
): string | null {
  switch (filter) {
    case "all":
      return null;
    case "write":
    case "read":
    case "permission-unknown":
      return "预设只供核对。其他软件实际可读写的内容，请到对应软件查看。";
    case "changed":
    case "drift-unknown":
      return "这里只显示上次检查的结果。需要更新时，请在服务详情中重新检查。";
  }
}

function normalizePermissionPreset(
  preset: ResourceMatrixItem["permissionPreset"],
): ResourceMatrixPermissionPreset {
  if (preset === "write" || preset === "read") return preset;
  return "unknown";
}

function normalizeAuditDrift(
  drift: ResourceMatrixItem["auditDrift"],
): ResourceMatrixAuditDrift {
  if (drift === "changed" || drift === "current") return drift;
  return "unknown";
}

function matchesAuditFilter(
  item: ResourceMatrixItem,
  filter: MatrixAuditFilterMode,
  draftDriftedItemIds: ReadonlySet<string>,
  failedDriftedItemIds: ReadonlySet<string>,
): boolean {
  if (filter === "all") return true;
  if (
    filter === "write" ||
    filter === "read" ||
    filter === "permission-unknown"
  ) {
    const preset = normalizePermissionPreset(item.permissionPreset);
    if (filter === "permission-unknown") return preset === "unknown";
    return preset === filter;
  }
  const baseDrift = normalizeAuditDrift(item.auditDrift);
  const isChanged =
    baseDrift === "changed" ||
    draftDriftedItemIds.has(item.id) ||
    failedDriftedItemIds.has(item.id);
  if (filter === "changed") return isChanged;
  return !isChanged && baseDrift === "unknown";
}

interface MatrixFeedbackDetail {
  readonly key: string;
  readonly itemId: string;
  readonly itemName: string;
  readonly targetLabel: string;
  readonly kind: "failed" | "skipped";
  readonly reason: string;
  readonly drifted?: boolean;
}

interface MatrixFeedback {
  readonly awaiting?: readonly ResourceMatrixFailedChange[];
  readonly tone: "info" | "warning" | "error";
  readonly summary: string;
  readonly details: readonly MatrixFeedbackDetail[];
}

function cellKey(itemId: string, targetId: string): string {
  return `${itemId}\u0000${targetId}`;
}

function rowLinkCellKey(itemId: string): string {
  return `${itemId}\u0000__row__`;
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
        item.lockedTargets?.includes(target.id) ||
        item.readOnlyTargets?.includes(target.id) ||
        item.unsupportedTargets?.includes(target.id)
      ) {
        continue;
      }
      const entry = draft[key];
      const currentEnabled = Boolean(item.apps[target.id]);
      if (target.revokeOnly && entry.enabled && !currentEnabled) {
        continue;
      }
      const identity = entry.identity ?? item.identity;
      list.push({
        itemId: item.id,
        itemName: item.name,
        targetId: target.id,
        targetLabel: target.label,
        enabled: entry.enabled,
        ...(entry.verifyOnly || currentEnabled === entry.enabled
          ? { verifyOnly: true }
          : {}),
        ...(identity !== undefined ? { identity } : {}),
      });
    }
  }
  return list;
}

function moveMatrixGridFocus(
  event: KeyboardEvent<HTMLTableElement>,
  onActivateCell: (key: string) => void,
): void {
  if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
  const delta =
    event.key === "ArrowRight"
      ? [0, 1]
      : event.key === "ArrowLeft"
        ? [0, -1]
        : event.key === "ArrowDown"
          ? [1, 0]
          : event.key === "ArrowUp"
            ? [-1, 0]
            : null;
  if (!delta) return;
  const target = event.target instanceof HTMLElement ? event.target : null;
  const cell = target?.closest("tbody th, tbody td");
  const row = cell?.parentElement;
  const tbody = row?.parentElement;
  if (!cell || !row || !tbody) return;
  const rows = Array.from(
    tbody.querySelectorAll<HTMLTableRowElement>(":scope > tr"),
  );
  const rowIndex = rows.indexOf(row as HTMLTableRowElement);
  const cells = Array.from(
    row.querySelectorAll<HTMLTableCellElement>(":scope > th, :scope > td"),
  );
  const colIndex = cells.indexOf(cell as HTMLTableCellElement);
  if (rowIndex < 0 || colIndex < 0) return;

  let nextRow = rowIndex + delta[0];
  let nextCol = colIndex + delta[1];
  while (
    nextRow >= 0 &&
    nextRow < rows.length &&
    nextCol >= 0 &&
    nextCol < cells.length
  ) {
    const candidateCell = rows[nextRow].querySelectorAll<HTMLTableCellElement>(
      ":scope > th, :scope > td",
    )[nextCol];
    const focusable = candidateCell?.querySelector<HTMLElement>(
      "input:not(:disabled), button:not(:disabled), .fy-matrix-readonly-pill",
    );
    if (focusable) {
      event.preventDefault();
      const nextKey = focusable.dataset.matrixCellKey;
      if (nextKey) {
        onActivateCell(nextKey);
      }
      focusable.focus();
      return;
    }
    nextRow += delta[0];
    nextCol += delta[1];
  }
}

// WebKit can leave Tab focus outside the scroller or under the sticky name
// column on Shift+Tab. Reveal the column heading along with its checkbox.
function revealMatrixCell(field: HTMLElement, pane: HTMLElement) {
  if (field.closest("tbody"))
    revealField(field, pane, pane.querySelector("thead th"));
  const cell = field.closest("td");
  const label = cell?.parentElement?.querySelector("th");
  if (!cell || !label || pane.scrollWidth <= pane.clientWidth) return;
  const start = pane.getBoundingClientRect().left + pane.clientLeft;
  const left = Math.max(start, label.getBoundingClientRect().right);
  const right = start + pane.clientWidth;
  const box = field.getBoundingClientRect();
  const column = cell.getBoundingClientRect();
  if (box.left < left) pane.scrollLeft += Math.floor(column.left - left);
  else if (box.right > right)
    pane.scrollLeft += Math.ceil(column.right - right);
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
  const visibleFocus = useVisibleFocus(revealMatrixCell);
  const auditFilterNoteId = useId();
  const isMcp = kind === "MCP";
  const [search, setSearch] = useState("");
  const [filterMode, setFilterMode] = useState<MatrixFilterMode>("all");
  const [auditFilter, setAuditFilter] = useState<MatrixAuditFilterMode>("all");
  const [installedOnly, setInstalledOnly] = useState(false);
  const [showCollapsedTargets, setShowCollapsedTargets] = useState(false);
  const [uncontrolledDraft, setUncontrolledDraft] =
    useState<ResourceMatrixDraft>({});
  const [previewOpen, setPreviewOpen] = useState(false);
  const [confirmedHiddenKey, setConfirmedHiddenKey] = useState<string | null>(
    null,
  );
  const [applying, setApplying] = useState(false);
  const applyingRef = useRef(false);
  const [feedback, setFeedback] = useState<MatrixFeedback | null>(null);
  const [liveAnnouncement, setLiveAnnouncement] = useState("");
  const [activeCellKey, setActiveCellKey] = useState<string | null>(null);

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

  const collapsedTargets = useMemo(
    () => targets.filter((target) => target.collapsed === true),
    [targets],
  );

  const hasInstallSignal = useMemo(
    () => targets.some((target) => target.installed !== undefined),
    [targets],
  );

  const statusTargets = useMemo(() => {
    if (!installedOnly || !hasInstallSignal) return targets;
    return targets.filter((target) => target.installed === true);
  }, [targets, installedOnly, hasInstallSignal]);

  const visibleTargets = useMemo(
    () =>
      showCollapsedTargets
        ? statusTargets
        : statusTargets.filter((target) => !target.collapsed),
    [statusTargets, showCollapsedTargets],
  );

  const firstCollapsedTargetId = useMemo(
    () => visibleTargets.find((target) => target.collapsed === true)?.id,
    [visibleTargets],
  );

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

  const pendingItemIds = useMemo(
    () => new Set(pendingChanges.map((change) => change.itemId)),
    [pendingChanges],
  );

  const statusCounts = useMemo(() => {
    let enabled = 0;
    let disabled = 0;
    for (const item of items) {
      const supportedTargets = statusTargets.filter(
        (target) => !item.unsupportedTargets?.includes(target.id),
      );
      if (supportedTargets.length === 0) continue;
      const hasAppliedEnabled = supportedTargets.some((target) =>
        Boolean(item.apps[target.id]),
      );
      if (hasAppliedEnabled) {
        enabled += 1;
      } else {
        disabled += 1;
      }
    }
    return {
      enabled,
      disabled,
      draft: pendingItemIds.size,
    };
  }, [items, statusTargets, pendingItemIds]);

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

  const draftDriftedItemIds = useMemo(() => {
    const ids = new Set<string>();
    for (const change of pendingChanges) {
      if (preDriftedKeys.has(cellKey(change.itemId, change.targetId))) {
        ids.add(change.itemId);
      }
    }
    return ids;
  }, [pendingChanges, preDriftedKeys]);

  const visibleFeedback = useMemo(() => {
    if (!feedback) return null;
    if (
      feedback.awaiting?.length &&
      !feedback.awaiting.some(({ itemId, targetId }) =>
        itemById.get(itemId)?.lockedTargets?.includes(targetId),
      )
    ) {
      return null;
    }
    return feedback;
  }, [feedback, itemById]);

  const failedDriftedItemIds = useMemo(() => {
    const ids = new Set<string>();
    if (!visibleFeedback) return ids;
    for (const detail of visibleFeedback.details) {
      if (detail.kind === "failed" && detail.drifted) {
        ids.add(detail.itemId);
      }
    }
    return ids;
  }, [visibleFeedback]);

  const activeAuditFilter: MatrixAuditFilterMode = isMcp ? auditFilter : "all";
  const auditFilterNote = getAuditFilterBoundaryNote(activeAuditFilter);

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
      if (
        !matchesAuditFilter(
          item,
          activeAuditFilter,
          draftDriftedItemIds,
          failedDriftedItemIds,
        )
      ) {
        return false;
      }
      if (filterMode === "draft") {
        return pendingItemIds.has(item.id);
      }
      if (filterMode === "all") {
        return true;
      }
      if (filterMode === "enabled" || filterMode === "disabled") {
        const supportedStatusTargets = statusTargets.filter(
          (target) => !item.unsupportedTargets?.includes(target.id),
        );
        if (supportedStatusTargets.length === 0) return false;
        if (filterMode === "enabled") {
          return supportedStatusTargets.some((target) =>
            Boolean(item.apps[target.id]),
          );
        }
        return supportedStatusTargets.every((target) => !item.apps[target.id]);
      }
      if (filterMode === "partial") {
        const supportedTargets = statusTargets.filter(
          (target) =>
            !target.revokeOnly && !item.unsupportedTargets?.includes(target.id),
        );
        if (supportedTargets.length === 0) return false;
        const enabledTargets = supportedTargets.filter((target) => {
          const key = cellKey(item.id, target.id);
          return !item.readOnlyTargets?.includes(target.id) && key in draft
            ? draft[key].enabled
            : Boolean(item.apps[target.id]);
        }).length;
        // Show rows that are not enabled across all editable targets (either partial or unassigned).
        return enabledTargets < supportedTargets.length;
      }
      return true;
    });
  }, [
    items,
    search,
    activeAuditFilter,
    draftDriftedItemIds,
    failedDriftedItemIds,
    filterMode,
    statusTargets,
    draft,
    pendingItemIds,
  ]);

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

  const visiblePendingChanges = useMemo(
    () =>
      pendingChanges.filter(
        (change) =>
          !hiddenPendingKeys.has(cellKey(change.itemId, change.targetId)),
      ),
    [pendingChanges, hiddenPendingKeys],
  );

  const hiddenPendingCount = hiddenPendingKeys.size;
  const visiblePendingCount = visiblePendingChanges.length;
  const hiddenPendingSignature = useMemo(
    () => Array.from(hiddenPendingKeys).sort().join("\u0001"),
    [hiddenPendingKeys],
  );
  const hiddenConfirmed =
    hiddenPendingCount > 0 && confirmedHiddenKey === hiddenPendingSignature;

  const showPreview = previewOpen && pendingChanges.length > 0;
  const locked = busy || applying;

  const focusableCellKeys = useMemo(() => {
    const keys: string[] = [];
    for (const item of visibleItems) {
      if (onSelectItem && !locked) {
        keys.push(rowLinkCellKey(item.id));
      }
      for (const target of visibleTargets) {
        if (item.unsupportedTargets?.includes(target.id)) continue;
        const key = cellKey(item.id, target.id);
        if (item.readOnlyTargets?.includes(target.id)) {
          keys.push(key);
          continue;
        }
        const pending = item.lockedTargets?.includes(target.id);
        const baseline = Boolean(item.apps[target.id]);
        const isDirty = key in draft;
        const revokeLocked =
          Boolean(target.revokeOnly) && !baseline && !isDirty;
        if (!locked && !pending && !revokeLocked) {
          keys.push(key);
        }
      }
    }
    return keys;
  }, [visibleItems, visibleTargets, draft, locked, onSelectItem]);

  const effectiveActiveCellKey =
    activeCellKey !== null && focusableCellKeys.includes(activeCellKey)
      ? activeCellKey
      : (focusableCellKeys[0] ?? null);

  const revealAllDrafts = useCallback(() => {
    setSearch("");
    setFilterMode("draft");
    setAuditFilter("all");
    setConfirmedHiddenKey(null);
    if (
      !showCollapsedTargets &&
      pendingChanges.some(
        (change) => targetById.get(change.targetId)?.collapsed === true,
      )
    ) {
      setShowCollapsedTargets(true);
    }
    if (
      installedOnly &&
      hasInstallSignal &&
      pendingChanges.some(
        (change) => targetById.get(change.targetId)?.installed !== true,
      )
    ) {
      setInstalledOnly(false);
    }
  }, [
    showCollapsedTargets,
    installedOnly,
    hasInstallSignal,
    pendingChanges,
    targetById,
  ]);

  const discardAllDrafts = useCallback(() => {
    if (locked || applyingRef.current) return;
    updateDraft({});
    setPreviewOpen(false);
    setConfirmedHiddenKey(null);
    setFeedback(null);
    setLiveAnnouncement("已放弃全部未应用草稿");
  }, [locked, updateDraft]);

  const discardVisibleDrafts = useCallback(() => {
    if (locked || applyingRef.current) return;
    const visibleKeys = new Set(
      visiblePendingChanges.map((change) =>
        cellKey(change.itemId, change.targetId),
      ),
    );
    if (visibleKeys.size === 0) return;
    setFeedback(null);
    setConfirmedHiddenKey(null);
    updateDraft((current) => {
      const retained: Record<string, ResourceMatrixDraftEntry> = {};
      for (const [key, value] of Object.entries(current)) {
        if (!visibleKeys.has(key)) retained[key] = value;
      }
      return retained;
    });
    setLiveAnnouncement(
      `已放弃当前可见的 ${visibleKeys.size} 项草稿，筛选隐藏草稿已保留`,
    );
  }, [locked, visiblePendingChanges, updateDraft]);

  const toggleCell = (
    item: ResourceMatrixItem,
    target: ResourceMatrixTarget,
    nextEnabled: boolean,
  ) => {
    if (locked || applyingRef.current) return;
    if (
      item.lockedTargets?.includes(target.id) ||
      item.readOnlyTargets?.includes(target.id) ||
      item.unsupportedTargets?.includes(target.id)
    ) {
      return;
    }
    const key = cellKey(item.id, target.id);
    const baseline = Boolean(item.apps[target.id]);
    if (target.revokeOnly && nextEnabled && !baseline) {
      return;
    }
    setFeedback(null);
    setConfirmedHiddenKey(null);
    if (nextEnabled === baseline) {
      setLiveAnnouncement(
        `${item.name} · ${target.label} 已撤销草稿，恢复为已应用状态（${baseline ? "已启用" : "未启用"}）`,
      );
    } else {
      setLiveAnnouncement(
        `${item.name} · ${target.label} 已设为草稿：${nextEnabled ? "待启用" : "待停用"}（当前已应用为${baseline ? "已启用" : "未启用"}）`,
      );
    }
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
    if (locked || applyingRef.current) return;
    setFeedback(null);
    setConfirmedHiddenKey(null);
    const remainingCount = pendingChanges.filter(
      (change) => cellKey(change.itemId, change.targetId) !== key,
    ).length;
    if (remainingCount === 0) {
      setPreviewOpen(false);
    }
    updateDraft((current) => {
      const next: Record<string, ResourceMatrixDraftEntry> = { ...current };
      delete next[key];
      return next;
    });
  };

  const handleApply = async (
    changesToSubmit: readonly ResourceMatrixChange[],
  ) => {
    if (applyingRef.current || locked || changesToSubmit.length === 0) return;
    applyingRef.current = true;
    setApplying(true);
    setFeedback(null);
    const submittedByKey = new Map(
      changesToSubmit.map((change) => [
        cellKey(change.itemId, change.targetId),
        change,
      ]),
    );
    const remainingHiddenCount = pendingChanges.filter(
      (change) => !submittedByKey.has(cellKey(change.itemId, change.targetId)),
    ).length;
    const preDriftedFailures: ResourceMatrixFailedChange[] = [];
    const eligibleChanges: ResourceMatrixChange[] = [];
    for (const change of changesToSubmit) {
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
      const pendingCount = allFailed.filter(
        (entry) => entry.pendingVerification,
      ).length;
      const verifyOnlyKeys = new Set<string>();
      const skippedItems = outcome.skippedItems ?? [];
      for (const entry of [...allFailed, ...skippedItems]) {
        const key = cellKey(entry.itemId, entry.targetId);
        if (
          ("verifyOnly" in entry && entry.verifyOnly) ||
          submittedByKey.get(key)?.verifyOnly
        ) {
          verifyOnlyKeys.add(key);
        }
      }
      const retryableFailedKeys = new Set(
        allFailed
          .filter((entry) => !entry.drifted && !entry.pendingVerification)
          .map((entry) => cellKey(entry.itemId, entry.targetId)),
      );
      const driftedCount = allFailed.filter((entry) => entry.drifted).length;
      const skippedCount = Math.max(
        outcome.skippedReadOnly ?? 0,
        skippedItems.length,
      );

      updateDraft((current) => {
        const retained: Record<string, ResourceMatrixDraftEntry> = {};
        for (const [key, value] of Object.entries(current)) {
          if (verifyOnlyKeys.has(key)) {
            retained[key] = { ...value, verifyOnly: true };
          } else if (!submittedByKey.has(key) || retryableFailedKeys.has(key)) {
            retained[key] = value;
          }
        }
        return retained;
      });
      setPreviewOpen(false);
      setConfirmedHiddenKey(null);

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
            itemId: entry.itemId,
            itemName: resolved.itemName,
            targetLabel: resolved.targetLabel,
            kind: "failed" as const,
            reason:
              entry.reason ??
              (entry.drifted
                ? "资源内容已变化，未应用更改"
                : "写入或状态确认失败"),
            ...(entry.drifted ? { drifted: true } : {}),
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
            itemId: entry.itemId,
            itemName: resolved.itemName,
            targetLabel: resolved.targetLabel,
            kind: "skipped" as const,
            reason: entry.reason ?? "目标为只读，已跳过",
          };
        }),
      ];

      const retainedHiddenSuffix =
        remainingHiddenCount > 0
          ? `另有 ${remainingHiddenCount} 项已筛选隐藏草稿保留在草稿中未提交。`
          : "";

      if (allFailed.length > 0) {
        const parts = [
          `已应用 ${outcome.applied} 项`,
          `${allFailed.length} 项未完成`,
        ];
        if (skippedCount > 0) {
          parts.push(`${skippedCount} 项因目标只读已跳过`);
        }
        const suffix =
          pendingCount > 0
            ? `${pendingCount} 项仍待核对，已暂停重复提交。`
            : verifyOnlyKeys.size > 0
              ? `${verifyOnlyKeys.size} 项草稿仅待核对，不会重复写入。`
              : retryableFailedKeys.size > 0 && driftedCount > 0
                ? "可重试项已保留在草稿中，已变化资源请核对后重新选择。"
                : retryableFailedKeys.size > 0
                  ? "已保留在草稿中可重试。"
                  : "资源已变化，未自动应用，请核对后重新选择。";
        setFeedback({
          tone: "warning",
          summary: `${parts.join("，")}，${suffix}${retainedHiddenSuffix}`,
          awaiting: allFailed.filter((entry) => entry.pendingVerification),
          details,
        });
      } else if (skippedCount > 0) {
        setFeedback({
          tone: "warning",
          summary:
            outcome.applied > 0
              ? `已应用 ${outcome.applied} 项 ${kind} 分配变更，${skippedCount} 项因目标只读已跳过${remainingHiddenCount > 0 ? `，${retainedHiddenSuffix}` : "。"}`
              : `未执行写入，${skippedCount} 项因目标只读已跳过${remainingHiddenCount > 0 ? `，${retainedHiddenSuffix}` : "。"}`,
          details,
        });
      } else {
        setFeedback({
          tone: "info",
          summary:
            outcome.applied === 0
              ? `所选条目已是目标状态，无需更改。${retainedHiddenSuffix}`
              : remainingHiddenCount > 0
                ? `已完成 ${outcome.applied} 项 ${kind} 分配变更，${retainedHiddenSuffix}`
                : `已完成 ${outcome.applied} 项 ${kind} 分配变更。`,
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
      applyingRef.current = false;
      setApplying(false);
    }
  };

  const noInstalledTargets =
    installedOnly && hasInstallSignal && statusTargets.length === 0;
  const onlyCollapsedTargetsRemain =
    !noInstalledTargets &&
    visibleTargets.length === 0 &&
    statusTargets.length > 0;

  return (
    <section
      className="fy-matrix-root"
      aria-label={`${kind} 跨软件分配矩阵`}
      data-testid="resource-assignment-matrix"
    >
      <div
        className="fy-matrix-sr-only"
        role="status"
        aria-live="polite"
        aria-atomic="true"
        data-testid="matrix-live-status"
      >
        {liveAnnouncement}
      </div>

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
              filterMode === "enabled" && "fy-matrix-filter-active",
            )}
            aria-pressed={filterMode === "enabled"}
            onClick={() => setFilterMode("enabled")}
          >
            已启用 ({statusCounts.enabled})
          </Button>
          <Button
            className={classNames(
              filterMode === "disabled" && "fy-matrix-filter-active",
            )}
            aria-pressed={filterMode === "disabled"}
            onClick={() => setFilterMode("disabled")}
          >
            未启用 ({statusCounts.disabled})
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
          <Button
            className={classNames(
              filterMode === "draft" && "fy-matrix-filter-active",
            )}
            aria-pressed={filterMode === "draft"}
            onClick={() => setFilterMode("draft")}
          >
            有草稿 ({statusCounts.draft})
          </Button>
          {isMcp ? (
            <select
              aria-label="权限与变化"
              aria-describedby={auditFilterNote ? auditFilterNoteId : undefined}
              className={classNames(
                "fy-control-select",
                "fy-matrix-audit-select",
                activeAuditFilter !== "all" && "fy-matrix-filter-active",
              )}
              value={activeAuditFilter}
              onChange={(event) => {
                setAuditFilter(parseAuditFilterMode(event.target.value));
                setConfirmedHiddenKey(null);
              }}
            >
              {MATRIX_AUDIT_FILTER_OPTIONS.map((option) => (
                <option key={option.value} value={option.value}>
                  {option.label}
                </option>
              ))}
            </select>
          ) : null}
          {hasInstallSignal ? (
            <Button
              className={classNames(installedOnly && "fy-matrix-filter-active")}
              aria-pressed={installedOnly}
              onClick={() => setInstalledOnly((prev) => !prev)}
            >
              仅看已安装软件
            </Button>
          ) : null}
          {collapsedTargets.length > 0 ? (
            <Button
              className={classNames(
                showCollapsedTargets && "fy-matrix-filter-active",
              )}
              aria-expanded={showCollapsedTargets}
              onClick={() => setShowCollapsedTargets((prev) => !prev)}
            >
              {showCollapsedTargets
                ? `收起扩展列（${collapsedTargets.length}）`
                : `展开扩展列（${collapsedTargets.length}）`}
            </Button>
          ) : null}
        </div>
        {auditFilterNote ? (
          <p id={auditFilterNoteId} className="fy-matrix-audit-note">
            {auditFilterNote}
          </p>
        ) : null}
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
              {hiddenPendingCount > 0 ? (
                <Badge tone="warning">
                  含 {hiddenPendingCount} 项当前已筛选隐藏
                </Badge>
              ) : null}
            </div>
            <div className="fy-matrix-draft-actions">
              {hiddenPendingCount > 0 ? (
                <Button disabled={locked} onClick={revealAllDrafts}>
                  查看全部草稿
                </Button>
              ) : null}
              <Button
                disabled={locked}
                aria-expanded={showPreview}
                onClick={() =>
                  setPreviewOpen((prev) => {
                    if (prev) setConfirmedHiddenKey(null);
                    return !prev;
                  })
                }
              >
                {showPreview ? "收起明细" : "查看明细"}
              </Button>
              {hiddenPendingCount === 0 ? (
                <Button disabled={locked} onClick={discardAllDrafts}>
                  放弃更改
                </Button>
              ) : visiblePendingCount > 0 ? (
                <Button disabled={locked} onClick={discardVisibleDrafts}>
                  仅放弃可见 ({visiblePendingCount})
                </Button>
              ) : null}
              {!showPreview ? (
                <Button
                  className="fy-control-button-primary"
                  disabled={locked}
                  onClick={() => setPreviewOpen(true)}
                >
                  应用更改 ({pendingChanges.length})
                </Button>
              ) : hiddenPendingCount === 0 ? (
                <Button
                  className="fy-control-button-primary"
                  disabled={locked}
                  onClick={() => void handleApply(pendingChanges)}
                >
                  {applying
                    ? "正在应用…"
                    : `确认应用 (${pendingChanges.length})`}
                </Button>
              ) : visiblePendingCount > 0 ? (
                <Button
                  className="fy-control-button-primary"
                  disabled={locked}
                  onClick={() => void handleApply(visiblePendingChanges)}
                >
                  {applying
                    ? "正在应用…"
                    : `仅应用当前可见 (${visiblePendingCount})`}
                </Button>
              ) : (
                <Button
                  className="fy-control-button-primary"
                  disabled={locked || !hiddenConfirmed}
                  onClick={() => void handleApply(pendingChanges)}
                >
                  {applying
                    ? "正在应用…"
                    : `确认应用 (${pendingChanges.length})`}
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
                {hiddenPendingCount === 0
                  ? `以下共 ${pendingChanges.length} 项变更，核对无误后点击“确认应用”写入：`
                  : visiblePendingCount > 0
                    ? `当前共有 ${pendingChanges.length} 项草稿（${visiblePendingCount} 项当前可见，${hiddenPendingCount} 项被筛选条件隐藏）。默认点击“仅应用当前可见”不会提交也不会丢弃隐藏草稿；如需一并提交，请先核对下方明细并勾选确认：`
                    : `当前 ${pendingChanges.length} 项草稿均被筛选条件隐藏，为避免误提交已暂停直接应用。可点击“查看全部草稿”在表格中核对，或核对下方明细并勾选确认后再提交：`}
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
                        {change.verifyOnly && (
                          <Badge tone="warning">仅核对</Badge>
                        )}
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
              {hiddenPendingCount > 0 ? (
                <div className="fy-matrix-draft-hidden-guard">
                  <label className="fy-matrix-hidden-confirm-check">
                    <Checkbox
                      checked={hiddenConfirmed}
                      disabled={locked}
                      onCheckedChange={(checked) =>
                        setConfirmedHiddenKey(
                          checked ? hiddenPendingSignature : null,
                        )
                      }
                    />
                    <span>
                      我已核对并确认一并提交这 {hiddenPendingCount}{" "}
                      项已筛选隐藏草稿
                    </span>
                  </label>
                  <div className="fy-matrix-draft-hidden-actions">
                    {visiblePendingCount > 0 ? (
                      <Button
                        disabled={locked || !hiddenConfirmed}
                        onClick={() => void handleApply(pendingChanges)}
                      >
                        {applying
                          ? "正在应用…"
                          : `确认应用全部 (${pendingChanges.length})`}
                      </Button>
                    ) : null}
                    <Button disabled={locked} onClick={discardAllDrafts}>
                      清空全部草稿 ({pendingChanges.length})
                    </Button>
                  </div>
                </div>
              ) : null}
            </div>
          ) : null}
        </div>
      ) : null}

      {visibleFeedback ? (
        <InlineNotice tone={visibleFeedback.tone}>
          <div className="fy-matrix-feedback">
            <p className="fy-matrix-feedback-summary">
              {visibleFeedback.summary}
            </p>
            {visibleFeedback.details.length > 0 ? (
              <ul className="fy-matrix-feedback-list" aria-label="变更执行明细">
                {visibleFeedback.details.map((detail) => (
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
              : onlyCollapsedTargetsRemain
                ? installedOnly && hasInstallSignal
                  ? "已安装软件位于扩展列中"
                  : "目标软件位于扩展列中"
                : "暂无可分配的目标软件"}
          </strong>
          <p>
            {noInstalledTargets
              ? "当前没有已安装的目标软件。可关闭“仅看已安装软件”以查看全部目标。"
              : onlyCollapsedTargetsRemain
                ? "当前匹配的目标软件已收起，展开扩展列即可查看。"
                : "当前没有可配置的目标软件。"}
          </p>
          {noInstalledTargets ? (
            <div className="fy-matrix-empty-actions">
              <Button onClick={() => setInstalledOnly(false)}>
                显示全部软件
              </Button>
            </div>
          ) : onlyCollapsedTargetsRemain ? (
            <div className="fy-matrix-empty-actions">
              <Button onClick={() => setShowCollapsedTargets(true)}>
                查看扩展列
              </Button>
            </div>
          ) : null}
        </div>
      ) : visibleItems.length === 0 ? (
        <div className="fy-matrix-empty">
          <strong>
            {items.length === 0
              ? (emptyTitle ?? `暂无可显示的 ${kind}`)
              : filterMode === "draft" && pendingChanges.length === 0
                ? "暂无待应用的分配草稿"
                : `当前筛选条件下没有匹配的 ${kind}`}
          </strong>
          <p>
            {items.length === 0
              ? (emptyDescription ??
                `安装或添加 ${kind} 后可在此一屏查看与分配。`)
              : filterMode === "draft" && pendingChanges.length === 0
                ? "勾选或取消矩阵中的开关后，待提交变更将汇总在此，可统一核对并应用。"
                : hiddenPendingCount > 0
                  ? `调整筛选条件即可查看其余条目。当前仍有 ${hiddenPendingCount} 项草稿被筛选隐藏，已安全保留。`
                  : "调整筛选条件即可查看其余条目。"}
          </p>
          {items.length > 0 &&
          (search.trim() ||
            filterMode !== "all" ||
            activeAuditFilter !== "all") ? (
            <div className="fy-matrix-empty-actions">
              {hiddenPendingCount > 0 ? (
                <Button onClick={revealAllDrafts}>查看全部草稿</Button>
              ) : null}
              <Button
                onClick={() => {
                  setSearch("");
                  setFilterMode("all");
                  setAuditFilter("all");
                  setConfirmedHiddenKey(null);
                }}
              >
                重置筛选
              </Button>
            </div>
          ) : null}
        </div>
      ) : (
        <>
          <div
            className="fy-matrix-legend"
            aria-label="矩阵状态图例"
            data-testid="matrix-status-legend"
          >
            <span className="fy-matrix-legend-title">图例：</span>
            <span className="fy-matrix-legend-item">
              <span
                className="fy-matrix-legend-swatch fy-matrix-legend-swatch-applied"
                aria-hidden="true"
              />
              <span>已应用（实线）</span>
            </span>
            <span className="fy-matrix-legend-item">
              <span
                className="fy-matrix-legend-swatch fy-matrix-legend-swatch-draft-enable"
                aria-hidden="true"
              />
              <span>待启用草稿（斜纹虚线）</span>
            </span>
            <span className="fy-matrix-legend-item">
              <span
                className="fy-matrix-legend-swatch fy-matrix-legend-swatch-draft-disable"
                aria-hidden="true"
              />
              <span>待停用草稿（反斜纹虚线）</span>
            </span>
          </div>

          <div
            className="fy-matrix-scroll"
            role="region"
            aria-label={`${kind} 分配表格`}
            tabIndex={0}
            {...visibleFocus}
          >
            <table
              className="fy-matrix-table"
              aria-label={`${kind} 跨软件分配状态`}
              onKeyDown={(event) =>
                moveMatrixGridFocus(event, setActiveCellKey)
              }
            >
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
                      className={classNames(
                        "fy-matrix-target-col",
                        target.collapsed && "fy-matrix-target-col-extended",
                        target.id === firstCollapsedTargetId &&
                          "fy-matrix-target-col-extended-start",
                      )}
                    >
                      <div className="fy-matrix-target-head">
                        <span className="fy-matrix-target-label">
                          {target.label}
                        </span>
                        {target.installed !== undefined ? (
                          <Badge tone={target.installed ? "accent" : "neutral"}>
                            {target.installed ? "已安装" : "未安装"}
                          </Badge>
                        ) : target.revokeOnly ? (
                          <Badge tone="neutral">兼容</Badge>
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
                            disabled={locked}
                            data-matrix-cell-key={rowLinkCellKey(item.id)}
                            tabIndex={
                              locked
                                ? -1
                                : effectiveActiveCellKey ===
                                    rowLinkCellKey(item.id)
                                  ? 0
                                  : -1
                            }
                            onMouseDown={() =>
                              setActiveCellKey(rowLinkCellKey(item.id))
                            }
                            onClick={() => {
                              if (!locked && !applyingRef.current) {
                                onSelectItem(item.id);
                              }
                            }}
                          >
                            {item.name}
                          </button>
                        ) : (
                          <span
                            className="fy-matrix-item-name"
                            title={item.name}
                          >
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
                      const readOnly = item.readOnlyTargets?.includes(
                        target.id,
                      );
                      const pending = item.lockedTargets?.includes(target.id);
                      const key = cellKey(item.id, target.id);
                      const baseline = Boolean(item.apps[target.id]);
                      const isDirty = key in draft;
                      const verifyOnly =
                        isDirty &&
                        (draft[key].verifyOnly ||
                          draft[key].enabled === baseline);
                      const checked = isDirty ? draft[key].enabled : baseline;

                      if (unsupported) {
                        return (
                          <td
                            key={target.id}
                            className="fy-matrix-cell fy-matrix-cell-unsupported"
                            data-matrix-state="unsupported"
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
                            data-matrix-state="readonly"
                          >
                            <Tooltip label="只读链接资源，请在原来源管理，不可在此修改">
                              <span
                                className="fy-matrix-readonly-pill"
                                data-matrix-cell-key={key}
                                tabIndex={
                                  effectiveActiveCellKey === key ? 0 : -1
                                }
                                onMouseDown={() => setActiveCellKey(key)}
                                aria-label={`${item.name} 在 ${target.label} 为只读链接`}
                              >
                                {baseline ? "只读" : "锁定"}
                              </span>
                            </Tooltip>
                          </td>
                        );
                      }

                      const revokeLocked =
                        Boolean(target.revokeOnly) && !baseline && !isDirty;

                      const cellState = isDirty
                        ? checked
                          ? "draft-enable"
                          : "draft-disable"
                        : baseline
                          ? "applied-enabled"
                          : "applied-disabled";

                      const checkboxLabel = verifyOnly
                        ? `${item.name} · ${target.label}（草稿：待核对）`
                        : isDirty
                          ? `${item.name} · ${target.label}（草稿：${checked ? "待启用" : "待停用"}）`
                          : `${item.name} · ${target.label}`;

                      const cellTitle = pending
                        ? "仍待核对，请重新读取分配结果。"
                        : revokeLocked
                          ? "兼容目标仅支持核对或撤回已有绑定，不新增授权。"
                          : verifyOnly
                            ? "草稿尚待核对，不会重复写入。"
                            : isDirty
                              ? `未应用草稿：${checked ? "待启用" : "待停用"}（当前已应用：${baseline ? "已启用" : "未启用"}）`
                              : baseline
                                ? "已应用：已启用"
                                : "已应用：未启用";

                      return (
                        <td
                          key={target.id}
                          className={classNames(
                            "fy-matrix-cell",
                            target.collapsed && "fy-matrix-cell-extended",
                            target.id === firstCollapsedTargetId &&
                              "fy-matrix-cell-extended-start",
                            isDirty && "fy-matrix-cell-dirty",
                            cellState === "draft-enable" &&
                              "fy-matrix-cell-dirty-enable",
                            cellState === "draft-disable" &&
                              "fy-matrix-cell-dirty-disable",
                            cellState === "applied-enabled" &&
                              "fy-matrix-cell-applied",
                          )}
                          data-matrix-state={cellState}
                          title={cellTitle}
                        >
                          <div className="fy-matrix-cell-inner">
                            <Checkbox
                              checked={checked}
                              disabled={locked || pending || revokeLocked}
                              label={checkboxLabel}
                              data-matrix-cell-key={key}
                              tabIndex={
                                locked || pending || revokeLocked
                                  ? -1
                                  : effectiveActiveCellKey === key
                                    ? 0
                                    : -1
                              }
                              onMouseDown={() => setActiveCellKey(key)}
                              onCheckedChange={(next) =>
                                toggleCell(item, target, next)
                              }
                            />
                            {cellState === "applied-enabled" ? (
                              <span className="fy-matrix-cell-tag fy-matrix-cell-tag-applied">
                                <svg
                                  className="fy-matrix-cell-icon"
                                  viewBox="0 0 12 12"
                                  width="10"
                                  height="10"
                                  aria-hidden="true"
                                  focusable="false"
                                >
                                  <path
                                    d="M2.2 6.3 4.8 8.9 9.8 3.3"
                                    fill="none"
                                    stroke="currentColor"
                                    strokeWidth="1.8"
                                    strokeLinecap="round"
                                    strokeLinejoin="round"
                                  />
                                </svg>
                                <span>已应用</span>
                              </span>
                            ) : cellState === "draft-enable" ? (
                              <span className="fy-matrix-cell-tag fy-matrix-cell-tag-draft-enable">
                                <svg
                                  className="fy-matrix-cell-icon"
                                  viewBox="0 0 12 12"
                                  width="10"
                                  height="10"
                                  aria-hidden="true"
                                  focusable="false"
                                >
                                  <path
                                    d="M6 2.5v7M2.5 6h7"
                                    fill="none"
                                    stroke="currentColor"
                                    strokeWidth="1.8"
                                    strokeLinecap="round"
                                  />
                                </svg>
                                <span>{verifyOnly ? "待核对" : "待启用"}</span>
                              </span>
                            ) : cellState === "draft-disable" ? (
                              <span className="fy-matrix-cell-tag fy-matrix-cell-tag-draft-disable">
                                <svg
                                  className="fy-matrix-cell-icon"
                                  viewBox="0 0 12 12"
                                  width="10"
                                  height="10"
                                  aria-hidden="true"
                                  focusable="false"
                                >
                                  <path
                                    d="M2.5 6h7"
                                    fill="none"
                                    stroke="currentColor"
                                    strokeWidth="1.8"
                                    strokeLinecap="round"
                                  />
                                </svg>
                                <span>{verifyOnly ? "待核对" : "待停用"}</span>
                              </span>
                            ) : (
                              <span className="fy-matrix-sr-only">未启用</span>
                            )}
                          </div>
                        </td>
                      );
                    })}
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </>
      )}
    </section>
  );
}
