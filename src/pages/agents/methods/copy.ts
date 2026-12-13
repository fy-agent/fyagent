import {
  extractWorkbenchMethodsErrorCode,
  type WorkbenchMethodReuseStats,
  type WorkbenchMethodsError,
} from "../../../shared/features/workbench-methods";

export const METHODS_ERROR_MESSAGES: Record<WorkbenchMethodsError, string> = {
  invalid: "内容格式不符合要求，请检查标题、步骤、检查项与变量占位符。",
  unsafe_input: "输入包含不支持的字符或无效参数，请检查后重试。",
  too_long: "内容超出长度限制，请精简后再试。",
  unsafe: "检测到疑似敏感信息或隐私路径，未保存或导出。请移除后再试。",
  sensitive_content: "检测到疑似敏感信息，请移除密钥、口令或隐私资料后再试。",
  stale: "本机内容已更新，请先刷新核对最新版本后再操作。",
  not_found: "未找到对应的方法或历史版本，请刷新后重试。",
  expired: "当前预览已过期，请重新生成预览后再继续。",
  unavailable: "暂时无法完成本次预览，请稍后重试。",
  storage: "无法读取或写入本机工作方法，请检查存储后重试。",
  pending_verification:
    "本次操作结果不明确，已暂停后续写入以避免重复修改。请先重新核对本机内容。",
  invalid_result: "返回的数据不完整，请重新核对本机内容后再试。",
  failed: "本次操作未完成，请稍后重试。",
};

export function formatMethodsError(
  error: unknown,
  fallback: WorkbenchMethodsError = "failed",
): string {
  const code = extractWorkbenchMethodsErrorCode(error) ?? fallback;
  return METHODS_ERROR_MESSAGES[code];
}

export function isUncertainOutcomeError(code: WorkbenchMethodsError | null) {
  return (
    code === null ||
    code === "pending_verification" ||
    code === "stale" ||
    code === "storage" ||
    code === "invalid_result"
  );
}

export function formatRevisionTime(createdAtMs: number): string {
  const date = new Date(createdAtMs);
  if (Number.isNaN(date.getTime())) {
    return "时间未知";
  }
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${String(date.getFullYear())}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

export function describeReuseStats(reuse: WorkbenchMethodReuseStats): {
  readonly summary: string;
  readonly guidance: string;
} {
  if (reuse.rate === null) {
    return {
      summary: "7 日复用统计：暂无满 7 天样本",
      guidance: "先围绕常用场景沉淀少量方法，暂缓批量扩充模板。",
    };
  }
  const percent = reuse.rate === 1 ? "100%" : "0%";
  if (reuse.pauseTemplateExpansion) {
    return {
      summary: `7 日复用统计：${String(reuse.reusedUsers)} / ${String(reuse.eligibleUsers)}（${percent}）`,
      guidance:
        "首个方法在 7 日内未再次复用，建议先打磨现有方法，暂缓扩充模板。",
    };
  }
  return {
    summary: `7 日复用统计：${String(reuse.reusedUsers)} / ${String(reuse.eligibleUsers)}（${percent}）`,
    guidance: "首个方法已在 7 日内复用，可按需继续补充常用工作方法。",
  };
}
