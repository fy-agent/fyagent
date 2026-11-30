import { describe, expect, it, vi } from "vitest";
import {
  createIdleUpdaterSnapshot,
  type AppUpdateStateSnapshot,
} from "@/shared/features/app-updater";
import { createAppUpdaterStore } from "@/shared/features/app-updater-store";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}

async function fixture() {
  const ports = createBrowserFeaturePorts();
  const idle = { ...createIdleUpdaterSnapshot(), currentVersion: "1.0.0" };
  const stop = vi.fn();
  const getState = vi.fn(async () => idle);
  let publish!: (s: AppUpdateStateSnapshot) => void;
  Object.assign(ports.appUpdater, {
    isSupported: true,
    getState,
    subscribe: async (listener: typeof publish) => {
      publish = listener;
      return stop;
    },
  });
  const store = createAppUpdaterStore(ports);
  const disconnect = store.connect();
  await vi.waitFor(() =>
    expect(store.read().snapshot.currentVersion).toBe("1.0.0"),
  );
  return { store, idle, ports, publish, getState, disconnect };
}

describe("updater IPC and event ordering", () => {
  it("holds back the first event from a superseded check while a source write is in flight", async () => {
    const { store, idle, ports, publish, getState, disconnect } =
      await fixture();
    const check = deferred<AppUpdateStateSnapshot>();
    ports.appUpdater.checkForUpdate = () => check.promise;
    const switched = {
      ...idle,
      sourceMode: "official" as const,
      requestRevision: 2,
    };
    const write = deferred<boolean>();
    ports.settings.get = async () => ({});
    ports.settings.save = () => write.promise;
    const checking = store.actions.checkForUpdate();
    const saving = store.actions.savePreferences({
      updateSourceMode: "official",
    });
    const stale = {
      ...idle,
      status: "available" as const,
      requestRevision: 1,
      latestVersion: "2.0.0",
    };
    publish(stale);
    check.resolve(stale);
    await checking;
    expect(store.badge()).toBeNull();
    getState.mockResolvedValue(switched);
    write.resolve(true);
    await saving;
    publish(stale);
    expect(store.read().snapshot).toEqual(switched);
    disconnect();
  });

  it("keeps a newer same-revision preference/cache event when old replies resolve", async () => {
    const { store, idle, ports, publish, disconnect } = await fixture();
    const check = deferred<AppUpdateStateSnapshot>();
    const cache = deferred<typeof idle.cacheInfo>();
    ports.appUpdater.checkForUpdate = () => check.promise;
    ports.appUpdater.clearCache = () => cache.promise;
    const checking = store.actions.checkForUpdate();
    const clearing = store.actions.clearCache();
    const old = { ...idle, requestRevision: 1, status: "upToDate" as const };
    const latest = {
      ...old,
      startupCheckUpdate: false,
      cacheInfo: { ...idle.cacheInfo, totalBytes: 120 },
    };
    publish(latest);
    check.resolve(old);
    cache.resolve(idle.cacheInfo);
    await Promise.all([checking, clearing]);
    expect(store.read().snapshot).toEqual(latest);
    disconnect();
  });

  it("keeps the terminal reply ahead of delayed progress on the same revision", async () => {
    const { store, idle, ports, publish, disconnect } = await fixture();
    const result = deferred<AppUpdateStateSnapshot>();
    ports.appUpdater.checkForUpdate = () => result.promise;
    const checking = store.actions.checkForUpdate();
    const running = {
      ...idle,
      status: "checking" as const,
      requestRevision: 1,
    };
    const terminal = { ...running, status: "upToDate" as const };
    publish(running);
    result.resolve(terminal);
    await checking;
    publish(running);
    expect(store.read().snapshot).toEqual(terminal);
    disconnect();
  });

  it("keeps an older cache read from restoring the bytes removed by clear", async () => {
    const { store, idle, ports, disconnect } = await fixture();
    const result = deferred<typeof idle.cacheInfo>();
    ports.appUpdater.getCacheInfo = () => result.promise;
    ports.appUpdater.clearCache = async () => idle.cacheInfo;
    const read = store.actions.refreshCache();
    await store.actions.clearCache();
    result.resolve({ ...idle.cacheInfo, totalBytes: 120 });
    await read;
    expect(store.read().snapshot.cacheInfo.totalBytes).toBe(0);
    disconnect();
  });

  it("keeps the original action error if its recovery read also fails", async () => {
    const { store, ports, getState, disconnect } = await fixture();
    ports.appUpdater.checkForUpdate = async () => {
      throw new Error("检查暂不可用");
    };
    getState.mockRejectedValue(new Error("读取暂不可用"));
    await expect(store.actions.checkForUpdate()).resolves.toBeUndefined();
    expect(store.read().actionError).toBe("检查暂不可用");
    disconnect();
  });
});
