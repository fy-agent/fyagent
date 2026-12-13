import {
  cleanup,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";

import { McpPage } from "@/pages/mcp/Page";
import { SkillsPage } from "@/pages/skills/Page";
import { resetBulkAssignmentPendingLocks } from "@/shared/features/bulk-assignment";
import type { PendingAssignment } from "@/shared/features/change-snapshots";
import { resetUndoToastStore } from "@/shared/features/change-snapshots-ui/undoToastStore";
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
    operations: [{ id: "sample", target: "codex", enabled: true }],
  };
  const list = vi.fn<typeof ports.changeSnapshots.pendingAssignments>(
    async () => [],
  );
  const ack = vi.fn<typeof ports.changeSnapshots.acknowledgeAssignment>(
    async () => {},
  );
  ports.changeSnapshots.pendingAssignments = list;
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
    list.mockImplementation(async () => [
      { ...pending, state: "confirmed", snapshotId },
    ]);
    service.apps.codex = true;
    skill.apps.codex = true;
    await user.click(screen.getByRole("button", { name: "重新读取分配结果" }));
    await waitFor(() => expect(list).toHaveBeenCalledTimes(2));
    expect(ack).not.toHaveBeenCalled();
    expect(codex).toBeDisabled();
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
    async () => {
      service.apps.codex = true;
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
    },
  ]);
  await user.click(retry);
  await waitFor(() => expect(toggle).toBeEnabled());
  expect(toggle).toBeChecked();
  expect(submit).toHaveBeenCalledOnce();
  expect(ack).toHaveBeenCalledExactlyOnceWith(id);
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
    },
  ]);
  await user.click(refresh);
  await waitFor(() => expect(cell).toBeEnabled());
  expect(cell).toBeChecked();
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
