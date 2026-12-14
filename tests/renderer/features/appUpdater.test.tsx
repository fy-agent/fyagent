import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { StrictMode, useRef } from "react";
import { createMemoryRouter, RouterProvider } from "react-router-dom";
import { describe, expect, it, vi } from "vitest";

import {
  createIdleUpdaterSnapshot,
  type AppUpdateStateSnapshot,
  type AppUpdaterPort,
} from "@/shared/features/app-updater";
import UpdateSection from "@/shared/features/app-updater-ui/UpdateSection";
import { FeatureProvider } from "@/shared/features/provider";
import type { FeatureSettings } from "@/shared/features/settings";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { AppShell } from "@/widgets/app-shell/AppShell";
import { TopBar } from "@/widgets/app-shell/TopBar";

const { invoke, listen } = vi.hoisted(() => ({
  invoke: vi.fn(),
  listen: vi.fn(),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen }));

type Snapshot = AppUpdateStateSnapshot;
function snapshot(fields: Partial<Snapshot> = {}): Snapshot {
  return {
    ...createIdleUpdaterSnapshot(),
    currentVersion: "1.0.0",
    platform: "windows",
    architecture: "x64",
    requestRevision: 10,
    ...fields,
  };
}
const size = (mb: number) => Math.round(mb * 1024 ** 2);
const release = {
  latestVersion: "1.2.0",
  assetSizeBytes: size(68.4),
  hasChecked: true,
};

function Card() {
  const host = useRef<HTMLButtonElement>(null);
  return (
    <>
      <button ref={host}>返回</button>
      <UpdateSection dialogReturnRef={host} />
    </>
  );
}

function fixture(initial: Snapshot) {
  const ports = createBrowserFeaturePorts();
  let state = initial;
  let settings: FeatureSettings = {
    skillSyncMethod: "copy",
    updateSourceMode: initial.sourceMode,
    customUpdateMirrorUrl: initial.customMirrorUrl ?? undefined,
    startupCheckUpdate: initial.startupCheckUpdate,
  };
  let notify: ((value: Snapshot) => void) | undefined;
  const stop = vi.fn(() => {
    notify = undefined;
  });
  const native = {
    isSupported: true,
    subscribe: vi.fn<AppUpdaterPort["subscribe"]>(async (listener) => {
      notify = listener;
      return stop;
    }),
    getState: vi.fn(async () => state),
    checkForUpdate: vi.fn<AppUpdaterPort["checkForUpdate"]>(),
    downloadUpdate: vi.fn<AppUpdaterPort["downloadUpdate"]>(),
    cancelDownload: vi.fn<AppUpdaterPort["cancelDownload"]>(),
    skipVersion: vi.fn<AppUpdaterPort["skipVersion"]>(),
    applyUpdate: vi.fn<AppUpdaterPort["applyUpdate"]>(),
    clearCache: vi.fn<AppUpdaterPort["clearCache"]>(),
    getCacheInfo: vi.fn(async () => state.cacheInfo),
  };
  ports.appUpdater = native;
  ports.settings.getAppVersion = vi.fn(async () => "1.0.0");
  ports.settings.get = vi.fn(async () => ({ ...settings }));
  ports.settings.openExternal = vi.fn(async () => {});
  ports.settings.save = vi.fn(async (value) => {
    const changed =
      value.updateSourceMode !== settings.updateSourceMode ||
      value.customUpdateMirrorUrl !== settings.customUpdateMirrorUrl;
    settings = value;
    state = {
      ...(changed
        ? snapshot({ requestRevision: state.requestRevision + 1 })
        : state),
      sourceMode: value.updateSourceMode ?? "auto",
      customMirrorUrl: value.customUpdateMirrorUrl ?? null,
      startupCheckUpdate: value.startupCheckUpdate ?? true,
    };
    return true;
  });

  const mount = async (
    content = (
      <>
        <TopBar />
        <Card />
      </>
    ),
  ) => {
    const view = render(
      <StrictMode>
        <FeatureProvider ports={ports}>{content}</FeatureProvider>
      </StrictMode>,
    );
    await waitFor(() => expect(native.getState).toHaveBeenCalled());
    return view;
  };
  return {
    native,
    ports,
    mount,
    stop,
    user: userEvent.setup(),
    emit(value: Snapshot) {
      state = value;
      act(() => notify?.(value));
    },
  };
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}
const button = (name: string) => screen.getByRole("button", { name });
const badge = "新版本 v1.2.0";
const aboutBadge = "关于 FyAgent（发现新版本 v1.2.0）";
const openSettings = (user: ReturnType<typeof userEvent.setup>) =>
  user.click(screen.getByRole("button", { name: /更新源与缓存设置/u }));

describe("application update card and shell", () => {
  it("checks once on demand and can check again after an up-to-date result", async () => {
    const f = fixture(snapshot());
    const latest = snapshot({
      status: "upToDate",
      hasChecked: true,
      requestRevision: 11,
    });
    f.native.checkForUpdate.mockResolvedValue(latest);
    await f.mount();
    expect(screen.getByText("点击右侧检查新版本")).toBeVisible();
    expect(f.native.checkForUpdate).not.toHaveBeenCalled();
    await f.user.click(button("检查更新"));
    expect(f.native.checkForUpdate).toHaveBeenCalledWith({
      manual: true,
      requestRevision: 10,
    });
    expect(await screen.findByText("已是最新版本")).toBeVisible();
    await f.user.click(button("检查更新"));
    expect(f.native.checkForUpdate).toHaveBeenLastCalledWith({
      manual: true,
      requestRevision: 11,
    });
  });

  it("shares a single subscription, renders notes as text, and clears the About badge on skip", async () => {
    const untrusted = "<img src=x onerror=alert(1)>";
    const f = fixture(
      snapshot({
        status: "available",
        ...release,
        releaseNotes: "- 一项更新\n- " + untrusted,
      }),
    );
    const router = createMemoryRouter(
      [{ path: "/workbench", element: <AppShell /> }],
      {
        initialEntries: ["/workbench"],
      },
    );
    const view = await f.mount(<RouterProvider router={router} />);
    const update = await screen.findByRole("button", { name: badge });
    expect(update.querySelector("svg")).toHaveAttribute("aria-hidden", "true");
    await f.user.tab();
    expect(screen.getByTestId("project-switcher")).toHaveFocus();
    await f.user.tab();
    expect(screen.getByTestId("command-palette-trigger")).toHaveFocus();
    await f.user.tab();
    expect(update).toHaveFocus();
    await f.user.keyboard(" ");
    const about = await screen.findByRole("dialog", { name: "关于 FyAgent" });
    expect(
      await within(about).findByText(/68\.4 MB.*gh-proxy\.com/u),
    ).toBeVisible();
    const notes = within(about).getByRole("region", { name: "新版特性摘要" });
    expect(within(notes).getByText(untrusted)).toBeVisible();
    expect(notes.querySelector("img")).toBeNull();
    f.emit(snapshot({ ...release, status: "readyToInstall" }));
    expect(button("退出并覆盖安装")).toBeVisible();
    await f.user.keyboard("{Escape}");
    await waitFor(() => expect(update).toHaveFocus());
    expect(button(badge)).toBeVisible();

    const nav = within(screen.getByRole("navigation", { name: "主导航" }));
    const safety = nav.getByRole("button", { name: "系统与安全" });
    for (const control of [
      nav.getByRole("link", { name: "工作台" }),
      nav.getByRole("link", { name: "资料与记忆" }),
      nav.getByRole("link", { name: "连接与能力" }),
      safety,
      nav.getByTestId("theme-toggle"),
    ]) {
      await f.user.tab();
      expect(control).toHaveFocus();
    }
    await f.user.tab({ shift: true });
    expect(safety).toHaveFocus();
    await f.user.keyboard(" ");
    const drawer = await screen.findByRole("dialog", { name: "系统与安全" });
    expect(within(drawer).getByText(badge)).toBeVisible();
    expect(button(aboutBadge)).toBeVisible();
    await f.user.click(button(aboutBadge));
    expect(
      await screen.findByRole("button", { name: "退出并覆盖安装" }),
    ).toBeVisible();
    f.emit(snapshot({ ...release, status: "available", requestRevision: 11 }));
    f.native.skipVersion.mockResolvedValue(
      snapshot({ requestRevision: 12, skippedVersion: "1.2.0" }),
    );
    await f.user.click(button("跳过此版本"));
    expect(f.native.skipVersion).toHaveBeenCalledExactlyOnceWith("1.2.0");
    expect(button("检查更新")).toBeVisible();
    await f.user.keyboard("{Escape}");
    await waitFor(() => expect(safety).toHaveFocus());
    expect(screen.queryByRole("button", { name: badge })).toBeNull();
    await f.user.click(safety);
    const reopened = await screen.findByRole("dialog", { name: "系统与安全" });
    expect(within(reopened).queryByText(badge)).toBeNull();
    expect(button("关于 FyAgent")).toBeVisible();
    expect(f.native.subscribe).toHaveBeenCalledTimes(1);
    view.unmount();
    expect(f.stop).toHaveBeenCalledTimes(1);
  });

  it("allows a source change during a check and discards late results and events", async () => {
    const f = fixture(snapshot());
    const old = deferred<Snapshot>();
    f.native.checkForUpdate.mockReturnValue(old.promise);
    await f.mount();
    await f.user.click(button("检查更新"));
    const checking = snapshot({ status: "checking", requestRevision: 11 });
    f.emit(checking);
    expect(button("正在检查…")).toBeDisabled();
    expect(screen.getByText("正在检查更新…")).toBeVisible();
    await openSettings(f.user);
    expect(button("清理更新缓存")).toBeDisabled();
    await f.user.click(screen.getByRole("radio", { name: "仅官方" }));
    expect(await screen.findByText("点击右侧检查新版本")).toBeVisible();
    expect(f.ports.settings.save).toHaveBeenCalledWith(
      expect.objectContaining({
        updateSourceMode: "official",
        skillSyncMethod: "copy",
      }),
    );
    expect(f.native.getState).toHaveBeenCalledTimes(2);
    const stale = { ...checking, ...release, status: "available" } as const;
    await act(async () => {
      old.resolve(stale);
    });
    f.emit(stale);
    expect(button("检查更新")).toBeVisible();
    expect(screen.getByRole("radio", { name: "仅官方" })).toBeChecked();
    expect(screen.queryByRole("button", { name: badge })).toBeNull();
  });

  it("shows actual download progress and channel, locks settings and ignores completion after cancellation", async () => {
    const available = snapshot({ status: "available", ...release });
    const f = fixture(available);
    const old = deferred<Snapshot>();
    f.native.downloadUpdate.mockReturnValue(old.promise);
    f.native.cancelDownload.mockResolvedValue({
      ...available,
      requestRevision: 12,
    });
    await f.mount();
    await f.user.click(button("立即下载更新"));
    expect(f.native.downloadUpdate).toHaveBeenCalledExactlyOnceWith({
      requestRevision: 10,
    });
    const downloading = {
      ...available,
      requestRevision: 11,
      status: "downloading",
      progressPercent: 72,
      totalBytes: size(68.4),
      downloadedBytes: size(49.2),
      speedBytesPerSec: size(8.6),
      activeChannel: "ghProxy",
      cacheInfo: { ...available.cacheInfo, totalBytes: 200 },
    } as const;
    f.emit(downloading);
    expect(screen.getByRole("progressbar")).toHaveAttribute(
      "aria-valuenow",
      "72",
    );
    expect(screen.getByText(/72%.*49\.2.*68\.4 MB.*8\.6 MB\/s/u)).toBeVisible();
    expect(screen.getByText("当前通道：gh-proxy.com 镜像加速")).toBeVisible();
    expect(screen.queryByRole("button", { name: badge })).toBeNull();
    await openSettings(f.user);
    expect(screen.getByRole("radio", { name: "仅官方" })).toBeDisabled();
    expect(button("清理更新缓存")).toBeDisabled();
    await f.user.click(button("取消下载"));
    expect(f.native.cancelDownload).toHaveBeenCalledTimes(1);
    await act(async () => {
      old.resolve({ ...downloading, status: "readyToInstall" });
    });
    f.emit(downloading);
    expect(button("立即下载更新")).toBeVisible();
    expect(screen.queryByRole("progressbar")).toBeNull();
  });

  it("locks verification and keeps both skip and install unavailable", async () => {
    const f = fixture(snapshot({ status: "verifying", ...release }));
    await f.mount();
    expect(button("正在核验…")).toBeDisabled();
    expect(
      screen.getByText("正在核验 SHA-256 完整性与代码签名…"),
    ).toBeVisible();
    expect(screen.queryByRole("button", { name: "跳过此版本" })).toBeNull();
    await openSettings(f.user);
    expect(screen.getByRole("radio", { name: "仅官方" })).toBeDisabled();
    expect(button("清理更新缓存")).toBeDisabled();
  });

  it("opens Windows confirmation from the real install control and confirms active jobs explicitly", async () => {
    const f = fixture(snapshot({ status: "readyToInstall", ...release }));
    f.native.applyUpdate
      .mockResolvedValueOnce({
        outcome: "confirmationRequired",
        activeJobSummary: "Codex Desktop 安装任务",
      })
      .mockResolvedValueOnce({
        outcome: "confirmationRequired",
        activeJobSummary: "新的 Agent 安装任务",
      })
      .mockResolvedValueOnce({ outcome: "handoffScheduled" });
    await f.mount();
    expect(screen.getByText(/安装包已核验通过，退出后/u)).toBeVisible();
    const origin = button("退出并覆盖安装");
    const host = button("返回");
    vi.spyOn(origin, "getBoundingClientRect").mockReturnValue(
      new DOMRect(10, 30, 120, 32),
    );
    await f.user.click(origin);
    const confirm = await screen.findByRole("dialog", {
      name: "退出并覆盖安装？",
    });
    expect(confirm).toHaveTextContent("Codex Desktop 安装任务");
    expect(f.native.applyUpdate).toHaveBeenCalledExactlyOnceWith({
      action: "install",
      requestId: expect.any(String),
    });
    const first = f.native.applyUpdate.mock.calls[0][0]?.requestId;
    await f.user.click(
      within(confirm).getByRole("button", { name: "确认安装" }),
    );
    expect(f.native.applyUpdate).toHaveBeenLastCalledWith({
      action: "install",
      requestId: expect.any(String),
      confirmationToken: first,
    });
    const second = f.native.applyUpdate.mock.calls[1][0]?.requestId;
    expect(second).not.toBe(first);
    expect(confirm).toHaveTextContent("新的 Agent 安装任务");
    await f.user.click(
      within(confirm).getByRole("button", { name: "确认安装" }),
    );
    expect(f.native.applyUpdate).toHaveBeenLastCalledWith({
      action: "install",
      requestId: expect.any(String),
      confirmationToken: second,
    });
    await waitFor(() => expect(host).toHaveFocus());
  });

  it("opens and reveals the verified macOS disk image", async () => {
    const f = fixture(
      snapshot({
        status: "readyToInstall",
        ...release,
        platform: "macos",
        architecture: "universal",
      }),
    );
    f.native.applyUpdate
      .mockResolvedValueOnce({ outcome: "openedDmg" })
      .mockResolvedValueOnce({ outcome: "revealedInFinder" });
    await f.mount();
    expect(screen.getByText(/请挂载后拖入 Applications 替换/u)).toBeVisible();
    await f.user.click(button("打开安装包 (.dmg)"));
    await f.user.click(button("在 Finder 中显示"));
    expect(f.native.applyUpdate.mock.calls).toEqual([
      [{ action: "openDmg" }],
      [{ action: "revealInFinder" }],
    ]);
  });

  it("reports a verification failure, offers the official release page and retries the asset", async () => {
    const f = fixture(
      snapshot({
        status: "error",
        ...release,
        errorStage: "verify",
        errorMessage: "SHA-256 不匹配",
      }),
    );
    f.native.downloadUpdate.mockResolvedValue(
      snapshot({ requestRevision: 11, status: "downloading" }),
    );
    await f.mount();
    expect(screen.getByText(/核验.*SHA-256 不匹配/u)).toBeVisible();
    await f.user.click(button("前往 GitHub Releases 手动下载"));
    expect(f.ports.settings.openExternal).toHaveBeenCalledExactlyOnceWith(
      "https://github.com/fy-agent/fyagent/releases",
    );
    await f.user.click(button("重试"));
    expect(f.native.downloadUpdate).toHaveBeenCalledTimes(1);
  });

  it("validates a mirror before saving, clears it without sending an empty URL, and reads back preferences and cache", async () => {
    const f = fixture(snapshot());
    f.native.getCacheInfo.mockResolvedValue({
      ...createIdleUpdaterSnapshot().cacheInfo,
      totalBytes: 1024,
    });
    f.native.clearCache.mockResolvedValue(
      createIdleUpdaterSnapshot().cacheInfo,
    );
    await f.mount();
    expect(f.native.getCacheInfo).not.toHaveBeenCalled();
    await openSettings(f.user);
    expect(f.native.getCacheInfo).toHaveBeenCalledTimes(1);
    expect(screen.getByText("更新缓存：1 KB")).toBeVisible();
    await f.user.click(button("清理更新缓存"));
    expect(await screen.findByText("更新缓存：0 B")).toBeVisible();
    expect(button("清理更新缓存")).toBeDisabled();
    const startup = screen.getByRole("switch", { name: "启动时检查更新" });
    expect(startup).toBeChecked();
    await f.user.click(startup);
    expect(startup).not.toBeChecked();
    await f.user.click(screen.getByRole("radio", { name: "自定义 HTTPS" }));
    const mirror = screen.getByRole("textbox", { name: "自定义镜像地址" });
    await f.user.type(mirror, "http://localhost");
    expect(mirror).toHaveAttribute("aria-invalid", "true");
    expect(button("保存")).toBeDisabled();
    await f.user.clear(mirror);
    await f.user.type(mirror, "https://mirror.example.com/path");
    await f.user.click(button("保存"));
    expect(f.ports.settings.save).toHaveBeenLastCalledWith(
      expect.objectContaining({
        updateSourceMode: "custom",
        customUpdateMirrorUrl: "https://mirror.example.com/path/",
        startupCheckUpdate: false,
      }),
    );
    await f.user.clear(screen.getByRole("textbox", { name: "自定义镜像地址" }));
    await f.user.click(button("保存"));
    expect(f.ports.settings.save).toHaveBeenLastCalledWith(
      expect.objectContaining({
        updateSourceMode: "auto",
        customUpdateMirrorUrl: undefined,
      }),
    );
    expect(screen.getByRole("radio", { name: /自动/u })).toBeChecked();
  });

  it("keeps browser preview quiet and disables native controls", async () => {
    const ports = createBrowserFeaturePorts();
    const initial = await ports.appUpdater.getState();
    expect(initial.status).toBe("idle");
    const subscribe = vi.spyOn(ports.appUpdater, "subscribe");
    const read = vi.spyOn(ports.appUpdater, "getState");
    const readCache = vi.spyOn(ports.appUpdater, "getCacheInfo");
    render(
      <FeatureProvider ports={ports}>
        <TopBar />
        <Card />
      </FeatureProvider>,
    );
    expect(screen.getByText("仅桌面客户端支持应用内更新")).toBeVisible();
    expect(button("检查更新")).toBeDisabled();
    await openSettings(userEvent.setup());
    expect(screen.getByRole("switch")).toBeDisabled();
    expect(button("清理更新缓存")).toBeDisabled();
    expect(subscribe).not.toHaveBeenCalled();
    expect(read).not.toHaveBeenCalled();
    expect(readCache).not.toHaveBeenCalled();
    expect(invoke).not.toHaveBeenCalled();
  });
});

it("validates native snapshots, cache, apply replies and event payloads before exposing them", async () => {
  const { createTauriFeaturePorts } = await import(
    "@/shared/platform/tauri/features"
  );
  const port = createTauriFeaturePorts().appUpdater;
  const initial = snapshot();
  invoke.mockResolvedValueOnce(initial);
  await expect(port.getState()).resolves.toEqual(initial);
  invoke.mockResolvedValueOnce({ ...initial, requestRevision: "10" });
  await expect(port.getState()).rejects.toThrow();
  invoke.mockResolvedValueOnce({ ...initial.cacheInfo, totalBytes: -1 });
  await expect(port.getCacheInfo()).rejects.toThrow();
  invoke.mockResolvedValueOnce({ outcome: "unknown" });
  await expect(port.applyUpdate()).rejects.toThrow();
  const stop = vi.fn();
  listen.mockResolvedValueOnce(stop);
  const changed = vi.fn();
  const unlisten = await port.subscribe(changed);
  const [eventName, handler] = listen.mock.calls[0];
  expect(eventName).toBe("app-updater-state");
  handler({ payload: { ...initial, unexpected: 1 } });
  expect(changed).not.toHaveBeenCalled();
  handler({ payload: initial });
  expect(changed).toHaveBeenCalledExactlyOnceWith(initial);
  unlisten();
  expect(stop).toHaveBeenCalledTimes(1);
});
