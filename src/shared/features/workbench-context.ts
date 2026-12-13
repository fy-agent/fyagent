import { z } from "zod";

export const contextId = z
  .string()
  .regex(/^[\da-f]{8}-(?:[\da-f]{4}-){3}[\da-f]{12}$/);
const ids = z
  .array(contextId)
  .refine((values) => new Set(values).size === values.length);
const label = z.string().min(1).max(2048);
const keys = z
  .array(z.string().min(1).max(160))
  .refine((values) => new Set(values).size === values.length);
const digest = z.string().regex(/^[a-f0-9]{64}$/);
const decision = { excludedIds: ids, preferProject: keys };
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
export const contextView = z.strictObject({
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
});
export type ContextPreview = z.infer<typeof contextView>;
export type ContextRequest = z.infer<typeof inspectInput>;
export type ContextApproval = z.infer<typeof contextApproval>;
export interface WorkbenchContextPort {
  inspect(scope: string, request: ContextRequest): Promise<ContextPreview>;
}
