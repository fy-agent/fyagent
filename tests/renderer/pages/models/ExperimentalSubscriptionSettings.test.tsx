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
