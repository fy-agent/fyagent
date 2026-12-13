import { invoke } from "@tauri-apps/api/core";

import type { AgentCatalogId } from "../../../features/directory";
import {
  StateDiagnosticsPortError,
  assertStateDiagnosticsTarget,
  classifyStateDiagnosticsError,
  parseStateDiagnosticsSnapshot,
  type StateDiagnosticsPort,
} from "../../../features/state-diagnostics";

export type { StateDiagnosticsPort } from "../../../features/state-diagnostics";

export function createStateDiagnosticsPort(): StateDiagnosticsPort {
  return {
    read: async (agentId: AgentCatalogId) => {
      const target = assertStateDiagnosticsTarget(agentId);
      let raw: unknown;
      try {
        raw = await invoke<unknown>("read_state_diagnostics", {
          agentId: target,
        });
      } catch (cause) {
        throw new StateDiagnosticsPortError(
          classifyStateDiagnosticsError(cause),
        );
      }
      return parseStateDiagnosticsSnapshot(raw, target);
    },
  };
}
