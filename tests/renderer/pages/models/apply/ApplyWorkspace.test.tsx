import { fireEvent, render, screen } from "@testing-library/react";
import { createRef, StrictMode } from "react";
import { Button } from "@/shared/ui/Button";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it, vi } from "vitest";

import { ApplyWorkspace } from "@/shared/features/change-plans-ui/ApplyWorkspace";
import {
  createApplyViewModel,
  presentPlanReceipt,
} from "@/shared/features/change-plans-ui/view-model";
import type {
  ChangeJobSnapshot,
  ChangePlan,
} from "@/shared/features/change-plans";
import {
  changePlanUpsertWire,
  changePlanWorkBuddySubscriptionWire,
  changePlanWorkBuddyWire,
} from "../../../fixtures/changePlans";

const plan: ChangePlan = {
  planId: "plan-1",
  operation: "codex_provider_switch",
  targetProviderId: "provider-1",
  targetProviderName: "Provider One",
  planDigest: "a".repeat(64),
  baselineDigest: "b".repeat(64),
  dbBaselineProviderId: "provider-before",
  deviceBaselineProviderId: "provider-before",
  secretCapability: "no_new_credential_material",
  createdAt: 1_800_000_000,
  expiresAt: 1_800_000_900,
  status: "ready",
  adapter: {
    adapterId: "codex_provider_switch",
    adapterVersion: "1",
    operationType: "codex_provider_switch",
    phases: ["precheck", "snapshot", "managed_write", "readback", "finalize"],
    readSet: [
      "provider_db_current",
      "device_current",
      "target_definition",
      "codex_live_projection",
    ],
    writeSet: [
      "provider_db_current",
      "device_current",
      "codex_live_projection",
    ],
    idempotencyScope: "plan",
    cancelMode: "before_managed_write",
    compensationMode: "writer_owned_rollback",
    faultPoints: ["before_managed_write", "after_managed_write_before_record"],
  },
  currentProviderCode: "provider-before",
  targetProviderCode: "provider-1",
  restartExpectation: "not_required",
  risks: [],
  evidenceNote: "usage_not_observed",
};

function job(overrides: Partial<ChangeJobSnapshot> = {}): ChangeJobSnapshot {
  return {
    jobId: "job-1",
    executionId: "job-1",
    planId: plan.planId,
    idempotencyKey: plan.planId,
    targetProviderId: plan.targetProviderId,
    revision: 1,
    eventSeq: 4,
    status: "running",
    resultCode: "running",
    adapterErrorCode: null,
    steps: [
      { kind: "precheck", status: "succeeded", code: "ok" },
      { kind: "snapshot", status: "succeeded", code: "bound" },
      { kind: "managed_write", status: "running", code: "started" },
      { kind: "readback", status: "pending", code: "pending" },
      { kind: "finalize", status: "pending", code: "pending" },
    ],
    resources: [
      { kind: "provider_db_current", status: "pending", code: "pending" },
      { kind: "device_current", status: "pending", code: "pending" },
      { kind: "target_definition", status: "pending", code: "pending" },
      { kind: "codex_live_projection", status: "pending", code: "pending" },
    ],
    partialResult: {
      succeededSteps: ["precheck", "snapshot"],
      compensatedSteps: [],
      unverifiedSteps: [],
      remainingEffects: [],
      manualActions: [],
    },
    events: [
      {
        sequence: 1,
        phase: "precheck",
        reasonCode: "started",
        createdAt: 1_800_000_001,
      },
    ],
    restartRequirement: "not_required",
    usageEvidence: "not_observed",
    recoveryState: "not_needed",
    diagnosticCode: null,
    liveConfigChanged: false,
    createdAt: 1_800_000_001,
    updatedAt: 1_800_000_002,
    ...overrides,
  };
}

const baseProps = {
  plan,
  job: null,
  busy: false,
  error: null,
  onConfirm: vi.fn(),
  onRegenerate: vi.fn(),
  onClose: vi.fn(),
} as const;

describe("Apply view model", () => {
  it("keeps preview neutral and never treats it as an apply result", () => {
    const view = createApplyViewModel(plan, null, {
      busy: false,
      error: null,
      nowMs: plan.createdAt * 1000,
    });

    expect(view.mode).toBe("preview");
    expect(view.tone).toBe("neutral");
    expect(view.canConfirm).toBe(true);
    expect(view.usageEvidenceCopy).toBeNull();
  });

  it.each([
    ["planned", "planned"],
    ["running", "running"],
    ["succeeded", "applied"],
    ["warning", "applied_with_warning"],
    ["failed", "writer_failed_baseline_restored"],
  ] as const)(
    "maps real job status %s without throwing",
    (status, resultCode) => {
      const view = createApplyViewModel(
        plan,
        job({ status, resultCode, resources: [] }),
        { busy: false, error: null },
      );

      expect(view.statusLabel).not.toBe("");
    },
  );

  it.each(["succeeded", "warning"] as const)(
    "states that %s has no real usage evidence",
    (status) => {
      const view = createApplyViewModel(
        plan,
        job({
          status,
          resultCode:
            status === "succeeded" ? "applied" : "applied_with_warning",
          resources: [
            {
              kind: "provider_db_current",
              status: "matched",
              code: "matched",
            },
          ],
        }),
        { busy: false, error: null },
      );

      expect(view.usageEvidenceCopy).toContain("尚未在目标应用中测试");
    },
  );

  it.each(["mismatched", "unavailable"] as const)(
    "keeps %s readback non-green",
    (status) => {
      const view = createApplyViewModel(
        plan,
        job({
          status: "succeeded",
          resultCode: "applied",
          resources: [
            { kind: "device_current", status, code: "not_confirmed" },
          ],
        }),
        { busy: false, error: null },
      );

      expect(view.tone).not.toBe("success");
      expect(view.mode).toBe("recovery");
    },
  );

  it("keeps a confirmed writer failure non-green", () => {
    const view = createApplyViewModel(
      plan,
      job({
        status: "failed",
        resultCode: "writer_failed_baseline_restored",
        recoveryState: "succeeded",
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
      }),
      { busy: false, error: null },
    );

    expect(view.mode).toBe("failed");
    expect(view.tone).toBe("danger");
    expect(view.title).toBe("配置未应用");
    expect(view.description).toContain("已恢复修改前的设置");
  });

  it("reports only this attempt when an external edit stops an admitted write", () => {
    const stopped = job({
      status: "failed",
      resultCode: "interrupted_before_write",
      recoveryState: "not_needed",
      steps: [
        { kind: "precheck", status: "succeeded", code: "baseline_matched" },
        { kind: "snapshot", status: "succeeded", code: "snapshot_bound" },
        {
          kind: "managed_write",
          status: "skipped",
          code: "interrupted_before_write",
        },
        {
          kind: "readback",
          status: "skipped",
          code: "interrupted_before_write",
        },
        {
          kind: "finalize",
          status: "succeeded",
          code: "interrupted_before_write",
        },
      ],
      partialResult: {
        succeededSteps: ["precheck", "snapshot", "finalize"],
        compensatedSteps: [],
        unverifiedSteps: [],
        remainingEffects: [],
        manualActions: [],
      },
    });
    const view = createApplyViewModel(plan, stopped, {
      busy: false,
      error: null,
    });
    expect(view.mode).toBe("failed");
    expect(view.title).toBe("本次未写入配置");
    expect(view.description).toMatch(/核对当前配置.*重新预览并确认/);
    expect(view.description).not.toMatch(/未变|已恢复/);
    expect(view.partialTruth?.manualActions).toEqual(["检查配置"]);
    expect(view.canConfirm).toBe(false);
    expect(view.canRegenerate).toBe(false);
    expect(
      presentPlanReceipt({
        operation: plan.operation,
        targetProviderName: plan.targetProviderName,
        job: stopped,
      }).status,
    ).toBe("本次未写入配置");
  });

  it("does not claim restoration without a successful recovery", () => {
    const view = createApplyViewModel(
      plan,
      job({
        status: "failed",
        resultCode: "writer_failed_baseline_restored",
        recoveryState: "not_needed",
      }),
      { busy: false, error: null },
    );
    expect(view.tone).toBe("unknown");
    expect(view.description).not.toMatch(/已恢复|未变/);
  });

  it("does not infer a mismatch when the current configuration cannot be read", () => {
    const view = createApplyViewModel(
      plan,
      job({
        status: "failed",
        resultCode: "readback_unavailable",
        recoveryState: "recovery_required",
        resources: [
          {
            kind: "codex_live_projection",
            status: "unavailable",
            code: "unavailable",
          },
        ],
      }),
      { busy: false, error: null },
    );
    expect(view.mode).toBe("recovery");
    expect(view.description).not.toMatch(/未变|不一致|已恢复/);
    expect(view.description).toContain("检查当前设置");
  });

  it("renders pre-write cancellation and interruption without inventing recovery uncertainty", () => {
    const cancelled = createApplyViewModel(
      plan,
      job({
        status: "cancelled",
        resultCode: "cancelled_before_write",
        recoveryState: "not_needed",
        resources: [],
      }),
      { busy: false, error: null },
    );
    expect(cancelled.mode).toBe("failed");
    expect(cancelled.tone).toBe("neutral");
    expect(cancelled.title).toContain("已取消");
    expect(cancelled.description).toBe("本次未写入配置。");

    const interrupted = createApplyViewModel(
      plan,
      job({
        status: "failed",
        resultCode: "interrupted_before_write",
        recoveryState: "succeeded",
        resources: [
          {
            kind: "provider_db_current",
            status: "mismatched",
            code: "target_not_current",
          },
        ],
      }),
      { busy: false, error: null },
    );
    expect(interrupted.mode).toBe("failed");
    expect(interrupted.title).toBe("本次未写入配置");
    expect(interrupted.description).not.toContain("原设置未变");
  });

  it("renders recovered target and compensation from authoritative job fields", () => {
    const recovered = createApplyViewModel(
      plan,
      job({
        status: "warning",
        resultCode: "recovered_target_reached",
        recoveryState: "not_needed",
        resources: [],
      }),
      { busy: false, error: null },
    );
    expect(recovered.mode).toBe("warning");
    expect(recovered.title).toBe("已核对本地配置");

    const compensated = createApplyViewModel(
      plan,
      job({
        steps: [
          { kind: "precheck", status: "succeeded", code: "ok" },
          { kind: "snapshot", status: "succeeded", code: "bound" },
          {
            kind: "managed_write",
            status: "compensated",
            code: "writer_owned_rollback_confirmed",
          },
          { kind: "readback", status: "succeeded", code: "baseline_restored" },
          { kind: "finalize", status: "succeeded", code: "finalized" },
        ],
      }),
      { busy: false, error: null },
    );
    expect(
      compensated.steps.find((step) => step.key.startsWith("managed_write")),
    ).toMatchObject({ detail: "已恢复原设置", status: "succeeded" });
  });

  it.each(["expired", "stale", "consumed", "invalid_digest"])(
    "offers regeneration only for %s",
    (code) => {
      const view = createApplyViewModel(plan, null, {
        busy: false,
        error: { code },
        nowMs: plan.createdAt * 1000,
      });

      expect(view.canConfirm).toBe(false);
      expect(view.canRegenerate).toBe(true);
      expect(view.mode).toBe("regenerate");
    },
  );

  it("disables confirmation when credential admission is blocked", () => {
    const view = createApplyViewModel(null, null, {
      busy: false,
      error: { code: "secret_dependency_unavailable" },
    });

    expect(view.canConfirm).toBe(false);
    expect(view.canRegenerate).toBe(true);
    expect(view.mode).toBe("blocked");
    expect(view.title).toBe("暂时无法验证凭据");
    expect(view.description).not.toContain("API Key");
  });

  it.each([
    [
      "credential_read_failed",
      "无法读取系统凭据",
      "请检查系统凭据库状态后重试",
      "retry_credential",
    ],
    [
      "managed_binding_unavailable",
      "受管账号连接不可用",
      "前往账号与认证检查",
      "open_auth",
    ],
    [
      "invalid_configuration",
      "连接配置格式异常",
      "核对地址或配置项",
      "focus_configuration",
    ],
    ["missing_api_key", "尚未填写 API Key", "补充后再保存", "focus_api_key"],
    [
      "secret_dependency_unavailable",
      "暂时无法验证凭据",
      "重新检查",
      "recheck_credential",
    ],
  ] as const)(
    "projects exact blocked copy and action kind for %s",
    (code, expectedTitle, expectedDescFragment, expectedAction) => {
      const view = createApplyViewModel(null, null, {
        busy: false,
        error: { code },
      });
      expect(view.mode).toBe("blocked");
      expect(view.canConfirm).toBe(false);
      expect(view.canRegenerate).toBe(true);
      expect(view.title).toBe(expectedTitle);
      expect(view.description).toContain(expectedDescFragment);
      expect(view.credentialAction?.kind).toBe(expectedAction);
    },
  );
});

describe("ApplyWorkspace", () => {
  it("moves focus from the save button following a newly inserted Codex preview", () => {
    const save = createRef<HTMLButtonElement>();
    const renderForm = (ready: boolean) => (
      <>
        {ready && (
          <ApplyWorkspace
            {...baseProps}
            plan={changePlanUpsertWire}
            saveButtonRef={save}
          />
        )}
        <Button ref={save} disabled={ready}>
          保存并设为当前配置
        </Button>
      </>
    );
    const { rerender } = render(renderForm(false));
    save.current?.focus();
    expect(save.current).toHaveFocus();
    rerender(renderForm(true));
    expect(screen.getByRole("heading", { name: "本次变更摘要" })).toHaveFocus();
  });

  it("does not treat a Promise returned by scrollIntoView as a useEffect cleanup when confirming switches preview to busy", () => {
    const originalScrollIntoView = Object.getOwnPropertyDescriptor(
      HTMLElement.prototype,
      "scrollIntoView",
    );
    const scrollIntoView = vi.fn(function (this: HTMLElement) {
      return Promise.resolve();
    });
    Object.defineProperty(HTMLElement.prototype, "scrollIntoView", {
      configurable: true,
      writable: true,
      value: scrollIntoView,
    });
    const consoleError = vi.spyOn(console, "error");

    try {
      const save = createRef<HTMLButtonElement>();
      const onConfirm = vi.fn();
      const onRegenerate = vi.fn();
      const onClose = vi.fn();
      const renderForm = (ready: boolean, busy: boolean) => (
        <>
          {ready && (
            <ApplyWorkspace
              {...baseProps}
              plan={changePlanUpsertWire}
              busy={busy}
              saveButtonRef={save}
              onConfirm={onConfirm}
              onRegenerate={onRegenerate}
              onClose={onClose}
            />
          )}
          <Button ref={save} disabled={ready}>
            保存并设为当前配置
          </Button>
        </>
      );

      const { rerender, unmount } = render(renderForm(false, false));
      save.current?.focus();
      expect(save.current).toHaveFocus();

      rerender(renderForm(true, false));
      const summaryHeading = screen.getByRole("heading", {
        name: "本次变更摘要",
      });
      expect(summaryHeading).toHaveFocus();
      expect(scrollIntoView).toHaveBeenCalledTimes(1);
      expect(scrollIntoView).toHaveBeenCalledWith({
        block: "start",
        inline: "nearest",
      });
      expect(scrollIntoView.mock.instances[0]).toBe(summaryHeading);

      fireEvent.click(screen.getByRole("button", { name: "应用更改" }));
      expect(onConfirm).toHaveBeenCalledTimes(1);
      expect(onConfirm).toHaveBeenCalledWith({
        planId: changePlanUpsertWire.planId,
        planDigest: changePlanUpsertWire.planDigest,
      });

      expect(() => rerender(renderForm(true, true))).not.toThrow();
      expect(screen.getByRole("button", { name: "关闭" })).toBeDisabled();
      expect(scrollIntoView).toHaveBeenCalledTimes(1);
      expect(onConfirm).toHaveBeenCalledTimes(1);
      expect(onRegenerate).not.toHaveBeenCalled();
      expect(onClose).not.toHaveBeenCalled();
      expect(() => unmount()).not.toThrow();
      expect(consoleError).not.toHaveBeenCalled();
    } finally {
      consoleError.mockRestore();
      if (originalScrollIntoView) {
        Object.defineProperty(
          HTMLElement.prototype,
          "scrollIntoView",
          originalScrollIntoView,
        );
      } else {
        delete (HTMLElement.prototype as { scrollIntoView?: unknown })
          .scrollIntoView;
      }
    }
  });

  it("does not treat a Promise returned by scrollIntoView as a useEffect cleanup when preview unmounts", () => {
    const originalScrollIntoView = Object.getOwnPropertyDescriptor(
      HTMLElement.prototype,
      "scrollIntoView",
    );
    const scrollIntoView = vi.fn(function (this: HTMLElement) {
      return Promise.resolve();
    });
    Object.defineProperty(HTMLElement.prototype, "scrollIntoView", {
      configurable: true,
      writable: true,
      value: scrollIntoView,
    });
    const consoleError = vi.spyOn(console, "error");

    try {
      const save = createRef<HTMLButtonElement>();
      const onConfirm = vi.fn();
      const onRegenerate = vi.fn();
      const onClose = vi.fn();
      const { unmount } = render(
        <>
          <ApplyWorkspace
            {...baseProps}
            plan={changePlanUpsertWire}
            busy={false}
            saveButtonRef={save}
            onConfirm={onConfirm}
            onRegenerate={onRegenerate}
            onClose={onClose}
          />
          <Button ref={save} disabled>
            保存并设为当前配置
          </Button>
        </>,
      );

      const summaryHeading = screen.getByRole("heading", {
        name: "本次变更摘要",
      });
      expect(summaryHeading).toHaveFocus();
      expect(scrollIntoView).toHaveBeenCalledTimes(1);
      expect(scrollIntoView).toHaveBeenCalledWith({
        block: "start",
        inline: "nearest",
      });
      expect(scrollIntoView.mock.instances[0]).toBe(summaryHeading);

      expect(() => unmount()).not.toThrow();
      expect(onConfirm).not.toHaveBeenCalled();
      expect(onRegenerate).not.toHaveBeenCalled();
      expect(onClose).not.toHaveBeenCalled();
      expect(consoleError).not.toHaveBeenCalled();
    } finally {
      consoleError.mockRestore();
      if (originalScrollIntoView) {
        Object.defineProperty(
          HTMLElement.prototype,
          "scrollIntoView",
          originalScrollIntoView,
        );
      } else {
        delete (HTMLElement.prototype as { scrollIntoView?: unknown })
          .scrollIntoView;
      }
    }
  });

  it("preserves compact result double-frame scroll and frame cancellation when scrollIntoView returns a Promise", () => {
    const originalScrollIntoView = Object.getOwnPropertyDescriptor(
      HTMLElement.prototype,
      "scrollIntoView",
    );
    const scrollIntoView = vi.fn(function (this: HTMLElement) {
      return Promise.resolve();
    });
    Object.defineProperty(HTMLElement.prototype, "scrollIntoView", {
      configurable: true,
      writable: true,
      value: scrollIntoView,
    });

    let nextFrameId = 1;
    const pendingFrames = new Map<number, FrameRequestCallback>();
    const requestFrame = vi
      .spyOn(window, "requestAnimationFrame")
      .mockImplementation((callback: FrameRequestCallback) => {
        const frameId = nextFrameId++;
        pendingFrames.set(frameId, callback);
        return frameId;
      });
    const cancelFrame = vi
      .spyOn(window, "cancelAnimationFrame")
      .mockImplementation((frameId: number) => {
        pendingFrames.delete(frameId);
      });

    try {
      const onConfirm = vi.fn();
      const onRegenerate = vi.fn();
      const onClose = vi.fn();

      // Unmount after the first frame cancels the pending second frame before scrolling.
      const first = render(
        <ApplyWorkspace
          {...baseProps}
          error={{ code: "stale" }}
          onConfirm={onConfirm}
          onRegenerate={onRegenerate}
          onClose={onClose}
        />,
      );
      const firstTitle = screen.getByRole("heading", { level: 2 });
      expect(firstTitle).toHaveFocus();
      expect(scrollIntoView).not.toHaveBeenCalled();
      expect(requestFrame).toHaveBeenCalledTimes(1);

      const frame1 = pendingFrames.get(1);
      expect(frame1).toBeDefined();
      pendingFrames.delete(1);
      frame1!(16);
      expect(requestFrame).toHaveBeenCalledTimes(2);
      expect(scrollIntoView).not.toHaveBeenCalled();

      first.unmount();
      expect(cancelFrame).toHaveBeenCalledWith(2);
      expect(pendingFrames.size).toBe(0);
      expect(scrollIntoView).not.toHaveBeenCalled();

      // Completing both frames scrolls the header anchor once and unmounts cleanly.
      const second = render(
        <ApplyWorkspace
          {...baseProps}
          error={{ code: "stale" }}
          onConfirm={onConfirm}
          onRegenerate={onRegenerate}
          onClose={onClose}
        />,
      );
      const secondTitle = screen.getByRole("heading", { level: 2 });
      const secondHeader = secondTitle.closest("header");
      expect(secondTitle).toHaveFocus();
      expect(secondHeader).not.toBeNull();

      const frame3 = pendingFrames.get(3);
      expect(frame3).toBeDefined();
      pendingFrames.delete(3);
      frame3!(32);
      expect(scrollIntoView).not.toHaveBeenCalled();

      const frame4 = pendingFrames.get(4);
      expect(frame4).toBeDefined();
      pendingFrames.delete(4);
      frame4!(48);
      expect(scrollIntoView).toHaveBeenCalledTimes(1);
      expect(scrollIntoView).toHaveBeenCalledWith({
        block: "start",
        inline: "nearest",
      });
      expect(scrollIntoView.mock.instances[0]).toBe(secondHeader);

      expect(() => second.unmount()).not.toThrow();
      expect(onConfirm).not.toHaveBeenCalled();
      expect(onRegenerate).not.toHaveBeenCalled();
      expect(onClose).not.toHaveBeenCalled();
    } finally {
      requestFrame.mockRestore();
      cancelFrame.mockRestore();
      if (originalScrollIntoView) {
        Object.defineProperty(
          HTMLElement.prototype,
          "scrollIntoView",
          originalScrollIntoView,
        );
      } else {
        delete (HTMLElement.prototype as { scrollIntoView?: unknown })
          .scrollIntoView;
      }
    }
  });

  it("does not submit while rendering a preview", () => {
    const onConfirm = vi.fn();
    render(<ApplyWorkspace {...baseProps} onConfirm={onConfirm} />);

    expect(onConfirm).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "应用更改" })).toBeEnabled();
  });

  it("submits only planId and planDigest once under StrictMode and repeat clicks", () => {
    const onConfirm = vi.fn((input: { planId: string; planDigest: string }) => {
      void input;
      return new Promise<void>(() => {});
    });
    render(
      <StrictMode>
        <ApplyWorkspace {...baseProps} onConfirm={onConfirm} />
      </StrictMode>,
    );

    const confirm = screen.getByRole("button", { name: "应用更改" });
    fireEvent.click(confirm);
    fireEvent.click(confirm);

    expect(onConfirm).toHaveBeenCalledTimes(1);
    expect(onConfirm).toHaveBeenCalledWith({
      planId: plan.planId,
      planDigest: plan.planDigest,
    });
    expect(Object.keys(onConfirm.mock.calls[0][0])).toEqual([
      "planId",
      "planDigest",
    ]);
  });

  it("renders only regenerate and close actions for a stale plan", () => {
    render(<ApplyWorkspace {...baseProps} error={{ code: "stale" }} />);

    expect(
      screen.queryByRole("button", { name: "应用更改" }),
    ).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "重新生成预览" })).toBeEnabled();
    expect(screen.getByRole("button", { name: "关闭" })).toBeEnabled();
  });

  it("announces live job status and honest usage evidence", () => {
    render(
      <ApplyWorkspace
        {...baseProps}
        job={job({
          status: "warning",
          resultCode: "applied_with_warning",
          resources: [
            {
              kind: "provider_db_current",
              status: "matched",
              code: "matched",
            },
          ],
        })}
      />,
    );

    expect(
      screen.getByText("尚未在目标应用中测试", { exact: false }),
    ).toBeVisible();
    expect(
      screen.getByText("需要操作", { selector: ".fy-apply-live" }),
    ).toHaveAttribute("aria-live", "polite");
  });

  it("shows the actual write scope without empty warnings or premature results", () => {
    render(<ApplyWorkspace {...baseProps} />);

    expect(screen.getByRole("heading", { name: "将要更改" })).toBeVisible();
    expect(
      screen.queryByRole("heading", { name: "需要注意" }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("heading", { name: "执行进度" }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("heading", { name: "应用结果" }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("heading", { name: "失败或中断时" }),
    ).not.toBeInTheDocument();
    expect(
      screen.getByText(
        "FyAgent 当前 Provider、Codex 当前 Provider、Codex 配置文件",
      ),
    ).toBeVisible();
    const details = screen.getByText("配置详情").closest("details");
    expect(details).not.toHaveAttribute("open");
    expect(
      screen.queryByText(plan.currentProviderCode),
    ).not.toBeInTheDocument();
    expect(details).toHaveTextContent("不会自动再次修改");
    expect(
      screen.queryByRole("button", { name: "取消" }),
    ).not.toBeInTheDocument();
  });

  it("preserves required restart and meaningful warnings from the native plan", () => {
    render(
      <ApplyWorkspace
        {...baseProps}
        plan={{
          ...plan,
          restartExpectation: "recommended",
          risks: [
            { code: "local_configuration_write", severity: "notice" },
            { code: "existing_model_ids_will_be_updated", severity: "warning" },
          ],
        }}
      />,
    );
    expect(screen.getByText("建议重启 Codex")).toBeVisible();
    expect(screen.getByText("同名模型会更新现有设置（注意）")).toBeVisible();
    expect(
      screen.queryByText("将修改本机配置文件（提示）"),
    ).not.toBeInTheDocument();
  });

  it("keeps pending steps pending and does not promise recovery before readback", () => {
    const view = createApplyViewModel(plan, job(), {
      busy: false,
      error: null,
    });
    expect(
      view.steps.find((step) => step.key.startsWith("readback")),
    ).toMatchObject({
      status: "pending",
      current: false,
      detail: "等待中",
    });
    expect(view.partialTruth).toBeNull();
    render(
      <ApplyWorkspace
        {...baseProps}
        job={job({
          status: "failed",
          resultCode: "recovery_required",
          recoveryState: "recovery_required",
          partialResult: {
            succeededSteps: [],
            compensatedSteps: [],
            unverifiedSteps: ["readback"],
            remainingEffects: [],
            manualActions: [],
          },
        })}
      />,
    );
    expect(
      screen.queryByRole("heading", { name: "将要更改" }),
    ).not.toBeInTheDocument();
    expect(screen.getByText("待核对，请检查当前配置")).toBeVisible();
    expect(screen.queryByText("没有检测到残留更改")).not.toBeInTheDocument();
    expect(screen.queryByText("无需额外操作")).not.toBeInTheDocument();
  });

  it("renders actionable partial results without backend diagnostics", () => {
    render(
      <ApplyWorkspace
        {...baseProps}
        job={job({
          status: "failed",
          resultCode: "recovery_required",
          eventSeq: 7,
          partialResult: {
            succeededSteps: ["precheck", "snapshot"],
            compensatedSteps: ["managed_write"],
            unverifiedSteps: ["readback"],
            remainingEffects: ["provider_db_current"],
            manualActions: ["retry_readback"],
          },
        })}
      />,
    );

    expect(screen.queryByText(/后端事件序号/)).not.toBeInTheDocument();
    expect(screen.getByText("2")).toBeVisible();
    expect(screen.getByText("重新检查当前配置")).toBeVisible();
    expect(screen.getAllByText("FyAgent 当前 Provider").length).toBeGreaterThan(
      0,
    );
  });

  it("keeps resource uncertainty even when the unverified step list is empty", () => {
    render(
      <ApplyWorkspace
        {...baseProps}
        job={job({
          status: "failed",
          resultCode: "readback_unavailable",
          resources: [
            {
              kind: "codex_live_projection",
              status: "unavailable",
              code: "unavailable",
            },
          ],
        })}
      />,
    );
    expect(screen.getByText("待核对，请检查当前配置")).toBeVisible();
    expect(screen.queryByText("无需额外操作")).not.toBeInTheDocument();
  });

  it("renders the unified three-line summary once for each ChangePlan operation without guessing billing identity", () => {
    const cases = [
      { fixture: plan, software: "Codex" },
      { fixture: changePlanUpsertWire, software: "Codex" },
      { fixture: changePlanWorkBuddyWire, software: "WorkBuddy" },
      { fixture: changePlanWorkBuddySubscriptionWire, software: "WorkBuddy" },
    ] as const;

    for (const { fixture, software } of cases) {
      const { unmount } = render(
        <ApplyWorkspace {...baseProps} plan={fixture} />,
      );
      const summaries = screen.getAllByTestId("change-plan-three-line-summary");
      expect(summaries).toHaveLength(1);
      const summary = summaries[0]!;
      expect(summary).toHaveTextContent("影响哪些软件");
      expect(summary).toHaveTextContent("将开放哪些权限");
      expect(summary).toHaveTextContent("将走哪份计费来源");
      expect(summary).toHaveTextContent(software);
      expect(summary).toHaveTextContent("无法核实");
      expect(summary).toHaveTextContent("官方");
      expect(summary).toHaveTextContent("核对");
      unmount();
    }
  });

  it("hides the three-line preview summary after a job starts and preserves progress and result views", () => {
    render(<ApplyWorkspace {...baseProps} job={job()} />);
    expect(
      screen.queryByTestId("change-plan-three-line-summary"),
    ).not.toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "执行进度" })).toBeVisible();
    expect(screen.getByRole("heading", { name: "应用结果" })).toBeVisible();
  });

  it("never leaks raw error messages, internal IDs, digests, paths, tokens, or arbitrary risks in the DOM", () => {
    const unsafePlan: ChangePlan = {
      ...plan,
      planId: "opaque-plan-id-abc",
      targetProviderId: "opaque-provider-id-def",
      targetProviderName: "/Users/alice/.codex/auth.json sk-token-secret999",
      planDigest: "f".repeat(64),
      baselineDigest: "0".repeat(64),
      dbBaselineProviderId: "db-base-secret-id",
      deviceBaselineProviderId: "dev-base-secret-id",
      currentProviderCode: "opaque_cur_code",
      targetProviderCode: "opaque_tgt_code",
      evidenceNote: "opaque_evidence_note",
      risks: [{ code: "custom_untrusted_risk", severity: "custom_severity" }],
    };

    const { rerender } = render(
      <ApplyWorkspace {...baseProps} plan={unsafePlan} />,
    );
    for (const leaked of [
      "opaque-plan-id-abc",
      "opaque-provider-id-def",
      "/Users/alice/.codex/auth.json",
      "sk-token-secret999",
      "f".repeat(64),
      "0".repeat(64),
      "db-base-secret-id",
      "dev-base-secret-id",
      "opaque_cur_code",
      "opaque_tgt_code",
      "opaque_evidence_note",
      "custom_untrusted_risk",
      "custom_severity",
    ]) {
      expect(document.body).not.toHaveTextContent(leaked);
    }

    rerender(
      <ApplyWorkspace
        {...baseProps}
        plan={null}
        error={{
          code: "internal",
          message: "PANIC C:\\secret\\key.toml Bearer raw-token-123",
        }}
      />,
    );
    expect(document.body).not.toHaveTextContent("PANIC");
    expect(document.body).not.toHaveTextContent("C:\\secret\\key.toml");
    expect(document.body).not.toHaveTextContent("raw-token-123");
  });

  it("omits the confirmation button only on authoritative target_already_current and keeps confirmation when provider or digest match", () => {
    const { rerender } = render(
      <ApplyWorkspace
        {...baseProps}
        error={{ code: "target_already_current" }}
      />,
    );
    expect(
      screen.queryByRole("button", { name: "应用更改" }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByTestId("change-plan-three-line-summary"),
    ).not.toBeInTheDocument();
    expect(screen.getByText("无净变化")).toBeVisible();
    expect(screen.getByRole("button", { name: "关闭" })).toBeEnabled();

    const sameDigest = "9".repeat(64);
    rerender(
      <ApplyWorkspace
        {...baseProps}
        error={null}
        plan={{
          ...plan,
          targetProviderId: "same-id",
          dbBaselineProviderId: "same-id",
          deviceBaselineProviderId: "same-id",
          currentProviderCode: "same-code",
          targetProviderCode: "same-code",
          baselineDigest: sameDigest,
          planDigest: sameDigest,
        }}
      />,
    );
    expect(screen.getByRole("button", { name: "应用更改" })).toBeEnabled();
    expect(
      screen.getAllByTestId("change-plan-three-line-summary"),
    ).toHaveLength(1);
  });

  it("supports Escape to close only when not busy", () => {
    const onClose = vi.fn();
    const { rerender } = render(
      <ApplyWorkspace {...baseProps} onClose={onClose} busy={false} />,
    );
    const confirmButton = screen.getByRole("button", { name: "应用更改" });
    confirmButton.focus();
    fireEvent.keyDown(confirmButton, { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);

    rerender(<ApplyWorkspace {...baseProps} onClose={onClose} busy />);
    const closeButton = screen.getByRole("button", { name: "关闭" });
    fireEvent.keyDown(closeButton, { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("keeps prohibited prototype controls and data sources out of product code", () => {
    const sourceDir = resolve("src/shared/features/change-plans-ui");
    const sources =
      ["ApplyWorkspace.tsx", "view-model.ts"]
        .map((name) => readFileSync(resolve(sourceDir, name), "utf8"))
        .join("\n") +
      readFileSync(resolve("src/pages/models/apply/index.ts"), "utf8");

    expect(sources).not.toMatch(
      /\bscenario\b|\bfake\b|\bcancel\b|\bbackup\b|\brestore\b/i,
    );
  });
});
