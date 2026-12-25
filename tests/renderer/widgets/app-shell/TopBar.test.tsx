import {
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router-dom";
import { beforeEach, describe, expect, it, vi } from "vitest";

const overlayState = vi.hoisted(() => ({ show: false }));

vi.mock("@/shared/platform", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/shared/platform")>();
  return {
    ...actual,
    shouldShowMacOverlayDragStrip: () => overlayState.show,
  };
});

import { TooltipProvider } from "@/shared/ui/primitives";
import { TopBar } from "@/widgets/app-shell/TopBar";

function renderTopBar() {
  return render(
    <MemoryRouter>
      <TooltipProvider delayDuration={250} skipDelayDuration={100}>
        <TopBar />
      </TooltipProvider>
    </MemoryRouter>,
  );
}

describe("TopBar minimal 3-element strip and macOS Overlay drag strip", () => {
  beforeEach(() => {
    overlayState.show = false;
  });

  it("exposes Brand, the three modules, and safe command bar without anomaly clutter when healthy", () => {
    overlayState.show = false;
    renderTopBar();

    expect(
      screen.queryByTestId("titlebar-drag-region"),
    ).not.toBeInTheDocument();
    expect(document.querySelector("[data-tauri-drag-region]")).toBeNull();
    expect(screen.getByTestId("brand")).toBeVisible();
    expect(screen.queryByTestId("project-switcher")).toBeNull();
    expect(screen.getByTestId("command-palette-trigger")).toBeVisible();
    expect(screen.queryByTestId("anomaly-capsule")).not.toBeInTheDocument();
    expect(screen.queryByTestId("tool-cluster")).not.toBeInTheDocument();
    for (const name of ["搜索", "设置", "账户"]) {
      expect(screen.queryByRole("button", { name })).not.toBeInTheDocument();
    }
    expect(
      within(screen.getByRole("navigation", { name: "主导航" }))
        .getAllByRole("link")
        .map((el) => el.textContent),
    ).toEqual(["工作台", "数字人格", "模型与账号"]);
  });

  it("shows the anomaly micro-capsule only when an anomaly signal is active", () => {
    render(
      <MemoryRouter>
        <TooltipProvider delayDuration={250} skipDelayDuration={100}>
          <TopBar
            anomalySignal={{
              id: "quota-warn",
              label: "额度临近阈值",
              tone: "warning",
              onActivate: () => {},
            }}
          />
        </TooltipProvider>
      </MemoryRouter>,
    );
    expect(screen.getByTestId("anomaly-capsule")).toHaveTextContent(
      "额度临近阈值",
    );
  });

  it("places an inert drag strip above the chrome row on native macOS", () => {
    overlayState.show = true;
    renderTopBar();

    const topBar = screen.getByTestId("top-bar");
    const dragStrip = screen.getByTestId("titlebar-drag-region");
    const chrome = topBar.querySelector(".fy-top-bar-chrome");
    const dragSurface = document.querySelector("[data-tauri-drag-region]");

    expect(dragStrip).toBeVisible();
    expect(dragSurface).not.toBeNull();
    expect(chrome).not.toBeNull();
    expect(dragStrip.compareDocumentPosition(chrome!)).toBe(
      Node.DOCUMENT_POSITION_FOLLOWING,
    );
    expect(
      screen.queryByRole("button", { name: "关闭" }),
    ).not.toBeInTheDocument();
  });

  it("opens System & Safety from standalone compact-menu drawer and blocks Cmd/Ctrl+K when an alertdialog is open", async () => {
    const originalMatchMedia = window.matchMedia;
    window.matchMedia = ((query: string) => ({
      matches:
        query.includes("max-width: 640px") ||
        query.includes("max-width: 1023px"),
      media: query,
      onchange: null,
      addEventListener() {},
      removeEventListener() {},
      addListener() {},
      removeListener() {},
      dispatchEvent() {
        return false;
      },
    })) as typeof window.matchMedia;

    try {
      const user = userEvent.setup();
      render(
        <MemoryRouter initialEntries={["/workbench"]}>
          <TooltipProvider delayDuration={0}>
            <TopBar />
          </TooltipProvider>
        </MemoryRouter>,
      );

      // Alertdialog open blocks Ctrl+K shortcut
      const fakeAlertDialog = document.createElement("div");
      fakeAlertDialog.setAttribute("role", "alertdialog");
      fakeAlertDialog.setAttribute("data-state", "open");
      document.body.appendChild(fakeAlertDialog);
      try {
        fireEvent.keyDown(window, { key: "k", ctrlKey: true });
        expect(
          screen.queryByRole("dialog", { name: "全局导航与命令" }),
        ).not.toBeInTheDocument();
      } finally {
        fakeAlertDialog.remove();
      }

      // Standalone TopBar compact-menu -> System & Safety works without ShellProvider
      const menuTrigger = screen.getByTestId("compact-nav-menu-trigger");
      await user.click(menuTrigger);
      const navDrawer = await screen.findByRole("dialog", { name: "主导航" });
      await user.click(
        within(navDrawer).getByTestId("compact-system-safety-trigger"),
      );
      expect(
        await screen.findByRole("dialog", { name: "系统与安全" }),
      ).toBeVisible();
      await waitFor(() => {
        expect(
          screen.queryByRole("dialog", { name: "主导航" }),
        ).not.toBeInTheDocument();
      });
    } finally {
      window.matchMedia = originalMatchMedia;
    }
  });
});
