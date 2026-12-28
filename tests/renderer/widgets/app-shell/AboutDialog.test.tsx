import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router-dom";
import { describe, expect, it, vi } from "vitest";

import { createIdleUpdaterSnapshot } from "@/shared/features/app-updater";
import { FeatureProvider } from "@/shared/features/provider";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { TooltipProvider } from "@/shared/ui/primitives";
import { ShellProvider } from "@/widgets/app-shell/ShellProvider";
import { SideNavigation } from "@/widgets/app-shell/SideNavigation";
import { TopBar } from "@/widgets/app-shell/TopBar";

function fixture(
  readVersion = vi.fn(async () => "9.8.7"),
  desktopUpdates = false,
) {
  const ports = createBrowserFeaturePorts();
  if (desktopUpdates) {
    const state = { ...createIdleUpdaterSnapshot(), currentVersion: "9.8.7" };
    ports.appUpdater = {
      ...ports.appUpdater,
      isSupported: true,
      subscribe: async () => () => undefined,
      getState: async () => state,
      checkForUpdate: vi.fn(async () => ({
        ...state,
        status: "upToDate" as const,
        hasChecked: true,
        requestRevision: 1,
      })),
    };
  }
  ports.settings.getAppVersion = readVersion;
  const openExternal = vi.fn(async () => {});
  ports.settings.openExternal = openExternal;
  render(
    <MemoryRouter initialEntries={["/workbench"]}>
      <FeatureProvider ports={ports}>
        <TooltipProvider delayDuration={0}>
          <ShellProvider>
            <TopBar />
            <SideNavigation />
          </ShellProvider>
        </TooltipProvider>
      </FeatureProvider>
    </MemoryRouter>,
  );
  return { ports, readVersion, openExternal, user: userEvent.setup() };
}

describe("About dialog via System & Safety drawer", () => {
  it.each(["Tab", "Option+Tab"])(
    "AC-5D 从默认关闭按钮按 %s 进入更新区，操作前不检查更新，Esc 返回入口",
    async (key) => {
      const { user, ports, openExternal } = fixture(undefined, true);
      const trigger = screen.getByRole("button", { name: "系统与安全" });
      await user.click(trigger);
      const drawer = await screen.findByRole("dialog", { name: "系统与安全" });
      await user.click(
        within(drawer).getByRole("button", { name: "关于 FyAgent" }),
      );
      const about = await screen.findByRole("dialog", { name: "关于 FyAgent" });
      const check = await within(about).findByRole("button", {
        name: "检查更新",
      });
      const close = within(about).getByRole("button", { name: "关闭" });
      expect(close).toHaveFocus();
      expect(fireEvent.keyDown(close, { key: "Tab", shiftKey: true })).toBe(
        true,
      );
      expect(fireEvent.keyDown(close, { key: "Tab", ctrlKey: true })).toBe(
        true,
      );
      expect(close).toHaveFocus();
      if (key === "Tab") await user.tab();
      else await user.keyboard("{Alt>}{Tab}{/Alt}");
      expect(check).toHaveFocus();
      expect(ports.appUpdater.checkForUpdate).not.toHaveBeenCalled();
      vi.stubGlobal("PointerEvent", MouseEvent);
      try {
        await user.keyboard("{Enter}");
      } finally {
        vi.unstubAllGlobals();
      }
      expect(await within(about).findByText("已是最新版本")).toBeVisible();
      expect(ports.appUpdater.checkForUpdate).toHaveBeenCalledTimes(1);
      expect(openExternal).not.toHaveBeenCalled();
      await user.keyboard("{Escape}");
      await waitFor(() => expect(trigger).toHaveFocus());
    },
  );

  it("loads the actual version on opening, opens only the selected link, and restores keyboard focus", async () => {
    const { readVersion, openExternal, user } = fixture();
    expect(readVersion).not.toHaveBeenCalled();

    const safetyTrigger = screen.getByRole("button", { name: "系统与安全" });
    await user.click(safetyTrigger);
    const drawer = await screen.findByRole("dialog", { name: "系统与安全" });
    await user.click(
      within(drawer).getByRole("button", { name: "关于 FyAgent" }),
    );

    await act(async () => {
      await vi.dynamicImportSettled();
    });
    const dialog = await screen.findByRole("dialog", { name: "关于 FyAgent" });
    expect(await within(dialog).findByText("当前版本 v9.8.7")).toBeVisible();
    expect(
      within(dialog).queryByRole("button", { name: "变更历史" }),
    ).not.toBeInTheDocument();
    expect(
      within(dialog).getByRole("button", { name: "本机备份与恢复" }),
    ).toBeVisible();
    expect(readVersion).toHaveBeenCalledTimes(1);
    expect(openExternal).not.toHaveBeenCalled();
    const details = within(dialog).getByText("发布与许可").closest("details");
    expect(details).not.toHaveAttribute("open");
    expect(
      within(dialog).getByRole("button", { name: "检查更新" }),
    ).toBeDisabled();
    expect(
      within(dialog).getByText("仅桌面客户端支持应用内更新"),
    ).toBeVisible();
    await user.click(
      within(dialog).getByRole("button", { name: "帮助与反馈" }),
    );
    expect(openExternal).toHaveBeenLastCalledWith(
      "https://github.com/fy-agent/fyagent/issues",
    );
    await user.click(within(dialog).getByText("发布与许可"));
    expect(details).toHaveAttribute("open");
    await user.click(
      within(dialog).getByRole("button", { name: "GitHub Releases 手动下载" }),
    );
    expect(openExternal).toHaveBeenLastCalledWith(
      "https://github.com/fy-agent/fyagent/releases",
    );
    await user.click(within(dialog).getByRole("button", { name: "软件许可" }));
    expect(openExternal).toHaveBeenLastCalledWith(
      "https://github.com/fy-agent/fyagent/blob/main/LICENSING.md",
    );
    await user.keyboard("{Escape}");
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );
    await waitFor(() => expect(safetyTrigger).toHaveFocus());
  });

  it("shows a bounded unavailable state and retries without exposing diagnostics", async () => {
    const readVersion = vi
      .fn()
      .mockRejectedValueOnce(new Error("private diagnostic"))
      .mockResolvedValue("8.7.6");
    const { user, openExternal } = fixture(readVersion);
    await user.click(screen.getByRole("button", { name: "系统与安全" }));
    const drawer = await screen.findByRole("dialog", { name: "系统与安全" });
    await user.click(
      within(drawer).getByRole("button", { name: "关于 FyAgent" }),
    );
    expect(await screen.findByText("版本信息暂不可用")).toBeVisible();
    expect(screen.queryByText("private diagnostic")).not.toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "重新读取" }));
    expect(await screen.findByText("当前版本 v8.7.6")).toBeVisible();
    expect(readVersion).toHaveBeenCalledTimes(2);
    expect(openExternal).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", { name: "关闭" }));
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );
  });
});

it("从关于进入系统与安全，在展开前不读取策略，关闭实验功能不取模型与绑定", async () => {
  const { ports, user } = fixture();
  ports.experimentalSubscriptions.disconnect = vi.fn();
  const policy = { visible: false, riskVersion: "v1", capabilities: [] };
  ports.experimentalSubscriptions.get = vi.fn(async () => policy);
  ports.experimentalSubscriptions.setVisible = vi.fn(async (visible) => ({
    ...policy,
    visible,
  }));
  ports.providers.fetchXaiManagedModels = vi.fn();
  ports.workbuddy.getSubscriptionSource = vi.fn();
  ports.managedAuth.getOverview = vi.fn();
  const openAbout = async () => {
    await user.click(screen.getByRole("button", { name: "系统与安全" }));
    const panel = await screen.findByRole("dialog", { name: "系统与安全" });
    await user.click(
      within(panel).getByRole("button", { name: "关于 FyAgent" }),
    );
  };
  await openAbout();
  await act(async () => {
    await vi.dynamicImportSettled();
  });
  const dialog = within(
    await screen.findByRole("dialog", { name: "关于 FyAgent" }),
  );
  expect(ports.experimentalSubscriptions.get).not.toHaveBeenCalled();
  await user.click(dialog.getByText("系统与安全"));
  expect(await dialog.findByText("实验功能")).toBeVisible();
  const toggle = await dialog.findByRole("switch", { name: "显示实验性订阅" });
  await waitFor(() => expect(toggle).toBeEnabled());
  expect(toggle).not.toBeChecked();
  await user.click(toggle);
  await waitFor(() => expect(toggle).toBeChecked());
  await user.click(toggle);
  await waitFor(() => expect(toggle).not.toBeChecked());
  expect(ports.experimentalSubscriptions.setVisible).toHaveBeenCalledTimes(2);
  expect(ports.providers.fetchXaiManagedModels).not.toHaveBeenCalled();
  expect(ports.workbuddy.getSubscriptionSource).not.toHaveBeenCalled();
  expect(ports.managedAuth.getOverview).not.toHaveBeenCalled();
  const exit = dialog.getByRole("button", { name: "退出并恢复原配置" });
  expect(exit).toBeDisabled();
  await user.selectOptions(
    dialog.getByRole("combobox", { name: "要退出的软件" }),
    "opencode",
  );
  await user.click(exit);
  const confirm = await screen.findByRole("dialog", {
    name: "退出 OpenCode 实验性订阅",
  });
  await user.click(within(confirm).getByRole("button", { name: "取消" }));
  expect(ports.experimentalSubscriptions.disconnect).not.toHaveBeenCalled();
  await user.click(await dialog.findByRole("button", { name: "关闭" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  const reads = vi.mocked(ports.experimentalSubscriptions.get).mock.calls
    .length;
  await openAbout();
  const reopened = within(
    await screen.findByRole("dialog", { name: "关于 FyAgent" }),
  );
  expect(
    reopened.getByText("系统与安全").closest("details"),
  ).not.toHaveAttribute("open");
  expect(reopened.queryByText("实验功能")).toBeNull();
  expect(ports.experimentalSubscriptions.get).toHaveBeenCalledTimes(reads);
});
