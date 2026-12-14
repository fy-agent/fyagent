import * as z from "zod/mini";
import { SKILL_TARGET_IDS } from "./directory";

const nativeTarget = z.enum([...SKILL_TARGET_IDS, "gemini", "hermes"]);
export type NativeSkillTargetId = z.infer<typeof nativeTarget>;

const repositorySkill = {
  key: z.string(),
  name: z.string(),
  directory: z.string(),
  repoOwner: z.string(),
  repoName: z.string(),
  repoBranch: z.string(),
  readmeUrl: z.nullable(z.string()),
};

const scene = z.strictObject({
  id: z.string(),
  name: z.string(),
  sceneTag: z.string(),
  summary: z.string(),
  sourceType: z.literal("curated"),
  sourceRepo: z.string(),
  sourceUrl: z.string(),
  author: z.string(),
  trustLevel: z.literal("curated"),
  previewMarkdown: z.string(),
  compatibleApps: z.array(nativeTarget),
  installSpec: z.strictObject({ ...repositorySkill, description: z.string() }),
});
export const curatedSkillScenesSchema = z.array(scene);
export type CuratedSkillScene = z.infer<typeof scene>;

type PreviewLabels = { name?: string | null; summary?: string | null };
type RepositoryPreview = PreviewLabels & {
  repoUrl: string;
  branch?: string | null;
};
export type PreviewSkillRequest =
  | { sourceType: "curated"; id: string }
  | (PreviewLabels & {
      sourceType: "skillhub";
      slug: string;
      compatibleApps?: NativeSkillTargetId[] | null;
      author?: string | null;
      version?: string | null;
    })
  | (RepositoryPreview & {
      sourceType: "skills_sh";
      directory: string;
      compatibleApps?: NativeSkillTargetId[] | null;
    })
  | (RepositoryPreview & { sourceType: "github"; directory?: string | null });

const digest = z.string().check(z.regex(/^[0-9a-f]{64}$/));
const finding = z.enum(["detected", "not_listed", "unknown"]);
const previewSafety = z.strictObject({
  coverage: z.enum(["tree", "document", "summary"]),
  sourceDigest: digest,
  contentDigest: z.nullable(digest),
  documentDigest: z.nullable(digest),
  scripts: finding,
  nestedSkills: finding,
  declaredData: z.nullable(z.string().check(z.maxLength(8192))),
});

export const skillPreviewSchema = z
  .strictObject({
    name: z.string(),
    summary: z.string(),
    sourceType: z.enum(["curated", "skillhub", "skills_sh", "github"]),
    sourceRepo: z.nullable(z.string()),
    sourceUrl: z.string(),
    author: z.nullable(z.string()),
    version: z.nullable(z.string()),
    trustLevel: z.enum(["curated", "community"]),
    compatibleApps: z.array(nativeTarget),
    previewMarkdown: z.string(),
    files: z.array(z.string()),
    contentStatus: z.enum(["full", "summary"]),
    notice: z.nullable(z.string()),
    safety: z.optional(previewSafety),
  })
  .check(
    z.refine(({ safety, sourceType, contentStatus, previewMarkdown }) => {
      if (!safety) return true; // Older hosts can display the document with unknown coverage.
      const {
        coverage,
        contentDigest,
        documentDigest,
        scripts,
        nestedSkills,
        declaredData,
      } = safety;
      if (coverage === "summary") {
        return (
          contentStatus === "summary" &&
          documentDigest === null &&
          contentDigest === null &&
          scripts === "unknown" &&
          nestedSkills === "unknown" &&
          declaredData === null
        );
      }
      if (
        contentStatus !== "full" ||
        !previewMarkdown.trim() ||
        !documentDigest
      )
        return false;
      return coverage === "tree"
        ? sourceType === "skills_sh" &&
            contentDigest !== null &&
            scripts !== "unknown" &&
            nestedSkills !== "unknown"
        : contentDigest === null &&
            scripts !== "not_listed" &&
            nestedSkills !== "not_listed";
    }),
  );
export type SkillPreview = z.infer<typeof skillPreviewSchema>;

export const skillsShSearchSchema = z.strictObject({
  skills: z.array(
    z.strictObject({
      ...repositorySkill,
      source: z.literal("skills_sh"),
      compatibleApps: z.array(nativeTarget),
      installs: z.int().check(z.nonnegative()),
    }),
  ),
  totalCount: z.int().check(z.nonnegative()),
  query: z.string(),
});
export type SkillsShSearchResult = z.infer<typeof skillsShSearchSchema>;
