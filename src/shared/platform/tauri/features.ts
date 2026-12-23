import { withSharedReads } from "./feature-ports/queryReads";
import type { FeaturePorts } from "../../features/ports";
import { createAgentFeaturePorts } from "./feature-ports/agents";
import { createGrokToolingPort } from "./feature-ports/grokTooling";
import { createSimpleFeaturePorts } from "./feature-ports/simple";
import { isValidUuid } from "../../features/workbench-scope";

function memoizePort<T>(load: () => Promise<T>): () => Promise<T> {
  let cached: Promise<T> | null = null;
  return () => {
    cached ??= load().catch((error) => {
      cached = null;
      throw error;
    });
    return cached;
  };
}

// Scope validation stays synchronous. A bound adapter never shares a port
// instance with another project, even while their modules are loading.
function deferredTaskPort(scope?: string): FeaturePorts["workbenchTask"] {
  const task = memoizePort(async () =>
    (await import("./feature-ports/workbenchTask")).createWorkbenchTaskPort(
      scope,
    ),
  );
  return {
    isProjectBound: scope !== undefined,
    forProject: (project) => {
      if (!isValidUuid(project)) throw new Error("unsafe_input");
      return deferredTaskPort(project);
    },
    getSource: async (...args) => (await task()).getSource(...args),
    submitTask: async (...args) => (await task()).submitTask(...args),
    lookupResult: async (...args) => (await task()).lookupResult(...args),
    readReview: async (...args) => (await task()).readReview(...args),
    acknowledgeReview: async (...args) =>
      (await task()).acknowledgeReview(...args),
    getDraft: async (...args) => (await task()).getDraft(...args),
    saveDraft: async (...args) => (await task()).saveDraft(...args),
    clearDraft: async (...args) => (await task()).clearDraft(...args),
    recordMetric: async (...args) => (await task()).recordMetric(...args),
    observeFirstUse: async (...args) =>
      (await task()).observeFirstUse!(...args),
    readFirstUseSample: async () => (await task()).readFirstUseSample!(),
    selectionRewrite: {
      read: async (...args) => (await task()).selectionRewrite.read(...args),
      save: async (...args) => (await task()).selectionRewrite.save(...args),
      prepare: async (...args) =>
        (await task()).selectionRewrite.prepare(...args),
      generate: async (...args) =>
        (await task()).selectionRewrite.generate(...args),
      replace: async (...args) =>
        (await task()).selectionRewrite.replace(...args),
      undo: async (...args) => (await task()).selectionRewrite.undo(...args),
    },
  };
}

export function createTauriFeaturePorts(): FeaturePorts {
  const agentInstallReadiness = memoizePort(async () =>
    (
      await import("./feature-ports/agentInstallReadiness")
    ).createAgentInstallReadinessPort(),
  );
  const credentialVault = memoizePort(async () =>
    (
      await import("./feature-ports/credentialVault")
    ).createCredentialVaultPort(),
  );
  const stateDiagnostics = memoizePort(async () =>
    (
      await import("./feature-ports/stateDiagnostics")
    ).createStateDiagnosticsPort(),
  );
  const workbenchContext = memoizePort(async () =>
    (await import("./feature-ports/workbenchContext")).createContextPort(),
  );
  const workbenchMethods = memoizePort(async () =>
    (
      await import("./feature-ports/workbenchMethods")
    ).createWorkbenchMethodsPort(),
  );
  const workbenchMemory = memoizePort(async () =>
    (
      await import("./feature-ports/workbenchMemory")
    ).createWorkbenchMemoryPort(),
  );
  const workbenchTeam = memoizePort(async () =>
    (await import("./feature-ports/workbenchTeam")).createWorkbenchTeamPort(),
  );
  const workbenchRules = memoizePort(async () =>
    (await import("./feature-ports/workbenchRules")).createWorkbenchRulesPort(),
  );
  const workbenchHandoff = memoizePort(async () =>
    (
      await import("./feature-ports/workbenchHandoff")
    ).createWorkbenchHandoffPort(),
  );
  const toolCatalog = memoizePort(async () =>
    (await import("./feature-ports/toolCatalog")).createToolCatalogPort(),
  );
  const projectHome = memoizePort(async () =>
    (await import("./feature-ports/projectHome")).createProjectHomePort(),
  );
  const agentAuth = memoizePort(async () =>
    (await import("./feature-ports/agentAuth")).createAgentAuthPort(),
  );
  const paletteImport = memoizePort(async () =>
    (await import("./feature-ports/paletteImport")).createPaletteImportPort(),
  );
  const appUpdater = memoizePort(() => import("./app-updater"));
  const usageQuota = memoizePort(async () => {
    const { createUsageQuotaPort } = await import("./feature-ports/usageQuota");
    return createUsageQuotaPort();
  });
  const codexDesktop = memoizePort(async () => {
    const { createCodexDesktopPort } = await import(
      "./feature-ports/codexDesktop"
    );
    return createCodexDesktopPort();
  });
  const configPack = memoizePort(async () => {
    const { createConfigPackPort } = await import("./feature-ports/configPack");
    return createConfigPackPort();
  });
  const databaseRecovery = memoizePort(async () => {
    const { createDatabaseRecoveryPort } = await import(
      "./feature-ports/databaseRecovery"
    );
    return createDatabaseRecoveryPort();
  });
  const models = memoizePort(async () => {
    const { createModelFeaturePorts } = await import("./feature-ports/models");
    return createModelFeaturePorts();
  });
  const sessionMigration = memoizePort(async () => {
    const { createSessionMigrationPort } = await import(
      "./feature-ports/sessionMigration"
    );
    return createSessionMigrationPort();
  });
  const workspaceTransfer = memoizePort(async () => {
    const { createWorkspaceTransferPort } = await import(
      "./feature-ports/workspaceTransfer"
    );
    return createWorkspaceTransferPort();
  });
  const experimentalSubscriptions = memoizePort(async () => {
    const { createExperimentalSubscriptionsPort } = await import(
      "./feature-ports/experimentalSubscriptions"
    );
    return createExperimentalSubscriptionsPort();
  });
  const managedAuth = memoizePort(async () => {
    const { createManagedAuthPort } = await import(
      "./feature-ports/managedAuth"
    );
    return createManagedAuthPort();
  });
  const changePlans = memoizePort(async () => {
    const { createChangePlansPort } = await import(
      "./feature-ports/changePlans"
    );
    return createChangePlansPort();
  });
  const changeSnapshots = memoizePort(async () => {
    const { createChangeSnapshotsPort } = await import(
      "./feature-ports/changeSnapshots"
    );
    return createChangeSnapshotsPort();
  });
  const qoderTrae = memoizePort(async () => {
    const { createQoderTraeFeaturePorts } = await import(
      "./feature-ports/qoderTrae"
    );
    return createQoderTraeFeaturePorts();
  });
  const content = memoizePort(async () => {
    const { createContentFeaturePorts } = await import(
      "./feature-ports/content"
    );
    return createContentFeaturePorts();
  });
  const persona = memoizePort(async () =>
    (await import("./feature-ports/persona")).createPersonaPort(),
  );

  return withSharedReads({
    usageQuota: {
      dashboard: async (...args) => (await usageQuota()).dashboard(...args),
      dayBreakdown: async (...args) =>
        (await usageQuota()).dayBreakdown(...args),
      session: async (...args) => (await usageQuota()).session(...args),
      sync: async () => (await usageQuota()).sync(),
      listQuotaChannels: async () => (await usageQuota()).listQuotaChannels(),
      quota: async (...args) => (await usageQuota()).quota(...args),
    },
    appUpdater: {
      isSupported: true,
      getState: async () => (await appUpdater()).appUpdaterPort.getState(),
      checkForUpdate: async (options) =>
        (await appUpdater()).appUpdaterPort.checkForUpdate(options),
      skipVersion: async (version) =>
        (await appUpdater()).appUpdaterPort.skipVersion(version),
      downloadUpdate: async (options) =>
        (await appUpdater()).appUpdaterPort.downloadUpdate(options),
      cancelDownload: async () =>
        (await appUpdater()).appUpdaterPort.cancelDownload(),
      applyUpdate: async (options) =>
        (await appUpdater()).appUpdaterPort.applyUpdate(options),
      getCacheInfo: async () =>
        (await appUpdater()).appUpdaterPort.getCacheInfo(),
      clearCache: async () => (await appUpdater()).appUpdaterPort.clearCache(),
      subscribe: async (listener) =>
        (await appUpdater()).appUpdaterPort.subscribe(listener),
    },
    configPack: {
      list: async (...args) => (await configPack()).list(...args),
      pickFile: async (...args) => (await configPack()).pickFile(...args),
      previewImport: async (...args) =>
        (await configPack()).previewImport(...args),
      apply: async (...args) => (await configPack()).apply(...args),
      previewExport: async (...args) =>
        (await configPack()).previewExport(...args),
      saveExport: async (...args) => (await configPack()).saveExport(...args),
      cancel: async (...args) => (await configPack()).cancel(...args),
    },
    credentialVault: {
      status: async (...args) => (await credentialVault()).status(...args),
      perform: async (...args) => (await credentialVault()).perform(...args),
    },
    databaseRecovery: {
      list: async () => (await databaseRecovery()).list(),
      restore: async (filename) => (await databaseRecovery()).restore(filename),
      checkReadability: async () =>
        (await databaseRecovery()).checkReadability(),
    },
    agentAuth: {
      getObservation: async (...args) =>
        (await agentAuth()).getObservation(...args),
      getActiveSession: async (...args) =>
        (await agentAuth()).getActiveSession(...args),
      startSession: async (...args) =>
        (await agentAuth()).startSession(...args),
      getSession: async (...args) => (await agentAuth()).getSession(...args),
      stopWaiting: async (...args) => (await agentAuth()).stopWaiting(...args),
    },
    experimentalSubscriptions: {
      listBindings: async () =>
        (await experimentalSubscriptions()).listBindings(),
      pause: async (target) =>
        (await experimentalSubscriptions()).pause(target),
      disconnect: async (target) =>
        (await experimentalSubscriptions()).disconnect(target),
      get: async () => (await experimentalSubscriptions()).get(),
      setVisible: async (visible) =>
        (await experimentalSubscriptions()).setVisible(visible),
      accept: async (request) =>
        (await experimentalSubscriptions()).accept(request),
    },
    managedAuth: {
      getOverview: async () => (await managedAuth()).getOverview(),
      getAccountQuota: async (...args) =>
        (await managedAuth()).getAccountQuota(...args),
      startLogin: async (...args) => (await managedAuth()).startLogin(...args),
      getLoginSession: async (...args) =>
        (await managedAuth()).getLoginSession(...args),
      cancelLogin: async (...args) =>
        (await managedAuth()).cancelLogin(...args),
      reopenLogin: async (...args) =>
        (await managedAuth()).reopenLogin(...args),
      confirmLogin: async (...args) =>
        (await managedAuth()).confirmLogin(...args),
      switchLoginMethod: async (...args) =>
        (await managedAuth()).switchLoginMethod(...args),
      setDefaultAccount: async (...args) =>
        (await managedAuth()).setDefaultAccount(...args),
      previewAccountRemoval: async (...args) =>
        (await managedAuth()).previewAccountRemoval(...args),
      removeAccount: async (...args) =>
        (await managedAuth()).removeAccount(...args),
      previewConnectionAction: async (...args) =>
        (await managedAuth()).previewConnectionAction(...args),
      applyConnectionAction: async (...args) =>
        (await managedAuth()).applyConnectionAction(...args),
    },
    agentInstallReadiness: {
      get: async (...args) => (await agentInstallReadiness()).get(...args),
      getInventory: async (...args) =>
        (await agentInstallReadiness()).getInventory(...args),
      startAction: async (...args) =>
        (await agentInstallReadiness()).startAction(...args),
      cancelAction: async (...args) =>
        (await agentInstallReadiness()).cancelAction(...args),
      getActionJob: async (...args) =>
        (await agentInstallReadiness()).getActionJob(...args),
      preflight: async (...args) =>
        (await agentInstallReadiness()).preflight(...args),
    },
    changePlans: {
      createCodexProviderSwitchPlan: async (...args) =>
        (await changePlans()).createCodexProviderSwitchPlan(...args),
      createCodexProviderUpsertPlan: async (...args) =>
        (await changePlans()).createCodexProviderUpsertPlan(...args),
      createWorkBuddySubscriptionPlan: async (request) =>
        (
          await import("./feature-ports/experimentalSubscriptions")
        ).invokeCreateWorkBuddySubscriptionPlan(request),
      createWorkBuddySavePlan: async (...args) =>
        (await changePlans()).createWorkBuddySavePlan(...args),
      applyChangePlan: async (...args) =>
        (await changePlans()).applyChangePlan(...args),
      cancelChangeJob: async (...args) =>
        (await changePlans()).cancelChangeJob(...args),
      getChangeJob: async (...args) =>
        (await changePlans()).getChangeJob(...args),
      listRecoverableChangeJobs: async () =>
        (await changePlans()).listRecoverableChangeJobs(),
      readChangePlanReceipts: async (input) =>
        (await changePlans()).readChangePlanReceipts(input),
    },
    changeSnapshots: {
      pendingAssignments: async (kind) =>
        (await changeSnapshots()).pendingAssignments(kind),
      confirmAssignmentDelivery: async (row) =>
        (await changeSnapshots()).confirmAssignmentDelivery!(row),
      acknowledgeAssignment: async (id) =>
        (await changeSnapshots()).acknowledgeAssignment(id),
      verifyAssignment: async (...request) =>
        (await changeSnapshots()).verifyAssignment(...request),
      assign: async (targetId, args) =>
        (await changeSnapshots()).assign(targetId, args),
      lookupAssignment: async (id) =>
        (await changeSnapshots()).lookupAssignment(id),
      previewInterruptedConfig: async (snapshotId) =>
        (await changeSnapshots()).previewInterruptedConfig(snapshotId),
      keepInterruptedConfig: async (snapshotId, reviewId) =>
        (await changeSnapshots()).keepInterruptedConfig(snapshotId, reviewId),
      previewLegacyCleanup: async () =>
        (await changeSnapshots()).previewLegacyCleanup(),
      confirmLegacyCleanup: async (id) =>
        (await changeSnapshots()).confirmLegacyCleanup(id),
      list: async (limit) => (await changeSnapshots()).list(limit),
      undo: async (...args) => (await changeSnapshots()).undo(...args),
      batchToggleSkillApp: async (args) =>
        (await changeSnapshots()).batchToggleSkillApp(args),
      batchToggleMcpApp: async (args) =>
        (await changeSnapshots()).batchToggleMcpApp(args),
    },
    ...createAgentFeaturePorts(),
    qoderwork: {
      getHooks: async () => (await qoderTrae()).qoderwork.getHooks(),
      saveHooks: async (...args) =>
        (await qoderTrae()).qoderwork.saveHooks(...args),
    },
    externalMcp: {
      validate: async (...args) =>
        (await qoderTrae()).externalMcp.validate(...args),
    },
    traeWork: {
      validateModelConfig: async (...args) =>
        (await qoderTrae()).traeWork.validateModelConfig(...args),
      testModelEndpoint: async (...args) =>
        (await qoderTrae()).traeWork.testModelEndpoint(...args),
      cancelModelEndpoint: async (...args) =>
        (await qoderTrae()).traeWork.cancelModelEndpoint(...args),
      getModelIds: async () => (await qoderTrae()).traeWork.getModelIds(),
    },
    codexDesktop: {
      getLocalStatus: async (...args) =>
        (await codexDesktop()).getLocalStatus(...args),
      checkLatest: async (...args) =>
        (await codexDesktop()).checkLatest(...args),
      getJob: async (...args) => (await codexDesktop()).getJob(...args),
      prepareInstall: async (...args) =>
        (await codexDesktop()).prepareInstall(...args),
      startInstall: async (...args) =>
        (await codexDesktop()).startInstall(...args),
      cancelInstall: async (...args) =>
        (await codexDesktop()).cancelInstall(...args),
      launch: async (...args) => (await codexDesktop()).launch(...args),
      openLogDirectory: async (...args) =>
        (await codexDesktop()).openLogDirectory(...args),
      subscribeJobUpdates: async (...args) =>
        (await codexDesktop()).subscribeJobUpdates(...args),
    },
    byokBackup: {
      read: async () => (await models()).byokBackup.read(),
      update: async (request) => (await models()).byokBackup.update(request),
    },
    providers: {
      getAll: async (...args) => (await models()).providers.getAll(...args),
      add: async (...args) => (await models()).providers.add(...args),
      update: async (...args) => (await models()).providers.update(...args),
      switch: async (...args) => (await models()).providers.switch(...args),
      getMode: async (...args) => (await models()).providers.getMode(...args),
      setMode: async (...args) => (await models()).providers.setMode(...args),
      setRoute: async (...args) => (await models()).providers.setRoute(...args),
      getStack: async (...args) => (await models()).providers.getStack(...args),
      setStackMember: async (...args) =>
        (await models()).providers.setStackMember(...args),
      adoptCodexCatalog: async (...args) =>
        (await models()).providers.adoptCodexCatalog(...args),
      getCodexReloadStatus: async () =>
        (await models()).providers.getCodexReloadStatus(),
      restartCodexDaemon: async (...args) =>
        (await models()).providers.restartCodexDaemon(...args),
      previewClaudeQuickSetup: async (...args) =>
        (await models()).providers.previewClaudeQuickSetup(...args),
      applyClaudeQuickSetupPreview: async (...args) =>
        (await models()).providers.applyClaudeQuickSetupPreview(...args),
      previewBatchSetup: async (...args) =>
        (await models()).providers.previewBatchSetup(...args),
      applyBatchSetup: async (...args) =>
        (await models()).providers.applyBatchSetup(...args),
      getProviderHeaderSummary: async (...args) =>
        (await models()).providers.getProviderHeaderSummary(...args),
      retryProviderHeaders: async () =>
        (await models()).providers.retryProviderHeaders(),
      probeCodexDraft: async (...args) =>
        (await models()).providers.probeCodexDraft(...args),
      probeSavedModel: async (...args) =>
        (await models()).providers.probeSavedModel(...args),
      getModelHealthOverview: async () =>
        (await models()).providers.getModelHealthOverview(),
      previewCloneModelConfig: async (...args) =>
        (await models()).providers.previewCloneModelConfig(...args),
      applyCloneModelConfig: async (...args) =>
        (await models()).providers.applyCloneModelConfig(...args),
      previewApiKeyRotation: async (...args) =>
        (await models()).providers.previewApiKeyRotation(...args),
      applyApiKeyRotation: async (...args) =>
        (await models()).providers.applyApiKeyRotation(...args),
      listCustomGatewayTemplates: async () =>
        (await models()).providers.listCustomGatewayTemplates(),
      saveCustomGatewayTemplate: async (...args) =>
        (await models()).providers.saveCustomGatewayTemplate(...args),
      deleteCustomGatewayTemplate: async (...args) =>
        (await models()).providers.deleteCustomGatewayTemplate(...args),
      getSummary: async (...args) =>
        (await models()).providers.getSummary(...args),
      getProxyRestorePreview: async (...args) =>
        (await models()).providers.getProxyRestorePreview(...args),
      restoreManagedProxy: async (...args) =>
        (await models()).providers.restoreManagedProxy(...args),
      applyQuickSetupWithResult: async (...args) =>
        (await models()).providers.applyQuickSetupWithResult(...args),
      fetchModels: async (...args) =>
        (await models()).providers.fetchModels(...args),
      checkReachability: async (...args) =>
        (await models()).providers.checkReachability(...args),
      checkModel: async (...args) =>
        (await models()).providers.checkModel(...args),
      getModelProbeStatus: async (...args) =>
        (await models()).providers.getModelProbeStatus(...args),
      cancelModelProbe: async (...args) =>
        (await models()).providers.cancelModelProbe(...args),
      bindXaiManaged: async (...args) =>
        (await models()).providers.bindXaiManaged(...args),
      bindManagedProxy: async (...args) =>
        (await models()).providers.bindManagedProxy(...args),
      fetchXaiManagedModels: async (...args) =>
        (await models()).providers.fetchXaiManagedModels(...args),
    },
    workbuddy: {
      getSubscriptionSource: async () =>
        (await models()).workbuddy.getSubscriptionSource(),
      getStatus: async (...args) =>
        (await models()).workbuddy.getStatus(...args),
      getModelIds: async (...args) =>
        (await models()).workbuddy.getModelIds(...args),
      fetchModels: async (...args) =>
        (await models()).workbuddy.fetchModels(...args),
      saveModels: async (...args) =>
        (await models()).workbuddy.saveModels(...args),
      checkReachability: async (...args) =>
        (await models()).workbuddy.checkReachability(...args),
      checkModel: async (...args) =>
        (await models()).workbuddy.checkModel(...args),
      getModelProbeStatus: async (...args) =>
        (await models()).workbuddy.getModelProbeStatus(...args),
      cancelModelProbe: async (...args) =>
        (await models()).workbuddy.cancelModelProbe(...args),
    },
    opencodeModels: {
      restoreManagedProxy: async (...args) =>
        (await models()).opencodeModels.restoreManagedProxy(...args),
      bindManagedProxy: async (...args) =>
        (await models()).opencodeModels.bindManagedProxy(...args),
      getSnapshot: async (...args) =>
        (await models()).opencodeModels.getSnapshot(...args),
      fetchProviderModels: async (...args) =>
        (await models()).opencodeModels.fetchProviderModels(...args),
      saveModels: async (...args) =>
        (await models()).opencodeModels.saveModels(...args),
      checkReachability: async (...args) =>
        (await models()).opencodeModels.checkReachability(...args),
      checkModel: async (...args) =>
        (await models()).opencodeModels.checkModel(...args),
      getModelProbeStatus: async (...args) =>
        (await models()).opencodeModels.getModelProbeStatus(...args),
      cancelModelProbe: async (...args) =>
        (await models()).opencodeModels.cancelModelProbe(...args),
    },
    ompModels: {
      readConfig: async () => (await models()).ompModels.readConfig(),
      discoverCli: async () => (await models()).ompModels.discoverCli(),
      previewSave: async (...args) =>
        (await models()).ompModels.previewSave(...args),
      applySave: async (...args) =>
        (await models()).ompModels.applySave(...args),
    },
    ...createSimpleFeaturePorts(),
    prompts: {
      getAll: async (...args) => (await content()).prompts.getAll(...args),
      getCurrentFileContent: async (...args) =>
        (await content()).prompts.getCurrentFileContent(...args),
      upsert: async (...args) => (await content()).prompts.upsert(...args),
      delete: async (...args) => (await content()).prompts.delete(...args),
      enable: async (...args) => (await content()).prompts.enable(...args),
      importFromFile: async (...args) =>
        (await content()).prompts.importFromFile(...args),
    },
    persona: {
      read: async (...args) => (await persona()).read(...args),
      save: async (...args) => (await persona()).save(...args),
      preview: async (...args) => (await persona()).preview(...args),
      apply: async (...args) => (await persona()).apply(...args),
      cancel: async (...args) => (await persona()).cancel(...args),
      undo: async (...args) => (await persona()).undo(...args),
    },
    memory: {
      readDocument: async (...args) =>
        (await content()).memory.readDocument(...args),
      writeDocument: async (...args) =>
        (await content()).memory.writeDocument(...args),
      getHermesLimits: async () => (await content()).memory.getHermesLimits(),
      setHermesEnabled: async (...args) =>
        (await content()).memory.setHermesEnabled(...args),
      listDailyFiles: async () => (await content()).memory.listDailyFiles(),
      readDailyFile: async (...args) =>
        (await content()).memory.readDailyFile(...args),
      writeDailyFile: async (...args) =>
        (await content()).memory.writeDailyFile(...args),
      deleteDailyFile: async (...args) =>
        (await content()).memory.deleteDailyFile(...args),
      searchDailyFiles: async (...args) =>
        (await content()).memory.searchDailyFiles(...args),
      openOpenClawDirectory: async (...args) =>
        (await content()).memory.openOpenClawDirectory(...args),
    },
    sessions: {
      listSessions: async (...args) =>
        (await sessionMigration()).listSessions(...args),
      getSessionMessages: async (...args) =>
        (await sessionMigration()).getSessionMessages(...args),
      previewSessionMigration: async (...args) =>
        (await sessionMigration()).previewSessionMigration(...args),
      exportSessionPackage: async (...args) =>
        (await sessionMigration()).exportSessionPackage(...args),
      readSessionPackage: async (...args) =>
        (await sessionMigration()).readSessionPackage(...args),
      probeLocalProvider: async (...args) =>
        (await sessionMigration()).probeLocalProvider(...args),
      getReleaseCapabilityMatrix: async (...args) =>
        (await sessionMigration()).getReleaseCapabilityMatrix(...args),
      restoreSessionPackage: async (...args) =>
        (await sessionMigration()).restoreSessionPackage(...args),
      verifyNativeReadback: async (...args) =>
        (await sessionMigration()).verifyNativeReadback(...args),
      listRestoreAttempts: async (...args) =>
        (await sessionMigration()).listRestoreAttempts(...args),
      reconcileRestoreAttempts: async (...args) =>
        (await sessionMigration()).reconcileRestoreAttempts(...args),
      recordUserAttestation: async (...args) =>
        (await sessionMigration()).recordUserAttestation(...args),
      openRestoredSession: async (...args) =>
        (await sessionMigration()).openRestoredSession(...args),
      pickDirectory: async (...args) =>
        (await sessionMigration()).pickDirectory(...args),
      pickPackageFile: async (...args) =>
        (await sessionMigration()).pickPackageFile(...args),
      pickExportPath: async (...args) =>
        (await sessionMigration()).pickExportPath(...args),
    },
    workspaceTransfer: {
      pickExportPath: async (...args) =>
        (await workspaceTransfer()).pickExportPath(...args),
      pickImportFile: async () => (await workspaceTransfer()).pickImportFile(),
      previewExport: async (...args) =>
        (await workspaceTransfer()).previewExport(...args),
      exportPack: async (...args) =>
        (await workspaceTransfer()).exportPack(...args),
      inspectPack: async (...args) =>
        (await workspaceTransfer()).inspectPack(...args),
      applyImport: async (...args) =>
        (await workspaceTransfer()).applyImport(...args),
      listSshHosts: async () => (await workspaceTransfer()).listSshHosts(),
      testSshTarget: async (...args) =>
        (await workspaceTransfer()).testSshTarget(...args),
      previewSshPush: async (...args) =>
        (await workspaceTransfer()).previewSshPush(...args),
      applySshPush: async (...args) =>
        (await workspaceTransfer()).applySshPush(...args),
      listSshPushProfiles: async () =>
        (await workspaceTransfer()).listSshPushProfiles(),
      saveSshPushProfile: async (...args) =>
        (await workspaceTransfer()).saveSshPushProfile(...args),
      deleteSshPushProfile: async (...args) =>
        (await workspaceTransfer()).deleteSshPushProfile(...args),
      listWslDistros: async () => (await workspaceTransfer()).listWslDistros(),
      previewWslSync: async (...args) =>
        (await workspaceTransfer()).previewWslSync(...args),
      applyWslSync: async (...args) =>
        (await workspaceTransfer()).applyWslSync(...args),
    },
    tooling: createGrokToolingPort(),
    workbenchContext: {
      inspect: async (...args) => (await workbenchContext()).inspect(...args),
    },
    stateDiagnostics: {
      read: async (...args) => (await stateDiagnostics()).read(...args),
    },
    paletteImport: {
      isSupported: true,
      begin: async () => (await paletteImport()).begin(),
      preview: async (ticket) => (await paletteImport()).preview(ticket),
      apply: async (request) => (await paletteImport()).apply(request),
      cancel: async (ticket) => (await paletteImport()).cancel(ticket),
      getReceipts: async () => (await paletteImport()).getReceipts(),
    },
    workbenchRules: {
      preview: async (...args) => (await workbenchRules()).preview(...args),
      confirm: async (...args) => (await workbenchRules()).confirm(...args),
    },
    workbenchMemory: {
      read: async (...args) => (await workbenchMemory()).read(...args),
      update: async (...args) => (await workbenchMemory()).update(...args),
    },
    workbenchMethods: {
      read: async (...args) => (await workbenchMethods()).read(...args),
      update: async (...args) => (await workbenchMethods()).update(...args),
      preview: async (...args) => (await workbenchMethods()).preview(...args),
      draftFromResult: async (...args) =>
        (await workbenchMethods()).draftFromResult(...args),
      previewExport: async (...args) =>
        (await workbenchMethods()).previewExport(...args),
      export: async (...args) => (await workbenchMethods()).export(...args),
      import: async (...args) => (await workbenchMethods()).import(...args),
    },
    workbenchTeam: {
      read: async (...args) => (await workbenchTeam()).read(...args),
      preview: async (...args) => (await workbenchTeam()).preview(...args),
      accept: async (...args) => (await workbenchTeam()).accept(...args),
      revoke: async (...args) => (await workbenchTeam()).revoke(...args),
    },
    workbenchHandoff: {
      preview: async (...args) => (await workbenchHandoff()).preview(...args),
      prepare: async (...args) => (await workbenchHandoff()).prepare(...args),
    },
    toolCatalog: {
      readDrift: async (scope) => (await toolCatalog()).readDrift(scope),
      read: async (...args) => (await toolCatalog()).read(...args),
      probe: async (...args) => (await toolCatalog()).probe(...args),
    },
    projectHome: {
      read: async (...args) => (await projectHome()).read(...args),
      readPage: async (...args) => (await projectHome()).readPage!(...args),
      create: async (...args) => (await projectHome()).create(...args),
      select: async (...args) => (await projectHome()).select(...args),
      removeIndex: async (...args) =>
        (await projectHome()).removeIndex(...args),
      saveNextStep: async (...args) =>
        (await projectHome()).saveNextStep!(...args),
      openItem: async (...args) => (await projectHome()).openItem(...args),
      exportHistory: async (...args) =>
        (await projectHome()).exportHistory(...args),
    },
    workbenchTask: deferredTaskPort(),
  });
}
