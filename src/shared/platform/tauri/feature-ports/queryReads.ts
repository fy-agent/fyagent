import type { FeaturePorts } from "../../../features/ports";
import { QueryReads, queryReadKeys } from "../../../features/queryReads";
// Wrap only the eight read methods, outside the lazy adapters. A request can
// already be obsolete while an adapter module is still loading. Never join a
// write, account quota, remote model probe or authentication observation.
export function withSharedReads(ports: FeaturePorts): FeaturePorts {
  const reads = new QueryReads();
  const shared: FeaturePorts = {
    ...ports,
    providers: {
      ...ports.providers,
      getCodexReloadStatus: () =>
        reads.run(
          "get_codex_reload_status",
          queryReadKeys.codexReloadStatus,
          [],
          () => ports.providers.getCodexReloadStatus(),
        ),
    },
    agentInstallReadiness: {
      ...ports.agentInstallReadiness,
      get: (id) =>
        reads.run(
          "get_agent_install_readiness",
          queryReadKeys.agentInstallReadiness(id),
          [],
          () => ports.agentInstallReadiness.get(id),
        ),
      getInventory: (id, surface) =>
        reads.run(
          "get_agent_installation_inventory",
          queryReadKeys.agentInstallationInventory(id),
          [surface],
          () => ports.agentInstallReadiness.getInventory(id, surface),
        ),
    },
    prompts: {
      ...ports.prompts,
      getAll: (app) =>
        reads.run("get_prompts", queryReadKeys.prompts(app), [], () =>
          ports.prompts.getAll(app),
        ),
      getCurrentFileContent: (app) =>
        reads.run(
          "get_current_prompt_file_content",
          queryReadKeys.promptLiveFile(app),
          [],
          () => ports.prompts.getCurrentFileContent(app),
        ),
    },
    sessions: {
      ...ports.sessions,
      listSessions: () =>
        reads.run("list_sessions", ["sessions-list"], [], () =>
          ports.sessions.listSessions(),
        ),
      probeLocalProvider: (id) =>
        reads.run("probe_local_provider", ["sessions-local-probes"], [id], () =>
          ports.sessions.probeLocalProvider(id),
        ),
    },
    skills: {
      ...ports.skills,
      searchSkillHub: (query, limit, offset, category = "") =>
        reads.run(
          "search_skillhub",
          [
            ...queryReadKeys.skillDiscovery,
            "skillhub",
            query,
            category || "all",
            offset / limit + 1,
          ],
          [limit, offset, category],
          () => ports.skills.searchSkillHub(query, limit, offset, category),
        ),
    },
  };
  return reads.bind(shared);
}
