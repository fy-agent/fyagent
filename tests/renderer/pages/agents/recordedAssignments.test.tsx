import { cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";

import {
  AgentMcpSection,
  AgentSkillsSection,
} from "@/pages/agents/AgentAssignmentSections";
import { resetBulkAssignmentPendingLocks } from "@/shared/features/bulk-assignment";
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
  const mount = async () => {
    const Section = kind === "mcp" ? AgentMcpSection : AgentSkillsSection;
    const entry = PRODUCT_DIRECTORY.find((item) => item.agentId === "codex")!;
    render(
      <FeatureProvider ports={ports}>
        <Section entry={entry} onOpenManagement={vi.fn()} />
      </FeatureProvider>,
    );
    return screen.findByRole("switch", { name: "在 Codex 中使用 样例" });
  };
  return {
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
