import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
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

const itemsWithDisabled: ResourceMatrixItem[] = [
  ...items,
  {
    id: "skill-idle",
    name: "待启用模板",
    subtitle: "idle-template",
    apps: { codex: false, claude: false, opencode: false },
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

  it("supports enabled, disabled, and draft status filters by applied vs draft state while preserving partial filtering", async () => {
    const user = userEvent.setup();
    const onApplyChanges = vi
      .fn()
      .mockResolvedValue({ applied: 0, failed: [] });

    render(
      <TooltipProvider>
        <ResourceAssignmentMatrix
          kind="Skills"
          items={itemsWithDisabled}
          targets={targets}
          onApplyChanges={onApplyChanges}
        />
      </TooltipProvider>,
    );

    const enabledFilter = screen.getByRole("button", { name: "已启用 (2)" });
    const disabledFilter = screen.getByRole("button", { name: "未启用 (1)" });
    const draftFilter = screen.getByRole("button", { name: "有草稿 (0)" });
    expect(enabledFilter).toBeInTheDocument();
    expect(disabledFilter).toBeInTheDocument();
    expect(draftFilter).toBeInTheDocument();

    // Enabled filter matches rows with at least one applied enabled target.
    await user.click(enabledFilter);
    expect(enabledFilter).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByText("代码审查专家")).toBeInTheDocument();
    expect(screen.getByText("周报整理")).toBeInTheDocument();
    expect(screen.queryByText("待启用模板")).not.toBeInTheDocument();

    // Disabled filter matches rows with zero applied enabled targets.
    await user.click(disabledFilter);
    expect(screen.getByText("待启用模板")).toBeInTheDocument();
    expect(screen.queryByText("代码审查专家")).not.toBeInTheDocument();
    expect(screen.queryByText("周报整理")).not.toBeInTheDocument();

    // Drafting an enable on an applied-disabled row keeps the row visible under 未启用
    // instead of vanishing mid-edit, and updates the draft filter count.
    await user.click(
      screen.getByRole("checkbox", { name: "待启用模板 · Codex" }),
    );
    expect(screen.getByText("待启用模板")).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "有草稿 (1)" }),
    ).toBeInTheDocument();

    // Switching to 已启用 hides the unapplied draft row and warns about the hidden draft.
    await user.click(screen.getByRole("button", { name: "已启用 (2)" }));
    expect(screen.queryByText("待启用模板")).not.toBeInTheDocument();
    expect(screen.getByTestId("matrix-draft-bar")).toHaveTextContent(
      "含 1 项当前已筛选隐藏",
    );

    // Switching to 有草稿 shows only rows containing pending drafts and clears hidden warning.
    await user.click(screen.getByRole("button", { name: "有草稿 (1)" }));
    expect(screen.getByText("待启用模板")).toBeInTheDocument();
    expect(screen.queryByText("代码审查专家")).not.toBeInTheDocument();
    expect(screen.queryByText("周报整理")).not.toBeInTheDocument();
    expect(screen.getByTestId("matrix-draft-bar")).not.toHaveTextContent(
      "当前已筛选隐藏",
    );

    // Existing partial filter behavior remains intact.
    await user.click(screen.getByRole("button", { name: "仅看未全部分配" }));
    expect(screen.getByText("代码审查专家")).toBeInTheDocument();
    expect(screen.getByText("待启用模板")).toBeInTheDocument();
    expect(screen.queryByText("周报整理")).not.toBeInTheDocument();
  });

  it("prevents accidental submission or silent discard of filter-hidden drafts", async () => {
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

    // Draft one change on 代码审查专家 and one change on 周报整理.
    await user.click(
      screen.getByRole("checkbox", { name: "代码审查专家 · Claude Code" }),
    );
    await user.click(
      screen.getByRole("checkbox", { name: "周报整理 · Codex" }),
    );

    // Filter down to 周报 so 代码审查专家 · Claude Code becomes hidden.
    await user.type(
      screen.getByRole("searchbox", { name: "筛选 Skills" }),
      "周报",
    );
    const draftBar = screen.getByTestId("matrix-draft-bar");
    expect(draftBar).toHaveTextContent("待变更 2 项");
    expect(draftBar).toHaveTextContent("含 1 项当前已筛选隐藏");

    // Open preview: applying all including hidden requires explicit opt-in checkbox.
    await user.click(screen.getByRole("button", { name: "应用更改 (2)" }));
    const confirmAllBtn = screen.getByRole("button", {
      name: "确认应用全部 (2)",
    });
    expect(confirmAllBtn).toBeDisabled();

    // Default safe apply submits ONLY visible changes and retains the hidden draft.
    await user.click(
      screen.getByRole("button", { name: "仅应用当前可见 (1)" }),
    );
    await waitFor(() => {
      expect(onApplyChanges).toHaveBeenCalledTimes(1);
    });
    expect(onApplyChanges).toHaveBeenCalledWith([
      {
        itemId: "skill-full",
        itemName: "周报整理",
        targetId: "codex",
        targetLabel: "Codex",
        enabled: false,
      },
    ]);
    expect(
      screen.getByText(
        "已完成 1 项 Skills 分配变更，另有 1 项已筛选隐藏草稿保留在草稿中未提交。",
      ),
    ).toBeInTheDocument();

    // Hidden draft is NOT silently discarded.
    expect(screen.getByTestId("matrix-draft-bar")).toHaveTextContent(
      "待变更 1 项",
    );
    expect(screen.getByTestId("matrix-draft-bar")).toHaveTextContent(
      "含 1 项当前已筛选隐藏",
    );

    // When all remaining drafts are hidden, confirm button stays disabled until checked.
    onApplyChanges.mockClear();
    await user.click(screen.getByRole("button", { name: "应用更改 (1)" }));
    const confirmHiddenBtn = screen.getByRole("button", {
      name: "确认应用 (1)",
    });
    expect(confirmHiddenBtn).toBeDisabled();

    const hiddenConfirmation = screen.getByRole("checkbox", {
      name: "我已核对并确认一并提交这 1 项已筛选隐藏草稿",
    });
    expect(hiddenConfirmation).toHaveClass("fy-control-checkbox");
    await user.click(hiddenConfirmation);
    expect(confirmHiddenBtn).toBeEnabled();

    await user.tab({ shift: true });
    await user.tab();
    expect(hiddenConfirmation).toHaveFocus();
    await user.keyboard(" ");
    expect(hiddenConfirmation).not.toBeChecked();
    expect(confirmHiddenBtn).toBeDisabled();
    expect(hiddenConfirmation).toHaveFocus();
    await user.keyboard(" ");
    expect(hiddenConfirmation).toBeChecked();
    expect(confirmHiddenBtn).toBeEnabled();
    expect(hiddenConfirmation).toHaveFocus();
    expect(onApplyChanges).not.toHaveBeenCalled();

    await user.click(confirmHiddenBtn);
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
  });

  it("keeps hidden column drafts intact when discarding visible drafts and reveals all drafts on demand", async () => {
    const user = userEvent.setup();
    const onApplyChanges = vi
      .fn()
      .mockResolvedValue({ applied: 0, failed: [] });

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

    // Draft one change on uninstalled OpenCode column and one on installed Claude Code column.
    await user.click(
      screen.getByRole("checkbox", { name: "周报整理 · OpenCode" }),
    );
    await user.click(
      screen.getByRole("checkbox", { name: "代码审查专家 · Claude Code" }),
    );

    // Hide uninstalled target columns so 周报整理 · OpenCode draft becomes hidden.
    await user.click(screen.getByRole("button", { name: "仅看已安装软件" }));
    expect(screen.queryByText("OpenCode")).not.toBeInTheDocument();
    const draftBar = screen.getByTestId("matrix-draft-bar");
    expect(draftBar).toHaveTextContent("含 1 项当前已筛选隐藏");

    // Discarding visible drafts keeps the hidden column draft intact.
    await user.click(
      within(draftBar).getByRole("button", { name: "仅放弃可见 (1)" }),
    );
    expect(screen.getByTestId("matrix-draft-bar")).toHaveTextContent(
      "待变更 1 项",
    );
    expect(screen.getByTestId("matrix-draft-bar")).toHaveTextContent(
      "含 1 项当前已筛选隐藏",
    );

    // Clicking "查看全部草稿" switches to draft filter and unhides the uninstalled target column.
    await user.click(
      within(screen.getByTestId("matrix-draft-bar")).getByRole("button", {
        name: "查看全部草稿",
      }),
    );
    expect(screen.getByText("OpenCode")).toBeInTheDocument();
    expect(screen.getByText("周报整理")).toBeInTheDocument();
    expect(screen.queryByText("代码审查专家")).not.toBeInTheDocument();
    expect(screen.getByTestId("matrix-draft-bar")).not.toHaveTextContent(
      "当前已筛选隐藏",
    );
  });

  it("distinguishes applied and draft cells with non-color cues, sticky headers, and accessible screen-reader announcements", async () => {
    const user = userEvent.setup();
    const onApplyChanges = vi
      .fn()
      .mockResolvedValue({ applied: 0, failed: [] });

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

    // Sticky corner header, sticky row headers, and target column headers preserve table semantics.
    const table = screen.getByRole("table");
    const cornerHeader = within(table).getByRole("columnheader", {
      name: "Skills 名称",
    });
    expect(cornerHeader).toHaveClass(
      "fy-matrix-sticky-col",
      "fy-matrix-head-name",
    );
    const rowHeader = within(table).getByRole("rowheader", {
      name: /代码审查专家/,
    });
    expect(rowHeader).toHaveClass("fy-matrix-sticky-col", "fy-matrix-row-head");

    // Legend explains non-color applied vs draft cues.
    const legend = screen.getByTestId("matrix-status-legend");
    expect(legend).toHaveTextContent("已应用（实线）");
    expect(legend).toHaveTextContent("待启用草稿（斜纹虚线）");
    expect(legend).toHaveTextContent("待停用草稿（反斜纹虚线）");

    // Applied enabled cell has non-color text and SVG icon cue.
    const appliedCheckbox = screen.getByRole("checkbox", {
      name: "代码审查专家 · Codex",
    });
    const appliedCell = appliedCheckbox.closest("td");
    if (!appliedCell) {
      throw new Error("Expected applied cell td");
    }
    expect(appliedCell).toHaveAttribute("data-matrix-state", "applied-enabled");
    expect(appliedCell).toHaveClass("fy-matrix-cell-applied");
    expect(appliedCell).toHaveTextContent("已应用");
    expect(appliedCell.querySelector("svg")).not.toBeNull();

    // Toggling an applied-disabled cell marks it as pending enable draft for sight and screen readers.
    const pendingEnableCheckbox = screen.getByRole("checkbox", {
      name: "代码审查专家 · Claude Code",
    });
    const pendingEnableCell = pendingEnableCheckbox.closest("td");
    if (!pendingEnableCell) {
      throw new Error("Expected pending-enable cell td");
    }
    expect(pendingEnableCell).toHaveAttribute(
      "data-matrix-state",
      "applied-disabled",
    );

    await user.click(pendingEnableCheckbox);
    expect(pendingEnableCell).toHaveAttribute(
      "data-matrix-state",
      "draft-enable",
    );
    expect(pendingEnableCell).toHaveClass(
      "fy-matrix-cell-dirty",
      "fy-matrix-cell-dirty-enable",
    );
    expect(pendingEnableCell).toHaveTextContent("待启用");
    expect(
      screen.getByRole("checkbox", {
        name: "代码审查专家 · Claude Code（草稿：待启用）",
      }),
    ).toHaveAttribute("aria-checked", "true");
    expect(screen.getByTestId("matrix-live-status")).toHaveTextContent(
      "代码审查专家 · Claude Code 已设为草稿：待启用",
    );

    // Toggling an applied-enabled cell marks it as pending disable draft.
    const pendingDisableCheckbox = screen.getByRole("checkbox", {
      name: "周报整理 · Codex",
    });
    const pendingDisableCell = pendingDisableCheckbox.closest("td");
    if (!pendingDisableCell) {
      throw new Error("Expected pending-disable cell td");
    }
    await user.click(pendingDisableCheckbox);
    expect(pendingDisableCell).toHaveAttribute(
      "data-matrix-state",
      "draft-disable",
    );
    expect(pendingDisableCell).toHaveClass(
      "fy-matrix-cell-dirty",
      "fy-matrix-cell-dirty-disable",
    );
    expect(pendingDisableCell).toHaveTextContent("待停用");
    expect(
      screen.getByRole("checkbox", {
        name: "周报整理 · Codex（草稿：待停用）",
      }),
    ).toHaveAttribute("aria-checked", "false");
    expect(screen.getByTestId("matrix-live-status")).toHaveTextContent(
      "周报整理 · Codex 已设为草稿：待停用",
    );

    // Toggling a draft cell back restores applied state and accessible name.
    await user.click(
      screen.getByRole("checkbox", {
        name: "代码审查专家 · Claude Code（草稿：待启用）",
      }),
    );
    expect(pendingEnableCell).toHaveAttribute(
      "data-matrix-state",
      "applied-disabled",
    );
    expect(
      screen.getByRole("checkbox", { name: "代码审查专家 · Claude Code" }),
    ).toHaveAttribute("aria-checked", "false");
    expect(screen.getByTestId("matrix-live-status")).toHaveTextContent(
      "代码审查专家 · Claude Code 已撤销草稿",
    );
  });

  it("excludes collapsed targets without explicit installed=true under installed-only filter, keeps counts stable across collapse toggles, and preserves drafts", async () => {
    const user = userEvent.setup();
    const onApplyChanges = vi
      .fn()
      .mockResolvedValue({ applied: 0, failed: [] });
    const mcpTargets: ResourceMatrixTarget[] = [
      { id: "codex", label: "Codex", installed: true },
      { id: "claude", label: "Claude Code", installed: false },
      { id: "gemini", label: "Gemini", collapsed: true, revokeOnly: true },
      { id: "hermes", label: "Hermes", collapsed: true, revokeOnly: true },
    ];
    const mcpItems: ResourceMatrixItem[] = [
      {
        id: "mcp-installed",
        name: "Installed MCP",
        apps: { codex: true, claude: false, gemini: false, hermes: false },
      },
      {
        id: "mcp-legacy-only",
        name: "Legacy Only MCP",
        apps: { codex: false, claude: false, gemini: true, hermes: true },
      },
    ];

    const { rerender } = render(
      <TooltipProvider>
        <ResourceAssignmentMatrix
          kind="MCP"
          items={mcpItems}
          targets={mcpTargets}
          onApplyChanges={onApplyChanges}
        />
      </TooltipProvider>,
    );

    expect(screen.getByRole("button", { name: "已启用 (2)" })).toBeVisible();
    expect(screen.getByRole("button", { name: "未启用 (0)" })).toBeVisible();

    await user.click(screen.getByRole("button", { name: "展开扩展列（2）" }));
    expect(
      screen.getByRole("columnheader", { name: /Gemini/ }),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("columnheader", { name: /Hermes/ }),
    ).toBeInTheDocument();

    // Draft a revoke on a collapsed legacy target, then enable installed-only.
    await user.click(
      screen.getByRole("checkbox", { name: "Legacy Only MCP · Gemini" }),
    );
    expect(screen.getByTestId("matrix-draft-bar")).toHaveTextContent(
      "待变更 1 项",
    );

    await user.click(screen.getByRole("button", { name: "仅看已安装软件" }));
    expect(
      screen.getByRole("columnheader", { name: /Codex/ }),
    ).toBeInTheDocument();
    expect(
      screen.queryByRole("columnheader", { name: /Claude Code/ }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("columnheader", { name: /Gemini/ }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("columnheader", { name: /Hermes/ }),
    ).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "已启用 (1)" })).toBeVisible();
    expect(screen.getByRole("button", { name: "未启用 (1)" })).toBeVisible();
    expect(screen.getByTestId("matrix-draft-bar")).toHaveTextContent(
      "含 1 项当前已筛选隐藏",
    );

    // Collapsing and re-expanding while installed-only is active must not alter counts or drop drafts.
    await user.click(screen.getByRole("button", { name: "收起扩展列（2）" }));
    expect(screen.getByRole("button", { name: "已启用 (1)" })).toBeVisible();
    expect(screen.getByRole("button", { name: "未启用 (1)" })).toBeVisible();
    expect(screen.getByTestId("matrix-draft-bar")).toHaveTextContent(
      "待变更 1 项",
    );

    await user.click(screen.getByRole("button", { name: "展开扩展列（2）" }));
    expect(
      screen.queryByRole("columnheader", { name: /Gemini/ }),
    ).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "已启用 (1)" })).toBeVisible();
    expect(screen.getByRole("button", { name: "未启用 (1)" })).toBeVisible();
    expect(screen.getByTestId("matrix-draft-bar")).toHaveTextContent(
      "含 1 项当前已筛选隐藏",
    );

    // Revealing all drafts disables installed-only and shows the preserved Gemini draft.
    await user.click(screen.getByRole("button", { name: "查看全部草稿" }));
    expect(
      screen.getByRole("checkbox", {
        name: "Legacy Only MCP · Gemini（草稿：待停用）",
      }),
    ).toBeInTheDocument();
    expect(screen.getByTestId("matrix-draft-bar")).not.toHaveTextContent(
      "当前已筛选隐藏",
    );

    // When zero primary targets are installed, expanded collapsed targets with unknown install state must not suppress the empty state.
    await user.click(screen.getByRole("button", { name: "仅看已安装软件" }));
    rerender(
      <TooltipProvider>
        <ResourceAssignmentMatrix
          kind="MCP"
          items={mcpItems}
          targets={mcpTargets.map((target) =>
            target.collapsed ? target : { ...target, installed: false },
          )}
          onApplyChanges={onApplyChanges}
        />
      </TooltipProvider>,
    );
    expect(screen.getByText("未检测到已安装的软件")).toBeInTheDocument();
    expect(screen.queryByRole("table")).not.toBeInTheDocument();
  });

  it("honors explicit installed state on collapsed targets without shifting status counts on collapse toggles", async () => {
    const user = userEvent.setup();
    const onApplyChanges = vi
      .fn()
      .mockResolvedValue({ applied: 0, failed: [] });
    const mixedTargets: ResourceMatrixTarget[] = [
      { id: "codex", label: "Codex", installed: true },
      {
        id: "ext-on",
        label: "Ext Installed",
        installed: true,
        collapsed: true,
      },
      {
        id: "ext-off",
        label: "Ext Missing",
        installed: false,
        collapsed: true,
      },
      { id: "gemini", label: "Gemini", collapsed: true, revokeOnly: true },
    ];
    const mixedItems: ResourceMatrixItem[] = [
      {
        id: "row-ext-on",
        name: "Ext Installed Item",
        apps: { codex: false, "ext-on": true, "ext-off": false, gemini: false },
      },
      {
        id: "row-ext-off",
        name: "Ext Missing Item",
        apps: { codex: false, "ext-on": false, "ext-off": true, gemini: true },
      },
    ];

    const { rerender } = render(
      <TooltipProvider>
        <ResourceAssignmentMatrix
          kind="MCP"
          items={mixedItems}
          targets={mixedTargets}
          onApplyChanges={onApplyChanges}
        />
      </TooltipProvider>,
    );

    await user.click(screen.getByRole("button", { name: "仅看已安装软件" }));
    expect(screen.getByRole("button", { name: "已启用 (1)" })).toBeVisible();
    expect(screen.getByRole("button", { name: "未启用 (1)" })).toBeVisible();
    expect(
      screen.queryByRole("columnheader", { name: /Ext Installed/ }),
    ).not.toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "已启用 (1)" }));
    expect(screen.getByText("Ext Installed Item")).toBeInTheDocument();
    expect(screen.queryByText("Ext Missing Item")).not.toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "展开扩展列（3）" }));
    expect(
      screen.getByRole("columnheader", { name: /Ext Installed/ }),
    ).toBeInTheDocument();
    expect(
      screen.queryByRole("columnheader", { name: /Ext Missing/ }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("columnheader", { name: /Gemini/ }),
    ).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "已启用 (1)" })).toBeVisible();
    expect(screen.getByRole("button", { name: "未启用 (1)" })).toBeVisible();
    expect(screen.getByText("Ext Installed Item")).toBeInTheDocument();
    expect(screen.queryByText("Ext Missing Item")).not.toBeInTheDocument();

    await user.click(
      screen.getByRole("checkbox", {
        name: "Ext Installed Item · Ext Installed",
      }),
    );
    await user.click(screen.getByRole("button", { name: "收起扩展列（3）" }));
    expect(screen.getByRole("button", { name: "已启用 (1)" })).toBeVisible();
    expect(screen.getByRole("button", { name: "未启用 (1)" })).toBeVisible();
    expect(screen.getByTestId("matrix-draft-bar")).toHaveTextContent(
      "含 1 项当前已筛选隐藏",
    );

    // If the only installed target is collapsed, keep installed-only honest instead of claiming none are installed.
    rerender(
      <TooltipProvider>
        <ResourceAssignmentMatrix
          kind="MCP"
          items={mixedItems}
          targets={mixedTargets.map((target) =>
            target.id === "codex" ? { ...target, installed: false } : target,
          )}
          onApplyChanges={onApplyChanges}
        />
      </TooltipProvider>,
    );
    expect(screen.queryByText("未检测到已安装的软件")).not.toBeInTheDocument();
    expect(screen.getByText("已安装软件位于扩展列中")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "查看扩展列" }));
    expect(
      screen.getByRole("columnheader", { name: /Ext Installed/ }),
    ).toBeInTheDocument();
  });

  it("preserves no-install-signal semantics when collapsed targets exist", async () => {
    const user = userEvent.setup();
    const onApplyChanges = vi
      .fn()
      .mockResolvedValue({ applied: 0, failed: [] });
    const noSignalTargets: ResourceMatrixTarget[] = [
      { id: "codex", label: "Codex" },
      { id: "gemini", label: "Gemini", collapsed: true, revokeOnly: true },
    ];
    const noSignalItems: ResourceMatrixItem[] = [
      {
        id: "legacy-only",
        name: "Legacy Only",
        apps: { codex: false, gemini: true },
      },
    ];

    render(
      <TooltipProvider>
        <ResourceAssignmentMatrix
          kind="MCP"
          items={noSignalItems}
          targets={noSignalTargets}
          onApplyChanges={onApplyChanges}
        />
      </TooltipProvider>,
    );

    expect(
      screen.queryByRole("button", { name: "仅看已安装软件" }),
    ).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "已启用 (1)" })).toBeVisible();
    expect(screen.getByRole("button", { name: "未启用 (0)" })).toBeVisible();
    expect(
      screen.queryByRole("columnheader", { name: /Gemini/ }),
    ).not.toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "展开扩展列（1）" }));
    expect(
      screen.getByRole("columnheader", { name: /Gemini/ }),
    ).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "已启用 (1)" })).toBeVisible();
    expect(screen.getByRole("button", { name: "未启用 (0)" })).toBeVisible();
  });
});

it.each([
  { initial: 0, left: 466, direction: 1 },
  { initial: 327, left: 140, direction: -1 },
  { initial: 185, left: 280, direction: 0 },
])(
  "矩阵移焦只在单元格被视口或固定名称列遮挡时横滚（左侧 $left）",
  async ({ initial, left, direction }) => {
    const apply = vi.fn();
    render(
      <TooltipProvider>
        <ResourceAssignmentMatrix
          kind="MCP"
          items={items}
          targets={targets}
          onApplyChanges={apply}
        />
      </TooltipProvider>,
    );
    const field = screen.getByRole("checkbox", {
      name: "代码审查专家 · Claude Code",
    });
    const pane = field.closest<HTMLElement>(".fy-matrix-scroll")!;
    const row = field.closest("tr")!.querySelector("th")!;
    const cell = field.closest("td")!;
    Object.defineProperties(pane, {
      clientWidth: { value: 412 },
      scrollWidth: { value: 739 },
    });
    pane.scrollLeft = initial;
    vi.spyOn(pane, "getBoundingClientRect").mockReturnValue(
      new DOMRect(19, 105, 412, 150),
    );
    vi.spyOn(row, "getBoundingClientRect").mockReturnValue(
      new DOMRect(20, 170, 141, 50),
    );
    vi.spyOn(cell, "getBoundingClientRect").mockReturnValue(
      new DOMRect(left - 31, 170, 80, 50),
    );
    vi.spyOn(field, "getBoundingClientRect").mockReturnValue(
      new DOMRect(left, 182, 18, 18),
    );
    field.focus();
    await new Promise(requestAnimationFrame);
    expect(Math.sign(pane.scrollLeft - initial)).toBe(direction);
    const visibleLeft = left - (pane.scrollLeft - initial);
    expect(visibleLeft).toBeGreaterThanOrEqual(161);
    expect(visibleLeft + 18).toBeLessThanOrEqual(431);
    expect(field).toHaveFocus();
    expect(apply).not.toHaveBeenCalled();
  },
);

it.each([
  { row: "代码审查专家", top: 532, inner: 0, outer: 1 },
  { row: "周报整理", top: 127, inner: -1, outer: 0 },
  { row: "周报整理", top: 247, inner: 1, outer: 0 },
  { row: "周报整理", top: 175, inner: 0, outer: 0 },
])(
  "矩阵缩放后避开固定表头并按需滚动外层（$row，顶部 $top）",
  async ({ row, top, inner, outer }) => {
    const apply = vi.fn();
    render(
      <TooltipProvider>
        <div data-testid="viewport" style={{ overflowY: "auto" }}>
          <ResourceAssignmentMatrix
            kind="MCP"
            items={items}
            targets={targets}
            onApplyChanges={apply}
          />
        </div>
      </TooltipProvider>,
    );
    const field = screen.getByRole("checkbox", {
      name: row + " · Claude Code",
    });
    const pane = field.closest<HTMLElement>(".fy-matrix-scroll")!;
    const viewport = screen.getByTestId("viewport");
    const header = pane.querySelector("thead th")!;
    pane.style.overflowY = "auto";
    let zoomed = false;
    const paneTop = () => (zoomed && outer ? 454 : 105);
    Object.defineProperties(viewport, {
      clientHeight: { value: 224 },
      scrollHeight: { value: 748 },
    });
    Object.defineProperties(pane, {
      clientHeight: { get: () => (zoomed && outer ? 348 : 150) },
      scrollHeight: { value: 348 },
    });
    const initial = outer ? 0 : 90;
    pane.scrollTop = initial;
    vi.spyOn(viewport, "getBoundingClientRect").mockReturnValue(
      new DOMRect(0, 68, 450, 224),
    );
    vi.spyOn(pane, "getBoundingClientRect").mockImplementation(
      () => new DOMRect(19, paneTop(), 412, pane.clientHeight),
    );
    vi.spyOn(header, "getBoundingClientRect").mockImplementation(
      () => new DOMRect(20, paneTop(), 141, 50),
    );
    vi.spyOn(field, "getBoundingClientRect").mockImplementation(
      () =>
        new DOMRect(
          200,
          (zoomed ? top : 182) - pane.scrollTop + initial - viewport.scrollTop,
          18,
          18,
        ),
    );
    field.focus();
    await new Promise(requestAnimationFrame);
    expect([pane.scrollTop, viewport.scrollTop]).toEqual([initial, 0]);
    zoomed = true;
    window.dispatchEvent(new Event("resize"));
    await new Promise(requestAnimationFrame);
    expect(Math.sign(pane.scrollTop - initial)).toBe(inner);
    expect(Math.sign(viewport.scrollTop)).toBe(outer);
    const box = field.getBoundingClientRect();
    expect(box.top).toBeGreaterThanOrEqual(
      Math.max(68, paneTop() + 50 - viewport.scrollTop),
    );
    expect(box.bottom).toBeLessThanOrEqual(
      Math.min(292, paneTop() + pane.clientHeight - viewport.scrollTop),
    );
    expect(field).toHaveFocus();
    expect(apply).not.toHaveBeenCalled();
  },
);

it("guards against same-frame synchronous double-clicks via applyingRef and supports 2D arrow-key grid navigation", async () => {
  const user = userEvent.setup();
  let resolveApply!: (value: { applied: number; failed: [] }) => void;
  const onApplyChanges = vi.fn(
    () =>
      new Promise<{ applied: number; failed: [] }>((resolve) => {
        resolveApply = resolve;
      }),
  );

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

  // Verify named scroll region and 2D arrow-key focus movement across cells
  expect(
    screen.getByRole("region", { name: "Skills 分配表格" }),
  ).toBeInTheDocument();
  const topLeft = screen.getByRole("checkbox", {
    name: "代码审查专家 · Codex",
  });
  const topMid = screen.getByRole("checkbox", {
    name: "代码审查专家 · Claude Code",
  });
  const bottomMid = screen.getByRole("checkbox", {
    name: "周报整理 · Claude Code",
  });
  topLeft.focus();
  fireEvent.keyDown(topLeft, { key: "ArrowRight" });
  expect(topMid).toHaveFocus();
  fireEvent.keyDown(topMid, { key: "ArrowDown" });
  expect(bottomMid).toHaveFocus();
  fireEvent.keyDown(bottomMid, { key: "ArrowUp" });
  expect(topMid).toHaveFocus();

  await user.click(topMid);
  await user.click(screen.getByRole("button", { name: "应用更改 (1)" }));

  const confirmBtn = screen.getByRole("button", { name: "确认应用 (1)" });
  // Fire two synchronous clicks in the exact same frame before React state re-renders
  fireEvent.click(confirmBtn);
  fireEvent.click(confirmBtn);

  expect(onApplyChanges).toHaveBeenCalledTimes(1);

  await act(async () => {
    resolveApply({ applied: 1, failed: [] });
  });
  expect(
    await screen.findByText("已完成 1 项 Skills 分配变更。"),
  ).toBeVisible();
});

it("uses roving tabIndex across grid cells (including readonly pills), supports Tab/Shift+Tab entry/exit, and repairs active cell on filtering", async () => {
  const user = userEvent.setup();
  const rovingItems: ResourceMatrixItem[] = [
    {
      id: "skill-review",
      name: "代码审查专家",
      apps: { codex: true, claude: false, opencode: true },
      readOnlyTargets: ["opencode"],
    },
    {
      id: "skill-weekly",
      name: "周报整理",
      apps: { codex: false, claude: true, opencode: false },
    },
  ];

  const { container } = render(
    <TooltipProvider>
      <button type="button">前置按钮</button>
      <ResourceAssignmentMatrix
        kind="Skills"
        items={rovingItems}
        targets={targets}
        onApplyChanges={vi.fn(async () => ({ applied: 0, failed: [] }))}
      />
      <button type="button">后置按钮</button>
    </TooltipProvider>,
  );

  const cellControls = () =>
    Array.from(
      container.querySelectorAll<HTMLElement>(
        "tbody td [data-matrix-cell-key]",
      ),
    );

  // Exactly one grid cell has tabIndex=0 initially; all others (including readonly pill) have -1
  expect(cellControls().filter((el) => el.tabIndex === 0)).toHaveLength(1);
  const topLeft = screen.getByRole("checkbox", {
    name: "代码审查专家 · Codex",
  });
  const topRightReadonly = screen.getByLabelText(
    "代码审查专家 在 OpenCode 为只读链接",
  );
  const bottomLeft = screen.getByRole("checkbox", {
    name: "周报整理 · Codex",
  });
  expect(topLeft).toHaveAttribute("tabindex", "0");
  expect(topRightReadonly).toHaveAttribute("tabindex", "-1");
  expect(bottomLeft).toHaveAttribute("tabindex", "-1");

  // ArrowRight twice moves active cell onto the readonly pill and updates roving tabIndex
  topLeft.focus();
  fireEvent.keyDown(topLeft, { key: "ArrowRight" });
  fireEvent.keyDown(document.activeElement!, { key: "ArrowRight" });
  expect(topRightReadonly).toHaveFocus();
  expect(topRightReadonly).toHaveAttribute("tabindex", "0");
  expect(topLeft).toHaveAttribute("tabindex", "-1");
  expect(cellControls().filter((el) => el.tabIndex === 0)).toHaveLength(1);

  // Tab exits the matrix grid directly to the trailing button (not stepping through other cells)
  const afterBtn = screen.getByRole("button", { name: "后置按钮" });
  await user.tab();
  expect(afterBtn).toHaveFocus();

  // Shift+Tab re-enters directly at the remembered active cell
  await user.tab({ shift: true });
  expect(topRightReadonly).toHaveFocus();

  // Filtering out the active row repairs tabIndex=0 onto the first remaining visible cell
  await user.type(screen.getByLabelText("筛选 Skills"), "周报整理");
  const visibleControls = cellControls();
  expect(visibleControls.filter((el) => el.tabIndex === 0)).toHaveLength(1);
  expect(
    screen.getByRole("checkbox", { name: "周报整理 · Codex" }),
  ).toHaveAttribute("tabindex", "0");
});

it("treats the entire matrix table as a single roving Tab stop when onSelectItem row detail buttons are rendered", async () => {
  const user = userEvent.setup();
  const onSelectItem = vi.fn();

  const { container } = render(
    <TooltipProvider>
      <button type="button">前置按钮</button>
      <ResourceAssignmentMatrix
        kind="Skills"
        items={items}
        targets={targets}
        onSelectItem={onSelectItem}
        onApplyChanges={vi.fn(async () => ({ applied: 0, failed: [] }))}
      />
      <button type="button">后置按钮</button>
    </TooltipProvider>,
  );

  const gridControls = () =>
    Array.from(
      container.querySelectorAll<HTMLElement>("tbody [data-matrix-cell-key]"),
    );

  // Only ONE control across row headers + data cells has tabIndex=0 initially
  expect(gridControls().filter((el) => el.tabIndex === 0)).toHaveLength(1);
  const row0Link = screen.getByRole("button", { name: "代码审查专家" });
  const row1Link = screen.getByRole("button", { name: "周报整理" });
  const row0Codex = screen.getByRole("checkbox", {
    name: "代码审查专家 · Codex",
  });
  expect(row0Link).toHaveAttribute("tabindex", "0");
  expect(row1Link).toHaveAttribute("tabindex", "-1");
  expect(row0Codex).toHaveAttribute("tabindex", "-1");

  // ArrowRight moves from row-header detail button onto first data cell; Tab exits the entire table (skipping row1Link)
  row0Link.focus();
  fireEvent.keyDown(row0Link, { key: "ArrowRight" });
  expect(row0Codex).toHaveFocus();
  expect(row0Codex).toHaveAttribute("tabindex", "0");
  expect(row0Link).toHaveAttribute("tabindex", "-1");

  const afterBtn = screen.getByRole("button", { name: "后置按钮" });
  await user.tab();
  expect(afterBtn).toHaveFocus();

  // Shift+Tab returns directly to the remembered active cell
  await user.tab({ shift: true });
  expect(row0Codex).toHaveFocus();

  // ArrowLeft back to row0Link, ArrowDown to row1Link, Enter activates onSelectItem
  fireEvent.keyDown(row0Codex, { key: "ArrowLeft" });
  expect(row0Link).toHaveFocus();
  fireEvent.keyDown(row0Link, { key: "ArrowDown" });
  expect(row1Link).toHaveFocus();
  expect(row1Link).toHaveAttribute("tabindex", "0");
  await user.keyboard("{Enter}");
  expect(onSelectItem).toHaveBeenCalledWith("skill-full");
});
