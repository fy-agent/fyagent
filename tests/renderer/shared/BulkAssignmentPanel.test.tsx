import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { MCP_TARGETS } from "@/shared/features/types";
import { BulkAssignmentPanel } from "@/shared/ui/BulkAssignmentPanel";
import type { DialogOriginRef } from "@/shared/ui/dialogOrigin";

describe("BulkAssignmentPanel", () => {
  it("keeps the closed target order and forwards one exact action and source", async () => {
    const user = userEvent.setup();
    const onToggle = vi.fn();
    const origin: DialogOriginRef = { current: null };
    const { container, rerender } = render(
      <BulkAssignmentPanel
        targets={MCP_TARGETS}
        onToggle={onToggle}
        dialogOriginRef={origin}
      />,
    );
    expect(
      [...container.querySelectorAll(".fy-feature-bulk-label")].map(
        (node) => node.textContent,
      ),
    ).toEqual(MCP_TARGETS.map((target) => target.label));
    expect(screen.getAllByRole("button")).toHaveLength(14);
    const row = screen
      .getByText("WorkBuddy")
      .closest(".fy-feature-bulk-row") as HTMLElement;
    const enable = within(row).getByRole("button", { name: "全开" });
    await user.click(enable);
    expect(onToggle).toHaveBeenCalledExactlyOnceWith("workbuddy", true);
    expect(origin.current).toBe(enable);
    await user.click(within(row).getByRole("button", { name: "全关" }));
    expect(onToggle).toHaveBeenLastCalledWith("workbuddy", false);
    rerender(
      <BulkAssignmentPanel
        targets={MCP_TARGETS}
        onToggle={onToggle}
        disabled
        dialogOriginRef={origin}
      />,
    );
    for (const button of screen.getAllByRole("button"))
      expect(button).toBeDisabled();
    await user.click(enable);
    expect(onToggle).toHaveBeenCalledTimes(2);
  });

  it("places installed targets before unknown ones, disables unknown targets, and keeps uninstalled collapsed", async () => {
    const user = userEvent.setup();
    const onToggle = vi.fn();
    const { container } = render(
      <BulkAssignmentPanel
        targets={[
          { id: "qoderwork", label: "QoderWork" },
          { id: "codex", label: "Codex", installed: true },
          { id: "claude", label: "Claude Code", installed: false },
        ]}
        onToggle={onToggle}
      />,
    );

    expect(
      [...container.querySelectorAll(".fy-feature-bulk-label")].map(
        (node) => node.textContent,
      ),
    ).toEqual(["Codex", "QoderWork"]);

    const unknownRow = screen
      .getByText("QoderWork")
      .closest(".fy-feature-bulk-row") as HTMLElement;
    expect(within(unknownRow).getByText("安装状态未知")).toBeVisible();
    expect(
      within(unknownRow).getByRole("button", { name: "全开" }),
    ).toBeDisabled();
    expect(
      within(unknownRow).getByRole("button", { name: "全关" }),
    ).toBeDisabled();

    const installedRow = screen
      .getByText("Codex")
      .closest(".fy-feature-bulk-row") as HTMLElement;
    await user.click(
      within(installedRow).getByRole("button", { name: "全开" }),
    );
    expect(onToggle).toHaveBeenCalledExactlyOnceWith("codex", true);

    expect(screen.queryByText("Claude Code")).not.toBeInTheDocument();
    await user.click(
      screen.getByRole("button", { name: /展开未安装软件（1 个/ }),
    );
    expect(screen.getByText("Claude Code")).toBeVisible();
    expect(screen.getByText("未安装（仅预配置）")).toBeVisible();
  });

  it("merges duplicate target entries conservatively without enabling conflicting install states", async () => {
    const user = userEvent.setup();
    const onToggle = vi.fn();
    render(
      <BulkAssignmentPanel
        targets={[
          { id: "codex", label: "Codex", installed: true },
          { id: "codex", label: "Codex", installed: false, readOnly: true },
          { id: "claude", label: "Claude Code", installed: true },
        ]}
        onToggle={onToggle}
      />,
    );

    const codexRow = screen
      .getByText("Codex")
      .closest(".fy-feature-bulk-row") as HTMLElement;
    expect(within(codexRow).getByText("只读（不可写）")).toBeVisible();
    expect(within(codexRow).getByText("安装状态未知")).toBeVisible();
    expect(
      within(codexRow).getByRole("button", { name: "全开" }),
    ).toBeDisabled();
    await user.click(within(codexRow).getByRole("button", { name: "全开" }));
    expect(onToggle).not.toHaveBeenCalled();
  });
});
