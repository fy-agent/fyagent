import type { QueryClient } from "@tanstack/react-query";

const UNDO_INVALIDATION_KEYS: ReadonlyArray<readonly string[]> = [
  ["fyagent", "change-snapshots"],
  ["fyagent", "providers"],
  ["fyagent", "provider-mode"],
  ["fyagent", "provider-stack"],
  ["fyagent", "provider-list"],
  ["fyagent", "codex", "reload-status"],
  ["fyagent", "workbuddy"],
  ["fyagent", "opencode"],
  ["fyagent", "omp"],
  ["fyagent", "models"],
  ["fyagent", "skills"],
  ["fyagent", "mcp"],
  ["fyagent", "agents"],
  ["fyagent", "managed-auth"],
  ["fyagent", "change-plans"],
  ["fyagent", "settings"],
  ["fyagent", "first-use-guide"],
];

let undoEpoch = 0;
const undoListeners = new Set<() => void>();

export function subscribeUndoEpoch(listener: () => void): () => void {
  undoListeners.add(listener);
  return () => {
    undoListeners.delete(listener);
  };
}

export function getUndoEpochSnapshot(): number {
  return undoEpoch;
}

export async function invalidateAfterSnapshotUndo(
  queryClient: QueryClient,
): Promise<void> {
  undoEpoch += 1;
  for (const listener of undoListeners) listener();
  await Promise.all(
    UNDO_INVALIDATION_KEYS.map((queryKey) =>
      queryClient.invalidateQueries({ queryKey }),
    ),
  );
}
