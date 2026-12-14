import { invoke } from "@tauri-apps/api/core";

import {
  assertToolCatalogProbeRequest,
  assertToolCatalogScope,
  assertToolCatalogServerId,
  parseCatalogDrift,
  parseToolCatalogResponse,
  type ToolCatalogPort,
  type ToolCatalogProbeRequest,
} from "../../../features/tool-catalog";

export function createToolCatalogPort(): ToolCatalogPort {
  return {
    readDrift: async (scope) => {
      const safeScope = assertToolCatalogScope(scope);
      return parseCatalogDrift(
        await invoke<unknown>("read_tool_catalog_drift", { scope: safeScope }),
        safeScope,
      );
    },
    read: async (scope, serverId) => {
      const safeScope = assertToolCatalogScope(scope);
      const safeServerId = assertToolCatalogServerId(serverId);
      return parseToolCatalogResponse(
        await invoke<unknown>("read_tool_catalog", {
          scope: safeScope,
          serverId: safeServerId,
        }),
        { scope: safeScope, serverId: safeServerId },
      );
    },
    probe: async (scope, request: ToolCatalogProbeRequest) => {
      const safeScope = assertToolCatalogScope(scope);
      const safeRequest = assertToolCatalogProbeRequest(request);
      return parseToolCatalogResponse(
        await invoke<unknown>("probe_tool_catalog", {
          scope: safeScope,
          request: safeRequest,
        }),
        { scope: safeScope, serverId: safeRequest.serverId },
      );
    },
  };
}
