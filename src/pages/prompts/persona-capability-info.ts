import {
  MCP_TARGET_IDS,
  MCP_TARGETS,
  SKILL_TARGET_IDS,
  SKILL_TARGETS,
} from "../../shared/features/directory";
import { MCP_IMPORT_SOURCES } from "../../shared/features/mcp";
import {
  SKILLHUB_MARKET_OWNER,
  type InstalledSkill,
  type McpServer,
  type McpTargetId,
  type SkillTargetId,
} from "../../shared/features/types";

export const SKILL_TARGET_LABEL_BY_ID: Readonly<Record<SkillTargetId, string>> =
  Object.fromEntries(
    SKILL_TARGETS.map((target) => [target.id, target.label]),
  ) as Record<SkillTargetId, string>;

export const MCP_TARGET_LABEL_BY_ID: Readonly<Record<McpTargetId, string>> =
  Object.fromEntries(
    MCP_TARGETS.map((target) => [target.id, target.label]),
  ) as Record<McpTargetId, string>;

export function isMarketSkill(
  skill: Pick<InstalledSkill, "repoOwner">,
): boolean {
  return (skill.repoOwner ?? "").toLowerCase() === SKILLHUB_MARKET_OWNER;
}

export function githubRepoUrl(owner: string, name: string): string | null {
  if (owner.toLowerCase() === SKILLHUB_MARKET_OWNER) return null;
  if (!/^[\w.-]+$/.test(owner) || !/^[\w.-]+$/.test(name)) return null;
  return `https://github.com/${owner}/${name}`;
}

export function safePublicDocUrl(raw: string | undefined): string | null {
  const trimmed = raw?.trim();
  if (!trimmed) return null;
  try {
    const parsed = new URL(trimmed);
    if (
      parsed.protocol !== "https:" ||
      parsed.username !== "" ||
      parsed.password !== "" ||
      parsed.search !== "" ||
      parsed.hash !== ""
    ) {
      return null;
    }
    return parsed.toString();
  } catch {
    return null;
  }
}

export function formatSkillTimestamp(value: number): string {
  if (!Number.isFinite(value) || value <= 0) return "未知";
  return new Date(value * 1000).toLocaleString("zh-CN", { hour12: false });
}

export function skillSourceLabel(skill: InstalledSkill): string {
  if (isMarketSkill(skill)) return "SkillHub";
  if (skill.repoOwner && skill.repoName) return "GitHub 仓库";
  return "本地导入";
}

export function skillSummaryBody(skill: InstalledSkill): string {
  const description = skill.description?.trim();
  if (description) return description;
  if (!isMarketSkill(skill) && skill.repoOwner && skill.repoName) {
    return `GitHub 仓库 ${skill.repoOwner}/${skill.repoName}`;
  }
  return `本地目录 ${skill.directory}`;
}

export function mcpTransportType(server: McpServer): "stdio" | "http" | "sse" {
  const rawType = server.server.type;
  if (rawType === "http" || rawType === "sse") return rawType;
  return "stdio";
}

export const MCP_TRANSPORT_LABELS: Readonly<
  Record<"stdio" | "http" | "sse", string>
> = {
  stdio: "本地命令行 (stdio)",
  http: "HTTP 远程服务",
  sse: "SSE 远程服务",
};

export function mcpSourceLabel(server: McpServer): string {
  if (!server.sources?.length) return "未记录导入来源";
  return server.sources
    .map(
      (id) =>
        MCP_IMPORT_SOURCES.find((source) => source.id === id)?.label ?? id,
    )
    .join("、");
}

export function mcpSummaryBody(server: McpServer): string {
  const description = server.description?.trim();
  if (description) return description;
  const cleanTags = (server.tags ?? [])
    .map((tag) => tag.trim())
    .filter(Boolean);
  if (cleanTags.length > 0) {
    return `${MCP_TRANSPORT_LABELS[mcpTransportType(server)]} · ${cleanTags.join(" · ")}`;
  }
  return MCP_TRANSPORT_LABELS[mcpTransportType(server)];
}

export function assignedSkillTargets(skill: InstalledSkill): SkillTargetId[] {
  return SKILL_TARGET_IDS.filter((id) => skill.apps[id] === true);
}

export function assignedMcpTargets(server: McpServer): McpTargetId[] {
  return MCP_TARGET_IDS.filter((id) => server.apps[id] === true);
}

export function preconfiguredSkillLabels(skill: InstalledSkill): string[] {
  return (skill.preconfiguredTargets ?? [])
    .filter((id) => SKILL_TARGET_IDS.includes(id) && !skill.apps[id])
    .map((id) => SKILL_TARGET_LABEL_BY_ID[id]);
}

export function preconfiguredMcpLabels(server: McpServer): string[] {
  return (server.preconfiguredTargets ?? [])
    .filter((id) => MCP_TARGET_IDS.includes(id) && !server.apps[id])
    .map((id) => MCP_TARGET_LABEL_BY_ID[id]);
}
