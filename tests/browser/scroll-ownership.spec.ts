import { expect, test, type Locator, type Page } from "@playwright/test";
import { installRichTauriFeatureFixture } from "./support/features";
import {
  expectHealthyPage,
  expectNoHorizontalOverflow,
  monitorPageHealth,
  openRendererPage,
} from "./support";

const conciseViews = [
  {
    id: "agents",
    route: "/agents?target=codex&section=skills",
    ready: ".fy-agent-resource-full-list",
  },
  { id: "auth", route: "/auth", ready: ".fy-auth-detail-header" },
  {
    id: "models",
    route: "/models?target=codex",
    ready: ".fy-models-config-panel",
  },
  { id: "skills", route: "/skills", ready: ".fy-feature-detail-header" },
  { id: "mcp", route: "/mcp", ready: ".fy-feature-detail-header" },
  { id: "prompts", route: "/prompts", ready: ".fy-prompts-editor-content" },
  { id: "memory", route: "/memory", ready: ".fy-memory-editor-textarea" },
] as const;

for (const theme of ["light", "dark"] as const) {
  test(`${theme} concise secondary views preserve content, controls and readable type`, async ({
    page,
  }, info) => {
    test.setTimeout(60_000);
    await page.emulateMedia({ reducedMotion: "reduce" });
    await page.addInitScript(
      (theme) => localStorage.setItem("fyagent-theme", theme),
      theme,
    );
    await installLongFixture(page);
    const health = monitorPageHealth(page);
    for (const view of conciseViews) {
      await openRendererPage(page, view.route);
      const scope = page.getByTestId(`${view.id}-page`);
      await expect(scope.locator(view.ready).first()).toBeVisible();
      // A pending official login is valid fixture state, not page loading.
      await expect(
        scope.locator(".fy-control-empty .fy-control-spinner"),
      ).toHaveCount(0);
      await expect(scope.getByText("暂无说明", { exact: true })).toHaveCount(0);
      await expect(scope.getByRole("region", { name: "当前分配" })).toHaveCount(
        0,
      );
      if (view.id === "skills" || view.id === "mcp") {
        await expect(scope.locator(".fy-feature-intro")).toHaveCSS(
          "font-size",
          "14px",
        );
        await expect(scope.locator(".fy-feature-info-card")).toHaveCount(1);
        await expect(
          scope.locator(".fy-feature-assignments:visible").getByRole("switch"),
        ).toHaveCount(7);
        const installationToggle = scope.getByRole("button", {
          name: "安装信息",
        });
        const installationPanel = scope.locator(".fy-collapsible-panel");
        await expect(installationToggle).toHaveAttribute(
          "aria-expanded",
          "false",
        );
        await expect(installationPanel).toHaveAttribute("aria-hidden", "true");
        await expect(installationPanel).toHaveCSS("height", "0px");
        await page.screenshot({
          path: `node_modules/.cache/concise-renderer/screenshots/${info.project.name}-${theme}-${view.id}-collapsed.jpg`,
          type: "jpeg",
          quality: 75,
        });
        await installationToggle.focus();
        await page.keyboard.press("Enter");
        await expect(installationToggle).toHaveAttribute(
          "aria-expanded",
          "true",
        );
        await expect(installationPanel).not.toHaveAttribute("aria-hidden");
        await expect(scope.locator(".fy-feature-definition")).toBeVisible();
        await page.screenshot({
          path: `node_modules/.cache/concise-renderer/screenshots/${info.project.name}-${theme}-${view.id}-expanded.jpg`,
          type: "jpeg",
          quality: 75,
        });
        await page.keyboard.press("Space");
        await expect(installationToggle).toHaveAttribute(
          "aria-expanded",
          "false",
        );
        await expect(installationPanel).toHaveAttribute("inert", "");
      }
      if (view.id === "memory") {
        await expect(scope.getByText("已读取", { exact: true })).toHaveCount(0);
        await expect(scope.locator(".fy-memory-editor-head h2")).toHaveCSS(
          "font-size",
          "16px",
        );
        const tools = scope.locator(".fy-memory-editor-tools");
        const panelWidth = await scope
          .locator(".fy-memory-editor-panel")
          .evaluate((node) => node.getBoundingClientRect().width);
        if (panelWidth >= 350) {
          const tops = await tools
            .getByRole("button")
            .evaluateAll((nodes) =>
              nodes.map((node) => node.getBoundingClientRect().top),
            );
          expect(tops.length).toBeGreaterThan(1);
          expect(Math.max(...tops) - Math.min(...tops)).toBeLessThanOrEqual(1);
        }
        await expect(
          scope.getByRole("textbox", { name: "记忆内容", exact: true }),
        ).toHaveValue(/Long memory fixture line/);
      }
      if (view.id === "prompts") {
        await expect(
          scope.getByRole("textbox", { name: "内容", exact: true }),
        ).toHaveValue(/Long prompt line/);
      }
      await expectNoHorizontalOverflow(page);
      await page.screenshot({
        path: `node_modules/.cache/concise-renderer/screenshots/${info.project.name}-${theme}-${view.id}.jpg`,
        type: "jpeg",
        quality: 75,
      });
    }
    await expectHealthyPage(page, health);
  });
}

async function installLongFixture(page: Page) {
  await installRichTauriFeatureFixture(page);
  await page.addInitScript(() => {
    const invoke = window.__TAURI_INTERNALS__.invoke;
    window.__TAURI_INTERNALS__.invoke = async (command, payload) => {
      if (command === "get_prompts") {
        return Object.fromEntries(
          Array.from({ length: 40 }, (_, i) => [
            `scroll-${i}`,
            {
              id: `scroll-${i}`,
              name: `Scroll Prompt ${i}`,
              content: "Long prompt line\n".repeat(250),
              enabled: false,
            },
          ]),
        );
      }
      if (command === "get_current_prompt_file_content") return null;
      if (command === "read_workspace_file" || command === "get_hermes_memory")
        return "Long memory fixture line\n".repeat(250);
      if (command === "list_daily_memory_files") return [];
      if (command === "get_hermes_memory_limits")
        return {
          memory: 2200,
          user: 1400,
          memoryEnabled: true,
          userEnabled: true,
        };
      const result = await invoke(command, payload);
      if (command === "managed_auth_get_overview") {
        const overview = result as {
          accounts: Array<{ billingIdentity: { workspaceLabel: string } }>;
        };
        const sample = overview.accounts[0];
        return {
          ...overview,
          accounts: [
            ...overview.accounts,
            ...Array.from({ length: 38 }, (_, i) => {
              const accountId = `ma1:${(i + 1).toString(16).padStart(32, "0")}`;
              return {
                ...sample,
                accountId,
                billingIdentity: {
                  ...sample.billingIdentity,
                  memberTag: accountId.slice(-8),
                },
                login: `scroll-account-${i}@example.test`,
                isDefault: false,
                connectedConsumerCount: 0,
              };
            }),
          ],
        };
      }
      if (command === "get_workbuddy_model_ids")
        return {
          ...(result as Record<string, unknown>),
          ids: Array.from({ length: 80 }, (_, i) => `fixture-model-${i}`),
        };
      if (command === "get_installed_skills") {
        const sample = (result as Array<Record<string, unknown>>)[0];
        return Array.from({ length: 40 }, (_, i) => ({
          ...sample,
          id: `scroll-${i}`,
          name: `Scroll Skill ${i}`,
          directory: `scroll-${i}`,
        }));
      }
      if (command === "get_mcp_servers") {
        const sample = Object.values(
          result as Record<string, Record<string, unknown>>,
        )[0];
        return Object.fromEntries(
          Array.from({ length: 40 }, (_, i) => [
            `scroll-${i}`,
            { ...sample, id: `scroll-${i}`, name: `Scroll MCP ${i}` },
          ]),
        );
      }
      if (command === "search_skillhub") {
        return {
          skills: Array.from({ length: 20 }, (_, i) => ({
            key: `market-${i}`,
            slug: `market-${i}`,
            name: `Market Skill ${i}`,
            description: "Long catalogue fixture. ".repeat(8),
            directory: `market-${i}`,
            repoOwner: "fixture",
            repoName: "skills",
            repoBranch: "main",
            homepageUrl: "https://example.test/skills",
          })),
          totalCount: 20,
          query: "",
          categories: [],
        };
      }
      return result;
    };
  });
}

async function wheelInside(page: Page, area: Locator, delta: number) {
  // Intersect every clipping ancestor, not just the window: a short editor
  // may expose only the top of a long textarea. Hit-test again after scrolling.
  const reachablePoint = () =>
    area.evaluate((node, direction) => {
      const box = node.getBoundingClientRect();
      let left = Math.max(0, box.left);
      let right = Math.min(innerWidth, box.right);
      let top = Math.max(0, box.top);
      let bottom = Math.min(innerHeight, box.bottom);
      for (
        let parent = node.parentElement;
        parent;
        parent = parent.parentElement
      ) {
        const style = getComputedStyle(parent);
        const rect = parent.getBoundingClientRect();
        if (/auto|scroll|hidden|clip/.test(style.overflowX)) {
          left = Math.max(left, rect.left + parent.clientLeft);
          right = Math.min(
            right,
            rect.left + parent.clientLeft + parent.clientWidth,
          );
        }
        if (/auto|scroll|hidden|clip/.test(style.overflowY)) {
          top = Math.max(top, rect.top + parent.clientTop);
          bottom = Math.min(
            bottom,
            rect.top + parent.clientTop + parent.clientHeight,
          );
        }
      }
      if (right - left < 4 || bottom - top < 4) return null;
      const inset = Math.min(6, (right - left) / 4);
      for (const yRatio of [0.5, 0.1, 0.9]) {
        for (const x of [(left + right) / 2, left + inset, right - inset]) {
          const point = {
            x,
            y: top + (bottom - top) * yRatio,
          };
          const hit = document.elementFromPoint(point.x, point.y);
          if (!hit || (hit !== node && !node.contains(hit))) continue;
          // Match the physical receiver, including empty/exhausted descendants
          // whose contain/none overscroll rule blocks chaining to this owner.
          let owner: Element | null = hit;
          while (owner) {
            const style = getComputedStyle(owner);
            if (/auto|scroll/.test(style.overflowY)) {
              const hasRange =
                direction < 0
                  ? owner.scrollTop > 1
                  : owner.scrollTop <
                    owner.scrollHeight - owner.clientHeight - 1;
              if (hasRange || /contain|none/.test(style.overscrollBehaviorY))
                break;
            }
            owner = owner.parentElement;
          }
          if (owner === node) return point;
        }
      }
      return null;
    }, Math.sign(delta));
  await expect
    .poll(reachablePoint, {
      message: "Wheel target must hit its visible scroll owner",
    })
    .not.toBeNull();
  const point = (await reachablePoint())!;
  expect(
    point,
    "Wheel receiver must remain reachable before moving the mouse",
  ).not.toBeNull();
  await page.mouse.move(point.x, point.y);
  await page.mouse.wheel(0, delta);
}

for (const theme of ["light", "dark"] as const)
  for (const [route, label, name] of [
    ["skills", "已安装 Skills 列表", "Scroll Skill 39"],
    ["mcp", "MCP 列表", "Scroll MCP 39"],
  ] as const) {
    test(`${route} ${theme} installed list is reachable by wheel and keyboard, not programmatic scrolling`, async ({
      page,
    }, info) => {
      await installLongFixture(page);
      await page.addInitScript(
        (theme) => localStorage.setItem("fyagent-theme", theme),
        theme,
      );
      const health = monitorPageHealth(page);
      await openRendererPage(page, `/${route}`);
      const area = page.getByRole("region", { name: label, exact: true });
      const tail = area.getByRole("button", { name: new RegExp(name) });
      await expect(area).toBeVisible();
      await info.attach("scroll-chain", {
        body: JSON.stringify(
          await area.evaluate((node) => {
            const chain = [];
            for (
              let n: HTMLElement | null = node as HTMLElement;
              n;
              n = n.parentElement
            ) {
              chain.push({
                name: n.className,
                height: n.clientHeight,
                scroll: n.scrollHeight,
                overflow: getComputedStyle(n).overflowY,
              });
            }
            return chain;
          }),
        ),
        contentType: "application/json",
      });
      await expect(tail).not.toBeInViewport();
      await wheelInside(page, area, 12_000);
      await expect(tail).toBeInViewport();
      await wheelInside(page, area, -12_000);
      const first = area.getByRole("button").first();
      await expect(first).toBeInViewport();
      await first.focus();
      await page.keyboard.press("End");
      await expect(tail).toBeInViewport();
      await page.getByRole("tab", { name: "发现", exact: true }).click();
      await page.getByRole("tab", { name: "已安装", exact: true }).click();
      await wheelInside(page, area, 12_000);
      await expect(tail).toBeInViewport();
      await expectHealthyPage(page, health);
    });
  }

test("Skills discovery keeps its own bounded scroll region after tab switches", async ({
  page,
}) => {
  await installLongFixture(page);
  const health = monitorPageHealth(page);
  await openRendererPage(page, "/skills");
  for (let visit = 0; visit < 2; visit++) {
    await page.getByRole("tab", { name: "发现", exact: true }).click();
    const area = page.locator(".fy-feature-discovery-scroll");
    const tail = page.getByText("Market Skill 19", { exact: true });
    await expect(tail).toBeAttached();
    await wheelInside(page, area, 18_000);
    await expect(tail).toBeInViewport();
    await page.getByRole("tab", { name: "已安装", exact: true }).click();
    await expect(
      page.getByRole("region", { name: "已安装 Skills 列表", exact: true }),
    ).toBeVisible();
  }
  await expectHealthyPage(page, health);
});

for (const route of [
  "agents",
  "auth",
  "models?target=workbuddy",
  "prompts",
  "memory",
]) {
  test(`${route} has a reachable native scroll owner for its populated content`, async ({
    page,
  }, info) => {
    await installLongFixture(page);
    await openRendererPage(page, `/${route}`);
    const root = page.getByTestId(`${route.split("?")[0]}-page`);
    await expect(root).toBeVisible();
    if (route.startsWith("models")) {
      await root
        .getByRole("button", { name: /当前已有的第三方模型 ID/ })
        .click();
      const existing = root.getByRole("region", {
        name: "当前已有的第三方模型 ID",
      });
      const expand = existing.getByRole("button", {
        name: "展开全部 (80)",
        exact: true,
      });
      await expect(expand).toHaveAttribute("aria-expanded", "false");
      const last = existing.getByText("fixture-model-79", { exact: true });
      await expect(last).not.toBeAttached();
      await expand.click();
      await expect(
        existing.getByRole("button", { name: "收起部分模型" }),
      ).toHaveAttribute("aria-expanded", "true");
      await expect(last).toBeAttached();
      await expect(existing.locator(".fy-models-chip code")).toHaveText(
        Array.from({ length: 80 }, (_, index) => "fixture-model-" + index),
      );
      await expect
        .poll(() =>
          root
            .locator(".fy-collapsible-panel")
            .first()
            .evaluate((n) => (n as HTMLElement).style.height),
        )
        .toBe("auto");
    }
    // Read layout to choose an actual overflowing owner. Never change scrollTop
    // or force auto-positioning; the only movement comes from physical wheel.
    // Flow pages deliberately scroll their ancestor viewport; include it,
    // rather than incorrectly requiring every route to add a nested scroller.
    const accounts =
      route === "auth"
        ? root.getByRole("region", { name: "官方账号列表" })
        : null;
    if (accounts) {
      await expect(accounts.getByRole("listitem")).toHaveCount(40);
      await expect(accounts.getByRole("listitem").last()).not.toBeInViewport();
    }
    const owners =
      accounts ??
      page.locator(
        '[data-testid="content-viewport"], [data-testid="content-viewport"] *',
      );
    const eligible = async () =>
      owners.evaluateAll((nodes) =>
        nodes
          .map((node, index) => {
            const element = node as HTMLElement;
            const b = element.getBoundingClientRect();
            return {
              index,
              name: element.className,
              overflow: getComputedStyle(element).overflowY,
              excess: element.scrollHeight - element.clientHeight,
              top: b.top,
              bottom: b.bottom,
              width: b.width,
              height: b.height,
            };
          })
          .filter(
            (b) =>
              /auto|scroll/.test(b.overflow) &&
              b.excess > 80 &&
              b.width > 30 &&
              b.height > 60 &&
              b.top < innerHeight - 70 &&
              b.bottom > 140,
          ),
      );
    await expect.poll(async () => (await eligible()).length).toBeGreaterThan(0);
    const candidates = await eligible();
    const owner = owners.nth(candidates.at(-1)!.index);
    await info.attach("native-scroll-owner", {
      body: JSON.stringify(candidates),
      contentType: "application/json",
    });
    await wheelInside(page, owner, 100_000);
    await expect
      .poll(() => owner.evaluate((n) => n.scrollTop))
      .toBeGreaterThan(20);
    await expect
      .poll(() =>
        owner.evaluate((n) =>
          Math.abs(n.scrollHeight - n.clientHeight - n.scrollTop),
        ),
      )
      .toBeLessThan(2);
    if (accounts) {
      await expect(accounts.getByRole("listitem").last()).toBeInViewport();
    }
    await wheelInside(page, owner, -100_000);
    await expect.poll(() => owner.evaluate((n) => n.scrollTop)).toBeLessThan(2);
    if (accounts) {
      await expect(accounts.getByRole("listitem").first()).toBeInViewport();
    }
  });
}
