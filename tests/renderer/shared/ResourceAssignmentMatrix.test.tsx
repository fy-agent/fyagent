import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import {
  ResourceAssignmentMatrix,
  type ResourceMatrixItem,
  type ResourceMatrixTarget,
} from "../../../src/shared/features/controls/ResourceAssignmentMatrix";
import { TooltipProvider } from "../../../src/shared/ui/primitives";

const targets: ResourceMatrixTarget[] = [
  { id: "codex", label: "Codex", installed: true },
  { id: "claude", label: "Claude Code", installed: true },
  { id: "opencode", label: "OpenCode", installed: false },
];

const items: ResourceMatrixItem[] = [
  {
    id: "skill-review",
    name: "代码审查专家",
    subtitle: "code-review",
    apps: { codex: true, claude: false, opencode: true },
    readOnlyTargets: ["opencode"],
  },
  {
    id: "skill-full",
    name: "周报整理",
    subtitle: "weekly-report",
    apps: { codex: true, claude: true, opencode: true },
  },
];

describe("ResourceAssignmentMatrix", () => {
  it("renders targets with install badges, readonly pills, requires itemized preview before applying, and submits exact changes", async () => {
    const user = userEvent.setup();
    const onApplyChanges = vi.fn().mockResolvedValue({
      applied: 1,
      failed: [],
    });

    render(
      <TooltipProvider>
        <ResourceAssignmentMatrix
          kind="Skills"
          items={items}
          targets={targets}
          onApplyChanges={onApplyChanges}
        />
      </TooltipProvider>,
    );

    expect(screen.getByText("代码审查专家")).toBeInTheDocument();
    expect(screen.getByText("周报整理")).toBeInTheDocument();
    expect(screen.getByText("只读")).toBeInTheDocument();
    expect(screen.queryByTestId("matrix-draft-bar")).not.toBeInTheDocument();

    const claudeCell = screen.getByRole("checkbox", {
      name: "代码审查专家 · Claude Code",
    });
    expect(claudeCell).toHaveAttribute("aria-checked", "false");
    await user.click(claudeCell);

    expect(screen.getByTestId("matrix-draft-bar")).toHaveTextContent(
      "待变更 1 项",
    );
    expect(screen.getByTestId("matrix-draft-bar")).toHaveTextContent("启用 1");

    // Clicking "应用更改" opens itemized preview instead of writing immediately.
    await user.click(screen.getByRole("button", { name: "应用更改 (1)" }));
    expect(onApplyChanges).not.toHaveBeenCalled();

    const preview = screen.getByTestId("matrix-draft-preview");
    expect(preview).toHaveTextContent("代码审查专家");
    expect(preview).toHaveTextContent("Claude Code");
    expect(preview).toHaveTextContent("启用");

    await user.click(screen.getByRole("button", { name: "确认应用 (1)" }));

    await waitFor(() => {
      expect(onApplyChanges).toHaveBeenCalledWith([
        {
          itemId: "skill-review",
          itemName: "代码审查专家",
          targetId: "claude",
          targetLabel: "Claude Code",
          enabled: true,
        },
      ]);
    });
    expect(
      screen.getByText("已完成 1 项 Skills 分配变更。"),
    ).toBeInTheDocument();
  });

  it("reveals filter-hidden pending changes in the itemized preview before confirmation", async () => {
    const user = userEvent.setup();
    const onApplyChanges = vi.fn().mockResolvedValue({
      applied: 1,
      failed: [],
    });

    render(
      <TooltipProvider>
        <ResourceAssignmentMatrix
          kind="Skills"
          items={items}
          targets={targets}
          onApplyChanges={onApplyChanges}
        />
      </TooltipProvider>,
    );

    await user.click(
      screen.getByRole("checkbox", { name: "代码审查专家 · Claude Code" }),
    );
    // Filter out the edited row via search.
    await user.type(
      screen.getByRole("searchbox", { name: "筛选 Skills" }),
      "周报",
    );
    expect(screen.queryByText("代码审查专家")).not.toBeInTheDocument();

    const draftBar = screen.getByTestId("matrix-draft-bar");
    expect(draftBar).toHaveTextContent("含 1 项当前已筛选隐藏");

    await user.click(
      within(draftBar).getByRole("button", { name: "查看明细" }),
    );
    const preview = screen.getByTestId("matrix-draft-preview");
    expect(preview).toHaveTextContent("代码审查专家");
    expect(preview).toHaveTextContent("Claude Code");
    expect(preview).toHaveTextContent("当前已筛选隐藏");

    // User can also remove the hidden draft item right from preview.
    await user.click(
      within(preview).getByRole("button", {
        name: "移除 代码审查专家 · Claude Code 草稿",
      }),
    );
    expect(screen.queryByTestId("matrix-draft-bar")).not.toBeInTheDocument();
  });

  it("filters partial rows and installed targets, and shows honest empty state when zero targets are installed", async () => {
    const user = userEvent.setup();
    const onApplyChanges = vi
      .fn()
      .mockResolvedValue({ applied: 0, failed: [] });

    const { rerender } = render(
      <TooltipProvider>
        <ResourceAssignmentMatrix
          kind="MCP"
          items={items}
          targets={targets}
          onApplyChanges={onApplyChanges}
        />
      </TooltipProvider>,
    );

    await user.click(screen.getByRole("button", { name: "仅看未全部分配" }));
    expect(screen.getByText("代码审查专家")).toBeInTheDocument();
    expect(screen.queryByText("周报整理")).not.toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "仅看已安装软件" }));
    expect(screen.getByText("Codex")).toBeInTheDocument();
    expect(screen.queryByText("OpenCode")).not.toBeInTheDocument();

    // When all targets are uninstalled, do NOT fall back to displaying uninstalled columns.
    rerender(
      <TooltipProvider>
        <ResourceAssignmentMatrix
          kind="MCP"
          items={items}
          targets={targets.map((target) => ({ ...target, installed: false }))}
          onApplyChanges={onApplyChanges}
        />
      </TooltipProvider>,
    );

    expect(screen.getByText("未检测到已安装的软件")).toBeInTheDocument();
    expect(screen.queryByRole("table")).not.toBeInTheDocument();
    expect(screen.queryByText("OpenCode")).not.toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "显示全部软件" }));
    expect(screen.getByRole("table")).toBeInTheDocument();
    expect(screen.getByText("OpenCode")).toBeInTheDocument();
  });

  it("intercepts identity drift before submit and does not blindly apply replaced resources", async () => {
    const user = userEvent.setup();
    const onApplyChanges = vi
      .fn()
      .mockResolvedValue({ applied: 0, failed: [] });

    const initialItems: ResourceMatrixItem[] = [
      {
        id: "mcp-fs",
        name: "Filesystem MCP",
        identity: "v1-safe-command",
        apps: { codex: false, claude: true },
      },
    ];
    const replacedItems: ResourceMatrixItem[] = [
      {
        id: "mcp-fs",
        name: "Filesystem MCP",
        identity: "v2-replaced-command",
        apps: { codex: false, claude: true },
      },
    ];

    const { rerender } = render(
      <TooltipProvider>
        <ResourceAssignmentMatrix
          kind="MCP"
          items={initialItems}
          targets={targets.slice(0, 2)}
          onApplyChanges={onApplyChanges}
        />
      </TooltipProvider>,
    );

    await user.click(
      screen.getByRole("checkbox", { name: "Filesystem MCP · Codex" }),
    );

    // Underlying item changes before user confirms.
    rerender(
      <TooltipProvider>
        <ResourceAssignmentMatrix
          kind="MCP"
          items={replacedItems}
          targets={targets.slice(0, 2)}
          onApplyChanges={onApplyChanges}
        />
      </TooltipProvider>,
    );

    await user.click(screen.getByRole("button", { name: "应用更改 (1)" }));
    expect(screen.getByTestId("matrix-draft-preview")).toHaveTextContent(
      "资源已变化",
    );

    await user.click(screen.getByRole("button", { name: "确认应用 (1)" }));

    await waitFor(() => {
      expect(
        screen.getByText(
          "已应用 0 项，1 项未完成，资源已变化，未自动应用，请核对后重新选择。",
        ),
      ).toBeInTheDocument();
    });
    expect(onApplyChanges).not.toHaveBeenCalled();
    expect(screen.getByText("Filesystem MCP · Codex")).toBeInTheDocument();
    expect(screen.queryByTestId("matrix-draft-bar")).not.toBeInTheDocument();
  });

  it("retains failed cells in draft with per-item detail and reports read-only skips honestly", async () => {
    const user = userEvent.setup();
    const onApplyChanges = vi.fn().mockResolvedValue({
      applied: 0,
      failed: [
        {
          itemId: "skill-review",
          targetId: "claude",
          reason: "写入未确认，请刷新后重试",
        },
      ],
    });

    render(
      <TooltipProvider>
        <ResourceAssignmentMatrix
          kind="Skills"
          items={items}
          targets={targets}
          onApplyChanges={onApplyChanges}
        />
      </TooltipProvider>,
    );

    await user.click(
      screen.getByRole("checkbox", { name: "代码审查专家 · Claude Code" }),
    );
    await user.click(screen.getByRole("button", { name: "应用更改 (1)" }));
    await user.click(screen.getByRole("button", { name: "确认应用 (1)" }));

    await waitFor(() => {
      expect(
        screen.getByText("已应用 0 项，1 项未完成，已保留在草稿中可重试。"),
      ).toBeInTheDocument();
    });
    const detailList = screen.getByRole("list", { name: "变更执行明细" });
    expect(detailList).toHaveTextContent("代码审查专家 · Claude Code");
    expect(detailList).toHaveTextContent("写入未确认，请刷新后重试");
    expect(screen.getByTestId("matrix-draft-bar")).toBeInTheDocument();

    // Next attempt returns skippedReadOnly only — must NOT report "已完成 0 项".
    onApplyChanges.mockResolvedValueOnce({
      applied: 0,
      failed: [],
      skippedReadOnly: 1,
      skippedItems: [
        {
          itemId: "skill-review",
          itemName: "代码审查专家",
          targetId: "claude",
          targetLabel: "Claude Code",
          reason: "只读链接资源，已跳过",
        },
      ],
    });

    await user.click(screen.getByRole("button", { name: "应用更改 (1)" }));
    await user.click(screen.getByRole("button", { name: "确认应用 (1)" }));

    await waitFor(() => {
      expect(
        screen.getByText("未执行写入，1 项因目标只读已跳过。"),
      ).toBeInTheDocument();
    });
    expect(screen.queryByText(/已完成 0 项/)).not.toBeInTheDocument();
    expect(
      screen.getByRole("list", { name: "变更执行明细" }),
    ).toHaveTextContent("只读链接资源，已跳过");
  });
});
