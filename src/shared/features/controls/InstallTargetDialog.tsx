import { useState, type MouseEvent } from "react";

import { SKILL_TARGETS, type SkillTargetId } from "../directory";
import { AssignmentPanel } from "../../ui/AssignmentPanel";
import { Button } from "../../ui/Button";
import { Dialog } from "../../ui/Dialog";
import type { DialogOriginRef } from "../../ui/dialogOrigin";

export function skillTargetLabel(id: SkillTargetId): string {
  return SKILL_TARGETS.find((app) => app.id === id)?.label ?? "Claude Code";
}

export function InstallPathPreview({
  path,
  note,
}: {
  path: string;
  note?: string;
}) {
  return (
    <>
      <p className="fy-feature-description">将写入以下路径：</p>
      <div className="fy-feature-path">
        <code className="fy-feature-path-value" title={path}>
          {path}
        </code>
      </div>
      {note ? <p className="fy-feature-description">{note}</p> : null}
    </>
  );
}

export function InstallTargetDialog({
  originRef,
  title,
  description = "勾选要安装到的应用（支持同时安装到多个软件）。",
  busy,
  defaultTarget,
  confirmVerb = "确认安装",
  pathForTarget,
  pathNote,
  onCancel,
  onConfirm,
}: {
  title: string;
  originRef?: DialogOriginRef;
  description?: string;
  busy: boolean;
  defaultTarget: SkillTargetId;
  confirmVerb?: string;
  pathForTarget: (target: SkillTargetId) => string;
  pathNote?: string;
  onCancel: () => void;
  onConfirm: (
    targets: readonly SkillTargetId[],
    event: MouseEvent<HTMLButtonElement>,
  ) => void;
}) {
  const [chosenTargets, setChosenTargets] = useState<SkillTargetId[]>([
    defaultTarget,
  ]);

  return (
    <Dialog
      open
      originRef={originRef}
      title={title}
      description={description}
      onOpenChange={(open) => {
        if (!open && !busy) onCancel();
      }}
      actions={
        <>
          <Button disabled={busy} onClick={onCancel}>
            取消
          </Button>
          <Button
            className="fy-control-button-primary"
            disabled={busy || chosenTargets.length === 0}
            onClick={(event) => onConfirm(chosenTargets, event)}
          >
            {busy
              ? "安装中…"
              : chosenTargets.length > 1
                ? `${confirmVerb}（${chosenTargets.length} 个软件）`
                : confirmVerb}
          </Button>
        </>
      }
    >
      <AssignmentPanel
        mode="checkbox"
        ariaLabel="安装目标"
        disabled={busy}
        onChange={setChosenTargets}
        targets={SKILL_TARGETS}
        values={chosenTargets}
      />
      {chosenTargets.length > 0 ? (
        <details className="fy-feature-info-card">
          <summary>查看写入路径（{chosenTargets.length} 处）</summary>
          {chosenTargets.map((target) => (
            <div key={target} className="fy-feature-path">
              <strong>{skillTargetLabel(target)}</strong>
              <code
                className="fy-feature-path-value"
                title={pathForTarget(target)}
              >
                {pathForTarget(target)}
              </code>
            </div>
          ))}
          {pathNote ? (
            <p className="fy-feature-description">{pathNote}</p>
          ) : null}
        </details>
      ) : null}
    </Dialog>
  );
}
