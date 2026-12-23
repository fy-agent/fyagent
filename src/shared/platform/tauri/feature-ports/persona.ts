import { Channel, invoke } from "@tauri-apps/api/core";

import {
  PersonaPortError,
  extractPersonaErrorCode,
  parsePersonaCancelResult,
  parsePersonaProgress,
  parsePersonaReport,
  parsePersonaState,
  sanitizePersonaApplyRequest,
  sanitizePersonaPreviewRequest,
  sanitizePersonaReadRequest,
  sanitizePersonaSaveRequest,
  sanitizePersonaUndoRequest,
  type PersonaApplyRequest,
  type PersonaErrorCode,
  type PersonaPort,
  type PersonaPreviewRequest,
  type PersonaProgress,
  type PersonaReadRequest,
  type PersonaSaveRequest,
  type PersonaUndoRequest,
} from "../../../features/persona";

export type { PersonaPort } from "../../../features/persona";

function fail(code: PersonaErrorCode): never {
  throw new PersonaPortError(code);
}

function failNative(error: unknown, fallback: PersonaErrorCode): never {
  fail(extractPersonaErrorCode(error) ?? fallback);
}

export function createPersonaPort(): PersonaPort {
  return {
    read: async (request: PersonaReadRequest) => {
      const sanitized = sanitizePersonaReadRequest(request);
      if (!sanitized.ok) fail(sanitized.error);

      let raw: unknown;
      try {
        raw = await invoke<unknown>("persona_read", {
          request: sanitized.value,
        });
      } catch (error) {
        failNative(error, "storage");
      }

      const parsed = parsePersonaState(raw, sanitized.value.scope);
      if (!parsed.ok) fail(parsed.error);
      return parsed.value;
    },

    save: async (request: PersonaSaveRequest) => {
      const sanitized = sanitizePersonaSaveRequest(request);
      if (!sanitized.ok) fail(sanitized.error);

      let raw: unknown;
      try {
        raw = await invoke<unknown>("persona_save", {
          request: sanitized.value,
        });
      } catch (error) {
        failNative(error, "pending_verification");
      }

      const parsed = parsePersonaState(raw, sanitized.value.scope);
      if (!parsed.ok) fail(parsed.error);
      return parsed.value;
    },

    preview: async (request: PersonaPreviewRequest) => {
      const sanitized = sanitizePersonaPreviewRequest(request);
      if (!sanitized.ok) fail(sanitized.error);

      let raw: unknown;
      try {
        raw = await invoke<unknown>("persona_preview", {
          request: sanitized.value,
        });
      } catch (error) {
        failNative(error, "failed");
      }

      const parsed = parsePersonaReport(raw, {
        kind: "preview",
        scope: sanitized.value.scope,
        revision: sanitized.value.revision,
      });
      if (!parsed.ok) fail(parsed.error);
      return parsed.value;
    },

    apply: async (
      request: PersonaApplyRequest,
      onProgress?: (event: PersonaProgress) => void,
    ) => {
      const sanitized = sanitizePersonaApplyRequest(request);
      if (!sanitized.ok) fail(sanitized.error);
      if (onProgress !== undefined && typeof onProgress !== "function") {
        fail("unsafe_input");
      }

      let raw: unknown;
      let active = true;
      try {
        if (onProgress) {
          const channel = new Channel<unknown>((message: unknown) => {
            if (!active) return;
            const parsedEvent = parsePersonaProgress(message);
            if (!parsedEvent.ok) return;
            try {
              onProgress(parsedEvent.value);
            } catch {
              // Ignore listener errors so the native apply report still resolves.
            }
          });
          raw = await invoke<unknown>("persona_apply", {
            request: sanitized.value,
            onProgress: channel,
          });
        } else {
          raw = await invoke<unknown>("persona_apply", {
            request: sanitized.value,
          });
        }
      } catch (error) {
        failNative(error, "pending_verification");
      } finally {
        active = false;
      }

      const parsed = parsePersonaReport(raw, { kind: "apply" });
      if (!parsed.ok) fail(parsed.error);
      return parsed.value;
    },

    cancel: async (request: PersonaApplyRequest) => {
      const sanitized = sanitizePersonaApplyRequest(request);
      if (!sanitized.ok) fail(sanitized.error);

      let raw: unknown;
      try {
        raw = await invoke<unknown>("persona_cancel", {
          request: sanitized.value,
        });
      } catch (error) {
        failNative(error, "failed");
      }

      const parsed = parsePersonaCancelResult(raw);
      if (!parsed.ok) fail(parsed.error);
      return parsed.value;
    },

    undo: async (request: PersonaUndoRequest) => {
      const sanitized = sanitizePersonaUndoRequest(request);
      if (!sanitized.ok) fail(sanitized.error);

      let raw: unknown;
      try {
        raw = await invoke<unknown>("persona_undo", {
          request: sanitized.value,
        });
      } catch (error) {
        failNative(error, "pending_verification");
      }

      const parsed = parsePersonaReport(raw, {
        kind: "undo",
        scope: sanitized.value.scope,
        receipt: sanitized.value.receipt,
      });
      if (!parsed.ok) fail(parsed.error);
      return parsed.value;
    },
  };
}
