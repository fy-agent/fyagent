import { useState } from "react";

import type { AgentCatalogId } from "../../../shared/features/directory";
import {
  isStrictNonEmptyAgentSubset,
  type Item,
} from "../../../shared/features/workbench-memory";
import { Button } from "../../../shared/ui/Button";
import { Checkbox } from "../../../shared/ui/Checkbox";
import { Dialog } from "../../../shared/ui/Dialog";
import type { DialogOriginRef } from "../../../shared/ui/dialogOrigin";
import { InlineNotice } from "../../../shared/ui/primitives";

import { excerptUnicode, getMemoryAgentOption } from "./helpers";

function NarrowAgentsForm({
  item,
  pending,
  onCancel,
  onConfirm,
}: {
  readonly item: Item;
  readonly pending: boolean;
  readonly onCancel: () => void;
  readonly onConfirm: (allowedAgents: AgentCatalogId[]) => void;
}) {
  const [selected, setSelected] = useState<AgentCatalogId[]>(() => [
    ...item.allowedAgents,
  ]);

  const validSubset = isStrictNonEmptyAgentSubset(item.allowedAgents, selected);
  const removed = item.allowedAgents.filter((id) => !selected.includes(id));

  const toggleAgent = (agentId: AgentCatalogId, checked: boolean) => {
    setSelected((current) => {
      if (checked) {
        return current.includes(agentId) ? current : [...current, agentId];
      }
      return current.filter((id) => id !== agentId);
    });
  };

  return (
    <form
      className="fy-wm-form"
      onSubmit={(event) => {
        event.preventDefault();
        if (!pending && validSubset) {
          onConfirm(item.allowedAgents.filter((id) => selected.includes(id)));
        }
      }}
    >
      <p className="fy-wm-excerpt">{excerptUnicode(item.text, 140)}</p>

      <fieldset className="fy-wm-fieldset" disabled={pending}>
        <legend className="fy-wm-label">保留的授权软件</legend>
        <p className="fy-wm-hint">
          只能从当前已授权软件中取消勾选，至少保留 1 个且至少移除 1 个。
        </p>
        <div className="fy-wm-agent-grid">
          {item.allowedAgents.map((agentId) => {
            const option = getMemoryAgentOption(agentId);
            return (
              <label key={agentId} className="fy-wm-agent-option">
                <Checkbox
                  checked={selected.includes(agentId)}
                  disabled={pending}
                  aria-label={option.checkboxLabel}
                  onCheckedChange={(checked) => toggleAgent(agentId, checked)}
                />
                <span>{option.checkboxLabel}</span>
              </label>
            );
          })}
        </div>
      </fieldset>

      {selected.length === 0 ? (
        <InlineNotice tone="error">
          至少保留 1 个授权软件。如需全部停用，请改用「暂停使用」或「撤回」。
        </InlineNotice>
      ) : removed.length === 0 ? (
        <p className="fy-wm-hint">请取消勾选至少 1 个需要移除授权的软件。</p>
      ) : (
        <p className="fy-wm-hint">
          将移除：
          {removed.map((id) => getMemoryAgentOption(id).displayName).join("、")}
        </p>
      )}

      <InlineNotice tone="warning">
        缩小授权后，被移除的软件将不再使用这条记忆，并尝试自动清理对应规则文件中的该项受管区段（若文件断开或被手改会持续提示待清理）；已发送到外部软件的历史记录不会被删除。
      </InlineNotice>

      <div className="fy-wm-dialog-footer">
        <Button onClick={onCancel} disabled={pending}>
          取消
        </Button>
        <Button
          type="submit"
          className="fy-control-button-primary"
          disabled={pending || !validSubset}
        >
          {pending ? "处理中…" : "确认缩小授权"}
        </Button>
      </div>
    </form>
  );
}

export function NarrowAgentsDialog({
  item,
  pending,
  originRef,
  onCancel,
  onConfirm,
}: {
  readonly item: Item | null;
  readonly pending: boolean;
  readonly originRef: DialogOriginRef;
  readonly onCancel: () => void;
  readonly onConfirm: (allowedAgents: AgentCatalogId[]) => void;
}) {
  return (
    <Dialog
      open={item !== null}
      originRef={originRef}
      size="standard"
      dismissible={!pending}
      onOpenChange={(next) => {
        if (!next && !pending) onCancel();
      }}
      title="缩小授权范围"
      description="仅收缩这条记忆可使用的软件范围，不会新增未授权软件。"
    >
      {item ? (
        <NarrowAgentsForm
          key={`${item.id}:${String(item.version)}`}
          item={item}
          pending={pending}
          onCancel={onCancel}
          onConfirm={onConfirm}
        />
      ) : null}
    </Dialog>
  );
}
