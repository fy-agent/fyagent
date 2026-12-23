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
import {
  initialPrimaryPageId,
  prefetchPrimaryRoutes,
} from "@/app/primaryPages";
import { primaryNavigationItems } from "@/shared/config/navigation";
import {
  applyTheme,
  persistTheme,
  THEME_STORAGE_KEY,
} from "@/shared/design-system/appearance";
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

function createMutableMediaQuery(initialMatcher: (query: string) => boolean) {
  const original = window.matchMedia;
  let matcher = initialMatcher;
  const listeners = new Map<
    string,
    Set<(event: MediaQueryListEvent) => void>
  >();

  window.matchMedia = ((query: string) => ({
    get matches() {
      return matcher(query);
    },
    media: query,
    onchange: null,
    addEventListener(
      type: string,
      listener: EventListenerOrEventListenerObject,
    ) {
      if (type !== "change" || typeof listener !== "function") return;
      let set = listeners.get(query);
      if (!set) {
        set = new Set();
        listeners.set(query, set);
      }
      set.add(listener as (event: MediaQueryListEvent) => void);
    },
    removeEventListener(
      type: string,
      listener: EventListenerOrEventListenerObject,
    ) {
      if (type !== "change" || typeof listener !== "function") return;
      listeners
        .get(query)
        ?.delete(listener as (event: MediaQueryListEvent) => void);
    },
    addListener() {},
    removeListener() {},
    dispatchEvent() {
      return false;
    },
  })) as typeof window.matchMedia;

  return {
    update(nextMatcher: (query: string) => boolean) {
      matcher = nextMatcher;
      act(() => {
        for (const [query, set] of listeners) {
          const event = {
            matches: matcher(query),
            media: query,
          } as MediaQueryListEvent;
          for (const listener of set) {
            listener(event);
          }
        }
      });
    },
    restore() {
      window.matchMedia = original;
    },
  };
}

afterEach(() => {
  vi.restoreAllMocks();
  localStorage.removeItem(THEME_STORAGE_KEY);
  document.documentElement.dataset.theme = "light";
});

describe("#509 3-navigation shell, zero-write legacy routes, and safe #515 command palette", () => {
  it("converges primary navigation strictly to 3 items plus bottom-left System & Safety", async () => {
    expect(primaryNavigationItems.map((item) => item.label)).toEqual([
      "工作台",
      "资料与记忆",
      "连接与能力",
    ]);

    const { router } = renderApp(["/workbench"]);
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
    await screen.findByTestId("workbench-home");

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

  it("starts System & Safety at its first action and cycles through the settings with Tab or Option+Tab", async () => {
    const user = userEvent.setup();
    const { view } = renderApp(["/workbench"]);
    await user.click(screen.getByTestId("system-safety-trigger"));
    const drawer = await screen.findByRole("dialog", { name: "系统与安全" });
    const controls = within(
      within(drawer).getByTestId("system-safety-drawer"),
    ).getAllByRole("button");
    const first = within(drawer).getByRole("button", {
      name: "暖纸白（浅色）",
    });
    const close = within(drawer).getByRole("button", { name: "关闭" });
    expect(first).toHaveFocus();
    for (const control of controls) {
      // WKWebView's default Tab skips buttons with an implicit tab index.
      expect(control).toHaveAttribute("tabindex", "0");
      expect(control).toHaveFocus();
      await user.tab();
    }
    expect(close).toHaveAttribute("tabindex", "0");
    expect(close).toHaveFocus();
    fireEvent.keyDown(close, { key: "Tab", altKey: true, shiftKey: true });
    expect(close).toHaveFocus();
    fireEvent.keyDown(close, { key: "Tab", altKey: true });
    expect(first).toHaveFocus();
    await user.keyboard("{Escape}");
    await waitFor(() =>
      expect(screen.getByTestId("system-safety-trigger")).toHaveFocus(),
    );
    view.unmount();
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

  it.each([
    {
      from: "/agents/?target=codex&section=models",
      pathname: "/connections/software",
      search: "?target=codex&section=models",
      pageTestId: "agents-page",
    },
    {
      from: "/AGENTS?target=codex&section=models",
      pathname: "/connections/software",
      search: "?target=codex&section=models",
      pageTestId: "agents-page",
    },
    {
      from: "/models/?target=codex",
      pathname: "/connections/sources/models",
      search: "?target=codex",
      pageTestId: "models-page",
    },
    {
      from: "/connections?target=codex&section=models",
      pathname: "/connections/software",
      search: "?target=codex&section=models",
      pageTestId: "agents-page",
    },
    {
      from: "/connections/sources?consumer=codex&view=connections&account=acc_1",
      pathname: "/connections/sources/auth",
      search: "?consumer=codex&view=connections&account=acc_1",
      pageTestId: "auth-page",
    },
    {
      from: "/connections/capabilities?agentReturn=workbuddy&agentSection=skills",
      pathname: "/connections/capabilities/skills",
      search: "?agentReturn=workbuddy&agentSection=skills",
      pageTestId: "skills-page",
    },
    {
      from: "/knowledge?target=gemini&agentReturn=codex&agentSection=prompts",
      pathname: "/knowledge/instructions",
      search: "?target=gemini&agentReturn=codex&agentSection=prompts",
      pageTestId: "prompts-page",
    },
    {
      from: "/connections/software/?target=codex&section=models",
      pathname: "/connections/software",
      search: "?target=codex&section=models",
      pageTestId: "agents-page",
    },
    {
      from: "/workbench/",
      pathname: "/workbench",
      search: "",
      pageTestId: "workbench-home",
    },
  ])(
    "normalizes trailing-slash, mixed-case, and section-prefix bookmark $from to $pathname without blank screens or writes",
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

  it("falls back invalid section-prefix targets to /workbench with notice and preloads accurately via initialPrimaryPageId", async () => {
    expect(initialPrimaryPageId("#/agents/?target=codex&section=models")).toBe(
      "agents",
    );
    expect(initialPrimaryPageId("#/connections/software/")).toBe("agents");
    expect(initialPrimaryPageId("#/connections?target=unknown-software")).toBe(
      "sessions",
    );

    const { router, view } = renderApp([
      "/connections?target=unknown-software",
    ]);
    await waitFor(() => {
      expect(router.state.location.pathname).toBe("/workbench");
      expect(router.state.location.search).toBe("?fallback=unknown-target");
    });
    expect(screen.getByTestId("route-fallback-notice")).toBeVisible();
    view.unmount();
  });

  it("navigates Back cleanly with zero redirect loops and zero implicit writes across legacy routes", async () => {
    const ports = createBrowserFeaturePorts();
    const saveSettingsSpy = vi.spyOn(ports.settings, "save");
    const savePromptSpy = vi.spyOn(ports.prompts, "upsert");
    const saveMemorySpy = vi.spyOn(ports.memory, "writeDocument");
    const saveMcpSpy = vi.spyOn(ports.mcp, "upsert");
    const toggleSkillSpy = vi.spyOn(ports.skills, "toggleApp");
    vi.spyOn(featureFactory, "createFeaturePorts").mockReturnValue(ports);

    const { router, view } = renderApp(["/workbench"]);
    await screen.findByTestId("workbench-home");

    const legacyTargets = [
      {
        from: "/agents?target=codex&section=models",
        pathname: "/connections/software",
        search: "?target=codex&section=models",
      },
      {
        from: "/auth?consumer=codex&view=connections&account=acc-01",
        pathname: "/connections/sources/auth",
        search: "?consumer=codex&view=connections&account=acc-01",
      },
      {
        from: "/skills?agentReturn=workbuddy&agentSection=skills",
        pathname: "/connections/capabilities/skills",
        search: "?agentReturn=workbuddy&agentSection=skills",
      },
      {
        from: "/mcp?agentReturn=workbuddy&agentSection=mcp",
        pathname: "/connections/capabilities/mcp",
        search: "?agentReturn=workbuddy&agentSection=mcp",
      },
      {
        from: "/prompts?target=gemini&agentReturn=codex&agentSection=prompts",
        pathname: "/knowledge/instructions",
        search: "?target=gemini&agentReturn=codex&agentSection=prompts",
      },
      {
        from: "/memory",
        pathname: "/knowledge/memory",
        search: "",
      },
      {
        from: "/sessions",
        pathname: "/workbench/sessions",
        search: "",
      },
      {
        from: "/agents?target=unknown-agent",
        pathname: "/workbench",
        search: "?fallback=unknown-target",
      },
    ];

    for (const item of legacyTargets) {
      await act(async () => {
        await router.navigate(item.from);
      });
      await waitFor(() => {
        expect(router.state.location.pathname).toBe(item.pathname);
        expect(router.state.location.search).toBe(item.search);
      });
      await act(async () => {
        await router.navigate(-1);
      });
      await waitFor(() => {
        expect(router.state.location.pathname).toBe("/workbench");
        expect(router.state.location.search).toBe("");
      });
    }

    expect(saveSettingsSpy).not.toHaveBeenCalled();
    expect(savePromptSpy).not.toHaveBeenCalled();
    expect(saveMemorySpy).not.toHaveBeenCalled();
    expect(saveMcpSpy).not.toHaveBeenCalled();
    expect(toggleSkillSpy).not.toHaveBeenCalled();
    view.unmount();
  });

  it("keeps focus inside the compact menu until its inert controls become usable", async () => {
    const user = userEvent.setup();
    const restoreCompact = mockMediaQuery((q) =>
      q.includes("max-width: 640px"),
    );
    const animate = Object.getOwnPropertyDescriptor(
      Element.prototype,
      "animate",
    );
    vi.stubGlobal("PointerEvent", MouseEvent);
    // WebKit exposes native animations and refuses focus inside inert content.
    // Drawers settle in a microtask even though they skip the entry animation.
    Object.defineProperty(Element.prototype, "animate", {
      configurable: true,
      value: vi.fn(),
    });
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue(
      new DOMRect(0, 0, 440, 280),
    );
    const focus = HTMLElement.prototype.focus;
    vi.spyOn(HTMLElement.prototype, "focus").mockImplementation(function (
      this: HTMLElement,
      options?: FocusOptions,
    ) {
      if (!this.closest("[inert]")) focus.call(this, options);
    });
    try {
      const { router, view } = renderApp(["/workbench"]);
      await screen.findByTestId("workbench-home");
      const trigger = screen.getByTestId("compact-nav-menu-trigger");
      trigger.focus();
      await user.keyboard("{Enter}");
      const menu = await screen.findByRole("dialog", { name: "主导航" });
      await waitFor(() =>
        expect(menu).toHaveAttribute("data-motion-settled", "true"),
      );
      expect(within(menu).getByRole("link", { name: "工作台" })).toHaveFocus();
      await user.keyboard("{ArrowDown}{Escape}");
      await waitFor(() => expect(trigger).toHaveFocus());
      await user.keyboard("{Enter}");
      await waitFor(() =>
        expect(screen.getByRole("link", { name: "工作台" })).toHaveFocus(),
      );
      await user.keyboard("{ArrowDown}{Enter}");
      await waitFor(() =>
        expect(router.state.location.pathname).toBe("/knowledge/instructions"),
      );
      view.unmount();
    } finally {
      restoreCompact();
      vi.unstubAllGlobals();
      if (animate) Object.defineProperty(Element.prototype, "animate", animate);
      else Reflect.deleteProperty(Element.prototype, "animate");
    }
  });

  it("focuses the active nav link on compact-menu open for immediate keyboard navigation and auto-closes when leaving 200% zoom", async () => {
    const user = userEvent.setup();
    const media = createMutableMediaQuery(
      (q) => q.includes("max-width: 640px") || q.includes("max-width: 1023px"),
    );
    try {
      const { router, view } = renderApp(["/workbench"]);
      await screen.findByTestId("workbench-home");

      const menuBtn = screen.getByTestId("compact-nav-menu-trigger");
      await user.click(menuBtn);
      const navDrawer = await screen.findByRole("dialog", { name: "主导航" });

      // Active nav link gets initial focus so ArrowDown/Enter work immediately
      const workbenchLink = within(navDrawer).getByRole("link", {
        name: "工作台",
      });
      await waitFor(() => {
        expect(workbenchLink).toHaveFocus();
      });

      await user.keyboard("{ArrowDown}");
      expect(
        within(navDrawer).getByRole("link", { name: "资料与记忆" }),
      ).toHaveFocus();

      // Leaving 200% zoom closes compact-nav drawer cleanly instead of leaving it orphaned
      media.update(() => false);
      await waitFor(() => {
        expect(screen.getByTestId("app-shell")).toHaveAttribute(
          "data-shell-mode",
          "wide",
        );
        expect(
          screen.queryByRole("dialog", { name: "主导航" }),
        ).not.toBeInTheDocument();
      });
      expect(screen.getByTestId("side-navigation")).toBeVisible();
      expect(router.state.location.pathname).toBe("/workbench");
      view.unmount();
    } finally {
      media.restore();
    }
  });

  it("restores Escape focus to the live shell entry when viewport crosses icon-rail <-> compact-menu while System & Safety is open", async () => {
    const user = userEvent.setup();
    const media = createMutableMediaQuery((q) =>
      q.includes("max-width: 1023px"),
    );
    try {
      const { view } = renderApp(["/workbench"]);
      await screen.findByTestId("workbench-home");

      await user.click(screen.getByTestId("system-safety-trigger"));
      await screen.findByRole("dialog", { name: "系统与安全" });

      // Shrink into 200% zoom compact-menu while drawer stays open
      media.update(
        (q) =>
          q.includes("max-width: 640px") || q.includes("max-width: 1023px"),
      );
      await waitFor(() => {
        expect(screen.getByTestId("app-shell")).toHaveAttribute(
          "data-shell-mode",
          "compact-menu",
        );
      });

      await user.keyboard("{Escape}");
      await waitFor(() => {
        expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
      });
      await waitFor(() => {
        expect(screen.getByTestId("compact-nav-menu-trigger")).toHaveFocus();
      });
      view.unmount();
    } finally {
      media.restore();
    }
  });

  it("resets CommandPalette query and alert when toggled closed via Cmd/Ctrl+K, respects IME composition, and scrolls active option into view", async () => {
    const user = userEvent.setup();
    const { router, view } = renderApp(["/workbench"]);
    await screen.findByTestId("workbench-home");

    const scrollSpy = vi.fn();
    Object.defineProperty(HTMLElement.prototype, "scrollIntoView", {
      configurable: true,
      value: scrollSpy,
    });

    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    const dialog = await screen.findByRole("dialog", {
      name: "全局导航与命令",
    });
    const input = within(dialog).getByRole("combobox", {
      name: "输入本地页面或软件名称",
    });

    // Repeated Ctrl+K does not immediately flicker the dialog closed
    fireEvent.keyDown(window, { key: "k", ctrlKey: true, repeat: true });
    expect(
      screen.getByRole("dialog", { name: "全局导航与命令" }),
    ).toBeVisible();

    // IME composing Enter must not execute navigation or close palette
    fireEvent.keyDown(input, { key: "Enter", isComposing: true });
    expect(
      screen.getByRole("dialog", { name: "全局导航与命令" }),
    ).toBeVisible();
    expect(router.state.location.pathname).toBe("/workbench");

    // Keyboard End scrolls last option into view
    scrollSpy.mockClear();
    await user.keyboard("{End}");
    await waitFor(() => {
      expect(scrollSpy).toHaveBeenCalled();
    });

    // Trigger paste alert, then close via Ctrl+K toggle; reopening must be clean
    fireEvent.paste(input);
    expect(within(dialog).getByRole("alert")).toBeVisible();
    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    await waitFor(() => {
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    });

    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    const reopened = await screen.findByRole("dialog", {
      name: "全局导航与命令",
    });
    expect(within(reopened).queryByRole("alert")).not.toBeInTheDocument();
    expect(
      within(reopened).getByRole("combobox", {
        name: "输入本地页面或软件名称",
      }),
    ).toHaveValue("");
    view.unmount();
  });

  it("keeps System & Safety theme pressed state synchronized after ThemeToggle changes", async () => {
    const user = userEvent.setup();
    applyTheme("light");
    persistTheme("light");

    const { view } = renderApp(["/workbench"]);
    await screen.findByTestId("workbench-home");

    const safetyTrigger = screen.getByTestId("system-safety-trigger");
    expect(safetyTrigger).toHaveAttribute("aria-expanded", "false");

    await user.click(safetyTrigger);
    const drawer = await screen.findByRole("dialog", { name: "系统与安全" });
    expect(safetyTrigger).toHaveAttribute("aria-expanded", "true");
    expect(
      within(drawer).getByRole("button", { name: "暖纸白（浅色）" }),
    ).toHaveAttribute("aria-pressed", "true");

    await user.keyboard("{Escape}");
    await waitFor(() => {
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    });
    expect(safetyTrigger).toHaveAttribute("aria-expanded", "false");

    // Toggle theme via sidebar ThemeToggle while System & Safety stays mounted
    await user.click(screen.getByTestId("theme-toggle"));
    expect(document.documentElement.dataset.theme).toBe("dark");

    await user.click(safetyTrigger);
    const reopened = await screen.findByRole("dialog", { name: "系统与安全" });
    expect(
      within(reopened).getByRole("button", { name: "深石墨（深色）" }),
    ).toHaveAttribute("aria-pressed", "true");
    expect(
      within(reopened).getByRole("button", { name: "暖纸白（浅色）" }),
    ).toHaveAttribute("aria-pressed", "false");
    view.unmount();
  });
});
