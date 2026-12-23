import type { CSSProperties, ReactNode } from "react";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createMemoryRouter, RouterProvider } from "react-router-dom";
import type { RouteObject } from "react-router-dom";
import { describe, expect, it, vi } from "vitest";

import { appRoutes } from "@/app/router";
import { prefetchPrimaryRoutes } from "@/app/primaryPages";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import * as featureFactory from "@/shared/platform/features";

vi.mock("@samasante/liquid-glass", () => ({
  Glass: ({
    children,
    className,
    style,
    "data-testid": testId,
  }: {
    children?: ReactNode;
    className?: string;
    style?: CSSProperties;
    "data-testid"?: string;
  }) => (
    <span className={className} style={style} data-testid={testId}>
      {children}
    </span>
  ),
}));

const canonicalNavigationContract = [
  { path: "/workbench", primaryLabel: "工作台", pageTestId: "workbench-home" },
  {
    path: "/workbench/sessions",
    primaryLabel: "工作台",
    pageTestId: "sessions-page",
  },
  {
    path: "/knowledge/instructions",
    primaryLabel: "资料与记忆",
    pageTestId: "prompts-page",
  },
  {
    path: "/knowledge/memory",
    primaryLabel: "资料与记忆",
    pageTestId: "memory-page",
  },
  {
    path: "/connections/software",
    primaryLabel: "连接与能力",
    pageTestId: "agents-page",
  },
  {
    path: "/connections/sources/auth",
    primaryLabel: "连接与能力",
    pageTestId: "auth-page",
  },
  {
    path: "/connections/sources/models",
    primaryLabel: "连接与能力",
    pageTestId: "models-page",
  },
  {
    path: "/connections/capabilities/skills",
    primaryLabel: "连接与能力",
    pageTestId: "skills-page",
  },
  {
    path: "/connections/capabilities/mcp",
    primaryLabel: "连接与能力",
    pageTestId: "mcp-page",
  },
] as const;

const windowControlNames = ["最小化", "最大化/还原", "关闭"] as const;

type TestRouter = ReturnType<typeof createMemoryRouter>;

function renderRoute(initialEntry: string): TestRouter {
  prefetchPrimaryRoutes();
  const router = createMemoryRouter(appRoutes, {
    initialEntries: [initialEntry],
  });

  render(<RouterProvider router={router} />);
  return router;
}

async function expectPath(router: TestRouter, pathname: string): Promise<void> {
  await waitFor(() => {
    expect(router.state.location.pathname).toBe(pathname);
  });
}

function expectSystemOwnedChrome(): void {
  const topBar = screen.getByTestId("top-bar");

  expect(
    Array.from(
      topBar.querySelectorAll(
        '[data-testid="brand"], [data-testid="tool-cluster"]',
      ),
    ).map((element) => element.getAttribute("data-testid")),
  ).toEqual(["brand"]);
  expect(screen.queryByTestId("tool-cluster")).not.toBeInTheDocument();
  for (const name of ["搜索", "设置", "账户"]) {
    expect(screen.queryByRole("button", { name })).not.toBeInTheDocument();
  }
  expect(topBar.querySelector('[data-testid="side-navigation"]')).toBeNull();
  expect(screen.getByTestId("side-navigation")).toBeVisible();
  expect(document.querySelector("[data-tauri-drag-region]")).toBeNull();
  expect(screen.queryByTestId("titlebar-drag-region")).not.toBeInTheDocument();
  expect(screen.queryByTestId("window-controls")).not.toBeInTheDocument();
  for (const name of windowControlNames) {
    expect(screen.queryByRole("button", { name })).not.toBeInTheDocument();
  }
}

describe("FyAgent #509 3-nav routing", () => {
  it("opens the digital persona library while keeping the workbench and connections accessible", async () => {
    const router = renderRoute("/");
    await expectPath(router, "/knowledge/instructions");
    expect(router.state.location.search).toBe("?view=persona");
    const navigation = screen.getByRole("navigation", { name: "主导航" });
    expect(
      within(navigation).getByRole("link", {
        name: "数字人格",
        current: "page",
      }),
    ).toBeVisible();
    expect(
      within(navigation).getByRole("link", { name: "工作台" }),
    ).toHaveAttribute("href", "/workbench");
    expect(
      within(navigation).getByRole("link", { name: "软件与连接" }),
    ).toHaveAttribute("href", "/connections/software");
    expect(
      screen.queryByTestId("route-fallback-notice"),
    ).not.toBeInTheDocument();
  });

  it.each(["/route-that-does-not-exist", "/projects", "/health?agent=codex"])(
    "redirects unknown or retired route %s to /workbench with fallback notice",
    async (initialEntry) => {
      const router = renderRoute(initialEntry);

      await expectPath(router, "/workbench");
      expect(router.state.location.search).toBe("?fallback=unknown-route");
      expect(screen.getByTestId("route-fallback-notice")).toBeVisible();
      expect(
        screen.getByRole("link", { name: "工作台", current: "page" }),
      ).toBeVisible();
    },
  );

  it.each(canonicalNavigationContract)(
    "makes $path reachable, derives 3-nav selection from router, and mounts $pageTestId",
    async ({ path, primaryLabel, pageTestId }) => {
      const router = renderRoute(path);

      await expectPath(router, path);
      const navigation = screen.getByRole("navigation", { name: "主导航" });
      const activeLink = within(navigation).getByRole("link", {
        name: primaryLabel,
      });
      const selectedLinks = within(navigation)
        .getAllByRole("link")
        .filter((link) => link.getAttribute("aria-current") === "page");

      expect(activeLink).toHaveAttribute("aria-current", "page");
      expect(selectedLinks).toEqual([activeLink]);
      expect(within(navigation).getAllByTestId("selection-lens")).toHaveLength(
        1,
      );
      expect(await screen.findByTestId(pageTestId)).toBeVisible();
    },
  );

  it("keeps the system-chrome shell available when a child route fails", async () => {
    const [rootRoute] = appRoutes;
    const [contentBoundary] = rootRoute.children ?? [];
    const failingRoute: RouteObject = {
      path: "failure",
      loader: () => {
        throw new Error("Route failed");
      },
      element: <div />,
      hydrateFallbackElement: <div />,
    };
    expect(rootRoute?.errorElement).toBeUndefined();
    expect(contentBoundary?.errorElement).toBeTruthy();
    const routes: RouteObject[] = [
      {
        path: "/",
        element: rootRoute?.element,
        children: [
          {
            errorElement: contentBoundary?.errorElement,
            children: [failingRoute],
          },
        ],
      },
    ];
    const router = createMemoryRouter(routes, {
      initialEntries: ["/failure"],
    });

    render(<RouterProvider router={router} />);

    expect(await screen.findByRole("alert")).toHaveTextContent(
      "页面暂时无法打开",
    );
    expect(screen.getByTestId("top-bar")).toBeVisible();
    expectSystemOwnedChrome();
  });
});

describe("FyAgent shell accessibility", () => {
  it("exposes minimal TopBar and 3-nav controls in document tab order", async () => {
    const user = userEvent.setup();
    renderRoute("/connections/sources/models");

    const brand = screen.getByTestId("brand");
    const navigation = screen.getByRole("navigation", { name: "主导航" });
    const routeLinks = within(navigation).getAllByRole("link");

    expect(brand).toHaveAccessibleName("FyAgent");
    expect(screen.getByRole("main", { name: "内容" })).toBeVisible();
    expect(routeLinks.map((link) => link.textContent?.trim())).toEqual([
      "工作台",
      "资料与记忆",
      "连接与能力",
    ]);
    expectSystemOwnedChrome();

    const expectedTabOrder = [
      screen.getByTestId("project-switcher"),
      screen.getByTestId("command-palette-trigger"),
      routeLinks[0],
      routeLinks[1],
      routeLinks[2],
      within(navigation).getByRole("button", { name: "系统与安全" }),
      within(navigation).getByRole("button", {
        name: /切换为(?:深石墨深色|暖纸白浅色)/,
      }),
    ];
    for (const control of expectedTabOrder) {
      await user.tab();
      expect(control).toHaveFocus();
    }
  });
});

describe("FyAgent primary route lifecycle", () => {
  it("keeps Models mounted and hidden with draft preserved across 3-nav transitions", async () => {
    const user = userEvent.setup();
    const router = renderRoute("/models?target=workbuddy");

    await expectPath(router, "/connections/sources/models");
    const url = await screen.findByLabelText("服务地址");
    await user.type(url, "https://keep.example/v1");

    await user.click(screen.getByRole("link", { name: "资料与记忆" }));
    await expectPath(router, "/knowledge/instructions");
    const modelsPage = screen.getByTestId("models-page");
    expect(modelsPage).not.toBeVisible();
    expect(modelsPage.closest("[hidden]")).not.toBeNull();
    expect(
      screen.queryByText("正在加载页面", {
        selector: ".fy-feature-route-loading",
      }),
    ).not.toBeInTheDocument();

    await user.click(screen.getByRole("link", { name: "连接与能力" }));
    await expectPath(router, "/connections/software");
    await user.click(screen.getByRole("link", { name: "来源与账号" }));
    await user.click(screen.getByRole("link", { name: "模型配置" }));
    await expectPath(router, "/connections/sources/models");
    expect(await screen.findByTestId("models-page")).toBeVisible();
    expect(screen.getByLabelText("服务地址")).toHaveValue(
      "https://keep.example/v1",
    );
  });

  it("does not let a hidden Agents tree rewrite Models search params", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    vi.spyOn(featureFactory, "createFeaturePorts").mockReturnValue(ports);
    const router = renderRoute("/connections/software");

    await screen.findByTestId("agents-page");
    await user.click(screen.getByRole("link", { name: "来源与账号" }));
    await user.click(screen.getByRole("link", { name: "模型配置" }));
    await expectPath(router, "/connections/sources/models");
    expect(await screen.findByTestId("models-page")).toBeVisible();
    expect(router.state.location.search).not.toMatch(/section=/);
    await user.click(await screen.findByTestId("model-target-workbuddy"));
    await waitFor(() => {
      expect(router.state.location.search).toMatch(/target=workbuddy/);
    });
    expect(router.state.location.search).not.toMatch(/section=/);
    expect(
      screen.getByTestId("agents-page").closest("[hidden]"),
    ).not.toBeNull();
  });
});
