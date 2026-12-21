import {
  act,
  cleanup,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import {
  analyzeBulkAssignmentPlan,
  createBulkAssignmentResultTracker,
  executeBatchAssignmentWithSnapshot,
  executeBulkAssignment,
  reconcilePendingAssignment,
  recordBulkAssignmentResult,
  resetBulkAssignmentPendingLocks,
  resolveUndoToastForBulkAssignment,
  selectRetryableBulkAssignmentIds,
  summarizeBulkAssignmentExecution,
  type BulkAssignmentItem,
  type BulkAssignmentPlan,
  type BulkAssignmentResult,
} from "@/shared/features/bulk-assignment";
import { BulkAssignmentDialog } from "@/shared/features/controls/BulkAssignmentDialog";
import { MCP_TARGETS, type SkillTargetId } from "@/shared/features/directory";
import { BulkAssignmentPanel } from "@/shared/ui/BulkAssignmentPanel";

const SYNTHETIC_SNAPSHOT_ID = "44444444-4444-4444-8444-444444444444";

afterEach(() => {
  cleanup();
  resetBulkAssignmentPendingLocks();
});

interface PreviewItemInput {
  id: string;
  name?: string;
  identity?: string;
  apps?: Record<string, boolean | undefined>;
  readOnly?: boolean;
  readOnlyTargets?: readonly string[];
  allowAdoption?: boolean;
  readbackIdentity?: string;
}

function makePreviewItem(input: PreviewItemInput): BulkAssignmentItem {
  const name = input.name ?? input.id;
  return {
    id: input.id,
    name,
    identity:
      input.identity ??
      JSON.stringify({
        id: input.id,
        name,
        kind: "synthetic-mcp",
      }),
    apps: {
      qoderwork: false,
      codex: false,
      claude: false,
      ...input.apps,
    },
    ...(input.readOnly !== undefined ? { readOnly: input.readOnly } : {}),
    ...(input.readOnlyTargets !== undefined
      ? { readOnlyTargets: [...input.readOnlyTargets] }
      : {}),
    ...(input.allowAdoption !== undefined
      ? { allowAdoption: input.allowAdoption }
      : {}),
    ...(input.readbackIdentity !== undefined
      ? { readbackIdentity: input.readbackIdentity }
      : {}),
  };
}

function makePreviewPlan(
  items: BulkAssignmentItem[],
  target: SkillTargetId = "codex",
  enabled = true,
): BulkAssignmentPlan {
  return {
    target,
    enabled,
    items: items.map((item) => ({
      ...item,
      apps: { ...item.apps },
      ...(item.readOnlyTargets
        ? { readOnlyTargets: [...item.readOnlyTargets] }
        : {}),
    })),
  };
}

function createDeferred<T>() {
  let resolve!: (value: T | PromiseLike<T>) => void;
  const promise = new Promise<T>((nextResolve) => {
    resolve = nextResolve;
  });
  return { promise, resolve };
}

describe("BulkAssignment #499 isolated preview baseline contracts (current GREEN)", () => {
  it("performs zero writes when preview is cancelled even after parent items refresh", async () => {
    const user = userEvent.setup();
    const initialItems = [
      makePreviewItem({ id: "memory-demo", apps: { codex: false } }),
      makePreviewItem({ id: "filesystem", apps: { codex: true } }),
    ];
    const onClose = vi.fn();
    const onExecute = vi.fn<
      (
        plan: BulkAssignmentPlan,
        onResult: (result: BulkAssignmentResult) => void,
      ) => Promise<void>
    >(async () => {});

    const { rerender } = render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={initialItems}
        onClose={onClose}
        onExecute={onExecute}
      />,
    );

    await user.selectOptions(
      screen.getByRole("combobox", { name: "目标软件" }),
      "codex",
    );
    await user.click(
      screen.getByRole("checkbox", { name: "选择 memory-demo" }),
    );
    await user.click(screen.getByRole("button", { name: "预览所选 · 1" }));

    expect(screen.getByText(/目标：Codex · 启用 · 1 项/)).toBeInTheDocument();
    expect(onExecute).not.toHaveBeenCalled();

    // Mutating parent props after preview must not mutate or trigger writes on cancel.
    const refreshedItems = [
      makePreviewItem({ id: "memory-demo", apps: { codex: true } }),
      makePreviewItem({ id: "filesystem", apps: { codex: true } }),
    ];
    rerender(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={refreshedItems}
        onClose={onClose}
        onExecute={onExecute}
      />,
    );

    await user.click(screen.getByRole("button", { name: "关闭" }));
    expect(onClose).toHaveBeenCalledOnce();
    expect(onExecute).not.toHaveBeenCalled();
  });

  it("passes frozen preview item apps to onExecute even if parent items mutate before confirmation", async () => {
    const user = userEvent.setup();
    const initialItems = [
      makePreviewItem({ id: "memory-demo", apps: { codex: false } }),
    ];
    const onExecute = vi.fn<
      (
        plan: BulkAssignmentPlan,
        onResult: (result: BulkAssignmentResult) => void,
      ) => Promise<void>
    >(async (plan, onResult) => {
      const [first] = plan.items;
      onResult({ id: first.id, name: first.name, status: "confirmed" });
    });

    const { rerender } = render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={initialItems}
        onClose={vi.fn()}
        onExecute={onExecute}
      />,
    );

    await user.selectOptions(
      screen.getByRole("combobox", { name: "目标软件" }),
      "codex",
    );
    await user.click(
      screen.getByRole("checkbox", { name: "选择 memory-demo" }),
    );
    await user.click(screen.getByRole("button", { name: "预览所选 · 1" }));

    rerender(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={[makePreviewItem({ id: "memory-demo", apps: { codex: true } })]}
        onClose={vi.fn()}
        onExecute={onExecute}
      />,
    );

    await user.click(screen.getByRole("button", { name: "确认执行 · 1" }));
    await waitFor(() =>
      expect(
        screen.queryByRole("button", { name: /确认执行/ }),
      ).not.toBeInTheDocument(),
    );

    expect(onExecute).toHaveBeenCalledOnce();
    const submittedPlan = onExecute.mock.calls[0]?.[0];
    expect(submittedPlan?.target).toBe("codex");
    expect(submittedPlan?.items[0]?.apps.codex).toBe(false);
  });

  it("performs zero writes and creates no snapshot when all items already match target state", async () => {
    const alreadyEnabled = [
      makePreviewItem({ id: "memory-demo", apps: { codex: true } }),
      makePreviewItem({ id: "filesystem", apps: { codex: true } }),
    ];
    const batchMutate = vi.fn(async () => ({
      snapshotId: SYNTHETIC_SNAPSHOT_ID,
    }));
    const batchResults: BulkAssignmentResult[] = [];

    const outcome = await executeBatchAssignmentWithSnapshot(
      makePreviewPlan(alreadyEnabled, "codex", true),
      async () => structuredClone(alreadyEnabled),
      batchMutate,
      (result) => batchResults.push(result),
    );

    expect(batchMutate).not.toHaveBeenCalled();
    expect(outcome.snapshotId).toBeNull();
    expect(outcome.changedCount).toBe(0);
    expect(outcome.results).toHaveLength(2);
    expect(batchResults).toEqual(outcome.results);

    const singleMutate = vi.fn(async () => true);
    const sequentialResults = await executeBulkAssignment(
      makePreviewPlan(alreadyEnabled, "codex", true),
      async () => structuredClone(alreadyEnabled),
      singleMutate,
    );

    expect(singleMutate).not.toHaveBeenCalled();
    expect(sequentialResults).toHaveLength(2);
  });

  it.each(["identity", "apps", "readOnlyTargets", "missing"] as const)(
    "refuses all writes with drift and null snapshot when pre-execution observation drifts: %s",
    async (driftKind) => {
      const planned = [
        makePreviewItem({ id: "memory-demo", apps: { codex: false } }),
        makePreviewItem({ id: "filesystem", apps: { codex: false } }),
      ];
      const live: BulkAssignmentItem[] =
        driftKind === "missing"
          ? [structuredClone(planned[0])]
          : [
              structuredClone(planned[0]),
              {
                ...structuredClone(planned[1]),
                ...(driftKind === "identity"
                  ? {
                      identity: JSON.stringify({
                        id: "filesystem",
                        name: "filesystem",
                        kind: "drifted",
                      }),
                    }
                  : driftKind === "apps"
                    ? { apps: { qoderwork: false, codex: false, claude: true } }
                    : { readOnlyTargets: ["claude"] }),
              },
            ];

      const mutateBatch = vi.fn(async () => ({
        snapshotId: SYNTHETIC_SNAPSHOT_ID,
      }));
      const emitted: BulkAssignmentResult[] = [];

      const outcome = await executeBatchAssignmentWithSnapshot(
        makePreviewPlan(planned, "codex", true),
        async () => structuredClone(live),
        mutateBatch,
        (result) => emitted.push(result),
      );

      expect(mutateBatch).not.toHaveBeenCalled();
      expect(outcome.snapshotId).toBeNull();
      expect(outcome.changedCount).toBe(0);
      expect(outcome.results.map((entry) => entry.status)).toEqual([
        "drift",
        "drift",
      ]);
      expect(emitted).toEqual(outcome.results);
    },
  );

  it("excludes same-value and read-only target items from write payload and counts only newly confirmed net changes", async () => {
    const initial = [
      makePreviewItem({ id: "memory-demo", apps: { codex: false } }),
      makePreviewItem({ id: "filesystem", apps: { codex: true } }),
      makePreviewItem({
        id: "shared-tools",
        apps: { codex: false },
        readOnlyTargets: ["codex"],
      }),
    ];
    let live = structuredClone(initial);
    const mutateBatch = vi.fn(
      async (args: {
        ids: string[];
        target: SkillTargetId;
        enabled: boolean;
        expectedIdentities?: Record<string, Record<string, unknown>>;
      }) => {
        live = live.map((entry) =>
          args.ids.includes(entry.id)
            ? { ...entry, apps: { ...entry.apps, [args.target]: args.enabled } }
            : entry,
        );
        return { snapshotId: SYNTHETIC_SNAPSHOT_ID };
      },
    );

    const outcome = await executeBatchAssignmentWithSnapshot(
      makePreviewPlan(initial, "codex", true),
      async () => structuredClone(live),
      mutateBatch,
    );

    expect(mutateBatch).toHaveBeenCalledExactlyOnceWith({
      ids: ["memory-demo"],
      target: "codex",
      enabled: true,
      expectedIdentities: {
        "memory-demo": {
          id: "memory-demo",
          name: "memory-demo",
          kind: "synthetic-mcp",
        },
      },
    });
    expect(outcome.snapshotId).toBe(SYNTHETIC_SNAPSHOT_ID);
    expect(outcome.changedCount).toBe(1);
    expect(
      outcome.results.find((entry) => entry.id === "memory-demo")?.status,
    ).toBe("confirmed");
    expect(
      outcome.results.find((entry) => entry.id === "shared-tools")?.status,
    ).toBe("read_only");
  });

  it("guards same-tick double confirm, shows read-only refusal before write, never shows completion on drift/read-only, and retries only unfinished items", async () => {
    const user = userEvent.setup();
    const items = [
      makePreviewItem({ id: "memory-demo", apps: { codex: false } }),
      makePreviewItem({
        id: "shared-tools",
        apps: { codex: false },
        readOnlyTargets: ["codex"],
      }),
      makePreviewItem({ id: "drifted-tool", apps: { codex: false } }),
    ];
    const executionGate = createDeferred<void>();
    const onExecute = vi.fn<
      (
        plan: BulkAssignmentPlan,
        onResult: (result: BulkAssignmentResult) => void,
      ) => Promise<void>
    >(async (plan, onResult) => {
      await executionGate.promise;
      expect(plan.target).toBe("codex");
      onResult({ id: "memory-demo", name: "memory-demo", status: "confirmed" });
      onResult({
        id: "shared-tools",
        name: "shared-tools",
        status: "read_only",
      });
      onResult({ id: "drifted-tool", name: "drifted-tool", status: "drift" });
    });

    render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={items}
        onClose={vi.fn()}
        onExecute={onExecute}
      />,
    );

    await user.selectOptions(
      screen.getByRole("combobox", { name: "目标软件" }),
      "codex",
    );
    await user.click(screen.getByRole("button", { name: "选择筛选结果" }));
    await user.click(screen.getByRole("button", { name: "预览所选 · 3" }));

    const previewCards = screen.getAllByRole("article");
    expect(previewCards).toHaveLength(3);
    expect(within(previewCards[0]).getByText("等待确认")).toBeInTheDocument();
    expect(
      within(previewCards[1]).getByText("只读：执行时将拒绝"),
    ).toBeInTheDocument();
    expect(within(previewCards[2]).getByText("等待确认")).toBeInTheDocument();

    const confirmButton = screen.getByRole("button", { name: "确认执行 · 2" });
    act(() => {
      confirmButton.click();
      confirmButton.click();
    });
    expect(onExecute).toHaveBeenCalledTimes(1);

    await act(async () => {
      executionGate.resolve();
      await executionGate.promise;
      await Promise.resolve();
      await Promise.resolve();
    });

    const settledCards = screen.getAllByRole("article");
    expect(
      within(settledCards[0]).getByText("完成：分配已更新"),
    ).toBeInTheDocument();
    expect(
      within(settledCards[1]).getByText("未执行：链接资源或目标只读"),
    ).toBeInTheDocument();
    expect(
      within(settledCards[2]).getByText(
        "未执行：来源或分配状态已变化，请重新预览",
      ),
    ).toBeInTheDocument();

    // Conflicts / drift must never collapse into a "完成" primary action.
    expect(
      screen.queryByRole("button", { name: "完成" }),
    ).not.toBeInTheDocument();

    const retryButton = await screen.findByRole("button", {
      name: "选择未完成项重新预览",
    });
    expect(retryButton).toBeEnabled();
    await user.click(retryButton);

    expect(
      screen.getByRole("checkbox", { name: "选择 memory-demo" }),
    ).not.toBeChecked();
    expect(
      screen.getByRole("checkbox", { name: "选择 shared-tools" }),
    ).toBeChecked();
    expect(
      screen.getByRole("checkbox", { name: "选择 drifted-tool" }),
    ).toBeChecked();
  });

  it("alerts, removes confirm button, requires read-only verification, and locks unreported items when execution throws or omits a planned item", async () => {
    const user = userEvent.setup();
    const items = [
      makePreviewItem({ id: "memory-demo", apps: { codex: false } }),
      makePreviewItem({ id: "filesystem", apps: { codex: false } }),
    ];
    const onExecute = vi.fn<
      (
        plan: BulkAssignmentPlan,
        onResult: (result: BulkAssignmentResult) => void,
      ) => Promise<void>
    >(async (plan, onResult) => {
      const [first] = plan.items;
      onResult({ id: first.id, name: first.name, status: "confirmed" });
      throw new Error("isolated execution failure");
    });

    render(
      <BulkAssignmentDialog
        kind="Skills"
        originRef={{ current: null }}
        busy={false}
        items={items}
        onClose={vi.fn()}
        onExecute={onExecute}
      />,
    );

    await user.click(screen.getByRole("button", { name: "选择筛选结果" }));
    await user.click(screen.getByRole("button", { name: "预览所选 · 2" }));
    await user.click(screen.getByRole("button", { name: "确认执行 · 2" }));

    expect(await screen.findByRole("alert")).toHaveTextContent(
      "读取或执行出错，无法确认分配是否完成。请刷新后重新预览。",
    );
    expect(
      screen.queryByRole("button", { name: "确认执行 · 2" }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "选择未完成项重新预览" }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "仅重试失败项" }),
    ).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "刷新核对" })).toBeEnabled();

    await user.click(screen.getByRole("button", { name: "重新选择" }));
    expect(
      screen.getByRole("checkbox", { name: "选择 filesystem" }),
    ).not.toBeChecked();
    expect(
      screen.getByRole("checkbox", { name: "选择 filesystem" }),
    ).toBeDisabled();
  });
});

describe("BulkAssignment #499 AC-1 & AC-2 defect regression suite (8 fixed reproductions)", () => {
  it("REPRO #499 AC-1 [同名/可见名称]: renders visible labels before selection so same-name items are not blind checkboxes", () => {
    const items = [
      makePreviewItem({
        id: "mcp-local-memory",
        name: "memory-demo",
        apps: { codex: false },
      }),
      makePreviewItem({
        id: "mcp-remote-memory",
        name: "memory-demo",
        apps: { codex: true },
      }),
      makePreviewItem({
        id: "filesystem",
        name: "filesystem",
        apps: { codex: false },
      }),
    ];

    render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={items}
        onClose={vi.fn()}
        onExecute={vi.fn(async () => {})}
      />,
    );

    expect(screen.getByText("filesystem")).toBeVisible();
    expect(screen.getAllByText("memory-demo")).toHaveLength(2);
  });

  it("REPRO #499 AC-1 [同名 id===name 去重]: does not render duplicate name and id lines in preview card when id equals name", async () => {
    const user = userEvent.setup();
    const items = [
      makePreviewItem({
        id: "filesystem",
        name: "filesystem",
        apps: { codex: false },
      }),
    ];

    render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={items}
        onClose={vi.fn()}
        onExecute={vi.fn(async () => {})}
      />,
    );

    await user.click(screen.getByRole("checkbox", { name: "选择 filesystem" }));
    await user.click(screen.getByRole("button", { name: "预览所选 · 1" }));

    const card = screen.getByRole("article");
    expect(within(card).getAllByText("filesystem")).toHaveLength(1);
  });

  it("REPRO #499 AC-1 [重复回调去重]: overwrites duplicate result callbacks by item id without freezing stale status or raising a false failure alert", async () => {
    const user = userEvent.setup();
    const items = [
      makePreviewItem({ id: "memory-demo", apps: { codex: false } }),
    ];
    const onExecute = vi.fn<
      (
        plan: BulkAssignmentPlan,
        onResult: (result: BulkAssignmentResult) => void,
      ) => Promise<void>
    >(async (plan, onResult) => {
      const [first] = plan.items;
      onResult({ id: first.id, name: first.name, status: "failed" });
      onResult({ id: first.id, name: first.name, status: "confirmed" });
    });

    render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={items}
        onClose={vi.fn()}
        onExecute={onExecute}
      />,
    );

    await user.click(
      screen.getByRole("checkbox", { name: "选择 memory-demo" }),
    );
    await user.click(screen.getByRole("button", { name: "预览所选 · 1" }));
    await user.click(screen.getByRole("button", { name: "确认执行 · 1" }));
    await waitFor(() =>
      expect(
        screen.queryByRole("button", { name: /确认执行/ }),
      ).not.toBeInTheDocument(),
    );

    const card = screen.getByRole("article");
    expect(within(card).getByText("完成：分配已更新")).toBeInTheDocument();
    expect(
      within(card).queryByText("失败：可能存在部分写入，请刷新后重新预览"),
    ).not.toBeInTheDocument();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });

  it("REPRO #499 AC-1 [重复回调掩盖漏报]: still raises failure alert when duplicate callbacks for one item leave a sibling item unreported", async () => {
    const user = userEvent.setup();
    const items = [
      makePreviewItem({ id: "memory-demo", apps: { codex: false } }),
      makePreviewItem({ id: "filesystem", apps: { codex: false } }),
    ];
    const onExecute = vi.fn<
      (
        plan: BulkAssignmentPlan,
        onResult: (result: BulkAssignmentResult) => void,
      ) => Promise<void>
    >(async (plan, onResult) => {
      const [first] = plan.items;
      onResult({ id: first.id, name: first.name, status: "confirmed" });
      onResult({ id: first.id, name: first.name, status: "confirmed" });
    });

    render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={items}
        onClose={vi.fn()}
        onExecute={onExecute}
      />,
    );

    await user.click(screen.getByRole("button", { name: "选择筛选结果" }));
    await user.click(screen.getByRole("button", { name: "预览所选 · 2" }));
    await user.click(screen.getByRole("button", { name: "确认执行 · 2" }));
    await waitFor(() =>
      expect(
        screen.queryByRole("button", { name: /确认执行/ }),
      ).not.toBeInTheDocument(),
    );

    expect(screen.getByRole("alert")).toHaveTextContent(
      "读取或执行出错，无法确认分配是否完成。请刷新后重新预览。",
    );
  });

  it("REPRO #499 AC-2 [同值禁提交]: disables execution when all selected items already match the target state", async () => {
    const user = userEvent.setup();
    const items = [
      makePreviewItem({ id: "filesystem", apps: { codex: true } }),
    ];
    const onExecute = vi.fn(async () => {});

    render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={items}
        onClose={vi.fn()}
        onExecute={onExecute}
      />,
    );

    await user.selectOptions(
      screen.getByRole("combobox", { name: "目标软件" }),
      "codex",
    );
    await user.click(screen.getByRole("checkbox", { name: "选择 filesystem" }));

    const previewButton = screen.getByRole("button", { name: /预览/ });
    if (previewButton instanceof HTMLButtonElement && !previewButton.disabled) {
      await user.click(previewButton);
    }

    const confirmButton = screen.queryByRole("button", { name: /确认执行/ });
    if (confirmButton) {
      expect(confirmButton).toBeDisabled();
    } else {
      expect(previewButton).toBeDisabled();
    }
    expect(onExecute).not.toHaveBeenCalled();
  });

  it("REPRO #499 AC-2 [同值状态区分]: does not label an unmutated same-value row as newly mutated confirmed", async () => {
    const alreadyEnabled = [
      makePreviewItem({ id: "filesystem", apps: { codex: true } }),
    ];
    const mutateBatch = vi.fn(async () => ({
      snapshotId: SYNTHETIC_SNAPSHOT_ID,
    }));

    const outcome = await executeBatchAssignmentWithSnapshot(
      makePreviewPlan(alreadyEnabled, "codex", true),
      async () => structuredClone(alreadyEnabled),
      mutateBatch,
    );

    expect(mutateBatch).not.toHaveBeenCalled();
    expect(outcome.changedCount).toBe(0);
    expect(outcome.results[0]?.status).not.toBe("confirmed");
  });

  it("REPRO #499 AC-2 [待确认与状态不可矛盾]: does not emit contradictory non-null snapshotId with changedCount 0 and failed status when post-commit readback throws", async () => {
    const planned = [
      makePreviewItem({ id: "memory-demo", apps: { codex: false } }),
    ];
    let reads = 0;
    const read = vi.fn(async () => {
      reads += 1;
      if (reads === 1) return structuredClone(planned);
      throw new Error("simulated post-commit readback failure");
    });
    const mutateBatch = vi.fn(async () => ({
      snapshotId: SYNTHETIC_SNAPSHOT_ID,
    }));

    const outcome = await executeBatchAssignmentWithSnapshot(
      makePreviewPlan(planned, "codex", true),
      read,
      mutateBatch,
    );

    const hasContradictorySnapshotAndFailure =
      outcome.snapshotId !== null &&
      outcome.changedCount === 0 &&
      outcome.results.every((entry) => entry.status === "failed");

    expect(hasContradictorySnapshotAndFailure).toBe(false);
    expect(outcome.results[0]?.status).not.toBe("failed");
  });

  it("REPRO #499 AC-1 [零失败完成态]: switches primary action to 完成 instead of 选择未完成项重新预览 when every planned item is confirmed", async () => {
    const user = userEvent.setup();
    const items = [
      makePreviewItem({ id: "memory-demo", apps: { codex: false } }),
    ];
    const onExecute = vi.fn<
      (
        plan: BulkAssignmentPlan,
        onResult: (result: BulkAssignmentResult) => void,
      ) => Promise<void>
    >(async (plan, onResult) => {
      const [first] = plan.items;
      onResult({ id: first.id, name: first.name, status: "confirmed" });
    });

    render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={items}
        onClose={vi.fn()}
        onExecute={onExecute}
      />,
    );

    await user.click(
      screen.getByRole("checkbox", { name: "选择 memory-demo" }),
    );
    await user.click(screen.getByRole("button", { name: "预览所选 · 1" }));
    await user.click(screen.getByRole("button", { name: "确认执行 · 1" }));
    await waitFor(() =>
      expect(
        screen.queryByRole("button", { name: /确认执行/ }),
      ).not.toBeInTheDocument(),
    );

    expect(screen.getByText("完成：分配已更新")).toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "选择未完成项重新预览" }),
    ).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "完成" })).toBeEnabled();
  });
});

describe("BulkAssignment #499 AC-1 & AC-2 five-state, reconciliation, and pre-provisioning contracts", () => {
  it("computes mutually exclusive five-state counts across a mixed batch with versioned receipt", async () => {
    const initial = [
      makePreviewItem({ id: "same-val", apps: { codex: true } }),
      makePreviewItem({
        id: "ro-item",
        apps: { codex: false },
        readOnlyTargets: ["codex"],
      }),
      makePreviewItem({ id: "net-ok", apps: { codex: false } }),
      makePreviewItem({ id: "net-pending", apps: { codex: false } }),
      makePreviewItem({ id: "net-failed", apps: { codex: false } }),
    ];
    let live = structuredClone(initial);
    const mutateBatch = vi.fn(async () => {
      live = live.map((entry) =>
        entry.id === "net-ok"
          ? { ...entry, apps: { ...entry.apps, codex: true } }
          : entry,
      );
      return {
        contractVersion: 2,
        operationId: "op-mixed-5state",
        snapshotId: SYNTHETIC_SNAPSHOT_ID,
        items: [
          { id: "net-ok", status: "confirmed" as const },
          {
            id: "net-pending",
            status: "pending_verification" as const,
            verificationReason: "submitted_readback_failed" as const,
          },
          { id: "net-failed", status: "failed" as const },
        ],
      };
    });

    const plan: BulkAssignmentPlan = {
      ...makePreviewPlan(initial, "codex", true),
      operationId: "op-mixed-5state",
    };

    const preview = analyzeBulkAssignmentPlan(
      plan.items,
      plan.target,
      plan.enabled,
    );
    expect(preview.netChangeCount).toBe(3);
    expect(preview.unchangedCount).toBe(1);
    expect(preview.readOnlyCount).toBe(1);
    expect(preview.hasExecutableChanges).toBe(true);

    const outcome = await executeBatchAssignmentWithSnapshot(
      plan,
      async () => structuredClone(live),
      mutateBatch,
    );

    expect(mutateBatch).toHaveBeenCalledTimes(1);
    expect(outcome.submittedCount).toBe(2);
    expect(outcome.unchangedCount).toBe(1);
    expect(outcome.conflictCount).toBe(1);
    expect(outcome.confirmedNetChangedCount).toBe(1);
    expect(outcome.changedCount).toBe(1);
    expect(outcome.pendingVerificationCount).toBe(1);
    expect(outcome.failedCount).toBe(1);
    expect(
      outcome.unchangedCount +
        outcome.conflictCount +
        outcome.confirmedNetChangedCount +
        outcome.pendingVerificationCount +
        outcome.failedCount,
    ).toBe(outcome.results.length);
    expect(outcome.snapshotId).toBe(SYNTHETIC_SNAPSHOT_ID);
    expect(outcome.committedSnapshotId).toBe(SYNTHETIC_SNAPSHOT_ID);
    expect(outcome.canNotifyUndo).toBe(true);
    expect(
      outcome.results.find((entry) => entry.id === "same-val")?.status,
    ).toBe("unchanged");
    expect(
      outcome.results.find((entry) => entry.id === "ro-item")?.status,
    ).toBe("read_only");
    expect(outcome.results.find((entry) => entry.id === "net-ok")?.status).toBe(
      "confirmed",
    );
    expect(
      outcome.results.find((entry) => entry.id === "net-pending"),
    ).toMatchObject({
      status: "pending_verification",
      verificationReason: "submitted_readback_failed",
    });
    expect(
      outcome.results.find((entry) => entry.id === "net-failed")?.status,
    ).toBe("failed");

    const toast = resolveUndoToastForBulkAssignment(plan, outcome, "MCP");
    expect(toast).toEqual({
      snapshotId: SYNTHETIC_SNAPSHOT_ID,
      summary: "已为 Codex 启用 net-ok",
      apps: ["codex"],
      confirmedCount: 1,
    });
  });

  it("marks response-lost mutation throws as pending_verification without auto-retry or false success", async () => {
    const planned = [
      makePreviewItem({ id: "memory-demo", apps: { codex: false } }),
    ];
    const mutateBatch = vi.fn(async () => {
      throw new Error("IPC response dropped");
    });

    const plan: BulkAssignmentPlan = {
      ...makePreviewPlan(planned, "codex", true),
      operationId: "op-response-lost",
    };

    const outcome = await executeBatchAssignmentWithSnapshot(
      plan,
      async () => structuredClone(planned),
      mutateBatch,
    );

    expect(mutateBatch).toHaveBeenCalledTimes(1);
    expect(outcome.snapshotId).toBeNull();
    expect(outcome.committedSnapshotId).toBeNull();
    expect(outcome.changedCount).toBe(0);
    expect(outcome.confirmedNetChangedCount).toBe(0);
    expect(outcome.pendingVerificationCount).toBe(1);
    expect(outcome.failedCount).toBe(0);
    expect(outcome.canNotifyUndo).toBe(false);
    expect(outcome.results[0]).toMatchObject({
      id: "memory-demo",
      status: "pending_verification",
      verificationReason: "response_lost",
    });
    expect(resolveUndoToastForBulkAssignment(plan, outcome, "MCP")).toBeNull();
  });

  it("retains committedSnapshotId while suppressing undo snapshotId when post-commit readback fails", async () => {
    const planned = [
      makePreviewItem({ id: "memory-demo", apps: { codex: false } }),
    ];
    let reads = 0;
    const read = vi.fn(async () => {
      reads += 1;
      if (reads === 1) return structuredClone(planned);
      throw new Error("readback timed out");
    });
    const mutateBatch = vi.fn(async () => ({
      snapshotId: SYNTHETIC_SNAPSHOT_ID,
    }));
    const plan = makePreviewPlan(planned, "codex", true);

    const outcome = await executeBatchAssignmentWithSnapshot(
      plan,
      read,
      mutateBatch,
    );

    expect(mutateBatch).toHaveBeenCalledTimes(1);
    expect(outcome.snapshotId).toBeNull();
    expect(outcome.committedSnapshotId).toBe(SYNTHETIC_SNAPSHOT_ID);
    expect(outcome.changedCount).toBe(0);
    expect(outcome.pendingVerificationCount).toBe(1);
    expect(outcome.canNotifyUndo).toBe(false);
    expect(outcome.results[0]).toMatchObject({
      id: "memory-demo",
      status: "pending_verification",
      verificationReason: "submitted_readback_failed",
    });
    expect(resolveUndoToastForBulkAssignment(plan, outcome, "MCP")).toBeNull();
  });

  it("verifies pending_verification items read-only without re-calling onExecute and transitions to 完成 once confirmed", async () => {
    const user = userEvent.setup();
    const items = [
      makePreviewItem({ id: "memory-demo", apps: { codex: false } }),
    ];
    const onExecute = vi.fn<
      (
        plan: BulkAssignmentPlan,
        onResult: (result: BulkAssignmentResult) => void,
      ) => Promise<void>
    >(async (plan, onResult) => {
      const [first] = plan.items;
      onResult({
        id: first.id,
        name: first.name,
        status: "pending_verification",
        verificationReason: "submitted_readback_failed",
      });
    });
    const onVerifyPending = vi.fn<
      (
        plan: BulkAssignmentPlan,
        pendingIds: readonly string[],
      ) => Promise<readonly BulkAssignmentResult[]>
    >(async (plan, pendingIds) => {
      expect(pendingIds).toEqual(["memory-demo"]);
      return [
        {
          id: "memory-demo",
          name: "memory-demo",
          status: "confirmed",
          target: plan.target,
        },
      ];
    });
    const onClose = vi.fn();

    render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={items}
        onClose={onClose}
        onExecute={onExecute}
        onVerifyPending={onVerifyPending}
      />,
    );

    await user.selectOptions(
      screen.getByRole("combobox", { name: "目标软件" }),
      "codex",
    );
    await user.click(
      screen.getByRole("checkbox", { name: "选择 memory-demo" }),
    );
    await user.click(screen.getByRole("button", { name: "预览所选 · 1" }));
    await user.click(screen.getByRole("button", { name: "确认执行 · 1" }));

    const card = screen.getByRole("article");
    expect(await within(card).findByText(/已提交，待核对/)).toBeInTheDocument();
    expect(screen.getByRole("status")).toHaveTextContent(/已提交，待核对/);
    expect(
      screen.queryByRole("button", { name: "完成" }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "选择未完成项重新预览" }),
    ).not.toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "刷新核对" }));
    expect(onVerifyPending).toHaveBeenCalledTimes(1);
    expect(onExecute).toHaveBeenCalledTimes(1);

    const doneButton = await screen.findByRole("button", { name: "完成" });
    expect(doneButton).toBeEnabled();
    await user.click(doneButton);
    expect(onClose).toHaveBeenCalledOnce();
  });

  it("separates pending_verification from failed items and retries only failed items", async () => {
    const user = userEvent.setup();
    const items = [
      makePreviewItem({ id: "pending-item", apps: { codex: false } }),
      makePreviewItem({ id: "failed-item", apps: { codex: false } }),
      makePreviewItem({ id: "done-item", apps: { codex: false } }),
    ];
    const onExecute = vi.fn<
      (
        plan: BulkAssignmentPlan,
        onResult: (result: BulkAssignmentResult) => void,
      ) => Promise<void>
    >(async (plan, onResult) => {
      onResult({
        id: "pending-item",
        name: "pending-item",
        status: "pending_verification",
        verificationReason: "response_lost",
        target: plan.target,
      });
      onResult({
        id: "failed-item",
        name: "failed-item",
        status: "failed",
        target: plan.target,
      });
      onResult({
        id: "done-item",
        name: "done-item",
        status: "confirmed",
        target: plan.target,
      });
    });

    render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={items}
        onClose={vi.fn()}
        onExecute={onExecute}
      />,
    );

    await user.selectOptions(
      screen.getByRole("combobox", { name: "目标软件" }),
      "codex",
    );
    await user.click(screen.getByRole("button", { name: "选择筛选结果" }));
    await user.click(screen.getByRole("button", { name: "预览所选 · 3" }));
    await user.click(screen.getByRole("button", { name: "确认执行 · 3" }));

    const cards = screen.getAllByRole("article");
    expect(await within(cards[0]).findByText(/结果待核对/)).toBeInTheDocument();
    expect(screen.getByRole("status")).toHaveTextContent(/结果待核对/);
    expect(
      screen.queryByRole("button", { name: "完成" }),
    ).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "刷新核对" })).toBeEnabled();

    await user.click(screen.getByRole("button", { name: "仅重试失败项" }));
    expect(
      screen.getByRole("checkbox", { name: "选择 pending-item" }),
    ).not.toBeChecked();
    expect(
      screen.getByRole("checkbox", { name: "选择 pending-item" }),
    ).toBeDisabled();
    expect(
      screen.getByRole("checkbox", { name: "选择 done-item" }),
    ).not.toBeChecked();
    expect(
      screen.getByRole("checkbox", { name: "选择 failed-item" }),
    ).toBeChecked();
  });

  it("never shows 完成 when every planned item resolves as conflict", async () => {
    const user = userEvent.setup();
    const items = [
      makePreviewItem({ id: "alpha", apps: { codex: false } }),
      makePreviewItem({ id: "beta", apps: { codex: false } }),
    ];
    const onExecute = vi.fn<
      (
        plan: BulkAssignmentPlan,
        onResult: (result: BulkAssignmentResult) => void,
      ) => Promise<void>
    >(async (plan, onResult) => {
      onResult({
        id: "alpha",
        name: "alpha",
        status: "conflict",
        target: plan.target,
      });
      onResult({
        id: "beta",
        name: "beta",
        status: "conflict",
        target: plan.target,
      });
    });

    render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={items}
        onClose={vi.fn()}
        onExecute={onExecute}
      />,
    );

    await user.selectOptions(
      screen.getByRole("combobox", { name: "目标软件" }),
      "codex",
    );
    await user.click(screen.getByRole("button", { name: "选择筛选结果" }));
    await user.click(screen.getByRole("button", { name: "预览所选 · 2" }));
    await user.click(screen.getByRole("button", { name: "确认执行 · 2" }));

    expect(await screen.findByText(/存在冲突或只读项/)).toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "完成" }),
    ).not.toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "选择未完成项重新预览" }),
    ).toBeEnabled();
  });

  it("tracks duplicate and out-of-plan callbacks per (resourceId, target) without masking unreported items", () => {
    const plan = makePreviewPlan(
      [
        makePreviewItem({ id: "alpha", apps: { codex: false } }),
        makePreviewItem({ id: "beta", apps: { codex: false } }),
      ],
      "codex",
      true,
    );

    let tracker = createBulkAssignmentResultTracker(plan);
    tracker = recordBulkAssignmentResult(tracker, {
      id: "alpha",
      name: "alpha",
      status: "failed",
      target: "codex",
    });
    tracker = recordBulkAssignmentResult(tracker, {
      id: "alpha",
      name: "alpha",
      status: "confirmed",
      target: "codex",
    });
    // Wrong-target callback for beta must be rejected as unexpected, never confirming codex.
    tracker = recordBulkAssignmentResult(tracker, {
      id: "beta",
      name: "beta",
      status: "confirmed",
      target: "claude",
    });

    const summary = summarizeBulkAssignmentExecution(plan, tracker, false);
    expect(summary.confirmedNetChangedCount).toBe(1);
    expect(summary.failedCount).toBe(0);
    expect(summary.duplicateCallbackCount).toBe(1);
    expect(summary.unexpectedCallbackCount).toBe(1);
    expect(summary.unreportedItemIds).toEqual(["beta"]);
    expect(summary.hasError).toBe(true);
    expect(summary.allSettledComplete).toBe(false);
  });

  it("disambiguates same-name items with visible IDs so selecting one targets only that ID", async () => {
    const user = userEvent.setup();
    const items = [
      makePreviewItem({
        id: "mcp-local-memory",
        name: "memory-demo",
        apps: { codex: false },
      }),
      makePreviewItem({
        id: "mcp-remote-memory",
        name: "memory-demo",
        apps: { codex: false },
      }),
    ];
    const onExecute = vi.fn<
      (
        plan: BulkAssignmentPlan,
        onResult: (result: BulkAssignmentResult) => void,
      ) => Promise<void>
    >(async (plan, onResult) => {
      for (const item of plan.items) {
        onResult({ id: item.id, name: item.name, status: "confirmed" });
      }
    });

    render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={items}
        onClose={vi.fn()}
        onExecute={onExecute}
      />,
    );

    expect(screen.getByText("mcp-local-memory")).toBeVisible();
    expect(screen.getByText("mcp-remote-memory")).toBeVisible();

    await user.click(
      screen.getByRole("checkbox", {
        name: "选择 memory-demo (mcp-remote-memory)",
      }),
    );
    await user.click(screen.getByRole("button", { name: "预览所选 · 1" }));

    const card = screen.getByRole("article");
    expect(within(card).getByText("memory-demo")).toBeVisible();
    expect(within(card).getByText("mcp-remote-memory")).toBeVisible();

    await user.click(screen.getByRole("button", { name: "确认执行 · 1" }));
    await waitFor(() => expect(onExecute).toHaveBeenCalledOnce());
    expect(onExecute.mock.calls[0]?.[0].items.map((item) => item.id)).toEqual([
      "mcp-remote-memory",
    ]);
  });

  it("collapses uninstalled targets by default, requires explicit preconfigure opt-in, and distinguishes pending vs saved preconfiguration badges", async () => {
    const user = userEvent.setup();
    const items = [
      makePreviewItem({
        id: "memory-demo",
        apps: { codex: false, claude: false },
      }),
    ];
    const onExecute = vi.fn<
      (
        plan: BulkAssignmentPlan,
        onResult: (result: BulkAssignmentResult) => void,
      ) => Promise<void>
    >(async (plan, onResult) => {
      for (const item of plan.items) {
        onResult({
          id: item.id,
          name: item.name,
          status: "confirmed",
          preconfiguredOnly: plan.preconfigureOnly,
        });
      }
    });

    render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={items}
        targetInstallStates={{
          codex: true,
          claude: false,
          qoderwork: false,
          "trae-work": false,
          workbuddy: false,
          grokbuild: false,
          opencode: false,
        }}
        onClose={vi.fn()}
        onExecute={onExecute}
      />,
    );

    const targetSelect = screen.getByRole("combobox", { name: "目标软件" });
    expect(targetSelect).toHaveValue("codex");
    expect(
      within(targetSelect).queryByRole("option", { name: /Claude Code/ }),
    ).not.toBeInTheDocument();

    await user.click(
      screen.getByRole("button", { name: /展开未安装软件（6 个/ }),
    );
    await user.selectOptions(targetSelect, "claude");
    expect(screen.queryByText(/已保存预配置/)).not.toBeInTheDocument();
    expect(screen.getByText("未安装（仅预配置）")).toBeVisible();

    await user.click(
      screen.getByRole("checkbox", { name: "选择 memory-demo" }),
    );
    await user.click(screen.getByRole("button", { name: "预览所选 · 1" }));
    expect(screen.queryByText(/已保存预配置/)).not.toBeInTheDocument();
    expect(screen.getByText("待保存预配置（未安装）")).toBeVisible();

    const confirmButton = screen.getByRole("button", { name: "确认执行 · 1" });
    expect(confirmButton).toBeDisabled();
    expect(onExecute).not.toHaveBeenCalled();

    await user.click(screen.getByRole("checkbox", { name: "仅保存预配置" }));
    expect(confirmButton).toBeEnabled();
    await user.click(confirmButton);

    await waitFor(() => expect(onExecute).toHaveBeenCalledOnce());
    expect(onExecute.mock.calls[0]?.[0].preconfigureOnly).toBe(true);
    expect(
      await screen.findByText(/已保存预配置（未安装）：仅写入管理库/),
    ).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "完成" })).toBeEnabled();
  });

  it("renders read-only disabled controls and collapsed uninstalled targets in BulkAssignmentPanel without claiming preconfiguration is already saved", async () => {
    const user = userEvent.setup();
    const onToggle = vi.fn();

    render(
      <BulkAssignmentPanel
        targets={MCP_TARGETS.map((target) => ({
          ...target,
          installed: target.id === "codex" || target.id === "claude",
          readOnly: target.id === "claude",
        }))}
        onToggle={onToggle}
      />,
    );

    expect(screen.getByText("Codex")).toBeVisible();
    expect(screen.getByText("Claude Code")).toBeVisible();
    expect(screen.getByText("只读（不可写）")).toBeVisible();
    expect(screen.queryByText("WorkBuddy")).not.toBeInTheDocument();

    const claudeRow = screen
      .getByText("Claude Code")
      .closest(".fy-feature-bulk-row") as HTMLElement;
    expect(
      within(claudeRow).getByRole("button", { name: "全开" }),
    ).toBeDisabled();
    expect(
      within(claudeRow).getByRole("button", { name: "全关" }),
    ).toBeDisabled();

    await user.click(
      screen.getByRole("button", { name: /展开未安装软件（5 个/ }),
    );
    expect(screen.getByText("WorkBuddy")).toBeVisible();
    expect(screen.queryByText(/已保存预配置/)).not.toBeInTheDocument();
    expect(screen.getAllByText("未安装（仅预配置）")).toHaveLength(5);
  });

  it("reconciles pending_verification items read-only by operationId without writes", async () => {
    const baseline = [
      makePreviewItem({ id: "alpha", apps: { codex: false } }),
      makePreviewItem({ id: "beta", apps: { codex: false } }),
      makePreviewItem({ id: "gamma", apps: { codex: false } }),
    ];
    const plan: BulkAssignmentPlan = {
      ...makePreviewPlan(baseline, "codex", true),
      operationId: "op-reconcile-1",
    };

    const live: BulkAssignmentItem[] = [
      {
        ...structuredClone(baseline[0]),
        apps: { ...baseline[0].apps, codex: true },
      },
      {
        ...structuredClone(baseline[1]),
        identity: JSON.stringify({ drifted: true }),
      },
      structuredClone(baseline[2]),
    ];

    const reconciled = await reconcilePendingAssignment(
      plan,
      ["alpha", "beta", "gamma"],
      async () => structuredClone(live),
      async (operationId) => {
        expect(operationId).toBe("op-reconcile-1");
        return {
          operationId,
          snapshotId: SYNTHETIC_SNAPSHOT_ID,
          items: [
            { id: "alpha", status: "confirmed" },
            { id: "beta", status: "confirmed" },
            { id: "gamma", status: "failed" },
          ],
        };
      },
    );

    expect(reconciled.map((entry) => [entry.id, entry.status])).toEqual([
      ["alpha", "confirmed"],
      ["beta", "conflict"],
      ["gamma", "failed"],
    ]);
  });
});

describe("BulkAssignment #499 independent review rework regression contracts (Issues 1-5)", () => {
  it("[Issue 1] treats unreported items as pending verification, excludes them from retry selection, verifies them via onVerifyPending, and keeps pending keys locked across 重新选择 and 仅重试失败项", async () => {
    const user = userEvent.setup();
    const items = [
      makePreviewItem({
        id: "proven-failed",
        apps: { codex: false, claude: false },
      }),
      makePreviewItem({
        id: "unreported-item",
        apps: { codex: false, claude: false },
      }),
      makePreviewItem({
        id: "done-item",
        apps: { codex: false, claude: false },
      }),
    ];

    // Pure contract check: unreported items count as pending verification and are never retry-selected.
    const unitPlan = makePreviewPlan(items, "codex", true);
    let tracker = createBulkAssignmentResultTracker(unitPlan);
    tracker = recordBulkAssignmentResult(tracker, {
      id: "proven-failed",
      name: "proven-failed",
      status: "failed",
      target: "codex",
    });
    tracker = recordBulkAssignmentResult(tracker, {
      id: "done-item",
      name: "done-item",
      status: "confirmed",
      target: "codex",
    });
    const summary = summarizeBulkAssignmentExecution(unitPlan, tracker, false);
    expect(summary.unreportedItemIds).toEqual(["unreported-item"]);
    expect(summary.pendingVerificationCount).toBe(1);
    expect(summary.responseLostCount).toBe(1);
    expect(
      selectRetryableBulkAssignmentIds(unitPlan, tracker, "unfinished"),
    ).toEqual(["proven-failed"]);
    expect(
      selectRetryableBulkAssignmentIds(unitPlan, tracker, "failed_only"),
    ).toEqual(["proven-failed"]);

    const onExecute = vi.fn<
      (
        plan: BulkAssignmentPlan,
        onResult: (result: BulkAssignmentResult) => void,
      ) => Promise<void>
    >(async (plan, onResult) => {
      onResult({
        id: "proven-failed",
        name: "proven-failed",
        status: "failed",
        target: plan.target,
      });
      onResult({
        id: "done-item",
        name: "done-item",
        status: "confirmed",
        target: plan.target,
      });
      // Intentionally omit `unreported-item` to simulate missing row receipt.
    });
    const onVerifyPending = vi.fn<
      (
        plan: BulkAssignmentPlan,
        pendingIds: readonly string[],
      ) => Promise<readonly BulkAssignmentResult[]>
    >(async (plan, pendingIds) => {
      expect(pendingIds).toEqual(["unreported-item"]);
      return [
        {
          id: "unreported-item",
          name: "unreported-item",
          status: "confirmed",
          target: plan.target,
        },
      ];
    });

    render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={items}
        onClose={vi.fn()}
        onExecute={onExecute}
        onVerifyPending={onVerifyPending}
      />,
    );

    await user.selectOptions(
      screen.getByRole("combobox", { name: "目标软件" }),
      "codex",
    );
    await user.click(screen.getByRole("button", { name: "选择筛选结果" }));
    await user.click(screen.getByRole("button", { name: "预览所选 · 3" }));
    await user.click(screen.getByRole("button", { name: "确认执行 · 3" }));

    expect(
      await screen.findByRole("button", { name: "刷新核对" }),
    ).toBeEnabled();
    expect(
      screen.queryByRole("button", { name: "选择未完成项重新预览" }),
    ).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "仅重试失败项" })).toBeEnabled();

    // Clicking "仅重试失败项" pre-selects ONLY proven-failed and retains the lock on (unreported-item, codex).
    await user.click(screen.getByRole("button", { name: "仅重试失败项" }));
    expect(
      screen.getByRole("checkbox", { name: "选择 proven-failed" }),
    ).toBeChecked();
    expect(
      screen.getByRole("checkbox", { name: "选择 done-item" }),
    ).not.toBeChecked();
    const lockedBox = screen.getByRole("checkbox", {
      name: "选择 unreported-item",
    });
    expect(lockedBox).not.toBeChecked();
    expect(lockedBox).toBeDisabled();

    // Select-filtered must not bypass the lock on (unreported-item, codex).
    await user.click(screen.getByRole("button", { name: "选择筛选结果" }));
    expect(lockedBox).not.toBeChecked();
    expect(lockedBox).toBeDisabled();

    // Lock is scoped by (resourceId, target): switching to claude allows selecting unreported-item on claude,
    // and switching back to codex keeps it locked.
    await user.selectOptions(
      screen.getByRole("combobox", { name: "目标软件" }),
      "claude",
    );
    expect(
      screen.getByRole("checkbox", { name: "选择 unreported-item" }),
    ).toBeEnabled();
    await user.selectOptions(
      screen.getByRole("combobox", { name: "目标软件" }),
      "codex",
    );
    expect(
      screen.getByRole("checkbox", { name: "选择 unreported-item" }),
    ).toBeDisabled();

    // Read-only verification from the selection screen unlocks the verified key without re-executing writes.
    await user.click(screen.getByRole("button", { name: "刷新核对" }));
    await waitFor(() => expect(onVerifyPending).toHaveBeenCalledTimes(1));
    expect(onExecute).toHaveBeenCalledTimes(1);
    expect(
      screen.getByRole("checkbox", { name: "选择 unreported-item" }),
    ).toBeEnabled();
  });

  it("[Issue 1] retains pending_verification lock when clicking 重新选择 directly and verifies unreported items on the preview screen", async () => {
    const user = userEvent.setup();
    const items = [
      makePreviewItem({ id: "missing-receipt", apps: { codex: false } }),
    ];
    const onExecute = vi.fn<
      (
        plan: BulkAssignmentPlan,
        onResult: (result: BulkAssignmentResult) => void,
      ) => Promise<void>
    >(async () => {
      // Omit all item callbacks.
    });
    const onVerifyPending = vi.fn<
      (
        plan: BulkAssignmentPlan,
        pendingIds: readonly string[],
      ) => Promise<readonly BulkAssignmentResult[]>
    >(async (plan, pendingIds) => {
      expect(pendingIds).toEqual(["missing-receipt"]);
      return [
        {
          id: "missing-receipt",
          name: "missing-receipt",
          status: "confirmed",
          target: plan.target,
        },
      ];
    });

    render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={items}
        onClose={vi.fn()}
        onExecute={onExecute}
        onVerifyPending={onVerifyPending}
      />,
    );

    await user.selectOptions(
      screen.getByRole("combobox", { name: "目标软件" }),
      "codex",
    );
    await user.click(
      screen.getByRole("checkbox", { name: "选择 missing-receipt" }),
    );
    await user.click(screen.getByRole("button", { name: "预览所选 · 1" }));
    await user.click(screen.getByRole("button", { name: "确认执行 · 1" }));

    // Clicking "重新选择" must NOT clear the pending lock or allow re-previewing the unverified key.
    await user.click(screen.getByRole("button", { name: "重新选择" }));
    const checkbox = screen.getByRole("checkbox", {
      name: "选择 missing-receipt",
    });
    expect(checkbox).not.toBeChecked();
    expect(checkbox).toBeDisabled();
    expect(screen.getByRole("button", { name: "预览所选 · 0" })).toBeDisabled();

    // Re-verifying unlocks it; also verify direct preview-screen verification on unreported items.
    await user.click(screen.getByRole("button", { name: "刷新核对" }));
    await waitFor(() => expect(onVerifyPending).toHaveBeenCalledTimes(1));
    expect(checkbox).toBeEnabled();

    await user.click(checkbox);
    await user.click(screen.getByRole("button", { name: "预览所选 · 1" }));
    await user.click(screen.getByRole("button", { name: "确认执行 · 1" }));
    await user.click(await screen.findByRole("button", { name: "刷新核对" }));
    await waitFor(() => expect(onVerifyPending).toHaveBeenCalledTimes(2));
    expect(await screen.findByRole("button", { name: "完成" })).toBeEnabled();
  });

  it("[Issue 2] stops accepting onResult after settlement and prevents stale run A callbacks from overwriting retry run B conflict", async () => {
    const user = userEvent.setup();
    const items = [makePreviewItem({ id: "alpha", apps: { codex: false } })];
    let staleOnResultA: ((result: BulkAssignmentResult) => void) | null = null;
    let callCount = 0;

    const onExecute = vi.fn<
      (
        plan: BulkAssignmentPlan,
        onResult: (result: BulkAssignmentResult) => void,
      ) => Promise<void>
    >(async (plan, onResult) => {
      callCount += 1;
      if (callCount === 1) {
        staleOnResultA = onResult;
        onResult({
          id: "alpha",
          name: "alpha",
          status: "failed",
          target: plan.target,
        });
        return;
      }
      onResult({
        id: "alpha",
        name: "alpha",
        status: "conflict",
        target: plan.target,
      });
    });

    render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={items}
        onClose={vi.fn()}
        onExecute={onExecute}
      />,
    );

    await user.selectOptions(
      screen.getByRole("combobox", { name: "目标软件" }),
      "codex",
    );
    await user.click(screen.getByRole("checkbox", { name: "选择 alpha" }));
    await user.click(screen.getByRole("button", { name: "预览所选 · 1" }));
    await user.click(screen.getByRole("button", { name: "确认执行 · 1" }));

    expect(
      await screen.findByText("失败：可能存在部分写入，请刷新后重新预览"),
    ).toBeInTheDocument();

    // Late callback from Run A after settlement must be ignored immediately.
    act(() => {
      staleOnResultA?.({
        id: "alpha",
        name: "alpha",
        status: "confirmed",
        target: "codex",
      });
    });
    expect(
      screen.getByText("失败：可能存在部分写入，请刷新后重新预览"),
    ).toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "完成" }),
    ).not.toBeInTheDocument();

    // Retry Run B resolves as conflict; Run A's stale callback must never overwrite Run B's conflict into 完成.
    await user.click(
      screen.getByRole("button", { name: "选择未完成项重新预览" }),
    );
    await user.click(screen.getByRole("button", { name: "预览所选 · 1" }));
    await user.click(screen.getByRole("button", { name: "确认执行 · 1" }));

    expect(
      await screen.findByText(/冲突：配置有变化或目标受限/),
    ).toBeInTheDocument();
    act(() => {
      staleOnResultA?.({
        id: "alpha",
        name: "alpha",
        status: "confirmed",
        target: "codex",
      });
    });
    expect(screen.getByText(/冲突：配置有变化或目标受限/)).toBeInTheDocument();
    expect(screen.queryByText("完成：分配已更新")).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "完成" }),
    ).not.toBeInTheDocument();
  });

  it("[Issue 2] scopes onVerifyPending updates strictly to requested pendingIds and matching target", async () => {
    const user = userEvent.setup();
    const items = [
      makePreviewItem({ id: "pending-item", apps: { codex: false } }),
      makePreviewItem({ id: "conflict-item", apps: { codex: false } }),
      makePreviewItem({ id: "failed-item", apps: { codex: false } }),
    ];
    const onExecute = vi.fn<
      (
        plan: BulkAssignmentPlan,
        onResult: (result: BulkAssignmentResult) => void,
      ) => Promise<void>
    >(async (plan, onResult) => {
      onResult({
        id: "pending-item",
        name: "pending-item",
        status: "pending_verification",
        verificationReason: "response_lost",
        target: plan.target,
      });
      onResult({
        id: "conflict-item",
        name: "conflict-item",
        status: "conflict",
        target: plan.target,
      });
      onResult({
        id: "failed-item",
        name: "failed-item",
        status: "failed",
        target: plan.target,
      });
    });

    let verifyCalls = 0;
    const onVerifyPending = vi.fn<
      (
        plan: BulkAssignmentPlan,
        pendingIds: readonly string[],
      ) => Promise<readonly BulkAssignmentResult[]>
    >(async (plan, pendingIds) => {
      verifyCalls += 1;
      expect(pendingIds).toEqual(["pending-item"]);
      if (verifyCalls === 1) {
        // Out-of-scope IDs and wrong-target results must all be rejected.
        return [
          {
            id: "conflict-item",
            name: "conflict-item",
            status: "confirmed",
            target: plan.target,
          },
          {
            id: "failed-item",
            name: "failed-item",
            status: "confirmed",
            target: plan.target,
          },
          {
            id: "pending-item",
            name: "pending-item",
            status: "confirmed",
            target: "claude",
          },
        ];
      }
      return [
        {
          id: "pending-item",
          name: "pending-item",
          status: "confirmed",
          target: plan.target,
        },
        {
          id: "conflict-item",
          name: "conflict-item",
          status: "confirmed",
          target: plan.target,
        },
      ];
    });

    render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={items}
        onClose={vi.fn()}
        onExecute={onExecute}
        onVerifyPending={onVerifyPending}
      />,
    );

    await user.selectOptions(
      screen.getByRole("combobox", { name: "目标软件" }),
      "codex",
    );
    await user.click(screen.getByRole("button", { name: "选择筛选结果" }));
    await user.click(screen.getByRole("button", { name: "预览所选 · 3" }));
    await user.click(screen.getByRole("button", { name: "确认执行 · 3" }));

    await user.click(await screen.findByRole("button", { name: "刷新核对" }));
    await waitFor(() => expect(onVerifyPending).toHaveBeenCalledTimes(1));

    let cards = screen.getAllByRole("article");
    expect(within(cards[0]).getByText(/结果待核对/)).toBeInTheDocument();
    expect(within(cards[1]).getByText(/冲突：/)).toBeInTheDocument();
    expect(within(cards[2]).getByText(/失败：/)).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "刷新核对" }));
    await waitFor(() => expect(onVerifyPending).toHaveBeenCalledTimes(2));

    cards = screen.getAllByRole("article");
    expect(within(cards[0]).getByText("完成：分配已更新")).toBeInTheDocument();
    expect(within(cards[1]).getByText(/冲突：/)).toBeInTheDocument();
    expect(within(cards[2]).getByText(/失败：/)).toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "完成" }),
    ).not.toBeInTheDocument();
  });

  it("[Issue 3] avoids 已保存预配置 when empty/unsubmitted/all-failed, avoids 已启用 for uninstalled library true, and sizes confirm button by netChangeCount", async () => {
    const user = userEvent.setup();

    // 1. Empty items on uninstalled target must never display 已保存预配置.
    const emptyRender = render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={[]}
        targetInstallStates={{
          qoderwork: false,
          "trae-work": false,
          workbuddy: false,
          grokbuild: false,
          codex: false,
          claude: false,
          opencode: false,
        }}
        onClose={vi.fn()}
        onExecute={vi.fn(async () => {})}
      />,
    );
    expect(screen.queryByText(/已保存预配置/)).not.toBeInTheDocument();
    emptyRender.unmount();

    // Saved preference and active assignment are independent.
    const items = [
      {
        ...makePreviewItem({
          id: "pre-saved-item",
          apps: { codex: true, claude: false },
        }),
        preconfiguredTargets: ["claude"],
      },
      makePreviewItem({
        id: "ro-item",
        apps: { codex: false, claude: false },
        readOnlyTargets: ["codex"],
      }),
      makePreviewItem({
        id: "net-item-1",
        apps: { codex: false, claude: false },
      }),
      makePreviewItem({
        id: "net-item-2",
        apps: { codex: false, claude: false },
      }),
    ];
    const onExecute = vi.fn<
      (
        plan: BulkAssignmentPlan,
        onResult: (result: BulkAssignmentResult) => void,
      ) => Promise<void>
    >(async (plan, onResult) => {
      for (const item of plan.items) {
        onResult({
          id: item.id,
          name: item.name,
          status: "failed",
          target: plan.target,
        });
      }
    });

    render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={items}
        targetInstallStates={{
          codex: true,
          claude: false,
          qoderwork: false,
          "trae-work": false,
          workbuddy: false,
          grokbuild: false,
          opencode: false,
        }}
        onClose={vi.fn()}
        onExecute={onExecute}
      />,
    );

    // 3. Mixed selection on installed codex: 1 same-value + 1 read-only + 2 net changes => confirm button shows netChangeCount (2).
    await user.click(screen.getByRole("button", { name: "选择筛选结果" }));
    await user.click(screen.getByRole("button", { name: "预览所选 · 4" }));
    expect(screen.getByRole("button", { name: "确认执行 · 2" })).toBeEnabled();
    expect(
      screen.queryByRole("button", { name: "确认执行 · 4" }),
    ).not.toBeInTheDocument();

    // Switch back to selection and inspect uninstalled claude.
    await user.click(screen.getByRole("button", { name: "重新选择" }));
    await user.click(screen.getByRole("button", { name: "清空选择" }));
    await user.click(
      screen.getByRole("button", { name: /展开未安装软件（6 个/ }),
    );
    await user.selectOptions(
      screen.getByRole("combobox", { name: "目标软件" }),
      "claude",
    );

    const preSavedRow = screen
      .getByText("pre-saved-item")
      .closest("label") as HTMLElement;
    expect(preSavedRow).not.toHaveTextContent("已启用");
    expect(preSavedRow).toHaveTextContent(/已保存预配置/);
    expect(preSavedRow).toHaveTextContent(/未生效/);

    const unsavedRow = screen
      .getByText("net-item-1")
      .closest("label") as HTMLElement;
    expect(unsavedRow).not.toHaveTextContent(/已保存预配置/);
    expect(unsavedRow).not.toHaveTextContent("已启用");

    // Select unsaved item, preview, check opt-in, and fail all writes -> must NEVER display 已保存预配置.
    await user.click(screen.getByRole("checkbox", { name: "选择 net-item-1" }));
    await user.click(screen.getByRole("button", { name: "预览所选 · 1" }));
    expect(screen.queryByText(/已保存预配置/)).not.toBeInTheDocument();
    expect(screen.getByText("待保存预配置（未安装）")).toBeVisible();

    await user.click(screen.getByRole("checkbox", { name: "仅保存预配置" }));
    await user.click(screen.getByRole("button", { name: "确认执行 · 1" }));
    expect(
      await screen.findByText("失败：可能存在部分写入，请刷新后重新预览"),
    ).toBeInTheDocument();
    expect(screen.queryByText(/已保存预配置/)).not.toBeInTheDocument();
  });

  it("[Issue 4] executeBatchAssignmentWithSnapshot validates operationId, per-item commit evidence, read-only priority over value match, and receipt-backed submittedCount", async () => {
    // 1. Wrong operationId in mutateBatch response cannot confirm external false -> true flip.
    {
      const baseline = [
        makePreviewItem({ id: "alpha", apps: { codex: false } }),
      ];
      let live = structuredClone(baseline);
      const plan: BulkAssignmentPlan = {
        ...makePreviewPlan(baseline, "codex", true),
        operationId: "op-expected",
      };
      const outcome = await executeBatchAssignmentWithSnapshot(
        plan,
        async () => structuredClone(live),
        async () => {
          live = [makePreviewItem({ id: "alpha", apps: { codex: true } })];
          return {
            contractVersion: 2,
            operationId: "op-wrong",
            snapshotId: SYNTHETIC_SNAPSHOT_ID,
            items: [{ id: "alpha", status: "confirmed" }],
          };
        },
      );
      expect(outcome.results[0]?.status).not.toBe("confirmed");
      expect(outcome.results[0]?.status).toBe("pending_verification");
      expect(outcome.confirmedNetChangedCount).toBe(0);
      expect(outcome.submittedCount).toBe(0);
      expect(outcome.snapshotId).toBeNull();
      expect(outcome.committedSnapshotId).toBeNull();
      expect(outcome.operationId).toBe("op-expected");
    }

    // 2. Omitted item in structured receipt cannot confirm even when external live value flipped to true.
    {
      const baseline = [
        makePreviewItem({ id: "alpha", apps: { codex: false } }),
        makePreviewItem({ id: "beta", apps: { codex: false } }),
      ];
      let live = structuredClone(baseline);
      const plan: BulkAssignmentPlan = {
        ...makePreviewPlan(baseline, "codex", true),
        operationId: "op-partial-receipt",
      };
      const outcome = await executeBatchAssignmentWithSnapshot(
        plan,
        async () => structuredClone(live),
        async () => {
          live = [
            makePreviewItem({ id: "alpha", apps: { codex: true } }),
            makePreviewItem({ id: "beta", apps: { codex: true } }),
          ];
          return {
            contractVersion: 2,
            operationId: "op-partial-receipt",
            snapshotId: SYNTHETIC_SNAPSHOT_ID,
            items: [{ id: "alpha", status: "confirmed" }],
          };
        },
      );
      expect(
        outcome.results.find((entry) => entry.id === "alpha")?.status,
      ).toBe("confirmed");
      expect(outcome.results.find((entry) => entry.id === "beta")?.status).toBe(
        "pending_verification",
      );
      expect(outcome.confirmedNetChangedCount).toBe(1);
      expect(outcome.submittedCount).toBe(1);
    }

    // 3. Legacy null snapshotId without item receipts cannot confirm external false -> true flip.
    {
      const baseline = [
        makePreviewItem({ id: "alpha", apps: { codex: false } }),
      ];
      let live = structuredClone(baseline);
      const outcome = await executeBatchAssignmentWithSnapshot(
        makePreviewPlan(baseline, "codex", true),
        async () => structuredClone(live),
        async () => {
          live = [makePreviewItem({ id: "alpha", apps: { codex: true } })];
          return { snapshotId: null };
        },
      );
      expect(outcome.results[0]?.status).not.toBe("confirmed");
      expect(outcome.confirmedNetChangedCount).toBe(0);
      expect(outcome.submittedCount).toBe(0);
    }

    // 4. Read-only target observation takes priority over value match on post-write readback.
    {
      const baseline = [
        makePreviewItem({ id: "alpha", apps: { codex: false } }),
      ];
      let live = structuredClone(baseline);
      const plan: BulkAssignmentPlan = {
        ...makePreviewPlan(baseline, "codex", true),
        operationId: "op-ro-wins",
      };
      const outcome = await executeBatchAssignmentWithSnapshot(
        plan,
        async () => structuredClone(live),
        async () => {
          live = [
            makePreviewItem({
              id: "alpha",
              apps: { codex: true },
              readOnlyTargets: ["codex"],
            }),
          ];
          return {
            contractVersion: 2,
            operationId: "op-ro-wins",
            snapshotId: SYNTHETIC_SNAPSHOT_ID,
            items: [{ id: "alpha", status: "confirmed" }],
          };
        },
      );
      expect(outcome.results[0]?.status).toBe("read_only");
      expect(outcome.conflictCount).toBe(1);
      expect(outcome.confirmedNetChangedCount).toBe(0);
      expect(outcome.submittedCount).toBe(0);
      expect(outcome.snapshotId).toBeNull();
    }

    // 5. submittedCount never claims rejected items were submitted (throw or structured refusals).
    {
      const baseline = [
        makePreviewItem({ id: "a", apps: { codex: false } }),
        makePreviewItem({ id: "b", apps: { codex: false } }),
        makePreviewItem({ id: "c", apps: { codex: false } }),
      ];
      const rejectedThrow = await executeBatchAssignmentWithSnapshot(
        makePreviewPlan(baseline, "codex", true),
        async () => structuredClone(baseline),
        async () => {
          throw Object.assign(new Error("rejected"), {
            code: "rejected_before_write",
          });
        },
      );
      expect(rejectedThrow.failedCount).toBe(3);
      expect(rejectedThrow.submittedCount).toBe(0);

      let live = structuredClone(baseline);
      const structuredRefusal = await executeBatchAssignmentWithSnapshot(
        {
          ...makePreviewPlan(baseline, "codex", true),
          operationId: "op-refusal",
        },
        async () => structuredClone(live),
        async () => {
          live = live.map((entry) =>
            entry.id === "a"
              ? { ...entry, apps: { ...entry.apps, codex: true } }
              : entry,
          );
          return {
            contractVersion: 2,
            operationId: "op-refusal",
            snapshotId: SYNTHETIC_SNAPSHOT_ID,
            submittedCount: 3,
            items: [
              { id: "a", status: "confirmed" },
              { id: "b", status: "conflict" },
              { id: "c", status: "failed" },
            ],
          };
        },
      );
      expect(structuredRefusal.confirmedNetChangedCount).toBe(1);
      expect(structuredRefusal.conflictCount).toBe(1);
      expect(structuredRefusal.failedCount).toBe(1);
      expect(structuredRefusal.submittedCount).toBe(1);
    }
  });

  it("[Issue 4] reconcilePendingAssignment validates operationId, rejects confirmation on null/wrong/missing receipt even if live flipped true, and prioritizes read-only", async () => {
    const baseline = [
      makePreviewItem({ id: "alpha", apps: { codex: false } }),
      makePreviewItem({ id: "beta", apps: { codex: false } }),
    ];
    const plan: BulkAssignmentPlan = {
      ...makePreviewPlan(baseline, "codex", true),
      operationId: "op-rec-check",
    };

    // 1. queryOperation returns null while alpha externally flipped false -> true and beta stayed false.
    const nullReceipt = await reconcilePendingAssignment(
      plan,
      ["alpha", "beta"],
      async () => [
        makePreviewItem({ id: "alpha", apps: { codex: true } }),
        makePreviewItem({ id: "beta", apps: { codex: false } }),
      ],
      async () => null,
    );
    expect(nullReceipt.find((entry) => entry.id === "alpha")?.status).toBe(
      "conflict",
    );
    expect(nullReceipt.find((entry) => entry.id === "beta")?.status).toBe(
      "failed",
    );

    // 2. queryOperation returns wrong operationId (错单) while alpha is externally true.
    const wrongOp = await reconcilePendingAssignment(
      plan,
      ["alpha"],
      async () => [makePreviewItem({ id: "alpha", apps: { codex: true } })],
      async () => ({
        operationId: "op-someone-else",
        snapshotId: SYNTHETIC_SNAPSHOT_ID,
        items: [{ id: "alpha", status: "confirmed" }],
      }),
    );
    expect(wrongOp[0]?.status).toBe("pending_verification");

    // 3. queryOperation returns matching operationId but omits alpha (缺项) while alpha is externally true.
    const missingItem = await reconcilePendingAssignment(
      plan,
      ["alpha"],
      async () => [makePreviewItem({ id: "alpha", apps: { codex: true } })],
      async (operationId) => ({
        operationId,
        snapshotId: SYNTHETIC_SNAPSHOT_ID,
        items: [{ id: "beta", status: "confirmed" }],
      }),
    );
    expect(missingItem[0]?.status).toBe("pending_verification");

    // 4. Read-only target takes priority over value match (even when receipt says confirmed or unchanged).
    const readOnlyWins = await reconcilePendingAssignment(
      plan,
      ["alpha", "beta"],
      async () => [
        makePreviewItem({
          id: "alpha",
          apps: { codex: true },
          readOnlyTargets: ["codex"],
        }),
        makePreviewItem({
          id: "beta",
          apps: { codex: true },
          readOnlyTargets: ["codex"],
        }),
      ],
      async (operationId) => ({
        operationId,
        snapshotId: SYNTHETIC_SNAPSHOT_ID,
        items: [
          { id: "alpha", status: "confirmed" },
          { id: "beta", status: "unchanged" },
        ],
      }),
    );
    expect(readOnlyWins.map((entry) => [entry.id, entry.status])).toEqual([
      ["alpha", "read_only"],
      ["beta", "read_only"],
    ]);
  });

  it("[Issue 5] distinguishes compat-unprovided vs reported-unknown, restricts unknown to preview-only, invalidates preview on install-state change, and requires fresh preconfigure opt-in", async () => {
    const user = userEvent.setup();
    const items = [
      makePreviewItem({
        id: "memory-demo",
        apps: { codex: false, claude: false },
      }),
    ];
    const onExecute = vi.fn<
      (
        plan: BulkAssignmentPlan,
        onResult: (result: BulkAssignmentResult) => void,
      ) => Promise<void>
    >(async (plan, onResult) => {
      for (const item of plan.items) {
        onResult({
          id: item.id,
          name: item.name,
          status: "confirmed",
          preconfiguredOnly: plan.preconfigureOnly,
        });
      }
    });

    // 1. Reported unknown (`targetInstallStates` provided, `claude` omitted => unknown): preview allowed, confirm disabled.
    const { rerender } = render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={items}
        targetInstallStates={{ codex: true }}
        onClose={vi.fn()}
        onExecute={onExecute}
      />,
    );

    const targetSelect = screen.getByRole("combobox", { name: "目标软件" });
    await user.selectOptions(targetSelect, "claude");
    expect(screen.getByText("安装状态未知")).toBeVisible();

    await user.click(
      screen.getByRole("checkbox", { name: "选择 memory-demo" }),
    );
    await user.click(screen.getByRole("button", { name: "预览所选 · 1" }));
    const unknownConfirm = screen.getByRole("button", { name: "确认执行 · 1" });
    expect(unknownConfirm).toBeDisabled();
    act(() => {
      unknownConfirm.click();
    });
    expect(onExecute).not.toHaveBeenCalled();

    // 2. Resolving claude from unknown -> installed after preview must invalidate the stale preview until re-previewed.
    rerender(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={items}
        targetInstallStates={{ codex: true, claude: true }}
        onClose={vi.fn()}
        onExecute={onExecute}
      />,
    );
    expect(screen.getByRole("button", { name: "确认执行 · 1" })).toBeDisabled();
    expect(screen.getByText(/当前预览已失效/)).toBeInTheDocument();

    // Return to selection, re-preview claude while installed -> confirm is now enabled.
    await user.click(screen.getByRole("button", { name: "重新选择" }));
    await user.click(screen.getByRole("button", { name: "预览所选 · 1" }));
    expect(screen.getByRole("button", { name: "确认执行 · 1" })).toBeEnabled();

    // 3. Post-preview transition installed -> uninstalled invalidates preview and blocks execution.
    rerender(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={items}
        targetInstallStates={{ codex: true, claude: false }}
        onClose={vi.fn()}
        onExecute={onExecute}
      />,
    );
    const staleConfirm = screen.getByRole("button", { name: "确认执行 · 1" });
    expect(staleConfirm).toBeDisabled();
    act(() => {
      staleConfirm.click();
    });
    expect(onExecute).not.toHaveBeenCalled();

    // Returning via 重新选择 keeps claude accessible as uninstalled with 仅保存预配置 unchecked.
    await user.click(screen.getByRole("button", { name: "重新选择" }));
    const selectionPreconfigureBox = screen.getByRole("checkbox", {
      name: "仅保存预配置",
    });
    expect(selectionPreconfigureBox).not.toBeChecked();

    // Re-preview as uninstalled, check 仅保存预配置, then flicker false -> true -> false before confirming:
    // preview must be invalidated AND preconfigure opt-in must be reset.
    await user.click(screen.getByRole("button", { name: "预览所选 · 1" }));
    expect(screen.getByRole("button", { name: "确认执行 · 1" })).toBeDisabled();
    await user.click(screen.getByRole("checkbox", { name: "仅保存预配置" }));
    expect(screen.getByRole("button", { name: "确认执行 · 1" })).toBeEnabled();

    rerender(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={items}
        targetInstallStates={{ codex: true, claude: true }}
        onClose={vi.fn()}
        onExecute={onExecute}
      />,
    );
    rerender(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={items}
        targetInstallStates={{ codex: true, claude: false }}
        onClose={vi.fn()}
        onExecute={onExecute}
      />,
    );
    expect(screen.getByRole("button", { name: "确认执行 · 1" })).toBeDisabled();
    expect(screen.getByText(/当前预览已失效/)).toBeInTheDocument();
    expect(onExecute).not.toHaveBeenCalled();

    // Fresh preview + explicit re-check of 仅保存预配置 succeeds with preconfigureOnly: true.
    await user.click(screen.getByRole("button", { name: "重新选择" }));
    expect(
      screen.getByRole("checkbox", { name: "仅保存预配置" }),
    ).not.toBeChecked();
    await user.click(screen.getByRole("button", { name: "预览所选 · 1" }));
    expect(screen.getByRole("button", { name: "确认执行 · 1" })).toBeDisabled();
    await user.click(screen.getByRole("checkbox", { name: "仅保存预配置" }));
    await user.click(screen.getByRole("button", { name: "确认执行 · 1" }));
    await waitFor(() => expect(onExecute).toHaveBeenCalledTimes(1));
    expect(onExecute.mock.calls[0]?.[0].preconfigureOnly).toBe(true);
  });
});

describe("BulkAssignment #499 install-state compat vs reported-unknown boundary", () => {
  it("[Issue 5] treats empty targetInstallStates ({}) as reported unknown (preview-only) while preserving omitted targetInstallStates (undefined) execution compatibility", async () => {
    const user = userEvent.setup();
    const items = [
      makePreviewItem({
        id: "memory-demo",
        apps: { qoderwork: false, codex: false },
      }),
    ];

    // 1. Empty object `{}` means install-state reporting is enabled with every target currently unknown -> preview only.
    const unknownExecute = vi.fn<
      (
        plan: BulkAssignmentPlan,
        onResult: (result: BulkAssignmentResult) => void,
      ) => Promise<void>
    >(async () => {});
    const unknownRender = render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={items}
        targetInstallStates={{}}
        onClose={vi.fn()}
        onExecute={unknownExecute}
      />,
    );
    expect(screen.getByText("安装状态未知")).toBeVisible();
    await user.click(
      screen.getByRole("checkbox", { name: "选择 memory-demo" }),
    );
    await user.click(screen.getByRole("button", { name: "预览所选 · 1" }));
    const blockedConfirm = screen.getByRole("button", { name: "确认执行 · 1" });
    expect(blockedConfirm).toBeDisabled();
    act(() => {
      blockedConfirm.click();
    });
    expect(unknownExecute).not.toHaveBeenCalled();
    unknownRender.unmount();

    // 2. Omitted `targetInstallStates` (`undefined`) preserves adapter compatibility for pages not yet wired to readiness.
    const compatExecute = vi.fn<
      (
        plan: BulkAssignmentPlan,
        onResult: (result: BulkAssignmentResult) => void,
      ) => Promise<void>
    >(async (plan, onResult) => {
      const [first] = plan.items;
      onResult({
        id: first.id,
        name: first.name,
        status: "confirmed",
        target: plan.target,
      });
    });
    render(
      <BulkAssignmentDialog
        kind="MCP"
        originRef={{ current: null }}
        busy={false}
        items={items}
        onClose={vi.fn()}
        onExecute={compatExecute}
      />,
    );
    expect(screen.queryByText("安装状态未知")).not.toBeInTheDocument();
    await user.click(
      screen.getByRole("checkbox", { name: "选择 memory-demo" }),
    );
    await user.click(screen.getByRole("button", { name: "预览所选 · 1" }));
    const compatConfirm = screen.getByRole("button", { name: "确认执行 · 1" });
    expect(compatConfirm).toBeEnabled();
    await user.click(compatConfirm);
    await waitFor(() => expect(compatExecute).toHaveBeenCalledOnce());
  });
});
