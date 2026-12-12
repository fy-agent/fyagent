import { describe, expect, it } from "vitest";

import {
  parseApplyChangePlanOutcome,
  parseCancelChangeJobOutcome,
  parseChangeJobSnapshot,
  parseChangePlan,
} from "@/shared/features/change-plans";
import { createApplyViewModel } from "@/shared/features/change-plans-ui/view-model";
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
});
