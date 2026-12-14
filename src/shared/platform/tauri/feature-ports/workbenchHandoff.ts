import { invoke } from "@tauri-apps/api/core";
import {
  currentApproval,
  handoffDraft,
  handoffError,
  handoffPreparation,
  handoffPreview,
  handoffRequest,
  handoffScope,
  matchesHandoff,
  matchesDraft,
  packetProblem,
  type WorkbenchHandoffPort,
} from "../../../features/workbench-handoff";

function nativeFailure(error: unknown) {
  // Do not retain native exception data in the renderer, even under cause.
  return new Error(handoffError(error) ?? "unavailable");
}

export function createWorkbenchHandoffPort(): WorkbenchHandoffPort {
  return {
    async preview(scope, request) {
      const parsed = handoffRequest.safeParse(request);
      if (!handoffScope.safeParse(scope).success || !parsed.success)
        throw new Error("invalid");
      const problem = packetProblem(parsed.data.input.packet);
      if (problem) throw new Error(problem);
      let raw: unknown;
      try {
        raw = await invoke<unknown>("preview_workbench_handoff", {
          scope,
          request: parsed.data,
        });
      } catch (error) {
        throw nativeFailure(error);
      }
      const result = handoffPreview.safeParse(raw);
      if (!result.success || !matchesHandoff(parsed.data, result.data))
        throw new Error("stale");
      if (!currentApproval(result.data)) throw new Error("expired");
      return result.data;
    },
    async prepare(scope, request) {
      const parsed = handoffPreparation.safeParse(request);
      if (!handoffScope.safeParse(scope).success || !parsed.success)
        throw new Error("invalid");
      if (!parsed.data.input.packet.goal.trim()) throw new Error("missingGoal");
      if (!parsed.data.input.packet.nextStep.trim())
        throw new Error("missingNextStep");
      const problem = packetProblem(parsed.data.input.packet);
      if (problem) throw new Error(problem);
      if (!currentApproval(parsed.data.approval)) throw new Error("expired");
      let raw: unknown;
      try {
        raw = await invoke<unknown>("prepare_workbench_handoff", {
          scope,
          request: parsed.data,
        });
      } catch (error) {
        throw nativeFailure(error);
      }
      const result = handoffDraft.safeParse(raw);
      if (!currentApproval(parsed.data.approval)) throw new Error("expired");
      if (
        !result.success ||
        !matchesDraft(parsed.data.input, result.data) ||
        (!result.data.manualPasteOnly && result.data.verifyBilling)
      )
        throw new Error("stale");
      return result.data;
    },
  };
}
