import {
  act,
  cleanup,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";

import {
  mcpAssignmentItem,
  skillAssignmentItem,
} from "@/shared/features/assignment-items";
import { settleMatrix } from "@/shared/features/controls/matrixVerification";
import { executeTrackedAssignment } from "@/shared/features/controls/useAssignmentActions";
import { McpPage } from "@/pages/mcp/Page";
import { SkillsPage } from "@/pages/skills/Page";
import {
  getBulkAssignmentPendingLocksSnapshot,
  isBulkAssignmentOperationInFlight,
  resetBulkAssignmentPendingLocks,
} from "@/shared/features/bulk-assignment";
import type { PendingAssignment } from "@/shared/features/change-snapshots";
import {
  getUndoToastsSnapshot,
  resetUndoToastStore,
} from "@/shared/features/change-snapshots-ui/undoToastStore";
import {
  useAssignmentRecovery,
  type AssignmentRecovery,
} from "@/shared/features/controls/useAssignmentRecovery";
import { FeatureProvider } from "@/shared/features/provider";
import {
  createMcpAssignments,
  createAssignments,
  type InstalledSkill,
  type McpServer,
} from "@/shared/features/types";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { mockReadiness } from "./assignmentReadiness";
const operationId = "77777777-aaaa-4aaa-8aaa-aaaaaaaaaaa1";
const snapshotId = "77777777-aaaa-4aaa-8aaa-aaaaaaaaaaa2";

afterEach(() => {
  cleanup();
  resetUndoToastStore();
  resetBulkAssignmentPendingLocks();
});

function fixture(kind: "mcp" | "skill" = "mcp") {
  const ports = createBrowserFeaturePorts();
  mockReadiness(ports, {
    codex: "installed",
    "claude-code": "installed",
    workbuddy: "installed",
  });
  const service: McpServer = {
    id: "sample",
    name: "演示资源",
    apps: createMcpAssignments([]),
    server: { type: "stdio", command: "fixture" },
  };
  const skill: InstalledSkill = {
    id: "sample",
    name: "演示资源",
    directory: "sample",
    apps: createAssignments([]),
    contentHash: "hash",
    installedAt: 1,
    updatedAt: 1,
    readOnly: false,
    readOnlyTargets: [],
  };
  ports.mcp.getAll = vi.fn(async () => ({
    sample: { ...service, apps: { ...service.apps } },
  }));
  ports.skills.getInstalled = vi.fn(async () => [
    { ...skill, apps: { ...skill.apps } },
  ]);
  const pending: PendingAssignment = {
    operationId,
    targetId: kind === "mcp" ? "mcp.bulk" : "skill.bulk",
    preconfigureOnly: false,
    snapshotId: null,
    state: "pending_verification",
    changedIndices: [],
    missingCount: 0,
    operations: [{ id: "sample", target: "codex", enabled: true }],
  };
  let lastListed: PendingAssignment[] = [];
  const list = vi.fn<typeof ports.changeSnapshots.pendingAssignments>(
    async () => [],
  );
  const ack = vi.fn<typeof ports.changeSnapshots.acknowledgeAssignment>(
    async (id) => lastListed.find((row) => row.operationId === id) ?? null,
  );
  ports.changeSnapshots.pendingAssignments = async (targetKind) => {
    lastListed = await list(targetKind);
    return lastListed;
  };
  ports.changeSnapshots.acknowledgeAssignment = ack;
  ports.changeSnapshots.assign = vi.fn();
  ports.changeSnapshots.batchToggleMcpApp = vi.fn();
  ports.changeSnapshots.batchToggleSkillApp = vi.fn();
  const mount = () =>
    render(
      <FeatureProvider ports={ports}>
        {kind === "mcp" ? <McpPage /> : <SkillsPage />}
      </FeatureProvider>,
    );
  const user = userEvent.setup();
  const matrix = async () => {
    await user.click(await screen.findByRole("button", { name: "分配矩阵" }));
    return within(await screen.findByTestId("resource-assignment-matrix"));
  };
  return { ports, list, ack, service, skill, mount, pending, user, matrix };
}

it.each(["mcp", "skill"] as const)(
  "重启打开 %s 时，同一资源不同目标分别锁住，等待真实读回且不补发",
  async (kind) => {
    const { ports, list, ack, pending, user, mount, matrix, service, skill } =
      fixture(kind);
    pending.operations.push({ id: "sample", target: "claude", enabled: true });
    list.mockImplementation(async () => [pending]);
    mount();
    const controls = await matrix();
    const codex = controls.getByRole("checkbox", { name: "演示资源 · Codex" });
    const claude = controls.getByRole("checkbox", {
      name: "演示资源 · Claude Code",
    });
    expect(list).toHaveBeenCalledWith(kind);
    await waitFor(() => expect(codex).toBeDisabled());
    expect(claude).toBeDisabled();
    expect(
      controls.getByRole("checkbox", { name: "演示资源 · WorkBuddy" }),
    ).toBeEnabled();
    expect(ack).not.toHaveBeenCalled();
    const confirmed: PendingAssignment = {
      ...pending,
      state: "confirmed",
      snapshotId,
      changedIndices: [0, 1],
    };
    list.mockImplementation(async () => [confirmed]);
    service.apps.codex = true;
    skill.apps.codex = true;
    await user.click(screen.getByRole("button", { name: "重新读取分配结果" }));
    await waitFor(() => expect(list).toHaveBeenCalledTimes(2));
    expect(ack).not.toHaveBeenCalled();
    expect(codex).toBeDisabled();
    expect(getUndoToastsSnapshot()).toHaveLength(0);
    service.apps.claude = true;
    skill.apps.claude = true;
    await user.click(
      await screen.findByRole("button", { name: "重新读取分配结果" }),
    );
    await waitFor(() =>
      expect(ack).toHaveBeenCalledExactlyOnceWith(operationId),
    );
    await waitFor(() => expect(codex).toBeEnabled());
    expect(codex).toBeChecked();
    expect(claude).toBeChecked();
    expect(getUndoToastsSnapshot()).toHaveLength(1);
    expect(getUndoToastsSnapshot()[0]).toMatchObject({
      snapshotId,
      summary: `批量更新 2 项 ${kind === "mcp" ? "MCP" : "Skill"} 分配`,
      apps: ["codex", "claude"],
    });
    expect(ports.changeSnapshots.assign).not.toHaveBeenCalled();
    expect(ports.changeSnapshots.batchToggleMcpApp).not.toHaveBeenCalled();
    expect(ports.changeSnapshots.batchToggleSkillApp).not.toHaveBeenCalled();
  },
);

it.each(["mcp", "skill"] as const)(
  "%s 矩阵丢失回复时保留编号并锁住单点与矩阵，读到冲突后可重新预览",
  async (kind) => {
    const { ports, list, ack, pending, user, mount, matrix } = fixture(kind);
    const submit = vi.fn<typeof ports.changeSnapshots.batchToggleMcpApp>(
      async (args) => {
        list.mockImplementation(async () => [
          { ...pending, operationId: args.operationId! },
        ]);
        throw new Error("PRIVATE-DIAGNOSTICS");
      },
    );
    if (kind === "mcp") ports.changeSnapshots.batchToggleMcpApp = submit;
    else ports.changeSnapshots.batchToggleSkillApp = submit;
    mount();
    const controls = await matrix();
    const cell = controls.getByRole("checkbox", { name: "演示资源 · Codex" });
    await user.click(cell);
    await user.click(controls.getByRole("button", { name: "应用更改 (1)" }));
    await user.click(controls.getByRole("button", { name: "确认应用 (1)" }));
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    const id = submit.mock.calls[0][0].operationId;
    expect(id).toMatch(
      /^[a-f0-9]{8}-[a-f0-9]{4}-4[a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}$/,
    );
    await waitFor(() => expect(list.mock.calls.length).toBeGreaterThan(1));
    expect(cell).toBeDisabled();
    expect(screen.queryByText(/已保留在草稿中可重试/)).toBeNull();
    expect(document.body).not.toHaveTextContent("PRIVATE-DIAGNOSTICS");
    await user.click(screen.getByRole("button", { name: "列表详情" }));
    const toggle = screen.getByRole("switch", {
      name: `Codex ${kind === "mcp" ? "MCP" : "Skill"} 分配`,
    });
    expect(toggle).toBeDisabled();
    expect(ack).not.toHaveBeenCalled();
    list.mockImplementation(async () => [
      { ...pending, operationId: id!, state: "conflict" },
    ]);
    await user.click(
      await screen.findByRole("button", { name: "重新读取分配结果" }),
    );
    await waitFor(() => expect(toggle).toBeEnabled());
    expect(ack).toHaveBeenCalledExactlyOnceWith(id);
    expect(screen.getByText(/冲突.*重新预览/)).toBeVisible();
    expect(ports.changeSnapshots.assign).not.toHaveBeenCalled();
    expect(submit).toHaveBeenCalledOnce();
  },
);

it("已确认的预配置按偏好核对，不能把实际启用当成已保存的偏好", async () => {
  const { list, ack, service, mount, pending, user } = fixture();
  service.apps.codex = true;
  list.mockImplementation(async () => [
    { ...pending, preconfigureOnly: true, state: "unchanged" },
  ]);
  mount();
  const refresh = await screen.findByRole("button", {
    name: "重新读取分配结果",
  });
  expect(ack).not.toHaveBeenCalled();
  service.preconfiguredTargets = ["codex"];
  await user.click(refresh);
  await waitFor(() => expect(ack).toHaveBeenCalledExactlyOnceWith(operationId));
});

it("待核对记录暂时读不到时禁止提交，重新读取成功后恢复", async () => {
  const { list, ports, mount, user } = fixture();
  list.mockRejectedValueOnce(new Error("PRIVATE-DIAGNOSTICS"));
  mount();
  const toggle = await screen.findByRole("switch", { name: "Codex MCP 分配" });
  expect(toggle).toBeDisabled();
  await user.click(toggle);
  expect(ports.changeSnapshots.assign).not.toHaveBeenCalled();
  await user.click(screen.getByRole("button", { name: "重新读取分配结果" }));
  await waitFor(() => expect(toggle).toBeEnabled());
  expect(document.body).not.toHaveTextContent("PRIVATE-DIAGNOSTICS");
});

it("矩阵正常提交后只确认同一操作，重新打开不再出现旧提示", async () => {
  const { ports, ack, service, mount, matrix, user } = fixture();
  const submit = vi.fn<typeof ports.changeSnapshots.batchToggleMcpApp>(
    async (args) => {
      service.apps.codex = true;
      ack.mockResolvedValueOnce({
        operationId: args.operationId!,
        targetId: "mcp.bulk",
        preconfigureOnly: false,
        state: "confirmed",
        snapshotId,
        changedIndices: [0],
        missingCount: 0,
        operations: [{ id: "sample", target: "codex", enabled: true }],
      });
      return { snapshotId };
    },
  );
  ports.changeSnapshots.batchToggleMcpApp = submit;
  const view = mount();
  const controls = await matrix();
  await user.click(
    controls.getByRole("checkbox", { name: "演示资源 · Codex" }),
  );
  await user.click(controls.getByRole("button", { name: "应用更改 (1)" }));
  await user.click(controls.getByRole("button", { name: "确认应用 (1)" }));
  await waitFor(() =>
    expect(ack).toHaveBeenCalledExactlyOnceWith(
      submit.mock.calls[0][0].operationId,
    ),
  );
  expect(getUndoToastsSnapshot()).toHaveLength(1);
  expect(getUndoToastsSnapshot()[0]?.snapshotId).toBe(snapshotId);
  view.unmount();
  mount();
  expect(
    await screen.findByRole("switch", { name: "Codex MCP 分配" }),
  ).toBeChecked();
  expect(screen.queryByText(/上次有.*待核对/)).toBeNull();
  expect(submit).toHaveBeenCalledOnce();
});

it("同会话单点丢失回复，使用原操作的本机核对结果而不重复写入", async () => {
  const { ports, ack, list, service, mount, pending, user } = fixture();
  const submit = vi.fn<typeof ports.changeSnapshots.assign>(
    async (targetId, args) => {
      list.mockImplementation(async () => [
        { ...pending, targetId, operationId: args.operationId! },
      ]);
      throw new Error("missing response");
    },
  );
  ports.changeSnapshots.assign = submit;
  mount();
  const toggle = await screen.findByRole("switch", { name: "Codex MCP 分配" });
  await user.click(toggle);
  const retry = await screen.findByRole("button", { name: "刷新核对" });
  expect(toggle).toBeDisabled();
  expect(ack).not.toHaveBeenCalled();
  const id = submit.mock.calls[0][1].operationId!;
  service.apps.codex = true;
  list.mockImplementation(async () => [
    {
      ...pending,
      operationId: id,
      targetId: "mcp.toggle",
      state: "confirmed",
      snapshotId,
      changedIndices: [0],
    },
  ]);
  await user.click(retry);
  await waitFor(() => expect(toggle).toBeEnabled());
  expect(toggle).toBeChecked();
  expect(submit).toHaveBeenCalledOnce();
  expect(ack).toHaveBeenCalledExactlyOnceWith(id);
  expect(getUndoToastsSnapshot()).toHaveLength(1);
  expect(getUndoToastsSnapshot()[0]).toMatchObject({
    snapshotId,
    summary: "已为 Codex 启用 演示资源",
    apps: ["codex"],
  });
});

it("重启恢复的未核对格在批量窗口也不可选，冲突核对只读且可重新预览", async () => {
  const { ports, list, ack, pending, user, mount } = fixture();
  list.mockResolvedValue([pending]);
  mount();
  await screen.findByRole("button", { name: "重新读取分配结果" });
  await user.click(screen.getByRole("button", { name: "批量分配" }));
  const dialog = within(
    await screen.findByRole("dialog", { name: "MCP 批量分配" }),
  );
  await user.selectOptions(
    dialog.getByRole("combobox", { name: "目标软件" }),
    "codex",
  );
  const choose = dialog.getByRole("checkbox", { name: "选择 演示资源" });
  expect(choose).toBeDisabled();
  list.mockResolvedValue([{ ...pending, state: "conflict" }]);
  await user.click(dialog.getByRole("button", { name: "刷新核对" }));
  await waitFor(() => expect(choose).toBeEnabled());
  expect(ack).toHaveBeenCalledExactlyOnceWith(operationId);
  expect(ports.changeSnapshots.assign).not.toHaveBeenCalled();
});

it("矩阵响应看似成功、页面读回不符时，应继续按原始待核对记录锁住，核实后清掉旧提示", async () => {
  const { ports, list, ack, service, pending, user, mount, matrix } = fixture();
  const submit = vi.fn<typeof ports.changeSnapshots.batchToggleMcpApp>(
    async (args) => {
      list.mockResolvedValue([{ ...pending, operationId: args.operationId! }]);
      return { snapshotId };
    },
  );
  ports.changeSnapshots.batchToggleMcpApp = submit;
  mount();
  const controls = await matrix();
  const cell = controls.getByRole("checkbox", { name: "演示资源 · Codex" });
  await user.click(cell);
  await user.click(controls.getByRole("button", { name: "应用更改 (1)" }));
  await user.click(controls.getByRole("button", { name: "确认应用 (1)" }));
  const refresh = await screen.findByRole("button", {
    name: "重新读取分配结果",
  });
  expect(cell).toBeDisabled();
  expect(ack).not.toHaveBeenCalled();
  service.apps.codex = true;
  list.mockResolvedValue([
    {
      ...pending,
      operationId: submit.mock.calls[0][0].operationId!,
      state: "confirmed",
      snapshotId,
      changedIndices: [0],
    },
  ]);
  await user.click(refresh);
  await waitFor(() => expect(cell).toBeEnabled());
  expect(cell).toBeChecked();
  expect(getUndoToastsSnapshot()).toHaveLength(1);
  expect(getUndoToastsSnapshot()[0]?.snapshotId).toBe(snapshotId);
  expect(
    screen.queryByText(/仍待核对|仍在核对|重试|已暂停重复提交/),
  ).toBeNull();
  expect(submit).toHaveBeenCalledOnce();
});

it("来自同一编号但已换目标的回执不能解除原格锁定", async () => {
  const { list, ack, pending, user, mount } = fixture();
  list.mockResolvedValue([pending]);
  mount();
  const recheck = await screen.findByRole("button", {
    name: "重新读取分配结果",
  });
  const toggle = screen.getByRole("switch", { name: "Codex MCP 分配" });
  list.mockResolvedValue([
    {
      ...pending,
      state: "unchanged",
      operations: [{ id: "sample", target: "claude", enabled: false }],
    },
  ]);
  await user.click(recheck);
  await waitFor(() => expect(recheck).toBeEnabled());
  expect(ack).not.toHaveBeenCalled();
  expect(toggle).toBeDisabled();
});

it("问题 1：同目标 A 已开、B 关批量开且回包与 lookup 丢失，恢复时仅 B 计为 confirmed（净变化 1），并准确给一次原始 snapshotId 撤销入口", async () => {
  const { ports, list, ack, mount, user } = fixture("mcp");
  const servers: Record<string, McpServer> = {
    a: {
      id: "a",
      name: "已有服务 A",
      apps: createMcpAssignments(["codex"]),
      server: { type: "stdio", command: "fixture-a" },
    },
    b: {
      id: "b",
      name: "新增服务 B",
      apps: createMcpAssignments([]),
      server: { type: "stdio", command: "fixture-b" },
    },
  };
  ports.mcp.getAll = vi.fn(async () =>
    Object.fromEntries(
      Object.entries(servers).map(([k, v]) => [
        k,
        { ...v, apps: { ...v.apps } },
      ]),
    ),
  );
  let capturedOpId = "";
  ports.changeSnapshots.assign = vi.fn(async (_targetId, args) => {
    capturedOpId = args.operationId!;
    servers.b.apps.codex = true;
    const pendingRow: PendingAssignment = {
      operationId: capturedOpId,
      targetId: "mcp.bulk",
      preconfigureOnly: false,
      state: "pending_verification",
      snapshotId: null,
      changedIndices: [],
      missingCount: 0,
      operations: [
        { id: "a", target: "codex", enabled: true },
        { id: "b", target: "codex", enabled: true },
      ],
    };
    list.mockImplementation(async () => [pendingRow]);
    throw new Error("response lost");
  });
  ports.changeSnapshots.lookupAssignment = vi.fn(async () => {
    throw new Error("lookup lost");
  });

  mount();
  await screen.findByRole("heading", { name: "已有服务 A" });
  await user.click(screen.getByRole("button", { name: "批量分配" }));
  const dialog = within(
    await screen.findByRole("dialog", { name: "MCP 批量分配" }),
  );
  await user.selectOptions(
    dialog.getByRole("combobox", { name: "目标软件" }),
    "codex",
  );
  await user.click(dialog.getByRole("button", { name: "选择筛选结果" }));
  await user.click(dialog.getByRole("button", { name: "预览所选 · 2" }));
  await user.click(dialog.getByRole("button", { name: "确认执行 · 1" }));
  await waitFor(() =>
    expect(dialog.getByRole("button", { name: "刷新核对" })).toBeVisible(),
  );
  expect(getUndoToastsSnapshot()).toHaveLength(0);

  const confirmedRow: PendingAssignment = {
    operationId: capturedOpId,
    targetId: "mcp.bulk",
    preconfigureOnly: false,
    state: "confirmed",
    snapshotId,
    changedIndices: [1],
    missingCount: 0,
    operations: [
      { id: "a", target: "codex", enabled: true },
      { id: "b", target: "codex", enabled: true },
    ],
  };
  list.mockImplementation(async () => [confirmedRow]);
  ack.mockResolvedValueOnce(confirmedRow);

  await user.click(dialog.getByRole("button", { name: "刷新核对" }));
  await waitFor(() =>
    expect(dialog.getByRole("button", { name: "完成" })).toBeVisible(),
  );
  expect(dialog.getByText(/已确认净变更 1 项 · 无需更改 1 项/)).toBeVisible();
  expect(ack).toHaveBeenCalledExactlyOnceWith(capturedOpId);
  const toasts = getUndoToastsSnapshot();
  expect(toasts).toHaveLength(1);
  expect(toasts[0]).toMatchObject({
    snapshotId,
    summary: "已为 Codex 启用 新增服务 B",
    apps: ["codex"],
  });
  expect(ports.changeSnapshots.assign).toHaveBeenCalledTimes(1);
});

it("问题 1 & 2：重启恢复混合批次仅计净变化 B=1 并发一次撤销入口，零变化与预配置不出现撤销入口", async () => {
  const { ports, list, ack, mount } = fixture("mcp");
  const servers: Record<string, McpServer> = {
    a: {
      id: "a",
      name: "已有服务 A",
      apps: createMcpAssignments(["codex"]),
      server: { type: "stdio", command: "fixture-a" },
    },
    b: {
      id: "b",
      name: "新增服务 B",
      apps: createMcpAssignments(["codex"]),
      server: { type: "stdio", command: "fixture-b" },
    },
  };
  ports.mcp.getAll = vi.fn(async () =>
    Object.fromEntries(
      Object.entries(servers).map(([k, v]) => [
        k,
        { ...v, apps: { ...v.apps } },
      ]),
    ),
  );
  const confirmedRow: PendingAssignment = {
    operationId,
    targetId: "mcp.bulk",
    preconfigureOnly: false,
    state: "confirmed",
    snapshotId,
    changedIndices: [1],
    missingCount: 0,
    operations: [
      { id: "a", target: "codex", enabled: true },
      { id: "b", target: "codex", enabled: true },
    ],
  };
  list.mockResolvedValueOnce([confirmedRow]);
  ack.mockResolvedValueOnce(confirmedRow);
  const firstView = mount();
  await waitFor(() => expect(ack).toHaveBeenCalledExactlyOnceWith(operationId));
  expect(getUndoToastsSnapshot()).toHaveLength(1);
  expect(getUndoToastsSnapshot()[0]).toMatchObject({
    snapshotId,
    summary: "已为 Codex 启用 新增服务 B",
    apps: ["codex"],
  });
  firstView.unmount();

  resetUndoToastStore();
  const opZero = "77777777-aaaa-4aaa-8aaa-aaaaaaaaaaa3";
  const opPref = "77777777-aaaa-4aaa-8aaa-aaaaaaaaaaa4";
  const snapPref = "77777777-aaaa-4aaa-8aaa-aaaaaaaaaaa5";
  servers.a.preconfiguredTargets = ["claude"];
  const unchangedRow: PendingAssignment = {
    operationId: opZero,
    targetId: "mcp.bulk",
    preconfigureOnly: false,
    state: "unchanged",
    snapshotId: null,
    changedIndices: [],
    missingCount: 0,
    operations: [{ id: "a", target: "codex", enabled: true }],
  };
  const preconfigRow: PendingAssignment = {
    operationId: opPref,
    targetId: "mcp.toggle",
    preconfigureOnly: true,
    state: "confirmed",
    snapshotId: snapPref,
    changedIndices: [0],
    missingCount: 0,
    operations: [{ id: "a", target: "claude", enabled: true }],
  };
  list.mockResolvedValueOnce([unchangedRow, preconfigRow]);
  ack.mockResolvedValueOnce(unchangedRow).mockResolvedValueOnce(preconfigRow);
  mount();
  await waitFor(() => expect(ack).toHaveBeenCalledTimes(3));
  expect(getUndoToastsSnapshot()).toHaveLength(0);
});

it("问题 3：首次 pending 读为 confirmed 后文件被改，ack 返回 conflict 时按冲突反馈且不发撤销入口；ack 失败/void/pending/跨种类保留锁可重试且不重发写入", async () => {
  const { ports, list, ack, service, mount, user } = fixture("mcp");
  service.apps.codex = true;
  const confirmedRow: PendingAssignment = {
    operationId,
    targetId: "mcp.toggle",
    preconfigureOnly: false,
    state: "confirmed",
    snapshotId,
    changedIndices: [0],
    missingCount: 0,
    operations: [{ id: "sample", target: "codex", enabled: true }],
  };
  const conflictRow: PendingAssignment = {
    ...confirmedRow,
    state: "conflict",
    snapshotId: null,
    changedIndices: [],
    missingCount: 0,
  };

  list.mockImplementation(async () => [confirmedRow]);
  ack.mockImplementationOnce(async () => undefined as never);
  mount();
  const toggle = await screen.findByRole("switch", { name: "Codex MCP 分配" });
  const retryBtn = await screen.findByRole("button", {
    name: "重新读取分配结果",
  });
  expect(ack).toHaveBeenCalledTimes(1);
  expect(toggle).toBeDisabled();
  expect(screen.getByText(/未能保存核对结果/)).toBeVisible();
  expect(screen.queryByText(/已核对上次分配/)).toBeNull();
  expect(getUndoToastsSnapshot()).toHaveLength(0);

  // Rejects null, rejected promise, pending_verification, and wrong kind
  ack.mockResolvedValueOnce(null);
  await user.click(retryBtn);
  await waitFor(() => expect(ack).toHaveBeenCalledTimes(2));
  expect(toggle).toBeDisabled();

  ack.mockRejectedValueOnce(new Error("ack io failed"));
  await user.click(
    await screen.findByRole("button", { name: "重新读取分配结果" }),
  );
  await waitFor(() => expect(ack).toHaveBeenCalledTimes(3));
  expect(toggle).toBeDisabled();

  ack.mockResolvedValueOnce({
    ...confirmedRow,
    state: "pending_verification",
    snapshotId: null,
    changedIndices: [],
  });
  await user.click(
    await screen.findByRole("button", { name: "重新读取分配结果" }),
  );
  await waitFor(() => expect(ack).toHaveBeenCalledTimes(4));
  expect(toggle).toBeDisabled();

  ack.mockResolvedValueOnce({
    ...confirmedRow,
    targetId: "skill.bulk",
  });
  await user.click(
    await screen.findByRole("button", { name: "重新读取分配结果" }),
  );
  await waitFor(() => expect(ack).toHaveBeenCalledTimes(5));
  expect(toggle).toBeDisabled();
  expect(screen.queryByText(/已核对上次分配/)).toBeNull();
  expect(getUndoToastsSnapshot()).toHaveLength(0);

  // Finally native ack reports conflict after external file mutation
  ack.mockImplementationOnce(async () => {
    service.apps.codex = false;
    return conflictRow;
  });
  await user.click(
    await screen.findByRole("button", { name: "重新读取分配结果" }),
  );
  await waitFor(() => expect(toggle).toBeEnabled());
  expect(ack).toHaveBeenCalledTimes(6);
  expect(toggle).not.toBeChecked();
  expect(screen.getByText(/上次分配有冲突或未完成/)).toBeVisible();
  expect(screen.queryByText(/已核对上次分配/)).toBeNull();
  expect(getUndoToastsSnapshot()).toHaveLength(0);
  expect(ports.changeSnapshots.assign).not.toHaveBeenCalled();
});

it("问题 4：原混合批次中一个目录被移走，原生返回 conflict + 可识别子集 + missingCount>0（以及全空子集）时安全解除该批全部旧锁、报告冲突且不锁全页", async () => {
  const { ports, list, ack, mount, user } = fixture("skill");
  let skills: InstalledSkill[] = [
    {
      id: "keep",
      name: "保留技能",
      directory: "keep",
      apps: createAssignments([]),
      contentHash: "h1",
      installedAt: 1,
      updatedAt: 1,
      readOnly: false,
      readOnlyTargets: [],
    },
    {
      id: "removed",
      name: "移走技能",
      directory: "removed",
      apps: createAssignments([]),
      contentHash: "h2",
      installedAt: 1,
      updatedAt: 1,
      readOnly: false,
      readOnlyTargets: [],
    },
  ];
  ports.skills.getInstalled = vi.fn(async () =>
    skills.map((item) => ({ ...item, apps: { ...item.apps } })),
  );
  const fullPending: PendingAssignment = {
    operationId,
    targetId: "skill.bulk",
    preconfigureOnly: false,
    state: "pending_verification",
    snapshotId: null,
    changedIndices: [],
    missingCount: 0,
    operations: [
      { id: "keep", target: "codex", enabled: true },
      { id: "removed", target: "codex", enabled: true },
    ],
  };
  list.mockImplementation(async () => [fullPending]);
  mount();
  const recheck = await screen.findByRole("button", {
    name: "重新读取分配结果",
  });
  expect(Object.keys(getBulkAssignmentPendingLocksSnapshot())).toHaveLength(2);

  skills = [skills[0]];
  const reducedConflict: PendingAssignment = {
    operationId,
    targetId: "skill.bulk",
    preconfigureOnly: false,
    state: "conflict",
    snapshotId: null,
    changedIndices: [],
    missingCount: 1,
    operations: [{ id: "keep", target: "codex", enabled: true }],
  };
  list.mockImplementation(async () => [reducedConflict]);
  ack.mockResolvedValueOnce(reducedConflict);

  await user.click(recheck);
  await waitFor(() =>
    expect(screen.getByText(/上次分配有冲突或未完成/)).toBeVisible(),
  );
  expect(ack).toHaveBeenCalledExactlyOnceWith(operationId);
  expect(Object.keys(getBulkAssignmentPendingLocksSnapshot())).toHaveLength(0);
  expect(
    screen.getByRole("switch", { name: "Codex Skill 分配" }),
  ).toBeEnabled();
  expect(getUndoToastsSnapshot()).toHaveLength(0);
});

it("问题 4 补充：全部目录移走返回空 operations + missingCount>0，以及 confirmed 到 ack 期间目录移走返回缩减冲突，均安全解锁且不锁全页", async () => {
  const { ports, list, ack, mount } = fixture("skill");
  let skills: InstalledSkill[] = [
    {
      id: "keep",
      name: "保留技能",
      directory: "keep",
      apps: createAssignments(["codex"]),
      contentHash: "h1",
      installedAt: 1,
      updatedAt: 1,
      readOnly: false,
      readOnlyTargets: [],
    },
    {
      id: "removed",
      name: "移走技能",
      directory: "removed",
      apps: createAssignments(["codex"]),
      contentHash: "h2",
      installedAt: 1,
      updatedAt: 1,
      readOnly: false,
      readOnlyTargets: [],
    },
  ];
  ports.skills.getInstalled = vi.fn(async () =>
    skills.map((item) => ({ ...item, apps: { ...item.apps } })),
  );
  const confirmedBoth: PendingAssignment = {
    operationId,
    targetId: "skill.bulk",
    preconfigureOnly: false,
    state: "confirmed",
    snapshotId,
    changedIndices: [1],
    missingCount: 0,
    operations: [
      { id: "keep", target: "codex", enabled: true },
      { id: "removed", target: "codex", enabled: true },
    ],
  };
  const reducedConflictAtAck: PendingAssignment = {
    operationId,
    targetId: "skill.bulk",
    preconfigureOnly: false,
    state: "conflict",
    snapshotId: null,
    changedIndices: [],
    missingCount: 1,
    operations: [{ id: "keep", target: "codex", enabled: true }],
  };
  list.mockResolvedValueOnce([confirmedBoth]);
  ack.mockImplementationOnce(async () => {
    skills = [skills[0]];
    return reducedConflictAtAck;
  });
  const firstView = mount();
  await waitFor(() =>
    expect(screen.getByText(/上次分配有冲突或未完成/)).toBeVisible(),
  );
  expect(ack).toHaveBeenCalledExactlyOnceWith(operationId);
  expect(Object.keys(getBulkAssignmentPendingLocksSnapshot())).toHaveLength(0);
  expect(
    screen.getByRole("switch", { name: "Codex Skill 分配" }),
  ).toBeEnabled();
  expect(getUndoToastsSnapshot()).toHaveLength(0);
  firstView.unmount();

  const emptyOp = "77777777-aaaa-4aaa-8aaa-aaaaaaaaaaa6";
  skills = [];
  const emptyConflict: PendingAssignment = {
    operationId: emptyOp,
    targetId: "skill.bulk",
    preconfigureOnly: false,
    state: "conflict",
    snapshotId: null,
    changedIndices: [],
    missingCount: 2,
    operations: [],
  };
  list.mockResolvedValueOnce([emptyConflict]);
  ack.mockResolvedValueOnce(emptyConflict);
  mount();
  await waitFor(() =>
    expect(screen.getByText(/上次分配有冲突或未完成/)).toBeVisible(),
  );
  expect(ack).toHaveBeenCalledWith(emptyOp);
  expect(screen.queryByText(/已暂停分配/)).toBeNull();
  expect(getUndoToastsSnapshot()).toHaveLength(0);
});

it.each(["timeout", "disputed"] as const)(
  "重新读取已完成时，过期核对返回 %s 不得重新加锁或覆盖反馈",
  async (outcome) => {
    const { ports, list, ack, service, pending } = fixture();
    service.apps.codex = true;
    const confirmed: PendingAssignment = {
      ...pending,
      state: "confirmed",
      snapshotId,
      changedIndices: [0],
    };
    const deliver = vi.fn(async () => {});
    ports.changeSnapshots.confirmAssignmentDelivery = deliver;
    const readPage = async () => [mcpAssignmentItem(service)];
    let api!: AssignmentRecovery;
    function Harness() {
      api = useAssignmentRecovery("MCP", ports.changeSnapshots, readPage);
      return api.notice;
    }
    render(<Harness />);
    await waitFor(() => expect(api.blocked).toBe(false));
    list.mockResolvedValue([confirmed]);
    let finish!: () => void;
    ack
      .mockImplementationOnce(
        () =>
          new Promise((resolve, reject) => {
            finish = () =>
              outcome === "timeout"
                ? reject(new Error("timeout"))
                : resolve({
                    ...confirmed,
                    snapshotId: "77777777-aaaa-4aaa-8aaa-aaaaaaaaaaa3",
                  });
          }),
      )
      .mockResolvedValue(confirmed);

    let first!: ReturnType<typeof api.recoverMatrix>;
    await act(async () => {
      first = api.recoverMatrix(
        operationId,
        snapshotId,
        [{ target: "codex", change: { itemId: "sample", enabled: true } }],
        true,
        [0],
      );
    });
    await waitFor(() => expect(ack).toHaveBeenCalledTimes(1));
    await act(async () => {
      await api.scan();
    });
    await waitFor(() => expect(deliver).toHaveBeenCalledOnce());
    expect(screen.getByText(/已核对上次分配/)).toBeVisible();
    await act(async () => {
      finish();
      await first;
    });
    expect(screen.queryByText(/未能保存核对结果/)).toBeNull();
    expect(screen.getByText(/已核对上次分配/)).toBeVisible();
    expect(api.owns(operationId)).toBe(false);
    expect(getBulkAssignmentPendingLocksSnapshot()).toEqual({});
    expect(deliver).toHaveBeenCalledOnce();
    expect(getUndoToastsSnapshot()).toHaveLength(1);
  },
);

it.each(["confirmed", "failed", "rescanned", "slow-read"] as const)(
  "Skills afterBatch 核对在途遇到无关扫描跳过后，原生回复 %s 必须完成交付或保留重试身份",
  async (outcome) => {
    const { ports, list, ack, skill, pending, user } = fixture("skill");
    const confirmed: PendingAssignment = {
      ...pending,
      state: "confirmed",
      snapshotId,
      changedIndices: [0],
    };
    const deliver = vi.fn(async () => {});
    ports.changeSnapshots.confirmAssignmentDelivery = deliver;
    ports.changeSnapshots.assign = vi.fn<typeof ports.changeSnapshots.assign>(
      async (_targetId, args) => {
        skill.apps.codex = true;
        return {
          contractVersion: 2,
          operationId: args.operationId,
          snapshotId,
          submittedCount: 1,
          confirmedNetChangedCount: 1,
          items: [{ id: skill.id, status: "confirmed" as const }],
        };
      },
    );
    const readPage = async () => [
      skillAssignmentItem({ ...skill, apps: { ...skill.apps } }),
    ];
    let api!: AssignmentRecovery<"Skills">;
    function Harness() {
      api = useAssignmentRecovery("Skills", ports.changeSnapshots, readPage);
      return api.notice;
    }
    render(<Harness />);
    await waitFor(() => expect(api.blocked).toBe(false));

    list.mockResolvedValue([confirmed]);
    let finish!: () => void;
    ack.mockImplementationOnce(
      () =>
        new Promise((resolve, reject) => {
          finish = () =>
            outcome !== "failed"
              ? resolve(confirmed)
              : reject(new Error("synthetic-ack-timeout"));
        }),
    );

    let running!: ReturnType<typeof executeTrackedAssignment>;
    await act(async () => {
      running = executeTrackedAssignment(
        "Skills",
        {
          target: "codex",
          enabled: true,
          operationId,
          items: [skillAssignmentItem({ ...skill, apps: { ...skill.apps } })],
        },
        ports,
        readPage,
        api,
      );
    });
    await waitFor(() => expect(ack).toHaveBeenCalledTimes(1));
    expect(isBulkAssignmentOperationInFlight(operationId)).toBe(true);

    // An unrelated scan increments revision while skipping the in-flight operation.
    const scansBefore = list.mock.calls.length;
    await act(async () => {
      await api.scan();
    });
    expect(list).toHaveBeenCalledTimes(scansBefore + 1);
    expect(ack).toHaveBeenCalledTimes(1);
    expect(deliver).not.toHaveBeenCalled();

    let settled!: Awaited<ReturnType<typeof executeTrackedAssignment>>;
    await act(async () => {
      finish();
      settled = await running;
    });
    expect(isBulkAssignmentOperationInFlight(operationId)).toBe(false);

    if (outcome !== "failed") {
      expect(settled?.pendingVerificationCount).toBe(0);
      expect(settled?.results[0]?.status).toBe("confirmed");
      expect(settled?.snapshotId).toBe(snapshotId);
      expect(settled?.canNotifyUndo).toBe(true);
      expect(settled?.present).toEqual(expect.any(Function));
      expect(deliver).not.toHaveBeenCalled();

      // The write lock is already gone while the detail pane refreshes.
      // A second read of the same inbox row can finish before presentation.
      if (outcome === "rescanned") {
        ack.mockResolvedValueOnce(confirmed);
        await act(async () => {
          await api.scan();
        });
      }
      let pendingScan: ReturnType<typeof api.scan> | undefined;
      let finishScan: (() => void) | undefined;
      if (outcome === "slow-read") {
        list.mockImplementationOnce(
          () =>
            new Promise((resolve) => {
              finishScan = () => resolve([confirmed]);
            }),
        );
        ack.mockResolvedValueOnce(confirmed);
        await act(async () => {
          pendingScan = api.scan();
        });
      }
      const feedback = vi.fn(() => null);
      await act(async () => {
        settled?.present?.(feedback);
      });
      if (outcome === "slow-read") {
        await waitFor(() => expect(deliver).toHaveBeenCalledOnce());
        expect(finishScan).toBeDefined();
        await act(async () => {
          finishScan!();
          await pendingScan;
        });
        expect(ack).toHaveBeenCalledTimes(1);
      }
      expect(feedback.mock.calls.length + getUndoToastsSnapshot().length).toBe(
        1,
      );
      if (outcome === "confirmed") expect(feedback).toHaveBeenCalledOnce();
      await waitFor(() =>
        expect(deliver).toHaveBeenCalledExactlyOnceWith(confirmed),
      );
      expect(api.owns(operationId)).toBe(false);
      expect(getBulkAssignmentPendingLocksSnapshot()).toEqual({});
      expect(
        screen.queryByRole("button", { name: "重新读取分配结果" }),
      ).toBeNull();
      expect(screen.queryByText(/未能保存核对结果/)).toBeNull();

      // Confirm no stale awaiting entry re-locks the operation on a later empty scan.
      const callsBefore = ack.mock.calls.length;
      list.mockResolvedValue([]);
      ack.mockResolvedValue(null);
      await act(async () => {
        await api.scan();
      });
      expect(ack).toHaveBeenCalledTimes(callsBefore);
      expect(api.owns(operationId)).toBe(false);
      expect(getBulkAssignmentPendingLocksSnapshot()).toEqual({});
      expect(
        screen.queryByRole("button", { name: "重新读取分配结果" }),
      ).toBeNull();
      expect(ports.changeSnapshots.assign).toHaveBeenCalledOnce();
      return;
    }

    expect(settled?.pendingVerificationCount).toBe(1);
    expect(settled?.results[0]?.status).toBe("pending_verification");
    expect(settled?.present).toBeUndefined();
    expect(deliver).not.toHaveBeenCalled();
    expect(getUndoToastsSnapshot()).toHaveLength(0);
    expect(api.owns(operationId)).toBe(true);
    expect(
      Object.values(getBulkAssignmentPendingLocksSnapshot()),
    ).toMatchObject([
      { kind: "Skills", operationId, target: "codex", itemId: "sample" },
    ]);
    expect(screen.getByText(/上次有 1 次分配仍待核对/)).toBeVisible();
    expect(screen.getByText(/未能保存核对结果/)).toBeVisible();
    expect(document.body).not.toHaveTextContent("synthetic-ack-timeout");

    const retry = screen.getByRole("button", { name: "重新读取分配结果" });
    expect(retry).toBeVisible();
    list.mockResolvedValue([]);
    ack.mockResolvedValueOnce(confirmed);
    await user.click(retry);
    await waitFor(() =>
      expect(deliver).toHaveBeenCalledExactlyOnceWith(confirmed),
    );
    expect(ack.mock.calls).toEqual([[operationId], [operationId]]);
    expect(api.owns(operationId)).toBe(false);
    expect(getBulkAssignmentPendingLocksSnapshot()).toEqual({});
    expect(getUndoToastsSnapshot()).toHaveLength(1);
    expect(getUndoToastsSnapshot()[0]).toMatchObject({
      snapshotId,
      summary: "已为 Codex 启用 演示资源",
      apps: ["codex"],
    });
    expect(ports.changeSnapshots.assign).toHaveBeenCalledOnce();
  },
);

it("recoverMatrix 返回 PendingAssignment | 'pending_verification' | null，仅在 ack 完整验证后才返回终态并发一次撤销入口", async () => {
  const { ports, list, ack, service } = fixture("mcp");
  service.apps.codex = true;
  const readPage = async () => [
    {
      id: "sample",
      name: "演示资源",
      identity: "id-sample",
      apps: { ...service.apps },
    },
  ];
  let api!: AssignmentRecovery;
  function Harness() {
    api = useAssignmentRecovery("MCP", ports.changeSnapshots, readPage);
    return null;
  }
  render(<Harness />);
  await waitFor(() => expect(api.blocked).toBe(false));

  const confirmedRow: PendingAssignment = {
    operationId,
    targetId: "mcp.bulk",
    preconfigureOnly: false,
    state: "confirmed",
    snapshotId,
    changedIndices: [0],
    missingCount: 0,
    operations: [{ id: "sample", target: "codex", enabled: true }],
  };

  list.mockImplementation(async () => [confirmedRow]);
  ack.mockRejectedValueOnce(new Error("ack lost"));
  let whileAckFails: PendingAssignment | "pending_verification" | null = null;
  await act(async () => {
    whileAckFails = await api.recoverMatrix(
      operationId,
      snapshotId,
      [{ target: "codex", change: { itemId: "sample", enabled: true } }],
      false,
    );
  });
  expect(whileAckFails).toBe("pending_verification");
  expect(getUndoToastsSnapshot()).toHaveLength(0);

  ack.mockResolvedValueOnce(confirmedRow);
  let settled: PendingAssignment | "pending_verification" | null = null;
  await act(async () => {
    settled = await api.recoverMatrix(
      operationId,
      snapshotId,
      [{ target: "codex", change: { itemId: "sample", enabled: true } }],
      false,
    );
  });
  expect(settled).toEqual(confirmedRow);
  expect(getUndoToastsSnapshot()).toHaveLength(1);
  expect(getUndoToastsSnapshot()[0]?.snapshotId).toBe(snapshotId);

  // Conflict returned at ack time -> returns conflict record and emits zero undo toast
  resetUndoToastStore();
  const opConflict = "77777777-aaaa-4aaa-8aaa-aaaaaaaaaaa7";
  const confirmedSecond: PendingAssignment = {
    ...confirmedRow,
    operationId: opConflict,
  };
  const conflictAtAck: PendingAssignment = {
    ...confirmedSecond,
    state: "conflict",
    snapshotId: null,
    changedIndices: [],
  };
  list.mockImplementation(async () => [confirmedSecond]);
  ack.mockResolvedValueOnce(conflictAtAck);
  let conflictResult: PendingAssignment | "pending_verification" | null = null;
  await act(async () => {
    conflictResult = await api.recoverMatrix(
      opConflict,
      snapshotId,
      [{ target: "codex", change: { itemId: "sample", enabled: true } }],
      false,
    );
  });
  expect(conflictResult).toEqual(conflictAtAck);
  expect(getUndoToastsSnapshot()).toHaveLength(0);

  // received=true and absent from pendingAssignments -> returns null
  const opAbsent = "77777777-aaaa-4aaa-8aaa-aaaaaaaaaaa8";
  list.mockImplementation(async () => []);
  let absentResult: PendingAssignment | "pending_verification" | null =
    "pending_verification";
  await act(async () => {
    absentResult = await api.recoverMatrix(
      opAbsent,
      null,
      [{ target: "codex", change: { itemId: "sample", enabled: true } }],
      true,
    );
  });
  expect(absentResult).toBeNull();
});

it.each(["retry", "remount"] as const)(
  "确认后已移出待核对列表，回复丢失仍按原编号只读找回（%s）",
  async (mode) => {
    const { ports, ack, list, pending, mount, user, service } = fixture();
    service.apps.codex = true;
    const confirmed: PendingAssignment = {
      ...pending,
      state: "confirmed",
      snapshotId,
      changedIndices: [0],
    };
    list.mockResolvedValueOnce([confirmed]).mockResolvedValue([]);
    let rejectAck!: (error: Error) => void;
    ack
      .mockImplementationOnce(
        () =>
          new Promise((_, reject) => {
            rejectAck = reject;
          }),
      )
      .mockResolvedValueOnce(confirmed);
    const view = mount();
    await waitFor(() => expect(ack).toHaveBeenCalledOnce());
    if (mode === "remount") view.unmount();
    await act(async () => rejectAck(new Error("LOST-ACK")));
    expect(getUndoToastsSnapshot()).toHaveLength(0);
    if (mode === "remount") mount();
    else {
      const retry = await screen.findByRole("button", {
        name: "重新读取分配结果",
      });
      expect(
        screen.getByRole("switch", { name: "Codex MCP 分配" }),
      ).toBeDisabled();
      await user.click(retry);
    }
    await waitFor(() => expect(ack).toHaveBeenCalledTimes(2));
    expect(ack.mock.calls).toEqual([[operationId], [operationId]]);
    expect(await screen.findByText(/已核对上次分配/)).toBeVisible();
    expect(getUndoToastsSnapshot()).toHaveLength(1);
    expect(
      screen.getByRole("switch", { name: "Codex MCP 分配" }),
    ).toBeEnabled();
    expect(ports.changeSnapshots.assign).not.toHaveBeenCalled();
  },
);

it.each([false, true])(
  "缺失的同批条目再次出现，按可信原始身份核对（原记录完整 %s）",
  async (known) => {
    const { ports, ack, list, pending, mount, user, service } = fixture();
    service.apps.codex = true;
    service.apps.claude = true;
    const full: PendingAssignment = {
      ...pending,
      operations: [
        { id: "sample", target: "claude", enabled: true },
        ...pending.operations,
      ],
    };
    const partial: PendingAssignment = {
      ...pending,
      state: "conflict",
      missingCount: 1,
    };
    const confirmed: PendingAssignment = {
      ...full,
      state: "confirmed",
      snapshotId,
      changedIndices: [0, 1],
    };
    if (known) list.mockResolvedValueOnce([full]);
    list.mockResolvedValueOnce([partial]).mockResolvedValue([confirmed]);
    if (!known) ack.mockRejectedValueOnce(new Error("LOST-ACK"));
    ack.mockResolvedValue(confirmed);
    mount();
    await user.click(
      await screen.findByRole("button", { name: "重新读取分配结果" }),
    );
    if (known) {
      expect(await screen.findByText(/已核对上次分配/)).toBeVisible();
      expect(getUndoToastsSnapshot()).toHaveLength(1);
    } else {
      expect(await screen.findByText(/冲突.*重新预览/)).toBeVisible();
      expect(getUndoToastsSnapshot()).toHaveLength(0);
    }
    expect(
      screen.queryByRole("button", { name: "重新读取分配结果" }),
    ).toBeNull();
    expect(getBulkAssignmentPendingLocksSnapshot()).toEqual({});
    expect(ports.changeSnapshots.assign).not.toHaveBeenCalled();
  },
);

it("同批首次读回仅一项符合时全批待核，不得先发部分成功与整批撤销", async () => {
  const { ports, ack, list, pending, mount, user } = fixture();
  let a = false;
  ports.mcp.getAll = vi.fn<typeof ports.mcp.getAll>(async () =>
    Object.fromEntries(
      ["a", "b"].map((id) => [
        id,
        {
          id,
          name: "服务" + id,
          apps: createMcpAssignments(id === "a" && a ? ["codex"] : []),
          server: { type: "stdio" as const, command: id },
        },
      ]),
    ),
  );
  let record: PendingAssignment = pending;
  ports.changeSnapshots.assign = vi.fn<typeof ports.changeSnapshots.assign>(
    async (targetId, args) => {
      a = true;
      record = {
        ...pending,
        targetId,
        operationId: args.operationId!,
        operations: args.ids.map((id) => ({
          id,
          target: "codex",
          enabled: true,
        })),
      };
      list.mockImplementation(async () => [record]);
      return {
        contractVersion: 2,
        snapshotId,
        operationId: record.operationId,
        submittedCount: 2,
        confirmedNetChangedCount: 2,
        items: args.ids.map((id) => ({ id, status: "confirmed" as const })),
      };
    },
  );
  mount();
  await screen.findByRole("heading", { name: "服务a" });
  await user.click(screen.getByRole("button", { name: "批量分配" }));
  const dialog = within(
    await screen.findByRole("dialog", { name: "MCP 批量分配" }),
  );
  await user.selectOptions(
    dialog.getByRole("combobox", { name: "目标软件" }),
    "codex",
  );
  await user.click(dialog.getByRole("button", { name: "选择筛选结果" }));
  await user.click(dialog.getByRole("button", { name: "预览所选 · 2" }));
  await user.click(dialog.getByRole("button", { name: "确认执行 · 2" }));
  const retry = await dialog.findByRole("button", { name: "刷新核对" });
  expect(getUndoToastsSnapshot()).toHaveLength(0);
  expect(Object.keys(getBulkAssignmentPendingLocksSnapshot())).toHaveLength(2);
  expect(dialog.queryByText(/已确认净变更 1 项/)).toBeNull();
  a = false;
  record = { ...record, state: "conflict" };
  await user.click(retry);
  expect(await dialog.findByText(/存在冲突或只读项（2 项）/)).toBeVisible();
  expect(dialog.queryByText(/已确认净变更 1 项/)).toBeNull();
  expect(getUndoToastsSnapshot()).toHaveLength(0);
  expect(ports.changeSnapshots.assign).toHaveBeenCalledOnce();
  expect(ack).toHaveBeenCalledExactlyOnceWith(record.operationId);
});

it.each(["lost", "mismatch", "null"] as const)(
  "矩阵确认时收到 %s，先锁原单元，列表已空仍按同一编号找回",
  async (mode) => {
    const { ports, ack, pending, service } = fixture();
    service.apps.codex = true;
    const readPage = async () => [
      {
        id: service.id,
        name: service.name,
        identity: "sample",
        apps: service.apps,
      },
    ];
    let recovery!: AssignmentRecovery;
    function Harness() {
      recovery = useAssignmentRecovery("MCP", ports.changeSnapshots, readPage);
      return <>{recovery.notice}</>;
    }
    render(<Harness />);
    await waitFor(() => expect(recovery.blocked).toBe(false));
    const confirmed: PendingAssignment = {
      ...pending,
      state: "confirmed",
      snapshotId,
      changedIndices: [0],
    };
    if (mode === "lost") ack.mockRejectedValueOnce(new Error("PRIVATE-ACK"));
    else if (mode === "null") ack.mockResolvedValueOnce(null);
    else
      ack.mockResolvedValueOnce({
        ...confirmed,
        operations: [{ id: "sample", target: "claude", enabled: true }],
      });
    await act(async () =>
      expect(
        await recovery.ack(operationId, pending, { trackOnFailure: true }),
      ).toEqual({ ok: false }),
    );
    expect(
      Object.values(getBulkAssignmentPendingLocksSnapshot()),
    ).toMatchObject([{ operationId, target: "codex", itemId: "sample" }]);
    expect(getUndoToastsSnapshot()).toHaveLength(0);
    ack.mockResolvedValueOnce(confirmed);
    await userEvent
      .setup()
      .click(await screen.findByRole("button", { name: "重新读取分配结果" }));
    await waitFor(() =>
      expect(getBulkAssignmentPendingLocksSnapshot()).toEqual({}),
    );
    expect(getUndoToastsSnapshot()).toHaveLength(1);
    expect(ack.mock.calls).toEqual([[operationId], [operationId]]);
    expect(ports.changeSnapshots.batchToggleMcpApp).not.toHaveBeenCalled();
  },
);

it("冷启动核对期间两项的缺失位置互换，只能报告冲突并解除旧锁", async () => {
  const { ports, ack, list, pending, mount } = fixture("skill");
  const first: PendingAssignment = {
    ...pending,
    state: "conflict",
    missingCount: 1,
  };
  const second: PendingAssignment = {
    ...first,
    operations: [{ ...first.operations[0], id: "other" }],
  };
  list.mockResolvedValueOnce([first]);
  ack.mockResolvedValueOnce(second);
  mount();
  expect(await screen.findByText(/冲突.*重新预览/)).toBeVisible();
  expect(getUndoToastsSnapshot()).toHaveLength(0);
  expect(Object.keys(getBulkAssignmentPendingLocksSnapshot())).toHaveLength(0);
  expect(ports.changeSnapshots.assign).not.toHaveBeenCalled();
});

it("确认回复丢失并完全重启，使用新端口再次收到同一条记录，显示后才移除", async () => {
  const first = fixture();
  const record: PendingAssignment = {
    ...first.pending,
    state: "confirmed",
    snapshotId,
    changedIndices: [0],
  };
  const delivered = vi.fn<(row: PendingAssignment) => Promise<void>>(
    async () => {},
  );
  first.service.apps.codex = true;
  first.list.mockResolvedValue([record]);
  first.ack.mockRejectedValueOnce(new Error("LOST-ACK"));
  first.ports.changeSnapshots.confirmAssignmentDelivery = delivered;
  const view = first.mount();
  await screen.findByRole("button", { name: "重新读取分配结果" });
  expect(delivered).not.toHaveBeenCalled();
  view.unmount();
  resetBulkAssignmentPendingLocks();
  const second = fixture();
  second.service.apps.codex = true;
  second.list.mockResolvedValueOnce([record]);
  second.ports.changeSnapshots.confirmAssignmentDelivery = delivered;
  second.mount();
  expect(await screen.findByText(/已核对上次分配/)).toBeVisible();
  await waitFor(() =>
    expect(delivered).toHaveBeenCalledExactlyOnceWith(record),
  );
  expect(second.ports.changeSnapshots.assign).not.toHaveBeenCalled();
  expect(getUndoToastsSnapshot()).toHaveLength(1);
});

it.each([
  ["mcp", "confirmed", "resume"],
  ["mcp", "conflict", "resume"],
  ["skill", "conflict", "resume"],
  ["mcp", "conflict", "matrix"],
  ["skill", "conflict", "matrix"],
  ["mcp", "conflict", "removed"],
  ["skill", "confirmed", "restart"],
  ["mcp", "conflict", "restart"],
  ["mcp", "confirmed", "restart"],
] as const)(
  "单点刷新挂起时保留原生回执，反馈可见后才确认送达（%s, %s, %s）",
  async (kind, state, flow) => {
    const page = fixture(kind);
    const { ports, user, service, skill, ack } = page;
    const confirmed = state === "confirmed";
    let release!: () => void;
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    const refreshing = vi.fn();
    const feedback: boolean[] = [];
    const delivered = vi.fn<(row: PendingAssignment) => Promise<void>>(
      async () => {
        feedback.push(
          confirmed
            ? getUndoToastsSnapshot().some(
                (toast) => toast.snapshotId === snapshotId,
              )
            : /配置冲突|上次分配有冲突/.test(document.body.textContent ?? ""),
        );
      },
    );
    ports.changeSnapshots.confirmAssignmentDelivery = delivered;
    ports.changeSnapshots.assign = vi.fn<typeof ports.changeSnapshots.assign>(
      async (_kind, args) => {
        service.apps.codex = true;
        skill.apps.codex = true;
        return {
          operationId: args.operationId,
          snapshotId,
          contractVersion: 2,
          submittedCount: 1,
          confirmedNetChangedCount: 1,
          items: [{ id: "sample", status: "confirmed" }],
        };
      },
    );
    let record!: PendingAssignment;
    ack.mockImplementationOnce(async (id) => {
      service.apps.codex = confirmed;
      skill.apps.codex = confirmed;
      record = {
        ...page.pending,
        operationId: id,
        targetId: kind === "mcp" ? "mcp.toggle" : "skill.bulk",
        ...(flow === "removed" ? { missingCount: 1, operations: [] } : {}),
        state,
        snapshotId: confirmed ? snapshotId : null,
        changedIndices: confirmed ? [0] : [],
      };
      if (kind === "mcp") {
        vi.mocked(ports.mcp.getAll).mockImplementationOnce(
          async (): Promise<Record<string, McpServer>> => {
            refreshing();
            await gate;
            return flow === "removed" ? {} : { sample: service };
          },
        );
      } else {
        vi.mocked(ports.skills.getInstalled).mockImplementationOnce(
          async () => {
            refreshing();
            await gate;
            return [skill];
          },
        );
      }
      return record;
    });
    const mounted = page.mount();
    const toggle = await screen.findByRole("switch", {
      name: kind === "mcp" ? "Codex MCP 分配" : "Codex Skill 分配",
    });
    await user.click(toggle);
    await waitFor(() => expect(refreshing).toHaveBeenCalledOnce());
    expect(delivered).not.toHaveBeenCalled();
    expect(getUndoToastsSnapshot()).toHaveLength(0);
    expect(screen.queryByText(/配置冲突/)).toBeNull();
    if (flow === "matrix") await page.matrix();
    if (flow === "restart") mounted.unmount();
    await act(async () => release());
    if (flow === "restart") {
      expect(delivered).not.toHaveBeenCalled();
      expect(getUndoToastsSnapshot()).toHaveLength(0);
      resetBulkAssignmentPendingLocks();
      const reopened = fixture(kind);
      reopened.service.apps.codex = confirmed;
      reopened.skill.apps.codex = confirmed;
      reopened.list.mockResolvedValueOnce([record]);
      reopened.ports.changeSnapshots.confirmAssignmentDelivery = delivered;
      reopened.mount();
      await screen.findByText(confirmed ? /已核对上次分配/ : /上次分配有冲突/);
      expect(reopened.ports.changeSnapshots.assign).not.toHaveBeenCalled();
    }
    await waitFor(() =>
      expect(delivered).toHaveBeenCalledExactlyOnceWith(record),
    );
    expect(feedback).toEqual([true]);
    expect(ports.changeSnapshots.assign).toHaveBeenCalledOnce();
  },
);

it("恢复核对在确认时变为冲突，刷新挂起期间不移除尚未展示的冲突提示", async () => {
  const { ports, service, pending, list, ack, mount } = fixture();
  service.apps.codex = true;
  const checked: PendingAssignment = {
    ...pending,
    targetId: "mcp.toggle",
    state: "confirmed",
    snapshotId,
    changedIndices: [0],
  };
  const conflict: PendingAssignment = {
    ...pending,
    targetId: "mcp.toggle",
    state: "conflict",
  };
  let release!: () => void;
  const gate = new Promise<void>((resolve) => {
    release = resolve;
  });
  const refreshing = vi.fn();
  list.mockResolvedValueOnce([checked]);
  ack.mockImplementationOnce(async () => {
    service.apps.codex = false;
    vi.mocked(ports.mcp.getAll).mockImplementationOnce(async () => {
      refreshing();
      await gate;
      return { sample: service };
    });
    return conflict;
  });
  const delivered = vi.fn<(row: PendingAssignment) => Promise<void>>(
    async () => {},
  );
  ports.changeSnapshots.confirmAssignmentDelivery = delivered;
  mount();
  await waitFor(() => expect(refreshing).toHaveBeenCalledOnce());
  expect(delivered).not.toHaveBeenCalled();
  await act(async () => release());
  await screen.findByText(/上次分配有冲突/);
  await waitFor(() =>
    expect(delivered).toHaveBeenCalledExactlyOnceWith(conflict),
  );
  expect(ports.changeSnapshots.assign).not.toHaveBeenCalled();
  expect(getUndoToastsSnapshot()).toHaveLength(0);
});

it.each(["snapshot", "indices", "remount", "direct", "reordered"] as const)(
  "回读与写入返回值不一致时，核对后才能显示成功并确认投递（%s）",
  async (scenario) => {
    const { ports, list, ack, service, pending } = fixture();
    service.apps.codex = true;
    service.apps.claude = true;
    const deliver = vi.fn(async () => {});
    ports.changeSnapshots.confirmAssignmentDelivery = deliver;
    const notify = vi.fn();
    const readPage = async () => [mcpAssignmentItem(service)];
    let api!: AssignmentRecovery<"MCP">;
    function Harness() {
      api = useAssignmentRecovery(
        "MCP",
        ports.changeSnapshots,
        readPage,
        notify,
      );
      return api.notice;
    }
    const page = render(<Harness />);
    await waitFor(() => expect(api.blocked).toBe(false));
    const cells = [
      { target: "codex", change: { itemId: "sample", enabled: true } },
      { target: "claude", change: { itemId: "sample", enabled: true } },
    ] as const;
    // The host ack is internally consistent and reorders both operations.
    const row: PendingAssignment = {
      ...pending,
      operations: [
        { id: "sample", target: "claude", enabled: true },
        ...pending.operations,
      ],
      state: "confirmed",
      snapshotId:
        scenario === "snapshot"
          ? "77777777-aaaa-4aaa-8aaa-aaaaaaaaaaa3"
          : snapshotId,
      changedIndices:
        scenario === "indices" ||
        scenario === "direct" ||
        scenario === "remount"
          ? [0]
          : [1],
    };
    list.mockResolvedValue([row]);
    ack.mockResolvedValue(row);
    if (scenario === "remount")
      ack.mockRejectedValueOnce(new Error("lost ack"));
    let result: Awaited<ReturnType<typeof settleMatrix>> | undefined;
    await act(async () => {
      result = await settleMatrix(
        api,
        "mcp.bulk",
        operationId,
        cells,
        { snapshotId, changedIndices: [0] },
        true,
        scenario !== "direct",
      );
    });
    if (scenario === "reordered") {
      expect(result).toMatchObject({
        changed: new Set([0]),
        recovering: true,
        snapshotId,
      });
      expect(getUndoToastsSnapshot()).toHaveLength(1);
      expect(deliver).toHaveBeenCalledExactlyOnceWith(row);
      return;
    }
    if (scenario === "remount") {
      expect(result).toBe("pending_verification");
      page.unmount();
      render(<Harness />);
      await waitFor(() => expect(ack).toHaveBeenCalledTimes(2));
    } else {
      expect(result).toBe("conflict");
    }
    expect(getUndoToastsSnapshot()).toHaveLength(0);
    expect(notify).not.toHaveBeenCalled();
    expect(screen.queryByText(/已核对上次分配/)).toBeNull();
    expect(deliver).not.toHaveBeenCalled();
    expect(Object.keys(getBulkAssignmentPendingLocksSnapshot())).toHaveLength(
      2,
    );
    const corrected = { ...row, snapshotId, changedIndices: [1] };
    list.mockResolvedValue([corrected]);
    ack.mockResolvedValue(corrected);
    await act(async () => {
      await api.scan();
    });
    expect(getUndoToastsSnapshot()).toHaveLength(1);
    expect(deliver).toHaveBeenCalledExactlyOnceWith(corrected);
    expect(getBulkAssignmentPendingLocksSnapshot()).toEqual({});

    expect(ports.changeSnapshots.batchToggleMcpApp).not.toHaveBeenCalled();
  },
);
