import { mockReadiness } from "../mcp/assignmentReadiness";
import {
  cleanup,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import { parseObservedInstalledSkills } from "@/shared/features/skills";
import { SkillsPage } from "@/pages/skills/Page";

import {
  createBulkAssignmentPendingLock,
  upsertBulkAssignmentPendingLocks,
  resetBulkAssignmentPendingLocks,
  type BatchAssignmentMutationArgs,
  type BatchAssignmentMutationResponse,
} from "@/shared/features/bulk-assignment";
import {
  getUndoToastsSnapshot,
  resetUndoToastStore,
} from "@/shared/features/change-snapshots-ui/undoToastStore";
import { FeatureProvider } from "@/shared/features/provider";
import {
  createAssignments,
  type InstalledSkill,
} from "@/shared/features/types";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";

const UUID_V4_RE =
  /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/u;

afterEach(() => {
  cleanup();
  resetUndoToastStore();
  resetBulkAssignmentPendingLocks();
});

function skillFixture(
  id: string,
  name: string,
  apps: Parameters<typeof createAssignments>[0],
  readOnlyTargets: string[] = [],
  contentHash = `hash-${id}`,
): InstalledSkill {
  return {
    id,
    name,
    directory: id,
    repoOwner: "acme",
    repoName: "skills",
    contentHash,
    apps: createAssignments(apps),
    installedAt: 1,
    updatedAt: 1,
    readOnly: false,
    readOnlyTargets,
  };
}

describe("SkillsPage bulk assignment execution and reconciliation (#499 AC-1..4)", () => {
  it("defaults to installed target with uninstalled targets collapsed, executes net changes via assign('skill.bulk'), and emits one named Undo Toast", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    const SNAPSHOT_ID = "11111111-1111-4111-8111-111111111111";

    let skills: InstalledSkill[] = [
      {
        ...skillFixture("review-skill", "代码审查", []),
        sourceRevision: "c".repeat(64),
        preconfiguredTargets: ["codex"],
      },
      skillFixture("already-on", "已启用技能", ["codex"]),
    ];

    mockReadiness(ports, {
      codex: "installed",
      "claude-code": "not_installed",
    });
    ports.skills.getInstalled = vi.fn(async () =>
      skills.map((item) => ({ ...item, apps: { ...item.apps } })),
    );
    const assign = vi.fn(
      async (
        _kind: "mcp.bulk" | "mcp.toggle" | "skill.bulk",
        args: BatchAssignmentMutationArgs,
      ): Promise<BatchAssignmentMutationResponse> => {
        for (const id of args.ids) {
          skills = skills.map((item) =>
            item.id === id
              ? { ...item, apps: { ...item.apps, [args.target]: args.enabled } }
              : item,
          );
        }
        return {
          snapshotId: SNAPSHOT_ID,
          contractVersion: 2,
          operationId: args.operationId,
          submittedCount: args.ids.length,
          confirmedNetChangedCount: 1,
          pendingVerificationCount: 0,
          conflictCount: 0,
          failedCount: 0,
          items: [
            { id: "review-skill", status: "confirmed" },
            { id: "already-on", status: "unchanged" },
          ],
        };
      },
    );
    ports.changeSnapshots.assign = assign;
    const legacyBatch = vi.spyOn(ports.changeSnapshots, "batchToggleSkillApp");

    render(
      <FeatureProvider ports={ports}>
        <SkillsPage />
      </FeatureProvider>,
    );

    await screen.findByRole("heading", { name: "代码审查" });
    await user.click(screen.getByRole("button", { name: "批量分配" }));
    const dialog = within(
      await screen.findByRole("dialog", { name: "Skills 批量分配" }),
    );

    // AC-4: Once async readiness resolves, installed target (codex) is selected and uninstalled targets remain collapsed by default.
    const targetSelect = dialog.getByRole("combobox", { name: "目标软件" });
    await waitFor(() => expect(targetSelect).toHaveValue("codex"));
    expect(
      dialog.getByRole("button", { name: /展开未安装软件/ }),
    ).toHaveAttribute("aria-expanded", "false");
    expect(
      dialog.queryByText("当前只能预览，尚未更改分配。"),
    ).not.toBeInTheDocument();

    await user.click(dialog.getByRole("checkbox", { name: "选择 代码审查" }));
    await user.click(dialog.getByRole("checkbox", { name: "选择 已启用技能" }));
    await user.click(dialog.getByRole("button", { name: "预览所选 · 2" }));

    const confirm = dialog.getByRole("button", { name: "确认执行 · 1" });
    expect(confirm).toBeEnabled();
    await user.click(confirm);

    await waitFor(() =>
      expect(dialog.getByRole("button", { name: "完成" })).toBeVisible(),
    );
    expect(legacyBatch).not.toHaveBeenCalled();
    expect(assign).toHaveBeenCalledTimes(1);
    const [targetKind, sentArgs] = assign.mock.calls[0];
    expect(targetKind).toBe("skill.bulk");
    expect(sentArgs.ids).toEqual(["review-skill", "already-on"]);
    expect(sentArgs.target).toBe("codex");
    expect(sentArgs.enabled).toBe(true);
    expect(sentArgs.operationId).toMatch(UUID_V4_RE);
    expect(sentArgs.preconfigureOnly).toBeUndefined();
    expect(sentArgs.expectedVersions?.["review-skill"]).toBe("c".repeat(64));
    expect(sentArgs.expectedIdentities?.["review-skill"]).not.toHaveProperty(
      "preconfiguredTargets",
    );
    expect(sentArgs.expectedIdentities?.["review-skill"]).toEqual(
      expect.objectContaining({
        id: "review-skill",
        directory: "review-skill",
        sourceRevision: "c".repeat(64),
      }),
    );

    // AC-2: Independent counts & single named Undo Toast for net-changed item only.
    expect(dialog.getByText(/已确认净变更 1 项 · 无需更改 1 项/)).toBeVisible();
    const toasts = getUndoToastsSnapshot();
    expect(toasts).toHaveLength(1);
    expect(toasts[0]?.snapshotId).toBe(SNAPSHOT_ID);
    expect(toasts[0]?.summary).toBe("已为 Codex 启用 代码审查");
    expect(toasts[0]?.apps).toEqual(["codex"]);
  });

  it("keeps pending_verification locked when lookupAssignment throws, and resolves read-only via lookupAssignment without rewriting", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    const SNAPSHOT_ID = "22222222-2222-4222-8222-222222222222";

    let skills: InstalledSkill[] = [
      skillFixture("review-skill", "代码审查", []),
    ];
    let capturedOpId = "";

    mockReadiness(ports, { codex: "installed" });
    ports.skills.getInstalled = vi.fn(async () =>
      skills.map((item) => ({ ...item, apps: { ...item.apps } })),
    );
    const assign = vi.fn(
      async (
        _kind: "mcp.bulk" | "mcp.toggle" | "skill.bulk",
        args: BatchAssignmentMutationArgs,
      ): Promise<BatchAssignmentMutationResponse> => {
        capturedOpId = args.operationId ?? "";
        // Backend actually committed, but transport lost the response.
        skills = skills.map((item) =>
          item.id === "review-skill"
            ? { ...item, apps: { ...item.apps, codex: true } }
            : item,
        );
        throw new Error("IPC connection interrupted");
      },
    );
    ports.changeSnapshots.assign = assign;

    let lookupCalls = 0;
    const lookupAssignment = vi.fn(async (operationId: string) => {
      lookupCalls += 1;
      if (lookupCalls === 1) {
        throw new Error("reconciliation ledger temporarily unavailable");
      }
      return {
        operationId,
        snapshotId: SNAPSHOT_ID,
        submittedCount: 1,
        confirmedNetChangedCount: 1,
        pendingVerificationCount: 0,
        conflictCount: 0,
        failedCount: 0,
        items: [{ id: "review-skill", status: "confirmed" as const }],
      };
    });
    ports.changeSnapshots.lookupAssignment = lookupAssignment;

    render(
      <FeatureProvider ports={ports}>
        <SkillsPage />
      </FeatureProvider>,
    );

    await screen.findByRole("heading", { name: "代码审查" });
    await user.click(screen.getByRole("button", { name: "批量分配" }));
    const dialog = within(
      await screen.findByRole("dialog", { name: "Skills 批量分配" }),
    );

    await waitFor(() =>
      expect(dialog.getByRole("combobox", { name: "目标软件" })).toHaveValue(
        "codex",
      ),
    );
    await user.click(dialog.getByRole("checkbox", { name: "选择 代码审查" }));
    await user.click(dialog.getByRole("button", { name: "预览所选 · 1" }));
    await user.click(dialog.getByRole("button", { name: "确认执行 · 1" }));

    // Lost response -> pending_verification, NO Undo Toast, NO complete button.
    await waitFor(() =>
      expect(dialog.getByRole("button", { name: "刷新核对" })).toBeVisible(),
    );
    expect(
      dialog.queryByRole("button", { name: "完成" }),
    ).not.toBeInTheDocument();
    expect(getUndoToastsSnapshot()).toHaveLength(0);
    expect(capturedOpId).toMatch(UUID_V4_RE);

    // First verify fails (lookupAssignment throws): must NOT treat as uncommitted, must keep pending lock!
    await user.click(dialog.getByRole("button", { name: "刷新核对" }));
    await waitFor(() =>
      expect(dialog.getByText(/只读核对失败，暂未确认提交状态/)).toBeVisible(),
    );
    expect(lookupAssignment).toHaveBeenCalledTimes(1);
    expect(lookupAssignment).toHaveBeenCalledWith(capturedOpId);
    expect(assign).toHaveBeenCalledTimes(1);
    expect(
      dialog.queryByRole("button", { name: "完成" }),
    ).not.toBeInTheDocument();
    expect(getUndoToastsSnapshot()).toHaveLength(0);

    // Second verify succeeds read-only -> resolves confirmed without re-calling assign, emits Undo Toast once.
    await user.click(dialog.getByRole("button", { name: "刷新核对" }));
    await waitFor(() =>
      expect(dialog.getByRole("button", { name: "完成" })).toBeVisible(),
    );
    expect(lookupAssignment).toHaveBeenCalledTimes(2);
    expect(assign).toHaveBeenCalledTimes(1);
    expect(getUndoToastsSnapshot()).toHaveLength(1);
    expect(getUndoToastsSnapshot()[0]?.snapshotId).toBe(SNAPSHOT_ID);
    expect(getUndoToastsSnapshot()[0]?.summary).toBe(
      "已为 Codex 启用 代码审查",
    );
  });

  it.each(["单项", "批量"])(
    "%s 分配未安装目标只保存预配置，不改变已启用状态",
    async (mode) => {
      const user = userEvent.setup();
      const ports = createBrowserFeaturePorts();
      const SNAPSHOT_ID = "33333333-3333-4333-8333-333333333333";

      let skills: InstalledSkill[] = [
        skillFixture("review-skill", "代码审查", []),
      ];

      mockReadiness(ports, {
        codex: "installed",
        "claude-code": "not_installed",
      });
      ports.skills.getInstalled = vi.fn(async () =>
        skills.map((item) => ({ ...item, apps: { ...item.apps } })),
      );
      const assign = vi.fn(
        async (
          _kind: "mcp.bulk" | "mcp.toggle" | "skill.bulk",
          args: BatchAssignmentMutationArgs,
        ): Promise<BatchAssignmentMutationResponse> => {
          for (const id of args.ids) {
            skills = skills.map((item) =>
              item.id === id
                ? {
                    ...item,
                    preconfiguredTargets: args.enabled ? [args.target] : [],
                  }
                : item,
            );
          }
          return {
            snapshotId: SNAPSHOT_ID,
            contractVersion: 2,
            operationId: args.operationId,
            submittedCount: 1,
            confirmedNetChangedCount: 1,
            pendingVerificationCount: 0,
            conflictCount: 0,
            failedCount: 0,
            items: [{ id: "review-skill", status: "confirmed" }],
          };
        },
      );
      ports.changeSnapshots.assign = assign;

      render(
        <FeatureProvider ports={ports}>
          <SkillsPage />
        </FeatureProvider>,
      );

      await screen.findByRole("heading", { name: "代码审查" });
      if (mode === "单项") {
        const legacyToggle = vi.spyOn(ports.skills, "toggleApp");
        await user.click(
          await screen.findByRole("button", { name: /展开未安装软件/ }),
        );
        await user.click(
          screen.getByRole("button", { name: "为 Claude Code 保存预配置" }),
        );
        const dialog = within(
          await screen.findByRole("dialog", {
            name: "为未安装软件预配置 Skill",
          }),
        );
        const confirm = dialog.getByRole("button", { name: "确认保存预配置" });
        expect(confirm).toBeDisabled();
        await user.click(
          dialog.getByRole("checkbox", { name: "仅保存预配置" }),
        );
        await user.click(confirm);
        expect(await screen.findByText("已保存预配置（未安装）")).toBeVisible();
        expect(assign).toHaveBeenCalledWith(
          "skill.bulk",
          expect.objectContaining({
            ids: ["review-skill"],
            target: "claude",
            enabled: true,
            preconfigureOnly: true,
          }),
        );
        expect(skills[0].apps.claude).toBe(false);
        expect(legacyToggle).not.toHaveBeenCalled();
        expect(getUndoToastsSnapshot()).toHaveLength(0);
        return;
      }
      await user.click(screen.getByRole("button", { name: "批量分配" }));
      const dialog = within(
        await screen.findByRole("dialog", { name: "Skills 批量分配" }),
      );

      await waitFor(() =>
        expect(dialog.getByRole("combobox", { name: "目标软件" })).toHaveValue(
          "codex",
        ),
      );
      await user.click(dialog.getByRole("button", { name: /展开未安装软件/ }));
      await user.selectOptions(
        dialog.getByRole("combobox", { name: "目标软件" }),
        "claude",
      );
      await user.click(dialog.getByRole("checkbox", { name: "选择 代码审查" }));
      await user.click(dialog.getByRole("button", { name: "预览所选 · 1" }));

      // No default consent: confirm disabled until checkbox is explicitly checked.
      const confirm = dialog.getByRole("button", { name: "确认执行 · 1" });
      expect(confirm).toBeDisabled();
      expect(assign).not.toHaveBeenCalled();

      await user.click(dialog.getByRole("checkbox", { name: "仅保存预配置" }));
      expect(confirm).toBeEnabled();
      await user.click(confirm);

      await waitFor(() =>
        expect(dialog.getByRole("button", { name: "完成" })).toBeVisible(),
      );
      expect(assign).toHaveBeenCalledTimes(1);
      expect(assign.mock.calls[0]?.[1].preconfigureOnly).toBe(true);
      expect(
        dialog.getAllByText("已保存预配置（未安装）").length,
      ).toBeGreaterThan(0);
      expect(skills[0].apps.claude).toBe(false);
      // Uninstalled preconfigure must NOT emit active Undo Toast.
      expect(getUndoToastsSnapshot()).toHaveLength(0);
      await user.click(dialog.getByRole("button", { name: "完成" }));
      await user.click(await screen.findByRole("button", { name: "批量分配" }));
      const revoke = within(
        await screen.findByRole("dialog", { name: "Skills 批量分配" }),
      );
      await user.click(revoke.getByRole("button", { name: /展开未安装软件/ }));
      await user.selectOptions(
        revoke.getByRole("combobox", { name: "目标软件" }),
        "claude",
      );
      expect(revoke.getByText(/当前：已保存预配置/)).toBeVisible();
      await user.selectOptions(
        revoke.getByRole("combobox", { name: "分配操作" }),
        "disable",
      );
      await user.click(revoke.getByRole("checkbox", { name: "选择 代码审查" }));
      await user.click(revoke.getByRole("button", { name: "预览所选 · 1" }));
      const remove = revoke.getByRole("button", { name: "确认执行 · 1" });
      expect(remove).toBeDisabled();
      await user.click(revoke.getByRole("checkbox", { name: "仅撤销预配置" }));
      await user.click(remove);
      await waitFor(() =>
        expect(revoke.getByRole("button", { name: "完成" })).toBeVisible(),
      );
      expect(assign.mock.calls[1][1]).toMatchObject({
        enabled: false,
        target: "claude",
        preconfigureOnly: true,
      });
      expect(revoke.getAllByText("已撤销预配置").length).toBeGreaterThan(0);
      expect(revoke.queryByText(/已保存预配置/)).not.toBeInTheDocument();
      expect(skills[0].apps.claude).toBe(false);
      expect(skills[0].preconfiguredTargets).toEqual([]);
      expect(getUndoToastsSnapshot()).toHaveLength(0);
    },
  );

  it("refuses conflict completion without emitting Undo Toast and allows read-only refresh", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    const skills: InstalledSkill[] = [
      skillFixture("review-skill", "代码审查", []),
    ];

    mockReadiness(ports, { codex: "installed" });
    ports.skills.getInstalled = vi.fn(async () =>
      skills.map((item) => ({ ...item, apps: { ...item.apps } })),
    );
    ports.changeSnapshots.assign = vi.fn(async (_kind, args) => ({
      snapshotId: null,
      contractVersion: 2,
      operationId: args.operationId,
      submittedCount: 0,
      confirmedNetChangedCount: 0,
      pendingVerificationCount: 0,
      conflictCount: 1,
      failedCount: 0,
      items: [{ id: "review-skill", status: "conflict" as const }],
    }));

    render(
      <FeatureProvider ports={ports}>
        <SkillsPage />
      </FeatureProvider>,
    );

    await screen.findByRole("heading", { name: "代码审查" });
    await user.click(screen.getByRole("button", { name: "批量分配" }));
    const dialog = within(
      await screen.findByRole("dialog", { name: "Skills 批量分配" }),
    );
    await waitFor(() =>
      expect(dialog.getByRole("combobox", { name: "目标软件" })).toHaveValue(
        "codex",
      ),
    );
    await user.click(dialog.getByRole("checkbox", { name: "选择 代码审查" }));
    await user.click(dialog.getByRole("button", { name: "预览所选 · 1" }));
    await user.click(dialog.getByRole("button", { name: "确认执行 · 1" }));

    await waitFor(() =>
      expect(dialog.getByText(/存在冲突或只读项（1 项）/)).toBeVisible(),
    );
    expect(
      dialog.queryByRole("button", { name: "完成" }),
    ).not.toBeInTheDocument();
    expect(dialog.getByRole("button", { name: "刷新核对" })).toBeVisible();
    expect(getUndoToastsSnapshot()).toHaveLength(0);

    const readsBefore = vi.mocked(ports.skills.getInstalled).mock.calls.length;
    await user.click(dialog.getByRole("button", { name: "刷新核对" }));
    await waitFor(() =>
      expect(
        dialog.getByText("已执行只读刷新，请返回重新选择并生成新预览。"),
      ).toBeVisible(),
    );
    expect(
      vi.mocked(ports.skills.getInstalled).mock.calls.length,
    ).toBeGreaterThan(readsBefore);
  });

  it("hides duplicate ID when id === name, performs zero writes on all-unchanged selections, and retains pending lock across dialog reopen", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    const SNAPSHOT_ID = "88888888-8888-4888-8888-888888888888";

    let skills: InstalledSkill[] = [
      {
        ...skillFixture("same-name", "same-name", ["codex"]),
        sourceRevision: "b".repeat(64),
      },
      skillFixture("pending-skill", "待核对技能", []),
    ];
    let capturedOpId = "";

    mockReadiness(ports, { codex: "installed" });
    ports.skills.getInstalled = vi.fn(async () =>
      skills.map((item) => ({ ...item, apps: { ...item.apps } })),
    );
    const assign = vi.fn(
      async (
        _kind: "mcp.bulk" | "mcp.toggle" | "skill.bulk",
        args: BatchAssignmentMutationArgs,
      ): Promise<BatchAssignmentMutationResponse> => {
        capturedOpId = args.operationId ?? "";
        skills = skills.map((item) =>
          item.id === "pending-skill"
            ? { ...item, apps: { ...item.apps, codex: true } }
            : item,
        );
        throw new Error("transport disconnected");
      },
    );
    ports.changeSnapshots.assign = assign;
    const lookupAssignment = vi.fn(async (operationId: string) => ({
      operationId,
      snapshotId: SNAPSHOT_ID,
      submittedCount: 1,
      confirmedNetChangedCount: 1,
      pendingVerificationCount: 0,
      conflictCount: 0,
      failedCount: 0,
      items: [{ id: "pending-skill", status: "confirmed" as const }],
    }));
    ports.changeSnapshots.lookupAssignment = lookupAssignment;

    render(
      <FeatureProvider ports={ports}>
        <SkillsPage />
      </FeatureProvider>,
    );

    await screen.findByRole("heading", { name: "same-name" });
    await user.click(screen.getByRole("button", { name: "批量分配" }));
    let dialog = within(
      await screen.findByRole("dialog", { name: "Skills 批量分配" }),
    );
    await waitFor(() =>
      expect(dialog.getByRole("combobox", { name: "目标软件" })).toHaveValue(
        "codex",
      ),
    );

    // AC-1: id === name renders once, not duplicated as secondary text.
    expect(dialog.getAllByText("same-name")).toHaveLength(1);

    const verify = vi.fn(async () => true);
    ports.changeSnapshots.verifyAssignment = verify;
    // AC-2: Selecting only already-matching item disables execute and writes nothing.
    await user.click(dialog.getByRole("checkbox", { name: "选择 same-name" }));
    await user.click(dialog.getByRole("button", { name: "预览所选 · 1" }));
    expect(dialog.getByRole("button", { name: "确认执行 · 0" })).toBeDisabled();
    expect(await dialog.findByText("已保存的配置相同，无需更改")).toBeVisible();
    expect(verify).toHaveBeenCalledWith(
      "skill.bulk",
      expect.objectContaining({
        ids: ["same-name"],
        expectedVersions: { "same-name": "b".repeat(64) },
        expectedIdentities: {
          "same-name": expect.objectContaining({
            sourceRevision: "b".repeat(64),
          }),
        },
      }),
    );
    expect(assign).not.toHaveBeenCalled();

    // Go back, select net-change item, lose response, close and reopen dialog -> lock persists.
    await user.click(dialog.getByRole("button", { name: "重新选择" }));
    await user.click(dialog.getByRole("button", { name: "清空选择" }));
    await user.click(dialog.getByRole("checkbox", { name: "选择 待核对技能" }));
    await user.click(dialog.getByRole("button", { name: "预览所选 · 1" }));
    await user.click(dialog.getByRole("button", { name: "确认执行 · 1" }));

    await waitFor(() =>
      expect(dialog.getByRole("button", { name: "刷新核对" })).toBeVisible(),
    );
    await user.click(dialog.getByRole("button", { name: "关闭" }));
    await waitFor(() =>
      expect(
        screen.queryByRole("dialog", { name: "Skills 批量分配" }),
      ).not.toBeInTheDocument(),
    );

    await user.click(screen.getByRole("button", { name: "批量分配" }));
    dialog = within(
      await screen.findByRole("dialog", { name: "Skills 批量分配" }),
    );
    await waitFor(() =>
      expect(dialog.getByRole("combobox", { name: "目标软件" })).toHaveValue(
        "codex",
      ),
    );
    expect(dialog.getByText("当前：待核对（已锁定）")).toBeVisible();
    expect(
      dialog.getByRole("checkbox", { name: "选择 待核对技能" }),
    ).toBeDisabled();

    // Reconcile from reopened selection view without calling assign again.
    await user.click(dialog.getByRole("button", { name: "刷新核对" }));
    await waitFor(() =>
      expect(
        dialog.getByText("待核对项已完成只读核对并解除锁定。"),
      ).toBeVisible(),
    );
    expect(lookupAssignment).toHaveBeenCalledWith(capturedOpId);
    expect(assign).toHaveBeenCalledTimes(1);
    expect(getUndoToastsSnapshot()).toHaveLength(1);
    expect(getUndoToastsSnapshot()[0]?.snapshotId).toBe(SNAPSHOT_ID);
  });
});

it("只接受完整来源版本和唯一的可分配预配置目标", () => {
  const row = skillFixture("item", "测试", []);
  expect(parseObservedInstalledSkills([row])).toEqual([row]);
  for (const invalid of [
    { sourceRevision: "a".repeat(63) },
    { sourceRevision: "z".repeat(64) },
    { sourceRevision: null },
    { preconfiguredTargets: ["codex", "codex"] },
    { preconfiguredTargets: ["unknown"] },
    { preconfiguredTargets: "codex" },
  ]) {
    expect(() =>
      parseObservedInstalledSkills([{ ...row, ...invalid }]),
    ).toThrow();
  }
});

it.each(["链接已核验", "链接未核验", "写前来源变化"] as const)(
  "单项接管 Skill 会复核来源和回执，%s",
  async (mode) => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { codex: "installed" });
    const sourceRevision = "d".repeat(64);
    let skill: InstalledSkill = {
      ...skillFixture("skill", "测试接管", []),
      path: "/samples/external/skill",
      sourceRevision,
      contentHash: undefined,
    };
    ports.skills.getInstalled = vi.fn(async () => [skill]);
    const snapshotId = "11111111-1111-4111-8111-111111111111";
    const assign = vi.fn(
      async (
        _kind: "skill.bulk" | "mcp.bulk" | "mcp.toggle",
        args: BatchAssignmentMutationArgs,
      ): Promise<BatchAssignmentMutationResponse> => {
        skill = {
          ...skill,
          path: "/samples/managed/skill",
          contentHash: "adopted",
          sourceRevision: "a".repeat(64),
          readOnlyTargets: ["codex"],
          apps: createAssignments(["codex"]),
        };
        return {
          contractVersion: 2,
          snapshotId,
          operationId: args.operationId,
          submittedCount: 1,
          confirmedNetChangedCount: 1,
          pendingVerificationCount: 0,
          conflictCount: 0,
          failedCount: 0,
          items: [
            {
              id: "skill",
              status: "confirmed",
              verifiedProjection: mode === "链接已核验",
            },
          ],
        };
      },
    );
    ports.changeSnapshots.assign = assign;
    render(
      <FeatureProvider ports={ports}>
        <SkillsPage />
      </FeatureProvider>,
    );
    const toggle = await screen.findByRole("switch", {
      name: "Codex Skill 分配",
    });
    if (mode === "写前来源变化")
      skill = { ...skill, sourceRevision: "b".repeat(64) };
    await user.click(toggle);
    if (mode === "写前来源变化") {
      expect(await screen.findByText(/配置已变化，未覆盖写入/)).toBeVisible();
      expect(assign).not.toHaveBeenCalled();
    } else {
      await waitFor(() => expect(toggle).toBeChecked());
      expect(toggle).toBeDisabled();
      expect(assign).toHaveBeenCalledWith(
        "skill.bulk",
        expect.objectContaining({
          expectedVersions: { skill: sourceRevision },
          expectedIdentities: {
            skill: expect.objectContaining({ sourceRevision }),
          },
        }),
      );
    }
    if (mode === "链接已核验") {
      await waitFor(() =>
        expect(getUndoToastsSnapshot()[0]?.snapshotId).toBe(snapshotId),
      );
    } else {
      expect(getUndoToastsSnapshot()).toHaveLength(0);
    }
  },
);

it.each([true, false])(
  "已投影只读目标仅撤销预配置，保留实际分配与未结锁，当前锁定 %s",
  async (pending) => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { codex: "installed" });
    let skill: InstalledSkill = {
      ...skillFixture("linked", "只读技能", ["codex"], ["codex"]),
      preconfiguredTargets: ["codex"],
    };
    ports.skills.getInstalled = vi.fn(async () => [skill]);
    if (pending) {
      const item = { ...skill, identity: JSON.stringify({ id: skill.id }) };
      upsertBulkAssignmentPendingLocks([
        createBulkAssignmentPendingLock(
          "Skills",
          {
            target: "codex",
            enabled: false,
            preconfigureOnly: true,
            operationId: "99999999-9999-4999-8999-999999999999",
            items: [item],
          },
          item,
          "response_lost",
        ),
      ]);
    }
    const assign = vi.fn(
      async (
        _kind: "skill.bulk" | "mcp.bulk" | "mcp.toggle",
        args: BatchAssignmentMutationArgs,
      ): Promise<BatchAssignmentMutationResponse> => {
        skill = { ...skill, preconfiguredTargets: [] };
        return {
          contractVersion: 2,
          snapshotId: null,
          operationId: args.operationId,
          submittedCount: 1,
          confirmedNetChangedCount: 1,
          pendingVerificationCount: 0,
          conflictCount: 0,
          failedCount: 0,
          items: [{ id: "linked", status: "confirmed" }],
        };
      },
    );
    ports.changeSnapshots.assign = assign;
    render(
      <FeatureProvider ports={ports}>
        <SkillsPage />
      </FeatureProvider>,
    );
    await screen.findByRole("heading", { name: "只读技能" });
    const toggle = screen.getByRole("switch", { name: "Codex Skill 分配" });
    expect(toggle).toBeDisabled();
    const revoke = await screen.findByRole("button", {
      name: "撤销 Codex 预配置",
    });
    if (pending) {
      expect(revoke).toBeDisabled();
      await user.click(revoke);
      expect(assign).not.toHaveBeenCalled();
      return;
    }
    expect(revoke).toBeEnabled();
    await user.click(revoke);
    await user.click(
      await screen.findByRole("button", { name: "确认撤销预配置" }),
    );
    expect(await screen.findByText(/已撤销 Codex 的预配置/)).toBeVisible();
    expect(assign).toHaveBeenCalledWith(
      "skill.bulk",
      expect.objectContaining({
        target: "codex",
        ids: ["linked"],
        preconfigureOnly: true,
        enabled: false,
      }),
    );
    expect(toggle).toBeChecked();
    expect(toggle).toBeDisabled();
    expect(getUndoToastsSnapshot()).toHaveLength(0);
  },
);

it("未安装预览期间变为已安装，批量确认不改写也不自动应用", async () => {
  const user = userEvent.setup();
  const ports = createBrowserFeaturePorts();
  mockReadiness(ports, { codex: "installed", "claude-code": "not_installed" });
  ports.skills.getInstalled = vi.fn(async () => [
    skillFixture("draft", "预配置技能", []),
  ]);
  const assign = vi.spyOn(ports.changeSnapshots, "assign");
  render(
    <FeatureProvider ports={ports}>
      <SkillsPage />
    </FeatureProvider>,
  );
  await screen.findByRole("heading", { name: "预配置技能" });
  await user.click(screen.getByRole("button", { name: "批量分配" }));
  const dialog = within(
    await screen.findByRole("dialog", { name: "Skills 批量分配" }),
  );
  await user.click(
    await dialog.findByRole("button", { name: /展开未安装软件/ }),
  );
  await user.selectOptions(
    dialog.getByRole("combobox", { name: "目标软件" }),
    "claude",
  );
  await user.click(dialog.getByRole("checkbox", { name: "选择 预配置技能" }));
  await user.click(dialog.getByRole("button", { name: "预览所选 · 1" }));
  await user.click(dialog.getByRole("checkbox", { name: "仅保存预配置" }));
  mockReadiness(ports, { "claude-code": "installed" });
  await user.click(dialog.getByRole("button", { name: "确认执行 · 1" }));
  expect(await dialog.findByText(/安装状态.*重新预览/)).toBeVisible();
  expect(ports.agentInstallReadiness.get).toHaveBeenCalledWith("claude-code");
  expect(assign).not.toHaveBeenCalled();
  expect(dialog.getByRole("button", { name: "确认执行 · 1" })).toBeDisabled();
});
