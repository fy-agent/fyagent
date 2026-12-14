import { expect, type Locator, type Page } from "@playwright/test";

import { featureFixtureCalls } from "./features";

export const EXPERIMENTAL_RISK_VERSION = "2026-04-v1";

export function experimentalConsentId(sequence: number): string {
  return `44444444-4444-4444-8444-${String(sequence).padStart(12, "0")}`;
}

export const FIRST_EXPERIMENTAL_CONSENT_ID = experimentalConsentId(1);
export const SECOND_EXPERIMENTAL_CONSENT_ID = experimentalConsentId(2);

export const EXPERIMENTAL_SUBSCRIPTION_SOURCES = [
  {
    provider: "OpenAI",
    providerId: "openai",
    cliLabel:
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
    cliLabel:
      "xAI 设备码 · b•••@example.com · 账号标识 2000bbbb · 成员标识 22222222",
    rawLogin: "browser-xai@example.com",
    maskedLogin: "b•••@example.com",
    workspaceLabel: "2000bbbb",
    memberTag: "22222222",
    accountId: `ma1:${"2".repeat(32)}`,
    modelId: "grok-subscription-fixture-1",
  },
] as const;

export type ExperimentalSubscriptionSource =
  (typeof EXPERIMENTAL_SUBSCRIPTION_SOURCES)[number];

export const CLI_SUBSCRIPTION_TARGETS = [
  { app: "claude", name: "Claude Code", regionName: "Claude Code 模型配置" },
  { app: "codex", name: "Codex", regionName: "Codex 模型配置" },
  { app: "grokbuild", name: "Grok Build", regionName: "Grok Build 模型配置" },
  { app: "opencode", name: "OpenCode", regionName: "OpenCode 模型设置" },
] as const;

export type CliSubscriptionTarget = (typeof CLI_SUBSCRIPTION_TARGETS)[number];

export const CLI_PRE_CONSENT_FORBIDDEN_COMMANDS: readonly string[] = [
  "accept_experimental_subscription",
  "get_xai_oauth_models",
  "bind_managed_proxy_provider",
  "bind_opencode_managed_proxy",
  "get_workbuddy_subscription_source",
  "create_workbuddy_subscription_plan",
  "apply_change_plan",
  "pause_experimental_subscription",
  "disconnect_experimental_subscription",
];

export function cliSubscriptionSection(
  page: Page,
  target: CliSubscriptionTarget,
): Locator {
  return page
    .getByRole("region", { name: target.regionName, exact: true })
    .getByRole("region", { name: "账号订阅设置" });
}

export async function expectCliExperimentalHiddenByDefault(
  page: Page,
  target: CliSubscriptionTarget,
): Promise<void> {
  await expect(
    page.getByRole("region", { name: target.regionName, exact: true }),
  ).toBeVisible();
  await expect
    .poll(async () =>
      (await featureFixtureCalls(page)).some(
        (call) => call.command === "get_experimental_subscriptions",
      ),
    )
    .toBe(true);
  await expect(page.getByRole("region", { name: "账号订阅设置" })).toHaveCount(
    0,
  );
  await expect(
    page.getByRole("button", { name: "展开设置", exact: true }),
  ).toHaveCount(0);
  const calls = await featureFixtureCalls(page);
  expect(
    calls.filter(
      (call) =>
        call.command === "set_experimental_subscriptions_visible" ||
        call.command === "managed_auth_get_overview" ||
        call.command === "auth_get_status" ||
        CLI_PRE_CONSENT_FORBIDDEN_COMMANDS.includes(call.command),
    ),
  ).toEqual([]);
}

export async function enableExperimentalSubscriptions(
  page: Page,
): Promise<void> {
  await page.getByTestId("system-safety-trigger").click();
  const safetyDrawer = page.getByRole("dialog", { name: "系统与安全" });
  await expect(safetyDrawer).toBeVisible();
  await safetyDrawer
    .getByRole("button", { name: "关于 FyAgent", exact: true })
    .click();
  const aboutDialog = page.getByRole("dialog", { name: "关于 FyAgent" });
  await expect(aboutDialog).toBeVisible();
  await aboutDialog.locator("summary", { hasText: "系统与安全" }).click();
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

export async function confirmExperimentalRisk(
  page: Page,
  section: Locator,
  source: ExperimentalSubscriptionSource,
  targetName: string,
): Promise<void> {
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
  await expect(dialog).toContainText(targetName);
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
