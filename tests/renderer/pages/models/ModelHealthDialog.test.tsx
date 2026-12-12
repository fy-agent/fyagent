import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router-dom";
import { describe, expect, it, vi } from "vitest";

import { ModelHealthDialog } from "@/pages/models/ModelHealthDialog";
import { FeatureProvider } from "@/shared/features/provider";
import type {
  ApiKeyRotationApplyRequest,
  ApiKeyRotationPreviewRequest,
  CloneModelConfigRequest,
  ModelHealthOverview,
  SavedModelProbeRequest,
  SavedModelProbeResult,
} from "@/shared/features/types";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";

function createSampleOverview(): ModelHealthOverview {
  return {
    targets: [
      {
        target: "claude",
        configured: true,
        providerId: "p-claude",
        providerName: "DeepSeek",
        baseUrl: "https://api.deepseek.com/anthropic",
        endpointHost: "api.deepseek.com",
        modelId: "deepseek-chat",
        protocol: "anthropic",
        modelCount: 1,
        credentialSource: "api_key",
        canProbe: true,
        canCloneSource: true,
        canRotateKey: true,
      },
      {
        target: "codex",
        configured: true,
        providerId: "p-codex",
        providerName: "DeepSeek",
        baseUrl: "https://api.deepseek.com/v1",
        endpointHost: "api.deepseek.com",
        modelId: "deepseek-chat",
        protocol: "chat",
        modelCount: 1,
        credentialSource: "api_key",
        canProbe: true,
        canCloneSource: true,
        canRotateKey: true,
      },
      {
        target: "grokbuild",
        configured: false,
        providerId: null,
        providerName: null,
        baseUrl: null,
        endpointHost: null,
        modelId: null,
        protocol: null,
        modelCount: 0,
        credentialSource: "none",
        canProbe: false,
        canCloneSource: false,
        canRotateKey: false,
        statusNote: "尚未配置第三方模型",
      },
      {
        target: "opencode",
        configured: true,
        providerId: "openai",
        providerName: "OpenAI Official",
        baseUrl: null,
        endpointHost: null,
        modelId: "gpt-5.4",
        protocol: "responses",
        modelCount: 2,
        credentialSource: "oauth",
        canProbe: false,
        canCloneSource: false,
        canRotateKey: false,
        statusNote: "官方订阅账号",
      },
      {
        target: "omp",
        configured: true,
        providerId: "custom-gw",
        providerName: "Company GW",
        baseUrl: "https://gw.internal.example/v1",
        endpointHost: "gw.internal.example",
        modelId: "gpt-5.4-mini",
        protocol: "responses",
        modelCount: 1,
        credentialSource: "api_key",
        canProbe: true,
        canCloneSource: true,
        canRotateKey: true,
      },
      {
        target: "workbuddy",
        configured: false,
        providerId: null,
        providerName: null,
        baseUrl: null,
        endpointHost: null,
        modelId: null,
        protocol: null,
        modelCount: 0,
        credentialSource: "none",
        canProbe: false,
        canCloneSource: false,
        canRotateKey: false,
        statusNote: "仅配置了官方账号",
      },
    ],
  };
}

function renderDialog(
  ports: ReturnType<typeof createBrowserFeaturePorts>,
  onSaveAsTemplate = vi.fn(),
) {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  const onOpenChange = vi.fn();
  render(
    <MemoryRouter>
      <QueryClientProvider client={queryClient}>
        <FeatureProvider ports={ports}>
          <ModelHealthDialog
            open
            onOpenChange={onOpenChange}
            onSaveAsTemplate={onSaveAsTemplate}
          />
        </FeatureProvider>
      </QueryClientProvider>
    </MemoryRouter>,
  );
  return { onOpenChange, onSaveAsTemplate };
}

describe("ModelHealthDialog", () => {
  it("renders all 6 targets, runs batch health probes, and hands off save-as-template draft", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.providers.getModelHealthOverview = vi.fn(async () =>
      createSampleOverview(),
    );
    ports.providers.probeSavedModel = vi.fn(
      async (req: SavedModelProbeRequest) => ({
        ok: req.target !== "omp",
        category:
          req.target === "omp" ? ("invalid_key" as const) : ("ok" as const),
        httpStatus: req.target === "omp" ? 401 : 200,
        latencyMs: req.target === "omp" ? 95 : 180,
        message:
          req.target === "omp"
            ? "API Key 无效或已过期"
            : "端点有效响应 · 180ms",
        verifiedAtMs: 1764000000000,
        verificationStage:
          req.target === "omp"
            ? ("configured_only" as const)
            : ("endpoint_verified" as const),
      }),
    );

    const { onSaveAsTemplate, onOpenChange } = renderDialog(ports);

    expect(await screen.findByTestId("health-row-claude")).toBeVisible();
    expect(screen.getByTestId("health-row-claude")).toHaveTextContent(
      "配置已写",
    );
    expect(screen.getByTestId("health-row-opencode")).toHaveTextContent(
      "官方订阅",
    );

    const probeAllBtn = screen.getByRole("button", {
      name: "一键全端测速 (3)",
    });
    await user.click(probeAllBtn);
    expect(ports.providers.probeSavedModel).not.toHaveBeenCalled();
    await user.click(
      screen.getByRole("button", { name: "确认发起测速 (3)" }),
    );

    await waitFor(() =>
      expect(ports.providers.probeSavedModel).toHaveBeenCalledTimes(3),
    );
    expect(
      await within(screen.getByTestId("health-row-claude")).findByText(
        "接口连通 · 180 ms",
      ),
    ).toBeVisible();
    expect(screen.getByTestId("health-row-claude")).not.toHaveTextContent(
      "尚未在目标工具内验证",
    );
    expect(screen.getByTestId("health-row-claude")).toHaveTextContent(
      "上次核验",
    );
    expect(
      await within(screen.getByTestId("health-row-omp")).findByText(
        "Key 无效 (401)",
      ),
    ).toBeVisible();

    const saveBtn = within(screen.getByTestId("health-row-omp")).getByRole(
      "button",
      { name: "存为模板" },
    );
    await user.click(saveBtn);
    expect(onOpenChange).toHaveBeenCalledWith(false);
    expect(onSaveAsTemplate).toHaveBeenCalledWith({
      name: "Company GW",
      baseUrl: "https://gw.internal.example/v1",
      defaultModelId: "gpt-5.4-mini",
      codexProtocol: "responses",
    });
  });

  it("previews cross-app clone, applies, and retries only failed targets", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.providers.getModelHealthOverview = vi.fn(async () =>
      createSampleOverview(),
    );
    ports.providers.previewCloneModelConfig = vi.fn(
      async (req: CloneModelConfigRequest) => ({
        items: req.destinationTargets.map((target) => ({
          target,
          paths: [`~/.config/${target}/config`],
          baseUrl: "https://api.deepseek.com/v1",
          modelId: req.modelIdOverride || "deepseek-chat",
          ready: true,
        })),
      }),
    );

    let attempt = 0;
    ports.providers.applyCloneModelConfig = vi.fn(
      async (req: CloneModelConfigRequest) => {
        attempt += 1;
        return {
          outcomes: req.destinationTargets.map((target) => {
            const failed = attempt === 1 && target === "workbuddy";
            return {
              target,
              status: failed ? ("failed" as const) : ("applied" as const),
              message: failed ? "RAW-CLONE-LEAK" : "已克隆并生效",
              paths: [`~/.config/${target}/config`],
              receipt: failed
                ? {
                    targetId: target,
                    stage: "Write" as const,
                    reason: "write_failed",
                    outcome: "rollback_verified" as const,
                    beforeRevision: "unversioned",
                    afterRevision: "unversioned",
                  }
                : {
                    targetId: target,
                    stage: "Readback" as const,
                    reason: "confirmed",
                    outcome: "confirmed" as const,
                    beforeRevision: "unversioned",
                  },
            };
          }),
        };
      },
    );

    renderDialog(ports);

    const claudeRow = await screen.findByTestId("health-row-claude");
    await user.click(
      within(claudeRow).getByRole("button", { name: "克隆到其他端" }),
    );

    // Unconfigured non-opt-in target (workbuddy) is pre-selected by default; grokbuild is opt-in.
    await user.click(screen.getByRole("checkbox", { name: "Grok Build" }));
    await user.click(screen.getByRole("button", { name: "预览克隆范围" }));
    expect(await screen.findByText("即将改动的配置文件")).toBeVisible();
    expect(ports.providers.previewCloneModelConfig).toHaveBeenCalledWith(
      expect.objectContaining({
        sourceTarget: "claude",
        destinationTargets: ["workbuddy", "grokbuild"],
      }),
    );

    expect(
      screen.getByRole("button", { name: "确认克隆写入" }),
    ).toBeDisabled();
    await user.click(
      screen.getByRole("checkbox", {
        name: /我已知晓上述字段转换、丢弃与覆盖范围/,
      }),
    );
    await user.click(screen.getByRole("button", { name: "确认克隆写入" }));
    expect(await screen.findByText("已验证恢复原配置")).toBeVisible();
    expect(document.body.textContent).not.toContain("RAW-CLONE-LEAK");

    await user.click(screen.getByRole("button", { name: "重试失败项 (1)" }));
    await waitFor(() =>
      expect(ports.providers.applyCloneModelConfig).toHaveBeenCalledTimes(2),
    );
    expect(
      vi.mocked(ports.providers.applyCloneModelConfig).mock.calls[1][0]
        .destinationTargets,
    ).toEqual(["workbuddy"]);
    expect(ports.providers.previewCloneModelConfig).toHaveBeenCalledTimes(2);
  });

  it("pre-selects same-host targets for API key rotation, trims new key, and applies", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.providers.getModelHealthOverview = vi.fn(async () =>
      createSampleOverview(),
    );
    ports.providers.previewApiKeyRotation = vi.fn(
      async (req: ApiKeyRotationPreviewRequest) => ({
        items: req.targets.map((target) => ({
          target,
          paths: [`~/.config/${target}/config`],
          baseUrl: "https://api.deepseek.com/v1",
          modelId: "deepseek-chat",
          ready: true,
        })),
      }),
    );
    ports.providers.applyApiKeyRotation = vi.fn(
      async (req: ApiKeyRotationApplyRequest) => ({
        outcomes: req.targets.map((target) => ({
          target,
          status: "applied" as const,
          message: "API Key 已轮换并生效",
          paths: [`~/.config/${target}/config`],
        })),
      }),
    );

    renderDialog(ports);

    const claudeRow = await screen.findByTestId("health-row-claude");
    await user.click(
      within(claudeRow).getByRole("button", { name: "轮换 Key" }),
    );

    await user.type(
      screen.getByPlaceholderText("粘贴新的 API Key"),
      "  sk-rotated-999  ",
    );

    await user.click(screen.getByRole("button", { name: "预览轮换范围" }));
    expect(await screen.findByText("即将更新密钥的配置文件")).toBeVisible();
    // Both claude and codex share endpointHost "api.deepseek.com", while omp uses gw.internal.example.
    expect(ports.providers.previewApiKeyRotation).toHaveBeenCalledWith({
      targets: ["claude", "codex"],
    });

    await user.click(screen.getByRole("button", { name: "确认一键轮换" }));
    await waitFor(() =>
      expect(ports.providers.applyApiKeyRotation).toHaveBeenCalledWith({
        targets: ["claude", "codex"],
        apiKey: "sk-rotated-999",
      }),
    );
    expect(await screen.findAllByText("已生效")).toHaveLength(2);
  });

  it("discards late-arriving HTTP 200 probe responses when a target's model changes after refresh", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    const initial = createSampleOverview();
    const updated = createSampleOverview();
    updated.targets = updated.targets.map((item) =>
      item.target === "claude"
        ? { ...item, modelId: "deepseek-reasoner-v2" }
        : item,
    );

    ports.providers.getModelHealthOverview = vi
      .fn()
      .mockResolvedValueOnce(initial)
      .mockResolvedValueOnce(updated);

    let resolveLateProbe!: (value: SavedModelProbeResult) => void;
    ports.providers.probeSavedModel = vi.fn(
      () =>
        new Promise<SavedModelProbeResult>((resolve) => {
          resolveLateProbe = resolve;
        }),
    );

    renderDialog(ports);

    const claudeRow = await screen.findByTestId("health-row-claude");
    expect(claudeRow).toHaveTextContent("deepseek-chat");
    await user.click(within(claudeRow).getByRole("button", { name: "测速" }));
    expect(
      within(claudeRow).getByRole("button", { name: "测速中…" }),
    ).toBeDisabled();

    // Refresh loads a different modelId for Claude while probe is still in flight
    await user.click(screen.getByRole("button", { name: "刷新状态" }));
    expect(
      await within(screen.getByTestId("health-row-claude")).findByText(
        "deepseek-reasoner-v2",
      ),
    ).toBeVisible();

    // Late HTTP 200 for deepseek-chat arrives -> MUST be discarded and never paint green on deepseek-reasoner-v2
    resolveLateProbe({
      category: "ok",
      ok: true,
      latencyMs: 145,
      httpStatus: 200,
      message: "端点有效响应 · 145ms",
      verifiedAtMs: 1764000003000,
      verificationStage: "endpoint_verified",
    });

    await waitFor(() => {
      expect(
        within(screen.getByTestId("health-row-claude")).queryByText(/接口连通/),
      ).not.toBeInTheDocument();
    });
  });

  it("clears prior green probe badges on refresh even when URL and model stay identical (e.g. rotated key)", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.providers.getModelHealthOverview = vi
      .fn()
      .mockResolvedValue(createSampleOverview());
    ports.providers.probeSavedModel = vi.fn().mockResolvedValueOnce({
      category: "ok",
      ok: true,
      latencyMs: 88,
      httpStatus: 200,
      message: "端点有效响应 · 88ms",
      verifiedAtMs: 1764000001000,
      verificationStage: "endpoint_verified",
    });

    renderDialog(ports);

    const claudeRow = await screen.findByTestId("health-row-claude");
    await user.click(within(claudeRow).getByRole("button", { name: "测速" }));
    expect(
      await within(claudeRow).findByText("接口连通 · 88 ms"),
    ).toBeVisible();

    // Refresh overview (same URL + same modelId, e.g. after rotating API key externally)
    await user.click(screen.getByRole("button", { name: "刷新状态" }));
    await waitFor(() => {
      expect(
        within(screen.getByTestId("health-row-claude")).queryByText(/接口连通/),
      ).not.toBeInTheDocument();
    });
  });

  it("preserves rotate API key and marks missing targets unknown when rotation returns incomplete outcomes", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.providers.getModelHealthOverview = vi.fn(async () =>
      createSampleOverview(),
    );
    ports.providers.previewApiKeyRotation = vi.fn(
      async (req: ApiKeyRotationPreviewRequest) => ({
        items: req.targets.map((target) => ({
          target,
          paths: [`~/.config/${target}/config`],
          baseUrl: "https://api.deepseek.com/v1",
          modelId: "deepseek-chat",
          ready: true,
        })),
      }),
    );
    // Requested 2 targets (claude, codex), only 1 returned
    ports.providers.applyApiKeyRotation = vi.fn(async () => ({
      outcomes: [
        {
          target: "claude" as const,
          status: "applied" as const,
          message: "ok",
          paths: ["~/.claude/settings.json"],
          receipt: {
            targetId: "claude",
            stage: "Readback" as const,
            reason: "confirmed",
            outcome: "confirmed" as const,
            beforeRevision: "unversioned",
          },
        },
      ],
    }));

    renderDialog(ports);
    const claudeRow = await screen.findByTestId("health-row-claude");
    await user.click(
      within(claudeRow).getByRole("button", { name: "轮换 Key" }),
    );
    const keyInput = screen.getByPlaceholderText("粘贴新的 API Key");
    await user.type(keyInput, "sk-keep-on-truncated-outcome");
    await user.click(screen.getByRole("button", { name: "预览轮换范围" }));
    await screen.findByText("即将更新密钥的配置文件");
    await user.click(screen.getByRole("button", { name: "确认一键轮换" }));

    expect(await screen.findByText("结果待确认")).toBeVisible();
    expect(keyInput).toHaveValue("sk-keep-on-truncated-outcome");
    expect(screen.getByRole("checkbox", { name: "Codex" })).toBeDisabled();
  });

  it("distinguishes remote_unauthorized (401/200) and remote_forbidden (403) without mislabeling them as network errors", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.providers.getModelHealthOverview = vi.fn(async () =>
      createSampleOverview(),
    );
    ports.providers.probeSavedModel = vi.fn(
      async (req: SavedModelProbeRequest) => {
        if (req.target === "claude") {
          return {
            ok: false,
            category: "remote_unauthorized" as const,
            httpStatus: 200,
            latencyMs: 42,
            message: "网关返回未授权错误",
            verifiedAtMs: 1700000000000,
            verificationStage: "configured_only" as const,
          };
        }
        if (req.target === "codex") {
          return {
            ok: false,
            category: "remote_forbidden" as const,
            httpStatus: 403,
            latencyMs: 45,
            message: "服务拒绝访问，请检查账号或模型权限 (HTTP 403)",
            verifiedAtMs: 1700000000001,
            verificationStage: "configured_only" as const,
          };
        }
        return {
          ok: false,
          category: "remote_unauthorized" as const,
          httpStatus: 401,
          latencyMs: 40,
          message: "服务未接受当前凭据，请检查凭据后重试 (HTTP 401)",
          verifiedAtMs: 1700000000002,
          verificationStage: "configured_only" as const,
        };
      },
    );

    renderDialog(ports);
    const claudeRow = await screen.findByTestId("health-row-claude");
    await user.click(within(claudeRow).getByRole("button", { name: "测速" }));
    expect(
      await within(claudeRow).findByText("凭据未通过 (200)"),
    ).toBeVisible();
    expect(claudeRow).not.toHaveTextContent("网络异常");

    const codexRow = screen.getByTestId("health-row-codex");
    await user.click(within(codexRow).getByRole("button", { name: "测速" }));
    expect(await within(codexRow).findByText("访问被拒绝 (403)")).toBeVisible();
    expect(codexRow).not.toHaveTextContent("网络异常");

    const ompRow = screen.getByTestId("health-row-omp");
    await user.click(within(ompRow).getByRole("button", { name: "测速" }));
    expect(await within(ompRow).findByText("凭据未通过 (401)")).toBeVisible();
  });
});
