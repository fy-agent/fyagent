import { useEffect, useRef, useState } from "react";

import type {
  SavedModelProbeCategory,
  SavedModelProbeResult,
} from "../../shared/features/models";
import {
  normalizeHttpOrigin,
  parseHeaderError,
} from "../../shared/features/provider-headers";
import { Button } from "../../shared/ui/Button";
import { Dialog } from "../../shared/ui/Dialog";
import type { DialogOriginRef } from "../../shared/ui/dialogOrigin";
import { Badge, InlineNotice } from "../../shared/ui/primitives";
import {
  describeHeaderError,
  isRowSensitive,
  type EditableHeaderRow,
} from "./customHeadersState";

const PROBE_CATEGORY_LABELS: Readonly<Record<SavedModelProbeCategory, string>> =
  {
    ok: "端点有效响应",
    remote_unauthorized: "凭据未通过",
    remote_forbidden: "访问被拒绝",
    invalid_key: "Key 无效",
    quota_exhausted: "额度不足",
    endpoint_or_model_mismatch: "模型或路径不匹配",
    network_unreachable: "网络异常",
  };

export interface CodexDraftProbeDialogProps {
  readonly originRef?: DialogOriginRef;
  readonly baseUrl: string;
  readonly modelId: string;
  readonly protocolLabel: string;
  readonly rows: readonly EditableHeaderRow[];
  readonly disabled: boolean;
  readonly resetVersion?: string | number;
  readonly onPrepare: () => boolean;
  readonly onProbe: () => Promise<SavedModelProbeResult>;
  readonly onHeaderError?: (error: {
    readonly code: string;
    readonly rowId?: string;
  }) => void;
}

export function CodexDraftProbeDialog({
  originRef,
  baseUrl,
  modelId,
  protocolLabel,
  rows,
  disabled,
  resetVersion,
  onPrepare,
  onProbe,
  onHeaderError,
}: CodexDraftProbeDialogProps) {
  const internalOriginRef = useRef<HTMLElement | null>(null);
  const effectiveOriginRef = originRef ?? internalOriginRef;
  const [open, setOpen] = useState(false);
  const [probing, setProbing] = useState(false);
  const [outcome, setOutcome] = useState<{
    readonly version: string | number | undefined;
    readonly result: SavedModelProbeResult | null;
    readonly errorTitle: string | null;
    readonly errorDescription: string | null;
  } | null>(null);
  const probeLockRef = useRef(false);
  const seqRef = useRef(0);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      seqRef.current += 1;
    };
  }, []);

  const visibleOutcome =
    outcome && outcome.version === resetVersion ? outcome : null;
  const normalizedOrigin = normalizeHttpOrigin(baseUrl);

  const handleOpen = () => {
    if (disabled || probing || probeLockRef.current) return;
    if (!onPrepare()) return;
    setOpen(true);
  };

  const handleClose = (nextOpen: boolean) => {
    if (probing) return;
    setOpen(nextOpen);
  };

  const handleConfirmProbe = async () => {
    if (disabled || probing || probeLockRef.current) return;
    if (!onPrepare()) return;
    probeLockRef.current = true;
    const seq = ++seqRef.current;
    const capturedVersion = resetVersion;
    setProbing(true);
    setOutcome(null);
    try {
      const result = await onProbe();
      if (!mountedRef.current || seqRef.current !== seq) return;
      setOutcome({
        version: capturedVersion,
        result,
        errorTitle: null,
        errorDescription: null,
      });
    } catch (cause) {
      if (!mountedRef.current || seqRef.current !== seq) return;
      const headerError = parseHeaderError(cause);
      if (headerError) {
        onHeaderError?.(headerError);
        const targetRow = headerError.rowId
          ? rows.find((item) => item.id === headerError.rowId)
          : undefined;
        const view = describeHeaderError(
          headerError,
          targetRow?.name.trim() || undefined,
        );
        setOutcome({
          version: capturedVersion,
          result: null,
          errorTitle: view.title,
          errorDescription: view.description,
        });
      } else {
        setOutcome({
          version: capturedVersion,
          result: null,
          errorTitle: "草稿试调失败",
          errorDescription:
            "请检查服务地址、凭据、模型 ID 及自定义请求头后重试。",
        });
      }
    } finally {
      if (seqRef.current === seq) {
        probeLockRef.current = false;
        if (mountedRef.current) setProbing(false);
      }
    }
  };

  return (
    <>
      <Button
        dialogOriginRef={effectiveOriginRef}
        disabled={disabled || probing}
        onClick={handleOpen}
      >
        {probing ? "试调中…" : "试调当前草稿"}
      </Button>
      <Dialog
        open={open}
        originRef={effectiveOriginRef}
        onOpenChange={handleClose}
        title="确认使用当前草稿发起试调"
        description="仅在您点击确认后发起 1 次临时连接请求，不会写入配置文件或保存凭据。"
        actions={
          <>
            <Button disabled={probing} onClick={() => handleClose(false)}>
              关闭
            </Button>
            <Button
              className="fy-control-button-primary"
              disabled={disabled || probing}
              onClick={() => void handleConfirmProbe()}
            >
              {probing ? "试调中…" : "确认发起试调"}
            </Button>
          </>
        }
      >
        <div className="fy-headers-probe-dialog">
          <dl className="fy-headers-probe-summary">
            <div>
              <dt>目标地址</dt>
              <dd>
                <code>{baseUrl.trim() || "未填写"}</code>
                {normalizedOrigin ? (
                  <span className="fy-models-muted">
                    {" "}
                    （源：{normalizedOrigin}）
                  </span>
                ) : null}
              </dd>
            </div>
            <div>
              <dt>协议与模型</dt>
              <dd>
                {protocolLabel} · <code>{modelId.trim() || "未填写"}</code>
              </dd>
            </div>
            <div>
              <dt>本次携带请求头</dt>
              <dd>
                {rows.length === 0 ? (
                  <span>无自定义请求头</span>
                ) : (
                  <ul className="fy-headers-probe-header-list">
                    {rows.map((row) => (
                      <li key={row.id}>
                        <code>{row.name.trim() || "未命名"}</code>
                        <Badge
                          tone={isRowSensitive(row) ? "warning" : "neutral"}
                        >
                          {row.sourceKind === "credential"
                            ? "已存凭据"
                            : row.sourceKind === "env"
                              ? `环境变量 ${row.variable.trim()}`
                              : isRowSensitive(row)
                                ? "敏感值（临时）"
                                : "直接填写"}
                        </Badge>
                      </li>
                    ))}
                  </ul>
                )}
              </dd>
            </div>
          </dl>

          <p className="fy-models-muted">
            试调请求可能产生少量模型用量；试调通过仅表示本次草稿可连通，不会自动保存配置。
          </p>

          {visibleOutcome?.result ? (
            <InlineNotice
              tone={
                visibleOutcome.result.ok &&
                visibleOutcome.result.category === "ok"
                  ? "info"
                  : "error"
              }
            >
              <div className="fy-models-save-feedback-body">
                <strong>
                  {PROBE_CATEGORY_LABELS[visibleOutcome.result.category]}
                  {visibleOutcome.result.latencyMs !== null
                    ? ` · ${String(visibleOutcome.result.latencyMs)}ms`
                    : ""}
                  {visibleOutcome.result.httpStatus !== null
                    ? ` (HTTP ${String(visibleOutcome.result.httpStatus)})`
                    : ""}
                </strong>
                <p>
                  {visibleOutcome.result.ok
                    ? "仅本次草稿试调，尚未保存配置。"
                    : visibleOutcome.result.message.trim() ||
                      "请核对地址、凭据与自定义请求头后重试。"}
                </p>
              </div>
            </InlineNotice>
          ) : null}

          {visibleOutcome?.errorTitle ? (
            <InlineNotice tone="error">
              <div className="fy-models-save-feedback-body">
                <strong>{visibleOutcome.errorTitle}</strong>
                {visibleOutcome.errorDescription ? (
                  <p>{visibleOutcome.errorDescription}</p>
                ) : null}
              </div>
            </InlineNotice>
          ) : null}
        </div>
      </Dialog>
    </>
  );
}
