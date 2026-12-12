import { expect, test, type Locator } from "@playwright/test";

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
  { path: "/knowledge/instructions", label: "资料与记忆" },
  { path: "/connections/software", label: "连接与能力" },
] as const;

const visibleControlTestIds = [
  "project-switcher",
  "command-palette-trigger",
  "system-safety-trigger",
  "theme-toggle",
] as const;

const shellRegionTestIds = ["brand"] as const;

const windowControlNames = ["最小化", "最大化/还原", "关闭"] as const;

const primaryControlOrder = [
  "project-switcher",
  "command-palette-trigger",
  "#/workbench",
  "#/knowledge/instructions",
  "#/connections/software",
  "system-safety-trigger",
  "theme-toggle",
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
  await expect(topBar.getByRole("navigation")).toHaveCount(0);

  await expect(page.locator("[data-tauri-drag-region]")).toHaveCount(0);
  await expect(page.getByTestId("titlebar-drag-region")).toHaveCount(0);
  await expect(page.getByTestId("window-controls")).toHaveCount(0);
  for (const name of windowControlNames) {
    await expect(page.getByRole("button", { name })).toHaveCount(0);
  }

  const navigation = page.getByRole("navigation", { name: "主导航" });
  await expect(navigation).toHaveAttribute("data-testid", "side-navigation");
  await expect(navigation.getByRole("link")).toHaveCount(3);
  await expect(navigation.locator('a[href="#/health"]')).toHaveCount(0);

  const primaryControls: Locator[] = [];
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
  const navigationBox = await requiredBox(navigation, "side navigation");
  expect(contentBox.width).toBeGreaterThan(0);
  expect(contentBox.height).toBeGreaterThan(0);
  expect(
    boxesOverlap(navigationBox, contentBox),
    "Side navigation must not overlap the content viewport",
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
    await expect(link).toHaveClass(/fy-side-navigation-item-selected/);
    await expect(page.getByTestId("content-viewport")).not.toHaveText("");

    const selectedLens = navigation.getByTestId("selection-lens");
    await expect(selectedLens).toHaveCount(1);
    await expect
      .poll(
        () =>
          selectedLens.evaluate((element) => {
            const style = getComputedStyle(element);
            return (
              style.borderColor !== "rgba(0, 0, 0, 0)" &&
              style.boxShadow !== "none" &&
              (style.backgroundColor !== "rgba(0, 0, 0, 0)" ||
                style.backgroundImage !== "none")
            );
          }),
        {
          message:
            "Selected navigation must settle on a CSS border, surface, and shadow",
        },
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
              control.closest(
                '[data-testid="top-bar"], [data-testid="side-navigation"]',
              ),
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
          activeElement?.getAttribute("href")
        );
      })) ?? "",
    );
  }

  expect(focusedControlIds).toEqual([...primaryControlOrder]);

  await expectHealthyPage(page, health);
});

test("supports arrow key movement and reduced motion in SideNavigation", async ({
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
  const knowledgeLink = routeLink(navigation, "资料与记忆");
  await expect(knowledgeLink).toBeFocused();
  expect(
    await knowledgeLink.evaluate(
      (element) => getComputedStyle(element).outlineStyle,
    ),
  ).not.toBe("none");

  await page.keyboard.press("ArrowDown");
  await expect(routeLink(navigation, "连接与能力")).toBeFocused();

  await page.keyboard.press("End");
  await expect(page.getByTestId("theme-toggle")).toBeFocused();

  await page.keyboard.press("Home");
  await expect(workbenchLink).toBeFocused();

  await expectHealthyPage(page, health);
});

test("keeps the Software page mounted and skips the loading flash when switching to Models", async ({
  page,
}) => {
  const health = monitorPageHealth(page);
  await openRendererPage(page, "/connections/software");

  const subnav = page.getByTestId("workspace-subnav");
  await subnav.getByRole("link", { name: "来源与账号", exact: true }).click();
  await expect(page).toHaveURL(/#\/connections\/sources\/auth/);
  await subnav.getByRole("link", { name: "模型配置", exact: true }).click();

  await expect(page).toHaveURL(/#\/connections\/sources\/models/);
  await expect(page.getByTestId("models-page")).toBeVisible();
  await expect(page.locator(".fy-feature-route-loading")).toHaveCount(0);
  await expect(page.getByTestId("agents-page")).toBeHidden();

  await subnav.getByRole("link", { name: "软件列表", exact: true }).click();
  await expect(page).toHaveURL(/#\/connections\/software/);
  await expect(page.getByTestId("agents-page")).toBeVisible();
  await expect(page.getByTestId("models-page")).toBeHidden();
  await expect(page.locator(".fy-feature-route-loading")).toHaveCount(0);

  await expectHealthyPage(page, health);
});
