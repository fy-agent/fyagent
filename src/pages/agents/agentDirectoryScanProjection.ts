import type {
  AgentInstallReadiness,
  AgentInstallState,
} from "../../shared/features/agent-install-readiness";
import {
  AGENT_CATALOG_IDS,
  type AgentCatalogId,
} from "../../shared/features/types";

export const DEFAULT_AGENT_DIRECTORY_SCAN_IDS: readonly AgentCatalogId[] =
  AGENT_CATALOG_IDS.filter((agentId) => agentId !== "trae-work");

export type AgentDirectoryScanView = {
  status: "idle" | "scanning" | "complete";
  settledIds: readonly AgentCatalogId[];
  currentFailureIds: readonly AgentCatalogId[];
  results: Partial<Record<AgentCatalogId, AgentInstallReadiness>>;
};

export type AgentDirectoryRowKind =
  | "pending"
  | "installed"
  | "not_installed"
  | "unknown"
  | "unavailable"
  | "unsupported"
  | "error";

export type AgentDirectoryRowObservation = {
  agentId: AgentCatalogId;
  kind: AgentDirectoryRowKind;
  readiness: AgentInstallReadiness | undefined;
  scanning: boolean;
  refreshing: boolean;
  configurable: boolean;
  readFailed: boolean;
};

export function isAgentExistenceProven(
  installState: AgentInstallState | undefined,
): installState is "installed" | "installed_not_runnable" {
  return (
    installState === "installed" || installState === "installed_not_runnable"
  );
}

function kindFromInstallState(
  installState: AgentInstallState,
): Exclude<AgentDirectoryRowKind, "pending" | "error" | "unsupported"> {
  if (isAgentExistenceProven(installState)) return "installed";
  return installState;
}

export function observeAgentDirectoryRow(
  agentId: AgentCatalogId,
  scan: AgentDirectoryScanView,
): AgentDirectoryRowObservation {
  const settled = scan.settledIds.includes(agentId);
  const readFailed = scan.currentFailureIds.includes(agentId);
  const readiness = scan.results[agentId];
  const skippedByDefault = !DEFAULT_AGENT_DIRECTORY_SCAN_IDS.includes(agentId);
  if (skippedByDefault && !readiness && !readFailed) {
    return {
      agentId,
      kind: "unsupported",
      readiness: undefined,
      scanning: false,
      refreshing: false,
      configurable: false,
      readFailed: false,
    };
  }
  const scanning = scan.status === "scanning" && !settled;
  const configurable = readiness?.configurationEligibility.state === "eligible";
  const refreshing = scanning && readiness !== undefined;
  const kind = readiness
    ? kindFromInstallState(readiness.installState)
    : settled || readFailed || scan.status === "complete"
      ? "error"
      : "pending";

  return {
    agentId,
    kind,
    readiness,
    scanning,
    refreshing,
    configurable,
    readFailed,
  };
}
