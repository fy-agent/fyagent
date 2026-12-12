import { expect, test } from "@playwright/test";
import { installRichTauriFeatureFixture } from "./support/features";
import {
  boxesOverlap,
  expectHealthyPage,
  expectNoHorizontalOverflow,
  monitorPageHealth,
  openRendererPage,
} from "./support";
import { sampleTextContrast } from "./support/visual";

function parseAlpha(color: string): number {
  const rgba = /^rgba\(\s*\d+,\s*\d+,\s*\d+,\s*([\d.]+)\s*\)$/.exec(color);
  if (rgba) return Number(rgba[1]);
  if (/^rgb\(\s*\d+,\s*\d+,\s*\d+\s*\)$/.test(color)) return 1;
  return 0;
}

test.describe("Issue #498 readability, opaque surfaces, contrast and narrow layouts", () => {
  for (const theme of ["light", "dark"] as const) {
    test(`AC-1: ${theme} dialog backing is 100% opaque, readable, and sticky model header never leaks or collides`, async ({
      page,
    }) => {
      await page.emulateMedia({ reducedMotion: "reduce" });
      await page.addInitScript(
        (currentTheme) => localStorage.setItem("fyagent-theme", currentTheme),
        theme,
      );
      await installRichTauriFeatureFixture(page);
      const health = monitorPageHealth(page);

      // 1. Opaque dialog surface
      await openRendererPage(page, "/auth");
      await page
        .getByRole("button", { name: "添加账号", exact: true })
        .first()
        .click();
      const dialog = page.getByRole("dialog");
      await expect(dialog).toBeVisible();
      await expect(dialog).toHaveAttribute("data-motion-settled", "true");

      const surfaceStyles = await dialog
        .locator(".fy-frosted-surface")
        .evaluate((element) => {
          const style = getComputedStyle(element);
          return {
            backgroundColor: style.backgroundColor,
            backdropFilter: style.backdropFilter,
          };
        });
      expect(parseAlpha(surfaceStyles.backgroundColor)).toBe(1);
      expect(surfaceStyles.backgroundColor).toBe(
        theme === "light" ? "rgb(244, 249, 253)" : "rgb(30, 52, 72)",
      );
      expect(surfaceStyles.backdropFilter).toBe("none");

      const dialogTextSamples = await sampleTextContrast(
        page,
        ".fy-control-dialog",
      );
      expect(dialogTextSamples.length).toBeGreaterThan(3);
      expect(dialogTextSamples.filter((s) => s.ratio < 4.5)).toEqual([]);

      // Pointer dismissal suppresses lingering pointer focus ring without breaking focus return
      await dialog.getByRole("button", { name: "取消", exact: true }).click();
      await expect(dialog).toHaveCount(0);

      // 2. Opaque sticky commit header on OpenCode without top leak gap
      await page.setViewportSize({ width: 1232, height: 700 });
      await openRendererPage(page, "/models?target=opencode");
      const modelsPage = page.getByTestId("models-page");
      const stickyHeading = modelsPage
        .locator(".fy-models-commit-heading")
        .first();
      await expect(stickyHeading).toBeVisible();

      const stickyMetrics = await stickyHeading.evaluate((heading) => {
        const scroller = heading.closest<HTMLElement>(".fy-catalog-pane");
        if (!scroller) return null;
        scroller.scrollTop = 220;
        const scrollerRect = scroller.getBoundingClientRect();
        const headingRect = heading.getBoundingClientRect();
        const style = getComputedStyle(heading);
        return {
          backgroundColor: style.backgroundColor,
          position: style.position,
          scrollTop: scroller.scrollTop,
          topDelta: Math.abs(headingRect.top - scrollerRect.top),
        };
      });
      expect(stickyMetrics).not.toBeNull();
      expect(stickyMetrics!.scrollTop).toBeGreaterThanOrEqual(100);
      expect(parseAlpha(stickyMetrics!.backgroundColor)).toBe(1);
      expect(stickyMetrics!.position).toBe("sticky");
      expect(stickyMetrics!.topDelta).toBeLessThanOrEqual(2);

      await expectHealthyPage(page, health);
    });
  }

  test("AC-2: dark brand icon badges, danger button contrast, switch polarity, and 4px native checkbox", async ({
    page,
  }) => {
    await page.emulateMedia({ reducedMotion: "reduce" });
    await page.addInitScript(() =>
      localStorage.setItem("fyagent-theme", "dark"),
    );
    await installRichTauriFeatureFixture(page);
    const health = monitorPageHealth(page);

    // Dark monochrome icons get light rounded backing while colorful icons keep transparent frame
    await openRendererPage(page, "/agents");
    await expect(
      page.getByRole("button", { name: "重新扫描", exact: true }),
    ).toBeEnabled();
    for (const monochromeId of ["codex", "grokbuild", "opencode"]) {
      const bg = await page
        .locator(
          `.fy-agent-directory-card[data-agent-id="${monochromeId}"] .fy-catalog-brand-frame`,
        )
        .evaluate((el) => getComputedStyle(el).backgroundColor);
      expect(parseAlpha(bg), monochromeId).toBe(1);
    }
    const claudeBg = await page
      .locator(
        '.fy-agent-directory-card[data-agent-id="claude-code"] .fy-catalog-brand-frame',
      )
      .evaluate((el) => getComputedStyle(el).backgroundColor);
    expect(parseAlpha(claudeBg)).toBe(0);

    // Dark danger button contrast >= 4.5:1 and no muddy #63394d
    await openRendererPage(page, "/mcp");
    const mcpPage = page.locator('[data-testid="mcp-page"]');
    const dangerButton = mcpPage.locator(".fy-control-button-danger").first();
    await expect(dangerButton).toBeVisible();
    const dangerBg = await dangerButton.evaluate(
      (el) => getComputedStyle(el).backgroundColor,
    );
    expect(dangerBg).not.toBe("rgb(99, 57, 77)");
    const dangerSamples = await sampleTextContrast(
      page,
      '[data-testid="mcp-page"] .fy-control-button-danger',
    );
    expect(dangerSamples.length).toBeGreaterThan(0);
    expect(dangerSamples.filter((s) => s.ratio < 4.5)).toEqual([]);

    // Native 4px checkbox with Space toggle on Models OpenCode
    await openRendererPage(page, "/models?target=opencode");
    const noKeyCheckbox = page.getByRole("checkbox", {
      name: "允许无 API Key",
    });
    await expect(noKeyCheckbox).toBeVisible();
    const cbMeta = await noKeyCheckbox.evaluate((el) => ({
      tag: el.tagName,
      type: (el as HTMLInputElement).type,
      borderRadius: getComputedStyle(el).borderRadius,
    }));
    expect(cbMeta).toEqual({
      tag: "INPUT",
      type: "checkbox",
      borderRadius: "4px",
    });
    await noKeyCheckbox.focus();
    await page.keyboard.press("Space");
    await expect(noKeyCheckbox).toBeChecked();

    // Light switch off thumb must not use dark body ink (#183247)
    await page.getByTestId("theme-toggle").click();
    await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
    await openRendererPage(page, "/mcp");
    const offThumb = page
      .locator(
        '.fy-control-switch[data-state="unchecked"] .fy-control-switch-thumb',
      )
      .first();
    await expect(offThumb).toBeVisible();
    const offThumbColor = await offThumb.evaluate(
      (el) => getComputedStyle(el).backgroundColor,
    );
    expect(offThumbColor).not.toBe("rgb(24, 50, 71)");

    await expectHealthyPage(page, health);
  });

  test("AC-3: usage dialog split/x-axis geometry, sessions full viewport, change history footer isolation, and form alignment", async ({
    page,
  }) => {
    await page.emulateMedia({ reducedMotion: "reduce" });
    await page.setViewportSize({ width: 1232, height: 700 });
    await installRichTauriFeatureFixture(page);
    await page.addInitScript(() => {
      const baseInvoke = window.__TAURI_INTERNALS__.invoke;
      const now = Math.floor(Date.now() / 1000);
      const num = (v: number) => ({ value: v, reason: null });
      const miss = (code: string, message: string) => ({
        value: null,
        reason: { code, message },
      });
      const dates = [
        "2026-12-06",
        "2026-12-07",
        "2026-12-08",
        "2026-12-09",
        "2026-12-10",
        "2026-12-11",
        "2026-12-12",
      ];
      const summary = {
        requests: num(12),
        inputTokens: num(42000),
        outputTokens: num(18500),
        cacheCreationTokens: miss("cache_field_absent", "未提供缓存写入"),
        cacheReadTokens: miss("cache_field_absent", "未提供缓存读取"),
        totalTokens: num(60500),
        cacheHitRate: miss("cache_field_absent", "暂不可查"),
        estimatedCostUsd: miss("pricing_unavailable", "暂不可查"),
        sourceIds: ["codex:codex_session"],
      };
      const sources = [
        {
          sourceId: "codex:codex_session",
          appType: "codex",
          availability: "available",
          lastSyncCompletedAt: now - 120,
          lastRecordedAt: now - 180,
          reason: null,
        },
      ];
      window.__TAURI_INTERNALS__.invoke = async (command, payload) => {
        if (command === "get_usage_dashboard") {
          return {
            summary,
            trends: dates.map((date, idx) => ({
              date,
              metrics: {
                ...summary,
                totalTokens: num(idx === 6 ? 0 : (idx + 1) * 8500),
              },
            })),
            sources,
          };
        }
        if (command === "get_usage_day_breakdown") {
          return {
            date: dates[5],
            summary,
            byApp: [],
            byModel: [],
            topSessions: [],
            sessionCoverageReason: null,
            sources,
          };
        }
        if (command === "list_usage_quota_channels") return [];
        if (command === "list_change_snapshots") {
          return [
            {
              snapshotId: "snap-498-1",
              actionType: "model_save",
              summary: "保存 Codex 配置",
              apps: ["codex"],
              affectedPaths: ["~/.codex/config.toml"],
              createdAt: new Date(Date.now() - 60_000).toISOString(),
              canUndo: true,
              undoneAt: null,
            },
          ];
        }
        return baseInvoke(command, payload);
      };
    });
    const health = monitorPageHealth(page);

    // 1. Usage Quota dialog: zero token-split cell overlap & X-axis labels completely inside chart above footer
    await openRendererPage(page, "/agents");
    await page.getByTestId("usage-quota-trigger").click();
    const uqDialog = page.getByRole("dialog", { name: "Token 用量与套餐额度" });
    await expect(uqDialog).toBeVisible();
    await expect(uqDialog.locator(".fy-uq-token-split")).toBeVisible();

    const splitCells = await uqDialog
      .locator(".fy-uq-split-cell")
      .evaluateAll((nodes) =>
        nodes.map((node) => {
          const rect = node.getBoundingClientRect();
          return {
            x: rect.x,
            y: rect.y,
            width: rect.width,
            height: rect.height,
          };
        }),
      );
    expect(splitCells).toHaveLength(4);
    for (let i = 0; i < splitCells.length; i += 1) {
      for (let j = i + 1; j < splitCells.length; j += 1) {
        expect(boxesOverlap(splitCells[i], splitCells[j])).toBe(false);
      }
    }

    const chartGeometry = await uqDialog.evaluate((dialogNode) => {
      const chart = dialogNode.querySelector<HTMLElement>(".fy-uq-chart");
      const footer = dialogNode.querySelector<HTMLElement>(
        ".fy-control-dialog-actions",
      );
      if (!chart || !footer) return null;
      const chartRect = chart.getBoundingClientRect();
      const footerRect = footer.getBoundingClientRect();
      const labels = Array.from(
        chart.querySelectorAll<HTMLElement>(".fy-uq-bar-label:not(.is-hidden)"),
      ).map((el) => {
        const r = el.getBoundingClientRect();
        return {
          text: el.textContent?.trim(),
          top: r.top,
          bottom: r.bottom,
          height: r.height,
        };
      });
      return {
        chartTop: chartRect.top,
        chartBottom: chartRect.bottom,
        footerTop: footerRect.top,
        labels,
      };
    });
    expect(chartGeometry).not.toBeNull();
    expect(chartGeometry!.labels.length).toBeGreaterThanOrEqual(7);
    for (const label of chartGeometry!.labels) {
      expect(label.height).toBeGreaterThanOrEqual(10);
      expect(label.bottom).toBeLessThanOrEqual(chartGeometry!.chartBottom + 1);
      expect(label.bottom).toBeLessThanOrEqual(chartGeometry!.footerTop + 1);
    }
    await uqDialog.getByRole("button", { name: "关闭", exact: true }).click();
    await expect(uqDialog).toHaveCount(0);

    // 2. Change history dialog separates destructive .db restore from Close
    await page.getByRole("button", { name: "变更历史", exact: true }).click();
    const historyDialog = page.getByRole("dialog", {
      name: "变更历史与备份恢复",
    });
    await expect(historyDialog).toBeVisible();
    const dbBtn = historyDialog.getByRole("button", {
      name: "数据库整库恢复（.db）",
    });
    const closeBtn = historyDialog.getByRole("button", {
      name: "关闭",
      exact: true,
    });
    const dbBox = (await dbBtn.boundingBox())!;
    const closeBox = (await closeBtn.boundingBox())!;
    expect(closeBox.x - (dbBox.x + dbBox.width)).toBeGreaterThan(80);
    await closeBtn.click();
    await expect(historyDialog).toHaveCount(0);

    // 2b. About dialog update settings disclosure expands full-width without half-width collapse
    await page
      .getByRole("button", { name: "关于 FyAgent", exact: true })
      .click();
    const aboutDialog = page.getByRole("dialog", { name: "关于 FyAgent" });
    await expect(aboutDialog).toBeVisible();
    const disclosure = aboutDialog.getByRole("button", {
      name: /更新源与缓存设置/,
    });
    await expect(disclosure).toBeVisible();
    await disclosure.click();
    await expect(aboutDialog.getByText("启动时检查更新")).toBeVisible();
    const updateWidthRatio = await aboutDialog.evaluate((node) => {
      const card = node.querySelector<HTMLElement>(".fy-about-update-card");
      const prefs = node.querySelector<HTMLElement>(".fy-update-preferences");
      if (!card || !prefs) return 0;
      const cardStyle = getComputedStyle(card);
      const innerWidth =
        card.getBoundingClientRect().width -
        parseFloat(cardStyle.paddingLeft) -
        parseFloat(cardStyle.paddingRight);
      return innerWidth > 0
        ? prefs.getBoundingClientRect().width / innerWidth
        : 0;
    });
    expect(updateWidthRatio).toBeGreaterThan(0.95);
    await aboutDialog
      .getByRole("button", { name: "关闭", exact: true })
      .click();
    await expect(aboutDialog).toHaveCount(0);

    // 3. Sessions page fills the entire content viewport (no ~200px dead whitespace)
    await openRendererPage(page, "/sessions");
    const sessionsFill = await page.evaluate(() => {
      const viewport = document.querySelector<HTMLElement>(
        ".fy-content-viewport",
      );
      const sessions = document.querySelector<HTMLElement>(".fy-sessions-page");
      if (!viewport || !sessions) return null;
      const vRect = viewport.getBoundingClientRect();
      const sRect = sessions.getBoundingClientRect();
      return {
        bottomGap: vRect.bottom - sRect.bottom,
        heightRatio: sRect.height / vRect.height,
      };
    });
    expect(sessionsFill).not.toBeNull();
    expect(sessionsFill!.bottomGap).toBeLessThanOrEqual(4);
    expect(sessionsFill!.heightRatio).toBeGreaterThan(0.98);

    // 4. Models Claude form: equal control heights & left warning does not stretch right column label-input gap
    await openRendererPage(page, "/models?target=claude");
    const baseUrlInput = page.locator("#claude-quick-setup-base-url");
    await expect(baseUrlInput).toBeVisible();
    await baseUrlInput.fill("https://gateway.example/v1");
    const fieldAlignment = await page.evaluate(() => {
      const select = document.querySelector<HTMLElement>("#claude-api-preset");
      const input = document.querySelector<HTMLElement>(
        "#claude-quick-setup-name",
      );
      const apiKeyField = document
        .querySelector<HTMLElement>("#claude-quick-setup-api-key")
        ?.closest<HTMLElement>(".fy-control-field");
      if (!select || !input || !apiKeyField) return null;
      const apiKeyLabel = apiKeyField.querySelector("label")!;
      const apiKeyControl = apiKeyField.querySelector(".fy-control-secret")!;
      return {
        heightDelta: Math.abs(
          select.getBoundingClientRect().height -
            input.getBoundingClientRect().height,
        ),
        rightColumnLabelGap:
          apiKeyControl.getBoundingClientRect().top -
          apiKeyLabel.getBoundingClientRect().bottom,
      };
    });
    expect(fieldAlignment).not.toBeNull();
    expect(fieldAlignment!.heightDelta).toBeLessThanOrEqual(1);
    expect(fieldAlignment!.rightColumnLabelGap).toBeLessThanOrEqual(14);

    await expectHealthyPage(page, health);
  });

  test("AC-4: 900x600 and 200% zoom pressure keep Models & MCP reachable without draft loss or overflow", async ({
    page,
  }) => {
    await page.emulateMedia({ reducedMotion: "reduce" });
    await installRichTauriFeatureFixture(page);
    const health = monitorPageHealth(page);

    await page.setViewportSize({ width: 900, height: 600 });
    await openRendererPage(page, "/models?target=codex");
    const nameInput = page
      .getByRole("region", { name: "Codex 模型配置" })
      .getByRole("textbox", { name: "配置名称", exact: true });
    await nameInput.fill("narrow-498-draft");
    const inputHandle = await nameInput.elementHandle();

    // Toggle theme and resize down to 200%-zoom horizontal pressure (616px) and back
    await page.getByTestId("theme-toggle").click();
    await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
    await page.setViewportSize({ width: 616, height: 600 });
    await expectNoHorizontalOverflow(page);
    await expect(nameInput).toHaveValue("narrow-498-draft");
    expect(await inputHandle!.evaluate((el) => el.isConnected)).toBe(true);

    await page.setViewportSize({ width: 900, height: 600 });
    await expectNoHorizontalOverflow(page);
    await expect(nameInput).toHaveValue("narrow-498-draft");

    // MCP at 900x600: first switch immediately visible above the fold, all 7 reachable via scroll
    await openRendererPage(page, "/mcp");
    await expectNoHorizontalOverflow(page);
    const switches = page
      .locator(".fy-feature-assignments:visible")
      .getByRole("switch");
    await expect(switches).toHaveCount(7);
    await expect(switches.first()).toBeInViewport();
    await switches.last().scrollIntoViewIfNeeded();
    await expect(switches.last()).toBeInViewport();

    await page.getByRole("button", { name: "分配矩阵", exact: true }).click();
    await expect(page.locator(".fy-matrix-scroll")).toBeVisible();
    await expectNoHorizontalOverflow(page);

    await expectHealthyPage(page, health);
  });
});
