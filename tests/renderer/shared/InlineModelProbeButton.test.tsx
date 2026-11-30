import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { InlineModelProbeButton } from "@/shared/features/controls/InlineModelProbeButton";
import { FeatureProvider } from "@/shared/features/provider";
import type { SavedModelProbeResult } from "@/shared/features/types";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";

describe("InlineModelProbeButton", () => {
  it("displays latency on ok, diagnoses 401/404 without mutating state, and resets when target/model changes", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    ports.providers.probeSavedModel = vi
      .fn()
      .mockResolvedValueOnce({
        category: "ok",
        ok: true,
        latencyMs: 184,
        httpStatus: 200,
        message: "端点有效响应 · 184ms",
        verifiedAtMs: 1764000000000,
        verificationStage: "endpoint_verified",
      })
      .mockResolvedValueOnce({
        category: "endpoint_or_model_mismatch",
        ok: false,
        latencyMs: 92,
        httpStatus: 404,
        message: "模型 ID 不匹配或接口路径不兼容（未改动已保存配置）",
        verifiedAtMs: 1764000001000,
        verificationStage: "configured_only",
      });

    const { rerender } = render(
      <FeatureProvider ports={ports}>
        <InlineModelProbeButton
          target="codex"
          providerId="deepseek"
          modelId="deepseek-chat"
          configRevision={1}
        />
      </FeatureProvider>,
    );

    await user.click(
      screen.getByRole("button", { name: "测试模型 deepseek-chat 连通性" }),
    );
    expect(await screen.findByRole("status")).toHaveTextContent(
      "✓ 端点有效响应 · 184ms",
    );
    expect(screen.getByRole("status")).toHaveAttribute(
      "data-verification-stage",
      "endpoint_verified",
    );
    expect(ports.providers.probeSavedModel).toHaveBeenCalledWith({
      target: "codex",
      providerId: "deepseek",
      modelId: "deepseek-chat",
    });

    // Switching model resets stale probe badge synchronously
    rerender(
      <FeatureProvider ports={ports}>
        <InlineModelProbeButton
          target="workbuddy"
          modelId="missing-model-v9"
          configRevision={2}
        />
      </FeatureProvider>,
    );
    expect(screen.queryByRole("status")).not.toBeInTheDocument();

    await user.click(
      screen.getByRole("button", { name: "测试模型 missing-model-v9 连通性" }),
    );
    await waitFor(() =>
      expect(screen.getByRole("status")).toHaveTextContent(
        "模型/路径不匹配 (404)",
      ),
    );
    expect(screen.getByRole("status")).toHaveTextContent("未改动已保存配置");
  });

  it("drops late-arriving HTTP 200 probe results after configRevision changes", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    let resolveSlowProbe!: (value: SavedModelProbeResult) => void;
    ports.providers.probeSavedModel = vi.fn(
      () =>
        new Promise<SavedModelProbeResult>((resolve) => {
          resolveSlowProbe = resolve;
        }),
    );

    const { rerender } = render(
      <FeatureProvider ports={ports}>
        <InlineModelProbeButton
          target="codex"
          providerId="deepseek"
          modelId="deepseek-chat"
          configRevision="rev-1"
        />
      </FeatureProvider>,
    );

    await user.click(
      screen.getByRole("button", { name: "测试模型 deepseek-chat 连通性" }),
    );
    expect(screen.getByRole("button")).toHaveTextContent("测速中…");

    // User saves updated config before slow probe completes
    rerender(
      <FeatureProvider ports={ports}>
        <InlineModelProbeButton
          target="codex"
          providerId="deepseek"
          modelId="deepseek-chat"
          configRevision="rev-2"
        />
      </FeatureProvider>,
    );
    expect(screen.queryByRole("status")).not.toBeInTheDocument();

    // Late 200 arrives for rev-1: MUST be discarded and never resurrect green badge!
    resolveSlowProbe({
      category: "ok",
      ok: true,
      latencyMs: 101,
      httpStatus: 200,
      message: "端点有效响应 · 101ms",
      verifiedAtMs: 1764000002000,
      verificationStage: "endpoint_verified",
    });

    await waitFor(() => {
      expect(screen.queryByRole("status")).not.toBeInTheDocument();
    });
    expect(screen.getByRole("button")).toHaveTextContent("测速");
  });

  it("never resurrects an old green badge or stuck probing state when switching A -> B -> A", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.providers.probeSavedModel = vi.fn().mockResolvedValueOnce({
      category: "ok",
      ok: true,
      latencyMs: 92,
      httpStatus: 200,
      message: "端点有效响应 · 92ms",
      verifiedAtMs: 1764000001000,
      verificationStage: "endpoint_verified",
    });

    const { rerender } = render(
      <FeatureProvider ports={ports}>
        <InlineModelProbeButton
          target="codex"
          providerId="deepseek"
          modelId="deepseek-chat"
          configRevision="rev-a"
        />
      </FeatureProvider>,
    );

    await user.click(
      screen.getByRole("button", { name: "测试模型 deepseek-chat 连通性" }),
    );
    expect(await screen.findByText(/端点有效响应 · 92ms/)).toBeVisible();

    // Switch to B, then back to A: old result must NOT reappear
    rerender(
      <FeatureProvider ports={ports}>
        <InlineModelProbeButton
          target="codex"
          providerId="deepseek"
          modelId="deepseek-reasoner"
          configRevision="rev-b"
        />
      </FeatureProvider>,
    );
    rerender(
      <FeatureProvider ports={ports}>
        <InlineModelProbeButton
          target="codex"
          providerId="deepseek"
          modelId="deepseek-chat"
          configRevision="rev-a"
        />
      </FeatureProvider>,
    );

    expect(screen.queryByText(/端点有效响应/)).not.toBeInTheDocument();
    expect(screen.getByRole("button")).toHaveTextContent("测速");
  });
});
