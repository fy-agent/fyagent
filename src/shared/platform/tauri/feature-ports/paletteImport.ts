import { invoke } from "@tauri-apps/api/core";

import {
  PaletteImportPortError,
  isPlainPaletteImportRecord,
  paletteImportApplyRequestSchema,
  paletteImportCancelResultSchema,
  paletteImportTicketRequestSchema,
  parsePaletteImportApplyResult,
  parsePaletteImportPreview,
  parsePaletteImportReceipts,
  parsePaletteImportTicket,
  type PaletteImportApplyRequest,
  type PaletteImportPort,
} from "../../../features/palette-import";

export type { PaletteImportPort } from "../../../features/palette-import";

export function createPaletteImportPort(): PaletteImportPort {
  return {
    isSupported: true,

    begin: async () => {
      let raw: unknown;
      try {
        raw = await invoke<unknown>("begin_palette_import");
      } catch {
        throw new PaletteImportPortError("rejected");
      }
      const ticket = parsePaletteImportTicket(raw);
      if (ticket === null) {
        throw new PaletteImportPortError("invalid_result");
      }
      return ticket;
    },

    preview: async (ticket: string) => {
      const request = paletteImportTicketRequestSchema.safeParse({ ticket });
      if (!request.success) {
        throw new PaletteImportPortError("invalid_input");
      }
      let raw: unknown;
      try {
        raw = await invoke<unknown>("preview_palette_import", request.data);
      } catch {
        throw new PaletteImportPortError("rejected");
      }
      const parsed = parsePaletteImportPreview(raw, request.data.ticket);
      if (!parsed.ok) {
        throw new PaletteImportPortError(parsed.error);
      }
      return parsed.value;
    },

    cancel: async (ticket: string) => {
      const request = paletteImportTicketRequestSchema.safeParse({ ticket });
      if (!request.success) {
        throw new PaletteImportPortError("invalid_input");
      }
      let raw: unknown;
      try {
        raw = await invoke<unknown>("cancel_palette_import", request.data);
      } catch {
        throw new PaletteImportPortError("unavailable");
      }
      const parsed = paletteImportCancelResultSchema.safeParse(raw);
      if (!parsed.success) {
        throw new PaletteImportPortError("invalid_result");
      }
      return parsed.data;
    },

    apply: async (request: PaletteImportApplyRequest) => {
      if (!isPlainPaletteImportRecord(request)) {
        throw new PaletteImportPortError("invalid_input");
      }
      const parsedRequest = paletteImportApplyRequestSchema.safeParse(request);
      if (!parsedRequest.success) {
        throw new PaletteImportPortError("invalid_input");
      }
      let raw: unknown;
      try {
        raw = await invoke<unknown>("apply_palette_import", parsedRequest.data);
      } catch {
        throw new PaletteImportPortError("disconnected");
      }
      const parsed = parsePaletteImportApplyResult(
        raw,
        parsedRequest.data.orderId,
      );
      if (parsed === null) {
        throw new PaletteImportPortError("invalid_result");
      }
      return parsed;
    },

    getReceipts: async () => {
      let raw: unknown;
      try {
        raw = await invoke<unknown>("get_palette_receipt");
      } catch {
        throw new PaletteImportPortError("unavailable");
      }
      const parsed = parsePaletteImportReceipts(raw);
      if (parsed === null) {
        throw new PaletteImportPortError("invalid_result");
      }
      return parsed;
    },
  };
}
