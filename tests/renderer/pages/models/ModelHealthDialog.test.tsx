import {
  QueryClient,
  QueryClientProvider,
  useQueryClient,
} from "@tanstack/react-query";
import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router-dom";
import { describe, expect, it, vi } from "vitest";

import { ModelHealthDialog } from "@/pages/models/ModelHealthDialog";
import { FeatureProvider } from "@/shared/features/provider";
import type {
  ApiKeyRotationApplyRequest,
  ApiKeyRotationPreviewRequest,
  BatchProviderApplyResult,
  BatchProviderPreviewResult,
  CloneModelConfigRequest,
  ModelHealthOverview,
  SavedModelProbeRequest,
  SavedModelProbeResult,
} from "@/shared/features/types";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { readinessFixture } from "../mcp/assignmentReadiness";

function stubAllInstalledReadiness(
  ports: ReturnType<typeof createBrowserFeaturePorts>,
) {
  ports.agentInstallReadiness.get = vi.fn(async (agentId) =>
    readinessFixture(agentId, "installed"),
  );
}

async function selectCloneTargets(
  user: ReturnType<typeof userEvent.setup>,
  labels: readonly string[],
) {
  for (const label of labels) {
    const checkbox = screen.getByRole("checkbox", { name: label });
    await waitFor(() => expect(checkbox).toBeEnabled());
    await user.click(checkbox);
  }
}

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
  const outerClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  let innerClient: QueryClient | undefined;
  function CaptureQueryClient() {
    innerClient = useQueryClient();
    return null;
  }
  const onOpenChange = vi.fn();
  render(
    <MemoryRouter>
      <QueryClientProvider client={outerClient}>
        <FeatureProvider ports={ports}>
          <CaptureQueryClient />
          <ModelHealthDialog
            open
            onOpenChange={onOpenChange}
            onSaveAsTemplate={onSaveAsTemplate}
          />
        </FeatureProvider>
      </QueryClientProvider>
    </MemoryRouter>,
  );
  return {
    onOpenChange,
    onSaveAsTemplate,
    getQueryClient: () => innerClient ?? outerClient,
  };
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
    await user.click(screen.getByRole("button", { name: "确认发起测速 (3)" }));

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

  it("previews cross-app clone, requires re-preview and fresh confirmation for failed targets only, shows preview changes, and never claims readback as adopted", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    stubAllInstalledReadiness(ports);
    ports.providers.getModelHealthOverview = vi.fn(async () =>
      createSampleOverview(),
    );
    let previewAttempt = 0;
    ports.providers.previewCloneModelConfig = vi.fn(
      async (req: CloneModelConfigRequest) => {
        previewAttempt += 1;
        return {
          previewId: `11111111-1111-4111-8111-11111111110${previewAttempt}`,
          items: req.destinationTargets.map((target) => ({
            target,
            paths: [`~/.config/${target}/config`],
            baseUrl:
              previewAttempt >= 2
                ? "https://api.deepseek.com/v2"
                : "https://api.deepseek.com/v1",
            modelId: req.modelIdOverride || "deepseek-chat",
            ready: true,
          })),
        };
      },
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

    // Clone destinations are never pre-checked; user explicitly selects installed targets.
    await selectCloneTargets(user, ["WorkBuddy", "Grok Build"]);
    await user.click(screen.getByRole("button", { name: "预览克隆范围" }));
    expect(await screen.findByText("即将改动的配置文件")).toBeVisible();
    expect(ports.providers.previewCloneModelConfig).toHaveBeenCalledWith(
      expect.objectContaining({
        sourceTarget: "claude",
        destinationTargets: ["workbuddy", "grokbuild"],
      }),
    );

    expect(screen.getByRole("button", { name: "确认克隆写入" })).toBeDisabled();
    await user.click(
      screen.getByRole("checkbox", {
        name: /我已知晓上述字段转换、丢弃与覆盖范围/,
      }),
    );
    await user.click(screen.getByRole("button", { name: "确认克隆写入" }));
    expect(await screen.findByText("已验证恢复原配置")).toBeVisible();
    expect(screen.getByText("已写回（读回一致）")).toBeVisible();
    expect(document.body.textContent).not.toContain("已生效");
    expect(document.body.textContent).not.toContain("已写入并生效");
    expect(document.body.textContent).not.toContain("RAW-CLONE-LEAK");

    // Clicking retry MUST ONLY re-preview the failed target, MUST NOT apply immediately,
    // MUST clear prior confirmation, and MUST display preview changes.
    await user.click(
      screen.getByRole("button", { name: "重新预览失败项 (1)" }),
    );
    expect(await screen.findByText("即将改动的配置文件")).toBeVisible();
    expect(ports.providers.previewCloneModelConfig).toHaveBeenCalledTimes(2);
    expect(
      vi.mocked(ports.providers.previewCloneModelConfig).mock.calls[1][0]
        .destinationTargets,
    ).toEqual(["workbuddy"]);
    expect(ports.providers.applyCloneModelConfig).toHaveBeenCalledTimes(1);

    // Prior confirmation cleared; preview excludes already-succeeded Grok Build; shows URL change
    const previewRegion = screen.getByRole("region", { name: "克隆预览" });
    expect(previewRegion).toHaveTextContent("WorkBuddy");
    expect(previewRegion).not.toHaveTextContent("Grok Build");
    expect(document.body.textContent).toContain("https://api.deepseek.com/v2");
    expect(document.body.textContent).toMatch(/上次预览|变化/);
    expect(screen.getByRole("button", { name: "确认克隆写入" })).toBeDisabled();

    // Only after explicit re-confirmation may apply run for failed target only
    await user.click(
      screen.getByRole("checkbox", {
        name: /我已知晓上述字段转换、丢弃与覆盖范围/,
      }),
    );
    await user.click(screen.getByRole("button", { name: "确认克隆写入" }));
    await waitFor(() =>
      expect(ports.providers.applyCloneModelConfig).toHaveBeenCalledTimes(2),
    );
    expect(
      vi.mocked(ports.providers.applyCloneModelConfig).mock.calls[0]?.[1],
    ).toBe("11111111-1111-4111-8111-111111111101");
    expect(
      vi.mocked(ports.providers.applyCloneModelConfig).mock.calls[1][0]
        .destinationTargets,
    ).toEqual(["workbuddy"]);
    expect(
      vi.mocked(ports.providers.applyCloneModelConfig).mock.calls[1]?.[1],
    ).toBe("11111111-1111-4111-8111-111111111102");
  });

  it("pre-selects same-host targets for API key rotation, trims new key, applies, and distinguishes readback from software adoption", async () => {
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
          receipt: {
            targetId: target,
            stage: "Readback" as const,
            reason: "confirmed",
            outcome: "confirmed" as const,
            beforeRevision: "unversioned",
          },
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
    expect(await screen.findAllByText("已写回（读回一致）")).toHaveLength(2);
    expect(document.body.textContent).not.toContain("已生效");
    expect(document.body.textContent).not.toContain("已写入并生效");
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

  it("requires re-preview and explicit confirmation for failed rotate targets only, and blocks blind retry on unknown receipts", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.providers.getModelHealthOverview = vi.fn(async () =>
      createSampleOverview(),
    );
    let rotatePreviewCalls = 0;
    ports.providers.previewApiKeyRotation = vi.fn(
      async (req: ApiKeyRotationPreviewRequest) => {
        rotatePreviewCalls += 1;
        return {
          items: req.targets.map((target) => ({
            target,
            paths: [`~/.config/${target}/config`],
            baseUrl: "https://api.deepseek.com/v1",
            modelId:
              rotatePreviewCalls >= 2 ? "deepseek-chat-v2" : "deepseek-chat",
            ready: true,
          })),
        };
      },
    );
    ports.providers.applyApiKeyRotation = vi
      .fn()
      .mockResolvedValueOnce({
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
          {
            target: "codex" as const,
            status: "failed" as const,
            message: "RAW-ROTATE-ERR",
            paths: ["~/.codex/config.toml"],
            receipt: {
              targetId: "codex",
              stage: "Write" as const,
              reason: "write_failed",
              outcome: "rollback_verified" as const,
              beforeRevision: "unversioned",
            },
          },
          {
            target: "omp" as const,
            status: "failed" as const,
            message: "RAW-UNKNOWN-ERR",
            paths: ["~/.omp/agent/models.yml"],
            receipt: {
              targetId: "omp",
              stage: "Readback" as const,
              reason: "readback_failed",
              outcome: "unknown" as const,
              beforeRevision: "unversioned",
            },
          },
        ],
      })
      .mockResolvedValueOnce({
        outcomes: [
          {
            target: "codex" as const,
            status: "applied" as const,
            message: "ok",
            paths: ["~/.codex/config.toml"],
            receipt: {
              targetId: "codex",
              stage: "Readback" as const,
              reason: "confirmed",
              outcome: "confirmed" as const,
              beforeRevision: "unversioned",
            },
          },
        ],
      });

    renderDialog(ports);
    const claudeRow = await screen.findByTestId("health-row-claude");
    await user.click(
      within(claudeRow).getByRole("button", { name: "轮换 Key" }),
    );
    await user.click(screen.getByRole("checkbox", { name: "Oh My Pi (omp)" }));
    await user.type(
      screen.getByPlaceholderText("粘贴新的 API Key"),
      "sk-rotate-safe-123",
    );
    await user.click(screen.getByRole("button", { name: "预览轮换范围" }));
    await screen.findByText("即将更新密钥的配置文件");
    await user.click(screen.getByRole("button", { name: "确认一键轮换" }));

    expect(await screen.findByText("已验证恢复原配置")).toBeVisible();
    expect(screen.getByText("结果待确认")).toBeVisible();
    expect(document.body.textContent).not.toContain("RAW-ROTATE-ERR");
    expect(document.body.textContent).not.toContain("RAW-UNKNOWN-ERR");

    // Only codex (rollback_verified) is retryable; claude (confirmed) and omp (unknown) MUST NOT be included.
    await user.click(
      screen.getByRole("button", { name: "重新预览失败项 (1)" }),
    );
    expect(await screen.findByText("即将更新密钥的配置文件")).toBeVisible();
    expect(ports.providers.previewApiKeyRotation).toHaveBeenCalledTimes(2);
    expect(
      vi.mocked(ports.providers.previewApiKeyRotation).mock.calls[1][0].targets,
    ).toEqual(["codex"]);
    expect(ports.providers.applyApiKeyRotation).toHaveBeenCalledTimes(1);

    // Changed modelId in retry preview requires explicit confirmation before applying
    expect(document.body.textContent).toContain("deepseek-chat-v2");
    const confirmRotateBtn = screen.getByRole("button", {
      name: "确认一键轮换",
    });
    expect(confirmRotateBtn).toBeDisabled();
    await user.click(
      screen.getByRole("checkbox", {
        name: /我已知晓上述预览变化/,
      }),
    );
    expect(confirmRotateBtn).toBeEnabled();
    await user.click(confirmRotateBtn);

    await waitFor(() =>
      expect(ports.providers.applyApiKeyRotation).toHaveBeenCalledTimes(2),
    );
    expect(
      vi.mocked(ports.providers.applyApiKeyRotation).mock.calls[1][0].targets,
    ).toEqual(["codex"]);
  });

  it("never offers retry when all failed outcomes have unknown or missing receipts", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    stubAllInstalledReadiness(ports);
    ports.providers.getModelHealthOverview = vi.fn(async () =>
      createSampleOverview(),
    );
    ports.providers.previewCloneModelConfig = vi.fn(
      async (req: CloneModelConfigRequest) => ({
        previewId: "22222222-2222-4222-8222-222222222201",
        items: req.destinationTargets.map((target) => ({
          target,
          paths: [`~/.config/${target}/config`],
          baseUrl: "https://api.deepseek.com/v1",
          modelId: "deepseek-chat",
          ready: true,
        })),
      }),
    );
    ports.providers.applyCloneModelConfig = vi.fn(async () => ({
      outcomes: [
        {
          target: "workbuddy" as const,
          status: "failed" as const,
          message: "raw unknown",
          paths: ["~/.workbuddy/models.json"],
          receipt: {
            targetId: "workbuddy",
            stage: "Readback" as const,
            reason: "readback_failed",
            outcome: "unknown" as const,
            beforeRevision: "unversioned",
          },
        },
        {
          target: "grokbuild" as const,
          status: "failed" as const,
          message: "missing receipt",
          paths: ["~/.grok/config.toml"],
        },
      ],
    }));

    renderDialog(ports);
    const claudeRow = await screen.findByTestId("health-row-claude");
    await user.click(
      within(claudeRow).getByRole("button", { name: "克隆到其他端" }),
    );
    await selectCloneTargets(user, ["WorkBuddy", "Grok Build"]);
    await user.click(screen.getByRole("button", { name: "预览克隆范围" }));
    await screen.findByText("即将改动的配置文件");
    await user.click(
      screen.getByRole("checkbox", {
        name: /我已知晓上述字段转换、丢弃与覆盖范围/,
      }),
    );
    await user.click(screen.getByRole("button", { name: "确认克隆写入" }));

    expect(await screen.findAllByText("结果待确认")).toHaveLength(2);
    expect(
      screen.queryByRole("button", { name: /重试失败项|重新预览失败项/ }),
    ).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "重新检查" })).toBeVisible();
  });

  it("invalidates stale confirmations across target, source, and overview/preview changes, and discards late preview responses", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    stubAllInstalledReadiness(ports);
    let overviewTick = 0;
    ports.providers.getModelHealthOverview = vi.fn(async () => {
      overviewTick += 1;
      const base = createSampleOverview();
      if (overviewTick >= 2) {
        base.targets = base.targets.map((item) =>
          item.target === "claude"
            ? { ...item, modelId: "deepseek-chat-drifted" }
            : item,
        );
      }
      return base;
    });

    let resolveLateClonePreview!: (value: BatchProviderPreviewResult) => void;
    let clonePreviewCall = 0;
    ports.providers.previewCloneModelConfig = vi.fn(
      (req: CloneModelConfigRequest) => {
        clonePreviewCall += 1;
        if (clonePreviewCall === 1) {
          return new Promise<BatchProviderPreviewResult>((resolve) => {
            resolveLateClonePreview = resolve;
          });
        }
        return Promise.resolve({
          previewId: `33333333-3333-4333-8333-33333333330${clonePreviewCall}`,
          items: req.destinationTargets.map((target) => ({
            target,
            paths: [`~/.config/${target}/config`],
            baseUrl: "https://api.deepseek.com/v1",
            modelId: req.modelIdOverride || "deepseek-chat",
            ready: true,
          })),
        });
      },
    );
    ports.providers.applyCloneModelConfig = vi.fn(
      async (req: CloneModelConfigRequest) => ({
        outcomes: req.destinationTargets.map((target) => ({
          target,
          status: "applied" as const,
          message: "ok",
          paths: [`~/.config/${target}/config`],
          receipt: {
            targetId: target,
            stage: "Readback" as const,
            reason: "confirmed",
            outcome: "confirmed" as const,
            beforeRevision: "unversioned",
          },
        })),
      }),
    );

    const { getQueryClient } = renderDialog(ports);

    const claudeRow = await screen.findByTestId("health-row-claude");
    await user.click(
      within(claudeRow).getByRole("button", { name: "克隆到其他端" }),
    );
    await selectCloneTargets(user, ["WorkBuddy", "Grok Build"]);

    // Preview #1 stays pending (slow response for ["workbuddy", "grokbuild"])
    await user.click(screen.getByRole("button", { name: "预览克隆范围" }));
    expect(ports.providers.previewCloneModelConfig).toHaveBeenCalledTimes(1);

    // User changes target & model override while Preview #1 is still in flight -> starts Preview #2
    await user.click(screen.getByRole("checkbox", { name: "Grok Build" }));
    await user.type(
      screen.getByPlaceholderText("deepseek-chat"),
      "override-model-v2",
    );
    await user.click(screen.getByRole("button", { name: "预览克隆范围" }));
    expect(await screen.findByText("即将改动的配置文件")).toBeVisible();
    expect(screen.getByRole("region", { name: "克隆预览" })).toHaveTextContent(
      "override-model-v2",
    );

    // User confirms Preview #2
    await user.click(
      screen.getByRole("checkbox", {
        name: /我已知晓上述字段转换、丢弃与覆盖范围/,
      }),
    );
    expect(screen.getByRole("button", { name: "确认克隆写入" })).toBeEnabled();

    // Late Preview #1 arrives -> MUST be discarded and MUST NOT replace Preview #2
    await act(async () => {
      resolveLateClonePreview({
        previewId: "33333333-3333-4333-8333-333333333301",
        items: [
          {
            target: "workbuddy",
            paths: ["~/.workbuddy/models.json"],
            baseUrl: "https://stale.example/v1",
            modelId: "stale-model-v1",
            ready: true,
          },
          {
            target: "grokbuild",
            paths: ["~/.grok/config.toml"],
            baseUrl: "https://stale.example/v1",
            modelId: "stale-model-v1",
            ready: true,
          },
        ],
      });
    });

    const previewRegion = screen.getByRole("region", { name: "克隆预览" });
    expect(previewRegion).toHaveTextContent("override-model-v2");
    expect(previewRegion).not.toHaveTextContent("stale-model-v1");
    expect(previewRegion).not.toHaveTextContent("Grok Build");

    // Switching source invalidates confirmation
    await user.click(screen.getByRole("button", { name: "返回总览" }));
    const ompRow = await screen.findByTestId("health-row-omp");
    await user.click(
      within(ompRow).getByRole("button", { name: "克隆到其他端" }),
    );
    expect(
      screen.queryByRole("button", { name: "确认克隆写入" }),
    ).not.toBeInTheDocument();

    // Rotate preview MUST ALSO invalidate when overview drifts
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
    await user.click(screen.getByRole("tab", { name: "Key 轮换" }));
    await user.type(
      screen.getByPlaceholderText("粘贴新的 API Key"),
      "sk-drift-test-123",
    );
    await user.click(screen.getByRole("button", { name: "预览轮换范围" }));
    expect(await screen.findByText("即将更新密钥的配置文件")).toBeVisible();
    expect(screen.getByRole("button", { name: "确认一键轮换" })).toBeEnabled();

    await act(async () => {
      await getQueryClient().refetchQueries();
    });
    await waitFor(() =>
      expect(
        screen.queryByRole("button", { name: "确认一键轮换" }),
      ).not.toBeInTheDocument(),
    );
    expect(screen.getByText(/版本漂移|配置状态已变化/)).toBeVisible();
  });

  it("rejects unexpected extra targets in retry preview, discards in-flight preview on overview drift, and blocks retry on contradictory receipts", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    stubAllInstalledReadiness(ports);
    let overviewRev = 1;
    ports.providers.getModelHealthOverview = vi.fn(async () => {
      const base = createSampleOverview();
      if (overviewRev >= 2) {
        base.targets = base.targets.map((item) =>
          item.target === "claude"
            ? { ...item, modelId: "deepseek-v4-live" }
            : item,
        );
      }
      return base;
    });

    let resolveInFlightPreview!: (value: BatchProviderPreviewResult) => void;
    let previewCall = 0;
    ports.providers.previewCloneModelConfig = vi.fn(
      (req: CloneModelConfigRequest): Promise<BatchProviderPreviewResult> => {
        previewCall += 1;
        if (previewCall === 1) {
          return new Promise<BatchProviderPreviewResult>((resolve) => {
            resolveInFlightPreview = resolve;
          });
        }
        if (previewCall === 3) {
          // Simulate backend returning extra unexpected target ("grokbuild") during workbuddy-only retry
          return Promise.resolve({
            previewId: "44444444-4444-4444-8444-444444444403",
            items: [
              {
                target: "workbuddy" as const,
                paths: ["~/.workbuddy/models.json"],
                baseUrl: "https://api.deepseek.com/v1",
                modelId: "deepseek-v4-live",
                ready: true,
              },
              {
                target: "grokbuild" as const,
                paths: ["~/.grok/config.toml"],
                baseUrl: "https://api.deepseek.com/v1",
                modelId: "deepseek-v4-live",
                ready: true,
              },
            ],
          });
        }
        return Promise.resolve({
          previewId: `44444444-4444-4444-8444-44444444440${previewCall}`,
          items: req.destinationTargets.map((target) => ({
            target,
            paths: [`~/.config/${target}/config`],
            baseUrl: "https://api.deepseek.com/v1",
            modelId: "deepseek-v4-live",
            ready: true,
          })),
        });
      },
    );

    ports.providers.applyCloneModelConfig = vi.fn(async () => ({
      outcomes: [
        {
          target: "workbuddy" as const,
          status: "failed" as const,
          message: "write failed",
          paths: ["~/.workbuddy/models.json"],
          receipt: {
            targetId: "workbuddy",
            stage: "Write" as const,
            reason: "write_failed",
            outcome: "rollback_verified" as const,
            beforeRevision: "unversioned",
          },
        },
        {
          // Contradictory: status says applied, receipt says unknown -> MUST block retry
          target: "grokbuild" as const,
          status: "applied" as const,
          message: "contradictory",
          paths: ["~/.grok/config.toml"],
          receipt: {
            targetId: "grokbuild",
            stage: "Readback" as const,
            reason: "readback_failed",
            outcome: "unknown" as const,
            beforeRevision: "unversioned",
          },
        },
      ],
    }));

    const { getQueryClient } = renderDialog(ports);
    const claudeRow = await screen.findByTestId("health-row-claude");
    await user.click(
      within(claudeRow).getByRole("button", { name: "克隆到其他端" }),
    );
    await selectCloneTargets(user, ["WorkBuddy", "Grok Build"]);

    // 1. Overview refetches while Preview #1 is in flight -> Preview #1 MUST be discarded on arrival
    await user.click(screen.getByRole("button", { name: "预览克隆范围" }));
    overviewRev = 2;
    await act(async () => {
      await getQueryClient().refetchQueries();
    });
    await waitFor(() =>
      expect(
        screen.getByPlaceholderText("deepseek-v4-live"),
      ).toBeInTheDocument(),
    );
    await act(async () => {
      resolveInFlightPreview({
        previewId: "44444444-4444-4444-8444-444444444401",
        items: [
          {
            target: "workbuddy",
            paths: ["~/.workbuddy/models.json"],
            baseUrl: "https://api.deepseek.com/v1",
            modelId: "deepseek-chat",
            ready: true,
          },
          {
            target: "grokbuild",
            paths: ["~/.grok/config.toml"],
            baseUrl: "https://api.deepseek.com/v1",
            modelId: "deepseek-chat",
            ready: true,
          },
        ],
      });
    });
    expect(
      screen.queryByRole("button", { name: "确认克隆写入" }),
    ).not.toBeInTheDocument();
    expect(screen.getByText(/预览期间发生变化/)).toBeVisible();

    // 2. Preview #2 succeeds, apply returns workbuddy=rollback_verified + grokbuild=contradictory(unknown)
    await user.click(screen.getByRole("button", { name: "预览克隆范围" }));
    await screen.findByText("即将改动的配置文件");
    await user.click(
      screen.getByRole("checkbox", {
        name: /我已知晓上述字段转换、丢弃与覆盖范围/,
      }),
    );
    await user.click(screen.getByRole("button", { name: "确认克隆写入" }));
    expect(await screen.findByText("已验证恢复原配置")).toBeVisible();
    expect(screen.getByText("结果待确认")).toBeVisible();

    // 3. Only workbuddy is retryable; Preview #3 injects extra grokbuild -> MUST be rejected!
    await user.click(
      screen.getByRole("button", { name: "重新预览失败项 (1)" }),
    );
    expect(
      await screen.findByText(/克隆预览返回的目标与所选范围不一致/),
    ).toBeVisible();
    expect(
      screen.queryByRole("button", { name: "确认克隆写入" }),
    ).not.toBeInTheDocument();
  });

  it("reports only known saved Codex header failures and hides other probe errors", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    stubAllInstalledReadiness(ports);
    ports.providers.getModelHealthOverview = vi.fn(async () =>
      createSampleOverview(),
    );
    ports.providers.probeSavedModel = vi
      .fn()
      .mockRejectedValueOnce("environment_missing")
      .mockRejectedValueOnce({
        code: "credential_missing",
        rowId: "hdr_fixture",
      })
      .mockRejectedValueOnce({ code: "unrecognized_fixture" })
      .mockRejectedValueOnce("unknown")
      .mockRejectedValueOnce("environment_missing");
    renderDialog(ports);
    const row = within(await screen.findByTestId("health-row-codex"));
    for (const text of [
      "环境变量未定义",
      "关联凭据缺失",
      "测速请求失败",
      "测速请求失败",
    ]) {
      await user.click(row.getByRole("button", { name: "测速" }));
      expect(await row.findByText(text)).toBeVisible();
    }
    const claude = within(screen.getByTestId("health-row-claude"));
    await user.click(claude.getByRole("button", { name: "测速" }));
    expect(await claude.findByText("测速请求失败")).toBeVisible();
    expect(ports.providers.probeSavedModel).toHaveBeenCalledTimes(5);
    expect(document.body.textContent).not.toMatch(
      /hdr_fixture|unrecognized_fixture|environment_missing|无法确认本次保存结果/,
    );
  });

  it("never exposes raw exception text or secret tokens in probe failures or preview warnings", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    stubAllInstalledReadiness(ports);
    ports.providers.getModelHealthOverview = vi.fn(async () =>
      createSampleOverview(),
    );
    ports.providers.probeSavedModel = vi.fn(async () => {
      throw new Error("RAW_ERR_LEAK Bearer sk-topsecret1234567890");
    });
    ports.providers.previewCloneModelConfig = vi.fn(
      async (req: CloneModelConfigRequest) => ({
        previewId: "55555555-5555-4555-8555-555555555501",
        items: req.destinationTargets.map((target) => ({
          target,
          paths: [`~/.config/${target}/config`],
          baseUrl: "https://api.deepseek.com/v1",
          modelId: "deepseek-chat",
          ready: true,
          warning: "Error: invalid auth sk-previewsecret9876543210",
        })),
      }),
    );

    renderDialog(ports);
    const claudeRow = await screen.findByTestId("health-row-claude");
    await user.click(within(claudeRow).getByRole("button", { name: "测速" }));
    expect(await within(claudeRow).findByText("测速请求失败")).toBeVisible();
    expect(document.body.textContent).not.toContain("RAW_ERR_LEAK");
    expect(document.body.textContent).not.toContain("sk-topsecret1234567890");

    await user.click(
      within(claudeRow).getByRole("button", { name: "克隆到其他端" }),
    );
    await selectCloneTargets(user, ["WorkBuddy"]);
    await user.click(screen.getByRole("button", { name: "预览克隆范围" }));
    expect(await screen.findByText("即将改动的配置文件")).toBeVisible();
    expect(document.body.textContent).not.toContain(
      "sk-previewsecret9876543210",
    );
  });

  it("blocks clone write when preview has custom header blockers or rows, shows source/target review without raw enums or secrets, and keeps empty headers unchanged", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    stubAllInstalledReadiness(ports);
    ports.providers.getModelHealthOverview = vi.fn(async () =>
      createSampleOverview(),
    );
    let previewCall = 0;
    ports.providers.previewCloneModelConfig = vi.fn(
      async (req: CloneModelConfigRequest) => {
        previewCall += 1;
        if (previewCall === 1) {
          return {
            previewId: "66666666-6666-4666-8666-666666666601",
            items: req.destinationTargets.map((target) => ({
              target,
              paths: [`~/.config/${target}/config`],
              baseUrl: "https://api.deepseek.com/v1",
              modelId: "deepseek-chat",
              ready: false,
              headers: {
                hasCustomHeaders: true,
                hasManagedTargetHeaders: false,
                blocker: "unsupported_client" as const,
                rows: [
                  {
                    side: "source" as const,
                    name: "x-gateway-tenant",
                    kind: "literal" as const,
                    sensitive: false,
                    action: "unsupported" as const,
                  },
                  {
                    side: "source" as const,
                    name: "x-redacted",
                    kind: "credential" as const,
                    sensitive: true,
                    action: "unsupported" as const,
                  },
                ],
              },
            })),
          };
        }
        if (previewCall === 2) {
          // Blocker with 0 rows (e.g. storage read failure) MUST ALSO block write and never leak raw "storage"
          return {
            previewId: "66666666-6666-4666-8666-666666666602",
            items: req.destinationTargets.map((target) => ({
              target,
              paths: [`~/.config/${target}/config`],
              baseUrl: "https://api.deepseek.com/v1",
              modelId: "deepseek-chat",
              ready: false,
              headers: {
                hasCustomHeaders: false,
                hasManagedTargetHeaders: false,
                blocker: "storage" as const,
                rows: [],
              },
            })),
          };
        }
        return {
          previewId: "66666666-6666-4666-8666-666666666603",
          items: req.destinationTargets.map((target) => ({
            target,
            paths: [`~/.config/${target}/config`],
            baseUrl: "https://api.deepseek.com/v1",
            modelId: "deepseek-chat",
            ready: true,
            headers: {
              hasCustomHeaders: false,
              hasManagedTargetHeaders: false,
              rows: [],
            },
          })),
        };
      },
    );
    ports.providers.applyCloneModelConfig = vi.fn();

    renderDialog(ports);
    const codexRow = await screen.findByTestId("health-row-codex");
    await user.click(
      within(codexRow).getByRole("button", { name: "克隆到其他端" }),
    );
    await selectCloneTargets(user, ["WorkBuddy"]);
    await user.click(screen.getByRole("button", { name: "预览克隆范围" }));

    const headerSection = await screen.findByRole("region", {
      name: "自定义请求头安全核对",
    });
    expect(screen.getByRole("button", { name: "确认克隆写入" })).toBeDisabled();
    expect(ports.providers.applyCloneModelConfig).not.toHaveBeenCalled();

    expect(headerSection).toHaveTextContent("x-gateway-tenant");
    expect(headerSection).toHaveTextContent("已脱敏请求头");
    expect(headerSection).toHaveTextContent(/Codex/);
    expect(headerSection).toHaveTextContent(/不支持/);
    expect(headerSection).toHaveTextContent(/静默/);
    expect(headerSection).toHaveTextContent(/下一步|取消勾选|单独核对/);

    const bodyText = document.body.textContent ?? "";
    for (const rawEnum of [
      "unsupported_client",
      "external_conflict",
      "requires_plan",
      "credential",
      "x-redacted",
    ]) {
      expect(bodyText).not.toContain(rawEnum);
    }

    // Returning to edit via keyboard works cleanly; blocker with 0 rows also blocks without raw enum; clean empty headers keep existing visuals
    vi.stubGlobal("PointerEvent", MouseEvent);
    try {
      const backBtn = screen.getByRole("button", { name: "返回修改" });
      backBtn.focus();
      await user.keyboard("{Enter}");
    } finally {
      vi.unstubAllGlobals();
    }

    await user.click(screen.getByRole("button", { name: "预览克隆范围" }));
    const storageHeaderSection = await screen.findByRole("region", {
      name: "自定义请求头安全核对",
    });
    expect(screen.getByRole("button", { name: "确认克隆写入" })).toBeDisabled();
    expect(storageHeaderSection).toHaveTextContent(/无法读取现有请求头配置/);
    expect(document.body.textContent ?? "").not.toContain("storage");

    await user.click(screen.getByRole("button", { name: "返回修改" }));
    await user.click(screen.getByRole("button", { name: "预览克隆范围" }));
    expect(
      await screen.findByRole("region", { name: "克隆预览" }),
    ).toBeVisible();
    expect(
      screen.queryByRole("region", { name: "自定义请求头安全核对" }),
    ).not.toBeInTheDocument();
  });

  it("enforces clone previewId across missing id, expired preview, duplicate submit, and late response without reusing or auto-resending", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    stubAllInstalledReadiness(ports);
    ports.providers.getModelHealthOverview = vi.fn(async () =>
      createSampleOverview(),
    );

    let previewStep = 0;
    let resolveLatePreview!: (value: BatchProviderPreviewResult) => void;
    ports.providers.previewCloneModelConfig = vi.fn(
      (req: CloneModelConfigRequest) => {
        previewStep += 1;
        // 1: Missing previewId -> MUST reject and never allow apply
        if (previewStep === 1) {
          return Promise.resolve({
            items: req.destinationTargets.map((target) => ({
              target,
              paths: [`~/.config/${target}/config`],
              baseUrl: "https://api.deepseek.com/v1",
              modelId: "deepseek-chat",
              ready: true,
            })),
          });
        }
        // 2: Valid previewId that will expire on apply
        if (previewStep === 2) {
          return Promise.resolve({
            previewId: "77777777-7777-4777-8777-777777777702",
            items: req.destinationTargets.map((target) => ({
              target,
              paths: [`~/.config/${target}/config`],
              baseUrl: "https://api.deepseek.com/v1",
              modelId: "deepseek-chat",
              ready: true,
            })),
          });
        }
        // 3: Slow preview that arrives late
        if (previewStep === 3) {
          return new Promise<BatchProviderPreviewResult>((resolve) => {
            resolveLatePreview = resolve;
          });
        }
        // 4: Fresh preview after user edits target while #3 is in flight
        return Promise.resolve({
          previewId: "77777777-7777-4777-8777-777777777704",
          items: req.destinationTargets.map((target) => ({
            target,
            paths: [`~/.config/${target}/config`],
            baseUrl: "https://api.deepseek.com/v1",
            modelId: "deepseek-chat",
            ready: true,
          })),
        });
      },
    );

    let resolveSecondApply!: (value: BatchProviderApplyResult) => void;
    let applyStep = 0;
    ports.providers.applyCloneModelConfig = vi.fn(() => {
      applyStep += 1;
      if (applyStep === 1) {
        return Promise.reject({ code: "preview_expired" });
      }
      return new Promise<BatchProviderApplyResult>((resolve) => {
        resolveSecondApply = resolve;
      });
    });

    renderDialog(ports);
    const claudeRow = await screen.findByTestId("health-row-claude");
    await user.click(
      within(claudeRow).getByRole("button", { name: "克隆到其他端" }),
    );
    await selectCloneTargets(user, ["WorkBuddy"]);

    // Step 1: Missing previewId -> error shown, confirm button absent, no auto-resend
    await user.click(screen.getByRole("button", { name: "预览克隆范围" }));
    expect(await screen.findByText(/预览标识缺失或无效/)).toBeVisible();
    expect(
      screen.queryByRole("button", { name: "确认克隆写入" }),
    ).not.toBeInTheDocument();
    expect(ports.providers.previewCloneModelConfig).toHaveBeenCalledTimes(1);
    expect(ports.providers.applyCloneModelConfig).not.toHaveBeenCalled();

    // Step 2: Valid preview -> confirm -> apply fails with preview_expired -> NO auto-repreview, NO auto-reapply, NO raw code
    await user.click(screen.getByRole("button", { name: "预览克隆范围" }));
    await screen.findByText("即将改动的配置文件");
    await user.click(
      screen.getByRole("checkbox", {
        name: /我已知晓上述字段转换、丢弃与覆盖范围/,
      }),
    );
    await user.click(screen.getByRole("button", { name: "确认克隆写入" }));

    expect(
      await screen.findByText(/预览已过期或配置已变化，本次未写入/),
    ).toBeVisible();
    expect(document.body.textContent).not.toContain("preview_expired");
    expect(ports.providers.previewCloneModelConfig).toHaveBeenCalledTimes(2);
    expect(ports.providers.applyCloneModelConfig).toHaveBeenCalledTimes(1);
    expect(
      vi.mocked(ports.providers.applyCloneModelConfig).mock.calls[0]?.[1],
    ).toBe("77777777-7777-4777-8777-777777777702");
    expect(
      screen.queryByRole("button", { name: "确认克隆写入" }),
    ).not.toBeInTheDocument();

    // Step 3 & 4: Start slow preview #3, change target, start preview #4, resolve late #3 -> MUST use #4 previewId and block duplicate apply
    await user.click(screen.getByRole("button", { name: "预览克隆范围" }));
    expect(ports.providers.previewCloneModelConfig).toHaveBeenCalledTimes(3);

    await user.click(screen.getByRole("checkbox", { name: "Grok Build" }));
    await user.click(screen.getByRole("button", { name: "预览克隆范围" }));
    await screen.findByText("即将改动的配置文件");
    expect(ports.providers.previewCloneModelConfig).toHaveBeenCalledTimes(4);

    await act(async () => {
      resolveLatePreview({
        previewId: "77777777-7777-4777-8777-777777777703",
        items: [
          {
            target: "workbuddy",
            paths: ["~/.workbuddy/models.json"],
            baseUrl: "https://late.example/v1",
            modelId: "late-model",
            ready: true,
          },
        ],
      });
    });

    // Must not auto-confirm
    const confirmBtn = screen.getByRole("button", { name: "确认克隆写入" });
    expect(confirmBtn).toBeDisabled();
    await user.click(
      screen.getByRole("checkbox", {
        name: /我已知晓上述字段转换、丢弃与覆盖范围/,
      }),
    );
    expect(confirmBtn).toBeEnabled();

    // Double-click / rapid duplicate apply MUST only call apply once with preview #4's previewId
    await user.dblClick(confirmBtn);
    expect(ports.providers.applyCloneModelConfig).toHaveBeenCalledTimes(2);
    expect(
      vi.mocked(ports.providers.applyCloneModelConfig).mock.calls[1]?.[1],
    ).toBe("77777777-7777-4777-8777-777777777704");

    await act(async () => {
      resolveSecondApply({
        outcomes: [
          {
            target: "workbuddy",
            status: "applied",
            message: "ok",
            paths: ["~/.workbuddy/models.json"],
            receipt: {
              targetId: "workbuddy",
              stage: "Readback",
              reason: "confirmed",
              outcome: "confirmed",
              beforeRevision: "unversioned",
            },
          },
          {
            target: "grokbuild",
            status: "applied",
            message: "ok",
            paths: ["~/.grok/config.toml"],
            receipt: {
              targetId: "grokbuild",
              stage: "Readback",
              reason: "confirmed",
              outcome: "confirmed",
              beforeRevision: "unversioned",
            },
          },
        ],
      });
    });

    expect(await screen.findAllByText("已写回（读回一致）")).toHaveLength(2);
    expect(
      screen.queryByRole("button", { name: "确认克隆写入" }),
    ).not.toBeInTheDocument();
  });

  it("handles preview_stale receipt and source switches without reusing previewId or auto-confirming", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    stubAllInstalledReadiness(ports);
    ports.providers.getModelHealthOverview = vi.fn(async () =>
      createSampleOverview(),
    );
    let previewSeq = 0;
    ports.providers.previewCloneModelConfig = vi.fn(
      async (req: CloneModelConfigRequest) => {
        previewSeq += 1;
        return {
          previewId: `88888888-8888-4888-8888-88888888880${previewSeq}`,
          items: req.destinationTargets.map((target) => ({
            target,
            paths: [`~/.config/${target}/config`],
            baseUrl: "https://api.deepseek.com/v1",
            modelId: "deepseek-chat",
            ready: true,
          })),
        };
      },
    );
    let applySeq = 0;
    ports.providers.applyCloneModelConfig = vi.fn(
      async (req: CloneModelConfigRequest) => {
        applySeq += 1;
        return {
          outcomes: req.destinationTargets.map((target) =>
            applySeq === 1
              ? {
                  target,
                  status: "failed" as const,
                  message: "preview_stale",
                  paths: [`~/.config/${target}/config`],
                  receipt: {
                    targetId: target,
                    stage: "Readback" as const,
                    reason: "preview_stale",
                    outcome: "not_written" as const,
                    beforeRevision: "unversioned",
                  },
                }
              : {
                  target,
                  status: "applied" as const,
                  message: "ok",
                  paths: [`~/.config/${target}/config`],
                  receipt: {
                    targetId: target,
                    stage: "Readback" as const,
                    reason: "confirmed",
                    outcome: "confirmed" as const,
                    beforeRevision: "unversioned",
                  },
                },
          ),
        };
      },
    );

    renderDialog(ports);
    const claudeRow = await screen.findByTestId("health-row-claude");
    await user.click(
      within(claudeRow).getByRole("button", { name: "克隆到其他端" }),
    );

    // 1. Preview from Claude (#1), then switch source to Codex -> preview #1 MUST be discarded
    await selectCloneTargets(user, ["WorkBuddy"]);
    await user.click(screen.getByRole("button", { name: "预览克隆范围" }));
    await screen.findByText("即将改动的配置文件");
    await user.click(screen.getByRole("button", { name: "返回总览" }));
    const codexRow = await screen.findByTestId("health-row-codex");
    await user.click(
      within(codexRow).getByRole("button", { name: "克隆到其他端" }),
    );
    expect(
      screen.queryByRole("button", { name: "确认克隆写入" }),
    ).not.toBeInTheDocument();

    // 2. Preview from Codex (#2) -> apply returns preview_stale -> NO auto-repreview, NO auto-apply
    await selectCloneTargets(user, ["WorkBuddy"]);
    await user.click(screen.getByRole("button", { name: "预览克隆范围" }));
    await screen.findByText("即将改动的配置文件");
    await user.click(
      screen.getByRole("checkbox", {
        name: /我已知晓上述字段转换、丢弃与覆盖范围/,
      }),
    );
    await user.click(screen.getByRole("button", { name: "确认克隆写入" }));
    expect(
      await screen.findByText(/配置或预览已变化，本次未写入/),
    ).toBeVisible();
    expect(ports.providers.previewCloneModelConfig).toHaveBeenCalledTimes(2);
    expect(ports.providers.applyCloneModelConfig).toHaveBeenCalledTimes(1);
    expect(
      vi.mocked(ports.providers.applyCloneModelConfig).mock.calls[0]?.[1],
    ).toBe("88888888-8888-4888-8888-888888888802");

    // 3. Manual click "重新预览 (1)" -> gets #3, requires fresh user confirmation, then sends #3 (never #2)
    await user.click(screen.getByRole("button", { name: "重新预览 (1)" }));
    await screen.findByText("即将改动的配置文件");
    expect(ports.providers.previewCloneModelConfig).toHaveBeenCalledTimes(3);
    expect(ports.providers.applyCloneModelConfig).toHaveBeenCalledTimes(1);
    expect(screen.getByRole("button", { name: "确认克隆写入" })).toBeDisabled();

    await user.click(
      screen.getByRole("checkbox", {
        name: /我已知晓上述字段转换、丢弃与覆盖范围/,
      }),
    );
    await user.click(screen.getByRole("button", { name: "确认克隆写入" }));
    await waitFor(() =>
      expect(ports.providers.applyCloneModelConfig).toHaveBeenCalledTimes(2),
    );
    expect(
      vi.mocked(ports.providers.applyCloneModelConfig).mock.calls[1]?.[1],
    ).toBe("88888888-8888-4888-8888-888888888803");
  });
});
