import type { BulkAssignmentItem } from "./bulk-assignment";
import {
  SKILLHUB_MARKET_OWNER,
  type InstalledSkill,
  type McpServer,
  type SkillTargetId,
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

// Installs return database timestamps and often no path. The list replaces
// them with file metadata. The cached content hash cannot prove the source
// stayed unchanged between the two reads. Require both source revisions.
export function matchesInstalledSkill(
  installed: InstalledSkill,
  observed: InstalledSkill,
  first: SkillTargetId,
): boolean {
  return (
    installed.apps[first] === true &&
    observed.apps[first] === true &&
    typeof installed.sourceRevision === "string" &&
    /^[0-9a-f]{64}$/u.test(installed.sourceRevision) &&
    observed.sourceRevision === installed.sourceRevision &&
    typeof installed.contentHash === "string" &&
    installed.contentHash.trim().length > 0 &&
    observed.contentHash === installed.contentHash &&
    (installed.path === undefined || observed.path === installed.path) &&
    skillReadbackIdentity(observed) === skillReadbackIdentity(installed)
  );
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
