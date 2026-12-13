import {
  act,
  cleanup,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useRef, useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  resetBulkAssignmentPendingLocks,
  type BulkAssignmentItem,
  type BulkAssignmentPlan,
} from "@/shared/features/bulk-assignment";
import {
  getUndoToastsSnapshot,
  resetUndoToastStore,
} from "@/shared/features/change-snapshots-ui/undoToastStore";
import { BulkAssignmentDialog } from "@/shared/features/controls/BulkAssignmentDialog";
import { useBulkAssignmentActions } from "@/shared/features/controls/useAssignmentActions";
import type { SkillTargetId } from "@/shared/features/directory";
import { FeatureProvider } from "@/shared/features/provider";
import type { FeaturePorts } from "@/shared/features/ports";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { mockReadiness } from "../pages/mcp/assignmentReadiness";

const UUID_V4_RE =
  /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/u;

function createDeferred<T>() {
  let resolve!: (value: T | PromiseLike<T>) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function makeSkillItem(input: {
  id: string;
  name: string;
  apps: Partial<Record<SkillTargetId, boolean>>;
  readOnly?: boolean;
  readOnlyTargets?: readonly string[];
  preconfiguredTargets?: readonly string[];
  version?: string;
}): BulkAssignmentItem {
  const revision = input.version ?? "a".repeat(64);
  return {
    id: input.id,
    name: input.name,
    verifyLiveState: true,
    version: revision,
    identity: JSON.stringify({
      id: input.id,
      name: input.name,
      directory: input.id,
      sourceRevision: revision,
    }),
    apps: { ...input.apps },
    ...(input.readOnly !== undefined ? { readOnly: input.readOnly } : {}),
    ...(input.readOnlyTargets !== undefined
      ? { readOnlyTargets: [...input.readOnlyTargets] }
      : {}),
    ...(input.preconfiguredTargets !== undefined
      ? { preconfiguredTargets: [...input.preconfiguredTargets] }
      : {}),
  };
}

function WiredSkillsBulkDialog({
  ports,
  items,
  targetInstallStates,
}: {
  ports: FeaturePorts;
  items: BulkAssignmentItem[];
  targetInstallStates: Readonly<Partial<Record<SkillTargetId, boolean>>>;
}) {
  const writeLockRef = useRef(false);
  const [busy, setBusy] = useState(false);
  const actions = useBulkAssignmentActions({
    kind: "Skills",
    assignTargetId: "skill.bulk",
    ports,
    writeLockRef,
    setBusy,
    readItems: async () => items,
    refresh: async () => {},
  });
  return (
    <BulkAssignmentDialog
      kind="Skills"
      items={items}
      originRef={{ current: null }}
      busy={busy}
      targetInstallStates={targetInstallStates}
      onClose={vi.fn()}
      onExecute={actions.onExecute}
      onVerifyUnchanged={actions.onVerifyUnchanged}
      onVerifyPending={actions.onVerifyPending}
      onRefresh={actions.onRefresh}
    />
  );
}

afterEach(() => {
  cleanup();
  resetUndoToastStore();
  resetBulkAssignmentPendingLocks();
});

describe("BulkAssignmentDialog mixed unchanged + read-only verification (#499 AC-1/2)", () => {
  it("verifies only unchanged item A while keeping read-only item B skipped, and blocks false unchanged notice when A drifted externally", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, {
      codex: "installed",
      "claude-code": "not_installed",
    });

    // Real counterexample: Skill A is enabled in library, but its live disk copy was deleted externally;
    // Skill B is a read-only linked projection on codex.
    const verifyAssignment = vi.fn(async () => false);
    const assign = vi.spyOn(ports.changeSnapshots, "assign");
    ports.changeSnapshots.verifyAssignment = verifyAssignment;

    const items: BulkAssignmentItem[] = [
      makeSkillItem({
        id: "skill-a",
        name: "已启用技能 A",
        apps: { codex: true },
        version: "a".repeat(64),
      }),
      makeSkillItem({
        id: "skill-b",
        name: "只读链接技能 B",
        apps: { codex: false },
        readOnly: true,
        readOnlyTargets: ["codex"],
        version: "b".repeat(64),
      }),
    ];

    render(
      <FeatureProvider ports={ports}>
        <WiredSkillsBulkDialog
          ports={ports}
          items={items}
          targetInstallStates={{ codex: true, claude: false }}
        />
      </FeatureProvider>,
    );

    const dialog = within(
      screen.getByRole("dialog", { name: "Skills 批量分配" }),
    );
    expect(dialog.getByRole("combobox", { name: "目标软件" })).toHaveValue(
      "codex",
    );

    await user.click(
      dialog.getByRole("checkbox", { name: "选择 已启用技能 A" }),
    );
    await user.click(
      dialog.getByRole("checkbox", { name: "选择 只读链接技能 B" }),
    );

    // Before preview, must not prematurely claim A is unchanged.
    expect(dialog.getByText(/待核对 1 项 · 只读跳过 1 项/)).toBeVisible();
    expect(dialog.queryByText(/无需更改/)).not.toBeInTheDocument();
    expect(verifyAssignment).not.toHaveBeenCalled();

    await user.click(dialog.getByRole("button", { name: "预览所选 · 2" }));

    const warningNotice = await dialog.findByText(
      "无法核对已保存的配置，未做更改。请刷新后重新预览。",
    );
    expect(warningNotice).toBeVisible();
    expect(warningNotice).toHaveClass("fy-control-notice-warning");

    // Read-only verification runs ONLY for unchanged item A, never for read-only item B.
    expect(verifyAssignment).toHaveBeenCalledTimes(1);
    expect(verifyAssignment).toHaveBeenCalledWith(
      "skill.bulk",
      expect.objectContaining({
        ids: ["skill-a"],
        target: "codex",
        enabled: true,
        operationId: expect.stringMatching(UUID_V4_RE),
        expectedVersions: { "skill-a": "a".repeat(64) },
        expectedIdentities: {
          "skill-a": expect.objectContaining({
            id: "skill-a",
            sourceRevision: "a".repeat(64),
          }),
        },
      }),
    );

    // Must block any success / "无需更改" claim while preserving B as read-only skipped.
    expect(dialog.queryByText(/已保存的配置相同/)).not.toBeInTheDocument();
    expect(dialog.queryByText(/无需更改/)).not.toBeInTheDocument();
    expect(
      dialog.getByText("本次将变更 0 项 · 待核对 1 项 · 只读跳过 1 项"),
    ).toBeVisible();

    const cards = dialog.getAllByRole("article");
    expect(cards).toHaveLength(2);
    expect(
      within(cards[0]).getByText("管理库记录相同，实际配置待核对"),
    ).toBeVisible();
    expect(within(cards[1]).getByText("只读：执行时将拒绝")).toBeVisible();

    // No writes, no snapshot, no Undo Toast.
    expect(dialog.getByRole("button", { name: "确认执行 · 0" })).toBeDisabled();
    expect(assign).not.toHaveBeenCalled();
    expect(getUndoToastsSnapshot()).toHaveLength(0);
  });

  it("confirms A as unchanged only after read-only verification succeeds, keeps B skipped, and invalidates on parent drift", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { codex: "installed" });

    const verifyGate = createDeferred<boolean>();
    const verifyAssignment = vi.fn<
      FeaturePorts["changeSnapshots"]["verifyAssignment"]
    >(async () => verifyGate.promise);
    const assign = vi.spyOn(ports.changeSnapshots, "assign");
    ports.changeSnapshots.verifyAssignment = verifyAssignment;

    const initialItems: BulkAssignmentItem[] = [
      makeSkillItem({
        id: "skill-a",
        name: "已启用技能 A",
        apps: { codex: true },
      }),
      makeSkillItem({
        id: "skill-b",
        name: "只读链接技能 B",
        apps: { codex: false },
        readOnly: true,
        readOnlyTargets: ["codex"],
      }),
    ];

    const { rerender } = render(
      <FeatureProvider ports={ports}>
        <WiredSkillsBulkDialog
          ports={ports}
          items={initialItems}
          targetInstallStates={{ codex: true }}
        />
      </FeatureProvider>,
    );

    const dialog = within(
      screen.getByRole("dialog", { name: "Skills 批量分配" }),
    );
    await user.click(
      dialog.getByRole("checkbox", { name: "选择 已启用技能 A" }),
    );
    await user.click(
      dialog.getByRole("checkbox", { name: "选择 只读链接技能 B" }),
    );
    await user.click(dialog.getByRole("button", { name: "预览所选 · 2" }));

    // While verification is pending, must show checking state (never false unchanged).
    expect(dialog.getByText("正在核对已保存的配置…")).toBeVisible();
    expect(dialog.queryByText(/无需更改/)).not.toBeInTheDocument();
    const pendingCards = dialog.getAllByRole("article");
    expect(
      within(pendingCards[0]).getByText("管理库记录相同，实际配置待核对"),
    ).toBeVisible();
    expect(
      within(pendingCards[1]).getByText("只读：执行时将拒绝"),
    ).toBeVisible();

    await waitFor(() => expect(verifyAssignment).toHaveBeenCalledTimes(1));
    expect(verifyAssignment.mock.calls[0]?.[1]).toEqual(
      expect.objectContaining({
        ids: ["skill-a"],
        target: "codex",
        enabled: true,
      }),
    );

    await act(async () => {
      verifyGate.resolve(true);
      await verifyGate.promise;
    });

    expect(
      await dialog.findByText("已保存的配置相同，无需更改；只读项将跳过。"),
    ).toBeVisible();
    expect(
      dialog.getByText("本次将变更 0 项 · 无需更改 1 项 · 只读跳过 1 项"),
    ).toBeVisible();
    const verifiedCards = dialog.getAllByRole("article");
    expect(
      within(verifiedCards[0]).getByText(
        "无需更改：管理库已记录为目标状态（目标已安装）",
      ),
    ).toBeVisible();
    expect(
      within(verifiedCards[1]).getByText("只读：执行时将拒绝"),
    ).toBeVisible();
    expect(dialog.getByRole("button", { name: "确认执行 · 0" })).toBeDisabled();
    expect(assign).not.toHaveBeenCalled();

    // Parent item state drifts after verification: must immediately invalidate and revoke unchanged claim.
    rerender(
      <FeatureProvider ports={ports}>
        <WiredSkillsBulkDialog
          ports={ports}
          items={[
            makeSkillItem({
              id: "skill-a",
              name: "已启用技能 A",
              apps: { codex: false },
            }),
            initialItems[1],
          ]}
          targetInstallStates={{ codex: true }}
        />
      </FeatureProvider>,
    );

    expect(
      dialog.getByText("无法核对已保存的配置，未做更改。请刷新后重新预览。"),
    ).toBeVisible();
    expect(dialog.queryByText(/已保存的配置相同/)).not.toBeInTheDocument();
    expect(dialog.queryByText(/无需更改/)).not.toBeInTheDocument();
    const driftedCards = dialog.getAllByRole("article");
    expect(
      within(driftedCards[0]).getByText("管理库记录相同，实际配置待核对"),
    ).toBeVisible();
    expect(
      within(driftedCards[1]).getByText("只读：执行时将拒绝"),
    ).toBeVisible();
  });

  it("blocks unchanged notice without leaking raw errors when read-only verification throws", async () => {
    const user = userEvent.setup();
    const onExecute = vi.fn(async () => {});
    const onVerifyUnchanged = vi.fn<
      (plan: BulkAssignmentPlan) => Promise<boolean>
    >(async () => {
      throw new Error("PRIVATE_SKILL_PATH_LEAK");
    });

    render(
      <BulkAssignmentDialog
        kind="Skills"
        originRef={{ current: null }}
        busy={false}
        targetInstallStates={{ codex: true }}
        items={[
          makeSkillItem({
            id: "skill-a",
            name: "已启用技能 A",
            apps: { codex: true },
          }),
          makeSkillItem({
            id: "skill-b",
            name: "只读链接技能 B",
            apps: { codex: true },
            readOnly: true,
            readOnlyTargets: ["codex"],
          }),
        ]}
        onClose={vi.fn()}
        onExecute={onExecute}
        onVerifyUnchanged={onVerifyUnchanged}
      />,
    );

    const dialog = within(
      screen.getByRole("dialog", { name: "Skills 批量分配" }),
    );
    await user.click(dialog.getByRole("button", { name: "选择筛选结果" }));
    await user.click(dialog.getByRole("button", { name: "预览所选 · 2" }));

    expect(
      await dialog.findByText(
        "无法核对已保存的配置，未做更改。请刷新后重新预览。",
      ),
    ).toBeVisible();
    expect(onVerifyUnchanged).toHaveBeenCalledTimes(1);
    expect(
      onVerifyUnchanged.mock.calls[0]?.[0].items.map((item) => item.id),
    ).toEqual(["skill-a"]);
    expect(document.body).not.toHaveTextContent("PRIVATE_SKILL_PATH_LEAK");
    expect(dialog.queryByText(/无需更改/)).not.toBeInTheDocument();
    expect(onExecute).not.toHaveBeenCalled();
  });

  it("ignores stale verification results from an earlier mixed preview", async () => {
    const user = userEvent.setup();
    const firstCheck = createDeferred<boolean>();
    const onVerifyUnchanged = vi
      .fn<(plan: BulkAssignmentPlan) => Promise<boolean>>(async () => false)
      .mockImplementationOnce(() => firstCheck.promise);
    const onExecute = vi.fn(async () => {});

    render(
      <BulkAssignmentDialog
        kind="Skills"
        originRef={{ current: null }}
        busy={false}
        targetInstallStates={{ codex: true }}
        items={[
          makeSkillItem({
            id: "skill-a",
            name: "已启用技能 A",
            apps: { codex: true },
          }),
          makeSkillItem({
            id: "skill-b",
            name: "只读链接技能 B",
            apps: { codex: false },
            readOnly: true,
            readOnlyTargets: ["codex"],
          }),
        ]}
        onClose={vi.fn()}
        onExecute={onExecute}
        onVerifyUnchanged={onVerifyUnchanged}
      />,
    );

    const dialog = within(
      screen.getByRole("dialog", { name: "Skills 批量分配" }),
    );
    await user.click(dialog.getByRole("button", { name: "选择筛选结果" }));
    await user.click(dialog.getByRole("button", { name: "预览所选 · 2" }));
    await waitFor(() => expect(onVerifyUnchanged).toHaveBeenCalledTimes(1));

    await user.click(dialog.getByRole("button", { name: "重新选择" }));
    await user.click(dialog.getByRole("button", { name: "预览所选 · 2" }));

    expect(
      await dialog.findByText(
        "无法核对已保存的配置，未做更改。请刷新后重新预览。",
      ),
    ).toBeVisible();

    await act(async () => {
      firstCheck.resolve(true);
      await firstCheck.promise;
    });

    expect(onVerifyUnchanged).toHaveBeenCalledTimes(2);
    expect(dialog.queryByText(/已保存的配置相同/)).not.toBeInTheDocument();
    expect(dialog.queryByText(/无需更改/)).not.toBeInTheDocument();
    expect(onExecute).not.toHaveBeenCalled();
  });

  it("does not invoke read-only verification for pure read-only batches or batches with executable net changes", async () => {
    const user = userEvent.setup();
    const onExecute = vi.fn(async () => {});
    const onVerifyUnchanged = vi.fn(async () => true);

    render(
      <BulkAssignmentDialog
        kind="Skills"
        originRef={{ current: null }}
        busy={false}
        targetInstallStates={{ codex: true }}
        items={[
          makeSkillItem({
            id: "skill-a",
            name: "已启用技能 A",
            apps: { codex: true },
          }),
          makeSkillItem({
            id: "skill-b",
            name: "只读链接技能 B",
            apps: { codex: false },
            readOnly: true,
            readOnlyTargets: ["codex"],
          }),
          makeSkillItem({
            id: "skill-c",
            name: "待启用技能 C",
            apps: { codex: false },
          }),
        ]}
        onClose={vi.fn()}
        onExecute={onExecute}
        onVerifyUnchanged={onVerifyUnchanged}
      />,
    );

    const dialog = within(
      screen.getByRole("dialog", { name: "Skills 批量分配" }),
    );

    // 1. Pure read-only batch: never verifies, never executes.
    await user.click(
      dialog.getByRole("checkbox", { name: "选择 只读链接技能 B" }),
    );
    await user.click(dialog.getByRole("button", { name: "预览所选 · 1" }));
    expect(
      dialog.getByText("所选条目在当前目标上均为只读，无法写入更改。"),
    ).toBeVisible();
    expect(dialog.getByRole("button", { name: "确认执行 · 0" })).toBeDisabled();
    expect(onVerifyUnchanged).not.toHaveBeenCalled();

    // 2. Mixed batch with net-change item C + unchanged A + read-only B: preserves normal net-change preview path.
    await user.click(dialog.getByRole("button", { name: "重新选择" }));
    await user.click(
      dialog.getByRole("checkbox", { name: "选择 已启用技能 A" }),
    );
    await user.click(
      dialog.getByRole("checkbox", { name: "选择 待启用技能 C" }),
    );
    await user.click(dialog.getByRole("button", { name: "预览所选 · 3" }));

    expect(dialog.getByRole("button", { name: "确认执行 · 1" })).toBeEnabled();
    expect(onVerifyUnchanged).not.toHaveBeenCalled();
    expect(onExecute).not.toHaveBeenCalled();
  });

  it("verifies only unchanged preconfigured items when mixed with read-only targets on uninstalled apps", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { codex: "not_installed" });

    const verifyAssignment = vi.fn(async () => false);
    const assign = vi.spyOn(ports.changeSnapshots, "assign");
    ports.changeSnapshots.verifyAssignment = verifyAssignment;

    render(
      <FeatureProvider ports={ports}>
        <WiredSkillsBulkDialog
          ports={ports}
          targetInstallStates={{ codex: false }}
          items={[
            makeSkillItem({
              id: "skill-a",
              name: "已预配技能 A",
              apps: { codex: false },
              preconfiguredTargets: ["codex"],
            }),
            makeSkillItem({
              id: "skill-b",
              name: "只读链接技能 B",
              apps: { codex: false },
              readOnly: true,
              readOnlyTargets: ["codex"],
            }),
          ]}
        />
      </FeatureProvider>,
    );

    const dialog = within(
      screen.getByRole("dialog", { name: "Skills 批量分配" }),
    );
    await user.click(dialog.getByRole("button", { name: /展开未安装软件/ }));
    await user.selectOptions(
      dialog.getByRole("combobox", { name: "目标软件" }),
      "codex",
    );
    await user.click(dialog.getByRole("button", { name: "选择筛选结果" }));
    await user.click(dialog.getByRole("button", { name: "预览所选 · 2" }));

    expect(
      await dialog.findByText(
        "无法核对已保存的配置，未做更改。请刷新后重新预览。",
      ),
    ).toBeVisible();
    expect(verifyAssignment).toHaveBeenCalledTimes(1);
    expect(verifyAssignment).toHaveBeenCalledWith(
      "skill.bulk",
      expect.objectContaining({
        ids: ["skill-a"],
        target: "codex",
        enabled: true,
        preconfigureOnly: true,
      }),
    );
    expect(dialog.queryByText(/已保存的配置相同/)).not.toBeInTheDocument();
    expect(dialog.queryByText(/无需更改/)).not.toBeInTheDocument();
    const cards = dialog.getAllByRole("article");
    expect(
      within(cards[0]).getByText("管理库记录相同，实际配置待核对"),
    ).toBeVisible();
    expect(within(cards[1]).getByText("只读：执行时将拒绝")).toBeVisible();
    expect(dialog.getByRole("button", { name: "确认执行 · 0" })).toBeDisabled();
    expect(assign).not.toHaveBeenCalled();
  });

  it("verifies only unchanged item A on disable with read-only B and skips verification when target install state is unknown", async () => {
    const user = userEvent.setup();
    const onVerifyUnchanged = vi.fn<
      (plan: BulkAssignmentPlan) => Promise<boolean>
    >(async () => false);
    const onExecute = vi.fn(async () => {});

    const { rerender } = render(
      <BulkAssignmentDialog
        kind="Skills"
        originRef={{ current: null }}
        busy={false}
        targetInstallStates={{ codex: true }}
        items={[
          makeSkillItem({
            id: "skill-a",
            name: "已停用技能 A",
            apps: { codex: false },
          }),
          makeSkillItem({
            id: "skill-b",
            name: "只读链接技能 B",
            apps: { codex: true },
            readOnly: true,
            readOnlyTargets: ["codex"],
          }),
        ]}
        onClose={vi.fn()}
        onExecute={onExecute}
        onVerifyUnchanged={onVerifyUnchanged}
      />,
    );

    const dialog = within(
      screen.getByRole("dialog", { name: "Skills 批量分配" }),
    );
    await user.selectOptions(
      dialog.getByRole("combobox", { name: "分配操作" }),
      "disable",
    );
    await user.click(dialog.getByRole("button", { name: "选择筛选结果" }));
    await user.click(dialog.getByRole("button", { name: "预览所选 · 2" }));

    expect(
      await dialog.findByText(
        "无法核对已保存的配置，未做更改。请刷新后重新预览。",
      ),
    ).toBeVisible();
    expect(onVerifyUnchanged).toHaveBeenCalledTimes(1);
    expect(onVerifyUnchanged.mock.calls[0]?.[0]).toEqual(
      expect.objectContaining({
        target: "codex",
        enabled: false,
        items: [expect.objectContaining({ id: "skill-a" })],
      }),
    );
    expect(dialog.queryByText(/无需更改/)).not.toBeInTheDocument();
    const cards = dialog.getAllByRole("article");
    expect(
      within(cards[0]).getByText("管理库记录相同，实际配置待核对"),
    ).toBeVisible();
    expect(within(cards[1]).getByText("只读：执行时将拒绝")).toBeVisible();

    // Unknown target install state must not call onVerifyUnchanged or claim unchanged.
    await user.click(dialog.getByRole("button", { name: "重新选择" }));
    rerender(
      <BulkAssignmentDialog
        kind="Skills"
        originRef={{ current: null }}
        busy={false}
        targetInstallStates={{}}
        items={[
          makeSkillItem({
            id: "skill-a",
            name: "已停用技能 A",
            apps: { codex: false },
          }),
          makeSkillItem({
            id: "skill-b",
            name: "只读链接技能 B",
            apps: { codex: true },
            readOnly: true,
            readOnlyTargets: ["codex"],
          }),
        ]}
        onClose={vi.fn()}
        onExecute={onExecute}
        onVerifyUnchanged={onVerifyUnchanged}
      />,
    );
    await user.selectOptions(
      dialog.getByRole("combobox", { name: "目标软件" }),
      "codex",
    );
    await user.click(dialog.getByRole("button", { name: "选择筛选结果" }));
    await user.click(dialog.getByRole("button", { name: "预览所选 · 2" }));

    expect(onVerifyUnchanged).toHaveBeenCalledTimes(1);
    expect(
      dialog.getByText("无法核对已保存的配置，未做更改。请刷新后重新预览。"),
    ).toBeVisible();
    expect(dialog.queryByText(/无需更改/)).not.toBeInTheDocument();
    const unknownCards = dialog.getAllByRole("article");
    expect(
      within(unknownCards[0]).getByText("管理库记录相同，实际配置待核对"),
    ).toBeVisible();
    expect(
      within(unknownCards[1]).getByText("只读：执行时将拒绝"),
    ).toBeVisible();
    expect(onExecute).not.toHaveBeenCalled();
  });
});
