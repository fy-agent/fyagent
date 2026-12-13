import type {
  BatchProviderPreviewItem,
  BatchSetupCommandErrorCode,
  BatchSetupTargetId,
  BatchTargetOutcome,
  ProviderAppId,
} from "../../shared/features/models";
import {
  createWriteRequest,
  isValidWriteMetadataValue,
  type TargetReceipt,
  type TargetReceiptOutcome,
  type TargetReceiptStage,
  type WriteRequest,
} from "../../shared/features/write-receipts";
import type { Notice } from "./feedback";

export type NonConfirmedReceiptOutcome = Exclude<
  TargetReceiptOutcome,
  "confirmed"
>;

export type BlockedModelTargetId = BatchSetupTargetId;

export interface BlockedWriteRecord {
  readonly target: BlockedModelTargetId;
  readonly outcome: "rollback_failed" | "unknown";
  readonly stage?: TargetReceiptStage;
  readonly reason?: string;
  readonly beforeRevision?: string;
  readonly paths?: readonly string[];
}

// A later response cannot downgrade an active restriction. A known
// rollback failure remains actionable even if an earlier reply was missing.
export function supersededWrite(
  submitted: { record: BlockedWriteRecord | undefined },
  current: { record: BlockedWriteRecord | undefined },
  receipt?: TargetReceipt | null,
): boolean {
  return (
    submitted !== current &&
    !!current.record &&
    receipt?.outcome !== "rollback_failed"
  );
}

export type BlockedWriteMap = Partial<
  Record<BlockedModelTargetId, BlockedWriteRecord>
>;

export interface WriteOutcomeView {
  readonly outcome: NonConfirmedReceiptOutcome;
  readonly badgeLabel: string;
  readonly badgeTone: "neutral" | "accent" | "warning";
  readonly notice: Notice;
  readonly canRetryFresh: boolean;
  readonly requiresRecheck: boolean;
  readonly blocksWrites: boolean;
  readonly keepDraftAndCredentials: boolean;
  readonly stageLabel?: string;
  readonly receipt?: TargetReceipt;
}

export interface BatchTargetOutcomeView {
  /** Local configuration readback only. The client may still be using its prior settings. */
  readonly confirmed: boolean;
  readonly effectiveOutcome: TargetReceiptOutcome;
  readonly badgeLabel: string;
  readonly badgeTone: "accent" | "warning";
  readonly summary: string;
  readonly stageLabel?: string;
  readonly canRetry: boolean;
  readonly blocksRetry: boolean;
}

export interface BatchCommandErrorView {
  readonly tone: "error" | "warning";
  readonly message: string;
  readonly canRetryFresh: boolean;
  readonly blocksWrites: boolean;
}

const STAGE_LABELS: Readonly<Record<TargetReceiptStage, string>> = {
  Lock: "锁定配置",
  PathPolicy: "路径安全检查",
  Snapshot: "创建变更快照",
  Backup: "备份原文件",
  Write: "写入配置文件",
  Readback: "核验保存结果",
  Rollback: "恢复原配置",
};

export function formatReceiptStageLabel(
  stage: TargetReceiptStage | undefined,
): string | undefined {
  return stage ? STAGE_LABELS[stage] : undefined;
}

export function buildOmpWriteRequest(
  plan: { planId: string; planDigest: string },
  expectedRevision: string,
): WriteRequest {
  return createWriteRequest({
    targetId: "omp",
    expectedRevision,
    previewId: plan.planId,
    requestDigest: plan.planDigest,
  });
}

export function buildOpenCodeWriteRequest(request: {
  expectedRevision: string | null;
  overwriteToken?: string;
}): WriteRequest {
  return createWriteRequest({
    targetId: "opencode",
    expectedRevision: request.expectedRevision ?? "missing",
    ...(request.overwriteToken ? { previewId: request.overwriteToken } : {}),
  });
}

export function buildProviderQuickSetupWriteRequest(
  app: ProviderAppId,
): WriteRequest {
  return createWriteRequest({
    targetId: app,
    expectedRevision: "unversioned",
  });
}

export function buildBatchSetupWriteRequest(previewId: string): WriteRequest {
  if (!isValidWriteMetadataValue(previewId)) {
    throw new Error("Batch preview id is invalid");
  }
  return createWriteRequest({
    targetId: "batch",
    expectedRevision: "unversioned",
    previewId,
  });
}

function describeNotWrittenReason(
  stage: TargetReceiptStage | undefined,
  reason: string | undefined,
): string {
  switch (reason) {
    case "preview_stale":
      return "配置或预览已变化，本次未写入，请重新预览后再确认写入。";
    case "batch_stopped":
      return "因同一批次中其他应用写入失败，已停止本次处理，当前应用未写入。";
    case "no_change":
      return "配置内容未发生变化，本次未写入。";
    case "external_change":
      return "检测到配置文件在保存前已被外部修改，本次未写入。请先重新读取最新配置后再提交。";
    case "lock_unavailable":
      return "配置文件正被其他操作占用，本次未写入。草稿已保留，请稍后重试。";
    case "invalid_request":
      return "提交的参数或预览信息无效，本次未写入。草稿已保留，请检查设置后重新提交。";
    case "operation_conflict":
      return "本次提交内容与先前操作不一致，本次未写入。草稿已保留，请重新检查配置后再提交。";
    case "path_rejected":
      return "目标路径未通过安全检查（例如包含不受信任的符号链接或非普通文件），本次未写入。请检查配置目录设置后重试。";
    case "permission_denied":
      return "没有读写配置目录或文件的权限，本次未写入。草稿已保留，请检查权限后重试。";
    case "storage_full":
      return "磁盘空间不足，本次未写入。草稿已保留，请清理空间后重试。";
    case "snapshot_unrecognized_store":
      return "历史快照存储格式异常，为保障安全本次未写入。请先检查应用数据目录后重试。";
    case "snapshot_failed":
      return "写入前创建变更快照失败，本次未写入。草稿已保留，请检查目录权限与空间后重试。";
    case "backup_failed":
      return "写入前创建原文件备份失败，本次未写入。草稿已保留，请检查配置目录权限与空间后重试。";
    case "write_failed":
      return "写入前检查未通过，本次未写入。草稿已保留，请检查目录权限与空间后重试。";
    default:
      break;
  }
  switch (stage) {
    case "Lock":
      return "配置文件正被其他操作占用，本次未写入。草稿已保留，请稍后重试。";
    case "PathPolicy":
      return "目标路径或参数检查未通过，本次未写入。草稿已保留，请检查设置后重试。";
    case "Snapshot":
      return "创建变更快照失败，本次未写入。草稿已保留，请检查目录权限后重试。";
    case "Backup":
      return "备份原文件失败，本次未写入。草稿已保留，请检查目录权限后重试。";
    default:
      return "本次未写入配置。草稿已保留，请检查设置后重试。";
  }
}

function describeRollbackVerifiedReason(reason: string | undefined): string {
  switch (reason) {
    case "batch_stopped":
      return "因同一批次中其他应用写入失败，系统已按逆序撤销本次改动并验证恢复原配置。";
    case "no_change":
      return "当前应用未产生实质改动，原有配置已保持一致。";
    case "external_change":
      return "保存过程中检测到外部变更，系统已撤销本次改动并验证恢复原配置。请重新读取最新配置后再提交。";
    case "permission_denied":
      return "没有写入配置目录或文件的权限，已验证恢复写入前的原配置。草稿已保留，请检查权限后重试。";
    case "storage_full":
      return "磁盘空间不足，已验证恢复写入前的原配置。草稿已保留，请清理空间后重试。";
    case "write_failed":
      return "写入配置文件失败，已验证恢复写入前的原配置。草稿已保留，可在检查目录权限与空间后重试。";
    default:
      return "写入过程中发生异常，已验证恢复写入前的原配置。草稿已保留，可在检查后重试。";
  }
}

function describeRollbackFailedReason(reason: string | undefined): string {
  switch (reason) {
    case "external_change":
      return "写入失败后尝试恢复原配置时检测到外部修改，为避免覆盖外部改动未完成恢复。已暂停继续保存，请先检查受影响文件或进入恢复处理。";
    case "batch_stopped":
      return "批量任务中止并尝试撤销已写入项时未能完整恢复原配置。已暂停继续保存，请先检查受影响文件或进入恢复处理。";
    case "permission_denied":
      return "写入失败后因目录或文件权限不足未能完整恢复原配置。已暂停继续保存，请先检查权限与受影响文件。";
    case "storage_full":
      return "写入失败后因磁盘空间不足未能完整恢复原配置。已暂停继续保存，请先清理空间并检查受影响文件。";
    default:
      return "写入失败后未能完整恢复原配置，原有内容或外部改动可能已保留。已暂停继续保存，请先检查受影响文件或进入恢复处理。";
  }
}

function describeUnknownReason(
  stage: TargetReceiptStage | undefined,
  reason: string | undefined,
  hasSnapshotId: boolean,
): string {
  switch (reason) {
    case "reconciliation_required":
      return "先前提交的结果无法从当前进程中找回（可能因应用重启或记录已清理），必须先重新检查当前配置以核对实际状态，勿直接重复提交。";
    case "external_change":
      return "保存后的核验阶段检测到外部变更，当前配置状态待确认。为避免覆盖现有配置已暂停继续保存，请先重新检查。";
    case "readback_failed":
      return hasSnapshotId
        ? "保存后核验配置失败（已留存变更恢复记录），当前配置状态待确认。请先在变更历史核查恢复记录并重新检查当前配置，勿直接重复提交。"
        : "保存后核验文件内容失败，当前配置状态待确认。为避免覆盖现有配置已暂停继续保存，请先重新检查。";
    case "worker_failed":
      return "后台保存任务异常中断，当前配置状态待确认。为避免覆盖现有配置已暂停继续保存，请先重新检查。";
    case "snapshot_failed":
      return "写入后记录变更快照未完成，当前配置状态待确认。为避免覆盖现有配置已暂停继续保存，请先重新检查。";
    case "batch_stopped":
      return "批量任务中止后的状态核验未完成，当前配置状态待确认。已暂停继续保存，请先重新检查受影响文件。";
    case "lock_unavailable":
      return "保存过程中锁定状态异常，当前配置状态待确认。已暂停继续保存，请先重新检查。";
    default:
      break;
  }
  if (stage === "Readback") {
    return hasSnapshotId
      ? "保存后核验配置失败（已留存变更恢复记录），当前配置状态待确认。请先在变更历史核查恢复记录并重新检查当前配置，勿直接重复提交。"
      : "保存后核验文件内容失败，当前配置状态待确认。为避免覆盖现有配置已暂停继续保存，请先重新检查。";
  }
  return hasSnapshotId
    ? "本次保存结果待确认（已留存变更恢复记录），为避免覆盖现有配置已暂停继续保存。请先在变更历史核查恢复记录并重新检查当前配置。"
    : "本次保存结果待确认，为避免覆盖现有配置已暂停继续保存。请先重新检查当前配置，确认后再决定是否重新提交。";
}

function describeReasonDetail(
  outcome: NonConfirmedReceiptOutcome,
  stage: TargetReceiptStage | undefined,
  reason: string | undefined,
  hasSnapshotId = false,
): string {
  switch (outcome) {
    case "not_written":
      return describeNotWrittenReason(stage, reason);
    case "rollback_verified":
      return describeRollbackVerifiedReason(reason);
    case "rollback_failed":
      return describeRollbackFailedReason(reason);
    case "unknown":
      return describeUnknownReason(stage, reason, hasSnapshotId);
  }
}

export function describeReceiptOutcome(
  receipt: TargetReceipt | null,
  options: {
    readonly targetLabel: string;
    readonly legacyOutcome?: NonConfirmedReceiptOutcome;
    readonly legacyReason?: string;
  },
): WriteOutcomeView {
  const outcome: NonConfirmedReceiptOutcome =
    receipt && receipt.outcome !== "confirmed"
      ? receipt.outcome
      : (options.legacyOutcome ?? "unknown");
  const stage = receipt?.stage;
  const reason = receipt?.reason ?? options.legacyReason;
  const stageLabel = formatReceiptStageLabel(stage);

  if (outcome === "not_written") {
    const isExternalChange = reason === "external_change";
    const isPreviewStale = reason === "preview_stale";
    const needsRecheckFirst =
      isExternalChange || reason === "operation_conflict";
    return {
      outcome,
      badgeLabel: "本次未写入",
      badgeTone: "warning",
      notice: {
        tone:
          isExternalChange || isPreviewStale || reason === "lock_unavailable"
            ? "warning"
            : "error",
        title: isExternalChange
          ? "保存前检测到外部并发修改，未覆盖文件"
          : isPreviewStale
            ? "预览已失效，本次未写入"
            : `本次未写入 ${options.targetLabel} 配置`,
        description: describeReasonDetail(outcome, stage, reason),
      },
      canRetryFresh:
        !needsRecheckFirst && !isPreviewStale && reason !== "invalid_request",
      requiresRecheck: needsRecheckFirst,
      blocksWrites: false,
      keepDraftAndCredentials: true,
      ...(stageLabel ? { stageLabel } : {}),
      ...(receipt ? { receipt } : {}),
    };
  }

  if (outcome === "rollback_verified") {
    return {
      outcome,
      badgeLabel: "已验证恢复原配置",
      badgeTone: "warning",
      notice: {
        tone: "error",
        title: "未能保存设置，已恢复原配置",
        description: describeReasonDetail(outcome, stage, reason),
      },
      canRetryFresh: true,
      requiresRecheck: reason === "external_change",
      blocksWrites: false,
      keepDraftAndCredentials: true,
      ...(stageLabel ? { stageLabel } : {}),
      ...(receipt ? { receipt } : {}),
    };
  }

  if (outcome === "rollback_failed") {
    return {
      outcome,
      badgeLabel: "恢复失败",
      badgeTone: "warning",
      notice: {
        tone: "error",
        title: "保存失败，且恢复原配置未完成",
        description: describeReasonDetail(outcome, stage, reason),
      },
      canRetryFresh: false,
      requiresRecheck: true,
      blocksWrites: true,
      keepDraftAndCredentials: true,
      ...(stageLabel ? { stageLabel } : {}),
      ...(receipt ? { receipt } : {}),
    };
  }

  return {
    outcome: "unknown",
    badgeLabel: "结果待确认",
    badgeTone: "warning",
    notice: {
      tone: "error",
      title: "无法确认当前设置",
      description: describeReasonDetail(
        "unknown",
        stage,
        reason,
        Boolean(receipt?.snapshotId),
      ),
    },
    canRetryFresh: false,
    requiresRecheck: true,
    blocksWrites: true,
    keepDraftAndCredentials: true,
    ...(stageLabel ? { stageLabel } : {}),
    ...(receipt ? { receipt } : {}),
  };
}

export function describeBatchTargetOutcome(
  outcome: BatchTargetOutcome,
): BatchTargetOutcomeView {
  const receipt = outcome.receipt;
  if (receipt) {
    const stageLabel = formatReceiptStageLabel(receipt.stage);
    // A successful command alone does not establish which file was read back.
    if (
      receipt.targetId !== outcome.target ||
      (outcome.status === "applied") !== (receipt.outcome === "confirmed") ||
      (receipt.outcome === "confirmed" &&
        (receipt.stage !== "Readback" || receipt.reason !== "confirmed"))
    ) {
      return {
        confirmed: false,
        effectiveOutcome: "unknown",
        badgeLabel: "结果待确认",
        badgeTone: "warning",
        summary: "无法核实该软件的本地配置。已暂停写入，请先重新检查。",
        ...(stageLabel ? { stageLabel } : {}),
        canRetry: false,
        blocksRetry: true,
      };
    }
    if (receipt.outcome === "confirmed") {
      return {
        confirmed: true,
        effectiveOutcome: "confirmed",
        badgeLabel: "已写入本地配置",
        badgeTone: "accent",
        summary: "待在软件中核对。请重启软件或新建会话后检查当前模型。",
        ...(stageLabel ? { stageLabel } : {}),
        canRetry: false,
        blocksRetry: false,
      };
    }
    if (
      receipt.reason === "no_change" &&
      (receipt.outcome === "not_written" ||
        receipt.outcome === "rollback_verified")
    ) {
      return {
        confirmed: false,
        effectiveOutcome: receipt.outcome,
        badgeLabel: "本地配置未变化",
        badgeTone: "accent",
        summary: "原有配置保持不变，无需重复写入。请在软件中核对当前模型。",
        ...(stageLabel ? { stageLabel } : {}),
        canRetry: false,
        blocksRetry: false,
      };
    }
    if (receipt.outcome === "not_written") {
      return {
        confirmed: false,
        effectiveOutcome: "not_written",
        badgeLabel: "本次未写入",
        badgeTone: "warning",
        summary: describeReasonDetail(
          "not_written",
          receipt.stage,
          receipt.reason,
        ),
        ...(stageLabel ? { stageLabel } : {}),
        canRetry: true,
        blocksRetry: false,
      };
    }
    if (receipt.outcome === "rollback_verified") {
      return {
        confirmed: false,
        effectiveOutcome: "rollback_verified",
        badgeLabel: "已验证恢复原配置",
        badgeTone: "warning",
        summary: describeReasonDetail(
          "rollback_verified",
          receipt.stage,
          receipt.reason,
        ),
        ...(stageLabel ? { stageLabel } : {}),
        canRetry: true,
        blocksRetry: false,
      };
    }
    if (receipt.outcome === "rollback_failed") {
      return {
        confirmed: false,
        effectiveOutcome: "rollback_failed",
        badgeLabel: "恢复失败",
        badgeTone: "warning",
        summary: describeReasonDetail(
          "rollback_failed",
          receipt.stage,
          receipt.reason,
        ),
        ...(stageLabel ? { stageLabel } : {}),
        canRetry: false,
        blocksRetry: true,
      };
    }
    return {
      confirmed: false,
      effectiveOutcome: "unknown",
      badgeLabel: "结果待确认",
      badgeTone: "warning",
      summary: describeReasonDetail(
        "unknown",
        receipt.stage,
        receipt.reason,
        Boolean(receipt.snapshotId),
      ),
      ...(stageLabel ? { stageLabel } : {}),
      canRetry: false,
      blocksRetry: true,
    };
  }

  return {
    confirmed: false,
    effectiveOutcome: "unknown",
    badgeLabel: "结果待确认",
    badgeTone: "warning",
    summary:
      "无法确认该应用的保存结果，请先重新检查配置文件后再决定是否重新写入。",
    canRetry: false,
    blocksRetry: true,
  };
}

/**
 * Ensures every requested target has a deterministic outcome entry.
 * Missing or duplicate entries are synthesized as `unknown` so an empty
 * or truncated response can never be mistaken for all-confirmed success.
 */
export function reconcileBatchOutcomes(
  requestedTargets: readonly BatchSetupTargetId[],
  rawOutcomes: readonly BatchTargetOutcome[],
  preview: readonly Pick<BatchProviderPreviewItem, "target" | "paths">[],
): BatchTargetOutcome[] {
  const byTarget = new Map<BatchSetupTargetId, BatchTargetOutcome>();
  const duplicateTargets = new Set<BatchSetupTargetId>();
  for (const entry of rawOutcomes) {
    if (byTarget.has(entry.target)) {
      duplicateTargets.add(entry.target);
    } else {
      byTarget.set(entry.target, entry);
    }
  }
  return requestedTargets.map((target) => {
    const existing = byTarget.get(target);
    const submitted =
      preview.find((item) => item.target === target)?.paths ?? [];
    const paths = [...new Set([...submitted, ...(existing?.paths ?? [])])];
    if (!existing || duplicateTargets.has(target)) {
      return {
        target,
        status: "failed",
        message: "",
        paths,
        receipt: {
          targetId: target,
          stage: "Readback",
          reason: "readback_failed",
          outcome: "unknown",
          beforeRevision: "unversioned",
        },
      };
    }
    return describeBatchTargetOutcome(existing).blocksRetry
      ? { ...existing, paths }
      : existing;
  });
}

/**
 * Merges newly received batch outcomes into previous outcomes by target ID,
 * preserving unresolved/blocked targets that were not part of a partial retry.
 */
export function mergeBatchOutcomes(
  previous: readonly BatchTargetOutcome[] | null,
  incoming: readonly BatchTargetOutcome[],
): BatchTargetOutcome[] {
  if (!previous || previous.length === 0) {
    return [...incoming];
  }
  const incomingMap = new Map<BatchSetupTargetId, BatchTargetOutcome>(
    incoming.map((item) => [item.target, item]),
  );
  const merged: BatchTargetOutcome[] = [];
  const seen = new Set<BatchSetupTargetId>();
  for (const prev of previous) {
    const updated = incomingMap.get(prev.target);
    merged.push(updated ?? prev);
    seen.add(prev.target);
  }
  for (const item of incoming) {
    if (!seen.has(item.target)) {
      merged.push(item);
      seen.add(item.target);
    }
  }
  return merged;
}

export function describeBatchCommandError(
  code: BatchSetupCommandErrorCode,
): BatchCommandErrorView {
  switch (code) {
    case "lock_unavailable":
      return {
        tone: "warning",
        message: "配置文件正被其他操作占用，本次未写入。请稍后重新预览并重试。",
        canRetryFresh: true,
        blocksWrites: false,
      };
    case "invalid_request":
      return {
        tone: "error",
        message: "提交的配置参数无效，本次未写入。请检查输入后重新预览。",
        canRetryFresh: false,
        blocksWrites: false,
      };
    case "operation_conflict":
      return {
        tone: "warning",
        message:
          "本次提交内容与先前操作不一致，本次未写入。请重新检查后再提交。",
        canRetryFresh: false,
        blocksWrites: false,
      };
    case "reconciliation_required":
      return {
        tone: "error",
        message:
          "先前批量提交的结果无法从当前进程找回（可能因重启或记录已清理），已暂停继续写入。请先逐端重新检查实际配置后再决定是否提交。",
        canRetryFresh: false,
        blocksWrites: true,
      };
    case "worker_failed":
    case "unknown":
      return {
        tone: "error",
        message:
          "批量保存结果待确认，为避免覆盖现有配置已暂停继续写入。请先逐端重新检查配置后再决定是否重新提交。",
        canRetryFresh: false,
        blocksWrites: true,
      };
  }
}
