import { act, cleanup, render, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  bulkAssignmentPendingLockKey,
  createBulkAssignmentPendingLock,
  executeBatchAssignmentWithSnapshot,
  getBulkAssignmentPendingLocksSnapshot,
  reconcilePendingAssignment,
  reconstructBulkAssignmentVerificationPlans,
  resetBulkAssignmentPendingLocks,
  runTrackedBulkAssignmentExecution,
  upsertBulkAssignmentPendingLocks,
  type BulkAssignmentItem,
  type BulkAssignmentPlan,
  type McpAuditTargetId,
} from "@/shared/features/bulk-assignment";
import { sameAssignmentApps } from "@/shared/features/bulk-assignment-matching";
import {
  isConsistentPendingAssignment,
  isValidPendingAssignment,
  type PendingAssignment,
} from "@/shared/features/change-snapshots";
import {
  getUndoToastsSnapshot,
  resetUndoToastStore,
} from "@/shared/features/change-snapshots-ui/undoToastStore";
import {
  assignmentTargetLabel,
  executeTrackedAssignment,
  rejectUninstalledMatrixTargets,
} from "@/shared/features/controls/useAssignmentActions";
import {
  useAssignmentRecovery,
  type AssignmentRecovery,
} from "@/shared/features/controls/useAssignmentRecovery";
import {
  createAssignments,
  createMcpAssignments,
} from "@/shared/features/types";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { mockReadiness } from "./assignmentReadiness";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

const OP_1 = "51410000-0000-4000-8000-000000000001";
const OP_2 = "51410000-0000-4000-8000-000000000002";
const SNAP_A = "51410000-0000-4000-8000-000000000011";
const SNAP_B = "51410000-0000-4000-8000-000000000012";
const DELIVERY_ID = "a".repeat(64);

beforeEach(() => {
  invoke.mockReset();
});

afterEach(() => {
  cleanup();
  resetUndoToastStore();
  resetBulkAssignmentPendingLocks();
});

function mcpItem(
  id: string,
  apps: Record<string, boolean | undefined>,
  name = id,
): BulkAssignmentItem {
  return {
    id,
    name,
    identity: JSON.stringify({ id, name, server: { command: "npx" } }),
    apps,
    verifyLiveState: true,
  };
}

describe("FyAgent #514 AC-C4: 7+2 MCP 票据/回执解析与域隔离", () => {
  it("isValidPendingAssignment 接受 MCP 7+2 目标（含旧 7 目标），拒绝 Skills 扩展及 openclaw/omp", () => {
    const base: PendingAssignment = {
      operationId: OP_1,
      targetId: "mcp.bulk",
      preconfigureOnly: false,
      state: "pending_verification",
      snapshotId: null,
      changedIndices: [],
      missingCount: 0,
      operations: [{ id: "alpha", target: "codex", enabled: false }],
    };

    expect(isValidPendingAssignment(base, "mcp")).toBe(true);
    expect(
      isValidPendingAssignment(
        {
          ...base,
          targetId: "mcp.toggle",
          operations: [{ id: "alpha", target: "gemini", enabled: false }],
        },
        "mcp",
      ),
    ).toBe(true);
    expect(
      isValidPendingAssignment(
        {
          ...base,
          state: "confirmed",
          snapshotId: SNAP_A,
          changedIndices: [0, 1],
          operations: [
            { id: "alpha", target: "gemini", enabled: false },
            { id: "alpha", target: "hermes", enabled: false },
          ],
        },
        "mcp",
      ),
    ).toBe(true);

    // Skills 严格保持 7 目标，不接受 gemini/hermes
    for (const extended of ["gemini", "hermes"] as const) {
      expect(
        isValidPendingAssignment(
          {
            ...base,
            targetId: "skill.bulk",
            operations: [{ id: "s1", target: extended, enabled: false }],
          },
          "skill",
        ),
      ).toBe(false);
    }

    // 闭集拒绝 openclaw / omp / claude-desktop
    for (const forbidden of ["openclaw", "omp", "claude-desktop"]) {
      expect(
        isValidPendingAssignment(
          {
            ...base,
            operations: [
              { id: "alpha", target: forbidden as never, enabled: false },
            ],
          },
          "mcp",
        ),
      ).toBe(false);
      expect(
        isValidPendingAssignment(
          {
            ...base,
            targetId: "skill.bulk",
            operations: [
              { id: "s1", target: forbidden as never, enabled: false },
            ],
          },
          "skill",
        ),
      ).toBe(false);
    }
  });

  it("Tauri pendingAssignments 与 acknowledgeAssignment 接受 MCP gemini/hermes 并拒绝 Skills 扩展及 openclaw/omp", async () => {
    const {
      pendingAssignments,
      acknowledgeAssignment,
      confirmAssignmentDelivery,
    } = await import(
      "@/shared/platform/tauri/feature-ports/pendingAssignments"
    );

    const mcpExtendedConfirmed = {
      operationId: OP_1,
      targetId: "mcp.bulk" as const,
      preconfigureOnly: false,
      state: "confirmed" as const,
      snapshotId: SNAP_A,
      changedIndices: [0, 1],
      missingCount: 0,
      operations: [
        { id: "legacy", target: "gemini" as const, enabled: false },
        { id: "legacy", target: "hermes" as const, enabled: false },
      ],
    };

    invoke
      .mockResolvedValueOnce([mcpExtendedConfirmed])
      .mockResolvedValueOnce({
        operationId: OP_1,
        acknowledged: true,
        deliveryId: DELIVERY_ID,
        record: mcpExtendedConfirmed,
      })
      .mockResolvedValueOnce({
        operationId: OP_1,
        delivered: true,
        deliveryId: DELIVERY_ID,
      });

    await expect(pendingAssignments("mcp")).resolves.toEqual([
      mcpExtendedConfirmed,
    ]);
    const acked = await acknowledgeAssignment(OP_1);
    expect(acked).toEqual(mcpExtendedConfirmed);
    await expect(confirmAssignmentDelivery(acked)).resolves.toBeUndefined();

    // 拒绝 Skills 的 gemini/hermes
    for (const target of ["gemini", "hermes"]) {
      invoke.mockResolvedValueOnce([
        {
          ...mcpExtendedConfirmed,
          targetId: "skill.bulk",
          changedIndices: [0],
          operations: [{ id: "s1", target, enabled: false }],
        },
      ]);
      await expect(pendingAssignments("skill")).rejects.toThrow();

      invoke.mockResolvedValueOnce({
        operationId: OP_1,
        acknowledged: true,
        deliveryId: DELIVERY_ID,
        record: {
          ...mcpExtendedConfirmed,
          targetId: "skill.bulk",
          changedIndices: [0],
          operations: [{ id: "s1", target, enabled: false }],
        },
      });
      await expect(acknowledgeAssignment(OP_1)).rejects.toThrow();
    }

    // 拒绝 MCP 的 openclaw / omp
    for (const target of ["openclaw", "omp"]) {
      invoke.mockResolvedValueOnce([
        {
          ...mcpExtendedConfirmed,
          changedIndices: [0],
          operations: [{ id: "legacy", target, enabled: false }],
        },
      ]);
      await expect(pendingAssignments("mcp")).rejects.toThrow();
    }
  });

  it("isConsistentPendingAssignment 拒绝同一编号下相互矛盾的 confirmed snapshotId 或 changedIndices", () => {
    const first: PendingAssignment = {
      operationId: OP_1,
      targetId: "mcp.bulk",
      preconfigureOnly: false,
      state: "confirmed",
      snapshotId: SNAP_A,
      changedIndices: [0],
      missingCount: 0,
      operations: [
        { id: "alpha", target: "gemini", enabled: false },
        { id: "alpha", target: "hermes", enabled: false },
      ],
    };

    expect(
      isConsistentPendingAssignment(first, { ...first, snapshotId: SNAP_B }),
    ).toBe(false);
    expect(
      isConsistentPendingAssignment(first, { ...first, changedIndices: [1] }),
    ).toBe(false);
    // 顺序变化但变更集合与 snapshotId 一致仍有效
    expect(
      isConsistentPendingAssignment(first, {
        ...first,
        changedIndices: [1],
        operations: [first.operations[1], first.operations[0]],
      }),
    ).toBe(true);
  });
});

describe("FyAgent #514 AC-C4: MCP 锁基线重建、旧 7 目标兼容与闭集守卫", () => {
  it("MCP 挂起锁保留 7+2 基线，读回清除或缺失 gemini/hermes 时判 conflict 且旧 7 目标记录兼容", async () => {
    const item9 = mcpItem("alpha", {
      ...createMcpAssignments(["codex"]),
      gemini: true,
      hermes: true,
    });
    const plan9: BulkAssignmentPlan = {
      target: "codex",
      enabled: false,
      operationId: OP_1,
      items: [item9],
    };
    const lock9 = createBulkAssignmentPendingLock(
      "MCP",
      plan9,
      item9,
      "response_lost",
    );
    expect(lock9.baselineApps.gemini).toBe(true);
    expect(lock9.baselineApps.hermes).toBe(true);

    // 1. 丢包期间后端误清空 gemini -> 必须判 conflict
    const liveCorrupted = mcpItem("alpha", {
      ...createMcpAssignments([]),
      gemini: false,
      hermes: true,
    });
    const [batchCorrupted] = reconstructBulkAssignmentVerificationPlans(
      [lock9],
      [liveCorrupted],
    );
    expect(batchCorrupted.plan.items[0].apps.gemini).toBe(true);
    const resCorrupted = await reconcilePendingAssignment(
      batchCorrupted.plan,
      batchCorrupted.pendingIds,
      async () => [liveCorrupted],
      async (operationId) => ({
        operationId,
        snapshotId: SNAP_A,
        items: [{ id: "alpha", status: "confirmed" }],
      }),
    );
    expect(resCorrupted[0]?.status).toBe("conflict");

    // 2. 丢包期间后端删除 gemini 键（undefined）-> 绝不当显式 false，判 conflict
    const liveDeletedGemini = mcpItem("alpha", {
      ...createMcpAssignments([]),
      hermes: true,
    });
    const [batchDeleted] = reconstructBulkAssignmentVerificationPlans(
      [lock9],
      [liveDeletedGemini],
    );
    const resDeleted = await reconcilePendingAssignment(
      batchDeleted.plan,
      batchDeleted.pendingIds,
      async () => [liveDeletedGemini],
      async (operationId) => ({
        operationId,
        snapshotId: SNAP_A,
        items: [{ id: "alpha", status: "confirmed" }],
      }),
    );
    expect(resDeleted[0]?.status).toBe("conflict");

    // 3. 兼容旧 7 目标记录：基线无 gemini/hermes，读回仍为 7 目标且目标键显式翻转为 false -> confirmed
    const item7 = mcpItem("legacy7", createMcpAssignments(["codex"]));
    const plan7: BulkAssignmentPlan = {
      target: "codex",
      enabled: false,
      operationId: OP_2,
      items: [item7],
    };
    const lock7 = createBulkAssignmentPendingLock(
      "MCP",
      plan7,
      item7,
      "response_lost",
    );
    expect(
      Object.prototype.hasOwnProperty.call(lock7.baselineApps, "gemini"),
    ).toBe(false);
    expect(
      Object.prototype.hasOwnProperty.call(lock7.baselineApps, "hermes"),
    ).toBe(false);
    const live7 = mcpItem("legacy7", createMcpAssignments([]));
    const [batch7] = reconstructBulkAssignmentVerificationPlans(
      [lock7],
      [live7],
    );
    const res7 = await reconcilePendingAssignment(
      batch7.plan,
      batch7.pendingIds,
      async () => [live7],
      async (operationId) => ({
        operationId,
        snapshotId: SNAP_B,
        items: [{ id: "legacy7", status: "confirmed" }],
      }),
    );
    expect(res7[0]?.status).toBe("confirmed");

    // 4. 旧 7 目标基线不得把读回缺失目标键（undefined）当显式 false
    const live7MissingCodex = mcpItem("legacy7", createMcpAssignments([]));
    Reflect.deleteProperty(live7MissingCodex.apps, "codex");
    const res7Missing = await reconcilePendingAssignment(
      batch7.plan,
      batch7.pendingIds,
      async () => [live7MissingCodex],
      async (operationId) => ({
        operationId,
        snapshotId: SNAP_B,
        items: [{ id: "legacy7", status: "confirmed" }],
      }),
    );
    expect(res7Missing[0]?.status).toBe("conflict");
  });

  it("MCP 针对 gemini 的挂起锁仅在显式 false 且未损 hermes 时确认；拒绝 openclaw/omp 与 Skills 扩展", async () => {
    const item9 = mcpItem("legacy", {
      ...createMcpAssignments(["codex"]),
      gemini: true,
      hermes: true,
    });
    const geminiPlan: BulkAssignmentPlan<McpAuditTargetId> = {
      target: "gemini",
      enabled: false,
      operationId: OP_1,
      items: [item9],
    };
    const lock = createBulkAssignmentPendingLock(
      "MCP",
      geminiPlan,
      item9,
      "response_lost",
    );
    const liveOk = mcpItem("legacy", {
      ...createMcpAssignments(["codex"]),
      gemini: false,
      hermes: true,
    });
    const [batch] = reconstructBulkAssignmentVerificationPlans(
      [lock],
      [liveOk],
    );
    const ok = await reconcilePendingAssignment(
      batch.plan,
      batch.pendingIds,
      async () => [liveOk],
      async (operationId) => ({
        operationId,
        snapshotId: SNAP_A,
        items: [{ id: "legacy", status: "confirmed" }],
      }),
    );
    expect(ok[0]).toMatchObject({
      id: "legacy",
      target: "gemini",
      status: "confirmed",
    });

    // openclaw / omp 在执行与对账边界均拒绝，不落锁不写盘
    for (const forbidden of ["openclaw", "omp"]) {
      const mutate = vi.fn();
      const forbiddenPlan: BulkAssignmentPlan<McpAuditTargetId> = {
        target: forbidden as McpAuditTargetId,
        enabled: false,
        operationId: OP_2,
        items: [item9],
      };
      const execOut = await executeBatchAssignmentWithSnapshot(
        forbiddenPlan,
        async () => [item9],
        mutate,
      );
      expect(mutate).not.toHaveBeenCalled();
      expect(execOut.results[0]?.status).toBe("conflict");
      expect(execOut.canNotifyUndo).toBe(false);

      const tracked = await runTrackedBulkAssignmentExecution({
        kind: "MCP",
        plan: forbiddenPlan,
        execute: mutate,
      });
      expect(mutate).not.toHaveBeenCalled();
      expect(tracked.summary.conflictCount).toBe(1);
      expect(getBulkAssignmentPendingLocksSnapshot()).toEqual({});
    }

    // Skills 不误用扩展：不接受 gemini/hermes 锁或执行，仍保留其既有兼容键
    const skillItem = mcpItem("sk1", {
      ...createAssignments(["codex"]),
      gemini: true,
    });
    const skillLock = createBulkAssignmentPendingLock(
      "Skills",
      {
        target: "codex",
        enabled: false,
        operationId: OP_1,
        items: [skillItem],
      },
      skillItem,
      "response_lost",
    );
    expect(
      Object.prototype.hasOwnProperty.call(skillLock.baselineApps, "gemini"),
    ).toBe(false);
    upsertBulkAssignmentPendingLocks([
      createBulkAssignmentPendingLock(
        "Skills",
        {
          target: "gemini" as McpAuditTargetId,
          enabled: false,
          operationId: OP_2,
          items: [skillItem],
        },
        skillItem,
        "response_lost",
      ),
    ]);
    expect(getBulkAssignmentPendingLocksSnapshot()).toEqual({});
    expect(sameAssignmentApps({ codex: false }, { codex: undefined })).toBe(
      false,
    );
  });
});

describe("FyAgent #514 AC-C4: useAssignmentRecovery 与 useAssignmentActions 逐目标恢复", () => {
  it("MCP 恢复对 gemini/hermes 撤回加锁、逐目标核对显式 false、阻止缺失键冒充成功并在收敛后释放与发撤销", async () => {
    const ports = createBrowserFeaturePorts();
    const state: Record<string, boolean | undefined> = {
      ...createMcpAssignments(["codex"]),
      gemini: true,
      hermes: true,
    };
    const readPage = vi.fn(async () => [
      mcpItem("legacy", { ...state }, "Legacy MCP"),
    ]);
    let rows: PendingAssignment[] = [
      {
        operationId: OP_1,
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
      },
    ];
    ports.changeSnapshots.pendingAssignments = vi.fn(async () => rows);
    const ack = vi.fn(
      async (id: string) => rows.find((row) => row.operationId === id) ?? null,
    );
    ports.changeSnapshots.acknowledgeAssignment = ack;

    let api!: AssignmentRecovery;
    function Harness() {
      api = useAssignmentRecovery("MCP", ports.changeSnapshots, readPage);
      return null;
    }
    render(<Harness />);
    await waitFor(() => expect(api.blocked).toBe(false));

    // 启动即锁住 gemini 和 hermes，不锁 codex
    const initialLocks = getBulkAssignmentPendingLocksSnapshot();
    expect(
      Object.prototype.hasOwnProperty.call(
        initialLocks,
        bulkAssignmentPendingLockKey("MCP", "gemini", "legacy"),
      ),
    ).toBe(true);
    expect(
      Object.prototype.hasOwnProperty.call(
        initialLocks,
        bulkAssignmentPendingLockKey("MCP", "hermes", "legacy"),
      ),
    ).toBe(true);
    expect(
      Object.prototype.hasOwnProperty.call(
        initialLocks,
        bulkAssignmentPendingLockKey("MCP", "codex", "legacy"),
      ),
    ).toBe(false);

    // 后端返回 confirmed，但 gemini 缺失（undefined）且 hermes=false -> 禁止确认
    rows = [
      {
        ...rows[0],
        state: "confirmed",
        snapshotId: SNAP_A,
        changedIndices: [0, 1],
      },
    ];
    delete state.gemini;
    state.hermes = false;
    await act(async () => {
      await api.scan();
    });
    expect(ack).not.toHaveBeenCalled();
    expect(getUndoToastsSnapshot()).toHaveLength(0);

    // 仅当 gemini 和 hermes 均显式读回 false，才 ack、解锁并发撤销
    state.gemini = false;
    await act(async () => {
      await api.scan();
    });
    expect(ack).toHaveBeenCalledExactlyOnceWith(OP_1);
    expect(getBulkAssignmentPendingLocksSnapshot()).toEqual({});
    expect(getUndoToastsSnapshot()).toEqual([
      expect.objectContaining({
        snapshotId: SNAP_A,
        apps: ["gemini", "hermes"],
        summary: "批量更新 2 项 MCP 分配",
      }),
    ]);
  });

  it("单目标 gemini 恢复使用可读标签 Gemini，且同会话挂起锁若未触碰目标被清空则拒绝 confirmed", async () => {
    const ports = createBrowserFeaturePorts();
    const state: Record<string, boolean | undefined> = {
      ...createMcpAssignments(["codex"]),
      gemini: true,
      hermes: true,
    };
    const readPage = vi.fn(async () => [
      mcpItem("legacy", { ...state }, "Legacy MCP"),
    ]);
    let rows: PendingAssignment[] = [];
    ports.changeSnapshots.pendingAssignments = vi.fn(async () => rows);
    const ack = vi.fn(
      async (id: string) => rows.find((row) => row.operationId === id) ?? null,
    );
    ports.changeSnapshots.acknowledgeAssignment = ack;

    let api!: AssignmentRecovery;
    function Harness() {
      api = useAssignmentRecovery("MCP", ports.changeSnapshots, readPage);
      return null;
    }
    render(<Harness />);
    await waitFor(() => expect(api.blocked).toBe(false));

    // 同会话锁基线含 gemini=true, hermes=true；丢包后后端清除了未触碰的 hermes=false
    const baseItem = mcpItem("legacy", { ...state }, "Legacy MCP");
    upsertBulkAssignmentPendingLocks([
      createBulkAssignmentPendingLock(
        "MCP",
        {
          target: "codex",
          enabled: false,
          operationId: OP_1,
          items: [baseItem],
        },
        baseItem,
        "response_lost",
      ),
    ]);
    state.codex = false;
    state.hermes = false;
    rows = [
      {
        operationId: OP_1,
        targetId: "mcp.toggle",
        preconfigureOnly: false,
        state: "confirmed",
        snapshotId: SNAP_A,
        changedIndices: [0],
        missingCount: 0,
        operations: [{ id: "legacy", target: "codex", enabled: false }],
      },
    ];
    await act(async () => {
      await api.scan();
    });
    expect(ack).not.toHaveBeenCalled();
    expect(getUndoToastsSnapshot()).toHaveLength(0);

    // 另一笔独立单目标 gemini 撤回（重启无本地基线），读回显式 false 后使用可读标签 "Gemini"
    resetBulkAssignmentPendingLocks();
    state.gemini = false;
    rows = [
      {
        operationId: OP_2,
        targetId: "mcp.bulk",
        preconfigureOnly: false,
        state: "confirmed",
        snapshotId: SNAP_B,
        changedIndices: [0],
        missingCount: 0,
        operations: [{ id: "legacy", target: "gemini", enabled: false }],
      },
    ];
    await act(async () => {
      await api.scan();
    });
    expect(ack).toHaveBeenCalledExactlyOnceWith(OP_2);
    expect(getUndoToastsSnapshot()).toEqual([
      expect.objectContaining({
        snapshotId: SNAP_B,
        apps: ["gemini"],
        summary: "已为 Gemini 停用 Legacy MCP",
      }),
    ]);
  });

  it("executeTrackedAssignment 拒绝不一致的过期 snapshotId 确认，且 rejectUninstalledMatrixTargets 放行 gemini/hermes 撤回并拦截启用", async () => {
    expect(assignmentTargetLabel("gemini")).toBe("Gemini");
    expect(assignmentTargetLabel("hermes")).toBe("Hermes");

    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, {
      codex: "installed",
      "claude-code": "not_installed",
    });

    const failed: Array<{ itemId: string; targetId: string; reason?: string }> =
      [];
    const allowed = await rejectUninstalledMatrixTargets(
      ports,
      [
        {
          target: "gemini" as const,
          change: {
            itemId: "legacy",
            itemName: "Legacy",
            targetLabel: "Gemini",
            enabled: false,
          },
        },
        {
          target: "hermes" as const,
          change: {
            itemId: "legacy",
            itemName: "Legacy",
            targetLabel: "Hermes",
            enabled: true,
          },
        },
        {
          target: "claude" as const,
          change: {
            itemId: "legacy",
            itemName: "Legacy",
            targetLabel: "Claude Code",
            enabled: false,
          },
        },
      ],
      failed,
    );
    expect(allowed.map((row) => row.target)).toEqual(["gemini"]);
    expect(failed.map((row) => row.targetId)).toEqual(["hermes", "claude"]);

    // 过期/不匹配的 ack snapshotId 不得冒充确认成功
    const serverApps = {
      ...createMcpAssignments(["codex"]),
      gemini: true,
      hermes: true,
    };
    const readItems = vi.fn(async () => [
      mcpItem("alpha", { ...serverApps }, "Alpha"),
    ]);
    ports.changeSnapshots.pendingAssignments = vi.fn(async () => []);
    ports.changeSnapshots.assign = vi.fn(async (_kind, args) => {
      serverApps.codex = false;
      return {
        contractVersion: 2,
        operationId: args.operationId,
        snapshotId: SNAP_A,
        submittedCount: 1,
        confirmedNetChangedCount: 1,
        pendingVerificationCount: 0,
        conflictCount: 0,
        failedCount: 0,
        items: [{ id: "alpha", status: "confirmed" as const }],
      };
    });
    ports.changeSnapshots.acknowledgeAssignment = vi.fn(async (opId) => ({
      operationId: opId,
      targetId: "mcp.toggle" as const,
      preconfigureOnly: false,
      state: "confirmed" as const,
      snapshotId: SNAP_B, // 与写入回执 SNAP_A 冲突
      changedIndices: [0],
      missingCount: 0,
      operations: [{ id: "alpha", target: "codex" as const, enabled: false }],
    }));

    let api!: AssignmentRecovery;
    function Harness() {
      api = useAssignmentRecovery("MCP", ports.changeSnapshots, readItems);
      return null;
    }
    render(<Harness />);
    await waitFor(() => expect(api.blocked).toBe(false));

    const outcomeBox: {
      current: Awaited<ReturnType<typeof executeTrackedAssignment>>;
    } = { current: null };
    await act(async () => {
      outcomeBox.current = await executeTrackedAssignment(
        "MCP",
        {
          target: "codex",
          enabled: false,
          operationId: OP_1,
          items: [mcpItem("alpha", { ...serverApps }, "Alpha")],
        },
        ports,
        readItems,
        api,
      );
    });
    expect(outcomeBox.current?.results[0]?.status).toBe("pending_verification");
    expect(outcomeBox.current?.canNotifyUndo).toBe(false);
    expect(outcomeBox.current?.snapshotId).toBeNull();
    expect(getUndoToastsSnapshot()).toHaveLength(0);
  });
});
