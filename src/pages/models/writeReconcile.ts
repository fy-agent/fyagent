import type { QueryClient } from "@tanstack/react-query";

import type { FeaturePorts } from "../../shared/features/ports";
import { featureKeys } from "../../shared/features/queries";
import type {
  BlockedModelTargetId,
  BlockedWriteMap,
  BlockedWriteRecord,
} from "./writeReceipts";

export interface TargetReconciliationResult {
  readonly target: BlockedModelTargetId;
  readonly ok: boolean;
  readonly divergent?: boolean;
  readonly requiresExplicitConfirm?: boolean;
  readonly currentRevision?: string;
  readonly message: string;
  readonly currentPaths?: readonly string[];
}

// A displayed review belongs to a single blocked operation, even when two
// consecutive writes to the same target have the same pre-write revision.
const reviewedBlocks = new WeakMap<
  TargetReconciliationResult,
  BlockedWriteRecord
>();

export async function reconcileTargetAuthority(
  ports: FeaturePorts,
  queryClient: QueryClient,
  target: BlockedModelTargetId,
  record?: BlockedWriteRecord,
  isCurrent: () => boolean = () => true,
): Promise<TargetReconciliationResult> {
  const result = await inspectTarget(
    ports,
    queryClient,
    target,
    record,
    isCurrent,
  );
  if (record && result.requiresExplicitConfirm)
    reviewedBlocks.set(result, record);
  return result;
}

export async function confirmReviewedTarget(
  ports: FeaturePorts,
  queryClient: QueryClient,
  target: BlockedModelTargetId,
  record: BlockedWriteRecord,
  review: TargetReconciliationResult,
  isCurrent: () => boolean = () => true,
): Promise<TargetReconciliationResult> {
  if (
    record.target !== target ||
    record.outcome !== "rollback_failed" ||
    review.target !== target ||
    !review.requiresExplicitConfirm ||
    reviewedBlocks.get(review) !== record
  ) {
    return { target, ok: false, message: "待恢复的内容已改变，请重新检查。" };
  }
  reviewedBlocks.delete(review);
  const current = await reconcileTargetAuthority(
    ports,
    queryClient,
    target,
    record,
    isCurrent,
  );
  if (current.ok || !current.requiresExplicitConfirm) return current;
  if (!current.currentRevision || !review.currentRevision) {
    return { target, ok: false, message: "无法确认文件版本，请重新检查。" };
  }
  if (
    current.currentRevision !== review.currentRevision ||
    JSON.stringify(current.currentPaths) !== JSON.stringify(review.currentPaths)
  ) {
    return {
      target,
      ok: false,
      message: "核对后配置又有改动，请重新检查当前内容。",
    };
  }
  return {
    target,
    ok: true,
    currentRevision: current.currentRevision,
    message: "已核对当前版本，已解除写入限制。",
  };
}

// Undo invalidations refresh cached data, but cannot prove that this target
// was restored. A failed rollback needs its own pre-write revision or review.
async function inspectTarget(
  ports: FeaturePorts,
  queryClient: QueryClient,
  target: BlockedModelTargetId,
  record?: BlockedWriteRecord,
  isCurrent: () => boolean = () => true,
): Promise<TargetReconciliationResult> {
  const stale = {
    target,
    ok: false,
    message: "待恢复的内容已改变，请重新检查。",
  };
  const coversOriginalFiles = (paths: readonly string[]) =>
    !record?.paths?.length ||
    record.paths.every((path) => paths.includes(path));
  const wrongFiles = {
    target,
    ok: false,
    message: "当前读取的配置文件已变更，请恢复原来的文件位置后重新检查。",
  };
  if (!isCurrent()) return stale;
  if (record && record.target !== target) {
    return { target, ok: false, message: "应用已变更，请重新核对后再试。" };
  }
  try {
    if (target === "claude" || target === "codex" || target === "grokbuild") {
      const summary = await ports.providers.getSummary(target);
      if (!isCurrent()) return stale;
      queryClient.setQueryData(featureKeys.providerSummary(target), summary);
      if (
        !summary.live ||
        summary.live.target !== target ||
        summary.live.state === "unreadable"
      ) {
        return {
          target,
          ok: false,
          message: "当前配置文件无法正常读取，仍保持写入限制，请修复后再检查。",
        };
      }
      const currentPaths =
        summary.recoveryPaths ?? summary.writeTargets.map((item) => item.path);
      if (!coversOriginalFiles(currentPaths)) return wrongFiles;
      if (record && !summary.recoveryRevision)
        return {
          target,
          ok: false,
          message: "无法核对全部配置文件，请检查后重试。",
        };
      if (record?.outcome === "rollback_failed" && summary.recoveryRevision) {
        return {
          target,
          ok: false,
          divergent: true,
          requiresExplicitConfirm: true,
          currentRevision: summary.recoveryRevision,
          currentPaths,
          message:
            "已读取当前配置，但此前恢复未完成。请先通过变更历史恢复，或核对文件后确认解除限制。",
        };
      }
      return {
        target,
        ok: true,
        message: "已重新读取并核对当前配置，已解除写入限制。",
      };
    }

    if (target === "opencode") {
      const snapshot = await ports.opencodeModels.getSnapshot();
      if (
        !snapshot ||
        typeof snapshot.path !== "string" ||
        snapshot.path.trim().length === 0
      ) {
        return {
          target,
          ok: false,
          message: "未能读取有效的 OpenCode 配置快照，仍保持写入限制。",
        };
      }
      if (!isCurrent()) return stale;
      queryClient.setQueryData(featureKeys.openCodeModelSnapshot, snapshot);
      const currentPaths = [snapshot.path];
      if (!coversOriginalFiles(currentPaths)) return wrongFiles;
      const currentRevision = snapshot.revision ?? "missing";
      if (record?.outcome === "rollback_failed") {
        const matchesBaseline =
          Boolean(record.beforeRevision) &&
          record.beforeRevision === currentRevision;
        if (!matchesBaseline) {
          return {
            target,
            ok: false,
            divergent: true,
            requiresExplicitConfirm: true,
            currentPaths,
            currentRevision,
            message:
              "当前 OpenCode 配置文件版本与保存前不一致，此前恢复未完成。请先通过变更历史恢复，或核对文件后确认解除限制。",
          };
        }
      }
      return {
        target,
        ok: true,
        currentRevision,
        message: "已重新读取并核对 OpenCode 配置，已解除写入限制。",
      };
    }

    if (target === "omp") {
      const read = await ports.ompModels.readConfig();
      if (!isCurrent()) return stale;
      queryClient.setQueryData(featureKeys.ompConfig, read);
      if (
        read.modelsFileStatus === "invalidYaml" ||
        read.configFileStatus === "invalidYaml" ||
        read.modelsFileStatus === "legacyJsonOnly"
      ) {
        return {
          target,
          ok: false,
          message:
            "当前 omp 配置文件存在语法错误或未迁移状态，无法解除写入限制。",
        };
      }
      const currentPaths = [read.modelsPath, read.configPath];
      if (!coversOriginalFiles(currentPaths)) return wrongFiles;
      const currentRevision = `${read.modelsRevision}|${read.configRevision}`;
      if (record?.outcome === "rollback_failed") {
        const matchesBaseline =
          Boolean(record.beforeRevision) &&
          record.beforeRevision === currentRevision;
        if (!matchesBaseline) {
          return {
            target,
            ok: false,
            divergent: true,
            requiresExplicitConfirm: true,
            currentPaths,
            currentRevision,
            message:
              "当前 omp 配置文件版本与保存前不一致，可能存在部分写入或外部修改。请先点击“进入恢复”撤销快照，或核对文件后手动确认解除限制。",
          };
        }
      }
      return {
        target,
        ok: true,
        currentRevision,
        message: "已重新读取并核对 omp 配置，已解除写入限制。",
      };
    }

    // workbuddy: both status and model IDs queries must succeed and match revision
    const [status, modelIds] = await Promise.all([
      ports.workbuddy.getStatus(),
      ports.workbuddy.getModelIds(),
    ]);
    if (!isCurrent()) return stale;
    queryClient.setQueryData(featureKeys.workbuddyStatus, status);
    queryClient.setQueryData(featureKeys.workbuddyModelIds, modelIds);
    if (status.revision !== modelIds.revision) {
      return {
        target,
        ok: false,
        message: "WorkBuddy 配置状态与模型列表版本不一致，请稍后重新检查。",
      };
    }
    const currentPaths = [status.path];
    if (!coversOriginalFiles(currentPaths)) return wrongFiles;
    const currentRevision = status.revision ?? "missing";
    if (record?.outcome === "rollback_failed") {
      const matchesBaseline =
        Boolean(record.beforeRevision) &&
        record.beforeRevision === currentRevision;
      if (!matchesBaseline) {
        return {
          target,
          ok: false,
          divergent: true,
          requiresExplicitConfirm: true,
          currentPaths,
          currentRevision,
          message:
            "当前 WorkBuddy 配置文件版本与保存前不一致，此前恢复未完成。请核对文件后确认解除限制。",
        };
      }
    }
    return {
      target,
      ok: true,
      currentRevision,
      message: "已重新读取并核对 WorkBuddy 配置，已解除写入限制。",
    };
  } catch {
    return {
      target,
      ok: false,
      message: "重新读取该应用配置失败，仍保持写入限制，请检查文件权限后重试。",
    };
  }
}

export async function reconcileBlockedTargets(
  ports: FeaturePorts,
  queryClient: QueryClient,
  targets: readonly BlockedModelTargetId[],
  blockedMap: BlockedWriteMap,
  isCurrent: (target: BlockedModelTargetId) => boolean = () => true,
): Promise<TargetReconciliationResult[]> {
  const uniqueTargets = [...new Set(targets)];
  const results = await Promise.all(
    uniqueTargets.map((target) =>
      reconcileTargetAuthority(
        ports,
        queryClient,
        target,
        blockedMap[target],
        () => isCurrent(target),
      ),
    ),
  );
  await Promise.all([
    queryClient.invalidateQueries({
      queryKey: featureKeys.modelHealthOverview,
    }),
    queryClient.invalidateQueries({
      queryKey: featureKeys.codexReloadStatus,
    }),
  ]);
  return results;
}
