import type { BulkAssignmentItem } from "./bulk-assignment";
import {
  SKILLHUB_MARKET_OWNER,
  type InstalledSkill,
  type McpServer,
} from "./types";

export function mcpMatrixIdentity(server: McpServer): string {
  // Kept in memory for drift comparison; never rendered, logged or exported.
  return JSON.stringify({
    ...server,
    apps: undefined,
    preconfiguredTargets: undefined,
  });
}

export function mcpAssignmentItem(server: McpServer): BulkAssignmentItem {
  return {
    verifyLiveState: true,
    id: server.id,
    name: server.name,
    apps: server.apps,
    preconfiguredTargets: server.preconfiguredTargets,
    identity: mcpMatrixIdentity(server),
    sourceLabel:
      server.server.type === "http" || server.server.type === "sse"
        ? "远程"
        : "本地",
  };
}

export function skillMatrixIdentity(skill: InstalledSkill): string {
  return JSON.stringify({
    ...skill,
    apps: undefined,
    preconfiguredTargets: undefined,
    readOnly: undefined,
    readOnlyTargets: undefined,
  });
}

export function skillReadbackIdentity(skill: InstalledSkill): string {
  return JSON.stringify({
    ...skill,
    apps: undefined,
    preconfiguredTargets: undefined,
    readOnly: undefined,
    readOnlyTargets: undefined,
    sourceRevision: undefined,
    path: undefined,
    contentHash: undefined,
    installedAt: undefined,
    updatedAt: undefined,
  });
}

export function skillAssignmentItem(skill: InstalledSkill): BulkAssignmentItem {
  return {
    verifyLiveState: true,
    id: skill.id,
    name: skill.name,
    apps: skill.apps,
    preconfiguredTargets: skill.preconfiguredTargets,
    version: skill.sourceRevision,
    identity: skillMatrixIdentity(skill),
    // Native first assignment adopts observed entries: path/hash/times become SSOT metadata.
    allowAdoption: skill.contentHash == null,
    readbackIdentity: skillReadbackIdentity(skill),
    sourceLabel:
      (skill.repoOwner ?? "").toLowerCase() === SKILLHUB_MARKET_OWNER
        ? "Skill 市场"
        : skill.repoOwner && skill.repoName
          ? "GitHub 仓库"
          : "本地导入",
    readOnly: skill.readOnly,
    readOnlyTargets: skill.readOnlyTargets,
  };
}
