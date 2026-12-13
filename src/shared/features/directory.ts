import { AGENT_REGISTRY } from "./agentRegistry.generated";

export const PRODUCT_DIRECTORY = AGENT_REGISTRY.agents;
export const PROMPT_ONLY_DIRECTORY = AGENT_REGISTRY.promptOnly;
export const AGENT_REGISTRY_VERSION = AGENT_REGISTRY.version;

export type ProductDirectoryEntry = (typeof PRODUCT_DIRECTORY)[number];
export type AgentCatalogId = ProductDirectoryEntry["agentId"];
export type AgentVariantId = ProductDirectoryEntry["variantId"];
export type AgentDirectoryPriority = ProductDirectoryEntry["directoryPriority"];
export type AgentModelCapability = ProductDirectoryEntry["modelCapability"];

export const AGENT_CATALOG_IDS = PRODUCT_DIRECTORY.map(
  (entry) => entry.agentId,
);
export const AGENT_VARIANT_IDS = PRODUCT_DIRECTORY.map(
  (entry) => entry.variantId,
);
const displayEntries = [...PRODUCT_DIRECTORY].sort(
  (a, b) => a.displayRank - b.displayRank,
);
export const AGENT_DISPLAY_ORDER = displayEntries.map((entry) => entry.agentId);
export const MODEL_DIRECTORY_IDS = displayEntries.map(
  (entry) => entry.modelTarget,
);

export const PROMPT_APP_IDS = [
  ...PRODUCT_DIRECTORY.flatMap(({ promptAppId }) =>
    promptAppId === null ? [] : [promptAppId],
  ),
  ...PROMPT_ONLY_DIRECTORY.map((entry) => entry.promptAppId),
];

export type ModelDirectoryId = (typeof MODEL_DIRECTORY_IDS)[number];
export type PromptAppId = (typeof PROMPT_APP_IDS)[number];

export function directoryEntry(agentId: AgentCatalogId): ProductDirectoryEntry {
  const entry = PRODUCT_DIRECTORY.find((item) => item.agentId === agentId);
  if (!entry) throw new Error("找不到该软件，请更新软件目录后重试。");
  return entry;
}

export function agentDirectoryPriority(
  agentId: AgentCatalogId,
): AgentDirectoryPriority {
  return directoryEntry(agentId).directoryPriority;
}

export function isOfficialOnlyAgent(agentId: AgentCatalogId): boolean {
  return directoryEntry(agentId).modelCapability === "official-only";
}

export function isOfficialOnlyModelTarget(target: ModelDirectoryId): boolean {
  const entry = PRODUCT_DIRECTORY.find((item) => item.modelTarget === target);
  return entry?.modelCapability === "official-only";
}

// Display order must never determine which clients receive a write.
export function matrixTargets(
  feature: "mcp" | "skills",
  tier: ProductDirectoryEntry["matrixTier"],
) {
  return PRODUCT_DIRECTORY.flatMap((entry) =>
    entry.matrixTier === tier && entry[feature] && entry.assignmentId !== null
      ? [{ id: entry.assignmentId, label: entry.displayName }]
      : [],
  );
}

export const MCP_TARGETS = matrixTargets("mcp", "primary");
export const SKILL_TARGETS = matrixTargets("skills", "primary");
export const MCP_TARGET_IDS = MCP_TARGETS.map(({ id }) => id);
export const SKILL_TARGET_IDS = SKILL_TARGETS.map(({ id }) => id);
export type McpTargetId = (typeof MCP_TARGET_IDS)[number];
export type SkillTargetId = (typeof SKILL_TARGET_IDS)[number];

// Rust `app_config.rs::McpTargetId` / `McpApps` supports the 7 primary targets
// plus compatibility targets `gemini` and `hermes` (strictly excluding
// `openclaw` and `omp`). Derive their labels from `PROMPT_ONLY_DIRECTORY`.
const NATIVE_MCP_EXTENDED_IDS = ["gemini", "hermes"] as const;
type NativeMcpExtendedId = (typeof NATIVE_MCP_EXTENDED_IDS)[number];

function isNativeMcpExtendedId(id: string): id is NativeMcpExtendedId {
  return (NATIVE_MCP_EXTENDED_IDS as readonly string[]).includes(id);
}

export const MCP_EXTENDED_TARGETS = PROMPT_ONLY_DIRECTORY.flatMap((entry) =>
  isNativeMcpExtendedId(entry.promptAppId)
    ? [{ id: entry.promptAppId, label: entry.displayName }]
    : [],
);
export const MCP_EXTENDED_TARGET_IDS = MCP_EXTENDED_TARGETS.map(({ id }) => id);
export type McpExtendedTargetId = (typeof MCP_EXTENDED_TARGET_IDS)[number];

export const MCP_AUDIT_TARGETS = [...MCP_TARGETS, ...MCP_EXTENDED_TARGETS];
export const MCP_AUDIT_TARGET_IDS = MCP_AUDIT_TARGETS.map(({ id }) => id);
export const MCP_AUDIT_TARGET_ID_SET: ReadonlySet<string> = new Set(
  MCP_AUDIT_TARGET_IDS,
);
export type McpAuditTargetId = (typeof MCP_AUDIT_TARGET_IDS)[number];

export const SUPPORTED_APPS = MCP_TARGETS;
export const SUPPORTED_APP_IDS = MCP_TARGET_IDS;
