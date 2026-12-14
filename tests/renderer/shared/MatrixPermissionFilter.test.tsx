import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import {
  ResourceAssignmentMatrix,
  type ResourceMatrixApplyOutcome,
  type ResourceMatrixChange,
  type ResourceMatrixItem,
  type ResourceMatrixTarget,
} from "../../../src/shared/features/controls/ResourceAssignmentMatrix";
import { TooltipProvider } from "../../../src/shared/ui/primitives";

type PermissionMatrixItem = ResourceMatrixItem & {
  readonly permissionPreset?: "write" | "read" | "unknown";
  readonly auditDrift?: "changed" | "current" | "unknown";
};

const targets: readonly ResourceMatrixTarget[] = [
  { id: "codex", label: "Codex", installed: true },
  { id: "claude", label: "Claude", installed: true },
];

const mcpItems: readonly PermissionMatrixItem[] = [
  {
    id: "w-cur",
    name: "GitHub 写入",
    apps: { codex: true, claude: false },
    permissionPreset: "write",
    auditDrift: "current",
  },
  {
    id: "w-chg",
    name: "Shell 执行",
    apps: { codex: false, claude: false },
    permissionPreset: "write",
    auditDrift: "changed",
  },
  {
    id: "r-cur",
    name: "文档只读",
    apps: { codex: true, claude: true },
    permissionPreset: "read",
    auditDrift: "current",
  },
  {
    id: "u-exp",
    name: "桥接器",
    identity: "b-v1",
    apps: { codex: true, claude: false },
    permissionPreset: "unknown",
    auditDrift: "unknown",
  },
  {
    id: "u-omit",
    name: "未标注项",
    apps: { codex: false, claude: false },
  },
];

const noopApply = (): Promise<ResourceMatrixApplyOutcome> =>
  Promise.resolve({ applied: 0, failed: [] });

const matrixView = (
  kind: "Skills" | "MCP",
  items: readonly PermissionMatrixItem[] = mcpItems,
  onApplyChanges: (
    changes: readonly ResourceMatrixChange[],
  ) => Promise<ResourceMatrixApplyOutcome> = noopApply,
) => (
  <TooltipProvider>
    <ResourceAssignmentMatrix
      kind={kind}
      items={items}
      targets={targets}
      onApplyChanges={onApplyChanges}
    />
  </TooltipProvider>
);

const rowNames = () =>
  screen.queryAllByRole("rowheader").map((cell) => cell.textContent);

async function selectFilter(
  user: ReturnType<typeof userEvent.setup>,
  name: string,
) {
  const select = screen.getByRole("combobox", { name: "权限与变化" });
  await user.selectOptions(
    select,
    within(select).getByRole("option", { name }),
  );
  return select;
}

describe("ResourceAssignmentMatrix MCP permission and drift filter", () => {
  it("exposes a keyboard-accessible native select only on MCP and filters presets, changed, and unknown defaults", async () => {
    const user = userEvent.setup();
    const { rerender } = render(matrixView("Skills"));
    expect(
      screen.queryByRole("combobox", { name: "权限与变化" }),
    ).not.toBeInTheDocument();

    rerender(matrixView("MCP"));
    const filter = screen.getByRole("combobox", { name: "权限与变化" });
    expect(filter.tagName).toBe("SELECT");
    expect(filter).toHaveDisplayValue("全部权限与变化");
    expect(
      within(filter)
        .getAllByRole("option")
        .map((option) => option.textContent),
    ).toEqual([
      "全部权限与变化",
      "可写或外发预设",
      "只读预设",
      "权限未知",
      "已变化",
      "变化待核对",
    ]);

    for (let step = 0; step < 12 && document.activeElement !== filter; step++) {
      await user.tab();
    }
    expect(filter).toHaveFocus();
    for (const [label, expected] of [
      ["可写或外发预设", ["GitHub 写入", "Shell 执行"]],
      ["只读预设", ["文档只读"]],
      ["权限未知", ["桥接器", "未标注项"]],
      ["已变化", ["Shell 执行"]],
      ["变化待核对", ["桥接器", "未标注项"]],
    ] as const) {
      await selectFilter(user, label);
      expect(rowNames()).toEqual(expected);
    }
  });

  it("promotes draft identity drift and failed drifted details into 已变化 and excludes them from 变化待核对", async () => {
    const user = userEvent.setup();
    const unknownItems = mcpItems.slice(3);
    const driftedItems = unknownItems.map((item) =>
      item.id === "u-exp" ? { ...item, identity: "b-v2" } : item,
    );
    const onApply = vi.fn().mockResolvedValue({
      applied: 0,
      failed: [{ itemId: "u-omit", targetId: "codex", drifted: true }],
    });

    const { rerender } = render(matrixView("MCP", unknownItems, onApply));
    const filter = await selectFilter(user, "已变化");
    expect(rowNames()).toEqual([]);
    await user.click(screen.getByRole("button", { name: "重置筛选" }));
    expect(filter).toHaveDisplayValue("全部权限与变化");

    await user.click(screen.getByRole("checkbox", { name: "桥接器 · Claude" }));
    rerender(matrixView("MCP", driftedItems, onApply));
    await selectFilter(user, "变化待核对");
    expect(rowNames()).toEqual(["未标注项"]);
    await selectFilter(user, "已变化");
    expect(rowNames()).toEqual(["桥接器"]);
    await user.click(screen.getByRole("button", { name: "放弃更改" }));
    await selectFilter(user, "变化待核对");
    expect(rowNames()).toEqual(["桥接器", "未标注项"]);

    await user.click(
      screen.getByRole("checkbox", { name: "未标注项 · Codex" }),
    );
    await user.click(screen.getByRole("button", { name: "应用更改 (1)" }));
    await user.click(screen.getByRole("button", { name: "确认应用 (1)" }));
    await waitFor(() => expect(rowNames()).toEqual(["桥接器"]));
    await selectFilter(user, "已变化");
    expect(rowNames()).toEqual(["未标注项"]);
  });

  it("intersects with search and status filters, resets cleanly, and guards hidden drafts until revealed", async () => {
    const user = userEvent.setup();
    const onApply = vi.fn().mockResolvedValue({ applied: 1, failed: [] });

    render(matrixView("MCP", mcpItems, onApply));
    const filter = await selectFilter(user, "可写或外发预设");
    await user.click(screen.getByRole("button", { name: /^已启用 \(/ }));
    expect(rowNames()).toEqual(["GitHub 写入"]);
    await user.click(screen.getByRole("button", { name: /^全部 \(/ }));
    const searchbox = screen.getByRole("searchbox", { name: "筛选 MCP" });
    await user.type(searchbox, "Shell");
    expect(rowNames()).toEqual(["Shell 执行"]);
    await user.clear(searchbox);
    await user.type(searchbox, "只读");
    expect(rowNames()).toEqual([]);
    await user.click(screen.getByRole("button", { name: "重置筛选" }));
    expect(filter).toHaveDisplayValue("全部权限与变化");
    expect(searchbox).toHaveValue("");
    expect(rowNames()).toHaveLength(5);

    await user.click(
      screen.getByRole("checkbox", { name: "GitHub 写入 · Claude" }),
    );
    await user.click(
      screen.getByRole("checkbox", { name: "文档只读 · Codex" }),
    );
    await selectFilter(user, "只读预设");
    expect(screen.getByTestId("matrix-draft-bar")).toHaveTextContent(
      "含 1 项当前已筛选隐藏",
    );

    await user.click(screen.getByRole("button", { name: "应用更改 (2)" }));
    expect(
      screen.getByRole("button", { name: "确认应用全部 (2)" }),
    ).toBeDisabled();
    await user.click(
      screen.getByRole("button", { name: "仅应用当前可见 (1)" }),
    );
    await waitFor(() =>
      expect(onApply.mock.calls[0]?.[0]).toMatchObject([
        { itemId: "r-cur", targetId: "codex", enabled: false },
      ]),
    );

    await user.click(screen.getByRole("button", { name: "应用更改 (1)" }));
    expect(screen.getByRole("button", { name: "确认应用 (1)" })).toBeDisabled();
    await user.click(screen.getByRole("button", { name: "查看全部草稿" }));
    expect(filter).toHaveDisplayValue("全部权限与变化");
    expect(rowNames()).toEqual(["GitHub 写入"]);
    expect(screen.getByTestId("matrix-draft-bar")).not.toHaveTextContent(
      "当前已筛选隐藏",
    );
  });

  it("discloses MCP permission and drift boundaries inline via unique aria-describedby without resetting or unguarding drafts", async () => {
    const permissionBoundaryNote =
      "预设只供核对。其他软件实际可读写的内容，请到对应软件查看。";
    const driftBoundaryNote =
      "这里只显示上次检查的结果。需要更新时，请在服务详情中重新检查。";
    const user = userEvent.setup();

    const { rerender, unmount } = render(matrixView("Skills"));
    expect(screen.queryByText(permissionBoundaryNote)).not.toBeInTheDocument();
    expect(screen.queryByText(driftBoundaryNote)).not.toBeInTheDocument();

    rerender(matrixView("MCP"));
    const filter = screen.getByRole("combobox", { name: "权限与变化" });
    expect(filter).not.toHaveAttribute("aria-describedby");
    expect(screen.queryByText(permissionBoundaryNote)).not.toBeInTheDocument();
    expect(screen.queryByText(driftBoundaryNote)).not.toBeInTheDocument();

    await user.click(
      screen.getByRole("checkbox", { name: "GitHub 写入 · Claude" }),
    );
    await user.click(
      screen.getByRole("checkbox", { name: "文档只读 · Codex" }),
    );

    for (const label of ["可写或外发预设", "只读预设", "权限未知"] as const) {
      await selectFilter(user, label);
      const note = screen.getByText(permissionBoundaryNote);
      expect(note).toBeVisible();
      expect(note.id).toBeTruthy();
      expect(filter).toHaveAttribute("aria-describedby", note.id);
      expect(filter).toHaveAccessibleDescription(permissionBoundaryNote);
      expect(screen.queryByText(driftBoundaryNote)).not.toBeInTheDocument();
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    }

    for (const label of ["已变化", "变化待核对"] as const) {
      await selectFilter(user, label);
      const note = screen.getByText(driftBoundaryNote);
      expect(note).toBeVisible();
      expect(note.id).toBeTruthy();
      expect(filter).toHaveAttribute("aria-describedby", note.id);
      expect(filter).toHaveAccessibleDescription(driftBoundaryNote);
      expect(
        screen.queryByText(permissionBoundaryNote),
      ).not.toBeInTheDocument();
    }

    await selectFilter(user, "只读预设");
    expect(screen.getByTestId("matrix-draft-bar")).toHaveTextContent(
      "待变更 2 项",
    );
    expect(screen.getByTestId("matrix-draft-bar")).toHaveTextContent(
      "含 1 项当前已筛选隐藏",
    );
    await user.click(screen.getByRole("button", { name: "应用更改 (2)" }));
    expect(
      screen.getByRole("button", { name: "确认应用全部 (2)" }),
    ).toBeDisabled();

    await selectFilter(user, "全部权限与变化");
    expect(filter).not.toHaveAttribute("aria-describedby");
    expect(screen.queryByText(permissionBoundaryNote)).not.toBeInTheDocument();
    expect(screen.queryByText(driftBoundaryNote)).not.toBeInTheDocument();
    expect(screen.getByTestId("matrix-draft-bar")).toHaveTextContent(
      "待变更 2 项",
    );

    await selectFilter(user, "已变化");
    expect(screen.getByText(driftBoundaryNote)).toBeVisible();
    const searchbox = screen.getByRole("searchbox", { name: "筛选 MCP" });
    await user.type(searchbox, "文档只读");
    expect(rowNames()).toEqual([]);
    expect(screen.getByText(driftBoundaryNote)).toBeVisible();
    expect(filter).toHaveAccessibleDescription(driftBoundaryNote);
    await user.click(screen.getByRole("button", { name: "重置筛选" }));
    expect(filter).toHaveDisplayValue("全部权限与变化");
    expect(filter).not.toHaveAttribute("aria-describedby");
    expect(screen.queryByText(driftBoundaryNote)).not.toBeInTheDocument();

    await selectFilter(user, "已变化");
    expect(screen.getByText(driftBoundaryNote)).toBeVisible();
    await user.click(screen.getByRole("button", { name: "查看全部草稿" }));
    expect(filter).toHaveDisplayValue("全部权限与变化");
    expect(filter).not.toHaveAttribute("aria-describedby");
    expect(screen.queryByText(driftBoundaryNote)).not.toBeInTheDocument();
    expect(screen.getByTestId("matrix-draft-bar")).toHaveTextContent(
      "待变更 2 项",
    );

    await selectFilter(user, "可写或外发预设");
    expect(screen.getByText(permissionBoundaryNote)).toBeVisible();
    rerender(matrixView("Skills"));
    expect(screen.queryByText(permissionBoundaryNote)).not.toBeInTheDocument();
    expect(screen.queryByText(driftBoundaryNote)).not.toBeInTheDocument();
    unmount();

    render(
      <TooltipProvider>
        <ResourceAssignmentMatrix
          kind="MCP"
          items={mcpItems}
          targets={targets}
          onApplyChanges={noopApply}
        />
        <ResourceAssignmentMatrix
          kind="MCP"
          items={mcpItems}
          targets={targets}
          onApplyChanges={noopApply}
        />
      </TooltipProvider>,
    );
    const [firstFilter, secondFilter] = screen.getAllByRole("combobox", {
      name: "权限与变化",
    });
    await user.selectOptions(
      firstFilter,
      within(firstFilter).getByRole("option", { name: "可写或外发预设" }),
    );
    await user.selectOptions(
      secondFilter,
      within(secondFilter).getByRole("option", { name: "已变化" }),
    );

    const firstDescribedBy = firstFilter.getAttribute("aria-describedby");
    const secondDescribedBy = secondFilter.getAttribute("aria-describedby");
    expect(firstDescribedBy).toBeTruthy();
    expect(secondDescribedBy).toBeTruthy();
    expect(firstDescribedBy).not.toBe(secondDescribedBy);
    expect(firstFilter).toHaveAccessibleDescription(permissionBoundaryNote);
    expect(secondFilter).toHaveAccessibleDescription(driftBoundaryNote);
  });
});
