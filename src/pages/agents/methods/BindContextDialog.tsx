import { useEffect, useId, useMemo, useRef } from "react";

import type { Item as WorkbenchMemoryItem } from "../../../shared/features/workbench-memory";
import { WORKBENCH_METHODS_MAX_CONTEXT_BINDINGS } from "../../../shared/features/workbench-methods";
import { Button } from "../../../shared/ui/Button";
import { Dialog } from "../../../shared/ui/Dialog";
import type { DialogOriginRef } from "../../../shared/ui/dialogOrigin";
import {
  Badge,
  Checkbox,
  EmptyState,
  InlineNotice,
  Spinner,
} from "../../../shared/ui/primitives";
import { excerptContextItemText } from "./bindContext";

export interface BindContextDialogProps {
  visible: boolean;
  open: boolean;
  methodTitle: string;
  nextRevision: number;
  loading: boolean;
  submitting: boolean;
  loadError: string;
  submitError: string;
  eligibleItems: readonly WorkbenchMemoryItem[];
  filteredOutCount: number;
  selectedIds: readonly string[];
  originRef: DialogOriginRef;
  onToggleItem: (id: string, checked: boolean) => void;
  onReload: () => void;
  onCancel: () => void;
  onConfirm: () => void;
}

export function BindContextDialog({
  visible,
  open,
  methodTitle,
  nextRevision,
  loading,
  submitting,
  loadError,
  submitError,
  eligibleItems,
  filteredOutCount,
  selectedIds,
  originRef,
  onToggleItem,
  onReload,
  onCancel,
  onConfirm,
}: BindContextDialogProps) {
  const dialogId = useId();
  const cancelRef = useRef<HTMLButtonElement>(null);
  const bodyRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!open || !(loadError || submitError)) return;
    const frame = window.requestAnimationFrame(() => {
      bodyRef.current
        ?.querySelector<HTMLElement>('[role="alert"]')
        ?.scrollIntoView?.({ block: "nearest" });
    });
    return () => window.cancelAnimationFrame(frame);
  }, [open, loadError, submitError]);
  const selectedSet = useMemo(() => new Set(selectedIds), [selectedIds]);
  const atLimit = selectedIds.length >= WORKBENCH_METHODS_MAX_CONTEXT_BINDINGS;
  const canConfirm =
    !loading &&
    !submitting &&
    !loadError &&
    selectedIds.length >= 1 &&
    selectedIds.length <= WORKBENCH_METHODS_MAX_CONTEXT_BINDINGS;

  if (!visible) return null;

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (!next && !submitting) {
          onCancel();
        }
      }}
      title="绑定本机资料"
      description={`为「${methodTitle}」选择 1–${String(WORKBENCH_METHODS_MAX_CONTEXT_BINDINGS)} 条本机资料并保存为新版本 v${String(nextRevision)}。`}
      size="comfortable"
      initialFocusRef={cancelRef}
      originRef={originRef}
      dismissible={!submitting}
      actions={
        <div
          className="fy-methods-dialog-actions"
          data-workbench-methods-dialog="true"
        >
          <Button ref={cancelRef} disabled={submitting} onClick={onCancel}>
            取消
          </Button>
          <Button disabled={loading || submitting} onClick={onReload}>
            重新读取资料
          </Button>
          <Button
            className="fy-control-button-primary"
            disabled={!canConfirm}
            onClick={onConfirm}
          >
            {submitting ? "正在保存绑定…" : "保存绑定为新版本"}
          </Button>
        </div>
      }
    >
      {open && (
        <div
          ref={bodyRef}
          className="fy-methods-bind-body"
          data-workbench-methods-dialog="true"
        >
          <InlineNotice tone="info">
            {`确认后会追加保存为新版本 v${String(nextRevision)}，不会修改已有版本或旧任务。正式运行时仍需在工作台核对本次附带的上下文，本次操作不会恢复原有工具权限。`}
          </InlineNotice>

          {loading ? (
            <div className="fy-methods-loading-bar" role="status">
              <Spinner label="正在读取本机资料…" />
              <span>正在读取本机资料…</span>
            </div>
          ) : loadError ? (
            <InlineNotice tone="error">{loadError}</InlineNotice>
          ) : (
            <>
              <div className="fy-methods-bind-summary">
                <strong className="fy-methods-reuse-metric">
                  {`已选 ${String(selectedIds.length)} / ${String(WORKBENCH_METHODS_MAX_CONTEXT_BINDINGS)} 条`}
                </strong>
                <span className="fy-methods-muted">
                  不会自动预选，请手动勾选 1–
                  {String(WORKBENCH_METHODS_MAX_CONTEXT_BINDINGS)} 条本机资料。
                </span>
              </div>

              {filteredOutCount > 0 && (
                <p className="fy-methods-muted">
                  已自动隐藏待确认、已暂停、已过期或未授权 Codex 的资料。
                </p>
              )}

              {atLimit && (
                <InlineNotice tone="info">
                  {`已达单次最多绑定 ${String(WORKBENCH_METHODS_MAX_CONTEXT_BINDINGS)} 条本机资料上限；如需更换，请先取消已选项。`}
                </InlineNotice>
              )}

              {submitError && (
                <InlineNotice tone="error">{submitError}</InlineNotice>
              )}

              {eligibleItems.length === 0 ? (
                <EmptyState
                  title="暂无可绑定的本机资料"
                  description="仅支持已确认、未暂停、未过期且允许 Codex 使用的项目或个人资料。可先在“记忆”页面整理后再重新读取。"
                />
              ) : (
                <fieldset className="fy-methods-fieldset">
                  <legend>可选本机资料（项目 / 个人）</legend>
                  <div className="fy-methods-bind-list">
                    {eligibleItems.map((item, index) => {
                      const isChecked = selectedSet.has(item.id);
                      const checkboxDisabled =
                        submitting || (!isChecked && atLimit);
                      return (
                        <label
                          key={item.id}
                          className="fy-methods-bind-option"
                          data-selected={isChecked ? "true" : undefined}
                        >
                          <Checkbox
                            id={`${dialogId}-opt-${String(index)}`}
                            checked={isChecked}
                            disabled={checkboxDisabled}
                            onCheckedChange={(checked) =>
                              onToggleItem(item.id, checked)
                            }
                          />
                          <span className="fy-methods-bind-option-body">
                            <span className="fy-methods-chips">
                              <Badge
                                tone={
                                  item.scope === "project"
                                    ? "accent"
                                    : "neutral"
                                }
                              >
                                {item.scope === "project"
                                  ? "项目资料"
                                  : "个人资料"}
                              </Badge>
                              {item.ruleKey && (
                                <Badge tone="neutral">{item.ruleKey}</Badge>
                              )}
                            </span>
                            <span className="fy-methods-bind-option-text">
                              {excerptContextItemText(item.text)}
                            </span>
                          </span>
                        </label>
                      );
                    })}
                  </div>
                </fieldset>
              )}
            </>
          )}
        </div>
      )}
    </Dialog>
  );
}
