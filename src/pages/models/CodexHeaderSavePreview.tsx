import { useId, useRef, useState } from "react";

import type { ChangePlan } from "../../shared/features/change-plans";
import { ChangePlanReceipts } from "../../shared/features/change-plans-ui/ChangePlanReceipts";
import { FileWriteDisclosure } from "../../shared/features/controls/FileWriteDisclosure";
import type { FileWriteTarget } from "../../shared/features/file-writes";
import type {
  HeaderApply,
  HeaderDraft,
  HeaderError,
  HeaderPreview,
} from "../../shared/features/provider-headers";
import { Button } from "../../shared/ui/Button";
import { Badge, Checkbox, InlineNotice } from "../../shared/ui/primitives";
import { createUuidV4Lower, describeHeaderError } from "./customHeadersState";

export interface CodexHeaderSavePreviewProps {
  readonly plan: ChangePlan;
  readonly preview: HeaderPreview;
  readonly draft: HeaderDraft;
  readonly writeTargets?: readonly FileWriteTarget[];
  readonly busy: boolean;
  readonly actionsDisabled?: boolean;
  readonly error: HeaderError | null;
  readonly onConfirm: (approval: HeaderApply) => void | Promise<void>;
  readonly onRefresh: () => void;
  readonly onRecheckUnknown: () => void;
  readonly onDismiss: () => void;
}

export function CodexHeaderSavePreview({
  plan,
  preview,
  draft,
  writeTargets,
  busy,
  actionsDisabled = false,
  error,
  onConfirm,
  onRefresh,
  onRecheckUnknown,
  onDismiss,
}: CodexHeaderSavePreviewProps) {
  const id = useId();
  const [mountedAtMs] = useState(() => Date.now());
  const [confirmedPlaintextIds, setConfirmedPlaintextIds] = useState<
    ReadonlySet<string>
  >(() => new Set());
  const [redirectConfirmed, setRedirectConfirmed] = useState(false);
  const confirmLockRef = useRef(false);
  const operationIdRef = useRef<string | null>(null);

  const allPlaintextConfirmed = preview.plaintext.every((item) =>
    confirmedPlaintextIds.has(item.id),
  );
  const redirectReady = !preview.externalRedirectRisk || redirectConfirmed;
  const expired = plan.expiresAt * 1000 <= mountedAtMs;
  const errorRowName = error?.rowId
    ? draft.rules.find((rule) => rule.id === error.rowId)?.name
    : undefined;
  const errorView = error ? describeHeaderError(error, errorRowName) : null;
  const needsRefresh =
    expired ||
    plan.status !== "ready" ||
    errorView?.action === "refresh_preview";
  const isUnknownOutcome = errorView?.action === "recheck_state";

  const canConfirm =
    !busy &&
    !actionsDisabled &&
    !needsRefresh &&
    !isUnknownOutcome &&
    allPlaintextConfirmed &&
    redirectReady;

  const missingConfirmationHint = !allPlaintextConfirmed
    ? "请先逐项勾选确认下方需写入 config.toml 的敏感请求头。"
    : !redirectReady
      ? "请先勾选确认已了解跨域转发风险。"
      : null;

  const togglePlaintext = (rowId: string, checked: boolean) => {
    setConfirmedPlaintextIds((current) => {
      const next = new Set(current);
      if (checked) next.add(rowId);
      else next.delete(rowId);
      return next;
    });
  };

  const handleConfirm = () => {
    if (!canConfirm || confirmLockRef.current) return;
    confirmLockRef.current = true;
    operationIdRef.current ??= createUuidV4Lower();
    const maybePromise = onConfirm({
      operationId: operationIdRef.current,
      previewId: preview.previewId,
      draft,
      plaintextConfirmedIds: preview.plaintext
        .map((item) => item.id)
        .filter((rowId) => confirmedPlaintextIds.has(rowId)),
      externalRedirectRiskConfirmed: preview.externalRedirectRisk
        ? redirectConfirmed
        : false,
    });
    if (
      maybePromise !== undefined &&
      typeof maybePromise.finally === "function"
    ) {
      void maybePromise.finally(() => {
        confirmLockRef.current = false;
      });
    } else {
      queueMicrotask(() => {
        confirmLockRef.current = false;
      });
    }
  };

  return (
    <section
      className="fy-models-section fy-header-preview"
      aria-labelledby={`${id}-title`}
      aria-busy={busy}
      data-testid="codex-header-save-preview"
    >
      <header className="fy-header-preview-head">
        <div>
          <h3 id={`${id}-title`}>预览自定义请求头并确认保存</h3>
          <p className="fy-models-muted">
            目标软件：<strong>Codex</strong> · 配置文件类型：
            <code>{preview.file}</code> · 生效地址：
            <code>{preview.origin}</code>
          </p>
        </div>
        <Badge
          tone={
            isUnknownOutcome || needsRefresh
              ? "warning"
              : preview.plaintext.length > 0 || preview.externalRedirectRisk
                ? "warning"
                : "accent"
          }
        >
          {isUnknownOutcome
            ? "待重新检查"
            : needsRefresh
              ? "需刷新预览"
              : "待确认"}
        </Badge>
      </header>

      {writeTargets && writeTargets.length > 0 ? (
        <div className="fy-header-preview-block">
          <h4>涉及文件</h4>
          <FileWriteDisclosure targets={writeTargets} />
        </div>
      ) : null}

      <div className="fy-header-preview-diff" aria-label="自定义请求头变更摘要">
        <div className="fy-header-preview-group">
          <h4>新增（{preview.added.length}）</h4>
          {preview.added.length > 0 ? (
            <ul>
              {preview.added.map((name) => (
                <li key={name}>
                  <code>{name}</code>
                </li>
              ))}
            </ul>
          ) : (
            <p className="fy-models-muted">无</p>
          )}
        </div>

        <div className="fy-header-preview-group">
          <h4>修改（{preview.changed.length}）</h4>
          {preview.changed.length > 0 ? (
            <ul>
              {preview.changed.map((name) => (
                <li key={name}>
                  <code>{name}</code>
                </li>
              ))}
            </ul>
          ) : (
            <p className="fy-models-muted">无</p>
          )}
        </div>

        <div className="fy-header-preview-group">
          <h4>删除（{preview.removed.length}）</h4>
          {preview.removed.length > 0 ? (
            <ul>
              {preview.removed.map((name) => (
                <li key={name}>
                  <code>{name}</code>
                </li>
              ))}
            </ul>
          ) : (
            <p className="fy-models-muted">无</p>
          )}
        </div>

        <div className="fy-header-preview-group">
          <h4>保留的外部手写键（{preview.preserved.length}）</h4>
          {preview.preserved.length > 0 ? (
            <ul>
              {preview.preserved.map((name) => (
                <li key={name}>
                  <code>{name}</code>
                </li>
              ))}
            </ul>
          ) : (
            <p className="fy-models-muted">无外部手写键</p>
          )}
        </div>
      </div>

      {preview.plaintext.length > 0 ? (
        <div
          className="fy-header-preview-confirm"
          data-testid="header-plaintext-confirm"
        >
          <InlineNotice tone="warning">
            <div className="fy-models-save-feedback-body">
              <strong>
                Codex 需在 {preview.file} 中以明文写入{" "}
                {preview.plaintext.length} 项敏感请求头
              </strong>
              <p>
                预览不展示请求头明文值或秘密摘要。请逐项确认后再写入本机配置：
              </p>
            </div>
          </InlineNotice>
          <ul className="fy-header-plaintext-list">
            {preview.plaintext.map((item) => (
              <li key={item.id}>
                <label className="fy-models-checkbox-row fy-models-checkbox-row-inline">
                  <Checkbox
                    disabled={busy || isUnknownOutcome}
                    checked={confirmedPlaintextIds.has(item.id)}
                    label={`确认在 Codex ${preview.file} 中明文写入 ${item.name}`}
                    onCheckedChange={(checked) =>
                      togglePlaintext(item.id, checked)
                    }
                  />
                  <span>
                    Codex · <code>{preview.file}</code> ·{" "}
                    <strong>{item.name}</strong>
                  </span>
                </label>
              </li>
            ))}
          </ul>
        </div>
      ) : null}

      {preview.externalRedirectRisk ? (
        <div
          className="fy-header-preview-confirm"
          data-testid="header-redirect-risk-confirm"
        >
          <InlineNotice tone="warning">
            <div className="fy-models-save-feedback-body">
              <strong>外部客户端跨域跳转提示</strong>
              <p>
                Codex 客户端向 <code>{preview.origin}</code> 发请求时如遇到上游
                30x 跨域跳转，外部进程可能无法与 FyAgent
                试调客户端保持同等逐跳剥离能力，请确认信任该地址。
              </p>
            </div>
          </InlineNotice>
          <label className="fy-models-checkbox-row fy-models-checkbox-row-inline">
            <Checkbox
              disabled={busy || isUnknownOutcome}
              checked={redirectConfirmed}
              label="我已了解 Codex 跨域跳转转发风险并确认保存"
              onCheckedChange={setRedirectConfirmed}
            />
            <span>我已了解上述跨域转发风险，确认写入 Codex 配置</span>
          </label>
        </div>
      ) : null}

      {errorView ? (
        <InlineNotice tone={isUnknownOutcome ? "error" : "warning"}>
          <div className="fy-models-save-feedback-body">
            <strong>{errorView.title}</strong>
            <p>{errorView.description}</p>
          </div>
        </InlineNotice>
      ) : null}

      {missingConfirmationHint && !needsRefresh && !isUnknownOutcome ? (
        <p className="fy-models-muted">{missingConfirmationHint}</p>
      ) : null}

      <footer className="fy-models-actions">
        <Button disabled={busy} onClick={onDismiss}>
          返回修改草稿
        </Button>
        {error?.code === "unknown" ? (
          <ChangePlanReceipts
            active
            operation="codex_provider_upsert_and_switch"
            current={plan}
          />
        ) : null}
        {isUnknownOutcome ? (
          <Button
            className="fy-control-button-primary"
            disabled={busy}
            onClick={onRecheckUnknown}
          >
            重新读取当前状态
          </Button>
        ) : needsRefresh ? (
          <Button
            className="fy-control-button-primary"
            disabled={busy || actionsDisabled}
            onClick={onRefresh}
          >
            刷新预览
          </Button>
        ) : (
          <Button
            className="fy-control-button-primary"
            disabled={!canConfirm}
            onClick={handleConfirm}
          >
            {busy ? "正在保存…" : "确认并保存"}
          </Button>
        )}
      </footer>
    </section>
  );
}
