import { invoke } from "@tauri-apps/api/core";

import {
  extractWorkbenchTeamErrorCode,
  isTeamScope,
  parseTeam,
  parseTeamPreview,
  teamAcceptRequestSchema,
  teamRevokeRequestSchema,
  type TeamAcceptRequest,
  type TeamRevokeRequest,
  type WorkbenchTeamError,
  type WorkbenchTeamPort,
} from "../../../features/workbench-team";

export type { WorkbenchTeamPort } from "../../../features/workbench-team";

function fail(code: WorkbenchTeamError): never {
  throw new Error(code);
}

function failNative(error: unknown, fallback: WorkbenchTeamError): never {
  fail(extractWorkbenchTeamErrorCode(error) ?? fallback);
}

export function createWorkbenchTeamPort(): WorkbenchTeamPort {
  return {
    async read(scope: string) {
      if (!isTeamScope(scope)) fail("unsafe_input");
      let raw: unknown;
      try {
        raw = await invoke<unknown>("read_workbench_team", { scope });
      } catch (error) {
        failNative(error, "storage");
      }
      const team = parseTeam(raw, scope);
      if (!team) fail("invalid_result");
      return team;
    },

    async preview(scope: string) {
      if (!isTeamScope(scope)) fail("unsafe_input");
      let raw: unknown;
      try {
        raw = await invoke<unknown>("preview_team_package", { scope });
      } catch (error) {
        failNative(error, "unavailable");
      }
      if (raw === null) return null;
      const preview = parseTeamPreview(raw, scope);
      if (!preview) fail("invalid_result");
      return preview;
    },

    async accept(scope: string, request: TeamAcceptRequest) {
      if (!isTeamScope(scope)) fail("unsafe_input");
      const input = teamAcceptRequestSchema.safeParse(request);
      if (!input.success) fail("unsafe_input");
      let raw: unknown;
      try {
        raw = await invoke<unknown>("accept_team_package", {
          scope,
          request: input.data,
        });
      } catch (error) {
        failNative(error, "pending_verification");
      }
      const team = parseTeam(raw, scope);
      if (
        !team ||
        team.state === "none" ||
        team.fingerprint !== input.data.fingerprint
      ) {
        fail("invalid_result");
      }
      return team;
    },

    async revoke(scope: string, request: TeamRevokeRequest) {
      if (!isTeamScope(scope)) fail("unsafe_input");
      const input = teamRevokeRequestSchema.safeParse(request);
      if (!input.success) fail("unsafe_input");
      let raw: unknown;
      try {
        raw = await invoke<unknown>("revoke_workbench_team", {
          scope,
          request: input.data,
        });
      } catch (error) {
        failNative(error, "pending_verification");
      }
      const team = parseTeam(raw, scope);
      if (
        !team ||
        (team.state !== "revoked" && team.state !== "pending") ||
        team.organizationId !== input.data.organizationId ||
        team.generation < input.data.generation
      ) {
        fail("invalid_result");
      }
      return team;
    },
  };
}
