import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router-dom";
import { describe, expect, it, vi } from "vitest";
import { PresetBatchDrawer } from "@/pages/models/PresetBatchDrawer";
import { ModelHealthDialog } from "@/pages/models/ModelHealthDialog";
import type { AgentInstallReadiness } from "@/shared/features/agent-install-readiness";
import type { AgentCatalogId } from "@/shared/features/directory";
import {
  BatchSetupCommandError,
  type BatchProviderApplyResult,
  type TargetModelSnapshot,
} from "@/shared/features/models";
import { FeatureProvider } from "@/shared/features/provider";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";

function makeReadiness(
  agentId: AgentCatalogId,
  overrides: Partial<AgentInstallReadiness> = {},
): AgentInstallReadiness {
  const isCli =
    agentId === "claude-code" || agentId === "omp" || agentId === "grokbuild";
  const installState = overrides.installState ?? "installed";
  return {
    configurationEligibility:
      overrides.configurationEligibility ??
      (installState === "installed"
        ? {
            state: "eligible",
            evidence: isCli ? "cli_runnable" : "installation_detected",
          }
        : { state: "not_detected", evidence: "none" }),
    contractVersion: 5,
    agentId,
    reviewedAt: "2026-08-20",
    installState,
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

function stubAllInstalledReadiness(
  ports: ReturnType<typeof createBrowserFeaturePorts>,
) {
  ports.agentInstallReadiness.get = vi.fn(async (agentId) =>
    makeReadiness(agentId, { installState: "installed" }),
  );
}

const original = "~/.config/opencode/opencode.json";
const destination = "opencode" as const;
const source: TargetModelSnapshot = {
  target: "claude",
  configured: true,
  providerId: "sample",
  providerName: "Sample",
  baseUrl: "https://source.invalid/v1",
  endpointHost: "source.invalid",
  modelId: "sample",
  protocol: "chat",
  modelCount: 1,
  credentialSource: "api_key",
  canProbe: false,
  canCloneSource: true,
  canRotateKey: false,
};
describe.each(["batch", "clone", "rotate"] as const)("%s", (mode) => {
  it.each(["lost", "missing", "with-path", "same-file"] as const)(
    "keeps the original file bound to a %s reply",
    async (kind) => {
      const user = userEvent.setup();
      const ports = createBrowserFeaturePorts();
      stubAllInstalledReadiness(ports);
      const block = vi.fn(),
        recover = vi.fn();
      let currentPath = original;
      const preview = vi.fn(async () => ({
        previewId: "55555555-5555-4555-8555-555555555501",
        items: [
          {
            target: destination,
            paths: [original],
            baseUrl: "https://sample.invalid/v1",
            modelId: "sample",
            ready: true,
          },
        ],
      }));
      const apply = vi.fn(async (): Promise<BatchProviderApplyResult> => {
        if (kind === "missing") return { outcomes: [] };
        if (kind === "with-path")
          return {
            outcomes: [
              {
                target: destination,
                status: "failed",
                message: "",
                paths: [original],
                receipt: {
                  targetId: destination,
                  stage: "Readback",
                  reason: "readback_failed",
                  outcome: "unknown",
                  beforeRevision: "unversioned",
                },
              },
            ],
          };
        if (mode === "batch") throw new BatchSetupCommandError("worker_failed");
        throw new Error("synthesized interruption");
      });
      ports.providers.getModelHealthOverview = async () => ({
        targets: [
          source,
          {
            ...source,
            target: destination,
            canCloneSource: false,
            canRotateKey: true,
            endpointHost: "sample.invalid",
            baseUrl: "https://sample.invalid/v1",
          },
        ],
      });
      ports.providers.previewBatchSetup = preview;
      ports.providers.previewCloneModelConfig = preview;
      ports.providers.previewApiKeyRotation = preview;
      ports.providers.applyBatchSetup = apply;
      ports.providers.applyCloneModelConfig = apply;
      ports.providers.applyApiKeyRotation = apply;
      const read = vi.fn(async () => ({
        providers: [],
        revision: "a".repeat(64),
        path: currentPath,
        backupPath: currentPath + ".backup",
        exists: true,
      }));
      ports.opencodeModels.getSnapshot = read;
      const props = {
        open: true,
        onOpenChange: vi.fn(),
        onBlockTargets: block,
        onRecoverTargets: recover,
      };
      render(
        <MemoryRouter>
          <FeatureProvider ports={ports}>
            {mode === "batch" ? (
              <PresetBatchDrawer {...props} />
            ) : (
              <ModelHealthDialog {...props} onSaveAsTemplate={vi.fn()} />
            )}
          </FeatureProvider>
        </MemoryRouter>,
      );
      const box = () => screen.getByRole("checkbox", { name: "OpenCode" });
      const button = (name: string) => screen.getByRole("button", { name });
      if (mode === "batch") {
        await user.type(
          await screen.findByPlaceholderText(/粘贴 .* API Key/),
          "sample-only",
        );
      } else {
        const row = within(
          await screen.findByTestId(
            mode === "clone" ? "health-row-claude" : "health-row-opencode",
          ),
        );
        await user.click(
          row.getByRole("button", {
            name: mode === "clone" ? "克隆到其他端" : "轮换 Key",
          }),
        );
        if (mode === "rotate")
          await user.type(
            screen.getByPlaceholderText("粘贴新的 API Key"),
            "sample-only",
          );
      }
      await waitFor(() => expect(box()).toBeEnabled());
      if (mode !== "rotate") await user.click(box());
      await user.click(
        button(
          mode === "batch"
            ? "预览改动范围"
            : mode === "clone"
              ? "预览克隆范围"
              : "预览轮换范围",
        ),
      );
      const confirm = await screen.findByRole("button", {
        name:
          mode === "batch"
            ? "确认一键写入"
            : mode === "clone"
              ? "确认克隆写入"
              : "确认一键轮换",
      });
      if (mode === "clone") {
        const warning = screen.queryByRole("checkbox", {
          name: /我已知晓上述字段转换/,
        });
        if (warning) await user.click(warning);
      }
      expect(confirm).toBeEnabled();
      await user.click(confirm);
      await waitFor(() => expect(block).toHaveBeenCalledOnce());
      expect(box()).toBeDisabled();
      expect(preview).toHaveBeenCalledOnce();
      expect(apply).toHaveBeenCalledOnce();
      expect(block.mock.calls[0]![0]).toMatchObject([
        { target: destination, outcome: "unknown" },
      ]);
      if (kind !== "same-file") currentPath = original + "c";
      await user.click(button("重新检查"));
      await waitFor(() => expect(read).toHaveBeenCalledOnce());
      await waitFor(() =>
        expect(
          screen
            .queryByRole("button", { name: "重新检查" })
            ?.hasAttribute("disabled"),
        ).toBeFalsy(),
      );
      if (kind === "same-file") {
        expect(recover).toHaveBeenCalledWith([destination]);
        expect(box()).toBeEnabled();
      } else {
        expect(recover).not.toHaveBeenCalled();
        expect(box()).toBeDisabled();
        expect(screen.getByText(/当前读取的配置文件已变更/)).toBeVisible();
      }
      expect(apply).toHaveBeenCalledOnce();
    },
  );
});
