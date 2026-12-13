import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { resetBulkAssignmentPendingLocks } from "@/shared/features/bulk-assignment";
import { mockReadiness } from "../mcp/assignmentReadiness";
import { assignmentReceipt } from "./assignmentReceipt";

import { AgentSkillsSection } from "@/pages/agents/AgentAssignmentSections";
import { PRODUCT_DIRECTORY } from "@/shared/features/directory";
import { FeatureProvider } from "@/shared/features/provider";
import type { InstalledSkill } from "@/shared/features/types";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";

const codexEntry = PRODUCT_DIRECTORY.find(
  (entry) => entry.agentId === "codex",
)!;

function makeSkill(enabled = false): InstalledSkill {
  return {
    id: "skill-test",
    name: "Test Skill",
    description: "A test skill for assignment",
    directory: "test-skill",
    apps: {
      qoderwork: false,
      "trae-work": false,
      workbuddy: false,
      grokbuild: false,
      codex: enabled,
      claude: false,
      opencode: false,
    },
    installedAt: 1000,
    updatedAt: 1000,
  };
}

afterEach(() => {
  cleanup();
  resetBulkAssignmentPendingLocks();
});

describe("AgentSkillsSection error reporting and recovery state", () => {
  it.each([
    "mutation error",
    "plain rejection",
    "read failure",
    "mismatch",
    "still pending",
  ])(
    "keeps %s locked pending verification and omits private backend details",
    async (failure) => {
      const user = userEvent.setup();
      const ports = createBrowserFeaturePorts();
      mockReadiness(ports, { codex: "installed" });
      let submitted = false;
      ports.skills.getInstalled = vi.fn(async () => {
        if (submitted && failure === "read failure")
          throw new Error("readback network timeout");
        return [makeSkill(false)];
      });
      const assign = vi.fn<typeof ports.changeSnapshots.assign>(
        async (_, args) => {
          submitted = true;
          if (failure === "mutation error")
            throw new Error("backend mutation rejected");
          if (failure === "plain rejection") throw "权限不足";
          return assignmentReceipt(args);
        },
      );
      ports.changeSnapshots.assign = assign;
      ports.changeSnapshots.lookupAssignment = vi.fn<
        typeof ports.changeSnapshots.lookupAssignment
      >(async (operationId) => {
        if (failure !== "still pending") throw new Error("PRIVATE-SENTINEL");
        return {
          operationId,
          snapshotId: null,
          submittedCount: 1,
          confirmedNetChangedCount: 0,
          pendingVerificationCount: 1,
          conflictCount: 0,
          failedCount: 0,
          items: [{ id: "skill-test", status: "pending_verification" }],
        };
      });
      const queryClient = new QueryClient({
        defaultOptions: { queries: { retry: false } },
      });
      render(
        <QueryClientProvider client={queryClient}>
          <FeatureProvider ports={ports}>
            <AgentSkillsSection entry={codexEntry} onOpenManagement={vi.fn()} />
          </FeatureProvider>
        </QueryClientProvider>,
      );
      const toggle = await screen.findByRole("switch", {
        name: "在 Codex 中使用 Test Skill",
      });
      await user.click(toggle);
      expect(
        await screen.findByText(
          "无法确认 Skill 设置是否已更新。请先核对分配结果。",
        ),
      ).toBeVisible();
      expect(
        screen.queryByText("正在保存 Skill 设置…"),
      ).not.toBeInTheDocument();
      expect(document.body).not.toHaveTextContent(
        /backend mutation rejected|权限不足|readback network timeout/,
      );
      expect(toggle).toBeDisabled();
      expect(toggle).not.toBeChecked();
      await user.click(toggle);
      await user.click(await screen.findByRole("button", { name: "刷新核对" }));
      await waitFor(() =>
        expect(screen.getByRole("button", { name: "刷新核对" })).toBeEnabled(),
      );
      expect(assign).toHaveBeenCalledTimes(1);
      expect(ports.changeSnapshots.lookupAssignment).toHaveBeenCalledTimes(1);
      expect(
        screen.getByText(
          failure === "still pending"
            ? "结果还没确认，请稍后再点「刷新核对」。"
            : "这次没能查到结果，请稍后再点「刷新核对」。",
        ),
      ).toBeVisible();
      expect(toggle).toBeDisabled();
      expect(document.body.textContent?.match(/锁定/g)).toHaveLength(1);
      expect(document.body).not.toHaveTextContent(
        /只读核对|严禁自动重试|提交状态/,
      );
      expect(document.body).toHaveTextContent(/锁定.*不会重复/);
      expect(document.body).not.toHaveTextContent("PRIVATE-SENTINEL");
      expect(document.body).not.toHaveTextContent(
        /已在 Codex 中启用此 Skill|backend mutation rejected|权限不足|readback network timeout/,
      );
    },
  );
});

it.each(["切换分区后重进", "另一个 Skill 启用成功后"])(
  "%s，核对结果显示本项冲突，不显示其他项的旧成功",
  async (route) => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { codex: "installed" });
    const other = { ...makeSkill(), id: "other", name: "Other" };
    ports.skills.getInstalled = vi.fn(async () => [
      makeSkill(),
      structuredClone(other),
    ]);
    const assign = vi.fn<typeof ports.changeSnapshots.assign>(
      async (_, args) => {
        if (args.ids.includes("skill-test"))
          throw new Error("PRIVATE-SENTINEL");
        other.apps.codex = true;
        return assignmentReceipt(args);
      },
    );
    ports.changeSnapshots.assign = assign;
    ports.changeSnapshots.pendingAssignments = vi.fn(async () => []);
    ports.changeSnapshots.acknowledgeAssignment = vi.fn(async () => null);
    ports.changeSnapshots.lookupAssignment = vi.fn(
      async (operationId: string) => ({
        operationId,
        snapshotId: null,
        submittedCount: 1,
        confirmedNetChangedCount: 0,
        pendingVerificationCount: 0,
        conflictCount: 1,
        failedCount: 0,
        items: [{ id: "skill-test", status: "conflict" as const }],
      }),
    );
    const mount = () =>
      render(
        <FeatureProvider ports={ports}>
          <AgentSkillsSection entry={codexEntry} onOpenManagement={vi.fn()} />
        </FeatureProvider>,
      );
    const view = mount();
    await user.click(
      await screen.findByRole("switch", { name: "在 Codex 中使用 Test Skill" }),
    );
    const verify = () => screen.getByRole("button", { name: "刷新核对" });
    await waitFor(() => expect(verify()).toBeEnabled());
    if (route === "切换分区后重进") {
      view.unmount();
      mount();
    } else {
      const otherSwitch = screen.getByRole("switch", {
        name: "在 Codex 中使用 Other",
      });
      await user.click(otherSwitch);
      await waitFor(() => expect(otherSwitch).toBeChecked());
    }
    await waitFor(() => expect(verify()).toBeEnabled());
    await user.click(verify());
    await waitFor(() =>
      expect(
        screen.queryByRole("button", { name: "刷新核对" }),
      ).not.toBeInTheDocument(),
    );
    expect(ports.changeSnapshots.lookupAssignment).toHaveBeenCalledTimes(1);
    expect(assign).toHaveBeenCalledTimes(route === "切换分区后重进" ? 1 : 2);
    expect(document.body).not.toHaveTextContent("已在 Codex 中启用此 Skill");
    expect(screen.getByText(/核对完成.*配置已变化/)).toBeVisible();
  },
);
