import { z } from "zod";
import { contextApproval, contextId } from "./workbench-context";

export const TEAM_STATES = [
  "none",
  "active",
  "expired",
  "revoked",
  "pending",
] as const;
export type TeamState = (typeof TEAM_STATES)[number];

export const TEAM_DRIFTS = ["none", "changed", "unknown"] as const;
export type TeamDrift = (typeof TEAM_DRIFTS)[number];

export const TEAM_BAN_KINDS = [
  "all",
  "app",
  "source",
  "tool",
  "external",
] as const;
export type TeamBanKind = (typeof TEAM_BAN_KINDS)[number];

export const WORKBENCH_TEAM_ERRORS = [
  "unsafe_input",
  "invalid_package",
  "invalid_signature",
  "fingerprint_mismatch",
  "expired",
  "rollback",
  "stale",
  "conflict",
  "not_found",
  "too_large",
  "unsafe_path",
  "permission_denied",
  "busy",
  "unavailable",
  "storage",
  "pending_verification",
  "invalid_result",
  "failed",
] as const;
export type WorkbenchTeamError = (typeof WORKBENCH_TEAM_ERRORS)[number];

export const teamIdSchema = contextId;
export const teamFingerprintSchema = contextApproval.shape.digest;

const safeText = (max: number) =>
  z
    .string()
    .min(1)
    .max(max)
    .refine((value) => value.trim().length > 0 && !value.includes("\u0000"));

export const teamRuleSchema = z.strictObject({
  id: teamIdSchema,
  key: safeText(160),
  text: safeText(8000),
  required: z.boolean(),
});

export const teamBanSchema = z
  .strictObject({
    kind: z.enum(TEAM_BAN_KINDS),
    target: safeText(256).nullable(),
    tool: safeText(256).nullable(),
  })
  .superRefine((ban, ctx) => {
    if (ban.kind === "all" && (ban.target !== null || ban.tool !== null)) {
      ctx.addIssue({ code: "custom", message: "invalid_ban" });
    } else if (
      (ban.kind === "app" || ban.kind === "source") &&
      (ban.target === null || ban.tool !== null)
    ) {
      ctx.addIssue({ code: "custom", message: "invalid_ban" });
    } else if (
      ban.kind === "tool" &&
      (ban.target === null || ban.tool === null)
    ) {
      ctx.addIssue({ code: "custom", message: "invalid_ban" });
    } else if (ban.kind === "external" && ban.tool !== null) {
      ctx.addIssue({ code: "custom", message: "invalid_ban" });
    }
  });

export const teamSchema = z
  .strictObject({
    scope: teamIdSchema,
    state: z.enum(TEAM_STATES),
    organizationId: teamIdSchema.nullable(),
    generation: z.int().nonnegative(),
    fingerprint: teamFingerprintSchema.nullable(),
    expiresAtMs: z.int().positive().nullable(),
    rules: z
      .array(teamRuleSchema)
      .refine(
        (items) => new Set(items.map((item) => item.id)).size === items.length,
      ),
    bans: z.array(teamBanSchema),
    drift: z.enum(TEAM_DRIFTS),
  })
  .superRefine((team, ctx) => {
    if (team.state === "none") {
      if (
        team.organizationId !== null ||
        team.generation !== 0 ||
        team.fingerprint !== null ||
        team.expiresAtMs !== null ||
        team.rules.length > 0 ||
        team.bans.length > 0
      ) {
        ctx.addIssue({ code: "custom", message: "invalid_empty_team" });
      }
      return;
    }
    if (team.state === "active") {
      if (
        team.organizationId === null ||
        team.generation < 1 ||
        team.fingerprint === null ||
        team.expiresAtMs === null
      ) {
        ctx.addIssue({ code: "custom", message: "invalid_active_team" });
      }
      return;
    }
    if (team.state === "expired" || team.state === "revoked") {
      if (
        team.organizationId === null ||
        team.generation < 1 ||
        team.fingerprint === null
      ) {
        ctx.addIssue({ code: "custom", message: "invalid_inactive_team" });
      }
      return;
    }
    const bound =
      team.organizationId !== null &&
      team.generation >= 1 &&
      team.fingerprint !== null;
    const empty =
      team.organizationId === null &&
      team.generation === 0 &&
      team.fingerprint === null &&
      team.expiresAtMs === null &&
      team.rules.length === 0;
    if (!bound && !empty) {
      ctx.addIssue({ code: "custom", message: "invalid_pending_team" });
    }
  });

export const teamPreviewSchema = z
  .strictObject({
    scope: teamIdSchema,
    token: teamIdSchema,
    firstTrust: z.boolean(),
    proposed: teamSchema,
  })
  .superRefine((preview, ctx) => {
    if (preview.proposed.scope !== preview.scope) {
      ctx.addIssue({ code: "custom", message: "scope_mismatch" });
    }
    if (
      preview.proposed.state !== "active" &&
      preview.proposed.state !== "revoked"
    ) {
      ctx.addIssue({ code: "custom", message: "invalid_proposed_state" });
    }
  });

const rawFingerprintSchema = z
  .string()
  .regex(/^[0-9a-fA-F]{64}$/)
  .transform((value) => value.toLowerCase());

export const teamAcceptRequestSchema = z.strictObject({
  token: teamIdSchema,
  fingerprint: rawFingerprintSchema,
});

export const teamRevokeRequestSchema = z.strictObject({
  organizationId: teamIdSchema,
  generation: z.int().positive(),
  explicitConsent: z.literal(true),
});

export type TeamRule = z.infer<typeof teamRuleSchema>;
export type TeamBan = z.infer<typeof teamBanSchema>;
export type Team = z.infer<typeof teamSchema>;
export type TeamPreview = z.infer<typeof teamPreviewSchema>;
export type TeamAcceptRequest = z.input<typeof teamAcceptRequestSchema>;
export type TeamRevokeRequest = z.infer<typeof teamRevokeRequestSchema>;

export interface WorkbenchTeamPort {
  read(scope: string): Promise<Team>;
  preview(scope: string): Promise<TeamPreview | null>;
  accept(scope: string, request: TeamAcceptRequest): Promise<Team>;
  revoke(scope: string, request: TeamRevokeRequest): Promise<Team>;
}

export function isTeamScope(value: unknown): value is string {
  return teamIdSchema.safeParse(value).success;
}

export function normalizeTeamFingerprint(raw: string): string | null {
  const candidate = raw.trim().toLowerCase();
  return teamFingerprintSchema.safeParse(candidate).success ? candidate : null;
}

export function parseTeam(raw: unknown, expectedScope: string): Team | null {
  const parsed = teamSchema.safeParse(raw);
  if (!parsed.success || parsed.data.scope !== expectedScope) {
    return null;
  }
  return parsed.data;
}

export function parseTeamPreview(
  raw: unknown,
  expectedScope: string,
): TeamPreview | null {
  const parsed = teamPreviewSchema.safeParse(raw);
  if (!parsed.success || parsed.data.scope !== expectedScope) {
    return null;
  }
  return parsed.data;
}

export function extractWorkbenchTeamErrorCode(
  error: unknown,
): WorkbenchTeamError | null {
  const match = (raw: string): WorkbenchTeamError | null => {
    const trimmed = raw.trim();
    return WORKBENCH_TEAM_ERRORS.find((code) => code === trimmed) ?? null;
  };
  if (typeof error === "string") return match(error);
  if (error instanceof Error) return match(error.message);
  if (typeof error === "object" && error !== null && !Array.isArray(error)) {
    const record = error as Record<string, unknown>;
    if (typeof record.code === "string") {
      const found = match(record.code);
      if (found) return found;
    }
    if (typeof record.message === "string") {
      return match(record.message);
    }
  }
  return null;
}
