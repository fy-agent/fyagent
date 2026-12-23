import { featureKeys } from "../../shared/features/queries";
import { SKILLHUB_MARKET_OWNER } from "../../shared/features/types";

export type SkillsInstalledLayout = "detail" | "matrix";
export type DialogName = "more" | "unmanaged" | "backups" | "settings" | null;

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

export const INSTALLED_SPLIT_LABELS = [
  "调整列表与详情的宽度",
  "调整详情与分配的宽度",
];

export const invalidations = [
  featureKeys.skills,
  featureKeys.skillBackups,
  featureKeys.skillUnmanaged,
];
