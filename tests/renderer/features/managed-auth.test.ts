import { describe, expect, it } from "vitest";

import {
  connectionActionLabel,
  managedAuthReasonCopy,
} from "@/pages/auth/presentation";

import {
  assertManagedAuthConnectionActionRequest,
  assertStartManagedAuthLoginRequest,
  parseManagedAuthAccountQuota,
  parseManagedAuthCommandError,
  parseManagedAuthLoginSession,
  parseManagedAuthMutationResult,
  parseManagedAuthOverview,
  parseManagedAuthRemovalPreview,
} from "@/shared/features/managed-auth";
import {
  ACCOUNT_REVISION,
  CODEX_CONNECTION_ID,
  CONNECTION_REVISION,
  OPENAI_ACCOUNT_ID,
  XAI_ACCOUNT_ID,
  accountQuotaFixture,
  deviceLoginSessionFixture,
  managedAuthOverviewFixture,
  mutationResultFixture,
  removalPreviewFixture,
} from "../fixtures/managedAuth";

describe("managed auth wire contract", () => {
  it("resumes a local wait without implying a server limit or an unknown exchange can be retried", () => {
    const connection = managedAuthOverviewFixture().connections[0]!;
    for (const reason of [
      "refresh_outcome_unknown",
      "refresh_rate_limited",
      "refresh_paused",
    ] as const) {
      expect(
        parseManagedAuthCommandError({
          contractVersion: 1,
          reasonCode: reason,
        }),
      ).toBe(reason);
      expect(managedAuthReasonCopy(reason)).toMatch(/续期|频率|暂停/);
      expect(
        connectionActionLabel("refresh", {
          ...connection,
          reasonCodes: [reason],
        }),
      ).toBe(reason === "refresh_paused" ? "解除本地暂停" : "刷新状态");
    }
  });

  it("preserves oversized credential failures and shows the save limit", () => {
    const reason = "credential_too_large";
    expect(
      parseManagedAuthCommandError({ contractVersion: 1, reasonCode: reason }),
    ).toBe(reason);
    expect(
      parseManagedAuthLoginSession({
        ...deviceLoginSessionFixture(),
        stage: "failed",
        terminal: true,
        canCancel: false,
        canRetry: true,
        reasonCode: reason,
      }).reasonCode,
    ).toBe(reason);
    expect(managedAuthReasonCopy(reason)).toBe(
      "凭据太长，超过可安全保存的上限，无法保存。",
    );
  });

  it("admits Codex drift choices only on unbound, externally changed file slots", () => {
    const overview = managedAuthOverviewFixture();
    overview.accounts[0].connectedConsumerCount--;
    const connection = overview.connections[0];
    Object.assign(connection, {
      accountId: null,
      authStatus: "disconnected",
      reasonCodes: ["external_change_detected"],
      allowedActions: ["adopt_external", "reapply_account", "refresh"],
    });
    expect(parseManagedAuthOverview(overview).connections[0]).toEqual(
      connection,
    );
    for (const patch of [
      { consumer: "opencode" },
      { provider: "xai" },
      { credentialManager: "unavailable" },
      { authStatus: "connected" },
      { reasonCodes: [] },
      {
        reasonCodes: [
          "external_change_detected",
          "native_projection_unavailable",
        ],
      },
    ]) {
      expect(() =>
        parseManagedAuthOverview({
          ...overview,
          connections: [
            { ...connection, ...patch },
            ...overview.connections.slice(1),
          ],
        }),
      ).toThrow("账号与认证数据不可用");
    }
  });

  it("accepts reapplication after keeping the native login but never adopts that unbound slot again", () => {
    const overview = managedAuthOverviewFixture();
    overview.accounts[0].connectedConsumerCount--;
    const slot = overview.connections[0];
    Object.assign(slot, {
      accountId: null,
      authStatus: "disconnected",
      reasonCodes: ["native_only"],
      allowedActions: ["reapply_account", "refresh"],
    });
    expect(parseManagedAuthOverview(overview).connections[0]).toEqual(slot);
    for (const patch of [
      { officialSessionPreserved: false },
      { officialSessionPreserved: null },
      { allowedActions: ["adopt_external"] },
      { allowedActions: ["reapply_account", "adopt_external"] },
      { consumer: "opencode" },
      { credentialManager: "unavailable" },
      { reasonCodes: ["native_only", "native_projection_unavailable"] },
    ]) {
      expect(() =>
        parseManagedAuthOverview({
          ...overview,
          connections: [
            { ...slot, ...patch },
            ...overview.connections.slice(1),
          ],
        }),
      ).toThrow();
    }
  });

  it("treats Codex exit required as a pre-write response only", () => {
    const reasonCode = "codex_exit_required";
    expect(
      parseManagedAuthCommandError({ contractVersion: 1, reasonCode }),
    ).toBe(reasonCode);
    expect(() =>
      parseManagedAuthMutationResult({
        ...mutationResultFixture(),
        reasonCode,
      }),
    ).toThrow();
  });

  it("keeps account identity, software connection, and request source separate", () => {
    const overview = parseManagedAuthOverview(managedAuthOverviewFixture());
    const account = overview.accounts.find(
      (item) => item.accountId === OPENAI_ACCOUNT_ID,
    );
    const codex = overview.connections.find(
      (item) => item.connectionId === CODEX_CONNECTION_ID,
    );

    expect(account).toMatchObject({
      login: "person@example.com",
      provider: "openai",
      connectedConsumerCount: 2,
    });
    expect(codex).toMatchObject({
      accountId: OPENAI_ACCOUNT_ID,
      requestMode: "third_party_api",
      requestProviderLabel: "DeepSeek API",
      officialSessionPreserved: true,
    });
  });

  it("rejects excess secret-shaped fields and dangling account references", () => {
    const withToken = structuredClone(
      managedAuthOverviewFixture(),
    ) as unknown as Record<string, unknown>;
    const accounts = withToken.accounts as Array<Record<string, unknown>>;
    accounts[0] = { ...accounts[0], refreshToken: "sentinel" };
    expect(() => parseManagedAuthOverview(withToken)).toThrow(
      "账号与认证数据不可用",
    );

    const dangling = structuredClone(managedAuthOverviewFixture());
    dangling.connections[0].accountId = `ma1:${"9".repeat(32)}`;
    expect(() => parseManagedAuthOverview(dangling)).toThrow(
      "账号与认证数据不可用",
    );
  });

  it("cross-checks connected consumer counts instead of trusting summaries", () => {
    const overview = structuredClone(managedAuthOverviewFixture());
    overview.accounts[0].connectedConsumerCount = 1;
    expect(() => parseManagedAuthOverview(overview)).toThrow(
      "账号与认证数据不可用",
    );
  });

  it("accepts a saved proxy slot that is not currently routing", () => {
    const overview = structuredClone(managedAuthOverviewFixture());
    const proxy = overview.connections.find(
      (item) => item.consumer === "fyagent_proxy",
    );
    expect(proxy).toBeDefined();
    proxy!.authStatus = "disconnected";
    proxy!.requestMode = "none";
    proxy!.requestProviderLabel = null;
    expect(
      parseManagedAuthOverview(overview).accounts[0]?.connectedConsumerCount,
    ).toBe(2);
  });

  it("rejects requestMode none with a leftover provider label", () => {
    const overview = structuredClone(managedAuthOverviewFixture());
    const proxy = overview.connections.find(
      (item) => item.consumer === "fyagent_proxy",
    );
    expect(proxy).toBeDefined();
    proxy!.authStatus = "disconnected";
    proxy!.requestMode = "none";
    expect(() => parseManagedAuthOverview(overview)).toThrow(
      "账号与认证数据不可用",
    );
  });

  it.each(["saving_account", "verifying"] as const)(
    "does not advertise cancellation while committing %s",
    (stage) => {
      const session = deviceLoginSessionFixture({
        stage,
        purpose: "reauthenticate",
        accountId: OPENAI_ACCOUNT_ID,
        canCancel: false,
      });
      expect(parseManagedAuthLoginSession(session).canCancel).toBe(false);
      expect(() =>
        parseManagedAuthLoginSession({ ...session, canCancel: true }),
      ).toThrow();
    },
  );

  it("accepts device-code sessions but never exposes browser callback material", () => {
    expect(
      parseManagedAuthLoginSession(deviceLoginSessionFixture()),
    ).toMatchObject({
      method: "device_code",
      userCode: "ABCD-EFGH",
      verificationUri: "https://auth.openai.com/codex/device",
    });

    expect(() =>
      parseManagedAuthLoginSession({
        ...deviceLoginSessionFixture({
          method: "browser_loopback",
          canSwitchToDeviceCode: true,
        }),
        authorizationUrl: "https://auth.openai.com/oauth/authorize?code=x",
      }),
    ).toThrow("账号与认证数据不可用");
  });

  it("parses removal previews and authoritative mutation results", () => {
    expect(
      parseManagedAuthRemovalPreview(removalPreviewFixture()),
    ).toMatchObject({
      accountId: OPENAI_ACCOUNT_ID,
      canApply: true,
    });
    const removal = {
      refresh: "completed",
      connections: "completed",
      nativeSignOut: "not_requested",
      local: "completed",
      serverRevocation: "unsupported",
    };
    expect(
      parseManagedAuthMutationResult({ ...mutationResultFixture(), removal }),
    ).toMatchObject({ removal });
    for (const invalid of [
      { ...removal, accessToken: "must-never-render" },
      { ...removal, serverRevocation: "revoked" },
      { ...removal, local: "unknown" },
    ]) {
      expect(() =>
        parseManagedAuthMutationResult({
          ...mutationResultFixture(),
          removal: invalid,
        }),
      ).toThrow();
    }
    expect(
      parseManagedAuthMutationResult(mutationResultFixture()),
    ).toMatchObject({
      outcome: "completed",
      reasonCode: null,
    });
    expect(
      parseManagedAuthMutationResult({
        ...mutationResultFixture(),
        reasonCode: "pending_restart",
        pendingRestartConsumers: ["codex"],
      }),
    ).toMatchObject({
      outcome: "completed",
      reasonCode: "pending_restart",
      pendingRestartConsumers: ["codex"],
    });
    expect(() =>
      parseManagedAuthMutationResult({
        ...mutationResultFixture(),
        reasonCode: "secret_unavailable",
      }),
    ).toThrow("账号与认证数据不可用");
    expect(
      parseManagedAuthLoginSession(
        deviceLoginSessionFixture({
          stage: "completed",
          terminal: true,
          canCancel: false,
          userCode: null,
          verificationUri: null,
          expiresAt: null,
          accountId: OPENAI_ACCOUNT_ID,
          connectionId: CODEX_CONNECTION_ID,
          reasonCode: "pending_restart",
        }),
      ),
    ).toMatchObject({
      stage: "completed",
      reasonCode: "pending_restart",
    });
  });

  it("accepts only closed billing tags and an explicit proxy readiness flag", () => {
    const overview = managedAuthOverviewFixture();
    const account = overview.accounts[0];
    const billingIdentity = {
      workspaceLabel: "1ff293a0",
      memberTag: OPENAI_ACCOUNT_ID.slice(-8),
    };
    Object.assign(account, { billingIdentity, proxyReady: false });
    expect(parseManagedAuthOverview(overview).accounts[0]).toMatchObject({
      billingIdentity,
      proxyReady: false,
    });
    for (const invalid of [
      { ...billingIdentity, workspaceId: "private" },
      { ...billingIdentity, workspaceLabel: "person@example.test" },
      { ...billingIdentity, memberTag: "private-account" },
      { ...billingIdentity, memberTag: "12345678" },
      { workspaceLabel: "1ff293a0" },
      null,
    ]) {
      Object.assign(account, { billingIdentity: invalid });
      expect(() => parseManagedAuthOverview(overview)).toThrow(
        "账号与认证数据不可用",
      );
    }
    Object.assign(account, { billingIdentity, proxyReady: "false" });
    expect(() => parseManagedAuthOverview(overview)).toThrow(
      "账号与认证数据不可用",
    );
  });

  it("accepts a separate quota revision without changing the action revision", () => {
    const overview = managedAuthOverviewFixture();
    const quotaRevision = `mr1:${"e".repeat(64)}`;
    Object.assign(overview.accounts[0], { quotaRevision });
    expect(parseManagedAuthOverview(overview).accounts[0]).toMatchObject({
      quotaRevision,
      revision: ACCOUNT_REVISION,
    });
    Object.assign(overview.accounts[0], { quotaRevision: "raw-secret" });
    expect(() => parseManagedAuthOverview(overview)).toThrow(
      "账号与认证数据不可用",
    );
  });

  it("binds quota DTO to the requested account and rejects leaks", () => {
    expect(
      parseManagedAuthAccountQuota(
        accountQuotaFixture(OPENAI_ACCOUNT_ID),
        OPENAI_ACCOUNT_ID,
      ),
    ).toMatchObject({
      accountId: OPENAI_ACCOUNT_ID,
      provider: "openai",
      status: "available",
      windows: [{ windowId: "five_hour", remainingPercent: 88 }],
    });
    expect(
      parseManagedAuthAccountQuota(
        accountQuotaFixture(OPENAI_ACCOUNT_ID, {
          status: "native_refresh_required",
          windows: [],
        }),
        OPENAI_ACCOUNT_ID,
      ).status,
    ).toBe("native_refresh_required");
    expect(() =>
      parseManagedAuthAccountQuota(
        accountQuotaFixture(OPENAI_ACCOUNT_ID),
        XAI_ACCOUNT_ID,
      ),
    ).toThrow("账号与认证数据不可用");
    expect(() =>
      parseManagedAuthAccountQuota(
        {
          ...accountQuotaFixture(OPENAI_ACCOUNT_ID),
          error: "raw quota.error",
          access_token: "sk-leak",
        },
        OPENAI_ACCOUNT_ID,
      ),
    ).toThrow("账号与认证数据不可用");
    expect(() =>
      parseManagedAuthAccountQuota(
        accountQuotaFixture(OPENAI_ACCOUNT_ID, {
          status: "available",
          windows: [],
        }),
        OPENAI_ACCOUNT_ID,
      ),
    ).toThrow("账号与认证数据不可用");
  });

  it("accepts only verified plan labels for the matching provider", () => {
    const fresh = accountQuotaFixture(OPENAI_ACCOUNT_ID);
    expect(
      parseManagedAuthAccountQuota(
        { ...fresh, planSummary: "ChatGPT Plus" },
        OPENAI_ACCOUNT_ID,
      ).planSummary,
    ).toBe("ChatGPT Plus");
    expect(() =>
      parseManagedAuthAccountQuota(
        { ...fresh, planSummary: "raw provider data" },
        OPENAI_ACCOUNT_ID,
      ),
    ).toThrow("账号与认证数据不可用");
    expect(() =>
      parseManagedAuthAccountQuota(
        { ...accountQuotaFixture(XAI_ACCOUNT_ID), planSummary: "ChatGPT Plus" },
        XAI_ACCOUNT_ID,
      ),
    ).toThrow("账号与认证数据不可用");
  });

  it("accepts stale quota only with previous windows and a temporary failure", () => {
    const stale = accountQuotaFixture(OPENAI_ACCOUNT_ID, {
      status: "stale",
      reasonCode: "observer_unavailable",
    });
    expect(parseManagedAuthAccountQuota(stale, OPENAI_ACCOUNT_ID)).toEqual(
      stale,
    );
    for (const patch of [
      { windows: [] },
      { reasonCode: "requires_reauth" },
      { reasonCode: null },
    ]) {
      expect(() =>
        parseManagedAuthAccountQuota({ ...stale, ...patch }, OPENAI_ACCOUNT_ID),
      ).toThrow("账号与认证数据不可用");
    }
  });

  it("validates closed mutation requests before native IPC", () => {
    expect(
      assertStartManagedAuthLoginRequest({
        provider: "openai",
        purpose: "connect_consumer",
        consumer: "codex",
        method: "browser_loopback",
        accountId: null,
      }),
    ).toEqual({
      provider: "openai",
      purpose: "connect_consumer",
      consumer: "codex",
      method: "browser_loopback",
      accountId: null,
    });

    expect(() =>
      assertStartManagedAuthLoginRequest({
        provider: "xai",
        purpose: "connect_consumer",
        consumer: "grokbuild",
        method: "browser_loopback",
        accountId: null,
      }),
    ).toThrow("账号与认证请求无效");

    expect(
      assertManagedAuthConnectionActionRequest({
        connectionId: CODEX_CONNECTION_ID,
        expectedRevision: CONNECTION_REVISION,
        action: "switch_account",
        accountId: OPENAI_ACCOUNT_ID,
      }),
    ).toMatchObject({ action: "switch_account" });

    expect(() =>
      assertManagedAuthConnectionActionRequest({
        connectionId: CODEX_CONNECTION_ID,
        expectedRevision: ACCOUNT_REVISION,
        action: "disconnect",
        accountId: OPENAI_ACCOUNT_ID,
      }),
    ).toThrow("账号与认证请求无效");
  });

  it("parses managed-auth command errors without treating them as generic failures", () => {
    expect(
      parseManagedAuthCommandError({
        contractVersion: 1,
        reasonCode: "secret_unavailable",
      }),
    ).toBe("secret_unavailable");
    expect(
      parseManagedAuthCommandError({
        contractVersion: 1,
        reasonCode: "external_change_detected",
      }),
    ).toBe("external_change_detected");
    expect(
      parseManagedAuthCommandError({ reasonCode: "secret_unavailable" }),
    ).toBe(null);
  });
});

it("admits only a masked, challenge-bound login review after the device flow", () => {
  const review = {
    confirmationId: "12345678-1234-4abc-8def-123456789012",
    memberLabel: "p•••@example.org",
    memberTag: "4d3c2b1a",
    workspaceLabel: "a1b2c3d4",
    replacesExisting: false,
    verifiedMember: true,
    matchesExpected: true,
  };
  const value = {
    ...deviceLoginSessionFixture({
      userCode: null,
      verificationUri: null,
      expiresAt: null,
    }),
    stage: "awaiting_confirmation",
    review,
  };
  expect(parseManagedAuthLoginSession(value)).toEqual(value);
  for (const invalid of [
    { ...value, userCode: "ABCD-EFGH" },
    { ...value, review: undefined },
    { ...value, canSwitchToDeviceCode: true },
    { ...value, review: { ...review, memberLabel: "person@example.org" } },
    { ...value, stage: "awaiting_user" },
    { ...value, review: { ...review, accessToken: "synthetic" } },
  ]) {
    expect(() => parseManagedAuthLoginSession(invalid)).toThrow();
  }
});
