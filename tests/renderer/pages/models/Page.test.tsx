import {
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useQueryClient, type QueryClient } from "@tanstack/react-query";
import { act, StrictMode, useState } from "react";
import { MemoryRouter } from "react-router-dom";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { ModelsPage } from "@/pages/models/Page";
import { WorkBuddyPanel } from "@/pages/models/WorkBuddyPanel";
import { QUICK_SETUP_PROVIDER_IDS } from "@/pages/models/quickSetup";
import { getAgentIcon } from "@/shared/assets/agents";
import {
  dismissUndoToast,
  getUndoToastsSnapshot,
  resetUndoToastStore,
} from "@/shared/features/change-snapshots-ui/undoToastStore";
import type { FeaturePorts } from "@/shared/features/ports";
import type { ProviderAppId } from "@/shared/features/models";
import { FeatureProvider } from "@/shared/features/provider";
import { featureKeys } from "@/shared/features/queries";
import type { AgentCatalogResult } from "@/shared/features/types";
import type { ChangeJobSnapshot } from "@/shared/features/change-plans";
import {
  WriteReceiptCommandError,
  type TargetReceipt,
  type WriteRequest,
} from "@/shared/features/write-receipts";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { TooltipProvider } from "@/shared/ui/primitives";
import {
  changeJobWire,
  changeJobWorkBuddyWire,
  changePlanUpsertWire,
  changePlanWorkBuddyWire,
  changePlanWorkBuddySubscriptionWire,
} from "../../fixtures/changePlans";
import { managedAuthOverviewFixture } from "../../fixtures/managedAuth";

const CLAUDE_PREVIEW_ID = "11111111-1111-4111-8111-111111111111";
function stubClaudePreview(ports: FeaturePorts) {
  ports.providers.previewClaudeQuickSetup = vi.fn(async () => ({
    contractVersion: 1 as const,
    previewId: CLAUDE_PREVIEW_ID,
    writeTargets: [
      {
        path: "~/.claude/settings.json",
        backupPath: "~/.claude/settings.json.fyagent.backup",
        exists: true,
      },
    ],
    preservedPaths: ["~/.claude.json"],
  }));
}

function renderPage(ports: FeaturePorts, target?: string) {
  const initialEntry = target ? `/models?target=${target}` : "/models";
  return render(
    <StrictMode>
      <MemoryRouter initialEntries={[initialEntry]}>
        <TooltipProvider delayDuration={0} skipDelayDuration={0}>
          <FeatureProvider ports={ports}>
            <ModelsPage />
          </FeatureProvider>
        </TooltipProvider>
      </MemoryRouter>
    </StrictMode>,
  );
}

async function expectSavePreview() {
  await screen.findByRole("button", { name: "应用更改" });
  expect(screen.queryByRole("dialog", { name: "保存前确认" })).toBeNull();
  const summary = within(screen.getByTestId("change-plan-three-line-summary"));
  expect(summary.getByText("影响哪些软件")).toBeVisible();
  expect(summary.getByText("将开放哪些权限")).toBeVisible();
  expect(summary.getByText("将走哪份计费来源")).toBeVisible();
  expect(screen.getByText("将修改")).toBeVisible();
  expect(screen.getByText("备份位置")).toBeVisible();
}

function succeededCodexJob(): ChangeJobSnapshot {
  return {
    ...changeJobWire,
    jobId: "job-save",
    executionId: "job-save",
    planId: changePlanUpsertWire.planId,
    idempotencyKey: changePlanUpsertWire.planId,
    targetProviderId: changePlanUpsertWire.targetProviderId,
    status: "succeeded",
    resultCode: "applied",
    revision: 5,
    eventSeq: 5,
    steps: [
      { kind: "precheck", status: "succeeded", code: "ok" },
      { kind: "snapshot", status: "succeeded", code: "ok" },
      { kind: "managed_write", status: "succeeded", code: "ok" },
      { kind: "readback", status: "succeeded", code: "ok" },
      { kind: "finalize", status: "succeeded", code: "ok" },
    ],
    resources: [
      { kind: "provider_db_current", status: "matched", code: "ok" },
      { kind: "device_current", status: "matched", code: "ok" },
      { kind: "target_definition", status: "matched", code: "ok" },
      { kind: "codex_live_projection", status: "matched", code: "ok" },
    ],
    events: [
      { sequence: 1, phase: "precheck", reasonCode: "ok", createdAt: 1 },
      { sequence: 2, phase: "snapshot", reasonCode: "ok", createdAt: 2 },
      { sequence: 3, phase: "managed_write", reasonCode: "ok", createdAt: 3 },
      { sequence: 4, phase: "readback", reasonCode: "ok", createdAt: 4 },
      { sequence: 5, phase: "finalize", reasonCode: "ok", createdAt: 5 },
    ],
    liveConfigChanged: true,
    recoveryState: "not_needed",
  };
}

function succeededWorkBuddyJob(): ChangeJobSnapshot {
  return {
    ...changeJobWorkBuddyWire,
    jobId: "job-workbuddy-save",
    executionId: "job-workbuddy-save",
    planId: changePlanWorkBuddyWire.planId,
    idempotencyKey: changePlanWorkBuddyWire.planId,
    targetProviderId: changePlanWorkBuddyWire.targetProviderId,
    status: "succeeded",
    resultCode: "applied",
    revision: 5,
    eventSeq: 5,
    steps: [
      { kind: "precheck", status: "succeeded", code: "ok" },
      { kind: "snapshot", status: "succeeded", code: "ok" },
      { kind: "managed_write", status: "succeeded", code: "ok" },
      { kind: "readback", status: "succeeded", code: "ok" },
      { kind: "finalize", status: "succeeded", code: "ok" },
    ],
    resources: [
      { kind: "work_buddy_models_config", status: "matched", code: "ok" },
      { kind: "work_buddy_backup", status: "matched", code: "ok" },
    ],
    events: [
      { sequence: 1, phase: "precheck", reasonCode: "ok", createdAt: 1 },
      { sequence: 2, phase: "snapshot", reasonCode: "ok", createdAt: 2 },
      { sequence: 3, phase: "managed_write", reasonCode: "ok", createdAt: 3 },
      { sequence: 4, phase: "readback", reasonCode: "ok", createdAt: 4 },
      { sequence: 5, phase: "finalize", reasonCode: "ok", createdAt: 5 },
    ],
    liveConfigChanged: false,
    restartRequirement: "not_required",
    recoveryState: "not_needed",
  };
}

function stubWorkBuddySavePlan(
  ports: FeaturePorts,
  job: ChangeJobSnapshot = succeededWorkBuddyJob(),
  plan = changePlanWorkBuddyWire,
) {
  ports.workbuddy.saveModels = vi.fn();
  ports.changePlans.createWorkBuddySavePlan = vi.fn(async () => ({ ...plan }));
  ports.changePlans.applyChangePlan = vi.fn(async () => ({
    kind: "admitted" as const,
    job,
  }));
  ports.changePlans.getChangeJob = vi.fn(async () => job);
}

function stubCodexSavePlan(
  ports: FeaturePorts,
  job: ChangeJobSnapshot = succeededCodexJob(),
) {
  ports.providers.applyQuickSetupWithResult = vi.fn();
  ports.changePlans.createCodexProviderUpsertPlan = vi.fn(async () => ({
    ...changePlanUpsertWire,
  }));
  ports.changePlans.applyChangePlan = vi.fn(async () => ({
    kind: "admitted" as const,
    job,
  }));
  ports.changePlans.getChangeJob = vi.fn(async () => job);
}

function catalog(): AgentCatalogResult {
  const capabilities: AgentCatalogResult["agents"][number]["capabilities"] = [
    "product.open",
    "app.detect",
    "app.launch",
    "skills.read",
    "skills.write",
    "hooks.read",
    "hooks.write",
    "models.validate",
    "models.write",
    "mcp.validate",
    "mcp.write",
  ].map((id) => ({
    id: id as AgentCatalogResult["agents"][number]["capabilities"][number]["id"],
    mode: id === "product.open" ? "direct" : "assisted",
    reasonCode:
      id === "product.open" ? "official_link_reviewed" : "vendor_ui_required",
    evidenceIds: ["p0_scope"],
  }));
  return {
    contractVersion: 6,
    reviewedAt: "2026-08-20",
    agents: [
      {
        id: "qoderwork",
        variantId: "qoderwork-cn",
        displayName: "QoderWork CN",
        description: "QoderWork CN 官方辅助设置",
        officialLinks: [
          {
            id: "product",
            label: "打开 QoderWork 官方页面",
            url: "https://qoder.com.cn/qoderwork",
          },
        ],
        capabilities,
      },
      {
        id: "trae-work",
        variantId: "trae-work-cn",
        displayName: "TRAE Work CN",
        description: "TRAE Work CN 官方辅助设置",
        officialLinks: [
          {
            id: "desktop",
            label: "非产品链接应被忽略",
            url: "https://ignored.example.test/trae",
          },
          {
            id: "product",
            label: "打开 TRAE Work CN 官方页面",
            url: "https://www.trae.cn/sem-work",
          },
        ],
        capabilities,
      },
    ],
  };
}

function workBuddyPorts(): FeaturePorts {
  const ports = createBrowserFeaturePorts();
  ports.workbuddy.getStatus = vi.fn<FeaturePorts["workbuddy"]["getStatus"]>(
    async () => ({
      path: "C:/redacted/models.json",
      backupPath: "C:/redacted/models.json.backup",
      exists: true,
      modelCount: 1,
      revision: "revision-1",
      backupExists: true,
      format: "objectRoot",
    }),
  );
  ports.workbuddy.getModelIds = vi.fn<FeaturePorts["workbuddy"]["getModelIds"]>(
    async () => ({
      ids: ["existing-model"],
      revision: "revision-1",
    }),
  );
  return ports;
}

const TEST_PROVIDER_WRITE_TARGETS = [
  {
    path: "~/.config/provider/config.json",
    backupPath: "~/.config/provider/config.json.fyagent.backup",
    exists: true,
  },
] as const;

const TEST_OPENCODE_SNAPSHOT_META = {
  path: "~/.config/opencode/opencode.json",
  backupPath: "~/.config/opencode/opencode.json.backup",
  exists: true,
} as const;

describe("Models page", () => {
  beforeEach(() => {
    resetUndoToastStore();
  });
  it("allows recovery while writes are blocked and clears only the recovered target", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    const enabled: Record<ProviderAppId, boolean> = {
      claude: true,
      codex: true,
      grokbuild: false,
    };
    let completeClaudeRestore = false;
    ports.managedAuth.getOverview = vi.fn(async () =>
      managedAuthOverviewFixture(),
    );
    ports.providers.getSummary = vi.fn<FeaturePorts["providers"]["getSummary"]>(
      async (app) => ({
        providers: {},
        currentId: "",
        writeTargets: [...TEST_PROVIDER_WRITE_TARGETS],
        live: {
          target: app,
          state: "missing",
          exists: false,
          connection: null,
        },
      }),
    );
    ports.providers.getProxyRestorePreview = vi.fn(
      async (app: ProviderAppId) => ({
        app,
        enabled: enabled[app],
        canRestore: enabled[app],
        targets: [{ path: `~/.${app}/config`, exists: true }],
      }),
    );
    ports.providers.restoreManagedProxy = vi.fn(async (app: ProviderAppId) => {
      if (app !== "claude" || !completeClaudeRestore)
        throw new Error("Restore state unknown");
      enabled[app] = false;
    });
    const confirmRestore = async (label: string) => {
      const trigger = await screen.findByRole("button", {
        name: `退出 ${label} 代理并恢复配置`,
      });
      await waitFor(() => expect(trigger).toBeEnabled());
      await user.click(trigger);
      const dialog = await screen.findByRole("dialog", {
        name: `退出 ${label} 代理`,
      });
      await user.click(
        within(dialog).getByRole("button", { name: "确认退出并恢复" }),
      );
    };
    renderPage(ports, "claude");
    await confirmRestore("Claude Code");
    expect(
      await screen.findByRole("button", { name: "暂时无法确认当前设置" }),
    ).toBeDisabled();
    await user.click(screen.getByTestId("model-target-codex"));
    await confirmRestore("Codex");
    expect(
      await screen.findByRole("button", { name: "暂时无法确认当前设置" }),
    ).toBeDisabled();
    await user.click(screen.getByTestId("model-target-claude"));
    expect(
      screen.getByRole("button", { name: "暂时无法确认当前设置" }),
    ).toBeDisabled();
    completeClaudeRestore = true;
    await confirmRestore("Claude Code");
    await screen.findByText(/已退出 Claude Code 代理并校验恢复后的配置/);
    expect(
      screen.queryByRole("button", { name: "暂时无法确认当前设置" }),
    ).toBeNull();
    expect(screen.getByLabelText("API Key")).toBeEnabled();
    await user.click(screen.getByTestId("model-target-codex"));
    expect(
      screen.getByRole("button", { name: "暂时无法确认当前设置" }),
    ).toBeDisabled();
    expect(enabled.codex).toBe(true);
    expect(ports.providers.restoreManagedProxy).toHaveBeenCalledTimes(3);
  });

  it("unblocks a completed restore by readback without repeating the mutation", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    let enabled = true;
    let failSummary = false;
    ports.managedAuth.getOverview = vi.fn(async () =>
      managedAuthOverviewFixture(),
    );
    ports.providers.getSummary = vi.fn<FeaturePorts["providers"]["getSummary"]>(
      async (app) => {
        if (failSummary) throw new Error("Readback unavailable");
        return {
          providers: {},
          currentId: "",
          writeTargets: [...TEST_PROVIDER_WRITE_TARGETS],
          live: {
            target: app,
            state: "missing" as const,
            exists: false as const,
            connection: null,
          },
        };
      },
    );
    ports.providers.getProxyRestorePreview = vi.fn(
      async (app: ProviderAppId) => ({
        app,
        enabled,
        canRestore: enabled,
        targets: [{ path: "~/.claude/settings.json", exists: true }],
      }),
    );
    ports.providers.restoreManagedProxy = vi.fn(async () => {
      enabled = false;
      failSummary = true;
    });
    renderPage(ports, "claude");
    const trigger = await screen.findByRole("button", {
      name: "退出 Claude Code 代理并恢复配置",
    });
    await waitFor(() => expect(trigger).toBeEnabled());
    await user.click(trigger);
    await user.click(
      within(await screen.findByRole("dialog")).getByRole("button", {
        name: "确认退出并恢复",
      }),
    );
    expect(
      await screen.findByRole("button", { name: "暂时无法确认当前设置" }),
    ).toBeDisabled();
    failSummary = false;
    const recheck = screen.getByRole("button", {
      name: "重新检查恢复状态",
    });
    await waitFor(() => expect(recheck).toBeEnabled());
    await user.click(recheck);
    await screen.findByText(/已退出 Claude Code 代理并校验恢复后的配置/);
    expect(
      screen.queryByRole("button", { name: "暂时无法确认当前设置" }),
    ).toBeNull();
    expect(screen.getByLabelText("API Key")).toBeEnabled();
    expect(ports.providers.restoreManagedProxy).toHaveBeenCalledOnce();
  });

  const enableExperimentalSubscriptions = (
    ports: ReturnType<typeof createBrowserFeaturePorts>,
  ) => {
    const snapshot = {
      visible: true,
      riskVersion: "2026-04-v1",
      capabilities: (
        ["claude", "codex", "grokbuild", "opencode", "workbuddy"] as const
      ).flatMap((target) => [
        {
          provider: "openai" as const,
          target,
          policy: "opt_in_with_consent" as const,
        },
        {
          provider: "xai" as const,
          target,
          policy: "opt_in_with_consent" as const,
        },
      ]),
    };
    ports.experimentalSubscriptions.get = vi.fn(async () => snapshot);
    ports.experimentalSubscriptions.setVisible = vi.fn(async (visible) => ({
      ...snapshot,
      visible,
    }));
    ports.experimentalSubscriptions.accept = vi.fn(async (request) => ({
      consentId: "55555555-5555-4555-8555-555555555555",
      riskVersion: request.riskVersion,
    }));
  };

  const confirmExperimentalRiskGate = async () => {
    fireEvent.click(
      await screen.findByRole("button", { name: "了解风险并继续" }),
    );
    const dialog = await screen.findByRole("dialog", {
      name: "实验性订阅 · 风险确认",
    });
    fireEvent.click(within(dialog).getByRole("checkbox"));
    fireEvent.click(
      within(dialog).getByRole("button", { name: "确认风险并继续" }),
    );
    await waitFor(() =>
      expect(
        screen.queryByRole("dialog", { name: "实验性订阅 · 风险确认" }),
      ).toBeNull(),
    );
  };

  const eligibleManagedAuthOverview = () => {
    const overview = managedAuthOverviewFixture();
    overview.accounts = overview.accounts.map((account, index) => ({
      ...account,
      proxyReady: true,
      billingIdentity: {
        workspaceLabel: index === 0 ? "1000aaaa" : "2000bbbb",
        memberTag: account.accountId.slice(-8),
      },
    }));
    return overview;
  };

  it("keeps an unconfirmed OpenCode subscription blocked across target changes", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    enableExperimentalSubscriptions(ports);
    ports.managedAuth.getOverview = vi.fn(async () =>
      eligibleManagedAuthOverview(),
    );
    ports.opencodeModels.getSnapshot = vi.fn(async () => ({
      providers: [],
      revision: "revision-1",
      ...TEST_OPENCODE_SNAPSHOT_META,
    }));
    let rejectBind: (reason: unknown) => void = () => {
      throw new Error("binding not started");
    };
    ports.opencodeModels.bindManagedProxy = vi.fn(
      () =>
        new Promise<never>((_resolve, reject) => {
          rejectBind = reject;
        }),
    );
    ports.opencodeModels.saveModels = vi.fn();
    renderPage(ports, "opencode");
    await user.click(
      within(
        await screen.findByRole("region", { name: "账号订阅设置" }),
      ).getByRole("button", { name: "展开设置" }),
    );
    await user.click(
      await screen.findByRole("radio", {
        name: /ChatGPT · Personal（p•••@example\.com） · 工作区标识 1000aaaa · 成员标识 11111111/,
      }),
    );
    await confirmExperimentalRiskGate();
    await user.type(
      screen.getByLabelText("订阅模型 ID"),
      "chatgpt-fixture-model",
    );
    await user.click(screen.getByRole("button", { name: "应用到 OpenCode" }));
    await waitFor(() =>
      expect(ports.opencodeModels.bindManagedProxy).toHaveBeenCalledOnce(),
    );
    await user.click(screen.getByTestId("model-target-qoderwork"));
    rejectBind({ code: "rollback_partial_state_unknown" });
    await waitFor(() =>
      expect(ports.managedAuth.getOverview).toHaveBeenCalled(),
    );
    await user.click(screen.getByTestId("model-target-opencode"));
    expect(
      await screen.findByText(/当前设置状态待核对，已暂停修改/),
    ).toBeVisible();
    expect(screen.getByRole("button", { name: "保存并应用" })).toBeDisabled();
    await user.click(
      within(screen.getByRole("region", { name: "账号订阅设置" })).getByRole(
        "button",
        { name: "展开设置" },
      ),
    );
    expect(
      screen.getByRole("button", { name: "应用到 OpenCode" }),
    ).toBeDisabled();
    expect(ports.opencodeModels.saveModels).not.toHaveBeenCalled();
  });

  it("keeps Grok subscription selections isolated when switching provider targets", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    enableExperimentalSubscriptions(ports);
    ports.managedAuth.getOverview = vi.fn(async () =>
      eligibleManagedAuthOverview(),
    );
    ports.providers.fetchXaiManagedModels = vi.fn(async () => ({
      models: ["grok-selected-fixture"],
      truncated: false,
    }));
    ports.providers.getSummary = vi.fn(async () => ({
      providers: {},
      currentId: "",
      writeTargets: [...TEST_PROVIDER_WRITE_TARGETS],
    }));
    renderPage(ports, "claude");
    await user.click(
      within(
        await screen.findByRole("region", { name: "账号订阅设置" }),
      ).getByRole("button", { name: "展开设置" }),
    );
    await user.click(
      await screen.findByRole("radio", {
        name: /xAI 设备码 · x•••@example\.com · 账号标识 2000bbbb · 成员标识 22222222/,
      }),
    );
    await confirmExperimentalRiskGate();
    await user.click(
      await screen.findByRole("button", { name: "grok-selected-fixture" }),
    );
    expect(
      screen.getByRole("button", { name: "应用到 Claude Code" }),
    ).toBeEnabled();
    await user.click(screen.getByTestId("model-target-codex"));
    await user.click(
      within(
        await screen.findByRole("region", { name: "账号订阅设置" }),
      ).getByRole("button", { name: "展开设置" }),
    );
    expect(
      await screen.findByRole("radio", {
        name: /xAI 设备码 · x•••@example\.com · 账号标识 2000bbbb · 成员标识 22222222/,
      }),
    ).not.toBeChecked();
    expect(
      screen.getByRole("button", { name: "保存 Codex 订阅配置" }),
    ).toBeDisabled();
    expect(
      screen.queryByText("已选模型：grok-selected-fixture"),
    ).not.toBeInTheDocument();
  });

  it("renders the exact selector order, local decorative icons, and Claude Code default", async () => {
    const ports = createBrowserFeaturePorts();
    renderPage(ports);

    const selector = screen.getByRole("complementary", {
      name: "模型配置目标",
    });
    const buttons = within(selector).getAllByRole("button");
    expect(buttons.map((button) => button.textContent)).toEqual([
      "WorkBuddy",
      "Codex",
      "Claude Code",
      "OpenCode",
      "Oh My Pi (omp)",
      "Grok Build",
      "QoderWork CN仅支持官方模型",
    ]);
    expect(screen.getByTestId("model-target-qoderwork")).toHaveAttribute(
      "data-muted",
      "true",
    );
    expect(screen.queryByTestId("model-target-trae")).not.toBeInTheDocument();

    const expectedIcons = [
      getAgentIcon("workbuddy"),
      getAgentIcon("codex"),
      getAgentIcon("claude-code"),
      getAgentIcon("opencode"),
      getAgentIcon("omp"),
      getAgentIcon("grokbuild"),
      getAgentIcon("qoderwork"),
    ];
    buttons.forEach((button, index) => {
      const icon = button.querySelector("img");
      expect(icon).toHaveAttribute("src", expectedIcons[index]);
      expect(icon).toHaveAttribute("alt", "");
      expect(icon).toHaveAttribute("aria-hidden", "true");
      expect(button.querySelector('[data-size="list"]')).toBeInTheDocument();
    });
    expect(screen.getByTestId("model-target-claude")).toHaveAttribute(
      "aria-current",
      "true",
    );
    await act(() => vi.dynamicImportSettled());
    expect(
      await screen.findByRole("region", { name: "Claude Code 模型配置" }),
    ).toBeVisible();

    fireEvent.click(screen.getByTestId("model-target-qoderwork"));
    expect(screen.getByTestId("model-target-qoderwork")).toHaveAttribute(
      "aria-current",
      "true",
    );
    await act(() => vi.dynamicImportSettled());
    const qoderRegion = await screen.findByRole("region", {
      name: "QoderWork CN 模型设置",
    });
    expect(qoderRegion).toBeVisible();
    expect(qoderRegion.querySelector(".fy-control-badge")).toBeNull();
    expect(qoderRegion.querySelector(".fy-control-button-primary")).toBeNull();
    expect(
      qoderRegion.querySelector(".fy-models-config-heading"),
    ).not.toBeNull();
    expect(qoderRegion.querySelector(".fy-models-commit-heading")).toBeNull();
    expect(qoderRegion.querySelector(".fy-models-existing")).toBeNull();
    expect(qoderRegion).toHaveTextContent("官方不支持第三方模型配置");
  });

  it("does not expose official settings buttons on QoderWork or TRAE model details", async () => {
    const ports = createBrowserFeaturePorts();
    ports.catalog.get = vi.fn(async () => catalog());
    renderPage(ports, "qoderwork");

    const qoderRegion = await screen.findByRole("region", {
      name: "QoderWork CN 模型设置",
    });
    expect(qoderRegion).toHaveTextContent("官方不支持第三方模型配置");
    expect(
      screen.queryByRole("button", { name: "管理 MCP" }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "测试连通" }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "打开官方设置" }),
    ).not.toBeInTheDocument();
    expect(
      screen
        .getByRole("region", { name: "QoderWork CN 模型设置" })
        .querySelector(".fy-control-badge"),
    ).toBeNull();

    const view = renderPage(ports, "trae");
    expect(
      await screen.findByRole("region", { name: "TRAE Work CN 模型设置" }),
    ).toBeVisible();
    expect(
      screen.queryByRole("button", { name: "打开 TRAE 官方模型设置" }),
    ).not.toBeInTheDocument();
    view.unmount();
  });

  it("shows TRAE guidance and observed IDs without fetch or save controls", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.catalog.get = vi.fn(async () => catalog());
    ports.traeWork.getModelIds = vi.fn(async () => ({
      modelIds: ["custom-a"],
      revision: "revision-1",
      truncated: false,
    }));
    renderPage(ports, "trae");

    expect(
      await screen.findByRole("region", { name: "TRAE Work CN 模型设置" }),
    ).toBeVisible();
    expect(
      screen.getByText(
        "自定义模型需在 TRAE Work CN 中添加。FyAgent 不会写入其本地模型配置。",
      ),
    ).toBeVisible();
    expect(
      screen.getAllByText(
        "自定义模型需在 TRAE Work CN 中添加。FyAgent 不会写入其本地模型配置。",
      ),
    ).toHaveLength(1);
    expect(screen.queryByLabelText("服务地址")).not.toBeInTheDocument();
    expect(screen.queryByLabelText("API Key")).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "拉取模型" }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "测试连通" }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "保存并应用" }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("checkbox", { name: "允许本机地址" }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("checkbox", { name: "允许私有网络地址" }),
    ).not.toBeInTheDocument();
    expect(screen.queryByText("不使用 API Key")).not.toBeInTheDocument();
    expect(screen.queryByText("TRAE 模型配置已保存")).not.toBeInTheDocument();
    expect(screen.queryByText("请回 TRAE 保存")).not.toBeInTheDocument();

    await user.click(
      screen.getByRole("button", { name: /TRAE 当前第三方模型 ID/ }),
    );
    expect(await screen.findByText("custom-a")).toBeVisible();
    expect(ports.traeWork.getModelIds).toHaveBeenCalled();
    expect("fetchModels" in ports.traeWork).toBe(false);
    expect("saveModels" in ports.traeWork).toBe(false);
  });

  it("shows builtin OpenCode model IDs without offering writes", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.opencodeModels.getSnapshot = vi.fn(async () => ({
      providers: [
        {
          id: "builtin",
          name: "Builtin",
          modelIds: ["builtin-model"],
          editable: false,
        },
      ],
      revision: "builtin-revision",
      ...TEST_OPENCODE_SNAPSHOT_META,
    }));
    ports.opencodeModels.saveModels = vi.fn(async () => ({
      state: "saved" as const,
      revision: "r2",
      modelCount: 1,
      createdEntries: 1,
      updatedEntries: 0,
    }));
    renderPage(ports, "opencode");
    expect(
      await screen.findByText(/当前供应商使用内置或尚未支持的配置格式/),
    ).toBeVisible();
    expect(screen.getByRole("button", { name: "保存并应用" })).toBeDisabled();
    await user.click(
      screen.getByRole("button", { name: /当前已有的第三方模型 ID/ }),
    );
    expect(await screen.findByText("builtin-model")).toBeVisible();
    expect(
      screen.getByRole("button", { name: /移除模型 builtin-model/ }),
    ).toBeDisabled();
    expect(
      screen.queryByRole("textbox", { name: "服务地址" }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "拉取模型" }),
    ).not.toBeInTheDocument();
    expect(ports.opencodeModels.saveModels).not.toHaveBeenCalled();
    await user.selectOptions(screen.getByLabelText("供应商"), "new");
    await user.type(screen.getByLabelText("供应商名称"), "New Gateway");
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://fixture.invalid/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "fixture-key");
    await user.type(screen.getByLabelText("自定义模型 ID"), "new-model");
    await user.click(screen.getByRole("button", { name: "填入" }));
    await user.click(screen.getByRole("button", { name: "保存并应用" }));
    await waitFor(() =>
      expect(ports.opencodeModels.saveModels).toHaveBeenCalledWith(
        expect.objectContaining({
          providerId: null,
          providerName: "New Gateway",
          selectedModelIds: ["new-model"],
        }),
        expect.objectContaining({
          operationId: expect.any(String),
          requestDigest: expect.any(String),
          targetId: "opencode",
          expectedRevision: "builtin-revision",
        }),
      ),
    );
  });

  it("selects the editable OpenCode provider by exact id in a mixed configuration", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    let currentRevision = "r1";
    ports.opencodeModels.getSnapshot = vi.fn(async () => ({
      providers: [
        {
          id: "builtin",
          name: "Builtin",
          modelIds: ["native-model"],
          editable: false,
        },
        {
          id: "custom-exact-id",
          name: "Gateway",
          modelIds: ["custom-model"],
          editable: true,
        },
      ],
      revision: currentRevision,
      ...TEST_OPENCODE_SNAPSHOT_META,
    }));
    ports.opencodeModels.saveModels = vi.fn(async () => {
      currentRevision = "r2";
      return {
        state: "saved" as const,
        revision: "r2",
        modelCount: 2,
        createdEntries: 1,
        updatedEntries: 0,
      };
    });
    renderPage(ports, "opencode");
    await waitFor(() =>
      expect(screen.getByLabelText("供应商")).toHaveValue(
        "existing:custom-exact-id",
      ),
    );
    expect(screen.getByText(/只读供应商：Builtin/)).toBeVisible();
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://fixture.invalid/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "fixture-key");
    await user.type(screen.getByLabelText("自定义模型 ID"), "new-model");
    await user.click(screen.getByRole("button", { name: "填入" }));
    await user.selectOptions(screen.getByLabelText("供应商"), "new");
    await user.click(await screen.findByRole("button", { name: "继续编辑" }));
    expect(screen.getByLabelText("供应商")).toHaveValue(
      "existing:custom-exact-id",
    );
    expect(screen.getByLabelText("API Key")).toHaveValue("fixture-key");
    await user.click(screen.getByRole("button", { name: "保存并应用" }));
    await waitFor(() =>
      expect(ports.opencodeModels.saveModels).toHaveBeenCalledWith(
        expect.objectContaining({
          providerId: "custom-exact-id",
          providerName: "Gateway",
        }),
        expect.objectContaining({
          operationId: expect.any(String),
          requestDigest: expect.any(String),
          targetId: "opencode",
          expectedRevision: "r1",
        }),
      ),
    );
    await user.selectOptions(
      screen.getByLabelText("供应商"),
      "existing:builtin",
    );
    expect(
      await screen.findByText(/当前供应商使用内置或尚未支持的配置格式/),
    ).toBeVisible();
    expect(screen.getByRole("button", { name: "保存并应用" })).toBeDisabled();
  });

  it("fetches OpenCode models without clearing the key, then saves natively and clears it", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    const secret = "OPENCODE-UI-SECRET-SENTINEL-814";
    let openCodeRevision = "revision-1";
    ports.opencodeModels.getSnapshot = vi.fn(async () => ({
      providers: [],
      revision: openCodeRevision,
      ...TEST_OPENCODE_SNAPSHOT_META,
    }));
    ports.opencodeModels.fetchProviderModels = vi.fn(async () => ({
      models: [{ id: "gpt-4o", ownedBy: "openai" }],
      truncated: false,
    }));
    ports.opencodeModels.saveModels = vi.fn(async () => {
      openCodeRevision = "revision-2";
      return {
        state: "saved" as const,
        revision: "revision-2",
        modelCount: 1,
        createdEntries: 1,
        updatedEntries: 0,
      };
    });
    localStorage.clear();
    sessionStorage.clear();
    renderPage(ports, "opencode");

    await user.type(await screen.findByLabelText("供应商名称"), "Gateway");
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://gateway.example.test/v1",
    );
    await user.type(screen.getByLabelText("API Key"), secret);
    await user.click(screen.getByRole("button", { name: "拉取模型" }));
    await waitFor(() =>
      expect(ports.opencodeModels.fetchProviderModels).toHaveBeenCalledWith({
        baseUrl: "https://gateway.example.test/v1",
        apiKey: secret,
        allowNoApiKey: false,
      }),
    );
    expect(screen.getByLabelText("API Key")).toHaveValue(secret);
    expect(await screen.findByText("gpt-4o")).toBeVisible();
    await user.click(
      within(screen.getByRole("region", { name: "可添加的模型 ID" })).getByRole(
        "button",
        { name: "gpt-4o" },
      ),
    );
    await user.click(screen.getByRole("button", { name: "保存并应用" }));
    await waitFor(() =>
      expect(ports.opencodeModels.saveModels).toHaveBeenCalledWith(
        {
          providerId: null,
          providerName: "Gateway",
          baseUrl: "https://gateway.example.test/v1",
          apiKey: secret,
          selectedModelIds: ["gpt-4o"],
          removedModelIds: [],
          expectedRevision: "revision-1",
        },
        expect.objectContaining({
          operationId: expect.any(String),
          requestDigest: expect.any(String),
          targetId: "opencode",
          expectedRevision: "revision-1",
        }),
      ),
    );
    expect(await screen.findByText("OpenCode 模型配置已保存")).toBeVisible();
    expect(screen.getByLabelText("API Key")).toHaveValue("");
    const openCodeHeader = screen
      .getByRole("heading", { name: "OpenCode" })
      .closest("header");
    expect(openCodeHeader).not.toBeNull();
    expect(
      within(openCodeHeader as HTMLElement).queryByText("待保存"),
    ).not.toBeInTheDocument();
    expect(document.body.innerHTML).not.toContain(secret);
    expect(JSON.stringify(localStorage)).not.toContain(secret);
    expect(JSON.stringify(sessionStorage)).not.toContain(secret);
  });

  it("fetches Claude models as chips with local icons then saves the selected id", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    const secret = "CLAUDE-UI-SECRET-SENTINEL-814";
    let claudeCurrentId = "";
    ports.providers.getSummary = vi.fn(async () => ({
      providers: claudeCurrentId
        ? {
            [claudeCurrentId]: {
              id: claudeCurrentId,
              name: "Fixture",
              connection: {
                baseUrl: "https://claude.example.test/v1",
                modelId: "claude-sonnet-4",
                protocol: "anthropic" as const,
              },
            },
          }
        : {},
      currentId: claudeCurrentId,
      writeTargets: [...TEST_PROVIDER_WRITE_TARGETS],
    }));
    ports.providers.fetchModels = vi.fn(async () => [
      { id: "claude-sonnet-4", ownedBy: "anthropic" },
    ]);
    stubClaudePreview(ports);
    ports.providers.applyQuickSetupWithResult = vi.fn();
    ports.providers.applyClaudeQuickSetupPreview = vi.fn(async () => {
      claudeCurrentId = QUICK_SETUP_PROVIDER_IDS.claude;
      return {
        contractVersion: 1 as const,
        overall: "applied" as const,
        providerState: "applied" as const,
        files: [
          { target: "claude_settings" as const, state: "applied" as const },
          { target: "claude_mcp" as const, state: "unchanged" as const },
        ],
      };
    });
    renderPage(ports, "claude");

    await screen.findByRole("heading", { name: "Claude Code" });
    await user.clear(screen.getByLabelText("配置名称"));
    await user.type(screen.getByLabelText("配置名称"), "Claude Gateway");
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://claude.example.test/v1",
    );
    await user.type(screen.getByLabelText("API Key"), secret);
    await user.click(screen.getByRole("button", { name: "拉取模型" }));
    expect(await screen.findByText("claude-sonnet-4")).toBeVisible();
    const chipIcon = screen
      .getByText("claude-sonnet-4")
      .closest("li")
      ?.querySelector("img");
    expect(chipIcon).toHaveAttribute(
      "src",
      expect.stringMatching(/\/src\/shared\/assets\/models\//),
    );
    expect(chipIcon?.getAttribute("src") ?? "").not.toMatch(/^https?:/i);
    await user.click(screen.getByRole("button", { name: "claude-sonnet-4" }));
    await user.click(
      screen.getByRole("button", { name: "保存并设为当前配置" }),
    );
    await waitFor(() =>
      expect(ports.providers.previewClaudeQuickSetup).toHaveBeenCalledWith(
        expect.objectContaining({
          name: "Claude Gateway",
          baseUrl: "https://claude.example.test/v1",
          apiKey: secret,
          modelId: "claude-sonnet-4",
        }),
      ),
    );
    expect(ports.providers.applyClaudeQuickSetupPreview).toHaveBeenCalledWith({
      previewId: CLAUDE_PREVIEW_ID,
    });
    expect(ports.providers.applyQuickSetupWithResult).not.toHaveBeenCalled();
    await waitFor(() =>
      expect(screen.getByLabelText("API Key")).toHaveValue(""),
    );
    expect(document.body.innerHTML).not.toContain(secret);
  });

  it.each([
    ["codex", "codex_provider_upsert_and_switch"],
    ["workbuddy", "workbuddy_models_save"],
  ])(
    "opens only %s save history and preserves an unsaved local draft",
    async (target, operation) => {
      const user = userEvent.setup();
      const ports =
        target === "workbuddy" ? workBuddyPorts() : createBrowserFeaturePorts();
      ports.experimentalSubscriptions.get = vi.fn(async () => ({
        visible: false,
        riskVersion: "v1",
        capabilities: [],
      }));
      ports.workbuddy.getSubscriptionSource = vi.fn();
      ports.managedAuth.getOverview = vi.fn();
      ports.changePlans.readChangePlanReceipts = vi.fn(async () => ({
        items: [],
        nextBeforePlanId: null,
      }));
      ports.changePlans.applyChangePlan = vi.fn();
      renderPage(ports, target);
      const field = await screen.findByLabelText("API Key");
      await user.type(field, "local-draft");
      expect(ports.changePlans.readChangePlanReceipts).not.toHaveBeenCalled();
      await user.click(screen.getByRole("button", { name: "查看保存记录" }));
      expect(await screen.findByText(/暂无受理记录/)).toBeVisible();
      expect(
        ports.changePlans.readChangePlanReceipts,
      ).toHaveBeenCalledExactlyOnceWith({ operation });
      if (target === "workbuddy") {
        await user.click(screen.getByRole("button", { name: "查看订阅记录" }));
        expect(
          ports.changePlans.readChangePlanReceipts,
        ).toHaveBeenLastCalledWith({
          operation: "workbuddy_subscription_save",
        });
        expect(ports.workbuddy.getSubscriptionSource).not.toHaveBeenCalled();
        expect(ports.managedAuth.getOverview).not.toHaveBeenCalled();
      }
      await user.keyboard("{Escape}");
      expect(field).toHaveValue("local-draft");
      expect(ports.changePlans.applyChangePlan).not.toHaveBeenCalled();
    },
  );

  it("关闭实验功能不显示 WorkBuddy 订阅入口，也不读取任何订阅账号或绑定", async () => {
    const ports = workBuddyPorts();
    ports.experimentalSubscriptions.get = vi.fn(async () => ({
      visible: false,
      riskVersion: "v1",
      capabilities: [],
    }));
    ports.workbuddy.getSubscriptionSource = vi.fn();
    ports.managedAuth.getOverview = vi.fn();
    ports.providers.fetchXaiManagedModels = vi.fn();
    renderPage(ports, "workbuddy");
    await screen.findByText("已有第三方模型数量");
    expect(
      screen.queryByRole("button", { name: "账号订阅" }),
    ).not.toBeInTheDocument();
    expect(screen.getByLabelText("API Key")).toBeVisible();
    expect(ports.workbuddy.getSubscriptionSource).not.toHaveBeenCalled();
    expect(ports.managedAuth.getOverview).not.toHaveBeenCalled();
    expect(ports.providers.fetchXaiManagedModels).not.toHaveBeenCalled();
  });

  describe("change plan write ownership", () => {
    function setupPlan(target: "workbuddy" | "codex") {
      const ports = workBuddyPorts();
      if (target === "codex") {
        ports.providers.getSummary = vi.fn(async () => ({
          providers: {},
          currentId: "",
          writeTargets: [...TEST_PROVIDER_WRITE_TARGETS],
        }));
        stubCodexSavePlan(ports);
      } else {
        enableExperimentalSubscriptions(ports);
        stubWorkBuddySavePlan(ports);
      }
      return ports;
    }

    async function preview(ports: FeaturePorts, target: "workbuddy" | "codex") {
      renderPage(ports, target);
      if (target === "codex") await screen.findByTestId("provider-status");
      else await screen.findByText("已有第三方模型数量");
      fireEvent.change(screen.getByLabelText("服务地址"), {
        target: { value: "https://gateway.example/v1" },
      });
      fireEvent.change(screen.getByLabelText("API Key"), {
        target: { value: "synthetic-key" },
      });
      fireEvent.change(
        screen.getByLabelText(target === "codex" ? "模型 ID" : "自定义模型 ID"),
        { target: { value: "model-a" } },
      );
      fireEvent.click(
        screen.getByRole("button", {
          name: target === "codex" ? "保存并设为当前配置" : "保存并应用",
        }),
      );
      return await screen.findByRole("button", { name: "应用更改" });
    }

    async function switchBack(target: "workbuddy" | "codex") {
      fireEvent.click(screen.getByTestId("model-target-claude"));
      await screen.findByRole("heading", { name: "Claude Code" });
      fireEvent.click(screen.getByTestId(`model-target-${target}`));
      if (target === "codex") await screen.findByTestId("provider-status");
      else await screen.findByText("已有第三方模型数量");
    }

    function expectBlocked(target: "workbuddy" | "codex") {
      if (target === "codex") {
        expect(
          screen.getByRole("button", { name: "暂时无法确认当前设置" }),
        ).toBeDisabled();
      } else {
        expect(
          screen.getByRole("button", { name: "保存并应用" }),
        ).toBeDisabled();
        expect(screen.getByRole("button", { name: "账号订阅" })).toBeDisabled();
        fireEvent.click(
          screen.getByRole("heading", { name: "当前已有的第三方模型 ID" }),
        );
        expect(
          screen.getByRole("button", { name: "移除模型 existing-model" }),
        ).toBeDisabled();
      }
    }

    it.each([
      ["启用内置生图扩展", "imageExtension"],
      ["启用 WebSocket 传输", "websockets"],
    ])("invalidates the preview after editing %s", async (label, feature) => {
      const ports = setupPlan("codex");
      const old = await preview(ports, "codex");
      fireEvent.click(screen.getByRole("checkbox", { name: label }));
      expect(old).not.toBeInTheDocument();
      expect(ports.changePlans.applyChangePlan).not.toHaveBeenCalled();
      fireEvent.click(
        screen.getByRole("button", { name: "保存并设为当前配置" }),
      );
      await screen.findByRole("button", { name: "应用更改" });
      expect(
        ports.changePlans.createCodexProviderUpsertPlan,
      ).toHaveBeenLastCalledWith(
        expect.objectContaining({
          codexFeatures: expect.objectContaining({ [feature]: true }),
        }),
      );
    });

    it.each(["idle", "moved"] as const)(
      "keeps one Codex interruption result and respects %s focus after readback",
      async (focus) => {
        const ports = setupPlan("codex");
        const job: ChangeJobSnapshot = {
          ...changeJobWire,
          targetProviderId: changePlanUpsertWire.targetProviderId,
          status: "failed",
          resultCode: "interrupted_before_write",
          recoveryState: "not_needed",
          steps: changeJobWire.steps.map((step) =>
            step.kind === "managed_write" || step.kind === "readback"
              ? { ...step, status: "skipped", code: "interrupted_before_write" }
              : { ...step, status: "succeeded" },
          ),
        };
        stubCodexSavePlan(ports, job);
        let release!: () => void;
        const gate = new Promise<void>((resolve) => {
          release = resolve;
        });
        vi.mocked(ports.changePlans.getChangeJob).mockImplementationOnce(
          async () => {
            await gate;
            return job;
          },
        );
        const confirm = await preview(ports, "codex");
        const header = screen
          .getByRole("heading", { name: "确认配置更改" })
          .closest("header")!;
        const reveal = vi.fn();
        header.scrollIntoView = reveal;
        confirm.focus();
        fireEvent.click(confirm);
        await waitFor(() =>
          expect(ports.changePlans.getChangeJob).toHaveBeenCalledOnce(),
        );
        const other = screen.getByTestId("model-target-claude");
        if (focus === "moved") other.focus();
        await act(async () => release());
        const title = await screen.findByRole("heading", {
          name: "本次未写入配置",
        });
        expect.soft(screen.queryByText("未能保存设置")).toBeNull();
        expect.soft(screen.queryByText("请检查输入后重试。")).toBeNull();
        expect(focus === "idle" ? title : other).toHaveFocus();
        expect(reveal).toHaveBeenCalledTimes(focus === "idle" ? 1 : 0);
        expect(title).toHaveAccessibleDescription(
          /核对当前配置.*重新预览并确认/,
        );
        expect(screen.getByLabelText("模型 ID")).toHaveValue("model-a");
        expect(screen.getByLabelText("API Key")).toHaveValue("synthetic-key");
        expect(ports.changePlans.applyChangePlan).toHaveBeenCalledOnce();
        expect(
          ports.changePlans.createCodexProviderUpsertPlan,
        ).toHaveBeenCalledOnce();
        expect(screen.queryByRole("button", { name: "应用更改" })).toBeNull();
      },
    );

    it.each(["apply", "read", "running"])(
      "prevents Codex draft edits from unlocking a pending %s",
      async (stage) => {
        const ports = setupPlan("codex");
        const running = {
          ...succeededCodexJob(),
          status: "running" as const,
          resultCode: "running" as const,
        };
        stubCodexSavePlan(ports, running);
        let release!: () => void;
        const gate = new Promise<void>((resolve) => {
          release = resolve;
        });
        if (stage === "apply")
          vi.mocked(ports.changePlans.applyChangePlan).mockImplementationOnce(
            async () => {
              await gate;
              return { kind: "admitted", job: running };
            },
          );
        if (stage === "read")
          vi.mocked(ports.changePlans.getChangeJob).mockImplementationOnce(
            async () => {
              await gate;
              return running;
            },
          );
        const confirm = await preview(ports, "codex");
        await act(async () => {
          fireEvent.click(confirm);
        });
        try {
          for (const label of [
            "配置名称",
            "服务地址",
            "API Key",
            "模型 ID",
            "启用内置生图扩展",
            "启用 WebSocket 传输",
          ]) {
            expect(screen.getByLabelText(label)).toBeDisabled();
          }
          expect(
            screen.getByRole("button", { name: "保存并设为当前配置" }),
          ).toBeDisabled();
          expect(ports.changePlans.applyChangePlan).toHaveBeenCalledOnce();
        } finally {
          await act(async () => release());
        }
      },
    );

    it("never submits a second Codex plan after an edit while the first reply is missing", async () => {
      const user = userEvent.setup();
      const ports = setupPlan("codex");
      let release!: () => void;
      const gate = new Promise<void>((resolve) => {
        release = resolve;
      });
      vi.mocked(ports.changePlans.applyChangePlan).mockImplementationOnce(
        async () => {
          await gate;
          throw new Error("disconnected");
        },
      );
      const confirm = await preview(ports, "codex");
      vi.mocked(
        ports.changePlans.createCodexProviderUpsertPlan,
      ).mockResolvedValueOnce({
        ...changePlanUpsertWire,
        planId: "different-plan",
      });
      await user.click(confirm);
      await user.type(screen.getByLabelText("模型 ID"), "x");
      await user.click(
        screen.getByRole("button", { name: "保存并设为当前配置" }),
      );
      const next = screen.queryByRole("button", { name: "应用更改" });
      if (next) await user.click(next);
      await act(async () => release());
      expect(
        vi
          .mocked(ports.changePlans.applyChangePlan)
          .mock.calls.map(([input]) => input.planId),
      ).toEqual([changePlanUpsertWire.planId]);
      expect(
        ports.changePlans.createCodexProviderUpsertPlan,
      ).toHaveBeenCalledOnce();
    });

    it.each(["workbuddy", "codex"] as const)(
      "holds %s through target remount before the reply and after disconnect",
      async (target) => {
        const ports = setupPlan(target);
        let release!: () => void;
        const gate = new Promise<void>((resolve) => {
          release = resolve;
        });
        vi.mocked(ports.changePlans.applyChangePlan).mockImplementationOnce(
          async () => {
            await gate;
            throw new Error("disconnected");
          },
        );
        const confirm = await preview(ports, target);
        fireEvent.click(confirm);
        await switchBack(target);
        try {
          expect(
            screen.getByRole("button", {
              name: target === "codex" ? "暂时无法确认当前设置" : "保存并应用",
            }),
          ).toBeDisabled();
        } finally {
          await act(async () => release());
        }
        expectBlocked(target);
        expect(ports.changePlans.applyChangePlan).toHaveBeenCalledOnce();
      },
    );

    it.each(["workbuddy", "codex"] as const)(
      "allows other targets and releases %s after an explicit rejection",
      async (target) => {
        const ports = setupPlan(target);
        let release!: () => void;
        const gate = new Promise<void>((resolve) => {
          release = resolve;
        });
        vi.mocked(ports.changePlans.applyChangePlan).mockImplementationOnce(
          async () => {
            await gate;
            return { kind: "rejected", errorCode: "stale" };
          },
        );
        const confirm = await preview(ports, target);
        fireEvent.click(confirm);
        fireEvent.click(screen.getByTestId("model-target-claude"));
        await screen.findByRole("heading", { name: "Claude Code" });
        expect(screen.getByLabelText("API Key")).toBeEnabled();
        fireEvent.click(screen.getByTestId(`model-target-${target}`));
        const button = await screen.findByRole("button", {
          name: target === "codex" ? "暂时无法确认当前设置" : "保存并应用",
        });
        expect(button).toBeDisabled();
        await act(async () => release());
        await waitFor(() =>
          expect(screen.getByLabelText("API Key")).toBeEnabled(),
        );
        expect(
          screen.queryByRole("button", { name: "暂时无法确认当前设置" }),
        ).toBeNull();
        if (target === "workbuddy")
          expect(
            screen.getByRole("button", { name: "保存并应用" }),
          ).toBeEnabled();
        expect(ports.changePlans.applyChangePlan).toHaveBeenCalledOnce();
      },
    );

    it.each(["workbuddy", "codex"] as const)(
      "keeps %s protected during polling across Escape, close and remount",
      async (target) => {
        const ports = setupPlan(target);
        const job = {
          ...(target === "codex"
            ? succeededCodexJob()
            : succeededWorkBuddyJob()),
          status: "running" as const,
          resultCode: "running" as const,
        };
        if (target === "codex") stubCodexSavePlan(ports, job);
        else stubWorkBuddySavePlan(ports, job);
        const confirm = await preview(ports, target);
        await act(async () => {
          fireEvent.click(confirm);
        });
        const close = screen.getByRole("button", { name: "关闭" });
        fireEvent.keyDown(close, { key: "Escape" });
        expect(close).toBeInTheDocument();
        expect(close).toBeDisabled();
        await switchBack(target);
        expectBlocked(target);
        expect(ports.changePlans.applyChangePlan).toHaveBeenCalledOnce();
      },
    );

    it.each(["workbuddy", "codex"] as const)(
      "releases %s on the matching terminal poll",
      async (target) => {
        const ports = setupPlan(target);
        const saved =
          target === "codex" ? succeededCodexJob() : succeededWorkBuddyJob();
        const pending = {
          ...saved,
          status: "running" as const,
          resultCode: "running" as const,
          revision: saved.revision - 1,
        };
        vi.mocked(ports.changePlans.applyChangePlan).mockResolvedValueOnce({
          kind: "admitted",
          job: pending,
        });
        vi.mocked(ports.changePlans.getChangeJob)
          .mockResolvedValueOnce(pending)
          .mockResolvedValue(saved);
        const confirm = await preview(ports, target);
        await act(async () => {
          fireEvent.click(confirm);
        });
        expect(screen.getByRole("button", { name: "关闭" })).toBeDisabled();
        await waitFor(
          () =>
            expect(screen.getByRole("button", { name: "关闭" })).toBeEnabled(),
          { timeout: 3000 },
        );
        expect(ports.changePlans.getChangeJob).toHaveBeenCalledTimes(2);
        fireEvent.click(screen.getByRole("button", { name: "关闭" }));
        await switchBack(target);
        expect(screen.getByLabelText("API Key")).toBeEnabled();
        if (target === "workbuddy")
          expect(
            screen.getByRole("button", { name: "保存并应用" }),
          ).toBeEnabled();
        expect(ports.changePlans.applyChangePlan).toHaveBeenCalledOnce();
      },
    );

    it.each(["running", "recovery_required", "succeeded"])(
      "refreshes a remounted WorkBuddy panel for a late %s read without retrying",
      async (result) => {
        const ports = setupPlan("workbuddy");
        const job = succeededWorkBuddyJob();
        vi.mocked(ports.changePlans.applyChangePlan).mockResolvedValueOnce({
          kind: "admitted",
          job: {
            ...job,
            status: "running",
            resultCode: "running",
            revision: job.revision - 1,
          },
        });
        let release!: () => void;
        const gate = new Promise<void>((resolve) => {
          release = resolve;
        });
        vi.mocked(ports.changePlans.getChangeJob).mockImplementationOnce(
          async () => {
            await gate;
            if (result === "succeeded") return job;
            if (result === "running")
              return { ...job, status: "running", resultCode: "running" };
            return {
              ...job,
              status: "failed",
              resultCode: "recovery_required",
              recoveryState: "recovery_required",
            };
          },
        );
        const confirm = await preview(ports, "workbuddy");
        await act(async () => {
          fireEvent.click(confirm);
        });
        expect(ports.changePlans.getChangeJob).toHaveBeenCalledOnce();
        await switchBack("workbuddy");
        const before = vi.mocked(ports.workbuddy.getModelIds).mock.calls.length;
        await act(async () => release());
        if (result === "succeeded")
          expect(
            screen.getByRole("button", { name: "保存并应用" }),
          ).toBeEnabled();
        else expectBlocked("workbuddy");
        expect(ports.workbuddy.getModelIds).toHaveBeenCalledTimes(before + 1);
        expect(ports.changePlans.applyChangePlan).toHaveBeenCalledOnce();
      },
    );

    it.each(["apply-error", "read-error", "terminal"])(
      "retains an unconfirmed WorkBuddy %s after dismissal and remount",
      async (stage) => {
        const ports = setupPlan("workbuddy");
        const job = {
          ...succeededWorkBuddyJob(),
          status: "failed" as const,
          resultCode: "recovery_required" as const,
          recoveryState: "recovery_required" as const,
        };
        stubWorkBuddySavePlan(ports, job);
        if (stage === "apply-error")
          vi.mocked(ports.changePlans.applyChangePlan).mockRejectedValueOnce(
            new Error("lost"),
          );
        if (stage === "read-error")
          vi.mocked(ports.changePlans.getChangeJob).mockRejectedValueOnce(
            new Error("lost"),
          );
        const confirm = await preview(ports, "workbuddy");
        await act(async () => {
          fireEvent.click(confirm);
        });
        await screen.findByText("无法确认当前配置");
        fireEvent.click(screen.getByRole("button", { name: "关闭" }));
        expect(
          screen.getByRole("button", { name: "保存并应用" }),
        ).toBeDisabled();
        await switchBack("workbuddy");
        expectBlocked("workbuddy");
        expect(ports.changePlans.applyChangePlan).toHaveBeenCalledOnce();
      },
    );

    it.each(["apply", "read", "source"])(
      "keeps a detached WorkBuddy subscription %s from reopening API writes",
      async (stage) => {
        const ports = setupPlan("workbuddy");
        ports.managedAuth.getOverview = vi.fn(async () =>
          eligibleManagedAuthOverview(),
        );
        ports.changePlans.createWorkBuddySubscriptionPlan = vi.fn(
          async () => changePlanWorkBuddySubscriptionWire,
        );
        const plan = changePlanWorkBuddySubscriptionWire;
        const job = {
          ...succeededWorkBuddyJob(),
          planId: plan.planId,
          idempotencyKey: plan.planId,
          targetProviderId: plan.targetProviderId,
          resources: plan.adapter.readSet.map((kind) => ({
            kind,
            status: "matched" as const,
            code: "target_matched",
          })),
        };
        let release!: () => void;
        const gate = new Promise<void>((resolve) => {
          release = resolve;
        });
        let sourceReads = 0;
        ports.workbuddy.getSubscriptionSource = vi.fn(async () => {
          if (++sourceReads > 1 && stage === "source") await gate;
          return { revision: "before", bindingVersion: null, source: null };
        });
        ports.changePlans.applyChangePlan = vi.fn(async () => {
          if (stage === "apply") {
            await gate;
            throw new Error("disconnected");
          }
          return { kind: "admitted" as const, job };
        });
        ports.changePlans.getChangeJob = vi.fn(async () => {
          if (stage === "source") return job;
          await gate;
          return {
            ...job,
            status: "failed" as const,
            resultCode: "recovery_required" as const,
            recoveryState: "recovery_required" as const,
          };
        });
        renderPage(ports, "workbuddy");
        await screen.findByText("已有第三方模型数量");
        fireEvent.click(
          await screen.findByRole("button", { name: "账号订阅" }),
        );
        fireEvent.click(await screen.findByRole("radio", { name: /ChatGPT/ }));
        await confirmExperimentalRiskGate();
        fireEvent.change(screen.getByLabelText("订阅模型 ID"), {
          target: { value: "gpt-test" },
        });
        fireEvent.click(
          screen.getByRole("button", { name: "保存 WorkBuddy 订阅设置" }),
        );
        const confirm = await screen.findByRole("button", { name: "应用更改" });
        await act(async () => {
          fireEvent.click(confirm);
        });
        expect(ports.changePlans.applyChangePlan).toHaveBeenCalledOnce();
        if (stage === "read")
          expect(ports.changePlans.getChangeJob).toHaveBeenCalledOnce();
        if (stage === "source") expect(sourceReads).toBe(2);
        fireEvent.click(screen.getByTestId("model-target-claude"));
        await screen.findByRole("heading", { name: "Claude Code" });
        await act(async () => release());
        fireEvent.click(screen.getByTestId("model-target-workbuddy"));
        await screen.findByText("已有第三方模型数量");
        expectBlocked("workbuddy");
        expect(ports.changePlans.applyChangePlan).toHaveBeenCalledOnce();
      },
    );
  });

  it("preserves separate WorkBuddy drafts and locks API writes during subscription preview", async () => {
    const ports = workBuddyPorts();
    enableExperimentalSubscriptions(ports);
    ports.managedAuth.getOverview = vi.fn(async () =>
      eligibleManagedAuthOverview(),
    );
    ports.workbuddy.getSubscriptionSource = vi.fn(async () => ({
      revision: "r1",
      bindingVersion: null,
      source: null,
    }));
    ports.changePlans.createWorkBuddySubscriptionPlan = vi.fn(async () => ({
      ...changePlanWorkBuddySubscriptionWire,
      risks: [
        ...changePlanWorkBuddySubscriptionWire.risks,
        { code: "existing_model_ids_will_be_updated", severity: "warning" },
      ],
    }));
    ports.changePlans.createWorkBuddySavePlan = vi.fn();
    ports.changePlans.applyChangePlan = vi.fn();
    renderPage(ports, "workbuddy");
    await screen.findByText("已有第三方模型数量");
    fireEvent.change(screen.getByLabelText("服务地址"), {
      target: { value: "https://draft.example/v1" },
    });
    fireEvent.change(screen.getByLabelText("API Key"), {
      target: { value: "api-draft-secret" },
    });
    fireEvent.change(screen.getByLabelText("自定义模型 ID"), {
      target: { value: "api-model" },
    });
    fireEvent.click(await screen.findByRole("button", { name: "账号订阅" }));
    fireEvent.click(await screen.findByRole("radio", { name: /ChatGPT/ }));
    await confirmExperimentalRiskGate();
    fireEvent.change(screen.getByLabelText("订阅模型 ID"), {
      target: { value: "gpt-subscription" },
    });
    fireEvent.click(screen.getByRole("button", { name: "API Key 配置" }));
    expect(screen.getByLabelText("API Key")).toHaveValue("api-draft-secret");
    expect(screen.getByLabelText("自定义模型 ID")).toHaveValue("api-model");
    fireEvent.click(await screen.findByRole("button", { name: "账号订阅" }));
    expect(screen.getByLabelText("订阅模型 ID")).toBeDisabled();
    await confirmExperimentalRiskGate();
    fireEvent.change(screen.getByLabelText("订阅模型 ID"), {
      target: { value: "gpt-subscription" },
    });
    fireEvent.click(
      screen.getByRole("button", { name: "保存 WorkBuddy 订阅设置" }),
    );
    await screen.findByRole("region", { name: "保存 WorkBuddy 订阅设置" });
    expect(screen.getByRole("button", { name: "API Key 配置" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "保存并应用" })).toBeDisabled();
    expect(
      JSON.stringify(
        vi.mocked(ports.changePlans.createWorkBuddySubscriptionPlan).mock.calls,
      ),
    ).not.toContain("api-draft-secret");
    expect(ports.changePlans.createWorkBuddySavePlan).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "关闭" }));
    expect(ports.changePlans.applyChangePlan).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "API Key 配置" }));
    expect(screen.getByLabelText("API Key")).toHaveValue("api-draft-secret");
    expect(screen.getByRole("button", { name: "保存并应用" })).toBeEnabled();
  });

  it("ignores WorkBuddy preview arriving after changing Agent and never writes QoderWork or TRAE", async () => {
    const ports = workBuddyPorts();
    enableExperimentalSubscriptions(ports);
    ports.managedAuth.getOverview = vi.fn(async () =>
      eligibleManagedAuthOverview(),
    );
    ports.workbuddy.getSubscriptionSource = vi.fn(async () => ({
      revision: "r1",
      bindingVersion: null,
      source: null,
    }));
    let resolve!: (value: typeof changePlanWorkBuddySubscriptionWire) => void;
    ports.changePlans.createWorkBuddySubscriptionPlan = vi.fn(
      () =>
        new Promise<typeof changePlanWorkBuddySubscriptionWire>((r) => {
          resolve = r;
        }),
    );
    ports.changePlans.applyChangePlan = vi.fn();
    ports.workbuddy.saveModels = vi.fn();
    renderPage(ports, "workbuddy");
    await screen.findByText("已有第三方模型数量");
    fireEvent.click(await screen.findByRole("button", { name: "账号订阅" }));
    fireEvent.click(await screen.findByRole("radio", { name: /ChatGPT/ }));
    await confirmExperimentalRiskGate();
    fireEvent.change(screen.getByLabelText("订阅模型 ID"), {
      target: { value: "gpt-test" },
    });
    fireEvent.click(
      screen.getByRole("button", { name: "保存 WorkBuddy 订阅设置" }),
    );
    await waitFor(() =>
      expect(
        ports.changePlans.createWorkBuddySubscriptionPlan,
      ).toHaveBeenCalledOnce(),
    );
    fireEvent.click(screen.getByTestId("model-target-qoderwork"));
    await act(async () => resolve(changePlanWorkBuddySubscriptionWire));
    expect(
      screen.queryByRole("region", { name: "账号订阅设置" }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "应用更改" }),
    ).not.toBeInTheDocument();
    expect(screen.queryByTestId("model-target-trae")).not.toBeInTheDocument();
    expect(ports.changePlans.applyChangePlan).not.toHaveBeenCalled();
    expect(ports.workbuddy.saveModels).not.toHaveBeenCalled();
  });

  it("keeps the WorkBuddy save action in the sticky panel heading", async () => {
    const user = userEvent.setup();
    const ports = workBuddyPorts();
    enableExperimentalSubscriptions(ports);
    renderPage(ports, "workbuddy");

    await screen.findByText("已有第三方模型数量");
    expect(
      screen.queryByRole("region", { name: "账号订阅设置" }),
    ).not.toBeInTheDocument();
    expect(
      await screen.findByRole("button", { name: "账号订阅" }),
    ).toBeVisible();
    const heading = screen.getByRole("heading", { name: "WorkBuddy" });
    const header = heading.closest("header");
    expect(header).not.toBeNull();
    expect(
      within(header as HTMLElement).getByRole("button", { name: "保存并应用" }),
    ).toBeVisible();
    expect(
      screen.queryByRole("heading", { name: "保存" }),
    ).not.toBeInTheDocument();

    await user.type(
      screen.getByLabelText("服务地址"),
      "https://pending.example/v1",
    );
    expect(header).toHaveAttribute("data-pending", "true");
    expect(within(header as HTMLElement).getByText("待保存")).toBeVisible();

    await user.type(screen.getByLabelText("自定义模型 ID"), "pending-model");
    expect(within(header as HTMLElement).getByText("待保存")).toBeVisible();
  });

  it("previews WorkBuddy overwrite as a Change Plan risk and confirms with plan identity only", async () => {
    const user = userEvent.setup();
    const ports = workBuddyPorts();
    stubWorkBuddySavePlan(ports);
    renderPage(ports, "workbuddy");

    await screen.findByText("已有第三方模型数量");
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://workbuddy.example/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "first-secret");
    await user.type(screen.getByLabelText("自定义模型 ID"), "manual-model");
    await user.click(screen.getByRole("button", { name: "保存并应用" }));
    await expectSavePreview();

    expect(
      screen.getByRole("region", { name: "保存 WorkBuddy 模型设置" }),
    ).toBeVisible();
    expect(screen.queryByRole("button", { name: "确认覆盖" })).toBeNull();
    expect(screen.queryByRole("button", { name: "取消" })).toBeNull();
    expect(document.body).not.toHaveTextContent("first-secret");
    expect(screen.getByLabelText("API Key")).toHaveValue("first-secret");
    expect(ports.workbuddy.saveModels).not.toHaveBeenCalled();
    expect(ports.changePlans.createWorkBuddySavePlan).toHaveBeenCalledWith({
      baseUrl: "https://workbuddy.example/v1",
      apiKey: "first-secret",
      allowNoApiKey: false,
      selectedModelIds: [],
      manualModelIds: ["manual-model"],
      removedModelIds: [],
      clearExistingApiKeys: false,
      expectedRevision: "revision-1",
    });

    await user.click(screen.getByRole("button", { name: "应用更改" }));
    await screen.findByText("WorkBuddy 模型配置已保存");
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "查看保存记录" }),
      ).toHaveFocus(),
    );
    expect(ports.changePlans.applyChangePlan).toHaveBeenCalledWith({
      planId: changePlanWorkBuddyWire.planId,
      planDigest: changePlanWorkBuddyWire.planDigest,
    });
    expect(ports.workbuddy.saveModels).not.toHaveBeenCalled();
    expect(screen.getByLabelText("API Key")).toHaveValue("");
  });

  it("locks duplicate WorkBuddy fetches, preserves truncation, and keeps the key", async () => {
    const user = userEvent.setup();
    const ports = workBuddyPorts();
    type FetchResult = Awaited<
      ReturnType<FeaturePorts["workbuddy"]["fetchModels"]>
    >;
    let resolveFetch!: (result: FetchResult) => void;
    const pendingFetch = new Promise<FetchResult>((resolve) => {
      resolveFetch = resolve;
    });
    ports.workbuddy.fetchModels = vi.fn(() => pendingFetch);
    renderPage(ports, "workbuddy");

    await screen.findByText("已有第三方模型数量");
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://fetch.example/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "fetch-secret");
    const fetchButton = screen.getByRole("button", { name: "拉取模型" });
    fireEvent.click(fetchButton);
    fireEvent.click(fetchButton);

    expect(ports.workbuddy.fetchModels).toHaveBeenCalledTimes(1);
    expect(ports.workbuddy.fetchModels).toHaveBeenCalledWith({
      baseUrl: "https://fetch.example/v1",
      apiKey: "fetch-secret",
      allowNoApiKey: false,
    });
    resolveFetch({ models: ["model-a", "model-b"], truncated: true });

    expect(await screen.findByText("已达到可显示的模型数量上限")).toBeVisible();
    expect(screen.getByText("model-a")).toBeVisible();
    expect(screen.getByLabelText("API Key")).toHaveValue("fetch-secret");
    expect(document.body).not.toHaveTextContent("fetch-secret");
  });

  it("redacts WorkBuddy fetch failures and keeps the submitted key", async () => {
    const user = userEvent.setup();
    const ports = workBuddyPorts();
    ports.workbuddy.fetchModels = vi.fn(async () => {
      throw new Error("fetch-secret must not escape");
    });
    renderPage(ports, "workbuddy");

    await screen.findByText("已有第三方模型数量");
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://failure.example/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "fetch-secret");
    await user.click(screen.getByRole("button", { name: "拉取模型" }));

    expect(await screen.findByText("模型读取失败")).toBeVisible();
    expect(screen.getByLabelText("API Key")).toHaveValue("fetch-secret");
    expect(document.body).not.toHaveTextContent("fetch-secret");
  });

  it("rejects a WorkBuddy success response whose model ID contains the submitted key", async () => {
    const user = userEvent.setup();
    const ports = workBuddyPorts();
    ports.workbuddy.fetchModels = vi.fn(async () => ({
      models: ["safe-model", "prefix-fetch-secret-suffix"],
      truncated: false,
    }));
    ports.workbuddy.saveModels = vi.fn();
    renderPage(ports, "workbuddy");

    await screen.findByText("已有第三方模型数量");
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://hostile.example/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "fetch-secret");
    await user.click(screen.getByRole("button", { name: "拉取模型" }));

    expect(await screen.findByText("模型读取失败")).toBeVisible();
    expect(screen.queryByText("safe-model")).not.toBeInTheDocument();
    expect(document.body).not.toHaveTextContent("fetch-secret");
    expect(screen.getByLabelText("API Key")).toHaveValue("fetch-secret");
    expect(ports.workbuddy.saveModels).not.toHaveBeenCalled();
  });

  it("blocks a WorkBuddy save whose model ID contains the submitted key", async () => {
    const user = userEvent.setup();
    const ports = workBuddyPorts();
    ports.workbuddy.saveModels = vi.fn();
    renderPage(ports, "workbuddy");

    await screen.findByText("已有第三方模型数量");
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://conflict.example/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "conflict-secret");
    await user.type(
      screen.getByLabelText("自定义模型 ID"),
      "prefix-conflict-secret-suffix",
    );
    await user.click(screen.getByRole("button", { name: "保存并应用" }));

    expect(await screen.findByText("模型 ID 不能包含 API Key")).toBeVisible();
    expect(screen.getByLabelText("API Key")).toHaveValue("");
    expect(ports.workbuddy.saveModels).not.toHaveBeenCalled();
  });

  it("does not claim a WorkBuddy authoritative reread when either refresh fails", async () => {
    const user = userEvent.setup();
    const ports = workBuddyPorts();
    stubWorkBuddySavePlan(ports);
    vi.mocked(ports.workbuddy.getStatus)
      .mockResolvedValueOnce({
        path: "C:/redacted/models.json",
        exists: true,
        backupPath: "C:/redacted/models.json.backup",
        modelCount: 1,
        revision: "revision-1",
        backupExists: true,
        format: "objectRoot",
      })
      .mockRejectedValue(new Error("status refresh failed"));
    renderPage(ports, "workbuddy");

    await screen.findByText("已有第三方模型数量");
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://conflict.example/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "conflict-secret");
    await user.type(screen.getByLabelText("自定义模型 ID"), "conflict-model");
    await user.click(screen.getByRole("button", { name: "保存并应用" }));
    await expectSavePreview();
    await user.click(await screen.findByRole("button", { name: "应用更改" }));

    expect(
      await screen.findByText(
        "设置已保存，但暂时无法刷新页面。请重新打开后检查。",
      ),
    ).toBeVisible();
    expect(document.body).not.toHaveTextContent("权威状态");
    expect(screen.getByLabelText("API Key")).toHaveValue("conflict-secret");
    expect(ports.workbuddy.saveModels).not.toHaveBeenCalled();
  });

  it("treats a stale WorkBuddy apply as regenerate instead of an overwrite dialog", async () => {
    const user = userEvent.setup();
    const ports = workBuddyPorts();
    stubWorkBuddySavePlan(ports);
    ports.changePlans.applyChangePlan = vi.fn(async () => ({
      kind: "rejected" as const,
      errorCode: "stale" as const,
    }));
    renderPage(ports, "workbuddy");

    await screen.findByText("已有第三方模型数量");
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://expired.example/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "expired-secret");
    await user.type(screen.getByLabelText("自定义模型 ID"), "expired-model");
    await user.click(screen.getByRole("button", { name: "保存并应用" }));
    await expectSavePreview();
    await user.click(await screen.findByRole("button", { name: "应用更改" }));

    expect(await screen.findByText("预览已过期")).toBeVisible();
    expect(screen.getByRole("heading", { name: "预览已过期" })).toHaveFocus();
    expect(screen.getByRole("button", { name: "重新生成预览" })).toBeVisible();
    expect(screen.queryByRole("button", { name: "确认覆盖" })).toBeNull();
    expect(ports.workbuddy.saveModels).not.toHaveBeenCalled();
    expect(screen.getByLabelText("API Key")).toHaveValue("expired-secret");
  });

  it("blocks WorkBuddy saves while authoritative local state is unavailable", async () => {
    const ports = workBuddyPorts();
    ports.workbuddy.getStatus = vi.fn(async () => {
      throw new Error("status unavailable");
    });
    ports.workbuddy.getModelIds = vi.fn(async () => {
      throw new Error("model IDs unavailable");
    });
    ports.workbuddy.saveModels = vi.fn();
    renderPage(ports, "workbuddy");

    expect(
      await screen.findByText(
        "暂时无法读取 WorkBuddy 配置，请重试。",
        undefined,
        { timeout: 5_000 },
      ),
    ).toBeVisible();
    expect(screen.getByRole("button", { name: "保存并应用" })).toBeDisabled();
    expect(ports.workbuddy.saveModels).not.toHaveBeenCalled();
  });

  it("hides WorkBuddy backup and config-file status, and groups existing IDs", async () => {
    const user = userEvent.setup();
    const ports = workBuddyPorts();
    ports.workbuddy.getModelIds = vi.fn(async () => ({
      ids: ["gpt-4o", "gemini-2.5-pro", "grok-4.6"],
      revision: "revision-1",
    }));
    renderPage(ports, "workbuddy");

    await screen.findByText("当前已有的第三方模型 ID");
    const existingToggle = await screen.findByTestId("workbuddy-status");
    expect(existingToggle).toHaveTextContent("已有第三方模型数量3");
    expect(existingToggle).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByText("配置状态")).not.toBeInTheDocument();
    expect(screen.queryByText("备份")).not.toBeInTheDocument();
    expect(screen.getByText("gpt-4o").closest("[inert]")).toHaveAttribute(
      "aria-hidden",
      "true",
    );
    expect(screen.getByText("gpt-4o").closest("[inert]")).toHaveStyle({
      height: "0px",
    });

    await user.click(
      screen.getByRole("heading", { name: "当前已有的第三方模型 ID" }),
    );
    expect(existingToggle).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("button", { name: "gpt 分组" })).toBeVisible();
    expect(screen.getByRole("button", { name: "gemini 分组" })).toBeVisible();
    expect(screen.getByRole("button", { name: "grok 分组" })).toBeVisible();
    expect(screen.getByText("gpt-4o")).toBeVisible();
    expect(screen.getByText("gemini-2.5-pro")).toBeVisible();
    expect(
      screen.queryByText("更新时清除已保存的 API Key"),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByText("出错时提示会出现在对应输入旁边。"),
    ).not.toBeInTheDocument();
  });

  it("filters existing and draft WorkBuddy model IDs from each list", async () => {
    const user = userEvent.setup();
    const ports = workBuddyPorts();
    ports.workbuddy.getModelIds = vi.fn(async () => ({
      ids: ["gpt-4o", "gemini-2.5-pro"],
      revision: "revision-1",
    }));
    ports.workbuddy.fetchModels = vi.fn(async () => ({
      models: ["gpt-4o", "claude-sonnet-4"],
      truncated: false,
    }));
    renderPage(ports, "workbuddy");

    await screen.findByText("已有第三方模型数量");
    await user.click(
      screen.getByRole("heading", { name: "当前已有的第三方模型 ID" }),
    );
    await user.type(screen.getByLabelText("搜索已有模型"), "gemini");
    expect(screen.getByText("gemini-2.5-pro")).toBeVisible();
    expect(screen.queryByText("gpt-4o")).not.toBeInTheDocument();

    await user.type(
      screen.getByLabelText("服务地址"),
      "https://search.example/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "search-secret");
    await user.click(screen.getByRole("button", { name: "拉取模型" }));
    expect(await screen.findByText("已读取 2 个模型")).toBeVisible();
    await user.type(screen.getByLabelText("搜索待保存模型"), "claude");
    expect(screen.getByText("claude-sonnet-4")).toBeVisible();
    expect(
      screen.queryByRole("button", { name: "移除模型 gpt-4o" }),
    ).not.toBeInTheDocument();
  });

  it("deletes an existing WorkBuddy model immediately after confirmation", async () => {
    const user = userEvent.setup();
    const ports = workBuddyPorts();
    let ids = ["existing-model"];
    ports.workbuddy.getModelIds = vi.fn(async () => ({
      ids: [...ids],
      revision: ids.length === 0 ? "revision-2" : "revision-1",
    }));
    ports.workbuddy.saveModels = vi
      .fn()
      .mockImplementation(async (request: { overwriteToken?: string }) => {
        if (!request.overwriteToken) {
          return {
            state: "overwrite_confirmation_required",
            token: "opaque-delete-token",
            existingIds: ["existing-model"],
          };
        }
        ids = [];
        return {
          state: "saved",
          revision: "revision-2",
          modelCount: 0,
          createdEntries: 0,
          updatedEntries: 0,
        };
      });
    renderPage(ports, "workbuddy");

    await screen.findByText("已有第三方模型数量");
    await user.type(screen.getByLabelText("API Key"), "keep-secret");
    await user.click(
      screen.getByRole("heading", { name: "当前已有的第三方模型 ID" }),
    );
    await user.click(
      screen.getByRole("button", { name: "移除模型 existing-model" }),
    );
    expect(ports.workbuddy.saveModels).not.toHaveBeenCalled();
    const dialog = await screen.findByRole("dialog", { name: "确认删除模型" });
    expect(dialog).toHaveTextContent("模型配置删除后无法恢复。");
    expect(within(dialog).getByText("existing-model")).toBeVisible();
    await user.click(within(dialog).getByRole("button", { name: "取消" }));
    expect(
      screen.queryByRole("dialog", { name: "确认删除模型" }),
    ).not.toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "移除模型 existing-model" }),
    ).toBeVisible();

    await user.click(
      screen.getByRole("button", { name: "移除模型 existing-model" }),
    );
    await user.click(await screen.findByRole("button", { name: "确认删除" }));

    expect(await screen.findByText("已删除该模型配置")).toBeVisible();
    expect(
      screen.queryByRole("button", { name: "移除模型 existing-model" }),
    ).not.toBeInTheDocument();
    expect(screen.getByLabelText("API Key")).toHaveValue("keep-secret");
    expect(ports.workbuddy.saveModels).toHaveBeenCalledTimes(2);
    expect(ports.workbuddy.saveModels).toHaveBeenCalledWith({
      baseUrl: "",
      apiKey: "",
      allowNoApiKey: false,
      selectedModelIds: [],
      manualModelIds: [],
      removedModelIds: ["existing-model"],
      clearExistingApiKeys: false,
      expectedRevision: "revision-1",
    });
    expect(ports.workbuddy.saveModels).toHaveBeenCalledWith({
      baseUrl: "",
      apiKey: "",
      allowNoApiKey: false,
      selectedModelIds: [],
      manualModelIds: [],
      removedModelIds: ["existing-model"],
      clearExistingApiKeys: false,
      expectedRevision: "revision-1",
      overwriteToken: "opaque-delete-token",
    });
  });

  it("toggles WorkBuddy API key visibility without leaving the input", async () => {
    const user = userEvent.setup();
    const ports = workBuddyPorts();
    renderPage(ports, "workbuddy");

    await screen.findByText("已有第三方模型数量");
    const apiKey = screen.getByLabelText("API Key");
    await user.type(apiKey, "visible-secret");
    expect(apiKey).toHaveAttribute("type", "password");
    await user.click(screen.getByRole("button", { name: "显示 API Key" }));
    expect(apiKey).toHaveAttribute("type", "text");
    expect(apiKey).toHaveValue("visible-secret");
    await user.click(screen.getByRole("button", { name: "隐藏 API Key" }));
    expect(apiKey).toHaveAttribute("type", "password");
    expect(document.body).not.toHaveTextContent("visible-secret");
  });

  it("explains the WorkBuddy option for local models without an API key", async () => {
    const user = userEvent.setup();
    const ports = workBuddyPorts();
    renderPage(ports, "workbuddy");

    await screen.findByText("当前已有的第三方模型 ID");
    await user.hover(
      screen.getByRole("button", { name: "不使用 API Key 说明" }),
    );
    expect(await screen.findByRole("tooltip")).toHaveTextContent(
      "给不需要鉴权的本地模型使用，例如本机的 Ollama、LM Studio。勾选后请求不会携带 API Key。",
    );
  });

  it("manages fetched and manual WorkBuddy models in one draft", async () => {
    const user = userEvent.setup();
    const ports = workBuddyPorts();
    ports.workbuddy.fetchModels = vi.fn(async () => ({
      models: ["gpt-4o", "gemini-2.5-pro"],
      truncated: false,
    }));
    stubWorkBuddySavePlan(ports);
    renderPage(ports, "workbuddy");

    await screen.findByText("已有第三方模型数量");
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://draft.example/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "draft-secret");
    await user.click(screen.getByRole("button", { name: "拉取模型" }));
    expect(await screen.findByText("已读取 2 个模型")).toBeVisible();
    await user.type(screen.getByLabelText("自定义模型 ID"), "custom-router");
    await user.click(screen.getByRole("button", { name: "填入" }));
    await user.click(
      screen.getByRole("button", { name: "移除模型 gemini-2.5-pro" }),
    );
    await user.click(screen.getByRole("button", { name: "保存并应用" }));
    await expectSavePreview();
    await user.click(await screen.findByRole("button", { name: "应用更改" }));

    await screen.findByText("WorkBuddy 模型配置已保存");
    expect(ports.changePlans.createWorkBuddySavePlan).toHaveBeenCalledWith({
      baseUrl: "https://draft.example/v1",
      apiKey: "draft-secret",
      allowNoApiKey: false,
      selectedModelIds: ["gpt-4o"],
      manualModelIds: ["custom-router"],
      removedModelIds: [],
      clearExistingApiKeys: false,
      expectedRevision: "revision-1",
    });
    expect(ports.changePlans.applyChangePlan).toHaveBeenCalledWith({
      planId: changePlanWorkBuddyWire.planId,
      planDigest: changePlanWorkBuddyWire.planDigest,
    });
    expect(ports.workbuddy.saveModels).not.toHaveBeenCalled();
    expect(screen.getByLabelText("API Key")).toHaveValue("");
    const savedHeader = screen
      .getByRole("heading", { name: "WorkBuddy" })
      .closest("header");
    expect(savedHeader).not.toBeNull();
    expect(
      within(savedHeader as HTMLElement).queryByText("待保存"),
    ).not.toBeInTheDocument();
  });

  it("requires confirmation of a notice-only Codex plan and keeps the saved key native", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.providers.getSummary = vi.fn(async () => ({
      providers: {
        [QUICK_SETUP_PROVIDER_IDS.codex]: {
          id: QUICK_SETUP_PROVIDER_IDS.codex,
          name: "Saved",
          connection: {
            baseUrl: "https://codex.example/v1",
            modelId: "gpt-5",
            protocol: "responses" as const,
          },
        },
      },
      currentId: QUICK_SETUP_PROVIDER_IDS.codex,
      writeTargets: [...TEST_PROVIDER_WRITE_TARGETS],
    }));
    stubCodexSavePlan(ports);
    renderPage(ports, "codex");
    await screen.findByTestId("provider-status");
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://codex.example/v1",
    );
    await user.type(screen.getByLabelText("模型 ID"), "gpt-5");
    await screen.findByText("留空保留已保存的 API Key，填写新值会替换它。");
    await user.click(
      screen.getByRole("button", { name: "保存并设为当前配置" }),
    );
    expect(ports.changePlans.applyChangePlan).not.toHaveBeenCalled();
    await expectSavePreview();
    expect(screen.getByRole("heading", { name: "本次变更摘要" })).toHaveFocus();
    await user.keyboard("{Escape}");
    const save = screen.getByRole("button", { name: "保存并设为当前配置" });
    await waitFor(() => expect(save).toHaveFocus());
    expect(ports.changePlans.applyChangePlan).not.toHaveBeenCalled();
    vi.stubGlobal("PointerEvent", MouseEvent);
    try {
      await user.keyboard("{Enter}");
    } finally {
      vi.unstubAllGlobals();
    }
    await expectSavePreview();
    expect(getUndoToastsSnapshot()).toHaveLength(0);
    await user.click(screen.getByRole("button", { name: "应用更改" }));
    await screen.findByText("模型设置已保存并设为当前配置");
    expect(
      ports.changePlans.createCodexProviderUpsertPlan,
    ).toHaveBeenCalledWith(
      expect.objectContaining({ apiKey: "", modelId: "gpt-5" }),
    );
    expect(ports.changePlans.applyChangePlan).toHaveBeenCalledTimes(1);
    expect(screen.getByLabelText("API Key")).toHaveValue("");
    expect(
      screen.getByRole("button", { name: "保存并设为当前配置" }),
    ).toBeDisabled();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });

  it("fills a portable Chat connection without reusing the existing key or options", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    const candidate = {
      app: "codex" as const,
      name: "Imported Chat",
      endpoint: "https://new.example/v1",
      model: "chat-model",
      wireApi: "chat" as const,
    };
    ports.configPack.list = vi.fn(async () => ({
      entries: [{ selectionId: "a".repeat(64), provider: candidate }],
      excluded: 0,
    }));
    ports.configPack.apply = vi.fn();
    ports.providers.getSummary = vi.fn(async () => ({
      providers: {
        [QUICK_SETUP_PROVIDER_IDS.codex]: {
          id: QUICK_SETUP_PROVIDER_IDS.codex,
          name: "Saved",
          connection: {
            baseUrl: "https://new.example/v1",
            modelId: "old-model",
            protocol: "chat" as const,
          },
        },
      },
      currentId: QUICK_SETUP_PROVIDER_IDS.codex,
      writeTargets: [...TEST_PROVIDER_WRITE_TARGETS],
    }));
    ports.providers.fetchModels = vi.fn();
    ports.changePlans.createCodexProviderUpsertPlan = vi.fn();
    renderPage(ports, "codex");
    await user.type(await screen.findByLabelText("API Key"), "old-draft-key");
    await user.click(
      screen.getByRole("checkbox", { name: "启用内置生图扩展" }),
    );
    await user.click(screen.getByRole("button", { name: "导入 / 导出连接" }));
    await user.click(
      await screen.findByRole("button", {
        name: "将 Imported Chat 填入模型配置表单",
      }),
    );
    expect(screen.getByLabelText("服务地址")).toHaveValue(candidate.endpoint);
    expect(screen.getByLabelText("模型 ID")).toHaveValue(candidate.model);
    expect(screen.getByLabelText("API 协议")).toHaveValue("chat");
    expect(screen.getByLabelText("API Key")).toHaveValue("");
    expect(
      screen.getByRole("checkbox", { name: "启用内置生图扩展" }),
    ).not.toBeChecked();
    await user.click(
      screen.getByRole("button", { name: "保存并设为当前配置" }),
    );
    expect(await screen.findByText("请输入 API Key")).toBeVisible();
    expect(
      ports.changePlans.createCodexProviderUpsertPlan,
    ).not.toHaveBeenCalled();
    expect(ports.configPack.apply).not.toHaveBeenCalled();
    expect(ports.providers.fetchModels).not.toHaveBeenCalled();
  });

  it("atomically applies Codex once with the exact provider payload", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    let currentProviderId = "current-codex";
    ports.providers.getSummary = vi.fn(async () => ({
      providers:
        currentProviderId === QUICK_SETUP_PROVIDER_IDS.codex
          ? {
              [currentProviderId]: {
                id: currentProviderId,
                name: "Fixture",
                connection: {
                  baseUrl: "https://codex.example/v1",
                  modelId: "gpt-5",
                  protocol: "responses" as const,
                },
              },
            }
          : {},
      currentId: currentProviderId,
      writeTargets: [...TEST_PROVIDER_WRITE_TARGETS],
    }));
    ports.providers.applyQuickSetupWithResult = vi.fn();
    let resolveCreate!: (plan: typeof changePlanUpsertWire) => void;
    const pendingCreate = new Promise<typeof changePlanUpsertWire>(
      (resolve) => {
        resolveCreate = resolve;
      },
    );
    ports.changePlans.createCodexProviderUpsertPlan = vi.fn(
      () => pendingCreate,
    );
    const job = succeededCodexJob();
    ports.changePlans.applyChangePlan = vi.fn(async () => ({
      kind: "admitted" as const,
      job,
    }));
    ports.changePlans.getChangeJob = vi.fn(async () => job);
    renderPage(ports, "codex");

    await screen.findByTestId("provider-status");
    const codexHeader = screen
      .getByRole("heading", { name: "Codex" })
      .closest("header");
    expect(codexHeader).not.toBeNull();
    expect(
      within(codexHeader as HTMLElement).queryByRole("button", {
        name: "保存并设为当前配置",
      }),
    ).toBeNull();
    const commitArea = screen.getByTestId("models-commit");
    expect(
      within(commitArea).getByRole("button", {
        name: "保存并设为当前配置",
      }),
    ).toBeVisible();
    await user.clear(screen.getByLabelText("配置名称"));
    await user.type(screen.getByLabelText("配置名称"), "Codex Gateway");
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://codex.example/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "codex-secret");
    await user.type(screen.getByLabelText("模型 ID"), "gpt-5");
    expect(within(commitArea).getByText("待保存")).toBeVisible();
    expect(screen.queryByText("将修改")).not.toBeInTheDocument();
    const submit = screen.getByRole("button", { name: "保存并设为当前配置" });
    await user.click(submit);
    expect(ports.changePlans.applyChangePlan).not.toHaveBeenCalled();
    expect(submit).toBeDisabled();
    fireEvent.click(submit);
    expect(
      ports.changePlans.createCodexProviderUpsertPlan,
    ).toHaveBeenCalledTimes(1);
    expect(ports.providers.applyQuickSetupWithResult).not.toHaveBeenCalled();
    currentProviderId = QUICK_SETUP_PROVIDER_IDS.codex;
    resolveCreate({
      ...changePlanUpsertWire,
      risks: [
        ...changePlanUpsertWire.risks,
        {
          code: "CODEX_WEBSOCKET_PROXY_MAY_BE_UNSUPPORTED",
          severity: "warning",
        },
      ],
    });

    expect(
      await screen.findByRole("button", { name: "应用更改" }),
    ).toBeEnabled();
    expect(
      screen.getByText("当前网络代理可能影响连接，请确认后使用。"),
    ).toBeVisible();
    expect(
      ports.changePlans.createCodexProviderUpsertPlan,
    ).toHaveBeenCalledWith({
      name: "Codex Gateway",
      baseUrl: "https://codex.example/v1",
      apiKey: "codex-secret",
      modelId: "gpt-5",
      protocol: "responses",
      codexFeatures: { imageExtension: false, websockets: false },
    });
    await user.click(screen.getByRole("button", { name: "应用更改" }));
    await screen.findByText("模型设置已保存并设为当前配置");
    expect(ports.changePlans.applyChangePlan).toHaveBeenCalledWith({
      planId: changePlanUpsertWire.planId,
      planDigest: changePlanUpsertWire.planDigest,
    });
    expect(
      screen.getByText("重启或新建会话后即可使用新的设置。"),
    ).toBeVisible();
    expect(document.body).not.toHaveTextContent("Quick Setup Provider ID");
    expect(screen.getByLabelText("API Key")).toHaveValue("");
    expect(within(commitArea).queryByText("待保存")).not.toBeInTheDocument();
    expect(ports.providers.getSummary).toHaveBeenCalledTimes(2);
    expect(screen.queryByRole("button", { name: "取消" })).toBeNull();
  });

  it("keeps native write targets in the single plan confirmation for elevated-risk plans and can return to editing", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.providers.getSummary = vi.fn(async () => ({
      providers: {},
      currentId: "",
      writeTargets: [...TEST_PROVIDER_WRITE_TARGETS],
    }));
    stubCodexSavePlan(ports);
    ports.changePlans.createCodexProviderUpsertPlan = vi.fn(async () => ({
      ...changePlanUpsertWire,
      risks: [
        ...changePlanUpsertWire.risks,
        { code: "CODEX_WEBSOCKET_NON_GPT_MODEL", severity: "warning" },
      ],
    }));
    renderPage(ports, "codex");

    await screen.findByTestId("provider-status");
    expect(
      screen.queryByRole("dialog", { name: "保存前确认" }),
    ).not.toBeInTheDocument();
    expect(screen.queryByText("将修改")).not.toBeInTheDocument();
    await user.clear(screen.getByLabelText("配置名称"));
    await user.type(screen.getByLabelText("配置名称"), "Codex Gateway");
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://codex.example/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "codex-secret");
    await user.type(screen.getByLabelText("模型 ID"), "gpt-5");
    await user.click(
      screen.getByRole("button", { name: "保存并设为当前配置" }),
    );

    await expectSavePreview();
    const previewRegion = screen.getByRole("region", {
      name: "保存 Codex Provider",
    });
    expect(
      within(previewRegion).getByText(
        "本地配置文件与备份包内含明文密钥，请勿分享这些文件。",
      ),
    ).toBeVisible();
    expect(
      ports.changePlans.createCodexProviderUpsertPlan,
    ).toHaveBeenCalledTimes(1);
    expect(ports.changePlans.applyChangePlan).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", { name: "关闭" }));
    expect(screen.queryByRole("button", { name: "应用更改" })).toBeNull();
    expect(screen.getByLabelText("服务地址")).toHaveValue(
      "https://codex.example/v1",
    );
    expect(screen.getByLabelText("API Key")).toHaveValue("codex-secret");
    expect(ports.changePlans.applyChangePlan).not.toHaveBeenCalled();
    expect(ports.providers.applyQuickSetupWithResult).not.toHaveBeenCalled();
  });

  it("sends Codex image-extension and websocket toggles in the quick setup payload", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.providers.getSummary = vi.fn(async () => ({
      providers: {},
      currentId: "",
      writeTargets: [...TEST_PROVIDER_WRITE_TARGETS],
    }));
    stubCodexSavePlan(ports);
    renderPage(ports, "codex");

    await screen.findByTestId("provider-status");
    await user.clear(screen.getByLabelText("配置名称"));
    await user.type(screen.getByLabelText("配置名称"), "Codex Gateway");
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://codex.example/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "codex-secret");
    await user.type(screen.getByLabelText("模型 ID"), "gpt-5");

    await user.click(
      screen.getByRole("checkbox", { name: "启用内置生图扩展" }),
    );
    await user.click(
      screen.getByRole("checkbox", { name: "启用 WebSocket 传输" }),
    );

    await user.click(
      screen.getByRole("button", { name: "保存并设为当前配置" }),
    );
    expect(ports.changePlans.applyChangePlan).not.toHaveBeenCalled();
    await user.click(await screen.findByRole("button", { name: "应用更改" }));

    await waitFor(() =>
      expect(
        ports.changePlans.createCodexProviderUpsertPlan,
      ).toHaveBeenCalledTimes(1),
    );
    await waitFor(() =>
      expect(ports.changePlans.applyChangePlan).toHaveBeenCalledTimes(1),
    );
    expect(ports.providers.applyQuickSetupWithResult).not.toHaveBeenCalled();
    expect(
      ports.changePlans.createCodexProviderUpsertPlan,
    ).toHaveBeenCalledWith({
      name: "Codex Gateway",
      baseUrl: "https://codex.example/v1",
      apiKey: "codex-secret",
      modelId: "gpt-5",
      protocol: "responses",
      codexFeatures: { imageExtension: true, websockets: true },
    });
  });

  it("treats an unclassified apply failure as unknown and stops writes", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.providers.getSummary = vi.fn(async () => ({
      providers: {
        [QUICK_SETUP_PROVIDER_IDS.claude]: {
          id: QUICK_SETUP_PROVIDER_IDS.claude,
          name: "Sanitized existing Provider",
        },
      },
      currentId: "another-provider",
      writeTargets: [...TEST_PROVIDER_WRITE_TARGETS],
    }));
    stubClaudePreview(ports);
    ports.providers.applyClaudeQuickSetupPreview = vi.fn(async () => {
      throw new Error("atomic response contains claude-secret");
    });
    renderPage(ports, "claude");

    await screen.findByText("已配置，保存将更新");
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://claude.example/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "claude-secret");
    await user.type(screen.getByLabelText("模型 ID"), "claude-model");
    await user.click(
      screen.getByRole("button", { name: "保存并设为当前配置" }),
    );

    await screen.findByText("无法确认当前设置");
    expect(ports.providers.applyClaudeQuickSetupPreview).toHaveBeenCalledTimes(
      1,
    );
    expect(ports.providers.applyClaudeQuickSetupPreview).toHaveBeenCalledWith({
      previewId: CLAUDE_PREVIEW_ID,
    });
    expect(screen.getByLabelText("API Key")).toHaveValue("claude-secret");
    expect(document.body).not.toHaveTextContent("claude-secret");
    expect(ports.providers.getSummary).toHaveBeenCalledTimes(2);
    expect(
      screen.getByRole("button", { name: "暂时无法确认当前设置" }),
    ).toBeDisabled();
  });

  it("stops further writes when the backend reports partial rollback", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.providers.getSummary = vi.fn(async () => ({
      providers: {},
      currentId: "",
      writeTargets: [...TEST_PROVIDER_WRITE_TARGETS],
    }));
    const recoveryJob: ChangeJobSnapshot = {
      ...succeededCodexJob(),
      status: "failed",
      resultCode: "recovery_required",
      recoveryState: "recovery_required",
      resources: [
        { kind: "provider_db_current", status: "matched", code: "ok" },
        { kind: "device_current", status: "matched", code: "ok" },
        { kind: "target_definition", status: "unavailable", code: "unknown" },
        {
          kind: "codex_live_projection",
          status: "unavailable",
          code: "unknown",
        },
      ],
    };
    stubCodexSavePlan(ports, recoveryJob);
    renderPage(ports, "codex");

    await screen.findByTestId("provider-status");
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://partial.example/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "partial-secret");
    await user.type(screen.getByLabelText("模型 ID"), "gpt-partial");
    await user.click(
      screen.getByRole("button", { name: "保存并设为当前配置" }),
    );
    expect(ports.changePlans.applyChangePlan).not.toHaveBeenCalled();
    await user.click(await screen.findByRole("button", { name: "应用更改" }));

    await screen.findByText("无法确认当前设置");
    expect(document.body).not.toHaveTextContent("partial-secret");
    expect(screen.getByLabelText("API Key")).toHaveValue("partial-secret");
    expect(ports.providers.applyQuickSetupWithResult).not.toHaveBeenCalled();
    expect(ports.changePlans.applyChangePlan).toHaveBeenCalledTimes(1);
    const blockedButton = screen.getByRole("button", {
      name: "暂时无法确认当前设置",
    });
    expect(blockedButton).toBeDisabled();
    await user.click(blockedButton);
    expect(ports.changePlans.applyChangePlan).toHaveBeenCalledTimes(1);

    await user.click(screen.getByTestId("model-target-claude"));
    await screen.findByRole("heading", { name: "Claude Code" });
    await user.click(screen.getByTestId("model-target-codex"));
    expect(
      await screen.findByRole("button", {
        name: "暂时无法确认当前设置",
      }),
    ).toBeDisabled();
    expect(ports.changePlans.applyChangePlan).toHaveBeenCalledTimes(1);
  });

  it("treats a confirmed baseline restore as a failed save, not unknown authority", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.providers.getSummary = vi.fn(async () => ({
      providers: {
        [QUICK_SETUP_PROVIDER_IDS.codex]: {
          id: QUICK_SETUP_PROVIDER_IDS.codex,
          name: "FyAgent Codex",
        },
      },
      currentId: QUICK_SETUP_PROVIDER_IDS.codex,
      writeTargets: [...TEST_PROVIDER_WRITE_TARGETS],
    }));
    const restoredJob: ChangeJobSnapshot = {
      ...succeededCodexJob(),
      status: "failed",
      resultCode: "writer_failed_baseline_restored",
      recoveryState: "succeeded",
      liveConfigChanged: false,
      resources: [
        {
          kind: "provider_db_current",
          status: "mismatched",
          code: "target_not_current",
        },
        {
          kind: "device_current",
          status: "mismatched",
          code: "target_not_current",
        },
        {
          kind: "target_definition",
          status: "matched",
          code: "definition_matched",
        },
        {
          kind: "codex_live_projection",
          status: "mismatched",
          code: "live_mismatched",
        },
      ],
    };
    stubCodexSavePlan(ports, restoredJob);
    renderPage(ports, "codex");

    await screen.findByTestId("provider-status");
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://restored.example/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "restored-secret");
    await user.type(screen.getByLabelText("模型 ID"), "gpt-restored");
    await user.click(
      screen.getByRole("button", { name: "保存并设为当前配置" }),
    );
    expect(ports.changePlans.applyChangePlan).not.toHaveBeenCalled();
    await user.click(await screen.findByRole("button", { name: "应用更改" }));
    expect(ports.providers.applyQuickSetupWithResult).not.toHaveBeenCalled();

    expect(
      await screen.findByText("未能保存设置，已还原之前的状态"),
    ).toBeVisible();
    expect(
      ports.changePlans.createCodexProviderUpsertPlan,
    ).toHaveBeenCalledTimes(1);
    expect(screen.queryByText("无法确认当前设置")).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "暂时无法确认当前设置" }),
    ).toBeNull();
    expect(screen.getByLabelText("API Key")).toHaveValue("restored-secret");
    expect(
      within(screen.getByTestId("models-commit")).getByText("待保存"),
    ).toBeVisible();
  });

  it("surfaces only a generic partial warning from an atomic apply", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    let reads = 0;
    ports.providers.getSummary = vi.fn(async () => ({
      providers:
        ++reads > 1
          ? {
              [QUICK_SETUP_PROVIDER_IDS.codex]: {
                id: QUICK_SETUP_PROVIDER_IDS.codex,
                name: "Fixture",
                connection: {
                  baseUrl: "https://partial.example/v1",
                  modelId: "gpt-partial",
                  protocol: "responses" as const,
                },
              },
            }
          : {},
      currentId: QUICK_SETUP_PROVIDER_IDS.codex,
      writeTargets: [...TEST_PROVIDER_WRITE_TARGETS],
    }));
    const warningJob: ChangeJobSnapshot = {
      ...succeededCodexJob(),
      status: "warning",
      resultCode: "applied_with_warning",
    };
    stubCodexSavePlan(ports, warningJob);
    ports.changePlans.createCodexProviderUpsertPlan = vi.fn(async () => ({
      ...changePlanUpsertWire,
      risks: [
        ...changePlanUpsertWire.risks,
        { code: "CODEX_WEBSOCKET_NON_GPT_MODEL", severity: "warning" },
      ],
    }));
    renderPage(ports, "codex");

    await screen.findByTestId("provider-status");
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://partial.example/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "partial-secret");
    await user.type(screen.getByLabelText("模型 ID"), "gpt-partial");
    await user.click(
      screen.getByRole("button", { name: "保存并设为当前配置" }),
    );
    await expectSavePreview();
    expect(
      await screen.findByText("当前模型可能与此连接方式不兼容，请确认后使用。"),
    ).toBeVisible();
    await user.click(screen.getByRole("button", { name: "应用更改" }));

    await screen.findByText("模型设置已保存并设为当前配置");
    expect(screen.getByText(/部分设置仍需确认/)).toBeVisible();
    expect(screen.getByLabelText("API Key")).toHaveValue("");
    expect(document.body).not.toHaveTextContent("partial-secret");
    expect(ports.providers.applyQuickSetupWithResult).not.toHaveBeenCalled();
    expect(ports.providers.getSummary).toHaveBeenCalledTimes(2);
  });

  it("does not claim current Provider when the authoritative reread disagrees", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.providers.getSummary = vi.fn(async () => ({
      providers: {},
      currentId: "another-provider",
      writeTargets: [...TEST_PROVIDER_WRITE_TARGETS],
    }));
    stubCodexSavePlan(ports);
    renderPage(ports, "codex");

    await screen.findByTestId("provider-status");
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://unconfirmed.example/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "unconfirmed-secret");
    await user.type(screen.getByLabelText("模型 ID"), "gpt-unconfirmed");
    await user.click(
      screen.getByRole("button", { name: "保存并设为当前配置" }),
    );
    expect(ports.changePlans.applyChangePlan).not.toHaveBeenCalled();
    await user.click(await screen.findByRole("button", { name: "应用更改" }));

    expect(await screen.findByText("模型设置已保存，待确认")).toBeVisible();
    expect(
      screen.queryByText("模型设置已保存并设为当前配置"),
    ).not.toBeInTheDocument();
    expect(screen.getByLabelText("API Key")).toHaveValue("unconfirmed-secret");
  });

  it("clears unsaved WorkBuddy fields when the target panel unmounts", async () => {
    const user = userEvent.setup();
    const ports = workBuddyPorts();
    renderPage(ports, "workbuddy");

    await screen.findByText("已有第三方模型数量");
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://keep.example/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "keep-secret");
    await user.click(screen.getByTestId("model-target-qoderwork"));
    expect(
      await screen.findByRole("heading", { name: "QoderWork CN" }),
    ).toBeVisible();
    expect(document.body).not.toHaveTextContent("keep-secret");

    await user.click(screen.getByTestId("model-target-workbuddy"));
    expect(screen.getByLabelText("服务地址")).toHaveValue("");
    expect(screen.getByLabelText("API Key")).toHaveValue("");
    expect(JSON.stringify(localStorage)).not.toContain("keep-secret");
    expect(JSON.stringify(sessionStorage)).not.toContain("keep-secret");
  });

  it("remounts the TRAE observation panel from authoritative data", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.catalog.get = vi.fn(async () => catalog());
    ports.traeWork.getModelIds = vi.fn(async () => ({
      modelIds: ["custom-keep"],
      revision: "revision-1",
      truncated: false,
    }));
    localStorage.clear();
    sessionStorage.clear();
    const view = renderPage(ports, "trae");

    expect(
      await screen.findByRole("region", { name: "TRAE Work CN 模型设置" }),
    ).toBeVisible();
    expect(screen.queryByLabelText("API Key")).not.toBeInTheDocument();

    expect(screen.getByTestId("model-target-trae")).toHaveAttribute(
      "data-muted",
      "true",
    );
    await user.click(screen.getByTestId("model-target-qoderwork"));
    expect(screen.queryByLabelText("API Key")).not.toBeInTheDocument();
    expect(screen.queryByTestId("model-target-trae")).not.toBeInTheDocument();
    view.unmount();

    const reopened = renderPage(ports, "trae");
    expect(
      await screen.findByRole("region", { name: "TRAE Work CN 模型设置" }),
    ).toBeVisible();
    expect(
      screen.getByText(
        "自定义模型需在 TRAE Work CN 中添加。FyAgent 不会写入其本地模型配置。",
      ),
    ).toBeVisible();
    expect(screen.queryByLabelText("服务地址")).not.toBeInTheDocument();
    expect(screen.queryByLabelText("API Key")).not.toBeInTheDocument();
    expect(ports.traeWork.getModelIds).toHaveBeenCalled();
    reopened.unmount();
  });

  it("warns only when Claude pathname has an explicit v1 segment", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.providers.getSummary = vi.fn(async () => ({
      providers: {},
      currentId: "",
      writeTargets: [...TEST_PROVIDER_WRITE_TARGETS],
    }));
    renderPage(ports, "claude");

    await screen.findByTestId("provider-status");
    const url = screen.getByLabelText("服务地址");
    expect(url).toHaveAttribute("placeholder", "https://gateway.example");
    await user.type(url, "https://v1.example.com/anthropic");
    expect(screen.queryByText(/\/v1\/v1\/XXXX/)).not.toBeInTheDocument();
    await user.clear(url);
    await user.type(url, "https://gateway.example/v1");
    expect(
      screen.getByText(
        "服务地址已包含 /v1。Claude 会继续追加版本路径，可能请求到 /v1/v1/…。通常应填写不含末尾 /v1 的地址；请按服务商文档确认。",
      ),
    ).toBeVisible();
    expect(
      screen.getByRole("button", { name: "保存并设为当前配置" }),
    ).toBeEnabled();
  });

  it("probes a selected model after IDs exist on WorkBuddy, Provider, and OpenCode", async () => {
    const user = userEvent.setup();
    const probed = {
      requestId: null,
      terminal: "completed" as const,
      requestCount: 1,
      retryCount: 0,
      inputMode: "compatibility" as const,
      success: false,
      status: "failed" as const,
      message: 'HTTP 401: {"error":{"message":"invalid api key"}}',
      responseTimeMs: 22,
      httpStatus: 401,
      modelUsed: "gpt-test",
      errorCategory: null,
    };
    const ports = createBrowserFeaturePorts();
    ports.workbuddy.getStatus = vi.fn<FeaturePorts["workbuddy"]["getStatus"]>(
      async () => ({
        path: "C:/redacted/models.json",
        exists: true,
        backupPath: "C:/redacted/models.json.backup",
        modelCount: 0,
        revision: "revision-1",
        backupExists: false,
        format: "objectRoot",
      }),
    );
    ports.workbuddy.getModelIds = vi.fn(async () => ({
      ids: [],
      revision: "revision-1",
    }));
    ports.workbuddy.checkModel = vi.fn(async (request) => ({
      ...probed,
      requestId: request.requestId,
    }));
    ports.providers.getSummary = vi.fn(async () => ({
      providers: {},
      currentId: "",
      writeTargets: [...TEST_PROVIDER_WRITE_TARGETS],
    }));
    ports.providers.checkModel = vi.fn(async (request) => ({
      ...probed,
      requestId: request.requestId,
    }));
    ports.opencodeModels.getSnapshot = vi.fn(async () => ({
      providers: [],
      revision: "revision-1",
      ...TEST_OPENCODE_SNAPSHOT_META,
    }));
    ports.opencodeModels.checkModel = vi.fn(async (request) => ({
      ...probed,
      requestId: request.requestId,
    }));

    const workbuddyView = renderPage(ports, "workbuddy");
    await screen.findByText("已有第三方模型数量");
    expect(
      screen.queryByRole("button", { name: "测试连通" }),
    ).not.toBeInTheDocument();
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://draft.example/anthropic",
    );
    await user.type(screen.getByLabelText("API Key"), "wb-key");
    await user.type(screen.getByLabelText("自定义模型 ID"), "gpt-test");
    await user.click(screen.getByRole("button", { name: "填入" }));
    await user.click(screen.getByRole("button", { name: "测试连通" }));
    const workbuddyDialog = await screen.findByRole("dialog");
    await user.click(
      within(workbuddyDialog).getByRole("button", { name: "gpt-test" }),
    );
    await user.click(
      within(workbuddyDialog).getByRole("button", { name: "开始测试" }),
    );
    expect(ports.workbuddy.checkModel).toHaveBeenCalledWith({
      requestId: expect.stringMatching(
        /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/u,
      ),
      app: "workbuddy",
      baseUrl: "https://draft.example/anthropic",
      apiKey: "wb-key",
      modelId: "gpt-test",
    });
    expect(await screen.findByText("连通测试失败")).toBeVisible();
    expect(screen.getByText(/invalid api key/)).toBeVisible();
    workbuddyView.unmount();

    const codexView = renderPage(ports, "codex");
    await screen.findByTestId("provider-status");
    expect(screen.getByRole("button", { name: "拉取模型" })).toBeVisible();
    expect(
      screen.queryByRole("button", { name: "测试连通" }),
    ).not.toBeInTheDocument();
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://codex.example/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "codex-key");
    await user.type(screen.getByLabelText("模型 ID"), "gpt-test");
    await user.click(screen.getByRole("button", { name: "测试连通" }));
    const codexDialog = await screen.findByRole("dialog");
    await user.click(
      within(codexDialog).getByRole("button", { name: "gpt-test" }),
    );
    await user.click(
      within(codexDialog).getByRole("button", { name: "开始测试" }),
    );
    expect(ports.providers.checkModel).toHaveBeenCalledWith({
      requestId: expect.stringMatching(
        /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/u,
      ),
      app: "codex",
      baseUrl: "https://codex.example/v1",
      apiKey: "codex-key",
      modelId: "gpt-test",
      codexImageExtension: false,
      protocol: "responses",
    });
    expect(screen.queryByText(/\/v1\/v1\/XXXX/)).not.toBeInTheDocument();
    codexView.unmount();

    renderPage(ports, "opencode");
    await screen.findByRole("region", { name: "OpenCode 模型设置" });
    expect(
      screen.queryByRole("button", { name: "测试连通" }),
    ).not.toBeInTheDocument();
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://opencode.example/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "oc-key");
    await user.type(screen.getByLabelText("自定义模型 ID"), "gpt-test");
    await user.click(screen.getByRole("button", { name: "填入" }));
    await user.click(screen.getByRole("button", { name: "测试连通" }));
    const opencodeDialog = await screen.findByRole("dialog");
    await user.click(
      within(opencodeDialog).getByRole("button", { name: "gpt-test" }),
    );
    await user.click(
      within(opencodeDialog).getByRole("button", { name: "开始测试" }),
    );
    expect(ports.opencodeModels.checkModel).toHaveBeenCalledWith({
      requestId: expect.stringMatching(
        /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/u,
      ),
      app: "opencode",
      baseUrl: "https://opencode.example/v1",
      apiKey: "oc-key",
      modelId: "gpt-test",
    });
  });
});

describe("production API presets", () => {
  beforeEach(() => {
    resetUndoToastStore();
  });

  it("fills the real form without network or writes and preserves Chat in the preview request", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.providers.getSummary = vi.fn(async () => ({
      providers: {},
      currentId: "",
      writeTargets: [...TEST_PROVIDER_WRITE_TARGETS],
    }));
    ports.providers.fetchModels = vi.fn();
    ports.providers.checkModel = vi.fn();
    ports.changePlans.createCodexProviderUpsertPlan = vi.fn(async () => {
      throw new Error("preview unavailable");
    });
    renderPage(ports, "codex");
    await screen.findByTestId("provider-status");
    await user.type(screen.getByLabelText("API Key"), "previous-product-key");
    await user.selectOptions(
      screen.getByLabelText("服务商预设"),
      "aliyun-coding",
    );
    expect(screen.getByLabelText("服务地址")).toHaveValue(
      "https://coding.dashscope.aliyuncs.com/v1",
    );
    expect(screen.getByLabelText("API 协议")).toHaveValue("chat");
    expect(screen.getByLabelText("API Key")).toHaveValue("");
    expect(screen.getByLabelText("启用 WebSocket 传输")).toBeDisabled();
    expect(screen.getByRole("button", { name: "拉取模型" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "测试连通" })).toBeDisabled();
    expect(ports.providers.fetchModels).not.toHaveBeenCalled();
    expect(ports.providers.checkModel).not.toHaveBeenCalled();
    expect(
      ports.changePlans.createCodexProviderUpsertPlan,
    ).not.toHaveBeenCalled();
    await user.click(
      screen.getByRole("button", { name: "保存并设为当前配置" }),
    );
    expect(
      ports.changePlans.createCodexProviderUpsertPlan,
    ).not.toHaveBeenCalled();
    expect(
      screen.queryByRole("dialog", { name: "保存前确认" }),
    ).not.toBeInTheDocument();
    await user.type(screen.getByLabelText("API Key"), "sk-sp-fixture");
    await user.click(
      screen.getByRole("button", { name: "保存并设为当前配置" }),
    );
    await waitFor(() =>
      expect(
        ports.changePlans.createCodexProviderUpsertPlan,
      ).toHaveBeenCalledWith(
        expect.objectContaining({
          protocol: "chat",
          baseUrl: "https://coding.dashscope.aliyuncs.com/v1",
          apiKey: "sk-sp-fixture",
          modelId: "qwen3.7-plus",
        }),
      ),
    );
    // Failed preview retains editable public values. Native config was not applied.
    expect(screen.getByLabelText("配置名称")).toHaveValue(
      "阿里百炼 · Coding Plan",
    );
    expect(screen.getByLabelText("模型 ID")).toHaveValue("qwen3.7-plus");
    expect(screen.getByLabelText("API 协议")).toHaveValue("chat");
  });

  it("requires an explicit saved-source fill and carries its real protocol without a key", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.providers.getSummary = vi.fn(async () => ({
      providers: {
        saved: {
          id: "saved",
          name: "Saved Chat",
          connection: {
            baseUrl: "https://saved.example/v1",
            modelId: "saved-model",
            protocol: "chat" as const,
          },
        },
      },
      currentId: "saved",
      writeTargets: [...TEST_PROVIDER_WRITE_TARGETS],
    }));
    ports.providers.fetchModels = vi.fn();
    ports.providers.checkModel = vi.fn();
    ports.changePlans.createCodexProviderUpsertPlan = vi.fn();
    renderPage(ports, "codex");
    await screen.findByTestId("provider-status");
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://draft.example/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "draft-fixture");
    await user.selectOptions(
      screen.getByLabelText("从已保存配置填入"),
      "saved",
    );
    expect(screen.getByLabelText("服务地址")).toHaveValue(
      "https://draft.example/v1",
    );
    await user.click(screen.getByRole("button", { name: "填入表单" }));
    expect(screen.getByLabelText("服务地址")).toHaveValue(
      "https://saved.example/v1",
    );
    expect(screen.getByLabelText("模型 ID")).toHaveValue("saved-model");
    expect(screen.getByLabelText("API 协议")).toHaveValue("chat");
    expect(screen.getByLabelText("API Key")).toHaveValue("");
    expect(ports.providers.fetchModels).not.toHaveBeenCalled();
    expect(ports.providers.checkModel).not.toHaveBeenCalled();
    expect(
      ports.changePlans.createCodexProviderUpsertPlan,
    ).not.toHaveBeenCalled();
    await user.selectOptions(screen.getByLabelText("API 协议"), "responses");
    expect(screen.getByLabelText("服务地址")).toHaveValue(
      "https://saved.example/v1",
    );
  });

  it.each(["apply", "readback", "replay"] as const)(
    "preserves recovery_required write blocking when switching targets during Codex %s",
    async (stage) => {
      const user = userEvent.setup();
      const ports = createBrowserFeaturePorts();
      ports.providers.getSummary = vi.fn(async () => ({
        providers: {},
        currentId: "",
        writeTargets: [...TEST_PROVIDER_WRITE_TARGETS],
      }));
      const recoveryJob: ChangeJobSnapshot = {
        ...succeededCodexJob(),
        status: "failed",
        resultCode: "recovery_required",
        recoveryState: "recovery_required",
        resources: [
          { kind: "provider_db_current", status: "matched", code: "ok" },
          { kind: "device_current", status: "matched", code: "ok" },
          { kind: "target_definition", status: "unavailable", code: "unknown" },
          {
            kind: "codex_live_projection",
            status: "unavailable",
            code: "unknown",
          },
        ],
      };
      let release!: () => void;
      const gate = new Promise<void>((resolve) => {
        release = resolve;
      });
      ports.changePlans.createCodexProviderUpsertPlan = vi.fn(
        async () => changePlanUpsertWire,
      );
      ports.changePlans.applyChangePlan = vi.fn(async () => {
        if (stage === "readback") {
          return {
            kind: "admitted" as const,
            job: {
              ...succeededCodexJob(),
              revision: 1,
              status: "running" as const,
              resultCode: "running" as const,
            },
          };
        }
        await gate;
        return stage === "replay"
          ? { kind: "idempotent_replay" as const, job: recoveryJob }
          : { kind: "admitted" as const, job: recoveryJob };
      });
      ports.changePlans.getChangeJob = vi.fn(async () => {
        await gate;
        return recoveryJob;
      });
      renderPage(ports, "codex");

      await screen.findByTestId("provider-status");
      expect(
        screen.getByText(
          "本地配置文件与备份包内含明文密钥，请勿分享这些文件。",
        ),
      ).toBeVisible();
      await user.type(
        screen.getByLabelText("服务地址"),
        "https://unmount.example/v1",
      );
      await user.type(screen.getByLabelText("API Key"), "unmount-secret");
      await user.type(screen.getByLabelText("模型 ID"), "gpt-unmount");
      await user.click(
        screen.getByRole("button", { name: "保存并设为当前配置" }),
      );
      expect(ports.changePlans.applyChangePlan).not.toHaveBeenCalled();
      await user.click(await screen.findByRole("button", { name: "应用更改" }));
      await waitFor(() =>
        expect(ports.changePlans.applyChangePlan).toHaveBeenCalledTimes(1),
      );

      if (stage === "readback")
        expect(ports.changePlans.getChangeJob).toHaveBeenCalledOnce();
      // Leave the form before the native receipt carrying recovery_required returns.
      await user.click(screen.getByTestId("model-target-claude"));
      await screen.findByRole("heading", { name: "Claude Code" });

      await act(async () => release());

      // Switch back to Codex: writes must stay blocked in parent ModelsPage.
      await user.click(screen.getByTestId("model-target-codex"));
      await screen.findByRole("heading", { name: "Codex" });
      await waitFor(() => {
        expect(
          screen.getByRole("button", { name: "暂时无法确认当前设置" }),
        ).toBeDisabled();
      });
    },
  );

  it("keeps header Save disabled when an empty input is edited and cleared back to blank (#471) and marks first-use guide done on real save", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    let currentId = "";
    ports.providers.getSummary = vi.fn(async () => ({
      providers: currentId
        ? {
            [currentId]: {
              id: currentId,
              name: "FyAgent Codex",
              connection: {
                baseUrl: "https://api.deepseek.com/v1",
                modelId: "gpt-5.4",
                protocol: "responses" as const,
              },
            },
          }
        : {},
      currentId,
      writeTargets: [...TEST_PROVIDER_WRITE_TARGETS],
    }));
    ports.settings.dismissFirstUseGuide = vi.fn(
      async () => "dismissed" as const,
    );
    const job = succeededCodexJob();
    ports.changePlans.createCodexProviderUpsertPlan = vi.fn(
      async () => changePlanUpsertWire,
    );
    ports.changePlans.applyChangePlan = vi.fn(async () => {
      currentId = QUICK_SETUP_PROVIDER_IDS.codex;
      return { kind: "admitted" as const, job };
    });
    ports.changePlans.getChangeJob = vi.fn(async () => job);
    renderPage(ports, "codex");

    await screen.findByTestId("provider-status");
    const saveButton = screen.getByRole("button", {
      name: "保存并设为当前配置",
    });
    expect(saveButton).toBeDisabled();

    // Typing then clearing back to blank must restore clean baseline.
    await user.type(screen.getByLabelText("服务地址"), "https://tmp");
    expect(saveButton).toBeEnabled();
    await user.clear(screen.getByLabelText("服务地址"));
    expect(saveButton).toBeDisabled();

    // Completing a real save marks first-use guide completed.
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://api.deepseek.com/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "sk-done");
    await user.type(screen.getByLabelText("模型 ID"), "gpt-5.4");
    await user.click(saveButton);
    expect(ports.changePlans.applyChangePlan).not.toHaveBeenCalled();
    await user.click(await screen.findByRole("button", { name: "应用更改" }));

    await screen.findByText("模型设置已保存并设为当前配置");
    await waitFor(() => {
      expect(ports.settings.dismissFirstUseGuide).toHaveBeenCalledTimes(1);
    });
    expect(saveButton).toBeDisabled();
  });

  it("discards an outdated WorkBuddy preview on edit and preserves the new draft when confirmation loses its receipt", async () => {
    const user = userEvent.setup();
    const ports = workBuddyPorts();
    stubWorkBuddySavePlan(ports, succeededWorkBuddyJob(), {
      ...changePlanWorkBuddyWire,
      risks: [],
    });
    vi.mocked(ports.changePlans.applyChangePlan).mockRejectedValueOnce(
      new Error("untrusted-apply-detail"),
    );
    renderPage(ports, "workbuddy");
    await screen.findByText("已有第三方模型数量");
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://workbuddy.example/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "wb-draft-secret");
    await user.type(screen.getByLabelText("自定义模型 ID"), "original-model");
    const save = screen.getByRole("button", { name: "保存并应用" });
    await user.click(save);
    await expectSavePreview();
    await user.type(screen.getByLabelText("自定义模型 ID"), "edited-model");
    expect(screen.queryByRole("button", { name: "应用更改" })).toBeNull();
    expect(ports.changePlans.applyChangePlan).not.toHaveBeenCalled();
    await user.click(save);
    await expectSavePreview();
    expect(ports.changePlans.createWorkBuddySavePlan).toHaveBeenLastCalledWith(
      expect.objectContaining({
        manualModelIds: ["original-model", "edited-model"],
      }),
    );
    await user.click(screen.getByRole("button", { name: "应用更改" }));
    await screen.findByText("无法确认当前配置");
    await user.click(screen.getByRole("button", { name: "关闭" }));
    expect(save).toBeDisabled();
    expect(screen.getByLabelText("API Key")).toHaveValue("wb-draft-secret");
    expect(document.body).not.toHaveTextContent("untrusted-apply-detail");
    expect(ports.changePlans.applyChangePlan).toHaveBeenCalledOnce();
    expect(ports.workbuddy.saveModels).not.toHaveBeenCalled();
    expect(getUndoToastsSnapshot()).toHaveLength(0);
  });

  it("requires confirmation of a notice-only WorkBuddy API model plan, preserves the draft on cancel and offers undo after applying", async () => {
    const user = userEvent.setup();
    const ports = workBuddyPorts();
    const snapshotId = "22222222-2222-4222-8222-222222222201";
    const noticeOnlyPlan = {
      ...changePlanWorkBuddyWire,
      risks: [
        { code: "local_configuration_write", severity: "notice" as const },
      ],
    };
    const job = { ...succeededWorkBuddyJob(), snapshotId };
    stubWorkBuddySavePlan(ports, job, noticeOnlyPlan);
    renderPage(ports, "workbuddy");

    await screen.findByText("已有第三方模型数量");
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://workbuddy.example/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "wb-silent-secret");
    await user.type(screen.getByLabelText("自定义模型 ID"), "new-wb-model");
    await user.click(screen.getByRole("button", { name: "保存并应用" }));

    expect(ports.changePlans.applyChangePlan).not.toHaveBeenCalled();
    await expectSavePreview();
    expect(getUndoToastsSnapshot()).toHaveLength(0);
    expect(screen.getByRole("heading", { name: "本次变更摘要" })).toHaveFocus();
    await user.click(screen.getByRole("button", { name: "关闭" }));
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "保存并应用" })).toHaveFocus(),
    );
    expect(screen.getByLabelText("API Key")).toHaveValue("wb-silent-secret");
    expect(ports.changePlans.applyChangePlan).not.toHaveBeenCalled();
    expect(ports.workbuddy.saveModels).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", { name: "保存并应用" }));
    await expectSavePreview();
    const confirm = screen.getByRole("button", { name: "应用更改" });
    fireEvent.click(confirm);
    fireEvent.click(confirm);
    await screen.findByText("WorkBuddy 模型配置已保存");
    expect(ports.changePlans.applyChangePlan).toHaveBeenCalledTimes(1);
    expect(ports.changePlans.applyChangePlan).toHaveBeenCalledWith({
      planId: noticeOnlyPlan.planId,
      planDigest: noticeOnlyPlan.planDigest,
    });
    expect(getUndoToastsSnapshot()).toEqual([
      expect.objectContaining({ snapshotId, apps: ["workbuddy"] }),
    ]);
  });

  it("applies Grok Build quick setup in one click with silent snapshot and undo toast", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    const snapshotId = "33333333-3333-4333-8333-333333333301";
    let currentId = "";
    ports.providers.getSummary = vi.fn(async () => ({
      providers: currentId
        ? {
            [currentId]: {
              id: currentId,
              name: "Fixture",
              connection: {
                baseUrl: "https://grok.example/v1",
                modelId: "grok-4",
                protocol: "responses" as const,
              },
            },
          }
        : {},
      currentId,
      writeTargets: [...TEST_PROVIDER_WRITE_TARGETS],
    }));
    ports.providers.applyQuickSetupWithResult = vi.fn(async () => {
      currentId = QUICK_SETUP_PROVIDER_IDS.grokbuild;
      return {
        snapshotId,
        value: { warnings: [] },
        liveConfigChanged: true,
        app: "grokbuild" as const,
      };
    });
    renderPage(ports, "grokbuild");

    await screen.findByTestId("provider-status");
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://grok.example/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "grok-secret");
    await user.type(screen.getByLabelText("模型 ID"), "grok-4");
    await user.click(
      screen.getByRole("button", { name: "保存并设为当前配置" }),
    );

    await screen.findByText("模型设置已保存并设为当前配置");
    expect(screen.queryByRole("dialog", { name: "保存前确认" })).toBeNull();
    expect(ports.providers.applyQuickSetupWithResult).toHaveBeenCalledTimes(1);
    const grokWrite = vi.mocked(ports.providers.applyQuickSetupWithResult).mock
      .calls[0]?.[2] as WriteRequest;
    expect(grokWrite).toEqual(
      expect.objectContaining({
        operationId: expect.any(String),
        requestDigest: expect.any(String),
        targetId: "grokbuild",
        expectedRevision: "unversioned",
        previewId: grokWrite.operationId,
      }),
    );
    expect(getUndoToastsSnapshot()).toEqual([
      expect.objectContaining({ snapshotId, apps: ["grokbuild"] }),
    ]);
  });

  it("prefers receipt.outcome over legacy provider code, preserves draft & key on retryable failures with idempotent WriteRequest, and blocks writes on rollback_failed or unknown", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.providers.getSummary = vi.fn(async () => ({
      providers: {},
      currentId: "",
      writeTargets: [...TEST_PROVIDER_WRITE_TARGETS],
    }));

    const preWriteNotWritten: TargetReceipt = {
      targetId: "grokbuild",
      stage: "PathPolicy",
      reason: "path_rejected",
      outcome: "not_written",
      beforeRevision: "unversioned",
    };
    const rollbackVerified: TargetReceipt = {
      targetId: "grokbuild",
      stage: "Write",
      reason: "write_failed",
      outcome: "rollback_verified",
      beforeRevision: "unversioned",
      afterRevision: "unversioned",
    };
    const rollbackFailed: TargetReceipt = {
      targetId: "grokbuild",
      stage: "Rollback",
      reason: "rollback_failed",
      outcome: "rollback_failed",
      beforeRevision: "unversioned",
    };
    ports.providers.applyQuickSetupWithResult = vi
      .fn()
      .mockRejectedValueOnce(
        new WriteReceiptCommandError({
          code: "APPLY_FAILED_ROLLED_BACK",
          receipt: preWriteNotWritten,
        }),
      )
      .mockRejectedValueOnce(
        new WriteReceiptCommandError({
          code: "APPLY_FAILED_ROLLED_BACK",
          receipt: rollbackVerified,
        }),
      )
      .mockRejectedValueOnce(
        new WriteReceiptCommandError({
          code: "ROLLBACK_PARTIAL_STATE_UNKNOWN",
          receipt: rollbackFailed,
        }),
      );

    renderPage(ports, "grokbuild");
    await screen.findByTestId("provider-status");
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://grok.example/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "grok-retry-secret-1");
    await user.type(screen.getByLabelText("模型 ID"), "grok-4");
    await user.click(
      screen.getByRole("button", { name: "保存并设为当前配置" }),
    );

    // 1. Legacy APPLY_FAILED_ROLLED_BACK with not_written receipt -> shows 本次未写入, keeps API key
    expect(await screen.findByText("本次未写入")).toBeVisible();
    expect(screen.queryByText("未能保存设置，已恢复原配置")).toBeNull();
    expect(screen.getByLabelText("API Key")).toHaveValue("grok-retry-secret-1");

    // 2. Clicking 重试 mints a fresh operationId instead of replaying cached failure
    await user.click(screen.getByRole("button", { name: "重试" }));
    expect(await screen.findByText("已验证恢复原配置")).toBeVisible();
    expect(screen.getByLabelText("API Key")).toHaveValue("grok-retry-secret-1");
    const firstWrite = vi.mocked(ports.providers.applyQuickSetupWithResult).mock
      .calls[0]?.[2] as WriteRequest;
    const retryWrite = vi.mocked(ports.providers.applyQuickSetupWithResult).mock
      .calls[1]?.[2] as WriteRequest;
    expect(retryWrite.operationId).not.toBe(firstWrite.operationId);

    // 3. Editing form starts a new operationId; rollback_failed blocks writes while preserving API key
    await user.type(screen.getByLabelText("模型 ID"), "-next");
    await user.click(
      screen.getByRole("button", { name: "保存并设为当前配置" }),
    );
    expect(await screen.findByText("恢复失败")).toBeVisible();
    expect(screen.getByText("保存失败，且恢复原配置未完成")).toBeVisible();
    const thirdWrite = vi.mocked(ports.providers.applyQuickSetupWithResult).mock
      .calls[2]?.[2] as WriteRequest;
    expect(thirdWrite.operationId).not.toBe(retryWrite.operationId);
    expect(screen.getByLabelText("API Key")).toHaveValue("grok-retry-secret-1");
    expect(document.body.textContent).not.toContain("grok-retry-secret-1");
    expect(
      screen.getByRole("button", { name: "暂时无法确认当前设置" }),
    ).toBeDisabled();
    expect(screen.queryByRole("button", { name: "重试" })).toBeNull();
  });

  it("clears stale quick-setup validation errors when ProviderModesPanel switches providers", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    const snapshotId = "44444444-4444-4444-8444-444444444401";
    let currentId = "p1";
    const providerList = {
      p1: {
        id: "p1",
        name: "Supplier One",
        category: "custom" as const,
        settingsConfig: {
          env: {
            ANTHROPIC_BASE_URL: "https://one.example",
            ANTHROPIC_MODEL: "claude-sonnet-4-6",
          },
        },
      },
      p2: {
        id: "p2",
        name: "Supplier Two",
        category: "custom" as const,
        settingsConfig: {
          env: {
            ANTHROPIC_BASE_URL: "https://two.example",
            ANTHROPIC_MODEL: "claude-opus-4-6",
          },
        },
      },
    };
    ports.providers.getSummary = vi.fn(async () => ({
      providers: {
        p1: { id: "p1", name: "Supplier One", modelId: "claude-sonnet-4-6" },
        p2: { id: "p2", name: "Supplier Two", modelId: "claude-opus-4-6" },
      },
      currentId,
      writeTargets: [...TEST_PROVIDER_WRITE_TARGETS],
    }));
    ports.providers.getAll = vi.fn(async () => providerList);
    ports.providers.getMode = vi.fn(async () => ({
      mode: "direct" as const,
      attached: false,
      directProviderId: currentId,
      routeProviderId: currentId,
    }));
    ports.providers.getStack = vi.fn(async () => ({
      active: false,
      members: [],
    }));
    ports.providers.setMode = vi.fn(async () => undefined);
    ports.providers.switch = vi.fn(async (id: string) => {
      currentId = id;
      return {
        snapshotId,
        value: { warnings: [] },
        liveConfigChanged: true,
        app: "claude" as const,
      };
    });
    renderPage(ports, "claude");

    await screen.findByText("Supplier Two");
    // Trigger a validation error in the quick-setup form (invalid URL, missing key/model).
    await user.type(screen.getByLabelText("服务地址"), "not-a-url");
    await user.click(
      screen.getByRole("button", { name: "保存并设为当前配置" }),
    );
    expect(
      await screen.findByText(
        "请输入有效的 http(s) 服务地址（例如 https://api.anthropic.com，无需末尾 /v1）",
      ),
    ).toBeVisible();

    // Switching saved supplier in ProviderModesPanel clears quick-setup errors via onConfigChanged and notifies undo toast.
    await user.click(screen.getByRole("button", { name: "直连使用" }));
    await waitFor(() =>
      expect(
        screen.queryByText(
          "请输入有效的 http(s) 服务地址（例如 https://api.anthropic.com，无需末尾 /v1）",
        ),
      ).not.toBeInTheDocument(),
    );
    expect(getUndoToastsSnapshot()).toEqual([
      expect.objectContaining({ snapshotId, apps: ["claude"] }),
    ]);
  });

  it("opens SourceSetupDialog from an official-only target without selecting official-only software for API key setup and links to TRAE read-only view", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    renderPage(ports, "qoderwork");

    expect(
      await screen.findByRole("region", { name: "QoderWork CN 模型设置" }),
    ).toBeVisible();

    await user.click(screen.getByRole("button", { name: "新增来源" }));
    const dialog = await screen.findByRole("dialog", { name: "新增来源" });
    await user.click(
      within(dialog).getByRole("radio", { name: /填自己的 API Key/ }),
    );
    await user.click(
      within(dialog).getByRole("radio", { name: /为单款软件单独填写 API Key/ }),
    );
    const picker = within(dialog).getByRole("radiogroup", {
      name: "选择要配置的软件",
    });
    expect(
      within(picker).getByRole("radio", { name: "WorkBuddy" }),
    ).toHaveAttribute("aria-checked", "true");
    expect(
      within(picker).queryByRole("radio", { name: "QoderWork CN" }),
    ).not.toBeInTheDocument();

    await user.click(
      within(dialog).getByRole("button", {
        name: "查看只读模型：TRAE Work CN",
      }),
    );
    expect(
      await screen.findByRole("region", { name: "TRAE Work CN 模型设置" }),
    ).toBeVisible();
    expect(
      screen.queryByRole("dialog", { name: "新增来源" }),
    ).not.toBeInTheDocument();
  });

  it("blocks closing PresetBatchDrawer during delayed applyBatchSetup and preserves unknown/rollback_failed reconciliation across close and reopen until explicit readback", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.agentInstallReadiness.get = vi.fn(async (agentId) => ({
      configurationEligibility: {
        state: "eligible" as const,
        evidence:
          agentId === "claude-code" ||
          agentId === "omp" ||
          agentId === "grokbuild"
            ? ("cli_runnable" as const)
            : ("installation_detected" as const),
      },
      contractVersion: 5 as const,
      agentId,
      reviewedAt: "2026-08-20",
      installState: "installed" as const,
      inventoryState: "single" as const,
      requiresTargetSelection: false,
      updateState: "up_to_date" as const,
      releaseId: null,
      localVersion: "1.0.0",
      remoteVersion: null,
      authOwnership:
        agentId === "codex"
          ? ("fyagent_managed" as const)
          : ("agent_owned" as const),
      authState: "unknown" as const,
      sourceKind:
        agentId === "codex"
          ? ("codex_desktop" as const)
          : agentId === "claude-code" ||
              agentId === "omp" ||
              agentId === "grokbuild"
            ? ("cli_tooling" as const)
            : ("managed_desktop" as const),
      allowedActions: [],
      reasonCodes: [],
    }));
    let version = "1".repeat(64);
    let codexReadable = false;
    ports.providers.getSummary = vi.fn(async (app) => {
      if (app === "codex" && !codexReadable) {
        throw new Error("codex config unreadable");
      }
      return {
        recoveryRevision: version,
        providers: {},
        currentId: "",
        writeTargets: [
          {
            ...TEST_PROVIDER_WRITE_TARGETS[0],
            path:
              app === "claude"
                ? "~/.claude/settings.json"
                : "~/.codex/config.toml",
          },
        ],
        live: {
          target: app,
          state: "missing" as const,
          exists: false as const,
          connection: null,
        },
      };
    });
    ports.providers.previewBatchSetup = vi.fn<
      FeaturePorts["providers"]["previewBatchSetup"]
    >(async (req) => ({
      previewId: "page-delayed-preview-1",
      items: req.targets.map((item) => ({
        target: item.target,
        paths: [
          item.target === "claude"
            ? "~/.claude/settings.json"
            : "~/.codex/config.toml",
        ],
        baseUrl: item.baseUrl,
        modelId: item.modelId,
        ready: true,
      })),
    }));
    let resolveApply!: (
      value: Awaited<ReturnType<FeaturePorts["providers"]["applyBatchSetup"]>>,
    ) => void;
    ports.providers.applyBatchSetup = vi.fn<
      FeaturePorts["providers"]["applyBatchSetup"]
    >(
      () =>
        new Promise((resolve) => {
          resolveApply = resolve;
        }),
    );

    renderPage(ports, "claude");
    await user.click(
      await screen.findByRole("button", { name: "一键配置主流大模型" }),
    );
    const batchDialog = await screen.findByRole("dialog", {
      name: "一键配置主流大模型",
    });
    const claudeBox = within(batchDialog).getByRole("checkbox", {
      name: "Claude Code",
    });
    const codexBox = within(batchDialog).getByRole("checkbox", {
      name: "Codex",
    });
    await waitFor(() => expect(claudeBox).toBeEnabled());
    await user.click(claudeBox);
    await user.click(codexBox);
    await user.type(
      within(batchDialog).getByPlaceholderText(/粘贴 .* API Key/),
      "sk-page-delayed-apply-1",
    );
    await user.click(
      within(batchDialog).getByRole("button", { name: "预览改动范围" }),
    );
    await within(batchDialog).findByText("即将改动的配置文件");
    await user.click(
      within(batchDialog).getByRole("button", { name: "确认一键写入" }),
    );
    await waitFor(() =>
      expect(ports.providers.applyBatchSetup).toHaveBeenCalledTimes(1),
    );

    // Escape & close are blocked while applyBatchSetup is pending
    await user.keyboard("{Escape}");
    expect(
      screen.getByRole("dialog", { name: "一键配置主流大模型" }),
    ).toBeVisible();
    expect(
      within(batchDialog).getByRole("button", { name: "关闭" }),
    ).toBeDisabled();

    await act(async () => {
      resolveApply({
        outcomes: [
          {
            target: "claude",
            status: "failed",
            message: "unknown",
            paths: ["~/.claude/settings.json"],
            receipt: {
              targetId: "claude",
              stage: "Readback",
              reason: "readback_failed",
              outcome: "unknown",
              beforeRevision: "unversioned",
            },
          },
          {
            target: "codex",
            status: "failed",
            message: "rollback_failed",
            paths: ["~/.codex/config.toml"],
            receipt: {
              targetId: "codex",
              stage: "Rollback",
              reason: "rollback_failed",
              outcome: "rollback_failed",
              beforeRevision: "unversioned",
            },
          },
        ],
      });
    });

    expect(await within(batchDialog).findByText("结果待确认")).toBeVisible();
    expect(within(batchDialog).getByText("恢复失败")).toBeVisible();

    // Now closing is allowed; underlying panel stays blocked and reopening still prompts reconciliation
    await user.click(within(batchDialog).getByRole("button", { name: "关闭" }));
    expect(
      await screen.findByRole("button", { name: "暂时无法确认当前设置" }),
    ).toBeDisabled();

    await user.click(
      screen.getByRole("button", { name: "一键配置主流大模型" }),
    );
    const reopened = await screen.findByRole("dialog", {
      name: "一键配置主流大模型",
    });
    expect(
      await within(reopened).findByText(
        "以下应用状态待确认或恢复未完成，已暂停写入：",
      ),
    ).toBeVisible();
    expect(within(reopened).getByText("结果待确认，已暂停写入")).toBeVisible();
    expect(within(reopened).getByText("恢复失败，已暂停写入")).toBeVisible();
    expect(
      within(reopened).getByRole("checkbox", { name: "Claude Code" }),
    ).toBeDisabled();
    expect(
      within(reopened).getByRole("checkbox", { name: "Codex" }),
    ).toBeDisabled();

    // Explicit readback unlocks Claude Code while Codex remains blocked until readable
    await user.click(
      within(reopened).getByRole("button", { name: "重新检查" }),
    );
    await waitFor(() =>
      expect(
        within(reopened).getByRole("checkbox", { name: "Claude Code" }),
      ).toBeEnabled(),
    );
    expect(
      within(reopened).getByRole("checkbox", { name: "Codex" }),
    ).toBeDisabled();

    codexReadable = true;
    await user.click(
      within(reopened).getByRole("button", { name: "重新检查" }),
    );
    // rollback_failed requires explicit user confirmation after reread before unlocking
    const confirmCodexBtn = await within(reopened).findByRole("button", {
      name: "已核对 Codex，解除限制",
    });
    expect(
      within(reopened).getByRole("checkbox", { name: "Codex" }),
    ).toBeDisabled();
    version = "2".repeat(64);
    await user.click(confirmCodexBtn);
    expect(
      await within(reopened).findByText(/核对后配置又有改动/),
    ).toBeVisible();
    expect(
      within(reopened).getByRole("checkbox", { name: "Codex" }),
    ).toBeDisabled();
    await user.click(
      within(reopened).getByRole("button", { name: "重新检查" }),
    );
    await user.click(
      await within(reopened).findByRole("button", {
        name: "已核对 Codex，解除限制",
      }),
    );
    await waitFor(() =>
      expect(
        within(reopened).getByRole("checkbox", { name: "Codex" }),
      ).toBeEnabled(),
    );
  });
});

describe("Models write guards (#495)", () => {
  beforeEach(() => {
    resetUndoToastStore();
  });

  function hangingAfter<T>(read: () => Promise<T>) {
    const state = { hang: false, startedAfterApply: false };
    const fn = vi.fn(() => {
      if (!state.hang) return read();
      state.startedAfterApply = true;
      return new Promise<T>(() => {});
    });
    return { state, fn };
  }

  async function fillWorkBuddyDraft(user: ReturnType<typeof userEvent.setup>) {
    await screen.findByText("已有第三方模型数量");
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://workbuddy.example/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "wb-495-secret");
    await user.type(screen.getByLabelText("自定义模型 ID"), "wb-495-model");
  }

  it.each(["page-owned", "panel-owned"] as const)(
    "keeps WorkBuddy saving blocked after an unconfirmed terminal job is dismissed (%s guard)",
    async (owner) => {
      const user = userEvent.setup();
      const ports = workBuddyPorts();
      stubWorkBuddySavePlan(
        ports,
        {
          ...succeededWorkBuddyJob(),
          status: "failed",
          resultCode: "recovery_required",
          recoveryState: "recovery_required",
        },
        { ...changePlanWorkBuddyWire, risks: [] },
      );
      const onBlockWrites = vi.fn();
      render(
        <MemoryRouter initialEntries={["/models?target=workbuddy"]}>
          <TooltipProvider delayDuration={0} skipDelayDuration={0}>
            <FeatureProvider ports={ports}>
              <WorkBuddyPanel
                active
                {...(owner === "page-owned" ? { onBlockWrites } : {})}
              />
            </FeatureProvider>
          </TooltipProvider>
        </MemoryRouter>,
      );
      await fillWorkBuddyDraft(user);
      const save = screen.getByRole("button", { name: "保存并应用" });
      await user.click(save);
      await user.click(await screen.findByRole("button", { name: "应用更改" }));
      await screen.findByText("无法确认当前配置");
      await waitFor(() =>
        expect(screen.getByRole("button", { name: "关闭" })).toBeEnabled(),
      );
      await user.click(screen.getByRole("button", { name: "关闭" }));
      expect(
        screen.queryByRole("button", { name: "应用更改" }),
      ).not.toBeInTheDocument();
      expect(save).toBeDisabled();
      await user.type(screen.getByLabelText("自定义模型 ID"), "-edited");
      expect(save).toBeDisabled();
      await user.click(save);
      expect(ports.changePlans.createWorkBuddySavePlan).toHaveBeenCalledOnce();
      expect(ports.changePlans.applyChangePlan).toHaveBeenCalledOnce();
      if (owner === "page-owned") expect(onBlockWrites).toHaveBeenCalled();
    },
  );

  it("re-enables WorkBuddy saving once the owning page clears writesBlocked after recovery", async () => {
    const user = userEvent.setup();
    const ports = workBuddyPorts();
    stubWorkBuddySavePlan(
      ports,
      {
        ...succeededWorkBuddyJob(),
        status: "failed",
        resultCode: "recovery_required",
        recoveryState: "recovery_required",
      },
      { ...changePlanWorkBuddyWire, risks: [] },
    );
    function ControlledHost() {
      const [blocked, setBlocked] = useState(false);
      return (
        <>
          <button type="button" onClick={() => setBlocked(false)}>
            模拟页面核查恢复
          </button>
          <WorkBuddyPanel
            active
            writesBlocked={blocked}
            onBlockWrites={() => setBlocked(true)}
          />
        </>
      );
    }
    render(
      <MemoryRouter initialEntries={["/models?target=workbuddy"]}>
        <TooltipProvider delayDuration={0} skipDelayDuration={0}>
          <FeatureProvider ports={ports}>
            <ControlledHost />
          </FeatureProvider>
        </TooltipProvider>
      </MemoryRouter>,
    );
    await fillWorkBuddyDraft(user);
    const save = screen.getByRole("button", { name: "保存并应用" });
    await user.click(save);
    await user.click(await screen.findByRole("button", { name: "应用更改" }));
    await screen.findByText("无法确认当前配置");
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "关闭" })).toBeEnabled(),
    );
    await user.click(screen.getByRole("button", { name: "关闭" }));
    expect(save).toBeDisabled();

    // Once the page clears writesBlocked after recheck, the local shadow guard must lift too.
    await user.click(screen.getByRole("button", { name: "模拟页面核查恢复" }));
    await waitFor(() => expect(save).toBeEnabled());
    await user.click(save);
    await waitFor(() =>
      expect(ports.changePlans.createWorkBuddySavePlan).toHaveBeenCalledTimes(
        2,
      ),
    );
  });

  it("never notifies the same WorkBuddy undo snapshot twice when a higher terminal revision arrives", async () => {
    const user = userEvent.setup();
    const ports = workBuddyPorts();
    const snapshotId = "49549549-5495-4495-8495-495495495409";
    const jobV1 = { ...succeededWorkBuddyJob(), snapshotId, revision: 5 };
    const jobV2 = { ...jobV1, revision: 6 };
    stubWorkBuddySavePlan(ports, jobV1, {
      ...changePlanWorkBuddyWire,
      risks: [],
    });
    let capturedClient: QueryClient | null = null;
    function CaptureClient() {
      capturedClient = useQueryClient();
      return null;
    }
    render(
      <MemoryRouter initialEntries={["/models?target=workbuddy"]}>
        <TooltipProvider delayDuration={0} skipDelayDuration={0}>
          <FeatureProvider ports={ports}>
            <CaptureClient />
            <ModelsPage />
          </FeatureProvider>
        </TooltipProvider>
      </MemoryRouter>,
    );
    await fillWorkBuddyDraft(user);
    await user.click(screen.getByRole("button", { name: "保存并应用" }));
    await user.click(await screen.findByRole("button", { name: "应用更改" }));
    await waitFor(() => expect(getUndoToastsSnapshot()).toHaveLength(1));
    const toastId = getUndoToastsSnapshot()[0]!.id;
    dismissUndoToast(toastId);
    expect(getUndoToastsSnapshot()).toHaveLength(0);

    // Deliver a bumped terminal revision for the same job via the changeJob query.
    await act(async () => {
      capturedClient?.setQueryData(featureKeys.changeJob(jobV1.jobId), jobV2);
    });
    await waitFor(() =>
      expect(
        capturedClient?.getQueryData<ChangeJobSnapshot>(
          featureKeys.changeJob(jobV1.jobId),
        )?.revision,
      ).toBe(6),
    );
    expect(getUndoToastsSnapshot()).toHaveLength(0);
  });

  it("keeps the WorkBuddy undo toast when the user leaves while the post-apply reread is pending", async () => {
    const user = userEvent.setup();
    const ports = workBuddyPorts();
    const snapshotId = "49549549-5495-4495-8495-495495495401";
    const status = hangingAfter(ports.workbuddy.getStatus);
    const modelIds = hangingAfter(ports.workbuddy.getModelIds);
    ports.workbuddy.getStatus = status.fn;
    ports.workbuddy.getModelIds = modelIds.fn;
    const job = { ...succeededWorkBuddyJob(), snapshotId };
    stubWorkBuddySavePlan(ports, job, {
      ...changePlanWorkBuddyWire,
      risks: [],
    });
    vi.mocked(ports.changePlans.applyChangePlan).mockImplementation(
      async () => {
        status.state.hang = true;
        modelIds.state.hang = true;
        return { kind: "admitted" as const, job };
      },
    );
    const view = renderPage(ports, "workbuddy");
    await fillWorkBuddyDraft(user);
    await user.click(screen.getByRole("button", { name: "保存并应用" }));
    await user.click(await screen.findByRole("button", { name: "应用更改" }));
    await waitFor(() => expect(status.state.startedAfterApply).toBe(true));
    view.unmount();
    expect(getUndoToastsSnapshot()).toEqual([
      expect.objectContaining({ snapshotId, apps: ["workbuddy"] }),
    ]);
  });

  it("keeps the Codex undo toast when the user leaves while the post-apply reread is pending", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    const snapshotId = "49549549-5495-4495-8495-495495495402";
    const savedId = QUICK_SETUP_PROVIDER_IDS.codex;
    const emptySummary = {
      providers: {},
      currentId: "",
      writeTargets: [...TEST_PROVIDER_WRITE_TARGETS],
    };
    const savedSummary = {
      providers: {
        [savedId]: {
          id: savedId,
          name: "FyAgent Codex",
          connection: {
            baseUrl: "https://api.deepseek.com/v1",
            modelId: "gpt-5.4",
            protocol: "responses" as const,
          },
        },
      },
      currentId: savedId,
      writeTargets: [...TEST_PROVIDER_WRITE_TARGETS],
    };
    let applied = false;
    let rereadStarted = false;
    let finishReread!: (value: typeof savedSummary) => void;
    ports.providers.getSummary = vi.fn(() => {
      if (!applied) return Promise.resolve(emptySummary);
      rereadStarted = true;
      return new Promise<typeof savedSummary>((resolve) => {
        finishReread = resolve;
      });
    });
    const job = { ...succeededCodexJob(), snapshotId };
    stubCodexSavePlan(ports, job);
    vi.mocked(ports.changePlans.applyChangePlan).mockImplementation(
      async () => {
        applied = true;
        return { kind: "admitted" as const, job };
      },
    );
    const view = renderPage(ports, "codex");
    await screen.findByTestId("provider-status");
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://api.deepseek.com/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "sk-495");
    await user.type(screen.getByLabelText("模型 ID"), "gpt-5.4");
    await user.click(
      screen.getByRole("button", { name: "保存并设为当前配置" }),
    );
    await user.click(await screen.findByRole("button", { name: "应用更改" }));
    await waitFor(() => expect(rereadStarted).toBe(true));
    view.unmount();
    await act(async () => finishReread(savedSummary));
    await waitFor(() =>
      expect(getUndoToastsSnapshot()).toEqual([
        expect.objectContaining({ snapshotId, apps: ["codex"] }),
      ]),
    );
  });

  it("never notifies the same Codex undo snapshot twice when a higher terminal revision arrives", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    const snapshotId = "49549549-5495-4495-8495-495495495410";
    const savedId = QUICK_SETUP_PROVIDER_IDS.codex;
    let applied = false;
    ports.providers.getSummary = vi.fn(async () =>
      applied
        ? {
            providers: {
              [savedId]: {
                id: savedId,
                name: "FyAgent Codex",
                connection: {
                  baseUrl: "https://api.deepseek.com/v1",
                  modelId: "gpt-5.4",
                  protocol: "responses" as const,
                },
              },
            },
            currentId: savedId,
            writeTargets: [...TEST_PROVIDER_WRITE_TARGETS],
          }
        : {
            providers: {},
            currentId: "",
            writeTargets: [...TEST_PROVIDER_WRITE_TARGETS],
          },
    );
    const jobV1 = { ...succeededCodexJob(), snapshotId, revision: 5 };
    const jobV2 = { ...jobV1, revision: 6 };
    stubCodexSavePlan(ports, jobV1);
    vi.mocked(ports.changePlans.applyChangePlan).mockImplementation(
      async () => {
        applied = true;
        return { kind: "admitted" as const, job: jobV1 };
      },
    );
    let capturedClient: QueryClient | null = null;
    function CaptureClient() {
      capturedClient = useQueryClient();
      return null;
    }

    render(
      <MemoryRouter initialEntries={["/models?target=codex"]}>
        <TooltipProvider delayDuration={0} skipDelayDuration={0}>
          <FeatureProvider ports={ports}>
            <CaptureClient />
            <ModelsPage />
          </FeatureProvider>
        </TooltipProvider>
      </MemoryRouter>,
    );
    await screen.findByTestId("provider-status");
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://api.deepseek.com/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "sk-495");
    await user.type(screen.getByLabelText("模型 ID"), "gpt-5.4");
    await user.click(
      screen.getByRole("button", { name: "保存并设为当前配置" }),
    );
    await user.click(await screen.findByRole("button", { name: "应用更改" }));
    await waitFor(() => expect(getUndoToastsSnapshot()).toHaveLength(1));
    dismissUndoToast(getUndoToastsSnapshot()[0]!.id);
    expect(getUndoToastsSnapshot()).toHaveLength(0);

    await act(async () => {
      capturedClient?.setQueryData(featureKeys.changeJob(jobV1.jobId), jobV2);
    });
    await waitFor(() =>
      expect(
        capturedClient?.getQueryData<ChangeJobSnapshot>(
          featureKeys.changeJob(jobV1.jobId),
        )?.revision,
      ).toBe(6),
    );
    expect(getUndoToastsSnapshot()).toHaveLength(0);
  });
});
