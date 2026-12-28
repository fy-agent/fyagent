import {
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, it, vi } from "vitest";
import { McpPage } from "@/pages/mcp/Page";
import { FeatureProvider } from "@/shared/features/provider";
import {
  createMcpAssignments,
  type McpServer,
  type McpTargetId,
} from "@/shared/features/types";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { mockReadiness, readinessFixture } from "./assignmentReadiness";

function fixture(initial?: McpServer) {
  const ports = createBrowserFeaturePorts();
  const store: Record<string, McpServer> = initial
    ? { [initial.id]: initial }
    : {};
  mockReadiness(ports, {
    codex: "installed",
    workbuddy: "not_installed",
    "trae-work": "not_installed",
    opencode: "unknown",
  });
  ports.mcp.getAll = vi.fn(async () => structuredClone(store));
  const save = async (server: McpServer) => {
    store[server.id] = structuredClone(server);
  };
  ports.mcp.create = vi.fn(save);
  ports.mcp.upsert = vi.fn(save);
  const user = userEvent.setup();
  const open = async (creationTarget?: McpTargetId) => {
    render(
      <FeatureProvider ports={ports}>
        <McpPage creationTarget={creationTarget} />
      </FeatureProvider>,
    );
    if (initial) await screen.findByRole("heading", { name: initial.name });
    else await screen.findByText("还没有 MCP 服务");
    await user.click(
      screen.getByRole("button", { name: initial ? "编辑" : "添加 MCP" }),
    );
    return within(await screen.findByRole("dialog"));
  };
  return { ports, store, open, user };
}

function fillManual(dialog: ReturnType<typeof within>) {
  for (const [label, value] of [
    ["ID", "demo"],
    ["名称", "Demo"],
    ["命令", "node"],
  ])
    fireEvent.change(dialog.getByLabelText(label), { target: { value } });
}

function pastePair(dialog: ReturnType<typeof within>) {
  fireEvent.change(dialog.getByLabelText("粘贴 MCP JSON 配置"), {
    target: {
      value: JSON.stringify({
        mcpServers: { first: { command: "node" }, second: { command: "uvx" } },
      }),
    },
  });
  fireEvent.click(dialog.getByRole("button", { name: "解析并预览" }));
  for (const box of dialog.getAllByRole("checkbox", { name: /选择服务/ }))
    fireEvent.click(box);
}

it.each(["workbuddy", "opencode"] as const)(
  "添加时不默认启用未安装或未确认的 %s，仍可只入库",
  async (target) => {
    const { open, user, store } = fixture();
    const dialog = await open(target);
    expect(
      dialog.getAllByRole("switch").map((el) => el.getAttribute("aria-label")),
    ).toEqual(["Codex MCP 分配"]);
    expect(dialog.getByRole("switch")).not.toBeChecked();
    expect(dialog.getByText(/仅保存预配置/)).toBeVisible();
    expect(dialog.getByText(/安装状态未知.*OpenCode/)).toBeVisible();
    fillManual(dialog);
    await user.click(dialog.getByRole("button", { name: "保存" }));
    await waitFor(() =>
      expect(store.demo.apps).toEqual(createMcpAssignments()),
    );
  },
);

it("安装状态尚未返回时不能勾选，返回后也不会代替用户选中", async () => {
  const { open, ports } = fixture();
  let release!: () => void;
  const waited = new Promise<void>((resolve) => {
    release = resolve;
  });
  ports.agentInstallReadiness.get = vi.fn(async (id) => {
    if (id === "codex") await waited;
    return readinessFixture(id, id === "codex" ? "installed" : "not_installed");
  });
  const dialog = await open("codex");
  expect(dialog.queryByRole("switch")).toBeNull();
  expect(dialog.getByText(/安装状态未知.*Codex/)).toBeVisible();
  release();
  expect(
    await dialog.findByRole("switch", { name: "Codex MCP 分配" }),
  ).not.toBeChecked();
});

it("多项粘贴在每项写入前核实安装状态，保留中途失效的草稿", async () => {
  const { open, user, ports, store } = fixture();
  const dialog = await open();
  pastePair(dialog);
  await user.click(dialog.getByRole("switch", { name: "Codex MCP 分配" }));
  const read = vi.mocked(ports.agentInstallReadiness.get);
  read
    .mockClear()
    .mockImplementation(async (id) =>
      readinessFixture(id, store.first ? "not_installed" : "installed"),
    );
  await user.click(dialog.getByRole("button", { name: "保存" }));
  await waitFor(() => expect(read).toHaveBeenCalledTimes(2));
  expect(read.mock.calls).toEqual([["codex"], ["codex"]]);
  expect(ports.mcp.create).toHaveBeenCalledOnce();
  expect(store.first.apps).toEqual(createMcpAssignments(["codex"]));
  expect(store.second).toBeUndefined();
  expect(dialog.getByRole("alert")).toHaveTextContent(/已确认保存 1.*安装/);
  expect(dialog.getAllByRole("checkbox", { name: /选择服务/ })).toHaveLength(1);
  expect(dialog.queryByRole("switch", { name: "Codex MCP 分配" })).toBeNull();
  await user.click(dialog.getByRole("button", { name: "取消本次分配更改" }));
  await user.click(dialog.getByRole("button", { name: "保存" }));
  await waitFor(() =>
    expect(store.second.apps).toEqual(createMcpAssignments()),
  );
  expect(ports.mcp.create).toHaveBeenCalledTimes(2);
});

it("编辑保留旧关联与附加字段，新增目标核验失败不提交", async () => {
  const original: McpServer = {
    id: "old",
    name: "Old",
    apps: {
      ...createMcpAssignments(["workbuddy", "opencode"]),
      hiddenClient: true,
    },
    server: { type: "stdio", command: "node" },
    extra: true,
  };
  const { open, user, ports, store } = fixture(original);
  const dialog = await open();
  expect(dialog.getByText(/保留.*WorkBuddy.*OpenCode/)).toBeVisible();
  expect(
    dialog.queryByRole("switch", { name: "WorkBuddy MCP 分配" }),
  ).toBeNull();
  fireEvent.change(dialog.getByLabelText("名称"), {
    target: { value: "Changed" },
  });
  const codex = dialog.getByRole("switch", { name: "Codex MCP 分配" });
  await user.click(codex);
  const read = vi.mocked(ports.agentInstallReadiness.get);
  read.mockClear().mockRejectedValueOnce(new Error("fixture-secret"));
  await user.click(dialog.getByRole("button", { name: "保存" }));
  expect(ports.mcp.upsert).not.toHaveBeenCalled();
  expect(dialog.getByRole("alert")).toHaveTextContent(/安装.*草稿/);
  expect(dialog.getByLabelText("名称")).toHaveValue("Changed");
  expect(document.body).not.toHaveTextContent("fixture-secret");
  expect(read).toHaveBeenCalledExactlyOnceWith("codex");
  await user.click(dialog.getByRole("button", { name: "取消本次分配更改" }));
  await user.click(dialog.getByRole("button", { name: "保存" }));
  await waitFor(() => expect(ports.mcp.upsert).toHaveBeenCalledOnce());
  expect(vi.mocked(ports.mcp.upsert).mock.calls[0][1]).toEqual({
    original,
    retainOnly: expect.arrayContaining(["opencode", "workbuddy"]),
  });
  expect(store.old).toMatchObject({ ...original, name: "Changed" });
  expect(read).toHaveBeenCalledOnce();
});

it.each(["delete", "replace"])(
  "does not restore a stale draft when another writer can %s the server during readiness",
  async (mutation) => {
    const original = {
      id: "old",
      name: "Old",
      apps: createMcpAssignments([]),
      server: { type: "stdio" as const, command: "node" },
    };
    const { open, user, ports, store } = fixture(original);
    const dialog = await open();
    await user.click(dialog.getByRole("switch", { name: "Codex MCP 分配" }));
    const read = vi.mocked(ports.agentInstallReadiness.get);
    const initial = read.getMockImplementation()!;
    read.mockImplementationOnce(async (id) => {
      if (mutation === "delete") delete store.old;
      else store.old = { ...original, name: "Newer" };
      return initial(id);
    });
    await user.click(dialog.getByRole("button", { name: "保存" }));
    expect(ports.mcp.upsert).not.toHaveBeenCalled();
    expect(store.old?.name).toBe(mutation === "delete" ? undefined : "Newer");
    expect(dialog.getByRole("alert")).toBeVisible();
  },
);

it("缩放时让名称框回到正文内，保留草稿，焦点移走后不再追滚", async () => {
  const { open, user, ports } = fixture();
  const dialog = await open();
  const name = dialog.getByLabelText("名称");
  const pane = name.closest<HTMLElement>(".fy-control-dialog-content")!;
  pane.style.overflowY = "auto";
  Object.defineProperties(pane, {
    clientHeight: { value: 182 },
    scrollHeight: { value: 1200 },
  });
  vi.spyOn(pane, "getBoundingClientRect").mockReturnValue(
    new DOMRect(0, 56, 400, 182),
  );
  let top = 96;
  vi.spyOn(name, "getBoundingClientRect").mockImplementation(
    () => new DOMRect(12, top - pane.scrollTop, 370, 38),
  );
  await user.type(name, "jk");
  await new Promise(requestAnimationFrame);
  expect(pane.scrollTop).toBe(0);
  top = 321;
  fireEvent(window, new Event("resize"));
  await waitFor(() =>
    expect(name.getBoundingClientRect().bottom).toBeLessThanOrEqual(238),
  );
  expect(name).toHaveFocus();
  expect(name).toHaveValue("jk");
  expect(ports.mcp.create).not.toHaveBeenCalled();
  pane.scrollTop = 0;
  fireEvent.scroll(pane);
  await new Promise(requestAnimationFrame);
  expect(pane.scrollTop).toBe(0);
  fireEvent(window, new Event("resize"));
  dialog.getByRole("button", { name: "取消" }).focus();
  await new Promise(requestAnimationFrame);
  expect(pane.scrollTop).toBe(0);
});
