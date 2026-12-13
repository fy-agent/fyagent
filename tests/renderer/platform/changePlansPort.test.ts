import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  changeJobWire,
  changePlanWire,
  changePlanWorkBuddyWire,
  changePlanWorkBuddySubscriptionWire,
} from "../fixtures/changePlans";
import { createChangePlansPort } from "@/shared/platform/tauri/feature-ports/changePlans";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

describe("Tauri Change Plans port", () => {
  beforeEach(() => invoke.mockReset());

  it("binds regeneration to the previous ID and digest only", async () => {
    invoke.mockResolvedValue(changePlanWorkBuddyWire);
    const port = createChangePlansPort();
    const request = {
      baseUrl: "https://api.example.test/v1",
      apiKey: "secret",
      allowNoApiKey: false,
      selectedModelIds: ["model-a"],
      manualModelIds: [],
      removedModelIds: [],
      clearExistingApiKeys: false,
      expectedRevision: null,
    };
    const previous = {
      planId: "plan-1",
      planDigest: "a".repeat(64),
      unsafe: "never",
    };
    await port.createWorkBuddySavePlan(request, previous);
    expect(invoke).toHaveBeenCalledWith("create_workbuddy_save_plan", {
      request,
      previousPlan: {
        planId: previous.planId,
        planDigest: previous.planDigest,
      },
    });
    await expect(
      port.createWorkBuddySavePlan(request, {
        ...previous,
        planDigest: "invalid",
      }),
    ).rejects.toThrow();
    expect(invoke).toHaveBeenCalledTimes(1);
  });

  it("uses the seven native commands and bounded payloads", async () => {
    invoke
      .mockResolvedValueOnce(changePlanWire)
      .mockResolvedValueOnce(changePlanWire)
      .mockResolvedValueOnce(changePlanWorkBuddyWire)
      .mockResolvedValueOnce({ kind: "admitted", job: changeJobWire })
      .mockResolvedValueOnce({
        accepted: false,
        code: "commit_point_passed",
        jobId: "job-1",
      })
      .mockResolvedValueOnce(changeJobWire)
      .mockResolvedValueOnce([changeJobWire]);
    const port = createChangePlansPort();

    await port.createCodexProviderSwitchPlan("provider-1");
    await port.createCodexProviderUpsertPlan({
      name: "Gateway",
      baseUrl: "https://codex.example/v1",
      apiKey: "secret",
      modelId: "gpt-5",
    });
    await port.createWorkBuddySavePlan({
      baseUrl: "https://api.example.test/v1",
      apiKey: "secret",
      allowNoApiKey: false,
      selectedModelIds: ["model-a"],
      manualModelIds: [],
      removedModelIds: [],
      clearExistingApiKeys: false,
      expectedRevision: null,
    });
    await port.applyChangePlan({
      planId: "plan-1",
      planDigest: "a".repeat(64),
    });
    await port.cancelChangeJob("job-1");
    await port.getChangeJob("job-1");
    await port.listRecoverableChangeJobs();

    expect(invoke.mock.calls).toEqual([
      ["create_codex_provider_switch_plan", { targetProviderId: "provider-1" }],
      [
        "create_codex_provider_upsert_plan",
        {
          request: {
            name: "Gateway",
            baseUrl: "https://codex.example/v1",
            apiKey: "secret",
            modelId: "gpt-5",
          },
        },
      ],
      [
        "create_workbuddy_save_plan",
        {
          request: {
            baseUrl: "https://api.example.test/v1",
            apiKey: "secret",
            allowNoApiKey: false,
            selectedModelIds: ["model-a"],
            manualModelIds: [],
            removedModelIds: [],
            clearExistingApiKeys: false,
            expectedRevision: null,
          },
        },
      ],
      ["apply_change_plan", { planId: "plan-1", planDigest: "a".repeat(64) }],
      ["cancel_change_job", { jobId: "job-1" }],
      ["get_change_job", { jobId: "job-1" }],
      ["list_recoverable_change_jobs"],
    ]);
  });

  it("rejects invalid requests and excess responses before product use", async () => {
    const port = createChangePlansPort();
    await expect(
      port.createCodexProviderSwitchPlan("../provider"),
    ).rejects.toThrow("Change Plan target is invalid");
    expect(invoke).not.toHaveBeenCalled();

    invoke.mockResolvedValue({ ...changePlanWire, apiKey: "sentinel" });
    await expect(
      port.createCodexProviderSwitchPlan("provider-1"),
    ).rejects.toThrow("Change Plan is unavailable");

    await expect(
      port.createWorkBuddySavePlan({
        baseUrl: "https://api.example.test/v1",
        apiKey: "secret",
        allowNoApiKey: false,
        selectedModelIds: ["model-a"],
        manualModelIds: [],
        overwriteToken: "leaked",
        clearExistingApiKeys: false,
        expectedRevision: null,
      } as never),
    ).rejects.toThrow("Change Plan WorkBuddy save request is invalid");

    await expect(
      port.createCodexProviderUpsertPlan({
        name: "Gateway",
        baseUrl: "https://codex.example/v1",
        apiKey: "secret",
        modelId: "gpt-5",
        codexFeatures: { imageExtension: true, unknownField: true } as never,
      }),
    ).rejects.toThrow("Change Plan upsert request is invalid");
  });

  it("allows empty apiKey when retaining a saved Codex credential and preserves the 4 credential rejection codes", async () => {
    const port = createChangePlansPort();
    invoke.mockRejectedValueOnce("credential_read_failed");
    await expect(
      port.createCodexProviderUpsertPlan({
        name: "Gateway",
        baseUrl: "https://codex.example/v1",
        apiKey: "",
        modelId: "gpt-5",
      }),
    ).rejects.toBe("credential_read_failed");
    expect(invoke).toHaveBeenCalledWith("create_codex_provider_upsert_plan", {
      request: {
        name: "Gateway",
        baseUrl: "https://codex.example/v1",
        apiKey: "",
        modelId: "gpt-5",
      },
    });

    invoke.mockResolvedValueOnce({
      kind: "rejected",
      errorCode: "managed_binding_unavailable",
    });
    expect(
      await port.applyChangePlan({
        planId: "plan-1",
        planDigest: "a".repeat(64),
      }),
    ).toEqual({
      kind: "rejected",
      errorCode: "managed_binding_unavailable",
    });
  });
});

describe("WorkBuddy subscription plan port", () => {
  beforeEach(() => invoke.mockReset());
  const request = {
    accountId: `ma1:${"1".repeat(32)}`,
    modelId: "gpt-5",
    expectedRevision: null,
    expectedBindingVersion: null,
  };
  it("sends only explicit business values and parses the subscription adapter", async () => {
    invoke.mockResolvedValue(changePlanWorkBuddySubscriptionWire);
    expect(
      await createChangePlansPort().createWorkBuddySubscriptionPlan(request),
    ).toEqual(changePlanWorkBuddySubscriptionWire);
    expect(invoke).toHaveBeenCalledTimes(1);
    expect(invoke).toHaveBeenCalledWith("create_workbuddy_subscription_plan", {
      request,
    });
  });
  it.each([
    { ...request, apiKey: "secret" },
    { ...request, baseUrl: "http://127.0.0.1" },
    { ...request, expectedBindingVersion: undefined },
    { ...request, expectedBindingVersion: -1 },
    { ...request, expectedBindingVersion: 1.5 },
    { ...request, expectedRevision: undefined },
    { ...request, accountId: "../other" },
    { ...request, modelId: " " },
  ])(
    "rejects invalid subscription input before invoking native",
    async (invalid) => {
      await expect(
        createChangePlansPort().createWorkBuddySubscriptionPlan(
          invalid as never,
        ),
      ).rejects.toThrow(
        "Change Plan WorkBuddy subscription request is invalid",
      );
      expect(invoke).not.toHaveBeenCalled();
    },
  );
  it("同一预览入口识别新同意、保留旧错误并屏蔽其他详情", async () => {
    const port = createChangePlansPort();
    const submission = {
      ...request,
      consentId: "11111111-1111-4111-8111-111111111111",
    };
    invoke.mockRejectedValueOnce("risk_version_mismatch");
    await expect(
      port.createWorkBuddySubscriptionPlan(submission),
    ).rejects.toStrictEqual({ code: "risk_version_mismatch" });
    expect(invoke).toHaveBeenCalledExactlyOnceWith(
      "create_workbuddy_subscription_plan",
      { request: submission },
    );
    invoke.mockRejectedValueOnce("target_not_found");
    await expect(port.createWorkBuddySubscriptionPlan(request)).rejects.toBe(
      "target_not_found",
    );
    invoke.mockRejectedValueOnce("PRIVATE");
    await expect(port.createWorkBuddySubscriptionPlan(request)).rejects.toThrow(
      /^Change Plan is unavailable$/,
    );
  });
  it("rejects an incomplete subscription resource contract", async () => {
    invoke.mockResolvedValue({
      ...changePlanWorkBuddySubscriptionWire,
      adapter: {
        ...changePlanWorkBuddySubscriptionWire.adapter,
        writeSet: changePlanWorkBuddyWire.adapter.writeSet,
      },
    });
    await expect(
      createChangePlansPort().createWorkBuddySubscriptionPlan(request),
    ).rejects.toThrow("Change Plan is unavailable");
  });
});
