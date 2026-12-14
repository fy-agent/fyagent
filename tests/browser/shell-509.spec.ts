import { expect, test } from "@playwright/test";

import {
  expectHealthyPage,
  expectNoHorizontalOverflow,
  monitorPageHealth,
  openRendererPage,
} from "./support";
import { installRichTauriFeatureFixture } from "./support/features";

test.describe("Issue #509 3-navigation shell, responsive modes, safe #515 palette and AC-B4 legacy routes", () => {
  test("AC-B2: both footer controls fit and remain keyboard reachable after 900 → 1232 → 900", async ({
    page,
  }) => {
    await page.emulateMedia({ reducedMotion: "reduce" });
    await installRichTauriFeatureFixture(page);
    const health = monitorPageHealth(page);
    await page.setViewportSize({ width: 900, height: 600 });
    await openRendererPage(page, "/mcp");
    const nav = page.getByTestId("side-navigation");
    await expect(nav).toHaveAttribute("data-shell-mode", "icon-rail");
    await page.setViewportSize({ width: 1232, height: 700 });
    await expect(nav).toHaveAttribute("data-shell-mode", "wide");
    await page.setViewportSize({ width: 900, height: 600 });
    await expect(nav).toHaveAttribute("data-shell-mode", "icon-rail");

    const rail = (await nav.boundingBox())!;
    expect(rail.width).toBe(56);
    const safety = nav.getByRole("button", { name: "系统与安全" });
    const theme = nav.getByTestId("theme-toggle");
    for (const control of [safety, theme]) {
      const box = (await control.boundingBox())!;
      expect(box.width).toBeGreaterThanOrEqual(36);
      expect(box.height).toBe(box.width);
      expect(box.x).toBeGreaterThanOrEqual(rail.x);
      expect(box.x + box.width).toBeLessThanOrEqual(rail.x + rail.width);
      expect(box.y + box.height).toBeLessThanOrEqual(rail.y + rail.height);
      expect(
        await control.evaluate((el) => {
          const b = el.getBoundingClientRect();
          return el.contains(
            document.elementFromPoint(b.x + b.width / 2, b.y + b.height / 2),
          );
        }),
      ).toBe(true);
    }
    await safety.focus();
    await page.keyboard.press("Tab");
    await expect(theme).toBeFocused();
    await page.keyboard.press("Shift+Tab");
    await expect(safety).toBeFocused();
    await expectNoHorizontalOverflow(page);
    await expectHealthyPage(page, health);
  });

  test("AC-B2 & AC-B3: wide (1280x800) -> icon-rail (900x600) -> 200% compact-menu (450x300/450x760) with overlay drawer scroll, fixed footer, Esc focus return and draft preservation", async ({
    page,
  }) => {
    await page.emulateMedia({ reducedMotion: "reduce" });
    await installRichTauriFeatureFixture(page);
    const health = monitorPageHealth(page);

    // 1. Wide desktop (1280x800): 208px 3-item primary navigation
    await page.setViewportSize({ width: 1280, height: 800 });
    await openRendererPage(page, "/");
    await expect(page).toHaveURL(/#\/workbench$/);
    await expect(page.getByTestId("app-shell")).toHaveAttribute(
      "data-shell-mode",
      "wide",
    );
    const sideNav = page.getByTestId("side-navigation");
    const wideNavBox = (await sideNav.boundingBox())!;
    expect(Math.round(wideNavBox.width)).toBe(208);
    await expect(sideNav.getByRole("link")).toHaveCount(3);
    await expectNoHorizontalOverflow(page);

    // 2. Narrow window (900x600): 56px icon rail + System & Safety overlay drawer with scrollable body, fixed footer, and Esc focus return
    await page.setViewportSize({ width: 900, height: 600 });
    await expect(page.getByTestId("app-shell")).toHaveAttribute(
      "data-shell-mode",
      "icon-rail",
    );
    const railBox = (await sideNav.boundingBox())!;
    expect(Math.round(railBox.width)).toBe(56);
    await expectNoHorizontalOverflow(page);

    const safetyTrigger = page.getByTestId("system-safety-trigger");
    await safetyTrigger.focus();
    await page.keyboard.press("Enter");
    const safetyDrawer = page.getByRole("dialog", { name: "系统与安全" });
    await expect(safetyDrawer).toBeVisible();
    await expect(safetyDrawer).toHaveAttribute("data-presentation", "drawer");

    const drawerMetrics = await safetyDrawer.evaluate((node) => {
      const header = node.querySelector<HTMLElement>(
        ".fy-control-dialog-header",
      )!;
      const scroller = node.querySelector<HTMLElement>(
        ".fy-control-dialog-content",
      )!;
      const footer = node.querySelector<HTMLElement>(
        ".fy-control-dialog-actions",
      )!;
      const beforeFooterBottom = footer.getBoundingClientRect().bottom;
      scroller.scrollTop = scroller.scrollHeight;
      const afterFooterBottom = footer.getBoundingClientRect().bottom;
      return {
        rightEdge: node.getBoundingClientRect().right,
        viewportWidth: window.innerWidth,
        headerOutsideScroller: !scroller.contains(header),
        footerFixed: Math.abs(afterFooterBottom - beforeFooterBottom) <= 1,
        footerReachable: afterFooterBottom <= window.innerHeight + 1,
      };
    });
    expect(drawerMetrics.headerOutsideScroller).toBe(true);
    expect(drawerMetrics.footerFixed).toBe(true);
    expect(drawerMetrics.footerReachable).toBe(true);
    expect(
      Math.abs(drawerMetrics.rightEdge - drawerMetrics.viewportWidth),
    ).toBeLessThanOrEqual(2);

    await page.keyboard.press("Escape");
    await expect(safetyDrawer).toHaveCount(0);
    await expect(safetyTrigger).toBeFocused();

    // 3. Preserves unsaved form draft across 1280 -> 900 -> 450x300 (200% zoom) -> 1280
    await openRendererPage(page, "/connections/sources/models?target=codex");
    const modelsPage = page.getByTestId("models-page");
    const nameInput = modelsPage
      .getByRole("region", { name: "Codex 模型配置" })
      .getByRole("textbox", { name: "配置名称", exact: true });
    await nameInput.fill("shell-509-draft");

    // 200% zoom compact menu (450x300 and 450x760)
    for (const compactSize of [
      { width: 450, height: 300 },
      { width: 450, height: 760 },
    ]) {
      await page.setViewportSize(compactSize);
      await expect(page.getByTestId("app-shell")).toHaveAttribute(
        "data-shell-mode",
        "compact-menu",
      );
      await expect(page.getByTestId("side-navigation")).toHaveCount(0);
      await expectNoHorizontalOverflow(page);
      await expect(nameInput).toHaveValue("shell-509-draft");
    }

    const menuTrigger = page.getByTestId("compact-nav-menu-trigger");
    await menuTrigger.focus();
    await page.keyboard.press("Enter");
    const navDrawer = page.getByRole("dialog", { name: "主导航" });
    await expect(navDrawer).toBeVisible();
    await expect(navDrawer).toHaveAttribute("data-presentation", "drawer");
    const compactDrawerBox = (await navDrawer.boundingBox())!;
    expect(compactDrawerBox.width).toBeGreaterThanOrEqual(448);

    // Esc closes compact drawer and returns focus cleanly to menu trigger
    await page.keyboard.press("Escape");
    await expect(navDrawer).toHaveCount(0);
    await expect(menuTrigger).toBeFocused();

    // Restore wide desktop -> draft remains intact
    await page.setViewportSize({ width: 1280, height: 800 });
    await expect(page.getByTestId("app-shell")).toHaveAttribute(
      "data-shell-mode",
      "wide",
    );
    await expect(nameInput).toHaveValue("shell-509-draft");

    await expectHealthyPage(page, health);
  });

  test("AC-B3 & #515 safety: ⌘K opens local-only command palette, blocks paste/drop/secret plaintext with assertive alert, and navigates safely", async ({
    page,
  }) => {
    await page.emulateMedia({ reducedMotion: "reduce" });
    await installRichTauriFeatureFixture(page);
    const health = monitorPageHealth(page);

    await page.setViewportSize({ width: 1280, height: 800 });
    await openRendererPage(page, "/workbench");

    const trigger = page.getByTestId("command-palette-trigger");
    await page.keyboard.press("Control+k");
    const dialog = page.getByRole("dialog", { name: "全局导航与命令" });
    await expect(dialog).toBeVisible();

    const combobox = dialog.getByRole("combobox", {
      name: "输入本地页面或软件名称",
    });
    await expect(combobox).toBeFocused();

    // Paste is blocked and announces assertive error
    const pasteDefaultPrevented = await combobox.evaluate((input) => {
      const ev = new Event("paste", { bubbles: true, cancelable: true });
      input.dispatchEvent(ev);
      return ev.defaultPrevented;
    });
    expect(pasteDefaultPrevented).toBe(true);
    const alert = dialog.getByRole("alert");
    await expect(alert).toHaveAttribute("aria-live", "assertive");
    await expect(alert).toContainText("阻止粘贴");

    // Drop is blocked
    const dropDefaultPrevented = await combobox.evaluate((input) => {
      const ev = new Event("drop", { bubbles: true, cancelable: true });
      input.dispatchEvent(ev);
      return ev.defaultPrevented;
    });
    expect(dropDefaultPrevented).toBe(true);
    await expect(alert).toContainText("阻止拖放");

    // Secret-like plaintext is intercepted and cleared
    await combobox.fill("sk-proj-secret1234567890abcdefghijklmnop");
    await expect(combobox).toHaveValue("");
    await expect(alert).toContainText("密钥");

    // Unknown text never sends or navigates
    await combobox.fill("totally-unknown-command-xyz");
    await page.keyboard.press("Enter");
    await expect(page).toHaveURL(/#\/workbench$/);

    // Valid local software entry from #504 PRODUCT_DIRECTORY navigates cleanly
    await combobox.fill("Codex");
    await page.keyboard.press("Enter");
    await expect(page).toHaveURL(
      /#\/connections\/software\?target=codex&section=models$/,
    );
    await expect(dialog).toHaveCount(0);

    // Esc from command palette returns focus to trigger
    await trigger.click();
    await expect(dialog).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(dialog).toHaveCount(0);
    await expect(trigger).toBeFocused();

    await expectHealthyPage(page, health);
  });

  test("AC-B4: legacy bookmarks map 100% with valid param preservation, invalid target fallback, Back zero-loop and zero writes", async ({
    page,
  }) => {
    await page.emulateMedia({ reducedMotion: "reduce" });
    await installRichTauriFeatureFixture(page);
    const health = monitorPageHealth(page);

    const writeCommands = new Set([
      "save_settings",
      "upsert_prompt",
      "write_memory_document",
      "upsert_mcp_server",
      "toggle_skill_app",
      "managed_auth_remove_account",
      "apply_change_plan",
    ]);

    // Visit /workbench first, then navigate to a legacy bookmark and press browser Back -> zero redirect loop
    await openRendererPage(page, "/workbench");
    await expect(page).toHaveURL(/#\/workbench$/);

    await page.evaluate(() => {
      window.location.hash = "#/models?target=codex";
    });
    await expect(page).toHaveURL(
      /#\/connections\/sources\/models\?target=codex$/,
    );
    await expect(page.getByTestId("models-page")).toBeVisible();

    await page.goBack();
    await expect(page).toHaveURL(/#\/workbench$/);

    // Verify all legacy mappings + invalid target fallback
    const cases = [
      {
        from: "/agents?target=codex&section=models",
        expected: /#\/connections\/software\?target=codex&section=models$/,
        testId: "agents-page",
      },
      {
        from: "/auth?consumer=codex&view=connections",
        expected:
          /#\/connections\/sources\/auth\?consumer=codex&view=connections$/,
        testId: "auth-page",
      },
      {
        from: "/skills",
        expected: /#\/connections\/capabilities\/skills$/,
        testId: "skills-page",
      },
      {
        from: "/mcp",
        expected: /#\/connections\/capabilities\/mcp$/,
        testId: "mcp-page",
      },
      {
        from: "/prompts?target=gemini",
        expected: /#\/knowledge\/instructions\?target=gemini$/,
        testId: "prompts-page",
      },
      {
        from: "/memory",
        expected: /#\/knowledge\/memory$/,
        testId: "memory-page",
      },
      {
        from: "/sessions",
        expected: /#\/workbench\/sessions$/,
        testId: "sessions-page",
      },
    ] as const;

    for (const item of cases) {
      await openRendererPage(page, item.from);
      await expect(page).toHaveURL(item.expected);
      await expect(page.getByTestId(item.testId)).toBeVisible();
    }

    // Invalid target falls back to /workbench with clear explanation
    await openRendererPage(page, "/agents?target=unknown-software");
    await expect(page).toHaveURL(/#\/workbench\?fallback=unknown-target$/);
    await expect(page.getByTestId("route-fallback-notice")).toBeVisible();
    await expect(page.getByTestId("route-fallback-notice")).toContainText(
      "目标",
    );

    // Verify zero write commands were triggered during all legacy redirects
    const executedWrites = await page.evaluate(
      (forbidden) => {
        const set = new Set(forbidden);
        return window.__FYAGENT_FEATURE_FIXTURE__.calls.filter((call) =>
          set.has(call.command),
        );
      },
      [...writeCommands],
    );
    expect(executedWrites).toEqual([]);

    await expectHealthyPage(page, health);
  });
});
