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

  it("prioritizes closed remote_unauthorized and remote_forbidden categories even with HTTP 200 and preserves legacy invalid_key", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.providers.probeSavedModel = vi
      .fn()
      .mockResolvedValueOnce({
        ok: false,
        category: "remote_unauthorized",
        httpStatus: 401,
        message: "服务未接受当前凭据，请检查凭据后重试 (HTTP 401)",
        latencyMs: 42,
        verifiedAtMs: 1700000000000,
        verificationStage: "configured_only",
      })
      .mockResolvedValueOnce({
        ok: false,
        category: "remote_unauthorized",
        httpStatus: 200,
        message: "网关返回未授权错误",
        latencyMs: 55,
        verifiedAtMs: 1700000000001,
        verificationStage: "configured_only",
      })
      .mockResolvedValueOnce({
        ok: false,
        category: "remote_forbidden",
        httpStatus: 403,
        message: "服务拒绝访问，请检查账号或模型权限 (HTTP 403)",
        latencyMs: 42,
        verifiedAtMs: 1700000000002,
        verificationStage: "configured_only",
      })
      .mockResolvedValueOnce({
        ok: false,
        category: "invalid_key",
        httpStatus: 401,
        message: "API Key 无效或已过期",
        latencyMs: 40,
        verifiedAtMs: 1700000000003,
        verificationStage: "configured_only",
      });

    render(
      <FeatureProvider ports={ports}>
        <InlineModelProbeButton
          target="codex"
          providerId="deepseek"
          modelId="deepseek-chat"
          configRevision="rev-401-403"
        />
      </FeatureProvider>,
    );

    const trigger = screen.getByRole("button", {
      name: "测试模型 deepseek-chat 连通性",
    });

    await user.click(trigger);
    expect(await screen.findByRole("status")).toHaveTextContent(
      "凭据未通过 (401)",
    );
    expect(screen.getByRole("status")).toHaveAttribute(
      "data-probe-category",
      "remote_unauthorized",
    );
    expect(screen.getByRole("status").textContent).not.toContain("已锁定");

    // HTTP 200 gateway-wrapped business error still renders unauthorized, NOT ok
    await user.click(trigger);
    await waitFor(() =>
      expect(screen.getByRole("status")).toHaveTextContent("凭据未通过 (200)"),
    );

    await user.click(trigger);
    await waitFor(() =>
      expect(screen.getByRole("status")).toHaveTextContent("访问被拒绝 (403)"),
    );
    expect(screen.getByRole("status")).toHaveAttribute(
      "data-probe-category",
      "remote_forbidden",
    );

    await user.click(trigger);
    await waitFor(() =>
      expect(screen.getByRole("status")).toHaveTextContent("Key 无效 (401)"),
    );
  });
});
