import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { StrictMode } from "react";
import { describe, expect, it, vi } from "vitest";

import { ExperimentalSubscriptionSettings } from "@/pages/models/ExperimentalSubscriptionSettings";
import type { ExperimentalSubscriptionsSnapshot } from "@/shared/features/experimental-subscriptions";
import { FeatureProvider } from "@/shared/features/provider";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { TooltipProvider } from "@/shared/ui/primitives";

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((done, fail) => {
    resolve = done;
    reject = fail;
  });
  return { promise, resolve, reject };
}

function snapshot(visible: boolean): ExperimentalSubscriptionsSnapshot {
  return {
    visible,
    riskVersion: "2026-04-v1",
    capabilities: [
      { provider: "openai", target: "codex", policy: "opt_in_with_consent" },
      { provider: "xai", target: "claude", policy: "opt_in_with_consent" },
    ],
  };
}

function renderSettings(ports = createBrowserFeaturePorts(), active = true) {
  return render(
    <StrictMode>
      <TooltipProvider>
        <FeatureProvider ports={ports}>
          <ExperimentalSubscriptionSettings active={active} />
        </FeatureProvider>
      </TooltipProvider>
    </StrictMode>,
  );
}

describe("ExperimentalSubscriptionSettings", () => {
  it("stays off by default and persists explicit visibility changes", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.experimentalSubscriptions.get = vi.fn(async () => snapshot(false));
    ports.experimentalSubscriptions.setVisible = vi.fn(async (visible) =>
      snapshot(visible),
    );

    renderSettings(ports);

    const toggle = await screen.findByRole("switch", {
      name: "显示实验性订阅",
    });
    await waitFor(() => expect(toggle).toBeEnabled());
    expect(toggle).toHaveAttribute("aria-checked", "false");

    await user.click(toggle);
    expect(ports.experimentalSubscriptions.setVisible).toHaveBeenCalledWith(
      true,
    );
    await waitFor(() => expect(toggle).toHaveAttribute("aria-checked", "true"));

    await user.click(toggle);
    expect(ports.experimentalSubscriptions.setVisible).toHaveBeenLastCalledWith(
      false,
    );
    await waitFor(() =>
      expect(toggle).toHaveAttribute("aria-checked", "false"),
    );
  });

  it("fails closed when policy read fails or runs in browser without leaking raw errors, and allows retry", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.experimentalSubscriptions.get = vi
      .fn()
      .mockRejectedValueOnce(new Error("SENTINEL-RAW-POLICY-ERR"))
      .mockResolvedValueOnce(snapshot(false));

    renderSettings(ports);

    const warning = await screen.findByText(/已默认隐藏/);
    expect(warning).toHaveTextContent(/恢复/);
    expect(document.body).not.toHaveTextContent("SENTINEL-RAW-POLICY-ERR");
    const toggle = screen.getByRole("switch", { name: "显示实验性订阅" });
    expect(toggle).toBeDisabled();
    expect(toggle).toHaveAttribute("aria-checked", "false");

    await user.click(screen.getByRole("button", { name: "重新读取" }));
    await waitFor(() => expect(toggle).toBeEnabled());
    expect(ports.experimentalSubscriptions.get).toHaveBeenCalledTimes(2);
  });

  it("prevents double-submit while saving and keeps previous state on toggle failure", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    const pending = deferred<ExperimentalSubscriptionsSnapshot>();
    ports.experimentalSubscriptions.get = vi.fn(async () => snapshot(false));
    ports.experimentalSubscriptions.setVisible = vi.fn(() => pending.promise);

    renderSettings(ports);

    const toggle = await screen.findByRole("switch", {
      name: "显示实验性订阅",
    });
    await waitFor(() => expect(toggle).toBeEnabled());

    await user.click(toggle);
    expect(toggle).toBeDisabled();
    await user.click(toggle);
    expect(ports.experimentalSubscriptions.setVisible).toHaveBeenCalledOnce();

    pending.reject(new Error("SENTINEL-WRITE-ERR"));
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent(/未能更新/);
    expect(document.body).not.toHaveTextContent("SENTINEL-WRITE-ERR");
    await waitFor(() => expect(toggle).toBeEnabled());
    expect(toggle).toHaveAttribute("aria-checked", "false");
  });

  it("respects authoritative refusal when native keeps visibility disabled", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.experimentalSubscriptions.get = vi.fn(async () => snapshot(false));
    ports.experimentalSubscriptions.setVisible = vi.fn(async () =>
      snapshot(false),
    );

    renderSettings(ports);

    const toggle = await screen.findByRole("switch", {
      name: "显示实验性订阅",
    });
    await waitFor(() => expect(toggle).toBeEnabled());
    await user.click(toggle);

    expect(await screen.findByText(/保持隐藏/)).toBeVisible();
    expect(toggle).toHaveAttribute("aria-checked", "false");
  });
});

it.each([
  ["codex", "Codex", "success"],
  ["claude", "Claude Code", "not_found"],
  ["grokbuild", "Grok Build", "conflict"],
  ["opencode", "OpenCode", "error"],
  ["workbuddy", "WorkBuddy", "success"],
] as const)(
  "关闭入口时单独退出 %s，取消不操作、异常不回退普通恢复",
  async (target, label, state) => {
    const ports = createBrowserFeaturePorts();
    const user = userEvent.setup();
    ports.experimentalSubscriptions.get = vi.fn(async () => snapshot(false));
    ports.experimentalSubscriptions.disconnect = vi.fn(async () => {
      if (state === "error") throw new Error("private-secret");
      return {
        disconnected: state !== "not_found",
        restored: state === "success",
      };
    });
    ports.providers.restoreManagedProxy = vi.fn();
    ports.opencodeModels.restoreManagedProxy = vi.fn();
    ports.workbuddy.getSubscriptionSource = vi.fn();
    ports.workbuddy.saveModels = vi.fn();
    ports.providers.fetchXaiManagedModels = vi.fn();
    ports.managedAuth.getOverview = vi.fn();
    renderSettings(ports);
    const select = await screen.findByRole("combobox", {
      name: "要退出的软件",
    });
    await user.selectOptions(select, target);
    const button = screen.getByRole("button", { name: "退出并恢复原配置" });
    await user.click(button);
    const dialog = await screen.findByRole("dialog", {
      name: `退出 ${label} 实验性订阅`,
    });
    expect(dialog).toHaveTextContent("不等于在服务商侧撤销账号授权");
    await user.click(screen.getByRole("button", { name: "取消" }));
    expect(ports.experimentalSubscriptions.disconnect).not.toHaveBeenCalled();
    await user.click(button);
    await user.click(
      await screen.findByRole("button", { name: "确认退出并恢复" }),
    );
    const notice = await screen.findByText(
      state === "success"
        ? /已退出.*并恢复原配置/
        : state === "not_found"
          ? /未识别到.*本次未更改/
          : state === "conflict"
            ? /已停止.*原配置未恢复/
            : /无法确认.*退出结果/,
    );
    expect(notice).toHaveTextContent(label);
    expect(
      ports.experimentalSubscriptions.disconnect,
    ).toHaveBeenCalledExactlyOnceWith(target);
    expect(ports.providers.restoreManagedProxy).not.toHaveBeenCalled();
    expect(ports.opencodeModels.restoreManagedProxy).not.toHaveBeenCalled();
    expect(ports.workbuddy.getSubscriptionSource).not.toHaveBeenCalled();
    expect(ports.workbuddy.saveModels).not.toHaveBeenCalled();
    expect(ports.providers.fetchXaiManagedModels).not.toHaveBeenCalled();
    expect(ports.managedAuth.getOverview).not.toHaveBeenCalled();
    expect(document.body).not.toHaveTextContent("private-secret");
    if (state !== "success")
      expect(screen.queryByText(/已退出.*并恢复原配置/)).toBeNull();
  },
);

it("无法读取开关时也能退出，重复点击不重复提交", async () => {
  const user = userEvent.setup();
  const ports = createBrowserFeaturePorts();
  const pending = deferred<{ disconnected: boolean; restored: boolean }>();
  ports.experimentalSubscriptions.get = vi.fn(async () => {
    throw new Error("offline");
  });
  ports.experimentalSubscriptions.disconnect = vi.fn(() => pending.promise);
  renderSettings(ports);
  await screen.findByText(/已默认隐藏/);
  const select = screen.getByRole("combobox", { name: "要退出的软件" });
  await user.selectOptions(select, "workbuddy");
  await user.click(screen.getByRole("button", { name: "退出并恢复原配置" }));
  await user.dblClick(
    await screen.findByRole("button", { name: "确认退出并恢复" }),
  );
  expect(select).toBeDisabled();
  expect(
    ports.experimentalSubscriptions.disconnect,
  ).toHaveBeenCalledExactlyOnceWith("workbuddy");
  pending.resolve({ disconnected: true, restored: true });
  expect(await screen.findByText(/已退出.*并恢复原配置/)).toHaveTextContent(
    "WorkBuddy",
  );
  expect(select).toBeEnabled();
  await user.selectOptions(select, "codex");
  expect(screen.queryByText(/已退出.*并恢复原配置/)).toBeNull();
});
