import { beforeEach, describe, expect, it, vi } from "vitest";

import type {
  AcceptExperimentalSubscriptionRequest,
  ExperimentalSubscriptionsSnapshot,
} from "@/shared/features/experimental-subscriptions";
import {
  createBrowserFeaturePorts,
  NATIVE_ONLY_ERROR,
} from "@/shared/platform/browser/features";
import { changePlanWorkBuddySubscriptionWire } from "../fixtures/changePlans";
import { OPENAI_ACCOUNT_ID, XAI_ACCOUNT_ID } from "../fixtures/managedAuth";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

const CONSENT_ID = "11111111-1111-4111-8111-111111111111";

const validSnapshot: ExperimentalSubscriptionsSnapshot = {
  visible: true,
  riskVersion: "2026-04-v1",
  capabilities: [
    {
      provider: "openai",
      target: "codex",
      policy: "opt_in_with_consent",
    },
    {
      provider: "xai",
      target: "claude",
      policy: "paused_by_maintainer",
    },
    {
      provider: "openai",
      target: "workbuddy",
      policy: "hard_blocked",
    },
  ],
};

async function tauriPorts() {
  const { createTauriFeaturePorts } = await import(
    "@/shared/platform/tauri/features"
  );
  return createTauriFeaturePorts();
}

describe("Experimental subscriptions transport", () => {
  beforeEach(() => {
    invoke.mockReset();
  });

  it("reads and toggles visibility using exact native commands and bounded payloads", async () => {
    const ports = await tauriPorts();
    invoke
      .mockResolvedValueOnce(validSnapshot)
      .mockResolvedValueOnce({ ...validSnapshot, visible: false });

    await expect(ports.experimentalSubscriptions.get()).resolves.toEqual(
      validSnapshot,
    );
    await expect(
      ports.experimentalSubscriptions.setVisible(false),
    ).resolves.toEqual({ ...validSnapshot, visible: false });

    expect(invoke.mock.calls).toEqual([
      ["get_experimental_subscriptions"],
      ["set_experimental_subscriptions_visible", { visible: false }],
    ]);
  });

  it("submits bounded accept payload without plaintext or adapter and verifies returned riskVersion and UUID v4 consentId", async () => {
    const ports = await tauriPorts();
    const request: AcceptExperimentalSubscriptionRequest = {
      provider: "xai",
      target: "claude",
      accountId: XAI_ACCOUNT_ID,
      riskVersion: "2026-04-v1",
    };
    invoke.mockResolvedValueOnce({
      consentId: CONSENT_ID,
      riskVersion: "2026-04-v1",
    });

    await expect(
      ports.experimentalSubscriptions.accept(request),
    ).resolves.toEqual({
      consentId: CONSENT_ID,
      riskVersion: "2026-04-v1",
    });
    expect(invoke).toHaveBeenCalledExactlyOnceWith(
      "accept_experimental_subscription",
      { request },
    );
  });

  it.each([
    null,
    {},
    { ...validSnapshot, visible: "true" },
    { ...validSnapshot, riskVersion: "" },
    { ...validSnapshot, riskVersion: "v1\nline" },
    { ...validSnapshot, riskVersion: "v".repeat(129) },
    { ...validSnapshot, extra: "sentinel" },
    {
      ...validSnapshot,
      capabilities: [
        { provider: "anthropic", target: "claude", policy: "hard_blocked" },
      ],
    },
    {
      ...validSnapshot,
      capabilities: [
        { provider: "xai", target: "desktop", policy: "opt_in_with_consent" },
      ],
    },
    {
      ...validSnapshot,
      capabilities: [
        { provider: "xai", target: "claude", policy: "allow_always" },
      ],
    },
    {
      ...validSnapshot,
      capabilities: [
        {
          provider: "xai",
          target: "claude",
          policy: "opt_in_with_consent",
          adapter: "managed_proxy",
        },
      ],
    },
    {
      ...validSnapshot,
      capabilities: [
        { provider: "xai", target: "claude", policy: "opt_in_with_consent" },
        { provider: "xai", target: "claude", policy: "paused_by_maintainer" },
      ],
    },
  ])("fails closed on malformed policy snapshot %#", async (malformed) => {
    const ports = await tauriPorts();
    invoke.mockResolvedValueOnce(malformed);
    await expect(ports.experimentalSubscriptions.get()).rejects.toThrow();
  });

  it.each([{ visible: "yes" }, { visible: 1 }, { visible: null }])(
    "rejects non-boolean visibility before IPC %#",
    async ({ visible }) => {
      const ports = await tauriPorts();
      await expect(
        ports.experimentalSubscriptions.setVisible(
          visible as unknown as boolean,
        ),
      ).rejects.toThrow();
      expect(invoke).not.toHaveBeenCalled();
    },
  );

  it.each([
    {
      provider: "anthropic",
      target: "claude",
      accountId: XAI_ACCOUNT_ID,
      riskVersion: "v1",
    },
    {
      provider: "xai",
      target: "unknown",
      accountId: XAI_ACCOUNT_ID,
      riskVersion: "v1",
    },
    {
      provider: "xai",
      target: "claude",
      accountId: "legacy-account",
      riskVersion: "v1",
    },
    {
      provider: "xai",
      target: "claude",
      accountId: XAI_ACCOUNT_ID,
      riskVersion: "bad version with spaces",
    },
    {
      provider: "xai",
      target: "claude",
      accountId: XAI_ACCOUNT_ID,
      riskVersion: "v1",
      adapter: "managed_proxy",
    },
    {
      provider: "xai",
      target: "claude",
      accountId: XAI_ACCOUNT_ID,
      riskVersion: "v1",
      disclosureText: "plaintext-not-allowed",
    },
  ])("rejects invalid accept request before IPC %#", async (invalid) => {
    const ports = await tauriPorts();
    await expect(
      ports.experimentalSubscriptions.accept(
        invalid as unknown as AcceptExperimentalSubscriptionRequest,
      ),
    ).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
  });

  it.each([
    null,
    { consentId: "not-a-uuid", riskVersion: "2026-04-v1" },
    {
      consentId: "11111111-1111-1111-8111-111111111111",
      riskVersion: "2026-04-v1",
    },
    { consentId: CONSENT_ID, riskVersion: "2026-05-v2" },
    {
      consentId: CONSENT_ID,
      riskVersion: "2026-04-v1",
      token: "SENTINEL-SECRET",
    },
  ])("fails closed on invalid accept response %#", async (malformed) => {
    const ports = await tauriPorts();
    invoke.mockResolvedValueOnce(malformed);
    await expect(
      ports.experimentalSubscriptions.accept({
        provider: "xai",
        target: "claude",
        accountId: XAI_ACCOUNT_ID,
        riskVersion: "2026-04-v1",
      }),
    ).rejects.toThrow();
  });

  it("preserves closed experimental policy blocked code on accept rejection", async () => {
    const ports = await tauriPorts();
    invoke.mockRejectedValueOnce({
      code: "experimental_subscription_policy_blocked",
    });
    await expect(
      ports.experimentalSubscriptions.accept({
        provider: "xai",
        target: "claude",
        accountId: XAI_ACCOUNT_ID,
        riskVersion: "2026-04-v1",
      }),
    ).rejects.toEqual({ code: "experimental_subscription_policy_blocked" });
  });

  it.each([
    "experimental_subscription_policy_blocked",
    "risk_version_mismatch",
    "account_unavailable",
    "invalid_request",
  ])("按原样识别原生字符串和旧对象错误码 %s", async (code) => {
    const { experimentalSubscriptions: port } = await tauriPorts();
    for (const nativeError of [code, { code }]) {
      invoke.mockRejectedValueOnce(nativeError);
      await expect(
        port.accept({
          provider: "xai",
          target: "claude",
          accountId: XAI_ACCOUNT_ID,
          riskVersion: "2026-04-v1",
        }),
      ).rejects.toStrictEqual({ code });
    }
  });

  it("错误码不猜测前后缀，不返回额外字段或原始内容", async () => {
    const { experimentalSubscriptions: port } = await tauriPorts();
    for (const nativeError of [
      " risk_version_mismatch",
      "RISK_VERSION_MISMATCH",
      "experimental_subscription_policy_blocked PRIVATE",
      { code: "risk_version_mismatch", message: "PRIVATE" },
      { message: "risk_version_mismatch" },
      new Error("risk_version_mismatch"),
      "PRIVATE",
    ]) {
      invoke.mockRejectedValueOnce(nativeError);
      await expect(
        port.accept({
          provider: "xai",
          target: "claude",
          accountId: XAI_ACCOUNT_ID,
          riskVersion: "2026-04-v1",
        }),
      ).rejects.toStrictEqual({ code: "consent_unavailable" });
    }
  });

  it("passes optional UUID v4 consentId on createWorkBuddySubscriptionPlan through Tauri ports and rejects invalid consentId", async () => {
    const ports = await tauriPorts();
    const requestWithConsent = {
      accountId: OPENAI_ACCOUNT_ID,
      modelId: "gpt-5",
      expectedRevision: "rev-1",
      expectedBindingVersion: 1,
      consentId: CONSENT_ID,
    };
    invoke.mockResolvedValueOnce(changePlanWorkBuddySubscriptionWire);
    await expect(
      ports.changePlans.createWorkBuddySubscriptionPlan(requestWithConsent),
    ).resolves.toEqual(changePlanWorkBuddySubscriptionWire);
    expect(invoke).toHaveBeenCalledExactlyOnceWith(
      "create_workbuddy_subscription_plan",
      { request: requestWithConsent },
    );

    invoke.mockReset();
    await expect(
      ports.changePlans.createWorkBuddySubscriptionPlan({
        ...requestWithConsent,
        consentId: "not-a-uuid-v4",
      }),
    ).rejects.toThrow("Change Plan WorkBuddy subscription request is invalid");
    expect(invoke).not.toHaveBeenCalled();
  });

  it("keeps browser experimentalSubscriptions native-only", async () => {
    const browser = createBrowserFeaturePorts();
    await expect(browser.experimentalSubscriptions.get()).rejects.toThrow(
      NATIVE_ONLY_ERROR,
    );
    await expect(
      browser.experimentalSubscriptions.setVisible(true),
    ).rejects.toThrow(NATIVE_ONLY_ERROR);
    await expect(
      browser.experimentalSubscriptions.accept({
        provider: "openai",
        target: "codex",
        accountId: OPENAI_ACCOUNT_ID,
        riskVersion: "v1",
      }),
    ).rejects.toThrow(NATIVE_ONLY_ERROR);
  });
});

describe("退出实验性订阅", () => {
  beforeEach(() => {
    invoke.mockReset();
  });
  it.each(["workbuddy", "codex", "claude", "grokbuild", "opencode"] as const)(
    "只发送已登记的目标 %s",
    async (target) => {
      const ports = await tauriPorts();
      for (const result of [
        { disconnected: true, restored: true },
        { disconnected: true, restored: false },
        { disconnected: false, restored: false },
      ]) {
        invoke.mockResolvedValueOnce(result);
        await expect(
          ports.experimentalSubscriptions.disconnect(target),
        ).resolves.toEqual(result);
        expect(invoke).toHaveBeenLastCalledWith(
          "disconnect_experimental_subscription",
          { target },
        );
      }
      expect(invoke).toHaveBeenCalledTimes(3);
    },
  );
  it("拒绝未知目标、矛盾或夹带秘密的回执，错误不可透传", async () => {
    const { experimentalSubscriptions: port } = await tauriPorts();
    for (const bad of ["other", { target: "codex" }, null]) {
      await expect(port.disconnect(bad as "codex")).rejects.toThrow();
    }
    expect(invoke).not.toHaveBeenCalled();
    for (const bad of [
      null,
      {},
      true,
      { disconnected: true, restored: 1 },
      { disconnected: false, restored: true },
      { disconnected: true, restored: true, token: "private-secret" },
    ]) {
      invoke.mockResolvedValueOnce(bad);
      await expect(port.disconnect("codex")).rejects.toThrow();
    }
    invoke.mockRejectedValueOnce(new Error("private-secret"));
    await expect(port.disconnect("codex")).rejects.not.toThrow(
      /private-secret/,
    );
    await expect(
      createBrowserFeaturePorts().experimentalSubscriptions.disconnect("codex"),
    ).rejects.toThrow(NATIVE_ONLY_ERROR);
  });
});

describe("本机实验性订阅与单项暂停", () => {
  beforeEach(() => {
    invoke.mockReset();
  });
  const active = { target: "codex", provider: "openai", status: "active" };
  it("只取本机目标、服务商、状态，按目标单独暂停", async () => {
    const { experimentalSubscriptions: port } = await tauriPorts();
    const bindings = [
      active,
      { target: "claude", provider: "xai", status: "paused" },
      { target: "opencode", provider: "openai", status: "unknown" },
    ];
    invoke
      .mockResolvedValueOnce(bindings)
      .mockResolvedValueOnce({ paused: true })
      .mockResolvedValueOnce({ paused: false });
    expect(await port.listBindings()).toEqual(bindings);
    expect(await port.pause("codex")).toEqual({ paused: true });
    expect(await port.pause("workbuddy")).toEqual({ paused: false });
    expect(invoke.mock.calls).toEqual([
      ["list_experimental_subscription_bindings"],
      ["pause_experimental_subscription", { target: "codex" }],
      ["pause_experimental_subscription", { target: "workbuddy" }],
    ]);
  });
  it("拒绝重复目标、未登记状态、夹带账号字段和原始错误", async () => {
    const { experimentalSubscriptions: port } = await tauriPorts();
    for (const value of [
      null,
      {},
      [null],
      [active, { ...active, provider: "xai" }],
      [{ ...active, accountId: "private" }],
      [{ ...active, target: "other" }],
      [{ ...active, status: "ready" }],
      [{ ...active, provider: "other" }],
    ]) {
      invoke.mockResolvedValueOnce(value);
      await expect(port.listBindings()).rejects.toThrow();
    }
    invoke.mockRejectedValueOnce(new Error("private-stack"));
    await expect(port.listBindings()).rejects.not.toThrow(/private-stack/);
  });
  it("拒绝未知暂停目标、矛盾回执与浏览器模拟成功", async () => {
    const { experimentalSubscriptions: port } = await tauriPorts();
    await expect(port.pause("other" as "codex")).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
    for (const value of [
      null,
      true,
      {},
      { paused: 0 },
      { paused: true, name: "private" },
    ]) {
      invoke.mockResolvedValueOnce(value);
      await expect(port.pause("opencode")).rejects.toThrow();
    }
    invoke.mockRejectedValueOnce(new Error("private-stack"));
    await expect(port.pause("opencode")).rejects.not.toThrow(/private-stack/);
    const browser = createBrowserFeaturePorts().experimentalSubscriptions;
    await expect(browser.listBindings()).rejects.toThrow(NATIVE_ONLY_ERROR);
    await expect(browser.pause("opencode")).rejects.toThrow(NATIVE_ONLY_ERROR);
  });
});
