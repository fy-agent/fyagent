import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { McpEditor } from "@/pages/mcp/McpEditor";
import { parseMcpJsonSnippets } from "@/pages/mcp/parseMcpJsonSnippet";
import { createMcpAssignments, type McpServer } from "@/shared/features/types";

const local = {
  command: "/fixture-secret-dir/npx",
  args: ["--token=fixture-secret-arg", "fixture-secret-positional"],
  env: { TOKEN: "fixture-secret-env" },
};
const remote = {
  url: "https://fixture-secret-user@host.example.test/fixture-secret-path?key=fixture-secret-query",
  headers: { Authorization: "fixture-secret-header" },
};
const pair = { mcpServers: { first: local, second: remote } };

function editor(existingIds: string[] = [], existingNames: string[] = []) {
  const onSaveMany = vi.fn(async (servers: readonly McpServer[]) => ({
    confirmedIds: servers.map((server) => server.id),
    failed: false,
  }));
  const props = {
    initial: null,
    existingIds: new Set(existingIds),
    existingNames: new Set(existingNames),
    busy: false,
    onClose: vi.fn(),
    onSave: vi.fn(async () => null),
    onSaveMany,
  };
  const view = render(<McpEditor {...props} />);
  return { ...props, ...view };
}

function paste(value: unknown) {
  fireEvent.change(screen.getByLabelText("粘贴 MCP JSON 配置"), {
    target: { value: JSON.stringify(value) },
  });
  fireEvent.click(screen.getByRole("button", { name: /^解析并/ }));
}
function expectHidden() {
  const dialog = screen.getByRole("dialog");
  expect(dialog.innerHTML).not.toContain("fixture-secret");
  for (const field of dialog.querySelectorAll<
    HTMLInputElement | HTMLTextAreaElement
  >("input,textarea")) {
    expect(field.value).not.toContain("fixture-secret");
  }
}

async function expectEditorDiscarded() {
  // The shared dialog keeps only an inert frame until its exit completes.
  const layer = screen.getByRole("dialog");
  expect(layer).toHaveAttribute("data-motion-phase", "exit");
  expect(
    layer.querySelector("input,textarea,select,.fy-control-dialog-actions"),
  ).toBeNull();
  expect(layer.querySelector(".fy-dialog-foreground")).toHaveAttribute("inert");
  expect(screen.queryAllByRole("button")).toHaveLength(0);
  expect(layer.innerHTML).not.toContain("fixture-secret");
  await waitFor(() =>
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
  );
}

describe("MCP 本地预览", () => {
  it.each([
    '{"mcpServers":{"ok":{"command":"npx"},"bad":{"args":[{}]}}}',
    '{"mcpServers":{"ok":{"command":"npx"},"bad":false}}',
    '{"mcpServers":{"demo":{"command":"npx"},"d\\u0065mo":{"command":"node"}}}',
    '{"mcpServers":{"A B":{"command":"npx"},"a-b":{"command":"node"}}}',
    '{"command":"node","url":"https://host.example.test"}',
    '{"command":"node","type":"unsupported"}',
    '{"command":"node","args":null}',
    '{"command":"node","args":[1e333]}',
    '{"command":"node","env":{"x":false,"x":"2"}}',
    '{"command":"node","headers":{"bad":[]}}',
    '{"url":"https://host.example.test","env":{"bad":{}}}',
    '{"url":"https://host.example.test","args":["cmd"]}',
  ])("拒绝非法结构和被覆盖的服务 %s", (value) => {
    expect(() => parseMcpJsonSnippets(value)).toThrow();
  });

  it("只显示脱敏影响，选中哪项就提交哪项", async () => {
    const view = editor();
    paste(pair);
    expectHidden();
    expect(screen.getByText(/共 2 个服务/)).toBeVisible();
    expect(screen.getByText(/npx/)).toBeVisible();
    expect(screen.getByText(/host\.example\.test/)).toBeVisible();
    expect(screen.getAllByText(/敏感字段/)).toHaveLength(2);
    const first = screen.getByRole("checkbox", { name: /选择服务 1/ });
    const second = screen.getByRole("checkbox", { name: /选择服务 2/ });
    expect(first).not.toBeChecked();
    expect(second).not.toBeChecked();
    expect(screen.getByRole("button", { name: "保存" })).toBeDisabled();
    fireEvent.click(second);
    expect(view.onSave).not.toHaveBeenCalled();
    expect(view.onSaveMany).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "保存" }));
    expect(view.onSaveMany).toHaveBeenCalledExactlyOnceWith([
      expect.objectContaining({
        id: "second",
        server: { type: "http", ...remote },
      }),
    ]);
    await waitFor(() => expect(view.onClose).toHaveBeenCalledOnce());
  });

  it("已存在的服务不能覆盖，取消勾选后其余服务可保存", async () => {
    const view = editor(["FIRST"]);
    paste(pair);
    fireEvent.click(screen.getByRole("checkbox", { name: /选择服务 1/ }));
    fireEvent.click(screen.getByRole("checkbox", { name: /选择服务 2/ }));
    fireEvent.click(screen.getByRole("button", { name: "保存" }));
    expect(view.onSaveMany).not.toHaveBeenCalled();
    expect(screen.getByText(/已存在/)).toBeVisible();
    fireEvent.click(screen.getByRole("checkbox", { name: /选择服务 1/ }));
    fireEvent.click(screen.getByRole("button", { name: "保存" }));
    await waitFor(() => expect(view.onClose).toHaveBeenCalledOnce());
    expect(view.onSaveMany).toHaveBeenCalledOnce();
  });

  it("已选择多个服务时只重试未确认项", async () => {
    const view = editor();
    view.onSaveMany.mockResolvedValueOnce({
      confirmedIds: ["first"],
      failed: true,
    });
    paste(pair);
    for (const box of screen.getAllByRole("checkbox", { name: /选择服务/ }))
      fireEvent.click(box);
    fireEvent.click(screen.getByRole("button", { name: "保存" }));
    expect(await screen.findByText(/已确认保存 1 个服务/)).toBeVisible();
    expect(view.onClose).not.toHaveBeenCalled();
    expect(view.onSaveMany.mock.calls[0][0].map((item) => item.id)).toEqual([
      "first",
      "second",
    ]);
    expectHidden();
    fireEvent.click(screen.getByRole("button", { name: "保存" }));
    await waitFor(() => expect(view.onClose).toHaveBeenCalledOnce());
    expect(view.onSaveMany.mock.calls[1][0].map((item) => item.id)).toEqual([
      "second",
    ]);
  });

  it("服务名冲突也拒绝写入", () => {
    const view = editor([], [" Demo Name "]);
    paste({ mcpServers: { "demo name": local } });
    fireEvent.click(screen.getByRole("button", { name: "保存" }));
    expect(screen.getByText(/已存在/)).toBeVisible();
    expect(view.onSaveMany).not.toHaveBeenCalled();
  });

  it("非法粘贴不误提交之前填好的服务，修正后可重新预览", async () => {
    const view = editor();
    for (const [label, value] of [
      ["ID", "old"],
      ["名称", "old"],
      ["命令", "node"],
    ]) {
      fireEvent.change(screen.getByLabelText(label), { target: { value } });
    }
    paste({
      mcpServers: {
        bad: { command: "node", env: { "fixture-secret-key": {} } },
      },
    });
    expectHidden();
    expect(screen.getByRole("button", { name: "保存" })).toBeDisabled();
    paste({ mcpServers: { fresh: local } });
    fireEvent.click(screen.getByRole("button", { name: "保存" }));
    await waitFor(() => expect(view.onClose).toHaveBeenCalledOnce());
    expect(view.onSaveMany.mock.calls[0][0].map((item) => item.id)).toEqual([
      "fresh",
    ]);
  });

  it("暂存粘贴框也不回显原文，取消后不写入", async () => {
    const view = editor();
    fireEvent.paste(screen.getByLabelText("粘贴 MCP JSON 配置"), {
      clipboardData: { getData: () => JSON.stringify(pair) },
    });
    expectHidden();
    fireEvent.click(screen.getByRole("button", { name: "取消" }));
    await expectEditorDiscarded();
    expect(view.onSaveMany).not.toHaveBeenCalled();
    expect(view.onSave).not.toHaveBeenCalled();
  });

  it("退出后台提交后旧结果不再关窗", async () => {
    const view = editor();
    let complete!: () => void;
    view.onSaveMany.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          complete = () => resolve({ confirmedIds: ["first"], failed: false });
        }),
    );
    paste({ mcpServers: { first: local } });
    fireEvent.click(screen.getByRole("button", { name: "保存" }));
    fireEvent.click(screen.getByRole("button", { name: /后台/ }));
    expect(view.onClose).toHaveBeenCalledOnce();
    await expectEditorDiscarded();
    view.rerender(
      <McpEditor
        key="new"
        initial={null}
        busy={false}
        onClose={view.onClose}
        existingIds={new Set()}
        onSave={view.onSave}
        onSaveMany={view.onSaveMany}
      />,
    );
    expectHidden();
    fireEvent.change(screen.getByLabelText("名称"), {
      target: { value: "新草稿" },
    });
    await act(async () => complete());
    expect(screen.getByLabelText("名称")).toHaveValue("新草稿");
    expect(view.onClose).toHaveBeenCalledOnce();
  });

  it("异常脱敏并解除锁定，不自动重试", async () => {
    const view = editor();
    view.onSaveMany.mockRejectedValueOnce(new Error("fixture-secret-error"));
    paste({ mcpServers: { first: local } });
    fireEvent.click(screen.getByRole("button", { name: "保存" }));
    expect(await screen.findByText(/未能确认/)).toBeVisible();
    expectHidden();
    expect(view.onClose).not.toHaveBeenCalled();
    expect(view.onSaveMany).toHaveBeenCalledOnce();
    expect(screen.getByRole("button", { name: "保存" })).toBeEnabled();
  });
});

it("手动新增也走防覆盖写入，编辑保留原始 ID、额外字段与分配", async () => {
  const view = editor();
  for (const [label, value] of [
    ["ID", "manual"],
    ["名称", "新配置"],
    ["命令", "uvx"],
  ]) {
    fireEvent.change(screen.getByLabelText(label), { target: { value } });
  }
  fireEvent.click(screen.getByRole("button", { name: "保存" }));
  await waitFor(() => expect(view.onClose).toHaveBeenCalledOnce());
  expect(view.onSaveMany).toHaveBeenCalledOnce();
  expect(view.onSave).not.toHaveBeenCalled();
  const initial: McpServer = {
    id: "manual",
    name: "新配置",
    apps: createMcpAssignments(["codex"]),
    server: { type: "stdio", command: "uvx", timeout: 33 },
    custom: true,
  };
  view.rerender(
    <McpEditor
      key="edit"
      initial={initial}
      busy={false}
      existingIds={new Set(["manual"])}
      onClose={view.onClose}
      onSave={view.onSave}
      onSaveMany={view.onSaveMany}
    />,
  );
  expect(screen.getByLabelText("ID")).toBeDisabled();
  expect(screen.queryByLabelText("粘贴 MCP JSON 配置")).not.toBeInTheDocument();
  fireEvent.change(screen.getByLabelText("名称"), {
    target: { value: "已编辑" },
  });
  fireEvent.click(screen.getByRole("button", { name: "保存" }));
  await waitFor(() => expect(view.onClose).toHaveBeenCalledTimes(2));
  expect(view.onSave).toHaveBeenCalledExactlyOnceWith(
    expect.objectContaining({ ...initial, name: "已编辑" }),
    expect.anything(),
  );
  expect(view.onSaveMany).toHaveBeenCalledOnce();
});
