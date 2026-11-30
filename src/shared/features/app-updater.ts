import { createContext, useContext, useSyncExternalStore } from "react";

import type { createAppUpdaterStore } from "./app-updater-store";

export type {
  UpdateSourceMode,
  AppUpdateStatus,
  UpdateChannel,
  UpdaterErrorStage,
  UpdaterCacheInfo,
  AppUpdateStateSnapshot,
  CheckAppUpdateOptions,
  DownloadAppUpdateOptions,
  ApplyAppUpdateOptions,
  ApplyAppUpdateAction,
  ApplyAppUpdateOutcome,
  ApplyAppUpdateResult,
  AppUpdaterPort,
} from "./app-updater-contract";
export { createIdleUpdaterSnapshot } from "./app-updater-contract";
export { shouldAcceptUpdaterSnapshot } from "./app-updater-store";

export const AppUpdaterContext = createContext<ReturnType<
  typeof createAppUpdaterStore
> | null>(null);

const subscribeToNothing = () => () => {};
const noBadge = () => null;

export function useAppUpdaterBadge() {
  const store = useContext(AppUpdaterContext);
  const latestVersion = useSyncExternalStore(
    store?.subscribe ?? subscribeToNothing,
    store?.badge ?? noBadge,
    noBadge,
  );
  return { latestVersion, hasUpdateBadge: latestVersion !== null };
}

export function useAppUpdaterController() {
  const store = useContext(AppUpdaterContext);
  if (!store)
    throw new Error(
      "useAppUpdaterController must be used within FeatureProvider",
    );
  const view = useSyncExternalStore(store.subscribe, store.read, store.read);
  return { ...view, ...store.actions, isSupported: store.isSupported };
}
