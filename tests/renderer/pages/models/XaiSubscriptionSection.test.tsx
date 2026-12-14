import { useQueryClient } from "@tanstack/react-query";
import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { StrictMode, useState } from "react";
import { MemoryRouter, useLocation } from "react-router-dom";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { OpenCodeSubscriptionRestore } from "@/pages/models/OpenCodeSubscriptionRestore";
import { XaiSubscriptionSection } from "@/pages/models/XaiSubscriptionSection";
import {
  getUndoToastsSnapshot,
  resetUndoToastStore,
} from "@/shared/features/change-snapshots-ui/undoToastStore";
import {
  EXPERIMENTAL_SUBSCRIPTIONS_QUERY_KEY,
  type ExperimentalSubscriptionsSnapshot,
} from "@/shared/features/experimental-subscriptions";
import type { FeaturePorts } from "@/shared/features/ports";
import { FeatureProvider } from "@/shared/features/provider";
import { featureKeys } from "@/shared/features/queries";
import { AGENT_CATALOG_CONTRACT_VERSION } from "@/shared/features/types";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { TooltipProvider } from "@/shared/ui/primitives";
import {
  managedAuthOverviewFixture,
  OPENAI_ACCOUNT_ID,
  XAI_ACCOUNT_ID,
} from "../../fixtures/managedAuth";

const secondAccountId = `ma1:${"9".repeat(32)}`;
const providerId = "subscription-fixture-provider";
const modelIds = ["grok-fixture-1", "grok-fixture-2"];
const CONSENT_ID = "11111111-1111-4111-8111-111111111111";
const SECOND_CONSENT_ID = "22222222-2222-4222-8222-222222222222";
const RISK_VERSION_V1 = "2026-04-v1";
const RISK_VERSION_V2 = "2026-05-v2";

const writeTargets = [
  {
    path: "~/.claude/settings.json",
    backupPath: "~/.claude/settings.json.backup",
    exists: true,
  },
];

function allOptInSnapshot(
  riskVersion = RISK_VERSION_V1,
  visible = true,
): ExperimentalSubscriptionsSnapshot {
  return {
    visible,
    riskVersion,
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
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((done, fail) => {
    resolve = done;
    reject = fail;
  });
  return { promise, resolve, reject };
}

function configuredPorts(
  policy: ExperimentalSubscriptionsSnapshot = allOptInSnapshot(),
) {
  const ports = createBrowserFeaturePorts();
  const overview = managedAuthOverviewFixture();
  overview.accounts = overview.accounts.map((account, index) => ({
    ...account,
    proxyReady: true,
    billingIdentity: {
      workspaceLabel: index === 0 ? "1000aaaa" : "2000bbbb",
      memberTag: account.accountId.slice(-8),
    },
  }));
  overview.accounts.push({
    ...overview.accounts[1],
    accountId: secondAccountId,
    login: "second@example.com",
    connectedConsumerCount: 0,
    isDefault: false,
    proxyReady: true,
    billingIdentity: {
      workspaceLabel: "3000cccc",
      memberTag: secondAccountId.slice(-8),
    },
  });
  ports.experimentalSubscriptions.get = vi.fn(async () => policy);
  ports.experimentalSubscriptions.setVisible = vi.fn(async (visible) => ({
    ...policy,
    visible,
  }));
  ports.experimentalSubscriptions.accept = vi.fn(async (request) => ({
    consentId: CONSENT_ID,
    riskVersion: request.riskVersion,
  }));
  ports.catalog.get = vi.fn(async () => ({
    contractVersion: AGENT_CATALOG_CONTRACT_VERSION,
    reviewedAt: "2026-08-18",
    agents: [
      {
        id: "codex" as const,
        variantId: "codex" as const,
        displayName: "Codex",
        description: "Codex",
        officialLinks: [
          {
            id: "terms" as const,
            label: "OpenAI 使用条款",
            url: "https://openai.com/policies/terms-of-use/",
          },
        ],
        capabilities: [],
      },
      {
        id: "grokbuild" as const,
        variantId: "grokbuild" as const,
        displayName: "Grok Build",
        description: "Grok Build",
        officialLinks: [
          {
            id: "product" as const,
            label: "打开 Grok Build 官方页面",
            url: "https://x.ai/build",
          },
        ],
        capabilities: [],
      },
    ],
  }));
  ports.settings.openExternal = vi.fn(async () => undefined);
  ports.managedAuth.getOverview = vi.fn(async () => overview);
  ports.providers.fetchXaiManagedModels = vi.fn(async () => ({
    models: modelIds,
    truncated: false,
  }));
  ports.providers.bindManagedProxy = vi.fn(async (request) => ({
    snapshotId: "11111111-1111-4111-8111-111111111191",
    providerId,
    providerName: "My SuperGrok",
    app: request.app,
    activated: request.app !== "codex",
    alreadyBound: false,
  }));
  ports.providers.getSummary = vi.fn(async () => ({
    providers: { [providerId]: { id: providerId, name: "My SuperGrok" } },
    currentId: providerId,
    writeTargets,
  }));
  ports.opencodeModels.bindManagedProxy = vi.fn(async () => ({
    snapshotId: "11111111-1111-4111-8111-111111111192",
    providerId,
    providerName: "OpenCode subscription",
    app: "opencode" as const,
    activated: true,
    alreadyBound: false,
  }));
  ports.opencodeModels.getSnapshot = vi.fn(async () => ({
    providers: [
      {
        id: providerId,
        name: "OpenCode subscription",
        modelIds,
        editable: true,
      },
    ],
    selectedModel: `${providerId}/${modelIds[1]}`,
    revision: "revision-after",
    path: "~/.config/opencode/opencode.json",
    backupPath: "~/.config/opencode/opencode.json.fyagent.backup",
    exists: true,
  }));
  return ports;
}

function LocationAndAuthority() {
  const location = useLocation();
  const client = useQueryClient();
  return (
    <>
      <output data-testid="location">
        {location.pathname}
        {location.search}
      </output>
      <button
        data-testid="expire-account"
        onClick={() =>
          client.setQueryData(
            featureKeys.managedAuthOverview,
            (
              previous:
                | ReturnType<typeof managedAuthOverviewFixture>
                | undefined,
            ) =>
              previous && {
                ...previous,
                accounts: previous.accounts.map((account) =>
                  account.accountId === XAI_ACCOUNT_ID
                    ? {
                        ...account,
                        health: "requires_reauth",
                        proxyReady: false,
                      }
                    : account,
                ),
              },
          )
        }
      >
        Expire selected account
      </button>
      <button
        data-testid="drop-billing-identity"
        onClick={() =>
          client.setQueryData(
            featureKeys.managedAuthOverview,
            (
              previous:
                | ReturnType<typeof managedAuthOverviewFixture>
                | undefined,
            ) =>
              previous && {
                ...previous,
                accounts: previous.accounts.map((account) =>
                  account.accountId === XAI_ACCOUNT_ID
                    ? { ...account, billingIdentity: undefined }
                    : account,
                ),
              },
          )
        }
      >
        Drop billing identity
      </button>
      <button
        data-testid="expire-native-only"
        onClick={() =>
          client.setQueryData(
            featureKeys.managedAuthOverview,
            (
              previous:
                | ReturnType<typeof managedAuthOverviewFixture>
                | undefined,
            ) =>
              previous && {
                ...previous,
                accounts: previous.accounts.map((account) =>
                  account.accountId === XAI_ACCOUNT_ID
                    ? {
                        ...account,
                        health: "requires_reauth",
                        proxyReady: true,
                      }
                    : account,
                ),
              },
          )
        }
      >
        Expire native only
      </button>
      <button
        data-testid="upgrade-risk-version"
        onClick={() =>
          client.setQueryData(
            EXPERIMENTAL_SUBSCRIPTIONS_QUERY_KEY,
            allOptInSnapshot(RISK_VERSION_V2, true),
          )
        }
      >
        Upgrade risk version
      </button>
    </>
  );
}

function renderSection(
  ports: FeaturePorts,
  app: "claude" | "codex" | "grokbuild" | "opencode" = "claude",
  active = true,
  collapsible?: boolean,
  defaultExpanded?: boolean,
) {
  const onBegin = vi.fn(() => true);
  const onEnd = vi.fn();
  const onUnconfirmed = vi.fn();
  function Harness({
    currentApp,
    isActive,
  }: {
    currentApp: "claude" | "codex" | "grokbuild" | "opencode";
    isActive: boolean;
  }) {
    const [disabled, setDisabled] = useState(false);
    return (
      <>
        <XaiSubscriptionSection
          {...(currentApp === "opencode"
            ? { app: currentApp, expectedRevision: "revision-before" }
            : { app: currentApp })}
          collapsible={collapsible}
          defaultExpanded={defaultExpanded}
          writeTargets={
            currentApp === "opencode"
              ? [
                  {
                    path: "~/.config/opencode/opencode.json",
                    backupPath:
                      "~/.config/opencode/opencode.json.fyagent.backup",
                    exists: true,
                  },
                ]
              : writeTargets
          }
          onBeginWrite={onBegin}
          onEndWrite={onEnd}
          onUnconfirmed={() => {
            onUnconfirmed();
            setDisabled(true);
          }}
          active={isActive}
          disabled={disabled}
        />
        <LocationAndAuthority />
      </>
    );
  }
  const tree = (
    currentApp: "claude" | "codex" | "grokbuild" | "opencode",
    isActive: boolean,
  ) => (
    <StrictMode>
      <MemoryRouter
        initialEntries={[
          `/models?target=${currentApp}&agentReturn=grokbuild&agentSection=models`,
        ]}
      >
        <TooltipProvider>
          <FeatureProvider ports={ports}>
            <Harness currentApp={currentApp} isActive={isActive} />
          </FeatureProvider>
        </TooltipProvider>
      </MemoryRouter>
    </StrictMode>
  );
  const view = render(tree(app, active));
  return {
    ...view,
    rerenderSection: (
      nextApp: "claude" | "codex" | "grokbuild" | "opencode",
      nextActive = active,
    ) => view.rerender(tree(nextApp, nextActive)),
    onBegin,
    onEnd,
    onUnconfirmed,
  };
}

async function confirmRiskGate(user: ReturnType<typeof userEvent.setup>) {
  await user.click(
    await screen.findByRole("button", { name: "了解风险并继续" }),
  );
  const dialog = await screen.findByRole("dialog", {
    name: "实验性订阅 · 风险确认",
  });
  const confirmButton = within(dialog).getByRole("button", {
    name: "确认风险并继续",
  });
  expect(confirmButton).toBeDisabled();
  await user.click(within(dialog).getByRole("checkbox"));
  expect(confirmButton).toBeEnabled();
  await user.click(confirmButton);
  await waitFor(() =>
    expect(
      screen.queryByRole("dialog", { name: "实验性订阅 · 风险确认" }),
    ).toBeNull(),
  );
}

async function selectAccountConsentAndModel(
  user: ReturnType<typeof userEvent.setup>,
  account = "x•••@example\\.com",
) {
  await user.click(
    await screen.findByRole("radio", { name: new RegExp(account) }),
  );
  await confirmRiskGate(user);
  await user.click(await screen.findByRole("button", { name: modelIds[1] }));
}

describe("Managed subscription selection and experimental gate (#507)", () => {
  beforeEach(() => {
    resetUndoToastStore();
  });

  it.each([
    ["claude", "Claude Code", "ok"],
    ["codex", "Codex", "ok"],
    ["grokbuild", "Grok Build", "ok"],
    ["opencode", "OpenCode", "ok"],
    ["codex", "Codex", "lost"],
    ["opencode", "OpenCode", "lost"],
  ] as const)(
    "恢复 %s 配置后作废 %s 的风险确认和已选模型（%s）",
    async (app, label, receipt) => {
      const user = userEvent.setup();
      const ports = configuredPorts();
      let enabled = true;
      const pending = deferred<void>();
      ports.providers.getProxyRestorePreview = vi.fn(async (target) => ({
        app: target,
        enabled,
        canRestore: enabled,
        targets: writeTargets,
      }));
      ports.providers.getSummary = vi.fn<typeof ports.providers.getSummary>(
        async (target) => ({
          providers: {},
          currentId: "",
          writeTargets,
          live: { target, state: "missing", exists: false, connection: null },
        }),
      );
      const restore = vi.fn(async () => {
        await pending.promise;
        enabled = false;
        if (receipt === "lost") throw new Error("PRIVATE-RESPONSE");
      });
      ports.providers.restoreManagedProxy = restore;
      ports.opencodeModels.restoreManagedProxy = restore;
      ports.experimentalSubscriptions.listBindings = vi.fn<
        typeof ports.experimentalSubscriptions.listBindings
      >(async () =>
        enabled ? [{ target: app, provider: "xai", status: "active" }] : [],
      );
      ports.experimentalSubscriptions.disconnect = vi.fn();
      const callbacks = {
        disabled: false,
        writeTargets,
        onBeginWrite: () => true,
        onEndWrite: vi.fn(),
        onUnconfirmed: vi.fn(),
      };
      render(
        <MemoryRouter>
          <TooltipProvider>
            <FeatureProvider ports={ports}>
              {app === "opencode" && (
                <OpenCodeSubscriptionRestore {...callbacks} />
              )}
              <XaiSubscriptionSection
                {...callbacks}
                active
                {...(app === "opencode"
                  ? { app, expectedRevision: "before" }
                  : { app })}
              />
            </FeatureProvider>
          </TooltipProvider>
        </MemoryRouter>,
      );
      await selectAccountConsentAndModel(user);
      const button =
        app === "opencode"
          ? "恢复之前的模型配置"
          : "退出 " + label + " 代理并恢复配置";
      const confirm = app === "opencode" ? "确认恢复" : "确认退出并恢复";
      await user.click(screen.getByRole("button", { name: button }));
      await user.click(
        within(await screen.findByRole("dialog")).getByRole("button", {
          name: "取消",
        }),
      );
      expect(screen.getByText("已选模型：" + modelIds[1])).toBeVisible();
      expect(restore).not.toHaveBeenCalled();
      const withManagement = app === "opencode" && receipt === "lost";
      if (withManagement) {
        await user.click(
          screen.getByRole("button", { name: "管理 OpenCode 订阅" }),
        );
        expect(
          await screen.findByText(/OpenCode.*已允许本机转发/),
        ).toBeVisible();
      }
      await user.click(screen.getByRole("button", { name: button }));
      await user.click(
        within(await screen.findByRole("dialog")).getByRole("button", {
          name: confirm,
        }),
      );
      await waitFor(() => expect(restore).toHaveBeenCalledOnce());
      await waitFor(() => expect(screen.queryByText(/已选模型：/)).toBeNull());
      await act(async () => pending.resolve());
      await waitFor(() => expect(callbacks.onEndWrite).toHaveBeenCalledOnce());
      expect(callbacks.onUnconfirmed).toHaveBeenCalledTimes(
        receipt === "lost" ? 1 : 0,
      );
      expect(document.body).not.toHaveTextContent("PRIVATE-RESPONSE");
      expect(screen.queryByRole("button", { name: modelIds[1] })).toBeNull();
      expect(
        screen.getByRole("button", { name: "了解风险并继续" }),
      ).toBeEnabled();
      expect(
        screen.getByRole("button", { name: "查看模型选项" }),
      ).toBeDisabled();
      expect(ports.experimentalSubscriptions.accept).toHaveBeenCalledOnce();
      expect(ports.providers.fetchXaiManagedModels).toHaveBeenCalledOnce();
      if (withManagement) {
        expect(
          await screen.findByText(/未发现 OpenCode 的本机实验性订阅/),
        ).toBeVisible();
      } else {
        expect(
          ports.experimentalSubscriptions.listBindings,
        ).not.toHaveBeenCalled();
      }
      expect(restore).toHaveBeenCalledOnce();
      expect(ports.experimentalSubscriptions.disconnect).not.toHaveBeenCalled();
    },
  );

  it("暂停同目标立即清除旧确认，暂停回执迟到时不能继续应用", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    const pause = deferred<{ paused: boolean }>();
    let paused = false;
    ports.providers.getProxyRestorePreview = vi.fn(async (app) => ({
      app,
      enabled: true,
      canRestore: true,
      targets: writeTargets,
    }));
    ports.experimentalSubscriptions.listBindings = vi.fn<
      typeof ports.experimentalSubscriptions.listBindings
    >(async () => [
      {
        target: "claude",
        provider: "xai",
        status: paused ? "paused" : "active",
      },
      { target: "codex", provider: "xai", status: "paused" },
    ]);
    ports.experimentalSubscriptions.pause = vi.fn(() => pause.promise);
    renderSection(ports, "claude");
    await selectAccountConsentAndModel(user);
    await user.click(
      screen.getByRole("button", { name: "管理 Claude Code 订阅" }),
    );
    const button = await screen.findByRole("button", {
      name: "暂停 Claude Code 实验性订阅",
    });
    expect(screen.getByText("已选模型：" + modelIds[1])).toBeVisible();
    await user.click(button);
    await waitFor(() => expect(screen.queryByText(/已选模型：/)).toBeNull());
    expect(
      screen.getByRole("button", { name: "应用到 Claude Code" }),
    ).toBeDisabled();
    paused = true;
    await act(async () => pause.resolve({ paused: true }));
    expect(await screen.findByText(/Claude Code.*已被暂停/)).toBeVisible();
    expect(
      screen.getByRole("button", { name: "了解风险并继续" }),
    ).toBeEnabled();
    expect(ports.experimentalSubscriptions.accept).toHaveBeenCalledOnce();
    expect(ports.providers.bindManagedProxy).not.toHaveBeenCalled();
  });

  it("hides the positive entry by default when visible=false or policy fetch fails, renders no in-place switch, and preserves restore", async () => {
    const hiddenPorts = configuredPorts(
      allOptInSnapshot(RISK_VERSION_V1, false),
    );
    hiddenPorts.providers.getProxyRestorePreview = vi.fn(async (app) => ({
      app,
      enabled: true,
      canRestore: true,
      targets: [{ path: "~/.claude/settings.json", exists: true }],
    }));

    const first = renderSection(hiddenPorts, "claude");
    expect(
      await screen.findByRole("button", {
        name: "退出 Claude Code 代理并恢复配置",
      }),
    ).toBeVisible();
    expect(screen.queryByRole("region", { name: "账号订阅设置" })).toBeNull();
    expect(screen.queryByRole("switch")).toBeNull();
    expect(hiddenPorts.managedAuth.getOverview).not.toHaveBeenCalled();
    expect(hiddenPorts.providers.fetchXaiManagedModels).not.toHaveBeenCalled();
    first.unmount();

    const failedPorts = configuredPorts();
    failedPorts.experimentalSubscriptions.get = vi.fn(async () => {
      throw new Error("SENTINEL-POLICY-FAILED");
    });
    failedPorts.providers.getProxyRestorePreview = vi.fn(async (app) => ({
      app,
      enabled: true,
      canRestore: true,
      targets: [{ path: "~/.claude/settings.json", exists: true }],
    }));
    renderSection(failedPorts, "claude");
    expect(
      await screen.findByRole("button", {
        name: "退出 Claude Code 代理并恢复配置",
      }),
    ).toBeVisible();
    expect(screen.queryByRole("region", { name: "账号订阅设置" })).toBeNull();
    expect(document.body).not.toHaveTextContent("SENTINEL-POLICY-FAILED");
    expect(failedPorts.managedAuth.getOverview).not.toHaveBeenCalled();
  });

  it.each([
    ["退出 Codex 代理并恢复配置", "退出 Codex 代理"],
    ["退出 Codex 实验性订阅", "退出 Codex 实验性订阅"],
  ])("策略迟到时保留已打开的 %s 确认，取消不写入", async (button, title) => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    const pending = deferred<ExperimentalSubscriptionsSnapshot>();
    ports.experimentalSubscriptions.get = vi.fn(() => pending.promise);
    ports.experimentalSubscriptions.disconnect = vi.fn();
    ports.providers.restoreManagedProxy = vi.fn();
    ports.providers.getProxyRestorePreview = vi.fn(async (app) => ({
      app,
      enabled: true,
      canRestore: true,
      targets: [{ path: "~/.codex/config.toml", exists: true }],
    }));
    const view = renderSection(ports, "codex");
    await user.click(await screen.findByRole("button", { name: button }));
    const dialog = await screen.findByRole("dialog", { name: title });
    await act(async () => pending.resolve(allOptInSnapshot()));
    await waitFor(() =>
      expect(ports.managedAuth.getOverview).toHaveBeenCalledOnce(),
    );
    expect(screen.getByRole("dialog", { name: title })).toBe(dialog);
    await user.click(within(dialog).getByRole("button", { name: "取消" }));
    await waitFor(() => expect(dialog).not.toBeInTheDocument());
    expect(ports.providers.restoreManagedProxy).not.toHaveBeenCalled();
    expect(ports.experimentalSubscriptions.disconnect).not.toHaveBeenCalled();
    expect(view.onBegin).not.toHaveBeenCalled();
  });

  it("triggers zero model fetch, accept, or bind on account select and cancellation before consent (AC-2)", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    renderSection(ports, "claude");

    await user.click(
      await screen.findByRole("radio", { name: /x•••@example\.com.*2000bbbb/ }),
    );
    expect(ports.providers.fetchXaiManagedModels).not.toHaveBeenCalled();
    expect(ports.experimentalSubscriptions.accept).not.toHaveBeenCalled();
    expect(ports.providers.bindManagedProxy).not.toHaveBeenCalled();
    expect(screen.getByLabelText("已选账号与目标信息")).toHaveTextContent(
      "x•••@example.com",
    );
    expect(screen.getByLabelText("已选账号与目标信息")).toHaveTextContent(
      "2000bbbb",
    );
    expect(document.body).not.toHaveTextContent("xai@example.com");
    expect(
      screen.getByRole("button", { name: "应用到 Claude Code" }),
    ).toBeDisabled();
    expect(screen.getByRole("button", { name: "查看模型选项" })).toBeDisabled();

    await user.click(screen.getByRole("button", { name: "了解风险并继续" }));
    const dialog = await screen.findByRole("dialog", {
      name: "实验性订阅 · 风险确认",
    });
    expect(dialog).toHaveTextContent("x•••@example.com");
    expect(dialog).toHaveTextContent("2000bbbb");
    expect(dialog).not.toHaveTextContent("xai@example.com");
    expect(dialog).toHaveTextContent("Claude Code");
    expect(dialog).toHaveTextContent("非官方兼容");
    expect(dialog).toHaveTextContent(/服务商官方条款链接暂未登记/);
    await user.click(within(dialog).getByRole("button", { name: "取消" }));
    expect(ports.experimentalSubscriptions.accept).not.toHaveBeenCalled();
    expect(ports.providers.fetchXaiManagedModels).not.toHaveBeenCalled();
    expect(ports.providers.bindManagedProxy).not.toHaveBeenCalled();
  });

  it("opens verified official terms through ExternalLinkButton without inventing unverified URLs", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    renderSection(ports, "codex");

    await user.click(
      await screen.findByRole("radio", { name: /ChatGPT · Personal/ }),
    );
    await user.click(screen.getByRole("button", { name: "了解风险并继续" }));
    const dialog = await screen.findByRole("dialog", {
      name: "实验性订阅 · 风险确认",
    });
    const termsButton = await within(dialog).findByRole("button", {
      name: /OpenAI 使用条款/,
    });
    await user.click(termsButton);
    expect(ports.settings.openExternal).toHaveBeenCalledExactlyOnceWith(
      "https://openai.com/policies/terms-of-use/",
    );
  });

  it("supports collapsible mode starting collapsed and toggling via 展开设置 / 收起", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    renderSection(ports, "claude", true, true, false);
    const toggle = await screen.findByRole("button", { name: "展开设置" });
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByRole("button", { name: "管理订阅账号" })).toBeNull();
    await user.click(toggle);
    expect(screen.getByRole("button", { name: "收起" })).toHaveAttribute(
      "aria-expanded",
      "true",
    );
    expect(
      await screen.findByRole("button", { name: "管理订阅账号" }),
    ).toBeVisible();
  });

  it("binds OpenCode with consentId and confirmed revision, fires undo toast, and rereads its own snapshot", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    renderSection(ports, "opencode");
    await selectAccountConsentAndModel(user);
    await user.click(screen.getByRole("button", { name: "应用到 OpenCode" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(
      await screen.findByText("已将账号订阅应用到 OpenCode"),
    ).toBeVisible();
    expect(
      ports.experimentalSubscriptions.accept,
    ).toHaveBeenCalledExactlyOnceWith({
      provider: "xai",
      target: "opencode",
      accountId: XAI_ACCOUNT_ID,
      riskVersion: RISK_VERSION_V1,
    });
    expect(
      ports.providers.fetchXaiManagedModels,
    ).toHaveBeenCalledExactlyOnceWith(XAI_ACCOUNT_ID, {
      target: "opencode",
      consentId: CONSENT_ID,
    });
    expect(
      ports.opencodeModels.bindManagedProxy,
    ).toHaveBeenCalledExactlyOnceWith({
      accountId: XAI_ACCOUNT_ID,
      modelId: modelIds[1],
      expectedRevision: "revision-before",
      consentId: CONSENT_ID,
    });
    expect(ports.opencodeModels.getSnapshot).toHaveBeenCalledOnce();
    expect(ports.managedAuth.getOverview).toHaveBeenCalledTimes(2);
    expect(ports.providers.bindManagedProxy).not.toHaveBeenCalled();
    expect(ports.providers.getSummary).not.toHaveBeenCalled();
    expect(getUndoToastsSnapshot()).toEqual([
      expect.objectContaining({
        snapshotId: "11111111-1111-4111-8111-111111111192",
        apps: ["opencode"],
      }),
    ]);
  });

  it.each(["missing-provider", "different-default"])(
    "blocks OpenCode writes when saved model readback has %s",
    async (mismatch) => {
      const user = userEvent.setup();
      const ports = configuredPorts();
      const readSnapshot = ports.opencodeModels.getSnapshot;
      ports.opencodeModels.getSnapshot = vi.fn(async () => ({
        ...(await readSnapshot()),
        ...(mismatch === "missing-provider"
          ? { providers: [] }
          : { selectedModel: `${providerId}/other-model` }),
      }));
      const { onUnconfirmed } = renderSection(ports, "opencode");
      await selectAccountConsentAndModel(user);
      await user.click(screen.getByRole("button", { name: "应用到 OpenCode" }));
      expect(
        await screen.findByText("设置已保存，当前状态待确认"),
      ).toBeVisible();
      expect(onUnconfirmed).toHaveBeenCalledOnce();
      expect(
        screen.getByRole("button", { name: "应用到 OpenCode" }),
      ).toBeDisabled();
      expect(
        screen.queryByText("已将账号订阅应用到 OpenCode"),
      ).not.toBeInTheDocument();
    },
  );

  it("uses consented xAI example models without claiming entitlement, deduplicates clicks, and passes consentId", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    renderSection(ports);
    expect(
      await screen.findByRole("button", { name: "应用到 Claude Code" }),
    ).toBeDisabled();
    expect(ports.providers.fetchXaiManagedModels).not.toHaveBeenCalled();
    await selectAccountConsentAndModel(user, "s•••@example\\.com");
    expect(screen.getByText(/官方示例模型/)).toBeVisible();
    expect(screen.getByText(/并非你的账号真实可用模型名单/)).toBeVisible();
    expect(ports.providers.fetchXaiManagedModels).toHaveBeenCalledWith(
      secondAccountId,
      { target: "claude", consentId: CONSENT_ID },
    );
    const applyButton = screen.getByRole("button", {
      name: "应用到 Claude Code",
    });
    fireEvent.click(applyButton);
    fireEvent.click(applyButton);
    expect(
      await screen.findByText("已将账号订阅应用到 Claude Code"),
    ).toBeVisible();
    expect(ports.providers.bindManagedProxy).toHaveBeenCalledExactlyOnceWith({
      app: "claude",
      accountId: secondAccountId,
      modelId: modelIds[1],
      consentId: CONSENT_ID,
    });
    expect(ports.providers.getSummary).toHaveBeenCalledWith("claude");
    expect(ports.managedAuth.getOverview).toHaveBeenCalledTimes(2);
    expect(screen.getByText(/实际调用与额度使用以服务返回为准/)).toBeVisible();
    expect(getUndoToastsSnapshot()).toEqual([
      expect.objectContaining({
        snapshotId: "11111111-1111-4111-8111-111111111191",
        apps: ["claude"],
      }),
    ]);
  });

  it("invalidates consent and clears cached models when switching accounts, upgrading riskVersion, switching target, or collapsing (AC-3)", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    ports.experimentalSubscriptions.accept = vi
      .fn()
      .mockResolvedValueOnce({
        consentId: CONSENT_ID,
        riskVersion: RISK_VERSION_V1,
      })
      .mockResolvedValueOnce({
        consentId: SECOND_CONSENT_ID,
        riskVersion: RISK_VERSION_V2,
      });
    const view = renderSection(ports, "claude", true, true, true);

    await selectAccountConsentAndModel(user);
    expect(screen.getByText(`已选模型：${modelIds[1]}`)).toBeVisible();

    // 1. Account switch clears consent and models without auto-fetching
    await user.click(screen.getByRole("radio", { name: /s•••@example\.com/ }));
    expect(ports.providers.fetchXaiManagedModels).toHaveBeenCalledTimes(1);
    expect(screen.queryByText(/已选模型：/)).not.toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "了解风险并继续" }),
    ).toBeEnabled();
    expect(
      screen.getByRole("button", { name: "应用到 Claude Code" }),
    ).toBeDisabled();

    // 2. Re-consent on first account then upgrade riskVersion
    await user.click(screen.getByRole("radio", { name: /x•••@example\.com/ }));
    ports.experimentalSubscriptions.accept = vi.fn(async (req) => ({
      consentId: SECOND_CONSENT_ID,
      riskVersion: req.riskVersion,
    }));
    await selectAccountConsentAndModel(user);
    expect(screen.getByText(`已选模型：${modelIds[1]}`)).toBeVisible();

    fireEvent.click(screen.getByTestId("upgrade-risk-version"));
    expect(await screen.findByText(/风险确认版本已更新/)).toBeVisible();
    expect(screen.queryByText(/已选模型：/)).not.toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "了解风险并继续" }),
    ).toBeEnabled();
    expect(
      screen.getByRole("button", { name: "应用到 Claude Code" }),
    ).toBeDisabled();

    // 3. Re-consent on v2 then switch target prop
    await selectAccountConsentAndModel(user);
    view.rerenderSection("codex", true);
    expect(screen.queryByText(/已选模型：/)).not.toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "保存 Codex 订阅配置" }),
    ).toBeDisabled();

    // 4. Re-consent then collapse clears cached results
    await selectAccountConsentAndModel(user);
    await user.click(screen.getByRole("button", { name: "收起" }));
    await user.click(screen.getByRole("button", { name: "展开设置" }));
    expect(screen.queryByText(/已选模型：/)).not.toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "了解风险并继续" }),
    ).toBeEnabled();
  });

  it("discards stale in-flight accept and fetch responses after account switch", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    const pendingFetch = deferred<{ models: string[]; truncated: boolean }>();
    ports.providers.fetchXaiManagedModels = vi.fn(() => pendingFetch.promise);
    renderSection(ports, "claude");

    await user.click(
      await screen.findByRole("radio", { name: /x•••@example\.com/ }),
    );
    await confirmRiskGate(user);
    await waitFor(() =>
      expect(ports.providers.fetchXaiManagedModels).toHaveBeenCalledOnce(),
    );

    // Switch account while fetch is still in flight
    await user.click(screen.getByRole("radio", { name: /s•••@example\.com/ }));
    await act(async () =>
      pendingFetch.resolve({ models: ["stale-model"], truncated: false }),
    );
    expect(screen.queryByRole("button", { name: "stale-model" })).toBeNull();
  });

  it.each(["paused_by_maintainer", "hard_blocked", "unregistered"] as const)(
    "blocks consent, fetch, and bind when policy is %s while keeping restore unaffected",
    async (policyKind) => {
      const user = userEvent.setup();
      const snapshot: ExperimentalSubscriptionsSnapshot = {
        visible: true,
        riskVersion: RISK_VERSION_V1,
        capabilities:
          policyKind === "unregistered"
            ? []
            : [{ provider: "xai", target: "claude", policy: policyKind }],
      };
      const ports = configuredPorts(snapshot);
      ports.providers.getProxyRestorePreview = vi.fn(async (app) => ({
        app,
        enabled: true,
        canRestore: true,
        targets: [{ path: "~/.claude/settings.json", exists: true }],
      }));
      renderSection(ports, "claude");

      await user.click(
        await screen.findByRole("radio", { name: /x•••@example\.com/ }),
      );
      expect(
        screen.queryByRole("button", { name: "了解风险并继续" }),
      ).toBeNull();
      expect(
        screen.getByRole("button", { name: "应用到 Claude Code" }),
      ).toBeDisabled();
      expect(
        screen.getByRole("button", {
          name: "退出 Claude Code 代理并恢复配置",
        }),
      ).toBeEnabled();
      expect(ports.experimentalSubscriptions.accept).not.toHaveBeenCalled();
      expect(ports.providers.fetchXaiManagedModels).not.toHaveBeenCalled();
      expect(ports.providers.bindManagedProxy).not.toHaveBeenCalled();
      if (policyKind === "paused_by_maintainer") {
        expect(screen.getByText(/紧急暂停/)).toBeVisible();
      } else if (policyKind === "hard_blocked") {
        expect(screen.getByText(/官方原生登录或 API Key/)).toBeVisible();
      } else {
        expect(screen.getByText(/尚未开放/)).toBeVisible();
      }
    },
  );

  it("handles experimental_subscription_policy_blocked on bind without locking ordinary writes", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    ports.providers.bindManagedProxy = vi.fn(async () => {
      throw { code: "experimental_subscription_policy_blocked" };
    });
    const view = renderSection(ports, "claude");
    await selectAccountConsentAndModel(user);
    await user.click(
      screen.getByRole("button", { name: "应用到 Claude Code" }),
    );
    expect(await screen.findByText("当前订阅组合已被策略拦截")).toBeVisible();
    expect(view.onUnconfirmed).not.toHaveBeenCalled();
    expect(
      screen.getByRole("button", { name: "了解风险并继续" }),
    ).toBeEnabled();
  });

  it.each([
    ["claude", "Claude Code"],
    ["opencode", "OpenCode"],
  ] as const)(
    "%s 绑定时风险版本过期，清除旧同意与模型，不锁定普通写入",
    async (app, label) => {
      const user = userEvent.setup();
      const ports = configuredPorts();
      const bind =
        app === "opencode"
          ? ports.opencodeModels.bindManagedProxy
          : ports.providers.bindManagedProxy;
      vi.mocked(bind).mockRejectedValueOnce({ code: "risk_version_mismatch" });
      const view = renderSection(ports, app);
      await selectAccountConsentAndModel(user);
      vi.mocked(ports.experimentalSubscriptions.get).mockResolvedValueOnce(
        allOptInSnapshot(RISK_VERSION_V2),
      );
      await user.click(screen.getByRole("button", { name: `应用到 ${label}` }));
      await waitFor(() => expect(view.onEnd).toHaveBeenCalledOnce());
      expect(view.onUnconfirmed).not.toHaveBeenCalled();
      expect(await screen.findByText("风险确认版本已更新")).toBeVisible();
      expect(
        screen.getByRole("button", { name: "了解风险并继续" }),
      ).toBeEnabled();
      expect(
        screen.getByRole("button", { name: `应用到 ${label}` }),
      ).toBeDisabled();
      expect(screen.queryByRole("button", { name: modelIds[1] })).toBeNull();
      expect(ports.experimentalSubscriptions.get).toHaveBeenCalledTimes(2);
      expect(ports.experimentalSubscriptions.accept).toHaveBeenCalledOnce();
      expect(ports.providers.fetchXaiManagedModels).toHaveBeenCalledOnce();
      expect(bind).toHaveBeenCalledOnce();
      expect(getUndoToastsSnapshot()).toEqual([]);
    },
  );

  it("新策略关闭失效的风险确认后，仍向用户说明需要重签，旧勾选作废", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    renderSection(ports);
    await user.click(
      await screen.findByRole("radio", { name: /x•••@example/ }),
    );
    await user.click(screen.getByRole("button", { name: "了解风险并继续" }));
    const dialog = await screen.findByRole("dialog", {
      name: "实验性订阅 · 风险确认",
    });
    vi.mocked(ports.experimentalSubscriptions.accept).mockRejectedValueOnce({
      code: "risk_version_mismatch",
    });
    vi.mocked(ports.experimentalSubscriptions.get).mockResolvedValueOnce(
      allOptInSnapshot(RISK_VERSION_V2),
    );
    await user.click(within(dialog).getByRole("checkbox"));
    await user.click(
      within(dialog).getByRole("button", { name: "确认风险并继续" }),
    );
    await waitFor(() => expect(dialog).not.toBeInTheDocument());
    expect(screen.getByText("风险确认版本已更新")).toBeVisible();
    expect(ports.providers.fetchXaiManagedModels).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", { name: "了解风险并继续" }));
    const next = await screen.findByRole("dialog", {
      name: "实验性订阅 · 风险确认",
    });
    expect(within(next).getByRole("checkbox")).not.toBeChecked();
    expect(
      within(next).getByRole("button", { name: "确认风险并继续" }),
    ).toBeDisabled();
    expect(ports.experimentalSubscriptions.accept).toHaveBeenCalledOnce();
  });

  it("routes to the current account page with the existing Agent return context", async () => {
    const user = userEvent.setup();
    renderSection(configuredPorts());
    await user.click(
      await screen.findByRole("button", { name: "管理订阅账号" }),
    );
    expect(screen.getByTestId("location")).toHaveTextContent(
      "/auth?view=accounts&agentReturn=grokbuild&agentSection=models",
    );
  });

  it("saves a Codex draft with consentId and hands off to the existing source workspace without applying a plan", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    ports.changePlans.applyChangePlan = vi.fn();
    renderSection(ports, "codex");
    await selectAccountConsentAndModel(user);
    await user.click(
      screen.getByRole("button", { name: "保存 Codex 订阅配置" }),
    );
    expect(
      await screen.findByText(/尚未启用新配置.*原订阅转发可能已暂停/),
    ).toBeVisible();
    expect(ports.providers.bindManagedProxy).toHaveBeenCalledWith({
      app: "codex",
      accountId: XAI_ACCOUNT_ID,
      modelId: modelIds[1],
      consentId: CONSENT_ID,
    });
    expect(ports.changePlans.applyChangePlan).not.toHaveBeenCalled();
    await user.click(
      screen.getByRole("button", { name: "继续预览 Codex 配置" }),
    );
    expect(screen.getByTestId("location")).toHaveTextContent(
      "/auth?consumer=codex&view=connections&agentReturn=grokbuild&agentSection=models",
    );
  });

  it("blocks a selected account that expires after selection and invalidates consent", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    renderSection(ports);
    await selectAccountConsentAndModel(user);
    fireEvent.click(screen.getByTestId("expire-account"));
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "应用到 Claude Code" }),
      ).toBeDisabled(),
    );
    expect(ports.providers.bindManagedProxy).not.toHaveBeenCalled();
  });

  it.each([
    ["Grok subscription account is unavailable", "这个订阅账号当前不可用"],
    ["xAI account selection is invalid", "模型请求无效"],
  ])(
    "explains %s after consent and opens manual model entry without echoing the raw error",
    async (message, title) => {
      const user = userEvent.setup();
      const ports = configuredPorts();
      ports.providers.fetchXaiManagedModels = vi.fn(async () => {
        throw new Error(`${message} SENTINEL-SECRET`);
      });
      renderSection(ports);
      await user.click(
        await screen.findByRole("radio", { name: /x•••@example\.com/ }),
      );
      await confirmRiskGate(user);
      expect(await screen.findByText(title)).toBeVisible();
      expect(screen.getByLabelText("订阅模型 ID")).toBeVisible();
      expect(screen.queryByText(/SENTINEL-SECRET/)).not.toBeInTheDocument();
      expect(ports.providers.fetchXaiManagedModels).toHaveBeenCalledOnce();
    },
  );

  it("offers explicit manual input after discovery failure without replacing the selected account", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    ports.providers.fetchXaiManagedModels = vi.fn(async () => {
      throw new Error("SENTINEL-SECRET");
    });
    renderSection(ports);
    await user.click(
      await screen.findByRole("radio", { name: /x•••@example\.com/ }),
    );
    await confirmRiskGate(user);
    const input = await screen.findByLabelText("订阅模型 ID");
    await user.type(input, "grok-manual-fixture");
    expect(
      screen.getByRole("button", { name: "应用到 Claude Code" }),
    ).toBeEnabled();
    expect(screen.queryByText(/SENTINEL-SECRET/)).not.toBeInTheDocument();
  });

  it.each(["account_unavailable", "apply_failed_rolled_back"])(
    "shows %s as a safe per-target failure",
    async (code) => {
      const user = userEvent.setup();
      const ports = configuredPorts();
      ports.providers.bindManagedProxy = vi.fn(async () => {
        throw { code };
      });
      const view = renderSection(ports);
      await selectAccountConsentAndModel(user);
      await user.click(
        screen.getByRole("button", { name: "应用到 Claude Code" }),
      );
      expect(await screen.findByText("未能应用订阅配置")).toBeVisible();
      expect(view.onUnconfirmed).not.toHaveBeenCalled();
      expect(
        screen.queryByText("已将账号订阅应用到 Claude Code"),
      ).not.toBeInTheDocument();
    },
  );

  it("does not claim success when authoritative reread fails", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    ports.providers.getSummary = vi.fn(async () => {
      throw new Error("SENTINEL-SECRET");
    });
    const view = renderSection(ports);
    await selectAccountConsentAndModel(user);
    await user.click(
      screen.getByRole("button", { name: "应用到 Claude Code" }),
    );
    expect(
      await screen.findByText("无法确认当前设置", {}, { timeout: 3000 }),
    ).toBeVisible();
    expect(view.onUnconfirmed).toHaveBeenCalledOnce();
    expect(
      screen.getByRole("button", { name: "应用到 Claude Code" }),
    ).toBeDisabled();
    expect(screen.queryByText(/SENTINEL-SECRET/)).not.toBeInTheDocument();
  });

  it("reports a mismatched authoritative reread even after the pending target unmounts", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    let finishBinding!: () => void;
    const binding = new Promise<void>((resolve) => {
      finishBinding = resolve;
    });
    const bind = ports.providers.bindManagedProxy;
    ports.providers.bindManagedProxy = vi.fn(async (request) => {
      await binding;
      return bind(request);
    });
    ports.providers.getSummary = vi.fn(async () => ({
      providers: {},
      currentId: "another-provider",
      writeTargets,
    }));
    const view = renderSection(ports);
    await selectAccountConsentAndModel(user);
    await user.click(
      screen.getByRole("button", { name: "应用到 Claude Code" }),
    );
    expect(ports.providers.bindManagedProxy).toHaveBeenCalledOnce();
    view.unmount();
    finishBinding();
    await waitFor(() => expect(view.onUnconfirmed).toHaveBeenCalledOnce());
    expect(ports.providers.getSummary).toHaveBeenCalledWith("claude");
    expect(view.onEnd).toHaveBeenCalledOnce();
  });

  it("does not read managed accounts or policy for an inactive panel", () => {
    const ports = configuredPorts();
    renderSection(ports, "claude", false);
    expect(ports.experimentalSubscriptions.get).not.toHaveBeenCalled();
    expect(ports.managedAuth.getOverview).not.toHaveBeenCalled();
  });

  it.each(["claude", "codex", "grokbuild"] as const)(
    "binds an explicit ChatGPT model to %s after consent without calling xAI model discovery",
    async (app) => {
      const user = userEvent.setup();
      const ports = configuredPorts();
      renderSection(ports, app);
      await user.click(
        await screen.findByRole("radio", { name: /ChatGPT · Personal/ }),
      );
      expect(ports.providers.fetchXaiManagedModels).not.toHaveBeenCalled();
      expect(
        await screen.findByText(/ChatGPT 官方账号不能自动获取模型列表/),
      ).toBeVisible();
      await confirmRiskGate(user);
      expect(ports.providers.fetchXaiManagedModels).not.toHaveBeenCalled();
      expect(
        screen.getByText(
          "本机订阅转发：使用期间请保持 FyAgent 在后台运行（客户端显示 API/custom 属正常）。",
        ),
      ).toBeVisible();
      const targetName =
        app === "codex"
          ? "Codex"
          : app === "claude"
            ? "Claude Code"
            : "Grok Build";
      expect(
        screen.getByText(new RegExp(`不同于 ${targetName} 原生直连`)),
      ).toBeInTheDocument();
      const modelOptions = screen.getByRole("button", { name: "查看模型选项" });
      expect(modelOptions).toBeEnabled();
      await user.click(modelOptions);
      expect(ports.providers.fetchXaiManagedModels).not.toHaveBeenCalled();
      await user.type(
        await screen.findByLabelText("订阅模型 ID"),
        "chatgpt-fixture-model",
      );
      const label =
        app === "codex"
          ? "保存 Codex 订阅配置"
          : app === "claude"
            ? "应用到 Claude Code"
            : "应用到 Grok Build";
      await user.click(screen.getByRole("button", { name: label }));
      await waitFor(() =>
        expect(
          ports.providers.bindManagedProxy,
        ).toHaveBeenCalledExactlyOnceWith({
          app,
          accountId: OPENAI_ACCOUNT_ID,
          modelId: "chatgpt-fixture-model",
          consentId: CONSENT_ID,
        }),
      );
      await waitFor(() =>
        expect(ports.providers.getSummary).toHaveBeenCalledWith(app),
      );
      expect(ports.providers.fetchXaiManagedModels).not.toHaveBeenCalled();
    },
  );

  it("checks Grok Build's current source rather than treating a saved row as activation", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    ports.providers.getSummary = vi.fn(async () => ({
      providers: { [providerId]: { id: providerId, name: "Subscription" } },
      currentId: "another-provider",
      writeTargets,
    }));
    const view = renderSection(ports, "grokbuild");
    await selectAccountConsentAndModel(user);
    await user.click(screen.getByRole("button", { name: "应用到 Grok Build" }));
    expect(await screen.findByText("设置已保存，当前状态待确认")).toBeVisible();
    expect(view.onUnconfirmed).toHaveBeenCalledOnce();
    expect(
      screen.queryByText("已将账号订阅应用到 Grok Build"),
    ).not.toBeInTheDocument();
  });

  it.each([
    ["claude", "Claude Code"],
    ["grokbuild", "Grok Build"],
  ] as const)(
    "guides %s users to restore via in-page proxy recovery instead of nonexistent native auth writes",
    async (app, label) => {
      const ports = configuredPorts();
      renderSection(ports, app);
      const summary = await screen.findByText("关于本机转发与切回官方");
      const details = summary.closest("details")!;
      expect(details).toHaveTextContent(label);
      expect(details).toHaveTextContent("退出本机转发并恢复原配置");
      expect(details).not.toHaveTextContent("请到账号与认证连接");
    },
  );

  it("disambiguates same-email, same-name, same-plan OpenAI workspaces with masked email and official billing notice", async () => {
    const user = userEvent.setup();
    const workspaceAId = `ma1:${"a".repeat(32)}`;
    const workspaceBId = `ma1:${"b".repeat(32)}`;
    const ports = configuredPorts();
    const overview = managedAuthOverviewFixture();
    overview.accounts = [
      {
        ...overview.accounts[0],
        accountId: workspaceAId,
        login: "shared@company.com",
        displayName: "Shared Team",
        planSummary: "ChatGPT Business",
        quotaSummary: "额度正常",
        health: "ready",
        proxyReady: true,
        billingIdentity: {
          workspaceLabel: "1111aaaa",
          memberTag: workspaceAId.slice(-8),
        },
      },
      {
        ...overview.accounts[0],
        accountId: workspaceBId,
        login: "shared@company.com",
        displayName: "Shared Team",
        planSummary: "ChatGPT Business",
        quotaSummary: "额度正常",
        health: "ready",
        isDefault: false,
        proxyReady: true,
        billingIdentity: {
          workspaceLabel: "2222bbbb",
          memberTag: workspaceBId.slice(-8),
        },
      },
    ];
    ports.managedAuth.getOverview = vi.fn(async () => overview);

    renderSection(ports, "codex");

    const radioA = await screen.findByRole("radio", { name: /1111aaaa/ });
    const radioB = await screen.findByRole("radio", { name: /2222bbbb/ });
    expect(radioA).toBeEnabled();
    expect(radioB).toBeEnabled();
    expect(document.body).not.toHaveTextContent("shared@company.com");
    expect(document.body).toHaveTextContent("s•••@company.com");

    await user.click(radioB);
    expect(ports.experimentalSubscriptions.accept).not.toHaveBeenCalled();
    expect(ports.providers.fetchXaiManagedModels).not.toHaveBeenCalled();
    expect(ports.providers.bindManagedProxy).not.toHaveBeenCalled();

    const identityCard = screen.getByLabelText("已选账号与目标信息");
    expect(identityCard).toHaveTextContent("s•••@company.com");
    expect(identityCard).toHaveTextContent("2222bbbb");
    expect(identityCard).toHaveTextContent(workspaceBId.slice(-8));
    expect(identityCard).not.toHaveTextContent("shared@company.com");

    await user.click(screen.getByRole("button", { name: "了解风险并继续" }));
    const dialog = await screen.findByRole("dialog", {
      name: "实验性订阅 · 风险确认",
    });
    expect(dialog).toHaveTextContent("s•••@company.com");
    expect(dialog).toHaveTextContent("2222bbbb");
    expect(dialog).toHaveTextContent(workspaceBId.slice(-8));
    expect(dialog).not.toHaveTextContent("shared@company.com");
    expect(dialog).not.toHaveTextContent("套餐 / 工作区说明");
    expect(dialog).toHaveTextContent(/服务商官网/);

    await user.click(within(dialog).getByRole("button", { name: "取消" }));
    expect(ports.experimentalSubscriptions.accept).not.toHaveBeenCalled();
    expect(ports.providers.fetchXaiManagedModels).not.toHaveBeenCalled();

    await confirmRiskGate(user);
    expect(ports.experimentalSubscriptions.accept).toHaveBeenCalledWith({
      provider: "openai",
      target: "codex",
      accountId: workspaceBId,
      riskVersion: RISK_VERSION_V1,
    });
  });

  it("blocks risk confirmation and shows a natural next step when billingIdentity is missing even if proxyReady is true", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    const overview = managedAuthOverviewFixture();
    overview.accounts = [
      {
        ...overview.accounts[0],
        login: "unverified@company.com",
        displayName: "Legacy Workspace",
        health: "ready",
        proxyReady: true,
      },
    ];
    ports.managedAuth.getOverview = vi.fn(async () => overview);

    renderSection(ports, "claude");

    const radio = await screen.findByRole("radio", {
      name: /Legacy Workspace/,
    });
    expect(document.body).not.toHaveTextContent("unverified@company.com");
    expect(document.body).toHaveTextContent("u•••@company.com");

    await user.click(radio);
    expect(screen.queryByRole("button", { name: "了解风险并继续" })).toBeNull();
    expect(
      screen.getByRole("button", { name: "应用到 Claude Code" }),
    ).toBeDisabled();
    expect(screen.getByText(/账号与认证/)).toBeVisible();
    expect(ports.experimentalSubscriptions.accept).not.toHaveBeenCalled();
    expect(ports.providers.fetchXaiManagedModels).not.toHaveBeenCalled();
    expect(ports.providers.bindManagedProxy).not.toHaveBeenCalled();
  });

  it("separates native readiness from proxy readiness: blocks native-only ready and allows proxy-ready despite native reauth", async () => {
    const user = userEvent.setup();
    const nativeOnlyId = `ma1:${"c".repeat(32)}`;
    const proxyReadyNativeExpiredId = `ma1:${"d".repeat(32)}`;
    const ports = configuredPorts();
    const overview = managedAuthOverviewFixture();
    overview.accounts = [
      {
        ...overview.accounts[0],
        accountId: nativeOnlyId,
        login: "native-only@company.com",
        displayName: "Native Only",
        health: "ready",
        proxyReady: false,
        billingIdentity: {
          workspaceLabel: "3333cccc",
          memberTag: nativeOnlyId.slice(-8),
        },
      },
      {
        ...overview.accounts[1],
        accountId: proxyReadyNativeExpiredId,
        login: "proxy-live@company.com",
        displayName: "Proxy Live",
        health: "requires_reauth",
        proxyReady: true,
        billingIdentity: {
          workspaceLabel: "4444dddd",
          memberTag: proxyReadyNativeExpiredId.slice(-8),
        },
      },
    ];
    ports.managedAuth.getOverview = vi.fn(async () => overview);

    renderSection(ports, "claude");

    const nativeOnlyRadio = await screen.findByRole("radio", {
      name: /3333cccc/,
    });
    await user.click(nativeOnlyRadio);
    expect(screen.queryByRole("button", { name: "了解风险并继续" })).toBeNull();
    expect(
      screen.getByRole("button", { name: "应用到 Claude Code" }),
    ).toBeDisabled();
    expect(ports.experimentalSubscriptions.accept).not.toHaveBeenCalled();
    expect(ports.providers.fetchXaiManagedModels).not.toHaveBeenCalled();

    const proxyReadyRadio = screen.getByRole("radio", { name: /4444dddd/ });
    expect(proxyReadyRadio).toBeEnabled();
    await user.click(proxyReadyRadio);
    expect(ports.providers.fetchXaiManagedModels).not.toHaveBeenCalled();
    expect(
      screen.getByRole("button", { name: "了解风险并继续" }),
    ).toBeEnabled();

    await confirmRiskGate(user);
    await waitFor(() =>
      expect(ports.providers.fetchXaiManagedModels).toHaveBeenCalledWith(
        proxyReadyNativeExpiredId,
        { target: "claude", consentId: CONSENT_ID },
      ),
    );
    await user.click(await screen.findByRole("button", { name: modelIds[1] }));
    await user.click(
      screen.getByRole("button", { name: "应用到 Claude Code" }),
    );
    expect(
      await screen.findByText("已将账号订阅应用到 Claude Code"),
    ).toBeVisible();
    expect(ports.providers.bindManagedProxy).toHaveBeenCalledWith({
      app: "claude",
      accountId: proxyReadyNativeExpiredId,
      modelId: modelIds[1],
      consentId: CONSENT_ID,
    });
  });

  it("revokes consent when billingIdentity disappears mid-flow, but retains consent when only unrelated native health expires", async () => {
    const user = userEvent.setup();
    const ports = configuredPorts();
    renderSection(ports, "claude");

    await selectAccountConsentAndModel(user);
    expect(
      screen.getByRole("button", { name: "应用到 Claude Code" }),
    ).toBeEnabled();

    // Unrelated native health expiring while proxyReady stays true must NOT revoke consent
    fireEvent.click(screen.getByTestId("expire-native-only"));
    await waitFor(() =>
      expect(screen.getByLabelText("已选账号与目标信息")).toHaveTextContent(
        "本机转发可用（其他原生登录需重新登录）",
      ),
    );
    expect(
      screen.getByRole("button", { name: "应用到 Claude Code" }),
    ).toBeEnabled();

    // Dropping billingIdentity mid-flow must immediately revoke consent and clear models
    fireEvent.click(screen.getByTestId("drop-billing-identity"));
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "应用到 Claude Code" }),
      ).toBeDisabled(),
    );
    expect(screen.queryByText(/已选模型：/)).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "了解风险并继续" })).toBeNull();
    await user.click(screen.getByRole("button", { name: "刷新订阅账号" }));
    expect(
      await screen.findByRole("button", { name: "了解风险并继续" }),
    ).toBeEnabled();
    expect(screen.queryByText(/已选模型：/)).toBeNull();
    expect(ports.experimentalSubscriptions.accept).toHaveBeenCalledOnce();
    expect(ports.providers.fetchXaiManagedModels).toHaveBeenCalledOnce();
    expect(ports.providers.bindManagedProxy).not.toHaveBeenCalled();
  });
});
