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
  getBulkAssignmentPendingLocksSnapshot,
  resetBulkAssignmentPendingLocks,
  type BatchAssignmentMutationArgs,
  type BatchAssignmentMutationResponse,
} from "@/shared/features/bulk-assignment";
import {
  isValidPendingAssignment,
  type PendingAssignment,
} from "@/shared/features/change-snapshots";
import {
  getUndoToastsSnapshot,
  resetUndoToastStore,
} from "@/shared/features/change-snapshots-ui/undoToastStore";
import { FeatureProvider } from "@/shared/features/provider";
import {
  createMcpAssignments,
  MCP_TARGETS,
  type McpServer,
} from "@/shared/features/types";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { mockReadiness } from "./assignmentReadiness";

const SNAPSHOT_A = "51400000-0000-4000-8000-000000000001";
const SNAPSHOT_B = "51400000-0000-4000-8000-000000000002";
const OP_A = "51400000-0000-4000-8000-000000000011";

afterEach(() => {
  cleanup();
  resetUndoToastStore();
  resetBulkAssignmentPendingLocks();
});

function mcpFixture(
  id: string,
  name: string,
  apps: Parameters<typeof createMcpAssignments>[0],
  extraApps?: Record<string, boolean | undefined>,
): McpServer {
  return {
    id,
    name,
    apps: {
      ...createMcpAssignments(apps),
      ...(extraApps ?? {}),
    },
    server: { type: "stdio", command: "npx", args: ["-y", `@demo/${id}`] },
  };
}

function cloneServers(
  servers: Record<string, McpServer>,
): Record<string, McpServer> {
  return Object.fromEntries(
    Object.entries(servers).map(([key, server]) => [
      key,
      { ...server, apps: { ...server.apps } },
    ]),
  );
}

async function openMatrix(user: ReturnType<typeof userEvent.setup>) {
  await user.click(await screen.findByRole("button", { name: "分配矩阵" }));
  return within(await screen.findByTestId("resource-assignment-matrix"));
}

describe("FyAgent #514 AC-C4: 主 7 列 + 折叠 2 列授权矩阵结构", () => {
  it("默认仅渲染主 7 列且顺序与 MCP_TARGETS 一致，不将带 gemini/hermes 老绑定的列混入主 7 列", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, {
      qoderwork: "installed",
      "trae-work": "installed",
      workbuddy: "installed",
      grokbuild: "installed",
      codex: "installed",
      "claude-code": "installed",
      opencode: "installed",
    });
    ports.mcp.getAll = vi.fn(async () => ({
      legacy: mcpFixture("legacy", "Legacy MCP", ["codex"], {
        gemini: true,
        hermes: true,
      }),
    }));

    render(
      <FeatureProvider ports={ports}>
        <McpPage />
      </FeatureProvider>,
    );

    await screen.findByRole("heading", { name: "Legacy MCP" });
    const matrix = await openMatrix(user);
    const table = matrix.getByRole("table", { name: "MCP 跨软件分配状态" });
    const headerLabels = Array.from(
      table.querySelectorAll("thead th .fy-matrix-target-label"),
    ).map((el) => el.textContent);

    expect(matrix.getAllByRole("columnheader")).toHaveLength(8);
    expect(headerLabels).toEqual(MCP_TARGETS.map((target) => target.label));
    expect(headerLabels).toEqual([
      "QoderWork CN",
      "TRAE Work CN",
      "WorkBuddy",
      "Grok Build",
      "Codex",
      "Claude Code",
      "OpenCode",
    ]);
    expect(
      matrix.queryByRole("checkbox", { name: /Legacy MCP · Gemini/ }),
    ).toBeNull();
    expect(
      matrix.queryByRole("checkbox", { name: /Legacy MCP · Hermes/ }),
    ).toBeNull();
    expect(
      matrix.getByRole("checkbox", { name: "Legacy MCP · Codex" }),
    ).toBeChecked();
  });

  it("矩阵提供折叠 2 列（Gemini/Hermes）展开入口，展开后展示 7+2 共 9 列并支持撤回老绑定", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, {
      codex: "installed",
      "claude-code": "installed",
    });
    const servers: Record<string, McpServer> = {
      legacy: mcpFixture("legacy", "Legacy MCP", ["codex"], {
        gemini: true,
        hermes: true,
      }),
    };
    ports.mcp.getAll = vi.fn(async () => cloneServers(servers));
    const write = vi.fn<typeof ports.changeSnapshots.batchToggleMcpApp>(
      async (args) => {
        for (const op of args.operations ?? []) {
          servers[op.id].apps[op.target] = op.enabled;
        }
        return {
          snapshotId: SNAPSHOT_A,
          changedIndices: (args.operations ?? []).map((_, idx) => idx),
        };
      },
    );
    ports.changeSnapshots.batchToggleMcpApp = write;
    ports.changeSnapshots.acknowledgeAssignment = vi.fn(
      async (operationId) => ({
        operationId,
        targetId: "mcp.bulk" as const,
        preconfigureOnly: false,
        state: "confirmed" as const,
        snapshotId: SNAPSHOT_A,
        changedIndices: [0],
        missingCount: 0,
        operations: [
          { id: "legacy", target: "gemini" as const, enabled: false },
        ],
      }),
    );

    render(
      <FeatureProvider ports={ports}>
        <McpPage />
      </FeatureProvider>,
    );

    await screen.findByRole("heading", { name: "Legacy MCP" });
    const matrix = await openMatrix(user);

    const expandButton = matrix.getByRole("button", {
      name: /(展开|显示).*(2|更多|兼容|扩展|折叠|Gemini|Hermes)/,
    });
    expect(expandButton).toHaveAttribute("aria-expanded", "false");
    await user.click(expandButton);

    const table = matrix.getByRole("table", { name: "MCP 跨软件分配状态" });
    const expandedLabels = Array.from(
      table.querySelectorAll("thead th .fy-matrix-target-label"),
    ).map((el) => el.textContent);
    expect(expandedLabels).toHaveLength(9);
    expect(expandedLabels).toEqual(
      expect.arrayContaining(["Gemini", "Hermes"]),
    );

    const geminiCell = matrix.getByRole("checkbox", {
      name: "Legacy MCP · Gemini",
    });
    const hermesCell = matrix.getByRole("checkbox", {
      name: "Legacy MCP · Hermes",
    });
    expect(geminiCell).toBeChecked();
    expect(hermesCell).toBeChecked();

    await user.click(geminiCell);
    await user.click(matrix.getByRole("button", { name: "应用更改 (1)" }));
    await user.click(matrix.getByRole("button", { name: "确认应用 (1)" }));

    await waitFor(() => expect(write).toHaveBeenCalledTimes(1));
    expect(write).toHaveBeenCalledWith(
      expect.objectContaining({
        operations: [
          expect.objectContaining({
            id: "legacy",
            target: "gemini",
            enabled: false,
          }),
        ],
      }),
    );
    expect(await matrix.findByText("已完成 1 项 MCP 分配变更。")).toBeVisible();
    expect(servers.legacy.apps.codex).toBe(true);
    expect(servers.legacy.apps.gemini).toBe(false);
    expect(servers.legacy.apps.hermes).toBe(true);
  });

  it("仅绑定在折叠 2 列（gemini/hermes）的服务在矩阵筛选计数中不得被误归为未启用", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { codex: "installed" });
    ports.mcp.getAll = vi.fn(async () => ({
      legacyOnly: mcpFixture("legacyOnly", "Legacy Only MCP", [], {
        gemini: true,
        hermes: true,
      }),
    }));

    render(
      <FeatureProvider ports={ports}>
        <McpPage />
      </FeatureProvider>,
    );

    await screen.findByRole("heading", { name: "Legacy Only MCP" });
    expect(screen.getByText("已分配 2 个目标")).toBeVisible();

    const matrix = await openMatrix(user);
    expect(matrix.getByRole("button", { name: "已启用 (1)" })).toBeVisible();
    expect(matrix.getByRole("button", { name: "未启用 (0)" })).toBeVisible();
  });

  it("原生待核对回执与启动恢复接受折叠 2 列（gemini/hermes）撤回记录，不触发整页不可用锁死", async () => {
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { codex: "installed" });
    ports.mcp.getAll = vi.fn(async () => ({
      legacy: mcpFixture("legacy", "Legacy MCP", [], {
        gemini: true,
        hermes: true,
      }),
    }));
    const pendingLegacyRevoke: PendingAssignment = {
      operationId: OP_A,
      targetId: "mcp.bulk",
      preconfigureOnly: false,
      state: "pending_verification",
      snapshotId: null,
      changedIndices: [],
      missingCount: 0,
      operations: [
        { id: "legacy", target: "gemini", enabled: false },
        { id: "legacy", target: "hermes", enabled: false },
      ],
    };

    expect(isValidPendingAssignment(pendingLegacyRevoke, "mcp")).toBe(true);

    ports.changeSnapshots.pendingAssignments = vi.fn(async () => [
      pendingLegacyRevoke,
    ]);

    render(
      <FeatureProvider ports={ports}>
        <McpPage />
      </FeatureProvider>,
    );

    const codexSwitch = await screen.findByRole("switch", {
      name: "Codex MCP 分配",
    });
    await waitFor(() =>
      expect(ports.changeSnapshots.pendingAssignments).toHaveBeenCalledWith(
        "mcp",
      ),
    );
    expect(
      screen.queryByText(/暂时无法读取上次的分配结果，已暂停分配/),
    ).toBeNull();
    expect(codexSwitch).toBeEnabled();
  });
});

describe("FyAgent #514 AC-C4: 老绑定保留与防静默破坏", () => {
  it("矩阵撤回主列目标时只提交变更单元，不触碰其他主列及 gemini/hermes 老绑定", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { codex: "installed", "claude-code": "installed" });
    const servers: Record<string, McpServer> = {
      alpha: mcpFixture("alpha", "Alpha MCP", ["codex", "claude"], {
        gemini: true,
        hermes: true,
      }),
    };
    ports.mcp.getAll = vi.fn(async () => cloneServers(servers));
    const write = vi.fn<typeof ports.changeSnapshots.batchToggleMcpApp>(
      async (args) => {
        for (const op of args.operations ?? []) {
          servers[op.id].apps[op.target] = op.enabled;
        }
        return { snapshotId: SNAPSHOT_A, changedIndices: [0] };
      },
    );
    ports.changeSnapshots.batchToggleMcpApp = write;
    ports.changeSnapshots.acknowledgeAssignment = vi.fn(
      async (operationId) => ({
        operationId,
        targetId: "mcp.bulk" as const,
        preconfigureOnly: false,
        state: "confirmed" as const,
        snapshotId: SNAPSHOT_A,
        changedIndices: [0],
        missingCount: 0,
        operations: [{ id: "alpha", target: "codex" as const, enabled: false }],
      }),
    );

    render(
      <FeatureProvider ports={ports}>
        <McpPage />
      </FeatureProvider>,
    );

    await screen.findByRole("heading", { name: "Alpha MCP" });
    expect(screen.getByText("已分配 4 个目标")).toBeVisible();

    const matrix = await openMatrix(user);
    await user.click(
      matrix.getByRole("checkbox", { name: "Alpha MCP · Codex" }),
    );
    await user.click(matrix.getByRole("button", { name: "应用更改 (1)" }));
    await user.click(matrix.getByRole("button", { name: "确认应用 (1)" }));

    expect(await matrix.findByText("已完成 1 项 MCP 分配变更。")).toBeVisible();
    expect(write).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({
        operations: [
          expect.objectContaining({
            id: "alpha",
            target: "codex",
            enabled: false,
          }),
        ],
      }),
    );
    expect(servers.alpha.apps).toMatchObject({
      codex: false,
      claude: true,
      gemini: true,
      hermes: true,
    });
    expect(getUndoToastsSnapshot()).toEqual([
      expect.objectContaining({
        snapshotId: SNAPSHOT_A,
        apps: ["codex"],
        summary: "批量更新 1 项 MCP 分配",
      }),
    ]);

    await user.click(screen.getByRole("button", { name: "列表详情" }));
    expect(await screen.findByText("已分配 3 个目标")).toBeVisible();
  });

  it.each(["preserved", "corrupted"] as const)(
    "批量弹窗停用主列目标时检查 gemini/hermes 老绑定（%s）",
    async (mode) => {
      const user = userEvent.setup();
      const ports = createBrowserFeaturePorts();
      mockReadiness(ports, { codex: "installed" });
      const servers: Record<string, McpServer> = {
        alpha: mcpFixture("alpha", "Alpha MCP", ["codex", "claude"], {
          gemini: true,
          hermes: true,
        }),
      };
      ports.mcp.getAll = vi.fn(async () => cloneServers(servers));
      ports.changeSnapshots.assign = vi.fn(
        async (
          _kind,
          args: BatchAssignmentMutationArgs,
        ): Promise<BatchAssignmentMutationResponse> => {
          servers.alpha.apps[args.target] = args.enabled;
          if (mode === "corrupted") {
            servers.alpha.apps.gemini = false;
          }
          return {
            contractVersion: 2,
            operationId: args.operationId,
            snapshotId: SNAPSHOT_A,
            submittedCount: 1,
            confirmedNetChangedCount: 1,
            pendingVerificationCount: 0,
            conflictCount: 0,
            failedCount: 0,
            items: [{ id: "alpha", status: "confirmed" }],
          };
        },
      );
      ports.changeSnapshots.acknowledgeAssignment = vi.fn(
        async (operationId) => ({
          operationId,
          targetId: "mcp.bulk" as const,
          preconfigureOnly: false,
          state: "confirmed" as const,
          snapshotId: SNAPSHOT_A,
          changedIndices: [0],
          missingCount: 0,
          operations: [
            { id: "alpha", target: "codex" as const, enabled: false },
          ],
        }),
      );

      render(
        <FeatureProvider ports={ports}>
          <McpPage />
        </FeatureProvider>,
      );

      await screen.findByRole("heading", { name: "Alpha MCP" });
      await user.click(screen.getByRole("button", { name: "批量分配" }));
      const dialog = within(
        await screen.findByRole("dialog", { name: "MCP 批量分配" }),
      );
      await waitFor(() =>
        expect(dialog.getByRole("combobox", { name: "目标软件" })).toHaveValue(
          "codex",
        ),
      );
      await user.selectOptions(
        dialog.getByRole("combobox", { name: "分配操作" }),
        "disable",
      );
      await user.click(
        dialog.getByRole("checkbox", { name: "选择 Alpha MCP" }),
      );
      await user.click(dialog.getByRole("button", { name: "预览所选 · 1" }));
      await user.click(dialog.getByRole("button", { name: "确认执行 · 1" }));

      if (mode === "preserved") {
        expect(
          await dialog.findByRole("button", { name: "完成" }),
        ).toBeVisible();
        expect(getUndoToastsSnapshot()).toEqual([
          expect.objectContaining({
            snapshotId: SNAPSHOT_A,
            summary: "已为 Codex 停用 Alpha MCP",
            apps: ["codex"],
          }),
        ]);
        expect(servers.alpha.apps.gemini).toBe(true);
        expect(servers.alpha.apps.hermes).toBe(true);
      } else {
        expect(
          await dialog.findByText(/存在冲突或只读项（1 项）/),
        ).toBeVisible();
        expect(dialog.queryByRole("button", { name: "完成" })).toBeNull();
        expect(getUndoToastsSnapshot()).toHaveLength(0);
      }
    },
  );

  it.each(["gemini", "claude"] as const)(
    "矩阵撤回后若后端读回静默破坏未触碰老绑定（%s），禁止显示成功与弹出撤销",
    async (untouchedTarget) => {
      const user = userEvent.setup();
      const ports = createBrowserFeaturePorts();
      mockReadiness(ports, { codex: "installed", "claude-code": "installed" });
      const servers: Record<string, McpServer> = {
        alpha: mcpFixture("alpha", "Alpha MCP", ["codex", "claude"], {
          gemini: true,
          hermes: true,
        }),
      };
      ports.mcp.getAll = vi.fn(async () => cloneServers(servers));
      ports.changeSnapshots.batchToggleMcpApp = vi.fn(async () => {
        servers.alpha.apps.codex = false;
        // 模拟后端写盘时误清空了未触碰的老绑定。
        servers.alpha.apps[untouchedTarget] = false;
        return { snapshotId: SNAPSHOT_A, changedIndices: [0] };
      });
      ports.changeSnapshots.acknowledgeAssignment = vi.fn(
        async (operationId) => ({
          operationId,
          targetId: "mcp.bulk" as const,
          preconfigureOnly: false,
          state: "confirmed" as const,
          snapshotId: SNAPSHOT_A,
          changedIndices: [0],
          missingCount: 0,
          operations: [
            { id: "alpha", target: "codex" as const, enabled: false },
          ],
        }),
      );

      render(
        <FeatureProvider ports={ports}>
          <McpPage />
        </FeatureProvider>,
      );

      await screen.findByRole("heading", { name: "Alpha MCP" });
      const matrix = await openMatrix(user);
      await user.click(
        matrix.getByRole("checkbox", { name: "Alpha MCP · Codex" }),
      );
      await user.click(matrix.getByRole("button", { name: "应用更改 (1)" }));
      await user.click(matrix.getByRole("button", { name: "确认应用 (1)" }));

      await waitFor(() =>
        expect(ports.changeSnapshots.batchToggleMcpApp).toHaveBeenCalledOnce(),
      );
      expect(matrix.queryByText(/已完成 1 项/)).toBeNull();
      expect(getUndoToastsSnapshot()).toHaveLength(0);
      expect(
        await matrix.findByRole("list", { name: "变更执行明细" }),
      ).toBeVisible();
    },
  );

  it("挂起锁经刷新核对恢复时若丢包期间后端清除了 gemini 老绑定，禁止误判为 confirmed", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { codex: "installed" });
    const servers: Record<string, McpServer> = {
      alpha: mcpFixture("alpha", "Alpha MCP", ["codex"], {
        gemini: true,
        hermes: true,
      }),
    };
    ports.mcp.getAll = vi.fn(async () => cloneServers(servers));
    ports.changeSnapshots.assign = vi.fn(async () => {
      servers.alpha.apps.codex = false;
      // 丢包期间同时误清空了 gemini 老绑定。
      servers.alpha.apps.gemini = false;
      throw new Error("response dropped");
    });
    ports.changeSnapshots.lookupAssignment = vi.fn(async (operationId) => ({
      operationId,
      snapshotId: SNAPSHOT_A,
      submittedCount: 1,
      confirmedNetChangedCount: 1,
      pendingVerificationCount: 0,
      conflictCount: 0,
      failedCount: 0,
      items: [{ id: "alpha", status: "confirmed" as const }],
    }));

    render(
      <FeatureProvider ports={ports}>
        <McpPage />
      </FeatureProvider>,
    );

    await screen.findByRole("heading", { name: "Alpha MCP" });
    await user.click(screen.getByRole("switch", { name: "Codex MCP 分配" }));
    const verifyBtn = await screen.findByRole("button", { name: "刷新核对" });
    expect(getUndoToastsSnapshot()).toHaveLength(0);

    await user.click(verifyBtn);
    await waitFor(() =>
      expect(ports.changeSnapshots.lookupAssignment).toHaveBeenCalledOnce(),
    );
    await waitFor(() =>
      expect(screen.queryByRole("button", { name: "刷新核对" })).toBeNull(),
    );
    expect(getUndoToastsSnapshot()).toHaveLength(0);
    expect(screen.getByText(/配置已变化或目标受限/)).toBeVisible();
  });
});

describe("FyAgent #514 AC-C4: 批量撤回净变化计数", () => {
  it("批量弹窗停用混合已启用与已停用服务时仅统计净变化并生成准确撤销摘要", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { codex: "installed" });
    const servers: Record<string, McpServer> = {
      alpha: mcpFixture("alpha", "Alpha", ["codex"]),
      bravo: mcpFixture("bravo", "Bravo", []),
      charlie: mcpFixture("charlie", "Charlie", ["codex"]),
    };
    ports.mcp.getAll = vi.fn(async () => cloneServers(servers));
    const assign = vi.fn(
      async (
        _kind,
        args: BatchAssignmentMutationArgs,
      ): Promise<BatchAssignmentMutationResponse> => {
        servers.alpha.apps.codex = false;
        servers.charlie.apps.codex = false;
        return {
          contractVersion: 2,
          operationId: args.operationId,
          snapshotId: SNAPSHOT_A,
          submittedCount: args.ids.length,
          confirmedNetChangedCount: 2,
          pendingVerificationCount: 0,
          conflictCount: 0,
          failedCount: 0,
          items: [
            { id: "alpha", status: "confirmed" },
            { id: "bravo", status: "unchanged" },
            { id: "charlie", status: "confirmed" },
          ],
        };
      },
    );
    ports.changeSnapshots.assign = assign;
    ports.changeSnapshots.acknowledgeAssignment = vi.fn(
      async (operationId) => ({
        operationId,
        targetId: "mcp.bulk" as const,
        preconfigureOnly: false,
        state: "confirmed" as const,
        snapshotId: SNAPSHOT_A,
        changedIndices: [0, 2],
        missingCount: 0,
        operations: [
          { id: "alpha", target: "codex" as const, enabled: false },
          { id: "bravo", target: "codex" as const, enabled: false },
          { id: "charlie", target: "codex" as const, enabled: false },
        ],
      }),
    );

    render(
      <FeatureProvider ports={ports}>
        <McpPage />
      </FeatureProvider>,
    );

    await screen.findByRole("heading", { name: "Alpha" });
    await user.click(screen.getByRole("button", { name: "批量分配" }));
    const dialog = within(
      await screen.findByRole("dialog", { name: "MCP 批量分配" }),
    );
    await waitFor(() =>
      expect(dialog.getByRole("combobox", { name: "目标软件" })).toHaveValue(
        "codex",
      ),
    );
    await user.selectOptions(
      dialog.getByRole("combobox", { name: "分配操作" }),
      "disable",
    );
    await user.click(dialog.getByRole("button", { name: "选择筛选结果" }));
    expect(dialog.getByText(/本次将变更 2 项 · 无需更改 1 项/)).toBeVisible();

    await user.click(dialog.getByRole("button", { name: "预览所选 · 3" }));
    await user.click(dialog.getByRole("button", { name: "确认执行 · 2" }));

    expect(await dialog.findByRole("button", { name: "完成" })).toBeVisible();
    expect(dialog.getByText(/已确认净变更 2 项 · 无需更改 1 项/)).toBeVisible();
    expect(assign).toHaveBeenCalledOnce();
    expect(assign.mock.calls[0][1].enabled).toBe(false);
    expect(getUndoToastsSnapshot()).toEqual([
      expect.objectContaining({
        snapshotId: SNAPSHOT_A,
        summary: "已为 Codex 停用 2 个 MCP",
        apps: ["codex"],
      }),
    ]);
  });

  it.each(["same", "drift", "error"] as const)(
    "批量弹窗全选已停用项时仅只读核对绝不写盘，异常时禁止宣称无需更改（%s）",
    async (mode) => {
      const user = userEvent.setup();
      const ports = createBrowserFeaturePorts();
      mockReadiness(ports, { codex: "installed" });
      ports.mcp.getAll = vi.fn(async () => ({
        alpha: mcpFixture("alpha", "Alpha", []),
        bravo: mcpFixture("bravo", "Bravo", []),
      }));
      const assign = vi.spyOn(ports.changeSnapshots, "assign");
      const verify = vi.fn(async () => {
        if (mode === "error") throw new Error("INTERNAL-SECRET-PATH");
        return mode === "same";
      });
      ports.changeSnapshots.verifyAssignment = verify;

      render(
        <FeatureProvider ports={ports}>
          <McpPage />
        </FeatureProvider>,
      );

      await screen.findByRole("heading", { name: "Alpha" });
      await user.click(screen.getByRole("button", { name: "批量分配" }));
      const dialog = within(
        await screen.findByRole("dialog", { name: "MCP 批量分配" }),
      );
      await waitFor(() =>
        expect(dialog.getByRole("combobox", { name: "目标软件" })).toHaveValue(
          "codex",
        ),
      );
      await user.selectOptions(
        dialog.getByRole("combobox", { name: "分配操作" }),
        "disable",
      );
      await user.click(dialog.getByRole("button", { name: "选择筛选结果" }));
      await user.click(dialog.getByRole("button", { name: "预览所选 · 2" }));

      expect(
        await dialog.findByText(
          mode === "same" ? "已保存的配置相同，无需更改" : /无法核对.*重新预览/,
        ),
      ).toBeVisible();
      expect(verify).toHaveBeenCalledExactlyOnceWith(
        "mcp.bulk",
        expect.objectContaining({
          ids: ["alpha", "bravo"],
          target: "codex",
          enabled: false,
        }),
      );
      expect(
        dialog.getByRole("button", { name: "确认执行 · 0" }),
      ).toBeDisabled();
      if (mode !== "same") {
        expect(
          dialog.queryByText("已保存的配置相同，无需更改"),
        ).not.toBeInTheDocument();
      }
      expect(assign).not.toHaveBeenCalled();
      expect(getUndoToastsSnapshot()).toHaveLength(0);
      expect(document.body).not.toHaveTextContent("INTERNAL-SECRET-PATH");
    },
  );

  it("矩阵多目标批量撤回：确认前已有 1 项外部停用时该项仅只读核对，净变化与撤销仅计入实际撤回目标", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { codex: "installed", "claude-code": "installed" });
    const servers: Record<string, McpServer> = {
      alpha: mcpFixture("alpha", "Alpha", ["codex", "claude"]),
      bravo: mcpFixture("bravo", "Bravo", ["codex"]),
    };
    ports.mcp.getAll = vi.fn(async () => cloneServers(servers));
    const verify = vi.fn(async () => true);
    ports.changeSnapshots.verifyAssignment = verify;
    const write = vi.fn<typeof ports.changeSnapshots.batchToggleMcpApp>(
      async (args) => {
        for (const op of args.operations ?? []) {
          servers[op.id].apps[op.target] = op.enabled;
        }
        return {
          snapshotId: SNAPSHOT_A,
          changedIndices: (args.operations ?? []).map((_, i) => i),
        };
      },
    );
    ports.changeSnapshots.batchToggleMcpApp = write;
    ports.changeSnapshots.acknowledgeAssignment = vi.fn(
      async (operationId) => ({
        operationId,
        targetId: "mcp.bulk" as const,
        preconfigureOnly: false,
        state: "confirmed" as const,
        snapshotId: SNAPSHOT_A,
        changedIndices: [0, 1],
        missingCount: 0,
        operations: [
          { id: "alpha", target: "codex" as const, enabled: false },
          { id: "alpha", target: "claude" as const, enabled: false },
        ],
      }),
    );

    render(
      <FeatureProvider ports={ports}>
        <McpPage />
      </FeatureProvider>,
    );

    await screen.findByRole("heading", { name: "Alpha" });
    const matrix = await openMatrix(user);
    for (const label of [
      "Alpha · Codex",
      "Alpha · Claude Code",
      "Bravo · Codex",
    ]) {
      await user.click(matrix.getByRole("checkbox", { name: label }));
    }
    expect(matrix.getByTestId("matrix-draft-bar")).toHaveTextContent(
      "待变更 3 项",
    );
    expect(matrix.getByTestId("matrix-draft-bar")).toHaveTextContent(
      "启用 0 · 停用 3",
    );

    await user.click(matrix.getByRole("button", { name: "应用更改 (3)" }));
    // 确认前 Bravo·Codex 已被外部停用。
    servers.bravo.apps.codex = false;
    await user.click(matrix.getByRole("button", { name: "确认应用 (3)" }));

    expect(await matrix.findByText("已完成 2 项 MCP 分配变更。")).toBeVisible();
    expect(verify).toHaveBeenCalledExactlyOnceWith(
      "mcp.bulk",
      expect.objectContaining({
        ids: ["bravo"],
        target: "codex",
        enabled: false,
      }),
    );
    expect(write).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({
        operations: [
          expect.objectContaining({
            id: "alpha",
            target: "codex",
            enabled: false,
          }),
          expect.objectContaining({
            id: "alpha",
            target: "claude",
            enabled: false,
          }),
        ],
      }),
    );
    expect(getUndoToastsSnapshot()).toEqual([
      expect.objectContaining({
        snapshotId: SNAPSHOT_A,
        summary: "批量更新 2 项 MCP 分配",
        apps: ["codex", "claude"],
      }),
    ]);
  });

  it.each(["subset", "zero"] as const)(
    "矩阵撤回按原生最终回执 changedIndices 统计净变化，零净变化禁止弹撤销（%s）",
    async (mode) => {
      const user = userEvent.setup();
      const ports = createBrowserFeaturePorts();
      mockReadiness(ports, { codex: "installed", "claude-code": "installed" });
      const servers: Record<string, McpServer> = {
        alpha: mcpFixture("alpha", "Alpha", ["codex"]),
        bravo: mcpFixture("bravo", "Bravo", ["claude"]),
      };
      ports.mcp.getAll = vi.fn(async () => cloneServers(servers));
      ports.changeSnapshots.batchToggleMcpApp = vi.fn(async () => {
        servers.alpha.apps.codex = false;
        servers.bravo.apps.claude = false;
        return mode === "subset"
          ? { snapshotId: SNAPSHOT_A, changedIndices: [1] }
          : { snapshotId: null, changedIndices: [] };
      });
      ports.changeSnapshots.acknowledgeAssignment = vi.fn(
        async (operationId) => ({
          operationId,
          targetId: "mcp.bulk" as const,
          preconfigureOnly: false,
          state:
            mode === "subset" ? ("confirmed" as const) : ("unchanged" as const),
          snapshotId: mode === "subset" ? SNAPSHOT_A : null,
          changedIndices: mode === "subset" ? [0] : [],
          missingCount: 0,
          operations: [
            { id: "bravo", target: "claude" as const, enabled: false },
            { id: "alpha", target: "codex" as const, enabled: false },
          ],
        }),
      );

      render(
        <FeatureProvider ports={ports}>
          <McpPage />
        </FeatureProvider>,
      );

      await screen.findByRole("heading", { name: "Alpha" });
      const matrix = await openMatrix(user);
      await user.click(matrix.getByRole("checkbox", { name: "Alpha · Codex" }));
      await user.click(
        matrix.getByRole("checkbox", { name: "Bravo · Claude Code" }),
      );
      await user.click(matrix.getByRole("button", { name: "应用更改 (2)" }));
      await user.click(matrix.getByRole("button", { name: "确认应用 (2)" }));

      if (mode === "subset") {
        expect(
          await matrix.findByText("已完成 1 项 MCP 分配变更。"),
        ).toBeVisible();
        expect(matrix.queryByText(/已完成 2 项/)).toBeNull();
        expect(getUndoToastsSnapshot()).toEqual([
          expect.objectContaining({
            snapshotId: SNAPSHOT_A,
            apps: ["claude"],
            summary: "批量更新 1 项 MCP 分配",
          }),
        ]);
      } else {
        expect(
          await matrix.findByText(/所选条目已是目标状态，无需更改/),
        ).toBeVisible();
        expect(getUndoToastsSnapshot()).toHaveLength(0);
      }
    },
  );
});

describe("FyAgent #514 AC-C4: 部分失败后逐目标核对", () => {
  it("矩阵三目标撤回部分失败（成功 / 未安装 / 只读核对冲突）逐目标分流，后续核对不重写已成功目标", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, {
      codex: "installed",
      "claude-code": "installed",
      workbuddy: "installed",
    });
    const servers: Record<string, McpServer> = {
      alpha: mcpFixture("alpha", "Alpha", ["codex", "claude", "workbuddy"]),
    };
    ports.mcp.getAll = vi.fn(async () => cloneServers(servers));
    const verify = vi.fn(async () => false);
    ports.changeSnapshots.verifyAssignment = verify;
    const write = vi.fn<typeof ports.changeSnapshots.batchToggleMcpApp>(
      async (args) => {
        for (const op of args.operations ?? []) {
          servers[op.id].apps[op.target] = op.enabled;
        }
        return { snapshotId: SNAPSHOT_A, changedIndices: [0] };
      },
    );
    ports.changeSnapshots.batchToggleMcpApp = write;
    let ackCount = 0;
    ports.changeSnapshots.acknowledgeAssignment = vi.fn(async (operationId) => {
      ackCount += 1;
      const target = ackCount === 1 ? ("codex" as const) : ("claude" as const);
      const snapshot = ackCount === 1 ? SNAPSHOT_A : SNAPSHOT_B;
      return {
        operationId,
        targetId: "mcp.bulk" as const,
        preconfigureOnly: false,
        state: "confirmed" as const,
        snapshotId: snapshot,
        changedIndices: [0],
        missingCount: 0,
        operations: [{ id: "alpha", target, enabled: false }],
      };
    });

    render(
      <FeatureProvider ports={ports}>
        <McpPage />
      </FeatureProvider>,
    );

    await screen.findByRole("heading", { name: "Alpha" });
    const matrix = await openMatrix(user);
    for (const label of [
      "Alpha · Codex",
      "Alpha · Claude Code",
      "Alpha · WorkBuddy",
    ]) {
      await user.click(matrix.getByRole("checkbox", { name: label }));
    }
    await user.click(matrix.getByRole("button", { name: "应用更改 (3)" }));

    // 确认前：Claude Code 变为未安装；WorkBuddy 外部已停用但目标文件冲突；仅 Codex 可写。
    mockReadiness(ports, {
      codex: "installed",
      "claude-code": "not_installed",
      workbuddy: "installed",
    });
    servers.alpha.apps.workbuddy = false;
    await user.click(matrix.getByRole("button", { name: "确认应用 (3)" }));

    const details = await matrix.findByRole("list", { name: "变更执行明细" });
    expect(matrix.getByText(/已应用 1 项，2 项未完成/)).toBeVisible();
    expect(details).toHaveTextContent("Alpha · WorkBuddy");
    expect(details).toHaveTextContent("冲突");
    expect(details).toHaveTextContent("Alpha · Claude Code");
    expect(details).toHaveTextContent("软件未安装");
    expect(matrix.getByTestId("matrix-draft-bar")).toHaveTextContent(
      "待变更 2 项",
    );
    expect(write).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({
        operations: [
          expect.objectContaining({
            id: "alpha",
            target: "codex",
            enabled: false,
          }),
        ],
      }),
    );
    expect(getUndoToastsSnapshot()).toEqual([
      expect.objectContaining({
        snapshotId: SNAPSHOT_A,
        apps: ["codex"],
      }),
    ]);

    // 恢复 Claude Code 安装状态并消除 WorkBuddy 冲突，逐目标核对与补执行。
    mockReadiness(ports, {
      codex: "installed",
      "claude-code": "installed",
      workbuddy: "installed",
    });
    verify.mockResolvedValueOnce(true);
    write.mockImplementationOnce(async (args) => {
      for (const op of args.operations ?? []) {
        servers[op.id].apps[op.target] = op.enabled;
      }
      return { snapshotId: SNAPSHOT_B, changedIndices: [0] };
    });

    await user.click(matrix.getByRole("button", { name: "应用更改 (2)" }));
    expect(matrix.getByText("仅核对")).toBeVisible();
    await user.click(matrix.getByRole("button", { name: "确认应用 (2)" }));

    expect(await matrix.findByText("已完成 1 项 MCP 分配变更。")).toBeVisible();
    expect(matrix.queryByTestId("matrix-draft-bar")).toBeNull();
    expect(verify).toHaveBeenCalledTimes(2);
    expect(write).toHaveBeenCalledTimes(2);
    expect(write.mock.calls[1][0].operations).toEqual([
      expect.objectContaining({
        id: "alpha",
        target: "claude",
        enabled: false,
      }),
    ]);
    expect(getUndoToastsSnapshot().map((toast) => toast.apps)).toEqual([
      ["codex"],
      ["claude"],
    ]);
  });

  it("矩阵双目标撤回发生部分落盘冲突后，后续重提将已撤回目标降级为只读核对、仅对失败目标重试", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { codex: "installed", "claude-code": "installed" });
    const servers: Record<string, McpServer> = {
      alpha: mcpFixture("alpha", "Alpha", ["codex", "claude"]),
    };
    ports.mcp.getAll = vi.fn(async () => cloneServers(servers));
    const verify = vi.fn(async () => true);
    ports.changeSnapshots.verifyAssignment = verify;

    let pendingRows: PendingAssignment[] = [];
    ports.changeSnapshots.pendingAssignments = vi.fn(async () => pendingRows);
    const ack = vi.fn(async (operationId: string) => {
      const match = pendingRows.find((row) => row.operationId === operationId);
      if (match) {
        pendingRows = [];
        return match;
      }
      return {
        operationId,
        targetId: "mcp.bulk" as const,
        preconfigureOnly: false,
        state: "confirmed" as const,
        snapshotId: SNAPSHOT_B,
        changedIndices: [0],
        missingCount: 0,
        operations: [
          { id: "alpha", target: "claude" as const, enabled: false },
        ],
      };
    });
    ports.changeSnapshots.acknowledgeAssignment = ack;

    const write = vi
      .fn<typeof ports.changeSnapshots.batchToggleMcpApp>()
      .mockImplementationOnce(async (args) => {
        // 部分失败：Codex 实际已撤回，Claude Code 未撤回，原生记为 conflict。
        servers.alpha.apps.codex = false;
        pendingRows = [
          {
            operationId: args.operationId!,
            targetId: "mcp.bulk",
            preconfigureOnly: false,
            state: "conflict",
            snapshotId: null,
            changedIndices: [],
            missingCount: 0,
            operations: [
              { id: "alpha", target: "codex", enabled: false },
              { id: "alpha", target: "claude", enabled: false },
            ],
          },
        ];
        throw new Error("partial target write conflict");
      })
      .mockImplementationOnce(async (args) => {
        for (const op of args.operations ?? []) {
          servers[op.id].apps[op.target] = op.enabled;
        }
        return { snapshotId: SNAPSHOT_B, changedIndices: [0] };
      });
    ports.changeSnapshots.batchToggleMcpApp = write;

    render(
      <FeatureProvider ports={ports}>
        <McpPage />
      </FeatureProvider>,
    );

    await screen.findByRole("heading", { name: "Alpha" });
    const matrix = await openMatrix(user);
    await user.click(matrix.getByRole("checkbox", { name: "Alpha · Codex" }));
    await user.click(
      matrix.getByRole("checkbox", { name: "Alpha · Claude Code" }),
    );
    await user.click(matrix.getByRole("button", { name: "应用更改 (2)" }));
    await user.click(matrix.getByRole("button", { name: "确认应用 (2)" }));

    expect(await matrix.findByText(/已应用 0 项，2 项未完成/)).toBeVisible();
    expect(getUndoToastsSnapshot()).toHaveLength(0);

    await user.click(matrix.getByRole("button", { name: "应用更改 (2)" }));
    expect(matrix.getByText("仅核对")).toBeVisible();
    await user.click(matrix.getByRole("button", { name: "确认应用 (2)" }));

    expect(await matrix.findByText("已完成 1 项 MCP 分配变更。")).toBeVisible();
    expect(verify).toHaveBeenCalledExactlyOnceWith(
      "mcp.bulk",
      expect.objectContaining({
        ids: ["alpha"],
        target: "codex",
        enabled: false,
      }),
    );
    expect(write).toHaveBeenCalledTimes(2);
    expect(write.mock.calls[1][0].operations).toEqual([
      expect.objectContaining({
        id: "alpha",
        target: "claude",
        enabled: false,
      }),
    ]);
    expect(getUndoToastsSnapshot()).toEqual([
      expect.objectContaining({
        snapshotId: SNAPSHOT_B,
        apps: ["claude"],
      }),
    ]);
  });

  it("跨目标单笔撤回丢包后仅单目标读回吻合时严禁提前确认，双目标均吻合后才解锁并发撤销", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { codex: "installed", "claude-code": "installed" });
    const servers: Record<string, McpServer> = {
      alpha: mcpFixture("alpha", "Alpha", ["codex", "claude"]),
    };
    ports.mcp.getAll = vi.fn(async () => cloneServers(servers));

    let capturedOpId = "";
    let pendingRows: PendingAssignment[] = [];
    ports.changeSnapshots.pendingAssignments = vi.fn(async () => pendingRows);
    const ack = vi.fn(async (operationId: string) => {
      const match = pendingRows.find((row) => row.operationId === operationId);
      pendingRows = [];
      return match ?? null;
    });
    ports.changeSnapshots.acknowledgeAssignment = ack;
    const write = vi.fn<typeof ports.changeSnapshots.batchToggleMcpApp>(
      async (args) => {
        capturedOpId = args.operationId!;
        servers.alpha.apps.codex = false;
        pendingRows = [
          {
            operationId: capturedOpId,
            targetId: "mcp.bulk",
            preconfigureOnly: false,
            state: "pending_verification",
            snapshotId: null,
            changedIndices: [],
            missingCount: 0,
            operations: [
              { id: "alpha", target: "codex", enabled: false },
              { id: "alpha", target: "claude", enabled: false },
            ],
          },
        ];
        throw new Error("response lost");
      },
    );
    ports.changeSnapshots.batchToggleMcpApp = write;

    render(
      <FeatureProvider ports={ports}>
        <McpPage />
      </FeatureProvider>,
    );

    await screen.findByRole("heading", { name: "Alpha" });
    const matrix = await openMatrix(user);
    const codexBox = matrix.getByRole("checkbox", { name: "Alpha · Codex" });
    const claudeBox = matrix.getByRole("checkbox", {
      name: "Alpha · Claude Code",
    });
    await user.click(codexBox);
    await user.click(claudeBox);
    await user.click(matrix.getByRole("button", { name: "应用更改 (2)" }));
    await user.click(matrix.getByRole("button", { name: "确认应用 (2)" }));

    await waitFor(() => expect(codexBox).toBeDisabled());
    expect(claudeBox).toBeDisabled();
    expect(ack).not.toHaveBeenCalled();
    expect(getUndoToastsSnapshot()).toHaveLength(0);

    // 原生回执变为 confirmed，但 Claude Code 读回仍为 true（未完全撤回）。
    pendingRows = [
      {
        operationId: capturedOpId,
        targetId: "mcp.bulk",
        preconfigureOnly: false,
        state: "confirmed",
        snapshotId: SNAPSHOT_A,
        changedIndices: [0, 1],
        missingCount: 0,
        operations: [
          { id: "alpha", target: "codex", enabled: false },
          { id: "alpha", target: "claude", enabled: false },
        ],
      },
    ];
    await user.click(screen.getByRole("button", { name: "重新读取分配结果" }));
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "重新读取分配结果" }),
      ).toBeEnabled(),
    );
    expect(ack).not.toHaveBeenCalled();
    expect(codexBox).toBeDisabled();
    expect(claudeBox).toBeDisabled();
    expect(getUndoToastsSnapshot()).toHaveLength(0);

    // Claude Code 读回最终收敛为 false 后，再次只读核对才确认并解锁。
    servers.alpha.apps.claude = false;
    await user.click(screen.getByRole("button", { name: "重新读取分配结果" }));
    await waitFor(() =>
      expect(ack).toHaveBeenCalledExactlyOnceWith(capturedOpId),
    );
    await waitFor(() => expect(codexBox).toBeEnabled());
    expect(claudeBox).toBeEnabled();
    expect(codexBox).not.toBeChecked();
    expect(claudeBox).not.toBeChecked();
    expect(getUndoToastsSnapshot()).toEqual([
      expect.objectContaining({
        snapshotId: SNAPSHOT_A,
        apps: ["codex", "claude"],
        summary: "批量更新 2 项 MCP 分配",
      }),
    ]);
    expect(write).toHaveBeenCalledOnce();
  });

  it("批量弹窗存在两个独立目标的待核对锁时，切换目标逐目标核对互不串扰", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { codex: "installed", "claude-code": "installed" });
    const servers: Record<string, McpServer> = {
      alpha: mcpFixture("alpha", "Alpha", ["codex", "claude"]),
    };
    ports.mcp.getAll = vi.fn(async () => cloneServers(servers));

    const opByTarget = new Map<string, string>();
    const assign = vi.fn(async (_kind, args: BatchAssignmentMutationArgs) => {
      opByTarget.set(args.target, args.operationId!);
      if (args.target === "codex") {
        servers.alpha.apps.codex = false;
      }
      throw new Error(`lost reply for ${args.target}`);
    });
    ports.changeSnapshots.assign = assign;
    ports.changeSnapshots.lookupAssignment = vi.fn(async (operationId) => {
      if (operationId === opByTarget.get("codex")) {
        return {
          operationId,
          snapshotId: SNAPSHOT_A,
          submittedCount: 1,
          confirmedNetChangedCount: 1,
          pendingVerificationCount: 0,
          conflictCount: 0,
          failedCount: 0,
          items: [{ id: "alpha", status: "confirmed" as const }],
        };
      }
      // Claude Code 未提交（null）且基线未变 -> 核对为失败解锁。
      return null;
    });

    render(
      <FeatureProvider ports={ports}>
        <McpPage />
      </FeatureProvider>,
    );

    await screen.findByRole("heading", { name: "Alpha" });
    await user.click(screen.getByRole("button", { name: "批量分配" }));
    const dialog = within(
      await screen.findByRole("dialog", { name: "MCP 批量分配" }),
    );
    const targetSelect = () =>
      dialog.getByRole("combobox", { name: "目标软件" });

    // 目标 1：Codex 停用丢包。
    await user.selectOptions(targetSelect(), "codex");
    await user.selectOptions(
      dialog.getByRole("combobox", { name: "分配操作" }),
      "disable",
    );
    await user.click(dialog.getByRole("checkbox", { name: "选择 Alpha" }));
    await user.click(dialog.getByRole("button", { name: "预览所选 · 1" }));
    await user.click(dialog.getByRole("button", { name: "确认执行 · 1" }));
    await dialog.findByRole("button", { name: "刷新核对" });

    // 目标 2：Claude Code 停用丢包。
    await user.click(dialog.getByRole("button", { name: "重新选择" }));
    await user.selectOptions(targetSelect(), "claude");
    await user.click(dialog.getByRole("checkbox", { name: "选择 Alpha" }));
    await user.click(dialog.getByRole("button", { name: "预览所选 · 1" }));
    await user.click(dialog.getByRole("button", { name: "确认执行 · 1" }));
    await dialog.findByRole("button", { name: "刷新核对" });
    expect(Object.keys(getBulkAssignmentPendingLocksSnapshot())).toHaveLength(
      2,
    );
    expect(getUndoToastsSnapshot()).toHaveLength(0);

    // 切回 Codex 单独核对：仅解锁 Codex 并发出 Codex 撤销入口，Claude Code 仍保持锁定。
    await user.click(dialog.getByRole("button", { name: "重新选择" }));
    await user.selectOptions(targetSelect(), "codex");
    expect(dialog.getByRole("checkbox", { name: "选择 Alpha" })).toBeDisabled();
    await user.click(dialog.getByRole("button", { name: "刷新核对" }));
    const codexResults = await dialog.findByRole("region", {
      name: "核对结果",
    });
    expect(codexResults).toHaveTextContent("已确认净变更 1 项");
    expect(getUndoToastsSnapshot()).toEqual([
      expect.objectContaining({
        snapshotId: SNAPSHOT_A,
        summary: "已为 Codex 停用 Alpha",
        apps: ["codex"],
      }),
    ]);
    expect(Object.values(getBulkAssignmentPendingLocksSnapshot())).toEqual([
      expect.objectContaining({ target: "claude", itemId: "alpha" }),
    ]);

    // 再切到 Claude Code 单独核对：确认未写入，解锁并报告失败 1 项，不补发写入或撤销。
    await user.selectOptions(targetSelect(), "claude");
    expect(dialog.getByRole("checkbox", { name: "选择 Alpha" })).toBeDisabled();
    await user.click(dialog.getByRole("button", { name: "刷新核对" }));
    const claudeResults = await dialog.findByRole("region", {
      name: "核对结果",
    });
    expect(claudeResults).toHaveTextContent("失败 1 项");
    expect(Object.keys(getBulkAssignmentPendingLocksSnapshot())).toHaveLength(
      0,
    );
    expect(getUndoToastsSnapshot()).toHaveLength(1);
    expect(assign).toHaveBeenCalledTimes(2);
  });
});

describe("FyAgent #514 AC-C4: 禁止未验证显示成功", () => {
  it("矩阵撤回后读回缺失目标布尔键（undefined）且无账本回执时，禁止误判为停用成功", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { codex: "installed" });
    const servers: Record<string, McpServer> = {
      alpha: mcpFixture("alpha", "Alpha", ["codex"]),
    };
    ports.mcp.getAll = vi.fn(async () => cloneServers(servers));
    ports.changeSnapshots.batchToggleMcpApp = vi.fn(async () => {
      // 模拟读回缺失 codex 布尔键（undefined）而非显式 false。
      Reflect.deleteProperty(servers.alpha.apps, "codex");
      return { snapshotId: SNAPSHOT_A };
    });
    ports.changeSnapshots.acknowledgeAssignment = vi.fn(async () => null);

    render(
      <FeatureProvider ports={ports}>
        <McpPage />
      </FeatureProvider>,
    );

    await screen.findByRole("heading", { name: "Alpha" });
    const matrix = await openMatrix(user);
    await user.click(matrix.getByRole("checkbox", { name: "Alpha · Codex" }));
    await user.click(matrix.getByRole("button", { name: "应用更改 (1)" }));
    await user.click(matrix.getByRole("button", { name: "确认应用 (1)" }));

    await waitFor(() =>
      expect(ports.changeSnapshots.batchToggleMcpApp).toHaveBeenCalledOnce(),
    );
    expect(matrix.queryByText(/已完成 1 项/)).toBeNull();
    expect(getUndoToastsSnapshot()).toHaveLength(0);
    expect(
      await matrix.findByRole("list", { name: "变更执行明细" }),
    ).toBeVisible();
  });

  it("矩阵写入返回空提交证据（snapshotId: null 且无账本回执）时，禁止仅凭读回值吻合显示成功", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { codex: "installed" });
    const servers: Record<string, McpServer> = {
      alpha: mcpFixture("alpha", "Alpha", ["codex"]),
    };
    ports.mcp.getAll = vi.fn(async () => cloneServers(servers));
    ports.changeSnapshots.batchToggleMcpApp = vi.fn(async () => {
      servers.alpha.apps.codex = false;
      return { snapshotId: null };
    });
    ports.changeSnapshots.acknowledgeAssignment = vi.fn(async () => null);

    render(
      <FeatureProvider ports={ports}>
        <McpPage />
      </FeatureProvider>,
    );

    await screen.findByRole("heading", { name: "Alpha" });
    const matrix = await openMatrix(user);
    await user.click(matrix.getByRole("checkbox", { name: "Alpha · Codex" }));
    await user.click(matrix.getByRole("button", { name: "应用更改 (1)" }));
    await user.click(matrix.getByRole("button", { name: "确认应用 (1)" }));

    await waitFor(() =>
      expect(ports.changeSnapshots.batchToggleMcpApp).toHaveBeenCalledOnce(),
    );
    expect(matrix.queryByText(/已完成 1 项/)).toBeNull();
    expect(getUndoToastsSnapshot()).toHaveLength(0);
    expect(
      await matrix.findByRole("list", { name: "变更执行明细" }),
    ).toBeVisible();
  });

  it.each([
    "snapshot-mismatch",
    "changed-indices-mismatch",
    "missing-ledger-with-indices",
  ] as const)(
    "矩阵写入响应与最终回执不一致（%s）时判冲突，禁止显示成功与撤销",
    async (scenario) => {
      const user = userEvent.setup();
      const ports = createBrowserFeaturePorts();
      mockReadiness(ports, { codex: "installed", "claude-code": "installed" });
      const servers: Record<string, McpServer> = {
        alpha: mcpFixture("alpha", "Alpha", ["codex"]),
        bravo: mcpFixture("bravo", "Bravo", ["claude"]),
      };
      ports.mcp.getAll = vi.fn(async () => cloneServers(servers));
      ports.changeSnapshots.batchToggleMcpApp = vi.fn(async () => {
        servers.alpha.apps.codex = false;
        servers.bravo.apps.claude = false;
        return { snapshotId: SNAPSHOT_A, changedIndices: [0] };
      });
      ports.changeSnapshots.acknowledgeAssignment = vi.fn(
        async (operationId) => {
          if (scenario === "missing-ledger-with-indices") return null;
          return {
            operationId,
            targetId: "mcp.bulk" as const,
            preconfigureOnly: false,
            state: "confirmed" as const,
            snapshotId:
              scenario === "snapshot-mismatch" ? SNAPSHOT_B : SNAPSHOT_A,
            changedIndices:
              scenario === "changed-indices-mismatch" ? [0, 1] : [0],
            missingCount: 0,
            operations: [
              { id: "alpha", target: "codex" as const, enabled: false },
              { id: "bravo", target: "claude" as const, enabled: false },
            ],
          };
        },
      );

      render(
        <FeatureProvider ports={ports}>
          <McpPage />
        </FeatureProvider>,
      );

      await screen.findByRole("heading", { name: "Alpha" });
      const matrix = await openMatrix(user);
      await user.click(matrix.getByRole("checkbox", { name: "Alpha · Codex" }));
      await user.click(
        matrix.getByRole("checkbox", { name: "Bravo · Claude Code" }),
      );
      await user.click(matrix.getByRole("button", { name: "应用更改 (2)" }));
      await user.click(matrix.getByRole("button", { name: "确认应用 (2)" }));

      const details = await matrix.findByRole("list", { name: "变更执行明细" });
      if (scenario === "missing-ledger-with-indices") {
        expect(details).toHaveTextContent("未能确认分配结果");
        expect(
          matrix.getByRole("checkbox", { name: "Alpha · Codex" }),
        ).toBeDisabled();
        expect(
          matrix.getByRole("checkbox", { name: "Bravo · Claude Code" }),
        ).toBeDisabled();
      } else {
        expect(details).toHaveTextContent("分配结果与当前配置不一致");
      }
      expect(matrix.queryByText(/已完成/)).toBeNull();
      expect(getUndoToastsSnapshot()).toHaveLength(0);
    },
  );

  it.each([
    "missing-flag",
    "still-enabled",
    "wrong-operation-id",
    "readback-throws",
  ] as const)(
    "批量弹窗撤回在未验证场景（%s）下禁止显示完成按钮与撤销提示",
    async (scenario) => {
      const user = userEvent.setup();
      const ports = createBrowserFeaturePorts();
      mockReadiness(ports, { codex: "installed" });
      const servers: Record<string, McpServer> = {
        alpha: mcpFixture("alpha", "Alpha", ["codex"]),
      };
      let failNextRead = false;
      ports.mcp.getAll = vi.fn(async () => {
        if (failNextRead) throw new Error("readback unavailable");
        return cloneServers(servers);
      });
      ports.changeSnapshots.assign = vi.fn(
        async (
          _kind,
          args: BatchAssignmentMutationArgs,
        ): Promise<BatchAssignmentMutationResponse> => {
          if (scenario === "missing-flag") {
            Reflect.deleteProperty(servers.alpha.apps, "codex");
          } else if (scenario === "wrong-operation-id") {
            servers.alpha.apps.codex = false;
          } else if (scenario === "readback-throws") {
            servers.alpha.apps.codex = false;
            failNextRead = true;
          }
          // "still-enabled" 故意不改 servers.alpha.apps.codex（仍为 true）。
          return {
            contractVersion: 2,
            operationId:
              scenario === "wrong-operation-id" ? OP_A : args.operationId,
            snapshotId: SNAPSHOT_A,
            submittedCount: 1,
            confirmedNetChangedCount: 1,
            pendingVerificationCount: 0,
            conflictCount: 0,
            failedCount: 0,
            items: [{ id: "alpha", status: "confirmed" }],
          };
        },
      );
      ports.changeSnapshots.acknowledgeAssignment = vi.fn(
        async (operationId) => ({
          operationId,
          targetId: "mcp.bulk" as const,
          preconfigureOnly: false,
          state: "confirmed" as const,
          snapshotId: SNAPSHOT_A,
          changedIndices: [0],
          missingCount: 0,
          operations: [
            { id: "alpha", target: "codex" as const, enabled: false },
          ],
        }),
      );

      render(
        <FeatureProvider ports={ports}>
          <McpPage />
        </FeatureProvider>,
      );

      await screen.findByRole("heading", { name: "Alpha" });
      await user.click(screen.getByRole("button", { name: "批量分配" }));
      const dialog = within(
        await screen.findByRole("dialog", { name: "MCP 批量分配" }),
      );
      await waitFor(() =>
        expect(dialog.getByRole("combobox", { name: "目标软件" })).toHaveValue(
          "codex",
        ),
      );
      await user.selectOptions(
        dialog.getByRole("combobox", { name: "分配操作" }),
        "disable",
      );
      await user.click(dialog.getByRole("checkbox", { name: "选择 Alpha" }));
      await user.click(dialog.getByRole("button", { name: "预览所选 · 1" }));
      await user.click(dialog.getByRole("button", { name: "确认执行 · 1" }));

      if (scenario === "missing-flag") {
        expect(
          await dialog.findByText(/存在冲突或只读项（1 项）/),
        ).toBeVisible();
      } else {
        expect(
          await dialog.findByRole("button", { name: "刷新核对" }),
        ).toBeVisible();
      }
      expect(dialog.queryByRole("button", { name: "完成" })).toBeNull();
      expect(dialog.queryByText(/已确认净变更 1 项/)).toBeNull();
      expect(getUndoToastsSnapshot()).toHaveLength(0);
    },
  );

  function bulkReceipt(
    operationId: string,
    overrides: Partial<PendingAssignment> = {},
  ): PendingAssignment {
    return {
      operationId,
      targetId: "mcp.bulk",
      preconfigureOnly: false,
      state: "confirmed",
      snapshotId: SNAPSHOT_A,
      changedIndices: [0],
      missingCount: 0,
      operations: [{ id: "alpha", target: "codex", enabled: false }],
      ...overrides,
    };
  }

  function createAlphaMatrixEnv() {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { codex: "installed", "claude-code": "installed" });
    const servers: Record<string, McpServer> = {
      alpha: mcpFixture("alpha", "Alpha", ["codex", "claude"], {
        gemini: true,
      }),
    };
    const rows: PendingAssignment[] = [];
    const list = vi.fn(async () => [...rows]);
    const ack = vi.fn(async (id: string) => {
      const idx = rows.findIndex((r) => r.operationId === id);
      return idx >= 0 ? (rows.splice(idx, 1)[0] ?? null) : null;
    });
    ports.mcp.getAll = vi.fn(async () => cloneServers(servers));
    ports.changeSnapshots.pendingAssignments = list;
    ports.changeSnapshots.acknowledgeAssignment = ack;
    const mount = () =>
      render(
        <FeatureProvider ports={ports}>
          <McpPage />
        </FeatureProvider>,
      );
    const stageCodexRevoke = async () => {
      mount();
      await screen.findByRole("heading", { name: "Alpha" });
      await waitFor(() => expect(list).toHaveBeenCalledOnce());
      const matrix = await openMatrix(user);
      const codexBox = matrix.getByRole("checkbox", { name: "Alpha · Codex" });
      await user.click(codexBox);
      await user.click(matrix.getByRole("button", { name: "应用更改 (1)" }));
      return {
        matrix,
        codexBox,
        confirm: () =>
          user.click(matrix.getByRole("button", { name: "确认应用 (1)" })),
      };
    };
    return { user, ports, servers, rows, list, ack, mount, stageCodexRevoke };
  }

  async function expectMatrixUnconfirmed(
    matrix: Awaited<ReturnType<typeof openMatrix>>,
  ) {
    expect(
      await matrix.findByRole("list", { name: "变更执行明细" }),
    ).toBeVisible();
    expect(matrix.queryByText(/已完成/)).toBeNull();
    expect(matrix.queryByText(/无需更改/)).toBeNull();
    expect(getUndoToastsSnapshot()).toHaveLength(0);
  }

  it.each(["untouched", "identity", "target"] as const)(
    "实际响应且有匹配 confirmed 账本时若读回异常（%s），不得绕过核账、报成功或补弹撤销",
    async (fault) => {
      const env = createAlphaMatrixEnv();
      env.ports.changeSnapshots.batchToggleMcpApp = vi.fn(async (args) => {
        if (fault !== "target") env.servers.alpha.apps.codex = false;
        if (fault === "untouched") env.servers.alpha.apps.gemini = false;
        if (fault === "identity") env.servers.alpha.description = "drifted";
        env.rows.splice(0, env.rows.length, bulkReceipt(args.operationId!));
        return { snapshotId: SNAPSHOT_A, changedIndices: [0] };
      });

      const { matrix, confirm } = await env.stageCodexRevoke();
      const ledgerBefore =
        env.list.mock.calls.length + env.ack.mock.calls.length;
      await confirm();

      await expectMatrixUnconfirmed(matrix);
      expect(
        env.list.mock.calls.length + env.ack.mock.calls.length,
      ).toBeGreaterThan(ledgerBefore);

      const listBeforeRemount = env.list.mock.calls.length;
      cleanup();
      env.mount();
      const claudeSwitch = await screen.findByRole("switch", {
        name: "Claude Code MCP 分配",
      });
      await waitFor(() =>
        expect(env.list.mock.calls.length).toBeGreaterThan(listBeforeRemount),
      );
      await waitFor(() => expect(claudeSwitch).toBeEnabled());
      expect(screen.queryByText(/已核对上次分配/)).toBeNull();
      expect(getUndoToastsSnapshot()).toHaveLength(0);
    },
  );

  it("矩阵撤回未确认且伴随非目标绑定读回漂移时不得绕过待核对锁，收敛后可恢复", async () => {
    const env = createAlphaMatrixEnv();
    let capturedOpId = "";
    env.ports.changeSnapshots.batchToggleMcpApp = vi.fn(async (args) => {
      capturedOpId = args.operationId!;
      env.servers.alpha.apps.codex = false;
      env.servers.alpha.apps.gemini = false;
      const pending = {
        state: "pending_verification" as const,
        snapshotId: null,
        changedIndices: [],
      };
      env.rows.splice(0, env.rows.length, bulkReceipt(capturedOpId, pending));
      throw new Error("response lost");
    });

    const { codexBox, confirm } = await env.stageCodexRevoke();
    await confirm();

    await waitFor(() => expect(codexBox).toBeDisabled());
    expect(env.ack).not.toHaveBeenCalled();
    expect(getUndoToastsSnapshot()).toHaveLength(0);
    const retryBtn = await screen.findByRole("button", {
      name: "重新读取分配结果",
    });

    env.rows.splice(0, env.rows.length, bulkReceipt(capturedOpId));
    await env.user.click(retryBtn);
    await waitFor(() => expect(retryBtn).toBeEnabled());
    expect(env.ack).not.toHaveBeenCalled();
    expect(codexBox).toBeDisabled();
    expect(getUndoToastsSnapshot()).toHaveLength(0);

    env.servers.alpha.apps.gemini = true;
    await env.user.click(retryBtn);
    await waitFor(() =>
      expect(env.ack).toHaveBeenCalledExactlyOnceWith(capturedOpId),
    );
    await waitFor(() => expect(codexBox).toBeEnabled());
    expect(codexBox).not.toBeChecked();
    expect(getUndoToastsSnapshot()).toEqual([
      expect.objectContaining({ snapshotId: SNAPSHOT_A, apps: ["codex"] }),
    ]);
  });

  it.each(["no-receipt", "bad-snap", "unchanged", "confirmed"] as const)(
    "矩阵响应缺省 changedIndices 时若回执异常（%s），禁止宣称已确认或弹出撤销",
    async (scenario) => {
      const env = createAlphaMatrixEnv();
      env.ports.changeSnapshots.batchToggleMcpApp = vi.fn(async () => {
        env.servers.alpha.apps.codex = false;
        return { snapshotId: scenario === "confirmed" ? null : SNAPSHOT_A };
      });
      env.ports.changeSnapshots.acknowledgeAssignment = vi.fn(async (opId) => {
        if (scenario === "no-receipt") return null;
        if (scenario === "unchanged") {
          return bulkReceipt(opId, {
            state: "unchanged",
            snapshotId: null,
            changedIndices: [],
          });
        }
        const snapshotId = scenario === "bad-snap" ? SNAPSHOT_B : SNAPSHOT_A;
        return bulkReceipt(opId, { snapshotId });
      });

      const { matrix, confirm } = await env.stageCodexRevoke();
      await confirm();
      await expectMatrixUnconfirmed(matrix);
    },
  );

  it("mismatch 首扫原生 pending_verification 且页面仍旧，重挂载后收到错 snapshotId 的 confirmed 时禁止投递与提前撤销", async () => {
    const env = createAlphaMatrixEnv();
    let capturedOpId = "";
    const deliver = vi.fn(async (record: PendingAssignment) => {
      const idx = env.rows.findIndex(
        (r) => r.operationId === record.operationId,
      );
      if (idx >= 0) env.rows.splice(idx, 1);
    });
    env.ports.changeSnapshots.confirmAssignmentDelivery = deliver;
    env.ack.mockImplementation(
      async (id) => env.rows.find((r) => r.operationId === id) ?? null,
    );
    env.ports.changeSnapshots.batchToggleMcpApp = vi.fn(async (args) => {
      capturedOpId = args.operationId!;
      env.rows.splice(
        0,
        env.rows.length,
        bulkReceipt(capturedOpId, {
          state: "pending_verification",
          snapshotId: null,
          changedIndices: [],
        }),
      );
      return { snapshotId: SNAPSHOT_A, changedIndices: [0] };
    });

    const { matrix, codexBox, confirm } = await env.stageCodexRevoke();
    await confirm();

    await expectMatrixUnconfirmed(matrix);
    await waitFor(() => expect(codexBox).toBeDisabled());
    expect(env.ack).not.toHaveBeenCalled();
    expect(deliver).not.toHaveBeenCalled();

    // 重挂载后页面读回已收敛，但原生 confirmed 回执携带错误的 snapshotId。
    env.servers.alpha.apps.codex = false;
    env.rows.splice(
      0,
      env.rows.length,
      bulkReceipt(capturedOpId, { snapshotId: SNAPSHOT_B }),
    );
    const listBeforeRemount = env.list.mock.calls.length;
    cleanup();
    env.mount();

    const claudeSwitch = await screen.findByRole("switch", {
      name: "Claude Code MCP 分配",
    });
    await waitFor(() =>
      expect(env.list.mock.calls.length).toBeGreaterThan(listBeforeRemount),
    );
    await waitFor(() => expect(claudeSwitch).toBeEnabled());

    expect(deliver).not.toHaveBeenCalled();
    expect(getUndoToastsSnapshot()).toHaveLength(0);
    expect(screen.queryByText(/已核对上次分配/)).toBeNull();
    expect(
      screen.getByRole("switch", { name: "Codex MCP 分配" }),
    ).toBeDisabled();
  });

  it.each(["bad-snap", "no-receipt", "no-receipt-edited"] as const)(
    "mcp.bulk 响应有 snapshotId 无 changedIndices 且直连 ack 超时后，重扫（%s）不得错投递且无记录时应解锁",
    async (scenario) => {
      const env = createAlphaMatrixEnv();
      let capturedOpId = "";
      const deliver = vi.fn(async (record: PendingAssignment) => {
        const idx = env.rows.findIndex(
          (r) => r.operationId === record.operationId,
        );
        if (idx >= 0) env.rows.splice(idx, 1);
      });
      env.ports.changeSnapshots.confirmAssignmentDelivery = deliver;
      env.ack
        .mockRejectedValueOnce(new Error("ack timeout"))
        .mockImplementation(
          async (id) => env.rows.find((r) => r.operationId === id) ?? null,
        );
      env.ports.changeSnapshots.batchToggleMcpApp = vi.fn(async (args) => {
        capturedOpId = args.operationId!;
        env.servers.alpha.apps.codex = false;
        if (scenario === "bad-snap") {
          env.rows.splice(
            0,
            env.rows.length,
            bulkReceipt(capturedOpId, { snapshotId: SNAPSHOT_B }),
          );
        }
        return { snapshotId: SNAPSHOT_A };
      });

      const { matrix, codexBox, confirm } = await env.stageCodexRevoke();
      await confirm();

      await expectMatrixUnconfirmed(matrix);
      await waitFor(() => expect(codexBox).toBeDisabled());
      expect(deliver).not.toHaveBeenCalled();
      const retryBtn = await screen.findByRole("button", {
        name: "重新读取分配结果",
      });

      if (scenario === "no-receipt-edited") env.servers.alpha.apps.codex = true;
      const listBeforeScan = env.list.mock.calls.length;
      await env.user.click(retryBtn);
      await waitFor(() =>
        expect(env.list.mock.calls.length).toBeGreaterThan(listBeforeScan),
      );
      await waitFor(() =>
        expect(
          matrix.getByRole("checkbox", { name: "Alpha · Claude Code" }),
        ).toBeEnabled(),
      );

      expect(deliver).not.toHaveBeenCalled();
      expect(getUndoToastsSnapshot()).toHaveLength(0);
      expect(screen.queryByText(/已核对上次分配/)).toBeNull();
      if (scenario === "bad-snap") {
        expect(codexBox).toBeDisabled();
      } else {
        expect(codexBox).toBeEnabled();
        expect(getBulkAssignmentPendingLocksSnapshot()).toEqual({});
      }
    },
  );
});
