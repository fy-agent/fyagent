import {
  useId,
  useRef,
  type FormEvent,
  type KeyboardEvent,
  type RefObject,
} from "react";

import { getPromptAppBrand } from "../../shared/assets/apps";
import {
  PROMPT_APP_IDS,
  type ManagedPrompt,
  type PromptAppId,
} from "../../shared/features/types";
import { Button } from "../../shared/ui/Button";
import { Dialog } from "../../shared/ui/Dialog";
import type { DialogOriginRef } from "../../shared/ui/dialogOrigin";
import { Checkbox, InlineNotice, Input } from "../../shared/ui/primitives";

export interface PromptDraft {
  name: string;
  description: string;
  content: string;
}

export type PromptSaveAction =
  | "save-current"
  | "save-draft"
  | "save-and-enable";

export interface PromptEditorDialogProps {
  open: boolean;
  originRef: DialogOriginRef;
  contentInputRef?: RefObject<HTMLTextAreaElement>;
  mode: "new" | "edit";
  currentApp: PromptAppId;
  appLabels: Record<PromptAppId, string>;
  prompt: ManagedPrompt | null;
  draft: PromptDraft;
  selectedTargets: readonly PromptAppId[];
  busy: boolean;
  error: string | null;
  onDraftChange: (field: keyof PromptDraft, value: string) => void;
  onTargetsChange: (targets: PromptAppId[]) => void;
  onRequestClose: () => void;
  onSubmit: (action: PromptSaveAction) => void;
}

export function PromptEditorDialog({
  open,
  originRef,
  contentInputRef,
  mode,
  currentApp,
  appLabels,
  prompt,
  draft,
  selectedTargets,
  busy,
  error,
  onDraftChange,
  onTargetsChange,
  onRequestClose,
  onSubmit,
}: PromptEditorDialogProps) {
  const nameInputRef = useRef<HTMLInputElement>(null);
  const cancelRef = useRef<HTMLButtonElement>(null);
  const hasName = draft.name.trim().length > 0;
  const hasContent = draft.content.trim().length > 0;
  const hasTargets = selectedTargets.length > 0;
  const alreadyEnabledOnCurrent = mode === "edit" && Boolean(prompt?.enabled);
  const includesCurrentApp = selectedTargets.includes(currentApp);
  const extraTargets = selectedTargets.filter((id) => id !== currentApp);
  const editingEnabledOnlyOnCurrent =
    alreadyEnabledOnCurrent && includesCurrentApp && extraTargets.length === 0;
  const preservesEnabledOnCurrent =
    alreadyEnabledOnCurrent && includesCurrentApp;
  const canSave = !busy && hasName && hasContent && hasTargets;
  const emptyHintId = useId();
  const saveHintId = useId();
  const primaryAction: PromptSaveAction = editingEnabledOnlyOnCurrent
    ? "save-current"
    : "save-and-enable";
  const draftButtonLabel =
    preservesEnabledOnCurrent && extraTargets.length > 0
      ? "保存当前，其他仅存草稿"
      : "仅保存草稿";
  const primaryButtonLabel = editingEnabledOnlyOnCurrent
    ? "保存"
    : "保存并启用";
  const allSelected = selectedTargets.length === PROMPT_APP_IDS.length;

  const title =
    mode === "new"
      ? `新建 ${appLabels[currentApp]} 提示词`
      : `编辑 ${prompt?.name ?? "提示词"}`;

  const toggleTarget = (targetId: PromptAppId, checked: boolean) => {
    const next = checked
      ? PROMPT_APP_IDS.filter(
          (id) => id === targetId || selectedTargets.includes(id),
        )
      : selectedTargets.filter((id) => id !== targetId);
    onTargetsChange([...next]);
  };

  const triggerPrimarySubmit = () => {
    if (busy) return;
    if (!hasName || !hasTargets) return;
    if (!hasContent) {
      contentInputRef?.current?.focus();
      return;
    }
    onSubmit(primaryAction);
  };

  const handleFormSubmit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    triggerPrimarySubmit();
  };

  const handleKeyDown = (event: KeyboardEvent<HTMLFormElement>) => {
    if (event.nativeEvent.isComposing || event.repeat || event.defaultPrevented)
      return;
    if ((event.metaKey || event.ctrlKey) && event.key === "Enter") {
      event.preventDefault();
      triggerPrimarySubmit();
    }
  };

  return (
    <Dialog
      open={open}
      originRef={originRef}
      size="wide"
      initialFocusRef={nameInputRef}
      onOpenChange={(next) => {
        if (!next && !busy) onRequestClose();
      }}
      title={title}
      actions={
        <div className="fy-prompts-dialog-footer">
          <div className="fy-prompts-dialog-footer-buttons">
            <Button
              ref={cancelRef}
              disabled={busy}
              onClick={onRequestClose}
              type="button"
            >
              取消
            </Button>
            {!editingEnabledOnlyOnCurrent && (
              <Button
                disabled={!canSave}
                aria-describedby={saveHintId}
                onClick={() => onSubmit("save-draft")}
                type="button"
              >
                {busy ? "保存中…" : draftButtonLabel}
              </Button>
            )}
            <Button
              className="fy-control-button-primary"
              disabled={!canSave}
              aria-describedby={saveHintId}
              onClick={() => onSubmit(primaryAction)}
              type="button"
            >
              {busy ? "保存中…" : primaryButtonLabel}
            </Button>
          </div>
        </div>
      }
    >
      <form
        id="fy-prompts-dialog-form"
        className="fy-prompts-dialog-form"
        onSubmit={handleFormSubmit}
        onKeyDown={handleKeyDown}
      >
        {error && <InlineNotice tone="error">{error}</InlineNotice>}
        <div className="fy-prompts-dialog-identity">
          <label className="fy-control-field">
            名称
            <Input
              ref={nameInputRef}
              aria-label="名称"
              placeholder="例如：代码审查规范"
              value={draft.name}
              disabled={busy}
              onChange={(event) => onDraftChange("name", event.target.value)}
            />
          </label>
          <label className="fy-control-field">
            描述
            <Input
              aria-label="描述"
              placeholder="简短说明用途（可选）"
              value={draft.description.replace(/\r\n?|\n/g, " ")}
              disabled={busy}
              onChange={(event) =>
                onDraftChange("description", event.target.value)
              }
            />
          </label>
        </div>

        <label className="fy-control-field fy-prompts-dialog-content-field">
          内容
          <textarea
            ref={contentInputRef}
            className="fy-control-textarea fy-prompts-dialog-content"
            aria-label="内容"
            aria-required="true"
            aria-describedby={hasName && !hasContent ? emptyHintId : undefined}
            placeholder="输入系统提示词正文…"
            value={draft.content}
            disabled={busy}
            spellCheck={false}
            onChange={(event) => onDraftChange("content", event.target.value)}
          />
          {hasName && !hasContent && (
            <p id={emptyHintId} className="fy-prompts-dialog-hint" role="note">
              请填写正文后再保存。
            </p>
          )}
        </label>

        <div className="fy-prompts-dialog-targets">
          <div className="fy-prompts-dialog-targets-head">
            <span className="fy-prompts-dialog-targets-label">
              同步到软件（已选 {selectedTargets.length} 个）
            </span>
            <Button
              className="fy-control-button-ghost fy-prompts-target-quick-btn"
              disabled={busy}
              type="button"
              onClick={() =>
                onTargetsChange(
                  allSelected ? [currentApp] : [...PROMPT_APP_IDS],
                )
              }
            >
              {allSelected ? "仅保留当前" : "全选"}
            </Button>
          </div>
          <div
            className="fy-prompts-target-grid"
            role="group"
            aria-label="同步到软件"
          >
            {PROMPT_APP_IDS.map((id) => {
              const checked = selectedTargets.includes(id);
              const brand = getPromptAppBrand(id);
              return (
                <label
                  key={id}
                  className="fy-prompts-target-chip"
                  data-selected={checked ? "true" : undefined}
                >
                  <Checkbox
                    checked={checked}
                    disabled={busy}
                    label={appLabels[id]}
                    onCheckedChange={(nextChecked) =>
                      toggleTarget(id, nextChecked)
                    }
                  />
                  <img
                    className="fy-prompts-target-chip-icon"
                    src={brand.iconUrl}
                    alt=""
                    aria-hidden="true"
                  />
                  <span>{appLabels[id]}</span>
                  {id === currentApp ? (
                    <span className="fy-prompts-target-current">当前</span>
                  ) : null}
                </label>
              );
            })}
          </div>
          <p id={saveHintId} className="fy-prompts-dialog-hint">
            {editingEnabledOnlyOnCurrent
              ? "保存会覆盖当前启用的提示词，不会追加到原文。"
              : "保存并启用会覆盖所选软件当前的提示词，不会追加到原文。"}
            {!editingEnabledOnlyOnCurrent &&
              (preservesEnabledOnCurrent
                ? "仅将其他软件存为草稿时，当前软件仍会更新。"
                : "仅保存草稿不会改变当前启用的提示词。")}
          </p>
        </div>
      </form>
    </Dialog>
  );
}
