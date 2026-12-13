import { expect, test, type Locator, type Page } from "@playwright/test";

import {
  expectHealthyPage,
  expectNoHorizontalOverflow,
  monitorPageHealth,
  openRendererPage,
  requiredBox,
  tabToTestId,
} from "./support";
import { sampleTextContrast } from "./support/visual";

async function expectSolidSurface(
  locator: Locator,
  backgroundToken: string,
  borderToken: string,
) {
  await expect(locator).toBeVisible();
  const treatment = await locator.evaluate(
    (element, [surface, border]) => {
      const style = getComputedStyle(element);
      // Resolve CSS tokens and the computed colours into the same representation.
      const context = document.createElement("canvas").getContext("2d")!;
      function color(value: string) {
        if (!CSS.supports("color", value))
          throw new Error("Missing surface color");
        context.fillStyle = value;
        return context.fillStyle;
      }
      return {
        background: color(style.backgroundColor),
        expectedBackground: color(style.getPropertyValue(surface).trim()),
        border: color(style.borderTopColor),
        expectedBorder: color(style.getPropertyValue(border).trim()),
        borderWidth: parseFloat(style.borderTopWidth),
        borderStyle: style.borderTopStyle,
        backdrop:
          style.backdropFilter ||
          style.getPropertyValue("-webkit-backdrop-filter"),
        image: style.backgroundImage,
        shadow: style.boxShadow,
      };
    },
    [backgroundToken, borderToken],
  );
  // An opaque sRGB canvas fill serializes as #rrggbb. Reject translucent backing
  // even if a theme accidentally makes the reference token translucent too.
  expect(treatment.background).toMatch(/^#[0-9a-f]{6}$/);
  expect(treatment.background).toBe(treatment.expectedBackground);
  expect(treatment.border).toMatch(/^#[0-9a-f]{6}$/);
  expect(treatment.border).toBe(treatment.expectedBorder);
  expect(treatment.borderWidth).toBeGreaterThanOrEqual(1);
  expect(treatment.borderStyle).toBe("solid");
  expect(treatment.backdrop).toBe("none");
  expect(treatment.image).toBe("none");
  expect(treatment.shadow).not.toBe("none");
}

async function expectLabSelection(page: Page, label = "已启用") {
  // The legacy optics demo wraps a label. The live selected tab owns the frame.
  const sample = page.getByTestId("liquid-glass-lens");
  await expect(sample).toHaveCount(1);
  await expect(sample).toBeVisible();
  const scope = page.locator('[data-selection-lens-group="ui-lab-tabs"]');
  const active = scope.getByRole("tab", { name: label, selected: true });
  await expect(active).toHaveAttribute("data-state", "active");
  const lens = scope.getByTestId("selection-lens");
  await expect(lens).toHaveCount(1);
  await expectSolidSurface(lens, "--fy-selected-bg", "--fy-selected-border");
  await expect
    .poll(() =>
      lens.evaluate((node) => {
        const current = node
          .parentElement!.querySelector('[role="tab"][aria-selected="true"]')!
          .getBoundingClientRect();
        const frame = node.getBoundingClientRect();
        return Math.max(
          Math.abs(frame.left - current.left),
          Math.abs(frame.top - current.top),
          Math.abs(frame.width - current.width),
          Math.abs(frame.height - current.height),
        );
      }),
    )
    .toBeLessThan(1.5);
  const specimen = await sampleTextContrast(
    page,
    '[data-testid="liquid-glass-lens"]',
  );
  expect(specimen.map((sample) => sample.text)).toEqual(["推荐功能"]);
  expect(specimen[0].ratio).toBeGreaterThanOrEqual(4.5);

  // A native button face can cover an otherwise correctly styled frame.
  const fill = await lens.evaluate((node) =>
    getComputedStyle(node).backgroundColor.match(/\d+/g)!.map(Number),
  );
  const selected = await sampleTextContrast(
    page,
    '[data-selection-lens-group="ui-lab-tabs"] [aria-selected="true"]',
  );
  expect(selected.map((sample) => sample.text)).toEqual([label]);
  expect(selected[0].samples.map((point) => point.background)).toEqual([
    fill,
    fill,
    fill,
  ]);
  expect(selected[0].ratio).toBeGreaterThanOrEqual(4.5);
}

for (const theme of ["light", "dark"]) {
  test(`UI Lab paints the selected tab after keyboard navigation in ${theme} mode`, async ({
    page,
  }) => {
    await page.addInitScript(
      (value) => localStorage.setItem("fyagent-theme", value),
      theme,
    );
    await openRendererPage(page, "/__dev/ui-lab");
    await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
    const tabs = page.getByRole("tablist", { name: "功能状态" });
    const enabled = tabs.getByRole("tab", { name: "已启用" });
    const settings = tabs.getByRole("tab", { name: "待设置" });
    await enabled.focus();
    await page.keyboard.press("ArrowRight");
    await expect(settings).toBeFocused();
    await expectLabSelection(page, "待设置");
    await page.keyboard.press("ArrowLeft");
    await expect(enabled).toBeFocused();
    await expectLabSelection(page);
  });
}

function maximumTransitionSeconds(value: string): number {
  return Math.max(
    ...value.split(",").map((duration) => {
      const normalized = duration.trim();
      const amount = Number.parseFloat(normalized);
      return normalized.endsWith("ms") ? amount / 1_000 : amount;
    }),
  );
}

test("exercises UI Lab overlays, focus treatment, long labels, and solid surfaces", async ({
  page,
}) => {
  const health = monitorPageHealth(page);
  await openRendererPage(page, "/__dev/ui-lab");

  const navigation = page.getByRole("navigation", { name: "主导航" });
  await expect(navigation.locator('a[aria-current="page"]')).toHaveCount(0);

  await expectLabSelection(page);
  await expectSolidSurface(
    navigation,
    "--fy-surface-subtle",
    "--fy-border-subtle",
  );

  const glassButton = page.getByTestId("ui-lab-glass-button");
  await expect(glassButton).toBeVisible();
  await expect(glassButton).toHaveAccessibleName("开始管理");
  await expectSolidSurface(
    glassButton,
    "--fy-surface-primary",
    "--fy-border-control",
  );

  const tooltipTrigger = page.getByTestId("ui-lab-tooltip-trigger");
  await tooltipTrigger.hover();
  const tooltipContent = page.getByTestId("ui-lab-tooltip-content");
  await expect(tooltipContent).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(tooltipContent).toHaveCount(0);

  const popoverTrigger = page.getByTestId("ui-lab-popover-trigger");
  await popoverTrigger.click();
  const popoverContent = page.getByTestId("ui-lab-popover-content");
  await expectSolidSurface(
    popoverContent,
    "--fy-surface-dialog",
    "--fy-border-control",
  );
  const popoverBox = await requiredBox(popoverContent, "UI Lab popover");
  const viewportSize = page.viewportSize();
  expect(viewportSize).not.toBeNull();
  expect(popoverBox.x).toBeGreaterThanOrEqual(-1);
  expect(popoverBox.y).toBeGreaterThanOrEqual(-1);
  expect(popoverBox.x + popoverBox.width).toBeLessThanOrEqual(
    viewportSize!.width + 1,
  );
  expect(popoverBox.y + popoverBox.height).toBeLessThanOrEqual(
    viewportSize!.height + 1,
  );
  expect(
    await popoverContent.evaluate((element) => {
      const contentViewport = document.querySelector(
        '[data-testid="content-viewport"]',
      );
      return contentViewport ? !contentViewport.contains(element) : false;
    }),
    "Popover content must be portaled outside the clipping content surface",
  ).toBe(true);
  await page.keyboard.press("Escape");
  await expect(popoverContent).toHaveCount(0);
  await expect(popoverTrigger).toBeFocused();

  await tabToTestId(page, "ui-lab-focus-target");
  const focusTarget = page.getByTestId("ui-lab-focus-target");
  await expect(focusTarget).toBeFocused();
  expect(
    await focusTarget.evaluate((element) => element.matches(":focus-visible")),
  ).toBe(true);
  const focusTreatment = await focusTarget.evaluate((element) => {
    const style = getComputedStyle(element);
    return {
      outlineStyle: style.outlineStyle,
      outlineWidth: Number.parseFloat(style.outlineWidth),
      boxShadow: style.boxShadow,
    };
  });
  expect(
    (focusTreatment.outlineStyle !== "none" &&
      focusTreatment.outlineWidth > 0) ||
      focusTreatment.boxShadow !== "none",
    "Keyboard focus must have a visible outline or ring",
  ).toBe(true);

  const longLabels = page.getByTestId("ui-lab-long-labels");
  await expect(longLabels).toBeVisible();
  const longLabelText = (await longLabels.textContent()) ?? "";
  expect(longLabelText.length).toBeGreaterThan(24);
  expect(longLabelText).toMatch(/[\u4e00-\u9fff]/);

  await page.emulateMedia({ reducedMotion: "reduce" });
  await expectLabSelection(page);
  const reducedTransitionDuration = await focusTarget.evaluate(
    (element) => getComputedStyle(element).transitionDuration,
  );
  expect(
    maximumTransitionSeconds(reducedTransitionDuration),
    "Reduced motion must remove perceptual control transitions without removing state",
  ).toBeLessThanOrEqual(0.001);

  await expectNoHorizontalOverflow(page);
  await expectHealthyPage(page, health);
});
