import { describe, expect, it } from "vitest";

import {
  AGENT_INSTALL_READINESS_CONTRACT_VERSION,
  type AgentInstallReadiness,
} from "@/shared/features/agent-install-readiness";
import {
  AGENT_CATALOG_IDS,
  AGENT_DISPLAY_ORDER,
  agentDirectoryPriority,
  type AgentCatalogId,
} from "@/shared/features/directory";
import {
  applyCommittedAgentDirectoryOrder,
  classifyAgentDirectoryGroup,
  classifyAgentDirectoryOrderBucket,
  groupAgentDirectoryEntries,
  nextCommittedAgentDirectoryOrderIds,
  orderAgentDirectoryEntries,
  type AgentDirectoryOrderBucket,
} from "@/pages/agents/agentDirectoryOrder";
import type { AgentDirectoryScanView } from "@/pages/agents/agentDirectoryScanProjection";
import {
  scanReducer,
  type AgentDirectoryScanState,
} from "@/pages/agents/useAgentDirectoryScan";

type CatalogEntry = { id: AgentCatalogId };

const CATALOG: CatalogEntry[] = AGENT_CATALOG_IDS.map((id) => ({ id }));

function readiness(
  agentId: AgentCatalogId,
  installState: AgentInstallReadiness["installState"],
): AgentInstallReadiness {
  return {
    contractVersion: AGENT_INSTALL_READINESS_CONTRACT_VERSION,
    configurationEligibility:
      installState === "installed" || installState === "installed_not_runnable"
        ? { state: "eligible", evidence: "installation_detected" }
        : {
            state:
              installState === "not_installed" ? "not_detected" : installState,
            evidence: "none",
          },
    agentId,
    reviewedAt: "2026-08-31",
    installState,
    inventoryState: installState === "installed" ? "single" : "not_observed",
    requiresTargetSelection: false,
    updateState: installState === "installed" ? "up_to_date" : "unknown",
    releaseId: null,
    localVersion: installState === "installed" ? "1.0.0" : null,
    remoteVersion: null,
    authOwnership: "agent_owned",
    authState: "unknown",
    sourceKind: "managed_desktop",
    allowedActions: [],
    reasonCodes: ["auth_state_unknown"],
  };
}

function scanView(
  overrides: Partial<AgentDirectoryScanView> = {},
): AgentDirectoryScanView {
  return {
    status: "complete",
    settledIds: [...AGENT_CATALOG_IDS],
    currentFailureIds: [],
    results: {},
    ...overrides,
  };
}

function completeScan(states: {
  [K in AgentCatalogId]?:
    | AgentInstallReadiness["installState"]
    | "error"
    | "stale_failure";
}): AgentDirectoryScanView {
  const results: Partial<Record<AgentCatalogId, AgentInstallReadiness>> = {};
  const currentFailureIds: AgentCatalogId[] = [];
  for (const agentId of AGENT_CATALOG_IDS) {
    const value = states[agentId] ?? "not_installed";
    if (value === "error") {
      currentFailureIds.push(agentId);
      continue;
    }
    if (value === "stale_failure") {
      currentFailureIds.push(agentId);
      results[agentId] = readiness(agentId, "installed");
      continue;
    }
    results[agentId] = readiness(agentId, value);
  }
  return scanView({ results, currentFailureIds });
}

function orderedIds(
  scan: AgentDirectoryScanView,
  entries: readonly CatalogEntry[] = CATALOG,
): AgentCatalogId[] {
  return orderAgentDirectoryEntries(entries, scan).map((entry) => entry.id);
}

function idleScanState(
  overrides: Partial<AgentDirectoryScanState> = {},
): AgentDirectoryScanState {
  return {
    status: "idle",
    requestId: 0,
    settledIds: [],
    currentSuccessIds: [],
    currentFailureIds: [],
    results: {},
    lastSuccessfulScanAt: null,
    committedOrderIds: null,
    ...overrides,
  };
}

function finishScan(
  states: Partial<
    Record<AgentCatalogId, AgentInstallReadiness["installState"]>
  >,
  trigger: "auto" | "manual" = "manual",
  requestId = 1,
): AgentDirectoryScanState {
  let state = scanReducer(idleScanState(), {
    type: "start",
    requestId,
    trigger,
  });
  for (const agentId of AGENT_CATALOG_IDS) {
    state = scanReducer(state, {
      type: "settled",
      requestId,
      agentId,
      data: readiness(agentId, states[agentId] ?? "not_installed"),
    });
  }
  return scanReducer(state, {
    type: "finish",
    requestId,
    finishedAt: requestId,
  });
}

describe("agentDirectoryPriority", () => {
  it("marks only QoderWork, TRAE Work, and WorkBuddy as domestic", () => {
    expect(agentDirectoryPriority("qoderwork")).toBe("domestic");
    expect(agentDirectoryPriority("trae-work")).toBe("domestic");
    expect(agentDirectoryPriority("workbuddy")).toBe("domestic");
    expect(agentDirectoryPriority("grokbuild")).toBe("standard");
    expect(agentDirectoryPriority("codex")).toBe("standard");
    expect(agentDirectoryPriority("claude-code")).toBe("standard");
    expect(agentDirectoryPriority("opencode")).toBe("standard");
    expect(agentDirectoryPriority("omp")).toBe("standard");
  });
});

describe("classifyAgentDirectoryOrderBucket", () => {
  it("classifies configurable vs official-only entries into closed buckets aligned with the 3 groups", () => {
    const cases: Array<{
      agentId: AgentCatalogId;
      scan: AgentDirectoryScanView;
      bucket: AgentDirectoryOrderBucket;
      group: "installed" | "installable" | "pending";
    }> = [
      {
        agentId: "workbuddy",
        scan: completeScan({ workbuddy: "installed" }),
        bucket: "installed_domestic",
        group: "installed",
      },
      {
        agentId: "qoderwork",
        scan: completeScan({ qoderwork: "installed" }),
        bucket: "official_only_installed",
        group: "installed",
      },
      {
        agentId: "trae-work",
        scan: completeScan({ "trae-work": "not_installed" }),
        bucket: "official_only_other",
        group: "installable",
      },
      {
        agentId: "trae-work",
        scan: completeScan({ "trae-work": "unknown" }),
        bucket: "official_only_unresolved",
        group: "pending",
      },
      {
        agentId: "codex",
        scan: completeScan({ codex: "installed" }),
        bucket: "installed_other",
        group: "installed",
      },
      {
        agentId: "omp",
        scan: completeScan({ omp: "installed_not_runnable" }),
        bucket: "installed_other",
        group: "installed",
      },
      {
        agentId: "workbuddy",
        scan: completeScan({ workbuddy: "not_installed" }),
        bucket: "not_installed",
        group: "installable",
      },
      {
        agentId: "claude-code",
        scan: completeScan({ "claude-code": "unavailable" }),
        bucket: "unresolved",
        group: "pending",
      },
      {
        agentId: "codex",
        scan: completeScan({ codex: "stale_failure" }),
        bucket: "unresolved",
        group: "pending",
      },
    ];

    for (const item of cases) {
      expect(classifyAgentDirectoryOrderBucket(item.agentId, item.scan)).toBe(
        item.bucket,
      );
      expect(classifyAgentDirectoryGroup(item.agentId, item.scan)).toBe(
        item.group,
      );
    }
  });
});

describe("orderAgentDirectoryEntries", () => {
  it("groups installed entries ahead of installable entries and places official-only after configurable within each group", () => {
    const scan = completeScan({
      qoderwork: "installed",
      "trae-work": "installed",
      workbuddy: "installed",
      grokbuild: "not_installed",
      codex: "installed",
      "claude-code": "not_installed",
      opencode: "installed",
      omp: "installed",
    });
    expect(orderedIds(scan)).toEqual([
      "workbuddy",
      "codex",
      "opencode",
      "omp",
      "qoderwork",
      "trae-work",
      "claude-code",
      "grokbuild",
    ]);
  });

  it("keeps installed official-only entries inside installed and missing official-only entries at the end of installable", () => {
    const scan = completeScan({
      qoderwork: "not_installed",
      "trae-work": "installed",
      workbuddy: "not_installed",
      grokbuild: "installed",
      codex: "installed",
      "claude-code": "not_installed",
      opencode: "not_installed",
      omp: "not_installed",
    });
    expect(orderedIds(scan)).toEqual([
      "codex",
      "grokbuild",
      "trae-work",
      "workbuddy",
      "claude-code",
      "opencode",
      "omp",
      "qoderwork",
    ]);
  });

  it("keeps canonical display order ties inside each bucket and before scan completes", () => {
    const allMissing = completeScan({});
    expect(orderedIds(allMissing)).toEqual([...AGENT_DISPLAY_ORDER]);
    expect(
      applyCommittedAgentDirectoryOrder(CATALOG, null).map((entry) => entry.id),
    ).toEqual([...AGENT_DISPLAY_ORDER]);
  });

  it("does not reorder on automatic scan completion or applyReadiness, and commits a new 3-group layout only when manual refresh finishes", () => {
    const autoDone = finishScan(
      {
        codex: "installed",
        grokbuild: "installed",
      },
      "auto",
      1,
    );
    expect(autoDone.status).toBe("complete");
    expect(autoDone.committedOrderIds).toBeNull();
    expect(
      groupAgentDirectoryEntries(CATALOG, autoDone.committedLayout).map(
        (group) => ({
          id: group.id,
          ids: group.entries.map((entry) => entry.id),
        }),
      ),
    ).toEqual([
      { id: "installed", ids: [] },
      { id: "installable", ids: [] },
      { id: "pending", ids: [...AGENT_DISPLAY_ORDER] },
    ]);

    let state = finishScan(
      {
        codex: "installed",
        grokbuild: "installed",
      },
      "manual",
      2,
    );
    const firstCommit = state.committedOrderIds;
    expect(firstCommit?.[0]).toBe("codex");
    expect(state.committedLayout?.groupById.codex).toBe("installed");
    expect(state.committedLayout?.groupById.workbuddy).toBe("installable");

    // applyReadiness updates data in place without moving the committed order or groups.
    const patched = scanReducer(state, {
      type: "applyReadiness",
      agentId: "workbuddy",
      data: readiness("workbuddy", "installed"),
    });
    expect(patched.committedOrderIds).toBe(firstCommit);
    expect(patched.committedLayout?.groupById.workbuddy).toBe("installable");

    state = scanReducer(state, {
      type: "start",
      requestId: 4,
      trigger: "manual",
    });
    expect(state.status).toBe("scanning");
    expect(state.committedOrderIds).toBe(firstCommit);

    for (const agentId of AGENT_CATALOG_IDS) {
      state = scanReducer(state, {
        type: "settled",
        requestId: 4,
        agentId,
        data: readiness(
          agentId,
          agentId === "workbuddy" ? "installed" : "not_installed",
        ),
      });
    }
    state = scanReducer(state, {
      type: "finish",
      requestId: 4,
      finishedAt: 4,
    });
    expect(state.committedOrderIds?.[0]).toBe("workbuddy");
    expect(state.committedOrderIds?.slice(-2)).toEqual([
      "qoderwork",
      "trae-work",
    ]);
    expect(state.committedLayout?.groupById.workbuddy).toBe("installed");
    expect(state.committedLayout?.groupById.codex).toBe("installable");
    expect(
      nextCommittedAgentDirectoryOrderIds(
        scanView({ status: "scanning" }),
        state.committedOrderIds,
        true,
      ),
    ).toEqual(state.committedOrderIds);
    expect(
      nextCommittedAgentDirectoryOrderIds(
        completeScan({ codex: "installed" }),
        state.committedOrderIds,
        false,
      ),
    ).toEqual(state.committedOrderIds);
  });
});
