const APP_LABELS: Readonly<Record<string, string>> = {
  codex: "Codex",
  claude: "Claude Code",
  "claude-code": "Claude Code",
  workbuddy: "WorkBuddy",
  opencode: "OpenCode",
  omp: "Oh My Pi (omp)",
  grokbuild: "Grok Build",
  qoderwork: "QoderWork CN",
  "trae-work": "TRAE Work CN",
  trae: "TRAE Work CN",
  gemini: "Gemini",
  hermes: "Hermes",
  openclaw: "OpenClaw",
};

export interface SnapshotActionMeta {
  label: string;
  tone: "accent" | "neutral";
}

const ACTION_META: Readonly<Record<string, SnapshotActionMeta>> = {
  model_switch: { label: "模型切换", tone: "accent" },
  model_save: { label: "模型保存", tone: "accent" },
  skill_batch_assign: { label: "Skills 批量分配", tone: "neutral" },
  skills_batch_assign: { label: "Skills 批量分配", tone: "neutral" },
  mcp_batch_assign: { label: "MCP 批量分配", tone: "neutral" },
};

export function formatSnapshotAppLabel(app: string): string {
  const key = app.trim().toLowerCase();
  return APP_LABELS[key] ?? app;
}

export function formatSnapshotActionLabel(
  actionType: string,
): SnapshotActionMeta {
  return ACTION_META[actionType] ?? { label: "配置变更", tone: "neutral" };
}

export function formatRelativeTime(
  iso: string,
  nowMs: number = Date.now(),
): string {
  const timestamp = Date.parse(iso);
  if (!Number.isFinite(timestamp)) return "时间未知";
  const diffSeconds = Math.max(0, Math.floor((nowMs - timestamp) / 1000));
  if (diffSeconds < 60) return "刚刚";
  const diffMinutes = Math.floor(diffSeconds / 60);
  if (diffMinutes < 60) return `${diffMinutes} 分钟前`;
  const diffHours = Math.floor(diffMinutes / 60);
  if (diffHours < 24) return `${diffHours} 小时前`;
  const diffDays = Math.floor(diffHours / 24);
  if (diffDays < 7) return `${diffDays} 天前`;
  return new Date(timestamp).toLocaleDateString("zh-CN");
}

export function formatFullTimestamp(iso: string): string {
  const timestamp = Date.parse(iso);
  if (!Number.isFinite(timestamp)) return "时间未知";
  return new Date(timestamp).toLocaleString("zh-CN", { hour12: false });
}

const SAFE_UNDO_MESSAGES = [
  "目标路径类型已变更或包含受保护凭证，无法自动撤销，请先检查目标文件",
  "上次中断的撤销已自动回滚，请核对当前配置后再决定是否重试",
  "找不到这条变更记录，请刷新历史列表",
  "撤销中断，请检查受影响的文件和当前配置",
  "无法安全撤销这次变更，请重新读取当前配置",
  "无法确定变更所属的工具",
  "未知变更类型，无法安全撤销",
  "应用状态不可用",
  "无法撤销变更",
] as const;

export function formatUndoErrorMessage(error: unknown): string {
  const raw =
    typeof error === "string"
      ? error
      : error instanceof Error
        ? error.message
        : "";
  const matched = SAFE_UNDO_MESSAGES.find((message) => raw.includes(message));
  return matched ?? "无法安全撤销这次变更，请刷新后检查当前配置";
}

export function formatAppliedSummary(summary: string): string {
  const trimmed = summary.trim();
  if (!trimmed) return "已应用配置变更";
  if (trimmed.startsWith("已应用：")) return trimmed;
  return `已应用：${trimmed}`;
}
