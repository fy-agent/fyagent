import { describe, expect, it, vi } from "vitest";

import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import type {
  AgentCatalogEntry,
  AgentInstallReadiness,
  ProviderAppId,
  ProviderLiveSummary,
} from "@/shared/features/types";
import {
  classifyFirstUseState,
  isLoopbackBaseUrl,
  probeFirstUseEnvironment,
} from "@/pages/agents/first-use/probe";

function makeEntry(
  id: AgentCatalogEntry["id"],
  displayName: string,
): AgentCatalogEntry {
  return {
    id,
    variantId:
      id === "qoderwork"
        ? "qoderwork-cn"
        : id === "trae-work"
          ? "trae-work-cn"
          : id,
    displayName,
    description: `${displayName} description`,
    officialLinks: [
      {
        id: "download",
        label: `下载 ${displayName}`,
        url: `https://example.test/${id}`,
      },
    ],
    capabilities: [],
  };
}

function makeReadiness(
  agentId: AgentCatalogEntry["id"],
  installState: AgentInstallReadiness["installState"],
  overrides: Partial<AgentInstallReadiness> = {},
): AgentInstallReadiness {
  const isCli =
    agentId === "claude-code" || agentId === "grokbuild" || agentId === "omp";
  return {
    contractVersion: 5,
    agentId,
    reviewedAt: "2026-09-03",
    installState,
    inventoryState: installState === "installed" ? "single" : "not_observed",
    requiresTargetSelection: false,
    updateState: "up_to_date",
    releaseId: null,
    localVersion: installState === "installed" ? "1.0.0" : null,
    remoteVersion: null,
    authOwnership: agentId === "codex" ? "fyagent_managed" : "agent_owned",
    authState: "logged_out",
    sourceKind:
      agentId === "codex"
        ? "codex_desktop"
        : isCli
          ? "cli_tooling"
          : "managed_desktop",
    configurationEligibility:
      installState === "installed"
        ? {
            state: "eligible",
            evidence: isCli ? "cli_runnable" : "installation_detected",
          }
        : { state: "not_detected", evidence: "none" },
    allowedActions: [],
    reasonCodes: [],
    ...overrides,
  };
}

describe("first-use read-only probe & four-state classifier", () => {
  const entries = [
    makeEntry("codex", "Codex"),
    makeEntry("claude-code", "Claude Code"),
    makeEntry("workbuddy", "WorkBuddy"),
  ];

  it("identifies loopback local model URLs strictly via URL parsing", () => {
    expect(isLoopbackBaseUrl("http://127.0.0.1:11434/v1")).toBe(true);
    expect(isLoopbackBaseUrl("http://localhost:1234/v1")).toBe(true);
    expect(isLoopbackBaseUrl("http://[::1]:8080/v1")).toBe(true);
    expect(isLoopbackBaseUrl("https://api.openai.com/v1")).toBe(false);
    expect(isLoopbackBaseUrl("https://localhost.evil.example/v1")).toBe(false);
    expect(isLoopbackBaseUrl("not-a-url")).toBe(false);
    expect(isLoopbackBaseUrl(null)).toBe(false);
  });

  it("never classifies installed software without live config or login as ready", async () => {
    const ports = createBrowserFeaturePorts();
    ports.agentInstallReadiness.get = vi.fn(async (agentId) =>
      agentId === "codex"
        ? makeReadiness("codex", "installed", { authState: "logged_out" })
        : makeReadiness(agentId, "not_installed"),
    );
    ports.providers.getSummary = vi.fn(async (app: ProviderAppId) => ({
      currentId: "db-only-entry",
      providers: {
        "db-only-entry": { id: "db-only-entry", name: "仅数据库方案" },
      },
      writeTargets: [],
      live: {
        target: app,
        state: "missing" as const,
        exists: false as const,
        connection: null,
      },
    }));

    const snapshot = await probeFirstUseEnvironment(ports, entries, {
      isOnline: true,
    });

    expect(snapshot.phase).toBe("missing_account");
    expect(snapshot.readyEndpoints).toHaveLength(0);
    expect(snapshot.installedMissingAccount).toHaveLength(1);
    expect(snapshot.installedMissingAccount[0]?.entry.id).toBe("codex");
    expect(snapshot.installedMissingAccount[0]?.configStatus).toBe("empty");
  });

  it("classifies confirmed installed + live configured environment as ready without writes or network probes", async () => {
    const ports = createBrowserFeaturePorts();
    const fetchSpy = vi.spyOn(ports.providers, "fetchModels");
    const checkModelSpy = vi.spyOn(ports.providers, "checkModel");
    const reachabilitySpy = vi.spyOn(ports.providers, "checkReachability");
    const startActionSpy = vi.spyOn(ports.agentInstallReadiness, "startAction");

    const live: ProviderLiveSummary = {
      target: "codex",
      state: "configured",
      exists: true,
      connection: {
        modelId: "gpt-5.4",
        baseUrl: "https://api.openai.com/v1",
        protocol: "responses",
      },
    };
    ports.agentInstallReadiness.get = vi.fn(async (agentId) =>
      agentId === "codex"
        ? makeReadiness("codex", "installed")
        : makeReadiness(agentId, "not_installed"),
    );
    ports.providers.getSummary = vi.fn(async (app) => ({
      currentId: "",
      providers: {},
      writeTargets: [],
      live:
        app === "codex"
          ? live
          : {
              target: app,
              state: "missing" as const,
              exists: false as const,
              connection: null,
            },
    }));

    const snapshot = await probeFirstUseEnvironment(ports, entries, {
      isOnline: true,
    });

    expect(snapshot.phase).toBe("ready");
    expect(snapshot.readyEndpoints).toHaveLength(1);
    expect(snapshot.readyEndpoints[0]).toMatchObject({
      agentId: "codex",
      modelId: "gpt-5.4",
      baseUrl: "https://api.openai.com/v1",
      billingSource: "existing_live_config",
      isLocalModel: false,
    });
    expect(fetchSpy).not.toHaveBeenCalled();
    expect(checkModelSpy).not.toHaveBeenCalled();
    expect(reachabilitySpy).not.toHaveBeenCalled();
    expect(startActionSpy).not.toHaveBeenCalled();
  });

  it("classifies confirmed all not_installed as not_installed, and keeps probe failures as unconfirmed (never falsely not_installed)", async () => {
    const ports = createBrowserFeaturePorts();
    ports.agentInstallReadiness.get = vi.fn(async (agentId) =>
      makeReadiness(agentId, "not_installed"),
    );

    const uninstalled = await probeFirstUseEnvironment(ports, entries, {
      isOnline: true,
    });
    expect(uninstalled.phase).toBe("not_installed");
    expect(uninstalled.notInstalledEntries).toHaveLength(3);

    ports.agentInstallReadiness.get = vi.fn(async () => {
      throw new Error("permission denied");
    });
    const failed = await probeFirstUseEnvironment(ports, entries, {
      isOnline: true,
    });
    expect(failed.phase).toBe("unconfirmed");
    expect(failed.unconfirmedEntries).toHaveLength(3);
  });

  it("keeps offline phase explicit while surfacing confirmed local loopback models", async () => {
    const ports = createBrowserFeaturePorts();
    ports.agentInstallReadiness.get = vi.fn(async (agentId) =>
      agentId === "codex"
        ? makeReadiness("codex", "installed")
        : makeReadiness(agentId, "not_installed"),
    );
    ports.providers.getSummary = vi.fn(async (app) => ({
      currentId: "",
      providers: {},
      writeTargets: [],
      live:
        app === "codex"
          ? {
              target: "codex" as const,
              state: "configured" as const,
              exists: true as const,
              connection: {
                modelId: "qwen2.5-coder:7b",
                baseUrl: "http://127.0.0.1:11434/v1",
                protocol: "chat" as const,
              },
            }
          : {
              target: app,
              state: "missing" as const,
              exists: false as const,
              connection: null,
            },
    }));

    const snapshot = await probeFirstUseEnvironment(ports, entries, {
      isOnline: false,
    });

    expect(snapshot.phase).toBe("offline");
    expect(snapshot.isOnline).toBe(false);
    expect(snapshot.localReadyEndpoints).toHaveLength(1);
    expect(snapshot.localReadyEndpoints[0]?.isLocalModel).toBe(true);
    expect(snapshot.localReadyEndpoints[0]?.billingSource).toBe("local_model");
  });

  it("treats installed_not_runnable as missing_account rather than ready even with config", () => {
    const phase = classifyFirstUseState({
      isOnline: true,
      readyCount: 0,
      installedMissingCount: 1,
      notInstalledCount: 2,
      unconfirmedCount: 0,
    });
    expect(phase).toBe("missing_account");
  });
});
