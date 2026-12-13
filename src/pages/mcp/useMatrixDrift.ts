import { useEffect, useRef, useState } from "react";

import { useActiveProject } from "../../shared/features/active-project";
import type { McpServer } from "../../shared/features/types";
import { usePersistentVisibility } from "../../shared/ui/PersistentSurface";

type MatrixDriftStatus = "current" | "changed" | "unknown";
type MatrixDriftMap = ReadonlyMap<string, MatrixDriftStatus>;

const EMPTY_DRIFT: MatrixDriftMap = new Map();

interface DriftState {
  readonly scope: string | null;
  readonly projectId: string | null;
  readonly revision: readonly McpServer[];
  readonly epoch: number;
  readonly drift: MatrixDriftMap;
}

export function useMatrixDrift(
  active: boolean,
  revision: readonly McpServer[],
  read: (
    scope: string,
  ) => Promise<ReadonlyMap<string, "current" | "changed" | "unknown">>,
): ReadonlyMap<string, "current" | "changed" | "unknown"> {
  const visible = usePersistentVisibility() && active;
  const project = useActiveProject(visible);
  const scope =
    visible &&
    !project.isError &&
    typeof project.data?.scope === "string" &&
    project.data.scope.length > 0
      ? project.data.scope
      : null;
  const projectId = scope !== null ? (project.data?.id ?? null) : null;

  const [state, setState] = useState<DriftState>(() => ({
    scope,
    projectId,
    revision,
    epoch: 0,
    drift: EMPTY_DRIFT,
  }));

  if (
    state.scope !== scope ||
    state.projectId !== projectId ||
    state.revision !== revision
  ) {
    setState({
      scope,
      projectId,
      revision,
      epoch: state.epoch + 1,
      drift: EMPTY_DRIFT,
    });
  }

  const readRef = useRef(read);
  useEffect(() => {
    readRef.current = read;
  }, [read]);

  useEffect(() => {
    const activeScope = state.scope;
    const activeProjectId = state.projectId;
    const activeRevision = state.revision;
    const activeEpoch = state.epoch;
    if (activeScope === null) return;

    let cancelled = false;

    const run = async () => {
      try {
        const next = await readRef.current(activeScope);
        if (cancelled) return;
        const resolved: MatrixDriftMap =
          next.size === 0 ? EMPTY_DRIFT : new Map(next);
        setState((prev) => {
          if (
            prev.epoch !== activeEpoch ||
            prev.scope !== activeScope ||
            prev.projectId !== activeProjectId ||
            prev.revision !== activeRevision
          ) {
            return prev;
          }
          if (prev.drift === resolved) return prev;
          return {
            ...prev,
            drift: resolved,
          };
        });
      } catch {
        // Leave drift empty on read failures; the next visibility, scope, or
        // revision transition will perform a fresh local read.
      }
    };

    void run();

    return () => {
      cancelled = true;
    };
  }, [state.scope, state.projectId, state.revision, state.epoch]);

  return state.scope === scope &&
    state.projectId === projectId &&
    state.revision === revision
    ? state.drift
    : EMPTY_DRIFT;
}
