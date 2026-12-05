import { featureKeys } from "../../shared/features/queries";
import type {
  NativeSkillTargetId,
  SkillPreview,
} from "../../shared/features/skill-discovery";
import {
  PROMPT_ONLY_DIRECTORY,
  SKILL_TARGETS,
  SKILLHUB_MARKET_OWNER,
  SKILLHUB_OFFICIAL_CATEGORIES,
  type DiscoverableSkill,
  type SkillHubSkill,
} from "../../shared/features/types";

export type SkillsTab = "installed" | "discovery";
export type SkillsInstalledLayout = "detail" | "matrix";
export type SkillDiscoverySource = "skillhub" | "skills_sh";
export type DialogName = "more" | "unmanaged" | "backups" | "settings" | null;

export const CURATED_SCENE_ALL = "全部" as const;
export const CURATED_SCENE_TAGS = [
  CURATED_SCENE_ALL,
  "代码审查",
  "文档与周报",
  "前端原型",
  "数据分析",
  "调研整理",
] as const;

export function nativeSkillTargetLabel(id: NativeSkillTargetId): string {
  return (
    SKILL_TARGETS.find((target) => target.id === id)?.label ??
    PROMPT_ONLY_DIRECTORY.find((target) => target.promptAppId === id)
      ?.displayName ??
    id
  );
}

export function skillSourceLabel(
  sourceType: SkillPreview["sourceType"],
): string {
  switch (sourceType) {
    case "curated":
      return "场景精选";
    case "skillhub":
      return "SkillHub";
    case "skills_sh":
      return "skills.sh";
    case "github":
      return "GitHub";
  }
}

export function skillInstallDirectoryName(skill: DiscoverySkill): string {
  const leaf = skill.directory.split(/[/\\]/).filter(Boolean).at(-1);
  return leaf || skill.slug || skill.repoName;
}

export function formatSkillTimestamp(value: number): string {
  if (!Number.isFinite(value) || value <= 0) return "未知";
  return new Date(value * 1000).toLocaleString();
}

export function githubRepoUrl(owner: string, name: string): string | null {
  if (owner.toLowerCase() === SKILLHUB_MARKET_OWNER) return null;
  if (!/^[\w.-]+$/.test(owner) || !/^[\w.-]+$/.test(name)) return null;
  return `https://github.com/${owner}/${name}`;
}

export function isMarketSkill(skill: { repoOwner?: string }): boolean {
  return (skill.repoOwner ?? "").toLowerCase() === SKILLHUB_MARKET_OWNER;
}

export function skillRepoKey(skill: {
  repoOwner: string;
  repoName: string;
}): string {
  return `${skill.repoOwner}/${skill.repoName}`;
}

export function skillDirectoryNote(skill: {
  name: string;
  directory: string;
}): string {
  return skill.directory && skill.directory !== skill.name
    ? skill.directory
    : "";
}

export function skillCardBody(skill: DiscoverableSkill): string {
  const description = skill.description.trim();
  if (description) return description;
  return skillDirectoryNote(skill);
}

export type DiscoverySkill = DiscoverableSkill &
  Partial<
    Pick<
      SkillHubSkill,
      | "slug"
      | "version"
      | "ownerName"
      | "installs"
      | "downloads"
      | "homepageUrl"
      | "category"
      | "compatibleApps"
    >
  > & {
    source?: "skillhub" | "skills_sh" | "curated";
  };

export function skillHubCategoryLabel(key: string | undefined): string {
  if (!key) return "";
  return (
    SKILLHUB_OFFICIAL_CATEGORIES.find((item) => item.key === key)?.name ?? ""
  );
}

export function skillDetailMeta(skill: DiscoverySkill): string {
  if (isMarketSkill(skill)) {
    return [
      "Skill 市场",
      skillHubCategoryLabel(skill.category),
      skill.slug ?? skill.repoName,
      skill.ownerName,
      skill.version ? `v${skill.version}` : null,
      typeof skill.installs === "number"
        ? `${skill.installs.toLocaleString()} 次安装`
        : null,
    ]
      .filter(Boolean)
      .join(" · ");
  }
  return skillRepoKey(skill);
}

export function skillDocsAction(
  skill: DiscoverySkill,
): { url: string; label: "说明" | "仓库" | "主页" } | null {
  if (isMarketSkill(skill)) {
    const url = skill.homepageUrl ?? skill.readmeUrl;
    return url ? { url, label: "主页" } : null;
  }
  const repoUrl = githubRepoUrl(skill.repoOwner, skill.repoName);
  if (skill.readmeUrl) {
    return {
      url: skill.readmeUrl,
      label: /SKILL\.md|\/blob\//i.test(skill.readmeUrl) ? "说明" : "仓库",
    };
  }
  return repoUrl ? { url: repoUrl, label: "仓库" } : null;
}

export const INSTALLED_SPLIT_LABELS = [
  "调整列表与详情的宽度",
  "调整详情与分配的宽度",
];

export const invalidations = [
  featureKeys.skills,
  featureKeys.skillBackups,
  featureKeys.skillDiscovery,
  featureKeys.skillUnmanaged,
];

export type SafeMarkdownBlock =
  | { kind: "heading"; level: 1 | 2 | 3 | 4; text: string }
  | { kind: "code"; code: string }
  | { kind: "ul"; items: string[] }
  | { kind: "ol"; items: string[] }
  | { kind: "paragraph"; text: string };

const HEADING_PATTERN = /^(#{1,4})\s+(.+)$/;
const UL_PATTERN = /^[-*]\s+(.+)$/;
const OL_PATTERN = /^\d+\.\s+(.+)$/;

export function parseSafeMarkdownBlocks(content: string): SafeMarkdownBlock[] {
  const lines = content.replace(/\r\n?|\u2028|\u2029/g, "\n").split("\n");
  const blocks: SafeMarkdownBlock[] = [];
  let index = 0;

  while (index < lines.length) {
    const startIndex = index;
    const line = lines[index];
    const trimmed = line.trim();

    if (!trimmed) {
      index += 1;
      continue;
    }

    if (trimmed.startsWith("```")) {
      const codeLines: string[] = [];
      index += 1;
      while (index < lines.length && !lines[index].trim().startsWith("```")) {
        codeLines.push(lines[index]);
        index += 1;
      }
      if (index < lines.length) index += 1;
      blocks.push({ kind: "code", code: codeLines.join("\n") });
      continue;
    }

    const headingMatch = trimmed.match(HEADING_PATTERN);
    if (headingMatch) {
      blocks.push({
        kind: "heading",
        level: headingMatch[1].length as 1 | 2 | 3 | 4,
        text: headingMatch[2].trim(),
      });
      index += 1;
      continue;
    }

    if (UL_PATTERN.test(trimmed)) {
      const items: string[] = [];
      while (index < lines.length) {
        const match = lines[index].trim().match(UL_PATTERN);
        if (!match) break;
        items.push(match[1].trim());
        index += 1;
      }
      if (items.length > 0) {
        blocks.push({ kind: "ul", items });
        continue;
      }
    }

    if (OL_PATTERN.test(trimmed)) {
      const items: string[] = [];
      while (index < lines.length) {
        const match = lines[index].trim().match(OL_PATTERN);
        if (!match) break;
        items.push(match[1].trim());
        index += 1;
      }
      if (items.length > 0) {
        blocks.push({ kind: "ol", items });
        continue;
      }
    }

    const paragraphLines: string[] = [];
    while (index < lines.length) {
      const current = lines[index].trim();
      if (
        !current ||
        current.startsWith("```") ||
        HEADING_PATTERN.test(current) ||
        UL_PATTERN.test(current) ||
        OL_PATTERN.test(current)
      ) {
        break;
      }
      paragraphLines.push(current);
      index += 1;
    }
    if (paragraphLines.length > 0) {
      blocks.push({ kind: "paragraph", text: paragraphLines.join("\n") });
    }
    if (index <= startIndex) {
      blocks.push({ kind: "paragraph", text: trimmed });
      index = startIndex + 1;
    }
  }

  return blocks;
}
