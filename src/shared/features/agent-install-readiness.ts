import { AGENT_CATALOG_IDS, type AgentCatalogId } from "./directory";
import { isDownloadSourceUrl } from "../../domain/installation-source";

export const AGENT_INSTALL_READINESS_CONTRACT_VERSION = 5 as const;
export const AGENT_INSTALLATION_INVENTORY_CONTRACT_VERSION = 1 as const;
export const AGENT_ACTION_CONTRACT_VERSION = 4 as const;

export const AGENT_INSTALL_STATES = [
  "not_installed",
  "installed",
  "installed_not_runnable",
  "unknown",
  "unavailable",
] as const;
export type AgentInstallState = (typeof AGENT_INSTALL_STATES)[number];

export const INSTALLATION_INVENTORY_STATES = [
  "not_observed",
  "single",
  "multiple",
  "unsupported",
  "unknown",
] as const;
export type InstallationInventoryState =
  (typeof INSTALLATION_INVENTORY_STATES)[number];

export const INSTALLATION_SCOPES = [
  "current_user",
  "all_users",
  "custom",
  "unknown",
] as const;
export type InstallationScope = (typeof INSTALLATION_SCOPES)[number];

export const INSTALLATION_OWNERS = [
  "vendor_installer",
  "package_manager",
  "fyagent",
  "unknown",
] as const;
export type InstallationOwner = (typeof INSTALLATION_OWNERS)[number];

export const INSTALLATION_PACKAGE_KINDS = [
  "app_bundle",
  "exe",
  "msi",
  "msix",
  "unknown",
] as const;
export type InstallationPackageKind =
  (typeof INSTALLATION_PACKAGE_KINDS)[number];

export const INSTALLATION_EVIDENCE_CODES = [
  "bundle_identity",
  "file_identity",
  "known_path",
  "path_lookup",
  "app_paths_registration",
  "uninstall_registration",
  "msix_package",
  "codex_desktop_adapter",
] as const;
export type InstallationEvidenceCode =
  (typeof INSTALLATION_EVIDENCE_CODES)[number];

export const AGENT_UPDATE_STATES = [
  "unavailable",
  "unknown",
  "up_to_date",
  "update_available",
  "latest_unknown",
] as const;
export type AgentUpdateState = (typeof AGENT_UPDATE_STATES)[number];

export const AGENT_AUTH_OWNERSHIPS = [
  "fyagent_managed",
  "agent_owned",
  "provider_owned",
  "unavailable",
] as const;
export type AgentAuthOwnership = (typeof AGENT_AUTH_OWNERSHIPS)[number];

export const AGENT_AUTH_STATES = [
  "unknown",
  "logged_in",
  "logged_out",
  "provider_connection_required",
  "unavailable",
] as const;
export type AgentAuthState = (typeof AGENT_AUTH_STATES)[number];

export const AGENT_SOURCE_KINDS = [
  "cli_tooling",
  "managed_desktop",
  "codex_desktop",
] as const;
export type AgentSourceKind = (typeof AGENT_SOURCE_KINDS)[number];

export const AGENT_ACTION_IDS = [
  "install",
  "update",
  "launch",
  "auth_login",
  "auth_logout",
  "auth_connect_provider",
] as const;
export type AgentActionId = (typeof AGENT_ACTION_IDS)[number];

export const AGENT_SURFACES = ["cli", "desktop"] as const;
export type AgentSurface = (typeof AGENT_SURFACES)[number];

function isCliToolingAgent(agentId: AgentCatalogId): boolean {
  return (
    agentId === "grokbuild" || agentId === "claude-code" || agentId === "omp"
  );
}

export function surfacesForAgent(agentId: AgentCatalogId): AgentSurface[] {
  if (isCliToolingAgent(agentId)) {
    return ["cli"];
  }
  return ["desktop"];
}

export function defaultSurfaceForAgent(agentId: AgentCatalogId): AgentSurface {
  return surfacesForAgent(agentId)[0] ?? "desktop";
}

export function isLegalAgentSurface(
  agentId: AgentCatalogId,
  surface: AgentSurface,
): boolean {
  return surfacesForAgent(agentId).includes(surface);
}

export const AGENT_REASON_CODES = [
  "official_page_only",
  "source_not_verified",
  "tool_host_missing",
  "tool_owner_unsupported",
  "platform_unsupported",
  "interactive_user_unavailable",
  "installed_not_runnable",
  "auth_state_unknown",
  "provider_connection_required",
  "credential_store_unsupported",
  "binding_account_missing",
  "binding_identity_mismatch",
  "operation_conflict",
  "cancelled",
  "managed_by_codex_desktop",
  "native_projection_unavailable",
  "refresh_required",
  "target_selection_required",
  "target_changed",
  "target_not_executable",
  "target_scope_unsupported",
  "inventory_expired",
  "candidate_conflict",
  "authorization_required",
  "permission_denied",
  "insufficient_disk_space",
  "disk_space_unavailable",
  "application_running",
  "installer_artifact_unavailable",
  "download_failed",
  "download_timeout",
  "checksum_mismatch",
  "package_parse_failed",
  "package_identity_mismatch",
  "path_not_writable",
  "installation_verification_failed",
  "installer_user_cancelled",
  "installer_process_unobservable",
  "installer_timed_out",
  "installer_exited_nonzero",
  "rollback_restored",
  "recovery_required",
  "executor_not_implemented",
  "surface_not_supported",
  "action_not_supported",
  "application_launch_failed",
  "helper_not_packaged",
  "helper_signature_invalid",
  "helper_install_authorization_cancelled",
  "helper_install_failed",
  "helper_update_required",
  "helper_downgrade_rejected",
  "helper_protocol_incompatible",
  "helper_peer_rejected",
  "operation_authorization_cancelled",
  "operation_authorization_invalid",
  "source_capability_invalid",
  "source_changed",
  "target_slot_invalid",
  "helper_removal_failed",
  "helper_observation_unconfirmed",
] as const;
export type AgentReasonCode = (typeof AGENT_REASON_CODES)[number];

export const AGENT_ACTION_JOB_STAGES = [
  "checking",
  "downloading",
  "staging",
  "launching_installer",
  "awaiting_user",
  "installing",
  "verifying_installation",
  "succeeded",
  "failed",
  "cancelled",
  "incomplete",
] as const;
export type AgentActionJobStage = (typeof AGENT_ACTION_JOB_STAGES)[number];

export const AGENT_ACTION_TRANSFER_PHASES = ["download"] as const;
export type AgentActionTransferPhase =
  (typeof AGENT_ACTION_TRANSFER_PHASES)[number];

export interface AgentActionTransferSnapshot {
  phase: AgentActionTransferPhase;
  completedBytes: number;
  totalBytes: number | null;
  attempt: number;
  maxAttempts: number;
  sequence: number;
  observedAt: string;
}

export interface AgentSurfaceReadiness {
  surface: AgentSurface;
  installState: AgentInstallState;
  inventoryState: InstallationInventoryState;
  requiresTargetSelection: boolean;
  updateState: AgentUpdateState;
  releaseId: string | null;
  localVersion: string | null;
  remoteVersion: string | null;
  sourceKind: AgentSourceKind;
  allowedActions: AgentActionId[];
  reasonCodes: AgentReasonCode[];
}

export type AgentConfigurationEligibility =
  | {
      state: "eligible";
      evidence: "cli_runnable" | "cli_detected" | "installation_detected";
    }
  | { state: "not_detected" | "unknown" | "unavailable"; evidence: "none" };

export interface AgentInstallReadiness {
  configurationEligibility: AgentConfigurationEligibility;
  contractVersion: typeof AGENT_INSTALL_READINESS_CONTRACT_VERSION;
  agentId: AgentCatalogId;
  reviewedAt: string;
  installState: AgentInstallState;
  inventoryState: InstallationInventoryState;
  requiresTargetSelection: boolean;
  updateState: AgentUpdateState;
  releaseId: string | null;
  localVersion: string | null;
  remoteVersion: string | null;
  authOwnership: AgentAuthOwnership;
  authState: AgentAuthState;
  sourceKind: AgentSourceKind;
  allowedActions: AgentActionId[];
  reasonCodes: AgentReasonCode[];
  surfaces?: AgentSurfaceReadiness[];
}

export interface InstallationCandidate {
  candidateId: string;
  candidateRevision: string;
  agentId: AgentCatalogId;
  scope: InstallationScope;
  owner: InstallationOwner;
  packageKind: InstallationPackageKind;
  localVersion: string | null;
  launchEligible: boolean;
  installEligible: boolean;
  updateEligible: boolean;
  reasonCodes: AgentReasonCode[];
  evidenceCodes: InstallationEvidenceCode[];
  locationLabel: string;
}

export interface FreshInstallDestination {
  destinationId: string;
  destinationRevision: string;
  scope: InstallationScope;
  owner: InstallationOwner;
  packageKind: InstallationPackageKind;
  requiresElevation: boolean;
  writable: boolean;
  eligible: boolean;
  reasonCodes: AgentReasonCode[];
  locationLabel: string;
}

export interface AgentInstallationInventory {
  contractVersion: typeof AGENT_INSTALLATION_INVENTORY_CONTRACT_VERSION;
  inventoryId: string;
  agentId: AgentCatalogId;
  state: InstallationInventoryState;
  candidates: InstallationCandidate[];
  freshDestinations: FreshInstallDestination[];
  reasonCodes: AgentReasonCode[];
  surface?: AgentSurface;
}

export type AgentInstallationTarget =
  | {
      kind: "candidate";
      inventoryId: string;
      targetId: string;
      expectedTargetRevision: string;
      label: string;
      scope: InstallationScope;
      eligibleActions: AgentActionId[];
      reasonCodes: AgentReasonCode[];
    }
  | {
      kind: "fresh_destination";
      inventoryId: string;
      targetId: string;
      expectedTargetRevision: string;
      label: string;
      scope: InstallationScope;
      eligibleActions: AgentActionId[];
      reasonCodes: AgentReasonCode[];
    };

export interface StartAgentActionRequest {
  agentId: AgentCatalogId;
  action: AgentActionId;
  expectedReleaseId?: string;
  inventoryId?: string;
  targetId?: string;
  expectedTargetRevision?: string;
  surface?: AgentSurface;
}

export interface AgentActionResult {
  contractVersion: typeof AGENT_ACTION_CONTRACT_VERSION;
  agentId: AgentCatalogId;
  action: AgentActionId;
  jobId: string | null;
  stage: AgentActionJobStage;
  reasonCode: AgentReasonCode | null;
  surface?: AgentSurface;
}

export interface AgentActionJobSnapshot {
  contractVersion: typeof AGENT_ACTION_CONTRACT_VERSION;
  jobId: string;
  agentId: AgentCatalogId;
  action: AgentActionId;
  stage: AgentActionJobStage;
  cancellable: boolean;
  reasonCode: AgentReasonCode | null;
  transfer: AgentActionTransferSnapshot | null;
  surface?: AgentSurface;
}

export interface AgentInstallReadinessPort {
  get(agentId: AgentCatalogId): Promise<AgentInstallReadiness>;
  getInventory(
    agentId: AgentCatalogId,
    surface?: AgentSurface,
  ): Promise<AgentInstallationInventory>;
  startAction(request: StartAgentActionRequest): Promise<AgentActionResult>;
  cancelAction(jobId: string): Promise<AgentActionJobSnapshot>;
  getActionJob(jobId: string): Promise<AgentActionJobSnapshot>;
  preflight(request: StartAgentActionRequest): Promise<AgentInstallPreflight>;
}

export interface AgentInstallPreflight {
  contractVersion: 1;
  request: StartAgentActionRequest;
  platform: "macos" | "windows";
  architecture: "aarch64" | "x86_64";
  versionOrChannel: string;
  downloadUrl: string | null;
  targetLabel: string;
  availableBytes: number;
  requiredBytes: number | null;
  artifactSizeBytes: number | null;
  spaceBudgetBasis:
    | "source_size"
    | "download_limit"
    | "cli_unknown"
    | "package_reserve";
  runtime: "native_installer" | "node_npm" | "existing_cli";
  execution: "current_user" | "system_authorization" | "vendor_wizard";
}

export function parseAgentInstallPreflight(
  value: unknown,
  request: StartAgentActionRequest,
): AgentInstallPreflight {
  if (
    !isRecord(value) ||
    !hasExactKeys(value, [
      "contractVersion",
      "request",
      "platform",
      "architecture",
      "versionOrChannel",
      "downloadUrl",
      "targetLabel",
      "availableBytes",
      "requiredBytes",
      "artifactSizeBytes",
      "spaceBudgetBasis",
      "runtime",
      "execution",
    ]) ||
    value.contractVersion !== 1 ||
    !isRecord(value.request) ||
    !hasExactKeys(
      value.request,
      Object.keys(request).filter(
        (key) => request[key as keyof StartAgentActionRequest] !== undefined,
      ),
    ) ||
    Object.entries(request).some(
      ([key, expected]) =>
        value.request &&
        (value.request as Record<string, unknown>)[key] !== expected,
    ) ||
    (value.platform !== "macos" && value.platform !== "windows") ||
    (value.architecture !== "aarch64" && value.architecture !== "x86_64") ||
    typeof value.versionOrChannel !== "string" ||
    !value.versionOrChannel.trim() ||
    value.versionOrChannel.length > 160 ||
    (value.downloadUrl !== null && !isDownloadSourceUrl(value.downloadUrl)) ||
    typeof value.targetLabel !== "string" ||
    !value.targetLabel.trim() ||
    value.targetLabel.length > 512 ||
    Array.from(`${value.versionOrChannel}${value.targetLabel}`).some(
      (char) => char.charCodeAt(0) < 32 || char.charCodeAt(0) === 127,
    ) ||
    typeof value.availableBytes !== "number" ||
    !Number.isSafeInteger(value.availableBytes) ||
    value.availableBytes <= 0 ||
    !isValidSpaceBudget(value) ||
    !["native_installer", "node_npm", "existing_cli"].includes(
      String(value.runtime),
    ) ||
    !["current_user", "system_authorization", "vendor_wizard"].includes(
      String(value.execution),
    )
  )
    throw new Error("Invalid Agent installation preflight");
  return value as unknown as AgentInstallPreflight;
}

function isValidSpaceBudget(value: Record<string, unknown>): boolean {
  // Closed v1 wire contract, mirrored from the native streaming downloader cap.
  const downloadLimitBytes = 2 * 1024 ** 3;
  const { requiredBytes, availableBytes, artifactSizeBytes, spaceBudgetBasis } =
    value;
  if (spaceBudgetBasis === "cli_unknown") {
    return (
      requiredBytes === null &&
      artifactSizeBytes === null &&
      (value.runtime === "node_npm" || value.runtime === "existing_cli")
    );
  }
  if (
    typeof requiredBytes !== "number" ||
    !Number.isSafeInteger(requiredBytes) ||
    requiredBytes < 3 ||
    requiredBytes % 3 !== 0 ||
    typeof availableBytes !== "number" ||
    availableBytes < requiredBytes
  )
    return false;
  if (spaceBudgetBasis === "source_size") {
    return (
      value.runtime === "native_installer" &&
      typeof artifactSizeBytes === "number" &&
      Number.isSafeInteger(artifactSizeBytes) &&
      artifactSizeBytes > 0 &&
      artifactSizeBytes <= downloadLimitBytes &&
      Number.isSafeInteger(artifactSizeBytes * 3) &&
      requiredBytes === artifactSizeBytes * 3
    );
  }
  if (spaceBudgetBasis === "package_reserve") {
    return (
      (value.runtime === "node_npm" || value.runtime === "existing_cli") &&
      typeof artifactSizeBytes === "number" &&
      Number.isSafeInteger(artifactSizeBytes) &&
      artifactSizeBytes > 0 &&
      artifactSizeBytes <= downloadLimitBytes &&
      Number.isSafeInteger(artifactSizeBytes * 3) &&
      requiredBytes === artifactSizeBytes * 3
    );
  }
  return (
    artifactSizeBytes === null &&
    requiredBytes === downloadLimitBytes * 3 &&
    spaceBudgetBasis === "download_limit" &&
    value.runtime === "native_installer"
  );
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function hasExactKeys(
  value: Record<string, unknown>,
  keys: readonly string[],
): boolean {
  const actual = Object.keys(value).sort();
  const expected = [...keys].sort();
  return (
    actual.length === expected.length &&
    actual.every((key, index) => key === expected[index])
  );
}

function hasRequiredKeysWithOptional(
  value: Record<string, unknown>,
  required: readonly string[],
  optional: readonly string[],
): boolean {
  const allowed = new Set([...required, ...optional]);
  const actual = Object.keys(value);
  return (
    required.every((key) => Object.prototype.hasOwnProperty.call(value, key)) &&
    actual.every((key) => allowed.has(key))
  );
}

function isOneOf<T extends string>(
  value: unknown,
  candidates: readonly T[],
): value is T {
  return typeof value === "string" && candidates.includes(value as T);
}

function parseStringList<T extends string>(
  value: unknown,
  candidates: readonly T[],
): T[] {
  if (!Array.isArray(value)) {
    throw new Error("Agent install readiness is unavailable");
  }
  return value.map((item) => {
    if (!isOneOf(item, candidates)) {
      throw new Error("Agent install readiness is unavailable");
    }
    return item;
  });
}

const READINESS_KEYS = [
  "configurationEligibility",
  "contractVersion",
  "agentId",
  "reviewedAt",
  "installState",
  "inventoryState",
  "requiresTargetSelection",
  "updateState",
  "releaseId",
  "localVersion",
  "remoteVersion",
  "authOwnership",
  "authState",
  "sourceKind",
  "allowedActions",
  "reasonCodes",
] as const;

const SURFACE_READINESS_KEYS = [
  "surface",
  "installState",
  "inventoryState",
  "requiresTargetSelection",
  "updateState",
  "releaseId",
  "localVersion",
  "remoteVersion",
  "sourceKind",
  "allowedActions",
  "reasonCodes",
] as const;

const FORBIDDEN_WIRE = [
  "http://",
  "https://",
  "token",
  "secret",
  "apiKey",
  "api_key",
  "sha256",
  "script",
  "packageFormat",
  "managed_package",
] as const;

export function parseAgentInstallReadiness(
  value: unknown,
  expectedAgentId: AgentCatalogId,
): AgentInstallReadiness {
  const encoded = JSON.stringify(value).toLowerCase();
  for (const needle of FORBIDDEN_WIRE) {
    if (encoded.includes(needle.toLowerCase())) {
      throw new Error("Agent install readiness is unavailable");
    }
  }
  if (
    !isRecord(value) ||
    !hasRequiredKeysWithOptional(value, READINESS_KEYS, ["surfaces"]) ||
    value.contractVersion !== AGENT_INSTALL_READINESS_CONTRACT_VERSION ||
    value.agentId !== expectedAgentId ||
    typeof value.reviewedAt !== "string" ||
    !/^\d{4}-\d{2}-\d{2}$/u.test(value.reviewedAt) ||
    !isOneOf(value.installState, AGENT_INSTALL_STATES) ||
    !isOneOf(value.inventoryState, INSTALLATION_INVENTORY_STATES) ||
    typeof value.requiresTargetSelection !== "boolean" ||
    !isOneOf(value.updateState, AGENT_UPDATE_STATES) ||
    (value.releaseId !== null && typeof value.releaseId !== "string") ||
    (value.localVersion !== null && typeof value.localVersion !== "string") ||
    (value.remoteVersion !== null && typeof value.remoteVersion !== "string") ||
    !isOneOf(value.authOwnership, AGENT_AUTH_OWNERSHIPS) ||
    !isOneOf(value.authState, AGENT_AUTH_STATES) ||
    !isOneOf(value.sourceKind, AGENT_SOURCE_KINDS)
  ) {
    throw new Error("Agent install readiness is unavailable");
  }
  if (
    typeof value.releaseId === "string" &&
    !/^v1:[0-9a-f]{64}$/u.test(value.releaseId)
  ) {
    throw new Error("Agent install readiness is unavailable");
  }
  const matchesKind =
    expectedAgentId === "codex"
      ? value.sourceKind === "codex_desktop" &&
        value.authOwnership === "fyagent_managed"
      : isCliToolingAgent(expectedAgentId)
        ? value.sourceKind === "cli_tooling"
        : value.sourceKind === "managed_desktop";
  if (!matchesKind) {
    throw new Error("Agent install readiness is unavailable");
  }
  const surfaces = parseAgentSurfaces(value.surfaces, expectedAgentId);
  const parsed: AgentInstallReadiness = {
    configurationEligibility: parseConfigurationEligibility(
      value.configurationEligibility,
      value.sourceKind,
    ),
    contractVersion: AGENT_INSTALL_READINESS_CONTRACT_VERSION,
    agentId: expectedAgentId,
    reviewedAt: value.reviewedAt,
    installState: value.installState,
    inventoryState: value.inventoryState,
    requiresTargetSelection: value.requiresTargetSelection,
    updateState: value.updateState,
    releaseId: value.releaseId,
    localVersion: value.localVersion,
    remoteVersion: value.remoteVersion,
    authOwnership: value.authOwnership,
    authState: value.authState,
    sourceKind: value.sourceKind,
    allowedActions: parseStringList(value.allowedActions, AGENT_ACTION_IDS),
    reasonCodes: parseStringList(value.reasonCodes, AGENT_REASON_CODES),
  };
  if (surfaces) {
    parsed.surfaces = surfaces;
  }
  return parsed;
}

function parseConfigurationEligibility(
  value: unknown,
  sourceKind: AgentSourceKind,
): AgentConfigurationEligibility {
  if (isRecord(value) && hasExactKeys(value, ["state", "evidence"])) {
    if (value.state === "eligible") {
      if (
        sourceKind === "cli_tooling" &&
        (value.evidence === "cli_runnable" || value.evidence === "cli_detected")
      ) {
        return { state: value.state, evidence: value.evidence };
      }
      if (
        sourceKind !== "cli_tooling" &&
        value.evidence === "installation_detected"
      ) {
        return { state: value.state, evidence: value.evidence };
      }
    } else if (
      (value.state === "not_detected" ||
        value.state === "unknown" ||
        value.state === "unavailable") &&
      value.evidence === "none"
    ) {
      return { state: value.state, evidence: value.evidence };
    }
  }
  throw new Error("Agent install readiness is unavailable");
}

function parseAgentSurfaces(
  value: unknown,
  expectedAgentId: AgentCatalogId,
): AgentSurfaceReadiness[] | undefined {
  const required = surfacesForAgent(expectedAgentId).length > 1;
  if (value === undefined) {
    if (required) {
      throw new Error("Agent install readiness is unavailable");
    }
    return undefined;
  }
  if (!Array.isArray(value) || value.length === 0) {
    throw new Error("Agent install readiness is unavailable");
  }
  const surfaces = value.map((item) =>
    parseAgentSurfaceReadiness(item, expectedAgentId),
  );
  const seen = new Set<AgentSurface>();
  for (const surface of surfaces) {
    if (
      seen.has(surface.surface) ||
      !isLegalAgentSurface(expectedAgentId, surface.surface)
    ) {
      throw new Error("Agent install readiness is unavailable");
    }
    seen.add(surface.surface);
  }
  if (required) {
    const expected = surfacesForAgent(expectedAgentId);
    if (
      surfaces.length !== expected.length ||
      !expected.every((surface) => seen.has(surface))
    ) {
      throw new Error("Agent install readiness is unavailable");
    }
  } else if (
    surfaces.length !== 1 ||
    surfaces[0]?.surface !== defaultSurfaceForAgent(expectedAgentId)
  ) {
    throw new Error("Agent install readiness is unavailable");
  }
  return surfaces;
}

function parseAgentSurfaceReadiness(
  value: unknown,
  expectedAgentId: AgentCatalogId,
): AgentSurfaceReadiness {
  if (
    !isRecord(value) ||
    !hasExactKeys(value, SURFACE_READINESS_KEYS) ||
    !isOneOf(value.surface, AGENT_SURFACES) ||
    !isLegalAgentSurface(expectedAgentId, value.surface) ||
    !isOneOf(value.installState, AGENT_INSTALL_STATES) ||
    !isOneOf(value.inventoryState, INSTALLATION_INVENTORY_STATES) ||
    typeof value.requiresTargetSelection !== "boolean" ||
    !isOneOf(value.updateState, AGENT_UPDATE_STATES) ||
    (value.releaseId !== null && typeof value.releaseId !== "string") ||
    (value.localVersion !== null && typeof value.localVersion !== "string") ||
    (value.remoteVersion !== null && typeof value.remoteVersion !== "string") ||
    !isOneOf(value.sourceKind, AGENT_SOURCE_KINDS)
  ) {
    throw new Error("Agent install readiness is unavailable");
  }
  if (
    typeof value.releaseId === "string" &&
    !/^v1:[0-9a-f]{64}$/u.test(value.releaseId)
  ) {
    throw new Error("Agent install readiness is unavailable");
  }
  const expectedKind =
    value.surface === "cli"
      ? "cli_tooling"
      : expectedAgentId === "codex"
        ? "codex_desktop"
        : "managed_desktop";
  if (value.sourceKind !== expectedKind) {
    throw new Error("Agent install readiness is unavailable");
  }
  const allowedActions = parseStringList(
    value.allowedActions,
    AGENT_ACTION_IDS,
  );
  if (value.surface === "cli" && allowedActions.includes("launch")) {
    throw new Error("Agent install readiness is unavailable");
  }
  return {
    surface: value.surface,
    installState: value.installState,
    inventoryState: value.inventoryState,
    requiresTargetSelection: value.requiresTargetSelection,
    updateState: value.updateState,
    releaseId: value.releaseId,
    localVersion: value.localVersion,
    remoteVersion: value.remoteVersion,
    sourceKind: value.sourceKind,
    allowedActions,
    reasonCodes: parseStringList(value.reasonCodes, AGENT_REASON_CODES),
  };
}

const INVENTORY_KEYS = [
  "contractVersion",
  "inventoryId",
  "agentId",
  "state",
  "candidates",
  "freshDestinations",
  "reasonCodes",
] as const;

const CANDIDATE_KEYS = [
  "candidateId",
  "candidateRevision",
  "agentId",
  "scope",
  "owner",
  "packageKind",
  "localVersion",
  "launchEligible",
  "installEligible",
  "updateEligible",
  "reasonCodes",
  "evidenceCodes",
  "locationLabel",
] as const;

const DESTINATION_KEYS = [
  "destinationId",
  "destinationRevision",
  "scope",
  "owner",
  "packageKind",
  "requiresElevation",
  "writable",
  "eligible",
  "reasonCodes",
  "locationLabel",
] as const;

function isOpaqueInventoryId(value: unknown): value is string {
  return typeof value === "string" && /^i1:[0-9a-f]{32}$/u.test(value);
}

function isOpaqueTargetId(
  value: unknown,
  prefix: "c1" | "d1",
): value is string {
  return (
    typeof value === "string" &&
    new RegExp(`^${prefix}:[0-9a-f]{32}$`, "u").test(value)
  );
}

function isOpaqueTargetRevision(value: unknown): value is string {
  return typeof value === "string" && /^r1:[0-9a-f]{64}$/u.test(value);
}

function isBoundedLabel(value: unknown): value is string {
  return (
    typeof value === "string" &&
    value.trim().length > 0 &&
    value.length <= 160 &&
    !/[\r\n\0]/u.test(value)
  );
}

function parseInstallationCandidate(
  value: unknown,
  expectedAgentId: AgentCatalogId,
): InstallationCandidate {
  if (
    !isRecord(value) ||
    !hasExactKeys(value, CANDIDATE_KEYS) ||
    !isOpaqueTargetId(value.candidateId, "c1") ||
    !isOpaqueTargetRevision(value.candidateRevision) ||
    value.agentId !== expectedAgentId ||
    !isOneOf(value.scope, INSTALLATION_SCOPES) ||
    !isOneOf(value.owner, INSTALLATION_OWNERS) ||
    !isOneOf(value.packageKind, INSTALLATION_PACKAGE_KINDS) ||
    (value.localVersion !== null && typeof value.localVersion !== "string") ||
    typeof value.launchEligible !== "boolean" ||
    typeof value.installEligible !== "boolean" ||
    typeof value.updateEligible !== "boolean" ||
    !isBoundedLabel(value.locationLabel)
  ) {
    throw new Error("Agent installation inventory is unavailable");
  }
  return {
    candidateId: value.candidateId,
    candidateRevision: value.candidateRevision,
    agentId: expectedAgentId,
    scope: value.scope,
    owner: value.owner,
    packageKind: value.packageKind,
    localVersion: value.localVersion,
    launchEligible: value.launchEligible,
    installEligible: value.installEligible,
    updateEligible: value.updateEligible,
    reasonCodes: parseStringList(value.reasonCodes, AGENT_REASON_CODES),
    evidenceCodes: parseStringList(
      value.evidenceCodes,
      INSTALLATION_EVIDENCE_CODES,
    ),
    locationLabel: value.locationLabel,
  };
}

function parseFreshInstallDestination(value: unknown): FreshInstallDestination {
  if (
    !isRecord(value) ||
    !hasExactKeys(value, DESTINATION_KEYS) ||
    !isOpaqueTargetId(value.destinationId, "d1") ||
    !isOpaqueTargetRevision(value.destinationRevision) ||
    !isOneOf(value.scope, INSTALLATION_SCOPES) ||
    !isOneOf(value.owner, INSTALLATION_OWNERS) ||
    !isOneOf(value.packageKind, INSTALLATION_PACKAGE_KINDS) ||
    typeof value.requiresElevation !== "boolean" ||
    typeof value.writable !== "boolean" ||
    typeof value.eligible !== "boolean" ||
    !isBoundedLabel(value.locationLabel)
  ) {
    throw new Error("Agent installation inventory is unavailable");
  }
  return {
    destinationId: value.destinationId,
    destinationRevision: value.destinationRevision,
    scope: value.scope,
    owner: value.owner,
    packageKind: value.packageKind,
    requiresElevation: value.requiresElevation,
    writable: value.writable,
    eligible: value.eligible,
    reasonCodes: parseStringList(value.reasonCodes, AGENT_REASON_CODES),
    locationLabel: value.locationLabel,
  };
}

export function parseAgentInstallationInventory(
  value: unknown,
  expectedAgentId: AgentCatalogId,
): AgentInstallationInventory {
  const encoded = JSON.stringify(value).toLowerCase();
  if (FORBIDDEN_WIRE.some((needle) => encoded.includes(needle.toLowerCase()))) {
    throw new Error("Agent installation inventory is unavailable");
  }
  if (
    !isRecord(value) ||
    !hasRequiredKeysWithOptional(value, INVENTORY_KEYS, ["surface"]) ||
    value.contractVersion !== AGENT_INSTALLATION_INVENTORY_CONTRACT_VERSION ||
    !isOpaqueInventoryId(value.inventoryId) ||
    value.agentId !== expectedAgentId ||
    !isOneOf(value.state, INSTALLATION_INVENTORY_STATES) ||
    !Array.isArray(value.candidates) ||
    !Array.isArray(value.freshDestinations)
  ) {
    throw new Error("Agent installation inventory is unavailable");
  }
  if (value.surface !== undefined) {
    throw new Error("Agent installation inventory is unavailable");
  }
  const candidates = value.candidates.map((candidate) =>
    parseInstallationCandidate(candidate, expectedAgentId),
  );
  const freshDestinations = value.freshDestinations.map(
    parseFreshInstallDestination,
  );
  const ids = [
    ...candidates.map((candidate) => candidate.candidateId),
    ...freshDestinations.map((destination) => destination.destinationId),
  ];
  if (new Set(ids).size !== ids.length) {
    throw new Error("Agent installation inventory is unavailable");
  }
  const trustedCount = candidates.filter(
    (candidate) => candidate.launchEligible || candidate.updateEligible,
  ).length;
  if (
    (value.state === "single" && trustedCount !== 1) ||
    (value.state === "multiple" && trustedCount < 2)
  ) {
    throw new Error("Agent installation inventory is unavailable");
  }
  return {
    contractVersion: AGENT_INSTALLATION_INVENTORY_CONTRACT_VERSION,
    inventoryId: value.inventoryId,
    agentId: expectedAgentId,
    state: value.state,
    candidates,
    freshDestinations,
    reasonCodes: parseStringList(value.reasonCodes, AGENT_REASON_CODES),
    ...(isOneOf(value.surface, AGENT_SURFACES)
      ? { surface: value.surface }
      : {}),
  };
}

export function installationTargetsForAction(
  inventory: AgentInstallationInventory,
  action: AgentActionId,
): AgentInstallationTarget[] {
  if (action === "install") {
    return inventory.freshDestinations.map((destination) => ({
      kind: "fresh_destination" as const,
      inventoryId: inventory.inventoryId,
      targetId: destination.destinationId,
      expectedTargetRevision: destination.destinationRevision,
      label: destination.locationLabel,
      scope: destination.scope,
      eligibleActions: destination.eligible
        ? (["install"] as AgentActionId[])
        : [],
      reasonCodes: destination.reasonCodes,
    }));
  }
  if (action !== "update" && action !== "launch" && action !== "auth_login") {
    return [];
  }
  return inventory.candidates.map((candidate) => {
    const eligible =
      action === "update" ? candidate.updateEligible : candidate.launchEligible;
    return {
      kind: "candidate" as const,
      inventoryId: inventory.inventoryId,
      targetId: candidate.candidateId,
      expectedTargetRevision: candidate.candidateRevision,
      label: candidate.locationLabel,
      scope: candidate.scope,
      eligibleActions: eligible ? ([action] as AgentActionId[]) : [],
      reasonCodes: candidate.reasonCodes,
    };
  });
}

export function parseAgentActionResult(
  value: unknown,
  expectedAgentId: AgentCatalogId,
  expectedAction: AgentActionId,
): AgentActionResult {
  if (
    !isRecord(value) ||
    !hasRequiredKeysWithOptional(
      value,
      ["contractVersion", "agentId", "action", "jobId", "stage", "reasonCode"],
      ["surface"],
    ) ||
    value.contractVersion !== AGENT_ACTION_CONTRACT_VERSION ||
    value.agentId !== expectedAgentId ||
    value.action !== expectedAction ||
    (value.jobId !== null && typeof value.jobId !== "string") ||
    !isOneOf(value.stage, AGENT_ACTION_JOB_STAGES) ||
    (value.reasonCode !== null &&
      !isOneOf(value.reasonCode, AGENT_REASON_CODES))
  ) {
    throw new Error("Agent action is unavailable");
  }
  if (value.surface !== undefined && !isOneOf(value.surface, AGENT_SURFACES)) {
    throw new Error("Agent action is unavailable");
  }
  if (
    value.surface !== undefined &&
    !isLegalAgentSurface(expectedAgentId, value.surface)
  ) {
    throw new Error("Agent action is unavailable");
  }
  return {
    contractVersion: AGENT_ACTION_CONTRACT_VERSION,
    agentId: expectedAgentId,
    action: expectedAction,
    jobId: value.jobId,
    stage: value.stage,
    reasonCode: value.reasonCode,
    ...(isOneOf(value.surface, AGENT_SURFACES)
      ? { surface: value.surface }
      : {}),
  };
}

export function parseAgentActionJobSnapshot(
  value: unknown,
): AgentActionJobSnapshot {
  if (
    !isRecord(value) ||
    !hasRequiredKeysWithOptional(
      value,
      [
        "contractVersion",
        "jobId",
        "agentId",
        "action",
        "stage",
        "cancellable",
        "reasonCode",
        "transfer",
      ],
      ["surface"],
    ) ||
    value.contractVersion !== AGENT_ACTION_CONTRACT_VERSION ||
    typeof value.jobId !== "string" ||
    !isOneOf(value.agentId, AGENT_CATALOG_IDS) ||
    !isOneOf(value.action, AGENT_ACTION_IDS) ||
    !isOneOf(value.stage, AGENT_ACTION_JOB_STAGES) ||
    typeof value.cancellable !== "boolean" ||
    (value.reasonCode !== null &&
      !isOneOf(value.reasonCode, AGENT_REASON_CODES))
  ) {
    throw new Error("Agent action job is unavailable");
  }
  if (value.surface !== undefined && !isOneOf(value.surface, AGENT_SURFACES)) {
    throw new Error("Agent action job is unavailable");
  }
  if (
    value.surface !== undefined &&
    !isLegalAgentSurface(value.agentId, value.surface)
  ) {
    throw new Error("Agent action job is unavailable");
  }
  return {
    contractVersion: AGENT_ACTION_CONTRACT_VERSION,
    jobId: value.jobId,
    agentId: value.agentId,
    action: value.action,
    stage: value.stage,
    cancellable: value.cancellable,
    reasonCode: value.reasonCode,
    transfer: parseAgentActionTransfer(value.transfer),
    ...(isOneOf(value.surface, AGENT_SURFACES)
      ? { surface: value.surface }
      : {}),
  };
}

function parseAgentActionTransfer(
  value: unknown,
): AgentActionTransferSnapshot | null {
  if (value === null) {
    return null;
  }
  if (
    !isRecord(value) ||
    !hasExactKeys(value, [
      "phase",
      "completedBytes",
      "totalBytes",
      "attempt",
      "maxAttempts",
      "sequence",
      "observedAt",
    ]) ||
    !isOneOf(value.phase, AGENT_ACTION_TRANSFER_PHASES) ||
    !isSafeNonNegativeInteger(value.completedBytes) ||
    (value.totalBytes !== null &&
      !(
        isSafeNonNegativeInteger(value.totalBytes) &&
        value.totalBytes >= 1 &&
        value.totalBytes >= value.completedBytes
      )) ||
    !isBoundedPositiveInteger(value.attempt, 255) ||
    !isBoundedPositiveInteger(value.maxAttempts, 255) ||
    value.maxAttempts < value.attempt ||
    !isSafeNonNegativeInteger(value.sequence) ||
    value.sequence < 1 ||
    !isObservedAt(value.observedAt)
  ) {
    throw new Error("Agent action job is unavailable");
  }
  return {
    phase: value.phase,
    completedBytes: value.completedBytes,
    totalBytes: value.totalBytes,
    attempt: value.attempt,
    maxAttempts: value.maxAttempts,
    sequence: value.sequence,
    observedAt: value.observedAt,
  };
}

function isSafeNonNegativeInteger(value: unknown): value is number {
  return (
    typeof value === "number" &&
    Number.isInteger(value) &&
    Number.isSafeInteger(value) &&
    value >= 0
  );
}

function isBoundedPositiveInteger(
  value: unknown,
  maximum: number,
): value is number {
  return isSafeNonNegativeInteger(value) && value >= 1 && value <= maximum;
}

function isObservedAt(value: unknown): value is string {
  return (
    typeof value === "string" &&
    value.length <= 40 &&
    /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d{3})?Z$/u.test(value)
  );
}

export function assertAgentInstallReadinessId(
  agentId: AgentCatalogId,
): AgentCatalogId {
  if (!isOneOf(agentId, AGENT_CATALOG_IDS)) {
    throw new Error("Agent install readiness request is invalid");
  }
  return agentId;
}
