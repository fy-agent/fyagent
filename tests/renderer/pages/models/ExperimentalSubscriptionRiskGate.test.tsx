import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createRef } from "react";
import { describe, expect, it, vi } from "vitest";

import {
  ExperimentalSubscriptionRiskGate,
  SelectedAccountIdentityCard,
} from "@/pages/models/ExperimentalSubscriptionRiskGate";
import {
  formatExperimentalAccountHealth,
  formatExperimentalAccountIdentity,
  formatExperimentalAccountMember,
  formatExperimentalAccountOptionSuffix,
  formatExperimentalBillingBlockMessage,
  formatExperimentalBillingMarkers,
  verifyExperimentalBillingEligibility,
} from "@/shared/features/experimental-subscriptions";
import type { ManagedAuthAccountSummary } from "@/shared/features/managed-auth";
import { FeatureProvider } from "@/shared/features/provider";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { TooltipProvider } from "@/shared/ui/primitives";
import {
  managedAuthOverviewFixture,
  OPENAI_ACCOUNT_ID,
  XAI_ACCOUNT_ID,
} from "../../fixtures/managedAuth";

function baseOpenAiAccount(
  overrides: Partial<ManagedAuthAccountSummary> = {},
): ManagedAuthAccountSummary {
  const base = managedAuthOverviewFixture().accounts[0];
  return {
    ...base,
    accountId: OPENAI_ACCOUNT_ID,
    login: "person@example.com",
    displayName: "Personal",
    health: "ready",
    proxyReady: true,
    billingIdentity: {
      workspaceLabel: "1ff293a0",
      memberTag: OPENAI_ACCOUNT_ID.slice(-8),
    },
    ...overrides,
  };
}

function baseXaiAccount(
  overrides: Partial<ManagedAuthAccountSummary> = {},
): ManagedAuthAccountSummary {
  const base = managedAuthOverviewFixture().accounts[1];
  return {
    ...base,
    accountId: XAI_ACCOUNT_ID,
    login: "xai@example.com",
    displayName: null,
    health: "ready",
    proxyReady: true,
    billingIdentity: {
      workspaceLabel: "2aa394b1",
      memberTag: XAI_ACCOUNT_ID.slice(-8),
    },
    ...overrides,
  };
}

describe("Experimental subscription billing identity helpers and fail-closed risk gate (#507)", () => {
  it("masks emails, strips raw subjects/credentials/emails from display names, and disambiguates same-workspace members", () => {
    const memberAId = `ma1:${"c".repeat(32)}`;
    const memberBId = `ma1:${"d".repeat(32)}`;
    const memberA = baseOpenAiAccount({
      accountId: memberAId,
      login: "team@company.org",
      displayName: "Shared",
      billingIdentity: {
        workspaceLabel: "abcdef12",
        memberTag: memberAId.slice(-8),
      },
    });
    const memberB = baseOpenAiAccount({
      accountId: memberBId,
      login: "team@company.org",
      displayName: "Shared",
      billingIdentity: {
        workspaceLabel: "abcdef12",
        memberTag: memberBId.slice(-8),
      },
    });
    const idA = formatExperimentalAccountIdentity(memberA);
    const idB = formatExperimentalAccountIdentity(memberB);
    expect(idA).not.toBe(idB);
    expect(idA).toContain("t•••@company.org");
    expect(idA).toContain("工作区标识 abcdef12");
    expect(idA).toContain(`成员标识 ${memberAId.slice(-8)}`);
    expect(idB).toContain(`成员标识 ${memberBId.slice(-8)}`);
    expect(idA).not.toContain("team@company.org");
    expect(idB).not.toContain("team@company.org");

    const xai = baseXaiAccount();
    expect(formatExperimentalBillingMarkers(xai)).toBe(
      `账号标识 2aa394b1 · 成员标识 ${XAI_ACCOUNT_ID.slice(-8)}`,
    );

    const leakySamples = [
      {
        login: "raw-subject-should-not-leak",
        displayName: "raw-subject-should-not-leak",
      },
      {
        login: "alice@secret.test",
        displayName: "alice@secret.test",
      },
      {
        login: "alice@secret.test",
        displayName: "Alice (alice@secret.test)",
      },
      {
        login: "ChatGPT (subject-iden)",
        displayName: "ChatGPT (subject-iden)",
      },
      {
        login: "auth0|998877665544",
        displayName: "auth0|998877665544",
      },
      {
        login: "sk-live-secret1234567890",
        displayName: "sk-live-secret1234567890",
      },
      {
        login: "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9",
        displayName: "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9",
      },
      {
        login: "org-12345678",
        displayName: "org-12345678",
      },
    ];
    for (const sample of leakySamples) {
      const formatted = formatExperimentalAccountMember(
        baseOpenAiAccount(sample),
      );
      expect(formatted).not.toContain("raw-subject");
      expect(formatted).not.toContain("alice@secret.test");
      expect(formatted).not.toContain("subject-iden");
      expect(formatted).not.toContain("auth0|");
      expect(formatted).not.toContain("sk-live");
      expect(formatted).not.toContain("eyJhbGci");
      expect(formatted).not.toContain("org-12345678");
    }
  });

  it("enforces both valid billingIdentity and explicit proxyReady=true, rejecting malformed tags and omitted proxyReady", () => {
    expect(
      verifyExperimentalBillingEligibility(baseOpenAiAccount()).eligible,
    ).toBe(true);
    expect(
      verifyExperimentalBillingEligibility(
        baseOpenAiAccount({ health: "requires_reauth", proxyReady: true }),
      ).eligible,
    ).toBe(true);

    // Omitted proxyReady must fail closed even when health === "ready"
    expect(
      verifyExperimentalBillingEligibility(
        baseOpenAiAccount({ health: "ready", proxyReady: undefined }),
      ),
    ).toMatchObject({
      eligible: false,
      proxyReady: false,
      blockReason: "proxy_not_ready",
    });

    // Native ready + proxyReady=false must fail closed
    expect(
      verifyExperimentalBillingEligibility(
        baseOpenAiAccount({ health: "ready", proxyReady: false }),
      ),
    ).toMatchObject({
      eligible: false,
      proxyReady: false,
      blockReason: "proxy_not_ready",
    });

    // Missing or malformed billingIdentity must fail closed even when proxyReady=true
    for (const badBilling of [
      undefined,
      { workspaceLabel: "1FF293A0", memberTag: OPENAI_ACCOUNT_ID.slice(-8) },
      { workspaceLabel: "short", memberTag: OPENAI_ACCOUNT_ID.slice(-8) },
      { workspaceLabel: "1ff293a0", memberTag: "deadbeef" },
    ]) {
      expect(
        verifyExperimentalBillingEligibility(
          baseOpenAiAccount({
            proxyReady: true,
            billingIdentity: badBilling,
          }),
        ),
      ).toMatchObject({
        eligible: false,
        hasBillingIdentity: false,
        blockReason: "missing_billing_identity",
      });
    }

    // Both missing
    expect(
      verifyExperimentalBillingEligibility(
        baseOpenAiAccount({ billingIdentity: undefined, proxyReady: false }),
      ),
    ).toMatchObject({
      eligible: false,
      blockReason: "missing_billing_and_proxy",
    });
  });

  it("formats proxy-scoped health and option suffixes honestly across opposite purpose states", () => {
    expect(
      formatExperimentalAccountHealth({ health: "ready", proxyReady: true }),
    ).toBe("本机转发可用");
    expect(
      formatExperimentalAccountHealth({
        health: "requires_reauth",
        proxyReady: true,
      }),
    ).toBe("本机转发可用（其他原生登录需重新登录）");
    expect(
      formatExperimentalAccountHealth({ health: "ready", proxyReady: false }),
    ).toBe("本机转发未就绪");
    expect(
      formatExperimentalAccountHealth({
        health: "ready",
        proxyReady: undefined,
      }),
    ).toBe("本机转发状态待核对");

    expect(
      formatExperimentalAccountOptionSuffix(
        baseOpenAiAccount({ health: "requires_reauth", proxyReady: true }),
        "opt_in_with_consent",
      ),
    ).toBe("");
    expect(
      formatExperimentalAccountOptionSuffix(
        baseOpenAiAccount({ health: "ready", proxyReady: false }),
        "opt_in_with_consent",
      ),
    ).toBe("（本机转发未就绪）");
    expect(
      formatExperimentalAccountOptionSuffix(
        baseOpenAiAccount({ billingIdentity: undefined, proxyReady: true }),
        "opt_in_with_consent",
      ),
    ).toBe("（暂不可确认）");
    expect(
      formatExperimentalBillingBlockMessage(
        baseOpenAiAccount({ billingIdentity: undefined, proxyReady: true }),
        "workbuddy",
      ),
    ).toContain("API Key 配置");
  });

  it("keeps Risk Gate confirm disabled fail-closed when opened with missing billingIdentity or proxyReady=false", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    const onConfirm = vi.fn();
    const onCancel = vi.fn();
    const originRef = createRef<HTMLButtonElement>();

    const { rerender } = render(
      <TooltipProvider>
        <FeatureProvider ports={ports}>
          <ExperimentalSubscriptionRiskGate
            open
            originRef={originRef}
            account={baseOpenAiAccount({
              billingIdentity: undefined,
              proxyReady: true,
            })}
            provider="openai"
            target="codex"
            riskVersion="2026-04-v1"
            submitting={false}
            errorNotice={null}
            onCancel={onCancel}
            onConfirm={onConfirm}
          />
        </FeatureProvider>
      </TooltipProvider>,
    );

    const dialog = await screen.findByRole("dialog", {
      name: "实验性订阅 · 风险确认",
    });
    expect(dialog).toHaveTextContent("工作区与成员标识未识别");
    expect(dialog).toHaveTextContent(
      /换用其他账号.*立即暂停.*取消后续配置.*不会自动恢复/,
    );
    expect(dialog).toHaveTextContent(/账号与认证/);
    expect(dialog).not.toHaveTextContent("person@example.com");
    expect(within(dialog).getByRole("checkbox")).toBeDisabled();
    expect(
      within(dialog).getByRole("button", { name: "确认风险并继续" }),
    ).toBeDisabled();

    rerender(
      <TooltipProvider>
        <FeatureProvider ports={ports}>
          <ExperimentalSubscriptionRiskGate
            open
            originRef={originRef}
            account={baseOpenAiAccount({
              health: "ready",
              proxyReady: false,
            })}
            provider="openai"
            target="codex"
            riskVersion="2026-04-v1"
            submitting={false}
            errorNotice={null}
            onCancel={onCancel}
            onConfirm={onConfirm}
          />
        </FeatureProvider>
      </TooltipProvider>,
    );

    expect(dialog).toHaveTextContent("本机转发未就绪");
    expect(dialog).toHaveTextContent("稍后刷新");
    expect(dialog).not.toHaveTextContent(/仅原生登录|仅可用于原生登录/);
    expect(within(dialog).getByRole("checkbox")).toBeDisabled();
    expect(
      within(dialog).getByRole("button", { name: "确认风险并继续" }),
    ).toBeDisabled();

    rerender(
      <TooltipProvider>
        <FeatureProvider ports={ports}>
          <ExperimentalSubscriptionRiskGate
            open
            originRef={originRef}
            account={baseOpenAiAccount({
              health: "requires_reauth",
              proxyReady: true,
            })}
            provider="openai"
            target="codex"
            riskVersion="2026-04-v1"
            submitting={false}
            errorNotice={null}
            onCancel={onCancel}
            onConfirm={onConfirm}
          />
        </FeatureProvider>
      </TooltipProvider>,
    );

    expect(dialog).toHaveTextContent("本机转发可用（其他原生登录需重新登录）");
    expect(dialog).toHaveTextContent("套餐参考（非工作区）");
    expect(dialog).toHaveTextContent("服务商官网");
    const checkbox = within(dialog).getByRole("checkbox");
    expect(checkbox).toBeEnabled();
    await user.click(checkbox);
    const confirmBtn = within(dialog).getByRole("button", {
      name: "确认风险并继续",
    });
    expect(confirmBtn).toBeEnabled();
    await user.click(confirmBtn);
    expect(onConfirm).toHaveBeenCalledOnce();
  });

  it("renders SelectedAccountIdentityCard without treating planSummary as workspace or exposing full email", () => {
    render(
      <SelectedAccountIdentityCard
        account={baseOpenAiAccount({
          login: "billing-check@corp.example",
          displayName: "Main",
          planSummary: "ChatGPT Team",
          quotaSummary: "额度正常",
        })}
        target="claude"
      />,
    );

    const card = screen.getByLabelText("已选账号与目标信息");
    expect(card).toHaveTextContent("Main（b•••@corp.example）");
    expect(card).toHaveTextContent("工作区标识 1ff293a0");
    expect(card).toHaveTextContent(`成员标识 ${OPENAI_ACCOUNT_ID.slice(-8)}`);
    expect(card).toHaveTextContent("套餐参考（非工作区）");
    expect(card).toHaveTextContent("ChatGPT Team · 额度正常");
    expect(card).toHaveTextContent("以服务商官网为准");
    expect(card).not.toHaveTextContent("billing-check@corp.example");
  });
});
