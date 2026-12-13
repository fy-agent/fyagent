import { mockReadiness, readinessFixture } from "./assignmentReadiness";
import {
  act,
  cleanup,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import { isValidMcpPreconfiguredTargets } from "@/shared/features/mcp";
import { McpPage } from "@/pages/mcp/Page";
import type { AgentInstallState } from "@/shared/features/agent-install-readiness";
import {
  getBulkAssignmentPendingLocksSnapshot,
  resetBulkAssignmentPendingLocks,
  type BatchAssignmentMutationArgs,
  type BatchAssignmentMutationResponse,
} from "@/shared/features/bulk-assignment";
import {
  getUndoToastsSnapshot,
  resetUndoToastStore,
} from "@/shared/features/change-snapshots-ui/undoToastStore";
import { FeatureProvider } from "@/shared/features/provider";
import { createMcpAssignments, type McpServer } from "@/shared/features/types";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";

const UUID_V4_RE =
  /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/u;

afterEach(() => {
  cleanup();
  resetUndoToastStore();
  resetBulkAssignmentPendingLocks();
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

it("accepts only unique closed target IDs for MCP preferences and permits legacy absence", () => {
  expect(isValidMcpPreconfiguredTargets(undefined)).toBe(true);
  expect(isValidMcpPreconfiguredTargets(["codex", "claude"])).toBe(true);
  for (const invalid of [null, {}, ["codex", "codex"], ["other"], [{}]]) {
    expect(isValidMcpPreconfiguredTargets(invalid)).toBe(false);
  }
});

describe("McpPage bulk & single assignment execution and reconciliation (#499 AC-1..4)", () => {
  it("routes single MCP toggle through assign('mcp.toggle') with UUID operationId & config identity, emits one named Undo Toast without duplicate success toast", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    const SNAPSHOT_ID = "44444444-4444-4444-8444-444444444444";

    let servers: Record<string, McpServer> = {
      "memory-demo": mcpFixture("memory-demo", "memory-demo", []),
    };

    mockReadiness(ports, { codex: "installed" });
    ports.mcp.getAll = vi.fn(async () =>
      Object.fromEntries(
        Object.entries(servers).map(([key, server]) => [
          key,
          { ...server, apps: { ...server.apps } },
        ]),
      ),
    );
    const legacyToggle = vi.spyOn(ports.mcp, "toggleApp");
    const assign = vi.fn(
      async (
        _kind: "mcp.bulk" | "mcp.toggle" | "skill.bulk",
        args: BatchAssignmentMutationArgs,
      ): Promise<BatchAssignmentMutationResponse> => {
        for (const id of args.ids) {
          servers = {
            ...servers,
            [id]: {
              ...servers[id],
              apps: { ...servers[id].apps, [args.target]: args.enabled },
            },
          };
        }
        return {
          snapshotId: SNAPSHOT_ID,
          contractVersion: 2,
          operationId: args.operationId,
          submittedCount: 1,
          confirmedNetChangedCount: 1,
          pendingVerificationCount: 0,
          conflictCount: 0,
          failedCount: 0,
          items: [{ id: "memory-demo", status: "confirmed" }],
        };
      },
    );
    ports.changeSnapshots.assign = assign;
    ports.changeSnapshots.acknowledgeAssignment = vi.fn(async (opId) => ({
      operationId: opId,
      targetId: "mcp.toggle" as const,
      preconfigureOnly: false,
      state: "confirmed" as const,
      snapshotId: SNAPSHOT_ID,
      changedIndices: [0],
      missingCount: 0,
      operations: [
        { id: "memory-demo", target: "codex" as const, enabled: true },
      ],
    }));

    render(
      <FeatureProvider ports={ports}>
        <McpPage />
      </FeatureProvider>,
    );

    await screen.findByRole("heading", { name: "memory-demo" });
    const codexSwitch = screen.getByRole("switch", {
      name: "Codex MCP 分配",
    });
    await user.click(codexSwitch);

    await waitFor(() => expect(assign).toHaveBeenCalledTimes(1));
    expect(legacyToggle).not.toHaveBeenCalled();

    const [kind, args] = assign.mock.calls[0];
    expect(kind).toBe("mcp.toggle");
    expect(args.ids).toEqual(["memory-demo"]);
    expect(args.target).toBe("codex");
    expect(args.enabled).toBe(true);
    expect(args.operationId).toMatch(UUID_V4_RE);
    expect(args.preconfigureOnly).toBeUndefined();
    expect(args.expectedIdentities?.["memory-demo"]).toEqual(
      expect.objectContaining({
        id: "memory-demo",
        name: "memory-demo",
        server: expect.objectContaining({ command: "npx" }),
      }),
    );
    expect(args.expectedIdentities?.["memory-demo"]).not.toHaveProperty("apps");

    await waitFor(() => expect(getUndoToastsSnapshot()).toHaveLength(1));
    expect(
      ports.changeSnapshots.acknowledgeAssignment,
    ).toHaveBeenCalledExactlyOnceWith(args.operationId);
    expect(getUndoToastsSnapshot()[0]?.snapshotId).toBe(SNAPSHOT_ID);
    expect(getUndoToastsSnapshot()[0]?.summary).toBe(
      "已为 Codex 启用 memory-demo",
    );
    expect(getUndoToastsSnapshot()[0]?.apps).toEqual(["codex"]);
    // Must not emit duplicate generic "分配已更新" toast.
    expect(screen.queryByText("分配已更新")).not.toBeInTheDocument();
  });

  it("does not emit named Undo Toast when single MCP toggle confirms without a valid snapshotId", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    let servers: Record<string, McpServer> = {
      "memory-demo": mcpFixture("memory-demo", "memory-demo", []),
    };

    mockReadiness(ports, { codex: "installed" });
    ports.mcp.getAll = vi.fn(async () =>
      Object.fromEntries(
        Object.entries(servers).map(([key, server]) => [
          key,
          { ...server, apps: { ...server.apps } },
        ]),
      ),
    );
    ports.changeSnapshots.assign = vi.fn(async (_kind, args) => {
      servers = {
        ...servers,
        "memory-demo": {
          ...servers["memory-demo"],
          apps: { ...servers["memory-demo"].apps, [args.target]: args.enabled },
        },
      };
      return {
        snapshotId: "not-a-valid-uuid",
        contractVersion: 2,
        operationId: args.operationId,
        submittedCount: 1,
        confirmedNetChangedCount: 1,
        pendingVerificationCount: 0,
        conflictCount: 0,
        failedCount: 0,
        items: [{ id: "memory-demo", status: "confirmed" as const }],
      };
    });

    render(
      <FeatureProvider ports={ports}>
        <McpPage />
      </FeatureProvider>,
    );

    await screen.findByRole("heading", { name: "memory-demo" });
    await user.click(screen.getByRole("switch", { name: "Codex MCP 分配" }));

    await waitFor(() =>
      expect(ports.changeSnapshots.assign).toHaveBeenCalledTimes(1),
    );
    expect(getUndoToastsSnapshot()).toHaveLength(0);
    expect(screen.queryByText("分配已更新")).not.toBeInTheDocument();
  });

  it("blocks single MCP toggle when target install state is unknown and never treats unknown as installed", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    ports.agentInstallReadiness.get = vi.fn(async (agentId) =>
      readinessFixture(agentId, "unknown"),
    );
    ports.mcp.getAll = vi.fn(async () => ({
      "memory-demo": mcpFixture("memory-demo", "memory-demo", []),
    }));
    const assign = vi.fn();
    const legacyToggle = vi.spyOn(ports.mcp, "toggleApp");
    ports.changeSnapshots.assign = assign;

    render(
      <FeatureProvider ports={ports}>
        <McpPage />
      </FeatureProvider>,
    );

    await screen.findByRole("heading", { name: "memory-demo" });
    await user.click(screen.getByRole("switch", { name: "Codex MCP 分配" }));

    expect(await screen.findByText(/安装状态未知/)).toBeVisible();
    expect(assign).not.toHaveBeenCalled();
    expect(legacyToggle).not.toHaveBeenCalled();
    expect(getUndoToastsSnapshot()).toHaveLength(0);
  });

  it("requires explicit preconfigure opt-in for single MCP toggle on an uninstalled app, sends preconfigureOnly=true, shows saved-only UI, and skips Undo Toast & WorkBuddy trust", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    const SNAPSHOT_ID = "55555555-5555-4555-8555-555555555555";

    let servers: Record<string, McpServer> = {
      "memory-demo": mcpFixture("memory-demo", "memory-demo", []),
    };

    mockReadiness(ports, {
      codex: "installed",
      workbuddy: "not_installed",
    });
    ports.mcp.getAll = vi.fn(async () =>
      Object.fromEntries(
        Object.entries(servers).map(([key, server]) => [
          key,
          { ...server, apps: { ...server.apps } },
        ]),
      ),
    );
    const assign = vi.fn(
      async (
        _kind: "mcp.bulk" | "mcp.toggle" | "skill.bulk",
        args: BatchAssignmentMutationArgs,
      ): Promise<BatchAssignmentMutationResponse> => {
        servers = {
          ...servers,
          "memory-demo": {
            ...servers["memory-demo"],
            preconfiguredTargets: args.enabled ? [args.target] : [],
          },
        };
        return {
          snapshotId: SNAPSHOT_ID,
          contractVersion: 2,
          operationId: args.operationId,
          submittedCount: 1,
          confirmedNetChangedCount: 1,
          pendingVerificationCount: 0,
          conflictCount: 0,
          failedCount: 0,
          items: [{ id: "memory-demo", status: "confirmed" }],
        };
      },
    );
    ports.changeSnapshots.assign = assign;

    render(
      <FeatureProvider ports={ports}>
        <McpPage />
      </FeatureProvider>,
    );

    await screen.findByRole("heading", { name: "memory-demo" });
    const expand = await screen.findByRole("button", {
      name: /展开未安装软件/,
    });
    expect(expand).toHaveAttribute("aria-expanded", "false");
    expect(
      screen.queryByRole("switch", { name: "WorkBuddy MCP 分配" }),
    ).not.toBeInTheDocument();
    await user.click(expand);
    await user.click(
      screen.getByRole("button", { name: "为 WorkBuddy 保存预配置" }),
    );

    // Must open explicit preconfigure confirmation with NO default consent.
    const dialog = within(
      await screen.findByRole("dialog", { name: "为未安装软件预配置 MCP" }),
    );
    const confirmBtn = dialog.getByRole("button", { name: "确认保存预配置" });
    expect(confirmBtn).toBeDisabled();
    expect(assign).not.toHaveBeenCalled();

    await user.click(dialog.getByRole("checkbox", { name: "仅保存预配置" }));
    expect(confirmBtn).toBeEnabled();
    await user.click(confirmBtn);

    await waitFor(() => expect(assign).toHaveBeenCalledTimes(1));
    expect(assign.mock.calls[0]?.[0]).toBe("mcp.toggle");
    expect(assign.mock.calls[0]?.[1].preconfigureOnly).toBe(true);
    expect(assign.mock.calls[0]?.[1].operationId).toMatch(UUID_V4_RE);

    expect(await screen.findByText(/已保存预配置（未安装）/)).toBeVisible();
    // Uninstalled preconfigure must NOT claim active effect, emit Undo Toast, or show WorkBuddy active trust banner.
    expect(getUndoToastsSnapshot()).toHaveLength(0);
    expect(servers["memory-demo"].apps.workbuddy).toBe(false);
    await user.click(
      await screen.findByRole("button", { name: "撤销 WorkBuddy 预配置" }),
    );
    await user.click(screen.getByRole("button", { name: "确认撤销预配置" }));
    await waitFor(() => expect(assign).toHaveBeenCalledTimes(2));
    expect(assign.mock.calls[1][1]).toMatchObject({
      preconfigureOnly: true,
      enabled: false,
      target: "workbuddy",
    });
    await waitFor(() =>
      expect(
        screen.queryByText("已保存预配置（未安装）"),
      ).not.toBeInTheDocument(),
    );
    expect(getUndoToastsSnapshot()).toHaveLength(0);
    expect(
      screen.queryByRole("status", { name: "WorkBuddy 信任提示" }),
    ).not.toBeInTheDocument();
  });

  it("retains pending single MCP toggle lock on lost response, refuses blind rewrite, keeps lock on lookupAssignment throw, and reconciles read-only once receipt resolves", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    const SNAPSHOT_ID = "66666666-6666-4666-8666-666666666666";

    let servers: Record<string, McpServer> = {
      "memory-demo": mcpFixture("memory-demo", "memory-demo", []),
    };
    let capturedOpId = "";

    mockReadiness(ports, { codex: "installed" });
    ports.mcp.getAll = vi.fn(async () =>
      Object.fromEntries(
        Object.entries(servers).map(([key, server]) => [
          key,
          { ...server, apps: { ...server.apps } },
        ]),
      ),
    );
    const assign = vi.fn(
      async (
        _kind: "mcp.bulk" | "mcp.toggle" | "skill.bulk",
        args: BatchAssignmentMutationArgs,
      ): Promise<BatchAssignmentMutationResponse> => {
        capturedOpId = args.operationId ?? "";
        servers = {
          ...servers,
          "memory-demo": {
            ...servers["memory-demo"],
            apps: { ...servers["memory-demo"].apps, codex: true },
          },
        };
        throw new Error("response dropped");
      },
    );
    ports.changeSnapshots.assign = assign;

    let lookupAttempts = 0;
    const lookupAssignment = vi.fn(async (operationId: string) => {
      lookupAttempts += 1;
      if (lookupAttempts === 1) {
        throw new Error("unknown status");
      }
      return {
        operationId,
        snapshotId: SNAPSHOT_ID,
        submittedCount: 1,
        confirmedNetChangedCount: 1,
        pendingVerificationCount: 0,
        conflictCount: 0,
        failedCount: 0,
        items: [{ id: "memory-demo", status: "confirmed" as const }],
      };
    });
    ports.changeSnapshots.lookupAssignment = lookupAssignment;

    render(
      <FeatureProvider ports={ports}>
        <McpPage />
      </FeatureProvider>,
    );

    await screen.findByRole("heading", { name: "memory-demo" });
    await user.click(screen.getByRole("switch", { name: "Codex MCP 分配" }));

    // Pending lock banner appears with read-only "刷新核对", zero Undo Toast.
    const verifyBtn = await screen.findByRole("button", { name: "刷新核对" });
    expect(verifyBtn).toBeVisible();
    expect(getUndoToastsSnapshot()).toHaveLength(0);
    expect(capturedOpId).toMatch(UUID_V4_RE);

    // Clicking the switch again while pending must NOT trigger another write.
    await user.click(screen.getByRole("switch", { name: "Codex MCP 分配" }));
    expect(assign).toHaveBeenCalledTimes(1);

    // First lookup throws -> must NOT unlock or treat as uncommitted!
    await user.click(verifyBtn);
    await waitFor(() => expect(lookupAssignment).toHaveBeenCalledTimes(1));
    expect(lookupAssignment).toHaveBeenCalledWith(capturedOpId);
    expect(
      await screen.findByText("这次没能查到结果，请稍后再点「刷新核对」。"),
    ).toBeVisible();
    expect(screen.getByRole("button", { name: "刷新核对" })).toBeVisible();
    expect(assign).toHaveBeenCalledTimes(1);
    expect(getUndoToastsSnapshot()).toHaveLength(0);

    // Second lookup resolves -> unlocks pending state, emits single named Undo Toast, still only 1 assign call.
    await user.click(screen.getByRole("button", { name: "刷新核对" }));
    await waitFor(() => expect(getUndoToastsSnapshot()).toHaveLength(1));
    expect(getUndoToastsSnapshot()[0]?.snapshotId).toBe(SNAPSHOT_ID);
    expect(getUndoToastsSnapshot()[0]?.summary).toBe(
      "已为 Codex 启用 memory-demo",
    );
    expect(assign).toHaveBeenCalledTimes(1);
    expect(
      screen.queryByRole("button", { name: "刷新核对" }),
    ).not.toBeInTheDocument();
  });

  it("executes MCP bulk dialog via assign('mcp.bulk'), handles mixed unchanged/net-change items, and shows WorkBuddy trust only on active confirmed enable", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    const SNAPSHOT_ID = "77777777-7777-4777-8777-777777777777";

    let servers: Record<string, McpServer> = {
      "memory-demo": mcpFixture("memory-demo", "memory-demo", []),
      filesystem: mcpFixture("filesystem", "filesystem", ["workbuddy"]),
    };

    mockReadiness(ports, {
      workbuddy: "installed",
      codex: "not_installed",
    });
    ports.mcp.getAll = vi.fn(async () =>
      Object.fromEntries(
        Object.entries(servers).map(([key, server]) => [
          key,
          { ...server, apps: { ...server.apps } },
        ]),
      ),
    );
    const assign = vi.fn(
      async (
        _kind: "mcp.bulk" | "mcp.toggle" | "skill.bulk",
        args: BatchAssignmentMutationArgs,
      ): Promise<BatchAssignmentMutationResponse> => {
        for (const id of args.ids) {
          servers = {
            ...servers,
            [id]: {
              ...servers[id],
              apps: { ...servers[id].apps, [args.target]: args.enabled },
            },
          };
        }
        return {
          snapshotId: SNAPSHOT_ID,
          contractVersion: 2,
          operationId: args.operationId,
          submittedCount: args.ids.length,
          confirmedNetChangedCount: 1,
          pendingVerificationCount: 0,
          conflictCount: 0,
          failedCount: 0,
          items: [
            { id: "memory-demo", status: "confirmed" },
            { id: "filesystem", status: "unchanged" },
          ],
        };
      },
    );
    ports.changeSnapshots.assign = assign;
    ports.changeSnapshots.acknowledgeAssignment = vi.fn(async (opId) => ({
      operationId: opId,
      targetId: "mcp.bulk" as const,
      preconfigureOnly: false,
      state: "confirmed" as const,
      snapshotId: SNAPSHOT_ID,
      changedIndices: [0],
      missingCount: 0,
      operations: [
        { id: "memory-demo", target: "workbuddy" as const, enabled: true },
        { id: "filesystem", target: "workbuddy" as const, enabled: true },
      ],
    }));

    render(
      <FeatureProvider ports={ports}>
        <McpPage />
      </FeatureProvider>,
    );

    await screen.findByRole("heading", { name: "memory-demo" });
    await user.click(screen.getByRole("button", { name: "批量分配" }));
    const dialog = within(
      await screen.findByRole("dialog", { name: "MCP 批量分配" }),
    );

    // Installed target workbuddy selected first; uninstalled targets collapsed.
    await waitFor(() =>
      expect(dialog.getByRole("combobox", { name: "目标软件" })).toHaveValue(
        "workbuddy",
      ),
    );
    expect(
      dialog.getByRole("button", { name: /展开未安装软件/ }),
    ).toHaveAttribute("aria-expanded", "false");

    await user.click(dialog.getByRole("button", { name: "选择筛选结果" }));
    await user.click(dialog.getByRole("button", { name: "预览所选 · 2" }));
    await user.click(dialog.getByRole("button", { name: "确认执行 · 1" }));

    await waitFor(() =>
      expect(dialog.getByRole("button", { name: "完成" })).toBeVisible(),
    );
    expect(assign).toHaveBeenCalledTimes(1);
    expect(assign.mock.calls[0]?.[0]).toBe("mcp.bulk");
    expect(assign.mock.calls[0]?.[1].ids).toEqual([
      "memory-demo",
      "filesystem",
    ]);
    await waitFor(() =>
      expect(
        ports.changeSnapshots.acknowledgeAssignment,
      ).toHaveBeenCalledExactlyOnceWith(assign.mock.calls[0][1].operationId),
    );
    expect(getUndoToastsSnapshot()).toHaveLength(1);
    expect(getUndoToastsSnapshot()[0]?.summary).toBe(
      "已为 WorkBuddy 启用 memory-demo",
    );

    await user.click(dialog.getByRole("button", { name: "完成" }));
    expect(
      await screen.findByRole("status", { name: "WorkBuddy 信任提示" }),
    ).toBeVisible();
  });

  it("distinguishes submitted_readback_failed on single MCP toggle, withholds Undo Toast until read-only verification succeeds", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    const SNAPSHOT_ID = "88888888-8888-4888-8888-888888888888";

    let servers: Record<string, McpServer> = {
      "memory-demo": mcpFixture("memory-demo", "memory-demo", []),
    };
    let failReads = false;
    let capturedOpId = "";

    mockReadiness(ports, { codex: "installed" });
    ports.mcp.getAll = vi.fn(async () => {
      if (failReads) {
        throw new Error("transient readback failure");
      }
      return Object.fromEntries(
        Object.entries(servers).map(([key, server]) => [
          key,
          { ...server, apps: { ...server.apps } },
        ]),
      );
    });
    ports.changeSnapshots.assign = vi.fn(async (_kind, args) => {
      capturedOpId = args.operationId ?? "";
      servers = {
        ...servers,
        "memory-demo": {
          ...servers["memory-demo"],
          apps: { ...servers["memory-demo"].apps, codex: true },
        },
      };
      failReads = true;
      return {
        snapshotId: SNAPSHOT_ID,
        contractVersion: 2,
        operationId: args.operationId,
        submittedCount: 1,
        confirmedNetChangedCount: 1,
        pendingVerificationCount: 0,
        conflictCount: 0,
        failedCount: 0,
        items: [{ id: "memory-demo", status: "confirmed" as const }],
      };
    });
    ports.changeSnapshots.lookupAssignment = vi.fn(async (operationId) => ({
      operationId,
      snapshotId: SNAPSHOT_ID,
      submittedCount: 1,
      confirmedNetChangedCount: 1,
      pendingVerificationCount: 0,
      conflictCount: 0,
      failedCount: 0,
      items: [{ id: "memory-demo", status: "confirmed" as const }],
    }));

    render(
      <FeatureProvider ports={ports}>
        <McpPage />
      </FeatureProvider>,
    );

    await screen.findByRole("heading", { name: "memory-demo" });
    await user.click(screen.getByRole("switch", { name: "Codex MCP 分配" }));

    expect(await screen.findByText(/已提交，待核对/)).toBeVisible();
    expect(getUndoToastsSnapshot()).toHaveLength(0);

    // Recover reads and perform read-only verification -> confirms & emits Undo Toast once.
    failReads = false;
    await user.click(screen.getByRole("button", { name: "刷新核对" }));

    await waitFor(() => expect(getUndoToastsSnapshot()).toHaveLength(1));
    expect(ports.changeSnapshots.lookupAssignment).toHaveBeenCalledWith(
      capturedOpId,
    );
    expect(ports.changeSnapshots.assign).toHaveBeenCalledTimes(1);
    expect(getUndoToastsSnapshot()[0]?.summary).toBe(
      "已为 Codex 启用 memory-demo",
    );
  });

  it("handles null lookupAssignment receipt (confirmed uncommitted vs external drift) and blocks drifted single MCP toggle before write", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    let servers: Record<string, McpServer> = {
      "memory-demo": mcpFixture("memory-demo", "memory-demo", [], "npx"),
    };
    mockReadiness(ports, { codex: "installed" });
    ports.mcp.getAll = vi.fn(async () =>
      Object.fromEntries(
        Object.entries(servers).map(([key, server]) => [
          key,
          { ...server, apps: { ...server.apps } },
        ]),
      ),
    );
    const assign = vi.fn(async () => {
      throw new Error("connection lost before reply");
    });
    ports.changeSnapshots.assign = assign;
    ports.changeSnapshots.lookupAssignment = vi.fn(async () => null);

    render(
      <FeatureProvider ports={ports}>
        <McpPage />
      </FeatureProvider>,
    );

    await screen.findByRole("heading", { name: "memory-demo" });
    await user.click(screen.getByRole("switch", { name: "Codex MCP 分配" }));
    const verifyBtn = await screen.findByRole("button", { name: "刷新核对" });

    // Backend explicitly says null (never ran) & baseline untouched -> unlocks cleanly as uncommitted, zero Undo Toast.
    await user.click(verifyBtn);
    expect(
      await screen.findByText(
        "核对完成：尚未写入更改，已解除锁定，可重新操作。",
      ),
    ).toBeVisible();
    expect(getUndoToastsSnapshot()).toHaveLength(0);
    expect(assign).toHaveBeenCalledTimes(1);

    // Now mutate server command externally before clicking switch again -> pre-read detects drift, ZERO extra writes.
    servers = {
      "memory-demo": mcpFixture(
        "memory-demo",
        "memory-demo",
        [],
        "/usr/local/bin/replaced",
      ),
    };
    await user.click(screen.getByRole("switch", { name: "Codex MCP 分配" }));
    expect(await screen.findByText(/配置已变化，未覆盖写入/)).toBeVisible();
    expect(assign).toHaveBeenCalledTimes(1);
    expect(getUndoToastsSnapshot()).toHaveLength(0);
  });

  it("resets preconfigure checkbox on cancel and invalidates stale preconfigure confirmation if install state changes", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    let claudeState: AgentInstallState = "not_installed";
    ports.agentInstallReadiness.get = vi.fn(async (agentId) =>
      readinessFixture(
        agentId,
        agentId === "claude-code" ? claudeState : "installed",
      ),
    );
    ports.mcp.getAll = vi.fn(async () => ({
      "memory-demo": mcpFixture("memory-demo", "memory-demo", []),
    }));
    const assign = vi.fn();
    ports.changeSnapshots.assign = assign;

    render(
      <FeatureProvider ports={ports}>
        <McpPage />
      </FeatureProvider>,
    );

    await screen.findByRole("heading", { name: "memory-demo" });
    await user.click(
      await screen.findByRole("button", { name: /展开未安装软件/ }),
    );
    await user.click(
      screen.getByRole("button", { name: "为 Claude Code 保存预配置" }),
    );
    let dialog = within(
      await screen.findByRole("dialog", { name: "为未安装软件预配置 MCP" }),
    );
    await user.click(dialog.getByRole("checkbox", { name: "仅保存预配置" }));
    await user.click(dialog.getByRole("button", { name: "取消" }));
    await waitFor(() =>
      expect(
        screen.queryByRole("dialog", { name: "为未安装软件预配置 MCP" }),
      ).not.toBeInTheDocument(),
    );
    expect(assign).not.toHaveBeenCalled();

    // Reopen -> checkbox MUST be unchecked again (no retained consent).
    await user.click(
      screen.getByRole("button", { name: "为 Claude Code 保存预配置" }),
    );
    dialog = within(
      await screen.findByRole("dialog", { name: "为未安装软件预配置 MCP" }),
    );
    expect(
      dialog.getByRole("checkbox", { name: "仅保存预配置" }),
    ).not.toBeChecked();
    await user.click(dialog.getByRole("checkbox", { name: "仅保存预配置" }));

    // Before confirming, claude install state changes to unknown -> must abort with ZERO writes.
    claudeState = "unknown";
    await user.click(dialog.getByRole("button", { name: "确认保存预配置" }));
    expect(
      await screen.findByText(/当前预配置确认已失效，未写入任何配置/),
    ).toBeVisible();
    expect(assign).not.toHaveBeenCalled();
  });

  it("reconciles multi-item bulk pending locks from detail view without false receipt contradiction", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    const SNAPSHOT_ID = "99999999-9999-4999-8999-999999999999";

    let servers: Record<string, McpServer> = {
      "memory-demo": mcpFixture("memory-demo", "memory-demo", []),
      filesystem: mcpFixture("filesystem", "filesystem", []),
    };

    mockReadiness(ports, { codex: "installed" });
    ports.mcp.getAll = vi.fn(async () =>
      Object.fromEntries(
        Object.entries(servers).map(([key, server]) => [
          key,
          { ...server, apps: { ...server.apps } },
        ]),
      ),
    );
    ports.changeSnapshots.assign = vi.fn(async (_kind, args) => {
      for (const id of args.ids) {
        servers = {
          ...servers,
          [id]: {
            ...servers[id],
            apps: { ...servers[id].apps, [args.target]: args.enabled },
          },
        };
      }
      throw new Error("response dropped after commit");
    });
    ports.changeSnapshots.lookupAssignment = vi.fn(async (operationId) => ({
      operationId,
      snapshotId: SNAPSHOT_ID,
      submittedCount: 2,
      confirmedNetChangedCount: 2,
      pendingVerificationCount: 0,
      conflictCount: 0,
      failedCount: 0,
      items: [
        { id: "memory-demo", status: "confirmed" as const },
        { id: "filesystem", status: "confirmed" as const },
      ],
    }));

    render(
      <FeatureProvider ports={ports}>
        <McpPage />
      </FeatureProvider>,
    );

    await screen.findByRole("heading", { name: "memory-demo" });
    await user.click(screen.getByRole("button", { name: "批量分配" }));
    const dialog = within(
      await screen.findByRole("dialog", { name: "MCP 批量分配" }),
    );
    await waitFor(() =>
      expect(dialog.getByRole("combobox", { name: "目标软件" })).toHaveValue(
        "codex",
      ),
    );
    await user.click(dialog.getByRole("button", { name: "选择筛选结果" }));
    await user.click(dialog.getByRole("button", { name: "预览所选 · 2" }));
    await user.click(dialog.getByRole("button", { name: "确认执行 · 2" }));

    await waitFor(() =>
      expect(dialog.getByRole("button", { name: "刷新核对" })).toBeVisible(),
    );
    await user.click(dialog.getByRole("button", { name: "关闭" }));
    await waitFor(() =>
      expect(
        screen.queryByRole("dialog", { name: "MCP 批量分配" }),
      ).not.toBeInTheDocument(),
    );

    // Detail view shows pending lock banner and reconciles both sibling items cleanly in one lookup.
    const verifyBtn = await screen.findByRole("button", { name: "刷新核对" });
    await user.click(verifyBtn);

    await waitFor(() => expect(getUndoToastsSnapshot()).toHaveLength(1));
    expect(getUndoToastsSnapshot()[0]?.snapshotId).toBe(SNAPSHOT_ID);
    expect(getUndoToastsSnapshot()[0]?.summary).toBe(
      "已为 Codex 启用 2 个 MCP",
    );
    expect(
      screen.queryByRole("button", { name: "刷新核对" }),
    ).not.toBeInTheDocument();
  });
});

it("安装后旧预配置不冒充已启用，用户可主动应用", async () => {
  const user = userEvent.setup();
  const ports = createBrowserFeaturePorts();
  mockReadiness(ports, { codex: "installed" });
  let server: McpServer = {
    ...mcpFixture("draft", "已预配", []),
    preconfiguredTargets: ["codex"],
  };
  ports.mcp.getAll = vi.fn(async () => ({ draft: server }));
  const assign = vi.fn(
    async (
      _kind: "mcp.bulk" | "mcp.toggle" | "skill.bulk",
      args: BatchAssignmentMutationArgs,
    ): Promise<BatchAssignmentMutationResponse> => {
      server = {
        ...server,
        apps: createMcpAssignments(["codex"]),
        preconfiguredTargets: [],
      };
      return {
        operationId: args.operationId,
        snapshotId: null,
        contractVersion: 2,
        confirmedNetChangedCount: 1,
        submittedCount: 1,
        conflictCount: 0,
        failedCount: 0,
        pendingVerificationCount: 0,
        items: [{ id: "draft", status: "confirmed" }],
      };
    },
  );
  ports.changeSnapshots.assign = assign;
  render(
    <FeatureProvider ports={ports}>
      <McpPage />
    </FeatureProvider>,
  );
  const apply = await screen.findByRole("button", { name: "应用到 Codex" });
  expect(
    screen.getByRole("switch", { name: "Codex MCP 分配" }),
  ).not.toBeChecked();
  expect(screen.getByText("已保存预配置（待应用）")).toBeVisible();
  expect(assign).not.toHaveBeenCalled();
  await user.click(apply);
  await waitFor(() =>
    expect(
      screen.getByRole("switch", { name: "Codex MCP 分配" }),
    ).toBeChecked(),
  );
  expect(assign.mock.calls[0][1].preconfigureOnly).toBeUndefined();
  expect(assign.mock.calls[0][1].expectedIdentities?.draft).not.toHaveProperty(
    "preconfiguredTargets",
  );
});

async function openMcpAudit(
  ports: ReturnType<typeof createBrowserFeaturePorts>,
  same: boolean,
) {
  const user = userEvent.setup();
  mockReadiness(ports, { codex: "installed" });
  ports.mcp.getAll = vi.fn(async () => ({
    draft: mcpFixture("draft", "核对示例", same ? ["codex"] : []),
  }));
  const assign = vi.spyOn(ports.changeSnapshots, "assign");
  render(
    <FeatureProvider ports={ports}>
      <McpPage />
    </FeatureProvider>,
  );
  await screen.findByRole("heading", { name: "核对示例" });
  await user.click(screen.getByRole("button", { name: "批量分配" }));
  const dialog = within(
    await screen.findByRole("dialog", { name: "MCP 批量分配" }),
  );
  await waitFor(() =>
    expect(dialog.getByRole("combobox", { name: "目标软件" })).toHaveValue(
      "codex",
    ),
  );
  await user.click(dialog.getByRole("checkbox", { name: "选择 核对示例" }));
  expect(
    dialog.queryByText("已保存的配置相同，无需更改"),
  ).not.toBeInTheDocument();
  return { dialog, user, assign };
}

it.each(["not_installed", "unknown", "error", "wrong_target"] as const)(
  "批量确认时重新核验安装状态，变为 %s 时保留草稿并禁止写入",
  async (state) => {
    const ports = createBrowserFeaturePorts();
    const { dialog, user, assign } = await openMcpAudit(ports, false);
    await user.click(dialog.getByRole("button", { name: "预览所选 · 1" }));
    if (state === "error")
      ports.agentInstallReadiness.get = vi.fn(async () => {
        throw new Error("runtime unavailable");
      });
    else if (state === "wrong_target")
      ports.agentInstallReadiness.get = vi.fn(async () =>
        readinessFixture("claude-code", "installed"),
      );
    else mockReadiness(ports, { codex: state });
    await user.click(dialog.getByRole("button", { name: "确认执行 · 1" }));
    expect(await dialog.findByText(/安装状态.*重新预览/)).toBeVisible();
    expect(ports.agentInstallReadiness.get).toHaveBeenCalledWith("codex");
    expect(assign).not.toHaveBeenCalled();
    expect(dialog.getByRole("button", { name: "确认执行 · 1" })).toBeDisabled();
    expect(
      dialog.queryByRole("checkbox", { name: "仅保存预配置" }),
    ).not.toBeInTheDocument();
    expect(getUndoToastsSnapshot()).toHaveLength(0);
  },
);

it.each(["same", "changed", "error"] as const)(
  "全同值只读核对 %s，绝不调用写入",
  async (mode) => {
    const ports = createBrowserFeaturePorts();
    const verify = vi.fn(async () => {
      if (mode === "error") throw new Error("PRIVATE_PATH");
      return mode === "same";
    });
    ports.changeSnapshots.verifyAssignment = verify;
    const { dialog, user, assign } = await openMcpAudit(ports, true);
    expect(verify).not.toHaveBeenCalled();
    await user.click(dialog.getByRole("button", { name: "预览所选 · 1" }));
    expect(
      await dialog.findByText(
        mode === "same" ? "已保存的配置相同，无需更改" : /无法核对.*重新预览/,
      ),
    ).toBeVisible();
    expect(verify).toHaveBeenCalledTimes(1);
    expect(verify).toHaveBeenCalledWith(
      "mcp.bulk",
      expect.objectContaining({
        ids: ["draft"],
        target: "codex",
        enabled: true,
        operationId: expect.stringMatching(UUID_V4_RE),
        expectedIdentities: { draft: expect.objectContaining({ id: "draft" }) },
      }),
    );
    expect(dialog.getByRole("button", { name: "确认执行 · 0" })).toBeDisabled();
    if (mode !== "same")
      expect(
        dialog.queryByText("已保存的配置相同，无需更改"),
      ).not.toBeInTheDocument();
    expect(assign).not.toHaveBeenCalled();
    expect(document.body).not.toHaveTextContent("PRIVATE_PATH");
  },
);

it("前一次只读结果迟到时不能覆盖下一次预览", async () => {
  const ports = createBrowserFeaturePorts();
  let finish!: (value: boolean) => void;
  const first = new Promise<boolean>((resolve) => {
    finish = resolve;
  });
  const verify = vi.fn(async () => false).mockImplementationOnce(() => first);
  ports.changeSnapshots.verifyAssignment = verify;
  const { dialog, user, assign } = await openMcpAudit(ports, true);
  await user.click(dialog.getByRole("button", { name: "预览所选 · 1" }));
  await waitFor(() => expect(verify).toHaveBeenCalledTimes(1));
  await user.click(dialog.getByRole("button", { name: "重新选择" }));
  await user.click(dialog.getByRole("button", { name: "预览所选 · 1" }));
  expect(await dialog.findByText(/无法核对.*重新预览/)).toBeVisible();
  await act(async () => {
    finish(true);
    await first;
  });
  expect(verify).toHaveBeenCalledTimes(2);
  expect(
    dialog.queryByText("已保存的配置相同，无需更改"),
  ).not.toBeInTheDocument();
  expect(assign).not.toHaveBeenCalled();
});

it("same-session lookup reconciliation waits for ack, treats void/failed ack as retryable without unlocking, and reports conflict when ack flips to conflict", async () => {
  const user = userEvent.setup();
  const ports = createBrowserFeaturePorts();
  const SNAPSHOT_ID = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
  let servers: Record<string, McpServer> = {
    "memory-demo": mcpFixture("memory-demo", "memory-demo", []),
  };
  mockReadiness(ports, { codex: "installed" });
  ports.mcp.getAll = vi.fn(async () =>
    Object.fromEntries(
      Object.entries(servers).map(([key, server]) => [
        key,
        { ...server, apps: { ...server.apps } },
      ]),
    ),
  );
  const assign = vi.fn(
    async (
      _kind: "mcp.bulk" | "mcp.toggle" | "skill.bulk",
      args: BatchAssignmentMutationArgs,
    ): Promise<BatchAssignmentMutationResponse> => {
      servers = {
        ...servers,
        "memory-demo": {
          ...servers["memory-demo"],
          apps: { ...servers["memory-demo"].apps, [args.target]: args.enabled },
        },
      };
      throw new Error("reply dropped");
    },
  );
  ports.changeSnapshots.assign = assign;
  ports.changeSnapshots.lookupAssignment = vi.fn(async (opId) => ({
    operationId: opId,
    snapshotId: SNAPSHOT_ID,
    submittedCount: 1,
    confirmedNetChangedCount: 1,
    pendingVerificationCount: 0,
    conflictCount: 0,
    failedCount: 0,
    items: [{ id: "memory-demo", status: "confirmed" as const }],
  }));
  const ack = vi.fn<typeof ports.changeSnapshots.acknowledgeAssignment>();
  ports.changeSnapshots.acknowledgeAssignment = ack;

  render(
    <FeatureProvider ports={ports}>
      <McpPage />
    </FeatureProvider>,
  );

  await screen.findByRole("heading", { name: "memory-demo" });
  await user.click(screen.getByRole("switch", { name: "Codex MCP 分配" }));
  const verifyBtn = await screen.findByRole("button", { name: "刷新核对" });

  // Void reply must never be treated as ack success; lock remains and no undo toast fires.
  ack.mockImplementationOnce(async () => undefined as never);
  await user.click(verifyBtn);
  await waitFor(() => expect(ack).toHaveBeenCalledTimes(1));
  expect(screen.getByRole("button", { name: "刷新核对" })).toBeVisible();
  expect(getUndoToastsSnapshot()).toHaveLength(0);
  expect(assign).toHaveBeenCalledTimes(1);

  // Native ack returns conflict -> releases lock, reports conflict, zero undo toast, zero rewrite.
  ack.mockImplementationOnce(async (opId) => ({
    operationId: opId,
    targetId: "mcp.toggle" as const,
    preconfigureOnly: false,
    state: "conflict" as const,
    snapshotId: null,
    changedIndices: [],
    missingCount: 0,
    operations: [
      { id: "memory-demo", target: "codex" as const, enabled: true },
    ],
  }));
  await user.click(screen.getByRole("button", { name: "刷新核对" }));
  await waitFor(() =>
    expect(screen.getByText(/配置已变化或目标受限/)).toBeVisible(),
  );
  expect(ack).toHaveBeenCalledTimes(2);
  expect(
    screen.queryByRole("button", { name: "刷新核对" }),
  ).not.toBeInTheDocument();
  expect(getUndoToastsSnapshot()).toHaveLength(0);
  expect(assign).toHaveBeenCalledTimes(1);
});

it("normal fast-path ack never treats void reply as success", async () => {
  const user = userEvent.setup();
  const ports = createBrowserFeaturePorts();
  const SNAPSHOT_ID = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
  let servers: Record<string, McpServer> = {
    "memory-demo": mcpFixture("memory-demo", "memory-demo", []),
  };
  mockReadiness(ports, { codex: "installed" });
  ports.mcp.getAll = vi.fn(async () =>
    Object.fromEntries(
      Object.entries(servers).map(([key, server]) => [
        key,
        { ...server, apps: { ...server.apps } },
      ]),
    ),
  );
  ports.changeSnapshots.assign = vi.fn(async (_kind, args) => {
    servers = {
      ...servers,
      "memory-demo": {
        ...servers["memory-demo"],
        apps: { ...servers["memory-demo"].apps, [args.target]: args.enabled },
      },
    };
    return {
      snapshotId: SNAPSHOT_ID,
      contractVersion: 2,
      operationId: args.operationId,
      submittedCount: 1,
      confirmedNetChangedCount: 1,
      pendingVerificationCount: 0,
      conflictCount: 0,
      failedCount: 0,
      items: [{ id: "memory-demo", status: "confirmed" as const }],
    };
  });
  ports.changeSnapshots.acknowledgeAssignment = vi.fn(
    async () => undefined as never,
  );

  render(
    <FeatureProvider ports={ports}>
      <McpPage />
    </FeatureProvider>,
  );

  await screen.findByRole("heading", { name: "memory-demo" });
  await user.click(screen.getByRole("switch", { name: "Codex MCP 分配" }));
  expect(await screen.findByText(/未能保存核对结果，请重新读取/)).toBeVisible();
});

it.each([
  ["single", "conflict"],
  ["bulk", "conflict"],
  ["single", "lost"],
  ["bulk", "lost"],
] as const)(
  "首次写入成功后以最终确认回执为准（%s, %s）",
  async (scope, reply) => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    const snapshotId = "88888888-8888-4888-8888-888888888888";
    let active = false;
    mockReadiness(ports, { codex: "installed" });
    ports.mcp.getAll = vi.fn(async () => ({
      demo: mcpFixture("demo", "回执样例", active ? ["codex"] : []),
    }));
    const assign = vi.fn<typeof ports.changeSnapshots.assign>(
      async (_kind, args) => {
        active = true;
        return {
          operationId: args.operationId,
          snapshotId,
          contractVersion: 2,
          submittedCount: 1,
          confirmedNetChangedCount: 1,
          items: [{ id: "demo", status: "confirmed" }],
        };
      },
    );
    ports.changeSnapshots.assign = assign;
    const ack = vi.fn<typeof ports.changeSnapshots.acknowledgeAssignment>(
      async (operationId) => {
        if (reply === "lost" && ack.mock.calls.length === 1)
          throw new Error("PRIVATE-ACK");
        const conflict = reply === "conflict";
        if (conflict) active = false;
        return {
          operationId,
          targetId: scope === "single" ? "mcp.toggle" : "mcp.bulk",
          state: conflict ? "conflict" : "confirmed",
          preconfigureOnly: false,
          snapshotId: conflict ? null : snapshotId,
          changedIndices: conflict ? [] : [0],
          missingCount: 0,
          operations: [{ id: "demo", target: "codex", enabled: true }],
        };
      },
    );
    ports.changeSnapshots.acknowledgeAssignment = ack;
    render(
      <FeatureProvider ports={ports}>
        <McpPage />
      </FeatureProvider>,
    );
    const toggle = await screen.findByRole("switch", {
      name: "Codex MCP 分配",
    });
    if (scope === "single") await user.click(toggle);
    else {
      await user.click(screen.getByRole("button", { name: "批量分配" }));
      const dialog = within(
        await screen.findByRole("dialog", { name: "MCP 批量分配" }),
      );
      await user.selectOptions(
        dialog.getByRole("combobox", { name: "目标软件" }),
        "codex",
      );
      await user.click(dialog.getByRole("button", { name: "选择筛选结果" }));
      await user.click(dialog.getByRole("button", { name: "预览所选 · 1" }));
      await user.click(dialog.getByRole("button", { name: "确认执行 · 1" }));
    }
    await waitFor(() =>
      expect(ack).toHaveBeenCalledExactlyOnceWith(
        assign.mock.calls[0][1].operationId,
      ),
    );
    expect(getUndoToastsSnapshot()).toHaveLength(0);
    expect(screen.queryByRole("button", { name: "完成" })).toBeNull();
    expect(document.body).not.toHaveTextContent(
      /PRIVATE-ACK|已确认净变更 1 项/,
    );
    if (reply === "conflict") {
      if (scope === "single") {
        expect(await screen.findByText(/配置冲突/)).toBeVisible();
        await waitFor(() => expect(toggle).not.toBeChecked());
      } else expect(await screen.findByText(/存在冲突或只读项/)).toBeVisible();
      expect(getUndoToastsSnapshot()).toHaveLength(0);
    } else {
      const verify = await screen.findByRole("button", { name: "刷新核对" });
      if (scope === "single") expect(toggle).toBeDisabled();
      await user.click(verify);
      await waitFor(() => expect(ack).toHaveBeenCalledTimes(2));
      expect(ack.mock.calls[1][0]).toBe(assign.mock.calls[0][1].operationId);
      await waitFor(() => expect(getUndoToastsSnapshot()).toHaveLength(1));
    }
    expect(assign).toHaveBeenCalledOnce();
  },
);

it.each(["mixed", "lost-again", "cross-target"] as const)(
  "批量弹窗按整笔核对矩阵混合启停，不拆单或重复确认（%s）",
  async (scenario) => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    const snapshotId = "88888888-8888-4888-8888-888888888888";
    const crossTarget = scenario === "cross-target";
    const count = crossTarget ? 3 : 2;
    mockReadiness(ports, { codex: "installed", "claude-code": "installed" });
    let written = false;
    ports.mcp.getAll = vi.fn(async () => ({
      alpha: mcpFixture(
        "alpha",
        "Alpha",
        written ? ["codex"] : crossTarget ? ["claude"] : [],
      ),
      bravo: mcpFixture("bravo", "Bravo", written ? [] : ["codex"]),
    }));
    const operations = [
      { id: "alpha", target: "codex" as const, enabled: true },
      { id: "bravo", target: "codex" as const, enabled: false },
      ...(crossTarget
        ? [{ id: "alpha", target: "claude" as const, enabled: false }]
        : []),
    ];
    const changedIndices = operations.map((_, index) => index);
    const write = vi.fn<typeof ports.changeSnapshots.batchToggleMcpApp>(
      async () => {
        written = true;
        return { snapshotId, changedIndices };
      },
    );
    ports.changeSnapshots.batchToggleMcpApp = write;
    const ack = vi
      .fn<typeof ports.changeSnapshots.acknowledgeAssignment>(
        async (operationId) => ({
          operationId,
          snapshotId,
          targetId: "mcp.bulk",
          state: "confirmed",
          preconfigureOnly: false,
          missingCount: 0,
          changedIndices,
          operations: [...operations].reverse(),
        }),
      )
      .mockRejectedValueOnce(new Error("lost matrix acknowledgement"));
    if (scenario === "lost-again")
      ack.mockRejectedValueOnce(new Error("lost again"));
    ports.changeSnapshots.acknowledgeAssignment = ack;
    // The native inbox already consumed the write. Only its full receipt is available.
    ports.changeSnapshots.pendingAssignments = vi.fn(async () => []);
    ports.changeSnapshots.lookupAssignment = vi.fn(async (operationId) => ({
      operationId,
      snapshotId,
      submittedCount: count,
      confirmedNetChangedCount: count,
      items: operations.map(({ id }) => ({ id, status: "confirmed" as const })),
    }));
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
    for (const name of [
      "Alpha · Codex",
      "Bravo · Codex",
      ...(crossTarget ? ["Alpha · Claude Code"] : []),
    ])
      await user.click(matrix.getByRole("checkbox", { name }));
    for (const name of [`应用更改 (${count})`, `确认应用 (${count})`])
      await user.click(matrix.getByRole("button", { name }));
    await waitFor(() => expect(ack).toHaveBeenCalledTimes(1));
    const request = write.mock.calls[0][0];
    expect(request.operations).toHaveLength(count);
    for (const cell of operations)
      expect(request.operations).toContainEqual(expect.objectContaining(cell));
    const locks = () => Object.values(getBulkAssignmentPendingLocksSnapshot());
    expect(locks()).toHaveLength(count);
    expect(getUndoToastsSnapshot()).toHaveLength(0);
    await user.click(screen.getByRole("button", { name: "批量分配" }));
    const dialog = within(
      await screen.findByRole("dialog", { name: "MCP 批量分配" }),
    );
    const targets = dialog.getByRole("combobox", { name: "目标软件" });
    await user.selectOptions(targets, "codex");
    const verify = () =>
      user.click(dialog.getByRole("button", { name: "刷新核对" }));
    await verify();
    if (scenario === "lost-again") {
      expect(ack).toHaveBeenCalledTimes(2);
      expect(locks()).toHaveLength(count);
      expect(getUndoToastsSnapshot()).toHaveLength(0);
      await verify();
    }
    const results = await dialog.findByRole("region", { name: "核对结果" });
    expect(results).toHaveTextContent("已确认净变更 2 项");
    expect(within(results).getAllByText("完成：分配状态已读回")).toHaveLength(
      2,
    );
    expect(results).not.toHaveTextContent(/冲突|结果未知/);
    expect(locks()).toHaveLength(0);
    if (crossTarget) await user.selectOptions(targets, "claude");
    expect(dialog.queryByRole("button", { name: "刷新核对" })).toBeNull();
    expect(getUndoToastsSnapshot()).toEqual([
      expect.objectContaining({
        snapshotId,
        summary: `批量更新 ${count} 项 MCP 分配`,
      }),
    ]);
    expect(ack.mock.calls).toEqual(
      Array(scenario === "lost-again" ? 3 : 2).fill([request.operationId]),
    );
    expect(ports.changeSnapshots.lookupAssignment).not.toHaveBeenCalled();
    expect(write).toHaveBeenCalledOnce();
  },
);
