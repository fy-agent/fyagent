import { useEffect, useRef, useState } from "react";

import { Button } from "../../ui/Button";
import { changePlanErrorCode } from "../change-plans-ui/changePlanErrors";
import { describeChangePlanCredentialError } from "../change-plans-ui/view-model";
import { useFeatures } from "../provider";
import type {
  BatchSetupTargetId,
  SavedModelProbeCategory,
  SavedModelProbeResult,
} from "../types";
import "./inline-model-probe.css";

const CATEGORY_SHORT_LABELS: Readonly<Record<SavedModelProbeCategory, string>> =
  {
    ok: "端点有效响应",
    remote_unauthorized: "凭据未通过",
    remote_forbidden: "访问被拒绝",
    invalid_key: "Key 无效",
    quota_exhausted: "额度不足",
    endpoint_or_model_mismatch: "模型/路径不匹配",
    network_unreachable: "网络异常",
  };

const CATEGORY_FALLBACK_MESSAGES: Readonly<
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

function formatInlineProbeFailureMessage(
  result: SavedModelProbeResult,
): string {
  const trimmed = result.message.trim().replace(/\s+/gu, " ");
  const httpPrefixMatch = /^HTTP\s+\d{3}\s*[:：-]?\s*(.*)$/iu.exec(trimmed);
  const detail = (httpPrefixMatch ? (httpPrefixMatch[1] ?? "") : trimmed)
    .trim()
    .replace(/[:：]+\s*$/u, "");
  if (
    result.category === "endpoint_or_model_mismatch" ||
    result.httpStatus === 404
  ) {
    const hint = CATEGORY_FALLBACK_MESSAGES.endpoint_or_model_mismatch;
    if (!detail) return hint;
    return /(地址|模型|协议)/u.test(detail) ? detail : `${detail} · ${hint}`;
  }
  return detail || CATEGORY_FALLBACK_MESSAGES[result.category];
}

function formatVerifiedAt(ms: number | null): string | null {
  if (typeof ms !== "number" || !Number.isFinite(ms)) return null;
  return new Intl.DateTimeFormat("zh-CN", {
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
    hour12: false,
  }).format(new Date(ms));
}

export interface InlineModelProbeButtonProps {
  target: BatchSetupTargetId;
  providerId?: string | null;
  modelId: string;
  configRevision?: string | number;
  disabled?: boolean;
}

interface ProbeViewState {
  scopeKey: string;
  phase: "idle" | "probing" | "done";
  result: SavedModelProbeResult | null;
  errorText: string | null;
}

export function InlineModelProbeButton({
  target,
  providerId,
  modelId,
  configRevision = "",
  disabled = false,
}: InlineModelProbeButtonProps) {
  const { ports } = useFeatures();
  const scopeKey = `${target}::${providerId ?? ""}::${modelId}::${configRevision}`;
  const [trackedScopeKey, setTrackedScopeKey] = useState(scopeKey);
  const [state, setState] = useState<ProbeViewState>({
    scopeKey,
    phase: "idle",
    result: null,
    errorText: null,
  });
  if (trackedScopeKey !== scopeKey) {
    setTrackedScopeKey(scopeKey);
    setState({
      scopeKey,
      phase: "idle",
      result: null,
      errorText: null,
    });
  }
  const mountedRef = useRef(true);
  const requestSeqRef = useRef(0);
  const scopeKeyRef = useRef(scopeKey);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  useEffect(() => {
    scopeKeyRef.current = scopeKey;
    requestSeqRef.current += 1;
  }, [scopeKey]);

  const current: ProbeViewState =
    state.scopeKey === scopeKey
      ? state
      : { scopeKey, phase: "idle", result: null, errorText: null };

  const handleProbe = async () => {
    if (disabled || current.phase === "probing") return;
    const reqScopeKey = scopeKey;
    const seq = requestSeqRef.current + 1;
    requestSeqRef.current = seq;
    setState({
      scopeKey: reqScopeKey,
      phase: "probing",
      result: null,
      errorText: null,
    });
    try {
      const result = await ports.providers.probeSavedModel({
        target,
        ...(providerId ? { providerId } : {}),
        modelId,
      });
      if (
        !mountedRef.current ||
        requestSeqRef.current !== seq ||
        scopeKeyRef.current !== reqScopeKey
      ) {
        return;
      }
      setState({
        scopeKey: reqScopeKey,
        phase: "done",
        result,
        errorText: null,
      });
    } catch (error) {
      if (
        !mountedRef.current ||
        requestSeqRef.current !== seq ||
        scopeKeyRef.current !== reqScopeKey
      ) {
        return;
      }
      const credentialError = describeChangePlanCredentialError(
        changePlanErrorCode(error),
      );
      const message =
        credentialError?.description ??
        (error instanceof Error && error.message.trim()
          ? error.message.trim()
          : "无法读取已保存凭据或发起测试");
      setState({
        scopeKey: reqScopeKey,
        phase: "done",
        result: null,
        errorText: message,
      });
    }
  };

  const verifiedAtLabel = formatVerifiedAt(
    current.result?.verifiedAtMs ?? null,
  );
  const okTitle = current.result
    ? [
        current.result.message,
        verifiedAtLabel ? `上次核验 ${verifiedAtLabel}` : null,
        "请在目标软件中检查模型是否可用",
      ]
        .filter(Boolean)
        .join(" · ")
    : undefined;

  return (
    <span className="fy-inline-probe" data-testid="inline-model-probe">
      <Button
        className="fy-inline-probe-trigger"
        disabled={disabled || current.phase === "probing"}
        aria-label={`测试模型 ${modelId} 连通性`}
        onClick={(event) => {
          event.stopPropagation();
          void handleProbe();
        }}
      >
        {current.phase === "probing" ? "测速中…" : "测速"}
      </Button>
      {current.phase === "done" && current.result ? (
        current.result.ok &&
        current.result.category === "ok" &&
        current.result.verificationStage === "endpoint_verified" ? (
          <span
            className="fy-inline-probe-pill fy-inline-probe-ok"
            role="status"
            data-probe-category={current.result.category}
            data-verification-stage={current.result.verificationStage}
            title={okTitle}
          >
            ✓ {CATEGORY_SHORT_LABELS.ok}
            {current.result.latencyMs !== null
              ? ` · ${current.result.latencyMs}ms`
              : ""}
          </span>
        ) : (
          (() => {
            const failureDetail = formatInlineProbeFailureMessage(
              current.result,
            );
            return (
              <span
                className="fy-inline-probe-pill fy-inline-probe-error"
                role="status"
                data-probe-category={current.result.category}
                data-verification-stage={current.result.verificationStage}
                title={
                  verifiedAtLabel
                    ? `${failureDetail} · 上次核验 ${verifiedAtLabel}`
                    : failureDetail
                }
              >
                {CATEGORY_SHORT_LABELS[current.result.category]}
                {current.result.httpStatus !== null
                  ? ` (${current.result.httpStatus})`
                  : ""}{" "}
                · {failureDetail}
              </span>
            );
          })()
        )
      ) : null}
      {current.phase === "done" && current.errorText ? (
        <span
          className="fy-inline-probe-pill fy-inline-probe-error"
          role="status"
          title={current.errorText}
        >
          测试失败 · {current.errorText}
        </span>
      ) : null}
    </span>
  );
}
