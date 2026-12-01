import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { McpDiscovery } from "@/pages/mcp/Discovery";
import { FeatureProvider } from "@/shared/features/provider";
import { createMcpAssignments, type McpServer } from "@/shared/features/types";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";

function renderDiscovery(servers: McpServer[] = []) {
  const onInstall = vi.fn(async () => true);
  render(
    <FeatureProvider ports={createBrowserFeaturePorts()}>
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
    "previews the zero-field $name recipe before writing",
    async ({ name, fact, spec }) => {
      vi.spyOn(window.navigator, "platform", "get").mockReturnValue("Win32");
      const user = userEvent.setup();
      const install = renderDiscovery();
      await user.click(cardAction(name, "安装"));
      const dialog = within(
        await screen.findByRole("dialog", { name: `安装 ${name}` }),
      );
      await user.click(dialog.getByRole("checkbox", { name: "Claude Code" }));
      await user.click(dialog.getByRole("checkbox", { name: "Codex" }));
      const preview = dialog.getByTestId("mcp-install-facts-preview");
      expect(preview).toHaveTextContent(fact);
      expect(preview).toHaveTextContent("~/.codex/config.toml");
      expect(preview).toHaveTextContent("Codex");
      expect(install).not.toHaveBeenCalled();
      await user.click(dialog.getByRole("button", { name: "确认安装" }));
      expect(install).toHaveBeenCalledExactlyOnceWith(
        expect.objectContaining({
          server: spec,
          apps: createMcpAssignments(["codex"]),
        }),
        expect.anything(),
      );
    },
  );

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
    await user.click(dialog.getByRole("checkbox", { name: "Claude Code" }));
    await user.click(dialog.getByRole("checkbox", { name: "WorkBuddy" }));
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
