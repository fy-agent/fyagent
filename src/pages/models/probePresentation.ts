import type {
  ModelProbeResult,
  SavedModelProbeCategory,
  SavedModelProbeResult,
} from "../../shared/features/models";

const SAVED_CATEGORY_FALLBACKS: Readonly<
  Record<SavedModelProbeCategory, string>
> = {
  ok: "端点有效响应",
  remote_unauthorized: "服务未接受当前凭据，请检查凭据后重试",
  remote_forbidden: "服务拒绝访问，请检查账号或模型权限",
  invalid_key: "API Key 无效或已过期",
  quota_exhausted: "账户额度不足，请检查余额或套餐",
  endpoint_or_model_mismatch:
    "请同时核对接口地址（Base URL）、模型 ID 与 API 协议是否匹配该服务商要求",
  network_unreachable: "网络请求失败，请检查地址与网络状态",
};

function sanitizeProbeMessage(rawMessage: string): {
  readonly statusPrefix: number | null;
  readonly detail: string;
} {
  const trimmed = rawMessage.trim().replace(/\s+/gu, " ");
  if (!trimmed) return { statusPrefix: null, detail: "" };

  const httpPrefixMatch = /^HTTP\s+(\d{3})\s*[:：-]?\s*(.*)$/iu.exec(trimmed);
  if (httpPrefixMatch) {
    const code = Number(httpPrefixMatch[1]);
    const detail = (httpPrefixMatch[2] ?? "").trim().replace(/[:：]+\s*$/u, "");
    return {
      statusPrefix: Number.isInteger(code) ? code : null,
      detail,
    };
  }

  return {
    statusPrefix: null,
    detail: trimmed.replace(/[:：]+\s*$/u, ""),
  };
}

export function formatProbeErrorSummary(
  result: Pick<ModelProbeResult, "message" | "httpStatus">,
): string {
  const { statusPrefix, detail } = sanitizeProbeMessage(result.message);
  const status = result.httpStatus ?? statusPrefix;

  if (status === 404) {
    const detailSegment = detail ? `：${detail}` : "（上游未返回错误详情）";
    return `HTTP 404${detailSegment}。请同时核对接口地址（Base URL）、模型 ID 与 API 协议是否匹配该服务商要求。`;
  }

  if (status === 401) {
    const detailSegment = detail ? `：${detail}` : "（服务未接受当前凭据）";
    return `HTTP 401${detailSegment}。请检查凭据状态与接口地址后重试。`;
  }

  if (status === 403) {
    const detailSegment = detail ? `：${detail}` : "（服务拒绝访问）";
    return `HTTP 403${detailSegment}。请检查账号或当前模型访问权限。`;
  }

  if (status !== null) {
    return detail
      ? `HTTP ${status}：${detail}。请核对接口地址、模型 ID、API 协议及凭据状态后重试。`
      : `HTTP ${status}（上游未返回错误详情）。请核对接口地址、模型 ID、API 协议及凭据状态后重试。`;
  }

  return detail || "请检查接口地址、凭据、模型 ID 与 API 协议后重试。";
}

export function formatSavedProbeFailureMessage(
  result: Pick<SavedModelProbeResult, "category" | "httpStatus" | "message">,
): string {
  const { statusPrefix, detail } = sanitizeProbeMessage(result.message);
  const status = result.httpStatus ?? statusPrefix;

  if (result.category === "endpoint_or_model_mismatch" || status === 404) {
    const hint = SAVED_CATEGORY_FALLBACKS.endpoint_or_model_mismatch;
    if (!detail) return hint;
    if (/(地址|模型|协议)/u.test(detail)) return detail;
    return `${detail} · ${hint}`;
  }

  if (detail) {
    return detail;
  }

  return SAVED_CATEGORY_FALLBACKS[result.category];
}
