import {
  useCallback,
  useRef,
  useState,
  type ReactNode,
  type RefObject,
} from "react";

import { useQueryClient } from "@tanstack/react-query";

import { getAgentBrand } from "../../shared/assets/agents";
import { codexInstallerErrorCopy } from "../../shared/codex-desktop/installerErrorCopy";
import { CodexInstallConfirmation } from "../../shared/codex-desktop/CodexInstallConfirmation";
import { useCodexDesktopInstaller } from "../../shared/codex-desktop/useCodexDesktopInstaller";
import {
  installationTargetsForAction,
  type AgentInstallationTarget,
  type AgentInstallReadiness,
} from "../../shared/features/agent-install-readiness";
import {
  featureKeys,
  useAgentInstallationInventory,
} from "../../shared/features/queries";
import { useFeatures } from "../../shared/features/provider";
import { formatTransferPercent } from "../../shared/features/transfer-projection";
import {
  isOfficialOnlyAgent,
  type AgentCatalogEntry,
  type AgentCatalogId,
} from "../../shared/features/types";
import { BrandIconFrame } from "../../shared/ui/catalog";
import { Button } from "../../shared/ui/Button";
import { Dialog } from "../../shared/ui/Dialog";
import type { DialogOriginRef } from "../../shared/ui/dialogOrigin";
import { useDialogState } from "../../shared/ui/useDialogState";
import { InlineNotice } from "../../shared/ui/primitives";
import { LifecycleTargetPicker } from "../../shared/ui/LifecycleTargetPicker";

import {
  AgentLifecycleActionSlot,
  type AgentLifecycleActionSlotView,
} from "./AgentLifecycleActionSlot";
import {
  applyCommittedAgentDirectoryOrder,
  groupAgentDirectoryEntries,
  hasPendingAgentDirectoryReorder,
} from "./agentDirectoryOrder";
import {
  DEFAULT_AGENT_DIRECTORY_SCAN_IDS,
  isAgentExistenceProven,
  observeAgentDirectoryRow,
  type AgentDirectoryRowObservation,
} from "./agentDirectoryScanProjection";
import {
  projectCodexDirectoryAction,
  type CodexDirectoryActionProjection,
} from "./codexDirectoryActionProjection";
import type { AgentDirectoryScanController } from "./useAgentDirectoryScan";
import {
  deriveAgentLifecyclePrimaryAction,
  jobStageCopy,
  useAgentLifecycleAction,
  type AgentLifecycleActionView,
  type AgentLifecyclePrimaryAction,
} from "./useAgentLifecycleAction";
import { AgentAuthStatusPanel } from "./AgentAuthStatusPanel";
import { AgentInstallConfirmation } from "./AgentInstallConfirmation";
import { getAgentIntro } from "./intros";

function isInstalledReadiness(
  data: AgentInstallReadiness | undefined,
): boolean {
  return isAgentExistenceProven(data?.installState);
}

function confirmedDirectoryUpdateVersion(
  readiness: AgentInstallReadiness | undefined,
): string | null {
  if (!readiness || !isAgentExistenceProven(readiness.installState)) {
    return null;
  }
  if (readiness.updateState !== "update_available") {
    return null;
  }
  const remote = readiness.remoteVersion?.trim() ?? "";
  if (!remote) return null;
  const local = readiness.localVersion?.trim() ?? "";
  if (local && local === remote) return null;
  return remote;
}

function scanButtonLabel(
  status: AgentDirectoryScanController["state"]["status"],
): string {
  if (status === "scanning") return "扫描中…";
  if (status === "complete") return "重新扫描";
  return "开始扫描";
}

function rowStatusBadge(observation: AgentDirectoryRowObservation): {
  label: string;
  status: "installed" | "not-installed" | "warning" | "unknown" | "error";
} | null {
  if (observation.refreshing) {
    return { label: "正在刷新", status: "warning" };
  }
  if (observation.kind === "pending") return null;
  if (observation.readFailed && !isInstalledReadiness(observation.readiness)) {
    return { label: "读取失败", status: "error" };
  }
  if (observation.kind === "error") {
    return { label: "读取失败", status: "error" };
  }
  if (observation.kind === "installed") {
    return observation.readiness?.installState === "installed_not_runnable"
      ? { label: "已检测", status: "warning" }
      : { label: "已安装", status: "installed" };
  }
  if (observation.kind === "not_installed") {
    return { label: "未安装", status: "not-installed" };
  }
  if (observation.kind === "unknown") {
    return { label: "状态未知", status: "unknown" };
  }
  if (observation.kind === "unavailable") {
    return { label: "当前不可用", status: "unknown" };
  }
  if (observation.kind === "unsupported") {
    return { label: "暂不支持", status: "unknown" };
  }
  return null;
}

function configurationObservationCopy(
  entryId: AgentCatalogId,
  observation: AgentDirectoryRowObservation,
): string | null {
  if (observation.kind === "unsupported") {
    return "默认扫描已跳过，暂不支持在 FyAgent 中配置模型。";
  }
  if (entryId === "omp" && observation.kind === "not_installed") {
    return "可提前配置，安装后生效。";
  }
  const readiness = observation.readiness;
  if (!readiness || readiness.configurationEligibility.state !== "eligible")
    return null;
  const evidence = readiness.configurationEligibility.evidence;
  if (evidence !== "cli_runnable" && evidence !== "cli_detected") return null;
  const observed =
    evidence === "cli_runnable"
      ? "已检测到可运行的 CLI"
      : "已检测到 CLI，但暂不可运行";
  if (readiness.inventoryState === "multiple") {
    return `${observed}，可进入配置。存在多个安装，更新仍需确认目标。`;
  }
  if (readiness.inventoryState === "unknown") {
    return `${observed}，可进入配置。`;
  }
  return evidence === "cli_detected" ? `${observed}，可进入配置。` : null;
}

function directoryBusyCopy(
  observation: AgentDirectoryRowObservation,
): string | null {
  if (observation.kind === "pending" && !observation.refreshing) {
    return "正在扫描";
  }
  if (observation.refreshing) return "正在刷新";
  return null;
}

function genericBusyCopy(lifecycle: AgentLifecycleActionView): string {
  return (
    lifecycle.progressLabel ??
    (lifecycle.stage ? jobStageCopy(lifecycle.stage) : "处理中…")
  );
}

function codexBusyCopy(projection: CodexDirectoryActionProjection): string {
  if (projection.state === "job_downloading") {
    const percentLabel =
      projection.percent !== null
        ? formatTransferPercent(projection.percent)
        : null;
    if (percentLabel && projection.speedLabel) {
      return `正在下载 ${percentLabel} · ${projection.speedLabel}`;
    }
    if (percentLabel) return `正在下载 ${percentLabel}`;
    if (projection.speedLabel) return `正在下载 ${projection.speedLabel}`;
    return "正在下载";
  }
  switch (projection.state) {
    case "job_checking":
      return "正在检查来源";
    case "job_preflight":
      return "正在检查安装环境";
    case "job_installing":
      return "正在安装";
    case "job_verifying_installation":
      return "正在确认安装结果";
    default:
      return "处理中…";
  }
}

function DirectoryCardShell({
  entry,
  observation,
  lifecycleBusy,
  lifecycleSlot,
  authSlot,
  error,
  success,
  onConfigure,
}: {
  entry: AgentCatalogEntry;
  observation: AgentDirectoryRowObservation;
  lifecycleBusy: boolean;
  lifecycleSlot: ReactNode;
  authSlot: ReactNode;
  error: string | null;
  success?: string | null;
  onConfigure: (agentId: AgentCatalogId) => void;
}) {
  const statusBadge = rowStatusBadge(observation);
  const configurable = observation.configurable && !lifecycleBusy;
  const officialOnly = isOfficialOnlyAgent(entry.id);
  const observationCopy = configurationObservationCopy(entry.id, observation);
  const description =
    entry.id === "omp"
      ? (getAgentIntro("omp")?.paragraphs[0] ?? entry.description)
      : entry.description;
  return (
    <article
      className="fy-agent-directory-card"
      data-agent-id={entry.id}
      data-row-kind={observation.kind}
      data-official-only={officialOnly ? "true" : undefined}
    >
      <BrandIconFrame asset={getAgentBrand(entry.id)} size="detail" />
      <div className="fy-agent-directory-card-copy">
        <div className="fy-agent-directory-card-heading">
          <h2>{entry.displayName}</h2>
          {statusBadge ? (
            <span
              className="fy-agent-directory-status"
              data-status={statusBadge.status}
            >
              {statusBadge.label}
            </span>
          ) : null}
          {officialOnly ? (
            <span className="fy-agent-official-only-badge">仅支持官方模型</span>
          ) : null}
        </div>
        <p className="fy-agent-directory-description">{description}</p>
        {observationCopy ? (
          <p className="fy-agent-directory-card-feedback" data-tone="info">
            {observationCopy}
          </p>
        ) : null}
        {authSlot}
        <DirectoryActionFeedback error={error} success={success ?? null} />
      </div>
      <div className="fy-agent-directory-card-actions">
        {lifecycleSlot}
        {configurable ? (
          <Button
            className="fy-control-button-primary"
            onClick={() => onConfigure(entry.id)}
          >
            进行配置
          </Button>
        ) : null}
      </div>
    </article>
  );
}

function DirectoryActionFeedback({
  error,
  success,
}: {
  error: string | null;
  success: string | null;
}) {
  const text = error ?? success;
  if (!text) return null;
  return (
    <p
      className="fy-agent-directory-card-feedback"
      data-tone={error ? "error" : "info"}
      role="status"
    >
      {text}
    </p>
  );
}

function preferredInstallTarget(
  targets: readonly AgentInstallationTarget[],
): AgentInstallationTarget | null {
  return (
    targets.find((target) => target.scope === "current_user") ??
    targets[0] ??
    null
  );
}

function GenericDirectoryCard({
  entry,
  observation,
  onConfigure,
  onReadinessChange,
}: {
  entry: AgentCatalogEntry;
  observation: AgentDirectoryRowObservation;
  onConfigure: (agentId: AgentCatalogId) => void;
  onReadinessChange: (data: AgentInstallReadiness) => void;
}) {
  const { ports } = useFeatures();
  const queryClient = useQueryClient();
  const pickerOriginRef = useRef<HTMLElement | null>(null);
  const [pickingTarget, setPickingTarget] = useDialogState<true>(null);
  const [selectedTarget, setSelectedTarget] =
    useState<AgentInstallationTarget | null>(null);
  const rawPrimaryAction = deriveAgentLifecyclePrimaryAction(
    entry.id,
    observation.readiness ?? null,
  );
  const updateVersion = confirmedDirectoryUpdateVersion(observation.readiness);
  const primaryAction: AgentLifecyclePrimaryAction | null =
    rawPrimaryAction === "update" && updateVersion === null
      ? null
      : rawPrimaryAction;
  const inventory = useAgentInstallationInventory(
    entry.id,
    primaryAction !== null,
  );
  const eligibleTargets =
    primaryAction && inventory.data
      ? installationTargetsForAction(inventory.data, primaryAction).filter(
          (target) => target.eligibleActions.includes(primaryAction),
        )
      : [];
  const primaryTarget: AgentInstallationTarget | null =
    eligibleTargets.length === 1 ? eligibleTargets[0] : null;
  const lifecycle = useAgentLifecycleAction({
    agentId: entry.id,
    port: ports.agentInstallReadiness,
    readiness: observation.readiness ?? null,
    target: primaryTarget,
    onReadinessChange,
    onInventoryChange: (data) => {
      queryClient.setQueryData(
        featureKeys.agentInstallationInventory(entry.id),
        data,
      );
    },
  });
  const effectivePrimaryAction: AgentLifecyclePrimaryAction | null =
    lifecycle.primaryAction === "update" && updateVersion === null
      ? null
      : lifecycle.primaryAction;
  const scanningCopy = directoryBusyCopy(observation);
  const targetStatus =
    primaryAction === null
      ? "not_needed"
      : inventory.isPending
        ? "loading"
        : inventory.isError
          ? "unavailable"
          : eligibleTargets.length === 1
            ? "single"
            : "selection_required";
  const openTargetPicker = () => {
    const preferred = preferredInstallTarget(eligibleTargets);
    setSelectedTarget(preferred);
    setPickingTarget(true);
  };
  return (
    <>
      <DirectoryCardShell
        entry={entry}
        observation={observation}
        lifecycleBusy={lifecycle.busy}
        error={lifecycle.error}
        success={lifecycle.success}
        authSlot={
          <AgentAuthStatusPanel
            agentId={entry.id}
            mode="compact"
            enabled={observation.configurable}
          />
        }
        onConfigure={onConfigure}
        lifecycleSlot={
          <GenericLifecycleSlot
            observation={observation}
            scanningCopy={scanningCopy}
            lifecycle={lifecycle}
            effectivePrimaryAction={effectivePrimaryAction}
            updateVersion={updateVersion}
            targetStatus={targetStatus}
            originRef={pickerOriginRef}
            onConfigure={openTargetPicker}
          />
        }
      />
      <Dialog
        open={pickingTarget !== null}
        size="comfortable"
        originRef={pickerOriginRef}
        title={`选择 ${entry.displayName} 的安装位置`}
        description="选择安装位置后检查环境并确认本次变化。"
        onOpenChange={(open) => {
          if (!open) setPickingTarget(null);
        }}
        actions={
          pickingTarget ? (
            <>
              <Button onClick={() => setPickingTarget(null)}>取消</Button>
              <Button
                className="fy-control-button-primary"
                disabled={
                  selectedTarget === null ||
                  !effectivePrimaryAction ||
                  !selectedTarget.eligibleActions.includes(
                    effectivePrimaryAction,
                  )
                }
                onClick={() => {
                  if (!effectivePrimaryAction || !selectedTarget) return;
                  setPickingTarget(null);
                  void lifecycle.prepare(
                    effectivePrimaryAction,
                    selectedTarget,
                  );
                }}
              >
                检查并继续
              </Button>
            </>
          ) : undefined
        }
      >
        {pickingTarget ? (
          <LifecycleTargetPicker
            id={`agent-directory-target-${entry.id}`}
            action={effectivePrimaryAction ?? "install"}
            targets={eligibleTargets}
            value={selectedTarget?.targetId ?? null}
            onChange={setSelectedTarget}
            loading={inventory.isPending}
            error={
              inventory.isError ? "暂时无法读取安装位置。请刷新后重试。" : null
            }
            disabled={lifecycle.busy}
            onRefresh={() => void inventory.refetch()}
          />
        ) : null}
      </Dialog>
      <AgentInstallConfirmation
        name={entry.displayName}
        lifecycle={lifecycle}
      />
    </>
  );
}

function genericLifecycleSlotView(
  observation: AgentDirectoryRowObservation,
  scanningCopy: string | null,
  lifecycle: AgentLifecycleActionView,
  effectivePrimaryAction: AgentLifecyclePrimaryAction | null,
  targetStatus:
    | "not_needed"
    | "loading"
    | "unavailable"
    | "single"
    | "selection_required",
  originRef: DialogOriginRef,
  onConfigure: () => void,
): AgentLifecycleActionSlotView {
  if (lifecycle.busy) {
    return {
      kind: "status",
      label: genericBusyCopy(lifecycle),
      onCancel: lifecycle.canCancel ? () => void lifecycle.cancel() : undefined,
    };
  }
  if (lifecycle.canRetry) {
    return { kind: "retry", onClick: () => void lifecycle.retry() };
  }
  if (scanningCopy && !effectivePrimaryAction) {
    return { kind: "status", label: scanningCopy };
  }
  if (effectivePrimaryAction) {
    if (targetStatus === "loading") {
      return { kind: "status", label: "正在读取安装目标" };
    }
    if (targetStatus !== "single") {
      return { kind: "select_target", onClick: onConfigure, originRef };
    }
    return {
      kind: "primary",
      action: effectivePrimaryAction,
      onClick: () => void lifecycle.runPrimary(),
    };
  }
  if (scanningCopy) {
    return { kind: "status", label: scanningCopy };
  }
  if (observation.kind === "pending") {
    return { kind: "status", label: "正在扫描" };
  }
  return { kind: "empty" };
}

function GenericLifecycleSlot({
  observation,
  scanningCopy,
  lifecycle,
  effectivePrimaryAction,
  updateVersion,
  targetStatus,
  originRef,
  onConfigure,
}: {
  observation: AgentDirectoryRowObservation;
  scanningCopy: string | null;
  lifecycle: AgentLifecycleActionView;
  effectivePrimaryAction: AgentLifecyclePrimaryAction | null;
  updateVersion: string | null;
  targetStatus:
    | "not_needed"
    | "loading"
    | "unavailable"
    | "single"
    | "selection_required";
  originRef: DialogOriginRef;
  onConfigure: () => void;
}) {
  const view = genericLifecycleSlotView(
    observation,
    scanningCopy,
    lifecycle,
    effectivePrimaryAction,
    targetStatus,
    originRef,
    onConfigure,
  );
  if (view.kind === "primary" && view.action === "update" && updateVersion) {
    return (
      <div className="fy-agent-directory-lifecycle-host">
        <Button
          className={
            !observation.configurable ? "fy-control-button-primary" : undefined
          }
          onClick={view.onClick}
        >
          更新到 {updateVersion}
        </Button>
      </div>
    );
  }
  return (
    <AgentLifecycleActionSlot
      emphasizePrimary={!observation.configurable}
      view={view}
    />
  );
}

function CodexDirectoryCard({
  entry,
  observation,
  projection,
  onConfigure,
  onRun,
  onCancel,
}: {
  entry: AgentCatalogEntry;
  observation: AgentDirectoryRowObservation;
  projection: CodexDirectoryActionProjection;
  onConfigure: (agentId: AgentCatalogId) => void;
  onRun: () => Promise<void>;
  onCancel: () => Promise<void>;
}) {
  const scanningCopy = directoryBusyCopy(observation);
  const updateVersion = confirmedDirectoryUpdateVersion(observation.readiness);
  const error = projection.error
    ? codexInstallerErrorCopy(projection.error)
    : null;
  return (
    <DirectoryCardShell
      entry={entry}
      observation={observation}
      lifecycleBusy={projection.busy}
      error={error}
      authSlot={
        <AgentAuthStatusPanel
          agentId={entry.id}
          mode="compact"
          enabled={observation.configurable}
        />
      }
      onConfigure={onConfigure}
      lifecycleSlot={
        <CodexLifecycleSlot
          scanningCopy={scanningCopy}
          observation={observation}
          projection={projection}
          updateVersion={updateVersion}
          onRun={onRun}
          onCancel={onCancel}
        />
      }
    />
  );
}

function codexLifecycleSlotView(
  scanningCopy: string | null,
  observation: AgentDirectoryRowObservation,
  projection: CodexDirectoryActionProjection,
  onRun: () => Promise<void>,
  onCancel: () => Promise<void>,
): AgentLifecycleActionSlotView {
  if (projection.busy) {
    return {
      kind: "status",
      label: codexBusyCopy(projection),
      onCancel: projection.canCancel ? () => void onCancel() : undefined,
    };
  }
  if (projection.canRetry) {
    return { kind: "retry", onClick: () => void onRun() };
  }
  if (observation.kind === "pending" && !observation.refreshing) {
    return { kind: "status", label: "正在扫描" };
  }
  if (projection.canRun && projection.primaryAction) {
    return {
      kind: "primary",
      action: projection.primaryAction,
      onClick: () => void onRun(),
    };
  }
  if (scanningCopy) {
    return { kind: "status", label: scanningCopy };
  }
  return { kind: "empty" };
}

function CodexLifecycleSlot({
  scanningCopy,
  observation,
  projection,
  updateVersion,
  onRun,
  onCancel,
}: {
  scanningCopy: string | null;
  observation: AgentDirectoryRowObservation;
  projection: CodexDirectoryActionProjection;
  updateVersion: string | null;
  onRun: () => Promise<void>;
  onCancel: () => Promise<void>;
}) {
  const view = codexLifecycleSlotView(
    scanningCopy,
    observation,
    projection,
    onRun,
    onCancel,
  );
  if (view.kind === "primary" && view.action === "update" && updateVersion) {
    return (
      <div className="fy-agent-directory-lifecycle-host">
        <Button
          className={
            !observation.configurable ? "fy-control-button-primary" : undefined
          }
          onClick={view.onClick}
        >
          更新到 {updateVersion}
        </Button>
      </div>
    );
  }
  return (
    <AgentLifecycleActionSlot
      emphasizePrimary={!observation.configurable}
      view={view}
    />
  );
}

export function AgentDirectory({
  headingRef,
  entries,
  scanController,
  onConfigure,
  selectedAgentId,
  onBack,
}: {
  headingRef?: RefObject<HTMLHeadingElement>;
  entries: readonly AgentCatalogEntry[];
  scanController: AgentDirectoryScanController;
  onConfigure: (agentId: AgentCatalogId) => void;
  selectedAgentId?: AgentCatalogId;
  onBack?: () => void;
}) {
  const { ports } = useFeatures();
  const installer = useCodexDesktopInstaller();
  const { state, start, applyReadiness } = scanController;
  const scanning = state.status === "scanning";
  const complete = state.status === "complete";
  const selectedEntries = selectedAgentId
    ? applyCommittedAgentDirectoryOrder(
        entries,
        state.committedLayout?.orderIds ?? state.committedOrderIds,
      ).filter((entry) => entry.id === selectedAgentId)
    : [];
  const groupedSections = selectedAgentId
    ? []
    : groupAgentDirectoryEntries(
        entries,
        state.committedLayout,
        state.committedOrderIds,
      );
  const pendingReorder =
    !selectedAgentId &&
    hasPendingAgentDirectoryReorder(state, state.committedLayout);
  const hasSuccessfulResults = Object.keys(state.results).length > 0;
  const currentReadiness = state.currentSuccessIds
    .map((id) => state.results[id])
    .filter((item): item is AgentInstallReadiness => Boolean(item));
  const discoveredCount = currentReadiness.filter((item) =>
    isInstalledReadiness(item),
  ).length;
  const allFailed = complete && state.currentSuccessIds.length === 0;
  const hasTechnicalError = state.currentFailureIds.length > 0;
  const codexProjection = projectCodexDirectoryAction(installer);

  const runCodexAndReread = useCallback(async () => {
    await installer.runPrimaryAction();
    try {
      applyReadiness("codex", await ports.agentInstallReadiness.get("codex"));
    } catch {
      /* Keep the last scan observation until an authoritative reread succeeds. */
    }
  }, [applyReadiness, installer, ports.agentInstallReadiness]);

  const renderCard = (entry: AgentCatalogEntry) => {
    const observation = observeAgentDirectoryRow(entry.id, state);
    if (entry.id === "codex") {
      return (
        <CodexDirectoryCard
          key={entry.id}
          entry={entry}
          observation={observation}
          projection={codexProjection}
          onConfigure={onConfigure}
          onRun={runCodexAndReread}
          onCancel={installer.cancel}
        />
      );
    }
    return (
      <GenericDirectoryCard
        key={entry.id}
        entry={entry}
        observation={observation}
        onConfigure={onConfigure}
        onReadinessChange={(data) => applyReadiness(entry.id, data)}
      />
    );
  };

  return (
    <section className="fy-agent-directory" aria-label="AI 软件目录">
      <header className="fy-agent-directory-header">
        <div className="fy-agent-directory-title-row">
          <div className="fy-agent-directory-title-group">
            <h1 ref={headingRef} tabIndex={-1}>
              {selectedAgentId
                ? `设置 ${selectedEntries[0]?.displayName ?? "AI 软件"}`
                : "我的 AI 软件"}
            </h1>
          </div>
          {onBack ? <Button onClick={onBack}>返回</Button> : null}
          <Button
            className="fy-control-button-primary fy-agent-scan-button"
            disabled={scanning}
            onClick={start}
          >
            {scanButtonLabel(state.status)}
          </Button>
        </div>
      </header>

      {scanning ? (
        <div
          className="fy-agent-directory-progress"
          role="status"
          aria-live="polite"
        >
          <div className="fy-agent-directory-progress-labels">
            <span>正在扫描本机 AI 软件</span>
            <span>已发现 {discoveredCount} 个</span>
          </div>
          <progress
            max={DEFAULT_AGENT_DIRECTORY_SCAN_IDS.length}
            value={state.settledIds.length}
            aria-label="扫描进度"
          />
        </div>
      ) : null}

      {allFailed ? (
        <InlineNotice tone="error">
          本次扫描未能读取任何软件状态。
          {hasSuccessfulResults ? "已保留上次成功结果，请重试。" : "请重试。"}
        </InlineNotice>
      ) : hasTechnicalError && complete ? (
        <InlineNotice tone="warning">
          {state.currentFailureIds.length} 个软件状态读取失败，成功结果已更新。
        </InlineNotice>
      ) : null}

      {pendingReorder && !allFailed ? (
        <InlineNotice tone="info">
          扫描状态已原位更新，未调整卡片位置；点击「重新扫描」后将按最新状态重新分组。
        </InlineNotice>
      ) : null}

      {selectedAgentId ? (
        <div className="fy-agent-directory-list">
          {selectedEntries.map(renderCard)}
        </div>
      ) : (
        <div className="fy-agent-directory-groups">
          {groupedSections.map((group) => {
            const headingId = `fy-agent-directory-group-${group.id}`;
            return (
              <section
                key={group.id}
                className="fy-agent-directory-group"
                data-group={group.id}
                aria-labelledby={headingId}
              >
                <div className="fy-agent-directory-group-header">
                  <h2 id={headingId} className="fy-agent-directory-group-title">
                    {group.label}
                  </h2>
                  <span
                    className="fy-agent-directory-group-count"
                    aria-label={`${group.label} ${group.entries.length} 个`}
                  >
                    {group.entries.length}
                  </span>
                </div>
                {group.entries.length > 0 ? (
                  <div className="fy-agent-directory-list">
                    {group.entries.map(renderCard)}
                  </div>
                ) : (
                  <p className="fy-agent-directory-group-empty">
                    当前分组暂无软件
                  </p>
                )}
              </section>
            );
          })}
        </div>
      )}
      <CodexInstallConfirmation installer={installer} />
    </section>
  );
}
