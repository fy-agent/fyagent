import { invoke } from "@tauri-apps/api/core";

import {
  extractWorkbenchMethodsErrorCode,
  parseWorkbenchMethodDraftFromResult,
  parseWorkbenchMethodExportPreview,
  parseWorkbenchMethodExportResult,
  parseWorkbenchMethodPreview,
  parseWorkbenchMethodsSnapshot,
  sanitizeWorkbenchMethodChange,
  sanitizeWorkbenchMethodDraftFromResultRequest,
  sanitizeWorkbenchMethodExportPreviewRequest,
  sanitizeWorkbenchMethodExportRequest,
  sanitizeWorkbenchMethodPreviewRequest,
  sanitizeWorkbenchMethodsScope,
  type WorkbenchMethodChange,
  type WorkbenchMethodExportPreviewRequest,
  type WorkbenchMethodExportRequest,
  type WorkbenchMethodPreviewRequest,
  type WorkbenchMethodsError,
  type WorkbenchMethodsPort,
} from "../../../features/workbench-methods";

export type { WorkbenchMethodsPort } from "../../../features/workbench-methods";

function rejectCode(code: WorkbenchMethodsError): Promise<never> {
  return Promise.reject(code);
}

function rejectSafeError(
  error: unknown,
  fallback: WorkbenchMethodsError,
): Promise<never> {
  return rejectCode(extractWorkbenchMethodsErrorCode(error) ?? fallback);
}

export function createWorkbenchMethodsPort(): Required<WorkbenchMethodsPort> {
  return {
    read: async (scope: string) => {
      const sanitizedScope = sanitizeWorkbenchMethodsScope(scope);
      if (!sanitizedScope.ok) {
        return rejectCode(sanitizedScope.error);
      }
      let raw: unknown;
      try {
        raw = await invoke<unknown>("read_workbench_methods", {
          scope: sanitizedScope.value,
        });
      } catch (error) {
        return rejectSafeError(error, "storage");
      }
      const parsed = parseWorkbenchMethodsSnapshot(raw, sanitizedScope.value);
      return parsed.ok ? parsed.value : rejectCode(parsed.error);
    },

    update: async (scope: string, request: WorkbenchMethodChange) => {
      const sanitizedScope = sanitizeWorkbenchMethodsScope(scope);
      if (!sanitizedScope.ok) {
        return rejectCode(sanitizedScope.error);
      }
      const sanitizedRequest = sanitizeWorkbenchMethodChange(request);
      if (!sanitizedRequest.ok) {
        return rejectCode(sanitizedRequest.error);
      }
      let raw: unknown;
      try {
        raw = await invoke<unknown>("update_workbench_methods", {
          scope: sanitizedScope.value,
          request: sanitizedRequest.value,
        });
      } catch (error) {
        return rejectSafeError(error, "pending_verification");
      }
      const parsed = parseWorkbenchMethodsSnapshot(
        raw,
        sanitizedScope.value,
        sanitizedRequest.value,
      );
      return parsed.ok ? parsed.value : rejectCode(parsed.error);
    },

    preview: async (scope: string, request: WorkbenchMethodPreviewRequest) => {
      const sanitizedScope = sanitizeWorkbenchMethodsScope(scope);
      if (!sanitizedScope.ok) {
        return rejectCode(sanitizedScope.error);
      }
      const sanitizedRequest = sanitizeWorkbenchMethodPreviewRequest(request);
      if (!sanitizedRequest.ok) {
        return rejectCode(sanitizedRequest.error);
      }
      let raw: unknown;
      try {
        raw = await invoke<unknown>("preview_workbench_method", {
          scope: sanitizedScope.value,
          request: sanitizedRequest.value,
        });
      } catch (error) {
        return rejectSafeError(error, "unavailable");
      }
      const parsed = parseWorkbenchMethodPreview(
        raw,
        sanitizedScope.value,
        sanitizedRequest.value,
      );
      return parsed.ok ? parsed.value : rejectCode(parsed.error);
    },

    draftFromResult: async (scope: string, requestId: string) => {
      const sanitizedScope = sanitizeWorkbenchMethodsScope(scope);
      if (!sanitizedScope.ok) {
        return rejectCode(sanitizedScope.error);
      }
      const sanitizedRequest =
        sanitizeWorkbenchMethodDraftFromResultRequest(requestId);
      if (!sanitizedRequest.ok) {
        return rejectCode(sanitizedRequest.error);
      }
      let raw: unknown;
      try {
        raw = await invoke<unknown>("preview_workbench_method", {
          scope: sanitizedScope.value,
          request: sanitizedRequest.value,
        });
      } catch (error) {
        return rejectSafeError(error, "unavailable");
      }
      const parsed = parseWorkbenchMethodDraftFromResult(
        raw,
        sanitizedScope.value,
        sanitizedRequest.value.requestId,
      );
      return parsed.ok ? parsed.value : rejectCode(parsed.error);
    },

    previewExport: async (
      scope: string,
      request: WorkbenchMethodExportPreviewRequest,
    ) => {
      const sanitizedScope = sanitizeWorkbenchMethodsScope(scope);
      if (!sanitizedScope.ok) {
        return rejectCode(sanitizedScope.error);
      }
      const sanitizedRequest =
        sanitizeWorkbenchMethodExportPreviewRequest(request);
      if (!sanitizedRequest.ok) {
        return rejectCode(sanitizedRequest.error);
      }
      let raw: unknown;
      try {
        raw = await invoke<unknown>("preview_method_export", {
          scope: sanitizedScope.value,
          request: sanitizedRequest.value,
        });
      } catch (error) {
        return rejectSafeError(error, "failed");
      }
      const parsed = parseWorkbenchMethodExportPreview(
        raw,
        sanitizedScope.value,
        sanitizedRequest.value,
      );
      return parsed.ok ? parsed.value : rejectCode(parsed.error);
    },

    export: async (scope: string, request: WorkbenchMethodExportRequest) => {
      const sanitizedScope = sanitizeWorkbenchMethodsScope(scope);
      if (!sanitizedScope.ok) {
        return rejectCode(sanitizedScope.error);
      }
      const sanitizedRequest = sanitizeWorkbenchMethodExportRequest(request);
      if (!sanitizedRequest.ok) {
        return rejectCode(sanitizedRequest.error);
      }
      let raw: unknown;
      try {
        raw = await invoke<unknown>("export_workbench_method", {
          scope: sanitizedScope.value,
          request: sanitizedRequest.value,
        });
      } catch (error) {
        return rejectSafeError(error, "pending_verification");
      }
      const parsed = parseWorkbenchMethodExportResult(
        raw,
        sanitizedScope.value,
        sanitizedRequest.value,
      );
      return parsed.ok ? parsed.value : rejectCode(parsed.error);
    },

    import: async (scope: string) => {
      const sanitizedScope = sanitizeWorkbenchMethodsScope(scope);
      if (!sanitizedScope.ok) {
        return rejectCode(sanitizedScope.error);
      }
      let raw: unknown;
      try {
        raw = await invoke<unknown>("import_workbench_method", {
          scope: sanitizedScope.value,
        });
      } catch (error) {
        return rejectSafeError(error, "pending_verification");
      }
      if (raw === null) {
        return null;
      }
      const parsed = parseWorkbenchMethodsSnapshot(raw, sanitizedScope.value);
      return parsed.ok ? parsed.value : rejectCode(parsed.error);
    },
  };
}
