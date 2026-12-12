import { render, screen } from "@testing-library/react";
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
    <TooltipProvider delayDuration={250} skipDelayDuration={100}>
      <TopBar />
    </TooltipProvider>,
  );
}

describe("TopBar minimal 3-element strip and macOS Overlay drag strip", () => {
  beforeEach(() => {
    overlayState.show = false;
  });

  it("exposes Brand, project switcher, and safe command bar without anomaly clutter when healthy", () => {
    overlayState.show = false;
    renderTopBar();

    expect(
      screen.queryByTestId("titlebar-drag-region"),
    ).not.toBeInTheDocument();
    expect(document.querySelector("[data-tauri-drag-region]")).toBeNull();
    expect(screen.getByTestId("brand")).toBeVisible();
    expect(screen.getByTestId("project-switcher")).toBeVisible();
    expect(screen.getByTestId("command-palette-trigger")).toBeVisible();
    expect(screen.queryByTestId("anomaly-capsule")).not.toBeInTheDocument();
    expect(screen.queryByTestId("tool-cluster")).not.toBeInTheDocument();
    for (const name of ["搜索", "设置", "账户"]) {
      expect(screen.queryByRole("button", { name })).not.toBeInTheDocument();
    }
    expect(screen.queryByRole("navigation")).not.toBeInTheDocument();
  });

  it("shows the anomaly micro-capsule only when an anomaly signal is active", () => {
    render(
      <TooltipProvider delayDuration={250} skipDelayDuration={100}>
        <TopBar
          anomalySignal={{
            id: "quota-warn",
            label: "额度临近阈值",
            tone: "warning",
            onActivate: () => {},
          }}
        />
      </TooltipProvider>,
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
});
