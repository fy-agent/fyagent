import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { WINDOWS_ENV_HINT } from "../../domain/first-install-path";
import {
  AGENT_REASON_CODES,
  installationTargetsForAction,
  type AgentActionId,
  type AgentActionJobSnapshot,
  type AgentActionJobStage,
  type AgentInstallationInventory,
  type AgentInstallationTarget,
  type AgentInstallReadiness,
  type AgentInstallReadinessPort,
  type AgentReasonCode,
  type AgentSourceKind,
  type AgentSurface,
  type AgentInstallPreflight,
  type StartAgentActionRequest,
} from "../../shared/features/agent-install-readiness";
import {
  agentJobToSpeedSample,
  createDownloadSpeedState,
  projectAgentJobTransfer,
  updateDownloadSpeedFromSample,
} from "../../shared/features/transfer-projection";
import { canOfferDirectoryUpdate } from "../../shared/features/agent-lifecycle-capabilities";
import type { AgentCatalogId } from "../../shared/features/types";

export const AGENT_LIFECYCLE_JOB_POLL_MS = 800;
export const AGENT_LIFECYCLE_MAX_JOB_POLLS = 2250;
export const AGENT_LIFECYCLE_INCOMPLETE_COPY =
  "无法确认操作结果。请刷新安装状态后再试。";
export const AGENT_LIFECYCLE_SUCCEEDED_COPY = "操作已完成。";
export const AGENT_LIFECYCLE_VENDOR_HANDOFF_COPY =
  "官方安装窗口已打开。完成安装后请刷新安装状态。";
export const AGENT_LIFECYCLE_TIMEOUT_COPY =
  "安装仍在进行。可稍后刷新安装状态。";

export type AgentLifecyclePrimaryAction = "install" | "update";

export type AgentLifecycleActionView = {
  primaryAction: AgentLifecyclePrimaryAction | null;
  busy: boolean;
  stage: AgentActionJobStage | null;
  percent: number | null;
  progressLabel: string | null;
  error: string | null;
  reasonCode: AgentReasonCode | null;
  success: string | null;
  activeSurface: AgentSurface | null;
  canCancel: boolean;
  canRetry: boolean;
  preflight: AgentInstallPreflight | null;
  lastResult: AgentActionJobSnapshot | null;
  prepare: (
    action: AgentActionId,
    target?: AgentInstallationTarget | null,
    surface?: AgentSurface,
  ) => Promise<void>;
  confirm: () => Promise<void>;
  dismissPreflight: () => void;
  run: (
    action: AgentActionId,
    targetOverride?: AgentInstallationTarget | null,
    surface?: AgentSurface,
  ) => Promise<void>;
  runPrimary: () => Promise<void>;
  retry: () => Promise<void>;
  cancel: () => Promise<void>;
};

export function isTerminalAgentJobStage(stage: AgentActionJobStage): boolean {
  return (
    stage === "succeeded" ||
    stage === "failed" ||
    stage === "cancelled" ||
    stage === "incomplete"
  );
}

export function resolveLifecycleReadiness(
  readiness: AgentInstallReadiness,
  surface?: AgentSurface,
): {
  allowedActions: readonly AgentActionId[];
  releaseId: string | null;
  requiresTargetSelection: boolean;
  sourceKind: AgentSourceKind;
} {
  if (surface && readiness.surfaces && readiness.surfaces.length > 0) {
    const item = readiness.surfaces.find((entry) => entry.surface === surface);
    if (!item) {
      return {
        allowedActions: [],
        releaseId: null,
        requiresTargetSelection: false,
        sourceKind: "managed_desktop",
      };
    }
    return {
      allowedActions: item.allowedActions,
      releaseId: item.releaseId,
      requiresTargetSelection: item.requiresTargetSelection,
      sourceKind: item.sourceKind,
    };
  }
  return {
    allowedActions: readiness.allowedActions,
    releaseId: readiness.releaseId,
    requiresTargetSelection: readiness.requiresTargetSelection,
    sourceKind: readiness.sourceKind,
  };
}

function isCliBound(
  surface: AgentSurface | undefined,
  sourceKind: AgentSourceKind,
): boolean {
  return surface === "cli" || sourceKind === "cli_tooling";
}

export function bindLiveInventoryTarget(
  inventory: AgentInstallationInventory,
  action: AgentActionId,
  previous: AgentInstallationTarget | null,
): AgentInstallationTarget | null {
  const eligible = installationTargetsForAction(inventory, action).filter(
    (target) => target.eligibleActions.includes(action),
  );
  if (!previous && eligible.length === 1) return eligible[0];
  if (!previous) return null;
  return (
    eligible.find(
      (target) =>
        target.kind === previous.kind &&
        target.scope === previous.scope &&
        target.label === previous.label &&
        target.expectedTargetRevision === previous.expectedTargetRevision,
    ) ?? null
  );
}

export function deriveAgentLifecyclePrimaryAction(
  agentId: AgentCatalogId,
  readiness: AgentInstallReadiness | null,
): AgentLifecyclePrimaryAction | null {
  if (!readiness) return null;
  const allowed = new Set(readiness.allowedActions);
  if (
    allowed.has("install") &&
    (readiness.installState === "not_installed" ||
      (readiness.installState === "unknown" &&
        readiness.sourceKind === "cli_tooling"))
  ) {
    return "install";
  }
  if (canOfferDirectoryUpdate(agentId, readiness)) {
    return "update";
  }
  return null;
}

export function reasonCopy(code: AgentReasonCode): string | null {
  switch (code) {
    case "managed_by_codex_desktop":
      return "Codex Desktop 的安装和更新请在现有安装器中完成。";
    case "interactive_user_unavailable":
      return "无法确认当前登录的 Windows 桌面用户。请回到桌面重新打开 FyAgent 后重试。";
    case "platform_unsupported":
      return "当前系统没有可用的官方安装包。";
    case "source_not_verified":
      return "暂时无法访问官方下载来源。请打开产品官网下载安装。";
    case "tool_host_missing":
      return `请检查当前用户的 Node.js、npm 和全局安装目录权限。Claude Code 需要 Node.js 22 或更高版本。${WINDOWS_ENV_HINT}`;
    case "insufficient_disk_space":
      return "安装所需的磁盘空间不足。请释放下载目录和目标目录所在磁盘的空间后重新检查。详情写在 %USERPROFILE%\\.fyagent\\logs\\fyagent.log。";
    case "disk_space_unavailable":
      return "无法读取安装所需的磁盘空间。请确认下载目录和目标目录可访问后重新检查。";
    case "tool_owner_unsupported":
      return "当前安装来源或位置无法确认。请使用原安装方式更新；FyAgent 不会将它改为另一种安装方式。";
    case "official_page_only":
      return "请从产品官网下载安装。";
    case "provider_connection_required":
      return "请先为 OpenCode 连接 Provider。";
    case "auth_state_unknown":
      return null;
    case "operation_conflict":
      return "另一个安装任务正在进行，请完成后再试。";
    case "refresh_required":
      return "下载信息已更新，请刷新后重试。";
    case "target_selection_required":
      return "请选择要安装或更新的应用。";
    case "target_changed":
    case "inventory_expired":
      return "安装位置已变化，请刷新后重新选择。";
    case "target_not_executable":
      return "所选应用无法启动。请检查安装位置或重新安装。";
    case "target_scope_unsupported":
      return "无法在所选安装位置执行此操作。";
    case "candidate_conflict":
      return "检测到互相冲突的安装信息。请检查安装位置后再试。";
    case "authorization_required":
      return "系统应用程序文件夹目前不支持此安装操作。请使用当前用户的应用程序目录，不会改装到其他目录。";
    case "permission_denied":
      return "没有权限写入所选位置。请调整该目录的写入权限，或重新选择可写的安装位置。详情写在 %USERPROFILE%\\.fyagent\\logs\\fyagent.log。";
    case "application_running":
      return "应用仍在运行。请先完全退出，再重新执行。";
    case "installer_artifact_unavailable":
      return "安装包准备失败。这次不能只归因为磁盘或权限。请查看日志中的 code、job_stage 和 os_error。详情写在 %USERPROFILE%\\.fyagent\\logs\\fyagent.log。";
    case "download_failed":
      return "安装包下载失败。请检查网络后重试。详情写在 %USERPROFILE%\\.fyagent\\logs\\fyagent.log。";
    case "download_timeout":
      return "安装包下载超时。请检查网络后重试。详情写在 %USERPROFILE%\\.fyagent\\logs\\fyagent.log。";
    case "checksum_mismatch":
      return "安装包校验失败。文件内容或签名未通过，请重新下载。详情写在 %USERPROFILE%\\.fyagent\\logs\\fyagent.log。";
    case "package_parse_failed":
      return "安装包无法解析。文件可能不完整或已损坏，请重新下载。详情写在 %USERPROFILE%\\.fyagent\\logs\\fyagent.log。";
    case "package_identity_mismatch":
      return "安装包身份与官方包不一致，已停止安装。详情写在 %USERPROFILE%\\.fyagent\\logs\\fyagent.log。";
    case "path_not_writable":
      return "目标路径不可写。请确认目录存在、不是只读磁盘，或改到可写位置后重试。详情写在 %USERPROFILE%\\.fyagent\\logs\\fyagent.log。";
    case "installation_verification_failed":
      return "无法确认新版本已正确安装。请检查安装位置。";
    case "installer_user_cancelled":
      return "你取消了 Windows 安装向导或 UAC 请求。";
    case "installer_process_unobservable":
      return "安装向导已打开，但 FyAgent 无法读取其进度。完成向导后请刷新安装状态。";
    case "installer_timed_out":
      return "安装向导仍未结束。请完成或关闭向导后刷新安装状态。";
    case "installer_exited_nonzero":
      return "Windows 安装向导未能完成。请检查向导中的错误后重试。";
    case "rollback_restored":
      return "新版本无法使用，已恢复之前的应用。";
    case "recovery_required":
      return "无法确认应用是否已恢复。请停止重试并检查安装位置。";
    case "cancelled":
      return "操作已取消。";
    case "executor_not_implemented":
      return "FyAgent 暂时无法在当前环境中完成安装。";
    case "application_launch_failed":
      return "无法打开该软件。请确认应用仍在安装位置后再试。";
    case "surface_not_supported":
      return "当前安装方式不可用。";
    case "action_not_supported":
      return "当前产品不支持此操作。";
    case "helper_not_packaged":
    case "helper_signature_invalid":
      return "系统文件夹的此安装操作当前不可用，不会改到其他目录。";
    case "helper_install_authorization_cancelled":
    case "operation_authorization_cancelled":
      return "你取消了管理员授权，未更改现有应用。";
    case "helper_install_failed":
    case "helper_peer_rejected":
    case "helper_protocol_incompatible":
      return "无法完成系统级安装组件准备。";
    case "helper_update_required":
      return "需要更新 FyAgent 后才能继续。";
    case "helper_downgrade_rejected":
      return "当前系统组件版本更新，请升级 FyAgent。";
    case "operation_authorization_invalid":
      return "管理员授权无效或已过期，未更改现有应用。";
    case "source_capability_invalid":
    case "source_changed":
      return "安装包在提交前已变化，未更改现有应用。";
    case "target_slot_invalid":
      return "无法在该系统位置安装此应用。";
    case "helper_removal_failed":
      return "无法移除系统安装组件。";
    case "helper_observation_unconfirmed":
      return "未能确认当前安装状态，请重新扫描或继续安装。若重试仍未恢复，请重启 FyAgent 后再试。";
    default:
      return null;
  }
}

export function jobStageCopy(stage: AgentActionJobStage): string {
  switch (stage) {
    case "checking":
      return "正在检查来源";
    case "downloading":
      return "正在下载安装包";
    case "staging":
      return "正在准备安装包";
    case "launching_installer":
      return "正在打开官方安装窗口，请在该窗口中完成安装";
    case "awaiting_user":
      return "请在弹出的官方安装窗口中完成安装";
    case "installing":
      return "正在安装";
    case "verifying_installation":
      return "正在确认安装结果";
    case "succeeded":
      return "正在更新安装状态";
    case "failed":
      return "操作失败";
    case "cancelled":
      return "操作已取消";
    case "incomplete":
      return "安装结果待检查";
  }
}

export function isVendorInstallerHandoffStage(
  stage: AgentActionJobStage,
): boolean {
  return stage === "launching_installer" || stage === "awaiting_user";
}

export function lifecycleSuccessCopy(vendorHandoff: boolean): string {
  return vendorHandoff
    ? AGENT_LIFECYCLE_VENDOR_HANDOFF_COPY
    : AGENT_LIFECYCLE_SUCCEEDED_COPY;
}

function isReadinessInstalled(
  readiness: AgentInstallReadiness | null,
): boolean {
  return (
    readiness?.installState === "installed" ||
    readiness?.installState === "installed_not_runnable"
  );
}

export function agentLifecycleFailureCopy(
  code: AgentReasonCode | null,
  sourceKind?: AgentSourceKind | null,
): string {
  if (code === "installer_exited_nonzero" && sourceKind === "cli_tooling") {
    return "安装未完成，请检查网络及当前用户的安装权限后重试。";
  }
  return (code && reasonCopy(code)) || AGENT_LIFECYCLE_INCOMPLETE_COPY;
}

export function actionErrorReason(error: unknown): AgentReasonCode | null {
  if (!error || typeof error !== "object" || !("reasonCode" in error)) {
    return null;
  }
  const code = error.reasonCode;
  return typeof code === "string" &&
    (AGENT_REASON_CODES as readonly string[]).includes(code)
    ? (code as AgentReasonCode)
    : null;
}

function wait(ms: number): Promise<void> {
  return new Promise((resolve) => {
    window.setTimeout(resolve, ms);
  });
}

export function useAgentLifecycleAction({
  agentId,
  port,
  readiness,
  target,
  onReadinessChange,
  onInventoryChange,
  pollIntervalMs = AGENT_LIFECYCLE_JOB_POLL_MS,
  maxPolls = AGENT_LIFECYCLE_MAX_JOB_POLLS,
  surface,
}: {
  agentId: AgentCatalogId;
  port: AgentInstallReadinessPort;
  readiness: AgentInstallReadiness | null;
  target?: AgentInstallationTarget | null;
  onReadinessChange?: (data: AgentInstallReadiness) => void;
  onInventoryChange?: (data: AgentInstallationInventory) => void;
  pollIntervalMs?: number;
  maxPolls?: number;
  surface?: AgentSurface;
}): AgentLifecycleActionView {
  const [busy, setBusy] = useState(false);
  const [stage, setStage] = useState<AgentActionJobStage | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [reasonCode, setReasonCode] = useState<AgentReasonCode | null>(null);
  const [success, setSuccess] = useState<string | null>(null);
  const [cancellable, setCancellable] = useState(false);
  const [jobId, setJobId] = useState<string | null>(null);
  const [jobSnapshot, setJobSnapshot] = useState<AgentActionJobSnapshot | null>(
    null,
  );
  const [activeSurface, setActiveSurface] = useState<AgentSurface | null>(null);
  const [preflight, setPreflight] = useState<AgentInstallPreflight | null>(
    null,
  );
  const preparedRef = useRef<AgentInstallPreflight | null>(null);
  const [downloadSpeed, setDownloadSpeed] = useState(createDownloadSpeedState);

  const generationRef = useRef(0);
  const runningRef = useRef(false);
  const lastActionRef = useRef<AgentActionId | null>(null);
  const lastSurfaceRef = useRef<AgentSurface | undefined>(undefined);
  const admitRetryRef = useRef(false);
  const vendorHandoffRef = useRef(false);
  const speedRef = useRef(createDownloadSpeedState());
  const readinessRef = useRef(readiness);
  const targetRef = useRef(target);
  const surfaceRef = useRef(surface);
  const onReadinessChangeRef = useRef(onReadinessChange);
  const onInventoryChangeRef = useRef(onInventoryChange);
  const portRef = useRef(port);
  const agentIdRef = useRef(agentId);
  const pollIntervalMsRef = useRef(pollIntervalMs);
  const maxPollsRef = useRef(maxPolls);

  useEffect(() => {
    readinessRef.current = readiness;
    targetRef.current = target;
    onReadinessChangeRef.current = onReadinessChange;
    onInventoryChangeRef.current = onInventoryChange;
    portRef.current = port;
    agentIdRef.current = agentId;
    pollIntervalMsRef.current = pollIntervalMs;
    maxPollsRef.current = maxPolls;
    surfaceRef.current = surface;
  });

  useEffect(() => {
    return () => {
      generationRef.current += 1;
      runningRef.current = false;
    };
  }, []);

  const primaryAction = useMemo(
    () => deriveAgentLifecyclePrimaryAction(agentId, readiness),
    [agentId, readiness],
  );

  const reread = useCallback(async (generation: number): Promise<boolean> => {
    try {
      const [data, inventory] = await Promise.all([
        portRef.current.get(agentIdRef.current),
        portRef.current.getInventory(
          agentIdRef.current,
          lastSurfaceRef.current ?? surfaceRef.current,
        ),
      ]);
      if (generationRef.current !== generation) return false;
      readinessRef.current = data;
      onReadinessChangeRef.current?.(data);
      onInventoryChangeRef.current?.(inventory);
      return true;
    } catch {
      return false;
    }
  }, []);

  const resetTransfer = useCallback(() => {
    speedRef.current = createDownloadSpeedState();
    setDownloadSpeed(speedRef.current);
    setJobSnapshot(null);
  }, []);

  const applyJobSnapshot = useCallback((snapshot: AgentActionJobSnapshot) => {
    if (isVendorInstallerHandoffStage(snapshot.stage)) {
      vendorHandoffRef.current = true;
    }
    setStage(snapshot.stage);
    setCancellable(snapshot.cancellable);
    setJobSnapshot(snapshot);
    const nextSpeed = updateDownloadSpeedFromSample(
      speedRef.current,
      agentJobToSpeedSample(snapshot),
    );
    speedRef.current = nextSpeed;
    setDownloadSpeed(nextSpeed);
  }, []);

  const run = useCallback(
    async (
      action: AgentActionId,
      targetOverride?: AgentInstallationTarget | null,
      nextSurface?: AgentSurface,
      confirmedRequest?: StartAgentActionRequest,
    ) => {
      const admitRetry = admitRetryRef.current;
      admitRetryRef.current = false;
      const current = readinessRef.current;
      if (runningRef.current) {
        return;
      }
      if (!current) {
        return;
      }
      if (action !== "install" && action !== "update" && action !== "launch") {
        return;
      }
      const resolvedSurface = nextSurface ?? surfaceRef.current;
      const gate = resolveLifecycleReadiness(current, resolvedSurface);
      if (!gate.allowedActions.includes(action) && !admitRetry) {
        return;
      }
      const previousTarget = targetOverride ?? targetRef.current ?? null;
      const cliBound = isCliBound(resolvedSurface, gate.sourceKind);
      const targetRequired =
        action === "install" || action === "update"
          ? !cliBound || gate.requiresTargetSelection
          : gate.requiresTargetSelection && action === "launch";
      const shouldRefreshBinding =
        !confirmedRequest &&
        (action === "install" ||
          action === "update" ||
          (action === "launch" && (targetRequired || previousTarget !== null)));

      const generation = generationRef.current + 1;
      generationRef.current = generation;
      runningRef.current = true;
      lastActionRef.current = action;
      lastSurfaceRef.current = resolvedSurface;
      setActiveSurface(resolvedSurface ?? null);
      setJobId(null);
      setBusy(true);
      setStage("checking");
      setCancellable(false);
      setError(null);
      setReasonCode(null);
      setSuccess(null);
      vendorHandoffRef.current = false;
      resetTransfer();

      let selectedTarget = previousTarget;
      if (shouldRefreshBinding) {
        try {
          const inventory = await portRef.current.getInventory(
            agentIdRef.current,
            resolvedSurface,
          );
          if (generationRef.current !== generation) return;
          if (inventory.agentId === agentIdRef.current) {
            onInventoryChangeRef.current?.(inventory);
            selectedTarget = bindLiveInventoryTarget(
              inventory,
              action,
              previousTarget,
            );
          } else {
            selectedTarget = null;
          }
          targetRef.current = selectedTarget;
        } catch (caught) {
          if (generationRef.current !== generation) return;
          runningRef.current = false;
          setBusy(false);
          setStage(null);
          const reason = actionErrorReason(caught) ?? "inventory_expired";
          setReasonCode(reason);
          setError(agentLifecycleFailureCopy(reason, gate.sourceKind));
          return;
        }
      }

      if (
        targetRequired &&
        !confirmedRequest &&
        (!selectedTarget || !selectedTarget.eligibleActions.includes(action))
      ) {
        runningRef.current = false;
        setBusy(false);
        setStage(null);
        setReasonCode("target_selection_required");
        setError(reasonCopy("target_selection_required"));
        return;
      }

      let outcome: "succeeded" | "failed" | "cancelled" | "timeout" | "error";
      let outcomeReason: AgentReasonCode | null;

      try {
        const result = await portRef.current.startAction(
          confirmedRequest ?? {
            agentId: agentIdRef.current,
            action,
            expectedReleaseId: gate.releaseId ?? undefined,
            ...(selectedTarget?.eligibleActions.includes(action)
              ? {
                  inventoryId: selectedTarget.inventoryId,
                  targetId: selectedTarget.targetId,
                  expectedTargetRevision: selectedTarget.expectedTargetRevision,
                }
              : {}),
            ...(lastSurfaceRef.current
              ? { surface: lastSurfaceRef.current }
              : {}),
          },
        );
        if (generationRef.current !== generation) return;
        setStage(result.stage);
        if (isVendorInstallerHandoffStage(result.stage)) {
          vendorHandoffRef.current = true;
        }

        if (result.jobId) {
          setJobId(result.jobId);
          let snapshot = await portRef.current.getActionJob(result.jobId);
          if (generationRef.current !== generation) return;
          applyJobSnapshot(snapshot);

          for (let attempt = 0; attempt < maxPollsRef.current; attempt += 1) {
            if (isTerminalAgentJobStage(snapshot.stage)) {
              break;
            }
            await wait(pollIntervalMsRef.current);
            if (generationRef.current !== generation) return;
            snapshot = await portRef.current.getActionJob(result.jobId);
            if (generationRef.current !== generation) return;
            applyJobSnapshot(snapshot);
          }

          if (!isTerminalAgentJobStage(snapshot.stage)) {
            outcome = "timeout";
            outcomeReason = null;
          } else if (snapshot.stage === "succeeded") {
            outcome = "succeeded";
            outcomeReason = snapshot.reasonCode;
          } else if (snapshot.stage === "cancelled") {
            outcome = "cancelled";
            outcomeReason = snapshot.reasonCode;
          } else {
            outcome = "failed";
            outcomeReason = snapshot.reasonCode;
          }
        } else if (result.stage === "succeeded") {
          outcome = "succeeded";
          outcomeReason = result.reasonCode;
        } else if (result.stage === "cancelled") {
          outcome = "cancelled";
          outcomeReason = result.reasonCode;
        } else {
          outcome = "failed";
          outcomeReason = result.reasonCode;
        }
      } catch (caught) {
        if (generationRef.current !== generation) return;
        outcome = "error";
        outcomeReason = actionErrorReason(caught);
      }

      const readbackOk = await reread(generation);
      if (generationRef.current !== generation) return;

      setReasonCode(outcomeReason);
      if (outcome === "succeeded" && readbackOk) {
        const successCopy = lifecycleSuccessCopy(
          vendorHandoffRef.current &&
            !isReadinessInstalled(readinessRef.current),
        );
        setSuccess(successCopy);
        setError(null);
      } else if (outcome === "timeout") {
        setSuccess(null);
        setError(AGENT_LIFECYCLE_TIMEOUT_COPY);
      } else {
        setSuccess(null);
        setError(agentLifecycleFailureCopy(outcomeReason, gate.sourceKind));
      }
      runningRef.current = false;
      setBusy(false);
      setStage(null);
      setCancellable(false);
      setJobId(null);
      // Keep the terminal result for inspection and recovery. A later attempt
      // resets it only when the user confirms that new attempt.
    },
    [applyJobSnapshot, reread, resetTransfer],
  );

  const prepare = useCallback(
    async (
      action: AgentActionId,
      targetOverride?: AgentInstallationTarget | null,
      nextSurface?: AgentSurface,
    ) => {
      if (action !== "install" && action !== "update") {
        await run(action, targetOverride, nextSurface);
        return;
      }
      if (runningRef.current || !readinessRef.current) return;
      const generation = ++generationRef.current;
      runningRef.current = true;
      setBusy(true);
      setError(null);
      setReasonCode(null);
      setPreflight(null);
      preparedRef.current = null;
      try {
        const resolvedSurface = nextSurface ?? surfaceRef.current;
        const inventory = await portRef.current.getInventory(
          agentIdRef.current,
          resolvedSurface,
        );
        if (generationRef.current !== generation) return;
        onInventoryChangeRef.current?.(inventory);
        const previous = targetOverride ?? targetRef.current ?? null;
        const selected = bindLiveInventoryTarget(inventory, action, previous);
        if (!selected)
          throw {
            reasonCode: previous
              ? "target_changed"
              : "target_selection_required",
          };
        const gate = resolveLifecycleReadiness(
          readinessRef.current,
          resolvedSurface,
        );
        const request: StartAgentActionRequest = {
          agentId: agentIdRef.current,
          action,
          inventoryId: selected.inventoryId,
          targetId: selected.targetId,
          expectedTargetRevision: selected.expectedTargetRevision,
          ...(gate.releaseId ? { expectedReleaseId: gate.releaseId } : {}),
          ...(resolvedSurface ? { surface: resolvedSurface } : {}),
        };
        const checked = await portRef.current.preflight(request);
        if (generationRef.current !== generation) return;
        preparedRef.current = checked;
        setPreflight(checked);
      } catch (caught) {
        if (generationRef.current !== generation) return;
        const reason = actionErrorReason(caught) ?? "refresh_required";
        setReasonCode(reason);
        setError(reasonCopy(reason));
      } finally {
        if (generationRef.current === generation) {
          runningRef.current = false;
          setBusy(false);
        }
      }
    },
    [run],
  );

  const dismissPreflight = useCallback(() => {
    preparedRef.current = null;
    setPreflight(null);
  }, []);

  const confirm = useCallback(async () => {
    const checked = preparedRef.current;
    if (!checked || runningRef.current) return;
    dismissPreflight();
    // No inventory refresh or target substitution may occur after confirmation.
    await run(
      checked.request.action,
      null,
      checked.request.surface,
      checked.request,
    );
  }, [dismissPreflight, run]);

  const runPrimary = useCallback(async () => {
    const next = deriveAgentLifecyclePrimaryAction(
      agentIdRef.current,
      readinessRef.current,
    );
    if (!next) return;
    await prepare(next);
  }, [prepare]);

  const retry = useCallback(async () => {
    const last = lastActionRef.current;
    const lastSurface = lastSurfaceRef.current;
    if (runningRef.current) {
      return;
    }
    const generation = generationRef.current;
    await reread(generation);
    if (generationRef.current !== generation) {
      return;
    }
    if (!last) {
      await runPrimary();
      return;
    }
    admitRetryRef.current = true;
    await prepare(last, undefined, lastSurface);
  }, [reread, prepare, runPrimary]);

  const cancel = useCallback(async () => {
    if (!jobId || !cancellable) return;
    const requestedJobId = jobId;
    const generation = generationRef.current;
    try {
      const snapshot = await portRef.current.cancelAction(requestedJobId);
      if (generationRef.current !== generation) return;
      applyJobSnapshot(snapshot);
    } catch (caught) {
      if (generationRef.current !== generation) return;
      setReasonCode(actionErrorReason(caught));
      const sourceKind = readinessRef.current
        ? resolveLifecycleReadiness(
            readinessRef.current,
            lastSurfaceRef.current,
          ).sourceKind
        : undefined;
      setError(
        agentLifecycleFailureCopy(actionErrorReason(caught), sourceKind),
      );
    }
  }, [applyJobSnapshot, cancellable, jobId]);

  const transferView = projectAgentJobTransfer(
    stage,
    jobSnapshot,
    downloadSpeed,
  );

  return {
    primaryAction:
      reasonCode === "recovery_required" ||
      error === AGENT_LIFECYCLE_TIMEOUT_COPY
        ? null
        : primaryAction,
    busy,
    stage,
    percent: transferView.percent,
    progressLabel: transferView.downloadLine,
    error,
    reasonCode,
    success:
      success === AGENT_LIFECYCLE_VENDOR_HANDOFF_COPY &&
      isReadinessInstalled(readiness)
        ? AGENT_LIFECYCLE_SUCCEEDED_COPY
        : success,
    activeSurface,
    canCancel: busy && jobId !== null && cancellable,
    canRetry:
      !busy &&
      error !== null &&
      reasonCode !== "recovery_required" &&
      error !== AGENT_LIFECYCLE_TIMEOUT_COPY,
    preflight,
    lastResult: jobSnapshot,
    prepare,
    confirm,
    dismissPreflight,
    run,
    runPrimary,
    retry,
    cancel,
  };
}
