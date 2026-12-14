import { QueryClient, useQueryClient } from "@tanstack/react-query";
import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import { CodexSavePlanWorkspace } from "@/pages/models/apply/CodexSavePlanWorkspace";
import { FeatureProvider } from "@/shared/features/provider";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import {
  changePlanUpsertWire,
  changeJobWire,
  changeJobWorkBuddyWire,
} from "../../../fixtures/changePlans";

describe("Codex save Change Plan workspace", () => {
  it("does not attach a foreign initial receipt to the visible plan", async () => {
    const ports = createBrowserFeaturePorts();
    ports.changePlans.applyChangePlan = vi.fn();
    const onTerminal = vi.fn();
    const onUnobservedApply = vi.fn();
    render(
      <FeatureProvider ports={ports}>
        <CodexSavePlanWorkspace
          active
          request={null}
          plan={changePlanUpsertWire}
          initialJob={{
            ...changeJobWire,
            status: "succeeded",
            resultCode: "applied",
          }}
          previewError={null}
          onUnobservedApply={onUnobservedApply}
          onPlanChange={vi.fn()}
          onTerminal={onTerminal}
          onDismiss={vi.fn()}
        />
      </FeatureProvider>,
    );
    await act(async () => {});
    expect(onTerminal).not.toHaveBeenCalled();
    expect(onUnobservedApply).toHaveBeenCalledExactlyOnceWith(null);
    expect(ports.changePlans.applyChangePlan).not.toHaveBeenCalled();
    expect(
      screen.queryByRole("button", { name: "应用更改" }),
    ).not.toBeEnabled();
  });

  it.each([
    ["apply", { planId: "other-plan", idempotencyKey: "other-plan" }],
    ["apply", { targetProviderId: "other-target" }],
    ["apply", { resources: changeJobWorkBuddyWire.resources }],
    ["read", { jobId: "other-job", executionId: "other-job" }],
    ["read", { planId: "other-plan", idempotencyKey: "other-plan" }],
    ["read", { targetProviderId: "other-target" }],
    ["read", { resources: changeJobWorkBuddyWire.resources }],
    ["terminal-read", { jobId: "other-job", executionId: "other-job" }],
  ] as const)(
    "does not settle a foreign %s receipt (%#)",
    async (stage, changes) => {
      const ports = createBrowserFeaturePorts();
      const running = {
        ...changeJobWire,
        targetProviderId: changePlanUpsertWire.targetProviderId,
      };
      const admitted =
        stage === "terminal-read"
          ? {
              ...running,
              status: "succeeded" as const,
              resultCode: "applied" as const,
            }
          : running;
      const other = {
        ...running,
        ...changes,
        revision: running.revision + 1,
        status: "succeeded" as const,
        resultCode: "applied" as const,
      };
      ports.changePlans.applyChangePlan = vi.fn(async () => ({
        kind: "admitted" as const,
        job: stage === "apply" ? other : admitted,
      }));
      ports.changePlans.getChangeJob = vi.fn(async () => other);
      const onTerminal = vi.fn();
      const onApplyError = vi.fn();
      render(
        <FeatureProvider ports={ports}>
          <CodexSavePlanWorkspace
            active
            request={null}
            plan={changePlanUpsertWire}
            previewError={null}
            onApplyError={onApplyError}
            onPlanChange={vi.fn()}
            onTerminal={onTerminal}
            onDismiss={vi.fn()}
          />
        </FeatureProvider>,
      );
      await act(async () => {
        fireEvent.click(screen.getByRole("button", { name: "应用更改" }));
      });
      expect(onTerminal).not.toHaveBeenCalled();
      expect(screen.queryByRole("heading", { name: "配置已应用" })).toBeNull();
      expect(onApplyError).toHaveBeenCalledExactlyOnceWith("internal");
      expect(ports.changePlans.applyChangePlan).toHaveBeenCalledOnce();
      expect(ports.changePlans.getChangeJob).toHaveBeenCalledTimes(
        stage === "apply" ? 0 : 1,
      );
    },
  );

  it.each(["matched", "foreign"])(
    "admits one same-tick submit, never caches the secret request, and handles %s completion after unmount",
    async (stage) => {
      const ports = createBrowserFeaturePorts();
      let complete!: (
        value: Awaited<ReturnType<typeof ports.changePlans.applyChangePlan>>,
      ) => void;
      const pending = new Promise<
        Awaited<ReturnType<typeof ports.changePlans.applyChangePlan>>
      >((resolve) => {
        complete = resolve;
      });
      const apply = vi.fn(() => pending);
      const read = vi.fn();
      ports.changePlans.applyChangePlan = apply;
      ports.changePlans.getChangeJob = read;
      const onPlanChange = vi.fn();
      const onTerminal = vi.fn();
      const onUnobservedApply = vi.fn();
      let client: QueryClient | undefined;
      function CaptureClient() {
        client = useQueryClient();
        return null;
      }
      const secret = "never-cache-this-submitted-key";
      const view = render(
        <FeatureProvider ports={ports}>
          <CaptureClient />
          <CodexSavePlanWorkspace
            active
            request={{
              name: "Gateway",
              baseUrl: "https://example.com/v1",
              apiKey: secret,
              modelId: "model",
            }}
            plan={changePlanUpsertWire}
            previewError={null}
            onPlanChange={onPlanChange}
            onUnobservedApply={onUnobservedApply}
            onTerminal={onTerminal}
            onDismiss={vi.fn()}
          />
        </FeatureProvider>,
      );
      const button = screen.getByRole("button", { name: "应用更改" });
      act(() => {
        button.dispatchEvent(new MouseEvent("click", { bubbles: true }));
        button.dispatchEvent(new MouseEvent("click", { bubbles: true }));
      });
      expect(apply).toHaveBeenCalledTimes(1);
      expect(client?.getMutationCache().getAll()).toEqual([]);
      expect(
        JSON.stringify(
          client
            ?.getQueryCache()
            .getAll()
            .map((query) => query.state),
        ),
      ).not.toContain(secret);
      view.unmount();
      const lateJob = {
        ...changeJobWire,
        targetProviderId:
          stage === "matched" ? changePlanUpsertWire.targetProviderId : "other",
      };
      await act(async () => {
        complete({ kind: "admitted", job: lateJob });
        await pending;
      });
      expect(onUnobservedApply).toHaveBeenCalledExactlyOnceWith(
        stage === "matched" ? lateJob : null,
      );
      expect(onPlanChange).not.toHaveBeenCalled();
      expect(onTerminal).not.toHaveBeenCalled();
      expect(read).not.toHaveBeenCalled();
    },
  );

  it("confirms with planId and digest only and has no cancel control", async () => {
    const apply = vi.fn(
      async (input: { planId: string; planDigest: string }) => {
        expect(Object.keys(input).sort()).toEqual(["planDigest", "planId"]);
        return {
          kind: "admitted" as const,
          job: {
            ...changeJobWire,
            planId: changePlanUpsertWire.planId,
            idempotencyKey: changePlanUpsertWire.planId,
            targetProviderId: changePlanUpsertWire.targetProviderId,
            status: "succeeded" as const,
            resultCode: "applied" as const,
          },
        };
      },
    );
    const get = vi.fn(async () => ({
      ...changeJobWire,
      planId: changePlanUpsertWire.planId,
      idempotencyKey: changePlanUpsertWire.planId,
      targetProviderId: changePlanUpsertWire.targetProviderId,
      status: "succeeded" as const,
      resultCode: "applied" as const,
      eventSeq: 5,
      events: [
        {
          sequence: 1,
          phase: "precheck" as const,
          reasonCode: "ok",
          createdAt: 1,
        },
        {
          sequence: 2,
          phase: "snapshot" as const,
          reasonCode: "ok",
          createdAt: 2,
        },
        {
          sequence: 3,
          phase: "managed_write" as const,
          reasonCode: "ok",
          createdAt: 3,
        },
        {
          sequence: 4,
          phase: "readback" as const,
          reasonCode: "ok",
          createdAt: 4,
        },
        {
          sequence: 5,
          phase: "finalize" as const,
          reasonCode: "ok",
          createdAt: 5,
        },
      ],
    }));
    const create = vi.fn(async () => changePlanUpsertWire);
    const onTerminal = vi.fn();
    const ports = {
      ...createBrowserFeaturePorts(),
      changePlans: {
        createWorkBuddySubscriptionPlan: vi.fn(),
        createCodexProviderSwitchPlan: vi.fn(),
        createCodexProviderUpsertPlan: create,
        createWorkBuddySavePlan: vi.fn(),
        applyChangePlan: apply,
        cancelChangeJob: vi.fn(),
        getChangeJob: get,
        readChangePlanReceipts: vi.fn(),
        listRecoverableChangeJobs: vi.fn(async () => []),
      },
    };

    render(
      <FeatureProvider ports={ports}>
        <CodexSavePlanWorkspace
          active
          request={{
            name: "Gateway",
            baseUrl: "https://codex.example/v1",
            apiKey: "secret",
            modelId: "gpt-5",
          }}
          plan={changePlanUpsertWire}
          previewError={null}
          onPlanChange={vi.fn()}
          onTerminal={onTerminal}
          onDismiss={vi.fn()}
        />
      </FeatureProvider>,
    );

    expect(
      screen.getByText(
        `保存 ${changePlanUpsertWire.targetProviderName} 并设为 Codex 当前 Provider。`,
      ),
    ).toBeVisible();
    expect(screen.queryByRole("button", { name: "取消" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "应用更改" }));
    await waitFor(() => expect(apply).toHaveBeenCalledTimes(1));
    expect(apply).toHaveBeenCalledWith({
      planId: changePlanUpsertWire.planId,
      planDigest: changePlanUpsertWire.planDigest,
    });
    await waitFor(() => expect(onTerminal).toHaveBeenCalled());
    expect(create).not.toHaveBeenCalled();
  });

  it("regenerates a stale plan instead of retrying the old digest", async () => {
    const regenerated = {
      ...changePlanUpsertWire,
      planId: "plan-upsert-2",
      planDigest: "b".repeat(64),
    };
    const create = vi.fn(async () => regenerated);
    const apply = vi.fn(async () => ({
      kind: "rejected" as const,
      errorCode: "stale" as const,
    }));
    const onPlanChange = vi.fn();
    const ports = {
      ...createBrowserFeaturePorts(),
      changePlans: {
        createWorkBuddySubscriptionPlan: vi.fn(),
        createCodexProviderSwitchPlan: vi.fn(),
        createCodexProviderUpsertPlan: create,
        createWorkBuddySavePlan: vi.fn(),
        applyChangePlan: apply,
        cancelChangeJob: vi.fn(),
        getChangeJob: vi.fn(),
        readChangePlanReceipts: vi.fn(),
        listRecoverableChangeJobs: vi.fn(async () => []),
      },
    };

    render(
      <FeatureProvider ports={ports}>
        <CodexSavePlanWorkspace
          active
          request={{
            name: "Gateway",
            baseUrl: "https://codex.example/v1",
            apiKey: "secret",
            modelId: "gpt-5",
          }}
          plan={changePlanUpsertWire}
          previewError={null}
          onPlanChange={onPlanChange}
          onTerminal={vi.fn()}
          onDismiss={vi.fn()}
        />
      </FeatureProvider>,
    );

    fireEvent.click(screen.getByRole("button", { name: "应用更改" }));
    expect(
      await screen.findByRole("button", { name: "重新生成预览" }),
    ).toBeVisible();
    fireEvent.click(screen.getByRole("button", { name: "重新生成预览" }));
    await waitFor(() => expect(create).toHaveBeenCalledTimes(1));
    expect(onPlanChange).toHaveBeenCalledWith(regenerated);
    expect(apply).toHaveBeenCalledTimes(1);
    expect(apply).toHaveBeenCalledWith({
      planId: changePlanUpsertWire.planId,
      planDigest: changePlanUpsertWire.planDigest,
    });
  });

  it("preserves explicit credentialStorage when regenerating a stale plan", async () => {
    const regenerated = {
      ...changePlanUpsertWire,
      planId: "plan-upsert-local-2",
      planDigest: "c".repeat(64),
    };
    const create = vi.fn(async () => regenerated);
    const apply = vi.fn(async () => ({
      kind: "rejected" as const,
      errorCode: "stale" as const,
    }));
    const storage = {
      kind: "localVault" as const,
      revision: 4,
      plaintextConfirmed: true as const,
    };
    const ports = {
      ...createBrowserFeaturePorts(),
      changePlans: {
        createWorkBuddySubscriptionPlan: vi.fn(),
        createCodexProviderSwitchPlan: vi.fn(),
        createCodexProviderUpsertPlan: create,
        createWorkBuddySavePlan: vi.fn(),
        applyChangePlan: apply,
        cancelChangeJob: vi.fn(),
        getChangeJob: vi.fn(),
        readChangePlanReceipts: vi.fn(),
        listRecoverableChangeJobs: vi.fn(async () => []),
      },
    };
    const request = {
      name: "Gateway",
      baseUrl: "https://codex.example/v1",
      apiKey: "secret",
      modelId: "gpt-5",
    };

    render(
      <FeatureProvider ports={ports}>
        <CodexSavePlanWorkspace
          active
          request={request}
          credentialStorage={storage}
          plan={changePlanUpsertWire}
          previewError={null}
          onPlanChange={vi.fn()}
          onTerminal={vi.fn()}
          onDismiss={vi.fn()}
        />
      </FeatureProvider>,
    );

    fireEvent.click(screen.getByRole("button", { name: "应用更改" }));
    fireEvent.click(
      await screen.findByRole("button", { name: "重新生成预览" }),
    );
    await waitFor(() =>
      expect(create).toHaveBeenCalledWith(request, undefined, storage),
    );
  });
});
