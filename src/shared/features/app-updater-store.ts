import {
  createIdleUpdaterSnapshot,
  type AppUpdateStateSnapshot,
  type ApplyAppUpdateOptions,
} from "./app-updater-contract";
import type { FeaturePorts } from "./ports";
import type { FeatureSettings } from "./settings";

type PreferencePatch = Pick<
  FeatureSettings,
  "updateSourceMode" | "customUpdateMirrorUrl" | "startupCheckUpdate"
>;

function isRunning(snapshot: AppUpdateStateSnapshot) {
  return (
    snapshot.status === "checking" ||
    snapshot.status === "downloading" ||
    snapshot.status === "verifying"
  );
}

export function shouldAcceptUpdaterSnapshot(
  current: AppUpdateStateSnapshot,
  incoming: AppUpdateStateSnapshot,
) {
  if (incoming.requestRevision !== current.requestRevision)
    return incoming.requestRevision > current.requestRevision;
  // A new check/download always advances the native revision. A late progress
  // event must not reopen a command which already returned a terminal result.
  return !current.currentVersion || isRunning(current) || !isRunning(incoming);
}

// Event delivery is ordered by the native state lock. IPC replies, initial
// reads and preference writes travel independently and may complete out of order.
export function createAppUpdaterStore({
  appUpdater: port,
  settings,
}: FeaturePorts) {
  const listeners = new Set<() => void>();
  let view = {
    snapshot: createIdleUpdaterSnapshot(),
    actionError: null as string | null,
  };
  let generation = 0;
  let eventCount = 0;
  let lastEvent: AppUpdateStateSnapshot | undefined;
  let pendingSourceWrites = 0;
  let cacheRequest = 0;
  let clearingCache = false;
  let minimumRevision = 0;
  let preferenceWrites: Promise<void> | null = null;
  const emit = (
    snapshot: AppUpdateStateSnapshot,
    actionError: string | null,
  ) => {
    view = { snapshot, actionError };
    listeners.forEach((notify) => notify());
  };
  const accept = (incoming: AppUpdateStateSnapshot) => {
    if (
      incoming.requestRevision >= minimumRevision &&
      shouldAcceptUpdaterSnapshot(view.snapshot, incoming)
    ) {
      emit(incoming, null);
    }
  };
  const afterEvents = (next: AppUpdateStateSnapshot, before: number) =>
    before !== eventCount &&
    lastEvent &&
    shouldAcceptUpdaterSnapshot(next, lastEvent)
      ? lastEvent
      : next;
  const refresh = async (token: number, active = () => true) => {
    const before = eventCount;
    const next = await port.getState();
    if (active() && token === generation) accept(afterEvents(next, before));
  };
  function report(error: unknown) {
    emit(
      view.snapshot,
      typeof error === "string"
        ? error
        : error instanceof Error
          ? error.message
          : "更新操作未完成，请重试。",
    );
  }
  async function change(
    request: (revision: number) => Promise<AppUpdateStateSnapshot>,
  ) {
    // A click during a settings transaction must observe its committed source.
    while (preferenceWrites) await preferenceWrites;
    const token = ++generation;
    const revision = view.snapshot.requestRevision;
    const before = eventCount;
    minimumRevision = revision + 1;
    try {
      // Rust expects the previously observed revision as a precondition; Rust
      // advances it once the operation has been accepted.
      const next = await request(revision);
      if (token === generation) accept(afterEvents(next, before));
    } catch (error) {
      if (token !== generation) return;
      minimumRevision = view.snapshot.requestRevision;
      try {
        await refresh(token);
      } catch {
        /* Keep the original command error. */
      }
      if (token === generation) report(error);
    }
  }

  function savePreferences(patch: PreferencePatch) {
    const setsSource =
      "updateSourceMode" in patch || "customUpdateMirrorUrl" in patch;
    const token = setsSource ? ++generation : generation;
    // The old check may not have emitted its first revision yet. Withhold all
    // events during the source transaction, even ones ahead of our last view.
    if (setsSource) pendingSourceWrites++;
    const write = async () => {
      try {
        const updated = { ...(await settings.get()), ...patch };
        if (
          "customUpdateMirrorUrl" in patch &&
          !patch.customUpdateMirrorUrl?.trim()
        )
          updated.customUpdateMirrorUrl = undefined;
        if (!(await settings.save(updated)))
          throw new Error("更新设置未保存，请重试。");
        if (token === generation) {
          minimumRevision = view.snapshot.requestRevision;
          await refresh(token);
        }
      } catch (error) {
        if (token !== generation) return;
        minimumRevision = view.snapshot.requestRevision;
        try {
          await refresh(token);
        } catch {
          /* Keep the last validated snapshot. */
        }
        if (token === generation) report(error);
      } finally {
        if (setsSource) pendingSourceWrites--;
      }
    };
    const pending = (preferenceWrites ?? Promise.resolve())
      .then(write)
      .finally(() => {
        if (preferenceWrites === pending) preferenceWrites = null;
      });
    preferenceWrites = pending;
    return pending;
  }

  async function updateCache(clear: boolean) {
    if (!port.isSupported || clearingCache) return;
    if (clear) clearingCache = true;
    const token = generation;
    const before = eventCount;
    const id = ++cacheRequest;
    try {
      const cacheInfo = clear
        ? await port.clearCache()
        : await port.getCacheInfo();
      if (token === generation && before === eventCount && id === cacheRequest)
        emit({ ...view.snapshot, cacheInfo }, null);
    } catch (error) {
      if (token === generation && id === cacheRequest) report(error);
    } finally {
      if (clear) clearingCache = false;
    }
  }

  const actions = {
    checkForUpdate: () =>
      change((requestRevision) =>
        port.checkForUpdate({ manual: true, requestRevision }),
      ),
    downloadUpdate: () =>
      change((requestRevision) => port.downloadUpdate({ requestRevision })),
    skipVersion: (version?: string) => change(() => port.skipVersion(version)),
    cancelDownload: () => change(() => port.cancelDownload()),
    applyUpdate: async (options?: ApplyAppUpdateOptions) => {
      const token = generation;
      try {
        const requestId =
          options?.action === "install" ? crypto.randomUUID() : undefined;
        const result = await port.applyUpdate(
          requestId ? { ...options, requestId } : options,
        );
        if (token === generation)
          return {
            ...result,
            confirmationToken:
              result.outcome === "confirmationRequired" ? requestId : undefined,
          };
      } catch (error) {
        if (token === generation) report(error);
      }
    },
    refreshCache: () => updateCache(false),
    clearCache: () => updateCache(true),
    savePreferences,
  };
  return {
    actions,
    isSupported: port.isSupported,
    subscribe(notify: () => void) {
      listeners.add(notify);
      return () => {
        listeners.delete(notify);
      };
    },
    read: () => view,
    badge: () =>
      view.snapshot.status === "available" ||
      view.snapshot.status === "readyToInstall"
        ? view.snapshot.latestVersion
        : null,
    connect() {
      let active = true;
      let unsubscribe: (() => void) | undefined;
      if (port.isSupported) {
        // StrictMode tears down its first effect before this microtask runs.
        void Promise.resolve().then(async () => {
          if (!active) return;
          try {
            const stop = await port.subscribe((incoming) => {
              if (
                active &&
                shouldAcceptUpdaterSnapshot(view.snapshot, incoming)
              ) {
                eventCount++;
                lastEvent = incoming;
                if (!pendingSourceWrites) accept(incoming);
              }
            });
            if (!active) {
              stop();
              return;
            }
            unsubscribe = stop;
            if (!pendingSourceWrites) await refresh(generation, () => active);
          } catch (error) {
            if (active) report(error);
          }
        });
      }
      return () => {
        active = false;
        unsubscribe?.();
      };
    },
  };
}
