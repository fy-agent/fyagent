import { fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { describe, expect, it, vi } from "vitest";

import { CodexSavePlanWorkspace } from "@/pages/models/apply/CodexSavePlanWorkspace";
import {
  parseApplyChangePlanOutcome,
  type ChangePlan,
} from "@/shared/features/change-plans";
import { changePlanErrorCode } from "@/shared/features/change-plans-ui/changePlanErrors";
import { ChangePlanWorkspace } from "@/shared/features/change-plans-ui/ChangePlanWorkspace";
import { createApplyViewModel } from "@/shared/features/change-plans-ui/view-model";
import { FeatureProvider } from "@/shared/features/provider";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import {
  changePlanUpsertWire,
  changePlanWire,
  changePlanWorkBuddyWire,
} from "../../../fixtures/changePlans";

const request = {
  name: "Gateway",
  baseUrl: "https://codex.example/v1",
  apiKey: "",
  modelId: "gpt-5",
};

function Save({ onTerminal }: { onTerminal: () => void }) {
  const [plan, setPlan] = useState<ChangePlan | null>(changePlanUpsertWire);
  return (
    <CodexSavePlanWorkspace
      active
      request={request}
      plan={plan}
      previewError={null}
      onPlanChange={setPlan}
      onTerminal={onTerminal}
      onDismiss={vi.fn()}
    />
  );
}

function showWorkspace(
  switching: boolean,
  ports: ReturnType<typeof createBrowserFeaturePorts>,
  onTerminal: () => Promise<void>,
) {
  render(
    <FeatureProvider ports={ports}>
      {switching ? (
        <ChangePlanWorkspace
          active
          currentId="current"
          providers={{
            [changePlanWire.targetProviderId]: {
              id: changePlanWire.targetProviderId,
              name: "Gateway",
            },
          }}
          writeTargets={[
            {
              path: "~/.codex/config.toml",
              backupPath: "~/.codex/config.bak",
              exists: true,
            },
          ]}
          onTerminal={onTerminal}
        />
      ) : (
        <Save onTerminal={onTerminal} />
      )}
    </FeatureProvider>,
  );
}

describe.each(["switch", "save"])("Codex %s repreview", (action) => {
  it.each(["repreview_required", "stale"])(
    "requires a fresh preview and a second explicit confirmation after %s",
    async (errorCode) => {
      const switching = action === "switch";
      const first = switching ? changePlanWire : changePlanUpsertWire;
      const next = {
        ...first,
        planId: "second-plan",
        planDigest: "c".repeat(64),
      };
      const create = vi.fn();
      if (switching) create.mockResolvedValueOnce(first);
      create.mockResolvedValueOnce(next);
      const apply = vi.fn(async () =>
        parseApplyChangePlanOutcome({ kind: "rejected", errorCode }),
      );
      const onTerminal = vi.fn();
      const ports = createBrowserFeaturePorts();
      Object.assign(ports.changePlans, {
        createCodexProviderSwitchPlan: create,
        createCodexProviderUpsertPlan: create,
        listRecoverableChangeJobs: vi.fn(async () => []),
        applyChangePlan: apply,
      });
      showWorkspace(switching, ports, onTerminal);
      if (switching)
        fireEvent.click(screen.getByRole("button", { name: "预览更改" }));
      fireEvent.click(await screen.findByRole("button", { name: "应用更改" }));
      const safe = errorCode === "repreview_required";
      const title = safe ? "配置文件已更新" : "当前配置有冲突";
      const result = await screen.findByRole("heading", { name: title });
      expect(result).toBeVisible();
      expect.soft(result).toHaveFocus();
      expect
        .soft(result)
        .toHaveAccessibleDescription(/本次未写入.*重新预览并确认/);
      expect
        .soft(result.closest("header"))
        .toHaveTextContent(first.targetProviderName);
      expect
        .soft(screen.queryByTestId("change-plan-three-line-summary"))
        .toBeNull();
      expect.soft(screen.queryByText("将要更改")).toBeNull();
      expect(
        screen.getByText(
          safe
            ? /本次未写入.*可保留外部改动.*重新预览并确认/
            : /本次未写入.*核对当前配置.*重新预览并确认/,
        ),
      ).toBeVisible();
      if (!safe) expect(screen.queryByText(/可保留外部改动/)).toBeNull();
      expect(screen.queryByRole("button", { name: "应用更改" })).toBeNull();
      expect(screen.queryByRole("button", { name: "查看本次结果" })).toBeNull();
      expect(create).toHaveBeenCalledTimes(switching ? 1 : 0);
      expect(apply).toHaveBeenCalledExactlyOnceWith({
        planId: first.planId,
        planDigest: first.planDigest,
      });

      const user = userEvent.setup();
      await user.tab();
      expect(screen.getByRole("button", { name: "关闭" })).toHaveFocus();
      await user.tab();
      const refresh = screen.getByRole("button", { name: "重新生成预览" });
      expect(refresh).toHaveFocus();
      fireEvent.click(refresh);
      const confirm = await screen.findByRole("button", { name: "应用更改" });
      expect(confirm).toBeEnabled();
      expect(
        screen.getByTestId("change-plan-three-line-summary"),
      ).toBeVisible();
      expect(create).toHaveBeenCalledTimes(switching ? 2 : 1);
      expect(create).toHaveBeenLastCalledWith(
        switching ? first.targetProviderId : request,
      );
      expect(apply).toHaveBeenCalledOnce();
      fireEvent.click(confirm);
      expect(await screen.findByRole("heading", { name: title })).toBeVisible();
      expect(apply).toHaveBeenCalledTimes(2);
      expect(apply).toHaveBeenLastCalledWith({
        planId: next.planId,
        planDigest: next.planDigest,
      });
      expect(onTerminal).not.toHaveBeenCalled();
    },
  );
});

it("never promises preservation for malformed results, lost replies or other operations", () => {
  const rejection = { kind: "rejected", errorCode: "repreview_required" };
  expect(() =>
    parseApplyChangePlanOutcome({ ...rejection, extra: "unexpected" }),
  ).toThrow();
  const options = { busy: false, error: { code: rejection.errorCode } };
  const unknown = createApplyViewModel(changePlanWire, null, {
    ...options,
    admissionUnknown: true,
  });
  expect(unknown.canRegenerate).toBe(false);
  expect(unknown.description).not.toMatch(/本次未写入|可保留外部改动/);
  const thrown = changePlanErrorCode(new Error(rejection.errorCode));
  expect(
    createApplyViewModel(changePlanWire, null, {
      busy: false,
      error: { code: thrown },
    }).description,
  ).not.toContain("可保留外部改动");
  const headerPlan: ChangePlan = {
    ...changePlanUpsertWire,
    requestHeaderPreview: {
      previewId: "header-preview",
      expectedVersion: 1,
      origin: "https://codex.example",
      client: "codex",
      file: "config.toml",
      added: ["X-Example"],
      changed: [],
      removed: [],
      preserved: [],
      plaintext: [],
      externalRedirectRisk: false,
    },
  };
  for (const plan of [changePlanWorkBuddyWire, headerPlan]) {
    const view = createApplyViewModel(plan, null, options);
    expect(view.canConfirm).toBe(false);
    expect(view.description).not.toContain("可保留外部改动");
  }
});

describe("Codex connection and receipt feedback", () => {
  const code = "proxy_route_required";
  const blocked = "请先检查 Codex 连接模式";

  it.each(["preview", "apply", "lost"])(
    "keeps the %s response in keyboard reach without a second request",
    async (phase) => {
      const ports = createBrowserFeaturePorts();
      const create = vi.fn().mockResolvedValue(changePlanWire);
      const apply = vi
        .fn()
        .mockResolvedValue({ kind: "rejected", errorCode: code });
      if (phase === "preview") create.mockRejectedValue(code);
      if (phase === "lost") apply.mockRejectedValue(code);
      const read = vi.fn();
      Object.assign(ports.changePlans, {
        createCodexProviderSwitchPlan: create,
        applyChangePlan: apply,
        listRecoverableChangeJobs: vi.fn(async () => []),
        readChangePlanReceipts: read,
      });
      const terminal = vi.fn();
      showWorkspace(true, ports, terminal);
      const user = userEvent.setup();
      const preview = screen.getByRole("button", { name: "预览更改" });
      preview.focus();
      fireEvent.click(preview);
      if (phase !== "preview") {
        const confirm = await screen.findByRole("button", { name: "应用更改" });
        confirm.focus();
        fireEvent.click(confirm);
      }
      const unknown = phase === "lost";
      const heading = await screen.findByRole("heading", {
        name: unknown ? "无法确认本次切换是否已开始" : blocked,
      });
      expect.soft(heading).toHaveFocus();
      expect(heading.closest("section")).toHaveAttribute("aria-busy", "false");
      expect
        .soft(heading)
        .toHaveAccessibleDescription(
          unknown ? /查看本次结果/ : /模型.*Codex.*连接模式/,
        );
      expect(screen.queryByText("还没有可确认的配置预览。")).toBeNull();
      expect(screen.queryByRole("button", { name: "重新生成预览" })).toBeNull();
      await user.tab();
      expect(
        screen.getByRole("button", { name: unknown ? "查看本次结果" : "关闭" }),
      ).toHaveFocus();
      expect(create).toHaveBeenCalledTimes(1);
      expect(apply).toHaveBeenCalledTimes(phase === "preview" ? 0 : 1);
      expect(terminal).not.toHaveBeenCalled();
      expect(read).not.toHaveBeenCalled();
    },
  );

  it("does not recapture focus if the user left before the preview was refused", async () => {
    let reject!: (code: string) => void;
    const ports = createBrowserFeaturePorts();
    Object.assign(ports.changePlans, {
      createCodexProviderSwitchPlan: () =>
        new Promise((_, fail) => {
          reject = fail;
        }),
      listRecoverableChangeJobs: vi.fn(async () => []),
    });
    render(<input aria-label="其他配置" />);
    showWorkspace(true, ports, vi.fn());
    fireEvent.click(screen.getByRole("button", { name: "预览更改" }));
    const other = screen.getByLabelText("其他配置");
    other.focus();
    reject(code);
    expect(await screen.findByRole("heading", { name: blocked })).toBeVisible();
    expect(other).toHaveFocus();
  });
});
