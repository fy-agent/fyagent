import { expect, test, type Locator } from "@playwright/test";
import { installRichTauriFeatureFixture } from "./support/features";

import {
  boxesOverlap,
  expectHealthyPage,
  expectNoHorizontalOverflow,
  monitorPageHealth,
  openRendererPage,
  requiredBox,
} from "./support";

const primaryNavContract = [
  { path: "/workbench", label: "工作台" },
  { path: "/knowledge/instructions?view=persona", label: "数字人格" },
  { path: "/connections/sources/models", label: "模型与账号" },
] as const;

const visibleControlTestIds = [
  "command-palette-trigger",
  "system-safety-trigger",
  "theme-toggle",
] as const;

const shellRegionTestIds = ["brand"] as const;

const windowControlNames = ["最小化", "最大化/还原", "关闭"] as const;

const primaryControlOrder = [
  ...primaryNavContract.map(({ path }) => "#" + path),
  "变更记录",
  "theme-toggle",
  "system-safety-trigger",
  "command-palette-trigger",
] as const;

function routeLink(navigation: Locator, label: string): Locator {
  return navigation.getByRole("link", { name: label, exact: true });
}

function escapedRegularExpression(value: string): string {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

test("keeps the 3-navigation shell visible, separate, and overflow-free", async ({
  page,
}) => {
  const health = monitorPageHealth(page);
  await openRendererPage(page, "/workbench");

  await expectNoHorizontalOverflow(page);

  const topBar = page.getByTestId("top-bar");
  const topBarFits = await topBar.evaluate(
    (element) => element.scrollWidth <= element.clientWidth + 1,
  );
  expect(topBarFits, "TopBar must not overflow horizontally").toBe(true);
  expect(
    await topBar.evaluate((element) =>
      Array.from(
        element.querySelectorAll(
          '[data-testid="brand"], [data-testid="tool-cluster"]',
        ),
      ).map((region) => region.getAttribute("data-testid")),
    ),
    "TopBar must expose only the real Brand surface",
  ).toEqual([...shellRegionTestIds]);
  await expect(topBar.getByRole("navigation", { name: "主导航" })).toHaveCount(
    1,
  );
  await expect(page.getByTestId("project-switcher")).toHaveCount(0);
  await expect(page.getByTestId("workspace-subnav")).toHaveCount(0);

  await expect(page.locator("[data-tauri-drag-region]")).toHaveCount(0);
  await expect(page.getByTestId("titlebar-drag-region")).toHaveCount(0);
  await expect(page.getByTestId("window-controls")).toHaveCount(0);
  for (const name of windowControlNames) {
    await expect(page.getByRole("button", { name })).toHaveCount(0);
  }

  const navigation = page.getByRole("navigation", { name: "主导航" });
  await expect(page.getByTestId("side-navigation")).toHaveCount(0);
  await expect(navigation.getByRole("link")).toHaveCount(3);
  await expect(navigation.locator('a[href="#/health"]')).toHaveCount(0);

  const primaryControls: Locator[] = [
    topBar.getByRole("button", { name: "变更记录" }),
  ];
  for (const { label } of primaryNavContract) {
    const link = routeLink(navigation, label);
    await expect(link).toBeVisible();
    primaryControls.push(link);
  }
  for (const testId of visibleControlTestIds) {
    const control = page.getByTestId(testId);
    await expect(control).toBeVisible();
    primaryControls.push(control);
  }

  const viewportSize = page.viewportSize();
  expect(viewportSize).not.toBeNull();
  for (const [index, control] of primaryControls.entries()) {
    const box = await requiredBox(control, `primary control ${index + 1}`);
    expect(box.x).toBeGreaterThanOrEqual(-1);
    expect(box.y).toBeGreaterThanOrEqual(-1);
    expect(box.x + box.width).toBeLessThanOrEqual(viewportSize!.width + 1);
    expect(box.y + box.height).toBeLessThanOrEqual(viewportSize!.height + 1);
  }

  await expect(page.getByTestId("liquid-glass-lens")).toHaveCount(0);

  const contentViewport = page.getByTestId("content-viewport");
  const contentBox = await requiredBox(contentViewport, "content viewport");
  const navigationBox = await requiredBox(navigation, "header navigation");
  expect(contentBox.width).toBeGreaterThan(0);
  expect(contentBox.height).toBeGreaterThan(0);
  expect(
    boxesOverlap(navigationBox, contentBox),
    "Header navigation must not overlap the content viewport",
  ).toBe(false);
  expect(
    await contentViewport.evaluate((element) => element.textContent?.trim()),
  ).not.toBe("");

  await expectHealthyPage(page, health);
});

test("keeps hash, selected link, and aria-current aligned for all 3 primary items", async ({
  page,
}) => {
  const health = monitorPageHealth(page);
  await openRendererPage(page, "/workbench");

  const navigation = page.getByRole("navigation", { name: "主导航" });
  for (const { path, label } of primaryNavContract) {
    const link = routeLink(navigation, label);
    await link.click();

    await expect(page).toHaveURL(
      new RegExp(`${escapedRegularExpression(`#${path}`)}$`),
    );
    await expect(link).toHaveAttribute("aria-current", "page");
    const selectedLinks = navigation.locator('a[aria-current="page"]');
    await expect(selectedLinks).toHaveCount(1);
    await expect(selectedLinks).toHaveText(label);
    await expect(page.getByTestId("liquid-glass-lens")).toHaveCount(0);
    await expect(page.getByTestId("content-viewport")).not.toHaveText("");
    await page.mouse.move(0, 0);
    await expect
      .poll(() =>
        link.evaluate((element) => {
          const style = getComputedStyle(element);
          return (
            style.borderBottomColor !== "rgba(0, 0, 0, 0)" &&
            parseFloat(style.borderBottomWidth) > 0
          );
        }),
      )
      .toBe(true);
  }

  await expectHealthyPage(page, health);
});

test("reaches every primary shell control with the keyboard in document order", async ({
  page,
}) => {
  const health = monitorPageHealth(page);
  await openRendererPage(page, "/workbench");

  expect(
    await page
      .getByTestId("app-shell")
      .evaluate(
        (element) =>
          Array.from(
            element.querySelectorAll<HTMLElement>(
              'a[href], button:not([disabled]), [tabindex]:not([tabindex="-1"])',
            ),
          ).filter(
            (control) =>
              control.tabIndex >= 0 &&
              control.closest('[data-testid="top-bar"]'),
          ).length,
      ),
    "Renderer shell must contain the complete 3-nav keyboard path",
  ).toBe(primaryControlOrder.length);

  const focusedControlIds: string[] = [];
  for (let index = 0; index < primaryControlOrder.length; index += 1) {
    await page.keyboard.press("Tab");
    focusedControlIds.push(
      (await page.evaluate(() => {
        const activeElement = document.activeElement;
        return (
          activeElement?.getAttribute("data-testid") ??
          activeElement?.getAttribute("href") ??
          activeElement?.getAttribute("aria-label")
        );
      })) ?? "",
    );
  }

  expect(focusedControlIds).toEqual([...primaryControlOrder]);

  await expectHealthyPage(page, health);
});

test("supports arrow key movement and reduced motion in the header", async ({
  page,
}) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  const health = monitorPageHealth(page);
  await openRendererPage(page, "/workbench");

  const navigation = page.getByRole("navigation", { name: "主导航" });
  const workbenchLink = routeLink(navigation, "工作台");
  await workbenchLink.focus();
  expect(
    await workbenchLink.evaluate(
      (element) => getComputedStyle(element).transitionDuration,
    ),
  ).toBe("0s");

  await page.keyboard.press("ArrowDown");
  const knowledgeLink = routeLink(navigation, "数字人格");
  await expect(knowledgeLink).toBeFocused();
  expect(
    await knowledgeLink.evaluate(
      (element) => getComputedStyle(element).outlineStyle,
    ),
  ).not.toBe("none");

  await page.keyboard.press("ArrowDown");
  await expect(routeLink(navigation, "模型与账号")).toBeFocused();

  await page.keyboard.press("End");
  await expect(routeLink(navigation, "模型与账号")).toBeFocused();

  await page.keyboard.press("Home");
  await expect(workbenchLink).toBeFocused();

  await expectHealthyPage(page, health);
});

test("keeps session search across module changes and takes untargeted software links to the model overview", async ({
  page,
}) => {
  await installRichTauriFeatureFixture(page);
  const health = monitorPageHealth(page);
  await openRendererPage(page, "/connections/software");
  await expect(page).toHaveURL(/#\/connections\/sources\/models$/);
  await expect(page.getByTestId("models-overview")).toBeVisible();
  const nav = page.getByRole("navigation", { name: "主导航" });
  await routeLink(nav, "工作台").click();
  const field = page.getByRole("searchbox", { name: "搜索会话" });
  await field.fill("fyagent");
  await routeLink(nav, "模型与账号").click();
  await expect(field).toBeHidden();
  await expect(page.getByTestId("models-overview")).toBeVisible();
  await routeLink(nav, "工作台").click();
  await expect(field).toHaveValue("fyagent");
  await expect(page.locator(".fy-feature-route-loading")).toHaveCount(0);
  await expectHealthyPage(page, health);
});

test("offers one migration entry without a composer or a launcher", async ({
  page,
}) => {
  await installRichTauriFeatureFixture(page);
  const health = monitorPageHealth(page);
  await openRendererPage(page, "/");
  await expect(page).toHaveURL(/#\/workbench$/);
  await expect(
    page.getByRole("heading", { name: "会话", exact: true }),
  ).toBeVisible();
  await expect(
    page.getByRole("button", {
      name: /在另一台电脑恢复|在 .* 中继续|划词改写|发送任务/,
    }),
  ).toHaveCount(0);
  await expect(page.locator("textarea")).toHaveCount(0);
  const trigger = page.getByRole("button", { name: "会话迁移" });
  await trigger.click();
  const dialog = page.getByRole("dialog", { name: "会话迁移" });
  for (const label of [/导出会话/, /导入会话/, /恢复记录/])
    await expect(dialog.getByRole("button", { name: label })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(trigger).toBeFocused();
  await expectHealthyPage(page, health);
});

test("opens login from the overview and can return without starting a login", async ({
  page,
}) => {
  await installRichTauriFeatureFixture(page);
  const health = monitorPageHealth(page);
  await openRendererPage(page, "/connections");
  const overview = page.getByTestId("models-overview");
  await expect(
    overview.getByRole("button", { name: "一键配置主流大模型" }),
  ).toBeVisible();
  await expect(
    overview.getByRole("button", { name: /克隆|导入.*连接|凭据仓/ }),
  ).toHaveCount(0);
  await overview.getByRole("button", { name: "添加账号" }).click();
  const login = page.getByRole("dialog", { name: "添加官方账号" });
  await expect(login).toBeVisible();
  await login.getByRole("button", { name: "取消" }).click();
  await page.getByRole("button", { name: "返回模型与账号" }).click();
  await expect(overview).toBeVisible();
  await expectNoHorizontalOverflow(page);
  await expectHealthyPage(page, health);
});
