import { useEffect, useMemo, useRef, useState, type MouseEvent } from "react";

import {
  PRODUCT_DIRECTORY,
  SKILL_TARGETS,
  type SkillTargetId,
} from "../directory";
import { useOptionalFeatures } from "../provider";
import { AssignmentPanel } from "../../ui/AssignmentPanel";
import { Button } from "../../ui/Button";
import { Dialog } from "../../ui/Dialog";
import type { DialogOriginRef } from "../../ui/dialogOrigin";
import { InlineNotice } from "../../ui/primitives";

import "./InstallTargetDialog.css";

const EMPTY_DETECTED_TARGETS: ReadonlySet<SkillTargetId> = new Set();

export function skillTargetLabel(id: SkillTargetId): string {
  return SKILL_TARGETS.find((app) => app.id === id)?.label ?? "Claude Code";
}

/** Detect compatible target apps installed on this machine without blocking
 * dialog mount or failing in browser/standalone test environments. */
export function useDetectedInstallTargets(): ReadonlySet<SkillTargetId> {
  const features = useOptionalFeatures();
  const ports = features?.ports;
  const [detected, setDetected] = useState<ReadonlySet<SkillTargetId>>(
    EMPTY_DETECTED_TARGETS,
  );

  useEffect(() => {
    if (!ports) return;
    let active = true;
    const candidates = PRODUCT_DIRECTORY.flatMap((entry) =>
      entry.assignmentId === null
        ? []
        : [{ agentId: entry.agentId, targetId: entry.assignmentId }],
    );

    void Promise.allSettled(
      candidates.map(async ({ agentId, targetId }) => {
        const readiness = await ports.agentInstallReadiness.get(agentId);
        const installed =
          readiness.installState === "installed" ||
          readiness.installState === "installed_not_runnable" ||
          readiness.configurationEligibility?.state === "eligible";
        return installed ? targetId : null;
      }),
    ).then((results) => {
      if (!active) return;
      const next = new Set<SkillTargetId>();
      for (const result of results) {
        if (result.status === "fulfilled" && result.value !== null) {
          next.add(result.value);
        }
      }
      if (next.size > 0) setDetected(next);
    });

    return () => {
      active = false;
    };
  }, [ports]);

  return detected;
}

export function InstallPathPreview({
  path,
  paths,
  note,
}: {
  path?: string;
  paths?: ReadonlyArray<{ target: SkillTargetId; path: string }>;
  note?: string;
}) {
  return (
    <>
      <p className="fy-feature-description">将写入以下路径：</p>
      {paths && paths.length > 0 ? (
        <ul className="fy-install-path-list">
          {paths.map((entry) => (
            <li key={entry.target} className="fy-install-path-item">
              <span className="fy-install-path-target">
                {skillTargetLabel(entry.target)}
              </span>
              <code className="fy-install-path-code" title={entry.path}>
                {entry.path}
              </code>
            </li>
          ))}
        </ul>
      ) : path ? (
        <div className="fy-feature-path">
          <code className="fy-feature-path-value" title={path}>
            {path}
          </code>
        </div>
      ) : null}
      {note ? <p className="fy-feature-description">{note}</p> : null}
    </>
  );
}

export function InstallPathDisclosure({
  targets,
  pathForTarget,
  note,
}: {
  targets: readonly SkillTargetId[];
  pathForTarget: (target: SkillTargetId) => string;
  note?: string;
}) {
  if (targets.length === 0) return null;
  return (
    <details className="fy-install-path-disclosure">
      <summary>查看写入路径（{targets.length} 个软件）</summary>
      <ul className="fy-install-path-list">
        {targets.map((target) => {
          const path = pathForTarget(target);
          return (
            <li key={target} className="fy-install-path-item">
              <span className="fy-install-path-target">
                {skillTargetLabel(target)}
              </span>
              <code className="fy-install-path-code" title={path}>
                {path}
              </code>
            </li>
          );
        })}
      </ul>
      {note ? <p className="fy-install-path-note">{note}</p> : null}
    </details>
  );
}

export function InstallTargetDialog({
  originRef,
  title,
  description = "选择要安装到的软件（可多选）。",
  busy,
  defaultTarget,
  compatibleApps,
  confirmVerb = "安装",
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
  compatibleApps?: readonly SkillTargetId[];
  confirmVerb?: string;
  pathForTarget: (target: SkillTargetId) => string;
  pathNote?: string;
  onCancel: () => void;
  onConfirm: (
    targets: SkillTargetId[],
    event: MouseEvent<HTMLButtonElement>,
  ) => void;
}) {
  const cancelRef = useRef<HTMLButtonElement>(null);
  const [userTargets, setUserTargets] = useState<SkillTargetId[] | null>(null);
  const userTouched = userTargets !== null;
  const detectedIds = useDetectedInstallTargets();
  const hasUnsupportedOnlyCompatibility =
    compatibleApps !== undefined && compatibleApps.length === 0;
  const compatibleSet = useMemo(
    () =>
      compatibleApps && compatibleApps.length > 0
        ? new Set(compatibleApps)
        : null,
    [compatibleApps],
  );
  const initialDefaultTarget: SkillTargetId | null =
    hasUnsupportedOnlyCompatibility
      ? null
      : compatibleSet && !compatibleSet.has(defaultTarget)
        ? compatibleApps![0]
        : defaultTarget;

  const detectedCompatibleIds = useMemo(
    () =>
      hasUnsupportedOnlyCompatibility
        ? []
        : SKILL_TARGETS.map((item) => item.id).filter(
            (id) =>
              detectedIds.has(id) && (!compatibleSet || compatibleSet.has(id)),
          ),
    [detectedIds, compatibleSet, hasUnsupportedOnlyCompatibility],
  );

  const autoTargets = useMemo<SkillTargetId[]>(() => {
    if (hasUnsupportedOnlyCompatibility) return [];
    if (detectedIds.size > 0) {
      if (detectedCompatibleIds.length > 0) return detectedCompatibleIds;
      if (compatibleSet) {
        return initialDefaultTarget ? [initialDefaultTarget] : [];
      }
      const detectedSkillTargets = SKILL_TARGETS.map((item) => item.id).filter(
        (id) => detectedIds.has(id),
      );
      if (detectedSkillTargets.length > 0) return detectedSkillTargets;
    }
    return initialDefaultTarget ? [initialDefaultTarget] : [];
  }, [
    compatibleSet,
    detectedCompatibleIds,
    detectedIds,
    hasUnsupportedOnlyCompatibility,
    initialDefaultTarget,
  ]);

  const chosenTargets = userTargets ?? autoTargets;

  return (
    <Dialog
      open
      originRef={originRef}
      initialFocusRef={cancelRef}
      title={title}
      description={description}
      onOpenChange={(open) => {
        if (!open && !busy) onCancel();
      }}
      actions={
        <>
          <Button ref={cancelRef} disabled={busy} onClick={onCancel}>
            取消
          </Button>
          <Button
            className="fy-control-button-primary"
            disabled={busy || chosenTargets.length === 0}
            onClick={(event) => onConfirm(chosenTargets, event)}
          >
            {busy ? "安装中…" : confirmVerb}
          </Button>
        </>
      }
    >
      {hasUnsupportedOnlyCompatibility ? (
        <InlineNotice tone="warning">
          此 Skill 声明仅适用于当前列表之外的软件，请手动勾选安装目标
        </InlineNotice>
      ) : !userTouched && detectedIds.size > 0 ? (
        <p className="fy-install-target-meta">
          {compatibleSet
            ? detectedCompatibleIds.length > 0
              ? `已默认勾选本机已安装的 ${detectedCompatibleIds.length} 个适用软件，可按需调整。`
              : "本机暂未检测到该 Skill 声明的适用软件，已预选推荐目标，可按需调整。"
            : `已默认勾选本机已安装的 ${detectedIds.size} 个兼容软件，可按需调整。`}
        </p>
      ) : null}
      <AssignmentPanel
        mode="checkbox"
        ariaLabel="安装目标"
        disabled={busy}
        detectedIds={detectedIds}
        onChange={(next) => {
          setUserTargets(next);
        }}
        targets={SKILL_TARGETS}
        values={chosenTargets}
      />
      <InstallPathDisclosure
        targets={chosenTargets}
        pathForTarget={pathForTarget}
        note={
          chosenTargets.length > 1
            ? [
                pathNote,
                "若其他所选软件已存在同名未管理目录，将自动跳过以免覆盖本地修改。",
              ]
                .filter(Boolean)
                .join(" ")
            : pathNote
        }
      />
    </Dialog>
  );
}
