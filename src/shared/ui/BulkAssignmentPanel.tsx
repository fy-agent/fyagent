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
  const indexById = new Map<T, number>();
  for (const target of targets) {
    const existingIndex = indexById.get(target.id);
    if (existingIndex === undefined) {
      indexById.set(target.id, uniqueTargets.length);
      uniqueTargets.push(target);
      continue;
    }
    const existing = uniqueTargets[existingIndex];
    const installed =
      existing.installed === target.installed ? existing.installed : undefined;
    uniqueTargets[existingIndex] = {
      ...existing,
      installed,
      readOnly: Boolean(existing.readOnly || target.readOnly),
      disabled: Boolean(existing.disabled || target.disabled),
    };
  }

  const hasInstallStateData = targets.some(
    (target) => typeof target.installed === "boolean",
  );
  const installedTargets = hasInstallStateData
    ? uniqueTargets.filter((target) => target.installed === true)
    : uniqueTargets;
  const unknownTargets = hasInstallStateData
    ? uniqueTargets.filter((target) => target.installed === undefined)
    : [];
  const primaryTargets = [...installedTargets, ...unknownTargets];
  const uninstalledTargets = uniqueTargets.filter(
    (target) => target.installed === false,
  );

  const renderTargetRow = (target: BulkAssignmentPanelTarget<T>) => {
    const isReadOnly = Boolean(
      target.readOnly || readOnlyTargets?.includes(target.id),
    );
    const isUninstalled = target.installed === false;
    const isUnknown = hasInstallStateData && target.installed === undefined;
    const rowDisabled = Boolean(
      disabled ||
        target.disabled ||
        isReadOnly ||
        isUnknown ||
        disabledTargets?.includes(target.id),
    );
    const hasBadges = isReadOnly || isUninstalled || isUnknown;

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
            {isReadOnly ? <Badge tone="warning">只读（不可写）</Badge> : null}
            {isUnknown ? <Badge tone="warning">安装状态未知</Badge> : null}
            {isUninstalled ? (
              <Badge tone="neutral">未安装（仅预配置）</Badge>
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
              : `展开未安装软件（${uninstalledTargets.length} 个 · 仅可预配置，不立即生效）`}
          </Button>
          {showUninstalled ? uninstalledTargets.map(renderTargetRow) : null}
        </div>
      ) : null}
    </section>
  );
}
