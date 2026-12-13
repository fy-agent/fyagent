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

const SENSITIVE_OR_RAW_ERROR_PATTERNS: readonly RegExp[] = [
  /\bsk-[A-Za-z0-9_-]{8,}\b/u,
  /\bBearer\s+\S+/iu,
  /\bAIza[0-9A-Za-z_-]{16,}\b/u,
  /\b(?:api[_-]?key|access[_-]?token|auth[_-]?token|secret|password)\s*[:=]\s*\S+/iu,
  /^(?:Error|TypeError|RangeError|SyntaxError|ReferenceError)\s*:/u,
  /panicked at|stack backtrace|\bat\s+\S+:\d+:\d+/iu,
];

function formatProtocol(protocol: ApiProtocol | null): string {
  if (!protocol) return "未指定";
  return API_PROTOCOL_LABELS[protocol];
}

export function sanitizeUrlForDisplay(rawUrl: string): string {
  const trimmed = rawUrl.trim();
  if (!trimmed) return "";
  try {
    const parsed = new URL(trimmed);
    const hadCredentials =
      parsed.username.length > 0 || parsed.password.length > 0;
    if (hadCredentials) {
      parsed.username = "";
      parsed.password = "";
    }
    let redactedQuery = false;
    for (const key of [...parsed.searchParams.keys()]) {
      if (/^(?:api[_-]?key|key|token|secret|auth)$/iu.test(key)) {
        parsed.searchParams.delete(key);
        redactedQuery = true;
      }
    }
    if (!hadCredentials && !redactedQuery) {
      return trimmed;
    }
    return parsed.toString().replace(/\/$/u, "");
  } catch {
    return trimmed.replace(/\/\/[^/@\s]+@/gu, "//");
  }
}

export function sanitizeDisplayWarning(
  raw: string | undefined,
): string | undefined {
  const trimmed = raw?.trim();
  if (!trimmed) return undefined;
  if (
    SENSITIVE_OR_RAW_ERROR_PATTERNS.some((pattern) => pattern.test(trimmed))
  ) {
    return "目标配置存在待处理提示，请检查配置文件权限与格式后再试。";
  }
  return trimmed;
}

/**
 * Mirrors `default_protocol_for_clone` in
 * `src-tauri/src/services/provider/model_overview.rs`:
 * - claude -> anthropic
 * - workbuddy / opencode / omp -> chat
 * - codex / grokbuild -> preserves chat when source is chat, otherwise responses
 */
export function resolveCloneProtocol(
  sourceProtocol: ApiProtocol | null,
  destTarget: BatchSetupTargetId,
): ApiProtocol {
  switch (destTarget) {
    case "claude":
      return "anthropic";
    case "workbuddy":
    case "opencode":
    case "omp":
      return "chat";
    case "codex":
    case "grokbuild":
      return sourceProtocol === "chat" ? "chat" : "responses";
  }
}

function describeCredentialReference(
  source: TargetModelSnapshot | null,
): string {
  if (!source) {
    return "凭据状态未知，请确认来源配置后再克隆。";
  }
  switch (source.credentialSource) {
    case "api_key":
      return "复用来源已保存的 API Key（由本地直接写入目标配置文件，界面不展示明文）。";
    case "env_or_command":
      return "来源使用环境变量或命令引用；若原生可解析出密钥则由本地写入目标配置文件（不保留原命令/变量引用），界面不展示明文。";
    case "oauth":
      return "来源为官方订阅登录，不会克隆 OAuth 凭据，请在账号与认证中单独配置。";
    case "none":
      return "来源未保存 API Key（无鉴权模式），不会写入明文密钥；若原生克隆要求可用 API Key 将拒绝写入。";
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
        item.providerName ?? "",
        item.modelId ?? "",
        item.baseUrl ?? "",
        item.endpointHost ?? "",
        item.protocol ?? "",
        item.credentialSource,
        String(item.modelCount),
        item.canCloneSource ? "1" : "0",
        item.canRotateKey ? "1" : "0",
      ].join("|"),
    )
    .join(";");
  return `${overviewRevision}::${rows}`;
}

export function computePreviewItemsDigest(
  items: readonly BatchProviderPreviewItem[],
): string {
  return items
    .map((item) =>
      [
        item.target,
        item.ready ? "1" : "0",
        item.modelId,
        sanitizeUrlForDisplay(item.baseUrl),
        item.paths.join(","),
        sanitizeDisplayWarning(item.warning) ?? "",
      ].join("|"),
    )
    .join(";");
}

export function describePreviewChanges(
  previousItems: readonly BatchProviderPreviewItem[],
  nextItems: readonly BatchProviderPreviewItem[],
  labelMap: Readonly<Record<BatchSetupTargetId, string>>,
  overviewChanged: boolean,
): string[] {
  const previousByTarget = new Map<
    BatchSetupTargetId,
    BatchProviderPreviewItem
  >(previousItems.map((item) => [item.target, item]));
  const changes: string[] = [];

  if (overviewChanged) {
    changes.push("来源或目标软件的当前配置状态较上次预览已变化");
  }

  for (const next of nextItems) {
    const label = labelMap[next.target];
    const prev = previousByTarget.get(next.target);
    if (!prev) {
      changes.push(`${label}：新增到本次重试预览范围`);
      continue;
    }
    if (prev.modelId !== next.modelId) {
      changes.push(`${label}：模型 ID 由 ${prev.modelId} 变为 ${next.modelId}`);
    }
    const prevUrl = sanitizeUrlForDisplay(prev.baseUrl);
    const nextUrl = sanitizeUrlForDisplay(next.baseUrl);
    if (prevUrl !== nextUrl) {
      changes.push(`${label}：服务地址由 ${prevUrl} 变为 ${nextUrl}`);
    }
    if (prev.paths.join("|") !== next.paths.join("|")) {
      changes.push(`${label}：受影响配置文件路径已变化`);
    }
    if (prev.ready !== next.ready) {
      changes.push(
        `${label}：就绪状态由 ${prev.ready ? "可写入" : "未就绪"} 变为 ${next.ready ? "可写入" : "未就绪"}`,
      );
    }
    const prevWarn = sanitizeDisplayWarning(prev.warning) ?? "";
    const nextWarn = sanitizeDisplayWarning(next.warning) ?? "";
    if (prevWarn !== nextWarn) {
      changes.push(
        nextWarn
          ? `${label}：提示已更新（${nextWarn}）`
          : `${label}：原预览提示已消除`,
      );
    }
  }

  return changes;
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
    const capability = cloneCapabilities.get(item.target);
    if (!capability) throw new Error("找不到目标软件，请刷新后重新选择");

    const sourceProtocol = source?.protocol ?? null;
    const destProtocol = resolveCloneProtocol(sourceProtocol, item.target);
    const grokChatRejectedByBackend =
      item.target === "grokbuild" && sourceProtocol === "chat";
    const protocolChanged =
      sourceProtocol !== null && sourceProtocol !== destProtocol;

    const preserved: string[] = [
      "保留聊天记录、MCP、Skills、官方订阅登录及其他非模型手改字段",
    ];
    if (
      (item.target === "workbuddy" ||
        item.target === "opencode" ||
        item.target === "omp") &&
      dest?.configured
    ) {
      preserved.push("保留目标端已有其他供应商/非冲突模型条目");
    }
    if (
      sourceProtocol !== null &&
      !protocolChanged &&
      !grokChatRejectedByBackend
    ) {
      preserved.push(`保留来源 API 协议：${formatProtocol(destProtocol)}`);
    }

    const converted: string[] = [];
    const dropped: string[] = [];
    const overwritten: string[] = [];

    if (protocolChanged) {
      converted.push(
        `API 协议按目标适配：${formatProtocol(sourceProtocol)} → ${formatProtocol(destProtocol)}`,
      );
    }

    const safeSourceUrl = source?.baseUrl
      ? sanitizeUrlForDisplay(source.baseUrl)
      : "";
    const safeItemUrl = sanitizeUrlForDisplay(item.baseUrl);
    if (source?.baseUrl && source.baseUrl !== item.baseUrl) {
      converted.push(`服务地址已转换：${safeSourceUrl} → ${safeItemUrl}`);
    }

    if (source?.modelId && source.modelId !== item.modelId) {
      converted.push(`目标模型 ID 已覆盖：${source.modelId} → ${item.modelId}`);
    }

    // Native `build_clone_specs` in `model_overview.rs` always passes `extra_model_ids: Vec::new()`,
    // so only a single primary model is written to ANY destination target (including list targets).
    if (source && source.modelCount > 1) {
      dropped.push(
        `原生克隆仅写入单个主模型 ${item.modelId}（不迁移附加模型列表），来源其余 ${source.modelCount - 1} 个模型不会带入 ${targetLabel}`,
      );
    }

    if (source?.target === "codex" && item.target !== "codex") {
      dropped.push(
        `Codex 专属扩展项（生图扩展 / WebSocket 传输配置）不会迁移到 ${targetLabel}`,
      );
    }

    if (source?.credentialSource === "env_or_command") {
      dropped.push(
        `来源环境变量/命令凭据引用方式不会原样迁移（目标端写入解析后的本地密钥值，不保留原环境变量或命令引用）`,
      );
    }

    if (grokChatRejectedByBackend) {
      dropped.push(
        "Grok Build 仅支持 OpenAI Responses，当前原生克隆对 Chat 来源仍按 OpenAI Chat Completions 提交，写入将被后端拒绝（不会自动转换为 Responses）",
      );
    } else if (protocolChanged) {
      dropped.push(
        `跨协议转换（${formatProtocol(sourceProtocol)} → ${formatProtocol(destProtocol)}）不会迁移原协议专属参数，请核对转换后地址与接口兼容性`,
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
        `覆盖 ${targetLabel} 现有配置（${priorSummary || "已有第三方配置"}），写入前自动生成备份；配置文件写入与读回一致不等于目标软件已真实采用，完成后请在目标软件中重启或新建会话验证`,
      );
      if (dest.credentialSource === "oauth") {
        overwritten.push(
          "目标当前处于官方订阅模式，写入后活动配置将切换为第三方 API",
        );
      }
    } else {
      overwritten.push(
        `在 ${targetLabel} 新建模型配置项（无已有第三方配置被覆盖）；配置文件写入与读回一致不等于目标软件已真实采用，完成后请在目标软件中重启或新建会话验证`,
      );
    }

    const sanitizedWarning = sanitizeDisplayWarning(item.warning);
    const effectiveWarning =
      sanitizedWarning ??
      (grokChatRejectedByBackend
        ? "Grok Build 仅支持 OpenAI Responses 协议，当前 Chat 来源克隆写入会被后端拒绝。"
        : undefined);

    const isLossy =
      dropped.length > 0 ||
      Boolean(dest?.configured) ||
      Boolean(effectiveWarning) ||
      !item.ready;

    return {
      target: item.target,
      targetLabel,
      modelId: item.modelId,
      baseUrl: safeItemUrl,
      paths: item.paths,
      ready: item.ready,
      ...(effectiveWarning ? { warning: effectiveWarning } : {}),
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
