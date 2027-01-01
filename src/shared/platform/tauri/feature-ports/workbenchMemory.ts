import { invoke } from "@tauri-apps/api/core";

import {
  extractWorkbenchMemoryErrorCode,
  parseWorkbenchMemorySnapshot,
  sanitizeWorkbenchMemoryScope,
  sanitizeWorkbenchMemoryUpdateRequest,
  type WorkbenchMemoryError,
  type WorkbenchMemoryPort,
  type WorkbenchMemoryUpdateRequest,
} from "../../../features/workbench-memory";

export type { WorkbenchMemoryPort } from "../../../features/workbench-memory";

function rejectCode(code: WorkbenchMemoryError): Promise<never> {
  return Promise.reject(code);
}

function rejectSafeError(
  error: unknown,
  fallback: WorkbenchMemoryError,
): Promise<never> {
  return rejectCode(extractWorkbenchMemoryErrorCode(error) ?? fallback);
}

export function createWorkbenchMemoryPort(): WorkbenchMemoryPort {
  return {
    read: async (scope: string) => {
      const sanitizedScope = sanitizeWorkbenchMemoryScope(scope);
      if (!sanitizedScope.ok) {
        return rejectCode(sanitizedScope.error);
      }
      let raw: unknown;
      try {
        raw = await invoke<unknown>("read_workbench_memory", {
          scope: sanitizedScope.value,
        });
      } catch (error) {
        return rejectSafeError(error, "storage");
      }
      const parsed = parseWorkbenchMemorySnapshot(raw, sanitizedScope.value, {
        requireRevision: false,
      });
      return parsed.ok ? parsed.value : rejectCode(parsed.error);
    },

    update: async (scope: string, request: WorkbenchMemoryUpdateRequest) => {
      const sanitizedScope = sanitizeWorkbenchMemoryScope(scope);
      if (!sanitizedScope.ok) {
        return rejectCode(sanitizedScope.error);
      }
      const sanitizedRequest = sanitizeWorkbenchMemoryUpdateRequest(request);
      if (!sanitizedRequest.ok) {
        return rejectCode(sanitizedRequest.error);
      }
      let raw: unknown;
      try {
        raw = await invoke<unknown>("update_workbench_memory", {
          scope: sanitizedScope.value,
          request: sanitizedRequest.value,
        });
      } catch (error) {
        return rejectSafeError(error, "pending_verification");
      }
      const parsed = parseWorkbenchMemorySnapshot(raw, sanitizedScope.value, {
        requireRevision: true,
        update: sanitizedRequest.value,
      });
      return parsed.ok ? parsed.value : rejectCode(parsed.error);
    },
  };
}
