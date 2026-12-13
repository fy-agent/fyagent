import { mockReadiness, readinessFixture } from "../mcp/assignmentReadiness";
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

afterEach(() => {
  cleanup();
  resetUndoToastStore();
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

describe("SkillsPage assignment matrix view", () => {
  it.each([
    "mixed",
    "conflict",
    "same",
    "same-off",
    "unavailable",
    "uninstalled",
  ] as const)(
    "确认前 A 已被外部改为目标值，只核对目标文件，净变化只计入 B（%s）",
    async (scenario) => {
      const user = userEvent.setup();
      const ports = createBrowserFeaturePorts();
      const mixed = scenario === "mixed" || scenario === "conflict";
      const snapshotId = "22222222-2222-4222-8222-222222222222";
      mockReadiness(ports, { codex: "installed", "claude-code": "installed" });
      const expected = scenario !== "same-off";
      let external = !expected;
      let replaced = false;
      let bEnabled = false;
      let rereadB = false;
      const revision = "a".repeat(64);
      ports.skills.getInstalled = vi.fn(async () => {
        if (bEnabled) rereadB = true;
        return [
          {
            ...skillFixture("alpha", "Alpha", external ? ["codex"] : []),
            sourceRevision: replaced ? "b".repeat(64) : revision,
          },
          skillFixture("bravo", "Bravo", bEnabled ? ["claude"] : []),
        ];
      });
      const verify = vi.fn(async () => {
        if (scenario === "unavailable") throw new Error("PRIVATE-PATH");
        return scenario !== "conflict";
      });
      ports.changeSnapshots.verifyAssignment = verify;
      const write = vi.fn<typeof ports.changeSnapshots.batchToggleSkillApp>(
        async (args) => {
          bEnabled = Boolean(
            args.operations?.some(
              (item) => item.id === "bravo" && item.enabled,
            ),
          );
          return { snapshotId };
        },
      );
      ports.changeSnapshots.batchToggleSkillApp = write;
      render(
        <FeatureProvider ports={ports}>
          <SkillsPage />
        </FeatureProvider>,
      );
      await screen.findByRole("heading", { name: "Alpha" });
      await user.click(screen.getByRole("button", { name: "分配矩阵" }));
      const matrix = within(
        await screen.findByTestId("resource-assignment-matrix"),
      );
      await user.click(matrix.getByRole("checkbox", { name: "Alpha · Codex" }));
      if (mixed)
        await user.click(
          matrix.getByRole("checkbox", { name: "Bravo · Claude Code" }),
        );
      const count = mixed ? 2 : 1;
      await user.click(
        matrix.getByRole("button", { name: `应用更改 (${count})` }),
      );
      external = expected;
      if (scenario === "uninstalled")
        mockReadiness(ports, { codex: "not_installed" });
      await user.click(
        matrix.getByRole("button", { name: `确认应用 (${count})` }),
      );
      if (scenario === "uninstalled") {
        expect(
          await matrix.findByRole("list", { name: "变更执行明细" }),
        ).toHaveTextContent("软件未安装");
        expect(verify).not.toHaveBeenCalled();
      } else {
        await waitFor(() =>
          expect(verify).toHaveBeenCalledExactlyOnceWith("skill.bulk", {
            ids: ["alpha"],
            target: "codex",
            enabled: expected,
            expectedIdentities: {
              alpha: expect.objectContaining({
                id: "alpha",
                sourceRevision: revision,
              }),
            },
            expectedVersions: { alpha: revision },
          }),
        );
      }
      if (mixed) {
        await waitFor(() =>
          expect(write).toHaveBeenCalledExactlyOnceWith(
            expect.objectContaining({
              operations: [
                expect.objectContaining({
                  id: "bravo",
                  target: "claude",
                  enabled: true,
                }),
              ],
            }),
          ),
        );
        expect(rereadB).toBe(true);
        expect(getUndoToastsSnapshot()).toEqual([
          expect.objectContaining({
            snapshotId,
            apps: ["claude"],
            summary: expect.stringContaining("1 项"),
          }),
        ]);
      } else {
        expect(write).not.toHaveBeenCalled();
        expect(getUndoToastsSnapshot()).toEqual([]);
      }
      if (
        scenario === "mixed" ||
        scenario === "same" ||
        scenario === "same-off"
      ) {
        expect(
          await matrix.findByText(
            scenario === "mixed"
              ? "已完成 1 项 Skills 分配变更。"
              : /所选条目已是目标状态，无需更改/,
          ),
        ).toBeVisible();
        expect(matrix.queryByTestId("matrix-draft-bar")).toBeNull();
      } else {
        const details = await matrix.findByRole("list", {
          name: "变更执行明细",
        });
        expect(details).toHaveTextContent("Alpha · Codex");
        expect(matrix.getByTestId("matrix-draft-bar")).toHaveTextContent(
          "待变更 1 项",
        );
        if (scenario === "conflict") {
          expect(details).toHaveTextContent("冲突");
          expect(matrix.getByText(/已应用 1 项，1 项未完成/)).toBeVisible();
          // A reverted after the conflict. A read-only retry must never write it back.
          external = false;
          await user.click(
            matrix.getByRole("button", { name: "应用更改 (1)" }),
          );
          expect(matrix.getByText("仅核对")).toBeVisible();
          await user.click(
            matrix.getByRole("button", { name: "确认应用 (1)" }),
          );
          expect(
            await matrix.findByRole("list", { name: "变更执行明细" }),
          ).toHaveTextContent("分配状态已变化");
          expect(matrix.getByTestId("matrix-draft-bar")).toHaveTextContent(
            "待变更 1 项",
          );
          expect(write).toHaveBeenCalledOnce();
          external = true;
          verify.mockResolvedValueOnce(true);
          await user.click(
            matrix.getByRole("button", { name: "应用更改 (1)" }),
          );
          await user.click(
            matrix.getByRole("button", { name: "确认应用 (1)" }),
          );
          expect(
            await matrix.findByText(/所选条目已是目标状态，无需更改/),
          ).toBeVisible();
          expect(matrix.queryByTestId("matrix-draft-bar")).toBeNull();
          expect(write).toHaveBeenCalledOnce();
          expect(verify).toHaveBeenCalledTimes(2);
        }
        if (scenario === "unavailable") {
          replaced = true;
          await user.click(
            matrix.getByRole("button", { name: "应用更改 (1)" }),
          );
          await user.click(
            matrix.getByRole("button", { name: "确认应用 (1)" }),
          );
          expect(
            await matrix.findByRole("list", { name: "变更执行明细" }),
          ).toHaveTextContent("已变化");
          expect(matrix.getByText("待核对")).toBeVisible();
          expect(write).not.toHaveBeenCalled();
          expect(verify).toHaveBeenCalledOnce();
        }
        expect(document.body).not.toHaveTextContent("PRIVATE-PATH");
      }
      expect(matrix.queryByText(/已完成 2 项/)).toBeNull();
    },
  );

  it("never calls the legacy write port from the bulk preview without receipt verification", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.skills.getInstalled = vi.fn(async () => [
      skillFixture("docs", "Preview fixture", []),
    ]);
    const writer = vi.spyOn(ports.changeSnapshots, "batchToggleSkillApp");
    render(
      <FeatureProvider ports={ports}>
        <SkillsPage />
      </FeatureProvider>,
    );
    await screen.findByRole("heading", { name: "Preview fixture" });
    await user.click(screen.getByRole("button", { name: "批量分配" }));
    const dialog = within(
      await screen.findByRole("dialog", { name: "Skills 批量分配" }),
    );
    await user.click(dialog.getByRole("button", { name: "选择筛选结果" }));
    await user.click(dialog.getByRole("button", { name: "预览所选 · 1" }));
    const confirm = dialog.getByRole("button", { name: "确认执行 · 1" });
    await user.click(confirm);
    expect(writer).not.toHaveBeenCalled();
    expect(confirm).toBeDisabled();
  });

  it("switches to matrix view, requires preview before commit, retains failed draft across detail switch, and reports itemized failures", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    let skills: InstalledSkill[] = [
      {
        ...skillFixture(
          "skill-review",
          "代码审查",
          ["codex", "opencode"],
          ["opencode"],
        ),
        sourceRevision: "a".repeat(64),
        preconfiguredTargets: ["claude"],
      },
      skillFixture("skill-weekly", "周报助手", ["claude"]),
    ];

    ports.agentInstallReadiness.get = vi.fn(async (agentId) =>
      readinessFixture(
        agentId,
        agentId === "codex" || agentId === "claude-code"
          ? "installed"
          : "not_installed",
      ),
    );
    const SNAPSHOT_ID = "11111111-1111-4111-8111-111111111111";
    ports.skills.getInstalled = vi.fn(async () =>
      skills.map((item) => ({ ...item, apps: { ...item.apps } })),
    );
    ports.changeSnapshots.batchToggleSkillApp = vi.fn(async (args) => {
      for (const op of args.operations ?? []) {
        if (op.id === "skill-weekly" && op.target === "codex") {
          continue;
        }
        skills = skills.map((item) =>
          item.id === op.id
            ? { ...item, apps: { ...item.apps, [op.target]: op.enabled } }
            : item,
        );
      }
      return { snapshotId: SNAPSHOT_ID };
    });

    render(
      <FeatureProvider ports={ports}>
        <SkillsPage />
      </FeatureProvider>,
    );

    // Default remains the three-pane detail view.
    await screen.findByRole("heading", { name: "代码审查" });
    expect(
      screen.queryByTestId("resource-assignment-matrix"),
    ).not.toBeInTheDocument();
    expect(ports.agentInstallReadiness.get).toHaveBeenCalledWith("codex");

    const switcher = screen.getByRole("group", {
      name: "Skills 已安装视图切换",
    });
    await user.click(
      within(switcher).getByRole("button", { name: "分配矩阵" }),
    );

    const matrix = await screen.findByTestId("resource-assignment-matrix");
    expect(within(matrix).getByText("只读")).toBeVisible();
    expect(
      await within(matrix).findByRole("button", { name: "仅看已安装软件" }),
    ).toBeVisible();

    await user.click(
      within(matrix).getByRole("checkbox", { name: "代码审查 · Claude Code" }),
    );
    await user.click(
      within(matrix).getByRole("checkbox", { name: "周报助手 · Codex" }),
    );

    expect(within(matrix).getByTestId("matrix-draft-bar")).toHaveTextContent(
      "待变更 2 项",
    );

    // Step 1: open itemized preview without mutating yet.
    await user.click(
      within(matrix).getByRole("button", { name: "应用更改 (2)" }),
    );
    expect(ports.changeSnapshots.batchToggleSkillApp).not.toHaveBeenCalled();
    const preview = within(matrix).getByTestId("matrix-draft-preview");
    expect(preview).toHaveTextContent("代码审查");
    expect(preview).toHaveTextContent("Claude Code");
    expect(preview).toHaveTextContent("周报助手");
    expect(preview).toHaveTextContent("Codex");

    // Step 2: confirm write — submits ONE atomic snapshot batch and emits Undo Toast.
    await user.click(
      within(matrix).getByRole("button", { name: "确认应用 (2)" }),
    );

    await waitFor(() =>
      expect(
        within(matrix).getByText(
          "已应用 1 项，1 项未完成，已保留在草稿中可重试。",
        ),
      ).toBeVisible(),
    );
    expect(
      within(matrix).getByRole("list", { name: "变更执行明细" }),
    ).toHaveTextContent("周报助手 · Codex");
    expect(ports.changeSnapshots.batchToggleSkillApp).toHaveBeenCalledTimes(1);
    expect(ports.changeSnapshots.batchToggleSkillApp).toHaveBeenCalledWith({
      operationId: expect.stringMatching(/^[0-9a-f-]{36}$/),
      operations: [
        expect.objectContaining({
          id: "skill-review",
          target: "claude",
          enabled: true,
          expectedIdentity: expect.objectContaining({
            id: "skill-review",
            directory: "skill-review",
            contentHash: "hash-skill-review",
            sourceRevision: "a".repeat(64),
          }),
        }),
        expect.objectContaining({
          id: "skill-weekly",
          target: "codex",
          enabled: true,
          expectedIdentity: expect.objectContaining({
            id: "skill-weekly",
            directory: "skill-weekly",
            contentHash: "hash-skill-weekly",
          }),
        }),
      ],
    });
    const sentOps =
      vi.mocked(ports.changeSnapshots.batchToggleSkillApp).mock.calls[0]?.[0]
        ?.operations ?? [];
    for (const op of sentOps) {
      expect(op.expectedIdentity).not.toHaveProperty("apps");
      expect(op.expectedIdentity).not.toHaveProperty("preconfiguredTargets");
      expect(op.expectedIdentity).not.toHaveProperty("readOnly");
      expect(op.expectedIdentity).not.toHaveProperty("readOnlyTargets");
    }
    expect(getUndoToastsSnapshot()[0]?.snapshotId).toBe(SNAPSHOT_ID);
    // Only the failed cell remains in the draft bar.
    expect(within(matrix).getByTestId("matrix-draft-bar")).toHaveTextContent(
      "待变更 1 项",
    );

    // Clicking a row name jumps straight to its detail view WITHOUT losing matrix draft.
    await user.click(within(matrix).getByRole("button", { name: "周报助手" }));
    expect(
      screen.queryByTestId("resource-assignment-matrix"),
    ).not.toBeInTheDocument();
    expect(
      await screen.findByRole("heading", { name: "周报助手" }),
    ).toBeVisible();
    expect(screen.getByText(/分配矩阵中保留了 1 项未提交草稿/)).toBeVisible();

    // Switching back to matrix restores the retained retry draft.
    await user.click(
      within(switcher).getByRole("button", { name: "分配矩阵" }),
    );
    const matrixAgain = await screen.findByTestId("resource-assignment-matrix");
    expect(
      within(matrixAgain).getByTestId("matrix-draft-bar"),
    ).toHaveTextContent("待变更 1 项");
  });

  it("blocks applying to a Skill whose identity drifted on backend and reports read-only skips honestly", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    let skills: InstalledSkill[] = [
      skillFixture("skill-review", "代码审查", ["codex"]),
      skillFixture("skill-ro", "只读转换", ["codex"]),
    ];

    ports.skills.getInstalled = vi.fn(async () =>
      skills.map((item) => ({
        ...item,
        apps: { ...item.apps },
        readOnlyTargets: [...(item.readOnlyTargets ?? [])],
      })),
    );
    ports.changeSnapshots.batchToggleSkillApp = vi.fn(async () => ({
      snapshotId: null,
    }));

    render(
      <FeatureProvider ports={ports}>
        <SkillsPage />
      </FeatureProvider>,
    );

    await screen.findByRole("heading", { name: "代码审查" });
    await user.click(
      within(
        screen.getByRole("group", { name: "Skills 已安装视图切换" }),
      ).getByRole("button", { name: "分配矩阵" }),
    );

    const matrix = await screen.findByTestId("resource-assignment-matrix");
    await user.click(
      within(matrix).getByRole("checkbox", { name: "代码审查 · Claude Code" }),
    );
    await user.click(
      within(matrix).getByRole("checkbox", { name: "只读转换 · Claude Code" }),
    );

    // Mutate backend state before confirming: skill-review changes contentHash, skill-ro becomes read-only.
    skills = [
      skillFixture("skill-review", "代码审查", ["codex"], [], "hash-replaced"),
      skillFixture("skill-ro", "只读转换", ["codex"], ["claude"]),
    ];

    await user.click(
      within(matrix).getByRole("button", { name: "应用更改 (2)" }),
    );
    await user.click(
      within(matrix).getByRole("button", { name: "确认应用 (2)" }),
    );

    await waitFor(() =>
      expect(
        within(matrix).getByText(
          /已应用 0 项，1 项未完成，1 项因目标只读已跳过/,
        ),
      ).toBeVisible(),
    );
    expect(ports.changeSnapshots.batchToggleSkillApp).not.toHaveBeenCalled();
    const detailList = within(matrix).getByRole("list", {
      name: "变更执行明细",
    });
    expect(detailList).toHaveTextContent("代码审查 · Claude Code");
    expect(detailList).toHaveTextContent("资源内容已变化");
    expect(detailList).toHaveTextContent("只读转换 · Claude Code");
    expect(detailList).toHaveTextContent("只读链接资源，已跳过");
  });

  it("counts write as applied when second readback confirms state after transient first readback failure", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { codex: "installed", "claude-code": "installed" });

    let skills: InstalledSkill[] = [
      skillFixture("skill-review", "代码审查", ["codex"]),
    ];
    let shouldFailFirstPostWriteRead = false;

    ports.skills.getInstalled = vi.fn(async () => {
      if (shouldFailFirstPostWriteRead) {
        shouldFailFirstPostWriteRead = false;
        throw new Error("transient readback error");
      }
      return skills.map((item) => ({ ...item, apps: { ...item.apps } }));
    });
    ports.changeSnapshots.batchToggleSkillApp = vi.fn(async (args) => {
      for (const op of args.operations ?? []) {
        skills = skills.map((item) =>
          item.id === op.id
            ? { ...item, apps: { ...item.apps, [op.target]: op.enabled } }
            : item,
        );
      }
      shouldFailFirstPostWriteRead = true;
      return { snapshotId: "22222222-2222-4222-8222-222222222222" };
    });

    render(
      <FeatureProvider ports={ports}>
        <SkillsPage />
      </FeatureProvider>,
    );

    await screen.findByRole("heading", { name: "代码审查" });
    await user.click(
      within(
        screen.getByRole("group", { name: "Skills 已安装视图切换" }),
      ).getByRole("button", { name: "分配矩阵" }),
    );

    const matrix = await screen.findByTestId("resource-assignment-matrix");
    await user.click(
      within(matrix).getByRole("checkbox", { name: "代码审查 · Claude Code" }),
    );
    await user.click(
      within(matrix).getByRole("button", { name: "应用更改 (1)" }),
    );
    await user.click(
      within(matrix).getByRole("button", { name: "确认应用 (1)" }),
    );

    await waitFor(() =>
      expect(
        within(matrix).getByText("已完成 1 项 Skills 分配变更。"),
      ).toBeVisible(),
    );
    expect(
      within(matrix).queryByText(/已保留在草稿中可重试/),
    ).not.toBeInTheDocument();
    expect(
      within(matrix).queryByTestId("matrix-draft-bar"),
    ).not.toBeInTheDocument();
  });

  it("forwards expectedIdentity to backend and retains draft when backend rejects a TOCTOU conflict", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { codex: "installed", "claude-code": "installed" });

    const skills: InstalledSkill[] = [
      skillFixture("skill-review", "代码审查", ["codex"]),
    ];

    ports.skills.getInstalled = vi.fn(async () =>
      skills.map((item) => ({ ...item, apps: { ...item.apps } })),
    );
    ports.changeSnapshots.batchToggleSkillApp = vi.fn(
      async ({ operationId }) => {
        ports.changeSnapshots.pendingAssignments = vi.fn(async () => [
          {
            operationId: operationId!,
            targetId: "skill.bulk" as const,
            preconfigureOnly: false,
            operations: [
              { id: "skill-review", target: "claude" as const, enabled: true },
            ],
            state: "conflict" as const,
            changedIndices: [],
            missingCount: 0,
            snapshotId: null,
          },
        ]);
        ports.changeSnapshots.acknowledgeAssignment = async () =>
          (await ports.changeSnapshots.pendingAssignments("skill"))[0];
        throw new Error("并发冲突: Skill skill-review");
      },
    );

    render(
      <FeatureProvider ports={ports}>
        <SkillsPage />
      </FeatureProvider>,
    );

    await screen.findByRole("heading", { name: "代码审查" });
    await user.click(
      within(
        screen.getByRole("group", { name: "Skills 已安装视图切换" }),
      ).getByRole("button", { name: "分配矩阵" }),
    );

    const matrix = await screen.findByTestId("resource-assignment-matrix");
    await user.click(
      within(matrix).getByRole("checkbox", { name: "代码审查 · Claude Code" }),
    );
    await user.click(
      within(matrix).getByRole("button", { name: "应用更改 (1)" }),
    );
    await user.click(
      within(matrix).getByRole("button", { name: "确认应用 (1)" }),
    );

    await waitFor(() =>
      expect(
        within(matrix).getByText(
          "已应用 0 项，1 项未完成，已保留在草稿中可重试。",
        ),
      ).toBeVisible(),
    );
    expect(ports.changeSnapshots.batchToggleSkillApp).toHaveBeenCalledWith({
      operationId: expect.stringMatching(/^[0-9a-f-]{36}$/),
      operations: [
        {
          id: "skill-review",
          target: "claude",
          enabled: true,
          expectedIdentity: expect.objectContaining({
            id: "skill-review",
            contentHash: "hash-skill-review",
          }),
        },
      ],
    });
    expect(
      within(matrix).getByRole("list", { name: "变更执行明细" }),
    ).toHaveTextContent("代码审查 · Claude Code");
    expect(within(matrix).getByTestId("matrix-draft-bar")).toHaveTextContent(
      "待变更 1 项",
    );
    expect(getUndoToastsSnapshot()).toHaveLength(0);
  });
});
