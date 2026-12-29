import { expect, test, type Page } from "@playwright/test";

import {
  expectHealthyPage,
  expectNoHorizontalOverflow,
  monitorPageHealth,
  openRendererPage,
} from "./support";
import {
  expectSingleAssignment,
  featureFixtureCalls,
  installRichTauriFeatureFixture,
} from "./support/features";

async function installAgentDirectoryOverrides(page: Page): Promise<void> {
  await page.addInitScript(() => {
    const originalInvoke = window.__TAURI_INTERNALS__.invoke.bind(
      window.__TAURI_INTERNALS__,
    );

    window.__TAURI_INTERNALS__.invoke = async (command, payload = {}) => {
      if (command === "get_agent_catalog") {
        const catalog = (await originalInvoke(command, payload)) as {
          agents: Array<{
            id: string;
            capabilities: Array<{
              id: string;
              mode: string;
              reasonCode: string;
            }>;
          }>;
        };
        for (const agent of catalog.agents) {
          const modelWrite = agent.capabilities.find(
            (capability) => capability.id === "models.write",
          );
          if (!modelWrite) continue;
          if (agent.id === "qoderwork") {
            modelWrite.mode = "unsupported";
            modelWrite.reasonCode = "vendor_private_storage_unsupported";
          }
          if (agent.id === "trae-work") {
            modelWrite.mode = "assisted";
            modelWrite.reasonCode = "vendor_ui_required";
          }
        }
        return catalog;
      }
      if (command !== "get_agent_install_readiness") {
        return originalInvoke(command, payload);
      }

      window.__FYAGENT_FEATURE_FIXTURE__.calls.push({ command, payload });
      await new Promise((resolve) => window.setTimeout(resolve, 1_000));
      const agentId = String(payload.agentId);
      const installState =
        agentId === "trae-work"
          ? "unknown"
          : agentId === "qoderwork" || agentId === "opencode"
            ? "not_installed"
            : "installed";
      const grokCli =
        agentId === "grokbuild" ||
        agentId === "claude-code" ||
        agentId === "omp";
      return {
        contractVersion: 5,
        configurationEligibility:
          installState === "installed"
            ? {
                state: "eligible",
                evidence: grokCli ? "cli_runnable" : "installation_detected",
              }
            : {
                state:
                  installState === "not_installed" ? "not_detected" : "unknown",
                evidence: "none",
              },
        agentId,
        reviewedAt: "2026-08-29",
        installState,
        inventoryState:
          installState === "installed" ? "single" : "not_observed",
        requiresTargetSelection: false,
        updateState: installState === "installed" ? "up_to_date" : "unknown",
        releaseId: null,
        localVersion: installState === "installed" ? "1.0.0" : null,
        remoteVersion: null,
        authOwnership: agentId === "codex" ? "fyagent_managed" : "agent_owned",
        authState: "unknown",
        sourceKind:
          agentId === "codex"
            ? "codex_desktop"
            : grokCli
              ? "cli_tooling"
              : "managed_desktop",
        allowedActions: [],
        reasonCodes: ["auth_state_unknown"],
      };
    };
  });
}

async function installFixture(
  page: Page,
  holdAgentAuth = false,
): Promise<void> {
  await installRichTauriFeatureFixture(page, { holdAgentAuth });
  await installAgentDirectoryOverrides(page);
}

test("Agent directory shows the full catalog, auto-scans, and reuses existing Skill and MCP assignments", async ({
  page,
}) => {
  await installFixture(page);
  const health = monitorPageHealth(page);
  await openRendererPage(page, "/agents");
  await expect(page).toHaveURL(/#\/connections\/software$/);

  const navigation = page.getByRole("navigation", { name: "主导航" });
  const activeNavigation = navigation.getByRole("link", {
    name: "连接与能力",
    exact: true,
  });
  const workspaceSubNav = page.getByRole("navigation", {
    name: "连接与能力分区",
  });
  const softwareLink = workspaceSubNav.getByRole("link", {
    name: "软件列表",
    exact: true,
  });
  const navigationLens = navigation.getByTestId("selection-lens");
  await expect(activeNavigation).toHaveAttribute("aria-current", "page");
  await expect(softwareLink).toHaveAttribute("aria-current", "page");
  await expect(navigationLens).toHaveCount(1);
  await expect(navigationLens).toHaveAttribute(
    "data-selection-lens-geometry",
    "position",
  );
  const navigationMaterial = await activeNavigation.evaluate((element) => {
    const style = getComputedStyle(element);
    return {
      backgroundImage: style.backgroundImage,
      borderColor: style.borderColor,
      boxShadow: style.boxShadow,
    };
  });
  expect(navigationMaterial).toEqual({
    backgroundImage: "none",
    borderColor: "rgba(0, 0, 0, 0)",
    boxShadow: "none",
  });
  const scanGeometry = await navigationLens.evaluate(async (element) => {
    let previous: { width: number; height: number; right: number } | null =
      null;
    let stableFrames = 0;
    for (let index = 0; index < 90 && stableFrames < 3; index += 1) {
      await new Promise<void>((resolve) =>
        requestAnimationFrame(() => resolve()),
      );
      const rect = element.getBoundingClientRect();
      const current = {
        width: Number(rect.width.toFixed(2)),
        height: Number(rect.height.toFixed(2)),
        right: Number(rect.right.toFixed(2)),
      };
      stableFrames =
        previous &&
        previous.width === current.width &&
        previous.height === current.height &&
        previous.right === current.right
          ? stableFrames + 1
          : 0;
      previous = current;
    }
    const samples: Array<{ width: number; height: number; right: number }> = [];
    for (let index = 0; index < 20; index += 1) {
      await new Promise<void>((resolve) =>
        requestAnimationFrame(() => resolve()),
      );
      const rect = element.getBoundingClientRect();
      samples.push({
        width: Number(rect.width.toFixed(2)),
        height: Number(rect.height.toFixed(2)),
        right: Number(rect.right.toFixed(2)),
      });
    }
    return samples;
  });
  expect(new Set(scanGeometry.map(({ width }) => width)).size).toBe(1);
  expect(new Set(scanGeometry.map(({ height }) => height)).size).toBe(1);
  expect(new Set(scanGeometry.map(({ right }) => right)).size).toBe(1);

  await expect(navigationLens).toHaveCSS("backdrop-filter", "none");
  const hostBox = await activeNavigation.boundingBox();
  const lensBox = await navigationLens.boundingBox();
  expect(hostBox).not.toBeNull();
  expect(lensBox).not.toBeNull();
  expect(lensBox!.x + lensBox!.width).toBeLessThanOrEqual(
    hostBox!.x + hostBox!.width + 0.5,
  );

  const directory = page.getByRole("region", { name: "AI 软件目录" });
  await expect(directory).toBeVisible();
  await expect(directory.getByRole("article")).toHaveCount(8);
  await expect
    .poll(
      async () =>
        (await featureFixtureCalls(page)).filter(
          (call) => call.command === "get_agent_install_readiness",
        ).length,
    )
    .toBeGreaterThanOrEqual(7);
  expect(
    (await featureFixtureCalls(page)).filter(
      (call) =>
        call.command === "get_agent_install_readiness" &&
        call.payload.agentId === "trae-work",
    ),
  ).toEqual([]);
  await expect(
    directory.getByRole("button", { name: "重新扫描" }),
  ).toBeEnabled();
  await expect(directory.getByRole("button", { name: /取消扫描/ })).toHaveCount(
    0,
  );

  const brandFrames = directory.locator(
    '.fy-agent-directory-card .fy-catalog-brand-frame[data-size="detail"]',
  );
  await expect(brandFrames).toHaveCount(8);
  expect(
    await brandFrames.evaluateAll((frames) =>
      frames.map((frame) => ({
        width: frame.getBoundingClientRect().width,
        height: frame.getBoundingClientRect().height,
      })),
    ),
  ).toEqual([0, 1, 2, 3, 4, 5, 6, 7].map(() => ({ width: 64, height: 64 })));

  const configurable = [
    "workbuddy",
    "codex",
    "claude-code",
    "omp",
    "grokbuild",
  ];
  const blocked = ["qoderwork", "trae-work", "opencode"];
  for (const agentId of configurable) {
    const card = directory.locator(`[data-agent-id="${agentId}"]`);
    await expect(card.getByRole("button", { name: "进行配置" })).toBeEnabled();
    await expect(card.getByText("官方资料与许可", { exact: true })).toHaveCount(
      0,
    );
  }
  for (const agentId of blocked) {
    const card = directory.locator(`[data-agent-id="${agentId}"]`);
    await expect(card.getByRole("button", { name: "进行配置" })).toHaveCount(0);
    await expect(card.getByText("官方资料与许可", { exact: true })).toHaveCount(
      0,
    );
  }

  await expect(directory.getByText(/“未确认”不等于“未安装”/)).toHaveCount(0);
  await expect(directory.getByText(/上次扫描：/)).toHaveCount(0);
  await expect(directory.getByText("查看完整介绍")).toHaveCount(0);

  await directory
    .locator('[data-agent-id="workbuddy"]')
    .getByRole("button", { name: "进行配置" })
    .click();
  await expect(page).toHaveURL(
    /#\/connections\/software\?target=workbuddy&section=models$/,
  );
  const configuration = page.getByRole("region", {
    name: "WorkBuddy 配置",
  });
  await expect(configuration).toBeVisible();

  await configuration.getByText("官方资料与许可", { exact: true }).click();
  const officialSources = configuration.getByRole("region", {
    name: "官方来源与许可链接",
  });
  await expect(officialSources.getByRole("button")).toHaveCount(3);
  await officialSources
    .getByRole("button", { name: /WorkBuddy 软件许可及服务协议/ })
    .click();
  expect(
    (await featureFixtureCalls(page)).filter(
      ({ command }) => command === "open_external",
    ),
  ).toEqual([
    {
      command: "open_external",
      payload: { url: "https://www.workbuddy.cn/document/term" },
    },
  ]);
  await configuration.getByText("官方资料与许可", { exact: true }).click();

  const assignmentCommands = new Set([
    "preview_assignment_write",
    "apply_assignment_write",
    "acknowledge_assignment",
    "toggle_skill_app",
    "toggle_mcp_app",
    "batch_toggle_skill_app",
    "batch_toggle_mcp_app",
  ]);

  await configuration.getByRole("tab", { name: "Skills" }).click();
  await expect(page).toHaveURL(
    /#\/connections\/software\?target=workbuddy&section=skills$/,
  );
  const skillSwitch = configuration
    .getByRole("switch", {
      name: /^在 WorkBuddy 中使用 /,
    })
    .first();
  await expect(skillSwitch).toBeEnabled();
  await expect(skillSwitch).not.toBeChecked();
  const callsBeforeSkill = await featureFixtureCalls(page);
  expect(
    callsBeforeSkill.filter(
      (call) =>
        call.command === "list_pending_assignments" &&
        call.payload.kind === "skill",
    ).length,
  ).toBeGreaterThanOrEqual(1);
  expect(
    callsBeforeSkill.filter((call) => assignmentCommands.has(call.command)),
  ).toEqual([]);
  expect(
    await page.evaluate(
      () =>
        window.__FYAGENT_FEATURE_FIXTURE__.assignments.skills.find(
          (skill) => skill.id === "fixture-review",
        )?.apps.workbuddy,
    ),
  ).toBe(false);

  await skillSwitch.click();
  await expect(skillSwitch).toBeChecked();
  await expect(
    configuration.getByText("已在 WorkBuddy 中启用此 Skill。"),
  ).toBeVisible();
  const afterSkill = await expectSingleAssignment(
    page,
    "skill.bulk",
    {
      id: "fixture-review",
      target: "workbuddy",
      enabled: true,
      expectedIdentity: {
        id: "fixture-review",
        sourceRevision: "1".repeat(64),
        directory: "review-companion",
        contentHash: "fixture-local-hash",
      },
    },
    callsBeforeSkill.length,
  );
  const skillCalls = (await featureFixtureCalls(page)).slice(
    callsBeforeSkill.length,
    afterSkill,
  );
  expect(
    skillCalls
      .slice(
        0,
        skillCalls.findIndex(
          (call) => call.command === "preview_assignment_write",
        ),
      )
      .some(
        (call) =>
          call.command === "get_agent_install_readiness" &&
          call.payload.agentId === "workbuddy",
      ),
  ).toBe(true);

  await configuration.getByRole("tab", { name: "MCP" }).click();
  await expect(page).toHaveURL(
    /#\/connections\/software\?target=workbuddy&section=mcp$/,
  );
  const mcpSwitch = configuration
    .getByRole("switch", {
      name: /^在 WorkBuddy 中使用 /,
    })
    .first();
  await expect(mcpSwitch).toBeEnabled();
  await expect(mcpSwitch).not.toBeChecked();
  const callsBeforeMcp = await featureFixtureCalls(page);
  expect(
    callsBeforeMcp
      .slice(afterSkill)
      .filter(
        (call) =>
          call.command === "list_pending_assignments" &&
          call.payload.kind === "mcp",
      ).length,
  ).toBeGreaterThanOrEqual(1);
  expect(
    callsBeforeMcp
      .slice(afterSkill)
      .filter((call) => assignmentCommands.has(call.command)),
  ).toEqual([]);
  expect(
    await page.evaluate(
      () =>
        window.__FYAGENT_FEATURE_FIXTURE__.assignments.servers[
          "fixture-context"
        ]?.apps.workbuddy,
    ),
  ).toBe(false);

  await mcpSwitch.click();
  const trustDialog = page.getByRole("dialog", {
    name: "需要在 WorkBuddy 中信任 MCP",
  });
  await expect(trustDialog).toBeVisible();
  await expect(trustDialog).toContainText("连接器 → 自定义连接器");
  await trustDialog.getByRole("button", { name: "知道了" }).click();
  await expect(trustDialog).toHaveCount(0);
  await expect(mcpSwitch).toBeChecked();
  await expect(
    configuration.getByText("已在 WorkBuddy 中启用此 MCP。"),
  ).toBeVisible();
  const afterMcp = await expectSingleAssignment(
    page,
    "mcp.toggle",
    {
      id: "fixture-context",
      target: "workbuddy",
      enabled: true,
      expectedIdentity: {
        id: "fixture-context",
        name: "Fixture Context Server",
        source: "acceptance",
      },
    },
    callsBeforeMcp.length,
  );
  const mcpCalls = (await featureFixtureCalls(page)).slice(
    callsBeforeMcp.length,
    afterMcp,
  );
  expect(
    mcpCalls
      .slice(
        0,
        mcpCalls.findIndex(
          (call) => call.command === "preview_assignment_write",
        ),
      )
      .some(
        (call) =>
          call.command === "get_agent_install_readiness" &&
          call.payload.agentId === "workbuddy",
      ),
  ).toBe(true);

  await configuration.getByRole("button", { name: "管理 MCP" }).click();
  await expect(page).toHaveURL(
    /#\/connections\/capabilities\/mcp\?agentReturn=workbuddy&agentSection=mcp$/,
  );
  await expect(activeNavigation).toHaveAttribute(
    "href",
    "#/connections/software?target=workbuddy&section=mcp",
  );
  await expect(softwareLink).toHaveAttribute(
    "href",
    "#/connections/software?target=workbuddy&section=mcp",
  );
  await softwareLink.click();
  await expect(page).toHaveURL(
    /#\/connections\/software\?target=workbuddy&section=mcp$/,
  );
  await expect(configuration).toBeVisible();

  await configuration.getByRole("button", { name: "返回" }).click();
  await expect(page).toHaveURL(/#\/connections\/software$/);
  await expect(page.getByRole("button", { name: "重新扫描" })).toBeEnabled();
  await expectNoHorizontalOverflow(page);
  await expectHealthyPage(page, health);
});

test("Agent directory restores deep links and keeps model and prompt capability boundaries honest", async ({
  page,
}) => {
  await installFixture(page);
  const health = monitorPageHealth(page);
  await openRendererPage(page, "/agents?target=qoderwork&section=models");

  const qoder = page.getByRole("region", { name: "QoderWork CN 配置" });
  await expect(qoder).toBeVisible();
  await expect(page).toHaveURL(
    /#\/connections\/software\?target=qoderwork&section=models$/,
  );
  await expect(
    qoder.getByText(/此应用不支持在 FyAgent 中配置第三方模型/),
  ).toBeVisible();
  await expect(qoder.getByRole("switch")).toHaveCount(0);

  await qoder.getByRole("tab", { name: "提示词" }).click();
  await expect(page).toHaveURL(
    /#\/connections\/software\?target=qoderwork&section=prompts$/,
  );
  await expect(qoder.getByText(/此应用暂不支持提示词管理/)).toBeVisible();
  expect(
    (await featureFixtureCalls(page)).some(
      (call) => call.command === "get_prompts",
    ),
  ).toBe(false);

  await openRendererPage(page, "/agents?target=trae-work&section=models");
  const trae = page.getByRole("region", { name: "TRAE Work CN 配置" });
  await expect(page).toHaveURL(
    /#\/connections\/software\?target=trae-work&section=models$/,
  );
  await expect(trae.getByText(/已在 TRAE Work CN 中配置/)).toBeVisible();
  await expect(trae.getByText("fixture-model", { exact: true })).toHaveCount(1);
  await expect(trae.getByRole("switch")).toHaveCount(0);
  await expectNoHorizontalOverflow(page);
  await expectHealthyPage(page, health);
});

test("Agent Auth keeps Claude local verification and routes managed consumers centrally", async ({
  page,
}) => {
  await installFixture(page, true);
  const health = monitorPageHealth(page);

  await openRendererPage(page, "/agents?target=claude-code&section=models");
  const claude = page.getByRole("region", { name: "Claude Code 配置" });
  const claudeAuth = claude.getByRole("region", { name: "认证状态" });
  await expect(claudeAuth.getByText("未登录")).toBeVisible();
  await claude.getByRole("button", { name: "登录", exact: true }).click();
  const confirmation = page.getByRole("dialog", {
    name: "打开 Claude Code 官方登录？",
  });
  await expect(confirmation).toContainText(
    "将打开官方登录页面，完成后会自动刷新状态。",
  );
  expect(
    (await featureFixtureCalls(page)).filter(
      (call) => call.command === "start_agent_auth_session",
    ),
  ).toEqual([]);
  await confirmation.getByRole("button", { name: "确认打开官方登录" }).click();
  await expect(claude.getByText("等待你完成官方认证")).toBeVisible();
  // An external login remains pending until the synthetic user completes it;
  // do not race the confirmation's decorative exit against instant fixture IO.
  await page.evaluate(() =>
    window.__FYAGENT_FEATURE_FIXTURE__.releaseAgentAuth(),
  );
  await expect(claude.getByText("登录状态已更新")).toBeVisible();
  await expect(claudeAuth.getByText("已登录")).toBeVisible();

  await openRendererPage(page, "/agents?target=grokbuild&section=models");
  const grok = page.getByRole("region", { name: "Grok Build 配置" });
  await expect(grok.getByText("请在官方应用中登录")).toBeVisible();
  await grok.getByRole("button", { name: "管理登录" }).click();
  await expect(page).toHaveURL(
    /#\/connections\/sources\/auth\?consumer=grokbuild&view=connections&agentReturn=grokbuild&agentSection=models$/,
  );

  await openRendererPage(page, "/agents?target=codex&section=models");
  const codex = page.getByRole("region", { name: "Codex 配置" });
  await expect(
    codex.getByText("请在“账号与认证”中管理", { exact: true }),
  ).toBeVisible();
  await expect(
    codex.getByRole("button", { name: "登录", exact: true }),
  ).toHaveCount(0);
  await codex.getByRole("button", { name: "管理账号" }).click();
  await expect(page).toHaveURL(
    /#\/connections\/sources\/auth\?consumer=codex&view=connections&agentReturn=codex&agentSection=models$/,
  );

  await openRendererPage(page, "/agents?target=opencode&section=models");
  const opencode = page.getByRole("region", { name: "OpenCode 配置" });
  await opencode.getByRole("button", { name: "管理连接" }).click();
  await expect(page).toHaveURL(
    /#\/connections\/sources\/auth\?consumer=opencode&view=connections&agentReturn=opencode&agentSection=models$/,
  );

  const calls = await featureFixtureCalls(page);
  expect(
    calls.some(
      (call) =>
        call.command === "start_agent_auth_session" &&
        (call.payload.request as { agentId?: string }).agentId ===
          "claude-code",
    ),
  ).toBe(true);
  expect(
    calls.some(
      (call) =>
        call.command === "start_agent_auth_session" &&
        ["grokbuild", "codex", "opencode"].includes(
          (call.payload.request as { agentId?: string }).agentId ?? "",
        ),
    ),
  ).toBe(false);
  await expectNoHorizontalOverflow(page);
  await expectHealthyPage(page, health);
});
