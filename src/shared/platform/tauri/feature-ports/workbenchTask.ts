import { invoke } from "@tauri-apps/api/core";

import {
  extractRewriteErrorCode,
  isValidUuid,
  parseNullableWorkbenchTaskCompletedResult,
  parseSelectionRewriteReviewResult,
  parseSelectionRewriteSnapshotResult,
  parseWorkbenchDraftClearResult,
  parseWorkbenchDraftRecordResult,
  parseWorkbenchDraftSaveResult,
  parseWorkbenchFirstUseSampleResult,
  parseWorkbenchReviewAcknowledgeResult,
  parseWorkbenchReviewResult,
  parseWorkbenchSourceResult,
  parseWorkbenchTaskCompletedResult,
  sanitizeSelectionConfirmRequest,
  sanitizeSelectionPrepareRequest,
  sanitizeSelectionReplaceRequest,
  sanitizeSelectionSaveRequest,
  sanitizeSelectionUndoRequest,
  sanitizeWorkbenchDraftClearRequest,
  sanitizeWorkbenchDraftSaveRequest,
  sanitizeWorkbenchFirstUseObservationRequest,
  sanitizeWorkbenchMetricRequest,
  sanitizeWorkbenchReviewAcknowledgeRequest,
  sanitizeWorkbenchTaskLookupRequest,
  sanitizeWorkbenchTaskSubmitRequest,
  type ConfirmRequest,
  type ReplaceRequest,
  type RewriteError,
  type SaveRequest,
  type SelectionRequest,
  type UndoRequest,
  type WorkbenchDraftClearRequest,
  type WorkbenchDraftSaveRequest,
  type WorkbenchFirstUseObservationRequest,
  type WorkbenchRealTaskConfirmedMetricRequest,
  type WorkbenchTaskPort,
  type WorkbenchTaskSubmitRequest,
} from "../../../features/workbench-task";

function rejectSafeError(
  error: unknown,
  fallback: RewriteError,
): Promise<never> {
  return Promise.reject(extractRewriteErrorCode(error) ?? fallback);
}

function rejectCode(code: RewriteError): Promise<never> {
  return Promise.reject(code);
}

function normalizeProjectScope(scope: string): string {
  if (!isValidUuid(scope)) {
    throw new Error("unsafe_input");
  }
  return scope;
}

export function createWorkbenchTaskPort(scope?: string): WorkbenchTaskPort {
  const boundScope =
    scope === undefined ? undefined : normalizeProjectScope(scope);

  return {
    isProjectBound: boundScope !== undefined,

    getSource: async () => {
      let raw: unknown;
      try {
        raw = boundScope
          ? await invoke<unknown>("get_workbench_source", { scope: boundScope })
          : await invoke<unknown>("get_workbench_source");
      } catch (error) {
        return rejectSafeError(error, "unavailable");
      }
      const parsed = parseWorkbenchSourceResult(raw);
      return parsed.ok ? parsed.value : rejectCode(parsed.error);
    },

    submitTask: async (request: WorkbenchTaskSubmitRequest) => {
      const sanitized = sanitizeWorkbenchTaskSubmitRequest(request);
      if (!sanitized.ok) {
        return rejectCode(sanitized.error);
      }
      let raw: unknown;
      try {
        raw = await invoke<unknown>(
          "submit_workbench_task",
          boundScope
            ? { scope: boundScope, request: sanitized.value }
            : { request: sanitized.value },
        );
      } catch (error) {
        return rejectSafeError(error, "pending_verification");
      }
      const parsed = parseWorkbenchTaskCompletedResult(raw);
      return parsed.ok ? parsed.value : rejectCode(parsed.error);
    },

    lookupResult: async (requestId: string) => {
      const sanitized = sanitizeWorkbenchTaskLookupRequest(requestId);
      if (!sanitized.ok) {
        return rejectCode(sanitized.error);
      }
      let raw: unknown;
      try {
        raw = await invoke<unknown>(
          "get_workbench_result",
          boundScope
            ? { scope: boundScope, request: sanitized.value }
            : { request: sanitized.value },
        );
      } catch (error) {
        return rejectSafeError(error, "failed");
      }
      const parsed = parseNullableWorkbenchTaskCompletedResult(raw);
      return parsed.ok ? parsed.value : rejectCode(parsed.error);
    },

    readReview: async () => {
      let raw: unknown;
      try {
        raw = boundScope
          ? await invoke<unknown>("read_workbench_review", {
              scope: boundScope,
            })
          : await invoke<unknown>("read_workbench_review");
      } catch (error) {
        return rejectSafeError(error, "storage");
      }
      const parsed = parseWorkbenchReviewResult(raw);
      return parsed.ok ? parsed.value : rejectCode(parsed.error);
    },

    acknowledgeReview: async (requestId: string) => {
      const sanitized = sanitizeWorkbenchReviewAcknowledgeRequest(requestId);
      if (!sanitized.ok) {
        return rejectCode(sanitized.error);
      }
      let raw: unknown;
      try {
        raw = await invoke<unknown>(
          "acknowledge_workbench_review",
          boundScope
            ? { scope: boundScope, request: sanitized.value }
            : { request: sanitized.value },
        );
      } catch (error) {
        return rejectSafeError(error, "storage");
      }
      const parsed = parseWorkbenchReviewAcknowledgeResult(
        raw,
        sanitized.value.requestId,
      );
      return parsed.ok ? undefined : rejectCode(parsed.error);
    },

    getDraft: async () => {
      let raw: unknown;
      try {
        raw = boundScope
          ? await invoke<unknown>("get_workbench_draft", { scope: boundScope })
          : await invoke<unknown>("get_workbench_draft");
      } catch (error) {
        return rejectSafeError(error, "storage");
      }
      const parsed = parseWorkbenchDraftRecordResult(raw);
      return parsed.ok ? parsed.value : rejectCode(parsed.error);
    },

    saveDraft: async (request: WorkbenchDraftSaveRequest) => {
      const sanitized = sanitizeWorkbenchDraftSaveRequest(request);
      if (!sanitized.ok) {
        return rejectCode(sanitized.error);
      }
      let raw: unknown;
      try {
        raw = await invoke<unknown>(
          "save_workbench_draft",
          boundScope
            ? { scope: boundScope, request: sanitized.value }
            : { request: sanitized.value },
        );
      } catch (error) {
        return rejectSafeError(error, "storage");
      }
      const parsed = parseWorkbenchDraftSaveResult(raw);
      return parsed.ok ? parsed.value : rejectCode(parsed.error);
    },

    clearDraft: async (request: WorkbenchDraftClearRequest) => {
      const sanitized = sanitizeWorkbenchDraftClearRequest(request);
      if (!sanitized.ok) {
        return rejectCode(sanitized.error);
      }
      let raw: unknown;
      try {
        raw = await invoke<unknown>(
          "clear_workbench_draft",
          boundScope
            ? { scope: boundScope, request: sanitized.value }
            : { request: sanitized.value },
        );
      } catch (error) {
        return rejectSafeError(error, "storage");
      }
      const parsed = parseWorkbenchDraftClearResult(raw);
      return parsed.ok ? parsed.value : rejectCode(parsed.error);
    },

    recordMetric: async (request: WorkbenchRealTaskConfirmedMetricRequest) => {
      const sanitized = sanitizeWorkbenchMetricRequest(request);
      if (!sanitized.ok) {
        return rejectCode(sanitized.error);
      }
      let raw: unknown;
      try {
        raw = await invoke<unknown>(
          "record_workbench_metric",
          boundScope
            ? { scope: boundScope, request: sanitized.value }
            : { request: sanitized.value },
        );
      } catch (error) {
        return rejectSafeError(error, "failed");
      }
      return raw === null ? null : rejectCode("invalid_result");
    },

    observeFirstUse: async (request: WorkbenchFirstUseObservationRequest) => {
      if (!boundScope || !isValidUuid(boundScope)) {
        return rejectCode("unsafe_input");
      }
      const sanitized = sanitizeWorkbenchFirstUseObservationRequest(request);
      if (!sanitized.ok) {
        return rejectCode(sanitized.error);
      }
      let raw: unknown;
      try {
        raw = await invoke<unknown>("observe_workbench_first_use", {
          scope: boundScope,
          request: sanitized.value,
        });
      } catch (error) {
        return rejectSafeError(error, "storage");
      }
      return raw === null ? null : rejectCode("invalid_result");
    },

    readFirstUseSample: async () => {
      if (!boundScope || !isValidUuid(boundScope)) {
        return rejectCode("unsafe_input");
      }
      let raw: unknown;
      try {
        raw = await invoke<unknown>("read_workbench_first_use_sample", {
          scope: boundScope,
        });
      } catch (error) {
        return rejectSafeError(error, "storage");
      }
      const parsed = parseWorkbenchFirstUseSampleResult(raw);
      return parsed.ok ? parsed.value : rejectCode(parsed.error);
    },

    selectionRewrite: {
      read: async () => {
        let raw: unknown;
        try {
          raw = boundScope
            ? await invoke<unknown>("get_selection_rewrite", {
                scope: boundScope,
              })
            : await invoke<unknown>("get_selection_rewrite");
        } catch (error) {
          return rejectSafeError(error, "storage");
        }
        const parsed = parseSelectionRewriteSnapshotResult(raw, "storage");
        return parsed.ok ? parsed.value : rejectCode(parsed.error);
      },

      save: async (request: SaveRequest) => {
        const sanitized = sanitizeSelectionSaveRequest(request);
        if (!sanitized.ok) {
          return rejectCode(sanitized.error);
        }
        let raw: unknown;
        try {
          raw = await invoke<unknown>(
            "save_selection_rewrite",
            boundScope
              ? { scope: boundScope, request: sanitized.value }
              : { request: sanitized.value },
          );
        } catch (error) {
          return rejectSafeError(error, "storage");
        }
        const parsed = parseSelectionRewriteSnapshotResult(raw, "storage");
        return parsed.ok ? parsed.value : rejectCode(parsed.error);
      },

      prepare: async (request: SelectionRequest) => {
        const sanitized = sanitizeSelectionPrepareRequest(request);
        if (!sanitized.ok) {
          return rejectCode(sanitized.error);
        }
        let raw: unknown;
        try {
          raw = await invoke<unknown>(
            "prepare_selection_rewrite",
            boundScope
              ? { scope: boundScope, request: sanitized.value }
              : { request: sanitized.value },
          );
        } catch (error) {
          return rejectSafeError(error, "failed");
        }
        const parsed = parseSelectionRewriteReviewResult(raw);
        return parsed.ok ? parsed.value : rejectCode(parsed.error);
      },

      generate: async (request: ConfirmRequest) => {
        const sanitized = sanitizeSelectionConfirmRequest(request);
        if (!sanitized.ok) {
          return rejectCode(sanitized.error);
        }
        let raw: unknown;
        try {
          raw = await invoke<unknown>(
            "generate_selection_rewrite",
            boundScope
              ? { scope: boundScope, request: sanitized.value }
              : { request: sanitized.value },
          );
        } catch (error) {
          return rejectSafeError(error, "failed");
        }
        const parsed = parseSelectionRewriteSnapshotResult(
          raw,
          "invalid_result",
        );
        return parsed.ok ? parsed.value : rejectCode(parsed.error);
      },

      replace: async (request: ReplaceRequest) => {
        const sanitized = sanitizeSelectionReplaceRequest(request);
        if (!sanitized.ok) {
          return rejectCode(sanitized.error);
        }
        let raw: unknown;
        try {
          raw = await invoke<unknown>(
            "replace_selection_rewrite",
            boundScope
              ? { scope: boundScope, request: sanitized.value }
              : { request: sanitized.value },
          );
        } catch (error) {
          return rejectSafeError(error, "storage");
        }
        const parsed = parseSelectionRewriteSnapshotResult(raw, "storage");
        return parsed.ok ? parsed.value : rejectCode(parsed.error);
      },

      undo: async (request: UndoRequest) => {
        const sanitized = sanitizeSelectionUndoRequest(request);
        if (!sanitized.ok) {
          return rejectCode(sanitized.error);
        }
        let raw: unknown;
        try {
          raw = await invoke<unknown>(
            "undo_selection_rewrite",
            boundScope
              ? { scope: boundScope, request: sanitized.value }
              : { request: sanitized.value },
          );
        } catch (error) {
          return rejectSafeError(error, "storage");
        }
        const parsed = parseSelectionRewriteSnapshotResult(raw, "storage");
        return parsed.ok ? parsed.value : rejectCode(parsed.error);
      },
    },

    forProject: (projectScope: string) =>
      createWorkbenchTaskPort(normalizeProjectScope(projectScope)),
  };
}
