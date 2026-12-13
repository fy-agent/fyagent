import { mockReadiness } from "./assignmentReadiness";
import {
  cleanup,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import { McpPage } from "@/pages/mcp/Page";
import {
  getUndoToastsSnapshot,
  resetUndoToastStore,
} from "@/shared/features/change-snapshots-ui/undoToastStore";
import { FeatureProvider } from "@/shared/features/provider";
import { createMcpAssignments, type McpServer } from "@/shared/features/types";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";

afterEach(() => {
  cleanup();
  resetUndoToastStore();
});

function mcpFixture(
  id: string,
  name: string,
  apps: Parameters<typeof createMcpAssignments>[0],
  command = "npx",
): McpServer {
  return {
    id,
    name,
    apps: createMcpAssignments(apps),
    server: { type: "stdio", command, args: ["-y", `@demo/${id}`] },
  };
}

describe("McpPage assignment matrix view", () => {
  it("never calls the legacy write port from the bulk preview without receipt verification", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.mcp.getAll = vi.fn(async () => ({
      docs: mcpFixture("docs", "Preview fixture", []),
    }));
    const writer = vi.spyOn(ports.changeSnapshots, "batchToggleMcpApp");
    render(
      <FeatureProvider ports={ports}>
        <McpPage />
      </FeatureProvider>,
    );
    await screen.findByRole("heading", { name: "Preview fixture" });
    await user.click(screen.getByRole("button", { name: "批量分配" }));
    const dialog = within(
      await screen.findByRole("dialog", { name: "MCP 批量分配" }),
    );
    await user.click(dialog.getByRole("button", { name: "选择筛选结果" }));
    await user.click(dialog.getByRole("button", { name: "预览所选 · 1" }));
    const confirm = dialog.getByRole("button", { name: "确认执行 · 1" });
    await user.click(confirm);
    expect(writer).not.toHaveBeenCalled();
    expect(confirm).toBeDisabled();
  });

  it.each(["not_installed", "unknown"] as const)(
    "rejects a preview after target becomes %s and does not use stored preferences as live switches",
    async (state) => {
      const user = userEvent.setup();
      const ports = createBrowserFeaturePorts();
      mockReadiness(ports, { codex: "installed" });
      const demo: McpServer = {
        ...mcpFixture("demo", "预配示例", []),
        preconfiguredTargets: ["codex"],
      };
      ports.mcp.getAll = vi.fn(async () => ({ demo }));
      const write = vi.spyOn(ports.changeSnapshots, "batchToggleMcpApp");
      const assign = vi.spyOn(ports.changeSnapshots, "assign");
      render(
        <FeatureProvider ports={ports}>
          <McpPage />
        </FeatureProvider>,
      );
      await screen.findByRole("heading", { name: "预配示例" });
      await user.click(screen.getByRole("button", { name: "分配矩阵" }));
      const matrix = within(
        await screen.findByTestId("resource-assignment-matrix"),
      );
      const cell = matrix.getByRole("checkbox", { name: "预配示例 · Codex" });
      expect(cell).not.toBeChecked();
      await user.click(cell);
      await user.click(matrix.getByRole("button", { name: "应用更改 (1)" }));
      mockReadiness(ports, { codex: state });
      await user.click(matrix.getByRole("button", { name: "确认应用 (1)" }));
      expect(
        await matrix.findByRole("list", { name: "变更执行明细" }),
      ).toHaveTextContent(
        state === "unknown" ? "无法确认软件是否安装" : "软件未安装",
      );
      expect(write).not.toHaveBeenCalled();
      expect(assign).not.toHaveBeenCalled();
      expect(demo.preconfiguredTargets).toEqual(["codex"]);
    },
  );

  it("switches to matrix view, requires preview confirmation, retains failure draft across detail switch, and shows itemized errors", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { codex: "installed", "claude-code": "installed" });

    let servers: Record<string, McpServer> = {
      playwright: mcpFixture("playwright", "Playwright MCP", ["claude"]),
      filesystem: mcpFixture("filesystem", "Filesystem MCP", ["codex"]),
    };

    const SNAPSHOT_ID = "33333333-3333-4333-8333-333333333333";
    ports.mcp.getAll = vi.fn(async () =>
      Object.fromEntries(
        Object.entries(servers).map(([key, server]) => [
          key,
          { ...server, apps: { ...server.apps } },
        ]),
      ),
    );
    ports.changeSnapshots.batchToggleMcpApp = vi.fn(async (args) => {
      for (const op of args.operations ?? []) {
        if (op.id === "filesystem" && op.target === "claude") {
          continue;
        }
        servers = {
          ...servers,
          [op.id]: {
            ...servers[op.id],
            apps: { ...servers[op.id].apps, [op.target]: op.enabled },
          },
        };
      }
      return { snapshotId: SNAPSHOT_ID };
    });

    render(
      <FeatureProvider ports={ports}>
        <McpPage />
      </FeatureProvider>,
    );

    // Default remains detail view.
    await screen.findByRole("heading", { name: "Playwright MCP" });
    expect(
      screen.queryByTestId("resource-assignment-matrix"),
    ).not.toBeInTheDocument();

    const switcher = screen.getByRole("group", { name: "MCP 已安装视图切换" });
    await user.click(
      within(switcher).getByRole("button", { name: "分配矩阵" }),
    );

    const matrix = await screen.findByTestId("resource-assignment-matrix");
    await user.click(
      within(matrix).getByRole("checkbox", { name: "Playwright MCP · Codex" }),
    );
    await user.click(
      within(matrix).getByRole("checkbox", {
        name: "Filesystem MCP · Claude Code",
      }),
    );

    expect(within(matrix).getByTestId("matrix-draft-bar")).toHaveTextContent(
      "待变更 2 项",
    );

    // Step 1: preview before write.
    await user.click(
      within(matrix).getByRole("button", { name: "应用更改 (2)" }),
    );
    expect(ports.changeSnapshots.batchToggleMcpApp).not.toHaveBeenCalled();
    expect(
      within(matrix).getByTestId("matrix-draft-preview"),
    ).toHaveTextContent("Playwright MCP");

    // Step 2: confirm write — submits ONE atomic batch with expectedIdentity & emits Undo Toast.
    await user.click(
      within(matrix).getByRole("button", { name: "确认应用 (2)" }),
    );

    await waitFor(() =>
      expect(
        within(matrix).getByText(
          "已应用 1 项，1 项未完成，已保留在草稿中可重试。",
        ),
      ).toBeVisible(),
    );
    expect(
      within(matrix).getByRole("list", { name: "变更执行明细" }),
    ).toHaveTextContent("Filesystem MCP · Claude Code");
    expect(ports.changeSnapshots.batchToggleMcpApp).toHaveBeenCalledTimes(1);
    expect(ports.changeSnapshots.batchToggleMcpApp).toHaveBeenCalledWith({
      operationId: expect.stringMatching(/^[0-9a-f-]{36}$/),
      operations: [
        expect.objectContaining({
          id: "playwright",
          target: "codex",
          enabled: true,
          expectedIdentity: expect.objectContaining({ id: "playwright" }),
        }),
        expect.objectContaining({
          id: "filesystem",
          target: "claude",
          enabled: true,
          expectedIdentity: expect.objectContaining({ id: "filesystem" }),
        }),
      ],
    });
    expect(getUndoToastsSnapshot()[0]?.snapshotId).toBe(SNAPSHOT_ID);
    expect(within(matrix).getByTestId("matrix-draft-bar")).toHaveTextContent(
      "待变更 1 项",
    );

    // Jumping to detail preserves the matrix draft and notifies user.
    await user.click(
      within(matrix).getByRole("button", { name: "Filesystem MCP" }),
    );
    expect(
      screen.queryByTestId("resource-assignment-matrix"),
    ).not.toBeInTheDocument();
    expect(
      await screen.findByRole("heading", { name: "Filesystem MCP" }),
    ).toBeVisible();
    expect(screen.getByText(/分配矩阵中保留了 1 项未提交草稿/)).toBeVisible();

    await user.click(
      within(switcher).getByRole("button", { name: "分配矩阵" }),
    );
    const matrixAgain = await screen.findByTestId("resource-assignment-matrix");
    expect(
      within(matrixAgain).getByTestId("matrix-draft-bar"),
    ).toHaveTextContent("待变更 1 项");
  });

  it("refuses to apply matrix draft when an MCP server's configuration was replaced after selection", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    let servers: Record<string, McpServer> = {
      playwright: mcpFixture("playwright", "Playwright MCP", ["claude"], "npx"),
    };

    ports.mcp.getAll = vi.fn(async () =>
      Object.fromEntries(
        Object.entries(servers).map(([key, server]) => [
          key,
          { ...server, apps: { ...server.apps } },
        ]),
      ),
    );
    ports.changeSnapshots.batchToggleMcpApp = vi.fn(async () => ({
      snapshotId: null,
    }));

    render(
      <FeatureProvider ports={ports}>
        <McpPage />
      </FeatureProvider>,
    );

    await screen.findByRole("heading", { name: "Playwright MCP" });
    await user.click(
      within(
        screen.getByRole("group", { name: "MCP 已安装视图切换" }),
      ).getByRole("button", { name: "分配矩阵" }),
    );

    const matrix = await screen.findByTestId("resource-assignment-matrix");
    await user.click(
      within(matrix).getByRole("checkbox", { name: "Playwright MCP · Codex" }),
    );

    // Replace server command with a different executable before user confirms.
    servers = {
      playwright: mcpFixture(
        "playwright",
        "Playwright MCP",
        ["claude"],
        "/usr/local/bin/untrusted",
      ),
    };

    await user.click(
      within(matrix).getByRole("button", { name: "应用更改 (1)" }),
    );
    await user.click(
      within(matrix).getByRole("button", { name: "确认应用 (1)" }),
    );

    await waitFor(() =>
      expect(
        within(matrix).getByText(
          /已应用 0 项，1 项未完成，资源已变化，未自动应用/,
        ),
      ).toBeVisible(),
    );
    expect(ports.changeSnapshots.batchToggleMcpApp).not.toHaveBeenCalled();
    expect(
      within(matrix).getByRole("list", { name: "变更执行明细" }),
    ).toHaveTextContent("Playwright MCP · Codex：资源配置已变化");
  });

  it("recovers cleanly when second readback confirms state after transient first readback failure", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { codex: "installed", "claude-code": "installed" });

    let servers: Record<string, McpServer> = {
      playwright: mcpFixture("playwright", "Playwright MCP", ["claude"]),
    };
    let failNextRead = false;

    ports.mcp.getAll = vi.fn(async () => {
      if (failNextRead) {
        failNextRead = false;
        throw new Error("transient read failure");
      }
      return Object.fromEntries(
        Object.entries(servers).map(([key, server]) => [
          key,
          { ...server, apps: { ...server.apps } },
        ]),
      );
    });
    ports.changeSnapshots.batchToggleMcpApp = vi.fn(async (args) => {
      for (const op of args.operations ?? []) {
        servers = {
          ...servers,
          [op.id]: {
            ...servers[op.id],
            apps: { ...servers[op.id].apps, [op.target]: op.enabled },
          },
        };
      }
      failNextRead = true;
      return { snapshotId: "44444444-4444-4444-8444-444444444444" };
    });

    render(
      <FeatureProvider ports={ports}>
        <McpPage />
      </FeatureProvider>,
    );

    await screen.findByRole("heading", { name: "Playwright MCP" });
    await user.click(
      within(
        screen.getByRole("group", { name: "MCP 已安装视图切换" }),
      ).getByRole("button", { name: "分配矩阵" }),
    );

    const matrix = await screen.findByTestId("resource-assignment-matrix");
    await user.click(
      within(matrix).getByRole("checkbox", { name: "Playwright MCP · Codex" }),
    );
    await user.click(
      within(matrix).getByRole("button", { name: "应用更改 (1)" }),
    );
    await user.click(
      within(matrix).getByRole("button", { name: "确认应用 (1)" }),
    );

    await waitFor(() =>
      expect(
        within(matrix).getByText("已完成 1 项 MCP 分配变更。"),
      ).toBeVisible(),
    );
    expect(
      within(matrix).queryByText(/已保留在草稿中可重试/),
    ).not.toBeInTheDocument();
  });
});
