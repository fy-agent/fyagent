import { BATCH_CONFIGURABLE_TARGETS } from "../../domain/configuration/presets/desktopPresetTemplates";
import {
  API_PROTOCOL_LABELS,
  type ApiProtocol,
} from "../../domain/configuration/providerApi";
import type {
  BatchProviderPreviewItem,
  BatchSetupTargetId,
  TargetModelSnapshot,
} from "../../shared/features/types";

export interface CloneTargetFieldPlan {
  readonly target: BatchSetupTargetId;
  readonly targetLabel: string;
  readonly modelId: string;
  readonly baseUrl: string;
  readonly paths: readonly string[];
  readonly ready: boolean;
  readonly warning?: string;
  readonly preserved: readonly string[];
  readonly converted: readonly string[];
  readonly dropped: readonly string[];
  readonly overwritten: readonly string[];
  readonly credentialStatus: string;
  readonly isLossy: boolean;
}

const cloneCapabilities = new Map(
  BATCH_CONFIGURABLE_TARGETS.map((entry) => [entry.id, entry]),
);

function formatProtocol(protocol: ApiProtocol | null): string {
  if (!protocol) return "未指定";
  return API_PROTOCOL_LABELS[protocol];
}

function describeCredentialReference(
  source: TargetModelSnapshot | null,
): string {
  if (!source) {
    return "凭据状态未知，请确认来源配置后再克隆。";
  }
  switch (source.credentialSource) {
    case "api_key":
      return "复用来源已保存的 API Key（由本地写入目标配置文件，界面不展示明文）。";
    case "env_or_command":
      return "来源使用环境变量或命令引用，目标软件需具备相同的环境或命令执行权限。";
    case "oauth":
      return "来源为官方订阅登录，不会克隆 OAuth 凭据，请在账号与认证中单独配置。";
    case "none":
      return "来源未保存 API Key（无鉴权模式），目标配置不会写入密钥。";
  }
}

export function computeOverviewFingerprint(
  overviewRevision: number,
  targets: readonly TargetModelSnapshot[],
): string {
  const rows = targets
    .map((item) =>
      [
        item.target,
        item.configured ? "1" : "0",
        item.providerId ?? "",
        item.modelId ?? "",
        item.baseUrl ?? "",
        item.protocol ?? "",
        item.credentialSource,
        String(item.modelCount),
      ].join("|"),
    )
    .join(";");
  return `${overviewRevision}::${rows}`;
}

export function buildCloneFieldPlans(
  source: TargetModelSnapshot | null,
  targetsById: ReadonlyMap<BatchSetupTargetId, TargetModelSnapshot>,
  items: readonly BatchProviderPreviewItem[],
  labelMap: Readonly<Record<BatchSetupTargetId, string>>,
): {
  readonly plans: readonly CloneTargetFieldPlan[];
  readonly hasLossyChanges: boolean;
} {
  const credentialStatus = describeCredentialReference(source);
  const plans: CloneTargetFieldPlan[] = items.map((item) => {
    const dest = targetsById.get(item.target) ?? null;
    const targetLabel = labelMap[item.target];
    const preserved: string[] = [
      "保留聊天记录、MCP、Skills、官方订阅登录及其他非模型手改字段",
    ];
    if (
      (item.target === "workbuddy" || item.target === "opencode") &&
      dest?.configured
    ) {
      preserved.push("保留目标端已有其他供应商/非冲突模型条目");
    }

    const converted: string[] = [];
    const dropped: string[] = [];
    const overwritten: string[] = [];

    const sourceProtocol = source?.protocol ?? null;
    const capability = cloneCapabilities.get(item.target);
    if (!capability) throw new Error("找不到目标软件，请刷新后重新选择");
    const destProtocol = capability.defaultProtocol;
    const protocolChanged =
      sourceProtocol !== null && sourceProtocol !== destProtocol;
    if (protocolChanged) {
      converted.push(
        `API 协议按目标适配：${formatProtocol(sourceProtocol)} → ${formatProtocol(destProtocol)}`,
      );
    }

    if (source?.baseUrl && source.baseUrl !== item.baseUrl) {
      converted.push(`服务地址已转换：${source.baseUrl} → ${item.baseUrl}`);
    }

    if (source?.modelId && source.modelId !== item.modelId) {
      converted.push(`目标模型 ID 已覆盖：${source.modelId} → ${item.modelId}`);
    }

    if (
      source &&
      source.modelCount > 1 &&
      capability.modelSelection === "primary"
    ) {
      dropped.push(
        `仅同步主模型 ${item.modelId}，来源其余 ${source.modelCount - 1} 个模型列表不会带入 ${targetLabel}`,
      );
    }

    if (source?.target === "codex" && item.target !== "codex") {
      dropped.push(
        `Codex 专属扩展项（生图扩展 / WebSocket 传输配置）不会迁移到 ${targetLabel}`,
      );
    }

    if (protocolChanged) {
      dropped.push(
        `跨协议转换（${formatProtocol(sourceProtocol)} → ${formatProtocol(destProtocol)}）可能存在协议专属参数差异，请核对转换后地址`,
      );
    }

    if (dest?.configured) {
      const priorSummary = [
        dest.modelId ? `模型 ${dest.modelId}` : null,
        dest.endpointHost ? `地址 ${dest.endpointHost}` : null,
      ]
        .filter(Boolean)
        .join(" · ");
      overwritten.push(
        `覆盖 ${targetLabel} 现有配置（${priorSummary || "已有第三方配置"}），写入前自动生成备份`,
      );
      if (dest.credentialSource === "oauth") {
        overwritten.push(
          "目标当前处于官方订阅模式，写入后活动配置将切换为第三方 API",
        );
      }
    } else {
      overwritten.push(
        `在 ${targetLabel} 新建模型配置项（无已有第三方配置被覆盖）`,
      );
    }

    const isLossy =
      dropped.length > 0 ||
      Boolean(dest?.configured) ||
      Boolean(item.warning) ||
      !item.ready;

    return {
      target: item.target,
      targetLabel,
      modelId: item.modelId,
      baseUrl: item.baseUrl,
      paths: item.paths,
      ready: item.ready,
      ...(item.warning ? { warning: item.warning } : {}),
      preserved,
      converted,
      dropped,
      overwritten,
      credentialStatus,
      isLossy,
    };
  });

  return {
    plans,
    hasLossyChanges: plans.some((plan) => plan.isLossy),
  };
}
