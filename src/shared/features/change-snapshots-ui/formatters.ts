import {
  isChangeSnapshotId,
  type ChangeSnapshotSummary,
} from "../change-snapshots";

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
  "mcp.upsert": { label: "MCP 保存", tone: "neutral" },
  "mcp.delete": { label: "MCP 删除", tone: "neutral" },
  "prompt.upsert": { label: "提示词保存", tone: "neutral" },
  "prompt.delete": { label: "提示词删除", tone: "neutral" },
  "prompt.enable": { label: "提示词启用", tone: "accent" },
};

export type SnapshotDomainKey =
  | "models"
  | "mcp"
  | "skills"
  | "prompts"
  | "other";

export const SNAPSHOT_DOMAIN_OPTIONS: ReadonlyArray<{
  readonly value: "all" | SnapshotDomainKey;
  readonly label: string;
}> = [
  { value: "all", label: "全部领域" },
  { value: "models", label: "模型配置" },
  { value: "mcp", label: "MCP" },
  { value: "skills", label: "Skills" },
  { value: "prompts", label: "提示词" },
  { value: "other", label: "其他变更" },
];

export function resolveSnapshotDomain(actionType: string): SnapshotDomainKey {
  const normalized = actionType.trim().toLowerCase();
  if (
    normalized === "model_switch" ||
    normalized === "model_save" ||
    normalized.startsWith("model_") ||
    normalized.startsWith("model.") ||
    normalized.startsWith("provider")
  ) {
    return "models";
  }
  if (normalized.startsWith("mcp.") || normalized.startsWith("mcp_")) {
    return "mcp";
  }
  if (
    normalized.startsWith("skill.") ||
    normalized.startsWith("skill_") ||
    normalized.startsWith("skills_")
  ) {
    return "skills";
  }
  if (normalized.startsWith("prompt.") || normalized.startsWith("prompt_")) {
    return "prompts";
  }
  return "other";
}

export type SnapshotStatusKey =
  | "undoable"
  | "undone"
  | "pending_review"
  | "unknown"
  | "interrupted_unrecovered"
  | "legacy_quarantined"
  | "not_undoable";

export interface SnapshotStatusMeta {
  readonly key: SnapshotStatusKey;
  readonly label: string;
  readonly tone: "neutral" | "accent" | "warning" | "ok" | "danger";
}

export const SNAPSHOT_STATUS_OPTIONS: ReadonlyArray<{
  readonly value: "all" | SnapshotStatusKey;
  readonly label: string;
}> = [
  { value: "all", label: "全部状态" },
  { value: "undoable", label: "可撤销" },
  { value: "undone", label: "已撤销" },
  { value: "pending_review", label: "待核对" },
  { value: "unknown", label: "结果未知" },
  { value: "interrupted_unrecovered", label: "中断未恢复" },
  { value: "legacy_quarantined", label: "旧版已隔离" },
  { value: "not_undoable", label: "不可撤销" },
];

export function resolveSnapshotStatus(
  item: ChangeSnapshotSummary,
): SnapshotStatusMeta {
  if (item.undoneAt !== null) {
    return { key: "undone", label: "已撤销", tone: "neutral" };
  }
  if (item.interrupted === true) {
    if (!item.canUndo && isChangeSnapshotId(item.snapshotId)) {
      return { key: "pending_review", label: "待核对", tone: "warning" };
    }
    return { key: "unknown", label: "结果未知", tone: "danger" };
  }
  if (item.canUndo) {
    return { key: "undoable", label: "可撤销", tone: "ok" };
  }
  if (item.summary.startsWith("操作中断，结果未知")) {
    return { key: "unknown", label: "结果未知", tone: "warning" };
  }
  if (item.summary.startsWith("操作中断，已保留恢复资料")) {
    return {
      key: "interrupted_unrecovered",
      label: "中断未恢复",
      tone: "danger",
    };
  }
  if (item.summary === "旧版变更已隔离，不能直接撤销") {
    return { key: "legacy_quarantined", label: "旧版已隔离", tone: "neutral" };
  }
  return { key: "not_undoable", label: "不可撤销", tone: "neutral" };
}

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
