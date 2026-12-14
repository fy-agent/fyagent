import type {
  ToolCatalogBudgetLine,
  ToolCatalogResponse,
  ToolCatalogSourceKind,
  ToolCatalogState,
  ToolCatalogUnknownReason,
} from "../../../shared/features/tool-catalog";

export type BadgeTone = "neutral" | "accent" | "warning" | "ok" | "danger";
export type NoticeTone = "info" | "warning" | "error";

export const SOURCE_KIND_LABELS: Readonly<
  Record<ToolCatalogSourceKind, string>
> = {
  stdio: "本地命令行",
  http: "HTTP 传输",
  sse: "SSE 事件流",
  unknown: "未知",
};

export const STATE_META: Readonly<
  Record<ToolCatalogState, { label: string; tone: BadgeTone }>
> = {
  verified: { label: "已核实", tone: "ok" },
  unverified: { label: "未核实", tone: "neutral" },
  expired: { label: "已过期", tone: "warning" },
  source_changed: { label: "来源已改变", tone: "danger" },
  schema_changed: { label: "定义已改变", tone: "danger" },
  unknown: { label: "状态未知", tone: "warning" },
};

export const INVALIDATION_NOTICES: Readonly<
  Partial<Record<ToolCatalogState, { tone: NoticeTone; text: string }>>
> = {
  expired: {
    tone: "warning",
    text: "上次目录核实结果已过期，旧批准不能沿用。请重新检查工具目录后再决定是否继续。",
  },
  source_changed: {
    tone: "error",
    text: "服务来源已改变，旧批准不能沿用。请重新核实工具目录与预算。",
  },
  schema_changed: {
    tone: "error",
    text: "工具定义已改变，旧批准不能沿用。请重新核对工具数量与预算。",
  },
};

export const UNKNOWN_REASON_MESSAGES: Readonly<
  Record<ToolCatalogUnknownReason, string>
> = {
  approval_required: "需要先显式确认本次检查，目前无法核实工具目录。",
  approval_changed: "服务来源已变化，旧批准不能沿用，目前无法核实工具目录。",
  unsupported_source: "当前来源不支持目录检查，无法核实工具目录。",
  unavailable:
    "未能连接到该服务，目前无法核实工具目录。请确认服务已启动后重试。",
  timeout: "等待服务响应超时，目前无法核实工具目录。请稍后重试。",
  limit_exceeded: "目录体积或分页超出检查上限，无法核实工具目录。",
  invalid_response: "服务返回的数据不符合目录规范，无法核实工具目录。",
  repeated_cursor: "分页游标重复，无法完整核实工具目录。",
};

export const ESTIMATION_NOTE =
  "按完整目录的 UTF-8 字节保守估算，实际计费以服务为准。项目和全局均按本机已分配的服务加上当前目录估算，每个服务计一次。缺少核实结果时显示未知。达到 80% 提醒，达到 100% 需另行确认。";

export const BOUNDARY_NOTE =
  "仅允许在确认后申请一次只读连接并列出目录，不能执行任何工具，不附带本机环境或认证信息。此处未验证第三方软件自主读取和执行工具的边界。";

export const READ_FAILURE_MESSAGE = "无法读取本地工具目录状态，请稍后重试。";

export const PROBE_FAILURE_MESSAGE =
  "本次工具目录检查未完成，授权可能已失效或服务未响应。请重新读取状态后再试。";

export const MISSING_TOKEN_MESSAGE =
  "本次检查许可已失效，请重新读取状态后再检查工具目录。";

const NUMBER_FORMATTER = new Intl.NumberFormat("en-US");
const TIME_FORMATTER = new Intl.DateTimeFormat("zh-CN", {
  year: "numeric",
  month: "2-digit",
  day: "2-digit",
  hour: "2-digit",
  minute: "2-digit",
  second: "2-digit",
  hour12: false,
});

export function formatCount(value: number): string {
  return NUMBER_FORMATTER.format(value);
}

export function formatVerifiedAt(response: ToolCatalogResponse): string {
  if (response.state === "unknown") {
    return "未知";
  }
  if (response.report !== null && response.report.verifiedAt > 0) {
    const verifiedDate = new Date(response.report.verifiedAt);
    if (!Number.isNaN(verifiedDate.getTime())) {
      return TIME_FORMATTER.format(verifiedDate);
    }
  }
  return response.state === "unverified" ? "未核实" : "未知";
}

export function formatPagination(response: ToolCatalogResponse): string {
  if (response.report === null) return "未知";
  if (response.state === "expired" || response.state === "source_changed") {
    return "已失效";
  }
  if (response.state === "unknown") {
    return response.report.unknownReason === null ? "未知" : "不完整";
  }
  if (
    response.report.paginationComplete &&
    response.report.unknownReason === null
  ) {
    return "完整";
  }
  return "不完整";
}

export function formatToolCount(response: ToolCatalogResponse): string {
  if (
    response.report === null ||
    response.state === "expired" ||
    response.state === "source_changed" ||
    response.state === "unknown" ||
    response.budget.single === null ||
    !response.report.paginationComplete ||
    response.report.unknownReason !== null ||
    response.report.toolCount === null
  ) {
    return "未知";
  }
  return `${formatCount(response.report.toolCount)} 个`;
}

export function formatSingleTokens(response: ToolCatalogResponse): string {
  if (
    response.state === "expired" ||
    response.state === "source_changed" ||
    response.state === "unknown" ||
    response.budget.single === null
  ) {
    return "未知";
  }
  return `${formatCount(response.budget.single)} Token`;
}

export function formatBudgetLine(line: ToolCatalogBudgetLine): {
  text: string;
  badgeLabel: string;
  badgeTone: BadgeTone;
} {
  if (
    line.status === "unknown" ||
    line.estimatedTokens === null ||
    line.limit === 0
  ) {
    return {
      text:
        line.limit > 0
          ? `未知（上限 ${formatCount(line.limit)} Token）`
          : "未知",
      badgeLabel: "未知",
      badgeTone: "warning",
    };
  }

  const percent = Math.floor((line.estimatedTokens * 100) / line.limit);
  const text = `${formatCount(line.estimatedTokens)} / ${formatCount(line.limit)} Token（${percent}%）`;

  switch (line.status) {
    case "within":
      return { text, badgeLabel: "正常", badgeTone: "ok" };
    case "warning":
      return { text, badgeLabel: "80% 提醒", badgeTone: "warning" };
    case "requires_confirmation":
      return { text, badgeLabel: "100% 需另行确认", badgeTone: "danger" };
  }
}

export function hasUnknownBudget(response: ToolCatalogResponse): boolean {
  return (
    response.state === "unknown" ||
    response.budget.single === null ||
    response.budget.project.status === "unknown" ||
    response.budget.project.estimatedTokens === null ||
    response.budget.global.status === "unknown" ||
    response.budget.global.estimatedTokens === null
  );
}

export function getBudgetThresholdNotice(
  response: ToolCatalogResponse,
): { tone: NoticeTone; text: string } | null {
  const { project, global } = response.budget;
  if (
    project.status === "requires_confirmation" ||
    global.status === "requires_confirmation"
  ) {
    return {
      tone: "error",
      text: "预算已达到 100% 上限，继续启用或扩展前需另行确认。",
    };
  }
  if (project.status === "warning" || global.status === "warning") {
    return {
      tone: "warning",
      text: "预算已达到 80% 提醒阈值，建议精简不必要的工具目录。",
    };
  }
  return null;
}

export function isApprovalInvalidatedState(state: ToolCatalogState): boolean {
  return (
    state === "expired" ||
    state === "source_changed" ||
    state === "schema_changed"
  );
}
