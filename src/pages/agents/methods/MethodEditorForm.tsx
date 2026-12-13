import { useId } from "react";

import { WORKBENCH_METHODS_MAX_ITEMS } from "../../../shared/features/workbench-methods";
import { Button } from "../../../shared/ui/Button";
import { Badge, InlineNotice, Input } from "../../../shared/ui/primitives";
import { inspectDraftPlaceholders, type MethodEditorDraft } from "./draft";

export interface MethodEditorFormProps {
  draft: MethodEditorDraft;
  disabled: boolean;
  validationError: string;
  onChange: (next: MethodEditorDraft) => void;
  onSubmit: () => void;
  onCancel: () => void;
}

export function MethodEditorForm({
  draft,
  disabled,
  validationError,
  onChange,
  onSubmit,
  onCancel,
}: MethodEditorFormProps) {
  const titleId = useId();
  const tagId = useId();
  const templateId = useId();
  const placeholders = inspectDraftPlaceholders(draft);

  const updateListField = (
    field: "steps" | "checklist",
    index: number,
    value: string,
  ) => {
    const next = [...draft[field]];
    next[index] = value;
    onChange({ ...draft, [field]: next });
  };

  const addListField = (field: "steps" | "checklist") => {
    if (draft[field].length >= WORKBENCH_METHODS_MAX_ITEMS) return;
    onChange({ ...draft, [field]: [...draft[field], ""] });
  };

  const removeListField = (field: "steps" | "checklist", index: number) => {
    if (draft[field].length <= 1) return;
    onChange({
      ...draft,
      [field]: draft[field].filter((_, i) => i !== index),
    });
  };

  const heading =
    draft.mode === "create"
      ? draft.kind === "method"
        ? "新建工作方法"
        : "新建个人指令"
      : draft.kind === "method"
        ? `编辑工作方法（保存为 v${String(draft.expectedRevision + 1)}）`
        : `编辑个人指令（保存为 v${String(draft.expectedRevision + 1)}）`;

  const hasPreservedRefs =
    draft.mode === "edit" &&
    (draft.preservedContextRefs.length > 0 ||
      draft.preservedCapabilityLockRefs.length > 0);

  return (
    <form
      className="fy-methods-editor"
      aria-label={heading}
      onSubmit={(event) => {
        event.preventDefault();
        onSubmit();
      }}
    >
      <div className="fy-methods-section-head">
        <h3>{heading}</h3>
        <Badge tone="neutral">
          {draft.kind === "method" ? "工作方法" : "个人指令"}
        </Badge>
      </div>

      <p className="fy-methods-muted">
        仅保存在本机。用 {"{{日期}}"} 表示使用前填入的变量，保存时会追加新版本。
      </p>

      <div className="fy-methods-field">
        <label htmlFor={titleId}>标题</label>
        <Input
          id={titleId}
          value={draft.title}
          disabled={disabled}
          maxLength={80}
          autoComplete="off"
          placeholder={
            draft.kind === "method"
              ? "例如：周报整理流程"
              : "例如：会议纪要提炼"
          }
          onChange={(event) =>
            onChange({ ...draft, title: event.target.value })
          }
        />
      </div>

      {draft.kind === "method" ? (
        <>
          <fieldset className="fy-methods-fieldset">
            <legend>执行步骤</legend>
            <div className="fy-methods-list-editor">
              {draft.steps.map((step, index) => {
                const inputId = `${titleId}-step-${String(index)}`;
                return (
                  <div className="fy-methods-list-row" key={inputId}>
                    <label className="fy-methods-sr-only" htmlFor={inputId}>
                      {`步骤 ${String(index + 1)}`}
                    </label>
                    <Input
                      id={inputId}
                      value={step}
                      disabled={disabled}
                      autoComplete="off"
                      placeholder={`第 ${String(index + 1)} 步，可写 {{日期}}`}
                      onChange={(event) =>
                        updateListField("steps", index, event.target.value)
                      }
                    />
                    {draft.steps.length > 1 && (
                      <Button
                        disabled={disabled}
                        aria-label={`移除步骤 ${String(index + 1)}`}
                        onClick={() => removeListField("steps", index)}
                      >
                        移除
                      </Button>
                    )}
                  </div>
                );
              })}
              <Button
                disabled={
                  disabled || draft.steps.length >= WORKBENCH_METHODS_MAX_ITEMS
                }
                onClick={() => addListField("steps")}
              >
                添加步骤
              </Button>
            </div>
          </fieldset>

          <fieldset className="fy-methods-fieldset">
            <legend>完成检查</legend>
            <div className="fy-methods-list-editor">
              {draft.checklist.map((item, index) => {
                const inputId = `${titleId}-check-${String(index)}`;
                return (
                  <div className="fy-methods-list-row" key={inputId}>
                    <label className="fy-methods-sr-only" htmlFor={inputId}>
                      {`检查项 ${String(index + 1)}`}
                    </label>
                    <Input
                      id={inputId}
                      value={item}
                      disabled={disabled}
                      autoComplete="off"
                      placeholder={`检查项 ${String(index + 1)}`}
                      onChange={(event) =>
                        updateListField("checklist", index, event.target.value)
                      }
                    />
                    {draft.checklist.length > 1 && (
                      <Button
                        disabled={disabled}
                        aria-label={`移除检查项 ${String(index + 1)}`}
                        onClick={() => removeListField("checklist", index)}
                      >
                        移除
                      </Button>
                    )}
                  </div>
                );
              })}
              <Button
                disabled={
                  disabled ||
                  draft.checklist.length >= WORKBENCH_METHODS_MAX_ITEMS
                }
                onClick={() => addListField("checklist")}
              >
                添加检查项
              </Button>
            </div>
          </fieldset>

          {hasPreservedRefs && (
            <p className="fy-methods-muted">
              当前方法包含既有本机关联配置；此处仅编辑纯文本，不接受手动填写原始引用。
            </p>
          )}
        </>
      ) : (
        <>
          <div className="fy-methods-field">
            <label htmlFor={tagId}>快捷标签（选填）</label>
            <Input
              id={tagId}
              value={draft.shortcutTag}
              disabled={disabled}
              maxLength={64}
              autoComplete="off"
              placeholder="例如：周会、复盘"
              onChange={(event) =>
                onChange({ ...draft, shortcutTag: event.target.value })
              }
            />
          </div>

          <div className="fy-methods-field">
            <label htmlFor={templateId}>指令正文</label>
            <textarea
              id={templateId}
              className="fy-control-textarea fy-methods-textarea"
              rows={6}
              value={draft.template}
              disabled={disabled}
              autoComplete="off"
              spellCheck={false}
              placeholder="例如：请整理 {{日期}} 的会议结论并列出负责人与截止时间。"
              onChange={(event) =>
                onChange({ ...draft, template: event.target.value })
              }
            />
          </div>
        </>
      )}

      <div className="fy-methods-placeholder-bar">
        {placeholders.ok ? (
          placeholders.inputs.length > 0 ? (
            <div className="fy-methods-chips" aria-label="识别到的变量">
              <span className="fy-methods-muted">识别变量：</span>
              {placeholders.inputs.map((key) => (
                <Badge key={key} tone="accent">
                  {`{{${key}}}`}
                </Badge>
              ))}
            </div>
          ) : (
            <p className="fy-methods-muted">当前未包含变量占位符。</p>
          )
        ) : (
          <InlineNotice tone="warning">{placeholders.message}</InlineNotice>
        )}
      </div>

      {validationError && (
        <InlineNotice tone="error">{validationError}</InlineNotice>
      )}

      <div className="fy-methods-actions">
        <Button
          type="submit"
          className="fy-control-button-primary"
          disabled={disabled}
        >
          保存新版本
        </Button>
        <Button disabled={disabled} onClick={onCancel}>
          取消编辑
        </Button>
      </div>
    </form>
  );
}
