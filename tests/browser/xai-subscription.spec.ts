import { expect, test } from "@playwright/test";

import {
  expectHealthyPage,
  expectNoHorizontalOverflow,
  monitorPageHealth,
  openRendererPage,
} from "./support";
import {
  CLI_PRE_CONSENT_FORBIDDEN_COMMANDS,
  CLI_SUBSCRIPTION_TARGETS,
  EXPERIMENTAL_RISK_VERSION,
  EXPERIMENTAL_SUBSCRIPTION_SOURCES,
  FIRST_EXPERIMENTAL_CONSENT_ID,
  SECOND_EXPERIMENTAL_CONSENT_ID,
  cliSubscriptionSection,
  confirmExperimentalRisk,
  enableExperimentalSubscriptions,
  expectCliExperimentalHiddenByDefault,
} from "./support/experimental-subscriptions";
import {
  featureFixtureCalls,
  installRichTauriFeatureFixture,
} from "./support/features";

// Renderer/mock contracts only: no upstream request, native file or device evidence.
const [openAiSource, xaiSource] = EXPERIMENTAL_SUBSCRIPTION_SOURCES;
const [claudeTarget, codexTarget, grokBuildTarget, openCodeTarget] =
  CLI_SUBSCRIPTION_TARGETS;

test("CLI experimental subscription requires per-account risk consent with zero writes before confirmation", async ({
  page,
}) => {
  await installRichTauriFeatureFixture(page);
  const health = monitorPageHealth(page);
  await openRendererPage(page, "/models?target=claude");
  await expectCliExperimentalHiddenByDefault(page, claudeTarget);
  await enableExperimentalSubscriptions(page);

  const section = cliSubscriptionSection(page, claudeTarget);
  await expect(section).toBeVisible();
  await section.getByRole("button", { name: "展开设置", exact: true }).click();
  await expect(
    section.getByRole("button", { name: "了解风险并继续", exact: true }),
  ).toHaveCount(0);
  await expect(
    section.getByRole("button", { name: "查看模型选项", exact: true }),
  ).toBeDisabled();
  await expect(
    section.getByRole("button", { name: "手动填写模型 ID", exact: true }),
  ).toBeDisabled();
  await expect(
    section.getByRole("button", { name: "应用到 Claude Code", exact: true }),
  ).toBeDisabled();

  await section
    .getByRole("radio", { name: xaiSource.cliLabel, exact: true })
    .check();
  await expect(section).not.toContainText(xaiSource.rawLogin);
  await expect(
    section.getByRole("button", { name: "查看模型选项", exact: true }),
  ).toBeDisabled();
  await expect(
    section.getByRole("button", { name: "手动填写模型 ID", exact: true }),
  ).toBeDisabled();
  await expect(
    section.getByRole("button", { name: "应用到 Claude Code", exact: true }),
  ).toBeDisabled();
  expect(
    (await featureFixtureCalls(page)).filter((call) =>
      CLI_PRE_CONSENT_FORBIDDEN_COMMANDS.includes(call.command),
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
  await expect(
    section.getByRole("button", { name: "应用到 Claude Code", exact: true }),
  ).toBeDisabled();
  expect(
    (await featureFixtureCalls(page)).filter((call) =>
      CLI_PRE_CONSENT_FORBIDDEN_COMMANDS.includes(call.command),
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
    .getByRole("radio", { name: openAiSource.cliLabel, exact: true })
    .check();
  await expect(section).not.toContainText(openAiSource.rawLogin);
  expect(
    (await featureFixtureCalls(page)).filter((call) =>
      CLI_PRE_CONSENT_FORBIDDEN_COMMANDS.includes(call.command),
    ),
  ).toEqual([]);
  await confirmExperimentalRisk(page, section, openAiSource, claudeTarget.name);
  await expect(section.getByLabel("订阅模型 ID")).toBeEnabled();
  await section.getByLabel("订阅模型 ID").fill(openAiSource.modelId);
  await expect(
    section.getByRole("button", { name: "应用到 Claude Code", exact: true }),
  ).toBeEnabled();

  await section
    .getByRole("radio", { name: xaiSource.cliLabel, exact: true })
    .check();
  await expect(
    section.getByRole("button", { name: "查看模型选项", exact: true }),
  ).toBeDisabled();
  await expect(
    section.getByRole("button", { name: "手动填写模型 ID", exact: true }),
  ).toBeDisabled();
  await expect(
    section.getByRole("button", { name: "应用到 Claude Code", exact: true }),
  ).toBeDisabled();
  await expect(
    section.getByRole("button", { name: "了解风险并继续", exact: true }),
  ).toBeEnabled();

  const calls = await featureFixtureCalls(page);
  expect(
    calls
      .filter((call) => call.command === "accept_experimental_subscription")
      .map((call) => call.payload),
  ).toEqual([
    {
      request: {
        provider: openAiSource.providerId,
        target: claudeTarget.app,
        accountId: openAiSource.accountId,
        riskVersion: EXPERIMENTAL_RISK_VERSION,
      },
    },
  ]);
  expect(
    calls.filter((call) =>
      [
        "get_xai_oauth_models",
        "bind_managed_proxy_provider",
        "bind_opencode_managed_proxy",
        "create_workbuddy_subscription_plan",
        "apply_change_plan",
      ].includes(call.command),
    ),
  ).toEqual([]);
  await expectNoHorizontalOverflow(page);
  await expectHealthyPage(page, health);
});

test("OpenCode applies an existing ChatGPT subscription through its own revisioned configuration", async ({
  page,
}) => {
  await installRichTauriFeatureFixture(page);
  const health = monitorPageHealth(page);
  await openRendererPage(page, "/models?target=opencode");
  await expectCliExperimentalHiddenByDefault(page, openCodeTarget);
  await enableExperimentalSubscriptions(page);

  const section = cliSubscriptionSection(page, openCodeTarget);
  await section.getByRole("button", { name: "展开设置", exact: true }).click();
  await section
    .getByRole("radio", { name: openAiSource.cliLabel, exact: true })
    .check();
  await expect(section).not.toContainText(openAiSource.rawLogin);
  await expect(
    section.getByRole("button", { name: "应用到 OpenCode", exact: true }),
  ).toBeDisabled();
  expect(
    (await featureFixtureCalls(page)).filter((call) =>
      CLI_PRE_CONSENT_FORBIDDEN_COMMANDS.includes(call.command),
    ),
  ).toEqual([]);

  await confirmExperimentalRisk(
    page,
    section,
    openAiSource,
    openCodeTarget.name,
  );
  await expect(section.getByLabel("订阅模型 ID")).toBeEnabled();
  await section.getByLabel("订阅模型 ID").fill(openAiSource.modelId);
  await section
    .getByRole("button", { name: "应用到 OpenCode", exact: true })
    .click();
  await expect(section.getByText("已将账号订阅应用到 OpenCode")).toBeVisible();

  const calls = await featureFixtureCalls(page);
  expect(
    calls
      .filter(
        (call) => call.command === "set_experimental_subscriptions_visible",
      )
      .map((call) => call.payload),
  ).toEqual([{ visible: true }]);
  expect(
    calls
      .filter((call) => call.command === "accept_experimental_subscription")
      .map((call) => call.payload),
  ).toEqual([
    {
      request: {
        provider: openAiSource.providerId,
        target: "opencode",
        accountId: openAiSource.accountId,
        riskVersion: EXPERIMENTAL_RISK_VERSION,
      },
    },
  ]);
  expect(
    calls
      .filter((call) => call.command === "bind_opencode_managed_proxy")
      .map((call) => call.payload),
  ).toEqual([
    {
      request: {
        accountId: openAiSource.accountId,
        modelId: openAiSource.modelId,
        expectedRevision: null,
        consentId: FIRST_EXPERIMENTAL_CONSENT_ID,
      },
    },
  ]);
  const acceptIndex = calls.findIndex(
    (call) => call.command === "accept_experimental_subscription",
  );
  const bindIndex = calls.findIndex(
    (call) => call.command === "bind_opencode_managed_proxy",
  );
  expect(acceptIndex).toBeGreaterThanOrEqual(0);
  expect(bindIndex).toBeGreaterThan(acceptIndex);
  expect(
    calls.filter((call) =>
      [
        "bind_managed_proxy_provider",
        "save_opencode_models",
        "apply_provider_quick_setup_with_result",
        "fetch_models_for_config",
        "get_xai_oauth_models",
      ].includes(call.command),
    ),
  ).toEqual([]);
  expect(
    calls.filter((call) => call.command === "get_opencode_model_snapshot")
      .length,
  ).toBeGreaterThanOrEqual(2);
  await expect(
    page.getByRole("button", { name: "保存并应用", exact: true }),
  ).toBeDisabled();
  await page.getByRole("button", { name: "恢复之前的模型配置" }).click();
  const restoreDialog = page.getByRole("dialog", {
    name: "恢复 OpenCode 模型配置",
  });
  await expect(
    restoreDialog.getByText("~/.config/opencode/opencode.json", {
      exact: true,
    }),
  ).toBeVisible();
  await restoreDialog.getByRole("button", { name: "确认恢复" }).click();
  await expect(
    page.getByRole("button", { name: "恢复之前的模型配置" }),
  ).toHaveCount(0);
  await expect(section.getByText("已将账号订阅应用到 OpenCode")).toHaveCount(0);
  await expect(
    page.getByRole("button", { name: "保存并应用", exact: true }),
  ).toBeEnabled();
  expect(
    (await featureFixtureCalls(page))
      .filter((call) => call.command === "set_proxy_takeover_for_app")
      .map((call) => call.payload),
  ).toEqual([{ appType: "opencode", enabled: false }]);
  await expectNoHorizontalOverflow(page);
  await expectHealthyPage(page, health);
});

test("saved Grok subscription can be selected for Claude and continued through the Codex source plan", async ({
  page,
  browserName,
}) => {
  // Keep both consents and the final source change in one renderer session.
  test.slow(
    browserName === "webkit",
    "WebKit runs two independent consent dialogs and a cross-page change plan",
  );
  await installRichTauriFeatureFixture(page);
  const health = monitorPageHealth(page);
  await openRendererPage(page, "/models?target=claude");
  await expectCliExperimentalHiddenByDefault(page, claudeTarget);
  await enableExperimentalSubscriptions(page);

  let section = cliSubscriptionSection(page, claudeTarget);
  await section.getByRole("button", { name: "展开设置", exact: true }).click();
  await expect(
    section.getByRole("button", { name: "应用到 Claude Code", exact: true }),
  ).toBeDisabled();
  await section
    .getByRole("radio", { name: xaiSource.cliLabel, exact: true })
    .check();
  await expect(section).not.toContainText(xaiSource.rawLogin);
  expect(
    (await featureFixtureCalls(page)).filter((call) =>
      CLI_PRE_CONSENT_FORBIDDEN_COMMANDS.includes(call.command),
    ),
  ).toEqual([]);
  await confirmExperimentalRisk(page, section, xaiSource, claudeTarget.name);
  await expect(section.getByText(/并非你的账号真实可用模型名单/)).toBeVisible();
  await section
    .getByRole("button", { name: "grok-subscription-fixture-2", exact: true })
    .click();
  await section
    .getByRole("button", { name: "应用到 Claude Code", exact: true })
    .click();
  await expect(
    section.getByText("已将账号订阅应用到 Claude Code"),
  ).toBeVisible();
  await expect(section.getByText(/保持 FyAgent 在后台运行/)).toBeVisible();
  await expectNoHorizontalOverflow(page);

  const picker = page.getByRole("combobox", { name: "选择应用", exact: true });
  if (await picker.isVisible()) {
    await picker.selectOption("codex");
  } else {
    await page.getByTestId("model-target-codex").click();
  }
  section = cliSubscriptionSection(page, codexTarget);
  await section.getByRole("button", { name: "展开设置", exact: true }).click();
  await expect(
    section.getByRole("button", { name: "保存 Codex 订阅配置", exact: true }),
  ).toBeDisabled();
  await section
    .getByRole("radio", { name: xaiSource.cliLabel, exact: true })
    .check();
  await expect(section).not.toContainText(xaiSource.rawLogin);
  // Claude consent must never authorize Codex.
  await expect(
    section.getByRole("button", { name: "了解风险并继续", exact: true }),
  ).toBeEnabled();
  await expect(
    section.getByRole("button", { name: "保存 Codex 订阅配置", exact: true }),
  ).toBeDisabled();
  expect(
    (await featureFixtureCalls(page)).filter(
      (call) => call.command === "get_xai_oauth_models",
    ),
  ).toHaveLength(1);

  await confirmExperimentalRisk(page, section, xaiSource, codexTarget.name);
  await expect(section.getByText(/并非你的账号真实可用模型名单/)).toBeVisible();
  await section
    .getByRole("button", { name: "grok-subscription-fixture-1", exact: true })
    .click();
  await section
    .getByRole("button", { name: "保存 Codex 订阅配置", exact: true })
    .click();
  await expect(
    section.getByText("已保存 Codex 订阅配置", { exact: true }),
  ).toBeVisible();
  await expect(section.getByText(/尚未启用新配置/)).toBeVisible();
  expect(
    (await featureFixtureCalls(page)).filter(
      (call) => call.command === "apply_change_plan",
    ),
  ).toEqual([]);
  await section.getByRole("button", { name: "继续预览 Codex 配置" }).click();
  await expect(page).toHaveURL(
    /#\/connections\/sources\/auth\?consumer=codex&view=connections$/,
  );
  await page
    .getByRole("combobox", { name: "切换到" })
    .selectOption("subscription-fixture-codex");
  await page.getByRole("button", { name: "预览更改" }).click();
  await page.getByRole("button", { name: "应用更改" }).click();
  await expect(page.getByRole("button", { name: "应用更改" })).toHaveCount(0);

  const calls = await featureFixtureCalls(page);
  expect(
    calls
      .filter((call) => call.command === "accept_experimental_subscription")
      .map((call) => call.payload),
  ).toEqual([
    {
      request: {
        provider: xaiSource.providerId,
        target: "claude",
        accountId: xaiSource.accountId,
        riskVersion: EXPERIMENTAL_RISK_VERSION,
      },
    },
    {
      request: {
        provider: xaiSource.providerId,
        target: "codex",
        accountId: xaiSource.accountId,
        riskVersion: EXPERIMENTAL_RISK_VERSION,
      },
    },
  ]);
  expect(
    calls
      .filter((call) => call.command === "get_xai_oauth_models")
      .map((call) => call.payload),
  ).toEqual([
    {
      accountId: xaiSource.accountId,
      scope: {
        target: "claude",
        consentId: FIRST_EXPERIMENTAL_CONSENT_ID,
      },
    },
    {
      accountId: xaiSource.accountId,
      scope: {
        target: "codex",
        consentId: SECOND_EXPERIMENTAL_CONSENT_ID,
      },
    },
  ]);
  expect(
    calls
      .filter((call) => call.command === "bind_managed_proxy_provider")
      .map((call) => call.payload),
  ).toEqual([
    {
      request: {
        app: "claude",
        accountId: xaiSource.accountId,
        modelId: "grok-subscription-fixture-2",
        consentId: FIRST_EXPERIMENTAL_CONSENT_ID,
      },
    },
    {
      request: {
        app: "codex",
        accountId: xaiSource.accountId,
        modelId: "grok-subscription-fixture-1",
        consentId: SECOND_EXPERIMENTAL_CONSENT_ID,
      },
    },
  ]);
  expect(
    calls.filter((call) => call.command === "apply_change_plan"),
  ).toHaveLength(1);
  expect(calls.some((call) => call.command === "auth_get_status")).toBe(false);
  await expectHealthyPage(page, health);
});

test("subscription rejection remains local to its target", async ({ page }) => {
  await installRichTauriFeatureFixture(page, { xaiBindFailure: true });
  await openRendererPage(
    page,
    "/models?target=claude&agentReturn=grokbuild&agentSection=models",
  );
  await expectCliExperimentalHiddenByDefault(page, claudeTarget);
  await enableExperimentalSubscriptions(page);

  const section = cliSubscriptionSection(page, claudeTarget);
  await section.getByRole("button", { name: "展开设置", exact: true }).click();
  await section
    .getByRole("radio", { name: xaiSource.cliLabel, exact: true })
    .check();
  await expect(section).not.toContainText(xaiSource.rawLogin);
  await confirmExperimentalRisk(page, section, xaiSource, claudeTarget.name);
  await section
    .getByRole("button", { name: "grok-subscription-fixture-1", exact: true })
    .click();
  await section
    .getByRole("button", { name: "应用到 Claude Code", exact: true })
    .click();
  await expect(section.getByText("未能应用订阅配置")).toBeVisible();
  await expect(section.getByText(/所选账号暂时不能用于本机转发/)).toBeVisible();
  await expect(section.getByText("已将账号订阅应用到 Claude Code")).toHaveCount(
    0,
  );
  await section.getByRole("button", { name: "管理订阅账号" }).click();
  await expect(page).toHaveURL(
    /#\/connections\/sources\/auth\?view=accounts&agentReturn=grokbuild&agentSection=models$/,
  );
  const calls = await featureFixtureCalls(page);
  expect(
    calls
      .filter((call) => call.command === "bind_managed_proxy_provider")
      .map((call) => call.payload),
  ).toEqual([
    {
      request: {
        app: "claude",
        accountId: xaiSource.accountId,
        modelId: "grok-subscription-fixture-1",
        consentId: FIRST_EXPERIMENTAL_CONSENT_ID,
      },
    },
  ]);
  expect(
    calls.filter(
      (call) =>
        call.command === "apply_provider_quick_setup_with_result" ||
        call.command === "apply_claude_quick_setup_preview" ||
        call.command === "apply_change_plan",
    ),
  ).toEqual([]);
});

test("ChatGPT account can be bound to Grok Build through the existing model target", async ({
  page,
}) => {
  await installRichTauriFeatureFixture(page);
  const health = monitorPageHealth(page);
  await openRendererPage(page, "/models?target=grokbuild");
  await expectCliExperimentalHiddenByDefault(page, grokBuildTarget);
  await enableExperimentalSubscriptions(page);

  const section = cliSubscriptionSection(page, grokBuildTarget);
  await section.getByRole("button", { name: "展开设置", exact: true }).click();
  await section
    .getByRole("radio", { name: openAiSource.cliLabel, exact: true })
    .check();
  await expect(section).not.toContainText(openAiSource.rawLogin);
  expect(
    (await featureFixtureCalls(page)).filter((call) =>
      CLI_PRE_CONSENT_FORBIDDEN_COMMANDS.includes(call.command),
    ),
  ).toEqual([]);

  await confirmExperimentalRisk(
    page,
    section,
    openAiSource,
    grokBuildTarget.name,
  );
  await expect(section.getByLabel("订阅模型 ID")).toBeEnabled();
  await section.getByLabel("订阅模型 ID").fill(openAiSource.modelId);
  await section
    .getByRole("button", { name: "应用到 Grok Build", exact: true })
    .click();
  await expect(
    section.getByText("已将账号订阅应用到 Grok Build"),
  ).toBeVisible();
  const calls = await featureFixtureCalls(page);
  expect(
    calls
      .filter((call) => call.command === "accept_experimental_subscription")
      .map((call) => call.payload),
  ).toEqual([
    {
      request: {
        provider: openAiSource.providerId,
        target: "grokbuild",
        accountId: openAiSource.accountId,
        riskVersion: EXPERIMENTAL_RISK_VERSION,
      },
    },
  ]);
  expect(
    calls
      .filter((call) => call.command === "bind_managed_proxy_provider")
      .map((call) => call.payload),
  ).toEqual([
    {
      request: {
        app: "grokbuild",
        accountId: openAiSource.accountId,
        modelId: openAiSource.modelId,
        consentId: FIRST_EXPERIMENTAL_CONSENT_ID,
      },
    },
  ]);
  expect(
    calls.filter(
      (call) =>
        call.command === "get_xai_oauth_models" ||
        call.command === "fetch_models_for_config",
    ),
  ).toEqual([]);
  await expectNoHorizontalOverflow(page);
  await expectHealthyPage(page, health);
});

for (const source of EXPERIMENTAL_SUBSCRIPTION_SOURCES) {
  for (const target of CLI_SUBSCRIPTION_TARGETS) {
    test(`${target.name} ${source.provider}: explicit binding retains target semantics and never writes WorkBuddy`, async ({
      page,
    }) => {
      await installRichTauriFeatureFixture(page);
      await openRendererPage(page, `/models?target=${target.app}`);
      await expectCliExperimentalHiddenByDefault(page, target);
      await enableExperimentalSubscriptions(page);

      const section = cliSubscriptionSection(page, target);
      await section
        .getByRole("button", { name: "展开设置", exact: true })
        .click();
      const draft = target.app === "codex";
      const action = draft ? "保存 Codex 订阅配置" : `应用到 ${target.name}`;
      await expect(
        section.getByRole("button", { name: action, exact: true }),
      ).toBeDisabled();
      await expect(
        section.getByRole("button", { name: "了解风险并继续", exact: true }),
      ).toHaveCount(0);

      await section
        .getByRole("radio", { name: source.cliLabel, exact: true })
        .check();
      await expect(section).not.toContainText(source.rawLogin);
      await expect(
        section.getByRole("button", { name: action, exact: true }),
      ).toBeDisabled();
      await expect(
        section.getByRole("button", { name: "查看模型选项", exact: true }),
      ).toBeDisabled();
      await expect(
        section.getByRole("button", { name: "手动填写模型 ID", exact: true }),
      ).toBeDisabled();
      expect(
        (await featureFixtureCalls(page)).filter((call) =>
          CLI_PRE_CONSENT_FORBIDDEN_COMMANDS.includes(call.command),
        ),
      ).toEqual([]);

      await confirmExperimentalRisk(page, section, source, target.name);
      if (source.provider === "xAI") {
        await expect(
          section.getByText(/并非你的账号真实可用模型名单/),
        ).toBeVisible();
        await section
          .getByRole("button", { name: source.modelId, exact: true })
          .click();
      } else {
        await expect(section.getByLabel("订阅模型 ID")).toBeEnabled();
        await section.getByLabel("订阅模型 ID").fill(source.modelId);
      }
      await section.getByRole("button", { name: action, exact: true }).click();
      if (draft) {
        await expect(
          section.getByText("已保存 Codex 订阅配置", { exact: true }),
        ).toBeVisible();
        await expect(section.getByText(/尚未启用新配置/)).toBeVisible();
      } else {
        await expect(
          section.getByText(`已将账号订阅应用到 ${target.name}`),
        ).toBeVisible();
      }

      const calls = await featureFixtureCalls(page);
      expect(
        calls
          .filter(
            (call) => call.command === "set_experimental_subscriptions_visible",
          )
          .map((call) => call.payload),
      ).toEqual([{ visible: true }]);
      expect(
        calls
          .filter((call) => call.command === "accept_experimental_subscription")
          .map((call) => call.payload),
      ).toEqual([
        {
          request: {
            provider: source.providerId,
            target: target.app,
            accountId: source.accountId,
            riskVersion: EXPERIMENTAL_RISK_VERSION,
          },
        },
      ]);
      const command =
        target.app === "opencode"
          ? "bind_opencode_managed_proxy"
          : "bind_managed_proxy_provider";
      expect(
        calls.filter((c) => c.command === command).map((c) => c.payload),
      ).toEqual([
        {
          request: {
            accountId: source.accountId,
            modelId: source.modelId,
            consentId: FIRST_EXPERIMENTAL_CONSENT_ID,
            ...(target.app === "opencode"
              ? { expectedRevision: null }
              : { app: target.app }),
          },
        },
      ]);
      const acceptIndex = calls.findIndex(
        (call) => call.command === "accept_experimental_subscription",
      );
      const bindIndex = calls.findIndex((call) => call.command === command);
      expect(acceptIndex).toBeGreaterThanOrEqual(0);
      expect(bindIndex).toBeGreaterThan(acceptIndex);
      if (source.provider === "OpenAI") {
        expect(
          calls.filter((call) => call.command === "get_xai_oauth_models"),
        ).toEqual([]);
      } else {
        const modelsIndex = calls.findIndex(
          (call) => call.command === "get_xai_oauth_models",
        );
        expect(modelsIndex).toBeGreaterThan(acceptIndex);
        expect(
          calls
            .filter((call) => call.command === "get_xai_oauth_models")
            .map((call) => call.payload),
        ).toEqual([
          {
            accountId: source.accountId,
            scope: {
              target: target.app,
              consentId: FIRST_EXPERIMENTAL_CONSENT_ID,
            },
          },
        ]);
      }
      expect(
        calls.filter((c) =>
          [
            "create_workbuddy_subscription_plan",
            "create_workbuddy_save_plan",
            "save_workbuddy_models",
            "get_workbuddy_subscription_source",
            "apply_change_plan",
            ...(target.app === "opencode"
              ? ["bind_managed_proxy_provider"]
              : ["bind_opencode_managed_proxy"]),
          ].includes(c.command),
        ),
      ).toEqual([]);
    });
  }
}
