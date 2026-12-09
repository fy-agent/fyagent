import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { McpDiscovery } from "@/pages/mcp/Discovery";
import type { AgentInstallReadiness } from "@/shared/features/agent-install-readiness";
import { FeatureProvider } from "@/shared/features/provider";
import { createMcpAssignments, type McpServer } from "@/shared/features/types";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";

function renderDiscovery(
  servers: McpServer[] = [],
  detectedAgents: readonly string[] = [],
) {
  const onInstall = vi.fn(async () => true);
  const ports = createBrowserFeaturePorts();
  if (detectedAgents.length > 0) {
    ports.agentInstallReadiness.get = vi.fn(async (agentId) => {
      const installed = detectedAgents.includes(agentId);
      return {
        contractVersion: 5,
        agentId,
        reviewedAt: "2026-04-01",
        installState: installed ? "installed" : "not_installed",
        configurationEligibility: installed
          ? { state: "eligible", evidence: "cli_detected" }
          : { state: "not_detected", evidence: "none" },
        inventoryState: installed ? "single" : "not_observed",
        requiresTargetSelection: false,
        updateState: "up_to_date",
        releaseId: null,
        localVersion: null,
        remoteVersion: null,
        authOwnership: "agent_owned",
        authState: "unknown",
        sourceKind: "cli_tooling",
        allowedActions: [],
        reasonCodes: [],
      } satisfies AgentInstallReadiness;
    });
  }
  render(
    <FeatureProvider ports={ports}>
      <McpDiscovery
        servers={servers}
        busy={false}
        defaultTarget="claude"
        onInstall={onInstall}
        onPickTarget={vi.fn()}
        onViewInstalled={vi.fn()}
      />
    </FeatureProvider>,
  );
  return onInstall;
}

function cardAction(name: string, action: string) {
  const card = screen.getByRole("heading", { name }).closest("article");
  if (!card) throw new Error(`Missing catalogue card: ${name}`);
  return within(card).getByRole("button", { name: action });
}

describe("Discovery install confirmation", () => {
  it.each([
    {
      name: "Playwright MCP",
      fact: "cmd /c npx -y @playwright/mcp@latest",
      spec: {
        type: "stdio",
        command: "cmd",
        args: ["/c", "npx", "-y", "@playwright/mcp@latest"],
      },
    },
    {
      name: "EdgeOne Pages MCP",
      fact: "https://mcp-on-edge.edgeone.site/mcp-server",
      spec: {
        type: "http",
        url: "https://mcp-on-edge.edgeone.site/mcp-server",
      },
    },
  ])(
    "previews the write-privileged $name recipe and supports multi-target checkboxes before writing",
    async ({ name, fact, spec }) => {
      vi.spyOn(window.navigator, "platform", "get").mockReturnValue("Win32");
      const user = userEvent.setup();
      const install = renderDiscovery();
      await user.click(cardAction(name, "安装"));
      const dialog = within(
        await screen.findByRole("dialog", { name: `安装 ${name}` }),
      );
      await user.click(dialog.getByRole("checkbox", { name: "Codex" }));
      await user.click(dialog.getByRole("button", { name: "下一步" }));
      const preview = dialog.getByTestId("mcp-install-facts-preview");
      expect(preview).toHaveTextContent(fact);
      expect(preview).toHaveTextContent("~/.codex/config.toml");
      expect(preview).toHaveTextContent("~/.claude.json");
      expect(preview).toHaveTextContent("Codex、Claude Code");
      expect(install).not.toHaveBeenCalled();
      await user.click(dialog.getByRole("button", { name: "确认安装" }));
      expect(install).toHaveBeenCalledExactlyOnceWith(
        expect.objectContaining({
          server: spec,
          apps: createMcpAssignments(["codex", "claude"]),
        }),
        expect.anything(),
      );
    },
  );

  it("installs low-risk zero-field MCP directly in one step with auto-detected installed apps and collapsible path disclosure", async () => {
    const user = userEvent.setup();
    const install = renderDiscovery([], ["codex", "claude-code"]);
    await user.click(cardAction("Time", "安装"));
    const dialog = within(
      await screen.findByRole("dialog", { name: "安装 Time" }),
    );

    await waitFor(() => {
      expect(dialog.getByRole("checkbox", { name: "Codex" })).toBeChecked();
      expect(
        dialog.getByRole("checkbox", { name: "Claude Code" }),
      ).toBeChecked();
    });
    expect(
      dialog.getByText("已默认勾选本机已安装的 2 个兼容软件，可按需调整。"),
    ).toBeVisible();
    expect(
      dialog.queryByRole("button", { name: "下一步" }),
    ).not.toBeInTheDocument();

    const disclosure = dialog.getByText("查看写入路径（2 个软件）");
    expect(disclosure).toBeVisible();
    expect(
      dialog.getByTestId("mcp-unmanaged-overwrite-warning"),
    ).toHaveTextContent(/ID「time」.*Codex、Claude Code.*替换原配置/);
    await user.click(disclosure);
    expect(dialog.getByText("~/.codex/config.toml")).toBeVisible();
    expect(dialog.getByText("~/.claude.json")).toBeVisible();

    await user.click(dialog.getByRole("button", { name: "安装" }));
    expect(install).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({
        id: "time",
        apps: createMcpAssignments(["codex", "claude"]),
      }),
      expect.anything(),
    );
  });

  it("hides the auto-detected target hint once the user modifies target checkboxes", async () => {
    const user = userEvent.setup();
    renderDiscovery([], ["codex", "claude-code"]);
    await user.click(cardAction("Time", "安装"));
    const dialog = within(
      await screen.findByRole("dialog", { name: "安装 Time" }),
    );

    expect(
      await dialog.findByText(
        "已默认勾选本机已安装的 2 个兼容软件，可按需调整。",
      ),
    ).toBeVisible();

    await user.click(dialog.getByRole("checkbox", { name: "Claude Code" }));
    expect(
      dialog.queryByText(/已默认勾选本机已安装的/),
    ).not.toBeInTheDocument();
  });

  it("freezes chosenTargets after clicking next so late readiness responses cannot append clients on confirmation step (P1-2)", async () => {
    const user = userEvent.setup();
    const onInstall = vi.fn(async () => true);
    const ports = createBrowserFeaturePorts();
    const resolvers: Array<() => void> = [];
    ports.agentInstallReadiness.get = vi.fn(
      (agentId) =>
        new Promise<AgentInstallReadiness>((resolve) => {
          resolvers.push(() =>
            resolve({
              contractVersion: 5,
              agentId,
              reviewedAt: "2026-04-01",
              installState:
                agentId === "codex" || agentId === "claude-code"
                  ? "installed"
                  : "not_installed",
              configurationEligibility:
                agentId === "codex" || agentId === "claude-code"
                  ? { state: "eligible", evidence: "cli_detected" }
                  : { state: "not_detected", evidence: "none" },
              inventoryState: "single",
              requiresTargetSelection: false,
              updateState: "up_to_date",
              releaseId: null,
              localVersion: null,
              remoteVersion: null,
              authOwnership: "agent_owned",
              authState: "unknown",
              sourceKind: "cli_tooling",
              allowedActions: [],
              reasonCodes: [],
            }),
          );
        }),
    );

    render(
      <FeatureProvider ports={ports}>
        <McpDiscovery
          servers={[]}
          busy={false}
          defaultTarget="claude"
          onInstall={onInstall}
          onPickTarget={vi.fn()}
          onViewInstalled={vi.fn()}
        />
      </FeatureProvider>,
    );

    await user.click(cardAction("高德地图 MCP", "配置并安装"));
    const dialog = within(
      await screen.findByRole("dialog", { name: "安装 高德地图 MCP" }),
    );
    await user.type(dialog.getByLabelText(/API Key/), "amap-secret-lock");
    await user.click(dialog.getByRole("button", { name: "下一步" }));

    const preview = dialog.getByTestId("mcp-install-facts-preview");
    expect(preview).toHaveTextContent("Claude Code");
    expect(preview).not.toHaveTextContent("Codex");

    // Resolve late readiness detection while user is on the confirmation step
    for (const release of resolvers) release();
    await waitFor(() => expect(resolvers.length).toBeGreaterThan(0));

    expect(preview).not.toHaveTextContent("Codex");
    await user.click(dialog.getByRole("button", { name: "确认安装" }));
    expect(onInstall).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({
        id: "amap",
        apps: createMcpAssignments(["claude"]),
      }),
      expect.anything(),
    );
  });

  it("lists each previously enabled target that loses the server, including imported targets", async () => {
    vi.spyOn(window.navigator, "platform", "get").mockReturnValue("Win32");
    const user = userEvent.setup();
    const install = renderDiscovery([
      {
        id: "playwright",
        name: "Custom",
        server: { type: "stdio", command: "my-playwright" },
        apps: {
          ...createMcpAssignments(["claude", "codex", "workbuddy"]),
          gemini: true,
          hermes: true,
        },
      },
    ]);
    await user.click(cardAction("Playwright MCP", "重新配置"));
    await user.click(screen.getByRole("button", { name: "确认" }));
    const dialog = within(
      await screen.findByRole("dialog", { name: "重新配置 Playwright MCP" }),
    );
    // Existing targets claude, codex, workbuddy are pre-checked; uncheck claude and workbuddy
    await user.click(dialog.getByRole("checkbox", { name: "Claude Code" }));
    await user.click(dialog.getByRole("checkbox", { name: "WorkBuddy" }));
    await user.click(dialog.getByRole("button", { name: "下一步" }));
    const removals = dialog.getByRole("region", { name: "将移除的目标" });
    expect(
      within(removals)
        .getAllByRole("listitem")
        .map((row) => row.textContent),
    ).toEqual([
      "Claude Code · ~/.claude.json",
      "Gemini · ~/.gemini/settings.json",
      "Hermes · %LOCALAPPDATA%\\hermes\\config.yaml",
      "WorkBuddy · ~/.workbuddy/mcp.json",
    ]);
    expect(install).not.toHaveBeenCalled();
    await user.click(dialog.getByRole("button", { name: "确认覆盖安装" }));
    expect(install).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({
        id: "playwright",
        apps: createMcpAssignments(["codex"]),
      }),
      expect.anything(),
    );
  });
});
