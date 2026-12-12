import type { CSSProperties, ReactNode } from "react";
import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createMemoryRouter, RouterProvider } from "react-router-dom";
import { afterEach, describe, expect, it, vi } from "vitest";

import { appRoutes } from "@/app/router";
import { prefetchPrimaryRoutes } from "@/app/primaryPages";
import { primaryNavigationItems } from "@/shared/config/navigation";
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

function renderApp(initialEntries: string[]) {
  prefetchPrimaryRoutes();
  const router = createMemoryRouter(appRoutes, { initialEntries });
  const view = render(<RouterProvider router={router} />);
  return { router, view };
}

function mockMediaQuery(matcher: (query: string) => boolean) {
  const original = window.matchMedia;
  window.matchMedia = ((query: string) => ({
    matches: matcher(query),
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
  return () => {
    window.matchMedia = original;
  };
}

afterEach(() => {
  vi.restoreAllMocks();
});

describe("#509 3-navigation shell, zero-write legacy routes, and safe #515 command palette", () => {
  it("converges primary navigation strictly to 3 items plus bottom-left System & Safety", async () => {
    expect(primaryNavigationItems.map((item) => item.label)).toEqual([
      "工作台",
      "资料与记忆",
      "连接与能力",
    ]);

    const { router } = renderApp(["/"]);
    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/workbench");
    });

    const nav = screen.getByRole("navigation", { name: "主导航" });
    const links = within(nav).getAllByRole("link");
    expect(links.map((link) => link.textContent?.trim())).toEqual([
      "工作台",
      "资料与记忆",
      "连接与能力",
    ]);
    expect(
      within(nav).getByRole("link", { name: "工作台", current: "page" }),
    ).toBeVisible();
    expect(
      within(nav).getByRole("button", { name: "系统与安全" }),
    ).toBeVisible();
  });

  it.each([
    {
      from: "/agents?target=codex&section=models",
      pathname: "/connections/software",
      search: "?target=codex&section=models",
      pageTestId: "agents-page",
    },
    {
      from: "/auth?consumer=codex&view=connections",
      pathname: "/connections/sources/auth",
      search: "?consumer=codex&view=connections",
      pageTestId: "auth-page",
    },
    {
      from: "/models?target=codex",
      pathname: "/connections/sources/models",
      search: "?target=codex",
      pageTestId: "models-page",
    },
    {
      from: "/skills",
      pathname: "/connections/capabilities/skills",
      search: "",
      pageTestId: "skills-page",
    },
    {
      from: "/mcp",
      pathname: "/connections/capabilities/mcp",
      search: "",
      pageTestId: "mcp-page",
    },
    {
      from: "/prompts?target=gemini",
      pathname: "/knowledge/instructions",
      search: "?target=gemini",
      pageTestId: "prompts-page",
    },
    {
      from: "/memory",
      pathname: "/knowledge/memory",
      search: "",
      pageTestId: "memory-page",
    },
    {
      from: "/sessions",
      pathname: "/workbench/sessions",
      search: "",
      pageTestId: "sessions-page",
    },
  ])(
    "maps legacy bookmark $from to $pathname with zero business writes",
    async ({ from, pathname, search, pageTestId }) => {
      const ports = createBrowserFeaturePorts();
      const saveSettingsSpy = vi.spyOn(ports.settings, "save");
      const savePromptSpy = vi.spyOn(ports.prompts, "upsert");
      const saveMemorySpy = vi.spyOn(ports.memory, "writeDocument");
      const saveMcpSpy = vi.spyOn(ports.mcp, "upsert");
      const toggleSkillSpy = vi.spyOn(ports.skills, "toggleApp");
      vi.spyOn(featureFactory, "createFeaturePorts").mockReturnValue(ports);

      const { router, view } = renderApp([from]);
      await waitFor(() => {
        expect(router.state.location.pathname).toBe(pathname);
        expect(router.state.location.search).toBe(search);
      });
      expect(await screen.findByTestId(pageTestId)).toBeVisible();
      expect(saveSettingsSpy).not.toHaveBeenCalled();
      expect(savePromptSpy).not.toHaveBeenCalled();
      expect(saveMemorySpy).not.toHaveBeenCalled();
      expect(saveMcpSpy).not.toHaveBeenCalled();
      expect(toggleSkillSpy).not.toHaveBeenCalled();
      view.unmount();
    },
  );

  it.each([
    "/agents?target=unknown-agent",
    "/agents?target=codex&section=invalid-sec",
    "/models?target=nonexistent-target",
    "/auth?consumer=invalid-consumer",
    "/prompts?target=not-a-prompt-app",
    "/skills?target=bogus",
  ])(
    "falls back invalid legacy target %s to /workbench with an honest notice and zero writes",
    async (badRoute) => {
      const { router, view } = renderApp([badRoute]);
      await waitFor(() => {
        expect(router.state.location.pathname).toBe("/workbench");
        expect(router.state.location.search).toBe("?fallback=unknown-target");
      });
      expect(screen.getByTestId("route-fallback-notice")).toBeVisible();
      expect(screen.getByTestId("route-fallback-notice")).toHaveTextContent(
        "目标",
      );
      view.unmount();
    },
  );

  it("replaces legacy history entry so Back returns cleanly without redirect loops", async () => {
    const { router } = renderApp(["/workbench"]);
    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/workbench");
    });

    await act(async () => {
      await router.navigate("/models?target=codex");
    });
    await waitFor(() => {
      expect(router.state.location.pathname).toBe(
        "/connections/sources/models",
      );
      expect(router.state.location.search).toBe("?target=codex");
    });

    await act(async () => {
      await router.navigate(-1);
    });
    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/workbench");
    });
  });

  it("provides a safe local-only #515 command palette that blocks paste, drop, and secret-like inputs", async () => {
    const user = userEvent.setup();
    const { router } = renderApp(["/workbench"]);
    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/workbench");
    });

    const trigger = screen.getByTestId("command-palette-trigger");
    await user.click(trigger);
    const dialog = await screen.findByRole("dialog", {
      name: "全局导航与命令",
    });
    const input = within(dialog).getByRole("combobox", {
      name: "输入本地页面或软件名称",
    });

    // Block paste
    const pasteAllowed = fireEvent.paste(input);
    expect(pasteAllowed).toBe(false);
    expect(input).toHaveValue("");
    expect(within(dialog).getByRole("alert")).toHaveAttribute(
      "aria-live",
      "assertive",
    );

    // Block drop
    const dropAllowed = fireEvent.drop(input);
    expect(dropAllowed).toBe(false);
    expect(input).toHaveValue("");

    // Block secret-like plaintext
    fireEvent.change(input, {
      target: { value: "sk-proj-secret1234567890abcdefghijklmnop" },
    });
    expect(input).toHaveValue("");
    expect(within(dialog).getByRole("alert")).toHaveTextContent("密钥");

    // Unknown text never navigates
    await user.type(input, "unknown-external-command");
    await user.keyboard("{Enter}");
    expect(router.state.location.pathname).toBe("/workbench");

    // Valid local software jump derived from #504 PRODUCT_DIRECTORY
    await user.clear(input);
    await user.type(input, "Codex");
    await user.keyboard("{Enter}");
    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/connections/software");
      expect(router.state.location.search).toBe("?target=codex&section=models");
    });
    await waitFor(() => {
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    });
  });

  it("opens System & Safety drawer from bottom-left nav and returns focus on Escape", async () => {
    const user = userEvent.setup();
    renderApp(["/workbench"]);
    await screen.findByTestId("sessions-page");

    const trigger = screen.getByRole("button", { name: "系统与安全" });
    await user.click(trigger);
    const drawer = await screen.findByRole("dialog", { name: "系统与安全" });
    expect(drawer).toHaveAttribute("data-presentation", "drawer");
    expect(
      within(drawer).getByRole("button", { name: "关于 FyAgent" }),
    ).toBeVisible();
    expect(
      within(drawer).getByRole("button", { name: "变更历史" }),
    ).toBeVisible();
    expect(
      within(drawer).getByRole("button", { name: "用量与额度" }),
    ).toBeVisible();
    expect(
      within(drawer).getByRole("button", { name: "迁移与同步" }),
    ).toBeVisible();
    expect(
      within(drawer).getByRole("button", { name: "本机备份与恢复" }),
    ).toBeVisible();

    await user.keyboard("{Escape}");
    await waitFor(() => {
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    });
    await waitFor(() => {
      expect(trigger).toHaveFocus();
    });
  });

  it("switches shell modes cleanly between wide, 900x600 icon-rail, and 200%-zoom compact-menu", async () => {
    const user = userEvent.setup();

    // Narrow 900x600 -> icon-rail
    const restoreNarrow = mockMediaQuery((q) =>
      q.includes("max-width: 1023px"),
    );
    try {
      const { view } = renderApp(["/workbench"]);
      expect(screen.getByTestId("app-shell")).toHaveAttribute(
        "data-shell-mode",
        "icon-rail",
      );
      expect(screen.getByTestId("side-navigation")).toHaveAttribute(
        "data-shell-mode",
        "icon-rail",
      );
      view.unmount();
    } finally {
      restoreNarrow();
    }

    // 200% zoom / <=640px -> compact-menu
    const restoreCompact = mockMediaQuery(
      (q) => q.includes("max-width: 640px") || q.includes("max-width: 1023px"),
    );
    try {
      const { router, view } = renderApp(["/workbench"]);
      expect(screen.getByTestId("app-shell")).toHaveAttribute(
        "data-shell-mode",
        "compact-menu",
      );
      expect(screen.queryByTestId("side-navigation")).not.toBeInTheDocument();
      const menuBtn = screen.getByTestId("compact-nav-menu-trigger");
      await user.click(menuBtn);
      const navDrawer = await screen.findByRole("dialog", { name: "主导航" });
      expect(navDrawer).toHaveAttribute("data-presentation", "drawer");
      await user.click(
        within(navDrawer).getByRole("link", { name: "连接与能力" }),
      );
      await waitFor(() => {
        expect(router.state.location.pathname).toBe("/connections/software");
      });
      await waitFor(() => {
        expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
      });
      view.unmount();
    } finally {
      restoreCompact();
    }
  });
});
