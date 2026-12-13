import {
  PaletteImportPortError,
  type PaletteImportPort,
} from "../../features/palette-import";

const rejectUnavailable = async (): Promise<never> => {
  throw new PaletteImportPortError("unavailable");
};

export function createBrowserPaletteImportPort(): PaletteImportPort {
  return {
    isSupported: false,
    begin: rejectUnavailable,
    preview: rejectUnavailable,
    cancel: rejectUnavailable,
    apply: rejectUnavailable,
    getReceipts: rejectUnavailable,
  };
}
