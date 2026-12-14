import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import { SavePlanWorkspace } from "@/pages/models/apply/SavePlanWorkspace";
import { ChangePlanReceipts } from "@/shared/features/change-plans-ui/ChangePlanReceipts";
import type { ChangeJobSnapshot } from "@/shared/features/change-plans";
import { ChangePlanWorkspace } from "@/shared/features/change-plans-ui/ChangePlanWorkspace";
import { FeatureProvider } from "@/shared/features/provider";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import {
  changeJobWire,
  changePlanWire,
  changeJobWorkBuddyWire,
  changePlanUpsertWire,
  changePlanWorkBuddyWire,
  changePlanWorkBuddySubscriptionWire,
} from "../../../fixtures/changePlans";

const operation = "codex_provider_switch" as const;
const job: ChangeJobSnapshot = {
  ...changeJobWire,
  status: "succeeded",
  resultCode: "applied",
  revision: 8,
  resources: changeJobWire.resources.map((item) => ({
    ...item,
    status: "matched",
  })),
};
const current = { operation, targetProviderName: "一号配置", job };
const other = {
  ...current,
  targetProviderName: "另一笔",
  job: {
    ...job,
    jobId: "other",
    executionId: "other",
    planId: "another",
    idempotencyKey: "another",
  },
};
const page = { items: [other, current], nextBeforePlanId: null };
const exact = { items: [current], nextBeforePlanId: null };
const empty = { items: [], nextBeforePlanId: null };
function setup() {
  const ports = createBrowserFeaturePorts();
  const read = vi.fn().mockResolvedValue(page);
  const apply = vi.fn().mockRejectedValue(new Error("private transport error"));
  const preview = vi.fn(async () => changePlanWire);
  const get = vi.fn();
  const terminal = vi.fn();
  const list = vi.fn<() => Promise<ChangeJobSnapshot[]>>(async () => []);
  Object.assign(ports.changePlans, {
    readChangePlanReceipts: read,
    applyChangePlan: apply,
    createCodexProviderSwitchPlan: preview,
    getChangeJob: get,
    listRecoverableChangeJobs: list,
  });
  const source = (active = true) => (
    <FeatureProvider ports={ports}>
      <ChangePlanWorkspace
        active={active}
        currentId="before"
        providers={{
          "provider-1": { id: "provider-1", name: "一号配置" },
        }}
        writeTargets={[
          {
            path: "~/.codex/config.toml",
            backupPath: "~/.codex/config.bak",
            exists: true,
          },
        ]}
        onTerminal={terminal}
      />
    </FeatureProvider>
  );
  return { ports, read, apply, preview, get, terminal, list, source };
}
async function click(name: string) {
  const button = await screen.findByRole("button", { name });
  await act(async () => {
    fireEvent.click(button);
  });
}
async function disconnect() {
  await click("预览更改");
  await click("应用更改");
  expect(await screen.findByText(/无法确认本次切换是否已开始/)).toBeVisible();
}

describe("read-only receipts after losing the first apply response", () => {
  it("queries the exact accepted switch, never replaces the current plan with another pending entry or triggers reconciliation", async () => {
    const { read, apply, get, terminal, source, list } = setup();
    list.mockResolvedValue([other.job]);
    read.mockResolvedValue(exact);
    render(source());
    await disconnect();
    expect(screen.queryByRole("button", { name: "查看上次进度" })).toBeNull();
    await click("查看本次结果");
    const dialog = await screen.findByRole("dialog");
    expect(await within(dialog).findByText("一号配置")).toBeVisible();
    expect(within(dialog).getByText("已保存到本机")).toBeVisible();
    expect(dialog).not.toHaveTextContent("另一笔");
    expect(read).toHaveBeenCalledWith({ operation, planId: job.planId });
    fireEvent.keyDown(document, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(screen.getByRole("button", { name: "预览更改" })).toBeDisabled();
    expect(apply).toHaveBeenCalledTimes(1);
    expect(terminal).not.toHaveBeenCalled();
    expect(get).not.toHaveBeenCalled();
  });

  it("finds a completed order after renderer restart even when recovery is empty and a newer order is listed first", async () => {
    const first = setup();
    const stored: (typeof current)[] = [];
    first.apply.mockImplementationOnce(async () => {
      stored.push(current);
      throw new Error("reply lost");
    });
    const mount = render(first.source());
    await disconnect();
    mount.unmount();
    const next = setup();
    next.read
      .mockResolvedValueOnce({ ...page, items: [other, ...stored] })
      .mockResolvedValueOnce({ ...exact, items: stored });
    render(next.source());
    expect(next.read).not.toHaveBeenCalled();
    await click("查看切换记录");
    const row = (
      await screen.findByText("一号配置", { selector: "strong" })
    ).closest("li")!;
    await act(async () => {
      fireEvent.click(within(row).getByRole("button", { name: /查看详情/ }));
    });
    expect(next.read.mock.calls).toEqual([
      [{ operation }],
      [{ operation, planId: job.planId }],
    ]);
    expect(await screen.findByText("已保存到本机")).toBeVisible();
    expect(screen.queryByText("另一笔")).toBeNull();
    expect(first.apply).toHaveBeenCalledTimes(1);
    for (const fn of [next.apply, next.preview, next.get, next.terminal])
      expect(fn).not.toHaveBeenCalled();
  });
});

describe("read-only receipt selection and isolation", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });
  it("opens and closes from the keyboard, keeps an empty or failed exact read uncertain and never falls back to a different order", async () => {
    vi.stubGlobal("PointerEvent", MouseEvent);
    const user = userEvent.setup();
    const { ports, read, apply, terminal } = setup();
    read
      .mockResolvedValueOnce(empty)
      .mockRejectedValueOnce(new Error("synthetic private cause"))
      .mockResolvedValueOnce({ ...exact, items: [other] })
      .mockResolvedValueOnce({
        ...exact,
        items: [{ ...current, job: { ...job, targetProviderId: "other" } }],
      })
      .mockResolvedValueOnce(exact)
      .mockResolvedValueOnce({
        ...exact,
        items: [
          {
            ...current,
            job: { ...job, jobId: "newJob", executionId: "newJob" },
          },
        ],
      })
      .mockResolvedValueOnce({
        ...exact,
        items: [{ ...current, job: { ...job, revision: 7 } }],
      });
    render(
      <FeatureProvider ports={ports}>
        <ChangePlanReceipts
          active
          operation={operation}
          current={changePlanWire}
        />
      </FeatureProvider>,
    );
    const trigger = screen.getByRole("button", { name: "查看本次结果" });
    trigger.focus();
    await user.keyboard("{Enter}");
    const notice = await screen.findByText(/暂未找到这次记录/);
    expect(notice).toBeVisible();
    await waitFor(() => expect(notice).toHaveFocus());
    expect(notice).not.toHaveClass("fy-apply-live");
    for (let i = 0; i < 6; i++) {
      await click("刷新记录");
      if (i === 3)
        expect(await screen.findByText("已保存到本机")).toBeVisible();
      else {
        expect(await screen.findByText(/无法核对记录/)).toBeVisible();
        expect(screen.queryByText("已保存到本机")).toBeNull();
      }
      expect(screen.getByRole("dialog")).not.toHaveTextContent(
        /另一笔|synthetic|private|plan-1|job-1|provider-1/,
      );
    }
    await user.keyboard("{Escape}");
    await waitFor(() => expect(trigger).toHaveFocus());
    expect(read.mock.calls).toEqual(
      Array.from({ length: 7 }, () => [{ operation, planId: job.planId }]),
    );
    expect(apply).not.toHaveBeenCalled();
    expect(terminal).not.toHaveBeenCalled();
  });

  it("keeps the pending dialog open across plan admission and rejects replies older than its current execution", async () => {
    const { ports, read, apply, get, terminal } = setup();
    let reply!: (value: unknown) => void;
    read.mockReturnValueOnce(
      new Promise((done) => {
        reply = done;
      }),
    );
    const renderLookup = (value: typeof changePlanWire | ChangeJobSnapshot) => (
      <FeatureProvider ports={ports}>
        <ChangePlanReceipts active operation={operation} current={value} />
      </FeatureProvider>
    );
    const { rerender } = render(renderLookup(changePlanWire));
    const trigger = screen.getByRole("button", { name: "查看本次结果" });
    await click("查看本次结果");
    const dialog = await screen.findByRole("dialog");
    const pending = await screen.findByText("正在读取记录…");
    await waitFor(() => expect(pending).toHaveFocus());
    const newer = {
      ...job,
      revision: job.revision + 2,
      eventSeq: job.eventSeq + 2,
    };
    rerender(renderLookup({ ...job, status: "running" }));
    rerender(renderLookup(newer));
    expect(screen.getByRole("dialog")).toBe(dialog);
    expect(pending).toHaveFocus();
    expect(read).toHaveBeenCalledOnce();
    await act(async () => reply(exact));
    await screen.findByText(/无法核对记录/);
    expect(screen.queryByText("已保存到本机")).toBeNull();
    rerender(renderLookup(changePlanWire));
    for (const stale of [
      { ...newer, revision: newer.revision - 1, eventSeq: newer.eventSeq + 1 },
      { ...newer, revision: newer.revision + 1, eventSeq: newer.eventSeq - 1 },
      { ...newer, jobId: "different", executionId: "different" },
    ]) {
      read.mockResolvedValueOnce({
        ...exact,
        items: [{ ...current, job: stale }],
      });
      await click("刷新记录");
      await screen.findByText(/无法核对记录/);
      expect(screen.queryByText("已保存到本机")).toBeNull();
    }
    read.mockResolvedValueOnce({
      ...exact,
      items: [{ ...current, job: newer }],
    });
    await click("刷新记录");
    await screen.findByText("已保存到本机");
    expect(screen.getByRole("dialog")).toBe(dialog);
    fireEvent.keyDown(dialog, { key: "Escape" });
    await waitFor(() => expect(trigger).toHaveFocus());
    expect(read.mock.calls).toEqual(
      Array.from({ length: 5 }, () => [{ operation, planId: job.planId }]),
    );
    for (const fn of [apply, get, terminal]) expect(fn).not.toHaveBeenCalled();
  });

  it("withdraws an out-of-date row without losing the focused action or reopening a closed dialog", async () => {
    const { ports, read, apply } = setup();
    read.mockResolvedValue(exact);
    const lookup = (value: ChangeJobSnapshot) => (
      <FeatureProvider ports={ports}>
        <ChangePlanReceipts active operation={operation} current={value} />
      </FeatureProvider>
    );
    const { rerender } = render(lookup(job));
    await click("查看本次结果");
    await screen.findByText("已保存到本机");
    const refresh = screen.getByRole("button", { name: "刷新记录" });
    refresh.focus();
    rerender(lookup({ ...job, eventSeq: job.eventSeq + 1 }));
    expect(refresh).toHaveFocus();
    expect(screen.getByText(/无法核对记录/)).toBeVisible();
    expect(screen.queryByText("已保存到本机")).toBeNull();
    rerender(lookup(job));
    expect(screen.queryByText("已保存到本机")).toBeNull();
    expect(read).toHaveBeenCalledOnce();
    rerender(lookup(other.job));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(read).toHaveBeenCalledOnce();
    expect(apply).not.toHaveBeenCalled();
  });

  it("reads older pages, checks the selected plan again and returns to the same page", async () => {
    const { read, source, apply, get } = setup();
    const items = Array.from({ length: 10 }, (_, i) => ({
      ...other,
      job: {
        ...job,
        jobId: "j" + i,
        executionId: "j" + i,
        planId: "p" + i,
        idempotencyKey: "p" + i,
      },
    }));
    const first = { items, nextBeforePlanId: "p9" };
    read
      .mockResolvedValueOnce(first)
      .mockResolvedValueOnce(exact)
      .mockResolvedValueOnce(exact)
      .mockResolvedValueOnce(exact)
      .mockResolvedValueOnce(first);
    render(source());
    await click("查看切换记录");
    await click("下一页");
    await click("查看详情，第 1 条，一号配置");
    expect(
      await screen.findByRole("region", { name: "各项核对结果" }),
    ).toBeVisible();
    await click("返回列表");
    expect(await screen.findByText(/第 2 页/)).toBeVisible();
    await click("上一页");
    expect(read.mock.calls).toEqual([
      [{ operation }],
      [{ operation, beforePlanId: "p9" }],
      [{ operation, planId: job.planId }],
      [{ operation, beforePlanId: "p9" }],
      [{ operation }],
    ]);
    for (const fn of [apply, get]) expect(fn).not.toHaveBeenCalled();
  });

  it("discards replies after deactivation or changing mode, showing only the sanitized target and partial evidence", async () => {
    const { read, ports } = setup();
    const model = "workbuddy_models_save" as const;
    const subscription = "workbuddy_subscription_save" as const;
    let finish!: (value: unknown) => void;
    let inactive!: (value: unknown) => void;
    const delayed = new Promise((resolve) => {
      finish = resolve;
    });
    const hidden = new Promise((resolve) => {
      inactive = resolve;
    });
    const modelPage = {
      items: [
        {
          operation: model,
          targetProviderName: "https://example.test/private-key?token=secret",
          job: changeJobWorkBuddyWire,
        },
      ],
      nextBeforePlanId: null,
    };
    const subPage = {
      items: [
        {
          operation: subscription,
          targetProviderName: "http://127.0.0.1:5000/secret",
          job: {
            ...changeJobWorkBuddyWire,
            resources: [
              ...changeJobWorkBuddyWire.resources,
              {
                kind: "work_buddy_subscription_binding",
                code: "unavailable",
                status: "unavailable",
              },
            ],
            jobId: "subscription",
            executionId: "subscription",
            planId: "subscription",
            idempotencyKey: "subscription",
            status: "failed",
            resultCode: "recovery_required",
            recoveryState: "recovery_required",
            partialResult: {
              ...job.partialResult,
              unverifiedSteps: ["readback"],
              remainingEffects: ["work_buddy_backup"],
            },
          },
        },
      ],
      nextBeforePlanId: null,
    };
    read
      .mockReturnValueOnce(delayed)
      .mockResolvedValueOnce(subPage)
      .mockResolvedValueOnce(subPage)
      .mockReturnValueOnce(hidden)
      .mockResolvedValueOnce(modelPage);
    const view = (active: boolean) => (
      <FeatureProvider ports={ports}>
        <ChangePlanReceipts active={active} operation={model} />
      </FeatureProvider>
    );
    const mounted = render(view(true));
    await click("查看保存记录");
    await click("查看订阅记录");
    await act(async () => {
      finish(modelPage);
      await delayed;
    });
    expect(await screen.findByText("结果待核对")).toBeVisible();
    expect(screen.queryByText("example.test")).toBeNull();
    await click("查看详情，第 1 条，WorkBuddy 账号订阅");
    expect(await screen.findByText(/有 1 项待核对/)).toBeVisible();
    expect(screen.getByRole("dialog")).not.toHaveTextContent(
      /private-key|secret|127.0.0.1|已保存到本机/,
    );
    await click("刷新记录");
    mounted.rerender(view(false));
    await act(async () => {
      inactive(subPage);
      await hidden;
    });
    mounted.rerender(view(true));
    expect(screen.queryByRole("dialog")).toBeNull();
    await click("查看保存记录");
    expect(await screen.findByText("example.test")).toBeVisible();
    expect(screen.getByRole("dialog")).not.toHaveTextContent(
      /private-key|secret|127.0.0.1|已保存到本机/,
    );
    expect(read.mock.calls).toEqual([
      [{ operation: model }],
      [{ operation: subscription }],
      [{ operation: subscription, planId: "subscription" }],
      [{ operation: subscription, planId: "subscription" }],
      [{ operation: model }],
    ]);
  });

  it.each([
    changePlanUpsertWire,
    changePlanWorkBuddyWire,
    changePlanWorkBuddySubscriptionWire,
  ])(
    "checks only the original $operation after lost admission without reentering any owner callback",
    async (plan) => {
      const { ports, read, apply, get, terminal } = setup();
      const planChange = vi.fn();
      const dismiss = vi.fn();
      const user = userEvent.setup();
      const unobserved = vi.fn();
      const create = vi.fn();
      const success = {
        ...job,
        targetProviderId: plan.targetProviderId,
        resources: plan.adapter.readSet.map((kind) => ({
          kind,
          status: "matched" as const,
          code: "matched",
        })),
      };
      read.mockResolvedValue({
        items: [
          {
            operation: plan.operation,
            targetProviderName: "/fixture/secret",
            job: success,
          },
        ],
        nextBeforePlanId: null,
      });
      render(
        <FeatureProvider ports={ports}>
          <SavePlanWorkspace
            active
            saveButtonRef={{ current: null }}
            request={{}}
            create={create}
            title="确认"
            description="示例"
            label="示例"
            plan={plan}
            previewError={null}
            onPlanChange={planChange}
            onTerminal={terminal}
            onUnobservedApply={unobserved}
            onDismiss={dismiss}
          />
        </FeatureProvider>,
      );
      await click("应用更改");
      expect(unobserved).toHaveBeenCalledExactlyOnceWith(null);
      const heading = screen.getByRole("heading", { name: "还没确认保存结果" });
      expect(heading).toHaveFocus();
      expect(screen.queryByText(/刷新页面后重试/)).toBeNull();
      await user.tab();
      const lookup = screen.getByRole("button", { name: "查看本次结果" });
      expect(lookup).toHaveFocus();
      await click("查看本次结果");
      expect(await screen.findByText("已保存到本机")).toBeVisible();
      expect(screen.getByRole("dialog")).not.toHaveTextContent(
        /fixture|secret/,
      );
      expect(read).toHaveBeenCalledExactlyOnceWith({
        operation: plan.operation,
        planId: plan.planId,
      });
      expect(apply).toHaveBeenCalledTimes(1);
      await user.keyboard("{Escape}");
      await waitFor(() => expect(lookup).toHaveFocus());
      expect(unobserved).toHaveBeenCalledTimes(1);
      for (const fn of [create, get, planChange, terminal, dismiss])
        expect(fn).not.toHaveBeenCalled();
    },
  );
});
