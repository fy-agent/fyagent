import {
  QueryClient,
  QueryClientProvider,
  useQueryClient,
} from "@tanstack/react-query";
import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { MemoryRouter } from "react-router-dom";
import { describe, expect, it, vi } from "vitest";

import {
  formatHealthOutcomeDisplay,
  isMcpUnsyncedReceiptReason,
} from "@/pages/models/ModelCloneReadiness";
import { ModelHealthDialog } from "@/pages/models/ModelHealthDialog";
import { describeBatchTargetOutcome } from "@/pages/models/writeReceipts";
import {
  AGENT_INSTALL_READINESS_CONTRACT_VERSION,
  type AgentInstallReadiness,
} from "@/shared/features/agent-install-readiness";
import type { AgentCatalogId } from "@/shared/features/directory";
import { FeatureProvider } from "@/shared/features/provider";
import { featureKeys } from "@/shared/features/queries";
import type {
  BatchProviderApplyResult,
  BatchProviderPreviewResult,
  CloneModelConfigRequest,
  ModelHealthOverview,
} from "@/shared/features/types";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";

// Exact warning sent by apply_codex_or_grok with TargetReceipt::confirmed.
const nativeMcpWarning =
  "模型已写入，工具服务尚未同步。请检查工具设置并重新同步。";

function makeReadiness(
  agentId: AgentCatalogId,
  overrides: Partial<AgentInstallReadiness> = {},
): AgentInstallReadiness {
  const isCli =
    agentId === "claude-code" || agentId === "omp" || agentId === "grokbuild";
  const installState = overrides.installState ?? "installed";
  return {
    contractVersion: AGENT_INSTALL_READINESS_CONTRACT_VERSION,
    agentId,
    reviewedAt: "2026-08-29",
    installState,
    configurationEligibility:
      overrides.configurationEligibility ??
      (installState === "installed"
        ? {
            state: "eligible",
            evidence: isCli ? "cli_runnable" : "installation_detected",
          }
        : { state: "not_detected", evidence: "none" }),
    inventoryState: installState === "installed" ? "single" : "not_observed",
    requiresTargetSelection: false,
    updateState: "up_to_date",
    releaseId: null,
    localVersion: installState === "installed" ? "1.0.0" : null,
    remoteVersion: null,
    authOwnership: agentId === "codex" ? "fyagent_managed" : "agent_owned",
    authState: "unknown",
    sourceKind:
      agentId === "codex"
        ? "codex_desktop"
        : isCli
          ? "cli_tooling"
          : "managed_desktop",
    allowedActions: [],
    reasonCodes: [],
    ...overrides,
  };
}

function createCodexCloneOverview(): ModelHealthOverview {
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
        statusNote: "尚未配置第三方模型",
      },
    ],
  };
}

function renderHealthDialog(
  ports: ReturnType<typeof createBrowserFeaturePorts>,
) {
  const outerClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  let innerClient: QueryClient | undefined;
  let setOpenRef: ((open: boolean) => void) | undefined;

  function Harness() {
    innerClient = useQueryClient();
    const [open, setOpen] = useState(true);
    setOpenRef = setOpen;
    return (
      <ModelHealthDialog
        open={open}
        onOpenChange={setOpen}
        onSaveAsTemplate={vi.fn()}
      />
    );
  }

  render(
    <MemoryRouter>
      <QueryClientProvider client={outerClient}>
        <FeatureProvider ports={ports}>
          <Harness />
        </FeatureProvider>
      </QueryClientProvider>
    </MemoryRouter>,
  );

  return {
    getQueryClient: () => innerClient ?? outerClient,
    setOpen: (next: boolean) => setOpenRef?.(next),
  };
}

describe("ModelHealthDialog clone install readiness & safe MCP receipt (#512)", () => {
  it("queries agentInstallReadiness, leaves workbuddy=not_installed unchecked and disabled with clear reason, keeps installed entries enabled without pre-checking, and only previews explicitly selected installed targets", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.providers.getModelHealthOverview = vi.fn(async () =>
      createCodexCloneOverview(),
    );
    ports.agentInstallReadiness.get = vi.fn(async (agentId) =>
      makeReadiness(agentId, {
        installState:
          agentId === "workbuddy" || agentId === "grokbuild"
            ? "not_installed"
            : "installed",
      }),
    );
    ports.providers.previewCloneModelConfig = vi.fn(
      async (req: CloneModelConfigRequest) => ({
        previewId: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaa01",
        items: req.destinationTargets.map((target) => ({
          target,
          paths: [`~/.config/${target}/config`],
          baseUrl: "https://api.deepseek.com/anthropic",
          modelId: "deepseek-chat",
          ready: true,
        })),
      }),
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

    renderHealthDialog(ports);

    const codexRow = await screen.findByTestId("health-row-codex");
    await user.click(
      within(codexRow).getByRole("button", { name: "克隆到其他端" }),
    );

    await waitFor(() =>
      expect(ports.agentInstallReadiness.get).toHaveBeenCalledWith("workbuddy"),
    );

    const claudeBox = screen.getByRole("checkbox", { name: "Claude Code" });
    const ompBox = screen.getByRole("checkbox", { name: "Oh My Pi (omp)" });
    const opencodeBox = screen.getByRole("checkbox", { name: "OpenCode" });
    const workbuddyBox = screen.getByRole("checkbox", { name: "WorkBuddy" });
    const grokBox = screen.getByRole("checkbox", { name: "Grok Build" });

    await waitFor(() => expect(claudeBox).toBeEnabled());

    // Uninstalled targets MUST NOT be pre-checked or operable, and MUST explain why.
    expect(workbuddyBox).not.toBeChecked();
    expect(workbuddyBox).toBeDisabled();
    expect(grokBox).not.toBeChecked();
    expect(grokBox).toBeDisabled();
    expect(screen.getAllByText("未安装").length).toBeGreaterThanOrEqual(2);
    expect(
      screen.getAllByText(/未检测到本机安装，不可写入/).length,
    ).toBeGreaterThanOrEqual(2);

    // Installed entries remain available but are NEVER auto-checked.
    expect(claudeBox).toBeEnabled();
    expect(claudeBox).not.toBeChecked();
    expect(ompBox).toBeEnabled();
    expect(ompBox).not.toBeChecked();
    expect(opencodeBox).toBeEnabled();
    expect(opencodeBox).not.toBeChecked();
    expect(screen.getAllByText("已安装可配置")).toHaveLength(3);

    // Preview button stays disabled until user explicitly selects at least one confirmed installed target.
    expect(screen.getByRole("button", { name: "预览克隆范围" })).toBeDisabled();
    expect(ports.providers.previewCloneModelConfig).not.toHaveBeenCalled();

    // User explicitly selects Claude Code -> preview and apply only include claude, never workbuddy.
    await user.click(claudeBox);
    const previewBtn = screen.getByRole("button", { name: "预览克隆范围" });
    expect(previewBtn).toBeEnabled();
    await user.click(previewBtn);

    expect(await screen.findByText("即将改动的配置文件")).toBeVisible();
    expect(ports.providers.previewCloneModelConfig).toHaveBeenCalledWith(
      expect.objectContaining({
        sourceTarget: "codex",
        destinationTargets: ["claude"],
      }),
    );
  });

  it("blocks every unconfirmed readiness state (checking, not_runnable, unavailable, unknown, not_configurable, probe error, agentId mismatch) and never auto-checks when late readiness resolves", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.providers.getModelHealthOverview = vi.fn(async () =>
      createCodexCloneOverview(),
    );

    let resolveLateClaude!: (value: AgentInstallReadiness) => void;
    ports.agentInstallReadiness.get = vi.fn((agentId) => {
      if (agentId === "claude-code") {
        return new Promise<AgentInstallReadiness>((resolve) => {
          resolveLateClaude = resolve;
        });
      }
      if (agentId === "workbuddy") {
        return Promise.resolve(
          makeReadiness("workbuddy", {
            installState: "installed_not_runnable",
          }),
        );
      }
      if (agentId === "opencode") {
        return Promise.resolve(
          makeReadiness("opencode", {
            installState: "installed",
            configurationEligibility: {
              state: "unavailable",
              evidence: "none",
            },
          }),
        );
      }
      if (agentId === "omp") {
        return Promise.resolve(
          makeReadiness("codex", { installState: "installed" }),
        );
      }
      if (agentId === "grokbuild") {
        return Promise.reject(new Error("RAW_READINESS_ERR_DO_NOT_SHOW"));
      }
      return Promise.resolve(
        makeReadiness(agentId, { installState: "installed" }),
      );
    });

    renderHealthDialog(ports);

    const codexRow = await screen.findByTestId("health-row-codex");
    await user.click(
      within(codexRow).getByRole("button", { name: "克隆到其他端" }),
    );

    const claudeBox = screen.getByRole("checkbox", { name: "Claude Code" });
    expect(claudeBox).toBeDisabled();
    expect(claudeBox).not.toBeChecked();
    expect(screen.getByText("检测中")).toBeVisible();

    await waitFor(() => expect(screen.getByText("未就绪")).toBeVisible());
    expect(screen.getByText("暂不可配置")).toBeVisible();
    expect(screen.getAllByText("状态未知").length).toBeGreaterThanOrEqual(2);
    expect(document.body.textContent).not.toContain(
      "RAW_READINESS_ERR_DO_NOT_SHOW",
    );

    for (const label of [
      "WorkBuddy",
      "Claude Code",
      "OpenCode",
      "Oh My Pi (omp)",
      "Grok Build",
    ]) {
      const box = screen.getByRole("checkbox", { name: label });
      expect(box).toBeDisabled();
      expect(box).not.toBeChecked();
    }
    expect(screen.getByRole("button", { name: "预览克隆范围" })).toBeDisabled();

    // Late readiness resolves as installed -> enables Claude Code but MUST NOT auto-check it.
    await act(async () => {
      resolveLateClaude(
        makeReadiness("claude-code", { installState: "installed" }),
      );
    });
    await waitFor(() => expect(claudeBox).toBeEnabled());
    expect(claudeBox).not.toBeChecked();
    expect(screen.getByRole("button", { name: "预览克隆范围" })).toBeDisabled();
  });

  it("drops selection and invalidates in-flight and confirmed preview tickets when readiness fails, and never restores selection or old ticket after late reinstall", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.providers.getModelHealthOverview = vi.fn(async () =>
      createCodexCloneOverview(),
    );
    ports.agentInstallReadiness.get = vi.fn(async (agentId) =>
      makeReadiness(agentId, { installState: "installed" }),
    );

    let resolveInFlightPreview!: (value: BatchProviderPreviewResult) => void;
    let previewCall = 0;
    ports.providers.previewCloneModelConfig = vi.fn(
      (req: CloneModelConfigRequest) => {
        previewCall += 1;
        if (previewCall === 1) {
          return new Promise<BatchProviderPreviewResult>((resolve) => {
            resolveInFlightPreview = resolve;
          });
        }
        if (previewCall === 2) {
          return Promise.resolve({
            previewId: "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbb02",
            items: req.destinationTargets.map((target) => ({
              target,
              paths: [`~/.config/${target}/config`],
              baseUrl: "https://api.deepseek.com/anthropic",
              modelId: "deepseek-chat",
              ready: true,
            })),
          });
        }
        // Attempt to replay invalidated ticket #2 after reinstall -> MUST be rejected!
        return Promise.resolve({
          previewId: "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbb02",
          items: req.destinationTargets.map((target) => ({
            target,
            paths: [`~/.config/${target}/config`],
            baseUrl: "https://api.deepseek.com/anthropic",
            modelId: "deepseek-chat",
            ready: true,
          })),
        });
      },
    );
    ports.providers.applyCloneModelConfig = vi.fn();

    const { getQueryClient } = renderHealthDialog(ports);
    const codexRow = await screen.findByTestId("health-row-codex");
    await user.click(
      within(codexRow).getByRole("button", { name: "克隆到其他端" }),
    );

    const claudeBox = screen.getByRole("checkbox", { name: "Claude Code" });
    await waitFor(() => expect(claudeBox).toBeEnabled());
    await user.click(claudeBox);
    await user.click(screen.getByRole("button", { name: "预览克隆范围" }));
    await waitFor(() =>
      expect(ports.providers.previewCloneModelConfig).toHaveBeenCalledTimes(1),
    );

    // 1. Readiness drops to not_installed while preview #1 is in flight -> unchecks & disables immediately.
    const claudeReadinessKey = featureKeys.agentInstallReadiness("claude-code");
    await act(async () => {
      getQueryClient().setQueryData(
        claudeReadinessKey,
        makeReadiness("claude-code", { installState: "not_installed" }),
      );
    });
    await waitFor(() => {
      expect(claudeBox).not.toBeChecked();
      expect(claudeBox).toBeDisabled();
    });

    // Late preview #1 resolves -> MUST be discarded.
    await act(async () => {
      resolveInFlightPreview({
        previewId: "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbb01",
        items: [
          {
            target: "claude",
            paths: ["~/.claude/settings.json"],
            baseUrl: "https://api.deepseek.com/anthropic",
            modelId: "deepseek-chat",
            ready: true,
          },
        ],
      });
    });
    expect(screen.queryByRole("button", { name: "确认克隆写入" })).toBeNull();

    // Late reinstall returns -> MUST NOT restore checkbox or old ticket #1.
    await act(async () => {
      getQueryClient().setQueryData(
        claudeReadinessKey,
        makeReadiness("claude-code", { installState: "installed" }),
      );
    });
    await waitFor(() => expect(claudeBox).toBeEnabled());
    expect(claudeBox).not.toBeChecked();
    expect(screen.queryByRole("button", { name: "确认克隆写入" })).toBeNull();

    // 2. User explicitly re-selects, previews (#2), and confirms -> readiness probe errors -> MUST drop selection & invalidate ticket #2.
    await user.click(claudeBox);
    await user.click(screen.getByRole("button", { name: "预览克隆范围" }));
    await screen.findByText("即将改动的配置文件");
    await user.click(
      screen.getByRole("checkbox", {
        name: /我已知晓上述字段转换、丢弃与覆盖范围/,
      }),
    );
    expect(screen.getByRole("button", { name: "确认克隆写入" })).toBeEnabled();

    ports.agentInstallReadiness.get = vi.fn(async (agentId) => {
      if (agentId === "claude-code") {
        throw new Error("readiness readback lost");
      }
      return makeReadiness(agentId, { installState: "installed" });
    });
    await act(async () => {
      await getQueryClient().refetchQueries({
        queryKey: claudeReadinessKey,
      });
    });

    await waitFor(() => {
      expect(claudeBox).not.toBeChecked();
      expect(claudeBox).toBeDisabled();
      expect(screen.queryByRole("button", { name: "确认克隆写入" })).toBeNull();
    });

    // Reinstall arrives -> still unchecked; re-selecting & re-previewing cannot reuse invalidated ticket #2.
    await act(async () => {
      getQueryClient().setQueryData(
        claudeReadinessKey,
        makeReadiness("claude-code", { installState: "installed" }),
      );
    });
    await waitFor(() => expect(claudeBox).toBeEnabled());
    expect(claudeBox).not.toBeChecked();

    await user.click(claudeBox);
    await user.click(screen.getByRole("button", { name: "预览克隆范围" }));
    expect(await screen.findByText(/预览标识缺失或无效/)).toBeVisible();
    expect(screen.queryByRole("button", { name: "确认克隆写入" })).toBeNull();
    expect(ports.providers.applyCloneModelConfig).not.toHaveBeenCalled();
  });

  it("clears selection on cancel/return-to-overview and close/reopen so restarting requires explicit selection and discards pre-cancel late previews", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.providers.getModelHealthOverview = vi.fn(async () =>
      createCodexCloneOverview(),
    );
    ports.agentInstallReadiness.get = vi.fn(async (agentId) =>
      makeReadiness(agentId, { installState: "installed" }),
    );

    let resolvePreCancelPreview!: (value: BatchProviderPreviewResult) => void;
    ports.providers.previewCloneModelConfig = vi.fn(
      () =>
        new Promise<BatchProviderPreviewResult>((resolve) => {
          resolvePreCancelPreview = resolve;
        }),
    );

    const { setOpen } = renderHealthDialog(ports);
    const codexRow = await screen.findByTestId("health-row-codex");
    await user.click(
      within(codexRow).getByRole("button", { name: "克隆到其他端" }),
    );

    const claudeBox = screen.getByRole("checkbox", { name: "Claude Code" });
    await waitFor(() => expect(claudeBox).toBeEnabled());
    await user.click(claudeBox);
    expect(claudeBox).toBeChecked();
    await user.click(screen.getByRole("button", { name: "预览克隆范围" }));
    expect(ports.providers.previewCloneModelConfig).toHaveBeenCalledTimes(1);

    // Cancel back to overview and start clone again -> MUST require explicit selection and discard old preview.
    await user.click(screen.getByRole("button", { name: "返回总览" }));
    await user.click(
      within(await screen.findByTestId("health-row-codex")).getByRole(
        "button",
        { name: "克隆到其他端" },
      ),
    );
    expect(
      screen.getByRole("checkbox", { name: "Claude Code" }),
    ).not.toBeChecked();
    expect(screen.getByRole("button", { name: "预览克隆范围" })).toBeDisabled();

    await act(async () => {
      resolvePreCancelPreview({
        previewId: "cccccccc-cccc-4ccc-8ccc-cccccccccc01",
        items: [
          {
            target: "claude",
            paths: ["~/.claude/settings.json"],
            baseUrl: "https://api.deepseek.com/anthropic",
            modelId: "deepseek-chat",
            ready: true,
          },
        ],
      });
    });
    expect(screen.queryByRole("button", { name: "确认克隆写入" })).toBeNull();

    // Select again, close dialog externally, reopen -> MUST start clean with explicit selection required.
    await user.click(screen.getByRole("checkbox", { name: "Claude Code" }));
    expect(screen.getByRole("checkbox", { name: "Claude Code" })).toBeChecked();
    await act(async () => {
      setOpen(false);
    });
    await act(async () => {
      setOpen(true);
    });
    await user.click(
      within(await screen.findByTestId("health-row-codex")).getByRole(
        "button",
        { name: "克隆到其他端" },
      ),
    );
    expect(
      screen.getByRole("checkbox", { name: "Claude Code" }),
    ).not.toBeChecked();
    expect(screen.getByRole("button", { name: "预览克隆范围" })).toBeDisabled();
  });

  it("never claims adoption after write and renders only static safe Chinese messages for synthetic MCP-unsynced receipts without leaking raw native text", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.providers.getModelHealthOverview = vi.fn(async () =>
      createCodexCloneOverview(),
    );
    ports.agentInstallReadiness.get = vi.fn(async (agentId) =>
      makeReadiness(agentId, { installState: "installed" }),
    );
    ports.providers.previewCloneModelConfig = vi.fn(
      async (req: CloneModelConfigRequest) => ({
        previewId: "dddddddd-dddd-4ddd-8ddd-dddddddddd01",
        items: req.destinationTargets.map((target) => ({
          target,
          paths: [`~/.config/${target}/config`],
          baseUrl: "https://api.deepseek.com/v1",
          modelId: "deepseek-chat",
          ready: true,
        })),
      }),
    );
    ports.providers.applyCloneModelConfig = vi.fn(
      async (): Promise<BatchProviderApplyResult> => ({
        outcomes: [
          {
            target: "claude",
            status: "applied",
            message:
              "RAW_NATIVE_MCP_SYNC_ERR /Users/alice/.claude.json EACCES Bearer sk-secret-leak-999",
            paths: ["~/.claude/settings.json"],
            receipt: {
              targetId: "claude",
              stage: "Readback",
              reason: "mcp_sync_failed",
              outcome: "confirmed",
              beforeRevision: "unversioned",
            },
          },
          {
            target: "grokbuild",
            status: "applied",
            message: nativeMcpWarning,
            paths: ["~/.grok/config.toml"],
            receipt: {
              targetId: "grokbuild",
              stage: "Readback",
              reason: "confirmed",
              outcome: "confirmed",
              beforeRevision: "unversioned",
            },
          },
          {
            target: "omp",
            status: "failed",
            message: "RAW_UNKNOWN_MCP_STACK panicked at mcp.rs:42",
            paths: ["~/.omp/agent/models.yml"],
            receipt: {
              targetId: "omp",
              stage: "Write",
              reason: "mcp_sync_failed",
              outcome: "unknown",
              beforeRevision: "unversioned",
            },
          },
          {
            target: "opencode",
            status: "applied",
            message:
              "已写入并立即采用 RAW_MESSAGE_MARKER mcp_sync_failed: internal detail",
            paths: ["~/.config/opencode/opencode.json"],
            receipt: {
              targetId: "opencode",
              stage: "Readback",
              reason: "confirmed",
              outcome: "confirmed",
              beforeRevision: "unversioned",
            },
          },
        ],
      }),
    );

    renderHealthDialog(ports);
    const codexRow = await screen.findByTestId("health-row-codex");
    await user.click(
      within(codexRow).getByRole("button", { name: "克隆到其他端" }),
    );

    for (const label of [
      "Claude Code",
      "Grok Build",
      "Oh My Pi (omp)",
      "OpenCode",
    ]) {
      const box = screen.getByRole("checkbox", { name: label });
      await waitFor(() => expect(box).toBeEnabled());
      await user.click(box);
    }

    await user.click(screen.getByRole("button", { name: "预览克隆范围" }));
    await screen.findByText("即将改动的配置文件");
    await user.click(
      screen.getByRole("checkbox", {
        name: /我已知晓上述字段转换、丢弃与覆盖范围/,
      }),
    );
    await user.click(screen.getByRole("button", { name: "确认克隆写入" }));

    const resultRegion = await screen.findByRole("region", {
      name: "克隆结果",
    });
    // A non-confirmation reason never establishes a successful readback.
    for (const label of ["已写回（MCP 未同步）", "结果待确认"]) {
      const badges = within(resultRegion).getAllByText(label);
      expect(badges).toHaveLength(2);
      for (const badge of badges) expect(badge).toBeVisible();
    }
    expect(resultRegion).not.toHaveTextContent(nativeMcpWarning);
    expect(resultRegion).toHaveTextContent(/MCP/);
    expect(resultRegion).toHaveTextContent(/尚不代表目标软件已真实采用/);

    const fullText = document.body.textContent ?? "";
    for (const forbidden of [
      "RAW_NATIVE_MCP_SYNC_ERR",
      "/Users/alice/.claude.json",
      "EACCES",
      "sk-secret-leak-999",
      "RAW_UNKNOWN_MCP_STACK",
      "panicked at mcp.rs:42",
      "RAW_MESSAGE_MARKER",
      "internal detail",
      "mcp_sync_failed",
      "已生效",
      "已写入并生效",
      "已写入并立即采用",
    ]) {
      expect(fullText).not.toContain(forbidden);
    }
  });

  it("removes retry action when a rollback_verified target loses install readiness and shows empty notice when zero destinations are installed", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.providers.getModelHealthOverview = vi.fn(async () =>
      createCodexCloneOverview(),
    );
    ports.agentInstallReadiness.get = vi.fn(async (agentId) =>
      makeReadiness(agentId, {
        installState: agentId === "claude-code" ? "installed" : "not_installed",
      }),
    );
    ports.providers.previewCloneModelConfig = vi.fn(
      async (req: CloneModelConfigRequest) => ({
        previewId: "eeeeeeee-eeee-4eee-8eee-eeeeeeeeee01",
        items: req.destinationTargets.map((target) => ({
          target,
          paths: [`~/.config/${target}/config`],
          baseUrl: "https://api.deepseek.com/anthropic",
          modelId: "deepseek-chat",
          ready: true,
        })),
      }),
    );
    ports.providers.applyCloneModelConfig = vi.fn(async () => ({
      outcomes: [
        {
          target: "claude" as const,
          status: "failed" as const,
          message: "RAW_RETRY_FAIL",
          paths: ["~/.claude/settings.json"],
          receipt: {
            targetId: "claude",
            stage: "Write" as const,
            reason: "write_failed",
            outcome: "rollback_verified" as const,
            beforeRevision: "unversioned",
          },
        },
      ],
    }));

    const { getQueryClient } = renderHealthDialog(ports);
    const codexRow = await screen.findByTestId("health-row-codex");
    await user.click(
      within(codexRow).getByRole("button", { name: "克隆到其他端" }),
    );

    const claudeBox = screen.getByRole("checkbox", { name: "Claude Code" });
    await waitFor(() => expect(claudeBox).toBeEnabled());
    await user.click(claudeBox);
    await user.click(screen.getByRole("button", { name: "预览克隆范围" }));
    await screen.findByText("即将改动的配置文件");
    await user.click(
      screen.getByRole("checkbox", {
        name: /我已知晓上述字段转换、丢弃与覆盖范围/,
      }),
    );
    await user.click(screen.getByRole("button", { name: "确认克隆写入" }));

    expect(
      await screen.findByRole("button", { name: "重新预览失败项 (1)" }),
    ).toBeVisible();

    // Target is uninstalled before retry -> retry button MUST disappear and empty installed notice MUST appear.
    await act(async () => {
      getQueryClient().setQueryData(
        featureKeys.agentInstallReadiness("claude-code"),
        makeReadiness("claude-code", { installState: "not_installed" }),
      );
    });

    await waitFor(() => {
      expect(
        screen.queryByRole("button", { name: /重新预览失败项/ }),
      ).not.toBeInTheDocument();
    });
    expect(
      screen.getByText(/当前暂无已确认安装且可克隆写入的目标软件/),
    ).toBeVisible();
    expect(screen.getByRole("button", { name: "预览克隆范围" })).toBeDisabled();
  });

  it.each([
    [nativeMcpWarning, "已写回（MCP 未同步）"],
    ["RAW_NATIVE_1 MCP 未同步 detail", "已写回（MCP 未同步）"],
    ["RAW_NATIVE_2 mcp_sync_failed", "已写回（MCP 未同步）"],
    [nativeMcpWarning + " RAW_NATIVE_3", "已写回（读回一致）"],
  ])(
    "uses a static MCP warning only with a confirmed readback (%#)",
    (message, label) => {
      const outcome = {
        target: "codex" as const,
        status: "applied" as const,
        message,
        paths: ["~/.codex/config.toml"],
        receipt: {
          targetId: "codex",
          stage: "Readback" as const,
          reason: "confirmed",
          outcome: "confirmed" as const,
          beforeRevision: "unversioned",
        },
      };
      const display = formatHealthOutcomeDisplay(
        outcome,
        describeBatchTargetOutcome(outcome),
      );
      expect(display.badgeLabel).toBe(label);
      expect(display.summary).toContain("尚不代表目标软件已真实采用");
      expect(display.summary).not.toContain(message);
      expect(display.summary).not.toContain("RAW_NATIVE");

      const mismatched = {
        ...outcome,
        receipt: { ...outcome.receipt, targetId: "grokbuild" },
      };
      const unverified = describeBatchTargetOutcome(mismatched);
      expect(unverified.blocksRetry).toBe(true);
      expect(
        formatHealthOutcomeDisplay(mismatched, unverified).badgeLabel,
      ).toBe("结果待确认");
    },
  );

  it("maps synthetic MCP-unsynced receipt variants to static safe non-adoption copy without leaking raw native text", () => {
    expect(isMcpUnsyncedReceiptReason("mcp_sync_failed")).toBe(true);
    expect(isMcpUnsyncedReceiptReason("mcp_not_synced")).toBe(true);
    expect(isMcpUnsyncedReceiptReason("confirmed_without_mcp")).toBe(true);
    expect(isMcpUnsyncedReceiptReason("partial_mcp_sync")).toBe(true);
    expect(isMcpUnsyncedReceiptReason("confirmed")).toBe(false);

    const cases = [
      {
        target: "claude" as const,
        status: "applied" as const,
        message: "RAW_NATIVE_1",
        paths: ["~/.claude/settings.json"],
        receipt: {
          targetId: "claude",
          stage: "Readback" as const,
          reason: "mcp_not_synced",
          outcome: "confirmed" as const,
          beforeRevision: "unversioned",
        },
        expectBadge: "结果待确认",
        expectTone: "warning" as const,
      },
      {
        target: "codex" as const,
        status: "applied" as const,
        message: "RAW_NATIVE_2 MCP 未同步 detail",
        paths: ["~/.codex/config.toml"],
        expectBadge: "结果待确认",
        expectTone: "warning" as const,
      },
      {
        target: "omp" as const,
        status: "applied" as const,
        message: "RAW_NATIVE_3",
        paths: ["~/.omp/agent/models.yml"],
        receipt: {
          targetId: "omp",
          stage: "Readback" as const,
          reason: "confirmed_with_warnings",
          outcome: "confirmed" as const,
          beforeRevision: "unversioned",
        },
        expectBadge: "结果待确认",
        expectTone: "warning" as const,
      },
      {
        target: "workbuddy" as const,
        status: "failed" as const,
        message: "RAW_NATIVE_4",
        paths: ["~/.workbuddy/models.json"],
        receipt: {
          targetId: "workbuddy",
          stage: "Rollback" as const,
          reason: "mcp_sync_failed",
          outcome: "rollback_verified" as const,
          beforeRevision: "unversioned",
        },
        expectBadge: "已验证恢复原配置",
        expectTone: "warning" as const,
      },
      {
        target: "grokbuild" as const,
        status: "applied" as const,
        message: "RAW_NATIVE_5",
        paths: ["~/.grok/config.toml"],
        receipt: {
          targetId: "grokbuild",
          stage: "Readback" as const,
          reason: "mcp_sync_failed",
          outcome: "unknown" as const,
          beforeRevision: "unversioned",
        },
        expectBadge: "结果待确认",
        expectTone: "warning" as const,
      },
    ];

    for (const item of cases) {
      const outcome = {
        target: item.target,
        status: item.status,
        message: item.message,
        paths: item.paths,
        ...(item.receipt ? { receipt: item.receipt } : {}),
      };
      const view = describeBatchTargetOutcome(outcome);
      if (item.expectBadge === "结果待确认") {
        expect(view.confirmed).toBe(false);
        expect(view.canRetry).toBe(false);
        expect(view.blocksRetry).toBe(true);
      }
      const display = formatHealthOutcomeDisplay(outcome, view);
      expect(display.badgeTone).toBe(item.expectTone);
      expect(display.badgeLabel).toBe(item.expectBadge);
      expect(display.summary).not.toContain("RAW_NATIVE");
      expect(display.summary).not.toContain("mcp_sync_failed");
      expect(display.summary).not.toContain("mcp_not_synced");
      expect(display.summary).not.toContain("已生效");
      expect(display.summary).not.toContain("已写入并生效");
    }
  });
});
