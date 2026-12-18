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

// Renderer/mock contracts only: no upstream request, native file or device evidence.
const EXPERIMENTAL_RISK_VERSION = "2026-04-v1";
const FIRST_CONSENT_ID = "44444444-4444-4444-8444-000000000001";
const sources = [
  {
    provider: "OpenAI",
    providerId: "openai",
    label:
      "ChatGPT · Browser Fixture（b•••@example.com） · 工作区标识 1000aaaa · 成员标识 11111111",
    rawLogin: "browser-fixture@example.com",
    maskedLogin: "b•••@example.com",
    workspaceLabel: "1000aaaa",
    memberTag: "11111111",
    accountId: `ma1:${"1".repeat(32)}`,
    modelId: "chatgpt-fixture-model",
  },
  {
    provider: "xAI",
    providerId: "xai",
    label: "xAI · b•••@example.com · 账号标识 2000bbbb · 成员标识 22222222",
    rawLogin: "browser-xai@example.com",
    maskedLogin: "b•••@example.com",
    workspaceLabel: "2000bbbb",
    memberTag: "22222222",
    accountId: `ma1:${"2".repeat(32)}`,
    modelId: "grok-subscription-fixture-1",
  },
] as const;
const unrelatedWrites = [
  "save_workbuddy_models",
  "create_workbuddy_save_plan",
  "bind_managed_proxy_provider",
  "bind_opencode_managed_proxy",
  "save_opencode_models",
  "set_proxy_takeover_for_app",
  "apply_provider_quick_setup_with_result",
  "apply_claude_quick_setup_preview",
  "create_codex_provider_switch_plan",
  "create_codex_provider_upsert_plan",
  "switch_provider",
  "switch_provider_with_result",
];
const preConsentForbiddenCommands = [
  "accept_experimental_subscription",
  "get_xai_oauth_models",
  "get_workbuddy_subscription_source",
  "create_workbuddy_subscription_plan",
  "apply_change_plan",
  "pause_experimental_subscription",
  "disconnect_experimental_subscription",
];

async function expectDefaultHidden(page: Page) {
  await expect(
    page.getByRole("button", { name: "保存并应用", exact: true }),
  ).toBeEnabled();
  await expect
    .poll(async () =>
      (await featureFixtureCalls(page)).some(
        (c) => c.command === "get_experimental_subscriptions",
      ),
    )
    .toBe(true);
  await expect(
    page.getByRole("button", { name: "账号订阅", exact: true }),
  ).toHaveCount(0);
  await expect(page.getByRole("region", { name: "账号订阅设置" })).toHaveCount(
    0,
  );
  const calls = await featureFixtureCalls(page);
  expect(
    calls.filter(
      (c) =>
        c.command === "set_experimental_subscriptions_visible" ||
        c.command === "managed_auth_get_overview" ||
        preConsentForbiddenCommands.includes(c.command),
    ),
  ).toEqual([]);
  await expectIsolated(page);
}

async function enableExperimentalSubscriptions(page: Page) {
  await page.getByTestId("system-safety-trigger").click();
  const safetyDrawer = page.getByRole("dialog", { name: "系统与安全" });
  await expect(safetyDrawer).toBeVisible();
  await safetyDrawer
    .getByRole("button", { name: "关于 FyAgent", exact: true })
    .click();
  const aboutDialog = page.getByRole("dialog", { name: "关于 FyAgent" });
  await expect(aboutDialog).toBeVisible();
  const details = aboutDialog.locator("details", { hasText: "系统与安全" });
  await details.locator("summary", { hasText: "系统与安全" }).click();
  await expect(details).toHaveJSProperty("open", true);
  const toggle = aboutDialog.getByRole("switch", {
    name: "显示实验性订阅",
    exact: true,
  });
  await expect(toggle).toBeVisible();
  await expect(toggle).toBeEnabled();
  await expect(toggle).not.toBeChecked();
  await toggle.click();
  await expect(toggle).toBeChecked();
  await aboutDialog.getByRole("button", { name: "关闭", exact: true }).click();
  await expect(aboutDialog).toHaveCount(0);
}

async function confirmRisk(
  page: Page,
  section: Locator,
  source: (typeof sources)[number],
) {
  await section
    .getByRole("button", { name: "了解风险并继续", exact: true })
    .click();
  const dialog = page.getByRole("dialog", {
    name: "实验性订阅 · 风险确认",
  });
  await expect(dialog).toBeVisible();
  await expect(dialog).toContainText(source.maskedLogin);
  await expect(dialog).toContainText(source.workspaceLabel);
  await expect(dialog).toContainText(source.memberTag);
  await expect(dialog).toContainText("WorkBuddy");
  await expect(dialog).toContainText(`确认版本：${EXPERIMENTAL_RISK_VERSION}`);
  await expect(dialog).not.toContainText(source.rawLogin);
  const confirmButton = dialog.getByRole("button", {
    name: "确认风险并继续",
    exact: true,
  });
  const checkbox = dialog.getByRole("checkbox");
  await expect(checkbox).not.toBeChecked();
  await expect(confirmButton).toBeDisabled();
  await checkbox.check();
  await expect(confirmButton).toBeEnabled();
  await confirmButton.click();
  await expect(dialog).toHaveCount(0);
}

async function preview(page: Page, source: (typeof sources)[number]) {
  await openRendererPage(page, "/models?target=workbuddy");
  await expectDefaultHidden(page);
  await enableExperimentalSubscriptions(page);
  await page.getByRole("button", { name: "账号订阅", exact: true }).click();
  const section = page.getByRole("region", { name: "账号订阅设置" });
  await expect(section).toBeVisible();
  await expect(
    section.getByRole("button", { name: "保存 WorkBuddy 订阅设置" }),
  ).toBeDisabled();
  await expect(section.getByLabel("订阅模型 ID")).toBeDisabled();
  await section.getByRole("radio", { name: source.label, exact: true }).check();
  await expect(section).not.toContainText(source.rawLogin);
  await expect(section.getByLabel("订阅模型 ID")).toBeDisabled();
  await expect(
    section.getByRole("button", { name: "保存 WorkBuddy 订阅设置" }),
  ).toBeDisabled();
  expect(
    (await featureFixtureCalls(page)).filter((c) =>
      preConsentForbiddenCommands.includes(c.command),
    ),
  ).toEqual([]);
  await confirmRisk(page, section, source);
  if (source.provider === "xAI") {
    await expect(
      section.getByText(/并非你的账号真实可用模型名单/),
    ).toBeVisible();
    await section
      .getByRole("button", { name: source.modelId, exact: true })
      .click();
  } else {
    await section.getByLabel("订阅模型 ID").fill(source.modelId);
  }
  await section
    .getByRole("button", { name: "保存 WorkBuddy 订阅设置" })
    .click();
  await expect(section.getByRole("button", { name: "应用更改" })).toBeEnabled();
  await expect(
    section.getByText(/http:\/\/127\.0\.0\.1:15721\/workbuddy\/v1/),
  ).toBeVisible();
  expect(
    (await featureFixtureCalls(page)).filter(
      (c) => c.command === "apply_change_plan",
    ),
  ).toEqual([]);
  return section;
}
async function expectIsolated(page: Page) {
  const calls = await featureFixtureCalls(page);
  expect(calls.filter((c) => unrelatedWrites.includes(c.command))).toEqual([]);
  expect(calls.filter((c) => c.command === "auth_get_status")).toEqual([]);
}

test("WorkBuddy subscription is hidden by default with zero reads or writes until explicitly enabled", async ({
  page,
}) => {
  await installRichTauriFeatureFixture(page);
  const health = monitorPageHealth(page);
  await openRendererPage(page, "/models?target=workbuddy");
  await expectDefaultHidden(page);
  await expectNoHorizontalOverflow(page);
  await expectHealthyPage(page, health);
});

test("WorkBuddy subscription requires per-account risk consent with zero writes before confirmation", async ({
  page,
}) => {
  await installRichTauriFeatureFixture(page);
  const health = monitorPageHealth(page);
  await openRendererPage(page, "/models?target=workbuddy");
  await expectDefaultHidden(page);
  await enableExperimentalSubscriptions(page);

  await page.getByRole("button", { name: "账号订阅", exact: true }).click();
  const section = page.getByRole("region", { name: "账号订阅设置" });
  await expect(section).toBeVisible();
  await expect(
    section.getByRole("button", { name: "了解风险并继续", exact: true }),
  ).toHaveCount(0);
  await expect(section.getByLabel("订阅模型 ID")).toBeDisabled();
  await expect(
    section.getByRole("button", { name: "保存 WorkBuddy 订阅设置" }),
  ).toBeDisabled();

  const [openAiSource, xaiSource] = sources;
  await section
    .getByRole("radio", { name: xaiSource.label, exact: true })
    .check();
  await expect(section).not.toContainText(xaiSource.rawLogin);
  await expect(section.getByLabel("订阅模型 ID")).toBeDisabled();
  await expect(
    section.getByRole("button", { name: "保存 WorkBuddy 订阅设置" }),
  ).toBeDisabled();
  expect(
    (await featureFixtureCalls(page)).filter((c) =>
      preConsentForbiddenCommands.includes(c.command),
    ),
  ).toEqual([]);

  // Cancelling the risk dialog after checking must not accept or write anything.
  await section
    .getByRole("button", { name: "了解风险并继续", exact: true })
    .click();
  const dialog = page.getByRole("dialog", { name: "实验性订阅 · 风险确认" });
  await expect(dialog).toBeVisible();
  const confirmButton = dialog.getByRole("button", {
    name: "确认风险并继续",
    exact: true,
  });
  await expect(confirmButton).toBeDisabled();
  await dialog.getByRole("checkbox").check();
  await expect(confirmButton).toBeEnabled();
  await dialog.getByRole("button", { name: "取消", exact: true }).click();
  await expect(dialog).toHaveCount(0);
  await expect(section.getByLabel("订阅模型 ID")).toBeDisabled();
  await expect(
    section.getByRole("button", { name: "保存 WorkBuddy 订阅设置" }),
  ).toBeDisabled();
  expect(
    (await featureFixtureCalls(page)).filter((c) =>
      preConsentForbiddenCommands.includes(c.command),
    ),
  ).toEqual([]);

  // Reopening resets checkbox state before confirmation.
  await section
    .getByRole("button", { name: "了解风险并继续", exact: true })
    .click();
  await expect(dialog).toBeVisible();
  await expect(dialog.getByRole("checkbox")).not.toBeChecked();
  await expect(confirmButton).toBeDisabled();
  await dialog.getByRole("button", { name: "取消", exact: true }).click();
  await expect(dialog).toHaveCount(0);

  // Confirming one account does not authorize another account.
  await section
    .getByRole("radio", { name: openAiSource.label, exact: true })
    .check();
  await expect(section).not.toContainText(openAiSource.rawLogin);
  expect(
    (await featureFixtureCalls(page)).filter((c) =>
      preConsentForbiddenCommands.includes(c.command),
    ),
  ).toEqual([]);
  await confirmRisk(page, section, openAiSource);
  await expect(section.getByLabel("订阅模型 ID")).toBeEnabled();
  await section.getByLabel("订阅模型 ID").fill(openAiSource.modelId);
  await expect(
    section.getByRole("button", { name: "保存 WorkBuddy 订阅设置" }),
  ).toBeEnabled();

  await section
    .getByRole("radio", { name: xaiSource.label, exact: true })
    .check();
  await expect(section.getByLabel("订阅模型 ID")).toBeDisabled();
  await expect(section.getByLabel("订阅模型 ID")).toHaveValue("");
  await expect(
    section.getByRole("button", { name: "保存 WorkBuddy 订阅设置" }),
  ).toBeDisabled();
  await expect(
    section.getByRole("button", { name: "了解风险并继续", exact: true }),
  ).toBeEnabled();

  const calls = await featureFixtureCalls(page);
  expect(
    calls
      .filter((c) => c.command === "accept_experimental_subscription")
      .map((c) => c.payload),
  ).toEqual([
    {
      request: {
        provider: openAiSource.providerId,
        target: "workbuddy",
        accountId: openAiSource.accountId,
        riskVersion: EXPERIMENTAL_RISK_VERSION,
      },
    },
  ]);
  expect(
    calls.filter((c) =>
      [
        "get_xai_oauth_models",
        "get_workbuddy_subscription_source",
        "create_workbuddy_subscription_plan",
        "apply_change_plan",
      ].includes(c.command),
    ),
  ).toEqual([]);
  await expectIsolated(page);
  await expectNoHorizontalOverflow(page);
  await expectHealthyPage(page, health);
});

for (const source of sources) {
  test(`WorkBuddy ${source.provider}: explicit preview, confirmation and fresh source readback remain isolated from four Agents`, async ({
    page,
  }) => {
    await installRichTauriFeatureFixture(page);
    const health = monitorPageHealth(page);
    const section = await preview(page, source);
    await section.getByRole("button", { name: "应用更改" }).click();
    await expect(
      section.getByText("WorkBuddy 订阅配置已保存", { exact: true }),
    ).toBeVisible();
    await expect(section.getByText(/保存配置不代表对话调用成功/)).toBeVisible();
    const calls = await featureFixtureCalls(page);
    expect(
      calls
        .filter((c) => c.command === "set_experimental_subscriptions_visible")
        .map((c) => c.payload),
    ).toEqual([{ visible: true }]);
    expect(
      calls
        .filter((c) => c.command === "accept_experimental_subscription")
        .map((c) => c.payload),
    ).toEqual([
      {
        request: {
          provider: source.providerId,
          target: "workbuddy",
          accountId: source.accountId,
          riskVersion: EXPERIMENTAL_RISK_VERSION,
        },
      },
    ]);
    expect(
      calls
        .filter((c) => c.command === "create_workbuddy_subscription_plan")
        .map((c) => c.payload),
    ).toEqual([
      {
        request: {
          accountId: source.accountId,
          modelId: source.modelId,
          expectedRevision: "fixture-revision-1",
          expectedBindingVersion: null,
          consentId: FIRST_CONSENT_ID,
        },
      },
    ]);
    expect(
      calls
        .filter((c) => c.command === "apply_change_plan")
        .map((c) => c.payload),
    ).toEqual([
      { planId: "plan-workbuddy-subscription", planDigest: "c".repeat(64) },
    ]);
    const acceptIndex = calls.findIndex(
      (c) => c.command === "accept_experimental_subscription",
    );
    const planIndex = calls.findIndex(
      (c) => c.command === "create_workbuddy_subscription_plan",
    );
    const applyIndex = calls.findIndex(
      (c) => c.command === "apply_change_plan",
    );
    expect(acceptIndex).toBeGreaterThanOrEqual(0);
    expect(planIndex).toBeGreaterThan(acceptIndex);
    expect(applyIndex).toBeGreaterThan(planIndex);
    expect(
      calls
        .slice(applyIndex + 1)
        .some((c) => c.command === "get_workbuddy_subscription_source"),
    ).toBe(true);
    if (source.provider === "OpenAI") {
      expect(calls.filter((c) => c.command === "get_xai_oauth_models")).toEqual(
        [],
      );
    } else {
      const modelsIndex = calls.findIndex(
        (c) => c.command === "get_xai_oauth_models",
      );
      expect(modelsIndex).toBeGreaterThan(acceptIndex);
      expect(
        calls
          .filter((c) => c.command === "get_xai_oauth_models")
          .map((c) => c.payload),
      ).toEqual([
        {
          accountId: source.accountId,
          scope: {
            target: "workbuddy",
            consentId: FIRST_CONSENT_ID,
          },
        },
      ]);
    }
    await expectIsolated(page);
    await expectNoHorizontalOverflow(page);
    await expectHealthyPage(page, health);
  });

  test(`WorkBuddy ${source.provider}: closing preview writes nothing`, async ({
    page,
  }) => {
    await installRichTauriFeatureFixture(page);
    const section = await preview(page, source);
    await section.getByRole("button", { name: "关闭", exact: true }).click();
    await expect(section.getByRole("button", { name: "应用更改" })).toHaveCount(
      0,
    );
    await expect(
      section.getByText("WorkBuddy 订阅配置已保存", { exact: true }),
    ).toHaveCount(0);
    expect(
      (await featureFixtureCalls(page)).filter(
        (c) => c.command === "apply_change_plan",
      ),
    ).toEqual([]);
    await expectIsolated(page);
  });

  test(`WorkBuddy ${source.provider}: stale preflight rejection releases lock and keeps draft without cross-Agent writes`, async ({
    page,
  }) => {
    await installRichTauriFeatureFixture(page, {
      workBuddySubscription: "stale",
    });
    const section = await preview(page, source);
    await section.getByRole("button", { name: "应用更改" }).click();
    await expect(
      section.getByRole("status").getByText("订阅设置未保存", { exact: true }),
    ).toBeVisible();
    await expect(
      section.getByText("当前配置待确认", { exact: true }),
    ).toHaveCount(0);
    await expect(
      section.getByText("WorkBuddy 订阅配置已保存", { exact: true }),
    ).toHaveCount(0);
    await expect(
      section.getByRole("button", { name: "保存 WorkBuddy 订阅设置" }),
    ).toBeEnabled();
    expect(
      (await featureFixtureCalls(page)).filter(
        (c) => c.command === "apply_change_plan",
      ),
    ).toHaveLength(1);
    await expectIsolated(page);
  });

  for (const scenario of [
    "readback_failed",
    "wrong_account",
    "wrong_route",
    "wrong_model",
  ] as const) {
    test(`WorkBuddy ${source.provider}: ${scenario} stays unconfirmed without cross-Agent writes`, async ({
      page,
    }) => {
      await installRichTauriFeatureFixture(page, {
        workBuddySubscription: scenario,
      });
      const section = await preview(page, source);
      await section.getByRole("button", { name: "应用更改" }).click();
      await expect(
        section
          .getByRole("status")
          .getByText("当前配置待确认", { exact: true }),
      ).toBeVisible();
      await expect(
        section.getByText("WorkBuddy 订阅配置已保存", { exact: true }),
      ).toHaveCount(0);
      await section.getByRole("button", { name: "关闭", exact: true }).click();
      await expect(
        section.getByRole("button", { name: "保存 WorkBuddy 订阅设置" }),
      ).toBeDisabled();
      expect(
        (await featureFixtureCalls(page)).filter(
          (c) => c.command === "apply_change_plan",
        ),
      ).toHaveLength(1);
      await expectIsolated(page);
    });
  }
}
