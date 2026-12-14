import { expect, test } from "@playwright/test";
import {
  expectSingleAssignment,
  installRichTauriFeatureFixture,
} from "./support/features";
import {
  boxesOverlap,
  expectHealthyPage,
  expectNoHorizontalOverflow,
  monitorPageHealth,
  openRendererPage,
} from "./support";
import { sampleTextContrast } from "./support/visual";

function parseRgba(color: string): [number, number, number, number] {
  const rgba = /^rgba?\(\s*(\d+),\s*(\d+),\s*(\d+)(?:,\s*([\d.]+))?\s*\)$/.exec(
    color,
  );
  if (!rgba) return [0, 0, 0, 0];
  return [
    Number(rgba[1]),
    Number(rgba[2]),
    Number(rgba[3]),
    rgba[4] !== undefined ? Number(rgba[4]) : 1,
  ];
}

function parseAlpha(color: string): number {
  return parseRgba(color)[3];
}

function relativeLuminance([r, g, b]: [number, number, number]): number {
  const linear = [r, g, b].map((channel) => {
    const srgb = channel / 255;
    return srgb <= 0.03928
      ? srgb / 12.92
      : Math.pow((srgb + 0.055) / 1.055, 2.4);
  });
  return 0.2126 * linear[0] + 0.7152 * linear[1] + 0.0722 * linear[2];
}

function contrastRatio(colorA: string, colorB: string): number {
  const [r1, g1, b1] = parseRgba(colorA);
  const [r2, g2, b2] = parseRgba(colorB);
  const l1 = relativeLuminance([r1, g1, b1]);
  const l2 = relativeLuminance([r2, g2, b2]);
  const bright = Math.max(l1, l2);
  const dark = Math.min(l1, l2);
  return (bright + 0.05) / (dark + 0.05);
}

test.describe("Issue #498 readability, opaque surfaces, contrast and narrow layouts", () => {
  for (const theme of ["light", "dark"] as const) {
    test(`AC-1: ${theme} dialog backing is 100% opaque, header/close stay fixed on scroll, and sticky model header never leaks`, async ({
      page,
    }) => {
      await page.emulateMedia({ reducedMotion: "reduce" });
      await page.addInitScript(
        (currentTheme) => localStorage.setItem("fyagent-theme", currentTheme),
        theme,
      );
      await installRichTauriFeatureFixture(page);
      const health = monitorPageHealth(page);

      // 1. Opaque dialog surface & >=4.5:1 text contrast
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
        theme === "light" ? "rgb(255, 255, 255)" : "rgb(30, 34, 33)",
      );
      expect(surfaceStyles.backdropFilter).toBe("none");

      const dialogTextSamples = await sampleTextContrast(
        page,
        ".fy-control-dialog",
      );
      expect(dialogTextSamples.length).toBeGreaterThan(3);
      expect(dialogTextSamples.filter((s) => s.ratio < 4.5)).toEqual([]);

      // Fixed header close button dismisses cleanly
      await dialog
        .getByRole("button", { name: "关闭窗口", exact: true })
        .click();
      await expect(dialog).toHaveCount(0);

      // 2. Long dialog scroll keeps header title + close button + footer pinned
      await page.setViewportSize({ width: 900, height: 600 });
      await openRendererPage(page, "/models?target=codex");
      await page.getByRole("button", { name: "更多 ▾" }).click();
      await page
        .getByRole("menuitem", { name: "一键配置主流大模型", exact: true })
        .click();
      const batchDialog = page.getByRole("dialog", {
        name: "一键配置主流大模型",
      });
      await expect(batchDialog).toBeVisible();
      const pinnedMetrics = await batchDialog.evaluate((node) => {
        const header = node.querySelector<HTMLElement>(
          ".fy-control-dialog-header",
        );
        const closeBtn = node.querySelector<HTMLElement>(
          ".fy-control-dialog-close",
        );
        const scroller = node.querySelector<HTMLElement>(
          ".fy-control-dialog-content",
        );
        const footer = node.querySelector<HTMLElement>(
          ".fy-control-dialog-actions",
        );
        if (!header || !closeBtn || !scroller || !footer) return null;
        const beforeHeaderTop = header.getBoundingClientRect().top;
        const beforeCloseTop = closeBtn.getBoundingClientRect().top;
        const beforeFooterBottom = footer.getBoundingClientRect().bottom;
        scroller.scrollTop = scroller.scrollHeight;
        return {
          headerInsideScroller: scroller.contains(header),
          scrollTop: scroller.scrollTop,
          headerDelta: Math.abs(
            header.getBoundingClientRect().top - beforeHeaderTop,
          ),
          closeDelta: Math.abs(
            closeBtn.getBoundingClientRect().top - beforeCloseTop,
          ),
          footerDelta: Math.abs(
            footer.getBoundingClientRect().bottom - beforeFooterBottom,
          ),
        };
      });
      expect(pinnedMetrics).not.toBeNull();
      expect(pinnedMetrics!.headerInsideScroller).toBe(false);
      expect(pinnedMetrics!.scrollTop).toBeGreaterThan(20);
      expect(pinnedMetrics!.headerDelta).toBeLessThanOrEqual(1);
      expect(pinnedMetrics!.closeDelta).toBeLessThanOrEqual(1);
      expect(pinnedMetrics!.footerDelta).toBeLessThanOrEqual(1);
      await batchDialog
        .getByRole("button", { name: "关闭窗口", exact: true })
        .click();
      await expect(batchDialog).toHaveCount(0);

      // 3. Opaque sticky commit header on OpenCode without top leak gap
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

  test("AC-2: dark brand icon badges, danger button contrast, light/dark switch >=3:1 graphical contrast, and 4px native checkbox", async ({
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
    await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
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

    // Verify real >= 3:1 Switch thumb-vs-track contrast in BOTH dark and light themes
    for (const expectedTheme of ["dark", "light"] as const) {
      if (expectedTheme === "light") {
        await page.getByTestId("theme-toggle").click();
      }
      await expect(page.locator("html")).toHaveAttribute(
        "data-theme",
        expectedTheme,
      );
      const offSwitch = mcpPage
        .locator('.fy-control-switch[data-state="unchecked"]')
        .first();
      const onSwitch = mcpPage
        .locator('.fy-control-switch[data-state="checked"]')
        .first();
      await expect(offSwitch).toBeVisible();
      await expect(onSwitch).toBeVisible();
      const switchColors = await page.evaluate(() => {
        const root = document.querySelector('[data-testid="mcp-page"]')!;
        const off = root.querySelector<HTMLElement>(
          '.fy-control-switch[data-state="unchecked"]',
        )!;
        const offThumb = off.querySelector<HTMLElement>(
          ".fy-control-switch-thumb",
        )!;
        const on = root.querySelector<HTMLElement>(
          '.fy-control-switch[data-state="checked"]',
        )!;
        const onThumb = on.querySelector<HTMLElement>(
          ".fy-control-switch-thumb",
        )!;
        const opaqueSurface = getComputedStyle(
          document.documentElement,
        ).getPropertyValue("--fy-surface-opaque");
        return {
          offTrack: getComputedStyle(off).backgroundColor,
          offThumb: getComputedStyle(offThumb).backgroundColor,
          onTrack: getComputedStyle(on).backgroundColor,
          onThumb: getComputedStyle(onThumb).backgroundColor,
          opaqueSurface: opaqueSurface.trim(),
        };
      });
      expect(
        contrastRatio(switchColors.offThumb, switchColors.offTrack),
        `${expectedTheme} switch off thumb vs track >= 3:1`,
      ).toBeGreaterThanOrEqual(3);
      expect(
        contrastRatio(switchColors.onThumb, switchColors.onTrack),
        `${expectedTheme} switch on thumb vs track >= 3:1`,
      ).toBeGreaterThanOrEqual(3);
      expect(switchColors.offTrack).not.toBe(switchColors.onTrack);
      if (expectedTheme === "light") {
        expect(switchColors.offThumb).not.toBe("rgb(24, 50, 71)");
      }
    }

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

    await expectHealthyPage(page, health);
  });

  test("AC-3: usage dialog split/x-axis/no_log collapse, sessions single h1 & keyboard checkbox, change history footer, about width, and form alignment", async ({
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
      const noLogMetrics = {
        requests: miss("no_log_source", "未检测到本机日志文件"),
        inputTokens: miss("no_log_source", "未检测到本机日志文件"),
        outputTokens: miss("no_log_source", "未检测到本机日志文件"),
        cacheCreationTokens: miss("no_log_source", "未检测到本机日志文件"),
        cacheReadTokens: miss("no_log_source", "未检测到本机日志文件"),
        totalTokens: miss("no_log_source", "未检测到本机日志文件"),
        cacheHitRate: miss("no_log_source", "未检测到本机日志文件"),
        estimatedCostUsd: miss("no_log_source", "未检测到本机日志文件"),
        sourceIds: [],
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
          if (sessionStorage.getItem("fy-test-usage-mode") === "no_log") {
            return {
              summary: noLogMetrics,
              trends: dates.map((date) => ({ date, metrics: noLogMetrics })),
              sources: [
                {
                  sourceId: "codex:codex_session",
                  appType: "codex",
                  availability: "unavailable",
                  lastSyncCompletedAt: now - 120,
                  lastRecordedAt: null,
                  reason: {
                    code: "no_log_source",
                    message: "未检测到本机日志文件",
                  },
                },
              ],
            };
          }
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

    // 1. Usage Quota dialog (normal): zero token-split cell overlap & X-axis labels completely inside chart above footer
    await openRendererPage(page, "/agents");
    await page.getByTestId("system-safety-trigger").click();
    const safetyDrawer1 = page.getByRole("dialog", { name: "系统与安全" });
    await expect(safetyDrawer1).toBeVisible();
    await safetyDrawer1.getByTestId("usage-quota-trigger").click();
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

    // 1b. Usage Quota dialog (all no_log_source): collapses redundant KPI cards, filters, and fake bars
    await page.evaluate(() => {
      sessionStorage.setItem("fy-test-usage-mode", "no_log");
    });
    await page.reload();
    await expect(page.getByTestId("system-safety-trigger")).toBeVisible();
    await page.getByTestId("system-safety-trigger").click();
    const safetyDrawer1b = page.getByRole("dialog", { name: "系统与安全" });
    await expect(safetyDrawer1b).toBeVisible();
    await safetyDrawer1b.getByTestId("usage-quota-trigger").click();
    const emptyUqDialog = page.getByRole("dialog", {
      name: "Token 用量与套餐额度",
    });
    await expect(emptyUqDialog.getByTestId("uq-no-log-empty")).toBeVisible();
    await expect(
      emptyUqDialog.getByRole("group", { name: "统计时间范围" }),
    ).toHaveCount(0);
    await expect(emptyUqDialog.getByTestId("uq-kpi-tokens")).toHaveCount(0);
    await expect(
      emptyUqDialog.getByTestId("uq-trend-bar-2026-12-12"),
    ).toHaveCount(0);
    await emptyUqDialog
      .getByRole("button", { name: "关闭", exact: true })
      .click();
    await expect(emptyUqDialog).toHaveCount(0);
    await page.evaluate(() => {
      sessionStorage.removeItem("fy-test-usage-mode");
    });

    // 2. Change history never offers a database restore.
    await page.getByTestId("system-safety-trigger").click();
    const safetyDrawer2 = page.getByRole("dialog", { name: "系统与安全" });
    await expect(safetyDrawer2).toBeVisible();
    await safetyDrawer2
      .getByRole("button", { name: "变更历史", exact: true })
      .click();
    const historyDialog = page.getByRole("dialog", {
      name: "变更历史",
      exact: true,
    });
    await expect(historyDialog).toBeVisible();
    await expect(
      historyDialog.getByRole("button", { name: /恢复/u }),
    ).toHaveCount(0);
    await expect(historyDialog).not.toContainText(/整库|数据库|\.db/u);
    const closeBtn = historyDialog.getByRole("button", {
      name: "关闭",
      exact: true,
    });
    await expect(closeBtn).toBeFocused();
    await closeBtn.click();
    await expect(historyDialog).toHaveCount(0);

    // 2b. About dialog update settings disclosure expands full-width without half-width collapse
    await page.getByTestId("system-safety-trigger").click();
    const safetyDrawer2b = page.getByRole("dialog", { name: "系统与安全" });
    await expect(safetyDrawer2b).toBeVisible();
    await safetyDrawer2b
      .getByRole("button", { name: "关于 FyAgent", exact: true })
      .click();
    const aboutDialog = page.getByRole("dialog", { name: "关于 FyAgent" });
    await expect(aboutDialog).toBeVisible();
    await expect(
      aboutDialog.getByRole("button", { name: "本机备份与恢复", exact: true }),
    ).toBeEnabled();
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

    // 3. Sessions page fills viewport, keeps strictly one <h1> (before & after selection), and Space toggles export Checkbox
    await openRendererPage(page, "/sessions");
    const sessionsPage = page.getByTestId("sessions-page");
    await expect(sessionsPage.locator("h1:visible")).toHaveCount(1);
    await expect(sessionsPage.locator("h1:visible")).toHaveText("会话中心");

    const sessionsFill = await page.evaluate(() => {
      // The workspace navigation has its own row. The session surface
      // must fill the entire remaining stage, with no gap or overlap.
      const viewport = document.querySelector<HTMLElement>(
        ".fy-workspace-stage",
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

    const firstExportCheckbox = sessionsPage
      .locator(".fy-session-item-card .fy-control-checkbox")
      .first();
    await expect(firstExportCheckbox).toBeVisible();
    await expect(firstExportCheckbox).not.toBeChecked();
    await firstExportCheckbox.focus();
    await page.keyboard.press("Space");
    await expect(firstExportCheckbox).toBeChecked();
    await expect(sessionsPage.getByText("已选择 1 个会话")).toBeVisible();
    // Selecting a session must STILL keep strictly one <h1>
    await sessionsPage.getByRole("listitem").first().click();
    await expect(sessionsPage.locator("h1:visible")).toHaveCount(1);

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

  test("AC-4: 900x600 compact Models selector/menu, single-column MCP + sticky matrix, and true 200% zoom keyboard/draft safety", async ({
    page,
  }) => {
    await page.emulateMedia({ reducedMotion: "reduce" });
    await installRichTauriFeatureFixture(page);
    const health = monitorPageHealth(page);

    // 1. Models at 900x600: compact top selector replaces left rail, 3 header tools collapse into 更多 ▾
    await page.setViewportSize({ width: 900, height: 600 });
    await openRendererPage(page, "/models?target=codex");
    const modelsPage = page.getByTestId("models-page");
    await expect(modelsPage).toHaveAttribute("data-compact-layout", "true");
    await expect(modelsPage.locator(".fy-catalog-rail")).toBeHidden();
    const compactDetailFill = await modelsPage.evaluate((root) => {
      const container = root.querySelector<HTMLElement>(
        ".fy-catalog-master-detail",
      );
      const detail = root.querySelector<HTMLElement>(".fy-catalog-pane");
      if (!container || !detail) return 0;
      const cw = container.getBoundingClientRect().width;
      return cw > 0 ? detail.getBoundingClientRect().width / cw : 0;
    });
    expect(compactDetailFill).toBeGreaterThan(0.95);
    const compactSelect = modelsPage.getByRole("combobox", {
      name: "选择应用",
    });
    await expect(compactSelect).toBeVisible();
    await expect(compactSelect).toHaveValue("codex");

    // 3 standalone buttons are replaced by 更多 ▾ menu with keyboard navigation
    await expect(
      modelsPage.getByRole("button", { name: "一键配置主流大模型" }),
    ).toHaveCount(0);
    const moreBtn = modelsPage.getByRole("button", { name: "更多 ▾" });
    await expect(moreBtn).toBeVisible();
    await moreBtn.focus();
    await page.keyboard.press("ArrowDown");
    const menu = page.getByRole("menu", { name: "模型管理更多工具" });
    await expect(menu).toBeVisible();
    const firstMenuItem = menu.getByRole("menuitem", {
      name: "一键配置主流大模型",
    });
    await expect(firstMenuItem).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(menu).toHaveCount(0);
    await expect(moreBtn).toBeFocused();

    // Tabbing out of the 更多 ▾ menu must dismiss it and leave the compact selector unobstructed
    await page.keyboard.press("ArrowDown");
    await expect(menu).toBeVisible();
    await expect(firstMenuItem).toBeFocused();
    await page.keyboard.press("Tab");
    await expect(menu).toHaveCount(0);
    await expect(compactSelect).toBeFocused();
    const selectHitUnobstructed = await compactSelect.evaluate((el) => {
      const r = el.getBoundingClientRect();
      const hit = document.elementFromPoint(
        r.left + r.width / 2,
        r.top + r.height / 2,
      );
      return hit === el || el.contains(hit);
    });
    expect(selectHitUnobstructed).toBe(true);

    // Bidirectional cross-breakpoint focus return:
    // Direction A: open from 900px 更多 ▾ -> resize to 1232px -> Escape -> focus lands on visible wide button
    await moreBtn.focus();
    await page.keyboard.press("ArrowDown");
    await expect(firstMenuItem).toBeFocused();
    await page.keyboard.press("Enter");
    const batchDialog = page.getByRole("dialog", {
      name: "一键配置主流大模型",
    });
    await expect(batchDialog).toBeVisible();
    await page.setViewportSize({ width: 1232, height: 700 });
    await expect(modelsPage).toHaveAttribute("data-compact-layout", "false");
    await page.keyboard.press("Escape");
    await expect(batchDialog).toHaveCount(0);
    const wideBatchBtn = modelsPage.getByRole("button", {
      name: "一键配置主流大模型",
      exact: true,
    });
    await expect(wideBatchBtn).toBeFocused();

    // Direction B: open from 1232px standalone button -> resize to 900px -> Escape -> focus lands on visible 更多 ▾
    await wideBatchBtn.click();
    await expect(batchDialog).toBeVisible();
    await page.setViewportSize({ width: 900, height: 600 });
    await expect(modelsPage).toHaveAttribute("data-compact-layout", "true");
    await page.keyboard.press("Escape");
    await expect(batchDialog).toHaveCount(0);
    await expect(
      modelsPage.getByRole("button", { name: "更多 ▾" }),
    ).toBeFocused();

    // Fill draft before toggling theme and exercising true 200% zoom (450x300 = 200% of 900x600)
    const nameInput = modelsPage
      .getByRole("region", { name: "Codex 模型配置" })
      .getByRole("textbox", { name: "配置名称", exact: true });
    await nameInput.fill("narrow-498-draft");
    const inputHandle = await nameInput.elementHandle();

    await page.getByTestId("theme-toggle").click();
    await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");

    // True 200% zoom viewport (450x300 for 900x600 window & 640x360 for 1280x720 window)
    for (const zoomedSize of [
      { width: 640, height: 360 },
      { width: 450, height: 300 },
    ]) {
      await page.setViewportSize(zoomedSize);
      await expectNoHorizontalOverflow(page);
      await expect(nameInput).toHaveValue("narrow-498-draft");
      expect(await inputHandle!.evaluate((el) => el.isConnected)).toBe(true);
      await nameInput.scrollIntoViewIfNeeded();
      await nameInput.focus();
      await expect(nameInput).toBeFocused();
      // Keyboard Tab moves focus cleanly with a single active focus owner
      await page.keyboard.press("Tab");
      const activeIsSingleAndVisible = await page.evaluate(() => {
        const el = document.activeElement as HTMLElement | null;
        if (!el || el === document.body) return false;
        const rect = el.getBoundingClientRect();
        return rect.width > 0 && rect.height > 0;
      });
      expect(activeIsSingleAndVisible).toBe(true);
    }

    // Crossing back through 900x600 -> 1232x700 preserves the exact DOM node and draft
    await page.setViewportSize({ width: 900, height: 600 });
    await expectNoHorizontalOverflow(page);
    await expect(nameInput).toHaveValue("narrow-498-draft");
    expect(await inputHandle!.evaluate((el) => el.isConnected)).toBe(true);

    await page.setViewportSize({ width: 1232, height: 700 });
    await expect(modelsPage).toHaveAttribute("data-compact-layout", "false");
    await expect(nameInput).toHaveValue("narrow-498-draft");
    expect(await inputHandle!.evaluate((el) => el.isConnected)).toBe(true);

    // 2. MCP at 900x600: TRUE single-column stacked layout, operable switches, and scrollable matrix preserving sticky row names
    await page.setViewportSize({ width: 900, height: 600 });
    await openRendererPage(page, "/mcp");
    const mcpPage = page.getByTestId("mcp-page");
    await expect(mcpPage).toHaveAttribute("data-compact-layout", "true");
    await expect(mcpPage.locator(".fy-split-panes")).toHaveAttribute(
      "data-stacked",
      "true",
    );
    await expectNoHorizontalOverflow(page);

    const stackGeometry = await mcpPage.evaluate((root) => {
      const list = root.querySelector<HTMLElement>(".fy-feature-list-panel");
      const detail = root.querySelector<HTMLElement>(
        ".fy-feature-detail-scroll",
      );
      if (!list || !detail) return null;
      const lr = list.getBoundingClientRect();
      const dr = detail.getBoundingClientRect();
      return {
        listBottom: lr.bottom,
        detailTop: dr.top,
        widthDelta: Math.abs(lr.width - dr.width),
      };
    });
    expect(stackGeometry).not.toBeNull();
    expect(stackGeometry!.detailTop).toBeGreaterThanOrEqual(
      stackGeometry!.listBottom - 2,
    );
    expect(stackGeometry!.widthDelta).toBeLessThanOrEqual(4);

    const switches = mcpPage
      .locator(".fy-feature-assignments:visible")
      .getByRole("switch");
    await expect(switches).toHaveCount(7);
    await switches.last().scrollIntoViewIfNeeded();
    await expect(switches.last()).toBeInViewport();

    // Matrix mode at 900x600: horizontal scroll keeps sticky row name visible and checkboxes operable
    await mcpPage
      .getByRole("button", { name: "分配矩阵", exact: true })
      .click();
    const matrixScroll = mcpPage.locator(".fy-matrix-scroll");
    await expect(matrixScroll).toBeVisible();
    await expectNoHorizontalOverflow(page);
    const stickyRowCheck = await matrixScroll.evaluate((scroller) => {
      const beforeLeft = scroller.getBoundingClientRect().left;
      scroller.scrollLeft = 240;
      const stickyCell = scroller.querySelector<HTMLElement>(
        "tbody .fy-matrix-sticky-col",
      );
      if (!stickyCell) return null;
      const cellRect = stickyCell.getBoundingClientRect();
      return {
        scrolled: scroller.scrollLeft,
        text: stickyCell.textContent?.trim(),
        leftDelta: Math.abs(cellRect.left - beforeLeft),
        visibleWidth: cellRect.width,
      };
    });
    expect(stickyRowCheck).not.toBeNull();
    expect(stickyRowCheck!.text?.length).toBeGreaterThan(0);
    expect(stickyRowCheck!.visibleWidth).toBeGreaterThan(80);
    expect(stickyRowCheck!.leftDelta).toBeLessThanOrEqual(4);

    // 200% zoom on MCP (450x300): real hit-test, click/Space toggle on matrix checkbox AND detail switch
    await page.setViewportSize({ width: 450, height: 300 });
    await expectNoHorizontalOverflow(page);
    await expect(matrixScroll).toBeVisible();

    const matrixCheckbox = matrixScroll
      .locator('tbody input[type="checkbox"]:not(:disabled)')
      .first();
    await matrixCheckbox.scrollIntoViewIfNeeded();
    const matrixCellHitOk = await matrixCheckbox.evaluate((el) => {
      const r = el.getBoundingClientRect();
      const hit = document.elementFromPoint(
        r.left + r.width / 2,
        r.top + r.height / 2,
      );
      return Boolean(
        hit && (hit === el || el.contains(hit) || hit.contains(el)),
      );
    });
    expect(matrixCellHitOk).toBe(true);
    const wasMatrixChecked = await matrixCheckbox.isChecked();
    await matrixCheckbox.focus();
    await page.keyboard.press("Space");
    await expect(matrixCheckbox).toBeChecked({ checked: !wasMatrixChecked });
    // Revert draft cleanly via Space so page returns to initial state
    await page.keyboard.press("Space");
    await expect(matrixCheckbox).toBeChecked({ checked: wasMatrixChecked });

    // Switch back to detail view at 450x300 and verify real switch hit-test + Space toggle
    const detailModeBtn = mcpPage.getByRole("button", {
      name: "列表详情",
      exact: true,
    });
    await detailModeBtn.scrollIntoViewIfNeeded();
    await detailModeBtn.click();
    const zoomedSwitch = mcpPage
      .locator(".fy-feature-assignments:visible")
      .getByRole("switch")
      .first();
    await zoomedSwitch.scrollIntoViewIfNeeded();
    const switchHitOk = await zoomedSwitch.evaluate((el) => {
      const r = el.getBoundingClientRect();
      const hit = document.elementFromPoint(
        r.left + r.width / 2,
        r.top + r.height / 2,
      );
      return Boolean(hit && (hit === el || el.contains(hit)));
    });
    expect(switchHitOk).toBe(true);
    const initialAriaChecked = await zoomedSwitch.getAttribute("aria-checked");
    await zoomedSwitch.focus();
    await page.keyboard.press("Space");
    await expect(zoomedSwitch).toHaveAttribute(
      "aria-checked",
      initialAriaChecked === "true" ? "false" : "true",
    );

    await expectSingleAssignment(page, "mcp.toggle", {
      id: "fixture-context",
      target: "qoderwork",
      enabled: initialAriaChecked !== "true",
    });
    await expectHealthyPage(page, health);
  });

  test("AC-3/AC-4 item 1: 160-char Chinese and unbroken ASCII RemoveAccountDialog stays bounded and hit-testable at 450x300", async ({
    page,
  }) => {
    await page.emulateMedia({ reducedMotion: "reduce" });
    await installRichTauriFeatureFixture(page);

    const longZhTail = "末尾核对甲乙丙丁戊己庚辛壬癸一二";
    const longZhLogin =
      "超长中文认证账号名称用于核对移除确认弹窗标题断词限制头部与确认按钮可达性"
        .repeat(5)
        .slice(0, 160 - longZhTail.length) + longZhTail;
    const longAsciiTail = "tailcheck1";
    const longAsciiLogin =
      "longunbrokenaccountidentifier" +
      "x".repeat(160 - 29 - longAsciiTail.length) +
      longAsciiTail;
    expect(longZhLogin).toHaveLength(160);
    expect(longAsciiLogin).toHaveLength(160);

    await page.addInitScript(
      ({ zhLogin, asciiLogin }) => {
        const baseInvoke = window.__TAURI_INTERNALS__.invoke;
        window.__TAURI_INTERNALS__.invoke = async (command, payload) => {
          if (command === "managed_auth_get_overview") {
            const overview = (await baseInvoke(command, payload)) as {
              accounts?: Array<{ login: string }>;
            };
            if (Array.isArray(overview.accounts)) {
              if (overview.accounts[0]) overview.accounts[0].login = zhLogin;
              if (overview.accounts[1]) overview.accounts[1].login = asciiLogin;
            }
            return overview;
          }
          return baseInvoke(command, payload);
        };
      },
      { zhLogin: longZhLogin, asciiLogin: longAsciiLogin },
    );

    const health = monitorPageHealth(page);
    await page.setViewportSize({ width: 450, height: 300 });
    await openRendererPage(page, "/auth");

    const openRemoveDialogFor = async (accountIndex: number) => {
      const accountItem = page.getByTestId(
        `managed-auth-account-ma1:${String(accountIndex + 1).repeat(32)}`,
      );
      await accountItem.click();
      const removeTrigger = page.getByRole("button", {
        name: "移除账号",
        exact: true,
      });
      await removeTrigger.scrollIntoViewIfNeeded();
      await removeTrigger.click();
      const dialog = page.getByRole("dialog", { name: /^移除/ });
      await expect(dialog).toBeVisible();
      return dialog;
    };

    // 1a. 160-char unbroken ASCII account name (cancel after verifying word-break, full name, and hit-testable confirm)
    const asciiDialog = await openRemoveDialogFor(1);
    await expectNoHorizontalOverflow(page);
    const asciiMetrics = await asciiDialog.evaluate((dialogNode) => {
      const header = dialogNode.querySelector<HTMLElement>(
        ".fy-control-dialog-header",
      )!;
      const heading = dialogNode.querySelector<HTMLElement>(
        ".fy-control-dialog-heading",
      )!;
      const title = dialogNode.querySelector<HTMLElement>(
        ".fy-control-dialog-title",
      )!;
      const body = dialogNode.querySelector<HTMLElement>(
        ".fy-control-dialog-content",
      )!;
      const confirmBtn = Array.from(
        dialogNode.querySelectorAll<HTMLButtonElement>("button"),
      ).find((b) => b.textContent?.trim() === "移除账号")!;
      const confirmRect = confirmBtn.getBoundingClientRect();
      const hit = document.elementFromPoint(
        confirmRect.left + confirmRect.width / 2,
        confirmRect.top + confirmRect.height / 2,
      );
      heading.scrollTop = heading.scrollHeight;
      const headingRect = heading.getBoundingClientRect();
      const titleRect = title.getBoundingClientRect();
      return {
        dialogOverflowX: dialogNode.scrollWidth - dialogNode.clientWidth,
        titleOverflowX: title.scrollWidth - title.clientWidth,
        titleText: title.textContent ?? "",
        titleEndReachable: titleRect.bottom <= headingRect.bottom + 2,
        headerHasLongDesc: (header.textContent ?? "").includes(
          "将删除 FyAgent 保存的账号凭证及其连接记录",
        ),
        bodyHasLongDesc: (body.textContent ?? "").includes(
          "将删除 FyAgent 保存的账号凭证及其连接记录",
        ),
        confirmBottom: confirmRect.bottom,
        confirmHitOk: Boolean(
          hit && (hit === confirmBtn || confirmBtn.contains(hit)),
        ),
      };
    });
    expect(asciiMetrics.dialogOverflowX).toBeLessThanOrEqual(1);
    expect(asciiMetrics.titleOverflowX).toBeLessThanOrEqual(1);
    expect(asciiMetrics.titleText).toContain(longAsciiLogin);
    expect(asciiMetrics.titleText).toContain(longAsciiTail);
    expect(asciiMetrics.titleEndReachable).toBe(true);
    expect(asciiMetrics.headerHasLongDesc).toBe(false);
    expect(asciiMetrics.bodyHasLongDesc).toBe(true);
    expect(asciiMetrics.confirmBottom).toBeLessThanOrEqual(300);
    expect(asciiMetrics.confirmHitOk).toBe(true);
    await asciiDialog
      .getByRole("button", { name: "取消", exact: true })
      .click();
    await expect(asciiDialog).toHaveCount(0);

    // 1b. 160-char Chinese account name (verify full name & actually click confirm)
    const backBtn = page.getByRole("button", { name: "返回账号列表" });
    if (await backBtn.isVisible()) {
      await backBtn.click();
    }
    const zhDialog = await openRemoveDialogFor(0);
    const zhMetrics = await zhDialog.evaluate((dialogNode) => {
      const header = dialogNode.querySelector<HTMLElement>(
        ".fy-control-dialog-header",
      )!;
      const heading = dialogNode.querySelector<HTMLElement>(
        ".fy-control-dialog-heading",
      )!;
      const title = dialogNode.querySelector<HTMLElement>(
        ".fy-control-dialog-title",
      )!;
      const body = dialogNode.querySelector<HTMLElement>(
        ".fy-control-dialog-content",
      )!;
      const confirmBtn = Array.from(
        dialogNode.querySelectorAll<HTMLButtonElement>("button"),
      ).find((b) => b.textContent?.trim() === "移除账号")!;

      const confirmRect = confirmBtn.getBoundingClientRect();
      const hit = document.elementFromPoint(
        confirmRect.left + confirmRect.width / 2,
        confirmRect.top + confirmRect.height / 2,
      );

      heading.scrollTop = heading.scrollHeight;
      const headingRect = heading.getBoundingClientRect();
      const titleRect = title.getBoundingClientRect();

      return {
        dialogOverflowX: dialogNode.scrollWidth - dialogNode.clientWidth,
        titleOverflowX: title.scrollWidth - title.clientWidth,
        titleText: title.textContent ?? "",
        titleEndReachable: titleRect.bottom <= headingRect.bottom + 2,
        headerHasLongDesc: (header.textContent ?? "").includes(
          "将删除 FyAgent 保存的账号凭证及其连接记录",
        ),
        bodyHasLongDesc: (body.textContent ?? "").includes(
          "将删除 FyAgent 保存的账号凭证及其连接记录",
        ),
        confirmRect: {
          top: confirmRect.top,
          bottom: confirmRect.bottom,
          left: confirmRect.left,
          right: confirmRect.right,
        },
        confirmHitOk: Boolean(
          hit && (hit === confirmBtn || confirmBtn.contains(hit)),
        ),
      };
    });
    expect(zhMetrics.dialogOverflowX).toBeLessThanOrEqual(1);
    expect(zhMetrics.titleOverflowX).toBeLessThanOrEqual(1);
    expect(zhMetrics.titleText).toContain(longZhLogin);
    expect(zhMetrics.titleText).toContain(longZhTail);
    expect(zhMetrics.titleEndReachable).toBe(true);
    expect(zhMetrics.headerHasLongDesc).toBe(false);
    expect(zhMetrics.bodyHasLongDesc).toBe(true);
    expect(zhMetrics.confirmRect.top).toBeGreaterThanOrEqual(0);
    expect(zhMetrics.confirmRect.bottom).toBeLessThanOrEqual(300);
    expect(zhMetrics.confirmRect.right).toBeLessThanOrEqual(450);
    expect(zhMetrics.confirmHitOk).toBe(true);
    await zhDialog
      .getByRole("button", { name: "移除账号", exact: true })
      .click();
    await expect(zhDialog).toHaveCount(0);
    const removeCalls = await page.evaluate(() =>
      window.__FYAGENT_FEATURE_FIXTURE__.calls.filter(
        (call) => call.command === "managed_auth_remove_account",
      ),
    );
    expect(removeCalls).toHaveLength(1);

    await expectHealthyPage(page, health);
  });

  test("AC-3/AC-4 item 2: 30-day usage chart ArrowRight to day 2 avoids X-axis label overlap and clipping", async ({
    page,
  }) => {
    await page.emulateMedia({ reducedMotion: "reduce" });
    await installRichTauriFeatureFixture(page);
    await page.addInitScript(() => {
      const baseInvoke = window.__TAURI_INTERNALS__.invoke;
      const now = Math.floor(Date.now() / 1000);
      const num = (v: number) => ({ value: v, reason: null });
      const dates30 = Array.from({ length: 30 }, (_, index) => {
        const d = new Date(Date.UTC(2026, 10, 13 + index));
        return d.toISOString().slice(0, 10);
      });
      const dates7 = dates30.slice(-7);
      const makeMetrics = (scale: number) => ({
        requests: num(scale),
        inputTokens: num(scale * 3000),
        outputTokens: num(scale * 2000),
        cacheCreationTokens: num(0),
        cacheReadTokens: num(scale * 1000),
        totalTokens: num(scale * 5000),
        cacheHitRate: num(0.2),
        estimatedCostUsd: num(scale * 0.25),
        sourceIds: ["codex:codex_session"],
      });
      const sources = [
        {
          sourceId: "codex:codex_session",
          appType: "codex",
          availability: "available",
          lastSyncCompletedAt: now - 60,
          lastRecordedAt: now - 120,
          reason: null,
        },
      ];
      window.__TAURI_INTERNALS__.invoke = async (command, payload) => {
        if (command === "get_usage_dashboard") {
          const raw = payload as
            | {
                days?: number;
                query?: { days?: number };
                request?: { days?: number };
              }
            | undefined;
          const days = raw?.query?.days ?? raw?.request?.days ?? raw?.days ?? 7;
          const dates = days === 30 ? dates30 : dates7;
          return {
            summary: makeMetrics(dates.length),
            trends: dates.map((date, idx) => ({
              date,
              metrics: makeMetrics(idx + 1),
            })),
            sources,
          };
        }
        if (command === "get_usage_day_breakdown") {
          const raw = payload as
            | {
                date?: string;
                query?: { date?: string };
                request?: { date?: string };
              }
            | undefined;
          const date =
            raw?.query?.date ?? raw?.request?.date ?? raw?.date ?? dates7[6];
          return {
            date,
            summary: makeMetrics(2),
            byApp: [],
            byModel: [],
            topSessions: [],
            sessionCoverageReason: null,
            sources,
          };
        }
        if (command === "list_usage_quota_channels") return [];
        return baseInvoke(command, payload);
      };
    });

    const health = monitorPageHealth(page);
    await page.setViewportSize({ width: 900, height: 600 });
    await openRendererPage(page, "/agents");
    await page.getByTestId("system-safety-trigger").click();
    const safetyDrawer30 = page.getByRole("dialog", { name: "系统与安全" });
    await expect(safetyDrawer30).toBeVisible();
    await safetyDrawer30.getByTestId("usage-quota-trigger").click();
    const uqDialog = page.getByRole("dialog", { name: "Token 用量与套餐额度" });
    await expect(uqDialog).toBeVisible();
    await uqDialog.getByRole("button", { name: "近 30 天" }).click();
    const day1Bar = uqDialog.getByTestId("uq-trend-bar-2026-11-13");
    const day2Bar = uqDialog.getByTestId("uq-trend-bar-2026-11-14");
    await expect(day1Bar).toBeVisible();
    await day1Bar.focus();
    await page.keyboard.press("ArrowRight");
    await expect(day2Bar).toHaveAttribute("aria-pressed", "true");
    await expect(uqDialog.getByTestId("uq-chart-readout")).toContainText(
      "2026-11-14",
    );

    for (const size of [
      { width: 900, height: 600 },
      { width: 450, height: 300 },
    ]) {
      await page.setViewportSize(size);
      const axisAudit = await uqDialog.evaluate((dialogNode) => {
        const chart = dialogNode.querySelector<HTMLElement>(".fy-uq-chart")!;
        const chartRect = chart.getBoundingClientRect();
        const labels = Array.from(
          chart.querySelectorAll<HTMLElement>(
            ".fy-uq-bar-label:not(.is-hidden)",
          ),
        ).map((el) => {
          const r = el.getBoundingClientRect();
          return {
            text: el.textContent?.trim() ?? "",
            x: r.x,
            y: r.y,
            width: r.width,
            height: r.height,
            left: r.left,
            right: r.right,
            bottom: r.bottom,
          };
        });
        return {
          chartLeft: chartRect.left,
          chartRight: chartRect.right,
          chartBottom: chartRect.bottom,
          labels,
        };
      });
      expect(axisAudit.labels.length).toBeGreaterThanOrEqual(4);
      const sorted = [...axisAudit.labels].sort((a, b) => a.left - b.left);
      for (let i = 0; i < sorted.length; i += 1) {
        const label = sorted[i];
        expect(label.left).toBeGreaterThanOrEqual(axisAudit.chartLeft - 1);
        expect(label.right).toBeLessThanOrEqual(axisAudit.chartRight + 1);
        expect(label.bottom).toBeLessThanOrEqual(axisAudit.chartBottom + 1);
        if (i > 0) {
          expect(boxesOverlap(sorted[i - 1], label)).toBe(false);
          expect(label.left - sorted[i - 1].right).toBeGreaterThanOrEqual(2);
        }
      }
    }

    await page.setViewportSize({ width: 900, height: 600 });
    await uqDialog.getByRole("button", { name: "近 7 天" }).click();
    await expect(
      uqDialog.locator(".fy-uq-bar-label:not(.is-hidden)"),
    ).toHaveCount(7);
    await uqDialog.getByRole("button", { name: "关闭", exact: true }).click();
    await expect(uqDialog).toHaveCount(0);
    await expectHealthyPage(page, health);
  });

  test("AC-3/AC-4 item 3: <=560px (450x300) TopBar brand avoids collision and MCP reclaims usable workspace height", async ({
    page,
  }) => {
    await page.emulateMedia({ reducedMotion: "reduce" });
    await installRichTauriFeatureFixture(page);
    const health = monitorPageHealth(page);

    await page.setViewportSize({ width: 450, height: 300 });
    await openRendererPage(page, "/mcp");
    await expectNoHorizontalOverflow(page);

    const topBarAudit = await page.evaluate(() => {
      const brand = document.querySelector<HTMLElement>(".fy-brand")!;
      const actions = document.querySelector<HTMLElement>(
        ".fy-top-bar-actions",
      )!;
      const firstAction = actions.querySelector<HTMLElement>("button")!;
      const br = brand.getBoundingClientRect();
      const ar = actions.getBoundingClientRect();
      const fr = firstAction.getBoundingClientRect();
      return {
        brand: {
          x: br.x,
          y: br.y,
          width: br.width,
          height: br.height,
          right: br.right,
        },
        actions: {
          x: ar.x,
          y: ar.y,
          width: ar.width,
          height: ar.height,
          left: ar.left,
        },
        firstActionLeft: fr.left,
      };
    });
    expect(boxesOverlap(topBarAudit.brand, topBarAudit.actions)).toBe(false);
    expect(topBarAudit.brand.right).toBeLessThanOrEqual(
      topBarAudit.firstActionLeft - 2,
    );

    const mcpSpaceAudit = await page.evaluate(() => {
      const viewport = document.querySelector<HTMLElement>(
        ".fy-content-viewport",
      )!;
      const splitPanes =
        document.querySelector<HTMLElement>(".fy-split-panes")!;
      const vr = viewport.getBoundingClientRect();
      const sr = splitPanes.getBoundingClientRect();
      return {
        viewportHeight: vr.height,
        viewportScrollable: viewport.scrollHeight > viewport.clientHeight,
        visibleSplitHeightBeforeScroll: Math.max(0, vr.bottom - sr.top),
      };
    });
    expect(mcpSpaceAudit.viewportHeight).toBeGreaterThanOrEqual(190);
    expect(mcpSpaceAudit.viewportScrollable).toBe(true);
    expect(mcpSpaceAudit.visibleSplitHeightBeforeScroll).toBeGreaterThanOrEqual(
      90,
    );

    const mcpSwitch = page
      .getByTestId("mcp-page")
      .locator(".fy-feature-assignments:visible")
      .getByRole("switch")
      .first();
    await mcpSwitch.scrollIntoViewIfNeeded();
    const switchHit = await mcpSwitch.evaluate((el) => {
      const r = el.getBoundingClientRect();
      const hit = document.elementFromPoint(
        r.left + r.width / 2,
        r.top + r.height / 2,
      );
      return Boolean(hit && (hit === el || el.contains(hit)));
    });
    expect(switchHit).toBe(true);

    await expectHealthyPage(page, health);
  });
});

test("AC-1: short OMP form keeps the focused address clear of the commit header", async ({
  page,
}) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.setViewportSize({ width: 450, height: 300 });
  await installRichTauriFeatureFixture(page);
  const health = monitorPageHealth(page);
  await openRendererPage(page, "/models?target=omp");
  const models = page.getByTestId("models-page");
  const address = models.getByRole("textbox", { name: "Base URL" }).first();
  await expect(
    models.locator(".fy-models-commit-heading:visible").first(),
  ).toHaveCSS("position", "static");
  await expect(address).toBeVisible();

  await address.evaluate((input) => {
    input.scrollIntoView({ block: "center" });
  });
  await address.focus();
  await expect(address).toBeFocused();
  await expect
    .poll(() =>
      address.evaluate((input) => {
        const rect = input.getBoundingClientRect();
        const x = rect.left + rect.width / 2;
        return [
          rect.top + 2,
          rect.top + rect.height / 2,
          rect.bottom - 2,
        ].every((y) => document.elementFromPoint(x, y) === input);
      }),
    )
    .toBe(true);
  await expectHealthyPage(page, health);
});
