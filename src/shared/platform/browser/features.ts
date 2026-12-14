import { createIdleUpdaterSnapshot } from "../../features/app-updater-contract";
import { createBrowserPaletteImportPort } from "./paletteImport";
import {
  isChangeSnapshotId,
  type ChangeSnapshotsPort,
  type ChangeSnapshotSummary,
  type PendingAssignment,
} from "../../features/change-snapshots";
import type { FeaturePorts } from "../../features/ports";
import type { UsageQuotaPort } from "../../features/usage-quota";
import type { WorkbenchTaskPort } from "../../features/workbench-task";
import { isValidUuid } from "../../features/workbench-scope";

export const NATIVE_ONLY_ERROR = "此操作仅在 FyAgent 桌面应用中可用";

const rejectNativeOnly = async (): Promise<never> => {
  throw new Error(NATIVE_ONLY_ERROR);
};

const BROWSER_CONFLICT_SNAPSHOT_ID = "11111111-1111-4111-8111-111111111102";

function createBrowserChangeSnapshotsPort(): ChangeSnapshotsPort {
  const now = Date.now();
  let previewSequence = 10;
  let conflictReviewId: string | undefined;
  const snapshots: ChangeSnapshotSummary[] = [
    {
      snapshotId: "11111111-1111-4111-8111-111111111101",
      createdAt: new Date(now - 3 * 60_000).toISOString(),
      actionType: "model_switch",
      summary: "切换 Codex 模型为 DeepSeek",
      apps: ["codex"],
      affectedPaths: ["~/.codex/config.toml", "~/.codex/model_catalog.json"],
      canUndo: true,
      undoneAt: null,
    },
    {
      snapshotId: BROWSER_CONFLICT_SNAPSHOT_ID,
      createdAt: new Date(now - 18 * 60_000).toISOString(),
      actionType: "model_save",
      summary: "保存 Claude Code 模型配置",
      apps: ["claude"],
      affectedPaths: ["~/.claude/settings.json", "~/.claude.json"],
      canUndo: true,
      undoneAt: null,
    },
    {
      snapshotId: "11111111-1111-4111-8111-111111111103",
      createdAt: new Date(now - 2 * 3_600_000).toISOString(),
      actionType: "skills_batch_assign",
      summary: "批量分配 3 个 Skill",
      apps: ["claude"],
      affectedPaths: [
        "~/.claude/skills/code-review",
        "~/.claude/skills/doc-writer",
      ],
      canUndo: true,
      undoneAt: null,
    },
    {
      snapshotId: "11111111-1111-4111-8111-111111111104",
      createdAt: new Date(now - 5 * 3_600_000).toISOString(),
      actionType: "mcp_batch_assign",
      summary: "取消分配 2 个 MCP",
      apps: ["codex"],
      affectedPaths: ["~/.codex/config.toml"],
      canUndo: false,
      undoneAt: new Date(now - 45 * 60_000).toISOString(),
    },
  ];

  const cloneSummary = (
    item: ChangeSnapshotSummary,
  ): ChangeSnapshotSummary => ({
    ...item,
    apps: [...item.apps],
    affectedPaths: [...item.affectedPaths],
  });

  const nextPreviewSnapshotId = (): string => {
    previewSequence += 1;
    const suffix = previewSequence.toString(16).padStart(12, "0");
    return `11111111-1111-4111-8111-${suffix}`;
  };
  const recordedOperations = new Map<string, PendingAssignment>();
  const rememberOperation = (record: PendingAssignment) => {
    recordedOperations.set(record.operationId, record);
    if (recordedOperations.size > 128) {
      const oldest = recordedOperations.keys().next().value;
      if (oldest !== undefined) recordedOperations.delete(oldest);
    }
  };

  return {
    previewInterruptedConfig: rejectNativeOnly,
    keepInterruptedConfig: rejectNativeOnly,
    previewLegacyCleanup: rejectNativeOnly,
    confirmLegacyCleanup: rejectNativeOnly,
    list: async (limit = 30) =>
      snapshots.slice(0, Math.max(1, limit)).map(cloneSummary),
    undo: async (
      snapshotId,
      forceOverwriteExternal = false,
      expectedConflictPaths,
      expectedConflictReviewId,
    ) => {
      const target = snapshots.find((item) => item.snapshotId === snapshotId);
      if (!target) {
        throw new Error("找不到这条变更记录，请刷新历史列表");
      }
      if (!target.canUndo || target.undoneAt !== null) {
        return {
          status: "already_undone",
          snapshot: cloneSummary(target),
          conflictPaths: [],
        };
      }
      if (snapshotId === BROWSER_CONFLICT_SNAPSHOT_ID) {
        const currentConflicts = ["~/.claude/settings.json"];
        const acknowledged =
          forceOverwriteExternal &&
          conflictReviewId !== undefined &&
          expectedConflictReviewId === conflictReviewId &&
          expectedConflictPaths?.length === currentConflicts.length &&
          currentConflicts.every((item) =>
            expectedConflictPaths.includes(item),
          );
        if (!acknowledged) {
          conflictReviewId = nextPreviewSnapshotId();
          return {
            conflictReviewId,
            status: "conflict",
            snapshot: cloneSummary(target),
            conflictPaths: currentConflicts,
          };
        }
      }
      target.canUndo = false;
      target.undoneAt = new Date().toISOString();
      return {
        status: "undone",
        snapshot: cloneSummary(target),
        conflictPaths: [],
      };
    },
    assign: rejectNativeOnly,
    verifyAssignment: rejectNativeOnly,
    pendingAssignments: async () => [],
    acknowledgeAssignment: async (operationId) => {
      if (!isChangeSnapshotId(operationId)) {
        throw new Error("暂时无法核对上一次分配，请刷新后再试");
      }
      const recorded = recordedOperations.get(operationId);
      if (!recorded) return null;
      recordedOperations.delete(operationId);
      return {
        ...recorded,
        operations: recorded.operations.map((op) => ({ ...op })),
        changedIndices: [...recorded.changedIndices],
      };
    },
    lookupAssignment: rejectNativeOnly,
    batchToggleSkillApp: async (args) => {
      const ops = args.operations?.length
        ? args.operations
        : args.ids && args.target !== undefined && args.enabled !== undefined
          ? args.ids.map((id) => ({
              id,
              target: args.target!,
              enabled: args.enabled!,
            }))
          : [];
      if (ops.length === 0) return { snapshotId: null };
      const apps = [...new Set(ops.map((op) => op.target))];
      const snapshotId = nextPreviewSnapshotId();
      snapshots.unshift({
        snapshotId,
        createdAt: new Date().toISOString(),
        actionType: "skills_batch_assign",
        summary:
          args.operations && args.operations.length > 0
            ? `批量更新 ${ops.length} 项 Skill 分配`
            : `${args.enabled ? "批量分配" : "取消分配"} ${ops.length} 个 Skill`,
        apps,
        affectedPaths: ops.map((op) => `~/.${op.target}/skills/${op.id}`),
        canUndo: true,
        undoneAt: null,
      });
      if (isChangeSnapshotId(args.operationId)) {
        rememberOperation({
          operationId: args.operationId,
          targetId: "skill.bulk",
          operations: ops.map(({ id, target, enabled }) => ({
            id,
            target,
            enabled,
          })),
          changedIndices: ops.map((_, index) => index),
          missingCount: 0,
          preconfigureOnly: false,
          state: "confirmed",
          snapshotId,
        });
      }
      return { snapshotId };
    },
    batchToggleMcpApp: async (args) => {
      const ops = args.operations?.length
        ? args.operations
        : args.ids && args.target !== undefined && args.enabled !== undefined
          ? args.ids.map((id) => ({
              id,
              target: args.target!,
              enabled: args.enabled!,
            }))
          : [];
      if (ops.length === 0) return { snapshotId: null };
      const apps = [...new Set(ops.map((op) => op.target))];
      const snapshotId = nextPreviewSnapshotId();
      snapshots.unshift({
        snapshotId,
        createdAt: new Date().toISOString(),
        actionType: "mcp_batch_assign",
        summary:
          args.operations && args.operations.length > 0
            ? `批量更新 ${ops.length} 项 MCP 分配`
            : `${args.enabled ? "批量分配" : "取消分配"} ${ops.length} 个 MCP`,
        apps,
        affectedPaths: apps.map((app) => `~/.${app}/mcp.json`),
        canUndo: true,
        undoneAt: null,
      });
      if (isChangeSnapshotId(args.operationId)) {
        rememberOperation({
          operationId: args.operationId,
          targetId: "mcp.bulk",
          operations: ops.map(({ id, target, enabled }) => ({
            id,
            target,
            enabled,
          })),
          changedIndices: ops.map((_, index) => index),
          missingCount: 0,
          preconfigureOnly: false,
          state: "confirmed",
          snapshotId,
        });
      }
      return { snapshotId };
    },
  };
}

function createBrowserWorkbenchTaskPort(
  isProjectBound = false,
): WorkbenchTaskPort {
  return {
    isProjectBound,
    getSource: rejectNativeOnly,
    submitTask: rejectNativeOnly,
    lookupResult: rejectNativeOnly,
    readReview: rejectNativeOnly,
    acknowledgeReview: rejectNativeOnly,
    getDraft: rejectNativeOnly,
    saveDraft: rejectNativeOnly,
    clearDraft: rejectNativeOnly,
    recordMetric: rejectNativeOnly,
    observeFirstUse: rejectNativeOnly,
    readFirstUseSample: rejectNativeOnly,
    selectionRewrite: {
      read: rejectNativeOnly,
      save: rejectNativeOnly,
      prepare: rejectNativeOnly,
      generate: rejectNativeOnly,
      replace: rejectNativeOnly,
      undo: rejectNativeOnly,
    },
    forProject: (scope: string) => {
      if (!isValidUuid(scope)) {
        throw new Error("unsafe_input");
      }
      return createBrowserWorkbenchTaskPort(true);
    },
  };
}

export function createBrowserFeaturePorts(): FeaturePorts {
  let usageQuotaPreview: Promise<UsageQuotaPort> | null = null;
  const loadUsageQuotaPreview = () => {
    usageQuotaPreview ??= import("./usageQuotaPreview")
      .then(({ createBrowserUsageQuotaPort }) => createBrowserUsageQuotaPort())
      .catch((error) => {
        usageQuotaPreview = null;
        throw error;
      });
    return usageQuotaPreview;
  };

  return {
    usageQuota: {
      dashboard: async (...args) =>
        (await loadUsageQuotaPreview()).dashboard(...args),
      dayBreakdown: async (...args) =>
        (await loadUsageQuotaPreview()).dayBreakdown(...args),
      session: async (...args) =>
        (await loadUsageQuotaPreview()).session(...args),
      sync: async () => (await loadUsageQuotaPreview()).sync(),
      listQuotaChannels: async () =>
        (await loadUsageQuotaPreview()).listQuotaChannels(),
      quota: async (...args) => (await loadUsageQuotaPreview()).quota(...args),
    },
    appUpdater: {
      isSupported: false,
      getState: async () => createIdleUpdaterSnapshot(),
      checkForUpdate: rejectNativeOnly,
      skipVersion: rejectNativeOnly,
      downloadUpdate: rejectNativeOnly,
      cancelDownload: rejectNativeOnly,
      applyUpdate: rejectNativeOnly,
      getCacheInfo: rejectNativeOnly,
      clearCache: rejectNativeOnly,
      subscribe: rejectNativeOnly,
    },
    configPack: {
      list: rejectNativeOnly,
      pickFile: rejectNativeOnly,
      previewImport: rejectNativeOnly,
      apply: rejectNativeOnly,
      previewExport: rejectNativeOnly,
      saveExport: rejectNativeOnly,
      cancel: rejectNativeOnly,
    },
    credentialVault: {
      status: rejectNativeOnly,
      perform: rejectNativeOnly,
    },
    databaseRecovery: {
      list: rejectNativeOnly,
      restore: rejectNativeOnly,
      checkReadability: rejectNativeOnly,
    },
    // The native command is the only Agent capability authority. Browser
    // preview renders the controlled unavailable state instead of carrying a
    // second capability matrix that could drift into a support claim.
    catalog: {
      get: rejectNativeOnly,
    },
    experimentalSubscriptions: {
      listBindings: rejectNativeOnly,
      pause: rejectNativeOnly,
      disconnect: rejectNativeOnly,
      get: rejectNativeOnly,
      setVisible: rejectNativeOnly,
      accept: rejectNativeOnly,
    },
    managedAuth: {
      getOverview: rejectNativeOnly,
      getAccountQuota: rejectNativeOnly,
      startLogin: rejectNativeOnly,
      getLoginSession: rejectNativeOnly,
      cancelLogin: rejectNativeOnly,
      reopenLogin: rejectNativeOnly,
      confirmLogin: rejectNativeOnly,
      switchLoginMethod: rejectNativeOnly,
      setDefaultAccount: rejectNativeOnly,
      previewAccountRemoval: rejectNativeOnly,
      removeAccount: rejectNativeOnly,
      applyConnectionAction: rejectNativeOnly,
      previewConnectionAction: rejectNativeOnly,
    },
    agentAuth: {
      getObservation: rejectNativeOnly,
      getActiveSession: rejectNativeOnly,
      startSession: rejectNativeOnly,
      getSession: rejectNativeOnly,
      stopWaiting: rejectNativeOnly,
    },
    agentInstallReadiness: {
      preflight: rejectNativeOnly,
      get: rejectNativeOnly,
      getInventory: rejectNativeOnly,
      startAction: rejectNativeOnly,
      cancelAction: rejectNativeOnly,
      getActionJob: rejectNativeOnly,
    },
    changePlans: {
      createCodexProviderSwitchPlan: rejectNativeOnly,
      createCodexProviderUpsertPlan: rejectNativeOnly,
      createWorkBuddySavePlan: rejectNativeOnly,
      createWorkBuddySubscriptionPlan: rejectNativeOnly,
      applyChangePlan: rejectNativeOnly,
      cancelChangeJob: rejectNativeOnly,
      getChangeJob: rejectNativeOnly,
      listRecoverableChangeJobs: rejectNativeOnly,
      readChangePlanReceipts: rejectNativeOnly,
    },
    changeSnapshots: createBrowserChangeSnapshotsPort(),
    externalAgents: {
      getStatus: async (agentId) => ({
        agentId,
        detected: null,
        running: null,
        version: null,
        installSource: null,
        capabilities: [
          {
            id: "app.detect",
            state: "unverified",
            reasonCode: "trusted_runtime_identity_unavailable",
          },
          {
            id: "app.launch",
            state: "unverified",
            reasonCode: "trusted_runtime_identity_unavailable",
          },
        ],
      }),
      launch: async (agentId, destination) => ({
        agentId,
        destination,
        state: "unverified",
        reasonCode: "trusted_runtime_identity_unavailable",
      }),
    },
    qoderwork: {
      getHooks: rejectNativeOnly,
      saveHooks: rejectNativeOnly,
    },
    externalMcp: {
      validate: rejectNativeOnly,
    },
    traeWork: {
      validateModelConfig: rejectNativeOnly,
      testModelEndpoint: rejectNativeOnly,
      cancelModelEndpoint: rejectNativeOnly,
      getModelIds: rejectNativeOnly,
    },
    codexDesktop: {
      getLocalStatus: rejectNativeOnly,
      checkLatest: rejectNativeOnly,
      getJob: rejectNativeOnly,
      prepareInstall: rejectNativeOnly,
      startInstall: rejectNativeOnly,
      cancelInstall: rejectNativeOnly,
      launch: rejectNativeOnly,
      openLogDirectory: rejectNativeOnly,
      subscribeJobUpdates: rejectNativeOnly,
    },
    byokBackup: { read: rejectNativeOnly, update: rejectNativeOnly },
    providers: {
      getAll: rejectNativeOnly,
      add: rejectNativeOnly,
      update: rejectNativeOnly,
      switch: rejectNativeOnly,
      getMode: rejectNativeOnly,
      setMode: rejectNativeOnly,
      setRoute: rejectNativeOnly,
      getStack: rejectNativeOnly,
      setStackMember: rejectNativeOnly,
      adoptCodexCatalog: rejectNativeOnly,
      getCodexReloadStatus: async () => null,
      restartCodexDaemon: rejectNativeOnly,
      getSummary: rejectNativeOnly,
      getProxyRestorePreview: rejectNativeOnly,
      restoreManagedProxy: rejectNativeOnly,
      applyQuickSetupWithResult: rejectNativeOnly,
      previewClaudeQuickSetup: rejectNativeOnly,
      applyClaudeQuickSetupPreview: rejectNativeOnly,
      previewBatchSetup: rejectNativeOnly,
      applyBatchSetup: rejectNativeOnly,
      getModelHealthOverview: async () => ({ targets: [] }),
      previewCloneModelConfig: rejectNativeOnly,
      applyCloneModelConfig: rejectNativeOnly,
      previewApiKeyRotation: rejectNativeOnly,
      applyApiKeyRotation: rejectNativeOnly,
      listCustomGatewayTemplates: async () => [],
      saveCustomGatewayTemplate: rejectNativeOnly,
      deleteCustomGatewayTemplate: rejectNativeOnly,
      getProviderHeaderSummary: rejectNativeOnly,
      retryProviderHeaders: rejectNativeOnly,
      probeCodexDraft: rejectNativeOnly,
      probeSavedModel: rejectNativeOnly,
      fetchModels: rejectNativeOnly,
      checkReachability: rejectNativeOnly,
      checkModel: rejectNativeOnly,
      getModelProbeStatus: rejectNativeOnly,
      cancelModelProbe: rejectNativeOnly,
      bindXaiManaged: rejectNativeOnly,
      bindManagedProxy: rejectNativeOnly,
      fetchXaiManagedModels: rejectNativeOnly,
    },
    workbuddy: {
      getSubscriptionSource: rejectNativeOnly,
      getStatus: rejectNativeOnly,
      getModelIds: rejectNativeOnly,
      fetchModels: rejectNativeOnly,
      saveModels: rejectNativeOnly,
      checkReachability: rejectNativeOnly,
      checkModel: rejectNativeOnly,
      getModelProbeStatus: rejectNativeOnly,
      cancelModelProbe: rejectNativeOnly,
    },
    opencodeModels: {
      restoreManagedProxy: rejectNativeOnly,
      bindManagedProxy: rejectNativeOnly,
      getSnapshot: rejectNativeOnly,
      fetchProviderModels: rejectNativeOnly,
      saveModels: rejectNativeOnly,
      checkReachability: rejectNativeOnly,
      checkModel: rejectNativeOnly,
      getModelProbeStatus: rejectNativeOnly,
      cancelModelProbe: rejectNativeOnly,
    },
    ompModels: {
      readConfig: rejectNativeOnly,
      discoverCli: rejectNativeOnly,
      previewSave: rejectNativeOnly,
      applySave: rejectNativeOnly,
    },
    skills: {
      getCuratedScenes: async () => [],
      previewDiscoverableSkill: rejectNativeOnly,
      searchSkillsSh: async (query) => ({ skills: [], totalCount: 0, query }),
      getInstalled: async () => [],
      getBackups: async () => [],
      deleteBackup: rejectNativeOnly,
      install: rejectNativeOnly,
      uninstall: rejectNativeOnly,
      restoreBackup: rejectNativeOnly,
      toggleApp: rejectNativeOnly,
      scanUnmanaged: async () => [],
      importFromApps: rejectNativeOnly,
      discoverPage: async () => ({ skills: [], totalCount: 0 }),
      checkUpdates: async () => [],
      update: rejectNativeOnly,
      migrateStorage: rejectNativeOnly,
      searchSkillHub: async (query) => ({
        skills: [],
        totalCount: 0,
        query,
        categories: [],
      }),
      installSkillHub: rejectNativeOnly,
      getRepos: async () => [],
      addRepo: rejectNativeOnly,
      removeRepo: rejectNativeOnly,
      pickZip: rejectNativeOnly,
      installFromZip: rejectNativeOnly,
    },
    mcp: {
      probeRuntimes: rejectNativeOnly,
      create: rejectNativeOnly,
      getAll: async () => ({}),
      upsert: rejectNativeOnly,
      delete: rejectNativeOnly,
      toggleApp: rejectNativeOnly,
      importFromApps: rejectNativeOnly,
      probeRemote: rejectNativeOnly,
    },
    prompts: {
      getAll: rejectNativeOnly,
      getCurrentFileContent: rejectNativeOnly,
      upsert: rejectNativeOnly,
      delete: rejectNativeOnly,
      enable: rejectNativeOnly,
      importFromFile: rejectNativeOnly,
    },
    memory: {
      readDocument: rejectNativeOnly,
      writeDocument: rejectNativeOnly,
      getHermesLimits: rejectNativeOnly,
      setHermesEnabled: rejectNativeOnly,
      listDailyFiles: rejectNativeOnly,
      readDailyFile: rejectNativeOnly,
      writeDailyFile: rejectNativeOnly,
      deleteDailyFile: rejectNativeOnly,
      searchDailyFiles: rejectNativeOnly,
      openOpenClawDirectory: rejectNativeOnly,
    },
    settings: {
      getAppVersion: rejectNativeOnly,
      get: async () => ({}),
      save: rejectNativeOnly,
      getFirstUseGuideState: async () => "dismissed",
      dismissFirstUseGuide: rejectNativeOnly,
      openExternal: rejectNativeOnly,
    },
    tooling: {
      getSnapshot: rejectNativeOnly,
      installOfficialNpm: rejectNativeOnly,
      installNative: rejectNativeOnly,
    },
    workbenchContext: { inspect: rejectNativeOnly },
    stateDiagnostics: { read: rejectNativeOnly },
    paletteImport: createBrowserPaletteImportPort(),
    workbenchRules: { preview: rejectNativeOnly, confirm: rejectNativeOnly },
    workbenchHandoff: { preview: rejectNativeOnly, prepare: rejectNativeOnly },
    workbenchTeam: {
      read: rejectNativeOnly,
      preview: rejectNativeOnly,
      accept: rejectNativeOnly,
      revoke: rejectNativeOnly,
    },
    workbenchMethods: {
      read: rejectNativeOnly,
      update: rejectNativeOnly,
      preview: rejectNativeOnly,
      previewExport: rejectNativeOnly,
      export: rejectNativeOnly,
      import: rejectNativeOnly,
    },
    toolCatalog: {
      readDrift: rejectNativeOnly,
      read: rejectNativeOnly,
      probe: rejectNativeOnly,
    },
    workbenchMemory: { read: rejectNativeOnly, update: rejectNativeOnly },
    projectHome: {
      read: rejectNativeOnly,
      create: rejectNativeOnly,
      select: rejectNativeOnly,
      removeIndex: rejectNativeOnly,
      saveNextStep: rejectNativeOnly,
      openItem: rejectNativeOnly,
      exportHistory: rejectNativeOnly,
    },
    workbenchTask: createBrowserWorkbenchTaskPort(),
    sessions: {
      listSessions: rejectNativeOnly,
      getSessionMessages: rejectNativeOnly,
      previewSessionMigration: rejectNativeOnly,
      exportSessionPackage: rejectNativeOnly,
      readSessionPackage: rejectNativeOnly,
      probeLocalProvider: rejectNativeOnly,
      getReleaseCapabilityMatrix: rejectNativeOnly,
      restoreSessionPackage: rejectNativeOnly,
      verifyNativeReadback: rejectNativeOnly,
      listRestoreAttempts: rejectNativeOnly,
      reconcileRestoreAttempts: rejectNativeOnly,
      recordUserAttestation: rejectNativeOnly,
      openRestoredSession: rejectNativeOnly,
      pickDirectory: rejectNativeOnly,
      pickPackageFile: rejectNativeOnly,
      pickExportPath: rejectNativeOnly,
    },
    workspaceTransfer: {
      pickExportPath: rejectNativeOnly,
      pickImportFile: rejectNativeOnly,
      previewExport: rejectNativeOnly,
      exportPack: rejectNativeOnly,
      inspectPack: rejectNativeOnly,
      applyImport: rejectNativeOnly,
      listSshHosts: async () => [],
      testSshTarget: rejectNativeOnly,
      previewSshPush: rejectNativeOnly,
      applySshPush: rejectNativeOnly,
      listSshPushProfiles: async () => [],
      saveSshPushProfile: rejectNativeOnly,
      deleteSshPushProfile: rejectNativeOnly,
      listWslDistros: async () => ({
        supported: false,
        available: false,
        distros: [],
        message: "WSL 同步仅在 Windows 桌面应用中可用。",
      }),
      previewWslSync: rejectNativeOnly,
      applyWslSync: rejectNativeOnly,
    },
  };
}
