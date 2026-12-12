import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import {
  executeBatchAssignmentWithSnapshot,
  executeBulkAssignment,
  type BulkAssignmentItem,
  type BulkAssignmentPlan,
  type BulkAssignmentResult,
} from "@/shared/features/bulk-assignment";
import { BulkAssignmentDialog } from "@/shared/features/controls/BulkAssignmentDialog";
import type { SkillTargetId } from "@/shared/features/directory";

const SYNTHETIC_SNAPSHOT_ID = "44444444-4444-4444-8444-444444444444";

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

    const confirmButton = screen.getByRole("button", { name: "确认执行 · 3" });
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
      within(settledCards[0]).getByText("完成：分配状态已读回"),
    ).toBeInTheDocument();
    expect(
      within(settledCards[1]).getByText("未执行：链接资源或目标只读"),
    ).toBeInTheDocument();
    expect(
      within(settledCards[2]).getByText("未执行：来源或分配状态已变化，请重新预览"),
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

  it("alerts and removes confirm button when execution throws or omits a planned item", async () => {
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
      "读取或执行失败；不能确认完成。请刷新后重新预览。",
    );
    expect(
      screen.queryByRole("button", { name: "确认执行 · 2" }),
    ).not.toBeInTheDocument();

    await user.click(
      screen.getByRole("button", { name: "选择未完成项重新预览" }),
    );
    expect(
      screen.getByRole("checkbox", { name: "选择 memory-demo" }),
    ).not.toBeChecked();
    expect(
      screen.getByRole("checkbox", { name: "选择 filesystem" }),
    ).toBeChecked();
  });
});

describe("BulkAssignment #499 reproducible defect previews (RED on baseline 543e60c90)", () => {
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
    expect(within(card).getByText("完成：分配状态已读回")).toBeInTheDocument();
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
      "读取或执行失败；不能确认完成。请刷新后重新预览。",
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

    expect(screen.getByText("完成：分配状态已读回")).toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "选择未完成项重新预览" }),
    ).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "完成" })).toBeEnabled();
  });
});
