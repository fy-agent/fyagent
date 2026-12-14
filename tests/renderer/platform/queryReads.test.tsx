import { act, renderHook, waitFor } from "@testing-library/react";
import { useQueryClient, type QueryKey } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { invalidateAfterSnapshotUndo } from "@/shared/features/change-snapshots-ui/invalidateAfterUndo";
import { FeatureQueryClient } from "@/shared/features/queryReads";
import { FeatureProvider } from "@/shared/features/provider";
import { featureKeys } from "@/shared/features/queries";
import { createTauriFeaturePorts } from "@/shared/platform/tauri/features";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((ok, fail) => {
    resolve = ok;
    reject = fail;
  });
  return { promise, resolve, reject };
}
const probe = (providerId: string) => ({
  providerId,
  installed: true,
  extractionSupported: true,
  writeSupported: false,
});
describe("scoped native query reads", () => {
  beforeEach(() => {
    invoke.mockReset();
  });
  it("shares only the eight admitted reads while IPC is outstanding", async () => {
    const p = createTauriFeaturePorts();
    const held = deferred<void>();
    invoke.mockImplementation(async (command: string) => {
      await held.promise;
      switch (command) {
        case "get_codex_reload_status":
          return { daemon: false, others: false };
        case "get_prompts":
          return {};
        case "get_current_prompt_file_content":
          return "body";
        case "list_sessions":
          return [];
        case "probe_local_provider":
          return probe("codex");
        case "search_skillhub":
          return { items: [], totalCount: 0 };
        default:
          throw new Error("readiness unavailable");
      }
    });
    const reads = [
      () => p.agentInstallReadiness.get("codex"),
      () => p.agentInstallReadiness.getInventory("codex", "desktop"),
      () => p.providers.getCodexReloadStatus(),
      () => p.prompts.getAll("claude"),
      () => p.prompts.getCurrentFileContent("claude"),
      () => p.sessions.listSessions(),
      () => p.sessions.probeLocalProvider("codex"),
      () => p.skills.searchSkillHub("graph", 10, 0),
    ];
    const requests = reads.flatMap((read) => [read(), read()]);
    const results = Promise.allSettled(requests);
    for (let i = 0; i < requests.length; i += 2)
      expect(requests[i]).toBe(requests[i + 1]);
    await waitFor(() =>
      expect(new Set(invoke.mock.calls.map((call) => call[0])).size).toBe(8),
    );
    held.resolve();
    const statuses = (await results).map((result) => result.status);
    expect(statuses).toEqual([
      ...Array<string>(4).fill("rejected"),
      ...Array<string>(12).fill("fulfilled"),
    ]);
    expect(invoke.mock.calls.map((call) => call[0]).sort()).toEqual([
      "get_agent_install_readiness",
      "get_agent_installation_inventory",
      "get_codex_reload_status",
      "get_current_prompt_file_content",
      "get_prompts",
      "list_sessions",
      "probe_local_provider",
      "search_skillhub",
    ]);
    await p.sessions.listSessions();
    expect(invoke).toHaveBeenCalledTimes(9);
  });
  it("isolates account/port owners, applications, provider IDs, inventory surfaces and all search arguments", async () => {
    const p = createTauriFeaturePorts();
    const other = createTauriFeaturePorts();
    const held = deferred<void>();
    invoke.mockImplementation(() => held.promise);
    const results = Promise.allSettled([
      p.skills.searchSkillHub("q", 10, 0),
      p.skills.searchSkillHub("q", 10, 0, ""),
      p.skills.searchSkillHub("q", 10, 0, "tools"),
      p.skills.searchSkillHub("q", 10, 1),
      p.skills.searchSkillHub("q", 20, 0),
      p.skills.searchSkillHub("q2", 10, 0),
      p.agentInstallReadiness.getInventory("codex", "desktop"),
      p.agentInstallReadiness.getInventory("codex", "cli"),
      p.prompts.getAll("claude"),
      p.prompts.getAll("codex"),
      p.sessions.probeLocalProvider("a"),
      p.sessions.probeLocalProvider("b"),
      p.sessions.listSessions(),
      other.sessions.listSessions(),
      p.providers.getCodexReloadStatus(),
      other.providers.getCodexReloadStatus(),
    ]);
    await waitFor(() =>
      expect(invoke.mock.calls.length).toBeGreaterThanOrEqual(15),
    );
    held.resolve();
    await results;
    expect(invoke).toHaveBeenCalledTimes(15);
  });
  it("releases rejected native responses and invalid payloads before explicit retry", async () => {
    const p = createTauriFeaturePorts();
    invoke
      .mockRejectedValueOnce(new Error("offline"))
      .mockResolvedValueOnce({ invalid: true })
      .mockResolvedValueOnce([]);
    for (const phase of [1, 2]) {
      const failed = await Promise.allSettled([
        p.sessions.listSessions(),
        p.sessions.listSessions(),
      ]);
      expect(failed.map((r) => r.status)).toEqual(["rejected", "rejected"]);
      expect(invoke).toHaveBeenCalledTimes(phase);
    }
    await expect(p.sessions.listSessions()).resolves.toEqual([]);
    expect(invoke).toHaveBeenCalledTimes(3);
  });
  it("retires an obsolete request immediately and its late reply cannot evict the fresh one", async () => {
    const p = createTauriFeaturePorts();
    const old = deferred<string>();
    const fresh = deferred<string>();
    invoke.mockImplementation((command: string) =>
      command === "get_current_prompt_file_content" ? old.promise : undefined,
    );
    const { result } = renderHook(() => useQueryClient(), {
      wrapper: ({ children }) => (
        <FeatureProvider ports={p}>{children}</FeatureProvider>
      ),
    });
    const client = result.current;
    const stale = Promise.allSettled([
      p.prompts.getCurrentFileContent("claude"),
    ]);
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("get_current_prompt_file_content", {
        app: "claude",
      }),
    );
    await act(async () =>
      client.invalidateQueries({
        queryKey: featureKeys.promptLiveFile("claude"),
        exact: true,
        refetchType: "none",
      }),
    );
    invoke.mockImplementation(() => fresh.promise);
    const current = p.prompts.getCurrentFileContent("claude");
    old.resolve("old");
    expect((await stale)[0].status).toBe("rejected");
    const joined = p.prompts.getCurrentFileContent("claude");
    fresh.resolve("fresh");
    await expect(Promise.all([current, joined])).resolves.toEqual([
      "fresh",
      "fresh",
    ]);
    expect(
      invoke.mock.calls.filter(
        (call) => call[0] === "get_current_prompt_file_content",
      ),
    ).toHaveLength(2);
  });

  it("coalesces exact invalidations for each family and cancels deferred work on disposal", async () => {
    const client = new FeatureQueryClient(createTauriFeaturePorts(), {
      defaultOptions: { queries: { retry: false } },
    });
    const keys: QueryKey[] = [
      featureKeys.codexReloadStatus,
      featureKeys.agentInstallReadiness("codex"),
      featureKeys.agentInstallationInventory("codex"),
      featureKeys.prompts("claude"),
      featureKeys.promptLiveFile("claude"),
      ["sessions-local-probes"],
      ["sessions-list"],
      [...featureKeys.skillDiscovery, "skillhub", "search", "all", 1],
    ];
    const probes = keys.map(() => vi.fn(async () => "fresh"));
    const other = vi.fn(async () => "other");
    client.mount();
    await Promise.all(
      keys.map((key, i) =>
        client.fetchQuery({ queryKey: key, queryFn: probes[i] }),
      ),
    );
    await client.fetchQuery({
      queryKey: featureKeys.prompts("codex"),
      queryFn: other,
    });
    vi.useFakeTimers();
    try {
      const refresh = () =>
        Promise.all(
          keys.map((key) =>
            client.invalidateQueries({
              queryKey: key,
              exact: true,
              refetchType: "all",
            }),
          ),
        );
      const batch = Promise.all([refresh(), refresh(), refresh()]);
      await vi.advanceTimersByTimeAsync(149);
      for (const read of probes) expect(read).toHaveBeenCalledOnce();
      await vi.advanceTimersByTimeAsync(51);
      await batch;
      for (const read of probes) expect(read).toHaveBeenCalledTimes(2);
      expect(other).toHaveBeenCalledOnce();
      const disposed = refresh();
      client.unmount();
      await disposed;
      await vi.advanceTimersByTimeAsync(300);
      for (const read of probes) expect(read).toHaveBeenCalledTimes(2);
    } finally {
      client.clear();
      vi.useRealTimers();
    }
  });

  it("a newer inventory observation wins over an outstanding renderer query", async () => {
    const client = new FeatureQueryClient(createTauriFeaturePorts(), {
      defaultOptions: { queries: { retry: false } },
    });
    const key = featureKeys.agentInstallationInventory("codex");
    const held = deferred<string>();
    const observed = Promise.allSettled([
      client.fetchQuery({ queryKey: key, queryFn: () => held.promise }),
    ]);
    client.setQueryData(key, "new");
    held.resolve("old");
    await observed;
    expect(client.getQueryData(key)).toBe("new");
    client.clear();
  });

  it("does not coalesce explicit actions or issue remote probes", async () => {
    const p = createTauriFeaturePorts();
    invoke.mockResolvedValue("notRunning");
    await Promise.all([
      p.providers.restartCodexDaemon(),
      p.providers.restartCodexDaemon(),
    ]);
    expect(invoke.mock.calls).toEqual([
      ["restart_codex_app_server_daemon"],
      ["restart_codex_app_server_daemon"],
    ]);
  });

  it.each(["prompt.upsert", "prompt.delete", "prompt.enable"])(
    "refreshes only the affected prompt app after %s undo",
    async (actionType) => {
      const client = new FeatureQueryClient(createTauriFeaturePorts(), {});
      const invalidate = vi.spyOn(client, "invalidateQueries");
      await invalidateAfterSnapshotUndo(client, {
        actionType,
        apps: ["claude"],
      });
      expect(
        invalidate.mock.calls.map(([filters]) => filters?.queryKey),
      ).toEqual([
        ["fyagent", "change-snapshots"],
        featureKeys.prompts("claude"),
        featureKeys.promptLiveFile("claude"),
      ]);
      client.clear();
    },
  );
});
