import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { MemoryRouter, useLocation } from "react-router-dom";
import { afterEach, describe, expect, it, vi } from "vitest";

import { ChangePlanWorkspace } from "@/shared/features/change-plans-ui/ChangePlanWorkspace";
import { FeatureProvider } from "@/shared/features/provider";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { changeJobWire, changePlanWire } from "../../../fixtures/changePlans";

describe("Models Change Plan connection", () => {
  it("uses only saved non-current Codex targets and clears a stale plan on target change", async () => {
    const create = vi.fn(async (targetProviderId: string) => ({
      ...changePlanWire,
      planId: `plan-${targetProviderId}`,
      targetProviderId,
      targetProviderName: targetProviderId,
    }));
    const admitted = {
      ...changeJobWire,
      planId: "plan-targetB",
      idempotencyKey: "plan-targetB",
      targetProviderId: "targetB",
    };
    const apply = vi.fn(async () => ({
      kind: "admitted" as const,
      job: admitted,
    }));
    const get = vi.fn(async () => admitted);
    const cancel = vi.fn(async () => ({
      accepted: false,
      code: "not_active" as const,
      jobId: "job-1",
    }));
    const list = vi.fn(async () => []);
    const ports = {
      ...createBrowserFeaturePorts(),
      changePlans: {
        createWorkBuddySubscriptionPlan: vi.fn(),
        createCodexProviderSwitchPlan: create,
        createCodexProviderUpsertPlan: vi.fn(),
        createWorkBuddySavePlan: vi.fn(),
        applyChangePlan: apply,
        cancelChangeJob: cancel,
        getChangeJob: get,
        readChangePlanReceipts: vi.fn(),
        listRecoverableChangeJobs: list,
      },
    };

    render(
      <FeatureProvider ports={ports}>
        <ChangePlanWorkspace
          writeTargets={[
            {
              path: "~/.codex/config.toml",
              backupPath: "~/.codex/config.toml.fyagent.backup",
              exists: true,
            },
          ]}
          active
          currentId="current"
          providers={{
            current: { id: "current", name: "Current" },
            targetA: { id: "targetA", name: "Target A" },
            targetB: { id: "targetB", name: "Target B" },
          }}
        />
      </FeatureProvider>,
    );

    const target = screen.getByRole("combobox", { name: "切换到" });
    expect(target).not.toHaveTextContent("Current");
    fireEvent.click(screen.getByRole("button", { name: "预览更改" }));
    expect(
      await screen.findByRole("button", { name: "应用更改" }),
    ).toBeEnabled();
    expect(create).toHaveBeenLastCalledWith("targetA");

    fireEvent.change(target, { target: { value: "targetB" } });
    expect(screen.queryByRole("button", { name: "应用更改" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "预览更改" }));
    expect(
      await screen.findByRole("button", { name: "应用更改" }),
    ).toBeEnabled();
    expect(create).toHaveBeenLastCalledWith("targetB");

    fireEvent.click(screen.getByRole("button", { name: "应用更改" }));
    await waitFor(() => expect(get).toHaveBeenCalledWith("job-1"));
    expect(screen.getByRole("heading", { name: "正在应用配置" })).toBeVisible();
    expect(screen.queryByText("请重新生成预览")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "预览更改" })).toBeDisabled();
    expect(target).toBeDisabled();
    expect(screen.getByRole("button", { name: "关闭" })).toBeDisabled();
    expect(apply).toHaveBeenCalledWith({
      planId: "plan-targetB",
      planDigest: changePlanWire.planDigest,
    });
    expect(list).toHaveBeenCalledOnce();
  });

  it("polls getChangeJob while the job is running and stops after a terminal snapshot", async () => {
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
    const running = {
      ...changeJobWire,
      status: "running" as const,
      resultCode: "running" as const,
      eventSeq: 4,
      planId: "plan-targetA",
      idempotencyKey: "plan-targetA",
      targetProviderId: "targetA",
    };
    const succeeded = {
      ...running,
      status: "succeeded" as const,
      resultCode: "applied" as const,
      eventSeq: 9,
    };
    const get = vi
      .fn()
      .mockResolvedValueOnce(running)
      .mockResolvedValueOnce(running)
      .mockResolvedValueOnce(succeeded);
    const ports = {
      ...createBrowserFeaturePorts(),
      changePlans: {
        createWorkBuddySubscriptionPlan: vi.fn(),
        createCodexProviderSwitchPlan: vi.fn(async () => ({
          ...changePlanWire,
          planId: "plan-targetA",
          targetProviderId: "targetA",
        })),
        createCodexProviderUpsertPlan: vi.fn(),
        createWorkBuddySavePlan: vi.fn(),
        applyChangePlan: vi.fn(async () => ({
          kind: "admitted" as const,
          job: running,
        })),
        cancelChangeJob: vi.fn(),
        getChangeJob: get,
        readChangePlanReceipts: vi.fn(),
        listRecoverableChangeJobs: vi.fn(async () => []),
      },
    };

    render(
      <FeatureProvider ports={ports}>
        <ChangePlanWorkspace
          writeTargets={[
            {
              path: "~/.codex/config.toml",
              backupPath: "~/.codex/config.toml.fyagent.backup",
              exists: true,
            },
          ]}
          active
          currentId="current"
          providers={{
            current: { id: "current", name: "Current" },
            targetA: { id: "targetA", name: "Target A" },
          }}
        />
      </FeatureProvider>,
    );

    fireEvent.click(screen.getByRole("button", { name: "预览更改" }));
    fireEvent.click(await screen.findByRole("button", { name: "应用更改" }));
    await waitFor(() => expect(get).toHaveBeenCalledTimes(1));
    expect(screen.getAllByText("进行中").length).toBeGreaterThan(0);

    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    await waitFor(() => expect(get).toHaveBeenCalledTimes(2));

    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    await waitFor(() => expect(get).toHaveBeenCalledTimes(3));
    expect(screen.queryByText(/后端事件序号/)).not.toBeInTheDocument();

    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    expect(get).toHaveBeenCalledTimes(3);
  });

  it("renders the three-line summary once per previewed order and omits confirmation on authoritative target_already_current", async () => {
    const create = vi
      .fn()
      .mockResolvedValueOnce({
        ...changePlanWire,
        planId: "plan-targetA",
        targetProviderId: "targetA",
        targetProviderName: "Target A",
      })
      .mockRejectedValueOnce({ code: "target_already_current" });
    const ports = {
      ...createBrowserFeaturePorts(),
      changePlans: {
        createWorkBuddySubscriptionPlan: vi.fn(),
        createCodexProviderSwitchPlan: create,
        createCodexProviderUpsertPlan: vi.fn(),
        createWorkBuddySavePlan: vi.fn(),
        applyChangePlan: vi.fn(),
        cancelChangeJob: vi.fn(),
        getChangeJob: vi.fn(),
        readChangePlanReceipts: vi.fn(),
        listRecoverableChangeJobs: vi.fn(async () => []),
      },
    };

    render(
      <FeatureProvider ports={ports}>
        <ChangePlanWorkspace
          writeTargets={[
            {
              path: "~/.codex/config.toml",
              backupPath: "~/.codex/config.toml.fyagent.backup",
              exists: true,
            },
          ]}
          active
          currentId="current"
          providers={{
            current: { id: "current", name: "Current" },
            targetA: { id: "targetA", name: "Target A" },
            targetB: { id: "targetB", name: "Target B" },
          }}
        />
      </FeatureProvider>,
    );

    fireEvent.click(screen.getByRole("button", { name: "预览更改" }));
    expect(
      await screen.findByRole("button", { name: "应用更改" }),
    ).toBeEnabled();
    const summaries = screen.getAllByTestId("change-plan-three-line-summary");
    expect(summaries).toHaveLength(1);
    expect(summaries[0]).toHaveTextContent("无法核实");
    expect(summaries[0]).toHaveTextContent("官方");

    fireEvent.change(screen.getByRole("combobox", { name: "切换到" }), {
      target: { value: "targetB" },
    });
    fireEvent.click(screen.getByRole("button", { name: "预览更改" }));
    expect(await screen.findByText("无净变化")).toBeVisible();
    expect(
      screen.queryByRole("button", { name: "应用更改" }),
    ).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "关闭" })).toBeEnabled();
  });

  it("recovers via idempotent replay and read-only recoverable job inspection without repeating writes", async () => {
    const recoveredTerminal = {
      ...changeJobWire,
      jobId: "job-recovered",
      executionId: "job-recovered",
      planId: "plan-targetA",
      idempotencyKey: "plan-targetA",
      targetProviderId: "targetA",
      status: "warning" as const,
      resultCode: "recovered_target_reached" as const,
      recoveryState: "not_needed" as const,
      resources: changeJobWire.resources.map((resource) => ({
        ...resource,
        status: "matched" as const,
      })),
    };
    const apply = vi.fn(async () => ({
      kind: "idempotent_replay" as const,
      job: recoveredTerminal,
    }));
    const get = vi.fn(async () => recoveredTerminal);
    const list = vi.fn(async () => [recoveredTerminal]);
    const ports = {
      ...createBrowserFeaturePorts(),
      changePlans: {
        createWorkBuddySubscriptionPlan: vi.fn(),
        createCodexProviderSwitchPlan: vi.fn(async () => ({
          ...changePlanWire,
          planId: "plan-targetA",
          targetProviderId: "targetA",
          targetProviderName: "Target A",
        })),
        createCodexProviderUpsertPlan: vi.fn(),
        createWorkBuddySavePlan: vi.fn(),
        applyChangePlan: apply,
        cancelChangeJob: vi.fn(),
        getChangeJob: get,
        readChangePlanReceipts: vi.fn(async () => ({
          items: [
            {
              operation: "codex_provider_switch" as const,
              targetProviderName: "Target A",
              job: recoveredTerminal,
            },
          ],
          nextBeforePlanId: null,
        })),
        listRecoverableChangeJobs: list,
      },
    };

    render(
      <FeatureProvider ports={ports}>
        <ChangePlanWorkspace
          writeTargets={[
            {
              path: "~/.codex/config.toml",
              backupPath: "~/.codex/config.toml.fyagent.backup",
              exists: true,
            },
          ]}
          active
          currentId="current"
          providers={{
            current: { id: "current", name: "Current" },
            targetA: { id: "targetA", name: "Target A" },
          }}
        />
      </FeatureProvider>,
    );

    const inspectButton = await screen.findByRole("button", {
      name: "查看切换记录",
    });
    await act(async () => {
      fireEvent.click(inspectButton);
    });
    expect(await screen.findByText("已核对本地配置")).toBeVisible();
    expect(apply).not.toHaveBeenCalled();
    expect(get).not.toHaveBeenCalled();
    fireEvent.keyDown(document, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    fireEvent.click(screen.getByRole("button", { name: "预览更改" }));
    fireEvent.click(await screen.findByRole("button", { name: "应用更改" }));
    await waitFor(() => expect(get).toHaveBeenCalledWith("job-recovered"));
    expect(apply).toHaveBeenCalledTimes(1);
    expect(
      screen.getByRole("heading", { name: "已核对本地配置" }),
    ).toBeVisible();
  });

  it("explains why preview is disabled when writeTargets is empty", () => {
    const ports = createBrowserFeaturePorts();
    render(
      <FeatureProvider ports={ports}>
        <ChangePlanWorkspace
          writeTargets={[]}
          active
          currentId="current"
          providers={{
            current: { id: "current", name: "Current" },
            targetA: { id: "targetA", name: "Target A" },
          }}
        />
      </FeatureProvider>,
    );

    expect(screen.getByRole("button", { name: "预览更改" })).toBeDisabled();
    expect(screen.getByText(/暂时无法确定需要修改的配置文件/)).toBeVisible();
  });

  it("routes AC-1 credential actions with preserved return context and balances onBusyChange on rejected apply", async () => {
    function LocationProbe() {
      const location = useLocation();
      return (
        <output data-testid="switch-location">
          {location.pathname}
          {location.search}
        </output>
      );
    }

    const create = vi
      .fn()
      .mockRejectedValueOnce("managed_binding_unavailable")
      .mockResolvedValueOnce({
        ...changePlanWire,
        planId: "plan-targetA",
        targetProviderId: "targetA",
        targetProviderName: "Target A",
      })
      .mockResolvedValueOnce({
        ...changePlanWire,
        planId: "plan-targetA-2",
        targetProviderId: "targetA",
        targetProviderName: "Target A",
      });
    const apply = vi.fn(async () => ({
      kind: "rejected" as const,
      errorCode: "credential_read_failed" as const,
    }));
    const onBusyChange = vi.fn();
    const ports = createBrowserFeaturePorts();
    Object.assign(ports.changePlans, {
      createCodexProviderSwitchPlan: create,
      applyChangePlan: apply,
      listRecoverableChangeJobs: vi.fn(async () => []),
    });

    render(
      <MemoryRouter
        initialEntries={[
          "/auth?consumer=codex&view=connections&agentReturn=codex&agentSection=models",
        ]}
      >
        <FeatureProvider ports={ports}>
          <ChangePlanWorkspace
            writeTargets={[
              {
                path: "~/.codex/config.toml",
                backupPath: "~/.codex/config.toml.fyagent.backup",
                exists: true,
              },
            ]}
            active
            currentId="current"
            providers={{
              current: { id: "current", name: "Current" },
              targetA: { id: "targetA", name: "Target A" },
            }}
            onBusyChange={onBusyChange}
          />
        </FeatureProvider>
        <LocationProbe />
      </MemoryRouter>,
    );

    // 1. Preview rejection with managed_binding_unavailable exposes "前往账号与认证" and "重新检查"
    fireEvent.click(screen.getByRole("button", { name: "预览更改" }));
    const openAuthBtn = await screen.findByRole("button", {
      name: "前往账号与认证",
    });
    fireEvent.click(openAuthBtn);
    expect(screen.getByTestId("switch-location")).toHaveTextContent(
      "/auth?consumer=codex&view=accounts&agentReturn=codex&agentSection=models",
    );

    // 2. Regenerate ("重新检查") creates plan -> apply rejects with credential_read_failed -> balances onBusyChange(false) & exposes "检查凭据"
    fireEvent.click(screen.getByRole("button", { name: "重新检查" }));
    const confirmBtn = await screen.findByRole("button", { name: "应用更改" });
    onBusyChange.mockClear();
    await act(async () => {
      fireEvent.click(confirmBtn);
    });
    expect(onBusyChange).toHaveBeenCalledWith(true);
    expect(onBusyChange).toHaveBeenLastCalledWith(false);
    expect(
      await screen.findByRole("heading", { name: "无法读取系统凭据" }),
    ).toBeVisible();
    const inspectCredBtn = screen.getByRole("button", { name: "检查凭据" });
    fireEvent.click(inspectCredBtn);
    expect(screen.getByTestId("switch-location")).toHaveTextContent(
      "/models?target=codex&agentReturn=codex&agentSection=models",
    );

    // 3. In-place "重新验证" re-runs createCodexProviderSwitchPlan
    fireEvent.click(screen.getByRole("button", { name: "重新验证" }));
    expect(
      await screen.findByRole("button", { name: "应用更改" }),
    ).toBeEnabled();
    expect(create).toHaveBeenCalledTimes(3);
  });
});

afterEach(() => {
  vi.useRealTimers();
});
