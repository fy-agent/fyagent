import { invoke } from "@tauri-apps/api/core";

import {
  extractRewriteErrorCode,
  parseNullableWorkbenchDraftSnapshotResult,
  parseSelectionRewriteReviewResult,
  parseSelectionRewriteSnapshotResult,
  parseWorkbenchDraftSnapshotResult,
  parseWorkbenchSourceResult,
  parseWorkbenchTaskCompletedResult,
  sanitizeSelectionConfirmRequest,
  sanitizeSelectionPrepareRequest,
  sanitizeSelectionReplaceRequest,
  sanitizeSelectionSaveRequest,
  sanitizeSelectionUndoRequest,
  sanitizeWorkbenchDraftSnapshot,
  sanitizeWorkbenchMetricRequest,
  sanitizeWorkbenchTaskSubmitRequest,
  type ConfirmRequest,
  type FirstUseDraftSnapshot,
  type ReplaceRequest,
  type RewriteError,
  type SaveRequest,
  type SelectionRequest,
  type UndoRequest,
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

export function createWorkbenchTaskPort(): WorkbenchTaskPort {
  return {
    getSource: async () => {
      let raw: unknown;
      try {
        raw = await invoke<unknown>("get_workbench_source");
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
        raw = await invoke<unknown>("submit_workbench_task", {
          request: sanitized.value,
        });
      } catch (error) {
        return rejectSafeError(error, "failed");
      }
      const parsed = parseWorkbenchTaskCompletedResult(raw);
      return parsed.ok ? parsed.value : rejectCode(parsed.error);
    },

    getDraft: async () => {
      let raw: unknown;
      try {
        raw = await invoke<unknown>("get_workbench_draft");
      } catch (error) {
        return rejectSafeError(error, "storage");
      }
      const parsed = parseNullableWorkbenchDraftSnapshotResult(raw);
      return parsed.ok ? parsed.value : rejectCode(parsed.error);
    },

    saveDraft: async (request: FirstUseDraftSnapshot) => {
      const sanitized = sanitizeWorkbenchDraftSnapshot(request);
      if (!sanitized.ok) {
        return rejectCode(sanitized.error);
      }
      let raw: unknown;
      try {
        raw = await invoke<unknown>("save_workbench_draft", {
          request: sanitized.value,
        });
      } catch (error) {
        return rejectSafeError(error, "storage");
      }
      const parsed = parseWorkbenchDraftSnapshotResult(raw);
      return parsed.ok ? parsed.value : rejectCode(parsed.error);
    },

    clearDraft: async () => {
      let raw: unknown;
      try {
        raw = await invoke<unknown>("clear_workbench_draft");
      } catch (error) {
        return rejectSafeError(error, "storage");
      }
      return raw === null ? null : rejectCode("storage");
    },

    recordMetric: async (request: WorkbenchRealTaskConfirmedMetricRequest) => {
      const sanitized = sanitizeWorkbenchMetricRequest(request);
      if (!sanitized.ok) {
        return rejectCode(sanitized.error);
      }
      let raw: unknown;
      try {
        raw = await invoke<unknown>("record_workbench_metric", {
          request: sanitized.value,
        });
      } catch (error) {
        return rejectSafeError(error, "failed");
      }
      return raw === null ? null : rejectCode("invalid_result");
    },

    selectionRewrite: {
      read: async () => {
        let raw: unknown;
        try {
          raw = await invoke<unknown>("get_selection_rewrite");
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
          raw = await invoke<unknown>("save_selection_rewrite", {
            request: sanitized.value,
          });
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
          raw = await invoke<unknown>("prepare_selection_rewrite", {
            request: sanitized.value,
          });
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
          raw = await invoke<unknown>("generate_selection_rewrite", {
            request: sanitized.value,
          });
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
          raw = await invoke<unknown>("replace_selection_rewrite", {
            request: sanitized.value,
          });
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
          raw = await invoke<unknown>("undo_selection_rewrite", {
            request: sanitized.value,
          });
        } catch (error) {
          return rejectSafeError(error, "storage");
        }
        const parsed = parseSelectionRewriteSnapshotResult(raw, "storage");
        return parsed.ok ? parsed.value : rejectCode(parsed.error);
      },
    },
  };
}
