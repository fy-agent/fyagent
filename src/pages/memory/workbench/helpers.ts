import {
  AGENT_DISPLAY_ORDER,
  directoryEntry,
  type AgentCatalogId,
} from "../../../shared/features/directory";
import {
  WORKBENCH_MEMORY_DIRECT_AGENT_ID,
  type WorkbenchMemoryError,
} from "../../../shared/features/workbench-memory";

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
