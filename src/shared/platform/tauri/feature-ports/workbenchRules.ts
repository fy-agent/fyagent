import { invoke } from "@tauri-apps/api/core";

import { sanitizeWorkbenchMemoryScope } from "../../../features/workbench-memory";
import {
  expectedConfirmStatusForDecision,
  extractWorkbenchRulesErrorCode,
  parseWorkbenchRulesConfirmResult,
  parseWorkbenchRulesPreview,
  sanitizeWorkbenchRulesConfirmRequest,
  sanitizeWorkbenchRulesPreviewRequest,
  type WorkbenchRulesConfirmRequest,
  type WorkbenchRulesError,
  type WorkbenchRulesPort,
  type WorkbenchRulesPreviewRequest,
} from "../../../features/workbench-rules";

export type { WorkbenchRulesPort } from "../../../features/workbench-rules";

function rejectCode(code: WorkbenchRulesError): Promise<never> {
  return Promise.reject(code);
}

function rejectSafeError(
  error: unknown,
  fallback: WorkbenchRulesError,
): Promise<never> {
  return rejectCode(extractWorkbenchRulesErrorCode(error) ?? fallback);
}

export function createWorkbenchRulesPort(): WorkbenchRulesPort {
  return {
    preview: async (scope: string, request: WorkbenchRulesPreviewRequest) => {
      const sanitizedScope = sanitizeWorkbenchMemoryScope(scope);
      if (!sanitizedScope.ok) {
        return rejectCode(sanitizedScope.error);
      }
      const sanitizedRequest = sanitizeWorkbenchRulesPreviewRequest(request);
      if (!sanitizedRequest.ok) {
        return rejectCode(sanitizedRequest.error);
      }
      let raw: unknown;
      try {
        raw = await invoke<unknown>("preview_workbench_rules", {
          scope: sanitizedScope.value,
          request: sanitizedRequest.value,
        });
      } catch (error) {
        return rejectSafeError(error, "failed");
      }
      const parsed = parseWorkbenchRulesPreview(raw, {
        scope: sanitizedScope.value,
        itemId: sanitizedRequest.value.itemId,
        filename: sanitizedRequest.value.filename,
      });
      return parsed.ok ? parsed.value : rejectCode(parsed.error);
    },

    confirm: async (scope: string, request: WorkbenchRulesConfirmRequest) => {
      const sanitizedScope = sanitizeWorkbenchMemoryScope(scope);
      if (!sanitizedScope.ok) {
        return rejectCode(sanitizedScope.error);
      }
      const sanitizedRequest = sanitizeWorkbenchRulesConfirmRequest(request);
      if (!sanitizedRequest.ok) {
        return rejectCode(sanitizedRequest.error);
      }
      let raw: unknown;
      try {
        raw = await invoke<unknown>("confirm_workbench_rules", {
          scope: sanitizedScope.value,
          request: sanitizedRequest.value,
        });
      } catch (error) {
        return rejectSafeError(error, "pending_verification");
      }
      const parsed = parseWorkbenchRulesConfirmResult(raw, {
        scope: sanitizedScope.value,
        token: sanitizedRequest.value.token,
        expectedStatus: expectedConfirmStatusForDecision(
          sanitizedRequest.value.decision,
        ),
      });
      return parsed.ok ? parsed.value : rejectCode(parsed.error);
    },
  };
}
