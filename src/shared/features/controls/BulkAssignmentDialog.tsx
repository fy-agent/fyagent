import { useMemo, useRef, useState } from "react";
import { SKILL_TARGETS, type SkillTargetId } from "../directory";
import {
  analyzeBulkAssignmentPlan,
  bulkAssignmentResultKey,
  createBulkAssignmentResultTracker,
  dedupeBulkAssignmentItems,
  partitionBulkAssignmentTargets,
  recordBulkAssignmentResult,
  selectRetryableBulkAssignmentIds,
  summarizeBulkAssignmentExecution,
  type BulkAssignmentItem,
  type BulkAssignmentPlan,
  type BulkAssignmentResult,
  type BulkAssignmentResultTracker,
} from "../bulk-assignment";
import { Button } from "../../ui/Button";
import { Dialog } from "../../ui/Dialog";
import type { DialogOriginRef } from "../../ui/dialogOrigin";
import { Badge, Checkbox, InlineNotice } from "../../ui/primitives";
import { FeatureSearch } from "../../ui/FeatureSearch";

export interface BulkAssignmentDialogProps {
  items: BulkAssignmentItem[];
  kind: "Skills" | "MCP";
  originRef: DialogOriginRef;
  busy: boolean;
  onClose(): void;
  onExecute(
    plan: BulkAssignmentPlan,
    onResult: (result: BulkAssignmentResult) => void,
  ): Promise<void>;
  /** Optional install-state map; installed targets sort first and uninstalled targets collapse by default. */
  targetInstallStates?: Readonly<Partial<Record<SkillTargetId, boolean>>>;
  /** Optional read-only verification handler for `pending_verification` items (must never write). */
  onVerifyPending?: (
    plan: BulkAssignmentPlan,
    pendingIds: readonly string[],
  ) => Promise<readonly BulkAssignmentResult[] | void>;
  /** Optional read-only refresh callback (must never trigger writes). */
  onRefresh?: () => Promise<void> | void;
}

function itemDisplayName(item: BulkAssignmentItem): string {
  const trimmed = item.name.trim();
  return trimmed.length > 0 ? trimmed : item.id;
}

function formatResultStatusLabel(
  result: BulkAssignmentResult,
  preconfigureOnly?: boolean,
): string {
  switch (result.status) {
    case "confirmed":
      return result.preconfiguredOnly || preconfigureOnly
        ? "已保存预配置（未安装）：仅写入管理库，待软件安装后生效"
        : "完成：分配状态已读回";
    case "unchanged":
      return "无需更改：已是目标状态";
    case "pending_verification":
      return result.verificationReason === "submitted_readback_failed"
        ? "已提交，待核对：已收到提交记录但回读失败，请先刷新核对，勿盲目重试"
        : "结果待核对：未收到最终回执，请先刷新核对，严禁自动重试";
    case "conflict":
      return "冲突：配置已漂移或目标受限，未覆盖写入，请刷新后重新预览";
    case "drift":
      return "未执行：来源或分配状态已变化，请重新预览";
    case "read_only":
      return "未执行：链接资源或目标只读";
    case "failed":
      return "失败：可能存在部分写入，请刷新后重新预览";
  }
}

function formatPreviewStatusLabel(
  item: BulkAssignmentItem,
  plan: BulkAssignmentPlan,
): string {
  if (item.readOnlyTargets?.includes(plan.target)) {
    return "只读：执行时将拒绝";
  }
  if (item.apps[plan.target] === plan.enabled) {
    return "无需更改：已是目标状态";
  }
  if (plan.preconfigureOnly) {
    return "待保存预配置（未安装）：仅写入管理库";
  }
  return "等待确认";
}

function describeSelectionRowState(
  item: BulkAssignmentItem,
  target: SkillTargetId,
  enabled: boolean,
): { label: string; tone: "neutral" | "accent" | "warning" } {
  if (item.readOnlyTargets?.includes(target)) {
    return { label: "当前：只读（不可写）", tone: "warning" };
  }
  const current = item.apps[target];
  if (current === enabled) {
    return {
      label: enabled ? "当前：已启用（无需更改）" : "当前：未启用（无需更改）",
      tone: "neutral",
    };
  }
  if (current === undefined) {
    return { label: "当前：未配置", tone: "neutral" };
  }
  return {
    label: current ? "当前：已启用" : "当前：未启用",
    tone: "accent",
  };
}

function describeSelectionRowMeta(
  item: BulkAssignmentItem,
  kind: "Skills" | "MCP",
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
  targetInstallStates,
  onVerifyPending,
  onRefresh,
}: BulkAssignmentDialogProps) {
  const dedupedItems = useMemo(() => dedupeBulkAssignmentItems(items), [items]);
  const targetPartition = useMemo(
    () => partitionBulkAssignmentTargets(SKILL_TARGETS, targetInstallStates),
    [targetInstallStates],
  );
  const initialTarget =
    targetPartition.installed[0]?.id ??
    targetPartition.primary[0]?.id ??
    SKILL_TARGETS[0].id;

  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [search, setSearch] = useState("");
  const [target, setTarget] = useState<SkillTargetId>(initialTarget);
  const [enabled, setEnabled] = useState(true);
  const [showUninstalledTargets, setShowUninstalledTargets] = useState(false);
  const [allowPreconfigure, setAllowPreconfigure] = useState(false);
  const [plan, setPlan] = useState<BulkAssignmentPlan | null>(null);
  const [resultTracker, setResultTracker] =
    useState<BulkAssignmentResultTracker | null>(null);
  const [hasExecuted, setHasExecuted] = useState(false);
  const [running, setRunning] = useState(false);
  const [verifying, setVerifying] = useState(false);
  const [executionError, setExecutionError] = useState(false);
  const [verifyFeedback, setVerifyFeedback] = useState<string | null>(null);
  const pending = useRef(false);

  const locked = busy || running || verifying;
  const hasUninstalledTargets = targetPartition.uninstalled.length > 0;
  const hasPrimaryTargets = targetPartition.primary.length > 0;
  const activeTarget: SkillTargetId =
    !hasPrimaryTargets ||
    showUninstalledTargets ||
    targetInstallStates?.[target] !== false
      ? target
      : (targetPartition.primary[0]?.id ?? target);
  const isTargetUninstalled = targetInstallStates?.[activeTarget] === false;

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

  const chosen = useMemo(
    () => dedupedItems.filter((item) => selected.has(item.id)),
    [dedupedItems, selected],
  );

  const selectionPreview = useMemo(
    () => analyzeBulkAssignmentPlan(chosen, activeTarget, enabled),
    [chosen, activeTarget, enabled],
  );

  const planPreview = useMemo(
    () =>
      plan
        ? analyzeBulkAssignmentPlan(plan.items, plan.target, plan.enabled)
        : null,
    [plan],
  );

  const executionSummary = useMemo(
    () =>
      plan && resultTracker && hasExecuted
        ? summarizeBulkAssignmentExecution(plan, resultTracker, executionError)
        : null,
    [plan, resultTracker, hasExecuted, executionError],
  );

  const resetPreviewState = () => {
    setPlan(null);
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
    );
    setSelected(new Set(retryIds));
    resetPreviewState();
  };

  const handleConfirmExecute = async () => {
    if (
      !plan ||
      !planPreview ||
      pending.current ||
      locked ||
      !plan.items.length ||
      !planPreview.hasExecutableChanges ||
      (plan.preconfigureOnly && !allowPreconfigure)
    ) {
      return;
    }
    pending.current = true;
    setRunning(true);
    setVerifyFeedback(null);
    setExecutionError(false);
    let currentTracker = createBulkAssignmentResultTracker(plan);
    setResultTracker(currentTracker);
    try {
      await onExecute(plan, (result) => {
        currentTracker = recordBulkAssignmentResult(currentTracker, result);
        setResultTracker(currentTracker);
      });
      const summary = summarizeBulkAssignmentExecution(
        plan,
        currentTracker,
        false,
      );
      setHasExecuted(true);
      if (summary.hasError) {
        setExecutionError(true);
      }
    } catch {
      setHasExecuted(true);
      setExecutionError(true);
    } finally {
      pending.current = false;
      setRunning(false);
    }
  };

  const handleVerifyPending = async () => {
    if (!plan || !resultTracker || pending.current || locked) return;
    const pendingIds = dedupeBulkAssignmentItems(plan.items)
      .filter((item) => {
        const entry =
          resultTracker.byKey[bulkAssignmentResultKey(item.id, plan.target)];
        return entry?.status === "pending_verification";
      })
      .map((item) => item.id);
    if (pendingIds.length === 0) return;

    if (!onVerifyPending && !onRefresh) {
      setVerifyFeedback(
        "当前视图暂未接入只读对账接口，请关闭后刷新列表核对最新状态，严禁自动重试写入。",
      );
      return;
    }

    pending.current = true;
    setVerifying(true);
    setVerifyFeedback(null);
    try {
      if (onVerifyPending) {
        const verified = await onVerifyPending(plan, pendingIds);
        if (verified && verified.length > 0) {
          let nextTracker = resultTracker;
          for (const entry of verified) {
            nextTracker = recordBulkAssignmentResult(nextTracker, entry);
          }
          setResultTracker(nextTracker);
          const nextSummary = summarizeBulkAssignmentExecution(
            plan,
            nextTracker,
            false,
          );
          setExecutionError(nextSummary.hasError);
        } else {
          setVerifyFeedback(
            "只读核对已完成但暂未返回确权结果，请稍后再次刷新核对，勿重复提交。",
          );
        }
      } else if (onRefresh) {
        await onRefresh();
        setVerifyFeedback(
          "已执行只读刷新，请核对最新列表状态后再决定是否重新预览，严禁盲目重试。",
        );
      }
    } catch {
      setVerifyFeedback(
        "只读核对失败，尚未确认提交状态；请稍后再次刷新核对，严禁自动重试写入。",
      );
    } finally {
      pending.current = false;
      setVerifying(false);
    }
  };

  const handleReadOnlyRefresh = async () => {
    if (!onRefresh || pending.current || locked) return;
    pending.current = true;
    setVerifying(true);
    setVerifyFeedback(null);
    try {
      await onRefresh();
      setVerifyFeedback("已执行只读刷新，请返回重新选择并生成新预览。");
    } catch {
      setVerifyFeedback("只读刷新失败，请稍后重试。");
    } finally {
      pending.current = false;
      setVerifying(false);
    }
  };

  const planTargetLabel = plan
    ? (SKILL_TARGETS.find((entry) => entry.id === plan.target)?.label ??
      plan.target)
    : null;

  const confirmDisabled =
    locked ||
    !plan ||
    !plan.items.length ||
    !planPreview?.hasExecutableChanges ||
    (Boolean(plan.preconfigureOnly) && !allowPreconfigure);

  const hasPendingVerification =
    (executionSummary?.pendingVerificationCount ?? 0) > 0;
  const hasFailedItems = (executionSummary?.failedCount ?? 0) > 0;
  const hasConflictItems = (executionSummary?.conflictCount ?? 0) > 0;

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
                  resetPreviewState();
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
                  确认执行 · {plan.items.length}
                </Button>
              )}
            </>
          ) : (
            <Button
              className="fy-control-button-primary"
              disabled={locked || !chosen.length}
              onClick={() => {
                setPlan({
                  target: activeTarget,
                  enabled,
                  items: chosen.map((item) => ({
                    ...item,
                    apps: { ...item.apps },
                    ...(item.readOnlyTargets
                      ? { readOnlyTargets: [...item.readOnlyTargets] }
                      : {}),
                  })),
                  ...(isTargetUninstalled ? { preconfigureOnly: true } : {}),
                });
                setResultTracker(null);
                setHasExecuted(false);
                setExecutionError(false);
                setVerifyFeedback(null);
              }}
            >
              预览所选 · {chosen.length}
            </Button>
          )}
        </>
      }
    >
      {plan && planPreview ? (
        <div style={{ display: "grid", gap: "var(--fy-space-md)" }}>
          <div style={{ display: "grid", gap: "var(--fy-space-xs)" }}>
            <p style={{ margin: 0 }}>
              目标：{planTargetLabel} · {plan.enabled ? "启用" : "停用"} ·{" "}
              {plan.items.length} 项
            </p>
            <p
              style={{
                margin: 0,
                color: "var(--fy-text-secondary)",
                fontSize: "var(--fy-font-caption)",
              }}
            >
              {hasExecuted && executionSummary ? (
                <>
                  已确认净变更 {executionSummary.confirmedNetChangedCount} 项 ·
                  无需更改 {executionSummary.unchangedCount} 项
                  {executionSummary.pendingVerificationCount > 0
                    ? ` · 待核对 ${executionSummary.pendingVerificationCount} 项`
                    : ""}
                  {executionSummary.conflictCount > 0
                    ? ` · 冲突/只读 ${executionSummary.conflictCount} 项`
                    : ""}
                  {executionSummary.failedCount > 0
                    ? ` · 失败 ${executionSummary.failedCount} 项`
                    : ""}
                  {executionSummary.unreportedCount > 0
                    ? ` · 未回执 ${executionSummary.unreportedCount} 项`
                    : ""}
                  {executionSummary.duplicateCallbackCount > 0
                    ? ` · 已合并重复回调 ${executionSummary.duplicateCallbackCount} 次`
                    : ""}
                </>
              ) : (
                <>
                  本次将变更 {planPreview.netChangeCount} 项 · 无需更改{" "}
                  {planPreview.unchangedCount} 项
                  {planPreview.readOnlyCount > 0
                    ? ` · 只读跳过 ${planPreview.readOnlyCount} 项`
                    : ""}
                </>
              )}
            </p>
          </div>

          {plan.preconfigureOnly ? (
            <div style={{ display: "grid", gap: "var(--fy-space-sm)" }}>
              <div className="fy-feature-card-meta">
                <Badge tone="neutral">已保存预配置（未安装）</Badge>
                <span className="fy-feature-card-note">
                  该软件尚未安装，提交仅写入管理库预配置，不会创建外部软件目录，也不会立即生效。
                </span>
              </div>
              {!hasExecuted ? (
                <label
                  className="fy-feature-check"
                  style={{ cursor: locked ? "not-allowed" : "pointer" }}
                >
                  <Checkbox
                    label="仅保存预配置"
                    checked={allowPreconfigure}
                    disabled={locked}
                    onCheckedChange={setAllowPreconfigure}
                  />
                  <span>仅保存预配置（确认不创建外部目录，待安装后生效）</span>
                </label>
              ) : null}
            </div>
          ) : null}

          {!hasExecuted && !planPreview.hasExecutableChanges ? (
            <InlineNotice tone="info">
              {planPreview.allUnchanged
                ? "所选条目已是目标状态，无需更改"
                : planPreview.allReadOnly
                  ? "所选条目在当前目标上均为只读，无法写入更改。"
                  : "本次无可执行变更（所选条目均为无需更改或只读），已禁用执行。"}
            </InlineNotice>
          ) : null}

          {executionError ? (
            <InlineNotice tone="error">
              读取或执行失败；不能确认完成。请刷新后重新预览。
            </InlineNotice>
          ) : null}

          {hasExecuted && executionSummary && hasPendingVerification ? (
            <InlineNotice tone="warning">
              {executionSummary.responseLostCount > 0
                ? `结果待核对（${executionSummary.pendingVerificationCount} 项未收到最终回执或提交未知）。请先点击「刷新核对」执行只读查询，严禁自动重试写入。`
                : `已提交，待核对（${executionSummary.pendingVerificationCount} 项已收到提交记录但回读校验失败）。请先点击「刷新核对」执行只读查询，勿盲目重试写入。`}
            </InlineNotice>
          ) : null}

          {hasExecuted &&
          executionSummary &&
          !executionError &&
          !hasPendingVerification &&
          hasConflictItems ? (
            <InlineNotice tone="warning">
              存在冲突或只读项（{executionSummary.conflictCount}{" "}
              项），未覆盖写入；请刷新核对后重新预览。
            </InlineNotice>
          ) : null}

          {hasExecuted &&
          executionSummary &&
          !executionError &&
          !hasPendingVerification &&
          !hasConflictItems &&
          hasFailedItems ? (
            <InlineNotice tone="error">
              {executionSummary.failedCount}{" "}
              项未完成提交；可选择未完成项重新预览后再试。
            </InlineNotice>
          ) : null}

          {hasExecuted && executionSummary?.allSettledComplete ? (
            <InlineNotice tone="info">
              {plan.preconfigureOnly
                ? "已保存预配置（未安装），未创建外部配置目录，待软件安装后生效。"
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
              const statusText = itemResult
                ? formatResultStatusLabel(itemResult, plan.preconfigureOnly)
                : hasExecuted
                  ? "结果待核对：未收到该项回执，请刷新后重新预览"
                  : formatPreviewStatusLabel(item, plan);

              return (
                <article key={item.id} className="fy-feature-card">
                  <div className="fy-feature-card-meta">
                    <strong>{displayName}</strong>
                    {showSecondaryId ? (
                      <span className="fy-feature-card-note">{item.id}</span>
                    ) : null}
                    {itemResult?.status === "confirmed" &&
                    (itemResult.preconfiguredOnly || plan.preconfigureOnly) ? (
                      <Badge tone="neutral">已保存预配置（未安装）</Badge>
                    ) : null}
                  </div>
                  <p>{statusText}</p>
                </article>
              );
            })}
          </div>
        </div>
      ) : (
        <div style={{ display: "grid", gap: "var(--fy-space-md)" }}>
          <div className="fy-feature-form-grid">
            <label className="fy-control-field">
              目标软件
              <select
                className="fy-control-select"
                disabled={locked}
                value={activeTarget}
                onChange={(event) => {
                  const nextTarget = event.target.value as SkillTargetId;
                  setTarget(nextTarget);
                  setAllowPreconfigure(false);
                }}
              >
                {hasPrimaryTargets
                  ? targetPartition.primary.map((entry) => (
                      <option key={entry.id} value={entry.id}>
                        {targetInstallStates?.[entry.id] === true
                          ? `${entry.label}（已安装）`
                          : entry.label}
                      </option>
                    ))
                  : null}
                {hasUninstalledTargets &&
                (showUninstalledTargets || !hasPrimaryTargets) ? (
                  <optgroup label="未安装（仅保存预配置）">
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
                onChange={(event) =>
                  setEnabled(event.target.value === "enable")
                }
              >
                <option value="enable">启用</option>
                <option value="disable">停用</option>
              </select>
            </label>
          </div>

          {hasUninstalledTargets && hasPrimaryTargets ? (
            <div style={{ display: "grid", gap: "var(--fy-space-xs)" }}>
              <Button
                disabled={locked}
                aria-expanded={showUninstalledTargets}
                onClick={() => {
                  const next = !showUninstalledTargets;
                  setShowUninstalledTargets(next);
                  if (!next && targetInstallStates?.[activeTarget] === false) {
                    setTarget(
                      targetPartition.primary[0]?.id ?? SKILL_TARGETS[0].id,
                    );
                    setAllowPreconfigure(false);
                  }
                }}
              >
                {showUninstalledTargets
                  ? `收起未安装软件（${targetPartition.uninstalled.length} 个）`
                  : `展开未安装软件（${targetPartition.uninstalled.length} 个 · 仅保存预配置，不立即生效）`}
              </Button>
            </div>
          ) : null}

          {isTargetUninstalled ? (
            <div style={{ display: "grid", gap: "var(--fy-space-xs)" }}>
              <div className="fy-feature-card-meta">
                <Badge tone="neutral">已保存预配置（未安装）</Badge>
                <span className="fy-feature-card-note">
                  该软件尚未安装，仅保存预配置，不创建外部目录，也不会立即生效。
                </span>
              </div>
              <label
                className="fy-feature-check"
                style={{ cursor: locked ? "not-allowed" : "pointer" }}
              >
                <Checkbox
                  label="仅保存预配置"
                  checked={allowPreconfigure}
                  disabled={locked}
                  onCheckedChange={setAllowPreconfigure}
                />
                <span>仅保存预配置（确认不创建外部目录，待安装后生效）</span>
              </label>
            </div>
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
              已选 {chosen.length} 项 · 本次将变更{" "}
              {selectionPreview.netChangeCount} 项 · 无需更改{" "}
              {selectionPreview.unchangedCount} 项
              {selectionPreview.readOnlyCount > 0
                ? ` · 只读跳过 ${selectionPreview.readOnlyCount} 项`
                : ""}{" "}
              · 筛选结果 {visible.length} 项
            </p>
            <div className="fy-feature-actions">
              <Button disabled={locked} onClick={() => setSelected(new Set())}>
                清空选择
              </Button>
              <Button
                disabled={locked || !visible.length}
                onClick={() =>
                  setSelected(
                    (current) =>
                      new Set([...current, ...visible.map((item) => item.id)]),
                  )
                }
              >
                选择筛选结果
              </Button>
            </div>
          </div>

          {chosen.length > 0 && !selectionPreview.hasExecutableChanges ? (
            <InlineNotice tone="info">
              {selectionPreview.allUnchanged
                ? "所选条目已是目标状态，无需更改"
                : selectionPreview.allReadOnly
                  ? "所选条目在当前目标上均为只读，无法写入更改。"
                  : "所选条目均无需更改或为只读，无法执行写入。"}
            </InlineNotice>
          ) : null}

          <div className="fy-feature-list" style={{ marginTop: 0 }}>
            {visible.map((item) => {
              const displayName = itemDisplayName(item);
              const showSecondaryId = item.id !== displayName;
              const isDuplicateName = (nameCounts.get(displayName) ?? 0) > 1;
              const isChecked = selected.has(item.id);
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
                      disabled={locked}
                      onCheckedChange={(checked) =>
                        setSelected((current) => {
                          const next = new Set(current);
                          if (checked) next.add(item.id);
                          else next.delete(item.id);
                          return next;
                        })
                      }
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
