import { useState, type ReactNode } from "react";

import { Button } from "../../ui/Button";
import { Dialog } from "../../ui/Dialog";
import type { DialogOriginRef } from "../../ui/dialogOrigin";
import { Badge, Checkbox, InlineNotice } from "../../ui/primitives";
import type { BulkAssignmentItem } from "../bulk-assignment";
import type { McpAuditTargetId, SkillTargetId } from "../directory";
import {
  assignmentTargetLabel,
  type AssignmentIntent,
  type useSingleAssignmentAction,
} from "./useAssignmentActions";

type AssignmentActions = Omit<
  ReturnType<typeof useSingleAssignmentAction>,
  "toggleSingle" | "toggleSingleMcp"
>;
type Target = { id: SkillTargetId; label: string };
type SharedProps = {
  busy: boolean;
  originRef: DialogOriginRef;
  kind: "Skill" | "MCP";
};

export function AssignmentTargets({
  item,
  installed,
  targets,
  locked,
  busy,
  originRef,
  onToggle,
  children,
}: Omit<SharedProps, "kind"> & {
  children: (visible: Target[], disabledTargets: SkillTargetId[]) => ReactNode;
  item: BulkAssignmentItem;
  installed: Readonly<Partial<Record<SkillTargetId, boolean>>>;
  targets: readonly Target[];
  locked: readonly McpAuditTargetId[];
  onToggle: (
    id: SkillTargetId,
    enabled: boolean,
    intent?: AssignmentIntent,
  ) => void;
}) {
  const [expanded, setExpanded] = useState(false);
  const active = targets.filter(({ id }) => installed[id] === true);
  const unknown = targets.filter(({ id }) => installed[id] === undefined);
  const missing = targets.filter(({ id }) => installed[id] === false);
  const saved = targets.filter(({ id }) =>
    item.preconfiguredTargets?.includes(id),
  );
  const disabled = targets
    .filter(
      ({ id }) => locked.includes(id) || item.readOnlyTargets?.includes(id),
    )
    .map(({ id }) => id);
  return (
    <>
      {children([...active, ...unknown], disabled)}
      {saved.map(({ id, label }) => (
        <div key={id} className="fy-feature-card-meta">
          <span>{label}</span>
          <Badge tone="neutral">
            {installed[id] === false
              ? "已保存预配置（未安装）"
              : installed[id] === true
                ? item.apps[id]
                  ? "已保留预配置"
                  : "已保存预配置（待应用）"
                : "已保存预配置（安装状态未知）"}
          </Badge>
          {installed[id] === true && !item.apps[id] && (
            <Button
              disabled={busy || disabled.includes(id)}
              onClick={() => onToggle(id, true, "apply")}
            >
              应用到 {label}
            </Button>
          )}
          <Button
            disabled={busy || locked.includes(id)}
            dialogOriginRef={originRef}
            onClick={() => onToggle(id, false, "revoke")}
          >
            撤销 {label} 预配置
          </Button>
        </div>
      ))}
      {missing.length > 0 && (
        <>
          <Button
            aria-expanded={expanded}
            onClick={() => setExpanded(!expanded)}
          >
            {expanded ? "收起" : "展开"}未安装软件（{missing.length} 个）
          </Button>
          {expanded && (
            <div className="fy-feature-assignments">
              <p className="fy-feature-description">
                只保存到管理库，软件安装后需手动应用。
              </p>
              {missing.map(({ id, label }) => (
                <div className="fy-feature-assignment" key={id}>
                  <span>{label}</span>
                  {item.preconfiguredTargets?.includes(id) ? (
                    <Badge tone="neutral">已预配置</Badge>
                  ) : (
                    <Button
                      aria-label={`为 ${label} 保存预配置`}
                      disabled={busy || disabled.includes(id)}
                      dialogOriginRef={originRef}
                      onClick={() => onToggle(id, true, "save")}
                    >
                      保存预配置
                    </Button>
                  )}
                </div>
              ))}
            </div>
          )}
        </>
      )}
    </>
  );
}

export function PreconfigureDialog({
  actions,
  busy,
  kind,
  originRef,
}: SharedProps & { actions: AssignmentActions }) {
  const prompt = actions.preconfigurePrompt;
  const save = prompt?.enabled !== false;
  return (
    <Dialog
      open={Boolean(prompt)}
      originRef={originRef}
      onOpenChange={(open) => {
        if (!open && !busy) actions.cancelPreconfigurePrompt();
      }}
      title={save ? `为未安装软件预配置 ${kind}` : "撤销预配置"}
      description={
        save
          ? "只将预配置保存到管理库，不创建软件目录。软件安装后，请手动应用。"
          : "只移除管理库中的预配置，不会更改已安装软件中的配置或分配。"
      }
      actions={
        <>
          <Button disabled={busy} onClick={actions.cancelPreconfigurePrompt}>
            取消
          </Button>
          <Button
            className="fy-control-button-primary"
            disabled={busy || (save && !actions.preconfigureConsent)}
            onClick={() => void actions.confirmPreconfigurePrompt()}
          >
            {save ? "确认保存预配置" : "确认撤销预配置"}
          </Button>
        </>
      }
    >
      {prompt && (
        <>
          <p>
            {prompt.server.name} · {assignmentTargetLabel(prompt.app)}
          </p>
          {save && (
            <label className="fy-feature-check">
              <Checkbox
                label="仅保存预配置"
                checked={actions.preconfigureConsent}
                disabled={busy}
                onCheckedChange={actions.setPreconfigureConsent}
              />
              <span>仅保存预配置</span>
            </label>
          )}
        </>
      )}
    </Dialog>
  );
}

export function AssignmentFeedback({
  item,
  actions,
  items,
  busy,
}: {
  item: BulkAssignmentItem;
  actions: AssignmentActions;
  items: BulkAssignmentItem[];
  busy: boolean;
}) {
  const pending = actions.getPendingLocksForServer(item.id);
  const inFlight = actions.getInFlightLocksForServer(item.id);
  const feedback = actions.feedbackByServer[item.id];
  return (
    <>
      {(pending.length > 0 || inFlight.length > 0) && (
        <InlineNotice tone="warning">
          <div className="fy-feature-card-meta">
            <span>
              {pending.length
                ? `${item.name}（${pending.map((lock) => assignmentTargetLabel(lock.target)).join("、")}）：${pending.some((lock) => lock.reason === "submitted_readback_failed") ? "已提交，待核对（已收到提交记录但读回状态失败）" : "结果待核对（未收到最终状态返回）"}，已锁定禁止重复写入，请先执行只读核对。`
                : `${item.name} 仍有操作正在后台执行，已锁定禁止重复提交。`}
            </span>
            {pending.length > 0 && (
              <Button
                disabled={busy || actions.verifyingPending}
                onClick={() =>
                  void actions.verifyPendingForServer(item.id, items)
                }
              >
                {actions.verifyingPending ? "核对中…" : "刷新核对"}
              </Button>
            )}
          </div>
        </InlineNotice>
      )}
      {feedback && (
        <InlineNotice tone={feedback.tone}>{feedback.text}</InlineNotice>
      )}
    </>
  );
}
