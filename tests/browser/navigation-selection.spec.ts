import { expect, test } from "@playwright/test";

import {
  expectHealthyPage,
  monitorPageHealth,
  openRendererPage,
} from "./support";
import { installRichTauriFeatureFixture } from "./support/features";

test("keeps the selection frame on the current primary link after real navigation clicks", async ({
  page,
}) => {
  await page.emulateMedia({ reducedMotion: "no-preference" });
  const health = monitorPageHealth(page);
  await installRichTauriFeatureFixture(page);
  await openRendererPage(page, "/workbench");

  const navigation = page.getByRole("navigation", { name: "主导航" });
  const track = navigation.locator(".fy-side-navigation-track");
  const destinations = [
    ["/workbench", "工作台"],
    ["/knowledge/instructions", "资料与记忆"],
    ["/connections/software", "连接与能力"],
    ["/workbench", "工作台"],
  ] as const;

  for (const [path, label] of destinations) {
    await test.step(label, async () => {
      await navigation.getByRole("link", { name: label, exact: true }).click();
      await expect(page).toHaveURL(new RegExp(`#${path}$`));
      const currentLink = navigation.locator('a[aria-current="page"]');
      await expect(currentLink).toHaveCount(1);
      await expect(currentLink).toHaveText(label);
      await expect(navigation.getByTestId("selection-lens")).toHaveCount(1);

      await expect
        .poll(
          () =>
            track.evaluate((element) => {
              const selected = element.querySelector('[aria-current="page"]');
              const lens = element.querySelector(":scope > .fy-selection-lens");
              if (!selected || !lens) return Infinity;
              const target = selected.getBoundingClientRect();
              const frame = lens.getBoundingClientRect();
              // SideNavigation's shared frame is inset by 1px on every edge.
              return Math.max(
                Math.abs(target.left + 1 - frame.left),
                Math.abs(target.top + 1 - frame.top),
                Math.abs(target.width - 2 - frame.width),
                Math.abs(target.height - 2 - frame.height),
              );
            }),
          { message: `The selection frame must align with current ${label}` },
        )
        .toBeLessThan(1.5);
    });
  }

  // Navigating between sub-routes inside 连接与能力 keeps the primary SelectionLens aligned.
  await navigation
    .getByRole("link", { name: "连接与能力", exact: true })
    .click();
  await expect(page).toHaveURL(/#\/connections\/software$/);
  const subnav = page.getByTestId("workspace-subnav");
  await subnav.getByRole("link", { name: "来源与账号", exact: true }).click();
  await expect(page).toHaveURL(/#\/connections\/sources\/auth$/);
  await expect(navigation.locator('a[aria-current="page"]')).toHaveText(
    "连接与能力",
  );

  await expectHealthyPage(page, health);
});
