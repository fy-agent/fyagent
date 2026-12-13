import { z } from "zod";

export const contextId = z
  .string()
  .regex(/^[\da-f]{8}-(?:[\da-f]{4}-){3}[\da-f]{12}$/);
const ids = z
  .array(contextId)
  .refine((values) => new Set(values).size === values.length);
const toolIds = z
  .array(contextId)
  .max(32)
  .refine((values) => new Set(values).size === values.length)
  .optional();
const label = z.string().min(1).max(2048);
const keys = z
  .array(z.string().min(1).max(160))
  .refine((values) => new Set(values).size === values.length);
const digest = z.string().regex(/^[a-f0-9]{64}$/);
const utf8 = new TextEncoder();
const serverId = z
  .string()
  .min(1)
  .max(512)
  .refine((value) => value.trim() === value && !/\p{Cc}/u.test(value));
const toolName = z.string().regex(/^[A-Za-z0-9_.-]{1,128}$/);

function isValidToolSchema(value: string): boolean {
  if (value.length === 0 || utf8.encode(value).byteLength > 8192) {
    return false;
  }
  try {
    JSON.parse(value);
    return true;
  } catch {
    return false;
  }
}

const availableTool = z
  .strictObject({
    id: contextId,
    serverId,
    toolName,
    estimatedTokens: z.int().positive(),
    expiresAt: z.int().positive(),
    selected: z.boolean(),
    schema: z.string().nullable(),
  })
  .superRefine((tool, ctx) => {
    if (!tool.selected) {
      if (tool.schema !== null) {
        ctx.addIssue({ code: "custom", message: "unselected_tool_schema" });
      }
      return;
    }
    if (tool.schema === null || !isValidToolSchema(tool.schema)) {
      ctx.addIssue({ code: "custom", message: "invalid_tool_schema" });
    }
  });

const toolBudget = z.strictObject({
  estimatedTokens: z.int().positive(),
  limit: z.int().positive(),
  status: z.enum(["within", "warning", "requires_confirmation"]),
});

const decision = { excludedIds: ids, preferProject: keys, toolIds };
export const contextApproval = z.strictObject({
  digest,
  ...decision,
  runToken: contextId.optional(),
});
export const inspectInput = z.strictObject({
  sourceRevision: label,
  promptText: z.string().min(1).max(65536),
  ...decision,
});
export const contextView = z
  .strictObject({
    digest,
    agentId: z.literal("codex"),
    sourceRevision: label,
    modelLabel: label,
    billingDisclosure: label,
    estimatedTokens: z.int().nonnegative(),
    toolTokens: z.int().nonnegative(),
    conflicts: keys,
    sensitive: z.boolean(),
    redactedPrompt: z.string().max(65536).nullable(),
    blocked: z.boolean(),
    tooLarge: z.boolean().optional(),
    memories: z.array(
      z.strictObject({
        id: contextId,
        version: z.int().positive(),
        text: z.string().min(1).max(8000),
        scope: z.enum(["project", "personal", "team"]),
        ruleKey: z.string().min(1).max(160).nullable(),
        required: z.boolean(),
        selected: z.boolean(),
        sensitive: z.boolean(),
      }),
    ),
    availableTools: z.array(availableTool).optional(),
    toolBudget: toolBudget.optional(),
  })
  .superRefine((view, ctx) => {
    if (view.availableTools === undefined) {
      if (view.toolTokens !== 0) {
        ctx.addIssue({ code: "custom", message: "tool_tokens_mismatch" });
      }
      if (view.toolBudget !== undefined) {
        ctx.addIssue({ code: "custom", message: "unexpected_tool_budget" });
      }
      return;
    }
    const seenIds = new Set<string>();
    const seenKeys = new Set<string>();
    let selectedCount = 0;
    let selectedTokens = 0n;
    for (const tool of view.availableTools) {
      const key = `${tool.serverId}\u0000${tool.toolName}`;
      if (seenIds.has(tool.id) || seenKeys.has(key)) {
        ctx.addIssue({ code: "custom", message: "duplicate_tool" });
        return;
      }
      seenIds.add(tool.id);
      seenKeys.add(key);
      if (tool.selected) {
        selectedCount += 1;
        selectedTokens += BigInt(tool.estimatedTokens);
      }
    }
    if (BigInt(view.toolTokens) !== selectedTokens) {
      ctx.addIssue({ code: "custom", message: "tool_tokens_mismatch" });
    }
    if (view.toolBudget === undefined) {
      return;
    }
    if (selectedCount === 0) {
      ctx.addIssue({ code: "custom", message: "unexpected_tool_budget" });
      return;
    }
    if (
      view.toolBudget.estimatedTokens !== view.toolTokens ||
      BigInt(view.toolBudget.estimatedTokens) !== selectedTokens
    ) {
      ctx.addIssue({ code: "custom", message: "tool_budget_mismatch" });
    }
    const estimated = BigInt(view.toolBudget.estimatedTokens);
    const limit = BigInt(view.toolBudget.limit);
    const expectedStatus =
      estimated >= limit
        ? "requires_confirmation"
        : estimated * 5n >= limit * 4n
          ? "warning"
          : "within";
    if (view.toolBudget.status !== expectedStatus) {
      ctx.addIssue({ code: "custom", message: "tool_budget_status_mismatch" });
    }
    if (expectedStatus === "requires_confirmation" && !view.blocked) {
      ctx.addIssue({
        code: "custom",
        message: "tool_budget_requires_blocked",
      });
    }
  });
export type ContextPreview = z.infer<typeof contextView>;
export type ContextRequest = z.infer<typeof inspectInput>;
export type ContextApproval = z.infer<typeof contextApproval>;
export interface WorkbenchContextPort {
  inspect(scope: string, request: ContextRequest): Promise<ContextPreview>;
}
