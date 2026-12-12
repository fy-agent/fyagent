import type {
  BatchSetupCommandErrorCode,
  BatchTargetOutcome,
  ProviderAppId,
} from "../../shared/features/models";
import {
  createWriteRequest,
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

export interface WriteOutcomeView {
  readonly outcome: NonConfirmedReceiptOutcome;
  readonly badgeLabel: string;
  readonly badgeTone: "neutral" | "accent" | "warning";
  readonly notice: Notice;
  readonly canRetrySameSubmit: boolean;
  readonly requiresFreshPreview: boolean;
  readonly requiresRecheck: boolean;
  readonly blocksWrites: boolean;
  readonly keepDraftAndCredentials: boolean;
  readonly stageLabel?: string;
  readonly receipt?: TargetReceipt;
}

export interface BatchTargetOutcomeView {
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
  readonly canRetrySameSubmit: boolean;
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

export function buildBatchSetupWriteRequest(): WriteRequest {
  return createWriteRequest({
    targetId: "batch",
    expectedRevision: "unversioned",
  });
}

function describeReasonDetail(
  outcome: NonConfirmedReceiptOutcome,
  stage: TargetReceiptStage | undefined,
  reason: string | undefined,
): string {
  switch (reason) {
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
      return outcome === "rollback_verified"
        ? "没有写入配置目录或文件的权限，已恢复写入前的原配置。草稿已保留，请检查权限后重试。"
        : "没有读写配置目录或文件的权限，本次未写入。草稿已保留，请检查权限后重试。";
    case "storage_full":
      return outcome === "rollback_verified"
        ? "磁盘空间不足，已恢复写入前的原配置。草稿已保留，请清理空间后重试。"
        : "磁盘空间不足，本次未写入。草稿已保留，请清理空间后重试。";
    case "snapshot_unrecognized_store":
      return "历史快照存储格式异常，为保障安全本次未写入。请先检查应用数据目录后重试。";
    case "snapshot_failed":
      return outcome === "unknown"
        ? "写入后记录变更快照失败，当前配置状态待确认。请先重新检查配置，勿直接重复提交。"
        : "写入前创建变更快照失败，本次未写入。草稿已保留，请检查目录权限与空间后重试。";
    case "backup_failed":
      return "写入前创建原文件备份失败，本次未写入。草稿已保留，请检查配置目录权限与空间后重试。";
    case "readback_failed":
      return "保存后核验文件内容失败，当前配置状态待确认。请先重新检查配置，勿直接重复提交。";
    case "worker_failed":
      return "后台保存任务异常中断，当前配置状态待确认。请先重新检查配置，勿直接重复提交。";
    case "rollback_failed":
      return "写入失败后未能完整恢复原配置，原有内容或外部改动可能已保留。已暂停继续保存，请先检查受影响文件后再继续。";
    case "write_failed":
      if (outcome === "rollback_verified") {
        return "写入配置文件失败，已验证恢复写入前的原配置。草稿已保留，可在检查目录权限与空间后重试。";
      }
      if (outcome === "rollback_failed") {
        return "写入配置文件失败，且恢复原配置未完成。已暂停继续保存，请先检查受影响文件。";
      }
      if (outcome === "not_written") {
        return "写入前检查未通过，本次未写入。草稿已保留，请检查目录权限与空间后重试。";
      }
      return "写入过程中出现异常，当前配置状态待确认。请先重新检查配置，勿直接重复提交。";
    default:
      break;
  }

  if (outcome === "not_written") {
    if (stage === "Lock") {
      return "配置文件正被其他操作占用，本次未写入。草稿已保留，请稍后重试。";
    }
    if (stage === "PathPolicy") {
      return "目标路径或参数检查未通过，本次未写入。草稿已保留，请检查设置后重试。";
    }
    if (stage === "Snapshot") {
      return "创建变更快照失败，本次未写入。草稿已保留，请检查目录权限后重试。";
    }
    if (stage === "Backup") {
      return "备份原文件失败，本次未写入。草稿已保留，请检查目录权限后重试。";
    }
    return "本次未写入配置。草稿已保留，请检查设置后重试。";
  }

  if (outcome === "rollback_verified") {
    return "写入过程中发生异常，已验证恢复写入前的原配置。草稿已保留，可在检查后重试。";
  }

  if (outcome === "rollback_failed") {
    return "写入失败后未能完整恢复原配置，原有内容或外部改动可能已保留。已暂停继续保存，请先检查受影响文件后再继续。";
  }

  return "本次保存结果待确认，为避免覆盖现有配置已暂停继续保存。请先重新检查当前配置，确认后再决定是否重新提交。";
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
    const needsFresh =
      isExternalChange ||
      reason === "operation_conflict" ||
      reason === "invalid_request";
    return {
      outcome,
      badgeLabel: "本次未写入",
      badgeTone: "warning",
      notice: {
        tone:
          isExternalChange || reason === "lock_unavailable"
            ? "warning"
            : "error",
        title: isExternalChange
          ? "保存前检测到外部并发修改，未覆盖文件"
          : `本次未写入 ${options.targetLabel} 配置`,
        description: describeReasonDetail(outcome, stage, reason),
      },
      canRetrySameSubmit: !needsFresh,
      requiresFreshPreview: needsFresh,
      requiresRecheck: isExternalChange || reason === "operation_conflict",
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
      canRetrySameSubmit: true,
      requiresFreshPreview: false,
      requiresRecheck: false,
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
      canRetrySameSubmit: false,
      requiresFreshPreview: true,
      requiresRecheck: true,
      blocksWrites: true,
      keepDraftAndCredentials: false,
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
      description: describeReasonDetail("unknown", stage, reason),
    },
    canRetrySameSubmit: false,
    requiresFreshPreview: true,
    requiresRecheck: true,
    blocksWrites: true,
    keepDraftAndCredentials: false,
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
    if (receipt.outcome === "confirmed") {
      return {
        confirmed: true,
        effectiveOutcome: "confirmed",
        badgeLabel: "已生效",
        badgeTone: "accent",
        summary: "已写入并生效",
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
      summary: describeReasonDetail("unknown", receipt.stage, receipt.reason),
      ...(stageLabel ? { stageLabel } : {}),
      canRetry: false,
      blocksRetry: true,
    };
  }

  if (outcome.status === "applied") {
    return {
      confirmed: true,
      effectiveOutcome: "confirmed",
      badgeLabel: "已生效",
      badgeTone: "accent",
      summary: "已写入并生效",
      canRetry: false,
      blocksRetry: false,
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

export function describeBatchCommandError(
  code: BatchSetupCommandErrorCode,
): BatchCommandErrorView {
  switch (code) {
    case "lock_unavailable":
      return {
        tone: "warning",
        message: "配置文件正被其他操作占用，本次未写入。请稍后重试。",
        canRetrySameSubmit: true,
        blocksWrites: false,
      };
    case "invalid_request":
      return {
        tone: "error",
        message: "提交的配置参数无效，本次未写入。请检查输入后重新预览。",
        canRetrySameSubmit: false,
        blocksWrites: false,
      };
    case "operation_conflict":
      return {
        tone: "warning",
        message:
          "本次提交内容与先前操作不一致，本次未写入。请重新检查后再提交。",
        canRetrySameSubmit: false,
        blocksWrites: false,
      };
    case "worker_failed":
    case "unknown":
      return {
        tone: "error",
        message:
          "批量保存结果待确认，为避免覆盖现有配置已暂停继续写入。请先重新检查各端配置后再决定是否重新提交。",
        canRetrySameSubmit: false,
        blocksWrites: true,
      };
  }
}
