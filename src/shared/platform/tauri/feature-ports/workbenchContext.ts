import { invoke } from "@tauri-apps/api/core";
import {
  contextId,
  contextView,
  inspectInput,
  type WorkbenchContextPort,
} from "../../../features/workbench-context";

export function createContextPort(): WorkbenchContextPort {
  return {
    async inspect(scope, request) {
      const input = inspectInput.safeParse(request);
      if (!contextId.safeParse(scope).success || !input.success)
        throw new Error("unsafe_input");
      const { toolIds, ...baseRequest } = input.data;
      const requestedToolIds = toolIds ?? [];
      const payload =
        requestedToolIds.length > 0
          ? { ...baseRequest, toolIds: requestedToolIds }
          : baseRequest;
      let raw: unknown;
      try {
        raw = await invoke<unknown>("inspect_workbench_context", {
          scope,
          request: payload,
        });
      } catch {
        throw new Error("unavailable");
      }
      const reply = contextView.safeParse(raw);
      if (!reply.success) throw new Error("invalid_result");
      const v = reply.data;
      const entries = new Map(v.memories.map((m) => [m.id, m]));
      const selectedToolIds = new Set(
        (v.availableTools ?? []).filter((t) => t.selected).map((t) => t.id),
      );
      if (
        v.sourceRevision !== input.data.sourceRevision ||
        entries.size !== v.memories.length ||
        input.data.excludedIds.some((id) => {
          const m = entries.get(id);
          return !m || m.required || m.selected;
        }) ||
        (requestedToolIds.length > 0 && v.availableTools === undefined) ||
        selectedToolIds.size !== requestedToolIds.length ||
        requestedToolIds.some((id) => !selectedToolIds.has(id)) ||
        (!v.blocked &&
          (v.tooLarge ||
            v.sensitive ||
            v.conflicts.length > 0 ||
            v.memories.some(
              (m) => (m.required && !m.selected) || (m.selected && m.sensitive),
            ))) ||
        (v.redactedPrompt !== null && !v.sensitive) ||
        v.memories.some((m) => m.required && m.scope !== "team")
      )
        throw new Error("stale");
      return v;
    },
  };
}
