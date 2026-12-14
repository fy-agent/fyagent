import * as z from "zod/mini";
import type { AgentCatalogId } from "./directory";
import {
  containsSuspectedSensitiveContent,
  isLowercaseUuid,
} from "./workbench-memory";

export const HANDOFF_TARGETS = [
  "claude-code",
  "opencode",
  "codex",
  "omp",
] as const satisfies readonly AgentCatalogId[];
const target = z.enum(HANDOFF_TARGETS);
const gap = z.enum([
  "invalid",
  "tooLarge",
  "sensitive",
  "missingGoal",
  "missingNextStep",
  "missingRule",
  "ruleUnavailable",
  "ruleConflict",
  "artifactUnavailable",
  "billingUnclear",
  "expired",
  "stale",
]);
export type Gap = z.infer<typeof gap>;
export type HandoffTarget = z.infer<typeof target>;

export function handoffError(error: unknown): Gap | null {
  const code = gap.safeParse(error instanceof Error ? error.message : error);
  return code.success ? code.data : null;
}

export const handoffScope = z
  .string()
  .check(
    z.refine(
      (value) =>
        isLowercaseUuid(value) &&
        value !== "00000000-0000-0000-0000-000000000000",
    ),
  );
const key = z.string().check(z.regex(/^[a-zA-Z0-9._-]{1,128}$/));
const positive = z.int().check(z.positive());
const unique = (values: string[]) => new Set(values).size === values.length;
const text = z.string().check(z.maxLength(65_536));
const nonempty = z.string().check(
  z.maxLength(65_536),
  z.refine((value) => !!value.trim()),
);
const lines = z.array(nonempty).check(z.maxLength(64));
const packet = z.strictObject({
  goal: text,
  confirmedDecisions: lines,
  openQuestions: lines,
  touchedFiles: lines,
  nextStep: text,
});
const input = z.strictObject({
  packet,
  artifactIds: z.array(handoffScope).check(z.maxLength(64), z.refine(unique)),
  ruleIds: z.array(key).check(z.maxLength(64), z.refine(unique)),
});
const approvalFields = {
  contextManifestDigest: z.string().check(z.regex(/^[a-f0-9]{64}$/)),
  grantGeneration: positive,
  expiresAtMs: positive,
};
const approval = z.strictObject(approvalFields);
export const handoffRequest = z.strictObject({ targetAgent: target, input });
export const handoffPreparation = z.strictObject({
  targetAgent: target,
  input,
  approval,
});

// The native veto is authoritative. Also refuse to display unexpected raw
// turns, paths or credentials if a host returns a malformed response.
function portable(value: string) {
  // A numeric token count is a metric. Keep checking all other fields,
  // including any credential on the same line and non-numeric countToken.
  const checked = value.replace(
    /\bcountToken(?=["']?\s*[:=：]\s*\d+(?:$|[\s,，;；。}]))/giu,
    "count",
  );
  return (
    !containsSuspectedSensitiveContent(value) &&
    !/[\p{Cf}\p{Cs}]|(?:authorization|cookie|password|token|api[_-]?key|密钥|密码|令牌)["']?\s*[:=：]|(?:^|[\s"'<>])(?:assistant|user|system|用户|助手)\s*[:：>]|(?:role|messages|history|transcript)["']?\s*[:=：]/iu.test(
      checked,
    ) &&
    !/(?:^|[^a-z0-9_./-])(?:[a-z]:[\\/]|\\\S|~[\\/]|\.\.[\\/]|\/[^\s/])|\bfile:\/|%(?:2f|5c|2e)/iu.test(
      value,
    ) &&
    !/\p{Cc}/u.test(value.replace(/[\n\r\t]/g, ""))
  );
}
const utf8 = new TextEncoder();
export function packetProblem(value: HandoffPacket): Gap | null {
  const fields = [
    value.goal,
    value.nextStep,
    ...value.confirmedDecisions,
    ...value.openQuestions,
    ...value.touchedFiles,
  ];
  let remaining = 65_536;
  for (const field of fields) {
    remaining -= utf8.encode(field).length;
    if (remaining < 0) return "tooLarge";
    if (!portable(field)) return "sensitive";
  }
  return value.touchedFiles.every(
    (path) =>
      !/[\\:%?*|"<>]|\p{Cc}/u.test(path) &&
      path
        .split("/")
        .every(
          (part) =>
            !!part && part === part.trim() && part !== "." && part !== "..",
        ),
  )
    ? null
    : "invalid";
}

const safeText = nonempty.check(
  z.refine((value) => utf8.encode(value).length <= 65_536 && portable(value)),
);
const label = safeText.check(
  z.maxLength(2048),
  z.refine((s) => !/\p{Cc}/u.test(s)),
);
const reference = z.strictObject({
  id: handoffScope,
  title: label,
  selected: z.boolean(),
});
const rule = z.strictObject({
  id: key,
  scope: z.enum(["project", "personal", "team"]),
  text: safeText,
  required: z.boolean(),
  selected: z.boolean(),
});
export const handoffPreview = z.strictObject({
  ...approvalFields,
  packet,
  previousPacket: z.optional(
    packet.check(
      z.refine(
        (p) =>
          !!p.goal.trim() && !!p.nextStep.trim() && packetProblem(p) === null,
      ),
    ),
  ),
  sourceSessionRef: z.nullable(handoffScope),
  targetSeatRef: handoffScope,
  targetAgent: target,
  model: z.nullable(label),
  billingDisclosure: z.nullable(label),
  verifyBilling: z.boolean(),
  manualPasteOnly: z.boolean(),
  artifacts: z.array(reference),
  rules: z.array(rule),
  gaps: z.array(gap).check(z.refine(unique)),
});
export const handoffDraft = z.strictObject({
  content: safeText,
  manualPasteOnly: z.boolean(),
  verifyBilling: z.boolean(),
});
export type HandoffPacket = z.infer<typeof packet>;
export type Input = z.infer<typeof input>;
export type Approval = z.infer<typeof approval>;
export type Preview = z.infer<typeof handoffPreview>;
export type Draft = z.infer<typeof handoffDraft>;
export type HandoffRequest = z.infer<typeof handoffRequest>;
export type PrepareRequest = z.infer<typeof handoffPreparation>;
export interface WorkbenchHandoffPort {
  preview(scope: string, request: HandoffRequest): Promise<Preview>;
  prepare(scope: string, request: PrepareRequest): Promise<Draft>;
}

export function currentApproval(review: Approval) {
  const remaining = review.expiresAtMs - Date.now();
  return remaining > 0 && remaining <= 300_000;
}

// A blocked inspection can omit a revoked choice. It must never add one.
export function matchesHandoff(request: HandoffRequest, review: Preview) {
  const { input, targetAgent } = request;
  const blocked = review.gaps.length > 0;
  const sameLines = (a: string[], b: string[]) =>
    a.length === b.length && a.every((line, i) => line === b[i]);
  function matches(ids: string[], rows: { id: string; selected: boolean }[]) {
    const expected = new Set(ids);
    return (
      unique(rows.map((r) => r.id)) &&
      rows.every((row) => row.selected === expected.has(row.id)) &&
      (blocked || rows.filter((r) => r.selected).length === expected.size)
    );
  }
  return (
    review.targetAgent === targetAgent &&
    review.sourceSessionRef === null &&
    input.packet.goal === review.packet.goal &&
    input.packet.nextStep === review.packet.nextStep &&
    sameLines(
      input.packet.confirmedDecisions,
      review.packet.confirmedDecisions,
    ) &&
    sameLines(input.packet.openQuestions, review.packet.openQuestions) &&
    sameLines(input.packet.touchedFiles, review.packet.touchedFiles) &&
    review.verifyBilling === (review.model === null) &&
    review.verifyBilling === (review.billingDisclosure === null) &&
    (review.manualPasteOnly ||
      !review.verifyBilling ||
      review.gaps.includes("billingUnclear")) &&
    matches(input.artifactIds, review.artifacts) &&
    matches(input.ruleIds, review.rules) &&
    (blocked ||
      (!!input.packet.goal.trim() &&
        !!input.packet.nextStep.trim() &&
        review.rules.every((r) => !r.required || r.selected)))
  );
}

// Rust workbench/handoff/check.rs owns the draft. Validate its exact layout
// against the reviewed choices before exposing it; never synthesize a draft.
export function matchesDraft(input: Input, draft: Draft, review?: Preview) {
  const p = input.packet;
  const parts = ["目标\n" + p.goal];
  for (const [heading, values] of [
    ["已确认事项", p.confirmedDecisions],
    ["待解决的问题", p.openQuestions],
    ["涉及文件", p.touchedFiles],
  ] as const) {
    if (values.length) parts.push(heading + "\n" + values.join("\n"));
  }
  const final = "下一步\n" + p.nextStep;
  if (!review && (input.artifactIds.length || input.ruleIds.length)) {
    // The port has the opaque choices, but no authority to cache their text.
    return (
      draft.content.startsWith(parts.join("\n\n") + "\n\n") &&
      draft.content.endsWith("\n\n" + final) &&
      input.artifactIds.every((id) =>
        draft.content.includes("（" + id + "）"),
      ) &&
      (!input.ruleIds.length ||
        draft.content.includes("\n\n选定的规则与记忆\n"))
    );
  }
  if (review) {
    if (
      draft.manualPasteOnly !== review.manualPasteOnly ||
      draft.verifyBilling !== review.verifyBilling
    )
      return false;
    for (const item of review.artifacts)
      if (item.selected)
        parts.push("成果引用\n" + item.title + "（" + item.id + "）");
    for (const rule of review.rules)
      if (rule.selected) parts.push("选定的规则与记忆\n" + rule.text);
  }
  parts.push(final);
  return draft.content === parts.join("\n\n");
}
