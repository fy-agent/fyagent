import { useQueryClient } from "@tanstack/react-query";
import { useCallback, useLayoutEffect, useMemo, useRef, useState } from "react";

import { classNames } from "../../shared/design-system/classNames";
import {
  buildSkillSearchText,
  convergeSelection,
  errorMessage,
  runSequentialBulk,
  skillInstallDestination,
  supportedFoundIn,
  UserFacingError,
} from "../../shared/features/helpers";
import { useFeatures } from "../../shared/features/provider";
import {
  MAX_SKILL_MATRIX_BATCH_OPERATIONS,
  sanitizeSkillBatchAssignmentError,
  skillUpdateErrorMessage,
} from "../../shared/features/skills";
import { useWideFeatureLayout } from "../../shared/features/responsive";
import {
  useAssignmentTargetInstallStates,
  useInstalledSkills,
  useSkillUpdates,
} from "../../shared/features/queries";
import {
  SKILL_TARGET_IDS,
  SKILL_TARGETS,
  type InstalledSkill,
  type SkillBackupEntry,
  type SkillTargetId,
} from "../../shared/features/types";
import { Button } from "../../shared/ui/Button";
import { AnimatePresence } from "../../shared/ui/motion";
import { useDialogState } from "../../shared/ui/useDialogState";
import { PopoverPrimitive } from "../../shared/ui/vendor";
import { ConfirmDialog } from "../../shared/ui/Dialog";
import {
  EmptyState,
  InlineNotice,
  Spinner,
  TooltipProvider,
} from "../../shared/ui/primitives";
import {
  AssignmentTargets,
  PreconfigureDialog,
  AssignmentFeedback,
} from "../../shared/features/controls/AssignmentTargets";
import { AssignmentPanel } from "../../shared/ui/AssignmentPanel";
import {
  settleMatrix,
  verifyMatrixValue,
} from "../../shared/features/controls/matrixVerification";
import {
  matchesInstalledSkill,
  skillMatrixIdentity,
  skillAssignmentItem as bulkItem,
  skillReadbackIdentity,
} from "../../shared/features/assignment-items";
import { useAssignmentRecovery } from "../../shared/features/controls/useAssignmentRecovery";
import { BulkAssignmentDialog } from "../../shared/features/controls/BulkAssignmentDialog";
import {
  executeTrackedAssignment,
  publishAssignmentUndo,
  resolveFreshTargetInstallState,
  useBulkAssignmentActions,
  useSingleAssignmentAction,
  rejectUninstalledMatrixTargets,
} from "../../shared/features/controls/useAssignmentActions";
import {
  resolvePendingMatrixChanges,
  ResourceAssignmentMatrix,
  type ResourceMatrixApplyOutcome,
  type ResourceMatrixChange,
  type ResourceMatrixDraft,
  type ResourceMatrixFailedChange,
  type ResourceMatrixItem,
  type ResourceMatrixSkippedChange,
  type ResourceMatrixTarget,
} from "../../shared/features/controls/ResourceAssignmentMatrix";
import {
  createBulkAssignmentOperationId,
  getBulkAssignmentInFlightLocksSnapshot,
  getBulkAssignmentPendingLocksSnapshot,
  type BulkAssignmentPlan,
} from "../../shared/features/bulk-assignment";
import {
  isChangeSnapshotId,
  type BatchToggleAssignmentResult,
} from "../../shared/features/change-snapshots";
import { notifyUndoableChange } from "../../shared/features/change-snapshots-ui/undoToastStore";
import {
  InstallTargetDialog,
  skillTargetLabel,
} from "../../shared/features/controls/InstallTargetDialog";
import { ExternalLinkButton } from "../../shared/features/controls/ExternalLinkButton";
import { FeatureList, FeatureListItem } from "../../shared/ui/FeatureList";
import { FeatureSearch } from "../../shared/ui/FeatureSearch";
import { FeatureTabPanel, FeatureTabs } from "../../shared/ui/FeatureTabs";
import { SplitPanes } from "../../shared/ui/split";
import { DETAIL_PANE_SIZING } from "../../shared/ui/split/sizing";
import { AuxiliaryDialogs } from "./AuxiliaryDialogs";
import { SkillDetail } from "./SkillDetail";
import { SkillDiscovery } from "./SkillDiscovery";
import {
  githubRepoUrl,
  INSTALLED_SPLIT_LABELS,
  invalidations,
  isMarketSkill,
  type DialogName,
  type SkillsInstalledLayout,
  type SkillsTab,
} from "./skillsShared";

import "./page.css";

function installedItems(
  created: InstalledSkill[],
  observed: InstalledSkill[],
  first: SkillTargetId,
) {
  const seen = new Set<string>();
  return created.map((skill) => {
    const matches = observed.filter((other) => other.id === skill.id);
    const current = matches[0];
    if (
      seen.has(skill.id) ||
      matches.length !== 1 ||
      !matchesInstalledSkill(skill, current, first)
    )
      throw new UserFacingError("安装的 Skill 已变化，请重新核对。");
    seen.add(skill.id);
    return bulkItem(current);
  });
}

function skillDirectoryTail(directory: string): string {
  return directory.split(/[/\\]/).filter(Boolean).at(-1)?.toLowerCase() ?? "";
}

export function SkillsPage() {
  const dialogOriginRef = useRef<HTMLElement | null>(null);
  const menuTriggerRef = useRef<HTMLButtonElement>(null);
  const queryClient = useQueryClient();
  const { ports, installTarget, setInstallTarget, notify } = useFeatures();
  const wideLayout = useWideFeatureLayout();
  const [tab, setTab] = useState<SkillsTab>("installed");
  const [layoutMode, setLayoutMode] = useState<SkillsInstalledLayout>("detail");
  const [matrixDraft, setMatrixDraft] = useState<ResourceMatrixDraft>({});
  const [search, setSearch] = useState("");
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [dialog, setDialog, dialogKey] =
    useDialogState<Exclude<DialogName, null>>();
  const [confirm, setConfirm] = useState<
    | { kind: "uninstall"; skill: InstalledSkill }
    | { kind: "backup"; backup: SkillBackupEntry }
    | { kind: "updateAll" }
    | null
  >(null);
  const [busy, setBusy] = useState(false);
  const [matrixApplying, setMatrixApplying] = useState(false);
  const [matrixEmptyNotice, setMatrixEmptyNotice] = useState<{
    readonly tone: "warning" | "error";
    readonly summary: string;
    readonly details: readonly {
      readonly key: string;
      readonly label: string;
      readonly reason: string;
    }[];
  } | null>(null);
  const [bulkOpen, setBulkOpen] = useState(false);
  const [pendingZipPath, setPendingZipPath, zipKey] = useDialogState<string>();
  const [progress, setProgress] = useState<{
    done: number;
    total: number;
  } | null>(null);
  const writeLock = useRef(false);
  const installedQuery = useInstalledSkills();
  const updatesQuery = useSkillUpdates(false);
  const targetInstallStates = useAssignmentTargetInstallStates(
    bulkOpen || tab === "installed",
  );
  const installed = useMemo(
    () => installedQuery.data ?? [],
    [installedQuery.data],
  );
  const [prevInstalledCount, setPrevInstalledCount] = useState(
    installed.length,
  );
  if (installed.length !== prevInstalledCount) {
    setPrevInstalledCount(installed.length);
    if (installed.length === 0 && Object.keys(matrixDraft).length > 0) {
      setMatrixDraft({});
    }
    if (
      prevInstalledCount === 0 &&
      installed.length > 0 &&
      matrixEmptyNotice !== null
    ) {
      setMatrixEmptyNotice(null);
    }
  }
  const matrixTargets = useMemo<ResourceMatrixTarget[]>(
    () =>
      SKILL_TARGETS.map((target) => ({
        id: target.id,
        label: target.label,
        installed: targetInstallStates[target.id],
      })),
    [targetInstallStates],
  );
  const matrixItems = useMemo<ResourceMatrixItem[]>(
    () =>
      installed.map((skill) => ({
        id: skill.id,
        name: skill.name,
        subtitle:
          skill.repoOwner && skill.repoName
            ? `${skill.repoOwner}/${skill.repoName}`
            : skill.directory && skill.directory !== skill.name
              ? skill.directory
              : undefined,
        identity: skillMatrixIdentity(skill),
        apps: skill.apps,
        readOnlyTargets: skill.readOnlyTargets,
      })),
    [installed],
  );
  const matrixPendingCount = useMemo(
    () =>
      resolvePendingMatrixChanges(matrixDraft, matrixItems, matrixTargets)
        .length,
    [matrixDraft, matrixItems, matrixTargets],
  );
  const updates = useMemo(() => updatesQuery.data ?? [], [updatesQuery.data]);
  const applicableUpdates = useMemo(
    () =>
      updates.filter((update) =>
        installed.some((item) => item.id === update.id),
      ),
    [updates, installed],
  );
  const updatesById = useMemo(
    () => new Map(updates.map((item) => [item.id, item])),
    [updates],
  );
  const filtered = useMemo(() => {
    const query = search.trim().toLocaleLowerCase();
    return query
      ? installed.filter((skill) => buildSkillSearchText(skill).includes(query))
      : installed;
  }, [installed, search]);
  const convergedId = convergeSelection(filtered, selectedId);
  const selected = filtered.find((skill) => skill.id === convergedId) ?? null;

  const refreshAll = useCallback(async () => {
    await Promise.all([
      ...invalidations.map((queryKey) =>
        queryClient.invalidateQueries({ queryKey }),
      ),
      ...(updatesQuery.data === undefined ? [] : [updatesQuery.refetch()]),
    ]);
  }, [queryClient, updatesQuery]);
  const write = async (
    title: string,
    operation: () => Promise<void>,
    notifySuccess = true,
  ) => {
    if (writeLock.current) return;
    writeLock.current = true;
    setBusy(true);
    setMatrixEmptyNotice(null);
    try {
      await operation();
      await refreshAll();
      if (notifySuccess) notify({ tone: "success", title });
    } catch (error) {
      try {
        await refreshAll();
      } catch {
        /* Keep the original failure visible. */
      }
      notify({
        tone: "error",
        title: `${title}失败`,
        description: skillUpdateErrorMessage(error) ?? errorMessage(error),
      });
    } finally {
      setProgress(null);
      setBusy(false);
      writeLock.current = false;
    }
  };
  const checkUpdates = async () => {
    try {
      const result = await updatesQuery.refetch({ throwOnError: true });
      notify({
        tone: "info",
        title: result.data?.length
          ? `发现 ${result.data.length} 个更新`
          : "所有 Skills 均为最新",
      });
    } catch (error) {
      notify({
        tone: "error",
        title: "检查更新失败",
        description: errorMessage(error),
      });
    }
  };
  const updateAll = () =>
    write("批量更新完成", async () => {
      const result = await runSequentialBulk(
        applicableUpdates.map((item) => item.id),
        async (id) => {
          try {
            return await ports.skills.update(id);
          } catch (error) {
            const message = skillUpdateErrorMessage(error);
            if (message) throw new UserFacingError(message);
            throw error;
          }
        },
        (done, total) => setProgress({ done, total }),
      );
      if (result.failures.length) {
        const details = result.failures
          .map((failure) => failure.error)
          .filter((message) => message !== "请稍后重试。")
          .join(" ");
        throw new UserFacingError(
          `${result.failures.length} 项失败，${result.successes.length} 项成功${details ? `。${details}` : ""}`,
        );
      }
    });
  const readBulkSkillItems = useCallback(
    async () => (await ports.skills.getInstalled()).map(bulkItem),
    [ports.skills],
  );
  const refetchPage = installedQuery.refetch;
  const readPage = useCallback(
    async () =>
      ((await refetchPage({ throwOnError: true })).data ?? []).map(bulkItem),
    [refetchPage],
  );
  const recovery = useAssignmentRecovery(
    "Skills",
    ports.changeSnapshots,
    readPage,
  );
  const assignmentBusy = busy || recovery.blocked;
  // The directory scan can outlive the render or the page that started it.
  const installBlocked = useRef(recovery.blocked);
  useLayoutEffect(() => {
    installBlocked.current = recovery.blocked;
    return () => {
      installBlocked.current = true;
    };
  }, [recovery.blocked]);
  const bulkActions = useBulkAssignmentActions({
    kind: "Skills",
    assignTargetId: "skill.bulk",
    ports,
    recovery,
    writeLockRef: writeLock,
    setBusy,
    readItems: readBulkSkillItems,
    refresh: refreshAll,
  });
  const singleToggle = useSingleAssignmentAction<InstalledSkill>({
    kind: "Skills",
    ports,
    recovery,
    writeLockRef: writeLock,
    setBusy,
    readItems: readBulkSkillItems,
    toBulkItem: bulkItem,
    refresh: refreshAll,
  });
  const toggle = (
    skill: InstalledSkill,
    app: SkillTargetId,
    enabled: boolean,
  ) => void singleToggle.toggleSingle(skill, app, enabled);
  const assignmentPanel = selected && (
    <AssignmentTargets
      key={selected.id}
      item={bulkItem(selected)}
      installed={targetInstallStates}
      targets={SKILL_TARGETS}
      busy={assignmentBusy}
      locked={singleToggle.getLockedTargetsForServer(selected.id)}
      originRef={dialogOriginRef}
      onToggle={(id, enabled, intent) =>
        void singleToggle.toggleSingle(selected, id, enabled, intent)
      }
    >
      {(targets, disabledTargets) => (
        <AssignmentPanel
          dialogOriginRef={dialogOriginRef}
          apps={selected.apps}
          disabled={assignmentBusy}
          disabledTargets={disabledTargets}
          labelSuffix="Skill 分配"
          onToggle={(app, enabled) => toggle(selected, app, enabled)}
          targets={targets}
        />
      )}
    </AssignmentTargets>
  );
  const applyMatrixChanges = async (
    changes: readonly ResourceMatrixChange[],
  ): Promise<ResourceMatrixApplyOutcome> => {
    if (writeLock.current || recovery.blocked) {
      throw new UserFacingError("另一项操作仍在执行，请稍后重试。");
    }
    writeLock.current = true;
    setBusy(true);
    setMatrixApplying(true);
    setMatrixEmptyNotice(null);
    let applied = 0;
    let skippedReadOnly = 0;
    const failed: ResourceMatrixFailedChange[] = [];
    const skippedItems: ResourceMatrixSkippedChange[] = [];
    try {
      let latest = await ports.skills.getInstalled();
      const requestedOps: Array<{
        change: ResourceMatrixChange;
        target: SkillTargetId;
        current: InstalledSkill;
        currentIdentity: string;
        parsedIdentity?: Record<string, unknown>;
      }> = [];

      for (const change of changes) {
        const target = SKILL_TARGET_IDS.find((id) => id === change.targetId);
        if (!target) {
          failed.push({
            itemId: change.itemId,
            itemName: change.itemName,
            targetId: change.targetId,
            targetLabel: change.targetLabel,
            reason: "目标软件不受支持",
          });
          continue;
        }
        const current = latest.find((entry) => entry.id === change.itemId);
        if (!current) {
          failed.push({
            itemId: change.itemId,
            itemName: change.itemName,
            targetId: change.targetId,
            targetLabel: change.targetLabel,
            reason: "资源已不存在，未应用更改",
            drifted: true,
          });
          continue;
        }
        const currentIdentity = skillMatrixIdentity(current);
        if (
          change.identity !== undefined &&
          currentIdentity !== change.identity
        ) {
          failed.push({
            itemId: change.itemId,
            itemName: change.itemName,
            targetId: change.targetId,
            targetLabel: change.targetLabel,
            reason: "资源内容已变化，未应用更改，请核对后重新选择",
            drifted: true,
          });
          continue;
        }
        if (current.readOnlyTargets?.includes(target)) {
          skippedReadOnly += 1;
          skippedItems.push({
            itemId: change.itemId,
            itemName: current.name,
            targetId: change.targetId,
            targetLabel: change.targetLabel,
            reason: "只读链接资源，已跳过",
          });
          continue;
        }
        if (
          change.verifyOnly ||
          Boolean(current.apps[target]) === change.enabled
        ) {
          const failure = await verifyMatrixValue(
            ports,
            "skill.bulk",
            target,
            change,
            bulkItem(current),
          );
          if (failure) failed.push(failure);
          continue;
        }
        let parsedIdentity: Record<string, unknown> | undefined;
        try {
          const parsed = JSON.parse(currentIdentity);
          if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
            parsedIdentity = parsed as Record<string, unknown>;
          }
        } catch {
          parsedIdentity = undefined;
        }
        requestedOps.push({
          change,
          target,
          current,
          currentIdentity,
          parsedIdentity,
        });
      }

      const pendingOps = await rejectUninstalledMatrixTargets(
        ports,
        requestedOps,
        failed,
      );
      if (pendingOps.length > MAX_SKILL_MATRIX_BATCH_OPERATIONS) {
        for (const { change } of pendingOps) {
          failed.push({
            itemId: change.itemId,
            itemName: change.itemName,
            targetId: change.targetId,
            targetLabel: change.targetLabel,
            reason: "单次最多分配 512 项，请分批应用。",
          });
        }
      } else if (pendingOps.length > 0) {
        const operationId = createBulkAssignmentOperationId();
        let writeErrorMessage: string | null = null;
        let uncommitted = false;
        let response: BatchToggleAssignmentResult | undefined;
        try {
          response = await ports.changeSnapshots.batchToggleSkillApp({
            operationId,
            operations: pendingOps.map(
              ({ change, target, parsedIdentity }) => ({
                id: change.itemId,
                target,
                enabled: change.enabled,
                ...(parsedIdentity ? { expectedIdentity: parsedIdentity } : {}),
              }),
            ),
          });
        } catch (error) {
          uncommitted = Boolean(
            error &&
              typeof error === "object" &&
              "outcome" in error &&
              error.outcome === "uncommitted",
          );
          writeErrorMessage =
            error instanceof UserFacingError
              ? error.message
              : sanitizeSkillBatchAssignmentError(error);
        }

        let readbackOk = false;
        try {
          latest = await ports.skills.getInstalled();
          readbackOk = true;
        } catch {
          try {
            latest = await ports.skills.getInstalled();
            readbackOk = true;
          } catch {
            readbackOk = false;
          }
        }

        const inspected = pendingOps.map(
          ({ change, target, current, currentIdentity }) => {
            const observed = readbackOk
              ? latest.find((entry) => entry.id === change.itemId)
              : undefined;
            const observedIdentity = observed
              ? skillMatrixIdentity(observed)
              : undefined;
            const identityValid =
              observed !== undefined &&
              (observedIdentity === currentIdentity ||
                (current.contentHash == null &&
                  skillReadbackIdentity(observed) ===
                    skillReadbackIdentity(current)));

            return { change, target, observed, identityValid };
          },
        );
        const received = writeErrorMessage === null && readbackOk;
        const mismatch = inspected.some(
          ({ change, target, observed, identityValid }) =>
            !identityValid || observed?.apps[target] !== change.enabled,
        );
        const result = uncommitted
          ? null
          : await settleMatrix(
              recovery,
              "skill.bulk",
              operationId,
              pendingOps,
              response,
              received,
              mismatch,
            );
        const snapshotId =
          result === null
            ? response?.snapshotId
            : typeof result === "object" && !result.recovering
              ? result.snapshotId
              : null;
        const confirmedApps = new Set<SkillTargetId>();
        let batchConfirmed = 0;

        for (const [
          index,
          { change, target, observed, identityValid },
        ] of inspected.entries()) {
          if (result === "pending_verification") {
            failed.push({
              itemId: change.itemId,
              targetId: target,
              pendingVerification: true,
              reason: "未能确认分配结果，请重新读取后再操作。",
            });
            continue;
          }
          if (result === "conflict") {
            const observedMissing = readbackOk && observed === undefined;
            const observedDrifted =
              readbackOk && observed !== undefined && !identityValid;
            failed.push({
              itemId: change.itemId,
              itemName: change.itemName,
              targetId: target,
              targetLabel: change.targetLabel,
              reason: observedMissing
                ? "资源已被移除，未应用更改，请刷新核对。"
                : observedDrifted
                  ? "资源内容已变化，未应用更改，请刷新核对。"
                  : "分配结果与当前配置不一致。请核对后重新预览。",
              ...(received || observedMissing || observedDrifted
                ? { drifted: true }
                : {}),
            });
            continue;
          }
          if (result !== null && !result.changed.has(index)) continue;
          if (
            result !== null ||
            (received &&
              observed &&
              identityValid &&
              Boolean(observed.apps[target]) === change.enabled)
          ) {
            applied += 1;
            batchConfirmed += 1;
            confirmedApps.add(target);
          } else {
            const observedMissing = readbackOk && observed === undefined;
            const identityDrifted =
              readbackOk && observed !== undefined && !identityValid;
            const drifted = observedMissing || identityDrifted;
            failed.push({
              itemId: change.itemId,
              itemName: change.itemName,
              targetId: change.targetId,
              targetLabel: change.targetLabel,
              reason: observedMissing
                ? writeErrorMessage !== null
                  ? "资源已被移除，未应用更改，请刷新核对"
                  : "写入后资源已不存在，请刷新核对"
                : identityDrifted
                  ? writeErrorMessage !== null
                    ? "资源内容已变化，未应用更改，请刷新核对"
                    : "写入后资源内容发生变化，请刷新核对"
                  : writeErrorMessage !== null
                    ? writeErrorMessage || "写入失败，请刷新状态后重试"
                    : !readbackOk
                      ? "写入后读取最新状态失败，请刷新确认"
                      : "分配状态未生效，请刷新后重试",
              ...(drifted ? { drifted: true } : {}),
            });
          }
        }

        if (isChangeSnapshotId(snapshotId) && batchConfirmed > 0) {
          notifyUndoableChange({
            snapshotId,
            summary: `批量更新 ${batchConfirmed} 项 Skill 分配`,
            apps: [...confirmedApps],
          });
        }
      }
      if (failed.length > 0) {
        const pendingCount = failed.filter(
          (entry) => entry.pendingVerification,
        ).length;
        const driftedOnly = failed.every((entry) => entry.drifted);
        setMatrixEmptyNotice({
          tone: "warning",
          summary: `已应用 ${applied} 项，${failed.length} 项未完成，${
            pendingCount > 0
              ? `${pendingCount} 项仍待核对，已暂停重复提交。`
              : driftedOnly
                ? "资源已变化，未自动应用，请核对后重新选择。"
                : "未能确认最终结果，请刷新状态后核对。"
          }`,
          details: failed.map((entry, index) => ({
            key: `${entry.itemId}:${entry.targetId}:${index}`,
            label: `${entry.itemName ?? entry.itemId} · ${entry.targetLabel ?? entry.targetId}`,
            reason: entry.reason ?? "写入或状态确认失败",
          })),
        });
      }
      return { applied, failed, skippedReadOnly, skippedItems };
    } finally {
      try {
        await refreshAll();
      } catch {
        /* Release lock even if refresh fails. */
      } finally {
        setMatrixApplying(false);
        setBusy(false);
        writeLock.current = false;
      }
    }
  };
  const pickAndInstallZip = async () => {
    if (writeLock.current || recovery.blocked) return;
    writeLock.current = true;
    setBusy(true);
    let path: string | null;
    try {
      path = await ports.skills.pickZip();
    } catch (error) {
      notify({
        tone: "error",
        title: "ZIP 选择失败",
        description: errorMessage(error),
      });
      return;
    } finally {
      setBusy(false);
      writeLock.current = false;
    }
    if (!path) return;
    setPendingZipPath(path);
  };

  const installForTargets = async ({
    subject,
    singleSuccessTitle,
    targets,
    installFirst,
  }: {
    subject: string;
    singleSuccessTitle: string;
    targets: readonly SkillTargetId[];
    installFirst: (first: SkillTargetId) => Promise<InstalledSkill[]>;
  }) => {
    const [first, ...rest] = targets;
    if (!first) return;
    // The IDs of a ZIP are not known until installation. Avoid repeating
    // the first installation while a requested destination is unresolved.
    const checkTargets = () => {
      if (
        installBlocked.current ||
        [
          ...Object.values(getBulkAssignmentPendingLocksSnapshot()),
          ...Object.values(getBulkAssignmentInFlightLocksSnapshot()),
        ].some(
          (lock) =>
            lock.kind === "Skills" &&
            targets.some((target) => target === lock.target),
        )
      )
        throw new UserFacingError("请先核对上次的分配结果，再安装到这些软件。");
    };
    checkTargets();
    setInstallTarget(first);

    // Snapshot unmanaged local directories BEFORE installFirst() registers the
    // new directory in managed_dirs; otherwise scanUnmanaged() skips any
    // directory name once it becomes managed and would miss unmanaged copies on
    // the remaining targets.
    let unmanagedByDir: Map<string, Set<SkillTargetId>> | null = null;
    if (rest.length > 0) {
      try {
        const unmanaged = await ports.skills.scanUnmanaged();
        unmanagedByDir = new Map();
        for (const item of unmanaged) {
          const dirKey = skillDirectoryTail(item.directory);
          if (!dirKey) continue;
          const foundTargets = supportedFoundIn(item.foundIn);
          if (foundTargets.length === 0) continue;
          const existingSet =
            unmanagedByDir.get(dirKey) ?? new Set<SkillTargetId>();
          for (const target of foundTargets) existingSet.add(target);
          unmanagedByDir.set(dirKey, existingSet);
        }
      } catch {
        // Do not blindly overwrite extra targets if local directory conflict
        // inspection fails.
        unmanagedByDir = null;
      }
      // Another page can submit while the directory scan is in flight.
      checkTargets();
    }

    const created = await installFirst(first);

    if (!created.length) {
      notify({
        tone: "info",
        title: rest.length
          ? "未向其余软件分配 Skill"
          : `${subject}已存在，已跳过重复安装`,
        ...(rest.length
          ? {
              description:
                "首目标已存在同名目录或未返回新安装的 Skill，其余软件未同步。请在「已安装」列表中核对后分配。",
            }
          : {}),
      });
      return;
    }

    const installedTargets: SkillTargetId[] = [first];
    const skippedConflict: SkillTargetId[] = [];
    const failedTargets: SkillTargetId[] = [];

    const destinations = rest.filter((target) => {
      if (!unmanagedByDir) {
        failedTargets.push(target);
        return false;
      }
      if (
        created.some((skill) =>
          unmanagedByDir.get(skillDirectoryTail(skill.directory))?.has(target),
        )
      ) {
        skippedConflict.push(target);
        return false;
      }
      return true;
    });
    if (destinations.length) {
      let items: BulkAssignmentPlan["items"];
      try {
        items = installedItems(
          created,
          await ports.skills.getInstalled(),
          first,
        );
      } catch {
        notify({
          tone: "info",
          title: "未能核对刚安装的 Skill",
          description: `未完成：${destinations.map(skillTargetLabel).join("、")}。请在「已安装」中核对后重新分配，无需重复安装。`,
        });
        return;
      }
      for (const [index, extraTarget] of destinations.entries()) {
        try {
          const plan: BulkAssignmentPlan = {
            items,
            target: extraTarget,
            enabled: true,
            operationId: createBulkAssignmentOperationId(),
          };
          if (items.every((item) => item.apps[extraTarget] === true)) {
            if (await bulkActions.onVerifyUnchanged(plan))
              installedTargets.push(extraTarget);
            else failedTargets.push(extraTarget);
            continue;
          }
          if (
            items.some((item) => item.readOnlyTargets?.includes(extraTarget)) ||
            (await resolveFreshTargetInstallState(ports, extraTarget)) !==
              "installed"
          ) {
            failedTargets.push(extraTarget);
            continue;
          }
          let linked = new Set<string>();
          const outcome = await executeTrackedAssignment(
            "Skills",
            plan,
            ports,
            async () => {
              const observed = await readBulkSkillItems();
              linked = new Set(
                observed
                  .filter((item) => item.readOnlyTargets?.includes(extraTarget))
                  .map((item) => item.id),
              );
              return observed;
            },
            recovery,
          );
          if (!outcome || outcome.pendingVerificationCount) {
            notify({
              tone: "info",
              title: `${skillTargetLabel(extraTarget)} 的分配结果待核对`,
              description:
                "已暂停后续分配。请在已安装列表核对结果，无需重复安装。",
            });
            return;
          }
          const complete =
            outcome.results.length === items.length &&
            outcome.results.every(
              (row) => row.status === "confirmed" || row.status === "unchanged",
            );
          let presented = false;
          const present = () => {
            presented = true;
            publishAssignmentUndo("Skills", plan, outcome);
            return complete
              ? null
              : {
                  tone: "warning" as const,
                  text: "部分分配未完成，请核对最新状态后重新预览。",
                };
          };
          if (outcome.present) outcome.present(present);
          else present();
          if (!presented) return;
          if (outcome.conflictCount) {
            failedTargets.push(...destinations.slice(index));
            break;
          }
          if (!complete) {
            failedTargets.push(extraTarget);
            continue;
          }
          installedTargets.push(extraTarget);
          // Carry forward only this confirmed projection. A managed link
          // becomes read-only, but unrelated drift must fail the next pre-read.
          const confirmed = new Set(
            outcome.results
              .filter((row) => row.status === "confirmed")
              .map((row) => row.id),
          );
          items = items.map((item) => ({
            ...item,
            apps: { ...item.apps, [extraTarget]: true },
            ...(confirmed.has(item.id) && linked.has(item.id)
              ? {
                  readOnlyTargets: [
                    ...(item.readOnlyTargets ?? []),
                    extraTarget,
                  ],
                }
              : {}),
          }));
        } catch {
          failedTargets.push(extraTarget);
        }
      }
    }

    const parts = [
      `已完成：${installedTargets.map(skillTargetLabel).join("、")}`,
    ];
    if (skippedConflict.length > 0) {
      parts.push(
        `存在同名本地目录已跳过（未覆盖）：${skippedConflict.map(skillTargetLabel).join("、")}（可先通过「导入本地 Skill」收录后再分配）`,
      );
    }
    if (failedTargets.length > 0) {
      parts.push(`未完成：${failedTargets.map(skillTargetLabel).join("、")}`);
    }

    if (failedTargets.length > 0) {
      notify({
        tone: "info",
        title: "部分软件安装未完成",
        description: `${parts.join("；")}。请在「已安装」中核对后重新分配。`,
      });
      return;
    }

    if (skippedConflict.length > 0) {
      notify({
        tone: "info",
        title: `${subject}已安装到 ${installedTargets.map(skillTargetLabel).join("、")}（部分跳过）`,
        description: `${parts.join("；")}。`,
      });
      return;
    }

    notify({
      tone: "success",
      title:
        installedTargets.length > 1
          ? `${subject}已安装到 ${installedTargets.map(skillTargetLabel).join("、")}`
          : singleSuccessTitle,
    });
  };

  return (
    <div
      className="fy-feature-page fy-split-page fy-skills-page"
      data-testid="skills-page"
      aria-label="Skills"
    >
      <header className="fy-feature-header">
        <h1 className="fy-skills-page-title">Skills 管理</h1>
        <FeatureTabs
          id="skills-view-tabs"
          label="Skills 视图"
          value={tab}
          disabled={matrixApplying}
          onChange={(nextTab) => {
            if (!matrixApplying) setTab(nextTab);
          }}
          options={[
            { id: "installed", label: "已安装" },
            { id: "discovery", label: "发现" },
          ]}
        />
        <div className="fy-feature-actions">
          <Button
            disabled={busy}
            dialogOriginRef={dialogOriginRef}
            onClick={() => setDialog("unmanaged")}
          >
            导入本地 Skill
          </Button>
          <Button
            disabled={assignmentBusy}
            dialogOriginRef={dialogOriginRef}
            onClick={() => void pickAndInstallZip()}
          >
            从 ZIP 安装
          </Button>
          <Button
            disabled={assignmentBusy || !installed.length}
            dialogOriginRef={dialogOriginRef}
            onClick={() => setBulkOpen(true)}
          >
            批量分配
          </Button>
          <Button
            onClick={checkUpdates}
            disabled={busy || updatesQuery.isFetching}
          >
            检查更新
          </Button>
          {applicableUpdates.length > 0 && (
            <Button
              className="fy-control-button-primary"
              dialogOriginRef={dialogOriginRef}
              onClick={() => setConfirm({ kind: "updateAll" })}
              disabled={busy}
            >
              更新全部 · {applicableUpdates.length}
            </Button>
          )}
          <PopoverPrimitive.Root
            open={!matrixApplying && dialog === "more"}
            onOpenChange={(open) => {
              if (matrixApplying) return;
              setDialog((current) =>
                open ? "more" : current === "more" ? null : current,
              );
            }}
          >
            <PopoverPrimitive.Trigger asChild>
              <Button ref={menuTriggerRef} disabled={matrixApplying}>
                更多
              </Button>
            </PopoverPrimitive.Trigger>
            <PopoverPrimitive.Portal>
              <PopoverPrimitive.Content
                className="fy-feature-menu-popover"
                align="end"
                sideOffset={8}
                aria-label="更多 Skill 操作"
              >
                <Button
                  dialogOriginRef={dialogOriginRef}
                  dialogReturnRef={menuTriggerRef}
                  onClick={() => setDialog("backups")}
                >
                  备份恢复
                </Button>
                <Button
                  dialogOriginRef={dialogOriginRef}
                  dialogReturnRef={menuTriggerRef}
                  onClick={() => setDialog("settings")}
                >
                  Skill 设置
                </Button>
              </PopoverPrimitive.Content>
            </PopoverPrimitive.Portal>
          </PopoverPrimitive.Root>
        </div>
      </header>
      {progress && (
        <>
          <div
            className="fy-feature-progress"
            aria-label={`进度 ${progress.done}/${progress.total}`}
          >
            <span
              style={{
                width: `${progress.total ? (progress.done / progress.total) * 100 : 0}%`,
              }}
            />
          </div>
          <p className="fy-feature-description">
            正在处理 {progress.done}/{progress.total}
          </p>
        </>
      )}
      {recovery.notice}
      <AnimatePresence>
        {bulkOpen && (
          <BulkAssignmentDialog
            key="skills-bulk"
            kind="Skills"
            originRef={dialogOriginRef}
            busy={busy}
            items={installed.map(bulkItem)}
            targetInstallStates={targetInstallStates}
            onClose={() => setBulkOpen(false)}
            onExecute={bulkActions.onExecute}
            onVerifyUnchanged={bulkActions.onVerifyUnchanged}
            onVerifyPending={bulkActions.onVerifyPending}
            onRefresh={bulkActions.onRefresh}
          />
        )}
      </AnimatePresence>
      <FeatureTabPanel
        tabsId="skills-view-tabs"
        value="installed"
        layout="workspace"
        active={tab === "installed"}
        unmountOnExit
      >
        <>
          {installedQuery.error && installedQuery.data !== undefined && (
            <InlineNotice tone="error">
              刷新失败，正在显示上一次成功加载的数据：
              {errorMessage(installedQuery.error)}
            </InlineNotice>
          )}
          {installedQuery.isLoading ? (
            <EmptyState title="正在加载 Skills">
              <Spinner />
            </EmptyState>
          ) : installedQuery.error && installedQuery.data === undefined ? (
            <EmptyState
              title="无法加载 Skills"
              description={errorMessage(installedQuery.error)}
              actions={
                <Button onClick={() => void installedQuery.refetch()}>
                  重试
                </Button>
              }
            />
          ) : installed.length === 0 ? (
            <>
              {matrixEmptyNotice ? (
                <InlineNotice tone={matrixEmptyNotice.tone}>
                  <div className="fy-matrix-feedback">
                    <p className="fy-matrix-feedback-summary">
                      {matrixEmptyNotice.summary}
                    </p>
                    {matrixEmptyNotice.details.length > 0 ? (
                      <ul
                        className="fy-matrix-feedback-list"
                        aria-label="变更执行明细"
                      >
                        {matrixEmptyNotice.details.map((detail) => (
                          <li
                            key={detail.key}
                            className="fy-matrix-feedback-item"
                          >
                            <strong>{detail.label}</strong>
                            <span>：{detail.reason}</span>
                          </li>
                        ))}
                      </ul>
                    ) : null}
                  </div>
                </InlineNotice>
              ) : null}
              <EmptyState
                title="还没有安装 Skill"
                description="从发现页、ZIP 或已安装的应用中导入第一个 Skill。"
                actions={
                  <Button
                    className="fy-control-button-primary"
                    onClick={() => setTab("discovery")}
                  >
                    浏览发现
                  </Button>
                }
              />
            </>
          ) : (
            <div className="fy-feature-workspace">
              <div className="fy-feature-toolbar fy-installed-toolbar">
                {layoutMode === "detail" ? (
                  <FeatureSearch
                    ariaLabel="搜索已安装 Skills"
                    placeholder="搜索名称、说明或仓库"
                    value={search}
                    onValueChange={setSearch}
                  />
                ) : null}
                <div
                  className="fy-view-mode-switch"
                  role="group"
                  aria-label="Skills 已安装视图切换"
                >
                  <Button
                    className={classNames(
                      "fy-view-mode-button",
                      layoutMode === "detail" && "fy-view-mode-button-active",
                    )}
                    aria-pressed={layoutMode === "detail"}
                    disabled={matrixApplying}
                    onClick={() => {
                      if (!matrixApplying) setLayoutMode("detail");
                    }}
                  >
                    列表详情
                  </Button>
                  <Button
                    className={classNames(
                      "fy-view-mode-button",
                      layoutMode === "matrix" && "fy-view-mode-button-active",
                    )}
                    aria-pressed={layoutMode === "matrix"}
                    disabled={matrixApplying}
                    onClick={() => {
                      if (!matrixApplying) setLayoutMode("matrix");
                    }}
                  >
                    分配矩阵
                  </Button>
                </div>
              </div>
              {layoutMode === "detail" && matrixPendingCount > 0 ? (
                <InlineNotice tone="info">
                  分配矩阵中保留了 {matrixPendingCount}{" "}
                  项未提交草稿，切回「分配矩阵」可继续核对或应用。
                </InlineNotice>
              ) : null}
              {layoutMode === "detail" && selected && (
                <AssignmentFeedback
                  item={bulkItem(selected)}
                  actions={singleToggle}
                  items={installed.map(bulkItem)}
                  busy={assignmentBusy}
                />
              )}
              {layoutMode === "matrix" ? (
                <TooltipProvider delayDuration={250} skipDelayDuration={100}>
                  <ResourceAssignmentMatrix
                    kind="Skills"
                    items={matrixItems.map((item) => ({
                      ...item,
                      lockedTargets: singleToggle.getLockedTargetsForServer(
                        item.id,
                      ),
                    }))}
                    targets={matrixTargets}
                    busy={assignmentBusy}
                    draft={matrixDraft}
                    onDraftChange={setMatrixDraft}
                    onSelectItem={(itemId) => {
                      setSearch("");
                      setSelectedId(itemId);
                      setLayoutMode("detail");
                    }}
                    onApplyChanges={applyMatrixChanges}
                  />
                </TooltipProvider>
              ) : filtered.length === 0 ? (
                <EmptyState
                  title="没有匹配的 Skill"
                  description="请调整搜索关键词"
                />
              ) : (
                <SplitPanes
                  {...DETAIL_PANE_SIZING}
                  separatorLabels={INSTALLED_SPLIT_LABELS}
                >
                  <section
                    className="fy-feature-panel fy-feature-list-panel"
                    aria-label="已安装 Skills 列表"
                  >
                    <h2>已安装 · {installed.length}</h2>
                    <FeatureList id="skills-installed-list">
                      {filtered.map((skill) => (
                        <FeatureListItem
                          key={skill.id}
                          selected={skill.id === selected?.id}
                          title={skill.name}
                          onSelect={() => setSelectedId(skill.id)}
                        >
                          {skill.description && (
                            <span>{skill.description}</span>
                          )}
                          {skill.preconfiguredTargets?.length ? (
                            <span>
                              {skill.preconfiguredTargets.length} 个预配置
                            </span>
                          ) : null}
                        </FeatureListItem>
                      ))}
                    </FeatureList>
                  </section>
                  {selected && (
                    <SkillDetail
                      originRef={dialogOriginRef}
                      key={selected.id}
                      skill={selected}
                      update={updatesById.get(selected.id)}
                      busy={busy}
                      onToggle={(app, enabled) =>
                        toggle(selected, app, enabled)
                      }
                      onUpdate={() =>
                        void write("Skill 更新完成", async () => {
                          await ports.skills.update(selected.id);
                        })
                      }
                      onUninstall={() =>
                        setConfirm({ kind: "uninstall", skill: selected })
                      }
                      showAssignment={!wideLayout}
                      assignmentPanel={assignmentPanel}
                    />
                  )}
                  {selected && wideLayout && (
                    <section className="fy-feature-panel fy-feature-assign-scroll">
                      {assignmentPanel}
                      <hr />
                    </section>
                  )}
                </SplitPanes>
              )}
            </div>
          )}
        </>
      </FeatureTabPanel>
      <FeatureTabPanel
        tabsId="skills-view-tabs"
        value="discovery"
        layout="workspace"
        active={tab === "discovery"}
        unmountOnExit
      >
        <SkillDiscovery
          busy={assignmentBusy}
          defaultTarget={installTarget}
          onInstall={(skill, targets) =>
            write(
              `${skill.name} 安装`,
              async () => {
                if (isMarketSkill(skill)) {
                  const slug = skill.slug ?? skill.repoName;
                  await installForTargets({
                    subject: skill.name,
                    singleSuccessTitle: `${skill.name} 已安装`,
                    targets,
                    installFirst: (first) =>
                      ports.skills.installSkillHub(slug, first),
                  });
                } else {
                  const spec = {
                    key: skill.key,
                    name: skill.name,
                    description: skill.description,
                    directory: skill.directory,
                    readmeUrl: skill.readmeUrl ?? null,
                    repoOwner: skill.repoOwner,
                    repoName: skill.repoName,
                    repoBranch: skill.repoBranch,
                  };
                  await installForTargets({
                    subject: skill.name,
                    singleSuccessTitle: `${skill.name} 已安装`,
                    targets,
                    installFirst: async (first) => [
                      await ports.skills.install(spec, first),
                    ],
                  });
                }
              },
              false,
            )
          }
        />
      </FeatureTabPanel>
      <AnimatePresence>
        {pendingZipPath ? (
          <InstallTargetDialog
            key={zipKey}
            originRef={dialogOriginRef}
            title="从 ZIP 安装"
            busy={busy}
            defaultTarget={installTarget}
            pathForTarget={(target) => skillInstallDestination(target)}
            pathNote="具体文件夹名由 ZIP 内的 Skill 决定。"
            onCancel={() => setPendingZipPath(null)}
            onConfirm={(targets) => {
              const path = pendingZipPath;
              setPendingZipPath(null);
              void write(
                "ZIP 安装",
                async () => {
                  await installForTargets({
                    subject: "ZIP 中的 Skill",
                    singleSuccessTitle: "ZIP 安装完成",
                    targets,
                    installFirst: (first) =>
                      ports.skills.installFromZip(path, first),
                  });
                },
                false,
              );
            }}
          />
        ) : null}
      </AnimatePresence>
      <AnimatePresence>
        {dialog && dialog !== "more" && (
          <AuxiliaryDialogs
            key={dialogKey}
            originRef={dialogOriginRef}
            name={dialog}
            close={() => setDialog(null)}
            installTarget={installTarget}
            busy={busy}
            write={write}
            onViewInstalled={(id) => {
              setDialog(null);
              setTab("installed");
              setLayoutMode("detail");
              setSearch("");
              setSelectedId(id ?? null);
            }}
            setConfirm={setConfirm}
          />
        )}
      </AnimatePresence>
      <PreconfigureDialog
        kind="Skill"
        busy={busy}
        actions={singleToggle}
        originRef={dialogOriginRef}
      />
      <ConfirmDialog
        originRef={dialogOriginRef}
        open={confirm !== null}
        title={
          confirm?.kind === "uninstall"
            ? `卸载 ${confirm.skill.name}`
            : confirm?.kind === "backup"
              ? `删除 ${confirm.backup.skill.name} 的备份`
              : confirm?.kind === "updateAll"
                ? `更新 ${applicableUpdates.length} 个 Skill？`
                : "确认操作"
        }
        description={
          confirm?.kind === "uninstall"
            ? "将从管理列表及已启用的应用中移除。"
            : confirm?.kind === "backup"
              ? "删除后无法从该备份恢复。"
              : confirm?.kind === "updateAll"
                ? "更新会用仓库里的内容替换本地目录。本地改过的地方只保留在备份里。"
                : ""
        }
        danger={confirm?.kind !== "updateAll"}
        pending={busy}
        onCancel={() => setConfirm(null)}
        onConfirm={async () => {
          const action = confirm;
          if (!action) return;
          if (action.kind === "uninstall")
            await write("Skill 已卸载", async () => {
              await ports.skills.uninstall(action.skill.id);
            });
          else if (action.kind === "backup")
            await write("备份已删除", async () => {
              await ports.skills.deleteBackup(action.backup.backupId);
            });
          else if (action.kind === "updateAll") {
            setConfirm(null);
            await updateAll();
            return;
          }
          setConfirm(null);
        }}
      >
        {confirm?.kind === "updateAll" && (
          <ul aria-label="将要更新的 Skill" className="fy-skills-update-list">
            {applicableUpdates.map((update) => {
              const skill = installed.find((item) => item.id === update.id);
              const name = skill?.name ?? update.name;
              const repo =
                skill?.repoOwner && skill?.repoName
                  ? `${skill.repoOwner}/${skill.repoName}`
                  : null;
              const repoUrl =
                skill?.readmeUrl ??
                (skill?.repoOwner && skill?.repoName
                  ? githubRepoUrl(skill.repoOwner, skill.repoName)
                  : null);
              return (
                <li key={update.id} className="fy-skills-update-item">
                  <span className="fy-skills-update-name">{name}</span>
                  {repo &&
                    (repoUrl ? (
                      <ExternalLinkButton
                        url={repoUrl}
                        className="fy-skills-update-repo"
                      >
                        {repo}
                      </ExternalLinkButton>
                    ) : (
                      <span className="fy-skills-update-repo">{repo}</span>
                    ))}
                </li>
              );
            })}
          </ul>
        )}
      </ConfirmDialog>
    </div>
  );
}
