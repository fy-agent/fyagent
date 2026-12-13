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
  it.each(["mutation error", "plain rejection", "read failure", "mismatch"])(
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
      expect(document.body).not.toHaveTextContent(
        /已在 Codex 中启用此 Skill|backend mutation rejected|权限不足|readback network timeout/,
      );
    },
  );
});
