import {
  keepPreviousData,
  useQueries,
  useQuery,
  type QueryClient,
} from "@tanstack/react-query";

import { usePersistentVisibility } from "../ui/PersistentSurface";
import type { FeaturePorts } from "./ports";
import { useFeatures } from "./provider";
import type { ManagedAuthConnectionActionRequest } from "./managed-auth";
import type { PreviewSkillRequest } from "./skill-discovery";
import {
  PRODUCT_DIRECTORY,
  PROMPT_APP_IDS,
  SKILL_DISCOVERY_PAGE_SIZE,
  SKILLHUB_CATEGORY_ALL,
  type AgentCatalogId,
  type MemoryDocumentId,
  type PromptAppId,
  type SkillDiscoveryStatus,
  type SkillHubCategoryFilter,
  type SkillTargetId,
} from "./types";
import type { ProviderAppId } from "./types";

function useVisibleEnabled(enabled = true): boolean {
  const visible = usePersistentVisibility();
  return enabled && visible;
}

const scope = "fyagent";
const changeJobsKey = [scope, "change-plans", "job"] as const;
const dailyMemorySearchKey = [scope, "memory", "daily", "search"] as const;

export const featureKeys = {
  codexReloadStatus: [scope, "codex", "reload-status"] as const,
  providerMode: (app: "claude" | "codex") =>
    ["fyagent", "provider-mode", app] as const,
  providerStack: (app: "claude" | "codex") =>
    ["fyagent", "provider-stack", app] as const,
  providerList: (app: "claude" | "codex") =>
    ["fyagent", "provider-list", app] as const,
  configPackCandidates: [scope, "config-pack", "candidates"] as const,
  agentCatalog: [scope, "agents", "catalog"] as const,
  managedAuthOverview: [scope, "managed-auth", "overview"] as const,
  managedAuthAccountQuota: (accountId: string, revision: string) =>
    [scope, "managed-auth", "account-quota", accountId, revision] as const,
  managedAuthConnectionPreview: (request: ManagedAuthConnectionActionRequest) =>
    [scope, "managed-auth", "connection-preview", request] as const,
  agentAuthObservation: (agentId: AgentCatalogId) =>
    [scope, "agents", agentId, "auth-observation"] as const,
  agentInstallReadiness: (agentId: AgentCatalogId) =>
    [scope, "agents", agentId, "install-readiness"] as const,
  agentInstallationInventory: (agentId: AgentCatalogId) =>
    [scope, "agents", agentId, "installation-inventory"] as const,
  recoverableChangeJobs: [scope, "change-plans", "recoverable"] as const,
  changeJobs: changeJobsKey,
  changeJob: (jobId: string | null) => [...changeJobsKey, jobId] as const,
  providerSummary: (app: ProviderAppId) =>
    [scope, "providers", app, "summary"] as const,
  providerProxyRestorePreview: (app: ProviderAppId) =>
    [scope, "providers", app, "proxy-restore-preview"] as const,
  workbuddySubscriptionSource: [
    scope,
    "workbuddy",
    "subscription-source",
  ] as const,
  workbuddyStatus: [scope, "workbuddy", "status"] as const,
  workbuddyModelIds: [scope, "workbuddy", "model-ids"] as const,
  traeWorkModelIds: [scope, "trae-work", "model-ids"] as const,
  openCodeModelSnapshot: [scope, "opencode", "model-snapshot"] as const,
  ompConfig: [scope, "omp", "config"] as const,
  ompCliDiscovery: [scope, "omp", "cli-discovery"] as const,
  modelHealthOverview: [scope, "models", "health-overview"] as const,
  customGatewayTemplates: [
    scope,
    "models",
    "custom-gateway-templates",
  ] as const,
  sshHosts: [scope, "workspace-transfer", "ssh-hosts"] as const,
  sshPushProfiles: [scope, "workspace-transfer", "ssh-push-profiles"] as const,
  wslDistros: [scope, "workspace-transfer", "wsl-distros"] as const,
  usageQuotaDashboardPrefix: [scope, "usage-quota", "dashboard"] as const,
  usageQuotaDayBreakdownPrefix: [
    scope,
    "usage-quota",
    "day-breakdown",
  ] as const,
  usageQuotaSessionPrefix: [scope, "usage-quota", "session"] as const,
  usageQuotaDashboard: (
    days: 1 | 7 | 30,
    appType: string | null,
    model: string | null,
  ) =>
    [
      scope,
      "usage-quota",
      "dashboard",
      days,
      appType ?? "",
      model ?? "",
    ] as const,
  usageQuotaDayBreakdown: (
    date: string,
    appType: string | null,
    model: string | null,
  ) =>
    [
      scope,
      "usage-quota",
      "day-breakdown",
      date,
      appType ?? "",
      model ?? "",
    ] as const,
  usageQuotaSession: (appType: string, sessionId: string) =>
    [scope, "usage-quota", "session", appType, sessionId] as const,
  usageQuotaChannels: (openSessionId: number) =>
    [scope, "usage-quota", "channels", openSessionId] as const,
  usageQuotaChannel: (
    kind: string,
    appType: string,
    providerId: string | null,
    openSessionId: number,
    globalRefreshEpoch: number,
    localRefreshEpoch: number,
  ) =>
    [
      scope,
      "usage-quota",
      "channel",
      kind,
      appType,
      providerId ?? "",
      openSessionId,
      globalRefreshEpoch,
      localRefreshEpoch,
    ] as const,
  skills: [scope, "skills", "installed"] as const,
  skillBackups: [scope, "skills", "backups"] as const,
  skillCuratedScenes: [scope, "skills", "curated-scenes"] as const,
  skillDiscovery: [scope, "skills", "discovery"] as const,
  skillDiscoveryPreview: (request: PreviewSkillRequest | null) =>
    [scope, "skills", "discovery-preview", request] as const,
  skillUnmanaged: [scope, "skills", "unmanaged"] as const,
  skillUpdates: [scope, "skills", "updates"] as const,
  mcp: [scope, "mcp"] as const,
  prompts: (app: PromptAppId) => [scope, "prompts", app, "list"] as const,
  promptLiveFile: (app: PromptAppId) =>
    [scope, "prompts", app, "live-file"] as const,
  memoryDocument: (id: MemoryDocumentId) =>
    [scope, "memory", "document", id] as const,
  hermesMemoryLimits: [scope, "memory", "hermes-limits"] as const,
  dailyMemoryFiles: [scope, "memory", "daily", "list"] as const,
  dailyMemoryFile: (filename: string) =>
    [scope, "memory", "daily", "file", filename] as const,
  dailyMemorySearch: (query: string) =>
    [...dailyMemorySearchKey, query] as const,
  dailyMemorySearches: dailyMemorySearchKey,
  settings: [scope, "settings"] as const,
  firstUseGuide: [scope, "first-use-guide"] as const,
};

export function useFirstUseGuideState(enabled = true) {
  const { ports } = useFeatures();
  return useQuery({
    queryKey: featureKeys.firstUseGuide,
    queryFn: ports.settings.getFirstUseGuideState,
    enabled: useVisibleEnabled(enabled),
    staleTime: Infinity,
    retry: false,
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
  });
}

export function useManagedAuthOverview(enabled = true) {
  const { ports } = useFeatures();
  return useQuery({
    queryKey: featureKeys.managedAuthOverview,
    queryFn: ports.managedAuth.getOverview,
    enabled: useVisibleEnabled(enabled),
  });
}

export function useManagedAuthAccountQuota(
  accountId: string | null,
  revision: string | null,
  enabled: boolean,
) {
  const { ports } = useFeatures();
  return useQuery({
    queryKey: featureKeys.managedAuthAccountQuota(
      accountId ?? "",
      revision ?? "",
    ),
    queryFn: async ({ signal }) => {
      const reading = await ports.managedAuth.getAccountQuota(accountId!);
      signal.throwIfAborted();
      return reading;
    },
    enabled: useVisibleEnabled(
      enabled && accountId !== null && revision !== null,
    ),
    retry: false,
    gcTime: 0,
    staleTime: Infinity,
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
  });
}

export function useManagedAuthConnectionPreview(
  request: ManagedAuthConnectionActionRequest,
  enabled: boolean,
) {
  const { ports } = useFeatures();
  return useQuery({
    queryKey: featureKeys.managedAuthConnectionPreview(request),
    queryFn: () => ports.managedAuth.previewConnectionAction(request),
    enabled: useVisibleEnabled(enabled),
    retry: false,
    gcTime: 0,
    staleTime: 0,
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
  });
}

export function useAgentCatalog(enabled = true) {
  const { ports } = useFeatures();
  return useQuery({
    queryKey: featureKeys.agentCatalog,
    queryFn: ports.catalog.get,
    enabled: useVisibleEnabled(enabled),
  });
}

export function useAgentInstallReadiness(
  agentId: AgentCatalogId,
  enabled = true,
) {
  const { ports } = useFeatures();
  return useQuery({
    queryKey: featureKeys.agentInstallReadiness(agentId),
    queryFn: () => ports.agentInstallReadiness.get(agentId),
    enabled: useVisibleEnabled(enabled),
  });
}

export function useAgentAuthObservation(
  agentId: AgentCatalogId,
  enabled = true,
) {
  const { ports } = useFeatures();
  return useQuery({
    queryKey: featureKeys.agentAuthObservation(agentId),
    queryFn: () => ports.agentAuth.getObservation(agentId),
    enabled: useVisibleEnabled(enabled),
  });
}

export function useAgentInstallationInventory(
  agentId: AgentCatalogId,
  enabled = true,
) {
  const { ports } = useFeatures();
  return useQuery({
    queryKey: featureKeys.agentInstallationInventory(agentId),
    queryFn: () => ports.agentInstallReadiness.getInventory(agentId),
    enabled: useVisibleEnabled(enabled),
  });
}

export function useRecoverableChangeJobs(enabled = true) {
  const { ports } = useFeatures();
  return useQuery({
    queryKey: featureKeys.recoverableChangeJobs,
    queryFn: ports.changePlans.listRecoverableChangeJobs,
    enabled: useVisibleEnabled(enabled),
  });
}

export function useProviderSummary(app: ProviderAppId, enabled = true) {
  const { ports } = useFeatures();
  return useQuery({
    queryKey: featureKeys.providerSummary(app),
    queryFn: () => ports.providers.getSummary(app),
    enabled: useVisibleEnabled(enabled),
  });
}

export function useWorkBuddyStatus(enabled = true) {
  const { ports } = useFeatures();
  return useQuery({
    queryKey: featureKeys.workbuddyStatus,
    queryFn: ports.workbuddy.getStatus,
    enabled: useVisibleEnabled(enabled),
  });
}

export function useWorkBuddyModelIds(enabled = true) {
  const { ports } = useFeatures();
  return useQuery({
    queryKey: featureKeys.workbuddyModelIds,
    queryFn: ports.workbuddy.getModelIds,
    enabled: useVisibleEnabled(enabled),
  });
}

export function useTraeWorkModelIds(enabled = true) {
  const { ports } = useFeatures();
  return useQuery({
    queryKey: featureKeys.traeWorkModelIds,
    queryFn: ports.traeWork.getModelIds,
    enabled: useVisibleEnabled(enabled),
  });
}

export function useOpenCodeModelSnapshot(enabled = true) {
  const { ports } = useFeatures();
  return useQuery({
    queryKey: featureKeys.openCodeModelSnapshot,
    queryFn: ports.opencodeModels.getSnapshot,
    enabled: useVisibleEnabled(enabled),
  });
}

export function useOmpConfig(enabled = true) {
  const { ports } = useFeatures();
  return useQuery({
    queryKey: featureKeys.ompConfig,
    queryFn: ports.ompModels.readConfig,
    enabled: useVisibleEnabled(enabled),
  });
}

export function useOmpCliDiscovery(enabled = true) {
  const { ports } = useFeatures();
  return useQuery({
    queryKey: featureKeys.ompCliDiscovery,
    queryFn: ports.ompModels.discoverCli,
    enabled: useVisibleEnabled(enabled),
    staleTime: 30_000,
  });
}

export function useInstalledSkills(enabled = true) {
  const { ports } = useFeatures();
  return useQuery({
    queryKey: featureKeys.skills,
    queryFn: ports.skills.getInstalled,
    enabled: useVisibleEnabled(enabled),
  });
}
export function useSkillBackups(enabled = true) {
  const { ports } = useFeatures();
  return useQuery({
    queryKey: featureKeys.skillBackups,
    queryFn: ports.skills.getBackups,
    enabled: useVisibleEnabled(enabled),
  });
}
export function useSkillDiscoveryPage(
  query: string,
  repo: string | undefined,
  status: SkillDiscoveryStatus,
  page: number,
  enabled = true,
) {
  const { ports } = useFeatures();
  const limit = SKILL_DISCOVERY_PAGE_SIZE;
  const offset = Math.max(0, page - 1) * limit;
  return useQuery({
    queryKey: [
      ...featureKeys.skillDiscovery,
      query,
      repo ?? "all",
      status,
      page,
    ],
    queryFn: () =>
      ports.skills.discoverPage({
        query,
        repo,
        status,
        limit,
        offset,
      }),
    enabled: useVisibleEnabled(enabled),
    placeholderData: keepPreviousData,
  });
}
export function useUnmanagedSkills(enabled = false) {
  const { ports } = useFeatures();
  return useQuery({
    queryKey: featureKeys.skillUnmanaged,
    queryFn: ports.skills.scanUnmanaged,
    enabled: useVisibleEnabled(enabled),
  });
}
export function useSkillUpdates(enabled = false) {
  const { ports } = useFeatures();
  return useQuery({
    queryKey: featureKeys.skillUpdates,
    queryFn: ports.skills.checkUpdates,
    enabled: useVisibleEnabled(enabled),
  });
}
export function useSkillHubSearch(
  query: string,
  page: number,
  category: SkillHubCategoryFilter,
  enabled: boolean,
) {
  const { ports } = useFeatures();
  const limit = SKILL_DISCOVERY_PAGE_SIZE;
  const categoryKey = category === SKILLHUB_CATEGORY_ALL ? "" : category;
  return useQuery({
    queryKey: [
      ...featureKeys.skillDiscovery,
      "skillhub",
      query,
      category,
      page,
    ],
    queryFn: async () => {
      const load = (nextPage: number) =>
        ports.skills.searchSkillHub(
          query,
          limit,
          Math.max(0, nextPage - 1) * limit,
          categoryKey,
        );
      const result = await load(page);
      const totalPages = Math.max(1, Math.ceil(result.totalCount / limit));
      if (page <= 1 || page <= totalPages) return result;
      return load(totalPages);
    },
    enabled: useVisibleEnabled(enabled),
    placeholderData: keepPreviousData,
  });
}
export function useCuratedSkillScenes(enabled = true) {
  const { ports } = useFeatures();
  return useQuery({
    queryKey: featureKeys.skillCuratedScenes,
    queryFn: ports.skills.getCuratedScenes,
    enabled: useVisibleEnabled(enabled),
    staleTime: 60_000,
    retry: false,
  });
}
export function useSkillDiscoveryPreview(
  request: PreviewSkillRequest | null,
  enabled = true,
) {
  const { ports } = useFeatures();
  return useQuery({
    queryKey: featureKeys.skillDiscoveryPreview(request),
    queryFn: () => ports.skills.previewDiscoverableSkill(request!),
    enabled: useVisibleEnabled(enabled && request !== null),
    staleTime: 60_000,
    retry: false,
  });
}
export function useSkillsShSearch(
  query: string,
  page: number,
  enabled: boolean,
) {
  const { ports } = useFeatures();
  const limit = SKILL_DISCOVERY_PAGE_SIZE;
  return useQuery({
    queryKey: [...featureKeys.skillDiscovery, "skills-sh", query, page],
    queryFn: async () => {
      const load = (nextPage: number) =>
        ports.skills.searchSkillsSh(
          query,
          limit,
          Math.max(0, nextPage - 1) * limit,
        );
      const result = await load(page);
      const totalPages = Math.max(1, Math.ceil(result.totalCount / limit));
      if (page <= 1 || page <= totalPages) return result;
      return load(totalPages);
    },
    enabled: useVisibleEnabled(enabled),
    placeholderData: keepPreviousData,
  });
}

const ASSIGNMENT_DIRECTORY_ENTRIES = PRODUCT_DIRECTORY.flatMap((entry) =>
  entry.assignmentId === null
    ? []
    : [{ assignmentId: entry.assignmentId, agentId: entry.agentId }],
);

export function useAssignmentTargetInstallStates(
  enabled: boolean,
): Partial<Record<SkillTargetId, boolean>> {
  const { ports } = useFeatures();
  const active = useVisibleEnabled(enabled);
  const queries = useQueries({
    queries: ASSIGNMENT_DIRECTORY_ENTRIES.map((entry) => ({
      queryKey: featureKeys.agentInstallReadiness(entry.agentId),
      queryFn: () => ports.agentInstallReadiness.get(entry.agentId),
      enabled: active,
      retry: false,
      staleTime: 60_000,
    })),
  });
  const states: Partial<Record<SkillTargetId, boolean>> = {};
  for (const [index, entry] of ASSIGNMENT_DIRECTORY_ENTRIES.entries()) {
    const installState = queries[index]?.data?.installState;
    if (
      installState === "installed" ||
      installState === "installed_not_runnable"
    ) {
      states[entry.assignmentId] = true;
    } else if (installState === "not_installed") {
      states[entry.assignmentId] = false;
    }
  }
  return states;
}
export function useMcpServers(enabled = true) {
  const { ports } = useFeatures();
  return useQuery({
    queryKey: featureKeys.mcp,
    queryFn: ports.mcp.getAll,
    enabled: useVisibleEnabled(enabled),
  });
}
export function usePrompts(app: PromptAppId) {
  const { ports } = useFeatures();
  return useQuery({
    queryKey: featureKeys.prompts(app),
    queryFn: () => ports.prompts.getAll(app),
    enabled: useVisibleEnabled(),
  });
}
export function usePromptLibraries() {
  const { ports } = useFeatures();
  const enabled = useVisibleEnabled();
  return useQueries({
    queries: PROMPT_APP_IDS.map((app) => ({
      queryKey: featureKeys.prompts(app),
      queryFn: () => ports.prompts.getAll(app),
      enabled,
    })),
  });
}
export function usePromptLiveFile(app: PromptAppId) {
  const { ports } = useFeatures();
  return useQuery({
    queryKey: featureKeys.promptLiveFile(app),
    queryFn: () => ports.prompts.getCurrentFileContent(app),
    enabled: useVisibleEnabled(),
  });
}
export function useMemoryDocument(id: MemoryDocumentId) {
  const { ports } = useFeatures();
  return useQuery({
    queryKey: featureKeys.memoryDocument(id),
    queryFn: () => ports.memory.readDocument(id),
    enabled: useVisibleEnabled(),
  });
}
export function useHermesMemoryLimits() {
  const { ports } = useFeatures();
  return useQuery({
    queryKey: featureKeys.hermesMemoryLimits,
    queryFn: ports.memory.getHermesLimits,
    enabled: useVisibleEnabled(),
  });
}
export function useDailyMemoryFiles() {
  const { ports } = useFeatures();
  return useQuery({
    queryKey: featureKeys.dailyMemoryFiles,
    queryFn: ports.memory.listDailyFiles,
    enabled: useVisibleEnabled(),
  });
}
export function useDailyMemoryFile(filename: string | null) {
  const { ports } = useFeatures();
  return useQuery({
    queryKey: featureKeys.dailyMemoryFile(filename ?? ""),
    queryFn: () => ports.memory.readDailyFile(filename ?? ""),
    enabled: useVisibleEnabled(filename !== null),
  });
}
export function useDailyMemorySearch(query: string) {
  const { ports } = useFeatures();
  return useQuery({
    queryKey: featureKeys.dailyMemorySearch(query),
    queryFn: () => ports.memory.searchDailyFiles(query),
    enabled: useVisibleEnabled(query.length > 0),
  });
}
export function useFeatureSettings(enabled = false) {
  const { ports } = useFeatures();
  return useQuery({
    queryKey: featureKeys.settings,
    queryFn: ports.settings.get,
    enabled: useVisibleEnabled(enabled),
  });
}

export function useWorkBuddySubscriptionSource(enabled = true) {
  const { ports } = useFeatures();
  return useQuery({
    queryKey: featureKeys.workbuddySubscriptionSource,
    queryFn: ports.workbuddy.getSubscriptionSource,
    enabled: useVisibleEnabled(enabled),
    retry: false,
  });
}

export function markFirstUseGuideCompleted(
  queryClient: QueryClient,
  ports: Pick<FeaturePorts, "settings">,
): void {
  const cached = queryClient.getQueryData<"pending" | "dismissed">(
    featureKeys.firstUseGuide,
  );
  if (cached === "dismissed") return;
  void ports.settings
    .dismissFirstUseGuide()
    .then((state) => {
      queryClient.setQueryData(featureKeys.firstUseGuide, state);
    })
    .catch(() => {
      // Non-native test ports or transient settings errors must never undo
      // an already-completed model configuration write.
    });
}
