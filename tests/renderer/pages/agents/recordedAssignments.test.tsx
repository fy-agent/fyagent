import {
  cleanup,
  render,
  renderHook,
  screen,
  waitFor,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";

import {
  AgentMcpSection,
  AgentSkillsSection,
} from "@/pages/agents/AgentAssignmentSections";
import { resetBulkAssignmentPendingLocks } from "@/shared/features/bulk-assignment";
import { mcpAssignmentItem } from "@/shared/features/assignment-items";
import { useAssignmentRecovery } from "@/shared/features/controls/useAssignmentRecovery";
import type { PendingAssignment } from "@/shared/features/change-snapshots";
import { resetUndoToastStore } from "@/shared/features/change-snapshots-ui/undoToastStore";
import { PRODUCT_DIRECTORY } from "@/shared/features/directory";
import { FeatureProvider } from "@/shared/features/provider";
import {
  createAssignments,
  createMcpAssignments,
  type InstalledSkill,
  type McpServer,
} from "@/shared/features/types";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { mockReadiness } from "../mcp/assignmentReadiness";
import { assignmentReceipt } from "./assignmentReceipt";

afterEach(() => {
  cleanup();
  resetUndoToastStore();
  resetBulkAssignmentPendingLocks();
});

function setup(kind: "mcp" | "skill") {
  const ports = createBrowserFeaturePorts();
  mockReadiness(ports, { codex: "installed" });
  const skill: InstalledSkill = {
    id: "alpha",
    name: "样例",
    apps: createAssignments([]),
    directory: "alpha",
    installedAt: 1,
    updatedAt: 2,
    sourceRevision: "a".repeat(64),
    contentHash: "hash",
  };
  const server: McpServer = {
    id: "alpha",
    name: "样例",
    apps: createMcpAssignments([]),
    server: { type: "stdio", command: "fixture" },
  };
  const pending: PendingAssignment = {
    operationId: "77777777-aaaa-4aaa-8aaa-aaaaaaaaaaa1",
    targetId: kind === "mcp" ? "mcp.toggle" : "skill.bulk",
    state: "pending_verification",
    snapshotId: null,
    changedIndices: [],
    missingCount: 0,
    preconfigureOnly: false,
    operations: [{ id: "alpha", target: "codex", enabled: true }],
  };
  ports.mcp.getAll = vi.fn(async () => ({ alpha: structuredClone(server) }));
  ports.skills.getInstalled = vi.fn(async () => [structuredClone(skill)]);
  ports.mcp.toggleApp = vi.fn(async () => undefined);
  ports.skills.toggleApp = vi.fn(async () => true);
  const list = vi.fn<typeof ports.changeSnapshots.pendingAssignments>(
    async () => [],
  );
  const ack = vi.fn(async () => pending);
  const deliver = vi.fn(async () => {});
  const assign = vi.fn<typeof ports.changeSnapshots.assign>();
  Object.assign(ports.changeSnapshots, {
    pendingAssignments: list,
    acknowledgeAssignment: ack,
    confirmAssignmentDelivery: deliver,
    assign,
  });
  const user = userEvent.setup();
  const renderSection = (agent: "codex" | "workbuddy") => {
    const Section = kind === "mcp" ? AgentMcpSection : AgentSkillsSection;
    const entry =
      agent === "workbuddy"
        ? PRODUCT_DIRECTORY.find((item) => item.agentId === "workbuddy")!
        : PRODUCT_DIRECTORY.find((item) => item.agentId === "codex")!;
    render(
      <FeatureProvider ports={ports}>
        <Section entry={entry} onOpenManagement={vi.fn()} />
      </FeatureProvider>,
    );
    return entry;
  };
  const mount = async (agent: "codex" | "workbuddy" = "codex") => {
    const entry = renderSection(agent);
    return screen.findByRole("switch", {
      name: "在 " + entry.displayName + " 中使用 样例",
    });
  };
  return {
    user,
    mount,
    renderSection,
    ports,
    skill,
    server,
    pending,
    list,
    ack,
    deliver,
    assign,
  };
}

it.each(["mcp", "skill"] as const)(
  "从软件页重开 %s 先找未决分配，核对完成前不可重写",
  async (kind) => {
    const {
      user,
      mount,
      ports,
      skill,
      server,
      pending,
      list,
      ack,
      deliver,
      assign,
    } = setup(kind);
    list.mockImplementation(async () => [structuredClone(pending)]);
    const toggle = await mount();
    expect(list).toHaveBeenCalledWith(kind);
    expect(toggle).toBeDisabled();
    await user.click(toggle);
    expect(ack).not.toHaveBeenCalled();
    pending.state = "confirmed";
    pending.changedIndices = [0];
    pending.snapshotId = "77777777-aaaa-4aaa-8aaa-aaaaaaaaaaa2";
    skill.apps.codex = server.apps.codex = true;
    await user.click(
      await screen.findByRole("button", { name: "重新读取分配结果" }),
    );
    await waitFor(() =>
      expect(deliver).toHaveBeenCalledExactlyOnceWith(pending),
    );
    expect(ack).toHaveBeenCalledExactlyOnceWith(pending.operationId);
    expect(toggle).toBeEnabled();
    expect(toggle).toBeChecked();
    expect(
      ports[kind === "mcp" ? "mcp" : "skills"].toggleApp,
    ).not.toHaveBeenCalled();
    expect(assign).not.toHaveBeenCalled();
  },
);

it.each(["mcp", "skill"] as const)(
  "软件页 %s 丢回复后只核对原操作，不泄漏异常或补发",
  async (kind) => {
    const { user, mount, ports, pending, list, assign } = setup(kind);
    assign.mockImplementation(async (_, args) => {
      pending.operationId = args.operationId!;
      list.mockResolvedValue([pending]);
      throw new Error("PRIVATE-SENTINEL");
    });
    const toggle = await mount();
    await user.click(toggle);
    expect(assign).toHaveBeenCalledWith(
      pending.targetId,
      expect.objectContaining({
        ids: ["alpha"],
        enabled: true,
        target: "codex",
        operationId: expect.any(String),
        expectedIdentities: { alpha: expect.any(Object) },
        ...(kind === "skill"
          ? { expectedVersions: { alpha: "a".repeat(64) } }
          : {}),
      }),
    );
    const read = await screen.findByRole("button", {
      name: "重新读取分配结果",
    });
    expect(toggle).toBeDisabled();
    expect(document.body).not.toHaveTextContent("PRIVATE-SENTINEL");
    await user.click(toggle);
    await user.click(read);
    expect(assign).toHaveBeenCalledTimes(1);
    expect(
      ports[kind === "mcp" ? "mcp" : "skills"].toggleApp,
    ).not.toHaveBeenCalled();
    expect(toggle).toBeDisabled();
  },
);

it.each(["mcp", "skill"] as const)(
  "软件页 %s 目标已卸载时不写入也不改存偏好",
  async (kind) => {
    const { user, mount, ports, assign } = setup(kind);
    mockReadiness(ports, { codex: "not_installed" });
    const toggle = await mount();
    await user.click(toggle);
    expect(ports.agentInstallReadiness.get).toHaveBeenCalledWith("codex");
    expect(assign).not.toHaveBeenCalled();
    expect(
      ports[kind === "mcp" ? "mcp" : "skills"].toggleApp,
    ).not.toHaveBeenCalled();
    expect(toggle).not.toBeChecked();
  },
);

const trustDialog = { name: "需要在 WorkBuddy 中信任 MCP" };
function setupWorkBuddy() {
  const fixture = setup("mcp");
  const { ports, pending, server, list } = fixture;
  mockReadiness(ports, { workbuddy: "installed" });
  pending.operations = [{ id: "alpha", target: "workbuddy", enabled: true }];
  const confirm = () => {
    pending.state = "confirmed";
    pending.snapshotId = "77777777-aaaa-4aaa-8aaa-aaaaaaaaaaa2";
    pending.changedIndices = [0];
    server.apps.workbuddy = true;
  };
  const record = () =>
    list.mockImplementation(async () => [structuredClone(pending)]);
  return { ...fixture, confirm, record };
}

it.each(["丢回执", "直接确认"])(
  "WorkBuddy 启用 MCP %s，原单确认后提示信任，重复读取不重复提示",
  async (reply) => {
    const { mount, user, pending, assign, record, confirm, deliver } =
      setupWorkBuddy();
    assign.mockImplementation(async (_, args) => {
      pending.operationId = args.operationId!;
      record();
      if (reply === "直接确认") {
        confirm();
        return assignmentReceipt(args);
      }
      throw new Error("PRIVATE-SENTINEL");
    });
    deliver.mockRejectedValueOnce(new Error("PRIVATE-DELIVERY"));
    const toggle = await mount("workbuddy");
    await user.click(toggle);
    const read = () =>
      screen.findByRole("button", { name: "重新读取分配结果" });
    if (reply === "丢回执") {
      const retry = await read();
      expect(toggle).toBeDisabled();
      expect(screen.queryByRole("dialog", trustDialog)).not.toBeInTheDocument();
      confirm();
      await user.click(retry);
    }
    await waitFor(() =>
      expect(deliver).toHaveBeenCalledExactlyOnceWith(pending),
    );
    expect(toggle).toBeChecked();
    expect(await screen.findByRole("dialog", trustDialog)).toBeVisible();
    await user.click(screen.getByRole("button", { name: "知道了" }));
    await waitFor(() =>
      expect(screen.queryByRole("dialog", trustDialog)).not.toBeInTheDocument(),
    );
    await user.click(await read());
    await waitFor(() => expect(deliver).toHaveBeenCalledTimes(2));
    expect(screen.queryByRole("dialog", trustDialog)).not.toBeInTheDocument();
    expect(assign).toHaveBeenCalledTimes(1);
    expect(document.body).not.toHaveTextContent("PRIVATE-");
  },
);

it.each([
  "启用",
  "停用",
  "仅预配置",
  "确认时降级",
  "未核实",
  "失败",
  "其他软件",
  "只改变了另一软件",
])("重开 WorkBuddy 只为实际已启用的 MCP 提示信任，%s", async (state) => {
  const {
    renderSection,
    user,
    pending,
    server,
    ack,
    assign,
    confirm,
    record,
    deliver,
  } = setupWorkBuddy();
  confirm();
  if (state === "停用") {
    pending.operations = [{ id: "alpha", target: "workbuddy", enabled: false }];
    server.apps.workbuddy = false;
  }
  if (state === "仅预配置") {
    pending.preconfigureOnly = true;
    server.apps.workbuddy = false;
    server.preconfiguredTargets = ["workbuddy"];
  }
  if (state === "确认时降级") {
    ack.mockResolvedValue({
      ...pending,
      state: "conflict",
      changedIndices: [],
      snapshotId: null,
    });
  }
  if (state === "未核实") server.apps.workbuddy = false;
  if (state === "失败") {
    pending.state = "failed";
    pending.changedIndices = [];
    pending.snapshotId = null;
    server.apps.workbuddy = false;
  }
  if (state === "只改变了另一软件") {
    pending.targetId = "mcp.bulk";
    pending.operations.push({ id: "alpha", target: "codex", enabled: true });
    pending.changedIndices = [1];
    server.apps.codex = true;
  }
  if (state === "其他软件") {
    pending.operations = [{ id: "alpha", target: "codex", enabled: true }];
    server.apps.workbuddy = false;
    server.apps.codex = true;
  }
  record();
  renderSection("workbuddy");
  if (state === "未核实") {
    await screen.findByRole("button", { name: "重新读取分配结果" });
    expect(ack).not.toHaveBeenCalled();
    expect(deliver).not.toHaveBeenCalled();
  } else {
    await waitFor(() => expect(deliver).toHaveBeenCalledTimes(1));
  }
  if (state === "启用") {
    expect(await screen.findByRole("dialog", trustDialog)).toBeVisible();
    await user.click(screen.getByRole("button", { name: "知道了" }));
    expect(
      await screen.findByRole("switch", { name: "在 WorkBuddy 中使用 样例" }),
    ).toBeChecked();
  } else {
    expect(screen.queryByRole("dialog", trustDialog)).not.toBeInTheDocument();
  }
  expect(assign).not.toHaveBeenCalled();
});

it("恢复后的界面提示失败不影响核对、交付和解锁", async () => {
  const { ports, pending, server, confirm, record, ack, deliver } =
    setupWorkBuddy();
  confirm();
  record();
  const read = async () => [mcpAssignmentItem(server)];
  const notify = vi.fn(() => {
    throw new Error("PRIVATE-UI");
  });
  const { result } = renderHook(() =>
    useAssignmentRecovery("MCP", ports.changeSnapshots, read, notify),
  );
  await waitFor(() => expect(deliver).toHaveBeenCalledExactlyOnceWith(pending));
  expect(ack).toHaveBeenCalledTimes(1);
  expect(notify).toHaveBeenCalledExactlyOnceWith(pending.operations);
  expect(result.current.blocked).toBe(false);
  expect(result.current.owns(pending.operationId)).toBe(false);
});
