import { focusManager, useQueryClient } from "@tanstack/react-query";
import {
  act,
  render,
  renderHook,
  screen,
  waitFor,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { FeatureProvider } from "@/shared/features/provider";
import { featureKeys } from "@/shared/features/queries";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import type { RuntimeEnvironment } from "@/shared/platform/types";
import CodexReloadBanner from "@/widgets/app-shell/CodexReloadBanner";

const runtimeMock = vi.hoisted(() => ({
  current: { isNative: true, platform: "macos" } as RuntimeEnvironment,
}));

vi.mock("@/shared/platform/runtime", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/shared/platform/runtime")>()),
  detectRuntime: () => runtimeMock.current,
}));

function TriggerCodexMutation() {
  const queryClient = useQueryClient();
  return (
    <button
      type="button"
      onClick={() => {
        queryClient.setQueryData(featureKeys.providerMode("codex"), {
          mode: "direct",
          attached: false,
          routeProviderId: null,
          directProviderId: "quick-setup-codex",
        });
      }}
    >
      模拟保存 Codex 配置
    </button>
  );
}

describe("CodexReloadBanner", () => {
  beforeEach(() => {
    runtimeMock.current = { isNative: true, platform: "macos" };
  });

  it("shows macOS reload guidance when Codex clients are stale, restarts daemon on click, and re-checks after Codex query updates", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    let staleState = { daemon: true, others: true };
    ports.providers.getCodexReloadStatus = vi.fn(async () => staleState);
    ports.providers.restartCodexDaemon = vi.fn(async () => {
      staleState = { daemon: false, others: true };
      return "restarted" as const;
    });

    render(
      <FeatureProvider ports={ports}>
        <CodexReloadBanner />
        <TriggerCodexMutation />
      </FeatureProvider>,
    );

    const banner = await screen.findByTestId("codex-reload-banner");
    expect(banner).toHaveTextContent("一键重启命令行服务");
    expect(banner).toHaveTextContent("按 ⌘Q 退出");

    await user.click(
      screen.getByRole("button", { name: "一键重启命令行服务" }),
    );
    await waitFor(() =>
      expect(ports.providers.restartCodexDaemon).toHaveBeenCalledOnce(),
    );
    await waitFor(() =>
      expect(banner).toHaveTextContent("已重启 Codex 命令行后台服务"),
    );

    // Dismiss hides the banner
    await user.click(screen.getByRole("button", { name: "知道了" }));
    expect(screen.queryByTestId("codex-reload-banner")).not.toBeInTheDocument();

    // Updating a Codex query key inside FeatureProvider's QueryClient undismisses and re-evaluates stale status
    await user.click(
      screen.getByRole("button", { name: "模拟保存 Codex 配置" }),
    );

    const reopened = await screen.findByTestId("codex-reload-banner");
    expect(reopened).toHaveTextContent("Codex 桌面端或插件仍在使用旧模型配置");
    expect(reopened).toHaveTextContent("按 ⌘Q 退出");
  });

  it("coalesces Codex invalidations, ignores routine reads and discards the earlier reply", async () => {
    const ports = createBrowserFeaturePorts();
    let finish!: (value: { daemon: boolean; others: boolean }) => void;
    const first = new Promise<{ daemon: boolean; others: boolean }>(
      (resolve) => {
        finish = resolve;
      },
    );
    const load = vi
      .fn()
      .mockReturnValueOnce(first)
      .mockResolvedValue({ daemon: false, others: true });
    ports.providers.getCodexReloadStatus = load;
    const { result } = renderHook(() => useQueryClient(), {
      wrapper: ({ children }) => (
        <FeatureProvider ports={ports}>
          {children}
          <CodexReloadBanner />
        </FeatureProvider>
      ),
    });
    const client = result.current;
    await waitFor(() => expect(load).toHaveBeenCalledOnce());
    await act(async () => {
      client.setQueryData(featureKeys.providerMode("claude"), {
        mode: "direct",
      });
      client.setQueryData(featureKeys.changeJob("other-job"), {
        status: "running",
      });
      await client.fetchQuery({
        queryKey: featureKeys.providerList("codex"),
        queryFn: async () => ({}),
      });
    });
    vi.useFakeTimers();
    try {
      let settled!: Promise<unknown>;
      await act(async () => {
        settled = Promise.all(
          Array.from({ length: 8 }, () =>
            client.invalidateQueries({
              queryKey: featureKeys.providerMode("codex"),
            }),
          ),
        );
        await vi.advanceTimersByTimeAsync(149);
      });
      expect(load).toHaveBeenCalledOnce();
      await act(async () => {
        await vi.advanceTimersByTimeAsync(51);
      });
      expect(load).toHaveBeenCalledTimes(2);
      await act(async () => {
        await settled;
        finish({ daemon: true, others: false });
        await vi.advanceTimersByTimeAsync(5);
      });
      expect(client.getQueryData(featureKeys.codexReloadStatus)).toEqual({
        daemon: false,
        others: true,
      });
      expect(screen.getByTestId("codex-reload-banner")).toHaveTextContent(
        "Codex 桌面端",
      );
    } finally {
      vi.useRealTimers();
    }
  });

  it("shows Windows tray quit guidance without Mac command symbols on Windows", async () => {
    runtimeMock.current = { isNative: true, platform: "windows" };
    const ports = createBrowserFeaturePorts();
    ports.providers.getCodexReloadStatus = vi.fn(async () => ({
      daemon: true,
      others: true,
    }));

    render(
      <FeatureProvider ports={ports}>
        <CodexReloadBanner />
      </FeatureProvider>,
    );

    const banner = await screen.findByTestId("codex-reload-banner");
    expect(banner).toHaveTextContent("从系统托盘退出");
    expect(banner.textContent).not.toContain("⌘");
    expect(banner.textContent).not.toContain("macOS");
  });

  it("does not re-scan Codex processes on repeated window focus events after staleTime expires", async () => {
    const ports = createBrowserFeaturePorts();
    const load = vi.fn(async () => ({ daemon: false, others: false }));
    ports.providers.getCodexReloadStatus = load;

    render(
      <FeatureProvider ports={ports}>
        <CodexReloadBanner />
      </FeatureProvider>,
    );
    await waitFor(() => expect(load).toHaveBeenCalledOnce());

    vi.useFakeTimers();
    try {
      await act(async () => {
        await vi.advanceTimersByTimeAsync(60_000);
        focusManager.setFocused(false);
        focusManager.setFocused(true);
        window.dispatchEvent(new Event("focus"));
        await vi.advanceTimersByTimeAsync(250);
      });
      expect(load).toHaveBeenCalledOnce();
    } finally {
      vi.useRealTimers();
    }
  });
});
