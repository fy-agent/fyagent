import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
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
      fact: "cmd · 敏感字段 4 项",
      spec: {
        type: "stdio",
        command: "cmd",
        args: ["/c", "npx", "-y", "@playwright/mcp@latest"],
      },
    },
    {
      name: "EdgeOne Pages MCP",
      fact: "mcp-on-edge.edgeone.site · 敏感字段 0 项",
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
      expect(preview).not.toHaveTextContent("@playwright/mcp");
      expect(preview).not.toHaveTextContent("/mcp-server");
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

  it("sorts detected installed targets before uninstalled targets in InstallDialog", async () => {
    const user = userEvent.setup();
    renderDiscovery([], ["claude-code", "opencode"]);
    await user.click(cardAction("Time", "安装"));
    const dialog = within(
      await screen.findByRole("dialog", { name: "安装 Time" }),
    );

    const targetGroup = dialog.getByRole("group", { name: "安装目标" });
    await waitFor(() => {
      const labels = within(targetGroup)
        .getAllByRole("checkbox")
        .map((box) => box.getAttribute("aria-label"));
      expect(labels.slice(0, 2)).toEqual(["Claude Code", "OpenCode"]);
    });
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

it("发现页只读检查本机环境，写操作说明对象，成功后查看实际添加项", async () => {
  const ports = createBrowserFeaturePorts();
  const probe = vi.fn(async () => ({ node: true, npx: false }));
  Object.assign(ports.mcp, { probeRuntimes: probe });
  const install = vi.fn(async () => true);
  const view = vi.fn();
  const content = (servers: McpServer[]) => (
    <FeatureProvider ports={ports}>
      <McpDiscovery
        servers={servers}
        busy={false}
        defaultTarget="claude"
        onInstall={install}
        onPickTarget={vi.fn()}
        onViewInstalled={view}
      />
    </FeatureProvider>
  );
  const result = render(content([]));
  const feishu = within(
    screen
      .getByRole("heading", { name: "飞书 OpenAPI MCP" })
      .closest("article")!,
  );
  expect(await feishu.findByText(/已找到 Node\.js.*未找到 npx/)).toBeVisible();
  expect(feishu.getByText(/可修改飞书文档/)).toBeVisible();
  expect(feishu.queryByText("配置安装")).not.toBeInTheDocument();
  expect(probe).toHaveBeenCalledExactlyOnceWith();
  expect(install).not.toHaveBeenCalled();
  const time = within(
    screen.getByRole("heading", { name: "Time" }).closest("article")!,
  );
  fireEvent.click(time.getByRole("button", { name: "安装" }));
  const dialog = within(
    await screen.findByRole("dialog", { name: "安装 Time" }),
  );
  fireEvent.click(dialog.getByRole("button", { name: "安装" }));
  fireEvent.click(await screen.findByRole("button", { name: "查看已添加项" }));
  expect(view).toHaveBeenCalledExactlyOnceWith("time");
  result.rerender(
    content([
      {
        id: "time",
        name: "Alt",
        server: { type: "stdio", command: "custom" },
        apps: createMcpAssignments(["codex"]),
      },
    ]),
  );
  expect(time.getByRole("button", { name: "重新配置" })).toBeVisible();
  result.rerender(content([]));
  expect(time.getByRole("button", { name: "安装" })).toBeEnabled();
});

it("检查失败不冒充未安装，退出后晚到的安装回执不关闭新草稿", async () => {
  const ports = createBrowserFeaturePorts();
  const probe = vi.fn().mockRejectedValue(new Error("fixture-secret"));
  Object.assign(ports.mcp, { probeRuntimes: probe });
  let resolve!: (result: boolean) => void;
  const install = vi.fn(
    () =>
      new Promise<boolean>((done) => {
        resolve = done;
      }),
  );
  render(
    <FeatureProvider ports={ports}>
      <McpDiscovery
        servers={[]}
        busy={false}
        defaultTarget="claude"
        onInstall={install}
        onPickTarget={vi.fn()}
        onViewInstalled={vi.fn()}
      />
    </FeatureProvider>,
  );
  const card = within(
    screen
      .getByRole("heading", { name: "飞书 OpenAPI MCP" })
      .closest("article")!,
  );
  expect(await card.findByText(/无法检查本机环境/)).toBeVisible();
  expect(card.queryByText(/未找到/)).not.toBeInTheDocument();
  expect(document.body.textContent).not.toContain("fixture-secret");
  fireEvent.click(cardAction("Time", "安装"));
  const first = within(
    await screen.findByRole("dialog", { name: "安装 Time" }),
  );
  const submit = first.getByRole("button", { name: "安装" });
  fireEvent.click(submit);
  fireEvent.click(submit);
  expect(install).toHaveBeenCalledOnce();
  fireEvent.click(first.getByRole("button", { name: /后台/ }));
  await screen.findByRole("heading", { name: "高德地图 MCP" });
  fireEvent.click(cardAction("高德地图 MCP", "配置并安装"));
  const next = within(
    await screen.findByRole("dialog", { name: "安装 高德地图 MCP" }),
  );
  fireEvent.change(next.getByLabelText(/API Key/), {
    target: { value: "new-input" },
  });
  await act(async () => resolve(true));
  expect(next.getByLabelText(/API Key/)).toHaveValue("new-input");
  expect(probe).toHaveBeenCalledOnce();
});

it("安装异常只给出安全提示并允许重试", async () => {
  const install = renderDiscovery();
  install.mockRejectedValueOnce(new Error("fixture-secret"));
  fireEvent.click(cardAction("Time", "安装"));
  const dialog = within(
    await screen.findByRole("dialog", { name: "安装 Time" }),
  );
  fireEvent.click(dialog.getByRole("button", { name: "安装" }));
  expect(await dialog.findByText(/未能确认添加结果/)).toBeVisible();
  expect(document.body.textContent).not.toContain("fixture-secret");
  expect(dialog.getByRole("button", { name: "安装" })).toBeEnabled();
  expect(install).toHaveBeenCalledOnce();
});
