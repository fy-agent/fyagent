import { readFileSync } from "node:fs";
import { expect, test, type Locator } from "@playwright/test";

import {
  expectHealthyPage,
  expectNoHorizontalOverflow,
  monitorPageHealth,
  openRendererPage,
  requiredBox,
} from "./support";
import {
  featureFixtureCalls,
  installRichTauriFeatureFixture,
} from "./support/features";

const agentOrder = [
  "WorkBuddy",
  "Codex",
  "Claude Code",
  "OpenCode",
  "Oh My Pi (omp)",
  "Grok Build",
  "QoderWork CN",
  "TRAE Work CN",
] as const;

const modelTargetOrder = [
  "WorkBuddy",
  "Codex",
  "Claude Code",
  "OpenCode",
  "Oh My Pi (omp)",
  "Grok Build",
  "QoderWork CN",
] as const;

const modelTargetIconSources = [
  "workbuddy.png",
  "inline-svg",
  "inline-svg",
  "inline-svg",
  "inline-svg",
  "inline-svg",
  "qoderwork.png",
] as const;

function agentSelector(page: Parameters<typeof openRendererPage>[0]): Locator {
  return page.getByRole("region", { name: "AI 软件目录" });
}

function agentItem(
  page: Parameters<typeof openRendererPage>[0],
  name: (typeof agentOrder)[number],
): Locator {
  return agentSelector(page)
    .locator(".fy-agent-directory-card")
    .filter({ has: page.getByRole("heading", { name, exact: true }) });
}

async function expectSingleSavePreview(
  page: Parameters<typeof openRendererPage>[0],
) {
  await expect(page.getByRole("button", { name: "应用更改" })).toBeVisible();
  await expect(page.getByRole("dialog", { name: "保存前确认" })).toHaveCount(0);
  await expect(page.getByText("将修改")).toBeVisible();
  await expect(
    page.getByTestId("change-plan-three-line-summary").locator("dt"),
  ).toHaveText(["影响哪些软件", "将开放哪些权限", "将走哪份计费来源"]);
  expect(
    (await featureFixtureCalls(page)).filter(
      (call) => call.command === "apply_change_plan",
    ),
  ).toHaveLength(0);
}

test("Agent directory keeps exact native order and accessible configuration entry points", async ({
  page,
}) => {
  await installRichTauriFeatureFixture(page);
  const health = monitorPageHealth(page);
  await openRendererPage(page, "/agents");

  await expect(page.getByTestId("agents-page")).toBeVisible();
  await expect(
    agentSelector(page).locator(".fy-agent-directory-card"),
  ).toHaveCount(8);
  await expect(page.getByRole("button", { name: "重新扫描" })).toBeEnabled();

  const items = agentSelector(page).locator(".fy-agent-directory-card");
  await expect(items).toHaveCount(8);
  expect(
    await items.evaluateAll((elements) =>
      elements.map(
        (element) => element.querySelector("h2")?.textContent?.trim() ?? "",
      ),
    ),
  ).toEqual([...agentOrder]);
  expect(
    await items.evaluateAll((elements) =>
      elements.map((element) => ({
        tagName: element.tagName,
        configureTabIndex:
          element.querySelector<HTMLButtonElement>("button")?.tabIndex ?? -1,
      })),
    ),
  ).toEqual(
    agentOrder.map((name) => ({
      tagName: "ARTICLE",
      configureTabIndex: name === "TRAE Work CN" ? -1 : 0,
    })),
  );

  await expect(agentSelector(page).getByText("尚未扫描")).toHaveCount(0);
  await expect(agentSelector(page).getByText("未确认")).toHaveCount(0);
  await expect(agentSelector(page).getByText("未安装")).toHaveCount(0);
  await expect(agentSelector(page).getByText("查看完整介绍")).toHaveCount(0);
  const traeDetailFrame = agentItem(page, "TRAE Work CN").locator(
    '[data-size="detail"]',
  );
  // Logical branding dimensions are asserted at rest, not against a
  // sub-pixel translated arrival frame. Keep the exact 48/64px assertions.
  await page.getByTestId("agents-page").evaluate(async (element) => {
    const surface = element.closest(".fy-persistent-surface");
    if (surface)
      await Promise.all(
        surface.getAnimations().map((animation) => animation.finished),
      );
  });
  await traeDetailFrame
    .locator("img")
    .evaluate((image: HTMLImageElement) => image.decode());
  expect(
    await traeDetailFrame.evaluate((frame) => {
      const image = frame.querySelector("img") as HTMLImageElement;
      return {
        naturalWidth: image.naturalWidth,
        frameWidth: frame.getBoundingClientRect().width,
        frameHeight: frame.getBoundingClientRect().height,
        artworkWidth: image.getBoundingClientRect().width,
        artworkHeight: image.getBoundingClientRect().height,
      };
    }),
  ).toEqual({
    naturalWidth: 48,
    frameWidth: 64,
    frameHeight: 64,
    artworkWidth: 48,
    artworkHeight: 48,
  });
  await expect(
    agentItem(page, "TRAE Work CN").getByRole("button", { name: "进行配置" }),
  ).toHaveCount(0);
  await expect(
    agentItem(page, "TRAE Work CN").getByText("暂不支持", { exact: true }),
  ).toBeVisible();
  await openRendererPage(page, "/agents?target=trae-work&section=models");
  await expect(page).toHaveURL(
    /#\/connections\/software\?target=trae-work&section=models$/,
  );
  await expect(
    page.getByRole("region", { name: "TRAE Work CN 配置" }),
  ).toBeVisible();

  await expectNoHorizontalOverflow(page);
  await expectHealthyPage(page, health);
});

test("Agent directory and Models keep their responsive 760px boundaries", async ({
  page,
}) => {
  await installRichTauriFeatureFixture(page);
  const health = monitorPageHealth(page);
  await openRendererPage(page, "/agents");
  const ensureScanned = async () => {
    await expect(page.getByRole("button", { name: "重新扫描" })).toBeEnabled();
  };

  await ensureScanned();

  const desktopCard = agentItem(page, "QoderWork CN");
  await expect(desktopCard).toBeVisible();
  expect(
    await desktopCard.evaluate(
      (card) =>
        getComputedStyle(card).gridTemplateColumns.trim().split(/\s+/).length,
    ),
  ).toBe(3);
  const desktopFrame = await requiredBox(
    desktopCard.locator('[data-size="detail"]'),
    "Agent directory artwork",
  );
  // A translated ancestor can produce 63.999984px after rectangle subtraction.
  // Keep sub-millipixel precision rather than requiring binary float equality.
  expect(desktopFrame.width).toBeCloseTo(64, 3);
  expect(desktopFrame.height).toBeCloseTo(64, 3);

  await page.setViewportSize({ width: 760, height: 900 });
  await openRendererPage(page, "/agents");
  await ensureScanned();
  const stackedAgentCard = agentItem(page, "QoderWork CN");
  expect(
    await stackedAgentCard.evaluate(
      (card) =>
        getComputedStyle(card).gridTemplateColumns.trim().split(/\s+/).length,
    ),
  ).toBe(2);
  const stackedAgentBox = await requiredBox(
    stackedAgentCard,
    "760px Agent card",
  );
  const stackedAgentActionBox = await requiredBox(
    stackedAgentCard.getByRole("button", { name: "进行配置" }),
    "760px Agent action",
  );
  expect(stackedAgentActionBox.width).toBeGreaterThan(
    stackedAgentBox.width - 40,
  );

  await page.setViewportSize({ width: 761, height: 900 });
  await openRendererPage(page, "/agents");
  await ensureScanned();
  expect(
    await agentItem(page, "QoderWork CN").evaluate(
      (card) =>
        getComputedStyle(card).gridTemplateColumns.trim().split(/\s+/).length,
    ),
  ).toBe(3);

  await openRendererPage(page, "/models?target=opencode");
  await expect(page.getByRole("heading", { name: "OpenCode" })).toBeVisible();
  // The compact model page replaces the rail with a picker. The split
  // container's internal stack state no longer determines the visible UI.
  const picker = page.getByRole("combobox", { name: "选择应用" });
  for (const width of [761, 760, 1024]) {
    await page.setViewportSize({ width, height: 900 });
    await expect(picker).toBeVisible();
    await expect(picker).toHaveValue("opencode");
    await expect(page.getByTestId("model-target-opencode")).toBeHidden();
    await expect(
      page.getByRole("separator", { name: "调整目录与详情的宽度" }),
    ).toBeHidden();
    await expect(page.getByRole("heading", { name: "OpenCode" })).toBeVisible();
    await expectNoHorizontalOverflow(page);
  }

  await page.setViewportSize({ width: 1232, height: 900 });
  await openRendererPage(page, "/models?target=opencode");
  await expect(picker).toBeHidden();
  await expect(page.getByTestId("model-target-opencode")).toBeVisible();
  await expect(
    page.getByRole("separator", { name: "调整目录与详情的宽度" }),
  ).toBeVisible();

  await expectNoHorizontalOverflow(page);
  await expectHealthyPage(page, health);
});

test("Agent directory keeps cards clean with no prototype-violating links or disclosures", async ({
  page,
}) => {
  await installRichTauriFeatureFixture(page);
  const health = monitorPageHealth(page);
  await openRendererPage(page, "/agents");
  await expect(page.getByRole("button", { name: "重新扫描" })).toBeEnabled();

  await expect(page.getByText("查看完整介绍")).toHaveCount(0);
  await expect(page.getByText("上次扫描：")).toHaveCount(0);
  await expect(page.getByText("未确认")).toHaveCount(0);
  await expect(page.getByText("未安装")).toHaveCount(0);
  await expect(page.getByText("AI 软件配置")).toHaveCount(0);
  await expectHealthyPage(page, health);
});

test("Codex configuration loads safely without unsolicited mutation", async ({
  page,
}) => {
  await installRichTauriFeatureFixture(page);
  const health = monitorPageHealth(page);
  await openRendererPage(page, "/agents?target=codex&section=models");

  await expect(page.getByRole("region", { name: "Codex 配置" })).toBeVisible();
  await expect(
    page.getByRole("heading", { name: "实际配置文件" }),
  ).toBeVisible();
  await expect(page.getByRole("heading", { name: "已保存方案" })).toBeVisible();
  await expect(page.getByRole("heading", { name: "当前模型" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "管理模型" })).toBeVisible();
  await expect(page.getByRole("button", { name: "返回" })).toBeVisible();
  await expect(page.getByText("单 Agent 配置")).toHaveCount(0);
  await expect(page.getByText("安装、登录与启动能力")).toHaveCount(0);

  const calls = await featureFixtureCalls(page);
  expect(
    calls.some((call) =>
      call.command.startsWith("codex_desktop_start_install"),
    ),
  ).toBe(false);
  await expectNoHorizontalOverflow(page);
  await expectHealthyPage(page, health);
});

test("Agent directory does not observe WorkBuddy or Provider summaries before configuration", async ({
  page,
}) => {
  await installRichTauriFeatureFixture(page, {
    observationFailure: "workbuddy",
  });
  const health = monitorPageHealth(page);
  await openRendererPage(page, "/agents");

  await expect(page.getByRole("button", { name: "重新扫描" })).toBeEnabled();
  await expect
    .poll(
      async () =>
        (await featureFixtureCalls(page)).filter(
          (call) => call.command === "get_agent_catalog",
        ).length,
    )
    .toBeGreaterThanOrEqual(1);

  let commands = (await featureFixtureCalls(page)).map((call) => call.command);
  expect(commands).toContain("get_agent_catalog");
  expect(commands).not.toContain("get_workbuddy_status");
  expect(commands).not.toContain("get_providers");

  commands = (await featureFixtureCalls(page)).map((call) => call.command);
  expect(commands).not.toContain("get_workbuddy_status");
  expect(commands).not.toContain("get_provider_summary");
  expect(commands).not.toContain("get_providers");
  expect(commands).not.toContain("get_current_provider");
  await expectNoHorizontalOverflow(page);
  await expectHealthyPage(page, health);
});

test("Agent catalog failure stays explicit and never falls back to a static support list", async ({
  page,
}) => {
  await installRichTauriFeatureFixture(page, { catalogFailure: true });
  const health = monitorPageHealth(page);
  await openRendererPage(page, "/agents");

  await expect(
    page.getByRole("heading", { name: "无法加载 Agent 目录" }),
  ).toBeVisible({ timeout: 10_000 });
  await expect(page.getByText("暂时无法获取应用信息，请重试。")).toBeVisible();
  await expect(agentSelector(page)).toHaveCount(0);
  expect(
    (await featureFixtureCalls(page)).filter(
      (call) => call.command === "get_agent_catalog",
    ).length,
  ).toBeGreaterThanOrEqual(1);

  await expectHealthyPage(page, health);
});

test("Models keeps seven default targets and reads TRAE model IDs when explicitly opened", async ({
  page,
}) => {
  await installRichTauriFeatureFixture(page);
  const health = monitorPageHealth(page);
  await openRendererPage(page, "/models");

  const modelPage = page.getByTestId("models-page");
  await expect(modelPage).toBeVisible();
  const targetButtons = modelPage.locator('[data-testid^="model-target-"]');
  await expect(targetButtons).toHaveCount(7);
  await expect(page.getByTestId("model-target-trae")).toHaveCount(0);
  expect(
    await targetButtons.evaluateAll((elements) =>
      elements.map(
        (element) => element.querySelector("strong")?.textContent?.trim() ?? "",
      ),
    ),
  ).toEqual([...modelTargetOrder]);
  const targetIcons = targetButtons.locator("img");
  await expect(targetIcons).toHaveCount(7);
  const icons = await targetIcons.evaluateAll((elements) =>
    elements.map((element) => ({
      src: (element as HTMLImageElement).src,
      alt: element.getAttribute("alt"),
      ariaHidden: element.getAttribute("aria-hidden"),
    })),
  );
  const origin = new URL(page.url()).origin;
  for (const [index, expectedSource] of modelTargetIconSources.entries()) {
    const { src, alt, ariaHidden } = icons[index];
    expect(alt).toBe("");
    expect(ariaHidden).toBe("true");
    if (expectedSource === "inline-svg") {
      expect(src).toMatch(/^data:image\/svg\+xml[,;]/);
      continue;
    }

    const originalPng = readFileSync(
      new URL(
        `../../src/shared/assets/agents/${expectedSource}`,
        import.meta.url,
      ),
    );
    if (src.startsWith("data:")) {
      expect(src).toBe(
        `data:image/png;base64,${originalPng.toString("base64")}`,
      );
      continue;
    }

    expect(new URL(src).origin).toBe(origin);
    const response = await page.request.get(src);
    await expect(response).toBeOK();
    expect((await response.body()).equals(originalPng), expectedSource).toBe(
      true,
    );
  }
  await expect(page.getByTestId("model-target-claude")).toHaveAttribute(
    "aria-current",
    "true",
  );
  await expect(
    page.getByRole("region", { name: "Claude Code 模型配置" }),
  ).toBeVisible();
  const modeTabs = modelPage.getByRole("tablist", { name: "连接模式" });
  await expect(modeTabs.getByRole("tab", { name: "直连" })).toBeVisible();
  await expect(modeTabs.getByRole("tab", { name: "路由" })).toBeVisible();
  await expect(modeTabs.getByRole("tab", { name: "聚合" })).toBeVisible();

  async function chooseTarget(target: "qoderwork" | "trae") {
    if (page.viewportSize()!.width <= 1024) {
      const picker = modelPage.getByRole("combobox", { name: "选择应用" });
      await picker.selectOption(target);
      await expect(picker).toHaveValue(target);
    } else {
      await page.getByTestId(`model-target-${target}`).click();
    }
    await expect(page.getByTestId(`model-target-${target}`)).toHaveAttribute(
      "aria-current",
      "true",
    );
  }
  await chooseTarget("qoderwork");
  await expect(modelPage).toContainText("官方不支持第三方模型配置");
  await expect(page.getByRole("button", { name: "管理 MCP" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "打开官方设置" })).toHaveCount(
    0,
  );
  await expect(page.getByRole("region", { name: "账号订阅设置" })).toHaveCount(
    0,
  );
  await openRendererPage(page, "/models?target=trae");
  await expect(page.getByTestId("model-target-trae")).toHaveAttribute(
    "aria-current",
    "true",
  );
  await expect(page.getByRole("region", { name: "账号订阅设置" })).toHaveCount(
    0,
  );
  await expect(
    page.getByRole("region", { name: "TRAE Work CN 模型设置" }),
  ).toBeVisible();
  await expect(page.locator("body")).toContainText(
    "自定义模型需在 TRAE Work CN 中添加",
  );
  await expect(page.getByRole("textbox", { name: "API Key" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "拉取模型" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "测试连通" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "保存并应用" })).toHaveCount(0);
  await expect(
    page.getByRole("button", { name: "打开 TRAE 官方模型设置" }),
  ).toHaveCount(0);
  await page.getByRole("button", { name: /TRAE 当前第三方模型 ID/ }).click();
  await expect(page.getByText("fixture-model")).toBeVisible();
  await chooseTarget("qoderwork");
  await expect(modelPage).not.toContainText("配置成功");

  const calls = await featureFixtureCalls(page);
  expect(calls.filter((call) => call.command === "open_external")).toEqual([]);
  expect(
    calls.filter((call) => call.command === "get_traework_model_ids"),
  ).toHaveLength(1);
  expect(
    calls.filter((call) => call.command === "fetch_traework_models"),
  ).toHaveLength(0);
  expect(
    calls.filter((call) => call.command === "save_traework_models"),
  ).toHaveLength(0);
  expect(
    calls.filter((call) =>
      [
        "apply_provider_quick_setup_with_result",
        "switch_provider_with_result",
        "save_workbuddy_models",
        "create_workbuddy_subscription_plan",
        "create_workbuddy_save_plan",
        "bind_managed_proxy_provider",
        "bind_opencode_managed_proxy",
        "apply_change_plan",
        "test_traework_model_endpoint",
      ].includes(call.command),
    ),
  ).toEqual([]);

  await expectNoHorizontalOverflow(page);
  await expectHealthyPage(page, health);
});

test("Provider read failure disables writes and remains an unknown observation", async ({
  page,
}) => {
  await installRichTauriFeatureFixture(page, {
    observationFailure: "codex",
  });
  const health = monitorPageHealth(page);
  await openRendererPage(page, "/models?target=codex");

  await expect(page.locator("body")).toContainText(
    "暂时无法读取当前配置，请稍后重试。",
    { timeout: 10_000 },
  );
  await expect(
    page.getByRole("button", { name: "保存并设为当前配置" }),
  ).toBeDisabled();
  await expect(page.locator("body")).not.toContainText("未安装");
  const calls = await featureFixtureCalls(page);
  expect(
    calls.filter((call) =>
      [
        "apply_provider_quick_setup_with_result",
        "switch_provider_with_result",
      ].includes(call.command),
    ),
  ).toEqual([]);

  await expectHealthyPage(page, health);
});

test("WorkBuddy save preview uses Change Plan and does not expose overwrite tokens", async ({
  page,
}) => {
  await installRichTauriFeatureFixture(page, {
    workBuddySave: "overwrite_then_saved",
  });
  const health = monitorPageHealth(page);
  const apiKey = "browser-workbuddy-secret";
  await openRendererPage(page, "/models?target=workbuddy");

  await page.getByLabel("服务地址").fill("https://workbuddy.example.test/v1");
  await page.getByLabel("API Key", { exact: true }).fill(apiKey);
  await page.getByLabel("自定义模型 ID").fill("manual-browser-model");
  await page.getByRole("button", { name: "保存并应用" }).click();
  await expectSingleSavePreview(page);

  await expect(page.getByRole("button", { name: "应用更改" })).toBeVisible();
  await expect(
    page.getByRole("dialog", { name: "确认覆盖已有模型" }),
  ).toHaveCount(0);
  await expect(page.getByRole("button", { name: "取消" })).toHaveCount(0);
  await expect(page.locator("body")).not.toContainText(apiKey);
  await expect(page.getByLabel("API Key", { exact: true })).toHaveValue(apiKey);

  await page.getByRole("button", { name: "应用更改" }).click();
  await expect(page.getByLabel("API Key", { exact: true })).toHaveValue("");
  await expect(page.locator("body")).toContainText("WorkBuddy 模型配置已保存");

  const calls = await featureFixtureCalls(page);
  expect(
    calls.filter((call) =>
      ["save_workbuddy_models", "create_workbuddy_subscription_plan"].includes(
        call.command,
      ),
    ),
  ).toEqual([]);
  const createCalls = calls.filter(
    (call) => call.command === "create_workbuddy_save_plan",
  );
  expect(createCalls).toHaveLength(1);
  expect(createCalls[0].payload.request).toMatchObject({
    baseUrl: "https://workbuddy.example.test/v1",
    apiKey,
    manualModelIds: ["manual-browser-model"],
    expectedRevision: "fixture-revision-1",
  });
  expect(createCalls[0].payload.request).not.toHaveProperty("overwriteToken");
  expect(calls.filter((call) => call.command === "apply_change_plan")).toEqual([
    expect.objectContaining({
      command: "apply_change_plan",
      payload: {
        planId: "plan-workbuddy-save",
        planDigest: "c".repeat(64),
      },
    }),
  ]);
  expect(JSON.stringify(calls)).not.toContain("fixture-opaque-overwrite-token");

  await expectNoHorizontalOverflow(page);
  await expectHealthyPage(page, health);
});

test("WorkBuddy write failures keep the credential in its masked field only", async ({
  page,
}) => {
  await installRichTauriFeatureFixture(page, { workBuddySave: "failure" });
  const health = monitorPageHealth(page);
  const apiKey = "browser-workbuddy-error-secret";
  await openRendererPage(page, "/models?target=workbuddy");

  await page.getByLabel("服务地址").fill("https://failure.example.test/v1");
  await page.getByLabel("API Key", { exact: true }).fill(apiKey);
  await page.getByLabel("自定义模型 ID").fill("failure-model");
  await page.getByRole("button", { name: "保存并应用" }).click();
  await expectSingleSavePreview(page);
  await page.getByRole("button", { name: "应用更改" }).click();

  await expect(page.locator("body")).toContainText("保存失败，已恢复原配置");
  await expect(page.locator("body")).not.toContainText(apiKey);
  const retainedKey = page.getByLabel("API Key", { exact: true });
  await expect(retainedKey).toHaveAttribute("type", "password");
  await expect(retainedKey).toHaveValue(apiKey);
  const calls = await featureFixtureCalls(page);
  expect(
    calls.filter((call) =>
      ["save_workbuddy_models", "create_workbuddy_subscription_plan"].includes(
        call.command,
      ),
    ),
  ).toEqual([]);
  expect(
    calls.filter((call) => call.command === "create_workbuddy_save_plan"),
  ).toHaveLength(1);
  expect(
    calls.filter((call) => call.command === "apply_change_plan"),
  ).toHaveLength(1);

  await expectHealthyPage(page, health);
});

test("WorkBuddy concurrent modification rereads authority instead of claiming success", async ({
  page,
}) => {
  await installRichTauriFeatureFixture(page, {
    workBuddySave: "concurrent_modification",
  });
  const health = monitorPageHealth(page);
  await openRendererPage(page, "/models?target=workbuddy");

  await page.getByLabel("服务地址").fill("https://conflict.example.test/v1");
  await page
    .getByLabel("API Key", { exact: true })
    .fill("browser-conflict-secret");
  await page.getByLabel("自定义模型 ID").fill("conflict-model");
  await page.getByRole("button", { name: "保存并应用" }).click();
  await expectSingleSavePreview(page);
  await page.getByRole("button", { name: "应用更改" }).click();

  await expect(page.locator("body")).toContainText("预览已过期");
  await expect(page.locator("body")).not.toContainText(
    "WorkBuddy 模型配置已保存",
  );
  await expect(page.getByLabel("API Key", { exact: true })).toHaveValue(
    "browser-conflict-secret",
  );
  const calls = await featureFixtureCalls(page);
  expect(
    calls.filter((call) =>
      ["save_workbuddy_models", "create_workbuddy_subscription_plan"].includes(
        call.command,
      ),
    ),
  ).toEqual([]);
  expect(
    calls.filter((call) => call.command === "create_workbuddy_save_plan"),
  ).toHaveLength(1);
  expect(
    calls.filter((call) => call.command === "apply_change_plan"),
  ).toHaveLength(1);

  await expectHealthyPage(page, health);
});

test("Codex quick setup locks duplicate submission and sends exact provider payload", async ({
  page,
}) => {
  await installRichTauriFeatureFixture(page, {
    holdProviderWrite: true,
  });
  const health = monitorPageHealth(page);
  const apiKey = "browser-codex-secret";
  // Explicit target: cold-default is Claude Code; avoid competing 配置名称 fields.
  await openRendererPage(page, "/models?target=codex");
  const codexPanel = page.getByRole("region", { name: "Codex 模型配置" });
  await expect(page.getByTestId("model-target-codex")).toHaveAttribute(
    "aria-current",
    "true",
  );
  await expect(codexPanel).toBeVisible();

  await codexPanel.getByLabel("配置名称").fill("Browser Codex");
  await expect(codexPanel.getByLabel("配置名称")).toHaveValue("Browser Codex");
  await codexPanel.getByLabel("服务地址").fill("https://codex.example.test/v1");
  await codexPanel.getByLabel("API Key", { exact: true }).fill(apiKey);
  await codexPanel.getByLabel("模型 ID", { exact: true }).fill("gpt-browser");
  const submit = codexPanel.getByRole("button", { name: "保存并设为当前配置" });
  await submit.click();
  const busySubmit = codexPanel.getByRole("button", {
    name: "配置中…",
    includeHidden: true,
  });
  await expect(busySubmit).toBeDisabled();
  await busySubmit.dispatchEvent("click");
  expect(
    (await featureFixtureCalls(page)).filter(
      (call) => call.command === "apply_change_plan",
    ),
  ).toHaveLength(0);
  await expect(
    codexPanel.getByText(
      "本地配置文件与备份包内含明文密钥，请勿分享这些文件。",
    ),
  ).toBeVisible();
  await page.evaluate(() =>
    window.__FYAGENT_FEATURE_FIXTURE__.releaseProviderWrite(),
  );
  await expectSingleSavePreview(page);
  await page.getByRole("button", { name: "应用更改" }).click();
  await expect(page.getByLabel("API Key", { exact: true })).toHaveValue("");
  await expect(page.locator("body")).toContainText(
    "模型设置已保存并设为当前配置",
  );

  const calls = await featureFixtureCalls(page);
  const createCalls = calls.filter(
    (call) => call.command === "create_codex_provider_upsert_plan",
  );
  expect(createCalls).toHaveLength(1);
  expect(createCalls[0].payload).toMatchObject({
    request: {
      name: "Browser Codex",
      baseUrl: "https://codex.example.test/v1",
      apiKey,
      modelId: "gpt-browser",
    },
  });
  const applyCalls = calls.filter(
    (call) => call.command === "apply_change_plan",
  );
  expect(applyCalls).toHaveLength(1);
  expect(Object.keys(applyCalls[0].payload).sort()).toEqual([
    "planDigest",
    "planId",
  ]);
  expect(applyCalls[0].payload).toEqual({
    planId: "plan-codex-upsert",
    planDigest: "a".repeat(64),
  });
  expect(
    calls.filter(
      (call) => call.command === "apply_provider_quick_setup_with_result",
    ),
  ).toEqual([]);
  expect(
    calls.filter((call) => call.command === "switch_provider_with_result"),
  ).toEqual([]);
  expect(
    calls.filter(
      (call) =>
        call.command === "get_provider_summary" && call.payload.app === "codex",
    ).length,
  ).toBeGreaterThanOrEqual(2);

  const rendered = await page.locator("body").innerText();
  expect(rendered).not.toContain(apiKey);
  expect(page.url()).not.toContain(apiKey);
  expect(await page.evaluate(() => Object.values(localStorage))).not.toContain(
    apiKey,
  );
  expect(
    await page.evaluate(() => Object.values(sessionStorage)),
  ).not.toContain(apiKey);
  await expectHealthyPage(page, health);
});

test("Models shared API key reveal toggle stays anchored inside the input", async ({
  page,
}) => {
  await installRichTauriFeatureFixture(page);
  const health = monitorPageHealth(page);
  await openRendererPage(page, "/models?target=codex");

  await expect(page.getByTestId("provider-status")).toBeVisible();
  await expect(page.getByLabel("配置名称")).toHaveValue("FyAgent Codex");
  const input = page.getByLabel("API Key", { exact: true });
  await input.scrollIntoViewIfNeeded();
  await input.fill("fixture-secret-".repeat(24));
  const hiddenToggle = page.getByRole("button", { name: "显示 API Key" });
  const inputBox = await requiredBox(input, "Codex API key input");
  const hiddenBox = await requiredBox(hiddenToggle, "hidden secret toggle");
  expect(hiddenBox.x).toBeGreaterThanOrEqual(inputBox.x);
  expect(hiddenBox.x + hiddenBox.width).toBeLessThanOrEqual(
    inputBox.x + inputBox.width + 1,
  );

  await hiddenToggle.click();
  const visibleToggle = page.getByRole("button", { name: "隐藏 API Key" });
  const visibleInputBox = await requiredBox(
    input,
    "visible Codex API key input",
  );
  const visibleBox = await requiredBox(visibleToggle, "visible secret toggle");
  expect(
    Math.abs(visibleBox.x - visibleInputBox.x - (hiddenBox.x - inputBox.x)),
  ).toBeLessThanOrEqual(1);
  expect(
    Math.abs(visibleBox.y - visibleInputBox.y - (hiddenBox.y - inputBox.y)),
  ).toBeLessThanOrEqual(1);
  expect(visibleBox.x + visibleBox.width).toBeLessThanOrEqual(
    visibleInputBox.x + visibleInputBox.width + 1,
  );

  await visibleToggle.click();
  const hiddenAgain = await requiredBox(
    page.getByRole("button", { name: "显示 API Key" }),
    "hidden secret toggle after round trip",
  );
  const hiddenAgainInputBox = await requiredBox(
    input,
    "hidden Codex API key input after round trip",
  );
  expect(
    Math.abs(
      hiddenAgain.x - hiddenAgainInputBox.x - (hiddenBox.x - inputBox.x),
    ),
  ).toBeLessThanOrEqual(1);
  expect(
    Math.abs(
      hiddenAgain.y - hiddenAgainInputBox.y - (hiddenBox.y - inputBox.y),
    ),
  ).toBeLessThanOrEqual(1);
  await expectNoHorizontalOverflow(page);
  await expectHealthyPage(page, health);
});

test("Claude quick setup updates its reserved row with exact settings and switches it", async ({
  page,
}) => {
  await installRichTauriFeatureFixture(page, {
    existingQuickSetup: "claude",
  });
  const health = monitorPageHealth(page);
  const apiKey = "browser-claude-secret";
  await openRendererPage(page, "/models?target=claude");

  await page.getByLabel("配置名称").fill("Browser Claude");
  await page.getByLabel("服务地址").fill("https://claude.example.test/v1");
  await page.getByLabel("API Key", { exact: true }).fill(apiKey);
  await page.getByLabel("模型 ID", { exact: true }).fill("claude-browser");
  await page.getByRole("button", { name: "保存并设为当前配置" }).click();
  await expect(page.getByRole("dialog", { name: "保存前确认" })).toHaveCount(0);
  await expect(page.getByLabel("API Key", { exact: true })).toHaveValue("");

  await expect
    .poll(
      async () =>
        (await featureFixtureCalls(page)).filter(
          (call) => call.command === "apply_claude_quick_setup_preview",
        ).length,
    )
    .toBe(1);
  const calls = await featureFixtureCalls(page);
  const previewCalls = calls.filter(
    (call) => call.command === "preview_claude_quick_setup",
  );
  const applyCalls = calls.filter(
    (call) => call.command === "apply_claude_quick_setup_preview",
  );
  expect(applyCalls).toHaveLength(1);
  expect(previewCalls).toHaveLength(1);
  expect(previewCalls[0].payload).toEqual({
    request: {
      name: "Browser Claude",
      baseUrl: "https://claude.example.test/v1",
      apiKey,
      modelId: "claude-browser",
      protocol: "anthropic",
    },
  });
  expect(applyCalls[0].payload).toEqual({
    request: { previewId: expect.any(String) },
  });
  const summary = (await page.evaluate(() =>
    window.__TAURI_INTERNALS__.invoke("get_provider_summary", {
      app: "claude",
    }),
  )) as {
    currentId: string;
    providers: Record<string, { name: string }>;
  };
  expect(summary.currentId).toBe("fyagent-v2-quick-setup-claude");
  expect(summary.providers[summary.currentId].name).toBe("Browser Claude");
  expect(
    Object.values(summary.providers).filter(
      (provider) => provider.name === "Browser Claude",
    ),
  ).toHaveLength(1);
  expect(
    calls.filter((call) =>
      [
        "switch_provider_with_result",
        "apply_provider_quick_setup_with_result",
      ].includes(call.command),
    ),
  ).toEqual([]);
  await expectHealthyPage(page, health);
});

test("Provider atomic failure reports rollback instead of a partial result", async ({
  page,
}) => {
  await installRichTauriFeatureFixture(page, {
    providerMutation: "switch_failure",
  });
  const health = monitorPageHealth(page);
  await openRendererPage(page, "/models?target=codex");

  await page.getByLabel("配置名称").fill("Partial Codex");
  await page.getByLabel("服务地址").fill("https://partial.example.test/v1");
  await page.getByLabel("API Key", { exact: true }).fill("partial-secret");
  await page.getByLabel("模型 ID", { exact: true }).fill("partial-model");
  await page.getByRole("button", { name: "保存并设为当前配置" }).click();
  await expectSingleSavePreview(page);
  await page.getByRole("button", { name: "应用更改" }).click();

  await expect(page.locator("body")).toContainText(
    "未能保存设置，已还原之前的状态",
  );
  await expect(page.locator("body")).not.toContainText("partial-secret");
  const calls = await featureFixtureCalls(page);
  expect(
    calls.filter(
      (call) => call.command === "create_codex_provider_upsert_plan",
    ),
  ).toHaveLength(1);
  expect(
    calls.filter((call) => call.command === "apply_change_plan"),
  ).toHaveLength(1);
  expect(
    calls.filter(
      (call) => call.command === "apply_provider_quick_setup_with_result",
    ),
  ).toHaveLength(0);
  expect(
    calls.filter((call) => call.command === "switch_provider_with_result"),
  ).toHaveLength(0);
  const retainedKey = page.getByLabel("API Key", { exact: true });
  await expect(retainedKey).toHaveAttribute("type", "password");
  await expect(retainedKey).toHaveValue("partial-secret");
  await expectHealthyPage(page, health);
});

test("Models health overview probes configured clients and saves a reusable custom gateway template", async ({
  page,
}) => {
  await installRichTauriFeatureFixture(page);
  const health = monitorPageHealth(page);
  await openRendererPage(page, "/models?target=codex");

  if (page.viewportSize()!.width <= 1024) {
    await page.getByRole("button", { name: "更多 ▾" }).click();
    await page.getByRole("menuitem", { name: "全端体检与克隆" }).click();
  } else {
    await page.getByRole("button", { name: "全端体检与克隆" }).click();
  }
  const healthDialog = page.getByRole("dialog", {
    name: "全端模型体检（只读）",
  });
  await expect(healthDialog).toBeVisible();
  await expect(healthDialog).toHaveAttribute("data-motion-settled", "true");
  await expect(healthDialog.getByTestId("health-row-codex")).toBeVisible();
  await expect(healthDialog.getByTestId("health-row-omp")).toBeVisible();

  await healthDialog.getByRole("button", { name: "一键全端测速 (2)" }).click();
  await expect(
    healthDialog.getByText(/可能产生少量模型用量费用/),
  ).toBeVisible();
  expect(
    (await featureFixtureCalls(page)).filter(
      (call) => call.command === "probe_saved_model",
    ),
  ).toHaveLength(0);
  await healthDialog.getByRole("button", { name: "确认发起测速 (2)" }).click();
  await expect(
    healthDialog.getByTestId("health-row-codex").getByText("接口连通 · 120 ms"),
  ).toBeVisible();
  await expect(
    healthDialog
      .getByTestId("health-row-codex")
      .getByText(/请在目标软件中检查模型是否可用/),
  ).toHaveCount(0);

  await healthDialog
    .getByTestId("health-row-codex")
    .getByRole("button", { name: "存为模板" })
    .click();

  const batchDialog = page.getByRole("dialog", { name: "一键配置主流大模型" });
  await expect(batchDialog).toBeVisible();
  await expect(batchDialog).toHaveAttribute("data-motion-settled", "true");
  await expect(batchDialog.getByLabel("模板名称")).toHaveValue("DeepSeek");
  await batchDialog.getByLabel("模板名称").fill("团队内部中转站");
  await expect(batchDialog.getByLabel("模板名称")).toHaveValue(
    "团队内部中转站",
  );
  await batchDialog.getByRole("button", { name: "保存模板" }).click();

  await expect(
    batchDialog.getByRole("radio", { name: /团队内部中转站/ }),
  ).toBeVisible();
  await batchDialog.getByRole("button", { name: "关闭", exact: true }).click();

  await expectNoHorizontalOverflow(page);
  await expectHealthyPage(page, health);
});

test("System settings migration and SSH push dialog previews <=100 MiB projection pack and agentless remote files", async ({
  page,
}) => {
  await installRichTauriFeatureFixture(page);
  const health = monitorPageHealth(page);
  await openRendererPage(page, "/models?target=codex");

  await page.getByRole("button", { name: "系统与安全", exact: true }).click();
  await page.getByRole("button", { name: "迁移与同步", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "环境迁移与远程推送" });
  await expect(dialog).toBeVisible();
  await expect(dialog).toHaveAttribute("data-motion-settled", "true");

  await expect(dialog.getByText(/预计包大小：.*\/ 100 MiB 上限/)).toBeVisible();

  await dialog.getByRole("tab", { name: "推送到 SSH 远端" }).click();
  await expect(
    dialog.getByRole("button", { name: /GPU 开发机 \(10\.0\.0\.88\)/ }),
  ).toBeVisible();
  await dialog
    .getByRole("button", { name: /dev-box \(10\.0\.0\.12\)/ })
    .click();
  await dialog.getByRole("button", { name: "预览远端推送清单" }).click();
  await expect(dialog.getByText("~/.codex/auth.json")).toBeVisible();
  await expect(dialog.getByText("chmod 600")).toBeVisible();
  await expect(
    dialog.getByText("Codex API 凭据 · api.deepseek.com（密钥已隐藏）"),
  ).toBeVisible();

  await dialog.getByRole("tab", { name: "同步到 WSL" }).click();
  await expect(dialog.getByRole("button", { name: /DevEnv-24/ })).toBeVisible();
  await dialog.getByRole("button", { name: "预览 WSL 同步清单" }).click();
  const wslPreview = dialog.getByRole("region", { name: "WSL 待同步文件预览" });
  await expect(wslPreview.getByText("WSL:DevEnv-24")).toBeVisible();
  await expect(wslPreview.getByText("~/.codex/auth.json")).toBeVisible();

  await dialog.getByRole("button", { name: "关闭", exact: true }).click();
  await expectNoHorizontalOverflow(page);
  await expectHealthyPage(page, health);
});
