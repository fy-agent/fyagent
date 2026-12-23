import {
  cleanup,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import { SkillsPage } from "@/pages/skills/Page";
import { invalidations } from "@/pages/skills/skillsShared";
import {
  resetBulkAssignmentPendingLocks,
  type BatchAssignmentMutationArgs,
  type BatchAssignmentMutationResponse,
} from "@/shared/features/bulk-assignment";
import { resetUndoToastStore } from "@/shared/features/change-snapshots-ui/undoToastStore";
import { FeatureProvider } from "@/shared/features/provider";
import {
  createAssignments,
  SKILLHUB_MARKET_OWNER,
  type InstalledSkill,
} from "@/shared/features/types";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { mockReadiness } from "../mcp/assignmentReadiness";

afterEach(() => {
  cleanup();
  resetUndoToastStore();
  resetBulkAssignmentPendingLocks();
});

function skillFixture(
  id: string,
  name: string,
  overrides: Partial<InstalledSkill> = {},
): InstalledSkill {
  return {
    id,
    name,
    directory: id,
    contentHash: `hash-${id}`,
    sourceRevision: "a".repeat(64),
    apps: createAssignments(["claude"]),
    installedAt: 1_700_000_000,
    updatedAt: 1_700_000_100,
    readOnly: false,
    readOnlyTargets: [],
    ...overrides,
  };
}

describe("Skills management after marketplace removal", () => {
  it("removes discovery tabs, empty-state market guidance, and discovery requests/invalidations", async () => {
    const ports = createBrowserFeaturePorts();
    ports.skills.getInstalled = vi.fn(async () => []);

    for (const endpoint of [
      "getCuratedScenes",
      "previewDiscoverableSkill",
      "searchSkillsSh",
      "searchSkillHub",
      "installSkillHub",
      "discoverPage",
      "install",
    ]) {
      expect(ports.skills).not.toHaveProperty(endpoint);
    }
    expect(invalidations).not.toContainEqual([
      "fyagent",
      "skills",
      "discovery",
    ]);

    render(
      <FeatureProvider ports={ports}>
        <SkillsPage />
      </FeatureProvider>,
    );

    expect(
      await screen.findByRole("heading", { name: "还没有安装 Skill" }),
    ).toBeVisible();
    expect(screen.getByRole("heading", { name: "Skills 管理" })).toBeVisible();
    expect(
      screen.getByText("可从本地应用导入已有 Skill，或从 ZIP 安装。"),
    ).toBeVisible();
    expect(
      screen.getByRole("button", { name: "导入本地 Skill" }),
    ).toBeEnabled();
    expect(screen.getByRole("button", { name: "从 ZIP 安装" })).toBeEnabled();
    expect(screen.getByRole("button", { name: "批量分配" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "检查更新" })).toBeEnabled();
    expect(screen.getByRole("button", { name: "更多" })).toBeEnabled();

    expect(
      screen.queryByRole("tablist", { name: "Skills 视图" }),
    ).not.toBeInTheDocument();
    expect(screen.queryByRole("tab", { name: "发现" })).not.toBeInTheDocument();
    expect(
      screen.queryByRole("tab", { name: "已安装" }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "浏览发现" }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("searchbox", { name: "搜索 Skill 市场" }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("region", { name: "任务场景精选" }),
    ).not.toBeInTheDocument();
  });

  it("preserves existing market, GitHub, and local Skills with local search and detail metadata", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    const openExternal = vi.fn(async () => undefined);
    ports.settings.openExternal = openExternal;

    const githubSkill = skillFixture("acme/skills:review", "PR Review", {
      directory: "review",
      description: "核对代码改动",
      repoOwner: "acme",
      repoName: "skills",
      repoBranch: "main",
      path: "/fixture/skills/review",
    });
    const legacyMarketSkill = skillFixture(
      "skillhub:market-review",
      "Market Review",
      {
        directory: "market-review",
        description: "历史市场技能",
        repoOwner: SKILLHUB_MARKET_OWNER,
        repoName: "market-review",
        repoBranch: "skillhub",
      },
    );
    const localSkill = skillFixture("local:notes", "Local Notes", {
      directory: "notes",
      description: "本地笔记模板",
      installedAt: 0,
    });

    ports.skills.getInstalled = vi.fn(async () => [
      githubSkill,
      legacyMarketSkill,
      localSkill,
    ]);

    render(
      <FeatureProvider ports={ports}>
        <SkillsPage />
      </FeatureProvider>,
    );

    const detail = await screen.findByRole("region", { name: "Skill 详情" });
    expect(
      within(detail).getByRole("heading", { name: "PR Review" }),
    ).toBeVisible();
    expect(within(detail).getByText("GitHub 仓库")).toBeVisible();

    await user.click(screen.getByRole("button", { name: "安装信息" }));
    const info = screen.getByRole("region", { name: "安装信息" });
    expect(info).toHaveTextContent("acme/skills");
    await user.click(within(info).getByRole("button", { name: "打开仓库" }));
    expect(openExternal).toHaveBeenCalledWith("https://github.com/acme/skills");

    const search = screen.getByRole("searchbox", { name: "搜索已安装 Skills" });
    await user.type(search, "历史市场");
    expect(
      await screen.findByRole("heading", { name: "Market Review" }),
    ).toBeVisible();
    expect(
      screen.queryByRole("button", { name: /PR Review/ }),
    ).not.toBeInTheDocument();

    const marketDetail = screen.getByRole("region", { name: "Skill 详情" });
    expect(within(marketDetail).getByText("SkillHub")).toBeVisible();
    await user.click(
      within(marketDetail).getByRole("button", { name: "安装信息" }),
    );
    const marketInfo = screen.getByRole("region", { name: "安装信息" });
    expect(marketInfo).not.toHaveTextContent(
      `${SKILLHUB_MARKET_OWNER}/market-review`,
    );
    expect(
      within(marketInfo).queryByRole("button", { name: "打开仓库" }),
    ).not.toBeInTheDocument();

    await user.clear(search);
    await user.type(search, "no-such-skill");
    expect(await screen.findByText("没有匹配的 Skill")).toBeVisible();

    await user.clear(search);
    await user.click(screen.getByRole("button", { name: /Local Notes/ }));
    expect(
      await screen.findByRole("heading", { name: "Local Notes" }),
    ).toBeVisible();
    expect(
      screen.getByRole("region", { name: "Skill 详情" }),
    ).toHaveTextContent("本地导入");
  });

  it("retains update checking, single updates, target enable/disable, and uninstall", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, {
      codex: "installed",
      "claude-code": "installed",
    });

    let skills: InstalledSkill[] = [
      skillFixture("acme/skills:review", "Review Skill", {
        directory: "review",
        repoOwner: "acme",
        repoName: "skills",
        repoBranch: "main",
        apps: createAssignments(["codex"]),
      }),
    ];
    let hasUpdate = true;

    ports.skills.getInstalled = vi.fn(async () =>
      skills.map((item) => ({ ...item, apps: { ...item.apps } })),
    );
    ports.skills.checkUpdates = vi.fn(async () =>
      hasUpdate
        ? [
            {
              id: "acme/skills:review",
              name: "Review Skill",
              remoteHash: "next-hash",
            },
          ]
        : [],
    );
    ports.skills.update = vi.fn(async (id) => {
      hasUpdate = false;
      skills = skills.map((item) =>
        item.id === id
          ? { ...item, contentHash: "next-hash", updatedAt: 1_700_000_200 }
          : item,
      );
      return skills[0]!;
    });
    ports.skills.uninstall = vi.fn(async (id) => {
      skills = skills.filter((item) => item.id !== id);
      return {};
    });
    const assign = vi.fn(
      async (
        _kind: "mcp.bulk" | "mcp.toggle" | "skill.bulk",
        args: BatchAssignmentMutationArgs,
      ): Promise<BatchAssignmentMutationResponse> => {
        skills = skills.map((item) =>
          args.ids.includes(item.id)
            ? {
                ...item,
                apps: { ...item.apps, [args.target]: args.enabled },
              }
            : item,
        );
        return {
          contractVersion: 2,
          operationId: args.operationId,
          snapshotId: "44444444-4444-4444-8444-444444444444",
          submittedCount: args.ids.length,
          confirmedNetChangedCount: args.ids.length,
          pendingVerificationCount: 0,
          conflictCount: 0,
          failedCount: 0,
          items: args.ids.map((id) => ({ id, status: "confirmed" })),
        };
      },
    );
    ports.changeSnapshots.assign = assign;

    render(
      <FeatureProvider ports={ports}>
        <SkillsPage />
      </FeatureProvider>,
    );

    await screen.findByRole("heading", { name: "Review Skill" });

    // Enable Claude Code and disable Codex.
    const claudeSwitch = screen.getByRole("switch", {
      name: "Claude Code Skill 分配",
    });
    const codexSwitch = screen.getByRole("switch", {
      name: "Codex Skill 分配",
    });
    expect(codexSwitch).toBeChecked();
    expect(claudeSwitch).not.toBeChecked();

    await user.click(claudeSwitch);
    await waitFor(() => expect(claudeSwitch).toBeChecked());
    expect(assign).toHaveBeenCalledWith(
      "skill.bulk",
      expect.objectContaining({
        ids: ["acme/skills:review"],
        target: "claude",
        enabled: true,
      }),
    );

    await user.click(codexSwitch);
    await waitFor(() => expect(codexSwitch).not.toBeChecked());
    expect(assign).toHaveBeenCalledWith(
      "skill.bulk",
      expect.objectContaining({
        ids: ["acme/skills:review"],
        target: "codex",
        enabled: false,
      }),
    );

    // Check and apply single Skill update.
    await user.click(screen.getByRole("button", { name: "检查更新" }));
    expect(
      await screen.findByRole("button", { name: "更新全部 · 1" }),
    ).toBeVisible();
    await user.click(screen.getByRole("button", { name: "更新" }));
    await waitFor(() =>
      expect(ports.skills.update).toHaveBeenCalledWith("acme/skills:review"),
    );
    await waitFor(() =>
      expect(
        screen.queryByRole("button", { name: /更新全部/ }),
      ).not.toBeInTheDocument(),
    );

    // Uninstall removes the Skill and returns to the discovery-free empty state.
    await user.click(screen.getByRole("button", { name: "卸载" }));
    const confirmDialog = await screen.findByRole("dialog", {
      name: "卸载 Review Skill",
    });
    await user.click(
      within(confirmDialog).getByRole("button", { name: "确认" }),
    );
    await waitFor(() =>
      expect(ports.skills.uninstall).toHaveBeenCalledWith("acme/skills:review"),
    );
    expect(
      await screen.findByRole("heading", { name: "还没有安装 Skill" }),
    ).toBeVisible();
    expect(
      screen.queryByRole("button", { name: "浏览发现" }),
    ).not.toBeInTheDocument();
  });

  it("retains ZIP install, backup restore, and settings dialogs without market endpoints", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { "claude-code": "installed" });

    let skills: InstalledSkill[] = [];
    const zipSkill = skillFixture("zip:alpha", "Alpha Zip", {
      directory: "alpha",
      apps: createAssignments(["claude"]),
    });
    ports.skills.getInstalled = vi.fn(async () => skills);
    ports.skills.pickZip = vi.fn(async () => "/fixture/alpha.zip");
    ports.skills.installFromZip = vi.fn(async () => {
      skills = [zipSkill];
      return [zipSkill];
    });
    ports.skills.getBackups = vi.fn(async () => [
      {
        backupId: "backup-1",
        backupPath: "/fixture/backups/backup-1",
        createdAt: 1_700_000_000,
        skill: zipSkill,
      },
    ]);
    ports.skills.restoreBackup = vi.fn(async () => zipSkill);
    const saveSettings = vi.fn(async () => true);
    ports.settings.save = saveSettings;
    const migrateStorage = vi.fn(async () => ({
      migratedCount: 1,
      skippedCount: 0,
      errors: [],
    }));
    ports.skills.migrateStorage = migrateStorage;

    render(
      <FeatureProvider ports={ports}>
        <SkillsPage />
      </FeatureProvider>,
    );

    await screen.findByRole("heading", { name: "还没有安装 Skill" });

    // Install from ZIP.
    await user.click(screen.getByRole("button", { name: "从 ZIP 安装" }));
    const zipDialog = await screen.findByRole("dialog", {
      name: "从 ZIP 安装",
    });
    await user.click(within(zipDialog).getByRole("button", { name: "安装" }));
    await waitFor(() =>
      expect(ports.skills.installFromZip).toHaveBeenCalledWith(
        "/fixture/alpha.zip",
        "claude",
      ),
    );
    expect(
      await screen.findByRole("heading", { name: "Alpha Zip" }),
    ).toBeVisible();

    // Backup restore.
    await user.click(screen.getByRole("button", { name: "更多" }));
    await user.click(screen.getByRole("button", { name: "备份恢复" }));
    const backupDialog = await screen.findByRole("dialog", {
      name: "备份恢复",
    });
    await user.click(
      within(backupDialog).getByRole("radio", { name: "Codex" }),
    );
    await user.click(
      within(backupDialog).getByRole("button", { name: "恢复" }),
    );
    await waitFor(() =>
      expect(ports.skills.restoreBackup).toHaveBeenCalledWith(
        "backup-1",
        "codex",
      ),
    );

    // Sync method setting and storage migration.
    await user.click(screen.getByRole("button", { name: "更多" }));
    await user.click(screen.getByRole("button", { name: "Skill 设置" }));
    const settingsDialog = await screen.findByRole("dialog", {
      name: "Skill 设置",
    });
    await user.selectOptions(
      within(settingsDialog).getByRole("combobox", { name: "同步方式" }),
      "copy",
    );
    await user.click(
      within(settingsDialog).getByRole("button", { name: "保存同步方式" }),
    );
    await waitFor(() =>
      expect(saveSettings).toHaveBeenCalledWith(
        expect.objectContaining({ skillSyncMethod: "copy" }),
      ),
    );

    await user.click(
      within(settingsDialog).getByRole("button", { name: "迁移到统一目录" }),
    );
    const migrateConfirm = await screen.findByRole("dialog", {
      name: "确认迁移 Skill 存储",
    });
    await user.click(
      within(migrateConfirm).getByRole("button", { name: "确认" }),
    );
    await waitFor(() => expect(migrateStorage).toHaveBeenCalledWith("unified"));
  });
});
