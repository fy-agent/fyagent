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
import { beforeEach, describe, expect, it, vi } from "vitest";

import { ExperimentalSubscriptionBindings } from "@/shared/features/controls/ExperimentalSubscriptionBindings";
import { WorkBuddySubscriptionSection } from "@/pages/models/WorkBuddySubscriptionSection";
import {
  getUndoToastsSnapshot,
  resetUndoToastStore,
} from "@/shared/features/change-snapshots-ui/undoToastStore";
import {
  EXPERIMENTAL_SUBSCRIPTIONS_QUERY_KEY,
  type ExperimentalSubscriptionsSnapshot,
} from "@/shared/features/experimental-subscriptions";
import { FeatureProvider } from "@/shared/features/provider";
import { featureKeys } from "@/shared/features/queries";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { TooltipProvider } from "@/shared/ui/primitives";
import {
  changeJobWorkBuddyWire,
  changePlanWorkBuddySubscriptionWire as plan,
} from "../../fixtures/changePlans";
import {
  managedAuthOverviewFixture,
  OPENAI_ACCOUNT_ID,
  XAI_ACCOUNT_ID,
} from "../../fixtures/managedAuth";

const WORKBUDDY_SUB_SNAPSHOT_ID = "ffffffff-ffff-4fff-8fff-fffffffffff1";
const CONSENT_ID = "44444444-4444-4444-8444-444444444444";
const RISK_VERSION_V1 = "2026-04-v1";
const RISK_VERSION_V2 = "2026-05-v2";

function workBuddyPolicy(
  visible = true,
  riskVersion = RISK_VERSION_V1,
  overrides?: Partial<
    Record<
      "openai" | "xai",
      "opt_in_with_consent" | "paused_by_maintainer" | "hard_blocked"
    >
  >,
): ExperimentalSubscriptionsSnapshot {
  return {
    visible,
    riskVersion,
    capabilities: [
      {
        provider: "openai",
        target: "workbuddy",
        policy: overrides?.openai ?? "opt_in_with_consent",
      },
      {
        provider: "xai",
        target: "workbuddy",
        policy: overrides?.xai ?? "opt_in_with_consent",
      },
    ],
  };
}

function eligibleOverviewFixture() {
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
}

function AuthorityControls() {
  const client = useQueryClient();
  return (
    <>
      <button
        onClick={() => {
          const next = eligibleOverviewFixture();
          next.accounts = next.accounts.map((account) => ({
            ...account,
            health: "requires_reauth",
            proxyReady: false,
          }));
          client.setQueryData(featureKeys.managedAuthOverview, next);
        }}
      >
        Expire account
      </button>
      <button
        onClick={() =>
          client.setQueryData(
            featureKeys.managedAuthOverview,
            eligibleOverviewFixture(),
          )
        }
      >
        Restore account
      </button>
      <button
        data-testid="close-subscriptions"
        onClick={() =>
          client.setQueryData(
            EXPERIMENTAL_SUBSCRIPTIONS_QUERY_KEY,
            workBuddyPolicy(false),
          )
        }
      >
        Close subscriptions
      </button>
      <button
        onClick={() => {
          client.setQueryData(
            EXPERIMENTAL_SUBSCRIPTIONS_QUERY_KEY,
            workBuddyPolicy(true, RISK_VERSION_V2),
          );
        }}
      >
        Upgrade risk version
      </button>
    </>
  );
}

const elevatedPlan = {
  ...plan,
  risks: [
    ...plan.risks,
    {
      code: "existing_model_ids_will_be_updated",
      severity: "warning" as const,
    },
  ],
};

function setup(
  planOverride = plan,
  policyOverride:
    | ExperimentalSubscriptionsSnapshot
    | "error" = workBuddyPolicy(),
  withManagement = false,
) {
  const ports = createBrowserFeaturePorts();
  ports.experimentalSubscriptions.get =
    policyOverride === "error"
      ? vi.fn(async () => {
          throw new Error("SENTINEL-POLICY-ERROR");
        })
      : vi.fn(async () => policyOverride);
  ports.experimentalSubscriptions.accept = vi.fn(async (request) => ({
    consentId: CONSENT_ID,
    riskVersion: request.riskVersion,
  }));
  ports.managedAuth.getOverview = vi.fn(async () => eligibleOverviewFixture());
  ports.providers.fetchXaiManagedModels = vi.fn(async () => ({
    models: ["grok-test"],
    truncated: false,
  }));
  ports.workbuddy.getSubscriptionSource = vi.fn(async () => ({
    revision: "before",
    bindingVersion: null,
    source: null,
  }));
  ports.changePlans.createWorkBuddySubscriptionPlan = vi.fn(
    async () => planOverride,
  );
  const job = {
    ...changeJobWorkBuddyWire,
    snapshotId: WORKBUDDY_SUB_SNAPSHOT_ID,
    status: "succeeded" as const,
    resultCode: "applied" as const,
    resources: planOverride.adapter.readSet.map((kind) => ({
      kind,
      status: "matched" as const,
      code: "target_matched",
    })),
    planId: planOverride.planId,
    idempotencyKey: planOverride.planId,
  };
  ports.changePlans.applyChangePlan = vi.fn(async () => ({
    kind: "admitted" as const,
    job,
  }));
  ports.changePlans.getChangeJob = vi.fn(async () => job);
  const props = {
    active: true,
    disabled: false,
    writeTargets: [
      {
        path: "~/.workbuddy/models.json",
        backupPath: "~/.workbuddy/models.json.backup",
        exists: true,
      },
    ],
    onBeginWrite: vi.fn(() => true),
    onEndWrite: vi.fn(),
    onUnconfirmed: vi.fn(),
    onApplyStart: vi.fn(),
    onSaved: vi.fn(),
  };
  const tree = (active: boolean) => (
    <TooltipProvider>
      <FeatureProvider ports={ports}>
        <AuthorityControls />
        {withManagement && (
          <ExperimentalSubscriptionBindings disabled={false} />
        )}
        <WorkBuddySubscriptionSection {...props} active={active} />
      </FeatureProvider>
    </TooltipProvider>
  );
  const view = render(tree(true));
  return {
    job,
    ports,
    props,
    view,
    setActive: (active: boolean) => view.rerender(tree(active)),
  };
}

async function confirmRisk() {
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
}

async function chooseOpenAI() {
  fireEvent.click(await screen.findByRole("radio", { name: /ChatGPT/ }));
  await confirmRisk();
  fireEvent.change(screen.getByLabelText("订阅模型 ID"), {
    target: { value: "gpt-test" },
  });
}

async function previewSubscription() {
  fireEvent.click(
    screen.getByRole("button", { name: "保存 WorkBuddy 订阅设置" }),
  );
  await screen.findByRole("region", { name: "保存 WorkBuddy 订阅设置" });
}

describe("WorkBuddy subscription selection, risk gate, and silent snapshot apply (#507)", () => {
  beforeEach(() => {
    resetUndoToastStore();
  });

  it("hides the positive setup form when visible=false or policy fetch fails, with zero side effects and no in-place switch", async () => {
    const hidden = setup(plan, workBuddyPolicy(false));
    expect(await screen.findByText(/系统与安全 → 实验功能/)).toBeVisible();
    expect(screen.queryByRole("region", { name: "账号订阅设置" })).toBeNull();
    expect(screen.queryByRole("switch")).toBeNull();
    expect(hidden.ports.managedAuth.getOverview).not.toHaveBeenCalled();
    expect(hidden.ports.providers.fetchXaiManagedModels).not.toHaveBeenCalled();
    hidden.view.unmount();

    const failed = setup(plan, "error");
    expect(await screen.findByText(/系统与安全 → 实验功能/)).toBeVisible();
    expect(screen.queryByRole("region", { name: "账号订阅设置" })).toBeNull();
    expect(document.body).not.toHaveTextContent("SENTINEL-POLICY-ERROR");
    expect(failed.ports.managedAuth.getOverview).not.toHaveBeenCalled();
  });

  it("makes zero fetch/accept/plan calls on account select before consent and requires explicit risk confirmation (AC-2)", async () => {
    const { ports, props } = setup(elevatedPlan);
    const xaiRadio = await screen.findByRole("radio", { name: /xAI/ });
    for (const radio of screen.getAllByRole("radio"))
      expect(radio).not.toBeChecked();
    expect(
      screen.getByRole("button", { name: "保存 WorkBuddy 订阅设置" }),
    ).toBeDisabled();

    fireEvent.click(xaiRadio);
    expect(ports.providers.fetchXaiManagedModels).not.toHaveBeenCalled();
    expect(ports.experimentalSubscriptions.accept).not.toHaveBeenCalled();
    expect(
      ports.changePlans.createWorkBuddySubscriptionPlan,
    ).not.toHaveBeenCalled();
    expect(screen.getByLabelText("订阅模型 ID")).toBeDisabled();

    await chooseOpenAI();
    await previewSubscription();
    expect(
      ports.changePlans.createWorkBuddySubscriptionPlan,
    ).toHaveBeenCalledWith({
      accountId: OPENAI_ACCOUNT_ID,
      modelId: "gpt-test",
      expectedRevision: "before",
      expectedBindingVersion: null,
      consentId: CONSENT_ID,
    });
    expect(screen.getByText(/服务地址为 http:/)).toHaveTextContent(
      plan.targetProviderName,
    );
    expect(document.body).toHaveTextContent("~/.workbuddy/models.json");
    expect(document.body).toHaveTextContent("同名模型");
    fireEvent.click(screen.getByRole("button", { name: "关闭" }));
    expect(ports.changePlans.applyChangePlan).not.toHaveBeenCalled();
    expect(props.onEndWrite).toHaveBeenCalledOnce();
    expect(screen.getByLabelText("订阅模型 ID")).toHaveValue("gpt-test");
  });

  it("rejects late catalog responses after changing account", async () => {
    const { ports } = setup();
    let resolve!: (value: { models: string[]; truncated: boolean }) => void;
    vi.mocked(ports.providers.fetchXaiManagedModels).mockReturnValue(
      new Promise((r) => {
        resolve = r;
      }),
    );
    fireEvent.click(await screen.findByRole("radio", { name: /xAI/ }));
    await confirmRisk();
    await waitFor(() =>
      expect(ports.providers.fetchXaiManagedModels).toHaveBeenCalledWith(
        XAI_ACCOUNT_ID,
        { target: "workbuddy", consentId: CONSENT_ID },
      ),
    );
    await chooseOpenAI();
    await act(async () =>
      resolve({ models: ["old-account-model"], truncated: false }),
    );
    expect(document.body).not.toHaveTextContent("old-account-model");
    expect(screen.getByLabelText("订阅模型 ID")).toHaveValue("gpt-test");
  });

  it("invalidates consent and clears models when riskVersion changes or section becomes inactive (AC-3)", async () => {
    const { setActive } = setup(elevatedPlan);
    await chooseOpenAI();
    expect(screen.getByLabelText("订阅模型 ID")).toHaveValue("gpt-test");

    fireEvent.click(
      screen.getByRole("button", { name: "Upgrade risk version" }),
    );
    expect(await screen.findByText(/风险确认版本已更新/)).toBeVisible();
    expect(screen.getByLabelText("订阅模型 ID")).toBeDisabled();
    expect(screen.getByLabelText("订阅模型 ID")).toHaveValue("");
    expect(
      screen.getByRole("button", { name: "了解风险并继续" }),
    ).toBeEnabled();

    await confirmRisk();
    fireEvent.change(screen.getByLabelText("订阅模型 ID"), {
      target: { value: "gpt-v2" },
    });
    setActive(false);
    setActive(true);
    expect(screen.getByLabelText("订阅模型 ID")).toBeDisabled();
    expect(screen.getByLabelText("订阅模型 ID")).toHaveValue("");
  });

  it.each(["paused_by_maintainer", "hard_blocked"] as const)(
    "blocks WorkBuddy subscription when policy is %s",
    async (policy) => {
      const { ports } = setup(
        plan,
        workBuddyPolicy(true, RISK_VERSION_V1, { openai: policy }),
      );
      fireEvent.click(await screen.findByRole("radio", { name: /ChatGPT/ }));
      expect(
        screen.queryByRole("button", { name: "了解风险并继续" }),
      ).toBeNull();
      expect(
        screen.getByRole("button", { name: "保存 WorkBuddy 订阅设置" }),
      ).toBeDisabled();
      expect(ports.experimentalSubscriptions.accept).not.toHaveBeenCalled();
      expect(
        ports.changePlans.createWorkBuddySubscriptionPlan,
      ).not.toHaveBeenCalled();
    },
  );

  it("allows manual xAI input after catalog failure without leaking diagnostics", async () => {
    const { ports } = setup(elevatedPlan);
    vi.mocked(ports.providers.fetchXaiManagedModels).mockRejectedValue(
      new Error("oauth-secret-sentinel"),
    );
    fireEvent.click(await screen.findByRole("radio", { name: /xAI/ }));
    await confirmRisk();
    await screen.findByText("无法加载模型选项");
    fireEvent.change(screen.getByLabelText("订阅模型 ID"), {
      target: { value: "grok-manual" },
    });
    await previewSubscription();
    expect(
      ports.changePlans.createWorkBuddySubscriptionPlan,
    ).toHaveBeenCalledWith(
      expect.objectContaining({
        accountId: XAI_ACCOUNT_ID,
        modelId: "grok-manual",
        consentId: CONSENT_ID,
      }),
    );
    expect(document.body).not.toHaveTextContent("oauth-secret-sentinel");
  });

  it("returns to the chosen subscription on Escape without treating risk consent as write approval", async () => {
    const { ports, props } = setup();
    await chooseOpenAI();
    const user = userEvent.setup();
    const save = screen.getByRole("button", {
      name: "保存 WorkBuddy 订阅设置",
    });
    await user.click(save);
    expect(
      await screen.findByRole("heading", { name: "本次变更摘要" }),
    ).toHaveFocus();
    await user.keyboard("{Escape}");
    await waitFor(() => expect(save).toHaveFocus());
    expect(screen.queryByRole("button", { name: "应用更改" })).toBeNull();
    expect(screen.getByLabelText("订阅模型 ID")).toHaveValue("gpt-test");
    expect(ports.experimentalSubscriptions.accept).toHaveBeenCalledOnce();
    expect(ports.changePlans.applyChangePlan).not.toHaveBeenCalled();
    expect(props.onEndWrite).toHaveBeenCalledOnce();
    expect(props.onSaved).not.toHaveBeenCalled();
    expect(getUndoToastsSnapshot()).toHaveLength(0);
  });

  it("requires confirmation of a notice-only subscription plan after consent, serializes clicks and verifies fresh source before undo", async () => {
    const { ports, props } = setup();
    vi.mocked(ports.workbuddy.getSubscriptionSource)
      .mockResolvedValueOnce({
        revision: "before",
        bindingVersion: null,
        source: null,
      })
      .mockResolvedValueOnce({
        revision: "after",
        bindingVersion: 1,
        source: {
          accountId: OPENAI_ACCOUNT_ID,
          modelId: "gpt-test",
          provider: "openai",
          bindingVersion: 1,
          localBaseUrl: plan.targetProviderName,
        },
      });
    await chooseOpenAI();
    const saveButton = screen.getByRole("button", {
      name: "保存 WorkBuddy 订阅设置",
    });
    fireEvent.click(saveButton);
    fireEvent.click(saveButton);
    await waitFor(() =>
      expect(
        ports.changePlans.createWorkBuddySubscriptionPlan,
      ).toHaveBeenCalledOnce(),
    );
    expect(ports.changePlans.applyChangePlan).not.toHaveBeenCalled();
    expect(ports.workbuddy.getSubscriptionSource).toHaveBeenCalledOnce();
    expect(ports.experimentalSubscriptions.accept).toHaveBeenCalledOnce();
    expect(props.onSaved).not.toHaveBeenCalled();
    expect(getUndoToastsSnapshot()).toHaveLength(0);
    const summary = within(
      await screen.findByTestId("change-plan-three-line-summary"),
    );
    expect(summary.getByText("影响哪些软件")).toBeVisible();
    expect(summary.getByText("将开放哪些权限")).toBeVisible();
    expect(summary.getByText("将走哪份计费来源")).toBeVisible();
    const confirm = screen.getByRole("button", { name: "应用更改" });
    fireEvent.click(confirm);
    fireEvent.click(confirm);
    await screen.findByText("WorkBuddy 订阅配置已保存");
    expect(
      ports.changePlans.createWorkBuddySubscriptionPlan,
    ).toHaveBeenCalledOnce();
    expect(ports.changePlans.applyChangePlan).toHaveBeenCalledExactlyOnceWith({
      planId: plan.planId,
      planDigest: plan.planDigest,
    });
    expect(ports.workbuddy.getSubscriptionSource).toHaveBeenCalledTimes(2);
    expect(props.onApplyStart).toHaveBeenCalledExactlyOnceWith(plan.planId);
    expect(props.onSaved).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({ planId: plan.planId, status: "succeeded" }),
    );
    expect(props.onSaved).toHaveBeenCalledOnce();
    fireEvent.click(screen.getByRole("button", { name: "关闭" }));
    expect(props.onEndWrite).toHaveBeenCalledOnce();
    expect(props.onUnconfirmed).not.toHaveBeenCalled();
    expect(
      screen.queryByRole("region", { name: "保存 WorkBuddy 订阅设置" }),
    ).toBeNull();
    expect(getUndoToastsSnapshot()).toEqual([
      expect.objectContaining({
        snapshotId: WORKBUDDY_SUB_SNAPSHOT_ID,
        apps: ["workbuddy"],
      }),
    ]);
  });

  it.each([
    "read-error",
    "wrong-account",
    "wrong-route",
    "wrong-model",
    "wrong-provider",
    "old-version",
    "failed-job",
    "different-job",
    "different-operation",
    "consumed",
    "internal",
  ])("blocks rewrites and never claims saved on %s", async (failure) => {
    const { ports, props, job } = setup(elevatedPlan);
    await chooseOpenAI();
    await previewSubscription();
    const source = {
      accountId: OPENAI_ACCOUNT_ID,
      modelId: "gpt-test",
      provider: "openai" as const,
      bindingVersion: 1,
      localBaseUrl: plan.targetProviderName,
    };
    const result = { revision: "after", bindingVersion: 1, source };
    if (failure === "read-error")
      vi.mocked(ports.workbuddy.getSubscriptionSource).mockRejectedValue(
        new Error("secret-sentinel"),
      );
    else
      vi.mocked(ports.workbuddy.getSubscriptionSource).mockResolvedValue({
        ...result,
        source: {
          ...source,
          ...(failure === "wrong-account" ? { accountId: XAI_ACCOUNT_ID } : {}),
          ...(failure === "wrong-route"
            ? { localBaseUrl: "http://127.0.0.1:1/wrong" }
            : {}),
          ...(failure === "wrong-model" ? { modelId: "wrong" } : {}),
          ...(failure === "wrong-provider" ? { provider: "xai" as const } : {}),
          ...(failure === "old-version" ? { bindingVersion: 0 } : {}),
        },
      });
    if (failure === "failed-job") {
      const failed = {
        ...job,
        status: "failed" as const,
        resultCode: "recovery_required" as const,
        recoveryState: "recovery_required" as const,
      };
      vi.mocked(ports.changePlans.applyChangePlan).mockResolvedValue({
        kind: "admitted",
        job: failed,
      });
      vi.mocked(ports.changePlans.getChangeJob).mockResolvedValue(failed);
    }
    if (failure === "different-job" || failure === "different-operation") {
      vi.mocked(ports.changePlans.getChangeJob).mockResolvedValue({
        ...job,
        ...(failure === "different-job"
          ? { jobId: "other-job", executionId: "other-job" }
          : { resources: changeJobWorkBuddyWire.resources }),
      });
    }
    if (failure === "consumed" || failure === "internal")
      vi.mocked(ports.changePlans.applyChangePlan).mockResolvedValue({
        kind: "rejected",
        errorCode: failure,
      });
    fireEvent.click(screen.getByRole("button", { name: "应用更改" }));
    await screen.findAllByText("当前配置待确认");
    expect(
      screen.queryByText("WorkBuddy 订阅配置已保存"),
    ).not.toBeInTheDocument();
    expect(props.onUnconfirmed).toHaveBeenCalled();
    expect(document.body).not.toHaveTextContent("设置已保存，并已确认当前配置");
    expect(document.body).not.toHaveTextContent("配置已应用");
    expect(props.onSaved).not.toHaveBeenCalled();
    expect(getUndoToastsSnapshot()).toHaveLength(0);
    if (failure === "different-job" || failure === "different-operation")
      expect(ports.workbuddy.getSubscriptionSource).toHaveBeenCalledOnce();
    expect(document.body).not.toHaveTextContent("secret-sentinel");
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "关闭" })).toBeEnabled(),
    );
    fireEvent.click(screen.getByRole("button", { name: "关闭" }));
    expect(props.onEndWrite).not.toHaveBeenCalled();
    expect(
      screen.getByRole("button", { name: "保存 WorkBuddy 订阅设置" }),
    ).toBeDisabled();
    expect(ports.changePlans.applyChangePlan).toHaveBeenCalledOnce();
  });

  it.each([
    "stale",
    "expired",
    "plan_not_found",
    "credential_read_failed",
  ] as const)(
    "#495 releases the page and keeps the draft when apply is rejected before any write (%s)",
    async (errorCode) => {
      const { ports, props } = setup(elevatedPlan);
      vi.mocked(ports.changePlans.applyChangePlan).mockResolvedValueOnce({
        kind: "rejected",
        errorCode,
      });
      await chooseOpenAI();
      await previewSubscription();
      fireEvent.click(screen.getByRole("button", { name: "应用更改" }));

      expect(await screen.findByText("订阅设置未保存")).toBeVisible();
      expect(screen.queryByText("当前配置待确认")).toBeNull();
      expect(props.onUnconfirmed).not.toHaveBeenCalled();
      expect(props.onEndWrite).toHaveBeenCalledOnce();
      expect(props.onSaved).not.toHaveBeenCalled();
      expect(getUndoToastsSnapshot()).toHaveLength(0);
      expect(
        screen.queryByRole("region", { name: "保存 WorkBuddy 订阅设置" }),
      ).toBeNull();
      expect(screen.getByLabelText("订阅模型 ID")).toHaveValue("gpt-test");
      expect(screen.getByLabelText("订阅模型 ID")).toBeEnabled();
      const save = screen.getByRole("button", {
        name: "保存 WorkBuddy 订阅设置",
      });
      expect(save).toBeEnabled();

      // One click starts a fresh preview from the preserved draft.
      vi.mocked(ports.workbuddy.getSubscriptionSource)
        .mockResolvedValueOnce({
          revision: "before",
          bindingVersion: null,
          source: null,
        })
        .mockResolvedValueOnce({
          revision: "after",
          bindingVersion: 1,
          source: {
            accountId: OPENAI_ACCOUNT_ID,
            modelId: "gpt-test",
            provider: "openai",
            bindingVersion: 1,
            localBaseUrl: plan.targetProviderName,
          },
        });
      fireEvent.click(save);
      await screen.findByRole("region", { name: "保存 WorkBuddy 订阅设置" });
      expect(
        ports.changePlans.createWorkBuddySubscriptionPlan,
      ).toHaveBeenCalledTimes(2);
      expect(
        ports.changePlans.createWorkBuddySubscriptionPlan,
      ).toHaveBeenLastCalledWith(
        expect.objectContaining({ modelId: "gpt-test", consentId: CONSENT_ID }),
      );
      fireEvent.click(screen.getByRole("button", { name: "应用更改" }));
      await screen.findByText("WorkBuddy 订阅配置已保存");
      expect(props.onUnconfirmed).not.toHaveBeenCalled();
    },
  );

  it.each(["stale", "consumed"] as const)(
    "#495 handles mid-apply policy hide rejection cleanly (%s)",
    async (errorCode) => {
      let resolveApply!: (value: {
        kind: "rejected";
        errorCode: typeof errorCode;
      }) => void;
      const { ports, props } = setup(elevatedPlan);
      vi.mocked(ports.changePlans.applyChangePlan).mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            resolveApply = resolve;
          }),
      );
      await chooseOpenAI();
      await previewSubscription();
      fireEvent.click(screen.getByRole("button", { name: "应用更改" }));
      await waitFor(() =>
        expect(ports.changePlans.applyChangePlan).toHaveBeenCalledOnce(),
      );
      // Unmount SavePlanWorkspace mid-apply by flipping experimental visibility off.
      fireEvent.click(screen.getByTestId("close-subscriptions"));
      await act(async () => {
        resolveApply({ kind: "rejected", errorCode });
      });
      if (errorCode === "stale") {
        expect(props.onEndWrite).toHaveBeenCalledOnce();
        expect(props.onUnconfirmed).not.toHaveBeenCalled();
      } else {
        expect(props.onUnconfirmed).toHaveBeenCalledOnce();
      }
    },
  );

  it("rejects the current native label-only plan instead of inventing its service address", async () => {
    const { ports, props } = setup();
    vi.mocked(
      ports.changePlans.createWorkBuddySubscriptionPlan,
    ).mockResolvedValue({
      ...plan,
      targetProviderName: "WorkBuddy subscription",
    });
    await chooseOpenAI();
    fireEvent.click(
      screen.getByRole("button", { name: "保存 WorkBuddy 订阅设置" }),
    );
    await screen.findByText("无法保存订阅设置");
    expect(
      screen.queryByRole("button", { name: "应用更改" }),
    ).not.toBeInTheDocument();
    expect(ports.changePlans.applyChangePlan).not.toHaveBeenCalled();
    expect(props.onEndWrite).toHaveBeenCalledOnce();
  });

  it("revokes confirmation when the selected account expires during preview", async () => {
    const { ports } = setup(elevatedPlan);
    await chooseOpenAI();
    await previewSubscription();
    fireEvent.click(screen.getByRole("button", { name: "Expire account" }));
    await waitFor(() =>
      expect(screen.queryByRole("button", { name: "应用更改" })).toBeNull(),
    );
    expect(ports.changePlans.applyChangePlan).not.toHaveBeenCalled();
  });

  it("withholds workspace success while fresh source readback is pending", async () => {
    const { ports } = setup(elevatedPlan);
    await chooseOpenAI();
    await previewSubscription();
    let resolve!: (
      result: Awaited<ReturnType<typeof ports.workbuddy.getSubscriptionSource>>,
    ) => void;
    vi.mocked(ports.workbuddy.getSubscriptionSource).mockReturnValue(
      new Promise((r) => {
        resolve = r;
      }),
    );
    fireEvent.click(screen.getByRole("button", { name: "应用更改" }));
    await screen.findByRole("heading", { name: "正在核对当前配置" });
    expect(document.body).not.toHaveTextContent("设置已保存，并已确认当前配置");
    expect(document.body).not.toHaveTextContent("配置已应用");
    expect(
      screen.queryByText("WorkBuddy 订阅配置已保存"),
    ).not.toBeInTheDocument();
    await act(async () =>
      resolve({
        revision: "after",
        bindingVersion: 1,
        source: {
          accountId: OPENAI_ACCOUNT_ID,
          modelId: "gpt-test",
          provider: "openai",
          bindingVersion: 1,
          localBaseUrl: plan.targetProviderName,
        },
      }),
    );
    await screen.findByText("WorkBuddy 订阅配置已保存");
    expect(screen.getByText("设置已保存，并已确认当前配置。")).toBeVisible();
  });

  it("never lets late source readback override a job refresh failure", async () => {
    const { ports, props } = setup(elevatedPlan);
    await chooseOpenAI();
    await previewSubscription();
    let resolve!: (
      result: Awaited<ReturnType<typeof ports.workbuddy.getSubscriptionSource>>,
    ) => void;
    vi.mocked(ports.workbuddy.getSubscriptionSource).mockReturnValue(
      new Promise((r) => {
        resolve = r;
      }),
    );
    vi.mocked(ports.changePlans.getChangeJob).mockRejectedValue(
      new Error("unavailable"),
    );
    fireEvent.click(screen.getByRole("button", { name: "应用更改" }));
    await screen.findAllByText("当前配置待确认");
    expect(ports.workbuddy.getSubscriptionSource).toHaveBeenCalledOnce();
    await act(async () =>
      resolve({
        revision: "after",
        bindingVersion: 1,
        source: {
          accountId: OPENAI_ACCOUNT_ID,
          modelId: "gpt-test",
          provider: "openai",
          bindingVersion: 1,
          localBaseUrl: plan.targetProviderName,
        },
      }),
    );
    expect(
      screen.queryByText("WorkBuddy 订阅配置已保存"),
    ).not.toBeInTheDocument();
    expect(document.body).not.toHaveTextContent("设置已保存，并已确认当前配置");
    expect(document.body).not.toHaveTextContent("配置已应用");
    expect(props.onSaved).not.toHaveBeenCalled();
    expect(props.onUnconfirmed).toHaveBeenCalled();
  });

  it("策略关闭时仍保留已打开的退出确认，取消不写入", async () => {
    const { ports, props } = setup();
    ports.experimentalSubscriptions.disconnect = vi.fn();
    await screen.findByRole("radio", { name: /xAI/ });
    fireEvent.click(
      screen.getByRole("button", { name: "退出 WorkBuddy 实验性订阅" }),
    );
    const dialog = await screen.findByRole("dialog", {
      name: "退出 WorkBuddy 实验性订阅",
    });
    fireEvent.click(screen.getByTestId("close-subscriptions"));
    await screen.findByText(/系统与安全 → 实验功能/);
    expect(
      screen.getByRole("dialog", { name: "退出 WorkBuddy 实验性订阅" }),
    ).toBe(dialog);
    fireEvent.click(within(dialog).getByRole("button", { name: "取消" }));
    await waitFor(() => expect(dialog).not.toBeInTheDocument());
    expect(ports.experimentalSubscriptions.disconnect).not.toHaveBeenCalled();
    expect(props.onBeginWrite).not.toHaveBeenCalled();
  });

  it("WorkBuddy 确认期间条款更新，失效窗口关闭后仍提示重新核对", async () => {
    const { ports } = setup();
    fireEvent.click(await screen.findByRole("radio", { name: /xAI/ }));
    vi.mocked(ports.experimentalSubscriptions.accept).mockRejectedValueOnce({
      code: "risk_version_mismatch",
    });
    vi.mocked(ports.experimentalSubscriptions.get).mockResolvedValueOnce(
      workBuddyPolicy(true, RISK_VERSION_V2),
    );
    await confirmRisk();
    expect(screen.getByText("风险确认版本已更新")).toBeVisible();
    expect(ports.providers.fetchXaiManagedModels).not.toHaveBeenCalled();
    expect(
      ports.changePlans.createWorkBuddySubscriptionPlan,
    ).not.toHaveBeenCalled();
    expect(ports.experimentalSubscriptions.accept).toHaveBeenCalledOnce();
  });

  it("取回预览前风险版本变化，旧预览不能自动应用", async () => {
    const { ports, props } = setup();
    let resolve!: (value: typeof plan) => void;
    vi.mocked(
      ports.changePlans.createWorkBuddySubscriptionPlan,
    ).mockReturnValueOnce(
      new Promise((r) => {
        resolve = r;
      }),
    );
    await chooseOpenAI();
    fireEvent.click(
      screen.getByRole("button", { name: "保存 WorkBuddy 订阅设置" }),
    );
    await waitFor(() =>
      expect(
        ports.changePlans.createWorkBuddySubscriptionPlan,
      ).toHaveBeenCalledOnce(),
    );
    fireEvent.click(screen.getByText("Upgrade risk version"));
    await screen.findByText("风险确认版本已更新");
    await act(async () => resolve(plan));
    expect(ports.changePlans.applyChangePlan).not.toHaveBeenCalled();
    expect(props.onUnconfirmed).not.toHaveBeenCalled();
    expect(props.onEndWrite).toHaveBeenCalledOnce();
    expect(
      screen.getByRole("button", { name: "了解风险并继续" }),
    ).toBeEnabled();
  });

  it("读取本机订阅来源时账号失效，不再发送旧同意生成预览", async () => {
    const { ports, props } = setup();
    let resolve!: (
      value: Awaited<ReturnType<typeof ports.workbuddy.getSubscriptionSource>>,
    ) => void;
    vi.mocked(ports.workbuddy.getSubscriptionSource).mockReturnValueOnce(
      new Promise((r) => {
        resolve = r;
      }),
    );
    await chooseOpenAI();
    fireEvent.click(
      screen.getByRole("button", { name: "保存 WorkBuddy 订阅设置" }),
    );
    await waitFor(() =>
      expect(ports.workbuddy.getSubscriptionSource).toHaveBeenCalledOnce(),
    );
    fireEvent.click(screen.getByText("Expire account"));
    await waitFor(() =>
      expect(screen.getByLabelText("订阅模型 ID")).toHaveValue(""),
    );
    fireEvent.click(screen.getByText("Restore account"));
    expect(
      await screen.findByRole("button", { name: "了解风险并继续" }),
    ).toBeDisabled();
    await act(async () =>
      resolve({ revision: "before", bindingVersion: null, source: null }),
    );
    expect(
      ports.changePlans.createWorkBuddySubscriptionPlan,
    ).not.toHaveBeenCalled();
    expect(ports.changePlans.applyChangePlan).not.toHaveBeenCalled();
    expect(props.onEndWrite).toHaveBeenCalledOnce();
    expect(props.onUnconfirmed).not.toHaveBeenCalled();
  });

  it("WorkBuddy 预览因风险版本变化被拒绝时要求重新确认", async () => {
    const { ports, props } = setup();
    vi.mocked(
      ports.changePlans.createWorkBuddySubscriptionPlan,
    ).mockRejectedValueOnce({ code: "risk_version_mismatch" });
    await chooseOpenAI();
    vi.mocked(ports.experimentalSubscriptions.get).mockResolvedValueOnce(
      workBuddyPolicy(true, RISK_VERSION_V2),
    );
    fireEvent.click(
      screen.getByRole("button", { name: "保存 WorkBuddy 订阅设置" }),
    );
    await waitFor(() => expect(props.onEndWrite).toHaveBeenCalledOnce());
    expect(screen.getByText("风险确认版本已更新")).toBeVisible();
    expect(
      screen.getByRole("button", { name: "了解风险并继续" }),
    ).toBeEnabled();
    expect(screen.getByLabelText("订阅模型 ID")).toHaveValue("");
    expect(ports.changePlans.applyChangePlan).not.toHaveBeenCalled();
    expect(props.onUnconfirmed).not.toHaveBeenCalled();
    await confirmRisk();
    expect(ports.experimentalSubscriptions.accept).toHaveBeenLastCalledWith(
      expect.objectContaining({ riskVersion: RISK_VERSION_V2 }),
    );
    expect(screen.queryByText("风险确认版本已更新")).toBeNull();
    expect(screen.getByLabelText("订阅模型 ID")).toHaveValue("");
  });

  it("does not steal focus when a preview arrives after a user moves on", async () => {
    const { ports } = setup();
    let resolve!: (value: typeof plan) => void;
    vi.mocked(
      ports.changePlans.createWorkBuddySubscriptionPlan,
    ).mockReturnValue(
      new Promise((done) => {
        resolve = done;
      }),
    );
    await chooseOpenAI();
    await userEvent.click(
      screen.getByRole("button", { name: "保存 WorkBuddy 订阅设置" }),
    );
    await waitFor(() =>
      expect(
        ports.changePlans.createWorkBuddySubscriptionPlan,
      ).toHaveBeenCalledOnce(),
    );
    const outside = screen.getByRole("button", { name: "Expire account" });
    outside.focus();
    await act(async () => resolve(plan));
    expect(
      await screen.findByRole("heading", { name: "本次变更摘要" }),
    ).toBeVisible();
    expect(outside).toHaveFocus();
    expect(ports.changePlans.applyChangePlan).not.toHaveBeenCalled();
  });

  it("does not publish a late preview after unmount", async () => {
    const { ports, props, view } = setup();
    let resolve!: (value: typeof plan) => void;
    vi.mocked(
      ports.changePlans.createWorkBuddySubscriptionPlan,
    ).mockReturnValue(
      new Promise((r) => {
        resolve = r;
      }),
    );
    await chooseOpenAI();
    fireEvent.click(
      screen.getByRole("button", { name: "保存 WorkBuddy 订阅设置" }),
    );
    await waitFor(() =>
      expect(
        ports.changePlans.createWorkBuddySubscriptionPlan,
      ).toHaveBeenCalled(),
    );
    view.unmount();
    await act(async () => resolve(plan));
    expect(ports.changePlans.applyChangePlan).not.toHaveBeenCalled();
    expect(document.body).not.toHaveTextContent("设置已保存，并已确认当前配置");
    expect(document.body).not.toHaveTextContent("配置已应用");
    expect(props.onSaved).not.toHaveBeenCalled();
  });
});

it("WorkBuddy 暂停后可独立退出，不保存普通配置或读取订阅来源", async () => {
  const { ports, props } = setup(
    plan,
    workBuddyPolicy(true, RISK_VERSION_V1, {
      openai: "paused_by_maintainer",
      xai: "paused_by_maintainer",
    }),
  );
  ports.experimentalSubscriptions.disconnect = vi.fn(async () => ({
    disconnected: true,
    restored: true,
  }));
  ports.workbuddy.saveModels = vi.fn();
  fireEvent.click(
    await screen.findByRole("button", { name: "退出 WorkBuddy 实验性订阅" }),
  );
  fireEvent.click(
    await screen.findByRole("button", { name: "确认退出并恢复" }),
  );
  expect(await screen.findByText(/已退出.*并恢复原配置/)).toHaveTextContent(
    "WorkBuddy",
  );
  expect(
    ports.experimentalSubscriptions.disconnect,
  ).toHaveBeenCalledExactlyOnceWith("workbuddy");
  expect(props.onBeginWrite).toHaveBeenCalledOnce();
  expect(props.onEndWrite).toHaveBeenCalledOnce();
  expect(ports.workbuddy.getSubscriptionSource).not.toHaveBeenCalled();
  expect(ports.workbuddy.saveModels).not.toHaveBeenCalled();
  expect(
    ports.changePlans.createWorkBuddySubscriptionPlan,
  ).not.toHaveBeenCalled();
});

it("手动刷新后读到 WorkBuddy 暂停，清空同目标的旧模型和确认，不受其他目标暂停影响", async () => {
  const { ports } = setup(plan, workBuddyPolicy(), true);
  let paused = false;
  ports.experimentalSubscriptions.listBindings = vi.fn<
    typeof ports.experimentalSubscriptions.listBindings
  >(async () => [
    {
      target: "workbuddy",
      provider: paused ? "openai" : "xai",
      status: "paused",
    },
    { target: "codex", provider: "openai", status: "paused" },
  ]);
  await chooseOpenAI();
  expect(ports.experimentalSubscriptions.listBindings).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "管理已有订阅" }));
  expect(await screen.findByText(/Codex.*已被暂停/)).toBeVisible();
  expect(screen.getByLabelText("订阅模型 ID")).toHaveValue("gpt-test");
  paused = true;
  fireEvent.click(screen.getByRole("button", { name: "刷新订阅状态" }));
  expect(await screen.findByText(/WorkBuddy.*ChatGPT.*已被暂停/)).toBeVisible();
  await waitFor(() =>
    expect(screen.getByLabelText("订阅模型 ID")).toHaveValue(""),
  );
  expect(screen.getByLabelText("订阅模型 ID")).toBeDisabled();
  expect(screen.getByRole("button", { name: "了解风险并继续" })).toBeEnabled();
  expect(ports.experimentalSubscriptions.accept).toHaveBeenCalledOnce();
  expect(
    ports.changePlans.createWorkBuddySubscriptionPlan,
  ).not.toHaveBeenCalled();
});

it("WorkBuddy 成功退出后先前选择的模型和风险确认立即失效", async () => {
  const { ports } = setup();
  ports.experimentalSubscriptions.disconnect = vi.fn(async () => ({
    disconnected: true,
    restored: true,
  }));
  await chooseOpenAI();
  expect(screen.getByLabelText("订阅模型 ID")).toHaveValue("gpt-test");
  fireEvent.click(
    screen.getByRole("button", { name: "退出 WorkBuddy 实验性订阅" }),
  );
  fireEvent.click(
    await screen.findByRole("button", { name: "确认退出并恢复" }),
  );
  expect(await screen.findByText(/已退出.*并恢复原配置/)).toBeVisible();
  await waitFor(() =>
    expect(screen.getByLabelText("订阅模型 ID")).toBeDisabled(),
  );
  expect(screen.getByLabelText("订阅模型 ID")).toHaveValue("");
  expect(screen.getByRole("button", { name: "了解风险并继续" })).toBeEnabled();
  expect(ports.experimentalSubscriptions.accept).toHaveBeenCalledOnce();
});

describe("WorkBuddy billing identity disambiguation and proxy eligibility (#507)", () => {
  beforeEach(() => {
    resetUndoToastStore();
  });

  it("disambiguates same-email, same-name, same-plan OpenAI accounts across options, risk gate, and pending plan summary", async () => {
    const workspaceAId = `ma1:${"a".repeat(32)}`;
    const workspaceBId = `ma1:${"b".repeat(32)}`;
    const { ports } = setup(elevatedPlan);
    const overview = managedAuthOverviewFixture();
    overview.accounts = [
      {
        ...overview.accounts[0],
        accountId: workspaceAId,
        login: "wb-shared@company.com",
        displayName: "Shared Team",
        planSummary: "ChatGPT Business",
        health: "ready",
        proxyReady: true,
        billingIdentity: {
          workspaceLabel: "5555aaaa",
          memberTag: workspaceAId.slice(-8),
        },
      },
      {
        ...overview.accounts[0],
        accountId: workspaceBId,
        login: "wb-shared@company.com",
        displayName: "Shared Team",
        planSummary: "ChatGPT Business",
        health: "ready",
        isDefault: false,
        proxyReady: true,
        billingIdentity: {
          workspaceLabel: "6666bbbb",
          memberTag: workspaceBId.slice(-8),
        },
      },
    ];
    ports.managedAuth.getOverview = vi.fn(async () => overview);

    const radioB = await screen.findByRole("radio", { name: /6666bbbb/ });
    expect(screen.getByRole("radio", { name: /5555aaaa/ })).toBeEnabled();
    expect(document.body).not.toHaveTextContent("wb-shared@company.com");
    expect(document.body).toHaveTextContent("w•••@company.com");

    fireEvent.click(radioB);
    expect(ports.experimentalSubscriptions.accept).not.toHaveBeenCalled();
    expect(
      ports.changePlans.createWorkBuddySubscriptionPlan,
    ).not.toHaveBeenCalled();

    fireEvent.click(
      await screen.findByRole("button", { name: "了解风险并继续" }),
    );
    const dialog = await screen.findByRole("dialog", {
      name: "实验性订阅 · 风险确认",
    });
    expect(dialog).toHaveTextContent("w•••@company.com");
    expect(dialog).toHaveTextContent("6666bbbb");
    expect(dialog).toHaveTextContent(workspaceBId.slice(-8));
    expect(dialog).not.toHaveTextContent("wb-shared@company.com");
    expect(dialog).not.toHaveTextContent("套餐 / 工作区说明");
    fireEvent.click(within(dialog).getByRole("checkbox"));
    fireEvent.click(
      within(dialog).getByRole("button", { name: "确认风险并继续" }),
    );
    await waitFor(() =>
      expect(
        screen.queryByRole("dialog", { name: "实验性订阅 · 风险确认" }),
      ).toBeNull(),
    );

    fireEvent.change(screen.getByLabelText("订阅模型 ID"), {
      target: { value: "gpt-test" },
    });
    await previewSubscription();
    expect(document.body).not.toHaveTextContent("wb-shared@company.com");
    expect(
      screen.getByText(/6666bbbb.*gpt-test|gpt-test.*6666bbbb/),
    ).toBeVisible();
  });

  it("blocks missing billingIdentity and native-only ready accounts, while allowing proxy-ready accounts despite native reauth", async () => {
    const missingMarkerId = `ma1:${"e".repeat(32)}`;
    const nativeOnlyId = `ma1:${"c".repeat(32)}`;
    const proxyReadyExpiredNativeId = `ma1:${"d".repeat(32)}`;
    const { ports } = setup(elevatedPlan);
    const overview = managedAuthOverviewFixture();
    overview.accounts = [
      {
        ...overview.accounts[0],
        accountId: missingMarkerId,
        login: "missing@company.com",
        displayName: "Missing Marker",
        health: "ready",
        proxyReady: true,
      },
      {
        ...overview.accounts[0],
        accountId: nativeOnlyId,
        login: "native@company.com",
        displayName: "Native Only",
        health: "ready",
        proxyReady: false,
        billingIdentity: {
          workspaceLabel: "7777cccc",
          memberTag: nativeOnlyId.slice(-8),
        },
      },
      {
        ...overview.accounts[0],
        accountId: proxyReadyExpiredNativeId,
        login: "proxy@company.com",
        displayName: "Proxy Ready",
        health: "requires_reauth",
        proxyReady: true,
        billingIdentity: {
          workspaceLabel: "8888dddd",
          memberTag: proxyReadyExpiredNativeId.slice(-8),
        },
      },
    ];
    ports.managedAuth.getOverview = vi.fn(async () => overview);

    fireEvent.click(
      await screen.findByRole("radio", { name: /Missing Marker/ }),
    );
    expect(screen.queryByRole("button", { name: "了解风险并继续" })).toBeNull();
    expect(screen.getByText(/账号与认证/)).toBeVisible();
    expect(ports.experimentalSubscriptions.accept).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("radio", { name: /7777cccc/ }));
    expect(screen.queryByRole("button", { name: "了解风险并继续" })).toBeNull();
    expect(ports.experimentalSubscriptions.accept).not.toHaveBeenCalled();

    const proxyRadio = screen.getByRole("radio", { name: /8888dddd/ });
    expect(proxyRadio).toBeEnabled();
    fireEvent.click(proxyRadio);
    await confirmRisk();
    fireEvent.change(screen.getByLabelText("订阅模型 ID"), {
      target: { value: "gpt-test" },
    });
    await previewSubscription();
    expect(screen.getByRole("button", { name: "应用更改" })).toBeEnabled();
  });
});
