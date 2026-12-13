import {
  CancelledError,
  QueryClient,
  hashKey,
  matchQuery,
  type CancelOptions,
  type InvalidateOptions,
  type InvalidateQueryFilters,
  type QueryFilters,
  type QueryKey,
} from "@tanstack/react-query";
import type { FeaturePorts } from "./ports";
import type { AgentCatalogId, PromptAppId } from "./types";

const scope = "fyagent";
export const queryReadKeys = {
  codexReloadStatus: [scope, "codex", "reload-status"] as const,
  agentInstallReadiness: (agentId: AgentCatalogId) =>
    [scope, "agents", agentId, "install-readiness"] as const,
  agentInstallationInventory: (agentId: AgentCatalogId) =>
    [scope, "agents", agentId, "installation-inventory"] as const,
  skillDiscovery: [scope, "skills", "discovery"] as const,
  prompts: (app: PromptAppId) => [scope, "prompts", app, "list"] as const,
  promptLiveFile: (app: PromptAppId) =>
    [scope, "prompts", app, "live-file"] as const,
};

type NativeReadCommand =
  | "get_codex_reload_status"
  | "get_agent_install_readiness"
  | "get_agent_installation_inventory"
  | "get_prompts"
  | "get_current_prompt_file_content"
  | "probe_local_provider"
  | "search_skillhub"
  | "list_sessions";

type Flight = { key: QueryKey; promise: Promise<unknown> };
const instances = new WeakMap<FeaturePorts, QueryReads>();

export class QueryReads {
  private readonly pending = new Map<string, Flight>();
  bind(ports: FeaturePorts) {
    instances.set(ports, this);
    return ports;
  }
  run<T>(
    command: NativeReadCommand,
    key: QueryKey,
    params: QueryKey,
    load: () => Promise<T>,
  ): Promise<T> {
    const id = hashKey([command, key, params]);
    // Each closed command has exactly one parser in the native adapter.
    // A pending promise is reachable only through that same invocation key.
    const previous = this.pending.get(id);
    if (previous) return previous.promise as Promise<T>;
    const promise = load().finally(() => {
      if (this.pending.get(id)?.promise !== promise)
        throw new CancelledError({ silent: true });
      this.pending.delete(id);
    });
    this.pending.set(id, { key, promise });
    return promise;
  }
  retire(key: QueryKey, exact: boolean) {
    this.pending.forEach((flight, id) => {
      if (matches(key, flight.key, exact)) this.pending.delete(id);
    });
  }
}
function matches(key: QueryKey, candidate: QueryKey, exact: boolean) {
  return (
    (!exact || key.length === candidate.length) &&
    key.every((part, index) => part === candidate[index])
  );
}

function isScheduled(key: QueryKey) {
  if (key[0] === "sessions-local-probes" || key[0] === "sessions-list")
    return true;
  if (key[0] !== "fyagent") return false;
  return (
    (key[1] === "codex" && key[2] === "reload-status") ||
    (key[1] === "agents" &&
      (key[3] === "install-readiness" ||
        key[3] === "installation-inventory")) ||
    (key[1] === "prompts" && (key[3] === "list" || key[3] === "live-file")) ||
    (key[1] === "skills" && key[2] === "discovery" && key[3] === "skillhub")
  );
}

function affectsCodex(key: QueryKey) {
  return (
    key[0] === "fyagent" &&
    key[2] === "codex" &&
    (key[1] === "provider-mode" ||
      key[1] === "provider-list" ||
      key[1] === "provider-stack" ||
      (key[1] === "providers" && key[3] === "summary"))
  );
}

type PendingRefresh = {
  key: QueryKey;
  promise: Promise<void>;
  cancel: () => void;
};
const REFRESH_WINDOW_MS = 175;

export class FeatureQueryClient extends QueryClient {
  private readonly refreshes = new Map<string, PendingRefresh>();
  private readonly flights: QueryReads | undefined;
  constructor(
    ports: FeaturePorts,
    config: ConstructorParameters<typeof QueryClient>[0],
  ) {
    super(config);
    this.flights = instances.get(ports);
  }

  private cancelQueued(key: QueryKey, exact: boolean) {
    this.refreshes.forEach((job, id) => {
      if (matches(key, job.key, exact)) {
        this.refreshes.delete(id);
        job.cancel();
      }
    });
  }

  override cancelQueries<T extends QueryKey = QueryKey>(
    filters?: QueryFilters<T>,
    options?: CancelOptions,
  ) {
    const cancel = (key: QueryKey, exact: boolean) => {
      this.flights?.retire(key, exact);
      this.cancelQueued(key, exact);
    };
    if (!filters) cancel([], false);
    else if (
      filters.queryKey &&
      !filters.predicate &&
      !filters.type &&
      filters.stale === undefined &&
      !filters.fetchStatus
    )
      cancel(filters.queryKey, !!filters.exact);
    else
      for (const query of this.getQueryCache().findAll(filters))
        cancel(query.queryKey, true);
    return super.cancelQueries(filters, options);
  }

  private refresh(
    key: QueryKey,
    filters: InvalidateQueryFilters,
    options: InvalidateOptions,
  ) {
    const type = filters.refetchType ?? filters.type ?? "active";
    if (type === "none") return Promise.resolve();
    const id = hashKey([
      key,
      type,
      options.throwOnError ?? false,
      options.cancelRefetch ?? true,
    ]);
    const previous = this.refreshes.get(id);
    if (previous) return previous.promise;
    let cancel!: () => void;
    const promise = new Promise<void>((resolve, reject) => {
      const timer = setTimeout(() => {
        this.refreshes.delete(id);
        super
          .refetchQueries({ queryKey: key, exact: true, type }, options)
          .then(resolve, reject);
      }, REFRESH_WINDOW_MS);
      cancel = () => {
        clearTimeout(timer);
        resolve();
      };
    });
    this.refreshes.set(id, { key, promise, cancel });
    return promise;
  }

  override invalidateQueries<T extends QueryKey = QueryKey>(
    filters?: InvalidateQueryFilters<T>,
    options: InvalidateOptions = {},
  ): Promise<void> {
    const key = filters?.queryKey;
    // Cancellation must be synchronous even when the reread is batched. A
    // refetchType of "none" leaves the authoritative fetch to the caller.
    if (!filters) this.flights?.retire([], false);
    if (
      key &&
      !filters.predicate &&
      !filters.type &&
      filters.stale === undefined &&
      !filters.fetchStatus
    )
      this.flights?.retire(key, !!filters.exact);
    const scheduled = this.getQueryCache()
      .findAll(filters)
      .filter((query) => isScheduled(query.queryKey));
    const work: Promise<void>[] = [];
    for (const query of scheduled) {
      this.flights?.retire(query.queryKey, true);
      void query.cancel({ revert: true });
      query.invalidate();
      if (filters?.refetchType === "none")
        this.cancelQueued(query.queryKey, true);
      else work.push(this.refresh(query.queryKey, filters ?? {}, options));
    }
    if (key && affectsCodex(key) && filters.refetchType !== "none") {
      work.push(
        this.invalidateQueries({
          queryKey: queryReadKeys.codexReloadStatus,
          exact: true,
        }),
      );
    }
    if (!key || !isScheduled(key)) {
      work.push(
        super.invalidateQueries(
          scheduled.length
            ? {
                ...filters,
                predicate: (query) =>
                  !isScheduled(query.queryKey) &&
                  (!filters || matchQuery(filters, query)),
              }
            : filters,
          options,
        ),
      );
    }
    return Promise.all(work).then(() => undefined);
  }

  override setQueryData: QueryClient["setQueryData"] = (
    key,
    updater,
    options,
  ) => {
    const previous = this.getQueryData(key);
    if (isScheduled(key))
      void this.cancelQueries({ queryKey: key, exact: true });
    const value = super.setQueryData(key, updater, options);
    if (value !== undefined && value !== previous && affectsCodex(key)) {
      void this.invalidateQueries({
        queryKey: queryReadKeys.codexReloadStatus,
        exact: true,
      });
    }
    return value;
  };

  override unmount() {
    super.unmount();
    for (const refresh of this.refreshes.values()) refresh.cancel();
    this.refreshes.clear();
  }
}
