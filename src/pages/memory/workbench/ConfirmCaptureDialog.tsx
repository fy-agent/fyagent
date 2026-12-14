import { useState } from "react";

import type { AgentCatalogId } from "../../../shared/features/directory";
import {
  WORKBENCH_MEMORY_DIRECT_AGENT_ID,
  WORKBENCH_MEMORY_MAX_RULE_KEY_CHARS,
  WORKBENCH_MEMORY_MAX_TEXT_CHARS,
  containsSuspectedSensitiveContent,
  countUnicodeChars,
  normalizeRuleKey,
  validateMemoryText,
  type Capture,
  type MemoryScope,
} from "../../../shared/features/workbench-memory";
import { Button } from "../../../shared/ui/Button";
import { Checkbox } from "../../../shared/ui/Checkbox";
import { Dialog } from "../../../shared/ui/Dialog";
import type { DialogOriginRef } from "../../../shared/ui/dialogOrigin";
import { InlineNotice, Input } from "../../../shared/ui/primitives";

import {
  EXPIRY_PRESET_OPTIONS,
  MEMORY_AGENT_OPTIONS,
  describeMemoryOrigin,
  resolveExpiryTimestampMs,
  type ExpiryPreset,
} from "./helpers";

export interface ConfirmCapturePayload {
  readonly id: string;
  readonly version: number;
  readonly text: string;
  readonly scope: MemoryScope;
  readonly allowedAgents: AgentCatalogId[];
  readonly expiresAtMs: number | null;
  readonly ruleKey: string | null;
}

interface ConfirmCaptureFormProps {
  readonly capture: Capture;
  readonly existingRuleKeys: ReadonlySet<string>;
  readonly pending: boolean;
  readonly serverError: string | null;
  readonly onCancel: () => void;
  readonly onConfirm: (payload: ConfirmCapturePayload) => void;
}

function ConfirmCaptureForm({
  capture,
  existingRuleKeys,
  pending,
  serverError,
  onCancel,
  onConfirm,
}: ConfirmCaptureFormProps) {
  const [text, setText] = useState(capture.text);
  const [scope, setScope] = useState<MemoryScope>("project");
  const [allowedAgents, setAllowedAgents] = useState<AgentCatalogId[]>([
    WORKBENCH_MEMORY_DIRECT_AGENT_ID,
  ]);
  const [ruleKeyInput, setRuleKeyInput] = useState("");
  const [expiryPreset, setExpiryPreset] = useState<ExpiryPreset>("manual");
  const [customDate, setCustomDate] = useState("");
  const [submitError, setSubmitError] = useState<string | null>(null);
  const originDisplay = describeMemoryOrigin(capture.origin, capture.locator);

  const textChars = countUnicodeChars(text);
  const textSensitive = containsSuspectedSensitiveContent(text);
  const textValidation = validateMemoryText(text);
  const trimmedRuleKey = ruleKeyInput.trim();
  const ruleKeyChars = countUnicodeChars(trimmedRuleKey);
  const ruleKeyValidation = normalizeRuleKey(ruleKeyInput);
  const hasDuplicateRuleKey =
    trimmedRuleKey.length > 0 && existingRuleKeys.has(trimmedRuleKey);
  const customDatePreview =
    expiryPreset === "custom"
      ? resolveExpiryTimestampMs("custom", customDate)
      : { ok: true as const, value: null };

  const textError =
    text.trim().length === 0
      ? "请输入记忆正文。"
      : textChars > WORKBENCH_MEMORY_MAX_TEXT_CHARS
        ? `正文不能超过 ${WORKBENCH_MEMORY_MAX_TEXT_CHARS} 个字符。`
        : textSensitive
          ? "检测到疑似密钥、口令或敏感信息，请先删除后再保存。"
          : !textValidation.ok
            ? "正文包含不受支持的字符，请检查后重试。"
            : null;

  const ruleKeyError = !ruleKeyValidation.ok
    ? ruleKeyValidation.error === "too_long"
      ? `规则键去空白后不能超过 ${WORKBENCH_MEMORY_MAX_RULE_KEY_CHARS} 个字符。`
      : ruleKeyValidation.error === "sensitive_content"
        ? "规则键包含疑似敏感信息，请修改后再试。"
        : "规则键格式无效，请不要包含换行。"
    : null;

  const agentsError =
    allowedAgents.length === 0 ? "请至少选择 1 个授权软件。" : null;

  const canSubmit =
    !pending &&
    textError === null &&
    ruleKeyError === null &&
    agentsError === null &&
    customDatePreview.ok;

  const toggleAgent = (agentId: AgentCatalogId, checked: boolean) => {
    setSubmitError(null);
    setAllowedAgents((current) => {
      if (checked) {
        return current.includes(agentId) ? current : [...current, agentId];
      }
      return current.filter((id) => id !== agentId);
    });
  };

  const handleSubmit = () => {
    setSubmitError(null);
    if (
      !textValidation.ok ||
      !ruleKeyValidation.ok ||
      allowedAgents.length === 0
    ) {
      return;
    }
    const expiry = resolveExpiryTimestampMs(expiryPreset, customDate);
    if (!expiry.ok) {
      setSubmitError(expiry.message);
      return;
    }
    const orderedAgents = MEMORY_AGENT_OPTIONS.map((item) => item.id).filter(
      (id) => allowedAgents.includes(id),
    );
    onConfirm({
      id: capture.id,
      version: capture.version,
      text: textValidation.value,
      scope,
      allowedAgents: orderedAgents,
      expiresAtMs: expiry.value,
      ruleKey: ruleKeyValidation.value,
    });
  };

  return (
    <form
      className="fy-wm-form"
      onSubmit={(event) => {
        event.preventDefault();
        if (canSubmit) handleSubmit();
      }}
    >
      <p className="fy-wm-meta">来源：{originDisplay.label}</p>
      <div className="fy-wm-field">
        <div className="fy-wm-field-header">
          <label htmlFor="wm-confirm-text" className="fy-wm-label">
            记忆正文
          </label>
          <span
            className={
              textChars > WORKBENCH_MEMORY_MAX_TEXT_CHARS
                ? "fy-wm-counter fy-wm-counter-over"
                : "fy-wm-counter"
            }
          >
            {textChars} / {WORKBENCH_MEMORY_MAX_TEXT_CHARS}
          </span>
        </div>
        <textarea
          id="wm-confirm-text"
          className="fy-control-textarea fy-wm-textarea"
          rows={4}
          value={text}
          disabled={pending}
          aria-invalid={textError !== null}
          onChange={(event) => {
            setText(event.target.value);
            setSubmitError(null);
          }}
        />
        {textError ? (
          <InlineNotice tone="error">{textError}</InlineNotice>
        ) : null}
      </div>

      <fieldset className="fy-wm-fieldset" disabled={pending}>
        <legend className="fy-wm-label">生效范围</legend>
        <div className="fy-wm-radio-group">
          <label className="fy-wm-choice">
            <input
              type="radio"
              name="wm-confirm-scope"
              value="project"
              checked={scope === "project"}
              onChange={() => setScope("project")}
            />
            <span>本项目</span>
          </label>
          <label className="fy-wm-choice">
            <input
              type="radio"
              name="wm-confirm-scope"
              value="personal"
              checked={scope === "personal"}
              onChange={() => setScope("personal")}
            />
            <span>个人通用</span>
          </label>
        </div>
        <p className="fy-wm-hint">
          {scope === "project"
            ? "默认仅在当前项目内生效。"
            : "个人通用记忆会跨项目生效，请确认不包含单个项目的私有信息。"}
        </p>
      </fieldset>

      <fieldset className="fy-wm-fieldset" disabled={pending}>
        <legend className="fy-wm-label">授权软件（多选，至少 1 项）</legend>
        <p className="fy-wm-hint">
          当前工作台仅直连
          Codex，其余软件为接力或预留范围，不会自动向外部软件发送。
        </p>
        <div className="fy-wm-agent-grid">
          {MEMORY_AGENT_OPTIONS.map((option) => (
            <label key={option.id} className="fy-wm-agent-option">
              <Checkbox
                checked={allowedAgents.includes(option.id)}
                disabled={pending}
                aria-label={option.checkboxLabel}
                onCheckedChange={(checked) => toggleAgent(option.id, checked)}
              />
              <span>{option.checkboxLabel}</span>
            </label>
          ))}
        </div>
        {agentsError ? (
          <InlineNotice tone="error">{agentsError}</InlineNotice>
        ) : null}
      </fieldset>

      <div className="fy-wm-field">
        <div className="fy-wm-field-header">
          <label htmlFor="wm-confirm-rule-key" className="fy-wm-label">
            规则键（可选）
          </label>
          {trimmedRuleKey.length > 0 ? (
            <span
              className={
                ruleKeyChars > WORKBENCH_MEMORY_MAX_RULE_KEY_CHARS
                  ? "fy-wm-counter fy-wm-counter-over"
                  : "fy-wm-counter"
              }
            >
              {ruleKeyChars} / {WORKBENCH_MEMORY_MAX_RULE_KEY_CHARS}
            </span>
          ) : null}
        </div>
        <Input
          id="wm-confirm-rule-key"
          type="text"
          value={ruleKeyInput}
          disabled={pending}
          placeholder="例如：回复风格、代码规范（支持中文，留空不设）"
          aria-invalid={ruleKeyError !== null}
          onChange={(event) => {
            setRuleKeyInput(event.target.value);
            setSubmitError(null);
          }}
        />
        {ruleKeyError ? (
          <InlineNotice tone="error">{ruleKeyError}</InlineNotice>
        ) : hasDuplicateRuleKey ? (
          <InlineNotice tone="warning">
            已有同名规则键「{trimmedRuleKey}
            」，确认后将与现有条目并存，请注意区分偏好冲突。
          </InlineNotice>
        ) : (
          <p className="fy-wm-hint">
            为同主题偏好设置相同规则键，便于后续发现冲突并暂停或撤回旧规则。
          </p>
        )}
      </div>

      <div className="fy-wm-field">
        <label htmlFor="wm-confirm-expiry" className="fy-wm-label">
          有效期限
        </label>
        <div className="fy-wm-expiry-row">
          <select
            id="wm-confirm-expiry"
            className="fy-control-select"
            value={expiryPreset}
            disabled={pending}
            onChange={(event) => {
              setExpiryPreset(event.target.value as ExpiryPreset);
              setSubmitError(null);
            }}
          >
            {EXPIRY_PRESET_OPTIONS.map((option) => (
              <option key={option.value} value={option.value}>
                {option.label}
              </option>
            ))}
          </select>
          {expiryPreset === "custom" ? (
            <Input
              type="date"
              aria-label="到期日期"
              value={customDate}
              disabled={pending}
              aria-invalid={!customDatePreview.ok}
              onChange={(event) => {
                setCustomDate(event.target.value);
                setSubmitError(null);
              }}
            />
          ) : null}
        </div>
        {expiryPreset === "custom" && !customDatePreview.ok ? (
          <InlineNotice tone="error">{customDatePreview.message}</InlineNotice>
        ) : (
          <p className="fy-wm-hint">
            到期后将自动停用；默认人工管理，可随时手动暂停或撤回。
          </p>
        )}
      </div>

      <InlineNotice tone="info">
        确认保存后，该记忆将按所选范围与授权软件生效；你可随时暂停、缩小授权范围或撤回。
      </InlineNotice>

      {submitError || serverError ? (
        <InlineNotice tone="error">{submitError ?? serverError}</InlineNotice>
      ) : null}

      <div className="fy-wm-dialog-footer">
        <Button onClick={onCancel} disabled={pending}>
          取消
        </Button>
        <Button
          type="submit"
          className="fy-control-button-primary"
          disabled={!canSubmit}
        >
          {pending ? "保存中…" : "确认保存记忆"}
        </Button>
      </div>
    </form>
  );
}

export function ConfirmCaptureDialog({
  capture,
  existingRuleKeys,
  pending,
  serverError,
  originRef,
  onCancel,
  onConfirm,
}: {
  readonly capture: Capture | null;
  readonly existingRuleKeys: ReadonlySet<string>;
  readonly pending: boolean;
  readonly serverError: string | null;
  readonly originRef: DialogOriginRef;
  readonly onCancel: () => void;
  readonly onConfirm: (payload: ConfirmCapturePayload) => void;
}) {
  return (
    <Dialog
      open={capture !== null}
      originRef={originRef}
      size="comfortable"
      dismissible={!pending}
      onOpenChange={(next) => {
        if (!next && !pending) onCancel();
      }}
      title="核对并确认记忆"
      description="核对措辞并明确生效范围与授权软件后，这条待审记忆才会被使用。"
    >
      {capture ? (
        <ConfirmCaptureForm
          key={`${capture.id}:${String(capture.version)}`}
          capture={capture}
          existingRuleKeys={existingRuleKeys}
          pending={pending}
          serverError={serverError}
          onCancel={onCancel}
          onConfirm={onConfirm}
        />
      ) : null}
    </Dialog>
  );
}
