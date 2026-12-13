import { act, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  TaskToolPicker,
  type TaskToolOption,
} from "../../../../src/pages/agents/first-use/TaskToolPicker";

const BASE_NOW = new Date("2026-12-14T03:35:00.000Z").getTime();

function makeUuid(index: number): string {
  return `00000000-0000-4000-8000-${String(index).padStart(12, "0")}`;
}

function makeTool(
  overrides: Partial<TaskToolOption> & { index?: number } = {},
): TaskToolOption {
  const { index = 1, ...rest } = overrides;
  const selected = rest.selected ?? false;
  return {
    id: makeUuid(index),
    serverId: `mcp-server-${index}`,
    toolName: `read_file_${index}`,
    estimatedTokens: 128,
    expiresAt: BASE_NOW + 15 * 60 * 1000,
    selected,
    schema: selected
      ? JSON.stringify({
          name: `read_file_${index}`,
          description: "Read a workspace text file",
          inputSchema: {
            type: "object",
            properties: { path: { type: "string" } },
          },
        })
      : null,
    ...rest,
  };
}

describe("TaskToolPicker", () => {
  afterEach(() => {
    vi.useRealTimers();
  });

  it("renders nothing when tools list is empty", () => {
    const { container } = render(
      <TaskToolPicker tools={[]} onChange={vi.fn()} />,
    );
    expect(container.firstChild).toBeNull();
  });

  it("renders inspector-aligned disclosure, serverId, toolName, token cost, and expiry without schema when unselected", () => {
    vi.useFakeTimers();
    vi.setSystemTime(BASE_NOW);

    const tool = makeTool({
      index: 1,
      serverId: "workspace-fs",
      toolName: "list_entries",
      estimatedTokens: 256,
      expiresAt: BASE_NOW + 600_000,
      selected: false,
      schema: null,
    });

    render(<TaskToolPicker tools={[tool]} onChange={vi.fn()} />);

    const group = screen.getByRole("group", { name: /MCP 工具说明/ });
    expect(group).toBeInTheDocument();
    expect(screen.getByText(/随这一次请求发送给当前模型/)).toBeInTheDocument();
    expect(screen.getByText(/不会授权执行/)).toBeInTheDocument();

    const checkbox = within(group).getByRole("checkbox", {
      name: /workspace-fs.*list_entries/,
    });
    expect(checkbox).not.toBeChecked();
    expect(checkbox).toBeEnabled();
    expect(within(group).getByText(/256 个 Token/)).toBeInTheDocument();
    expect(within(group).getByText(/有效期至|到期/)).toBeInTheDocument();
    expect(screen.queryByText(/查看实际发送/)).toBeNull();
  });

  it("relies strictly on native readback without fake internal updates, shows collapsed plain-text schema when selected, and supports cancellation", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    const unselected = makeTool({
      index: 1,
      serverId: "git-mcp",
      toolName: "diff_stat",
      estimatedTokens: 320,
      expiresAt: Date.now() + 600_000,
      selected: false,
      schema: null,
    });

    const { rerender } = render(
      <TaskToolPicker tools={[unselected]} onChange={onChange} />,
    );

    const checkbox = screen.getByRole("checkbox", {
      name: /git-mcp.*diff_stat/,
    });
    await user.click(checkbox);

    expect(onChange).toHaveBeenCalledTimes(1);
    expect(onChange).toHaveBeenLastCalledWith([unselected.id]);
    // Must not optimistically check or show fake schema before native readback updates props
    expect(checkbox).not.toBeChecked();
    expect(screen.queryByText(/查看实际发送/)).toBeNull();

    const schemaJson =
      '{"name":"diff_stat","description":"Show git diff summary","inputSchema":{"type":"object"}}';
    const selectedFromNative: TaskToolOption = {
      ...unselected,
      selected: true,
      schema: schemaJson,
    };
    rerender(
      <TaskToolPicker tools={[selectedFromNative]} onChange={onChange} />,
    );

    expect(
      screen.getByRole("checkbox", { name: /git-mcp.*diff_stat/ }),
    ).toBeChecked();

    const summary = screen.getByText(/查看实际发送.*git-mcp.*diff_stat/);
    const details = summary.closest("details");
    expect(details).not.toBeNull();
    expect(details).not.toHaveAttribute("open");
    expect(screen.getByText(schemaJson)).not.toBeVisible();

    await user.click(summary);
    expect(details).toHaveAttribute("open");
    expect(screen.getByText(schemaJson)).toBeVisible();

    // Cancel selection: emits empty IDs array, waits for native readback to clear state & unmount schema
    await user.click(
      screen.getByRole("checkbox", { name: /git-mcp.*diff_stat/ }),
    );
    expect(onChange).toHaveBeenCalledTimes(2);
    expect(onChange).toHaveBeenLastCalledWith([]);
    expect(
      screen.getByRole("checkbox", { name: /git-mcp.*diff_stat/ }),
    ).toBeChecked();

    rerender(<TaskToolPicker tools={[unselected]} onChange={onChange} />);
    expect(
      screen.getByRole("checkbox", { name: /git-mcp.*diff_stat/ }),
    ).not.toBeChecked();
    expect(screen.queryByText(schemaJson)).toBeNull();
  });

  it("renders untrusted schema strictly as plain text without HTML injection and rejects missing or >8192 UTF-8 byte schemas", async () => {
    const user = userEvent.setup();
    const xssPayload =
      '{"description":"<img src=x onerror=alert(1)><script>window.__pwned=true</script><b>raw</b>"}';
    const safeTextTool = makeTool({
      index: 1,
      serverId: "untrusted-srv",
      toolName: "echo_html",
      expiresAt: Date.now() + 600_000,
      selected: true,
      schema: xssPayload,
    });
    // 3000 CJK chars = 9000 UTF-8 bytes (> 8192 bytes even though .length < 8192)
    const oversizedUtf8Schema = JSON.stringify({ desc: "汉".repeat(3000) });
    const oversizedTool = makeTool({
      index: 2,
      serverId: "oversized-srv",
      toolName: "huge_doc",
      expiresAt: Date.now() + 600_000,
      selected: true,
      schema: oversizedUtf8Schema,
    });
    const strayUnselectedTool = makeTool({
      index: 3,
      serverId: "stray-srv",
      toolName: "stray_schema",
      expiresAt: Date.now() + 600_000,
      selected: false,
      schema: '{"unexpected":"must_not_render"}',
    });

    const onChange = vi.fn();
    const { container } = render(
      <TaskToolPicker
        tools={[safeTextTool, oversizedTool, strayUnselectedTool]}
        onChange={onChange}
      />,
    );

    expect(container.querySelector("script")).toBeNull();
    expect(container.querySelector("img")).toBeNull();
    expect(container.querySelector("b")).toBeNull();

    const summary = screen.getByText(/查看实际发送.*untrusted-srv.*echo_html/);
    await user.click(summary);
    expect(screen.getByText(xssPayload)).toBeVisible();

    // Stray schema on unselected tool and >8192-byte schema must not render
    expect(screen.queryByText(/must_not_render/)).toBeNull();
    expect(
      screen.queryByText(/查看实际发送.*oversized-srv.*huge_doc/),
    ).toBeNull();
    expect(screen.getByText(/工具说明内容异常/)).toBeInTheDocument();

    // Still allows cancelling the abnormal selected tool
    await user.click(
      screen.getByRole("checkbox", { name: /oversized-srv.*huge_doc/ }),
    );
    expect(onChange).toHaveBeenCalledWith([safeTextTool.id]);
  });

  it("enforces the maximum of 32 selected tools while still allowing deselection", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    const selectedTools = Array.from({ length: 32 }, (_, idx) =>
      makeTool({
        index: idx + 1,
        expiresAt: Date.now() + 600_000,
        selected: true,
      }),
    );
    const extraTool = makeTool({
      index: 33,
      serverId: "extra-server",
      toolName: "tool_33",
      expiresAt: Date.now() + 600_000,
      selected: false,
      schema: null,
    });

    render(
      <TaskToolPicker
        tools={[...selectedTools, extraTool]}
        onChange={onChange}
      />,
    );

    expect(screen.getByText(/最多.*32/)).toBeInTheDocument();

    const extraCheckbox = screen.getByRole("checkbox", {
      name: /extra-server.*tool_33/,
    });
    expect(extraCheckbox).toBeDisabled();
    await user.click(extraCheckbox);
    expect(onChange).not.toHaveBeenCalled();

    const firstCheckbox = screen.getByRole("checkbox", {
      name: /mcp-server-1.*read_file_1\b/,
    });
    expect(firstCheckbox).toBeEnabled();
    await user.click(firstCheckbox);
    expect(onChange).toHaveBeenCalledTimes(1);
    expect(onChange).toHaveBeenLastCalledWith(
      selectedTools.slice(1).map((t) => t.id),
    );
  });

  it("prompts promptly when tools expire, blocks selecting expired tools, and still allows cancelling selected expired tools", () => {
    vi.useFakeTimers();
    vi.setSystemTime(BASE_NOW);

    const onChange = vi.fn();
    const selectedExpiringSoon = makeTool({
      index: 1,
      serverId: "auth-mcp",
      toolName: "query_ticket",
      expiresAt: BASE_NOW + 5_000,
      selected: true,
    });
    const unselectedExpiringSoon = makeTool({
      index: 2,
      serverId: "docs-mcp",
      toolName: "fetch_page",
      expiresAt: BASE_NOW + 5_000,
      selected: false,
      schema: null,
    });

    render(
      <TaskToolPicker
        tools={[selectedExpiringSoon, unselectedExpiringSoon]}
        onChange={onChange}
      />,
    );

    expect(screen.queryByText(/已过期/)).toBeNull();
    expect(
      screen.getByRole("checkbox", { name: /docs-mcp.*fetch_page/ }),
    ).toBeEnabled();

    act(() => {
      vi.advanceTimersByTime(5_000);
    });

    // Promptly warns that expired items cannot continue
    expect(screen.getByText(/已过期.*不能继续/)).toBeInTheDocument();

    // Unselected expired tool is now disabled and cannot be selected
    const unselectedCheckbox = screen.getByRole("checkbox", {
      name: /docs-mcp.*fetch_page/,
    });
    expect(unselectedCheckbox).toBeDisabled();
    fireEvent.click(unselectedCheckbox);
    expect(onChange).not.toHaveBeenCalled();

    // Selected expired tool remains enabled so user can cancel it
    const selectedCheckbox = screen.getByRole("checkbox", {
      name: /auth-mcp.*query_ticket/,
    });
    expect(selectedCheckbox).toBeEnabled();
    fireEvent.click(selectedCheckbox);
    expect(onChange).toHaveBeenCalledTimes(1);
    expect(onChange).toHaveBeenLastCalledWith([]);
  });

  it("supports full keyboard navigation for checkbox toggling and schema disclosure, and respects disabled=true", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    const selectedTool = makeTool({
      index: 1,
      serverId: "kbd-srv",
      toolName: "inspect_ast",
      expiresAt: Date.now() + 600_000,
      selected: true,
      schema: '{"type":"object","title":"AST"}',
    });

    const { rerender } = render(
      <TaskToolPicker tools={[selectedTool]} onChange={onChange} />,
    );

    await user.tab();
    const checkbox = screen.getByRole("checkbox", {
      name: /kbd-srv.*inspect_ast/,
    });
    expect(checkbox).toHaveFocus();

    await user.keyboard(" ");
    expect(onChange).toHaveBeenCalledTimes(1);
    expect(onChange).toHaveBeenLastCalledWith([]);

    await user.tab();
    const summary = screen.getByText(/查看实际发送.*kbd-srv.*inspect_ast/);
    expect(summary).toHaveFocus();

    const details = summary.closest("details");
    expect(details).not.toHaveAttribute("open");

    await user.keyboard("{Enter}");
    expect(details).toHaveAttribute("open");
    expect(screen.getByText('{"type":"object","title":"AST"}')).toBeVisible();

    await user.keyboard(" ");
    expect(details).not.toHaveAttribute("open");

    rerender(
      <TaskToolPicker tools={[selectedTool]} onChange={onChange} disabled />,
    );
    expect(
      screen.getByRole("checkbox", { name: /kbd-srv.*inspect_ast/ }),
    ).toBeDisabled();
  });
});
