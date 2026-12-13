import { MethodsDialog } from "@/pages/agents/methods/MethodsDialog";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import { WorkbenchMethods } from "@/pages/agents/methods";
import {
  WORKBENCH_METHOD_PACKAGE_FORMAT,
  type WorkbenchMethodChange,
  type WorkbenchMethodItem,
  type WorkbenchMethodsPort,
  type WorkbenchMethodsSnapshot,
} from "@/shared/features/workbench-methods";

const SCOPE_A = "a1111111-1111-4111-8111-11111111111a";
const METHOD_ID = "c3333333-3333-4333-8333-33333333333c";
const REBIND_ID = "d4444444-4444-4444-8444-44444444444d";
const RUN_TOKEN = "e5555555-5555-4555-8555-55555555555e";
const EXPORT_TOKEN = "f6666666-6666-4666-8666-66666666666f";

const sampleMethodItem: WorkbenchMethodItem = {
  id: METHOD_ID,
  currentRevision: 2,
  revisions: [
    {
      revision: 1,
      parentRevision: null,
      restoredFrom: null,
      createdAtMs: 1_760_000_000_000,
      content: {
        kind: "method",
        title: "周报整理",
        inputs: ["日期"],
        steps: ["汇总 {{日期}} 进展"],
        checklist: ["核对关键指标"],
        contextRefs: [],
        capabilityLockRefs: [],
      },
      requiresRebind: false,
      verified: false,
      completedRuns: 1,
    },
    {
      revision: 2,
      parentRevision: 1,
      restoredFrom: null,
      createdAtMs: 1_760_000_010_000,
      content: {
        kind: "method",
        title: "周报整理",
        inputs: ["日期"],
        steps: ["汇总 {{日期}} 进展", "补充阻塞项"],
        checklist: ["核对关键指标", "确认下周计划"],
        contextRefs: [],
        capabilityLockRefs: [],
      },
      requiresRebind: false,
      verified: true,
      completedRuns: 2,
    },
  ],
};

const rebindMethodItem: WorkbenchMethodItem = {
  id: REBIND_ID,
  currentRevision: 1,
  revisions: [
    {
      revision: 1,
      parentRevision: null,
      restoredFrom: null,
      createdAtMs: 1_760_000_020_000,
      content: {
        kind: "method",
        title: "导入的评审流程",
        inputs: ["日期"],
        steps: ["检查 {{日期}} 变更"],
        checklist: ["列出风险"],
        contextRefs: [],
        capabilityLockRefs: [],
      },
      requiresRebind: true,
      verified: false,
      completedRuns: 0,
    },
  ],
};

function makeSnapshot(
  items: WorkbenchMethodItem[] = [sampleMethodItem],
  reuse: WorkbenchMethodsSnapshot["reuse"] = {
    eligibleUsers: 0,
    reusedUsers: 0,
    rate: null,
    pauseTemplateExpansion: true,
  },
): WorkbenchMethodsSnapshot {
  return { scope: SCOPE_A, items, reuse };
}

function makePort(initial: WorkbenchMethodsSnapshot = makeSnapshot()): {
  port: WorkbenchMethodsPort;
  getSnapshot: () => WorkbenchMethodsSnapshot;
} {
  let current = initial;
  const exportContent = JSON.stringify(
    {
      format: WORKBENCH_METHOD_PACKAGE_FORMAT,
      content: {
        kind: "method",
        title: "周报整理",
        inputs: ["日期"],
        steps: ["汇总 {{日期}} 进展", "补充阻塞项"],
        checklist: ["核对关键指标", "确认下周计划"],
        needsContext: false,
        needsCapabilities: false,
      },
    },
    null,
    2,
  );

  const port: WorkbenchMethodsPort = {
    read: vi.fn(async () => current),
    update: vi.fn(async (_scope, change: WorkbenchMethodChange) => {
      if (change.op === "save") {
        const existing = current.items.find((item) => item.id === change.id);
        const nextRevNumber = existing ? existing.currentRevision + 1 : 1;
        const nextRev = {
          revision: nextRevNumber,
          parentRevision: existing ? existing.currentRevision : null,
          restoredFrom: null,
          createdAtMs: 1_760_000_050_000 + nextRevNumber * 1000,
          content: change.content,
          requiresRebind: false,
          verified: false,
          completedRuns: 0,
        };
        const nextItems = existing
          ? current.items.map((item) =>
              item.id === change.id
                ? {
                    ...item,
                    currentRevision: nextRevNumber,
                    revisions: [...item.revisions, nextRev],
                  }
                : item,
            )
          : [
              ...current.items,
              {
                id: change.id,
                currentRevision: 1,
                revisions: [nextRev],
              },
            ];
        current = { ...current, items: nextItems };
        return current;
      }
      if (change.op !== "rollback") {
        return current;
      }
      const existing = current.items.find((item) => item.id === change.id)!;
      const target = existing.revisions.find(
        (rev) => rev.revision === change.targetRevision,
      )!;
      const nextRevNumber = existing.currentRevision + 1;
      const nextRev = {
        revision: nextRevNumber,
        parentRevision: existing.currentRevision,
        restoredFrom: change.targetRevision,
        createdAtMs: 1_760_000_090_000,
        content: target.content,
        requiresRebind: false,
        verified: false,
        completedRuns: 0,
      };
      current = {
        ...current,
        items: current.items.map((item) =>
          item.id === change.id
            ? {
                ...item,
                currentRevision: nextRevNumber,
                revisions: [...item.revisions, nextRev],
              }
            : item,
        ),
      };
      return current;
    }),
    preview: vi.fn(async (scope, request) => ({
      scope,
      id: request.id,
      revision: request.revision,
      text: `预览结果：${request.values["日期"] ?? ""}`,
      sample: request.sample,
      requiresRebind: request.id === REBIND_ID,
      runToken: request.sample || request.id === REBIND_ID ? null : RUN_TOKEN,
    })),
    previewExport: vi.fn(async (scope, request) => ({
      scope,
      id: request.id,
      revision: request.revision,
      content: exportContent,
      token: EXPORT_TOKEN,
    })),
    export: vi.fn(async (scope, request) => ({
      scope,
      token: request.token,
      status: "exported" as const,
    })),
    import: vi.fn(async () => {
      current = {
        ...current,
        items: [...current.items, rebindMethodItem],
      };
      return current;
    }),
  };

  return { port, getSnapshot: () => current };
}

async function typeLiteral(
  user: ReturnType<typeof userEvent.setup>,
  element: HTMLElement,
  value: string,
) {
  await user.type(element, value.replace(/\{/g, "{{").replace(/\[/g, "[["));
}

describe("WorkbenchMethods 核心功能", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("显示七日复用统计而不捏造数据，支持新建纯文本方法并强制空引用数组", async () => {
    const fetchSpy = vi.fn();
    vi.stubGlobal("fetch", fetchSpy);
    const { port } = makePort(makeSnapshot([]));
    const onUse = vi.fn();
    const onDirtyChange = vi.fn();
    const user = userEvent.setup();

    render(
      <WorkbenchMethods
        scope={SCOPE_A}
        active
        port={port}
        onUse={onUse}
        onDirtyChange={onDirtyChange}
      />,
    );

    expect(await screen.findByText(/暂无满 7 天样本/)).toBeVisible();
    expect(screen.queryByText(/contextRefs|capabilityLockRefs/i)).toBeNull();

    await user.click(screen.getByRole("button", { name: "新建工作方法" }));
    await typeLiteral(user, screen.getByLabelText("标题"), "每日站会整理");
    await typeLiteral(
      user,
      screen.getByLabelText("步骤 1"),
      "梳理 {{日期}} 的核心进展",
    );
    await typeLiteral(
      user,
      screen.getByLabelText("检查项 1"),
      "确认无遗漏风险",
    );

    expect(onDirtyChange).toHaveBeenLastCalledWith(true);
    expect(
      within(screen.getByLabelText("识别到的变量")).getByText("{{日期}}"),
    ).toBeVisible();

    await user.click(screen.getByRole("button", { name: "保存新版本" }));

    expect(port.update).toHaveBeenCalledTimes(1);
    const [callScope, change] = vi.mocked(port.update).mock.calls[0]!;
    expect(callScope).toBe(SCOPE_A);
    expect(change).toMatchObject({
      op: "save",
      expectedRevision: 0,
      content: {
        kind: "method",
        title: "每日站会整理",
        inputs: ["日期"],
        steps: ["梳理 {{日期}} 的核心进展"],
        checklist: ["确认无遗漏风险"],
        contextRefs: [],
        capabilityLockRefs: [],
      },
    });
    expect(onDirtyChange).toHaveBeenLastCalledWith(false);
    expect(fetchSpy).not.toHaveBeenCalled();
  });

  it("支持新建个人指令、编辑追加新版本以及历史回退生成新版本", async () => {
    const { port } = makePort();
    const user = userEvent.setup();

    render(
      <WorkbenchMethods scope={SCOPE_A} active port={port} onUse={vi.fn()} />,
    );

    await screen.findByRole("heading", { name: "周报整理" });

    // Edit existing method -> appends v3
    await user.click(screen.getByRole("button", { name: "编辑为新版本" }));
    const titleInput = screen.getByLabelText("标题");
    await user.clear(titleInput);
    await user.type(titleInput, "周报整理精简版");
    await user.click(screen.getByRole("button", { name: "保存新版本" }));

    expect(port.update).toHaveBeenCalledWith(
      SCOPE_A,
      expect.objectContaining({
        op: "save",
        id: METHOD_ID,
        expectedRevision: 2,
        content: expect.objectContaining({
          kind: "method",
          title: "周报整理精简版",
          contextRefs: [],
          capabilityLockRefs: [],
        }),
      }),
    );

    // Rollback v1 -> appends v4 with restoredFrom: 1
    await user.click(
      await screen.findByRole("button", { name: "回退 v1 为新版本" }),
    );
    expect(port.update).toHaveBeenLastCalledWith(SCOPE_A, {
      op: "rollback",
      id: METHOD_ID,
      expectedRevision: 3,
      targetRevision: 1,
    });
    expect(await screen.findByText(/回退自 v1/)).toBeVisible();

    // Create personal instruction
    await user.click(screen.getByRole("button", { name: "新建个人指令" }));
    await typeLiteral(user, screen.getByLabelText("标题"), "会议结论提炼");
    await typeLiteral(user, screen.getByLabelText("快捷标签（选填）"), "周会");
    await typeLiteral(
      user,
      screen.getByLabelText("指令正文"),
      "请按要点整理 {{日期}} 会议纪要",
    );
    await user.click(screen.getByRole("button", { name: "保存新版本" }));

    expect(port.update).toHaveBeenLastCalledWith(
      SCOPE_A,
      expect.objectContaining({
        op: "save",
        expectedRevision: 0,
        content: {
          kind: "instruction",
          title: "会议结论提炼",
          inputs: ["日期"],
          template: "请按要点整理 {{日期}} 会议纪要",
          shortcutTag: "周会",
        },
      }),
    );
  });

  it("变量填入后区分样例预览与正式预览，正式预览点击带到工作台回调 onUse 且不宣称完成", async () => {
    const { port } = makePort(
      makeSnapshot([sampleMethodItem, rebindMethodItem], {
        eligibleUsers: 1,
        reusedUsers: 1,
        rate: 1,
        pauseTemplateExpansion: false,
      }),
    );
    const onUse = vi.fn();
    const user = userEvent.setup();

    render(
      <WorkbenchMethods scope={SCOPE_A} active port={port} onUse={onUse} />,
    );

    await screen.findByRole("heading", { name: "周报整理" });
    expect(screen.getByText(/1 \/ 1（100%）/)).toBeVisible();

    const dateInput = screen.getByLabelText("变量 日期");
    await user.type(dateInput, "2026-12-13");

    // Sample preview never enables 带到工作台 or calls onUse
    await user.click(screen.getByRole("button", { name: "样例预览" }));
    expect(await screen.findByText("预览结果：2026-12-13")).toBeVisible();
    expect(screen.queryByRole("button", { name: "带到工作台" })).toBeNull();
    expect(onUse).not.toHaveBeenCalled();

    // Formal preview generates runToken, user explicitly clicks 带到工作台
    await user.click(screen.getByRole("button", { name: "正式预览" }));
    const useButton = await screen.findByRole("button", { name: "带到工作台" });
    expect(onUse).not.toHaveBeenCalled();

    await user.click(useButton);
    expect(onUse).toHaveBeenCalledTimes(1);
    expect(onUse).toHaveBeenCalledWith({
      text: "预览结果：2026-12-13",
      runToken: RUN_TOKEN,
    });
    expect(screen.getByText("请在工作台核对草稿并确认。")).toBeVisible();
    expect(screen.queryByText(/已带到工作台草稿/)).toBeNull();
    // runToken is consumed so button disappears until a fresh preview
    expect(screen.queryByRole("button", { name: "带到工作台" })).toBeNull();

    // Switch to requiresRebind item: only sample preview allowed, formal disabled
    await user.click(screen.getByRole("button", { name: /导入的评审流程/ }));
    expect(await screen.findByText(/仅支持样例试算/)).toBeVisible();
    expect(screen.getByRole("button", { name: "正式预览" })).toBeDisabled();
    await user.type(screen.getByLabelText("变量 日期"), "2026-12-13");
    await user.click(screen.getByRole("button", { name: "样例预览" }));
    expect(await screen.findByText("预览结果：2026-12-13")).toBeVisible();
    expect(screen.queryByRole("button", { name: "带到工作台" })).toBeNull();
  });

  it("导出前先纯文本展示实际分享 JSON 与私密提醒且不自动确认，导入后以新草稿呈现且不恢复权限", async () => {
    const { port } = makePort();
    const user = userEvent.setup();

    render(
      <WorkbenchMethods scope={SCOPE_A} active port={port} onUse={vi.fn()} />,
    );

    await screen.findByRole("heading", { name: "周报整理" });

    // Click export -> calls previewExport ONLY, never export automatically
    await user.click(screen.getByRole("button", { name: "导出分享包" }));
    expect(port.previewExport).toHaveBeenCalledWith(SCOPE_A, {
      id: METHOD_ID,
      revision: 2,
    });
    expect(port.export).not.toHaveBeenCalled();

    const dialog = await screen.findByRole("dialog", {
      name: "导出前检查分享内容",
    });
    expect(within(dialog).getByText(/可能包含你写入的私密资料/)).toBeVisible();
    expect(
      within(dialog).getByText(new RegExp(WORKBENCH_METHOD_PACKAGE_FORMAT)),
    ).toBeVisible();

    // Cancel first via Cancel button -> never calls port.export
    await user.click(within(dialog).getByRole("button", { name: "取消" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(port.export).not.toHaveBeenCalled();

    // Reopen and explicitly confirm export
    await user.click(screen.getByRole("button", { name: "导出分享包" }));
    const confirmDialog = await screen.findByRole("dialog", {
      name: "导出前检查分享内容",
    });
    await user.click(
      within(confirmDialog).getByRole("button", { name: "确认导出" }),
    );
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(port.export).toHaveBeenCalledTimes(1);
    expect(port.export).toHaveBeenCalledWith(SCOPE_A, { token: EXPORT_TOKEN });
    expect(await screen.findByText(/已导出分享文件/)).toBeVisible();

    // Offline import -> calls import(scope) and shows new draft requiring rebind
    await user.click(screen.getByRole("button", { name: "导入分享包" }));
    expect(port.import).toHaveBeenCalledWith(SCOPE_A);
    expect(
      await screen.findByRole("heading", { name: "导入的评审流程" }),
    ).toBeVisible();
    expect(screen.getByText(/不会恢复原权限/)).toBeVisible();
    expect(screen.getByRole("button", { name: "正式预览" })).toBeDisabled();
  });

  it("支持键盘切换列表项", async () => {
    const { port } = makePort(
      makeSnapshot([sampleMethodItem, rebindMethodItem]),
    );
    const user = userEvent.setup();

    render(
      <WorkbenchMethods scope={SCOPE_A} active port={port} onUse={vi.fn()} />,
    );

    const firstItemBtn = await screen.findByRole("button", {
      name: /周报整理/,
    });
    firstItemBtn.focus();
    await user.keyboard("{ArrowDown}");
    const secondItemBtn = screen.getByRole("button", {
      name: /导入的评审流程/,
    });
    expect(secondItemBtn).toHaveFocus();
    await user.keyboard("{Enter}");
    expect(
      await screen.findByRole("heading", { name: "导入的评审流程" }),
    ).toBeVisible();
  });

  it("支持零复用七日统计、导出返回取消状态以及导入取消返回 null", async () => {
    const { port } = makePort(
      makeSnapshot([sampleMethodItem], {
        eligibleUsers: 1,
        reusedUsers: 0,
        rate: 0,
        pauseTemplateExpansion: true,
      }),
    );
    vi.mocked(port.export).mockResolvedValueOnce({
      scope: SCOPE_A,
      token: EXPORT_TOKEN,
      status: "cancelled",
    });
    vi.mocked(port.import).mockResolvedValueOnce(null);
    const user = userEvent.setup();

    render(
      <WorkbenchMethods scope={SCOPE_A} active port={port} onUse={vi.fn()} />,
    );

    expect(await screen.findByText(/0 \/ 1（0%）/)).toBeVisible();
    expect(screen.getByText(/暂缓扩充模板/)).toBeVisible();

    await user.click(screen.getByRole("button", { name: "导出分享包" }));
    const dialog = await screen.findByRole("dialog", {
      name: "导出前检查分享内容",
    });
    await user.click(within(dialog).getByRole("button", { name: "确认导出" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(await screen.findByText(/已取消导出/)).toBeVisible();

    await user.click(screen.getByRole("button", { name: "导入分享包" }));
    expect(await screen.findByText(/已取消导入/)).toBeVisible();
  });
});

it("cancelling replacement returns to the persistent preview trigger without altering the draft", async () => {
  const { port } = makePort();
  const user = userEvent.setup();
  const apply = vi.fn();
  render(
    <MethodsDialog
      scope={SCOPE_A}
      port={port}
      disabled={false}
      draft="已有的正文"
      onApply={apply}
    />,
  );
  await user.click(screen.getByRole("button", { name: "工作方法与指令" }));
  await user.type(await screen.findByLabelText("变量 日期"), "2026-12-13");
  const origin = screen.getByRole("button", { name: "正式预览" });
  await user.click(origin);
  await user.click(await screen.findByRole("button", { name: "带到工作台" }));
  await screen.findByRole("button", { name: "替换草稿" });
  const reveal = vi.fn();
  origin.scrollIntoView = reveal;
  await user.keyboard("{Escape}");
  await waitFor(() => expect(origin).toHaveFocus());
  expect(reveal).toHaveBeenCalledOnce();
  expect(apply).not.toHaveBeenCalled();
});
