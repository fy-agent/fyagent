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
  it("开关说明区分停用转发、重新确认与恢复原配置", async () => {
    const ports = createBrowserFeaturePorts();
    ports.experimentalSubscriptions.get = vi.fn(async () => snapshot(true));
    renderSettings(ports);
    await waitFor(() => expect(screen.getByRole("switch")).toBeChecked());
    expect(document.body).toHaveTextContent(
      /关闭.*停止.*所有实验性订阅.*转发.*确认.*失效.*重新开启.*重新确认.*单独退出.*恢复原配置/,
    );
    expect(document.body).not.toHaveTextContent("关闭只隐藏入口");
  });

  it("已展开连接列表时关闭开关，同一页面读回已暂停，重新开启不恢复旧同意", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    let active = true;
    ports.experimentalSubscriptions.get = vi.fn(async () => snapshot(true));
    ports.experimentalSubscriptions.setVisible = vi.fn(async (visible) => {
      if (!visible) active = false;
      return snapshot(visible);
    });
    ports.experimentalSubscriptions.listBindings = vi.fn<
      typeof ports.experimentalSubscriptions.listBindings
    >(async () => [
      {
        target: "workbuddy",
        provider: "openai",
        status: active ? "active" : "paused",
      },
    ]);
    ports.experimentalSubscriptions.pause = vi.fn();
    ports.experimentalSubscriptions.accept = vi.fn();
    ports.managedAuth.getOverview = vi.fn();
    ports.workbuddy.getSubscriptionSource = vi.fn();
    renderSettings(ports);
    const toggle = screen.getByRole("switch");
    await waitFor(() => expect(toggle).toBeChecked());
    await user.click(screen.getByRole("button", { name: "管理已有订阅" }));
    expect(
      await screen.findByRole("button", { name: "暂停 WorkBuddy 实验性订阅" }),
    ).toBeEnabled();
    await user.click(toggle);
    expect(await screen.findByText(/WorkBuddy.*已被暂停/)).toBeVisible();
    expect(
      screen.queryByRole("button", { name: "暂停 WorkBuddy 实验性订阅" }),
    ).toBeNull();
    await user.click(toggle);
    await waitFor(() => expect(toggle).toBeChecked());
    expect(await screen.findByText(/WorkBuddy.*已被暂停/)).toBeVisible();
    expect(ports.experimentalSubscriptions.accept).not.toHaveBeenCalled();
    expect(ports.experimentalSubscriptions.pause).not.toHaveBeenCalled();
    expect(ports.managedAuth.getOverview).not.toHaveBeenCalled();
    expect(ports.workbuddy.getSubscriptionSource).not.toHaveBeenCalled();
  });

  it("stays off by default and persists explicit visibility changes", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.experimentalSubscriptions.get = vi.fn(async () => snapshot(false));
    ports.experimentalSubscriptions.listBindings = vi.fn();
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
    expect(ports.experimentalSubscriptions.listBindings).not.toHaveBeenCalled();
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

describe("本机现有实验性订阅", () => {
  it("开关关闭时主动查看当前绑定，逐项暂停并核对，无自动重签或模型写入", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.experimentalSubscriptions.get = vi.fn(async () => snapshot(false));
    ports.experimentalSubscriptions.accept = vi.fn();
    ports.experimentalSubscriptions.disconnect = vi.fn();
    ports.managedAuth.getOverview = vi.fn();
    ports.providers.fetchXaiManagedModels = vi.fn();
    ports.workbuddy.saveModels = vi.fn();
    let paused = false;
    ports.experimentalSubscriptions.listBindings = vi.fn<
      typeof ports.experimentalSubscriptions.listBindings
    >(async () => [
      {
        target: "workbuddy",
        provider: "openai",
        status: paused ? "paused" : "active",
      },
      { target: "codex", provider: "xai", status: "active" },
      { target: "claude", provider: "xai", status: "paused" },
      { target: "opencode", provider: "openai", status: "unknown" },
    ]);
    ports.experimentalSubscriptions.pause = vi.fn(async () => {
      paused = true;
      return { paused: true };
    });
    renderSettings(ports);
    await waitFor(() => expect(screen.getByRole("switch")).toBeEnabled());
    expect(ports.experimentalSubscriptions.listBindings).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", { name: "管理已有订阅" }));
    const pause = await screen.findByRole("button", {
      name: "暂停 WorkBuddy 实验性订阅",
    });
    expect(
      screen.getByText(/Claude Code.*已被暂停并阻断转发.*如需重新确认/),
    ).toBeVisible();
    expect(screen.getByText(/OpenCode.*无法确认/)).toBeVisible();
    expect(
      screen.queryByRole("button", { name: "暂停 OpenCode 实验性订阅" }),
    ).toBeNull();
    expect(
      screen.getByRole("button", { name: "退出 OpenCode 实验性订阅" }),
    ).toBeEnabled();
    await user.click(pause);
    expect(
      await screen.findByText(/WorkBuddy.*已被暂停并阻断转发.*重新确认/),
    ).toBeVisible();
    expect(
      screen.queryByRole("button", { name: "暂停 WorkBuddy 实验性订阅" }),
    ).toBeNull();
    expect(
      screen.getByRole("button", { name: "暂停 Codex 实验性订阅" }),
    ).toBeEnabled();
    expect(
      screen.getByRole("button", { name: "退出 WorkBuddy 实验性订阅" }),
    ).toBeEnabled();
    expect(
      ports.experimentalSubscriptions.pause,
    ).toHaveBeenCalledExactlyOnceWith("workbuddy");
    expect(ports.experimentalSubscriptions.listBindings).toHaveBeenCalledTimes(
      2,
    );
    expect(ports.experimentalSubscriptions.accept).not.toHaveBeenCalled();
    expect(ports.experimentalSubscriptions.disconnect).not.toHaveBeenCalled();
    expect(ports.managedAuth.getOverview).not.toHaveBeenCalled();
    expect(ports.providers.fetchXaiManagedModels).not.toHaveBeenCalled();
    expect(ports.workbuddy.saveModels).not.toHaveBeenCalled();
  });

  it.each(["rejected", "unknown", "readback"] as const)(
    "暂停 %s 不误报成功、不泄露原始错误",
    async (mode) => {
      const user = userEvent.setup();
      const ports = createBrowserFeaturePorts();
      ports.experimentalSubscriptions.get = vi.fn(async () => snapshot(false));
      ports.experimentalSubscriptions.listBindings = vi.fn<
        typeof ports.experimentalSubscriptions.listBindings
      >(async () => [
        { target: "codex", provider: "openai", status: "active" },
      ]);
      ports.experimentalSubscriptions.pause = vi.fn(async () => {
        if (mode === "unknown") throw new Error("PRIVATE-PAUSE");
        return { paused: mode === "readback" };
      });
      renderSettings(ports);
      await user.click(
        await screen.findByRole("button", { name: "管理已有订阅" }),
      );
      await user.click(
        await screen.findByRole("button", { name: "暂停 Codex 实验性订阅" }),
      );
      expect(
        await screen.findByText(/无法确认 Codex 的暂停结果/),
      ).toBeVisible();
      expect(document.body).not.toHaveTextContent(/PRIVATE-PAUSE|已被暂停/);
      expect(ports.experimentalSubscriptions.pause).toHaveBeenCalledOnce();
    },
  );

  it("读取绑定异常后仍可单独退出，重新查看只读列表", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.experimentalSubscriptions.get = vi.fn(async () => snapshot(false));
    ports.experimentalSubscriptions.listBindings = vi
      .fn()
      .mockRejectedValueOnce(new Error("PRIVATE-LIST"))
      .mockResolvedValueOnce([]);
    ports.experimentalSubscriptions.pause = vi.fn();
    renderSettings(ports);
    await user.click(
      await screen.findByRole("button", { name: "管理已有订阅" }),
    );
    expect(await screen.findByText(/无法读取本机订阅/)).toBeVisible();
    expect(document.body).not.toHaveTextContent("PRIVATE-LIST");
    await user.selectOptions(
      screen.getByRole("combobox", { name: "要退出的软件" }),
      "opencode",
    );
    expect(
      screen.getByRole("button", { name: "退出并恢复原配置" }),
    ).toBeEnabled();
    await user.click(screen.getByRole("button", { name: "刷新订阅状态" }));
    expect(await screen.findByText(/未发现本机实验性订阅/)).toBeVisible();
    expect(ports.experimentalSubscriptions.pause).not.toHaveBeenCalled();
  });

  it("升级暂停的连接可直接退出，条目消失后仍说明未能恢复配置", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.experimentalSubscriptions.get = vi.fn(async () => snapshot(false));
    ports.experimentalSubscriptions.listBindings = vi
      .fn<typeof ports.experimentalSubscriptions.listBindings>()
      .mockResolvedValueOnce([
        { target: "codex", provider: "openai", status: "paused" },
      ])
      .mockResolvedValueOnce([]);
    ports.experimentalSubscriptions.disconnect = vi.fn(async () => ({
      disconnected: true,
      restored: false,
    }));
    ports.experimentalSubscriptions.pause = vi.fn();
    renderSettings(ports);
    await user.click(screen.getByRole("button", { name: "管理已有订阅" }));
    await user.click(
      await screen.findByRole("button", { name: "退出 Codex 实验性订阅" }),
    );
    await user.click(
      await screen.findByRole("button", { name: "确认退出并恢复" }),
    );
    expect(await screen.findByText(/未发现本机实验性订阅/)).toBeVisible();
    expect(
      screen.getByText(/已停止 Codex 的实验性订阅转发，原配置未恢复/),
    ).toBeVisible();
    expect(
      ports.experimentalSubscriptions.disconnect,
    ).toHaveBeenCalledExactlyOnceWith("codex");
    expect(ports.experimentalSubscriptions.pause).not.toHaveBeenCalled();
  });

  it("暂停未完成时拒绝重复点击，回读服务商已更换时不把新状态当作原连接的结果", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    const pending = deferred<{ paused: boolean }>();
    ports.experimentalSubscriptions.get = vi.fn(async () => snapshot(false));
    ports.experimentalSubscriptions.listBindings = vi
      .fn<typeof ports.experimentalSubscriptions.listBindings>()
      .mockResolvedValueOnce([
        { target: "grokbuild", provider: "openai", status: "active" },
      ])
      .mockResolvedValueOnce([
        { target: "grokbuild", provider: "xai", status: "paused" },
      ]);
    ports.experimentalSubscriptions.pause = vi.fn(() => pending.promise);
    renderSettings(ports);
    await user.click(screen.getByRole("button", { name: "管理已有订阅" }));
    const pause = await screen.findByRole("button", {
      name: "暂停 Grok Build 实验性订阅",
    });
    await user.dblClick(pause);
    expect(pause).toBeDisabled();
    expect(
      ports.experimentalSubscriptions.pause,
    ).toHaveBeenCalledExactlyOnceWith("grokbuild");
    pending.resolve({ paused: true });
    expect(
      await screen.findByText(/无法确认 Grok Build 的暂停结果/),
    ).toBeVisible();
    expect(screen.getByText(/Grok Build.*xAI.*已被暂停/)).toBeVisible();
  });

  it("展示服务端下发的硬禁止与暂停引导，以及退出前受影响配置预览和结构化冲突详情", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.experimentalSubscriptions.get = vi.fn<
      typeof ports.experimentalSubscriptions.get
    >(async () => ({
      visible: false,
      riskVersion: "2026-12-13.2",
      capabilities: [
        {
          provider: "openai",
          target: "codex",
          policy: "opt_in_with_consent",
          adapter: "managed_proxy",
          termsUrl: "https://openai.com/policies/terms-of-use/",
        },
        {
          provider: "xai",
          target: "claude",
          policy: "paused_by_maintainer",
          adapter: "managed_proxy",
          reasonCode: "paused_by_maintainer",
          recommendedAlternative: "official_login_or_api_key",
        },
        {
          provider: "claude",
          target: "codex",
          policy: "hard_blocked",
          adapter: "managed_proxy",
          reasonCode: "vendor_subscription_proxy_blocked",
          recommendedAlternative: "official_login_or_api_key",
          termsUrl: "https://www.anthropic.com/legal/consumer-terms",
        },
        {
          provider: "gemini",
          target: "codex",
          policy: "hard_blocked",
          adapter: "managed_proxy",
          reasonCode: "vendor_subscription_proxy_blocked",
          recommendedAlternative: "official_login_or_api_key",
        },
      ],
    }));
    ports.experimentalSubscriptions.listBindings = vi.fn<
      typeof ports.experimentalSubscriptions.listBindings
    >(async () => [
      { target: "codex", provider: "openai", status: "active" },
    ]);
    ports.experimentalSubscriptions.disconnect = vi.fn(async () => ({
      disconnected: true,
      restored: false,
      conflict: {
        reasonCode: "external_drift_conflict" as const,
        affectedPaths: ["~/.codex/config.toml"],
        guidance: "请先退出目标软件并保留外部修改，在模型管理中核对受影响文件。",
      },
    }));
    renderSettings(ports);

    expect(
      await screen.findByText(/已禁止本机转发：Claude 订阅、Gemini 订阅/),
    ).toBeVisible();
    expect(screen.getByText(/维护者已暂停：xAI 设备码 → Claude Code/)).toBeVisible();
    expect(
      screen.getByRole("button", { name: "Claude 订阅 服务条款 ↗" }),
    ).toBeVisible();

    const manageButton = screen.getByRole("button", { name: "管理已有订阅" });
    await user.click(manageButton);
    expect(await screen.findByText(/Codex.*已允许本机转发/)).toBeVisible();
    // Collapse after loading: summary must remain visible!
    await user.click(manageButton);
    expect(
      await screen.findByText(/当前已发现 1 项实验性订阅：Codex · ChatGPT（运行中）/),
    ).toBeVisible();

    await user.selectOptions(
      screen.getByRole("combobox", { name: "要退出的软件" }),
      "codex",
    );
    await user.click(screen.getByRole("button", { name: "退出并恢复原配置" }));
    const previewToggle = await screen.findByRole("button", {
      name: "查看受影响配置",
    });
    expect(previewToggle).toHaveAttribute("aria-expanded", "false");
    await user.click(previewToggle);
    expect(previewToggle).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByText(/~\/\.codex\/config\.toml 与模型目录/)).toBeVisible();

    await user.click(screen.getByRole("button", { name: "确认退出并恢复" }));
    expect(await screen.findByText("检测到外部配置修改冲突")).toBeVisible();
    expect(
      screen.getByText(/请先退出目标软件并保留外部修改/),
    ).toBeVisible();
    expect(screen.getByText("~/.codex/config.toml")).toBeVisible();
  });
});
