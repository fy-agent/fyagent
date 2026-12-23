import { useQueries, useQueryClient } from "@tanstack/react-query";
import { useCallback, useMemo, useRef, useState } from "react";
import {
  mcpAssignmentItem,
  skillAssignmentItem,
} from "../../shared/features/assignment-items";
import type { PendingAssignment } from "../../shared/features/change-snapshots";
import {
  AssignmentFeedback,
  AssignmentTargets,
  PreconfigureDialog,
} from "../../shared/features/controls/AssignmentTargets";
import {
  useSingleAssignmentAction,
  useSingleMcpAssignmentAction,
} from "../../shared/features/controls/useAssignmentActions";
import { useAssignmentRecovery } from "../../shared/features/controls/useAssignmentRecovery";
import {
  MCP_TARGETS,
  PRODUCT_DIRECTORY,
  SKILL_TARGETS,
} from "../../shared/features/directory";
import {
  errorMessage,
  isNativeOnlyError,
  sanitizeMcpConfigurationError,
  UserFacingError,
} from "../../shared/features/helpers";
import { useFeatures } from "../../shared/features/provider";
import {
  featureKeys,
  useInstalledSkills,
  useMcpServers,
  useSkillUpdates,
} from "../../shared/features/queries";
import { skillUpdateErrorMessage } from "../../shared/features/skills";
import {
  type InstalledSkill,
  type McpServer,
  type SkillTargetId,
} from "../../shared/features/types";
import { AssignmentPanel } from "../../shared/ui/AssignmentPanel";
import { Button } from "../../shared/ui/Button";
import { ConfirmDialog, Dialog } from "../../shared/ui/Dialog";
import { usePersistentVisibility } from "../../shared/ui/PersistentSurface";
import { WorkBuddyTrustDialog } from "../../shared/ui/WorkBuddyTrustDialog";
import type { CatalogEntry, CatalogSource } from "./persona-catalog";
import {
  skillSourceLabel,
  skillSummaryBody,
  mcpSourceLabel,
  mcpSummaryBody,
  assignedSkillTargets,
  assignedMcpTargets,
} from "./persona-capability-info";
import {
  SkillCapabilityDetail,
  ToolCapabilityDetail,
} from "./PersonaCapabilityDetails";
import "./persona-capabilities.css";

const ASSIGNMENT_DIRECTORY_ENTRIES = PRODUCT_DIRECTORY.flatMap((entry) =>
  entry.assignmentId === null
    ? []
    : [
        {
          assignmentId: entry.assignmentId,
          agentId: entry.agentId,
          displayName: entry.displayName,
        },
      ],
);

const SKILL_QUERY_INVALIDATIONS = [
  featureKeys.skills,
  featureKeys.skillBackups,
  featureKeys.skillUnmanaged,
] as const;

type AssignModalSelection =
  | { readonly kind: "skill"; readonly id: string }
  | { readonly kind: "tool"; readonly id: string }
  | null;

function composeCatalogError(options: {
  enabled: boolean;
  skillsError: unknown;
  hasSkillsData: boolean;
  mcpError: unknown;
  hasMcpData: boolean;
  readinessError: unknown;
  updatesError: unknown;
}): string | undefined {
  if (!options.enabled) return undefined;
  const messages: string[] = [];

  if (options.skillsError && options.mcpError) {
    const skillText = errorMessage(options.skillsError);
    const mcpText = errorMessage(options.mcpError);
    const detail =
      skillText === mcpText ? skillText : `${skillText}；${mcpText}`;
    if (options.hasSkillsData && options.hasMcpData) {
      messages.push(`刷新技能与工具失败，当前显示上次加载的数据：${detail}`);
    } else if (!options.hasSkillsData && !options.hasMcpData) {
      messages.push(`无法加载技能与工具：${detail}`);
    } else {
      messages.push(
        options.hasSkillsData
          ? `刷新 Skills 失败（显示上次数据）：${skillText}`
          : `无法加载 Skills：${skillText}`,
      );
      messages.push(
        options.hasMcpData
          ? `刷新 MCP 服务失败（显示上次数据）：${mcpText}`
          : `无法加载 MCP 服务：${mcpText}`,
      );
    }
  } else if (options.skillsError) {
    const detail = errorMessage(options.skillsError);
    messages.push(
      options.hasSkillsData
        ? `刷新 Skills 失败，当前显示上次加载的数据：${detail}`
        : `无法加载 Skills：${detail}`,
    );
  } else if (options.mcpError) {
    const detail = errorMessage(options.mcpError);
    messages.push(
      options.hasMcpData
        ? `刷新 MCP 服务失败，当前显示上次加载的数据：${detail}`
        : `无法加载 MCP 服务：${detail}`,
    );
  }

  if (options.readinessError) {
    messages.push(
      `无法读取部分目标软件的安装状态：${errorMessage(options.readinessError)}`,
    );
  }

  if (options.updatesError) {
    messages.push(`检查 Skill 更新失败：${errorMessage(options.updatesError)}`);
  }

  return messages.length > 0 ? messages.join("；") : undefined;
}

export function usePersonaCapabilities(enabled: boolean): CatalogSource {
  const dialogOriginRef = useRef<HTMLElement | null>(null);
  const writeLockRef = useRef(false);
  const queryClient = useQueryClient();
  const { ports, notify } = useFeatures();
  const visible = usePersistentVisibility();
  const active = enabled && visible;

  const [busy, setBusy] = useState(false);
  const [assignModal, setAssignModal] = useState<AssignModalSelection>(null);
  const [uninstallSkillTarget, setUninstallSkillTarget] =
    useState<InstalledSkill | null>(null);
  const [deleteMcpTarget, setDeleteMcpTarget] = useState<McpServer | null>(
    null,
  );
  const [deleteMcpError, setDeleteMcpError] = useState<string | null>(null);
  const [workbuddyTrustServerIds, setWorkbuddyTrustServerIds] = useState<
    string[]
  >([]);

  const skillsQuery = useInstalledSkills(enabled);
  const mcpQuery = useMcpServers(enabled);
  const updatesQuery = useSkillUpdates(false);

  const readinessQueries = useQueries({
    queries: ASSIGNMENT_DIRECTORY_ENTRIES.map((entry) => ({
      queryKey: featureKeys.agentInstallReadiness(entry.agentId),
      queryFn: () => ports.agentInstallReadiness.get(entry.agentId),
      enabled: active,
      retry: false,
      staleTime: 60_000,
    })),
  });

  const readinessSignature = ASSIGNMENT_DIRECTORY_ENTRIES.map((_, index) => {
    const installState = readinessQueries[index]?.data?.installState;
    if (
      installState === "installed" ||
      installState === "installed_not_runnable"
    ) {
      return "1";
    }
    if (installState === "not_installed") {
      return "0";
    }
    return "?";
  }).join("");

  const targetInstallStates = useMemo<
    Partial<Record<SkillTargetId, boolean>>
  >(() => {
    const states: Partial<Record<SkillTargetId, boolean>> = {};
    for (const [index, entry] of ASSIGNMENT_DIRECTORY_ENTRIES.entries()) {
      const code = readinessSignature[index];
      if (code === "1") {
        states[entry.assignmentId] = true;
      } else if (code === "0") {
        states[entry.assignmentId] = false;
      }
    }
    return states;
  }, [readinessSignature]);

  let nonNativeReadinessError: unknown = null;
  for (const query of readinessQueries) {
    if (query.error && !isNativeOnlyError(query.error)) {
      nonNativeReadinessError = query.error;
      break;
    }
  }

  const skills = useMemo(
    () => (enabled ? (skillsQuery.data ?? []) : []),
    [enabled, skillsQuery.data],
  );
  const servers = useMemo(
    () => (enabled ? Object.values(mcpQuery.data ?? {}) : []),
    [enabled, mcpQuery.data],
  );

  const skillBulkItems = useMemo(
    () => skills.map(skillAssignmentItem),
    [skills],
  );
  const mcpBulkItems = useMemo(() => servers.map(mcpAssignmentItem), [servers]);

  const updatesById = useMemo(
    () => new Map((updatesQuery.data ?? []).map((item) => [item.id, item])),
    [updatesQuery.data],
  );

  const noteWorkBuddyTrust = useCallback((serverIds: readonly string[]) => {
    if (serverIds.length === 0) return;
    setWorkbuddyTrustServerIds((current) => [
      ...new Set([...current, ...serverIds]),
    ]);
  }, []);

  const refetchSkills = skillsQuery.refetch;
  const refetchMcp = mcpQuery.refetch;
  const refetchUpdates = updatesQuery.refetch;
  const hasUpdatesAttempt =
    updatesQuery.data !== undefined || updatesQuery.isError;

  const refreshSkills = useCallback(async () => {
    await Promise.all([
      ...SKILL_QUERY_INVALIDATIONS.map((queryKey) =>
        queryClient.invalidateQueries({ queryKey }),
      ),
      ...(hasUpdatesAttempt ? [refetchUpdates()] : []),
    ]);
  }, [hasUpdatesAttempt, queryClient, refetchUpdates]);

  const refreshMcp = useCallback(async () => {
    await queryClient.invalidateQueries({ queryKey: featureKeys.mcp });
  }, [queryClient]);

  const refreshReadiness = useCallback(() => {
    for (const entry of ASSIGNMENT_DIRECTORY_ENTRIES) {
      void queryClient.invalidateQueries({
        queryKey: featureKeys.agentInstallReadiness(entry.agentId),
      });
    }
  }, [queryClient]);

  const readBulkSkillItems = useCallback(
    async () => (await ports.skills.getInstalled()).map(skillAssignmentItem),
    [ports.skills],
  );
  const readSkillPage = useCallback(
    async () =>
      ((await refetchSkills({ throwOnError: true })).data ?? []).map(
        skillAssignmentItem,
      ),
    [refetchSkills],
  );

  const readBulkMcpItems = useCallback(
    async () => Object.values(await ports.mcp.getAll()).map(mcpAssignmentItem),
    [ports.mcp],
  );
  const readMcpPage = useCallback(
    async () =>
      Object.values((await refetchMcp({ throwOnError: true })).data ?? {}).map(
        mcpAssignmentItem,
      ),
    [refetchMcp],
  );

  const handleRecoveredMcpChanges = useCallback(
    (changes: readonly PendingAssignment["operations"][number][]) => {
      const confirmedWorkbuddyIds = changes
        .filter((op) => op.target === "workbuddy" && op.enabled)
        .map((op) => op.id);
      if (confirmedWorkbuddyIds.length > 0) {
        noteWorkBuddyTrust(confirmedWorkbuddyIds);
      }
    },
    [noteWorkBuddyTrust],
  );

  const skillRecovery = useAssignmentRecovery(
    "Skills",
    ports.changeSnapshots,
    readSkillPage,
  );
  const mcpRecovery = useAssignmentRecovery(
    "MCP",
    ports.changeSnapshots,
    readMcpPage,
    handleRecoveredMcpChanges,
  );

  const skillBusy = busy || skillRecovery.blocked;
  const mcpBusy = busy || mcpRecovery.blocked;

  const singleSkillToggle = useSingleAssignmentAction<InstalledSkill>({
    kind: "Skills",
    ports,
    recovery: skillRecovery,
    writeLockRef,
    setBusy,
    readItems: readBulkSkillItems,
    toBulkItem: skillAssignmentItem,
    refresh: refreshSkills,
  });

  const handleSingleWorkBuddyConfirmed = useCallback(
    (serverId: string) => noteWorkBuddyTrust([serverId]),
    [noteWorkBuddyTrust],
  );

  const singleMcpToggle = useSingleMcpAssignmentAction({
    ports,
    recovery: mcpRecovery,
    writeLockRef,
    setBusy,
    readItems: readBulkMcpItems,
    toBulkItem: mcpAssignmentItem,
    refresh: refreshMcp,
    onWorkBuddyConfirmed: handleSingleWorkBuddyConfirmed,
  });

  const checkSkillUpdates = useCallback(async () => {
    const result = await refetchUpdates();
    if (result.isError) {
      notify({
        tone: "error",
        title: "检查更新失败",
        description: errorMessage(result.error),
      });
      return;
    }
    notify({
      tone: "info",
      title: result.data?.length
        ? `发现 ${result.data.length} 个 Skill 更新`
        : "所有 Skills 均为最新",
    });
  }, [notify, refetchUpdates]);

  const runSkillWrite = useCallback(
    async (title: string, operation: () => Promise<void>): Promise<boolean> => {
      if (writeLockRef.current) return false;
      writeLockRef.current = true;
      setBusy(true);
      try {
        await operation();
        await refreshSkills();
        notify({ tone: "success", title });
        return true;
      } catch (error) {
        try {
          await refreshSkills();
        } catch {
          /* Keep the original mutation failure visible. */
        }
        notify({
          tone: "error",
          title: `${title}失败`,
          description: skillUpdateErrorMessage(error) ?? errorMessage(error),
        });
        return false;
      } finally {
        setBusy(false);
        writeLockRef.current = false;
      }
    },
    [notify, refreshSkills],
  );

  const runMcpWrite = useCallback(
    async (title: string, operation: () => Promise<void>): Promise<boolean> => {
      if (writeLockRef.current) return false;
      writeLockRef.current = true;
      setBusy(true);
      try {
        await operation();
        await refreshMcp();
        notify({ tone: "success", title });
        return true;
      } catch (error) {
        try {
          await refreshMcp();
        } catch {
          /* Keep the original mutation failure visible. */
        }
        notify({
          tone: "error",
          title: `${title}失败`,
          description: sanitizeMcpConfigurationError(error),
        });
        return false;
      } finally {
        setBusy(false);
        writeLockRef.current = false;
      }
    },
    [notify, refreshMcp],
  );

  const handleUpdateSkill = useCallback(
    (skill: InstalledSkill) => {
      if (skill.readOnly || skill.readOnlyTargets?.length) return;
      void runSkillWrite("Skill 更新完成", async () => {
        await ports.skills.update(skill.id);
      });
    },
    [ports.skills, runSkillWrite],
  );

  const scanSkillRecovery = skillRecovery.scan;
  const scanMcpRecovery = mcpRecovery.scan;

  const refresh = useCallback(() => {
    if (!enabled) return;
    void refetchSkills();
    void refetchMcp();
    for (const queryKey of SKILL_QUERY_INVALIDATIONS) {
      if (queryKey !== featureKeys.skills) {
        void queryClient.invalidateQueries({ queryKey });
      }
    }
    refreshReadiness();
    if (hasUpdatesAttempt) {
      void refetchUpdates();
    }
    void scanSkillRecovery();
    void scanMcpRecovery();
  }, [
    enabled,
    hasUpdatesAttempt,
    queryClient,
    refetchMcp,
    refetchSkills,
    refetchUpdates,
    refreshReadiness,
    scanMcpRecovery,
    scanSkillRecovery,
  ]);

  const entries = useMemo<CatalogEntry[]>(() => {
    if (!enabled) return [];

    const skillEntries: CatalogEntry[] = skills.map((skill) => {
      const title = skill.name.trim() || skill.id;
      const targets = assignedSkillTargets(skill);
      const pendingLocks = singleSkillToggle.getPendingLocksForServer(skill.id);
      const inFlightLocks = singleSkillToggle.getInFlightLocksForServer(
        skill.id,
      );
      const needsReview = pendingLocks.length > 0 || inFlightLocks.length > 0;
      const updateAvailable = updatesById.has(skill.id);
      const readOnlyBlocked =
        Boolean(skill.readOnly) || Boolean(skill.readOnlyTargets?.length);
      const assignButtonText =
        targets.length > 0 ? `调整分配 · ${targets.length}` : "分配";
      const verifyButtonText = singleSkillToggle.verifyingPending
        ? "核对中…"
        : "刷新核对";

      return {
        id: `skill:${skill.id}`,
        kind: "skill",
        title,
        body: skillSummaryBody(skill),
        source: skillSourceLabel(skill),
        scope: "shared",
        usage: "conditional",
        targets,
        state: needsReview
          ? "review"
          : targets.length > 0
            ? "assigned"
            : "kept",
        selectable: false,
        actions: (
          <div className="fy-persona-cap-actions">
            {pendingLocks.length > 0 && (
              <Button
                disabled={skillBusy || singleSkillToggle.verifyingPending}
                aria-label={`${verifyButtonText} ${title}`}
                onClick={() =>
                  void singleSkillToggle.verifyPendingForServer(
                    skill.id,
                    skillBulkItems,
                  )
                }
              >
                {verifyButtonText}
              </Button>
            )}
            {updateAvailable && (
              <Button
                className="fy-control-button-primary"
                disabled={skillBusy || readOnlyBlocked}
                aria-label={`更新 ${title}`}
                onClick={() => handleUpdateSkill(skill)}
              >
                更新
              </Button>
            )}
            <Button
              dialogOriginRef={dialogOriginRef}
              aria-label={`${assignButtonText} ${title}`}
              onClick={() => setAssignModal({ kind: "skill", id: skill.id })}
            >
              {assignButtonText}
            </Button>
            <Button
              disabled={skillBusy || readOnlyBlocked}
              dialogOriginRef={dialogOriginRef}
              aria-label={`卸载 ${title}`}
              onClick={() => setUninstallSkillTarget(skill)}
            >
              卸载
            </Button>
          </div>
        ),
        detail: (
          <SkillCapabilityDetail
            skill={skill}
            allSkillItems={skillBulkItems}
            assignedTargets={targets}
            needsReview={needsReview}
            updateAvailable={updateAvailable}
            updatesError={updatesQuery.error}
            updatesFetching={updatesQuery.isFetching}
            readinessError={nonNativeReadinessError}
            targetInstallStates={targetInstallStates}
            actions={singleSkillToggle}
            busy={skillBusy}
            originRef={dialogOriginRef}
            onToggle={(app, targetEnabled, intent) =>
              void singleSkillToggle.toggleSingle(
                skill,
                app,
                targetEnabled,
                intent,
              )
            }
            onCheckUpdates={() => void checkSkillUpdates()}
            onRetryReadiness={refreshReadiness}
            onUpdate={() => handleUpdateSkill(skill)}
            onUninstall={() => setUninstallSkillTarget(skill)}
          />
        ),
      };
    });

    const toolEntries: CatalogEntry[] = servers.map((server) => {
      const title = server.name.trim() || server.id;
      const targets = assignedMcpTargets(server);
      const pendingLocks = singleMcpToggle.getPendingLocksForServer(server.id);
      const inFlightLocks = singleMcpToggle.getInFlightLocksForServer(
        server.id,
      );
      const needsReview = pendingLocks.length > 0 || inFlightLocks.length > 0;
      const assignButtonText =
        targets.length > 0 ? `调整分配 · ${targets.length}` : "分配";
      const verifyButtonText = singleMcpToggle.verifyingPending
        ? "核对中…"
        : "刷新核对";

      return {
        id: `tool:${server.id}`,
        kind: "tool",
        title,
        body: mcpSummaryBody(server),
        source: mcpSourceLabel(server),
        scope: "shared",
        usage: "conditional",
        targets,
        state: needsReview
          ? "review"
          : targets.length > 0
            ? "assigned"
            : "kept",
        selectable: false,
        actions: (
          <div className="fy-persona-cap-actions">
            {pendingLocks.length > 0 && (
              <Button
                disabled={mcpBusy || singleMcpToggle.verifyingPending}
                aria-label={`${verifyButtonText} ${title}`}
                onClick={() =>
                  void singleMcpToggle.verifyPendingForServer(
                    server.id,
                    mcpBulkItems,
                  )
                }
              >
                {verifyButtonText}
              </Button>
            )}
            <Button
              dialogOriginRef={dialogOriginRef}
              aria-label={`${assignButtonText} ${title}`}
              onClick={() => setAssignModal({ kind: "tool", id: server.id })}
            >
              {assignButtonText}
            </Button>
            <Button
              disabled={mcpBusy}
              dialogOriginRef={dialogOriginRef}
              aria-label={`删除 ${title}`}
              onClick={() => {
                setDeleteMcpError(null);
                setDeleteMcpTarget(server);
              }}
            >
              删除
            </Button>
          </div>
        ),
        detail: (
          <ToolCapabilityDetail
            server={server}
            allMcpItems={mcpBulkItems}
            assignedTargets={targets}
            needsReview={needsReview}
            readinessError={nonNativeReadinessError}
            targetInstallStates={targetInstallStates}
            actions={singleMcpToggle}
            busy={mcpBusy}
            originRef={dialogOriginRef}
            onToggle={(app, targetEnabled, intent) =>
              void singleMcpToggle.toggleSingle(
                server,
                app,
                targetEnabled,
                intent,
              )
            }
            onRetryReadiness={refreshReadiness}
            onDelete={() => {
              setDeleteMcpError(null);
              setDeleteMcpTarget(server);
            }}
          />
        ),
      };
    });

    return [...skillEntries, ...toolEntries];
  }, [
    checkSkillUpdates,
    enabled,
    handleUpdateSkill,
    mcpBulkItems,
    mcpBusy,
    nonNativeReadinessError,
    refreshReadiness,
    servers,
    singleMcpToggle,
    singleSkillToggle,
    skillBulkItems,
    skillBusy,
    skills,
    targetInstallStates,
    updatesById,
    updatesQuery.error,
    updatesQuery.isFetching,
  ]);

  const activeModalSkill =
    assignModal?.kind === "skill"
      ? (skills.find((item) => item.id === assignModal.id) ?? null)
      : null;
  const activeModalServer =
    assignModal?.kind === "tool"
      ? (servers.find((item) => item.id === assignModal.id) ?? null)
      : null;
  const assignDialogOpen = Boolean(activeModalSkill || activeModalServer);

  const showWorkbuddyTrustDialog =
    workbuddyTrustServerIds.length > 0 &&
    (mcpQuery.data === undefined ||
      workbuddyTrustServerIds.some((id) =>
        Boolean(mcpQuery.data?.[id]?.apps.workbuddy),
      ));

  const overlay = enabled ? (
    <>
      {(skillRecovery.notice || mcpRecovery.notice) && (
        <div className="fy-persona-cap-overlay-notices">
          {skillRecovery.notice}
          {mcpRecovery.notice}
        </div>
      )}

      <Dialog
        open={assignDialogOpen}
        originRef={dialogOriginRef}
        onOpenChange={(open) => {
          if (!open && !busy) setAssignModal(null);
        }}
        title={
          activeModalSkill
            ? `分配 ${activeModalSkill.name}`
            : activeModalServer
              ? `分配 ${activeModalServer.name}`
              : "软件分配"
        }
        description="启用后将同步到对应软件的本机配置；未安装的软件可选择仅保存预配置。"
        actions={
          <Button disabled={busy} onClick={() => setAssignModal(null)}>
            完成
          </Button>
        }
      >
        {activeModalSkill ? (
          <div className="fy-persona-cap-dialog-body">
            <AssignmentFeedback
              item={skillAssignmentItem(activeModalSkill)}
              actions={singleSkillToggle}
              items={skillBulkItems}
              busy={skillBusy}
            />
            <AssignmentTargets
              item={skillAssignmentItem(activeModalSkill)}
              installed={targetInstallStates}
              targets={SKILL_TARGETS}
              busy={skillBusy}
              locked={singleSkillToggle.getLockedTargetsForServer(
                activeModalSkill.id,
              )}
              originRef={dialogOriginRef}
              onToggle={(id, targetEnabled, intent) =>
                void singleSkillToggle.toggleSingle(
                  activeModalSkill,
                  id,
                  targetEnabled,
                  intent,
                )
              }
            >
              {(targets, disabledTargets) => (
                <AssignmentPanel
                  dialogOriginRef={dialogOriginRef}
                  apps={activeModalSkill.apps}
                  disabled={skillBusy}
                  disabledTargets={disabledTargets}
                  labelSuffix={`${activeModalSkill.name} Skill 分配`}
                  onToggle={(app, targetEnabled) =>
                    void singleSkillToggle.toggleSingle(
                      activeModalSkill,
                      app,
                      targetEnabled,
                    )
                  }
                  targets={targets}
                />
              )}
            </AssignmentTargets>
          </div>
        ) : activeModalServer ? (
          <div className="fy-persona-cap-dialog-body">
            <AssignmentFeedback
              item={mcpAssignmentItem(activeModalServer)}
              actions={singleMcpToggle}
              items={mcpBulkItems}
              busy={mcpBusy}
            />
            <AssignmentTargets
              item={mcpAssignmentItem(activeModalServer)}
              installed={targetInstallStates}
              targets={MCP_TARGETS}
              busy={mcpBusy}
              locked={singleMcpToggle.getLockedTargetsForServer(
                activeModalServer.id,
              )}
              originRef={dialogOriginRef}
              onToggle={(id, targetEnabled, intent) =>
                void singleMcpToggle.toggleSingle(
                  activeModalServer,
                  id,
                  targetEnabled,
                  intent,
                )
              }
            >
              {(targets, disabledTargets) => (
                <AssignmentPanel
                  dialogOriginRef={dialogOriginRef}
                  apps={activeModalServer.apps}
                  disabled={mcpBusy}
                  disabledTargets={disabledTargets}
                  labelSuffix={`${activeModalServer.name} MCP 分配`}
                  onToggle={(app, targetEnabled) =>
                    void singleMcpToggle.toggleSingleMcp(
                      activeModalServer,
                      app,
                      targetEnabled,
                    )
                  }
                  targets={targets}
                />
              )}
            </AssignmentTargets>
          </div>
        ) : null}
      </Dialog>

      <PreconfigureDialog
        kind="Skill"
        busy={busy}
        actions={singleSkillToggle}
        originRef={dialogOriginRef}
      />
      <PreconfigureDialog
        kind="MCP"
        busy={busy}
        actions={singleMcpToggle}
        originRef={dialogOriginRef}
      />

      <ConfirmDialog
        originRef={dialogOriginRef}
        open={uninstallSkillTarget !== null}
        title={`卸载 ${uninstallSkillTarget?.name ?? "Skill"}`}
        description="将从管理列表及已启用的应用中移除。"
        danger
        pending={busy}
        onCancel={() => {
          if (!busy) setUninstallSkillTarget(null);
        }}
        onConfirm={async () => {
          const target = uninstallSkillTarget;
          if (!target) return;
          const ok = await runSkillWrite("Skill 已卸载", async () => {
            await ports.skills.uninstall(target.id);
          });
          if (ok) {
            setUninstallSkillTarget(null);
          }
        }}
      />

      <ConfirmDialog
        originRef={dialogOriginRef}
        open={deleteMcpTarget !== null}
        title={`删除 ${deleteMcpTarget?.name ?? "MCP"}`}
        description={deleteMcpError ?? "将从管理列表及已启用的应用中删除。"}
        danger
        pending={busy}
        onCancel={() => {
          if (!busy) {
            setDeleteMcpError(null);
            setDeleteMcpTarget(null);
          }
        }}
        onConfirm={async () => {
          const target = deleteMcpTarget;
          if (!target) return;
          const removed = await runMcpWrite("MCP 已删除", async () => {
            const deleted = await ports.mcp.delete(target.id);
            if (deleted === false) {
              throw new UserFacingError("未能从管理列表中移除该 MCP 服务。");
            }
          });
          if (removed) {
            setDeleteMcpError(null);
            setDeleteMcpTarget(null);
          } else {
            setDeleteMcpError(
              "无法确认是否已删除，部分目标可能已更改。请先核对管理列表和目标配置，再决定是否重试或取消。",
            );
          }
        }}
      />

      <WorkBuddyTrustDialog
        originRef={dialogOriginRef}
        open={showWorkbuddyTrustDialog}
        onOpenChange={(open) => {
          if (!open) setWorkbuddyTrustServerIds([]);
        }}
      />
    </>
  ) : undefined;

  const loading = Boolean(
    enabled && (skillsQuery.isLoading || mcpQuery.isLoading),
  );

  const error = composeCatalogError({
    enabled,
    skillsError: skillsQuery.error,
    hasSkillsData: skillsQuery.data !== undefined,
    mcpError: mcpQuery.error,
    hasMcpData: mcpQuery.data !== undefined,
    readinessError: nonNativeReadinessError,
    updatesError: updatesQuery.error,
  });

  return {
    entries,
    loading,
    error,
    overlay,
    refresh,
  };
}
