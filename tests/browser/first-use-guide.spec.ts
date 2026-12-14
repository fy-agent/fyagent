import { expect, test, type Locator, type Page } from "@playwright/test";

import {
  expectHealthyPage,
  expectNoHorizontalOverflow,
  monitorPageHealth,
  openRendererPage,
} from "./support";
import {
  featureFixtureCalls,
  installRichTauriFeatureFixture,
} from "./support/features";

const samples = [
  {
    title: "整理会议纪要为行动项",
    prompt: "把今天的产品同步记录整理成 3 条待办",
    output: "回归离线草稿恢复路径",
  },
  {
    title: "把口语草稿改成简明通知",
    prompt: "下周二晚上系统要维护半小时",
    output: "下周二 22:00–22:30",
  },
  {
    title: "归纳日志报错的排查顺序",
    prompt: "本地端口被占用导致启动失败",
    output: "确认目标端口是否已有旧进程残留",
  },
] as const;

function button(region: Locator, name: string) {
  return region.getByRole("button", { name, exact: true });
}

async function openGuide(page: Page, route = "/agents") {
  await installRichTauriFeatureFixture(page, { firstUseGuideState: "pending" });
  // Start with an empty workbench and three distinct installation states.
  // The shared fixture only covers the catalog and reports all apps installed.
  await page.addInitScript(() => {
    const original = window.__TAURI_INTERNALS__.invoke;
    window.__TAURI_INTERNALS__.invoke = async (command, payload = {}) => {
      if (command === "read_workbench_project") {
        window.__FYAGENT_FEATURE_FIXTURE__.calls.push({ command, payload });
        return { projects: [], current: null, scope: null };
      }
      if (command === "get_workbench_draft") {
        window.__FYAGENT_FEATURE_FIXTURE__.calls.push({ command, payload });
        return { draft: null, revision: null };
      }
      const result = await original(command, payload);
      if (
        command !== "get_agent_install_readiness" ||
        !result ||
        typeof result !== "object" ||
        (payload.agentId !== "opencode" && payload.agentId !== "grokbuild")
      )
        return result;
      const missing = payload.agentId === "opencode";
      return {
        ...result,
        installState: missing ? "not_installed" : "unknown",
        configurationEligibility: {
          state: missing ? "not_detected" : "unknown",
          evidence: "none",
        },
        inventoryState: "not_observed",
        updateState: "unknown",
        localVersion: null,
      };
    };
  });
  await openRendererPage(page, route);
  const guide = page.getByRole("region", { name: "首次使用引导" });
  const title = guide.getByRole("heading", { name: "直接开始你的第一件任务" });
  await expect(title).toBeFocused();
  await expect(title).toHaveCSS("outline-style", "solid");
  await expect(button(guide, "重新探测")).toBeEnabled();
  await expect(button(guide, "保存本地草稿")).toBeEnabled();
  await expect(button(guide, "发送任务")).toBeDisabled();
  return guide;
}

async function expectReadOnlyGuide(page: Page) {
  const calls = await featureFixtureCalls(page);
  // The task-first guide probes each target once. Opening or changing a
  // built-in example must not start another scan, submit, install or persist.
  expect(
    calls
      .filter(({ command }) => command === "get_agent_install_readiness")
      .map(({ payload }) => payload.agentId)
      .sort(),
  ).toEqual([
    "claude-code",
    "codex",
    "grokbuild",
    "omp",
    "opencode",
    "qoderwork",
    "trae-work",
    "workbuddy",
  ]);
  expect(
    calls.filter(
      ({ command }) =>
        !command.startsWith("get_") &&
        ![
          "read_workbench_project",
          "read_omp_config",
          "set_window_theme",
          "plugin:event|listen",
          "plugin:event|emit",
          "plugin:event|unlisten",
        ].includes(command),
    ),
  ).toEqual([]);
}

async function expectCatalog(page: Page) {
  const catalog = page.getByRole("region", { name: "AI 软件目录" });
  await expect(
    catalog.getByRole("heading", { name: "我的 AI 软件" }),
  ).toBeFocused();
  const cards = catalog.getByRole("article");
  await expect(cards).toHaveCount(8);
  for (const [name, state] of [
    ["Codex", "已安装"],
    ["OpenCode", "未安装"],
    ["Grok Build", "状态未知"],
  ] as const) {
    await expect(
      cards
        .filter({ has: page.getByRole("heading", { name, exact: true }) })
        .locator(".fy-agent-directory-status"),
    ).toHaveText(state);
  }
  const descriptions = catalog.locator(".fy-agent-directory-description");
  await expect(descriptions).toHaveCount(8);
  for (const text of await descriptions.allTextContents()) {
    expect(text.trim()).not.toBe("");
    expect(text).not.toMatch(/不支持|不安装|暂无法确认/u);
  }
  // Software artwork now lives on the catalog cards, not on the task canvas.
  const frames = cards.locator('.fy-catalog-brand-frame[data-size="detail"]');
  await expect(frames).toHaveCount(8);
  for (const frame of await frames.all()) {
    await expect(frame).toHaveCSS("width", "64px");
    await expect(frame).toHaveCSS("height", "64px");
    const image = frame.locator("img");
    await expect(image).toHaveCSS("width", "48px");
    await expect(image).toHaveCSS("height", "48px");
    await expect
      .poll(() =>
        image.evaluate(
          (node) =>
            node instanceof HTMLImageElement &&
            node.complete &&
            node.naturalWidth > 0,
        ),
      )
      .toBe(true);
  }
  await expectNoHorizontalOverflow(page);
  expect(
    (await featureFixtureCalls(page)).filter(
      ({ command }) => command === "dismiss_first_use_guide",
    ),
  ).toHaveLength(1);
}

async function expectReachable(item: Locator) {
  await item.evaluate((node) =>
    node.scrollIntoView({
      block: "center",
      inline: "nearest",
      behavior: "instant",
    }),
  );
  await expect(item).toBeInViewport({ ratio: 1 });
  await item.click({ trial: true });
}

for (const [index, sample] of samples.entries()) {
  test(`first use previews ${sample.title} and persists completion`, async ({
    page,
  }, testInfo) => {
    const health = monitorPageHealth(page);
    await page.setViewportSize({ width: 1232, height: 700 });
    const guide = await openGuide(page);
    const draft = guide.getByRole("textbox", { name: /任务内容/u });
    const localText = "保留这段试写内容";
    await draft.fill(localText);
    const demo = guide.getByRole("region", { name: "示例演示预览" });
    const open = button(guide, "查看示例演示");
    const complete = button(guide, "查看全部软件");
    await open.click();
    await expect(demo.getByRole("heading", { level: 2 })).toHaveText(
      "非敏感本地示例体验",
    );
    await expect(demo).toHaveAttribute("data-result-kind", "sample_demo");
    await expect(demo).toContainText("不会调用真实模型、不会覆盖你的任务草稿");
    const choices = demo.getByRole("group", { name: "选择示例演示场景" });
    await expect(choices.getByRole("button")).toHaveText(
      samples.map(({ title }) => title),
    );
    for (const choice of samples)
      await expectReachable(button(choices, choice.title));
    await expectReachable(button(demo, "关闭示例"));
    await expectReachable(complete);
    const target = button(choices, sample.title);
    await target.click();
    await expect(target).toHaveAttribute("aria-pressed", "true");
    await expect(choices.getByRole("button", { pressed: true })).toHaveCount(1);
    await expect(target).toBeInViewport({ ratio: 1 });
    await expect(button(demo, "关闭示例")).toBeInViewport({ ratio: 1 });
    await expect(complete).toBeInViewport({ ratio: 1 });
    await expect(demo).toContainText(sample.prompt);
    await expect(demo.locator("pre")).toContainText(sample.output);
    await expect(draft).toHaveValue(localText);
    await expectNoHorizontalOverflow(page);
    await page.screenshot({
      animations: "disabled",
      path: testInfo.outputPath(`guide-example-${index}.png`),
    });
    const alternative = samples[(index + 1) % samples.length]!;
    await button(choices, alternative.title).click();
    await expect(target).toHaveAttribute("aria-pressed", "false");
    await expect(demo.locator("pre")).toContainText(alternative.output);
    await button(demo, "关闭示例").click();
    await expect(demo).toHaveCount(0);
    await expect(draft).toHaveValue(localText);
    await expect(button(guide, "发送任务")).toBeDisabled();
    await expectReadOnlyGuide(page);
    const recorded = JSON.stringify(await featureFixtureCalls(page));
    expect(recorded).not.toContain(localText);
    expect(recorded).not.toContain(sample.prompt);
    await complete.click();
    await expectCatalog(page);
    await page.reload();
    await expect(
      page.getByRole("heading", { name: "我的 AI 软件" }),
    ).toBeVisible();
    await expect(guide).toHaveCount(0);
    await expectHealthyPage(page, health);
  });
}

test("unfinished onboarding resumes and can be skipped", async ({ page }) => {
  const health = monitorPageHealth(page);
  const guide = await openGuide(page, "/workbench");
  await button(guide, "查看示例演示").click();
  await expect(
    guide.getByRole("region", { name: "示例演示预览" }),
  ).toBeVisible();
  await expectReadOnlyGuide(page);
  await page.reload();
  await expect(
    guide.getByRole("heading", { name: "直接开始你的第一件任务" }),
  ).toBeFocused();
  await expect(button(guide, "查看示例演示")).toBeVisible();
  await button(guide, "跳过，进入工作台").click();
  await expect(page).toHaveURL(/#\/workbench$/);
  await expect(
    page
      .getByRole("navigation", { name: "主导航" })
      .getByRole("link", { name: "工作台", exact: true }),
  ).toHaveAttribute("aria-current", "page");
  expect(
    (await featureFixtureCalls(page)).filter(
      ({ command }) => command === "dismiss_first_use_guide",
    ),
  ).toHaveLength(1);
  const empty = page
    .getByTestId("workbench-home")
    .getByText("还没有项目", { exact: true });
  await expect(empty).toBeVisible();
  await page.reload();
  await expect(empty).toBeVisible();
  await expect(guide).toHaveCount(0);
  await page
    .getByRole("navigation", { name: "主导航" })
    .getByRole("link", { name: "连接与能力", exact: true })
    .click();
  await expect(
    page.getByRole("heading", { name: "我的 AI 软件" }),
  ).toBeVisible();
  await expect(guide).toHaveCount(0);
  await expectHealthyPage(page, health);
});

for (const theme of ["light", "dark"] as const) {
  test(`first-use guide stays reachable with keyboard and viewport changes in ${theme}`, async ({
    page,
    browserName,
  }, testInfo) => {
    // Option-Tab reaches buttons under macOS keyboard-access settings.
    const tabKey = browserName === "webkit" ? "Alt+Tab" : "Tab";
    await page.emulateMedia({ colorScheme: theme, reducedMotion: "reduce" });
    await page.addInitScript(
      (value) => localStorage.setItem("fyagent-theme", value),
      theme,
    );
    const health = monitorPageHealth(page);
    const guide = await openGuide(page);
    await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
    const preview = button(guide, "查看示例演示");
    const complete = button(guide, "查看全部软件");
    const actions = [
      button(guide, "重新探测"),
      button(guide, "划词改写"),
      button(guide, "跳过，进入工作台"),
      button(guide, "接通或切换来源"),
      guide.getByRole("textbox", { name: /任务内容/u }),
      button(guide, "保存本地草稿"),
      preview,
    ];
    for (const viewport of [
      { width: 1232, height: 700 },
      { width: 900, height: 600 },
      { width: 1232, height: 700 },
    ]) {
      await page.setViewportSize(viewport);
      await expectNoHorizontalOverflow(page);
      for (const item of [...actions, complete]) await expectReachable(item);
    }
    const heading = guide.getByRole("heading", { level: 1 });
    await heading.focus();
    await page.screenshot({
      animations: "disabled",
      path: testInfo.outputPath(`guide-question-${theme}.png`),
    });
    for (const item of actions) {
      await page.keyboard.press(tabKey);
      await expect(item).toBeFocused();
    }
    await page.keyboard.press("Enter");
    const demo = guide.getByRole("region", { name: "示例演示预览" });
    await expect(demo).toBeVisible();
    await expect(button(guide, "收起示例演示")).toBeFocused();
    await page.keyboard.press(tabKey);
    await expect(button(demo, "关闭示例")).toBeFocused();
    for (const sample of samples) {
      await page.keyboard.press(tabKey);
      const choice = button(demo, sample.title);
      await expect(choice).toBeFocused();
      await page.keyboard.press("Enter");
      await expect(choice).toHaveAttribute("aria-pressed", "true");
      await expect(demo.locator("pre")).toContainText(sample.output);
    }
    await page.screenshot({
      animations: "disabled",
      path: testInfo.outputPath(`guide-preview-${theme}.png`),
    });
    await page.keyboard.press(tabKey);
    await expect(complete).toBeFocused();
    await expectReadOnlyGuide(page);
    await page.keyboard.press("Enter");
    await expectCatalog(page);
    await page.reload();
    await expect(
      page.getByRole("heading", { name: "我的 AI 软件" }),
    ).toBeVisible();
    await expect(guide).toHaveCount(0);
    await expectHealthyPage(page, health);
  });
}
