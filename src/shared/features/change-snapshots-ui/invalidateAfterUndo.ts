import type { QueryClient } from "@tanstack/react-query";
import type { ChangeSnapshotSummary } from "../change-snapshots";
import { queryReadKeys } from "../queryReads";
import { PROMPT_APP_IDS } from "../types";

const HISTORY_KEY = ["fyagent", "change-snapshots"] as const;
const UNDO_INVALIDATION_KEYS: ReadonlyArray<readonly string[]> = [
  HISTORY_KEY,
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
  ["fyagent", "config-pack"],
  ["fyagent", "usage-quota"],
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
  restored: Pick<ChangeSnapshotSummary, "actionType" | "apps">,
): Promise<void> {
  undoEpoch += 1;
  for (const listener of undoListeners) listener();
  const isPrompt = ["prompt.upsert", "prompt.delete", "prompt.enable"].includes(
    restored.actionType,
  );
  const keys = isPrompt
    ? [
        HISTORY_KEY,
        ...PROMPT_APP_IDS.filter((app) => restored.apps.includes(app)).flatMap(
          (app) => [
            queryReadKeys.prompts(app),
            queryReadKeys.promptLiveFile(app),
          ],
        ),
      ]
    : UNDO_INVALIDATION_KEYS;
  await Promise.all(
    keys.map((queryKey) => queryClient.invalidateQueries({ queryKey })),
  );
}
