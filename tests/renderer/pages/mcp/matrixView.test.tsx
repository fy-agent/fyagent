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

import { resetBulkAssignmentPendingLocks } from "@/shared/features/bulk-assignment";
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
  resetBulkAssignmentPendingLocks();
});

// Model the terminal operation receipt separately from the write reply.
// A matching cell and a snapshot string alone are not a commit.
function recordMatrixWrite(
  ports: ReturnType<typeof createBrowserFeaturePorts>,
  args: Parameters<typeof ports.changeSnapshots.batchToggleMcpApp>[0],
  snapshotId: string,
  changed: (id: string) => boolean = () => true,
) {
  const operations = (args.operations ?? []).map(({ id, target, enabled }) => ({
    id,
    target,
    enabled,
  }));
  ports.changeSnapshots.acknowledgeAssignment = async (id) => {
    if (!operations.length || id !== args.operationId) return null;
    return {
      operationId: id,
      targetId: "mcp.bulk",
      preconfigureOnly: false,
      state: "confirmed",
      snapshotId,
      changedIndices: operations.flatMap((op, i) =>
        changed(op.id) ? [i] : [],
      ),
      missingCount: 0,
      operations,
    };
  };
  return { snapshotId };
}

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
  it.each(["confirmed", "unchanged", "conflict", "recovered", "lost"] as const)(
    "原生写入后按最终回执逐格计数，确认丢失时不得先发撤销（%s）",
    async (scenario) => {
      const user = userEvent.setup();
      const ports = createBrowserFeaturePorts();
      mockReadiness(ports, { codex: "installed", "claude-code": "installed" });
      const snapshotId = "22222222-2222-4222-8222-222222222222";
      let written = false;
      ports.mcp.getAll = vi.fn(async () => ({
        alpha: mcpFixture("alpha", "Alpha", written ? ["codex"] : []),
        bravo: mcpFixture("bravo", "Bravo", written ? ["claude"] : []),
      }));
      const state =
        scenario === "recovered" || scenario === "lost"
          ? "confirmed"
          : scenario;
      const row = (operationId: string) => ({
        operationId,
        targetId: "mcp.bulk" as const,
        state,
        snapshotId: state === "confirmed" ? snapshotId : null,
        missingCount: 0,
        preconfigureOnly: false,
        // ACK 顺序可以与提交相反，只有 Bravo 实际发生了变化。
        operations: [
          { id: "bravo", target: "claude" as const, enabled: true },
          { id: "alpha", target: "codex" as const, enabled: true },
        ],
        changedIndices: state === "confirmed" ? [0] : [],
      });
      const write = vi.fn<typeof ports.changeSnapshots.batchToggleMcpApp>(
        async (args) => {
          written = true;
          if (scenario === "recovered") {
            ports.changeSnapshots.pendingAssignments = async () => [
              row(args.operationId!),
            ];
            throw new Error("未收到回执");
          }
          return state === "unchanged"
            ? { snapshotId: null, changedIndices: [] }
            : {
                snapshotId,
                changedIndices: [
                  args.operations!.findIndex((op) => op.id === "bravo"),
                ],
              };
        },
      );
      ports.changeSnapshots.batchToggleMcpApp = write;
      let loseReply = scenario === "lost";
      const ack = vi.fn(async (id: string) => {
        if (loseReply) {
          loseReply = false;
          throw new Error("未收到确认");
        }
        return row(id);
      });
      ports.changeSnapshots.acknowledgeAssignment = ack;
      render(
        <FeatureProvider ports={ports}>
          <McpPage />
        </FeatureProvider>,
      );
      await screen.findByRole("heading", { name: "Alpha" });
      await user.click(screen.getByRole("button", { name: "分配矩阵" }));
      const matrix = within(
        await screen.findByTestId("resource-assignment-matrix"),
      );
      for (const name of ["Alpha · Codex", "Bravo · Claude Code"])
        await user.click(matrix.getByRole("checkbox", { name }));
      for (const name of ["应用更改 (2)", "确认应用 (2)"])
        await user.click(matrix.getByRole("button", { name }));
      await waitFor(() => expect(ack).toHaveBeenCalledTimes(1));
      if (scenario === "confirmed" || scenario === "recovered") {
        expect(
          await matrix.findByText("已完成 1 项 MCP 分配变更。"),
        ).toBeVisible();
        expect(getUndoToastsSnapshot()).toEqual([
          expect.objectContaining({
            snapshotId,
            apps: ["claude"],
            summary: expect.stringContaining(
              scenario === "recovered" ? "Bravo" : "1 项",
            ),
          }),
        ]);
      } else {
        if (scenario === "unchanged")
          expect(
            await matrix.findByText(/所选条目已是目标状态，无需更改/),
          ).toBeVisible();
        else
          expect(
            await matrix.findByRole("list", { name: "变更执行明细" }),
          ).toBeVisible();
        expect(getUndoToastsSnapshot()).toEqual([]);
      }
      if (scenario === "lost") {
        expect(
          matrix.getByRole("checkbox", { name: "Alpha · Codex" }),
        ).toBeDisabled();
        await user.click(
          screen.getByRole("button", { name: "重新读取分配结果" }),
        );
        await waitFor(() => expect(ack).toHaveBeenCalledTimes(2));
        expect(ack.mock.calls[1]).toEqual(ack.mock.calls[0]);
        await waitFor(() =>
          expect(
            matrix.getByRole("checkbox", { name: "Alpha · Codex" }),
          ).toBeEnabled(),
        );
        expect(getUndoToastsSnapshot()).toEqual([
          expect.objectContaining({ snapshotId, apps: ["claude"] }),
        ]);
      }
      expect(write).toHaveBeenCalledTimes(1);
    },
  );

  it.each([
    "mixed",
    "conflict",
    "same",
    "same-off",
    "unavailable",
    "uninstalled",
  ] as const)(
    "确认前 A 已被外部改为目标值，只核对目标文件，净变化只计入 B（%s）",
    async (scenario) => {
      const user = userEvent.setup();
      const ports = createBrowserFeaturePorts();
      const mixed = scenario === "mixed" || scenario === "conflict";
      const snapshotId = "22222222-2222-4222-8222-222222222222";
      mockReadiness(ports, { codex: "installed", "claude-code": "installed" });
      const expected = scenario !== "same-off";
      let external = !expected;
      let replaced = false;
      let bEnabled = false;
      let rereadB = false;
      ports.mcp.getAll = vi.fn(async () => {
        if (bEnabled) rereadB = true;
        return {
          alpha: mcpFixture(
            "alpha",
            "Alpha",
            external ? ["codex"] : [],
            replaced ? "other" : "npx",
          ),
          bravo: mcpFixture("bravo", "Bravo", bEnabled ? ["claude"] : []),
        };
      });
      const verify = vi.fn(async () => {
        if (scenario === "unavailable") throw new Error("PRIVATE-PATH");
        return scenario !== "conflict";
      });
      ports.changeSnapshots.verifyAssignment = verify;
      const write = vi.fn<typeof ports.changeSnapshots.batchToggleMcpApp>(
        async (args) => {
          bEnabled = Boolean(
            args.operations?.some(
              (item) => item.id === "bravo" && item.enabled,
            ),
          );
          return recordMatrixWrite(ports, args, snapshotId);
        },
      );
      ports.changeSnapshots.batchToggleMcpApp = write;
      render(
        <FeatureProvider ports={ports}>
          <McpPage />
        </FeatureProvider>,
      );
      await screen.findByRole("heading", { name: "Alpha" });
      await user.click(screen.getByRole("button", { name: "分配矩阵" }));
      const matrix = within(
        await screen.findByTestId("resource-assignment-matrix"),
      );
      await user.click(matrix.getByRole("checkbox", { name: "Alpha · Codex" }));
      if (mixed)
        await user.click(
          matrix.getByRole("checkbox", { name: "Bravo · Claude Code" }),
        );
      const count = mixed ? 2 : 1;
      await user.click(
        matrix.getByRole("button", { name: `应用更改 (${count})` }),
      );
      external = expected;
      if (scenario === "uninstalled")
        mockReadiness(ports, { codex: "not_installed" });
      await user.click(
        matrix.getByRole("button", { name: `确认应用 (${count})` }),
      );
      if (scenario === "uninstalled") {
        expect(
          await matrix.findByRole("list", { name: "变更执行明细" }),
        ).toHaveTextContent("软件未安装");
        expect(verify).not.toHaveBeenCalled();
      } else {
        await waitFor(() =>
          expect(verify).toHaveBeenCalledExactlyOnceWith("mcp.bulk", {
            ids: ["alpha"],
            target: "codex",
            enabled: expected,
            expectedIdentities: {
              alpha: expect.objectContaining({ id: "alpha" }),
            },
          }),
        );
      }
      if (mixed) {
        await waitFor(() =>
          expect(write).toHaveBeenCalledExactlyOnceWith(
            expect.objectContaining({
              operations: [
                expect.objectContaining({
                  id: "bravo",
                  target: "claude",
                  enabled: true,
                }),
              ],
            }),
          ),
        );
        expect(rereadB).toBe(true);
        expect(getUndoToastsSnapshot()).toEqual([
          expect.objectContaining({
            snapshotId,
            apps: ["claude"],
            summary: expect.stringContaining("1 项"),
          }),
        ]);
      } else {
        expect(write).not.toHaveBeenCalled();
        expect(getUndoToastsSnapshot()).toEqual([]);
      }
      if (
        scenario === "mixed" ||
        scenario === "same" ||
        scenario === "same-off"
      ) {
        expect(
          await matrix.findByText(
            scenario === "mixed"
              ? "已完成 1 项 MCP 分配变更。"
              : /所选条目已是目标状态，无需更改/,
          ),
        ).toBeVisible();
        expect(matrix.queryByTestId("matrix-draft-bar")).toBeNull();
      } else {
        const details = await matrix.findByRole("list", {
          name: "变更执行明细",
        });
        expect(details).toHaveTextContent("Alpha · Codex");
        expect(matrix.getByTestId("matrix-draft-bar")).toHaveTextContent(
          "待变更 1 项",
        );
        if (scenario === "conflict") {
          expect(details).toHaveTextContent("冲突");
          expect(matrix.getByText(/已应用 1 项，1 项未完成/)).toBeVisible();
          // A reverted after the conflict. A read-only retry must never write it back.
          external = false;
          await user.click(
            matrix.getByRole("button", { name: "应用更改 (1)" }),
          );
          expect(matrix.getByText("仅核对")).toBeVisible();
          await user.click(
            matrix.getByRole("button", { name: "确认应用 (1)" }),
          );
          expect(
            await matrix.findByRole("list", { name: "变更执行明细" }),
          ).toHaveTextContent("分配状态已变化");
          expect(matrix.getByTestId("matrix-draft-bar")).toHaveTextContent(
            "待变更 1 项",
          );
          expect(write).toHaveBeenCalledOnce();
          external = true;
          verify.mockResolvedValueOnce(true);
          await user.click(
            matrix.getByRole("button", { name: "应用更改 (1)" }),
          );
          await user.click(
            matrix.getByRole("button", { name: "确认应用 (1)" }),
          );
          expect(
            await matrix.findByText(/所选条目已是目标状态，无需更改/),
          ).toBeVisible();
          expect(matrix.queryByTestId("matrix-draft-bar")).toBeNull();
          expect(write).toHaveBeenCalledOnce();
          expect(verify).toHaveBeenCalledTimes(2);
        }
        if (scenario === "unavailable") {
          replaced = true;
          await user.click(
            matrix.getByRole("button", { name: "应用更改 (1)" }),
          );
          await user.click(
            matrix.getByRole("button", { name: "确认应用 (1)" }),
          );
          expect(
            await matrix.findByRole("list", { name: "变更执行明细" }),
          ).toHaveTextContent("已变化");
          expect(matrix.getByText("待核对")).toBeVisible();
          expect(write).not.toHaveBeenCalled();
          expect(verify).toHaveBeenCalledOnce();
        }
        expect(document.body).not.toHaveTextContent("PRIVATE-PATH");
      }
      expect(matrix.queryByText(/已完成 2 项/)).toBeNull();
    },
  );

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
      return recordMatrixWrite(
        ports,
        args,
        SNAPSHOT_ID,
        (id) => id !== "filesystem",
      );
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
      return recordMatrixWrite(
        ports,
        args,
        "44444444-4444-4444-8444-444444444444",
      );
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

  it("marks MCP cell as drifted and locks view/tab switching while apply is in flight when conflict readback detects on-disk identity drift", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { codex: "installed", "claude-code": "installed" });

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

    let resolveWrite!: () => void;
    ports.changeSnapshots.batchToggleMcpApp = vi.fn(async () => {
      await new Promise<void>((resolve) => {
        resolveWrite = resolve;
      });
      servers = {
        playwright: mcpFixture(
          "playwright",
          "Playwright MCP",
          ["claude"],
          "bunx",
        ),
      };
      throw Object.assign(new Error("配置冲突"), { outcome: "uncommitted" });
    });

    render(
      <FeatureProvider ports={ports}>
        <McpPage />
      </FeatureProvider>,
    );

    await screen.findByRole("heading", { name: "Playwright MCP" });
    const viewSwitch = screen.getByRole("group", {
      name: "MCP 已安装视图切换",
    });
    await user.click(
      within(viewSwitch).getByRole("button", { name: "分配矩阵" }),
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

    await waitFor(() => {
      expect(
        within(viewSwitch).getByRole("button", { name: "列表详情" }),
      ).toBeDisabled();
      expect(screen.getByRole("tab", { name: "发现" })).toBeDisabled();
    });

    resolveWrite();

    expect(
      await within(matrix).findByText(
        "已应用 0 项，1 项未完成，资源已变化，未自动应用，请核对后重新选择。",
      ),
    ).toBeVisible();
    expect(within(matrix).queryByTestId("matrix-draft-bar")).toBeNull();
    expect(
      within(viewSwitch).getByRole("button", { name: "列表详情" }),
    ).toBeEnabled();
    expect(screen.getByRole("tab", { name: "发现" })).toBeEnabled();
  });

  it("marks concurrently deleted MCP server as drifted on uncommitted rejection and clears its stale draft", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { codex: "installed", "claude-code": "installed" });

    let servers: Record<string, McpServer> = {
      playwright: mcpFixture("playwright", "Playwright MCP", ["claude"], "npx"),
      other: mcpFixture("other", "Other MCP", ["claude"], "npx"),
    };

    ports.mcp.getAll = vi.fn(async () =>
      Object.fromEntries(
        Object.entries(servers).map(([key, server]) => [
          key,
          { ...server, apps: { ...server.apps } },
        ]),
      ),
    );
    ports.changeSnapshots.batchToggleMcpApp = vi.fn(async () => {
      // Concurrent writer deletes `playwright` while `other` remains
      servers = {
        other: mcpFixture("other", "Other MCP", ["claude"], "npx"),
      };
      throw Object.assign(new Error("目标 MCP 服务已不存在"), {
        outcome: "uncommitted",
      });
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

    expect(
      await within(matrix).findByText(
        "已应用 0 项，1 项未完成，资源已变化，未自动应用，请核对后重新选择。",
      ),
    ).toBeVisible();
    expect(
      within(matrix).getByText(/资源已被移除，未应用更改，请刷新核对/),
    ).toBeVisible();
    expect(within(matrix).queryByTestId("matrix-draft-bar")).toBeNull();
  });

  it("retains the failure reason above EmptyState when the sole MCP server is concurrently deleted during an uncommitted matrix write", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { codex: "installed", "claude-code": "installed" });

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
    ports.changeSnapshots.batchToggleMcpApp = vi.fn(async () => {
      servers = {};
      throw Object.assign(new Error("目标 MCP 服务已不存在"), {
        outcome: "uncommitted",
      });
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

    // Even after the server list refreshes to empty and unmounts the matrix, failure feedback stays visible
    expect(
      await screen.findByRole("heading", { name: "还没有 MCP 服务" }),
    ).toBeVisible();
    expect(
      screen.getByText(
        "已应用 0 项，1 项未完成，资源已变化，未自动应用，请核对后重新选择。",
      ),
    ).toBeVisible();
    expect(
      screen.getByText(/资源已被移除，未应用更改，请刷新核对/),
    ).toBeVisible();
  });

  it("retains uncertain failure feedback above EmptyState when immediate readbacks fail and only final refresh observes empty MCP servers", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { codex: "installed", "claude-code": "installed" });

    let readAttempt = 0;
    ports.mcp.getAll = vi.fn(async () => {
      readAttempt += 1;
      if (readAttempt <= 2) {
        return {
          playwright: mcpFixture(
            "playwright",
            "Playwright MCP",
            ["claude"],
            "npx",
          ),
        };
      }
      if (readAttempt <= 4) {
        throw new Error("transient read failure");
      }
      return {} as Record<string, ReturnType<typeof mcpFixture>>;
    });
    ports.changeSnapshots.batchToggleMcpApp = vi.fn(async () => {
      throw Object.assign(new Error("配置冲突"), {
        outcome: "uncommitted",
      });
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

    expect(
      await screen.findByRole("heading", { name: "还没有 MCP 服务" }),
    ).toBeVisible();
    expect(
      screen.getByText(
        "已应用 0 项，1 项未完成，未能确认最终结果，请刷新状态后核对。",
      ),
    ).toBeVisible();
    // Preserves uncertainty rather than inferring deletion from failed immediate readbacks
    expect(screen.queryByText(/资源已被移除/)).toBeNull();
  });

  it("omits the redundant left list pane for a single installed MCP and renders no stray hr in the assignment rail", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { codex: "installed", "claude-code": "installed" });
    ports.mcp.getAll = vi.fn(async () => ({
      solo: mcpFixture("solo", "Solo MCP", ["claude"]),
    }));

    const { container } = render(
      <FeatureProvider ports={ports}>
        <McpPage />
      </FeatureProvider>,
    );

    expect(
      await screen.findByRole("heading", { name: "Solo MCP" }),
    ).toBeVisible();
    expect(
      screen.queryByRole("region", { name: "MCP 列表" }),
    ).not.toBeInTheDocument();
    expect(screen.queryByText("已安装 · 1")).not.toBeInTheDocument();
    expect(
      container.querySelector(".fy-feature-assign-scroll hr"),
    ).not.toBeInTheDocument();

    // Filtering out the only item still yields the empty-search state.
    await user.type(screen.getByRole("searchbox", { name: "搜索 MCP" }), "zzz");
    expect(
      await screen.findByRole("heading", { name: "没有匹配的 MCP" }),
    ).toBeVisible();
  });

  it("shows the installed list pane for multiple MCP servers without a stray hr in the assignment rail", async () => {
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { codex: "installed", "claude-code": "installed" });
    ports.mcp.getAll = vi.fn(async () => ({
      alpha: mcpFixture("alpha", "Alpha", ["claude"]),
      bravo: mcpFixture("bravo", "Bravo", ["codex"]),
    }));

    const { container } = render(
      <FeatureProvider ports={ports}>
        <McpPage />
      </FeatureProvider>,
    );

    expect(
      await screen.findByRole("heading", { name: "已安装 · 2" }),
    ).toBeVisible();
    expect(screen.getByRole("region", { name: "MCP 列表" })).toBeVisible();
    expect(
      container.querySelector(".fy-feature-assign-scroll hr"),
    ).not.toBeInTheDocument();
  });
});
