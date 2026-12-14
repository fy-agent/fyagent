import { describe, expect, it } from "vitest";

import {
  parseApplyChangePlanOutcome,
  parseCancelChangeJobOutcome,
  parseChangeJobSnapshot,
  parseChangePlan,
} from "@/shared/features/change-plans";
import { changePlanErrorCode } from "@/shared/features/change-plans-ui/changePlanErrors";
import {
  buildChangePlanThreeLineSummary,
  createApplyViewModel,
  isAuthoritativeNoChangeError,
} from "@/shared/features/change-plans-ui/view-model";
import {
  changeJobWire,
  changePlanUpsertWire,
  changePlanWire,
  changePlanWorkBuddyWire,
  changeJobWorkBuddyWire,
  changePlanWorkBuddySubscriptionWire,
} from "../fixtures/changePlans";

describe("Change Plan strict wire parsers", () => {
  it("accepts subscription plans and jobs while requiring exact resource sequences", () => {
    expect(parseChangePlan(changePlanWorkBuddySubscriptionWire)).toEqual(
      changePlanWorkBuddySubscriptionWire,
    );
    const resources = [
      ...changeJobWorkBuddyWire.resources,
      {
        kind: "work_buddy_subscription_binding",
        status: "pending",
        code: "pending",
      },
    ];
    const job = { ...changeJobWorkBuddyWire, resources };
    expect(parseChangeJobSnapshot(job)).toEqual(job);
    expect(parseApplyChangePlanOutcome({ kind: "admitted", job })).toEqual({
      kind: "admitted",
      job,
    });
    for (const invalidResources of [
      [...resources].reverse(),
      resources.slice(1),
      [...resources, resources[2]],
      [...resources, changeJobWire.resources[0]],
    ]) {
      expect(() =>
        parseChangeJobSnapshot({ ...job, resources: invalidResources }),
      ).toThrow("Change Job is unavailable");
    }
  });

  it("accepts the exact nullable plan and job contracts", () => {
    expect(parseChangePlan(changePlanWire)).toEqual(changePlanWire);
    expect(parseChangePlan(changePlanUpsertWire)).toEqual(changePlanUpsertWire);
    expect(parseChangePlan(changePlanWorkBuddyWire)).toEqual(
      changePlanWorkBuddyWire,
    );
    expect(parseChangeJobSnapshot(changeJobWire)).toEqual(changeJobWire);
    expect(parseChangeJobSnapshot(changeJobWorkBuddyWire)).toEqual(
      changeJobWorkBuddyWire,
    );
    expect(
      parseApplyChangePlanOutcome({ kind: "admitted", job: changeJobWire }),
    ).toEqual({ kind: "admitted", job: changeJobWire });
    expect(
      parseApplyChangePlanOutcome({
        kind: "idempotent_replay",
        job: changeJobWire,
      }),
    ).toEqual({ kind: "idempotent_replay", job: changeJobWire });
    expect(
      parseCancelChangeJobOutcome({
        accepted: true,
        code: "accepted",
        jobId: "job-1",
      }),
    ).toEqual({ accepted: true, code: "accepted", jobId: "job-1" });
  });

  it("retains the optional snapshot identity across apply and replay", () => {
    const snapshotId = "12345678-1234-4234-8234-123456789abc";
    const job = { ...changeJobWire, snapshotId };
    for (const kind of ["admitted", "idempotent_replay"]) {
      expect(parseApplyChangePlanOutcome({ kind, job })).toEqual({ kind, job });
    }
    for (const invalid of [
      { ...job, snapshotId: null },
      { ...job, snapshotId: "../secret" },
      { ...job, snapshotId: snapshotId.toUpperCase() },
      { ...job, preimage: "hidden" },
    ])
      expect(() => parseChangeJobSnapshot(invalid)).toThrow();
  });

  it("fails closed on excess keys and unknown enums", () => {
    expect(() =>
      parseChangePlan({ ...changePlanWire, rawConfig: "secret" }),
    ).toThrow("Change Plan is unavailable");
    expect(() =>
      parseChangeJobSnapshot({ ...changeJobWire, status: "future" }),
    ).toThrow("Change Job is unavailable");
    expect(() =>
      parseChangePlan({
        ...changePlanWorkBuddyWire,
        adapter: changePlanWire.adapter,
      }),
    ).toThrow("Change Plan is unavailable");
    expect(() =>
      parseChangeJobSnapshot({
        ...changeJobWorkBuddyWire,
        resources: [
          ...changeJobWire.resources,
          ...changeJobWorkBuddyWire.resources,
        ],
      }),
    ).toThrow("Change Job is unavailable");
    expect(() =>
      parseChangePlan({
        ...changePlanWire,
        adapter: { ...changePlanWire.adapter, writeSet: ["arbitrary_file"] },
      }),
    ).toThrow("Change Plan is unavailable");
    expect(() =>
      parseChangeJobSnapshot({
        ...changeJobWire,
        executionId: "different-job",
      }),
    ).toThrow("Change Job is unavailable");
    expect(() =>
      parseChangeJobSnapshot({
        ...changeJobWire,
        eventSeq: 3,
      }),
    ).toThrow("Change Job is unavailable");
    expect(() =>
      parseApplyChangePlanOutcome({ kind: "rejected", errorCode: "future" }),
    ).toThrow("Change Plan Apply is unavailable");
    expect(() =>
      parseCancelChangeJobOutcome({
        accepted: true,
        code: "commit_point_passed",
        jobId: "job-1",
      }),
    ).toThrow("Change Job Cancel is unavailable");
  });

  it("allows adding, removing, omitting, or reordering faultPoints without blocking preview while rejecting other errors", () => {
    const originalFaultPoints = changePlanWire.adapter.faultPoints ?? [];

    // 1. Added fault point does not block preview
    const withAddedFault = {
      ...changePlanWire,
      adapter: {
        ...changePlanWire.adapter,
        faultPoints: [...originalFaultPoints, "unexpected_fault_injection"],
      },
    };
    expect(parseChangePlan(withAddedFault).planId).toBe(changePlanWire.planId);

    // 2. Reordered fault points do not block preview
    const withReorderedFault = {
      ...changePlanWire,
      adapter: {
        ...changePlanWire.adapter,
        faultPoints: [...originalFaultPoints].reverse(),
      },
    };
    expect(parseChangePlan(withReorderedFault).planId).toBe(
      changePlanWire.planId,
    );

    // 3. Removed fault point does not block preview
    const withRemovedFault = {
      ...changePlanWire,
      adapter: {
        ...changePlanWire.adapter,
        faultPoints: originalFaultPoints.slice(0, 1),
      },
    };
    expect(parseChangePlan(withRemovedFault).planId).toBe(
      changePlanWire.planId,
    );

    // 4. Omitted faultPoints completely does not block preview
    const { faultPoints, ...adapterWithoutFaultPoints } =
      changePlanWire.adapter;
    expect(faultPoints).toBeDefined();
    const withOmittedFault = {
      ...changePlanWire,
      adapter: adapterWithoutFaultPoints,
    };
    expect(parseChangePlan(withOmittedFault).planId).toBe(
      changePlanWire.planId,
    );

    // 5. Version error must still be rejected
    expect(() =>
      parseChangePlan({
        ...changePlanWire,
        adapter: {
          ...changePlanWire.adapter,
          adapterVersion: "2",
        },
      }),
    ).toThrow("Change Plan is unavailable");

    // 6. Operation identity error must still be rejected
    expect(() =>
      parseChangePlan({
        ...changePlanWire,
        adapter: {
          ...changePlanWire.adapter,
          operationType: "workbuddy_models_save",
        },
      }),
    ).toThrow("Change Plan is unavailable");

    // 7. Real read/write set errors must still be rejected
    expect(() =>
      parseChangePlan({
        ...changePlanWire,
        adapter: {
          ...changePlanWire.adapter,
          writeSet: ["arbitrary_file"],
        },
      }),
    ).toThrow("Change Plan is unavailable");

    // 8. Digest error must still be rejected
    expect(() =>
      parseChangePlan({
        ...changePlanWire,
        planDigest: "not-a-valid-sha256-hex-digest",
      }),
    ).toThrow("Change Plan is unavailable");
  });

  it("accepts the four credential/config error codes and legacy code in parseApplyChangePlanOutcome", () => {
    for (const errorCode of [
      "credential_read_failed",
      "managed_binding_unavailable",
      "invalid_configuration",
      "missing_api_key",
      "secret_dependency_unavailable",
    ] as const) {
      expect(
        parseApplyChangePlanOutcome({ kind: "rejected", errorCode }),
      ).toEqual({ kind: "rejected", errorCode });
    }
  });

  it("maps each credential failure reason distinctly without mislabeling read failures or legacy codes as missing API key", () => {
    const readFailed = createApplyViewModel(null, null, {
      busy: false,
      error: { code: "credential_read_failed" },
    });
    expect(readFailed.mode).toBe("blocked");
    expect(readFailed.description).toContain("无法读取系统凭据");
    expect(readFailed.description).not.toContain("已锁定");
    expect(readFailed.description).not.toContain("缺少 API Key");

    const managedUnavailable = createApplyViewModel(null, null, {
      busy: false,
      error: { code: "managed_binding_unavailable" },
    });
    expect(managedUnavailable.mode).toBe("blocked");
    expect(managedUnavailable.description).toContain("账号与认证");

    const invalidConfig = createApplyViewModel(null, null, {
      busy: false,
      error: { code: "invalid_configuration" },
    });
    expect(invalidConfig.mode).toBe("blocked");
    expect(invalidConfig.description).toContain("配置格式异常");

    const missingKey = createApplyViewModel(null, null, {
      busy: false,
      error: { code: "missing_api_key" },
    });
    expect(missingKey.mode).toBe("blocked");
    expect(missingKey.description).toContain("API Key");

    const legacy = createApplyViewModel(null, null, {
      busy: false,
      error: { code: "secret_dependency_unavailable" },
    });
    expect(legacy.mode).toBe("blocked");
    expect(legacy.description).toContain("暂时无法验证凭据");
    expect(legacy.title).not.toContain("缺少可用凭据");
    expect(legacy.description).not.toContain("API Key");
  });

  it("uses concise preview copy in createApplyViewModel", () => {
    const view = createApplyViewModel(changePlanWire, null, {
      busy: false,
      error: null,
      nowMs: (changePlanWire.createdAt + 10) * 1000,
    });
    expect(view.mode).toBe("preview");
    expect(view.description).toBe("确认后将自动备份并写入以下设置。");
    expect(view.preview?.recovery.interruptionLabel).toContain(
      "不会自动再次修改",
    );
  });

  it.each([
    ["codex_provider_switch", changePlanWire, "Codex"],
    ["codex_provider_upsert_and_switch", changePlanUpsertWire, "Codex"],
    ["workbuddy_models_save", changePlanWorkBuddyWire, "WorkBuddy"],
    [
      "workbuddy_subscription_save",
      changePlanWorkBuddySubscriptionWire,
      "WorkBuddy",
    ],
  ] as const)(
    "builds deterministic three-line summary for %s without guessing payment identity",
    (_op, planFixture, expectedSoftware) => {
      const summary = buildChangePlanThreeLineSummary(planFixture);
      expect(summary.rows).toHaveLength(3);
      expect(summary.rows.map((row) => row.label)).toEqual([
        "影响哪些软件",
        "将开放哪些权限",
        "将走哪份计费来源",
      ]);
      expect(summary.rows[0].value).toContain(expectedSoftware);
      expect(summary.rows[1].value).toContain("不额外开放");
      expect(summary.rows[2].verificationStatus).toBe("unverified");
      expect(summary.rows[2].value).toContain("无法核实");
      expect(summary.rows[2].value).toContain("官方");
      expect(summary.rows[2].value).toContain("核对");
      expect(summary.adoptionNote).toContain("核对");
      expect(summary.rows[2].value).not.toContain("127.0.0.1");
    },
  );

  it("reflects secret_dependency_unavailable and restartExpectation accurately in the three-line summary", () => {
    const summary = buildChangePlanThreeLineSummary({
      ...changePlanWire,
      restartExpectation: "unknown",
      secretCapability: "secret_dependency_unavailable",
    });
    expect(summary.rows[0].value).toContain("是否需要重启");
    expect(summary.rows[1].value).toContain("暂时无法验证");
    expect(summary.rows[2].verificationStatus).toBe("unverified");
  });

  it("redacts paths, tokens, internal IDs, arbitrary risks, and raw errors from summary and view model", () => {
    const unsafePlan = {
      ...changePlanUpsertWire,
      planId: "secret-plan-id-999",
      targetProviderId: "internal-target-id-888",
      targetProviderName:
        "sk-live-secret987654321 /Users/alice/.codex/config.toml",
      planDigest: "c".repeat(64),
      baselineDigest: "d".repeat(64),
      dbBaselineProviderId: "db-baseline-internal-777",
      deviceBaselineProviderId: "device-baseline-internal-666",
      currentProviderCode: "opaque_current_code_555",
      targetProviderCode: "opaque_target_code_444",
      evidenceNote: "internal_evidence_note_333",
      risks: [
        { code: "arbitrary_raw_risk_code_222", severity: "raw_severity_111" },
      ],
    };
    const summaryText = JSON.stringify(
      buildChangePlanThreeLineSummary(unsafePlan),
    );
    const { plan: _rawPlan, ...projectedView } = createApplyViewModel(
      unsafePlan,
      null,
      {
        busy: false,
        error: null,
        nowMs: unsafePlan.createdAt * 1000,
      },
    );
    void _rawPlan;
    const viewText = JSON.stringify(projectedView);
    const errorViewText = JSON.stringify(
      createApplyViewModel(null, null, {
        busy: false,
        error: {
          code: "internal",
          message: "raw sqlite failure /Users/alice/db sk-secret000111222",
        },
      }),
    );

    for (const forbidden of [
      "sk-live-secret987654321",
      "/Users/alice/.codex/config.toml",
      "secret-plan-id-999",
      "internal-target-id-888",
      "c".repeat(64),
      "d".repeat(64),
      "db-baseline-internal-777",
      "device-baseline-internal-666",
      "opaque_current_code_555",
      "opaque_target_code_444",
      "internal_evidence_note_333",
      "arbitrary_raw_risk_code_222",
      "raw_severity_111",
    ]) {
      expect(summaryText).not.toContain(forbidden);
      expect(viewText).not.toContain(forbidden);
    }
    expect(errorViewText).not.toContain("raw sqlite failure");
    expect(errorViewText).not.toContain("/Users/alice/db");
    expect(errorViewText).not.toContain("sk-secret000111222");

    const workbuddyWithSecretUrl = {
      ...changePlanWorkBuddyWire,
      targetProviderName:
        "https://user:topsecret@api.example.test/v1?api_key=sk-secret123456",
    };
    const wbSummary = JSON.stringify(
      buildChangePlanThreeLineSummary(workbuddyWithSecretUrl),
    );
    const { plan: _rawWbPlan, ...projectedWbView } = createApplyViewModel(
      workbuddyWithSecretUrl,
      null,
      {
        busy: false,
        error: null,
        nowMs: workbuddyWithSecretUrl.createdAt * 1000,
      },
    );
    void _rawWbPlan;
    const wbView = JSON.stringify(projectedWbView);
    for (const leaked of ["topsecret", "api_key", "sk-secret123456"]) {
      expect(wbSummary).not.toContain(leaked);
      expect(wbView).not.toContain(leaked);
    }
    expect(wbSummary).toContain("api.example.test");
  });

  it("treats only authoritative target_already_current as no-change and never guesses from matching provider or digest", () => {
    expect(
      isAuthoritativeNoChangeError({ code: "target_already_current" }),
    ).toBe(true);
    expect(isAuthoritativeNoChangeError({ code: "stale" })).toBe(false);
    expect(isAuthoritativeNoChangeError(null)).toBe(false);

    const noChangeView = createApplyViewModel(changePlanWire, null, {
      busy: false,
      error: { code: "target_already_current" },
      nowMs: changePlanWire.createdAt * 1000,
    });
    expect(noChangeView.canConfirm).toBe(false);
    expect(noChangeView.canRegenerate).toBe(false);
    expect(noChangeView.preview).toBeNull();
    expect(noChangeView.statusLabel).toBe("无净变化");

    const identicalDigest = "e".repeat(64);
    const sameProviderAndDigestPlan = {
      ...changePlanUpsertWire,
      targetProviderId: "same-provider",
      dbBaselineProviderId: "same-provider",
      deviceBaselineProviderId: "same-provider",
      currentProviderCode: "same_code",
      targetProviderCode: "same_code",
      baselineDigest: identicalDigest,
      planDigest: identicalDigest,
    };
    const confirmableView = createApplyViewModel(
      sameProviderAndDigestPlan,
      null,
      {
        busy: false,
        error: null,
        nowMs: sameProviderAndDigestPlan.createdAt * 1000,
      },
    );
    expect(confirmableView.mode).toBe("preview");
    expect(confirmableView.canConfirm).toBe(true);
    expect(confirmableView.preview).not.toBeNull();
  });
});

describe("Codex route-only changes", () => {
  const code = "proxy_route_required";
  const rejected = { kind: "rejected", errorCode: code };
  const options = { busy: false, error: { code } };

  it("decodes only the closed preview error and exact apply rejection", () => {
    for (const error of [code, { code }, new Error(code), { message: code }]) {
      expect(changePlanErrorCode(error)).toBe(code);
    }
    expect(parseApplyChangePlanOutcome(rejected)).toEqual(rejected);
    expect(changePlanErrorCode(code + " details")).toBe("internal");
    expect(() =>
      parseApplyChangePlanOutcome({ ...rejected, message: code }),
    ).toThrow();
    expect(() =>
      parseApplyChangePlanOutcome({ ...rejected, errorCode: code + " " }),
    ).toThrow();
  });

  it("shows both existing choices on a preview error without a plan", () => {
    const view = createApplyViewModel(null, null, {
      busy: false,
      error: { code: changePlanErrorCode({ code, message: "private text" }) },
    });
    expect(view.mode).toBe("blocked");
    expect(view.title).toBe("请先检查 Codex 连接模式");
    expect(view.description).toMatch(/模型.*Codex.*连接模式/);
    expect(view.description).toMatch(/路由到此供应商.*设为默认供应商/);
    expect(view.description).toContain("回到直连");
    expect(view.description).not.toMatch(/private text|proxy_route_required/);
    expect(view.canConfirm || view.canRegenerate).toBe(false);
  });

  it.each([changePlanUpsertWire, changePlanWire])(
    "retires the old $operation preview and only describes the applicable action",
    (plan) => {
      for (const nowMs of [0, plan.expiresAt * 1000]) {
        const view = createApplyViewModel(plan, null, { ...options, nowMs });
        expect(view.mode).toBe("blocked");
        expect(view.title).toBe("请先检查 Codex 连接模式");
        expect(view.canConfirm || view.canRegenerate).toBe(false);
        expect(view.preview).toBeNull();
        expect(view.description).toMatch(/模型.*Codex.*连接模式/);
        if (plan.operation === "codex_provider_switch") {
          expect(view.description).toMatch(/路由到此供应商.*设为默认供应商/);
          expect(view.description).not.toContain("回到直连");
        } else {
          expect(view.description).toMatch(/回到直连.*预览/);
          expect(view.description).not.toContain("设为默认供应商");
        }
      }
    },
  );

  it("leaves unacknowledged, already admitted, and WorkBuddy outcomes independent", () => {
    for (const plan of [changePlanWire, changePlanUpsertWire]) {
      const unknown = createApplyViewModel(plan, null, {
        ...options,
        admissionUnknown: true,
      });
      expect(unknown.mode).toBe("unknown");
      expect(unknown.description).toContain("查看本次结果");
      expect(unknown.description).not.toMatch(/未更改|直连|连接模式/);
      expect(unknown.canConfirm || unknown.canRegenerate).toBe(false);
    }
    const job = {
      ...changeJobWire,
      status: "failed" as const,
      resultCode: "interrupted_before_write" as const,
    };
    expect(createApplyViewModel(changePlanWire, job, options).title).toBe(
      "本次未写入配置",
    );
    expect(
      createApplyViewModel(changePlanWorkBuddyWire, null, {
        ...options,
        nowMs: 0,
      }).description,
    ).not.toMatch(/Codex|直连/);
  });
});
