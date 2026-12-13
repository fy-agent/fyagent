import {
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import { SKILL_TARGETS, type SkillTargetId } from "../directory";
import type { MatrixVerification } from "./useAssignmentActions";
import {
  analyzeBulkAssignmentPlan,
  bulkAssignmentPendingLockKey,
  bulkAssignmentResultKey,
  bulkAssignmentScopeKey,
  countHiddenSelectedItems,
  createBulkAssignmentOperationId,
  createBulkAssignmentPendingLock,
  createBulkAssignmentSelectionSignature,
  dedupeBulkAssignmentItems,
  getBulkAssignmentInFlightLocksSnapshot,
  getBulkAssignmentPendingLocksSnapshot,
  getBulkAssignmentVerifiedResultsSnapshot,
  hasBulkAssignmentPlanPreviewDrift,
  mergeVerificationResultsByKey,
  partitionBulkAssignmentTargets,
  pruneStaleBulkAssignmentSelection,
  reconstructBulkAssignmentVerificationPlans,
  recordBulkAssignmentResult,
  releaseBulkAssignmentPendingLocks,
  resolveBulkAssignmentItems,
  resolveBulkAssignmentTargetInstallState,
  runTrackedBulkAssignmentExecution,
  selectRetryableBulkAssignmentIds,
  setBulkAssignmentVerifiedResults,
  subscribeBulkAssignmentInFlightLocks,
  subscribeBulkAssignmentPendingLocks,
  subscribeBulkAssignmentVerifiedResults,
  summarizeBulkAssignmentExecution,
  summarizeBulkAssignmentResults,
  toAuthoritativeAssignmentStatus,
  upsertBulkAssignmentPendingLocks,
  type BulkAssignmentCountsSummary,
  type BulkAssignmentItem,
  type BulkAssignmentKind,
  type BulkAssignmentInFlightLock,
  type BulkAssignmentPendingLock,
  type BulkAssignmentPlan,
  type BulkAssignmentResult,
  type BulkAssignmentResultTracker,
  type BulkAssignmentSelectionSignature,
  type BulkAssignmentTargetInstallState,
  type PendingVerificationReason,
} from "../bulk-assignment";
import { Button } from "../../ui/Button";
import { Dialog } from "../../ui/Dialog";
import type { DialogOriginRef } from "../../ui/dialogOrigin";
import { Badge, Checkbox, InlineNotice } from "../../ui/primitives";
import { FeatureSearch } from "../../ui/FeatureSearch";

export interface BulkAssignmentDialogProps {
  items: BulkAssignmentItem[];
  kind: BulkAssignmentKind;
  originRef: DialogOriginRef;
  busy: boolean;
  onClose(): void;
  onExecute?: (
    plan: BulkAssignmentPlan,
    onResult: (result: BulkAssignmentResult) => void,
  ) => Promise<void | "installation_changed">;
  onVerifyUnchanged?: (plan: BulkAssignmentPlan) => Promise<boolean>;
  /** Optional install-state map; installed targets sort first and uninstalled targets collapse by default. */
  targetInstallStates?: Readonly<Partial<Record<SkillTargetId, boolean>>>;
  /** Optional read-only verification handler for `pending_verification` items (must never write). */
  onVerifyPending?: (
    plan: BulkAssignmentPlan,
    pendingIds: readonly string[],
    matrix?: MatrixVerification,
  ) => Promise<readonly BulkAssignmentResult[] | void>;
  /** Optional read-only refresh callback (must never trigger writes). */
  onRefresh?: () => Promise<void> | void;
}

interface PlanInstallSnapshot {
  readonly target: SkillTargetId;
  readonly state: BulkAssignmentTargetInstallState;
  readonly generation: number;
}

function itemDisplayName(item: BulkAssignmentItem): string {
  const trimmed = item.name.trim();
  return trimmed.length > 0 ? trimmed : item.id;
}

function formatResultStatusLabel(
  result: BulkAssignmentResult,
  preconfigureOnly?: boolean,
  enabled?: boolean,
): string {
  switch (result.status) {
    case "confirmed":
      if (!result.preconfiguredOnly && !preconfigureOnly)
        return "完成：分配状态已读回";
      if (enabled === undefined) return "已核对预配置，未改变软件中的分配。";
      return enabled
        ? "已保存预配置（未安装）：仅写入管理库，安装后需手动应用"
        : "已撤销预配置，未改变软件中的分配。";
    case "unchanged":
      return preconfigureOnly
        ? "无需更改：管理库预配置已是目标状态"
        : "无需更改：已是目标状态";
    case "pending_verification":
      return result.verificationReason === "submitted_readback_failed"
        ? "已提交，待核对：已收到提交记录但读回状态失败，请先刷新核对，勿盲目重试"
        : "结果待核对：未收到最终状态返回，请先刷新核对，严禁自动重试";
    case "conflict":
      return "冲突：配置已漂移或目标受限，未覆盖写入，请刷新后重新预览";
    case "drift":
      return "未执行：来源或分配状态已变化，请重新预览";
    case "read_only":
      return "未执行：链接资源或目标只读";
    case "failed":
      if (result.failureReason === "pre_read_failed") {
        return "未提交：读取最新状态失败，尚未写入更改，可重试";
      }
      if (result.failureReason === "uncommitted") {
        return "未提交：尚未写入更改，可重试";
      }
      return "失败：可能存在部分写入，请刷新后重新预览";
  }
}

function formatIndependentCountsLine(
  counts: BulkAssignmentCountsSummary,
  extra?: {
    readonly unreportedCount?: number;
    readonly duplicateCallbackCount?: number;
  },
): string {
  const parts: string[] = [
    `已确认净变更 ${counts.confirmedNetChangedCount} 项`,
    `无需更改 ${counts.unchangedCount} 项`,
  ];
  if (counts.submittedReadbackFailedCount > 0) {
    parts.push(`已提交待核对 ${counts.submittedReadbackFailedCount} 项`);
  }
  if (counts.responseLostCount > 0) {
    const unreportedSuffix =
      (extra?.unreportedCount ?? 0) > 0
        ? `（含未返回结果 ${extra?.unreportedCount} 项）`
        : "";
    parts.push(`结果未知 ${counts.responseLostCount} 项${unreportedSuffix}`);
  }
  if (counts.conflictCount > 0) {
    parts.push(`冲突/只读 ${counts.conflictCount} 项`);
  }
  if (counts.failedCount > 0) {
    parts.push(`失败 ${counts.failedCount} 项`);
  }
  if ((extra?.duplicateCallbackCount ?? 0) > 0) {
    parts.push(`已合并重复回调 ${extra?.duplicateCallbackCount} 次`);
  }
  return parts.join(" · ");
}

function formatPreviewStatusLabel(
  item: BulkAssignmentItem,
  plan: BulkAssignmentPlan,
  installState: BulkAssignmentTargetInstallState,
  isDuplicateConflict?: boolean,
  isPreviewOnly?: boolean,
): string {
  if (isDuplicateConflict) {
    return "冲突：存在重复标识且属性不一致，已排除执行";
  }
  if (
    (!plan.preconfigureOnly || plan.enabled) &&
    item.readOnlyTargets?.includes(plan.target)
  ) {
    return "只读：执行时将拒绝";
  }
  const current = plan.preconfigureOnly
    ? (item.preconfiguredTargets?.includes(plan.target) ?? false)
    : item.apps[plan.target];
  if (current === plan.enabled) {
    if (plan.preconfigureOnly) {
      return "无需更改：管理库预配置已是目标状态";
    }
    if (installState === "unknown") {
      return "无需更改：管理库已记录为目标状态（安装状态未知）";
    }
    if (installState === "installed") {
      return "无需更改：管理库已记录为目标状态（目标已安装）";
    }
    return "无需更改：已是目标状态";
  }
  if (installState === "unknown") {
    return "仅预览：目标安装状态未知，暂不可确认执行";
  }
  if (isPreviewOnly) {
    return "仅预览：当前只能预览，尚未更改分配";
  }
  if (plan.preconfigureOnly) {
    return plan.enabled
      ? "待保存预配置（未安装）：仅写入管理库"
      : "待撤销预配置：不改变软件中的分配";
  }
  return "等待确认";
}

function describeSelectionRowState(
  item: BulkAssignmentItem,
  target: SkillTargetId,
  enabled: boolean,
  installState: BulkAssignmentTargetInstallState,
  isLockedInFlight: boolean,
  isLockedPending: boolean,
  isDuplicateConflict: boolean,
): { label: string; tone: "neutral" | "accent" | "warning" } {
  if (isLockedInFlight) {
    return { label: "当前：执行中（已锁定）", tone: "warning" };
  }
  if (isLockedPending) {
    return { label: "当前：待核对（已锁定）", tone: "warning" };
  }
  if (isDuplicateConflict) {
    return { label: "当前：冲突（重复项属性不一致，已排除）", tone: "warning" };
  }
  if (
    (installState !== "uninstalled" || enabled) &&
    item.readOnlyTargets?.includes(target)
  ) {
    return { label: "当前：只读（不可写）", tone: "warning" };
  }
  const current = item.apps[target];
  const saved = item.preconfiguredTargets?.includes(target);
  if (installState === "uninstalled") {
    return {
      label: saved
        ? enabled
          ? "当前：已保存预配置（未安装） · 未生效 · 待核对"
          : "当前：已保存预配置（未安装） · 未生效 · 待撤销"
        : enabled
          ? "当前：未预配置（待保存）"
          : "当前：未预配置（待核对）",
      tone: "neutral",
    };
  }
  if (saved && !current)
    return {
      label:
        installState === "installed"
          ? "当前：已保存预配置（待应用）"
          : "当前：已保存预配置（安装状态未知）",
      tone: "neutral",
    };
  if (installState === "unknown") {
    if (current === true) {
      return {
        label: enabled
          ? "当前：管理库已记录启用（安装状态未知 · 待核对）"
          : "当前：管理库已记录启用（安装状态未知）",
        tone: "neutral",
      };
    }
    if (current === false) {
      return {
        label: enabled ? "当前：未启用" : "当前：未启用（待核对）",
        tone: "neutral",
      };
    }
    return { label: "当前：未配置", tone: "neutral" };
  }
  if (installState === "installed") {
    if (current === enabled) {
      return {
        label: enabled
          ? "当前：管理库已记录启用（目标已安装 · 待核对）"
          : "当前：未启用（待核对）",
        tone: "neutral",
      };
    }
    if (current === undefined) {
      return { label: "当前：未配置", tone: "neutral" };
    }
    return {
      label: current ? "当前：管理库已记录启用（目标已安装）" : "当前：未启用",
      tone: "accent",
    };
  }
  if (current === enabled) {
    return {
      label: enabled
        ? "当前：管理库已记录启用（待核对）"
        : "当前：未启用（待核对）",
      tone: "neutral",
    };
  }
  if (current === undefined) {
    return { label: "当前：未配置", tone: "neutral" };
  }
  return {
    label: current ? "当前：管理库已记录启用" : "当前：未启用",
    tone: "accent",
  };
}

function describeSelectionRowMeta(
  item: BulkAssignmentItem,
  kind: BulkAssignmentKind,
  target: SkillTargetId,
): string {
  const parts: string[] = [item.resourceTypeLabel ?? kind];
  if (item.sourceLabel) {
    parts.push(item.sourceLabel);
  }
  if (item.readOnlyTargets?.includes(target)) {
    parts.push("只读");
  } else if (item.readOnly) {
    parts.push("链接来源");
  }
  return parts.join(" · ");
}

export function BulkAssignmentDialog({
  items,
  kind,
  originRef,
  busy,
  onClose,
  onExecute,
  onVerifyUnchanged,
  targetInstallStates,
  onVerifyPending,
  onRefresh,
}: BulkAssignmentDialogProps) {
  const resolvedItems = useMemo(
    () => resolveBulkAssignmentItems(items),
    [items],
  );
  const dedupedItems = resolvedItems.items;
  const targetPartition = useMemo(
    () => partitionBulkAssignmentTargets(SKILL_TARGETS, targetInstallStates),
    [targetInstallStates],
  );
  const initialTarget =
    targetPartition.installed[0]?.id ??
    targetPartition.primary[0]?.id ??
    SKILL_TARGETS[0].id;

  const allPendingLocks = useSyncExternalStore(
    subscribeBulkAssignmentPendingLocks,
    getBulkAssignmentPendingLocksSnapshot,
    getBulkAssignmentPendingLocksSnapshot,
  );
  const allInFlightLocks = useSyncExternalStore(
    subscribeBulkAssignmentInFlightLocks,
    getBulkAssignmentInFlightLocksSnapshot,
    getBulkAssignmentInFlightLocksSnapshot,
  );
  const allVerifiedResults = useSyncExternalStore(
    subscribeBulkAssignmentVerifiedResults,
    getBulkAssignmentVerifiedResultsSnapshot,
    getBulkAssignmentVerifiedResultsSnapshot,
  );

  const [selected, setSelected] = useState<
    ReadonlyMap<string, BulkAssignmentSelectionSignature>
  >(() => new Map());
  const [search, setSearch] = useState("");
  const [target, setTarget] = useState<SkillTargetId | null>(null);
  const [enabled, setEnabled] = useState(true);
  const [showUninstalledTargets, setShowUninstalledTargets] = useState(false);
  const [preconfigureConsentGen, setPreconfigureConsentGen] = useState<
    number | null
  >(null);
  const [plan, setPlan] = useState<BulkAssignmentPlan | null>(null);
  const [planInstallSnapshot, setPlanInstallSnapshot] =
    useState<PlanInstallSnapshot | null>(null);
  const [planItemsInvalidated, setPlanItemsInvalidated] = useState(false);
  const [installationChanged, setInstallationChanged] = useState(false);
  const [unchangedVerified, setUnchangedVerified] = useState<boolean | null>(
    null,
  );
  const [resultTracker, setResultTracker] =
    useState<BulkAssignmentResultTracker | null>(null);
  const [hasExecuted, setHasExecuted] = useState(false);
  const [running, setRunning] = useState(false);
  const [verifying, setVerifying] = useState(false);
  const [executionError, setExecutionError] = useState(false);
  const [verifyFeedback, setVerifyFeedback] = useState<string | null>(null);
  const pending = useRef(false);
  const executionEpochRef = useRef(0);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      executionEpochRef.current += 1;
    };
  }, []);

  const isPreviewOnly = !onExecute;
  const locked = busy || running || verifying;
  const hasUninstalledTargets = targetPartition.uninstalled.length > 0;
  const hasPrimaryTargets = targetPartition.primary.length > 0;
  const activeTarget: SkillTargetId =
    target ??
    targetPartition.installed[0]?.id ??
    targetPartition.primary[0]?.id ??
    SKILL_TARGETS[0].id;
  const effectiveShowUninstalledTargets =
    showUninstalledTargets ||
    !hasPrimaryTargets ||
    targetInstallStates?.[activeTarget] === false;
  const activeTargetInstallState = resolveBulkAssignmentTargetInstallState(
    targetInstallStates,
    activeTarget,
  );
  const isTargetUninstalled = activeTargetInstallState === "uninstalled";
  const isTargetUnknown = activeTargetInstallState === "unknown";

  const handleSelectTarget = (nextTarget: SkillTargetId) => {
    if (nextTarget === activeTarget) {
      setTarget(nextTarget);
      return;
    }
    setTarget(nextTarget);
    setSelected(new Map());
    setPreconfigureConsentGen(null);
    setVerifyFeedback(null);
  };

  const trackedTarget: SkillTargetId = plan ? plan.target : activeTarget;
  const trackedInstallState = resolveBulkAssignmentTargetInstallState(
    targetInstallStates,
    trackedTarget,
  );
  const [observedInstallBoundary, setObservedInstallBoundary] = useState<{
    readonly target: SkillTargetId;
    readonly state: BulkAssignmentTargetInstallState;
    readonly generation: number;
  }>(() => ({
    target: initialTarget,
    state: resolveBulkAssignmentTargetInstallState(
      targetInstallStates,
      initialTarget,
    ),
    generation: 0,
  }));

  const installGeneration =
    observedInstallBoundary.target === trackedTarget &&
    observedInstallBoundary.state === trackedInstallState
      ? observedInstallBoundary.generation
      : observedInstallBoundary.generation + 1;

  if (
    observedInstallBoundary.target !== trackedTarget ||
    observedInstallBoundary.state !== trackedInstallState
  ) {
    setObservedInstallBoundary({
      target: trackedTarget,
      state: trackedInstallState,
      generation: installGeneration,
    });
  }

  const allowPreconfigure =
    trackedInstallState === "uninstalled" &&
    preconfigureConsentGen === installGeneration;

  const currentPlanTargetInstallState = plan
    ? resolveBulkAssignmentTargetInstallState(targetInstallStates, plan.target)
    : null;
  const isPlanInstallStateStale =
    plan !== null &&
    !hasExecuted &&
    !running &&
    planInstallSnapshot !== null &&
    (installationChanged ||
      currentPlanTargetInstallState !== planInstallSnapshot.state ||
      installGeneration !== planInstallSnapshot.generation);
  const planPreview = useMemo(
    () =>
      plan
        ? analyzeBulkAssignmentPlan(
            plan.items,
            plan.target,
            plan.enabled,
            plan.preconfigureOnly,
          )
        : null,
    [plan],
  );

  const unchangedPlanEntries = useMemo(
    () =>
      planPreview?.entries.filter((entry) => entry.state === "unchanged") ?? [],
    [planPreview],
  );
  const checkingUnchanged = Boolean(
    planPreview &&
      !planPreview.hasExecutableChanges &&
      planPreview.unchangedCount > 0 &&
      !hasExecuted,
  );
  const currentPlanItemsDrifted =
    plan !== null &&
    !hasExecuted &&
    !running &&
    (hasBulkAssignmentPlanPreviewDrift(plan.items, resolvedItems) ||
      (checkingUnchanged &&
        unchangedPlanEntries.some(({ item }) => {
          const live = resolvedItems.unambiguousById.get(item.id);
          return (
            !live ||
            (plan.preconfigureOnly
              ? Boolean(live.preconfiguredTargets?.includes(plan.target))
              : live.apps[plan.target]) !== plan.enabled
          );
        })));
  if (currentPlanItemsDrifted && !planItemsInvalidated) {
    setPlanItemsInvalidated(true);
    setPreconfigureConsentGen(null);
  }
  const isPlanItemsStale =
    plan !== null &&
    !hasExecuted &&
    !running &&
    (planItemsInvalidated || currentPlanItemsDrifted);
  const isPlanStale = isPlanInstallStateStale || isPlanItemsStale;
  const isPlanTargetUnknown =
    plan !== null &&
    !hasExecuted &&
    (planInstallSnapshot?.state === "unknown" ||
      currentPlanTargetInstallState === "unknown");

  const activeTargetPendingLocks = useMemo(
    () =>
      Object.values(allPendingLocks).filter(
        (lock): lock is BulkAssignmentPendingLock =>
          lock.kind === kind && lock.target === activeTarget,
      ),
    [allPendingLocks, kind, activeTarget],
  );
  const activeTargetInFlightLocks = useMemo(
    () =>
      Object.values(allInFlightLocks).filter(
        (lock): lock is BulkAssignmentInFlightLock =>
          lock.kind === kind && lock.target === activeTarget,
      ),
    [allInFlightLocks, kind, activeTarget],
  );
  const activeTargetInFlightIds = useMemo(
    () => new Set(activeTargetInFlightLocks.map((lock) => lock.itemId)),
    [activeTargetInFlightLocks],
  );
  const activeTargetPendingIds = useMemo(
    () => new Set(activeTargetPendingLocks.map((lock) => lock.itemId)),
    [activeTargetPendingLocks],
  );
  const activeTargetLockedIds = useMemo(
    () => new Set([...activeTargetInFlightIds, ...activeTargetPendingIds]),
    [activeTargetInFlightIds, activeTargetPendingIds],
  );

  const effectiveSelected = useMemo(
    () =>
      pruneStaleBulkAssignmentSelection(
        selected,
        resolvedItems,
        activeTargetLockedIds,
      ),
    [selected, resolvedItems, activeTargetLockedIds],
  );
  if (effectiveSelected !== selected) {
    setSelected(effectiveSelected);
  }

  const nameCounts = useMemo(() => {
    const counts = new Map<string, number>();
    for (const item of dedupedItems) {
      const displayName = itemDisplayName(item);
      counts.set(displayName, (counts.get(displayName) ?? 0) + 1);
    }
    return counts;
  }, [dedupedItems]);

  const visible = useMemo(() => {
    const query = search.trim().toLocaleLowerCase();
    if (!query) return dedupedItems;
    return dedupedItems.filter((item) =>
      `${item.name} ${item.id} ${item.sourceLabel ?? ""}`
        .toLocaleLowerCase()
        .includes(query),
    );
  }, [dedupedItems, search]);

  const selectableVisible = useMemo(
    () =>
      visible.filter(
        (item) =>
          !activeTargetLockedIds.has(item.id) &&
          !resolvedItems.conflictedIds.has(item.id),
      ),
    [visible, activeTargetLockedIds, resolvedItems.conflictedIds],
  );

  const chosen = useMemo(
    () =>
      dedupedItems.filter(
        (item) =>
          effectiveSelected.has(item.id) &&
          !activeTargetLockedIds.has(item.id) &&
          !resolvedItems.conflictedIds.has(item.id),
      ),
    [
      dedupedItems,
      effectiveSelected,
      activeTargetLockedIds,
      resolvedItems.conflictedIds,
    ],
  );

  const hiddenSelectedCount = useMemo(
    () => countHiddenSelectedItems(chosen, visible),
    [chosen, visible],
  );

  const activeTargetVerifiedResults = useMemo(
    () => allVerifiedResults[bulkAssignmentScopeKey(kind, activeTarget)] ?? [],
    [allVerifiedResults, kind, activeTarget],
  );

  const activeTargetVerifiedSummary = useMemo(
    () =>
      activeTargetVerifiedResults.length > 0
        ? summarizeBulkAssignmentResults(activeTargetVerifiedResults)
        : null,
    [activeTargetVerifiedResults],
  );

  const liveItemsById = useMemo(
    () => new Map(dedupedItems.map((item) => [item.id, item])),
    [dedupedItems],
  );

  const selectionPreview = useMemo(
    () =>
      analyzeBulkAssignmentPlan(
        chosen,
        activeTarget,
        enabled,
        isTargetUninstalled,
      ),
    [chosen, activeTarget, enabled, isTargetUninstalled],
  );

  const selectionChecksUnchanged =
    !selectionPreview.hasExecutableChanges &&
    selectionPreview.unchangedCount > 0;

  const verifyUnchanged = async (
    snapshot: BulkAssignmentPlan,
    epoch: number,
  ) => {
    let verified = false;
    try {
      verified = (await onVerifyUnchanged?.(snapshot)) === true;
    } catch {
      // No target evidence is available. Never fall back to the library flags.
    }
    if (mountedRef.current && executionEpochRef.current === epoch)
      setUnchangedVerified(verified);
  };
  const executionSummary = useMemo(
    () =>
      plan && resultTracker && hasExecuted
        ? summarizeBulkAssignmentExecution(plan, resultTracker, executionError)
        : null,
    [plan, resultTracker, hasExecuted, executionError],
  );

  const planHasLockedPendingItem = useMemo(() => {
    if (!plan) return false;
    return dedupeBulkAssignmentItems(plan.items).some((item) => {
      const key = bulkAssignmentPendingLockKey(kind, plan.target, item.id);
      return (
        Object.prototype.hasOwnProperty.call(allPendingLocks, key) ||
        Object.prototype.hasOwnProperty.call(allInFlightLocks, key)
      );
    });
  }, [plan, allPendingLocks, allInFlightLocks, kind]);

  const unchangedMatches =
    checkingUnchanged &&
    !isPlanStale &&
    !isPlanTargetUnknown &&
    !planHasLockedPendingItem &&
    unchangedVerified === true;
  const unchangedVerifying =
    checkingUnchanged &&
    unchangedVerified === null &&
    !isPlanTargetUnknown &&
    !isPlanStale &&
    !planHasLockedPendingItem;
  const resetPreviewState = (options?: {
    readonly preserveTarget?: SkillTargetId;
    readonly stripLockedFromSelection?: boolean;
  }) => {
    executionEpochRef.current += 1;
    const targetToKeep = options?.preserveTarget;
    if (targetToKeep) {
      setTarget(targetToKeep);
      if (
        resolveBulkAssignmentTargetInstallState(
          targetInstallStates,
          targetToKeep,
        ) === "uninstalled"
      ) {
        setShowUninstalledTargets(true);
      }
      if (options?.stripLockedFromSelection) {
        setSelected((current) => {
          const next = new Map(current);
          for (const lock of Object.values(allPendingLocks)) {
            if (lock.kind === kind && lock.target === targetToKeep) {
              next.delete(lock.itemId);
            }
          }
          for (const lock of Object.values(allInFlightLocks)) {
            if (lock.kind === kind && lock.target === targetToKeep) {
              next.delete(lock.itemId);
            }
          }
          if (plan && resultTracker && hasExecuted) {
            for (const item of dedupeBulkAssignmentItems(plan.items)) {
              const entry =
                resultTracker.byKey[
                  bulkAssignmentResultKey(item.id, plan.target)
                ];
              if (
                !entry ||
                toAuthoritativeAssignmentStatus(entry.status) ===
                  "pending_verification"
              ) {
                next.delete(item.id);
              }
            }
          }
          return next;
        });
      }
    }
    setPlan(null);
    setInstallationChanged(false);
    setUnchangedVerified(null);
    setPlanInstallSnapshot(null);
    setPlanItemsInvalidated(false);
    setPreconfigureConsentGen(null);
    setResultTracker(null);
    setHasExecuted(false);
    setExecutionError(false);
    setVerifyFeedback(null);
  };

  const retry = (mode: "unfinished" | "failed_only" = "unfinished") => {
    if (pending.current || !plan) return;
    const retryIds = selectRetryableBulkAssignmentIds(
      plan,
      resultTracker,
      mode,
    ).filter((id) => {
      const key = bulkAssignmentPendingLockKey(kind, plan.target, id);
      return (
        !Object.prototype.hasOwnProperty.call(allPendingLocks, key) &&
        !Object.prototype.hasOwnProperty.call(allInFlightLocks, key)
      );
    });
    const nextSelected = new Map<string, BulkAssignmentSelectionSignature>();
    for (const id of retryIds) {
      const live = resolvedItems.unambiguousById.get(id);
      if (live) {
        nextSelected.set(id, createBulkAssignmentSelectionSignature(live));
      }
    }
    setSelected(nextSelected);
    resetPreviewState({ preserveTarget: plan.target });
  };

  const handleConfirmExecute = async () => {
    if (
      !onExecute ||
      !plan ||
      !planPreview ||
      pending.current ||
      locked ||
      !plan.items.length ||
      !planPreview.hasExecutableChanges ||
      isPlanStale ||
      isPlanTargetUnknown ||
      planHasLockedPendingItem ||
      (plan.preconfigureOnly && !allowPreconfigure)
    ) {
      return;
    }
    const planToExecute: BulkAssignmentPlan =
      plan.operationId && plan.operationId.length > 0
        ? plan
        : { ...plan, operationId: createBulkAssignmentOperationId() };
    const executionEpoch = executionEpochRef.current + 1;
    executionEpochRef.current = executionEpoch;
    pending.current = true;
    setRunning(true);
    setVerifyFeedback(null);
    setExecutionError(false);
    setSelected((current) => {
      if (current.size === 0) return current;
      const next = new Map(current);
      for (const item of dedupeBulkAssignmentItems(planToExecute.items)) {
        next.delete(item.id);
      }
      return next;
    });
    try {
      let targetChanged = false;
      const outcome = await runTrackedBulkAssignmentExecution({
        kind,
        plan: planToExecute,
        execute: async (snapshot, report) => {
          targetChanged =
            (await onExecute(snapshot, report)) === "installation_changed";
        },
        onTrackerUpdate: (tracker) => {
          if (
            mountedRef.current &&
            executionEpochRef.current === executionEpoch
          ) {
            setResultTracker(tracker);
          }
        },
      });
      if (mountedRef.current && executionEpochRef.current === executionEpoch) {
        if (targetChanged) {
          setPreconfigureConsentGen(null);
          setInstallationChanged(true);
          setResultTracker(null);
          setSelected(
            new Map(
              plan.items.map((item) => [
                item.id,
                createBulkAssignmentSelectionSignature(item),
              ]),
            ),
          );
          return;
        }
        setResultTracker(outcome.tracker);
        setHasExecuted(true);
        setExecutionError(outcome.summary.hasError);
      }
    } finally {
      pending.current = false;
      if (mountedRef.current) {
        setRunning(false);
      }
    }
  };

  const handleVerifyPending = async () => {
    if (!plan || !resultTracker || pending.current || locked) return;
    const previewNetChangeIds = new Set(
      (planPreview?.entries ?? [])
        .filter((entry) => entry.state === "net_change")
        .map((entry) => entry.item.id),
    );
    const pendingItems = dedupeBulkAssignmentItems(plan.items).filter(
      (item) => {
        const entry =
          resultTracker.byKey[bulkAssignmentResultKey(item.id, plan.target)];
        if (entry) {
          return (
            toAuthoritativeAssignmentStatus(entry.status) ===
            "pending_verification"
          );
        }
        return previewNetChangeIds.has(item.id);
      },
    );
    const pendingIds = pendingItems.map((item) => item.id);
    if (pendingIds.length === 0) return;

    if (!onVerifyPending && !onRefresh) {
      setVerifyFeedback(
        "当前视图暂未接入只读对账接口，请关闭后刷新列表核对最新状态，严禁自动重试写入。",
      );
      return;
    }

    const verifyEpoch = executionEpochRef.current;
    pending.current = true;
    setVerifying(true);
    setVerifyFeedback(null);
    try {
      if (onVerifyPending) {
        const verified = await onVerifyPending(plan, pendingIds);
        if (executionEpochRef.current !== verifyEpoch) {
          return;
        }
        const pendingIdSet = new Set(pendingIds);
        const pendingItemById = new Map(
          pendingItems.map((item) => [item.id, item]),
        );
        const merged = mergeVerificationResultsByKey(
          verified ?? [],
          plan.target,
          pendingIdSet,
        );
        if (merged.ordered.length > 0) {
          let nextTracker = resultTracker;
          const keysToRelease: string[] = [];
          const locksToRetain: BulkAssignmentPendingLock[] = [];

          for (const entry of merged.ordered) {
            nextTracker = recordBulkAssignmentResult(nextTracker, entry);
            const lockKey = bulkAssignmentPendingLockKey(
              kind,
              plan.target,
              entry.id,
            );
            if (
              toAuthoritativeAssignmentStatus(entry.status) !==
              "pending_verification"
            ) {
              keysToRelease.push(lockKey);
            } else {
              const item = pendingItemById.get(entry.id);
              if (item) {
                const resultKey = bulkAssignmentResultKey(
                  entry.id,
                  plan.target,
                );
                const reason: PendingVerificationReason =
                  merged.contradictedKeys.has(resultKey)
                    ? "response_lost"
                    : (entry.verificationReason ??
                      allPendingLocks[lockKey]?.reason ??
                      "response_lost");
                locksToRetain.push(
                  createBulkAssignmentPendingLock(kind, plan, item, reason),
                );
              }
            }
          }

          setResultTracker(nextTracker);
          releaseBulkAssignmentPendingLocks(keysToRelease, plan.operationId);
          upsertBulkAssignmentPendingLocks(locksToRetain);
          if (keysToRelease.length > 0) {
            setSelected((current) => {
              if (current.size === 0) return current;
              const next = new Map(current);
              for (const entry of merged.ordered) {
                if (
                  toAuthoritativeAssignmentStatus(entry.status) !==
                  "pending_verification"
                ) {
                  next.delete(entry.id);
                }
              }
              return next;
            });
          }

          const nextSummary = summarizeBulkAssignmentExecution(
            plan,
            nextTracker,
            false,
          );
          setExecutionError(nextSummary.hasError);
          if (merged.contradictedKeys.size > 0) {
            setVerifyFeedback(
              "只读核对返回了互相矛盾的状态，相关条目仍保持待核对并锁定，请稍后再次刷新核对，严禁自动重试写入。",
            );
          }
        } else {
          setVerifyFeedback(
            "只读核对已完成，但暂未返回待核对项的最终状态，请稍后再次刷新核对，勿重复提交。",
          );
        }
      } else if (onRefresh) {
        await onRefresh();
        if (executionEpochRef.current !== verifyEpoch) {
          return;
        }
        setVerifyFeedback(
          "已执行只读刷新，请核对最新列表状态后再决定是否重新预览，严禁盲目重试。",
        );
      }
    } catch {
      if (executionEpochRef.current === verifyEpoch) {
        setVerifyFeedback(
          "只读核对失败，暂未确认提交状态；请稍后再次刷新核对，严禁自动重试写入。",
        );
      }
    } finally {
      pending.current = false;
      setVerifying(false);
    }
  };

  const handleVerifySelectionLocks = async () => {
    if (
      (activeTargetPendingLocks.length === 0 &&
        activeTargetInFlightLocks.length === 0) ||
      pending.current ||
      locked
    ) {
      return;
    }
    if (!onVerifyPending && !onRefresh) {
      setVerifyFeedback(
        activeTargetInFlightLocks.length > 0 &&
          activeTargetPendingLocks.length === 0
          ? "当前仍有操作正在后台执行，暂未收到最终结果，已继续锁定禁止重复提交。"
          : "当前视图暂未接入只读对账接口，请关闭后刷新列表核对最新状态，严禁自动重试写入。",
      );
      return;
    }

    const verifyEpoch = executionEpochRef.current;
    pending.current = true;
    setVerifying(true);
    setVerifyFeedback(null);
    try {
      if (onVerifyPending) {
        const pendingBatches = reconstructBulkAssignmentVerificationPlans(
          activeTargetPendingLocks,
          dedupedItems,
        );
        const inFlightBatches = reconstructBulkAssignmentVerificationPlans(
          activeTargetInFlightLocks,
          dedupedItems,
        );
        const locksByOperationAndItem = new Map<
          string,
          BulkAssignmentPendingLock
        >();
        // Capture both directions before recovery releases the operation's
        // locks. This map belongs to one click on one target only.
        const operations = new Map<string, MatrixVerification>();
        for (const lock of activeTargetPendingLocks) {
          if (!lock.preconfigureOnly) {
            const operation = operations.get(lock.operationId) ?? {
              enabledById: new Map<string, boolean>(),
            };
            operation.enabledById.set(lock.itemId, lock.enabled);
            operations.set(lock.operationId, operation);
          }
          locksByOperationAndItem.set(
            `${lock.operationId}\u0000${lock.itemId}`,
            lock,
          );
        }

        let unlockedCount = 0;
        let contradictedCount = 0;
        const verifiedByItemId = new Map<string, BulkAssignmentResult>();
        const unlockedItemIds: string[] = [];

        for (const { plan: lockPlan, pendingIds: lockIds } of pendingBatches) {
          const operation =
            !lockPlan.preconfigureOnly && lockPlan.operationId
              ? operations.get(lockPlan.operationId)
              : undefined;
          const verified =
            operation && operation.enabledById.size > lockIds.length
              ? await onVerifyPending(lockPlan, lockIds, operation)
              : await onVerifyPending(lockPlan, lockIds);
          if (executionEpochRef.current !== verifyEpoch) {
            return;
          }
          const lockIdSet = new Set(lockIds);
          const merged = mergeVerificationResultsByKey(
            verified ?? [],
            lockPlan.target,
            lockIdSet,
          );
          const currentInFlight = getBulkAssignmentInFlightLocksSnapshot();
          const keysToRelease: string[] = [];
          const locksToRetain: BulkAssignmentPendingLock[] = [];
          const returnedIds = new Set<string>();

          for (const entry of merged.ordered) {
            returnedIds.add(entry.id);
            const lock = locksByOperationAndItem.get(
              `${lockPlan.operationId ?? ""}\u0000${entry.id}`,
            );
            if (!lock) continue;
            if (
              Object.prototype.hasOwnProperty.call(currentInFlight, lock.key)
            ) {
              locksToRetain.push(lock);
              verifiedByItemId.set(entry.id, {
                id: entry.id,
                name: entry.name,
                target: lockPlan.target,
                status: "pending_verification",
                verificationReason: "response_lost",
              });
              continue;
            }
            if (
              toAuthoritativeAssignmentStatus(entry.status) !==
              "pending_verification"
            ) {
              keysToRelease.push(lock.key);
              unlockedItemIds.push(entry.id);
              unlockedCount += 1;
              verifiedByItemId.set(entry.id, {
                ...entry,
                target: lockPlan.target,
                ...(entry.status === "confirmed" && lock.preconfigureOnly
                  ? { preconfiguredOnly: true }
                  : {}),
              });
            } else {
              const resultKey = bulkAssignmentResultKey(
                entry.id,
                lockPlan.target,
              );
              const nextReason: PendingVerificationReason =
                merged.contradictedKeys.has(resultKey)
                  ? "response_lost"
                  : (entry.verificationReason ?? lock.reason);
              locksToRetain.push({
                ...lock,
                reason: nextReason,
              });
              verifiedByItemId.set(entry.id, {
                ...entry,
                target: lockPlan.target,
                status: "pending_verification",
                verificationReason: nextReason,
              });
            }
          }

          for (const lockId of lockIds) {
            if (returnedIds.has(lockId)) continue;
            const lock = locksByOperationAndItem.get(
              `${lockPlan.operationId ?? ""}\u0000${lockId}`,
            );
            if (!lock) continue;
            verifiedByItemId.set(lockId, {
              id: lockId,
              name: liveItemsById.get(lockId)?.name ?? lockId,
              target: lockPlan.target,
              status: "pending_verification",
              verificationReason: lock.reason,
            });
          }

          contradictedCount += merged.contradictedKeys.size;
          releaseBulkAssignmentPendingLocks(
            keysToRelease,
            lockPlan.operationId,
          );
          upsertBulkAssignmentPendingLocks(locksToRetain);
        }

        if (unlockedItemIds.length > 0) {
          setSelected((current) => {
            if (current.size === 0) return current;
            const next = new Map(current);
            for (const id of unlockedItemIds) {
              next.delete(id);
            }
            return next;
          });
        }

        if (verifiedByItemId.size > 0) {
          setBulkAssignmentVerifiedResults(kind, activeTarget, [
            ...verifiedByItemId.values(),
          ]);
        }

        // Read-only probe for in-flight operations never unlocks keys still executing in memory.
        for (const {
          plan: inFlightPlan,
          pendingIds: inFlightIds,
        } of inFlightBatches) {
          await onVerifyPending(inFlightPlan, inFlightIds);
          if (executionEpochRef.current !== verifyEpoch) {
            return;
          }
        }

        const remainingInFlightCount = Object.values(
          getBulkAssignmentInFlightLocksSnapshot(),
        ).filter(
          (lock) => lock.kind === kind && lock.target === activeTarget,
        ).length;

        if (remainingInFlightCount > 0 && unlockedCount === 0) {
          setVerifyFeedback(
            "当前仍有操作正在后台执行，暂未收到最终结果，已继续锁定禁止重复提交。",
          );
        } else if (unlockedCount > 0 && contradictedCount === 0) {
          setVerifyFeedback(
            unlockedCount === activeTargetPendingLocks.length &&
              remainingInFlightCount === 0
              ? "待核对项已完成只读核对并解除锁定。"
              : `已完成 ${unlockedCount} 项只读核对并解除锁定，其余未结项仍保持锁定。`,
          );
        } else if (unlockedCount > 0 && contradictedCount > 0) {
          setVerifyFeedback(
            `已完成 ${unlockedCount} 项只读核对并解除锁定，另有 ${contradictedCount} 项返回状态矛盾仍保持锁定。`,
          );
        } else if (contradictedCount > 0) {
          setVerifyFeedback(
            "只读核对返回了互相矛盾的状态，相关条目仍保持锁定，请稍后再次刷新核对，严禁自动重试写入。",
          );
        } else {
          setVerifyFeedback(
            "只读核对已完成，但暂未返回待核对项的最终状态，相关条目仍保持锁定。",
          );
        }
      } else if (onRefresh) {
        await onRefresh();
        if (executionEpochRef.current !== verifyEpoch) {
          return;
        }
        setVerifyFeedback(
          activeTargetInFlightLocks.length > 0
            ? "已执行只读刷新；仍有操作正在后台执行，已继续锁定禁止重复提交。"
            : "已执行只读刷新，请关闭后核对最新列表状态，严禁盲目重试。",
        );
      }
    } catch {
      if (executionEpochRef.current === verifyEpoch) {
        setVerifyFeedback(
          "只读核对失败，暂未确认提交状态；相关条目仍保持锁定，请稍后再试。",
        );
      }
    } finally {
      pending.current = false;
      if (mountedRef.current) {
        setVerifying(false);
      }
    }
  };

  const handleReadOnlyRefresh = async () => {
    if (!onRefresh || pending.current || locked) return;
    const refreshEpoch = executionEpochRef.current;
    pending.current = true;
    setVerifying(true);
    setVerifyFeedback(null);
    try {
      await onRefresh();
      if (executionEpochRef.current === refreshEpoch) {
        setVerifyFeedback("已执行只读刷新，请返回重新选择并生成新预览。");
      }
    } catch {
      if (executionEpochRef.current === refreshEpoch) {
        setVerifyFeedback("只读刷新失败，请稍后重试。");
      }
    } finally {
      pending.current = false;
      setVerifying(false);
    }
  };

  const handleSelectVerifiedFailedOnly = () => {
    if (pending.current || locked) return;
    const nextSelected = new Map<string, BulkAssignmentSelectionSignature>();
    for (const entry of activeTargetVerifiedResults) {
      if (toAuthoritativeAssignmentStatus(entry.status) !== "failed") continue;
      if (activeTargetLockedIds.has(entry.id)) continue;
      const live = resolvedItems.unambiguousById.get(entry.id);
      if (live) {
        nextSelected.set(
          entry.id,
          createBulkAssignmentSelectionSignature(live),
        );
      }
    }
    setSelected(nextSelected);
  };

  const planTargetLabel = plan
    ? (SKILL_TARGETS.find((entry) => entry.id === plan.target)?.label ??
      plan.target)
    : null;

  const confirmDisabled =
    isPreviewOnly ||
    locked ||
    !plan ||
    !plan.items.length ||
    !planPreview?.hasExecutableChanges ||
    isPlanStale ||
    isPlanTargetUnknown ||
    planHasLockedPendingItem ||
    (Boolean(plan.preconfigureOnly) && !allowPreconfigure);

  const hasPendingVerification =
    (executionSummary?.pendingVerificationCount ?? 0) > 0;
  const hasFailedItems = (executionSummary?.failedCount ?? 0) > 0;
  const hasConflictItems = (executionSummary?.conflictCount ?? 0) > 0;
  const allFailedUncommitted = useMemo(() => {
    if (!plan || !resultTracker || !hasFailedItems) return false;
    const failedEntries = Object.values(resultTracker.byKey).filter(
      (entry) => toAuthoritativeAssignmentStatus(entry.status) === "failed",
    );
    return (
      failedEntries.length > 0 &&
      failedEntries.every(
        (entry) =>
          entry.failureReason === "pre_read_failed" ||
          entry.failureReason === "uncommitted",
      )
    );
  }, [plan, resultTracker, hasFailedItems]);

  return (
    <Dialog
      open
      originRef={originRef}
      title={`${kind} 批量分配`}
      size="comfortable"
      description="为所选软件批量开启或关闭所选资源。"
      onOpenChange={(open) => {
        if (!open && !locked && !pending.current) onClose();
      }}
      actions={
        <>
          <Button
            disabled={locked}
            onClick={() => {
              if (!pending.current) onClose();
            }}
          >
            关闭
          </Button>
          {plan ? (
            <>
              <Button
                disabled={locked}
                onClick={() => {
                  if (pending.current) return;
                  resetPreviewState({
                    preserveTarget: plan.target,
                    stripLockedFromSelection: true,
                  });
                }}
              >
                重新选择
              </Button>
              {hasExecuted ? (
                executionSummary?.allSettledComplete ? (
                  <Button
                    className="fy-control-button-primary"
                    disabled={locked}
                    onClick={() => {
                      if (!pending.current) onClose();
                    }}
                  >
                    完成
                  </Button>
                ) : hasPendingVerification ? (
                  <>
                    {hasFailedItems ? (
                      <Button
                        disabled={locked}
                        onClick={() => retry("failed_only")}
                      >
                        仅重试失败项
                      </Button>
                    ) : null}
                    <Button
                      className="fy-control-button-primary"
                      disabled={locked}
                      onClick={() => void handleVerifyPending()}
                    >
                      {verifying ? "核对中…" : "刷新核对"}
                    </Button>
                  </>
                ) : (
                  <>
                    {onRefresh && hasConflictItems ? (
                      <Button
                        disabled={locked}
                        onClick={() => void handleReadOnlyRefresh()}
                      >
                        {verifying ? "核对中…" : "刷新核对"}
                      </Button>
                    ) : null}
                    {hasFailedItems && hasConflictItems ? (
                      <Button
                        className="fy-control-button-primary"
                        disabled={locked}
                        onClick={() => retry("failed_only")}
                      >
                        仅重试失败项
                      </Button>
                    ) : null}
                    <Button
                      disabled={locked}
                      onClick={() => retry("unfinished")}
                    >
                      选择未完成项重新预览
                    </Button>
                  </>
                )
              ) : running ? (
                <Button className="fy-control-button-primary" disabled>
                  执行中…
                </Button>
              ) : (
                <Button
                  className="fy-control-button-primary"
                  disabled={confirmDisabled}
                  onClick={() => void handleConfirmExecute()}
                >
                  确认执行 · {planPreview?.netChangeCount ?? 0}
                </Button>
              )}
            </>
          ) : (
            <>
              {activeTargetPendingLocks.length > 0 ||
              activeTargetInFlightLocks.length > 0 ? (
                <Button
                  disabled={locked}
                  onClick={() => void handleVerifySelectionLocks()}
                >
                  {verifying ? "核对中…" : "刷新核对"}
                </Button>
              ) : null}
              <Button
                className="fy-control-button-primary"
                disabled={locked || !chosen.length}
                onClick={() => {
                  const eligibleChosen = chosen.filter(
                    (item) =>
                      !activeTargetLockedIds.has(item.id) &&
                      !resolvedItems.conflictedIds.has(item.id),
                  );
                  if (eligibleChosen.length === 0) return;
                  setTarget(activeTarget);
                  executionEpochRef.current += 1;
                  const snapshot: BulkAssignmentPlan = {
                    target: activeTarget,
                    enabled,
                    operationId: createBulkAssignmentOperationId(),
                    items: eligibleChosen.map((item) => ({
                      ...item,
                      apps: { ...item.apps },
                      ...(item.preconfiguredTargets
                        ? {
                            preconfiguredTargets: [
                              ...item.preconfiguredTargets,
                            ],
                          }
                        : {}),
                      ...(item.readOnlyTargets
                        ? { readOnlyTargets: [...item.readOnlyTargets] }
                        : {}),
                    })),
                    ...(activeTargetInstallState === "uninstalled"
                      ? { preconfigureOnly: true }
                      : {}),
                  };
                  const snapshotPreview = analyzeBulkAssignmentPlan(
                    snapshot.items,
                    snapshot.target,
                    snapshot.enabled,
                    snapshot.preconfigureOnly,
                  );
                  setPlan(snapshot);
                  setUnchangedVerified(null);
                  if (
                    !snapshotPreview.hasExecutableChanges &&
                    snapshotPreview.unchangedCount > 0 &&
                    !isTargetUnknown
                  ) {
                    const unchangedIds = new Set(
                      snapshotPreview.entries
                        .filter((entry) => entry.state === "unchanged")
                        .map((entry) => entry.item.id),
                    );
                    const unchangedPlan: BulkAssignmentPlan =
                      unchangedIds.size === snapshot.items.length
                        ? snapshot
                        : {
                            ...snapshot,
                            items: snapshot.items.filter((item) =>
                              unchangedIds.has(item.id),
                            ),
                          };
                    void verifyUnchanged(
                      unchangedPlan,
                      executionEpochRef.current,
                    );
                  }
                  setPlanInstallSnapshot({
                    target: activeTarget,
                    state: activeTargetInstallState,
                    generation: installGeneration,
                  });
                  setPlanItemsInvalidated(false);
                  setResultTracker(null);
                  setHasExecuted(false);
                  setExecutionError(false);
                  setVerifyFeedback(null);
                }}
              >
                预览所选 · {chosen.length}
              </Button>
            </>
          )}
        </>
      }
    >
      {plan && planPreview ? (
        <div style={{ display: "grid", gap: "var(--fy-space-md)" }}>
          <div style={{ display: "grid", gap: "var(--fy-space-xs)" }}>
            <p style={{ margin: 0 }}>
              目标：{planTargetLabel} ·{" "}
              {plan.preconfigureOnly
                ? plan.enabled
                  ? "保存预配置"
                  : "撤销预配置"
                : plan.enabled
                  ? "启用"
                  : "停用"}{" "}
              · {plan.items.length} 项
            </p>
            <p
              style={{
                margin: 0,
                color: "var(--fy-text-secondary)",
                fontSize: "var(--fy-font-caption)",
              }}
            >
              {hasExecuted && executionSummary ? (
                formatIndependentCountsLine(executionSummary, {
                  unreportedCount: executionSummary.unreportedCount,
                  duplicateCallbackCount:
                    executionSummary.duplicateCallbackCount,
                })
              ) : (
                <>
                  本次将变更 {planPreview.netChangeCount} 项 ·{" "}
                  {checkingUnchanged && !unchangedMatches
                    ? "待核对"
                    : "无需更改"}{" "}
                  {planPreview.unchangedCount} 项
                  {planPreview.readOnlyCount > 0
                    ? ` · 只读跳过 ${planPreview.readOnlyCount} 项`
                    : ""}
                  {planPreview.conflictCount > 0
                    ? ` · 冲突排除 ${planPreview.conflictCount} 项`
                    : ""}
                </>
              )}
            </p>
          </div>

          {plan.preconfigureOnly ? (
            <div style={{ display: "grid", gap: "var(--fy-space-sm)" }}>
              <div className="fy-feature-card-meta">
                <Badge
                  tone={
                    hasExecuted &&
                    !executionSummary?.allSettledComplete &&
                    !executionSummary?.confirmedNetChangedCount
                      ? "warning"
                      : "neutral"
                  }
                >
                  {!hasExecuted
                    ? plan.enabled
                      ? "待保存预配置（未安装）"
                      : "待撤销预配置"
                    : executionSummary?.confirmedNetChangedCount
                      ? plan.enabled
                        ? "已保存预配置（未安装）"
                        : "已撤销预配置"
                      : hasPendingVerification
                        ? "预配置待核对（未安装）"
                        : executionSummary?.allSettledComplete
                          ? "预配置已是目标状态（未安装）"
                          : plan.enabled
                            ? "未保存预配置（未安装）"
                            : "未撤销预配置"}
                </Badge>
                <span className="fy-feature-card-note">
                  {plan.enabled
                    ? "仅保存到管理库，不创建外部软件目录，安装后需手动应用。"
                    : "只移除管理库中的预配置，不改变软件中的分配。"}
                  {hasPendingVerification ? "未确认的项目请先刷新核对。" : null}
                </span>
              </div>
              {!hasExecuted && !isPlanStale ? (
                <label
                  className="fy-feature-check"
                  style={{ cursor: locked ? "not-allowed" : "pointer" }}
                >
                  <Checkbox
                    label={plan.enabled ? "仅保存预配置" : "仅撤销预配置"}
                    checked={allowPreconfigure}
                    disabled={locked}
                    onCheckedChange={(checked) =>
                      setPreconfigureConsentGen(
                        checked ? installGeneration : null,
                      )
                    }
                  />
                  <span>
                    {plan.enabled
                      ? "仅保存预配置（安装后需手动应用）"
                      : "仅撤销预配置"}
                  </span>
                </label>
              ) : null}
            </div>
          ) : null}

          {!hasExecuted && !running && isPlanStale ? (
            <InlineNotice tone="warning">
              {installationChanged
                ? "目标软件的安装状态已变化或暂时无法确认，未写入。请点击「重新选择」并重新预览。"
                : isPlanInstallStateStale
                  ? currentPlanTargetInstallState === "uninstalled"
                    ? "目标软件的安装状态已变为未安装，当前预览已失效，无法直接执行。请点击「重新选择」重新预览并显式勾选「仅保存预配置」。"
                    : "目标软件的安装状态已发生变化，当前预览已失效，无法直接执行。请点击「重新选择」并重新生成预览。"
                  : "预览中的资源属性、版本、只读状态或列表内容已发生变化，当前预览已失效，无法直接执行。请点击「重新选择」并重新生成预览。"}
            </InlineNotice>
          ) : null}

          {!hasExecuted && !running && !isPlanStale && isPlanTargetUnknown ? (
            <InlineNotice tone="warning">
              当前目标软件的安装状态未知，仅允许预览，不可确认执行。请等待状态明确后返回重新预览。
            </InlineNotice>
          ) : null}

          {!hasExecuted && !planPreview.hasExecutableChanges ? (
            <InlineNotice
              tone={
                checkingUnchanged && !unchangedMatches && !unchangedVerifying
                  ? "warning"
                  : "info"
              }
            >
              {checkingUnchanged
                ? unchangedMatches
                  ? planPreview.allUnchanged
                    ? "已保存的配置相同，无需更改"
                    : planPreview.conflictCount === 0
                      ? "已保存的配置相同，无需更改；只读项将跳过。"
                      : "已保存的配置相同，无需更改；其余只读或冲突项已跳过。"
                  : unchangedVerifying
                    ? "正在核对已保存的配置…"
                    : "无法核对已保存的配置，未做更改。请刷新后重新预览。"
                : planPreview.allReadOnly
                  ? "所选条目在当前目标上均为只读，无法写入更改。"
                  : "本次无可执行变更（所选条目均为只读或冲突），已禁用执行。"}
            </InlineNotice>
          ) : null}

          {executionError ? (
            <InlineNotice tone="error">
              读取或执行失败；不能确认完成。请刷新后重新预览。
            </InlineNotice>
          ) : null}

          {hasExecuted && executionSummary && hasPendingVerification ? (
            <InlineNotice tone="warning">
              {executionSummary.submittedReadbackFailedCount > 0 &&
              executionSummary.responseLostCount > 0
                ? `已提交，待核对 ${executionSummary.submittedReadbackFailedCount} 项；结果待核对（提交未知）${executionSummary.responseLostCount} 项。请先点击「刷新核对」执行只读查询，严禁自动重试写入。`
                : executionSummary.responseLostCount > 0
                  ? `结果待核对（${executionSummary.responseLostCount} 项未收到最终状态返回或提交未知）。请先点击「刷新核对」执行只读查询，严禁自动重试写入。`
                  : `已提交，待核对（${executionSummary.submittedReadbackFailedCount} 项已收到提交记录但状态读回失败）。请先点击「刷新核对」执行只读查询，勿盲目重试写入。`}
            </InlineNotice>
          ) : null}

          {hasExecuted &&
          executionSummary &&
          !executionError &&
          !hasPendingVerification &&
          hasConflictItems ? (
            <InlineNotice tone="warning">
              {hasFailedItems
                ? `存在冲突或只读项（${executionSummary.conflictCount} 项，未覆盖写入），另有 ${executionSummary.failedCount} 项失败；可先「仅重试失败项」，或刷新核对后重新预览。`
                : `存在冲突或只读项（${executionSummary.conflictCount} 项），未覆盖写入；请刷新核对后重新预览。`}
            </InlineNotice>
          ) : null}

          {hasExecuted &&
          executionSummary &&
          !executionError &&
          !hasPendingVerification &&
          !hasConflictItems &&
          hasFailedItems ? (
            <InlineNotice tone="error">
              {plan.preconfigureOnly && executionSummary.unchangedCount > 0
                ? `${executionSummary.unchangedCount} 项已是目标状态无需更改，${executionSummary.failedCount} 项未完成。可重新预览未完成项。`
                : allFailedUncommitted
                  ? `${executionSummary.failedCount} 项尚未提交任何更改；可重新预览并重试。`
                  : `${executionSummary.failedCount} 项未完成提交；可选择未完成项重新预览后再试。`}
            </InlineNotice>
          ) : null}

          {hasExecuted && executionSummary?.allSettledComplete ? (
            <InlineNotice tone="info">
              {plan.preconfigureOnly
                ? "预配置已核对完成，未改变软件中的分配。"
                : "所选项目已全部核对完成。"}
            </InlineNotice>
          ) : null}

          {verifyFeedback ? (
            <InlineNotice tone="warning">{verifyFeedback}</InlineNotice>
          ) : null}

          <div
            className="fy-feature-list"
            aria-label="批量预览与结果"
            aria-live="polite"
            style={{ marginTop: 0 }}
          >
            {plan.items.map((item) => {
              const displayName = itemDisplayName(item);
              const showSecondaryId = item.id !== displayName;
              const resultKey = bulkAssignmentResultKey(item.id, plan.target);
              const itemResult = resultTracker?.byKey[resultKey];
              const previewEntry = planPreview.entries.find(
                (entry) => entry.item.id === item.id,
              );
              const statusText = itemResult
                ? formatResultStatusLabel(
                    itemResult,
                    plan.preconfigureOnly,
                    plan.enabled,
                  )
                : hasExecuted
                  ? "结果待核对：未收到该项状态返回，请先点击「刷新核对」"
                  : checkingUnchanged &&
                      !unchangedMatches &&
                      previewEntry?.state === "unchanged"
                    ? "管理库记录相同，实际配置待核对"
                    : formatPreviewStatusLabel(
                        item,
                        plan,
                        currentPlanTargetInstallState ?? "compat_unprovided",
                        previewEntry?.state === "conflict",
                        isPreviewOnly,
                      );

              return (
                <article key={item.id} className="fy-feature-card">
                  <div className="fy-feature-card-meta">
                    <strong>{displayName}</strong>
                    {showSecondaryId ? (
                      <span className="fy-feature-card-note">{item.id}</span>
                    ) : null}
                    {itemResult?.status === "confirmed" &&
                    (itemResult.preconfiguredOnly || plan.preconfigureOnly) ? (
                      <Badge tone="neutral">
                        {plan.enabled
                          ? "已保存预配置（未安装）"
                          : "已撤销预配置"}
                      </Badge>
                    ) : null}
                  </div>
                  <p>{statusText}</p>
                </article>
              );
            })}
          </div>

          {!hasExecuted && isPreviewOnly ? (
            <InlineNotice tone="info">
              当前只能预览，尚未更改分配。
            </InlineNotice>
          ) : null}
        </div>
      ) : (
        <div style={{ display: "grid", gap: "var(--fy-space-md)" }}>
          {isPreviewOnly ? (
            <InlineNotice tone="info">
              当前只能预览，尚未更改分配。
            </InlineNotice>
          ) : null}
          <div className="fy-feature-form-grid">
            <label className="fy-control-field">
              目标软件
              <select
                className="fy-control-select"
                disabled={locked}
                value={activeTarget}
                onChange={(event) => {
                  handleSelectTarget(event.target.value as SkillTargetId);
                }}
              >
                {hasPrimaryTargets
                  ? targetPartition.primary.map((entry) => {
                      const entryState =
                        resolveBulkAssignmentTargetInstallState(
                          targetInstallStates,
                          entry.id,
                        );
                      return (
                        <option key={entry.id} value={entry.id}>
                          {entryState === "installed"
                            ? `${entry.label}（已安装）`
                            : entryState === "unknown"
                              ? `${entry.label}（安装状态未知）`
                              : entry.label}
                        </option>
                      );
                    })
                  : null}
                {hasUninstalledTargets && effectiveShowUninstalledTargets ? (
                  <optgroup label="未安装（仅预配置）">
                    {targetPartition.uninstalled.map((entry) => (
                      <option key={entry.id} value={entry.id}>
                        {entry.label}（未安装 · 仅预配置）
                      </option>
                    ))}
                  </optgroup>
                ) : null}
              </select>
            </label>
            <label className="fy-control-field">
              分配操作
              <select
                className="fy-control-select"
                disabled={locked}
                value={enabled ? "enable" : "disable"}
                onChange={(event) => {
                  setEnabled(event.target.value === "enable");
                  setPreconfigureConsentGen(null);
                }}
              >
                <option value="enable">
                  {isTargetUninstalled ? "保存预配置" : "启用"}
                </option>
                <option value="disable">
                  {isTargetUninstalled ? "撤销预配置" : "停用"}
                </option>
              </select>
            </label>
          </div>

          {hasUninstalledTargets && hasPrimaryTargets ? (
            <div style={{ display: "grid", gap: "var(--fy-space-xs)" }}>
              <Button
                disabled={locked}
                aria-expanded={effectiveShowUninstalledTargets}
                onClick={() => {
                  const next = !effectiveShowUninstalledTargets;
                  setShowUninstalledTargets(next);
                  if (!next && targetInstallStates?.[activeTarget] === false) {
                    handleSelectTarget(
                      targetPartition.primary[0]?.id ?? SKILL_TARGETS[0].id,
                    );
                  }
                }}
              >
                {effectiveShowUninstalledTargets
                  ? `收起未安装软件（${targetPartition.uninstalled.length} 个）`
                  : `展开未安装软件（${targetPartition.uninstalled.length} 个 · 仅可预配置，不立即生效）`}
              </Button>
            </div>
          ) : null}

          {isTargetUninstalled ? (
            <div style={{ display: "grid", gap: "var(--fy-space-xs)" }}>
              <div className="fy-feature-card-meta">
                <Badge tone="neutral">
                  {chosen.length > 0 && selectionPreview.netChangeCount > 0
                    ? enabled
                      ? "待保存预配置（未安装）"
                      : "待撤销预配置"
                    : "未安装（仅预配置）"}
                </Badge>
                <span className="fy-feature-card-note">
                  {enabled
                    ? "只保存到管理库，不创建外部目录，安装后需手动应用。"
                    : "只移除管理库中的预配置，不改变软件中的分配。"}
                </span>
              </div>
              <label
                className="fy-feature-check"
                style={{ cursor: locked ? "not-allowed" : "pointer" }}
              >
                <Checkbox
                  label={enabled ? "仅保存预配置" : "仅撤销预配置"}
                  checked={allowPreconfigure}
                  disabled={locked}
                  onCheckedChange={(checked) =>
                    setPreconfigureConsentGen(
                      checked ? installGeneration : null,
                    )
                  }
                />
                <span>
                  {enabled
                    ? "仅保存预配置（安装后需手动应用）"
                    : "仅撤销预配置"}
                </span>
              </label>
            </div>
          ) : null}

          {isTargetUnknown ? (
            <div className="fy-feature-card-meta">
              <Badge tone="warning">安装状态未知</Badge>
              <span className="fy-feature-card-note">
                当前目标软件的安装状态未知，仅支持预览，暂不允许确认执行；请等待状态检测完成后再试。
              </span>
            </div>
          ) : null}

          {activeTargetInFlightLocks.length > 0 ? (
            <InlineNotice tone="warning">
              当前目标有 {activeTargetInFlightLocks.length}{" "}
              项正在后台执行，已锁定禁止重复提交；请等待执行完成后再核对状态。
            </InlineNotice>
          ) : null}

          {activeTargetPendingLocks.length > 0 ? (
            <InlineNotice tone="warning">
              当前目标有 {activeTargetPendingLocks.length}{" "}
              项待核对，已锁定禁止重复写入；请先点击「刷新核对」完成只读核对后再决定是否重新选择。
            </InlineNotice>
          ) : null}

          {verifyFeedback ? (
            <InlineNotice tone="warning">{verifyFeedback}</InlineNotice>
          ) : null}

          {activeTargetVerifiedResults.length > 0 &&
          activeTargetVerifiedSummary ? (
            <section
              aria-label="核对结果"
              style={{ display: "grid", gap: "var(--fy-space-xs)" }}
            >
              <div
                style={{
                  display: "flex",
                  flexWrap: "wrap",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: "var(--fy-space-sm)",
                }}
              >
                <p
                  style={{
                    margin: 0,
                    color: "var(--fy-text-secondary)",
                    fontSize: "var(--fy-font-caption)",
                  }}
                >
                  最近核对结果：
                  {formatIndependentCountsLine(activeTargetVerifiedSummary)}
                </p>
                {activeTargetVerifiedSummary.failedCount > 0 ? (
                  <Button
                    disabled={locked}
                    onClick={handleSelectVerifiedFailedOnly}
                  >
                    仅重试失败项
                  </Button>
                ) : null}
              </div>
              <div className="fy-feature-list" style={{ marginTop: 0 }}>
                {activeTargetVerifiedResults.map((entry) => {
                  const liveItem = liveItemsById.get(entry.id);
                  const displayName = liveItem
                    ? itemDisplayName(liveItem)
                    : entry.id;
                  const showSecondaryId = entry.id !== displayName;
                  const resultForFormat: BulkAssignmentResult = {
                    ...entry,
                    name: displayName,
                  };
                  return (
                    <div key={entry.id} className="fy-feature-card">
                      <div className="fy-feature-card-meta">
                        <strong>{displayName}</strong>
                        {showSecondaryId ? (
                          <span className="fy-feature-card-note">
                            {entry.id}
                          </span>
                        ) : null}
                      </div>
                      <p>
                        {formatResultStatusLabel(
                          resultForFormat,
                          entry.preconfiguredOnly,
                        )}
                      </p>
                    </div>
                  );
                })}
              </div>
            </section>
          ) : null}

          <FeatureSearch
            value={search}
            onValueChange={setSearch}
            disabled={locked}
            ariaLabel="筛选批量资源"
            placeholder="按名称或标识筛选"
          />

          <div
            style={{
              display: "flex",
              flexWrap: "wrap",
              alignItems: "center",
              justifyContent: "space-between",
              gap: "var(--fy-space-sm)",
            }}
          >
            <p
              style={{
                margin: 0,
                color: "var(--fy-text-secondary)",
                fontSize: "var(--fy-font-caption)",
              }}
            >
              已选 {chosen.length} 项
              {hiddenSelectedCount > 0
                ? `（含筛选隐藏 ${hiddenSelectedCount} 项）`
                : ""}
              {" · "}本次将变更 {selectionPreview.netChangeCount} 项 ·{" "}
              {selectionChecksUnchanged ? "待核对" : "无需更改"}{" "}
              {selectionPreview.unchangedCount} 项
              {selectionPreview.readOnlyCount > 0
                ? ` · 只读跳过 ${selectionPreview.readOnlyCount} 项`
                : ""}
              {selectionPreview.conflictCount > 0
                ? ` · 冲突排除 ${selectionPreview.conflictCount} 项`
                : ""}{" "}
              · 筛选结果 {visible.length} 项
            </p>
            <div className="fy-feature-actions">
              <Button disabled={locked} onClick={() => setSelected(new Map())}>
                清空选择
              </Button>
              <Button
                disabled={locked || !selectableVisible.length}
                onClick={() => {
                  setTarget(activeTarget);
                  setSelected((current) => {
                    const next = new Map(current);
                    for (const item of selectableVisible) {
                      next.set(
                        item.id,
                        createBulkAssignmentSelectionSignature(item),
                      );
                    }
                    return next;
                  });
                }}
              >
                选择筛选结果
              </Button>
            </div>
          </div>

          {chosen.length > 0 && !selectionPreview.hasExecutableChanges ? (
            <InlineNotice tone="info">
              {selectionPreview.allUnchanged
                ? "管理库中没有待改动的项目，请预览核对已保存的配置。"
                : selectionChecksUnchanged
                  ? selectionPreview.readOnlyCount > 0
                    ? "管理库中没有待改动的项目（只读项将跳过），请预览核对已保存的配置。"
                    : "管理库中没有待改动的项目，请预览核对已保存的配置。"
                  : selectionPreview.allReadOnly
                    ? "所选条目在当前目标上均为只读，无法写入更改。"
                    : "所选条目均为只读或冲突，无法执行写入。"}
            </InlineNotice>
          ) : null}

          <div className="fy-feature-list" style={{ marginTop: 0 }}>
            {visible.map((item) => {
              const displayName = itemDisplayName(item);
              const showSecondaryId = item.id !== displayName;
              const isDuplicateName = (nameCounts.get(displayName) ?? 0) > 1;
              const isLockedInFlight = activeTargetInFlightIds.has(item.id);
              const isLockedPending = activeTargetPendingIds.has(item.id);
              const isDuplicateConflict = resolvedItems.conflictedIds.has(
                item.id,
              );
              const isRowDisabled =
                isLockedInFlight || isLockedPending || isDuplicateConflict;
              const isChecked =
                !isRowDisabled && effectiveSelected.has(item.id);
              const checkboxLabel = isDuplicateName
                ? `选择 ${displayName} (${item.id})`
                : `选择 ${displayName}`;
              const metaLabel = describeSelectionRowMeta(
                item,
                kind,
                activeTarget,
              );
              const rowState = describeSelectionRowState(
                item,
                activeTarget,
                enabled,
                activeTargetInstallState,
                isLockedInFlight,
                isLockedPending,
                isDuplicateConflict,
              );

              return (
                <label
                  key={item.id}
                  className="fy-feature-target-option"
                  data-selected={isChecked ? "true" : undefined}
                  style={{
                    justifyContent: "space-between",
                    borderColor: isChecked
                      ? "var(--fy-selected-border)"
                      : "var(--fy-border)",
                    background: isChecked
                      ? "var(--fy-selected-bg)"
                      : "var(--fy-surface-soft)",
                  }}
                >
                  <span
                    style={{
                      display: "flex",
                      alignItems: "center",
                      gap: "10px",
                      minWidth: 0,
                      flex: "1 1 auto",
                    }}
                  >
                    <Checkbox
                      label={checkboxLabel}
                      checked={isChecked}
                      disabled={locked || isRowDisabled}
                      onCheckedChange={(checked) => {
                        if (isRowDisabled) return;
                        setTarget(activeTarget);
                        setSelected((current) => {
                          const next = new Map(current);
                          if (checked) {
                            next.set(
                              item.id,
                              createBulkAssignmentSelectionSignature(item),
                            );
                          } else {
                            next.delete(item.id);
                          }
                          return next;
                        });
                      }}
                    />
                    <span
                      style={{
                        display: "grid",
                        gap: "2px",
                        minWidth: 0,
                      }}
                    >
                      <strong
                        style={{
                          color: "var(--fy-text)",
                          fontSize: "var(--fy-font-control)",
                          overflowWrap: "anywhere",
                        }}
                      >
                        {displayName}
                      </strong>
                      {showSecondaryId ? (
                        <span
                          style={{
                            color: "var(--fy-text-secondary)",
                            fontSize: "var(--fy-font-caption)",
                            overflowWrap: "anywhere",
                          }}
                        >
                          {item.id}
                        </span>
                      ) : null}
                    </span>
                  </span>
                  <span
                    style={{
                      display: "flex",
                      flexWrap: "wrap",
                      alignItems: "center",
                      gap: "6px",
                      flexShrink: 0,
                    }}
                  >
                    <span
                      style={{
                        color: "var(--fy-text-secondary)",
                        fontSize: "var(--fy-font-caption)",
                      }}
                    >
                      {metaLabel}
                    </span>
                    <Badge tone={rowState.tone}>{rowState.label}</Badge>
                  </span>
                </label>
              );
            })}
            {!visible.length && <p>没有筛选结果，已选项目仍保留。</p>}
          </div>
        </div>
      )}
    </Dialog>
  );
}
