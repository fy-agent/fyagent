import type { QueryState } from "@tanstack/react-query";

import type { AgentInstallReadiness } from "../../shared/features/agent-install-readiness";
import type { AgentCatalogId } from "../../shared/features/directory";
import type {
  BatchSetupTargetId,
  BatchTargetOutcome,
} from "../../shared/features/types";
import {
  evaluateTargetInstallReadiness,
  type TargetInstallReadinessView,
} from "./SourceSetupDialog";
import type { BatchTargetOutcomeView, BlockedWriteMap } from "./writeReceipts";

export type TargetReadinessMap = Readonly<
  Record<BatchSetupTargetId, TargetInstallReadinessView>
>;

export interface HealthOutcomeDisplay {
  readonly badgeTone: "accent" | "warning";
  readonly badgeLabel: string;
  readonly summary: string;
}

const MCP_UNSYNCED_RECEIPT_REASONS = new Set<string>([
  "mcp_sync_failed",
  "mcp_not_synced",
  "mcp_unsynced",
  "mcp_sync_incomplete",
  "mcp_sync_pending",
  "mcp_sync_skipped",
  "mcp_reprojection_failed",
  "mcp_projection_failed",
  "confirmed_mcp_sync_failed",
  "confirmed_mcp_not_synced",
  "confirmed_without_mcp",
  "confirmed_mcp_unsynced",
  "partial_mcp_sync",
]);

const MCP_UNSYNCED_REASON_PATTERN =
  /(?:^|_)mcp_(?:sync_|reprojection_|projection_)?(?:fail|failed|unsync|unsynced|not_synced|incomplete|pending|skipped|partial|warning|warnings)(?:$|_)/u;

const MCP_UNSYNCED_MESSAGE_PATTERNS: readonly RegExp[] = [
  /\bmcp_(?:sync_failed|not_synced|unsynced|sync_incomplete|sync_pending|sync_skipped|reprojection_failed|projection_failed)\b/iu,
  /MCP\s*(?:配置|服务|服务器)?\s*(?:未同步|同步失败|未完成同步|尚未同步)/iu,
];

export function filterEligibleCloneDestinations(
  destinations: readonly BatchSetupTargetId[],
  sourceTarget: BatchSetupTargetId | null,
  readinessByTarget: TargetReadinessMap,
  blockedTargets?: BlockedWriteMap,
): BatchSetupTargetId[] {
  return destinations.filter(
    (id) =>
      id !== sourceTarget &&
      readinessByTarget[id].eligible &&
      !blockedTargets?.[id],
  );
}

export function hasIneligibleCloneTargets(
  targets: readonly BatchSetupTargetId[],
  sourceTarget: BatchSetupTargetId | null,
  readinessByTarget: TargetReadinessMap,
): boolean {
  return targets.some(
    (id) => id === sourceTarget || !readinessByTarget[id].eligible,
  );
}

export function isReadinessQueryStateEligible(
  expectedAgentId: AgentCatalogId,
  queryState:
    | Pick<QueryState<AgentInstallReadiness, unknown>, "status" | "data">
    | undefined,
): boolean {
  if (!queryState) return false;
  return evaluateTargetInstallReadiness(expectedAgentId, {
    isPending: queryState.status === "pending",
    isError: queryState.status === "error",
    data: queryState.data,
  }).eligible;
}

export function isMcpUnsyncedReceiptReason(
  reason: string | undefined,
): boolean {
  if (!reason) return false;
  const normalized = reason.trim().toLowerCase();
  return (
    MCP_UNSYNCED_RECEIPT_REASONS.has(normalized) ||
    MCP_UNSYNCED_REASON_PATTERN.test(normalized)
  );
}

export function hasMcpUnsyncedMessageSignal(
  message: string | undefined,
): boolean {
  if (!message) return false;
  // apply_codex_or_grok returns this fixed warning alongside a confirmed readback.
  if (message === "模型已写入，工具服务尚未同步。请检查工具设置并重新同步。") {
    return true;
  }
  return MCP_UNSYNCED_MESSAGE_PATTERNS.some((pattern) => pattern.test(message));
}

export function formatHealthOutcomeDisplay(
  outcome: BatchTargetOutcome,
  view: BatchTargetOutcomeView,
): HealthOutcomeDisplay {
  const isContradictory = Boolean(
    outcome.receipt &&
      ((outcome.status === "failed" &&
        outcome.receipt.outcome === "confirmed") ||
        (outcome.status === "applied" &&
          outcome.receipt.outcome !== "confirmed")),
  );
  if (isContradictory) {
    return {
      badgeTone: view.badgeTone,
      badgeLabel: view.badgeLabel,
      summary: view.summary,
    };
  }

  const mcpUnsyncedByReceipt = isMcpUnsyncedReceiptReason(
    outcome.receipt?.reason,
  );

  if (view.confirmed) {
    const mcpUnsynced =
      mcpUnsyncedByReceipt || hasMcpUnsyncedMessageSignal(outcome.message);
    if (outcome.receipt?.outcome === "confirmed") {
      if (mcpUnsynced) {
        return {
          badgeTone: "warning",
          badgeLabel: "已写回（MCP 未同步）",
          summary:
            "模型配置文件已写入且读回内容一致，但该软件的 MCP 配置未同步，尚不代表目标软件已真实采用；请前往 MCP 页面检查并重新同步，再重启或在目标软件中新建会话验证。",
        };
      }
      if (outcome.receipt.reason !== "confirmed") {
        return {
          badgeTone: "warning",
          badgeLabel: "已写回，仍有未完成项",
          summary:
            "模型配置文件已写入且读回内容一致，但仍有部分关联设置需核对，尚不代表目标软件已真实采用；请核对相关配置并重启或在目标软件中新建会话验证。",
        };
      }
      return {
        badgeTone: "accent",
        badgeLabel: "已写回（读回一致）",
        summary:
          "配置文件已写入且读回内容一致，尚不代表目标软件已真实采用；请重启或在目标软件中新建会话验证。",
      };
    }
    if (mcpUnsynced) {
      return {
        badgeTone: "warning",
        badgeLabel: "已写入（MCP 未同步，仍需核对）",
        summary:
          "写入后未能核对文件内容，且该软件的 MCP 配置未同步，无法确认目标软件是否已采用。请核对配置文件并前往 MCP 页面检查同步，再在目标软件中新建会话验证。",
      };
    }
    return {
      badgeTone: "warning",
      badgeLabel: "已写入，仍需核对",
      summary:
        "写入后未能核对文件内容，也无法确认目标软件是否已采用。请核对配置文件并在目标软件中新建会话验证。",
    };
  }

  if (mcpUnsyncedByReceipt) {
    switch (view.effectiveOutcome) {
      case "unknown":
        return {
          badgeTone: "warning",
          badgeLabel: view.badgeLabel,
          summary:
            "模型配置写入或 MCP 同步状态待确认，也无法确认目标软件是否已采用。已暂停继续写入，请先重新检查配置文件与 MCP 设置。",
        };
      case "rollback_failed":
        return {
          badgeTone: "warning",
          badgeLabel: view.badgeLabel,
          summary:
            "写入或同步 MCP 失败后未能完整恢复原配置，尚不代表目标软件已采用。已暂停继续写入，请先检查受影响文件与 MCP 配置。",
        };
      case "rollback_verified":
        return {
          badgeTone: "warning",
          badgeLabel: view.badgeLabel,
          summary:
            "因 MCP 配置未完成同步，已验证恢复写入前的原配置，目标软件未采用新配置。请检查 MCP 配置后重试。",
        };
      case "not_written":
        return {
          badgeTone: "warning",
          badgeLabel: view.badgeLabel,
          summary:
            "因 MCP 配置未完成同步，本次未写入模型配置。请检查 MCP 配置后重试。",
        };
    }
  }

  return {
    badgeTone: view.badgeTone,
    badgeLabel: view.badgeLabel,
    summary: view.summary,
  };
}
