import {
  AGENT_DISPLAY_ORDER,
  directoryEntry,
  type AgentCatalogId,
} from "../../../shared/features/directory";
import {
  WORKBENCH_MEMORY_DIRECT_AGENT_ID,
  type MemoryOrigin,
  type WorkbenchMemoryError,
} from "../../../shared/features/workbench-memory";
import type {
  WorkbenchRulesError,
  WorkbenchRulesFilename,
} from "../../../shared/features/workbench-rules";

export interface MemoryAgentOption {
  readonly id: AgentCatalogId;
  readonly displayName: string;
  readonly direct: boolean;
  readonly checkboxLabel: string;
  readonly badgeLabel: string;
}

const ORDERED_MEMORY_AGENT_IDS: readonly AgentCatalogId[] = [
  WORKBENCH_MEMORY_DIRECT_AGENT_ID,
  ...AGENT_DISPLAY_ORDER.filter(
    (id) => id !== WORKBENCH_MEMORY_DIRECT_AGENT_ID,
  ),
];

export const MEMORY_AGENT_OPTIONS: readonly MemoryAgentOption[] =
  ORDERED_MEMORY_AGENT_IDS.map((id) => {
    const displayName = directoryEntry(id).displayName;
    const direct = id === WORKBENCH_MEMORY_DIRECT_AGENT_ID;
    return {
      id,
      displayName,
      direct,
      checkboxLabel: direct
        ? `${displayName}（当前直连）`
        : `${displayName}（接力/预留）`,
      badgeLabel: direct
        ? `${displayName}（直连）`
        : `${displayName}（接力/预留）`,
    };
  });

const AGENT_OPTION_MAP = new Map<AgentCatalogId, MemoryAgentOption>(
  MEMORY_AGENT_OPTIONS.map((option) => [option.id, option]),
);

export function getMemoryAgentOption(id: AgentCatalogId): MemoryAgentOption {
  const existing = AGENT_OPTION_MAP.get(id);
  if (existing) return existing;
  const displayName = directoryEntry(id).displayName;
  return {
    id,
    displayName,
    direct: id === WORKBENCH_MEMORY_DIRECT_AGENT_ID,
    checkboxLabel: `${displayName}（接力/预留）`,
    badgeLabel: `${displayName}（接力/预留）`,
  };
}

export type ExpiryPreset = "manual" | "7d" | "30d" | "90d" | "custom";

export const EXPIRY_PRESET_OPTIONS: ReadonlyArray<{
  readonly value: ExpiryPreset;
  readonly label: string;
}> = [
  { value: "manual", label: "人工管理（不过期）" },
  { value: "7d", label: "7 天后到期" },
  { value: "30d", label: "30 天后到期" },
  { value: "90d", label: "90 天后到期" },
  { value: "custom", label: "自定义到期日期" },
];

const DAY_MS = 24 * 60 * 60 * 1000;

export function resolveExpiryTimestampMs(
  preset: ExpiryPreset,
  customDate: string,
  nowMs: number = Date.now(),
):
  | { readonly ok: true; readonly value: number | null }
  | { readonly ok: false; readonly message: string } {
  switch (preset) {
    case "manual":
      return { ok: true, value: null };
    case "7d":
      return { ok: true, value: nowMs + 7 * DAY_MS };
    case "30d":
      return { ok: true, value: nowMs + 30 * DAY_MS };
    case "90d":
      return { ok: true, value: nowMs + 90 * DAY_MS };
    case "custom": {
      const match = /^(\d{4})-(\d{2})-(\d{2})$/.exec(customDate.trim());
      if (!match) {
        return { ok: false, message: "请选择有效的到期日期。" };
      }
      const year = Number(match[1]);
      const month = Number(match[2]);
      const day = Number(match[3]);
      const date = new Date(year, month - 1, day, 23, 59, 59, 999);
      const timestamp = date.getTime();
      if (
        !Number.isSafeInteger(timestamp) ||
        date.getFullYear() !== year ||
        date.getMonth() !== month - 1 ||
        date.getDate() !== day
      ) {
        return { ok: false, message: "请选择有效的到期日期。" };
      }
      if (timestamp <= nowMs) {
        return { ok: false, message: "到期日期必须晚于当前时间。" };
      }
      return { ok: true, value: timestamp };
    }
  }
}

export function formatMemoryTimestamp(ms: number): string {
  if (!Number.isSafeInteger(ms) || ms < 0) return "未知时间";
  return new Date(ms).toLocaleString("zh-CN", {
    year: "numeric",
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
  });
}

export function formatExpiryDate(ms: number): string {
  if (!Number.isSafeInteger(ms) || ms < 0) return "未知日期";
  return new Date(ms).toLocaleDateString("zh-CN", {
    year: "numeric",
    month: "2-digit",
    day: "2-digit",
  });
}

export function excerptUnicode(text: string, maxChars = 120): string {
  const chars = Array.from(text.trim());
  if (chars.length <= maxChars) return chars.join("");
  return `${chars.slice(0, maxChars).join("")}…`;
}

export interface MemoryOriginDisplay {
  readonly label: string;
  readonly tone: "neutral" | "accent";
  readonly filename: WorkbenchRulesFilename | null;
}

function detectRulesFilenameFromLocator(
  locator: string,
): WorkbenchRulesFilename | null {
  const hasAgents =
    /(?:^|[^A-Za-z0-9._-])AGENTS\.md(?:$|[^A-Za-z0-9._-])/i.test(locator);
  const hasClaude =
    /(?:^|[^A-Za-z0-9._-])CLAUDE\.md(?:$|[^A-Za-z0-9._-])/i.test(locator);
  if (hasAgents && !hasClaude) return "AGENTS.md";
  if (hasClaude && !hasAgents) return "CLAUDE.md";
  return null;
}

export function describeMemoryOrigin(
  origin: MemoryOrigin,
  locator: string,
): MemoryOriginDisplay {
  if (origin === "manual") {
    return { label: "手记", tone: "neutral", filename: null };
  }
  const filename = detectRulesFilenameFromLocator(locator);
  if (filename === "AGENTS.md") {
    return { label: "AGENTS.md 受管区段", tone: "accent", filename };
  }
  if (filename === "CLAUDE.md") {
    return { label: "CLAUDE.md 受管区段", tone: "accent", filename };
  }
  return { label: "规则文件受管区段", tone: "accent", filename: null };
}

export function describeRulesError(
  code: WorkbenchRulesError | null,
  operation: "preview" | "confirm",
): { readonly message: string; readonly requiresVerification: boolean } {
  if (operation === "preview") {
    switch (code) {
      case "unsafe_input":
        return {
          message: "请求参数无效，请重新读取项目记忆后再试。",
          requiresVerification: false,
        };
      case "not_eligible":
        return {
          message:
            "该条记忆当前不满足同步条件（需本项目内、未暂停、无到期且已授权对应软件）。",
          requiresVerification: false,
        };
      case "not_found":
        return {
          message: "未找到该条记忆或所选目录已不可用，请重新读取后再试。",
          requiresVerification: false,
        };
      case "stale":
        return {
          message: "项目记忆已有更新，请先重新读取核对后再发起预览。",
          requiresVerification: true,
        };
      case "expired":
        return {
          message: "预览已失效，请重新发起预览。",
          requiresVerification: false,
        };
      case "conflict":
        return {
          message: "规则文件存在冲突，请先整理并保存文件后再重新预览。",
          requiresVerification: false,
        };
      case "sensitive_content":
        return {
          message:
            "检测到疑似密钥、口令或敏感信息，已拦截显示，请先清理后再试。",
          requiresVerification: false,
        };
      case "too_long":
        return {
          message: "规则文件受管区段超出字数上限，请精简后再重新预览。",
          requiresVerification: false,
        };
      case "permission_denied":
        return {
          message: "没有读取所选文件夹或规则文件的权限，请检查权限后再试。",
          requiresVerification: false,
        };
      case "unsafe_path":
        return {
          message:
            "所选位置不符合安全要求（如符号链接或受限目录），请重新选择项目文件夹。",
          requiresVerification: false,
        };
      case "busy":
        return {
          message: "当前有另一项规则同步正在处理，请稍后再试。",
          requiresVerification: false,
        };
      case "unavailable":
        return {
          message: "规则文件同步功能暂不可用，请在桌面应用中重试。",
          requiresVerification: false,
        };
      case "storage":
        return {
          message: "读取所选文件夹中的规则文件失败，请检查文件状态后再试。",
          requiresVerification: false,
        };
      case "invalid_result":
        return {
          message: "返回的规则预览数据异常，已拦截显示，请重新发起预览。",
          requiresVerification: false,
        };
      case "pending_verification":
      case "failed":
      default:
        return {
          message: "无法生成规则文件同步预览，请稍后重试。",
          requiresVerification: false,
        };
    }
  }

  switch (code) {
    case "unsafe_input":
      return {
        message: "提交参数无效，已停止写入，请重新发起预览。",
        requiresVerification: false,
      };
    case "not_eligible":
      return {
        message: "该条记忆已不满足同步条件，已停止写入，请先重新读取核对。",
        requiresVerification: true,
      };
    case "not_found":
      return {
        message: "未找到对应预览或目标记录，请先重新读取核对，不会自动重发。",
        requiresVerification: true,
      };
    case "stale":
      return {
        message:
          "项目记忆或预览状态已过期，请先重新读取核对后再重新预览，不会自动重发。",
        requiresVerification: true,
      };
    case "expired":
      return {
        message: "本次预览已超时失效，请重新发起预览，不会自动重发。",
        requiresVerification: false,
      };
    case "conflict":
      return {
        message:
          "规则文件已被修改或存在冲突，已停止写入；请改好文件后重新读取并重新预览。",
        requiresVerification: true,
      };
    case "sensitive_content":
      return {
        message: "检测到疑似密钥、口令或敏感信息，已停止写入，请清理后再试。",
        requiresVerification: false,
      };
    case "too_long":
      return {
        message: "受管区段超出字数上限，已停止写入，请精简后再试。",
        requiresVerification: false,
      };
    case "permission_denied":
      return {
        message: "没有写入规则文件的权限，请检查文件权限后重新预览。",
        requiresVerification: false,
      };
    case "unsafe_path":
      return {
        message:
          "目标文件位置已变化或不符合安全要求，已停止写入，请重新选择目录预览。",
        requiresVerification: false,
      };
    case "busy":
      return {
        message:
          "当前有另一项规则同步正在处理，请先重新读取核对，不会自动重发。",
        requiresVerification: true,
      };
    case "unavailable":
      return {
        message:
          "规则同步服务暂不可用，无法确认本次操作是否已完成，请先重新读取核对，不会自动重发。",
        requiresVerification: true,
      };
    case "storage":
      return {
        message: "规则文件或本地记录写入异常，请先重新读取核对，不会自动重发。",
        requiresVerification: true,
      };
    case "pending_verification":
    case "invalid_result":
    case "failed":
    default:
      return {
        message:
          "无法确认本次规则同步是否已完成，请先重新读取核对，不会自动重发。",
        requiresVerification: true,
      };
  }
}

export function describeMemoryError(
  code: WorkbenchMemoryError | null,
  operation: "read" | "update",
): { readonly message: string; readonly requiresVerification: boolean } {
  if (operation === "read") {
    switch (code) {
      case "unsafe_input":
        return {
          message: "项目标识无效，无法读取记忆。",
          requiresVerification: false,
        };
      case "unavailable":
        return {
          message: "记忆服务暂不可用，请稍后重新读取。",
          requiresVerification: false,
        };
      default:
        return {
          message: "无法读取当前项目的记忆，请点击重新读取再试。",
          requiresVerification: false,
        };
    }
  }

  switch (code) {
    case "unsafe_input":
      return {
        message: "提交内容不符合要求，请检查后再试。",
        requiresVerification: false,
      };
    case "too_long":
      return {
        message: "内容超出字数上限，请精简后再试。",
        requiresVerification: false,
      };
    case "sensitive_content":
      return {
        message: "检测到疑似密钥、口令或敏感信息，请删除后再保存。",
        requiresVerification: false,
      };
    case "stale":
      return {
        message: "记忆状态已有更新，请先重新读取核对，不会自动重发。",
        requiresVerification: true,
      };
    case "not_found":
      return {
        message: "未找到该条记录，可能已被其他操作处理，请先重新读取核对。",
        requiresVerification: true,
      };
    case "invalid_subset":
      return {
        message:
          "授权软件必须严格少于当前范围且至少保留 1 个，请先重新读取核对。",
        requiresVerification: true,
      };
    case "unavailable":
      return {
        message: "记忆服务暂不可用，请先重新读取核对，不会自动重发。",
        requiresVerification: true,
      };
    case "storage":
      return {
        message: "本地记录写入失败，请先重新读取核对，不会自动重发。",
        requiresVerification: true,
      };
    case "pending_verification":
    case "invalid_result":
    case "failed":
    default:
      return {
        message: "无法确认本次更改是否已完成，请先重新读取核对，不会自动重发。",
        requiresVerification: true,
      };
  }
}
