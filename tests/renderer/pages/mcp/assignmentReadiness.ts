import { vi } from "vitest";
import type { AgentCatalogId } from "@/shared/features/types";
import type { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import {
  AGENT_INSTALL_READINESS_CONTRACT_VERSION,
  type AgentInstallReadiness,
  type AgentInstallState,
} from "@/shared/features/agent-install-readiness";

export function readinessFixture(
  agentId: AgentCatalogId,
  installState: AgentInstallState,
): AgentInstallReadiness {
  return {
    contractVersion: AGENT_INSTALL_READINESS_CONTRACT_VERSION,
    agentId,
    reviewedAt: "2026-08-29",
    installState,
    configurationEligibility:
      installState === "installed"
        ? { state: "eligible", evidence: "installation_detected" }
        : { state: "not_detected", evidence: "none" },
    inventoryState: installState === "installed" ? "single" : "not_observed",
    requiresTargetSelection: false,
    updateState: "unknown",
    releaseId: null,
    localVersion: installState === "installed" ? "1.0.0" : null,
    remoteVersion: null,
    authOwnership: "agent_owned",
    authState: "unknown",
    sourceKind: "managed_desktop",
    allowedActions: [],
    reasonCodes: [],
  };
}

export function mockReadiness(
  ports: ReturnType<typeof createBrowserFeaturePorts>,
  map: Partial<Record<AgentCatalogId, AgentInstallState>>,
) {
  ports.agentInstallReadiness.get = vi.fn(async (agentId: AgentCatalogId) =>
    readinessFixture(agentId, map[agentId] ?? "not_installed"),
  );
}
