import {
  cleanup,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";

import { SkillsPage } from "@/pages/skills/Page";
import { resetBulkAssignmentPendingLocks } from "@/shared/features/bulk-assignment";
import type { PendingAssignment } from "@/shared/features/change-snapshots";
import { resetUndoToastStore } from "@/shared/features/change-snapshots-ui/undoToastStore";
import { FeatureProvider } from "@/shared/features/provider";
import {
  createAssignments,
  type InstalledSkill,
} from "@/shared/features/types";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { mockReadiness } from "../mcp/assignmentReadiness";

afterEach(() => {
  cleanup();
  resetUndoToastStore();
  resetBulkAssignmentPendingLocks();
});

function setup() {
  const ports = createBrowserFeaturePorts();
  mockReadiness(ports, { workbuddy: "installed", "claude-code": "installed" });
  const skill: InstalledSkill = {
    id: "alpha",
    name: "样例",
    directory: "alpha",
    contentHash: "hash",
    installedAt: 1,
    updatedAt: 2,
    apps: createAssignments(["workbuddy"]),
    sourceRevision: "a".repeat(64),
  };
  const install = vi.fn(async () => [structuredClone(skill)]);
  const assign = vi.fn<typeof ports.changeSnapshots.assign>();
  const verify = vi.fn<typeof ports.changeSnapshots.verifyAssignment>();
  const list = vi.fn<typeof ports.changeSnapshots.pendingAssignments>(
    async () => [],
  );
  ports.skills.pickZip = vi.fn(async () => "/fixture/skill.zip");
  ports.skills.installFromZip = install;
  ports.skills.scanUnmanaged = vi.fn(async () => []);
  ports.skills.getInstalled = vi.fn(async () =>
    install.mock.calls.length ? [structuredClone(skill)] : [],
  );
  ports.skills.toggleApp = vi.fn(async () => true);
  ports.changeSnapshots.assign = assign;
  ports.changeSnapshots.verifyAssignment = verify;
  ports.changeSnapshots.pendingAssignments = list;

  const user = userEvent.setup();
  const start = async () => {
    await user.click(
      await screen.findByRole("button", { name: "从 ZIP 安装" }),
    );
    const picker = within(
      await screen.findByRole("dialog", { name: "从 ZIP 安装" }),
    );
    await waitFor(() =>
      expect(picker.getByRole("checkbox", { name: "WorkBuddy" })).toBeChecked(),
    );
    expect(picker.getByRole("checkbox", { name: "Claude Code" })).toBeChecked();
    await user.click(picker.getByRole("button", { name: "安装" }));
  };
  render(
    <FeatureProvider ports={ports}>
      <SkillsPage />
    </FeatureProvider>,
  );
  return { user, ports, skill, install, assign, list, verify, start };
}

it("补装目标丢回执后只读核对，不允许重跑安装或单项写入", async () => {
  const { user, ports, install, assign, list, start } = setup();
  assign.mockImplementation(async (targetId, args) => {
    const pending: PendingAssignment = {
      operationId: args.operationId!,
      targetId,
      operations: [{ id: "alpha", target: "claude", enabled: true }],
      state: "pending_verification",
      preconfigureOnly: false,
      changedIndices: [],
      missingCount: 0,
      snapshotId: null,
    };
    list.mockResolvedValue([pending]);
    throw new Error("PRIVATE-SENTINEL");
  });
  await start();
  expect(assign).toHaveBeenCalledTimes(1);
  const read = await screen.findByRole("button", { name: "重新读取分配结果" });
  expect(document.body).not.toHaveTextContent("PRIVATE-SENTINEL");
  expect(document.body).not.toHaveTextContent(
    "已安装到 WorkBuddy、Claude Code",
  );
  await user.click(read);
  await start();
  await screen.findByText(/请先核对.*分配结果/);
  expect(install).toHaveBeenCalledTimes(1);
  expect(assign).toHaveBeenCalledTimes(1);
  expect(ports.skills.toggleApp).not.toHaveBeenCalled();
});

it.each([true, false])(
  "补装全同值只读核对目标文件，核对结果 %s",
  async (matches) => {
    const { ports, skill, assign, verify, start } = setup();
    skill.apps.claude = true;
    verify.mockResolvedValue(matches);
    await start();
    expect(verify).toHaveBeenCalledWith(
      "skill.bulk",
      expect.objectContaining({
        ids: ["alpha"],
        target: "claude",
        enabled: true,
        expectedVersions: { alpha: skill.sourceRevision },
      }),
    );
    expect(
      await screen.findByText(
        matches ? /已安装到 WorkBuddy、Claude Code/ : /未完成：Claude Code/,
      ),
    ).toBeVisible();
    expect(assign).not.toHaveBeenCalled();
    expect(ports.skills.toggleApp).not.toHaveBeenCalled();
  },
);

it("首目标安装返回后来源版本变化，停止追加并要求重新核对", async () => {
  const { ports, skill, install, assign, verify, start } = setup();
  install.mockImplementation(async () => {
    const prior = structuredClone(skill);
    skill.sourceRevision = "b".repeat(64);
    return [prior];
  });
  await start();
  expect(await screen.findByText(/未完成：Claude Code/)).toBeVisible();
  expect(verify).not.toHaveBeenCalled();
  expect(assign).not.toHaveBeenCalled();
  expect(ports.skills.toggleApp).not.toHaveBeenCalled();
});

it("安装回执与原生观察的路径和时间不同，核对独立身份后使用新观测版本", async () => {
  const { skill, install, assign, start } = setup();
  install.mockImplementation(async () => {
    const prior = {
      ...skill,
      sourceRevision: undefined,
      installedAt: 10,
      updatedAt: 0,
    };
    skill.installedAt = 0;
    skill.updatedAt = 11;
    skill.path = "/fixture/alpha";
    return [prior];
  });
  assign.mockImplementation(async (_, args) => {
    skill.apps.claude = true;
    return {
      operationId: args.operationId,
      contractVersion: 2,
      snapshotId: "77777777-aaaa-4aaa-8aaa-aaaaaaaaaaa2",
      submittedCount: 1,
      confirmedNetChangedCount: 1,
      pendingVerificationCount: 0,
      conflictCount: 0,
      failedCount: 0,
      items: [{ id: "alpha", status: "confirmed" }],
    };
  });
  await start();
  expect(assign).toHaveBeenCalledWith(
    "skill.bulk",
    expect.objectContaining({
      expectedIdentities: {
        alpha: expect.objectContaining({
          path: "/fixture/alpha",
          installedAt: 0,
          updatedAt: 11,
          sourceRevision: skill.sourceRevision,
        }),
      },
    }),
  );
  expect(
    await screen.findByText(/已安装到 WorkBuddy、Claude Code/),
  ).toBeVisible();
});

it.each(["contentHash", "directory", "name", "path"] as const)(
  "安装回执 %s 漂移不能使用另一个同 ID 的 Skill",
  async (field) => {
    const { ports, skill, install, assign, start } = setup();
    skill.path = "/fixture/alpha";
    install.mockImplementation(async () => {
      const prior = { ...skill, sourceRevision: undefined };
      skill[field] = "other";
      return [prior];
    });
    await start();
    expect(await screen.findByText(/未完成：Claude Code/)).toBeVisible();
    expect(assign).not.toHaveBeenCalled();
    expect(ports.skills.toggleApp).not.toHaveBeenCalled();
  },
);

it("ZIP 多个 Skill 按目标登记，前一目标回执核对后才追加下一目标", async () => {
  const { ports, skill, install, assign, start } = setup();
  mockReadiness(ports, {
    workbuddy: "installed",
    "claude-code": "installed",
    opencode: "installed",
  });
  const skills = [
    skill,
    {
      ...structuredClone(skill),
      id: "beta",
      directory: "beta",
      name: "第二项",
      sourceRevision: "b".repeat(64),
    },
  ];
  install.mockImplementation(async () => structuredClone(skills));
  ports.skills.getInstalled = vi.fn(async () =>
    install.mock.calls.length ? structuredClone(skills) : [],
  );
  const delivered: string[] = [];
  const records = new Map<string, PendingAssignment>();
  ports.changeSnapshots.acknowledgeAssignment = async (id) =>
    records.get(id) ?? null;
  ports.changeSnapshots.confirmAssignmentDelivery = async (record) => {
    delivered.push(record.operationId);
  };
  assign.mockImplementation(async (targetId, args) => {
    for (const s of skills) s.apps[args.target] = true;
    const snapshotId = "77777777-aaaa-4aaa-8aaa-aaaaaaaaaaa2";
    records.set(args.operationId!, {
      operationId: args.operationId!,
      targetId,
      operations: args.ids.map((id) => ({
        id,
        target: args.target,
        enabled: true,
      })),
      state: "confirmed",
      snapshotId,
      preconfigureOnly: false,
      missingCount: 0,
      changedIndices: [0, 1],
    });
    return {
      operationId: args.operationId,
      contractVersion: 2,
      snapshotId,
      submittedCount: 2,
      confirmedNetChangedCount: 2,
      pendingVerificationCount: 0,
      conflictCount: 0,
      failedCount: 0,
      items: args.ids.map((id) => ({ id, status: "confirmed" as const })),
    };
  });
  await start();
  await waitFor(() => expect(delivered).toHaveLength(2));
  expect(assign.mock.calls.map(([, args]) => args.target)).toEqual([
    "claude",
    "opencode",
  ]);
  for (const [, args] of assign.mock.calls) {
    expect(args.ids).toEqual(["alpha", "beta"]);
    expect(args.expectedVersions).toEqual({
      alpha: "a".repeat(64),
      beta: "b".repeat(64),
    });
  }
  expect(new Set(delivered).size).toBe(2);
  expect(ports.skills.toggleApp).not.toHaveBeenCalled();
});

it("一次来源失配后即使下个目标恢复同名，也要重新预览", async () => {
  const { ports, skill, install, assign, start } = setup();
  mockReadiness(ports, {
    workbuddy: "installed",
    "claude-code": "installed",
    opencode: "installed",
  });
  let observations = 0;
  ports.skills.getInstalled = vi.fn(async () => {
    if (!install.mock.calls.length) return [];
    observations++;
    return [
      {
        ...structuredClone(skill),
        sourceRevision:
          observations === 1 ? "b".repeat(64) : skill.sourceRevision,
      },
    ];
  });
  await start();
  await waitFor(() => expect(observations).toBeGreaterThanOrEqual(2));
  expect(assign).not.toHaveBeenCalled();
  expect(await screen.findByText(/未完成：Claude Code/)).toBeVisible();
  expect(ports.skills.toggleApp).not.toHaveBeenCalled();
});
