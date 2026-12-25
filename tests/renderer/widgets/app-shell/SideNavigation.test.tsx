import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router-dom";
import { describe, expect, it, vi } from "vitest";

vi.mock("@samasante/liquid-glass", () => ({
  Glass: ({
    children,
    className,
    "data-testid": testId,
  }: {
    children?: React.ReactNode;
    className?: string;
    "data-testid"?: string;
  }) => (
    <span className={className} data-testid={testId}>
      {children}
    </span>
  ),
}));

import {
  navigationItems,
  primaryNavigationItems,
} from "@/shared/config/navigation";
import { TooltipProvider } from "@/shared/ui/primitives";
import { SideNavigation } from "@/widgets/app-shell/SideNavigation";

function renderNavigation(initialEntry = "/workbench") {
  return render(
    <TooltipProvider delayDuration={0}>
      <MemoryRouter initialEntries={[initialEntry]}>
        <SideNavigation />
      </MemoryRouter>
    </TooltipProvider>,
  );
}

describe("SideNavigation (#509 3-primary shell)", () => {
  it("exposes strictly 3 top-level navigation items and maps all 8 real pages", () => {
    expect(
      primaryNavigationItems.map(({ id, path, label }) => ({
        id,
        path,
        label,
      })),
    ).toEqual([
      { id: "workbench", path: "/workbench", label: "工作台" },
      { id: "knowledge", path: "/knowledge", label: "数字人格" },
      { id: "connections", path: "/connections", label: "模型与账号" },
    ]);
    expect(
      navigationItems.map(({ id, legacyPath }) => ({ id, legacyPath })),
    ).toEqual([
      { id: "sessions", legacyPath: "/sessions" },
      { id: "prompts", legacyPath: "/prompts" },
      { id: "memory", legacyPath: "/memory" },
      { id: "agents", legacyPath: "/agents" },
      { id: "auth", legacyPath: "/auth" },
      { id: "models", legacyPath: "/models" },
      { id: "skills", legacyPath: "/skills" },
      { id: "mcp", legacyPath: "/mcp" },
    ]);
  });

  it("renders 3 primary links with shared SelectionLens plus bottom-left System & Safety and ThemeToggle", () => {
    renderNavigation("/connections/software");

    const navigation = screen.getByRole("navigation", { name: "主导航" });
    const links = within(navigation).getAllByRole("link");
    expect(links.map((l) => l.textContent?.trim())).toEqual([
      "工作台",
      "数字人格",
      "模型与账号",
    ]);

    const active = within(navigation).getByRole("link", { name: "模型与账号" });
    const lens = within(navigation).getByTestId("selection-lens");
    expect(active).toHaveAttribute("aria-current", "page");
    expect(active).toHaveAttribute("data-selection-material", "text-only");
    expect(lens).toHaveAttribute("data-selection-material", "frame");
    expect(lens).toHaveAttribute("data-selection-lens-geometry", "position");
    expect(within(navigation).getAllByTestId("selection-lens")).toHaveLength(1);
    expect(within(navigation).queryByTestId("liquid-glass-lens")).toBeNull();
    expect(
      within(navigation).getByRole("button", { name: "系统与安全" }),
    ).toBeVisible();
    expect(within(navigation).getByTestId("theme-toggle")).toBeVisible();
  });

  it("uses the new module homes regardless of the legacy return descriptor", () => {
    renderNavigation(
      "/connections/sources/models?agentReturn=workbuddy&agentSection=mcp",
    );

    const navigation = screen.getByRole("navigation", { name: "主导航" });
    expect(
      within(navigation).getByRole("link", { name: "模型与账号" }),
    ).toHaveAttribute("href", "/connections/sources/models");
    expect(
      within(navigation).getByRole("link", { name: "数字人格" }),
    ).toHaveAttribute("href", "/knowledge/instructions?view=persona");
  });

  it("supports vertical ArrowDown, ArrowUp, Home and End keyboard wrap across controls", async () => {
    const user = userEvent.setup();
    renderNavigation("/workbench");

    const navigation = screen.getByRole("navigation", { name: "主导航" });
    const workbench = within(navigation).getByRole("link", { name: "工作台" });
    const knowledge = within(navigation).getByRole("link", {
      name: "数字人格",
    });
    const connections = within(navigation).getByRole("link", {
      name: "模型与账号",
    });
    const systemSafety = within(navigation).getByRole("button", {
      name: "系统与安全",
    });
    const themeToggle = within(navigation).getByTestId("theme-toggle");

    workbench.focus();
    await user.keyboard("{ArrowDown}");
    expect(knowledge).toHaveFocus();
    await user.keyboard("{ArrowDown}");
    expect(connections).toHaveFocus();
    await user.keyboard("{ArrowDown}");
    expect(systemSafety).toHaveFocus();
    await user.keyboard("{End}");
    expect(themeToggle).toHaveFocus();
    await user.keyboard("{ArrowDown}");
    expect(workbench).toHaveFocus();
    await user.keyboard("{ArrowUp}");
    expect(themeToggle).toHaveFocus();
    await user.keyboard("{Home}");
    expect(workbench).toHaveFocus();

    // Modified Arrow combos must not be hijacked as sidebar focus navigation
    await user.keyboard("{Meta>}{ArrowDown}{/Meta}");
    expect(workbench).toHaveFocus();
  });

  it("omits duplicate native title tooltips in icon-rail mode while keeping accessible names and keyboard focus", async () => {
    const originalMatchMedia = window.matchMedia;
    window.matchMedia = ((query: string) => ({
      matches: query.includes("max-width: 1023px"),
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
      renderNavigation("/workbench");

      const navigation = screen.getByRole("navigation", { name: "主导航" });
      expect(navigation).toHaveAttribute("data-shell-mode", "icon-rail");
      const workbench = within(navigation).getByRole("link", {
        name: "工作台",
      });
      const knowledge = within(navigation).getByRole("link", {
        name: "数字人格",
      });
      const safety = within(navigation).getByRole("button", {
        name: "系统与安全",
      });

      expect(workbench).not.toHaveAttribute("title");
      expect(safety).not.toHaveAttribute("title");

      act(() => {
        workbench.focus();
      });
      await user.keyboard("{ArrowDown}");
      expect(knowledge).toHaveFocus();
    } finally {
      window.matchMedia = originalMatchMedia;
    }
  });
});
