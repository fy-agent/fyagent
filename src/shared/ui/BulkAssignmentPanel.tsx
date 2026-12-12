import { useState } from "react";
import type { SkillTargetId } from "../features/types";
import { Button } from "./Button";
import type { DialogOriginRef } from "./dialogOrigin";
import { Badge } from "./primitives";

export interface BulkAssignmentPanelTarget<
  T extends SkillTargetId = SkillTargetId,
> {
  readonly id: T;
  readonly label: string;
  readonly installed?: boolean;
  readonly readOnly?: boolean;
  readonly disabled?: boolean;
}

/** Presentation only: the calling page still serializes writes and rereads authority. */
export function BulkAssignmentPanel<T extends SkillTargetId>({
  targets,
  disabled,
  disabledTargets,
  readOnlyTargets,
  onToggle,
  dialogOriginRef,
}: {
  targets: ReadonlyArray<BulkAssignmentPanelTarget<T>>;
  disabled?: boolean;
  disabledTargets?: readonly T[];
  readOnlyTargets?: readonly T[];
  onToggle: (target: T, enabled: boolean) => void;
  dialogOriginRef?: DialogOriginRef;
}) {
  const [showUninstalled, setShowUninstalled] = useState(false);

  const uniqueTargets: BulkAssignmentPanelTarget<T>[] = [];
  const seen = new Set<T>();
  for (const target of targets) {
    if (seen.has(target.id)) continue;
    seen.add(target.id);
    uniqueTargets.push(target);
  }

  const primaryTargets = uniqueTargets.filter(
    (target) => target.installed !== false,
  );
  const uninstalledTargets = uniqueTargets.filter(
    (target) => target.installed === false,
  );

  const renderTargetRow = (target: BulkAssignmentPanelTarget<T>) => {
    const isReadOnly = Boolean(
      target.readOnly || readOnlyTargets?.includes(target.id),
    );
    const isUninstalled = target.installed === false;
    const rowDisabled = Boolean(
      disabled ||
        target.disabled ||
        isReadOnly ||
        disabledTargets?.includes(target.id),
    );
    const hasBadges = isReadOnly || isUninstalled;

    return (
      <div
        key={target.id}
        className="fy-feature-assignment fy-feature-bulk-row"
        role="group"
        aria-label={target.label}
      >
        {hasBadges ? (
          <span
            style={{
              display: "inline-flex",
              flexWrap: "wrap",
              alignItems: "center",
              gap: "6px",
              minWidth: 0,
            }}
          >
            <span className="fy-feature-bulk-label">{target.label}</span>
            {isReadOnly ? (
              <Badge tone="warning">只读（不可写）</Badge>
            ) : null}
            {isUninstalled ? (
              <Badge tone="neutral">已保存预配置（未安装）</Badge>
            ) : null}
          </span>
        ) : (
          <span className="fy-feature-bulk-label">{target.label}</span>
        )}
        <span className="fy-feature-assignment-actions">
          <Button
            disabled={rowDisabled}
            dialogOriginRef={dialogOriginRef}
            onClick={() => onToggle(target.id, true)}
          >
            全开
          </Button>
          <Button
            disabled={rowDisabled}
            dialogOriginRef={dialogOriginRef}
            onClick={() => onToggle(target.id, false)}
          >
            全关
          </Button>
        </span>
      </div>
    );
  };

  return (
    <section className="fy-feature-bulk-assignments" aria-label="全量分配">
      <h3>全量分配</h3>
      {primaryTargets.map(renderTargetRow)}
      {uninstalledTargets.length > 0 ? (
        <div
          style={{
            display: "grid",
            gap: "var(--fy-space-sm)",
            marginTop: "var(--fy-space-xs)",
          }}
        >
          <Button
            aria-expanded={showUninstalled}
            onClick={() => setShowUninstalled((current) => !current)}
          >
            {showUninstalled
              ? `收起未安装软件（${uninstalledTargets.length} 个）`
              : `展开未安装软件（${uninstalledTargets.length} 个 · 仅保存预配置，不立即生效）`}
          </Button>
          {showUninstalled ? uninstalledTargets.map(renderTargetRow) : null}
        </div>
      ) : null}
    </section>
  );
}
