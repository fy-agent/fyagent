import type { StateDiagnosticsPort } from "./state-diagnostics";
import type { PaletteImportPort } from "./palette-import";
import type { WorkbenchRulesPort } from "./workbench-rules";
import type { WorkbenchHandoffPort } from "./workbench-handoff";
import type { WorkbenchTeamPort } from "./workbench-team";
import type { WorkbenchMethodsPort } from "./workbench-methods";
import type { ToolCatalogPort } from "./tool-catalog";
import type { WorkbenchMemoryPort } from "./workbench-memory";
import type { WorkbenchContextPort } from "./workbench-context";
import type { Provider } from "../../domain/configuration/types";
import type {
  AppModeView,
  ProxyStack,
  CodexDaemonRestartOutcome,
  CodexStaleClients,
} from "../../domain/configuration/types/proxy";
import type {
  ClaudeQuickSetupPreview,
  ClaudeQuickSetupApplyRequest,
  ClaudeQuickSetupOutcome,
} from "./claude-quick-setup";
import type { FirstUseGuideState } from "./first-use-guide";
import type {
  CuratedSkillScene,
  PreviewSkillRequest,
  SkillPreview,
  SkillsShSearchResult,
} from "./skill-discovery";
import type {
  McpImportReport,
  McpImportSourceId,
  RemoteMcpProbeResult,
} from "./mcp";
import type {
  CodexInstallPreflight,
  JobSnapshot,
  LocalInstallStatus,
  RemoteReleaseStatus,
} from "@/domain/codex-desktop";

import type {
  AgentCatalogResult,
  AgentCatalogId,
  DiscoverableSkill,
  DiscoverableSkillsPage,
  DiscoverSkillsPageRequest,
  FeatureSettings,
  ImportSkillSelection,
  InstalledSkill,
  McpServer,
  McpServersMap,
  SkillBackupEntry,
  SkillMigrationResult,
  SkillRepo,
  SkillHubSearchResult,
  SkillUpdateInfo,
  McpTargetId,
  SkillTargetId,
  UnmanagedSkill,
  ProviderAppId,
  ProviderQuickSetupRequest,
  ProviderMutationResult,
  ProviderProxyRestorePreview,
  ProviderSummaryQueryData,
  ProviderSwitchResult,
  WorkBuddyFetchModelsRequest,
  WorkBuddyFetchModelsResult,
  WorkBuddyModelIdsResult,
  WorkBuddySaveModelsRequest,
  WorkBuddySaveModelsResult,
  WorkBuddyStatus,
  BindXaiManagedRequest,
  BindXaiManagedResult,
  BindManagedProxyRequest,
  BindManagedProxyResult,
  BindOpenCodeManagedRequest,
  BindOpenCodeManagedResult,
  BatchProviderPreviewRequest,
  BatchProviderPreviewResult,
  BatchProviderApplyRequest,
  BatchProviderApplyResult,
  ModelHealthOverview,
  CloneModelConfigRequest,
  ApiKeyRotationPreviewRequest,
  ApiKeyRotationApplyRequest,
  CustomGatewayTemplate,
  SaveCustomGatewayTemplateRequest,
  ExternalAgentLaunchDestination,
  ExternalAgentLaunchResult,
  ExternalAgentRuntimeStatus,
  QoderWorkHooksSnapshot,
  SaveQoderWorkHooksRequest,
  SaveQoderWorkHooksResult,
  ExternalMcpAgentId,
  ExternalMcpValidationResult,
  TraeWorkModelRequest,
  TraeModelValidationResult,
  TraeModelProbeResult,
  CancelTraeModelProbeResult,
  TraeWorkModelIdsResult,
  FetchedModelList,
  FetchedModelRef,
  OpenCodeFetchModelsRequest,
  OpenCodeModelSnapshot,
  OpenCodeSaveModelsRequest,
  OpenCodeSaveModelsResult,
  ModelProbeRequest,
  ModelProbeResult,
  ModelProbeSnapshot,
  ReachabilityResult,
  SavedModelProbeRequest,
  SavedModelProbeResult,
  DailyMemoryFileInfo,
  DailyMemorySearchResult,
  HermesMemoryKind,
  HermesMemoryLimits,
  ManagedPrompt,
  MemoryDocumentId,
  OpenClawDirectory,
  PromptAppId,
} from "./types";
import type { AgentInstallReadinessPort } from "./agent-install-readiness";
import type { AgentAuthPort } from "./agent-auth";
import type {
  ExperimentalSubscriptionsPort,
  XaiManagedModelsScope,
} from "./experimental-subscriptions";
import type { ManagedAuthPort } from "./managed-auth";
import type { ChangePlansPort } from "./change-plans";
import type { ChangeSnapshotsPort } from "./change-snapshots";
import type { CredentialVaultPort } from "./credential-vault";
import type { GrokToolingPort } from "./grok-tooling";
import type { CodexDraftProbeRequest, FetchModelsOptions } from "./models";
import type { OmpModelsPort } from "./omp";
import type { HeaderDraft, HeaderSummary } from "./provider-headers";
import type { UsageQuotaPort } from "./usage-quota";
import type { ProjectHomePort } from "./project-home";
import type { WorkbenchTaskPort } from "./workbench-task";
import type { WriteRequest } from "./write-receipts";

export interface AgentCatalogPort {
  get(): Promise<AgentCatalogResult>;
}

export interface ExternalAgentsPort {
  getStatus(agentId: AgentCatalogId): Promise<ExternalAgentRuntimeStatus>;
  launch(
    agentId: AgentCatalogId,
    destination: ExternalAgentLaunchDestination,
  ): Promise<ExternalAgentLaunchResult>;
}

export interface QoderWorkPort {
  getHooks(): Promise<QoderWorkHooksSnapshot>;
  saveHooks(
    request: SaveQoderWorkHooksRequest,
  ): Promise<SaveQoderWorkHooksResult>;
}

export interface ExternalMcpPort {
  validate(
    agentId: ExternalMcpAgentId,
    config: Record<string, unknown>,
  ): Promise<ExternalMcpValidationResult>;
}

export interface TraeWorkPort {
  validateModelConfig(
    request: TraeWorkModelRequest,
  ): Promise<TraeModelValidationResult>;
  testModelEndpoint(
    requestId: string,
    request: TraeWorkModelRequest,
  ): Promise<TraeModelProbeResult>;
  cancelModelEndpoint(requestId: string): Promise<CancelTraeModelProbeResult>;
  getModelIds(): Promise<TraeWorkModelIdsResult>;
}

export interface CodexDesktopPort {
  getLocalStatus(): Promise<LocalInstallStatus>;
  checkLatest(force: boolean): Promise<RemoteReleaseStatus>;
  getJob(): Promise<JobSnapshot | null>;
  prepareInstall(expectedReleaseId: string): Promise<CodexInstallPreflight>;
  startInstall(
    expectedReleaseId: string,
    confirmationId: string,
  ): Promise<JobSnapshot>;
  cancelInstall(jobId: string): Promise<JobSnapshot>;
  launch(): Promise<void>;
  openLogDirectory(): Promise<void>;
  subscribeJobUpdates(
    onSnapshot: (snapshot: JobSnapshot) => void,
  ): Promise<() => void>;
}

export interface ProvidersPort {
  getAll(app: "claude" | "codex"): Promise<Record<string, Provider>>;
  add(
    app: "claude" | "codex",
    provider: Provider,
  ): Promise<ProviderMutationResult<boolean>>;
  update(
    app: "claude" | "codex",
    provider: Provider,
  ): Promise<ProviderMutationResult<boolean>>;
  switch(
    app: "claude" | "codex",
    id: string,
  ): Promise<ProviderMutationResult<ProviderSwitchResult>>;
  getMode(app: "claude" | "codex"): Promise<AppModeView>;
  setMode(
    app: "claude" | "codex",
    enabled: boolean,
    stack?: boolean,
    route?: string | null,
  ): Promise<void>;
  setRoute(app: "claude" | "codex", providerId: string): Promise<unknown>;
  getStack(app: "claude" | "codex"): Promise<ProxyStack>;
  setStackMember(
    app: "claude" | "codex",
    providerId: string,
    enabled: boolean,
  ): Promise<string | null>;
  adoptCodexCatalog(): Promise<string | null>;
  getCodexReloadStatus(): Promise<CodexStaleClients | null>;
  restartCodexDaemon(): Promise<CodexDaemonRestartOutcome>;

  previewClaudeQuickSetup(
    request: ProviderQuickSetupRequest,
  ): Promise<ClaudeQuickSetupPreview>;
  applyClaudeQuickSetupPreview(
    request: ClaudeQuickSetupApplyRequest,
  ): Promise<ClaudeQuickSetupOutcome>;
  previewBatchSetup(
    request: BatchProviderPreviewRequest,
  ): Promise<BatchProviderPreviewResult>;
  applyBatchSetup(
    request: BatchProviderApplyRequest,
    write?: WriteRequest,
  ): Promise<BatchProviderApplyResult>;
  getModelHealthOverview(): Promise<ModelHealthOverview>;
  previewCloneModelConfig(
    request: CloneModelConfigRequest,
  ): Promise<BatchProviderPreviewResult>;
  applyCloneModelConfig(
    request: CloneModelConfigRequest,
    previewId: string,
  ): Promise<BatchProviderApplyResult>;
  previewApiKeyRotation(
    request: ApiKeyRotationPreviewRequest,
  ): Promise<BatchProviderPreviewResult>;
  applyApiKeyRotation(
    request: ApiKeyRotationApplyRequest,
  ): Promise<BatchProviderApplyResult>;
  listCustomGatewayTemplates(): Promise<CustomGatewayTemplate[]>;
  saveCustomGatewayTemplate(
    request: SaveCustomGatewayTemplateRequest,
  ): Promise<CustomGatewayTemplate>;
  deleteCustomGatewayTemplate(id: string): Promise<boolean>;
  getProviderHeaderSummary(providerId: string): Promise<HeaderSummary>;
  retryProviderHeaders(): Promise<HeaderSummary>;
  probeCodexDraft(
    request: CodexDraftProbeRequest,
  ): Promise<SavedModelProbeResult>;
  probeSavedModel(
    request: SavedModelProbeRequest,
    requestHeaderDraft?: HeaderDraft,
  ): Promise<SavedModelProbeResult>;
  getSummary(app: ProviderAppId): Promise<ProviderSummaryQueryData>;
  getProxyRestorePreview(
    app: ProviderAppId,
  ): Promise<ProviderProxyRestorePreview>;
  restoreManagedProxy(app: ProviderAppId): Promise<void>;
  applyQuickSetupWithResult(
    request: ProviderQuickSetupRequest,
    app: ProviderAppId,
    write?: WriteRequest,
  ): Promise<ProviderMutationResult<ProviderSwitchResult>>;
  fetchModels(
    baseUrl: string,
    apiKey: string,
    options?: FetchModelsOptions,
  ): Promise<FetchedModelRef[]>;
  checkReachability(baseUrl: string): Promise<ReachabilityResult>;
  checkModel(request: ModelProbeRequest): Promise<ModelProbeResult>;
  getModelProbeStatus(requestId: string): Promise<ModelProbeSnapshot>;
  cancelModelProbe(requestId: string): Promise<ModelProbeSnapshot>;
  bindXaiManaged(request: BindXaiManagedRequest): Promise<BindXaiManagedResult>;
  bindManagedProxy(
    request: BindManagedProxyRequest,
  ): Promise<BindManagedProxyResult>;
  fetchXaiManagedModels(
    accountId: string,
    scope?: XaiManagedModelsScope,
  ): Promise<WorkBuddyFetchModelsResult>;
}

export interface WorkBuddyPort {
  getSubscriptionSource(): Promise<
    import("./models").WorkBuddySubscriptionSourceResult
  >;
  getStatus(): Promise<WorkBuddyStatus>;
  getModelIds(): Promise<WorkBuddyModelIdsResult>;
  fetchModels(
    request: WorkBuddyFetchModelsRequest,
  ): Promise<WorkBuddyFetchModelsResult>;
  saveModels(
    request: WorkBuddySaveModelsRequest,
  ): Promise<WorkBuddySaveModelsResult>;
  checkReachability(baseUrl: string): Promise<ReachabilityResult>;
  checkModel(request: ModelProbeRequest): Promise<ModelProbeResult>;
  getModelProbeStatus(requestId: string): Promise<ModelProbeSnapshot>;
  cancelModelProbe(requestId: string): Promise<ModelProbeSnapshot>;
}

export interface OpenCodeModelsPort {
  restoreManagedProxy(): Promise<void>;
  bindManagedProxy(
    request: BindOpenCodeManagedRequest,
  ): Promise<BindOpenCodeManagedResult>;
  getSnapshot(): Promise<OpenCodeModelSnapshot>;
  fetchProviderModels(
    request: OpenCodeFetchModelsRequest,
  ): Promise<FetchedModelList>;
  saveModels(
    request: OpenCodeSaveModelsRequest,
    write?: WriteRequest,
  ): Promise<OpenCodeSaveModelsResult>;
  checkReachability(baseUrl: string): Promise<ReachabilityResult>;
  checkModel(request: ModelProbeRequest): Promise<ModelProbeResult>;
  getModelProbeStatus(requestId: string): Promise<ModelProbeSnapshot>;
  cancelModelProbe(requestId: string): Promise<ModelProbeSnapshot>;
}

export interface SkillsPort {
  getCuratedScenes(): Promise<CuratedSkillScene[]>;
  previewDiscoverableSkill(request: PreviewSkillRequest): Promise<SkillPreview>;
  searchSkillsSh(
    query: string,
    limit: number,
    offset: number,
  ): Promise<SkillsShSearchResult>;
  getInstalled(): Promise<InstalledSkill[]>;
  getBackups(): Promise<SkillBackupEntry[]>;
  deleteBackup(backupId: string): Promise<boolean>;
  install(
    skill: DiscoverableSkill,
    currentApp: SkillTargetId,
  ): Promise<InstalledSkill>;
  uninstall(id: string): Promise<{ backupPath?: string }>;
  restoreBackup(
    backupId: string,
    currentApp: SkillTargetId,
  ): Promise<InstalledSkill>;
  toggleApp(id: string, app: SkillTargetId, enabled: boolean): Promise<boolean>;
  scanUnmanaged(): Promise<UnmanagedSkill[]>;
  importFromApps(imports: ImportSkillSelection[]): Promise<InstalledSkill[]>;
  discoverPage(
    request: DiscoverSkillsPageRequest,
  ): Promise<DiscoverableSkillsPage>;
  checkUpdates(): Promise<SkillUpdateInfo[]>;
  update(id: string): Promise<InstalledSkill>;
  migrateStorage(target: "fyagent" | "unified"): Promise<SkillMigrationResult>;
  searchSkillHub(
    query: string,
    limit: number,
    offset: number,
    category?: string,
  ): Promise<SkillHubSearchResult>;
  installSkillHub(
    slug: string,
    currentApp: SkillTargetId,
  ): Promise<InstalledSkill[]>;
  getRepos(): Promise<SkillRepo[]>;
  addRepo(repo: SkillRepo): Promise<boolean>;
  removeRepo(owner: string, name: string): Promise<boolean>;
  pickZip(): Promise<string | null>;
  installFromZip(
    filePath: string,
    currentApp: SkillTargetId,
  ): Promise<InstalledSkill[]>;
}

export interface ConfigWriteReceipt {
  readonly changed?: boolean;
  readonly snapshotId?: string | null;
}

export interface McpPort {
  probeRuntimes(): Promise<{ node: boolean; npx: boolean }>;
  create(server: McpServer): Promise<ConfigWriteReceipt | void>;
  getAll(): Promise<McpServersMap>;
  upsert(
    server: McpServer,
    expected: { original: McpServer; retainOnly: McpTargetId[] },
  ): Promise<ConfigWriteReceipt | void>;
  delete(id: string): Promise<ConfigWriteReceipt | boolean>;
  toggleApp(
    serverId: string,
    app: McpTargetId,
    enabled: boolean,
  ): Promise<void>;
  importFromApps(sources?: McpImportSourceId[]): Promise<McpImportReport>;
  probeRemote(id: string): Promise<RemoteMcpProbeResult>;
}

export interface SettingsPort {
  getAppVersion(): Promise<string>;
  get(): Promise<FeatureSettings>;
  save(settings: FeatureSettings): Promise<boolean>;
  getFirstUseGuideState(): Promise<FirstUseGuideState>;
  dismissFirstUseGuide(): Promise<"dismissed">;
  openExternal(url: string): Promise<void>;
}

export interface PromptsPort {
  getAll(app: PromptAppId): Promise<ManagedPrompt[]>;
  getCurrentFileContent(app: PromptAppId): Promise<string | null>;
  upsert(
    app: PromptAppId,
    prompt: ManagedPrompt,
  ): Promise<ConfigWriteReceipt | void>;
  delete(app: PromptAppId, id: string): Promise<ConfigWriteReceipt | void>;
  enable(app: PromptAppId, id: string): Promise<ConfigWriteReceipt | void>;
  importFromFile(app: PromptAppId): Promise<string>;
}

export interface MemoryPort {
  readDocument(id: MemoryDocumentId): Promise<string | null>;
  writeDocument(id: MemoryDocumentId, content: string): Promise<void>;
  getHermesLimits(): Promise<HermesMemoryLimits>;
  setHermesEnabled(kind: HermesMemoryKind, enabled: boolean): Promise<void>;
  listDailyFiles(): Promise<DailyMemoryFileInfo[]>;
  readDailyFile(filename: string): Promise<string | null>;
  writeDailyFile(filename: string, content: string): Promise<void>;
  deleteDailyFile(filename: string): Promise<void>;
  searchDailyFiles(query: string): Promise<DailyMemorySearchResult[]>;
  openOpenClawDirectory(subdir: OpenClawDirectory): Promise<void>;
}

export interface FeaturePorts {
  usageQuota: UsageQuotaPort;
  appUpdater: import("./app-updater").AppUpdaterPort;
  configPack: import("./config-pack").ConfigPackPort;
  credentialVault: CredentialVaultPort;
  databaseRecovery: import("./database-recovery").DatabaseRecoveryPort;
  catalog: AgentCatalogPort;
  agentAuth: AgentAuthPort;
  experimentalSubscriptions: ExperimentalSubscriptionsPort;
  managedAuth: ManagedAuthPort;
  agentInstallReadiness: AgentInstallReadinessPort;
  changePlans: ChangePlansPort;
  changeSnapshots: ChangeSnapshotsPort;
  externalAgents: ExternalAgentsPort;
  qoderwork: QoderWorkPort;
  externalMcp: ExternalMcpPort;
  traeWork: TraeWorkPort;
  codexDesktop: CodexDesktopPort;
  byokBackup: import("./byok-backup").ByokBackupPort;
  providers: ProvidersPort;
  workbuddy: WorkBuddyPort;
  opencodeModels: OpenCodeModelsPort;
  ompModels: OmpModelsPort;
  skills: SkillsPort;
  mcp: McpPort;
  prompts: PromptsPort;
  memory: MemoryPort;
  sessions: import("./session-migration").SessionMigrationPort;
  workspaceTransfer: import("./workspace-transfer").WorkspaceTransferPort;
  settings: SettingsPort;
  tooling: GrokToolingPort;
  workbenchContext: WorkbenchContextPort;
  stateDiagnostics: StateDiagnosticsPort;
  paletteImport: PaletteImportPort;
  workbenchRules: WorkbenchRulesPort;
  workbenchMemory: WorkbenchMemoryPort;
  workbenchMethods: WorkbenchMethodsPort;
  workbenchTeam: WorkbenchTeamPort;
  workbenchHandoff: WorkbenchHandoffPort;
  toolCatalog: ToolCatalogPort;
  projectHome: ProjectHomePort;
  workbenchTask: WorkbenchTaskPort;
}
