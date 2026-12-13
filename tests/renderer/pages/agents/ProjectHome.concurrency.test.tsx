import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { ProjectHome } from "../../../../src/pages/agents/project-home";
import {
  isProjectHomeCancelledError,
  PROJECT_HOME_CANCELLED_CODE,
  verifyRemoveIndexReadback,
  type ProjectDetail,
  type ProjectHomePort,
  type ProjectHomeView,
} from "../../../../src/shared/features/project-home";

function createDeferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

const DAY_1_MS = new Date(2026, 3, 18, 10, 30, 0).getTime();
const DAY_1_LATER_MS = new Date(2026, 3, 18, 16, 45, 0).getTime();
const DAY_2_MS = new Date(2026, 3, 19, 9, 15, 0).getTime();

function buildProjectA(overrides: Partial<ProjectDetail> = {}): ProjectDetail {
  return {
    id: "proj-a",
    name: "首页重构",
    revision: "rev-a-1",
    updatedAtMs: DAY_2_MS,
    resume: {
      atMs: DAY_1_LATER_MS,
      lastCompletedItemId: "item-done",
      lastCompletedTitle: "首页信息架构定稿",
      nextStep: "核对席位抽屉和离线检索边界",
      source: "ai_inferred",
      pendingCount: 1,
    },
    pendingItems: [
      {
        id: "pending-seat",
        title: "待确认 Codex 席位",
        atMs: DAY_1_LATER_MS,
        agentId: "codex",
        seatId: "seat-codex",
      },
    ],
    seats: [
      {
        id: "seat-codex",
        agentId: "codex",
        status: "ready",
        modelLabel: "gpt-5.4",
        billingIdentity: "官方账号",
        memoryScope: "仅本项目",
        capabilities: ["代码改动"],
        pendingCount: 1,
        updatedAtMs: DAY_1_LATER_MS,
      },
    ],
    items: [
      {
        id: "item-done",
        title: "首页信息架构定稿",
        stage: "completed",
        atMs: DAY_2_MS,
        kind: "document",
        taskLabel: "信息架构",
        agentId: "claude-code",
        fileState: "present",
      },
      {
        id: "item-shared",
        title: "共享条目甲",
        stage: "unknown",
        atMs: DAY_1_MS,
        kind: "result",
        taskLabel: "历史归档",
        agentId: "codex",
        fileState: "missing",
        manuallyReviewed: true,
      },
    ],
    ...overrides,
  };
}

function buildProjectB(overrides: Partial<ProjectDetail> = {}): ProjectDetail {
  return {
    id: "proj-b",
    name: "发布校验",
    revision: "rev-b-1",
    updatedAtMs: DAY_2_MS,
    resume: {
      atMs: DAY_2_MS,
      nextStep: "项目乙默认下一步",
      source: "ai_inferred",
      pendingCount: 0,
    },
    seats: [
      {
        id: "seat-opencode",
        agentId: "opencode",
        status: "ready",
        modelLabel: "local-qwen",
      },
    ],
    items: [
      {
        id: "item-shared",
        title: "项目乙同名条目",
        stage: "completed",
        atMs: DAY_2_MS,
        kind: "result",
        taskLabel: "发布前核查",
        agentId: "opencode",
        fileState: "present",
      },
    ],
    ...overrides,
  };
}

function createMockPort(initialView: ProjectHomeView) {
  const read = vi.fn<ProjectHomePort["read"]>().mockResolvedValue(initialView);
  const create = vi
    .fn<ProjectHomePort["create"]>()
    .mockResolvedValue(initialView);
  const select = vi
    .fn<ProjectHomePort["select"]>()
    .mockResolvedValue(initialView);
  const removeIndex = vi
    .fn<ProjectHomePort["removeIndex"]>()
    .mockResolvedValue(initialView);
  const openItem = vi
    .fn<ProjectHomePort["openItem"]>()
    .mockResolvedValue(undefined);
  const exportHistory = vi
    .fn<ProjectHomePort["exportHistory"]>()
    .mockResolvedValue(undefined);

  return {
    port: {
      read,
      create,
      select,
      removeIndex,
      openItem,
      exportHistory,
    } satisfies ProjectHomePort,
    read,
    create,
    select,
    removeIndex,
    openItem,
    exportHistory,
  };
}

describe("ProjectHome concurrency, integrity, and P1/P2 regressions", () => {
  it("P1-1: locks Project A workspace controls during deferred switch to B so A cannot delete, edit summary, open drawer, or export", async () => {
    const user = userEvent.setup();
    const viewA: ProjectHomeView = {
      projects: [
        { id: "proj-a", name: "首页重构" },
        { id: "proj-b", name: "发布校验" },
      ],
      current: buildProjectA(),
    };
    const selectBDeferred = createDeferred<ProjectHomeView>();
    const { port, select, removeIndex, exportHistory } = createMockPort(viewA);
    select.mockImplementationOnce(() => selectBDeferred.promise);

    render(<ProjectHome port={port} active={true} />);
    await screen.findByRole("heading", { name: "首页重构" });

    // Start switching to Project B (deferred).
    await user.click(screen.getByRole("button", { name: "发布校验" }));

    // While switch to B is pending, A's workspace actions MUST be locked!
    const deleteButtons = screen.getAllByRole("button", { name: /删除索引/ });
    for (const btn of deleteButtons) {
      expect(btn).toBeDisabled();
    }
    expect(screen.getByRole("button", { name: "纠正摘要" })).toBeDisabled();
    const seatRegion = screen.getByRole("region", { name: "绑定软件席位" });
    expect(
      within(seatRegion).getByRole("button", { name: /Codex/ }),
    ).toBeDisabled();
    expect(screen.getByRole("button", { name: "导出本地历史" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "刷新" })).toBeDisabled();
    expect(screen.getByRole("button", { name: /直达原成果/ })).toBeDisabled();

    // Resolving B cleanly shows B without any A draft/dialog bleed.
    selectBDeferred.resolve({
      projects: viewA.projects,
      current: buildProjectB(),
    });
    expect(
      await screen.findByRole("heading", { name: "发布校验" }),
    ).toBeVisible();
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(removeIndex).not.toHaveBeenCalled();
    expect(exportHistory).not.toHaveBeenCalled();
  });

  it("P1-1: binds remove confirmation and summary correction to project+revision and invalidates stale confirmation on newer revision re-read", async () => {
    const user = userEvent.setup();
    const projectA = buildProjectA();
    const viewA: ProjectHomeView = {
      projects: [{ id: "proj-a", name: "首页重构" }],
      current: projectA,
    };
    const viewARev2: ProjectHomeView = {
      projects: viewA.projects,
      current: buildProjectA({ revision: "rev-a-2" }),
    };

    const { port, read, removeIndex } = createMockPort(viewA);
    read.mockResolvedValueOnce(viewA).mockResolvedValueOnce(viewARev2);

    const { rerender } = render(<ProjectHome port={port} active={true} />);
    await screen.findByRole("heading", { name: "首页重构" });

    // Open delete confirmation dialog on rev-a-1.
    const row = screen.getByText("共享条目甲").closest("li") as HTMLElement;
    await user.click(within(row).getByRole("button", { name: /删除索引/ }));
    expect(
      await screen.findByRole("dialog", { name: "确认删除这条索引？" }),
    ).toBeVisible();

    // Also simulate page hide -> show triggering re-read that returns rev-a-2.
    rerender(<ProjectHome port={port} active={false} />);
    rerender(<ProjectHome port={port} active={true} />);

    // Stale confirmation bound to rev-a-1 MUST be invalidated and closed!
    await waitFor(() => {
      expect(read).toHaveBeenCalledTimes(2);
    });
    await waitFor(() => {
      expect(
        screen.queryByRole("dialog", { name: "确认删除这条索引？" }),
      ).toBeNull();
    });
    expect(removeIndex).not.toHaveBeenCalled();

    // Summary correction draft bound to rev-a-2 is also invalidated when rev-a-3 arrives.
    const viewARev3: ProjectHomeView = {
      projects: viewA.projects,
      current: buildProjectA({
        revision: "rev-a-3",
        resume: {
          atMs: DAY_2_MS,
          nextStep: "第三版下一步",
          source: "ai_inferred",
        },
      }),
    };
    read.mockResolvedValueOnce(viewARev3);
    await user.click(screen.getByRole("button", { name: "纠正摘要" }));
    const draftInput = screen.getByLabelText("更正下一步");
    await user.clear(draftInput);
    await user.type(draftInput, "旧版本草稿文本");

    rerender(<ProjectHome port={port} active={false} />);
    rerender(<ProjectHome port={port} active={true} />);
    await waitFor(() => {
      expect(read).toHaveBeenCalledTimes(3);
    });
    expect(screen.queryByLabelText("更正下一步")).toBeNull();
    expect(screen.queryByText("旧版本草稿文本")).toBeNull();
    expect(screen.getByText("第三版下一步")).toBeVisible();
  });

  it("P1-2: rejects remove(A) returning Project B or same-revision missing row before applyView, and verifies readback on dropped receipt without claiming unchanged", async () => {
    const user = userEvent.setup();
    const projectA = buildProjectA();
    const viewA: ProjectHomeView = {
      projects: [
        { id: "proj-a", name: "首页重构" },
        { id: "proj-b", name: "发布校验" },
      ],
      current: projectA,
    };
    const viewB: ProjectHomeView = {
      projects: viewA.projects,
      current: buildProjectB(),
    };
    const forgedSameRevMissingRow: ProjectHomeView = {
      projects: viewA.projects,
      current: buildProjectA({
        revision: "rev-a-1",
        items: projectA.items.filter((item) => item.id !== "item-shared"),
      }),
    };

    // Pure contract verification: same revision missing row must NOT verify.
    expect(
      verifyRemoveIndexReadback(forgedSameRevMissingRow, {
        projectId: "proj-a",
        itemId: "item-shared",
        revision: "rev-a-1",
      }),
    ).toBe(false);
    expect(
      verifyRemoveIndexReadback(viewB, {
        projectId: "proj-a",
        itemId: "item-shared",
        revision: "rev-a-1",
      }),
    ).toBe(false);

    const { port, read, removeIndex } = createMockPort(viewA);
    // 1st remove: returns Project B!
    removeIndex.mockResolvedValueOnce(viewB);
    // 2nd remove: returns same revision rev-a-1 with item omitted!
    removeIndex.mockResolvedValueOnce(forgedSameRevMissingRow);
    // 3rd remove: rejects (dropped receipt), and readback ALSO fails -> must NOT say 未改动!
    removeIndex.mockRejectedValueOnce(new Error("IPC timeout"));
    // 4th remove: rejects (dropped receipt), and readback returns rev-a-2 without item -> confirms removal!
    removeIndex.mockRejectedValueOnce(new Error("IPC dropped"));

    read
      .mockResolvedValueOnce(viewA) // initial load
      .mockResolvedValueOnce(viewA) // readback after wrong-project B
      .mockResolvedValueOnce(viewA) // readback after same-rev missing row
      .mockRejectedValueOnce(new Error("read failed")) // readback fails after 3rd remove
      .mockResolvedValueOnce({
        projects: viewA.projects,
        current: buildProjectA({
          revision: "rev-a-2",
          items: projectA.items.filter((item) => item.id !== "item-shared"),
        }),
      }); // readback succeeds after 4th remove

    render(<ProjectHome port={port} active={true} />);
    await screen.findByRole("heading", { name: "首页重构" });

    // Attempt 1: remove(A) returns Project B -> must NOT switch UI to Project B!
    let row = screen.getByText("共享条目甲").closest("li") as HTMLElement;
    await user.click(within(row).getByRole("button", { name: /删除索引/ }));
    await user.click(
      within(
        await screen.findByRole("dialog", { name: "确认删除这条索引？" }),
      ).getByRole("button", { name: "确认删除索引" }),
    );
    await waitFor(() => {
      expect(screen.getByRole("heading", { name: "首页重构" })).toBeVisible();
    });
    expect(screen.queryByRole("heading", { name: "发布校验" })).toBeNull();
    expect(screen.getByText("共享条目甲")).toBeVisible();
    expect(screen.queryByText(/已删除该条索引/)).toBeNull();

    // Attempt 2: remove(A) returns same revision with missing row -> must NOT apply or claim deleted!
    row = screen.getByText("共享条目甲").closest("li") as HTMLElement;
    await user.click(within(row).getByRole("button", { name: /删除索引/ }));
    await user.click(
      within(
        await screen.findByRole("dialog", { name: "确认删除这条索引？" }),
      ).getByRole("button", { name: "确认删除索引" }),
    );
    await waitFor(() => {
      expect(screen.getByText("共享条目甲")).toBeVisible();
    });
    expect(screen.queryByText(/已删除该条索引/)).toBeNull();

    // Attempt 3: dropped receipt + readback fails -> must call targetless read() and NEVER claim "未改动"!
    row = screen.getByText("共享条目甲").closest("li") as HTMLElement;
    await user.click(within(row).getByRole("button", { name: /删除索引/ }));
    await user.click(
      within(
        await screen.findByRole("dialog", { name: "确认删除这条索引？" }),
      ).getByRole("button", { name: "确认删除索引" }),
    );
    expect(await screen.findByText(/无法确认/)).toBeVisible();
    expect(screen.queryByText(/均未改动|本地记录未改动/)).toBeNull();
    expect(read.mock.calls.at(-1)).toEqual([]);

    // Attempt 4: dropped receipt + readback confirms rev-a-2 removed item -> updates A honestly!
    row = screen.getByText("共享条目甲").closest("li") as HTMLElement;
    await user.click(within(row).getByRole("button", { name: /删除索引/ }));
    await user.click(
      within(
        await screen.findByRole("dialog", { name: "确认删除这条索引？" }),
      ).getByRole("button", { name: "确认删除索引" }),
    );
    await waitFor(() => {
      expect(screen.queryByText("共享条目甲")).toBeNull();
    });
    expect(
      screen.getByText(/已重新读取当前项目，确认该条记录已移除/),
    ).toBeVisible();
  });

  it("P1-3: blocks export(A) while switching to B and prevents export(A) from bleeding onto B in both directions", async () => {
    const user = userEvent.setup();
    const viewA: ProjectHomeView = {
      projects: [
        { id: "proj-a", name: "首页重构" },
        { id: "proj-b", name: "发布校验" },
      ],
      current: buildProjectA(),
    };
    const selectBDeferred = createDeferred<ProjectHomeView>();
    const exportADeferred = createDeferred<void>();
    const { port, select, exportHistory } = createMockPort(viewA);
    select.mockImplementationOnce(() => selectBDeferred.promise);
    exportHistory.mockImplementationOnce(() => exportADeferred.promise);

    render(<ProjectHome port={port} active={true} />);
    await screen.findByRole("heading", { name: "首页重构" });

    // Direction 1 (forward): Start switch to B first -> export A MUST be blocked!
    await user.click(screen.getByRole("button", { name: "发布校验" }));
    const exportBtn = screen.getByRole("button", { name: "导出本地历史" });
    expect(exportBtn).toBeDisabled();
    expect(exportHistory).not.toHaveBeenCalled();

    // Finish switch to B, then switch back to A, start export(A), switch to B (deferred), B resolves, then export(A) resolves.
    selectBDeferred.resolve({
      projects: viewA.projects,
      current: buildProjectB(),
    });
    expect(
      await screen.findByRole("heading", { name: "发布校验" }),
    ).toBeVisible();

    const selectBSecondDeferred = createDeferred<ProjectHomeView>();
    select
      .mockResolvedValueOnce(viewA)
      .mockImplementationOnce(() => selectBSecondDeferred.promise);

    await user.click(screen.getByRole("button", { name: "首页重构" }));
    expect(
      await screen.findByRole("heading", { name: "首页重构" }),
    ).toBeVisible();

    await user.click(screen.getByRole("button", { name: "导出本地历史" }));
    expect(exportHistory).toHaveBeenCalledWith("proj-a");

    await user.click(screen.getByRole("button", { name: "发布校验" }));
    selectBSecondDeferred.resolve({
      projects: viewA.projects,
      current: buildProjectB(),
    });
    expect(
      await screen.findByRole("heading", { name: "发布校验" }),
    ).toBeVisible();

    exportADeferred.resolve(undefined);
    await waitFor(() => {
      expect(screen.queryByText("本地历史已导出。")).toBeNull();
    });

    // Also verify rejected stale export(A) never bleeds error onto Project B.
    const exportARejectDeferred = createDeferred<void>();
    exportHistory.mockImplementationOnce(() => exportARejectDeferred.promise);
    select.mockResolvedValueOnce(viewA).mockResolvedValueOnce({
      projects: viewA.projects,
      current: buildProjectB(),
    });
    await user.click(screen.getByRole("button", { name: "首页重构" }));
    await screen.findByRole("heading", { name: "首页重构" });
    await user.click(screen.getByRole("button", { name: "导出本地历史" }));
    await user.click(screen.getByRole("button", { name: "发布校验" }));
    await screen.findByRole("heading", { name: "发布校验" });
    exportARejectDeferred.reject(new Error("late failure from A"));
    await waitFor(() => {
      expect(screen.queryByText("未能导出本地历史，请稍后重试。")).toBeNull();
      expect(screen.queryByText(/还不能确定是否已导出/)).toBeNull();
    });
  });

  it("P1-4: enforces strict mutex so deferred create cannot be duplicated by refresh and late export cannot unlock in-flight remove", async () => {
    const user = userEvent.setup();
    const viewA: ProjectHomeView = {
      projects: [
        { id: "proj-a", name: "首页重构" },
        { id: "proj-b", name: "发布校验" },
      ],
      current: buildProjectA(),
    };
    const viewB: ProjectHomeView = {
      projects: viewA.projects,
      current: buildProjectB(),
    };
    const createProjectDeferred = createDeferred<ProjectHomeView>();
    const exportADeferred = createDeferred<void>();
    const removeBDeferred = createDeferred<ProjectHomeView>();

    const { port, create, select, exportHistory, removeIndex } =
      createMockPort(viewA);
    create
      .mockImplementationOnce(() => createProjectDeferred.promise)
      .mockResolvedValueOnce({
        projects: viewA.projects,
        current: buildProjectA(),
      });
    exportHistory.mockImplementationOnce(() => exportADeferred.promise);
    removeIndex.mockImplementationOnce(() => removeBDeferred.promise);

    render(<ProjectHome port={port} active={true} />);
    await screen.findByRole("heading", { name: "首页重构" });

    // 1. Start deferred create("项目C") -> Refresh MUST be disabled so create cannot be unlocked/duplicated.
    await user.click(screen.getByRole("button", { name: "新建项目" }));
    await user.type(screen.getByLabelText("新项目名称"), "项目C");
    await user.click(screen.getByRole("button", { name: "创建项目" }));
    expect(create).toHaveBeenCalledTimes(1);
    expect(create).toHaveBeenCalledWith("项目C");
    expect(screen.getByRole("button", { name: "刷新" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "创建中…" })).toBeDisabled();

    // Resolve with authentic Project C.
    createProjectDeferred.resolve({
      projects: [...viewA.projects, { id: "proj-c", name: "项目C" }],
      current: {
        id: "proj-c",
        name: "项目C",
        revision: "rev-c-1",
        seats: [],
        items: [],
      },
    });
    expect(await screen.findByRole("heading", { name: "项目C" })).toBeVisible();

    // Forged create response (returns Project A instead of requested "项目D") must be rejected!
    await user.click(screen.getByRole("button", { name: "新建项目" }));
    await user.type(screen.getByLabelText("新项目名称"), "项目D");
    await user.click(screen.getByRole("button", { name: "创建项目" }));
    expect(
      await screen.findByText(
        "当前显示的项目与刚创建的不一致，请刷新核对后再试。",
      ),
    ).toBeVisible();
    expect(screen.getByRole("heading", { name: "项目C" })).toBeVisible();

    // Switch back to A to test late export vs in-flight remove.
    select.mockResolvedValueOnce(viewA).mockResolvedValueOnce(viewB);
    await user.click(screen.getByRole("button", { name: "首页重构" }));
    await screen.findByRole("heading", { name: "首页重构" });

    // 2. Start deferred export on A -> delete on A MUST be disabled during export!
    await user.click(screen.getByRole("button", { name: "导出本地历史" }));
    for (const btn of screen.getAllByRole("button", { name: /删除索引/ })) {
      expect(btn).toBeDisabled();
    }

    // Switch to B while export(A) is still pending, then start deferred remove on B.
    await user.click(screen.getByRole("button", { name: "发布校验" }));
    await screen.findByRole("heading", { name: "发布校验" });

    const rowB = within(screen.getByRole("list", { name: "成果列表" }))
      .getByText("项目乙同名条目")
      .closest("li") as HTMLElement;
    await user.click(within(rowB).getByRole("button", { name: /删除索引/ }));
    const dialogB = await screen.findByRole("dialog", {
      name: "确认删除这条索引？",
    });
    await user.click(
      within(dialogB).getByRole("button", { name: "确认删除索引" }),
    );
    expect(
      within(dialogB).getByRole("button", { name: "处理中…" }),
    ).toBeDisabled();

    // Late export(A) resolves -> MUST NOT unlock remove(B)!
    exportADeferred.resolve(undefined);
    await waitFor(() => {
      expect(
        within(dialogB).getByRole("button", { name: "处理中…" }),
      ).toBeDisabled();
    });
    expect(screen.queryByText("本地历史已导出。")).toBeNull();

    // Now resolve remove(B) -> completes cleanly.
    removeBDeferred.resolve({
      projects: viewA.projects,
      current: buildProjectB({ revision: "rev-b-2", items: [] }),
    });
    expect(await screen.findByText(/已删除该条索引/)).toBeVisible();
  });

  it("P1-5: never shows ai_inferred or delivered-only title as last confirmed completed outcome", async () => {
    // Case A: ai_inferred resume with lastCompletedTitle, but items only have delivered.
    const projectOnlyDelivered = buildProjectA({
      resume: {
        atMs: DAY_2_MS,
        lastCompletedTitle: "AI 推断的已完成稿",
        nextStep: "待核对",
        source: "ai_inferred",
      },
      items: [
        {
          id: "item-del",
          title: "已送达草案",
          stage: "delivered",
          atMs: DAY_2_MS,
          fileState: "present",
        },
      ],
    });
    const { port: port1 } = createMockPort({
      projects: [{ id: "proj-a", name: "首页重构" }],
      current: projectOnlyDelivered,
    });

    const { rerender } = render(<ProjectHome port={port1} active={true} />);
    const resume1 = await screen.findByRole("region", {
      name: "跨日续作摘要",
    });
    expect(within(resume1).getByText("暂无已确认成果")).toBeVisible();
    expect(within(resume1).queryByText("AI 推断的已完成稿")).toBeNull();
    expect(within(resume1).queryByText("已送达草案")).toBeNull();

    // Case B: native resume with lastCompletedTitle (no direct completed item), only delivered item exists.
    const projectNativeNoCompleted = buildProjectA({
      resume: {
        atMs: DAY_2_MS,
        lastCompletedTitle: "仅送达但写进标题的稿件",
        nextStep: "继续确认",
        source: "native",
      },
      items: [
        {
          id: "item-del",
          title: "仅送达但写进标题的稿件",
          stage: "delivered",
          atMs: DAY_2_MS,
          fileState: "present",
        },
      ],
    });
    const { port: port2 } = createMockPort({
      projects: [{ id: "proj-a", name: "首页重构" }],
      current: projectNativeNoCompleted,
    });

    rerender(<ProjectHome port={port2} active={true} />);
    const resume2 = await screen.findByRole("region", {
      name: "跨日续作摘要",
    });
    await waitFor(() => {
      expect(within(resume2).getByText("暂无已确认成果")).toBeVisible();
    });
    expect(within(resume2).queryByText("仅送达但写进标题的稿件")).toBeNull();

    // Case C: ai_inferred points to older completed item -> ignores inferred pointer and takes latest directly verified completed item.
    const projectInferredPointer = buildProjectA({
      resume: {
        atMs: DAY_2_MS,
        lastCompletedItemId: "item-old-done",
        lastCompletedTitle: "旧完成稿",
        nextStep: "待核对",
        source: "ai_inferred",
      },
      items: [
        {
          id: "item-old-done",
          title: "旧完成稿",
          stage: "completed",
          atMs: DAY_1_MS,
          fileState: "present",
        },
        {
          id: "item-new-done",
          title: "最新直接核验完成稿",
          stage: "completed",
          atMs: DAY_2_MS,
          fileState: "present",
        },
      ],
    });
    const { port: port3 } = createMockPort({
      projects: [{ id: "proj-a", name: "首页重构" }],
      current: projectInferredPointer,
    });
    rerender(<ProjectHome port={port3} active={true} />);
    const resume3 = await screen.findByRole("region", {
      name: "跨日续作摘要",
    });
    await waitFor(() => {
      expect(within(resume3).getByText("最新直接核验完成稿")).toBeVisible();
    });
  });

  it("P1-6: clears entire old scope on port switch with zero Project A residue when port B read fails, and re-verifies on active false->true preserving same-project filters", async () => {
    const user = userEvent.setup();
    const viewA: ProjectHomeView = {
      projects: [{ id: "proj-a", name: "首页重构" }],
      current: buildProjectA(),
    };
    const viewAUpdated: ProjectHomeView = {
      projects: viewA.projects,
      current: buildProjectA({ revision: "rev-a-2" }),
    };

    const { port: portA, read: readA } = createMockPort(viewA);
    readA.mockResolvedValueOnce(viewA).mockResolvedValueOnce(viewAUpdated);

    const { rerender } = render(<ProjectHome port={portA} active={true} />);
    await screen.findByRole("heading", { name: "首页重构" });

    // Apply same-project search & filter, then toggle active false -> true.
    const searchInput = screen.getByRole("searchbox", { name: "检索本地成果" });
    await user.type(searchInput, "架构");
    await user.selectOptions(
      screen.getByRole("combobox", { name: "按软件筛选" }),
      "claude-code",
    );

    rerender(<ProjectHome port={portA} active={false} />);
    rerender(<ProjectHome port={portA} active={true} />);

    // Must re-verify via portA.read("proj-a") and preserve same-project filters!
    await waitFor(() => {
      expect(readA).toHaveBeenCalledTimes(2);
    });
    expect(readA).toHaveBeenLastCalledWith("proj-a");
    expect(screen.getByRole("searchbox", { name: "检索本地成果" })).toHaveValue(
      "架构",
    );
    expect(screen.getByRole("combobox", { name: "按软件筛选" })).toHaveValue(
      "claude-code",
    );

    // Open create form draft & seat drawer on portA, then switch to portB whose read() fails!
    await user.click(screen.getByRole("button", { name: "新建项目" }));
    await user.type(screen.getByLabelText("新项目名称"), "旧工作区草稿");
    const seatRegion = screen.getByRole("region", { name: "绑定软件席位" });
    await user.click(within(seatRegion).getByRole("button", { name: /Codex/ }));
    expect(await screen.findByRole("dialog", { name: /Codex/ })).toBeVisible();

    const { port: portB, read: readB } = createMockPort({
      projects: [],
      current: null,
    });
    readB.mockRejectedValueOnce(new Error("workspace B read failed"));

    rerender(<ProjectHome port={portB} active={true} />);

    // Port B read failed -> ZERO residue of Project A!
    expect(await screen.findByText("暂未读取到项目数据")).toBeVisible();
    expect(screen.queryByRole("heading", { name: "首页重构" })).toBeNull();
    expect(screen.queryByText("首页信息架构定稿")).toBeNull();
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(screen.queryByDisplayValue("旧工作区草稿")).toBeNull();
  });

  it("P2: handles dangling/missing pending links honestly, locates missing-file local records, resets invalid filters after delete, distinguishes duplicate buttons, enforces structured cancelled & export receipts, and scopes settings to general software settings", async () => {
    const user = userEvent.setup();
    const projectWithEdgeCases = buildProjectA({
      pendingItems: [
        {
          id: "p-dangling-seat",
          title: "失效席位待办",
          atMs: DAY_1_MS,
          seatId: "seat-does-not-exist",
        },
        {
          id: "p-dangling-item",
          title: "失效记录待办",
          atMs: DAY_1_MS,
          itemId: "item-does-not-exist",
        },
        {
          id: "p-no-link",
          title: "无链接待办",
          atMs: DAY_1_MS,
        },
        {
          id: "p-missing-file-item",
          title: "定位缺失文件记录",
          atMs: DAY_1_MS,
          itemId: "item-shared",
        },
      ],
    });
    const viewA: ProjectHomeView = {
      projects: [{ id: "proj-a", name: "首页重构" }],
      current: projectWithEdgeCases,
    };
    const { port, openItem, removeIndex, exportHistory } =
      createMockPort(viewA);
    const onSeatSettings = vi.fn();

    render(
      <ProjectHome port={port} active={true} onSeatSettings={onSeatSettings} />,
    );
    const resumeRegion = await screen.findByRole("region", {
      name: "跨日续作摘要",
    });

    // P2-1: Dangling / unlinked pending items must NOT render dead action buttons; they clearly state unreachability.
    expect(within(resumeRegion).getByText("关联席位不可达")).toBeVisible();
    expect(within(resumeRegion).getByText("关联记录不可达")).toBeVisible();
    expect(within(resumeRegion).getByText("未关联可跳转目标")).toBeVisible();

    // P2-1: Filter away "共享条目甲" first, then click locate button on pending item -> clears hiding filter & locates local row!
    await user.selectOptions(
      screen.getByRole("combobox", { name: "按任务筛选" }),
      "信息架构",
    );
    expect(screen.queryByText("共享条目甲")).toBeNull();
    await user.click(
      within(resumeRegion).getByRole("button", {
        name: "定位本地记录：定位缺失文件记录",
      }),
    );
    expect(openItem).not.toHaveBeenCalled();
    const locatedRow = screen
      .getByText("共享条目甲")
      .closest("li") as HTMLElement;
    expect(locatedRow).toBeVisible();
    expect(locatedRow).toHaveAttribute("data-located", "true");

    // P2-3: Repeated buttons have distinguishable accessible names by item title.
    expect(
      screen.getByRole("button", { name: "删除索引：共享条目甲" }),
    ).toBeVisible();
    expect(
      screen.getByRole("button", { name: "删除索引：首页信息架构定稿" }),
    ).toBeVisible();

    // P2-2: Filter by date 2026-04-18 and task "历史归档" (unique to item-shared), then delete it -> invalid filters auto-reset!
    await user.selectOptions(
      screen.getByRole("combobox", { name: "按日期筛选" }),
      "2026-04-18",
    );
    await user.selectOptions(
      screen.getByRole("combobox", { name: "按任务筛选" }),
      "历史归档",
    );
    removeIndex.mockResolvedValueOnce({
      projects: viewA.projects,
      current: buildProjectA({
        revision: "rev-a-2",
        items: projectWithEdgeCases.items.filter((i) => i.id !== "item-shared"),
      }),
    });
    await user.click(
      screen.getByRole("button", { name: "删除索引：共享条目甲" }),
    );
    await user.click(
      within(
        await screen.findByRole("dialog", { name: "确认删除这条索引？" }),
      ).getByRole("button", { name: "确认删除索引" }),
    );
    expect(await screen.findByText(/已删除该条索引/)).toBeVisible();
    expect(screen.getByRole("combobox", { name: "按日期筛选" })).toHaveValue(
      "",
    );
    expect(screen.getByRole("combobox", { name: "按任务筛选" })).toHaveValue(
      "",
    );
    expect(
      within(screen.getByRole("list", { name: "成果列表" })).getByText(
        "首页信息架构定稿",
      ),
    ).toBeVisible();

    // P2-4: Only structured cancelled errors count as user cancellation; connection aborted / AbortError are errors; invalid receipts rejected!
    expect(isProjectHomeCancelledError(new Error("connection aborted"))).toBe(
      false,
    );
    expect(
      isProjectHomeCancelledError(
        Object.assign(new Error("aborted"), { name: "AbortError" }),
      ),
    ).toBe(false);
    expect(isProjectHomeCancelledError({ code: "aborted" })).toBe(false);
    expect(
      isProjectHomeCancelledError({ code: PROJECT_HOME_CANCELLED_CODE }),
    ).toBe(true);

    exportHistory
      .mockRejectedValueOnce(new Error("connection aborted"))
      .mockResolvedValueOnce({ exported: true, projectId: "proj-b" } as never)
      .mockResolvedValueOnce({ status: "failed" } as never)
      .mockRejectedValueOnce({ code: PROJECT_HOME_CANCELLED_CODE })
      .mockRejectedValueOnce({ code: "not_written" });

    // Transport abort / dropped ACK -> unconfirmed state (check target file, NEVER "未能导出...请重试" or "已取消导出")!
    await user.click(screen.getByRole("button", { name: "导出本地历史" }));
    expect(
      await screen.findByText(
        "还不能确定是否已导出，请先核对目标文件是否已写入。",
      ),
    ).toBeVisible();
    expect(screen.queryByText(/未能导出|未导出|请重试|请稍后重试/)).toBeNull();
    expect(screen.queryByText("已取消导出。")).toBeNull();

    await user.click(screen.getByRole("button", { name: "导出本地历史" }));
    expect(
      await screen.findByText(/导出结果不完整.*核对目标文件/),
    ).toBeVisible();
    expect(screen.queryByText("本地历史已导出。")).toBeNull();
    expect(screen.queryByText(/请重试|后重试/)).toBeNull();

    await user.click(screen.getByRole("button", { name: "导出本地历史" }));
    expect(
      await screen.findByText(/导出结果不完整.*核对目标文件/),
    ).toBeVisible();

    await user.click(screen.getByRole("button", { name: "导出本地历史" }));
    expect(await screen.findByText("已取消导出。")).toBeVisible();

    // Only provably not-written export failures advise retrying.
    await user.click(screen.getByRole("button", { name: "导出本地历史" }));
    expect(
      await screen.findByText("未能导出本地历史，未写入目标文件，请稍后重试。"),
    ).toBeVisible();

    // P2-5: SeatDrawer settings button explicitly opens general software settings (not per-seat settings).
    const seatRegion = screen.getByRole("region", { name: "绑定软件席位" });
    await user.click(within(seatRegion).getByRole("button", { name: /Codex/ }));
    const drawer = await screen.findByRole("dialog", { name: /Codex/ });
    expect(
      within(drawer).queryByRole("button", { name: "调整席位设置" }),
    ).toBeNull();
    await user.click(
      within(drawer).getByRole("button", { name: "打开通用软件设置" }),
    );
    expect(onSeatSettings).toHaveBeenCalledWith("codex");
    expect(within(drawer).getByText(/不单独修改本项目席位/)).toBeVisible();
  });

  it("P1-6 & P2-3: drops late portA responses after switching port while inactive and disambiguates duplicate-titled outcome buttons by timestamp", async () => {
    const portASelectDeferred = createDeferred<ProjectHomeView>();
    const viewA: ProjectHomeView = {
      projects: [
        { id: "proj-a", name: "首页重构" },
        { id: "proj-b", name: "发布校验" },
      ],
      current: buildProjectA({
        items: [
          {
            id: "dup-1",
            title: "同名交付稿",
            stage: "completed",
            atMs: DAY_1_MS,
            fileState: "present",
          },
          {
            id: "dup-2",
            title: "同名交付稿",
            stage: "saved",
            atMs: DAY_2_MS,
            fileState: "present",
          },
        ],
      }),
    };
    const { port: portA, select: selectA } = createMockPort(viewA);
    selectA.mockImplementationOnce(() => portASelectDeferred.promise);

    const viewB: ProjectHomeView = {
      projects: [{ id: "proj-b", name: "发布校验" }],
      current: buildProjectB(),
    };
    const { port: portB, read: readB } = createMockPort(viewB);

    const user = userEvent.setup();
    const { rerender } = render(<ProjectHome port={portA} active={true} />);
    await screen.findByRole("heading", { name: "首页重构" });

    // Duplicate-titled outcome buttons must have distinct accessible names including timestamps.
    expect(
      screen.getByRole("button", {
        name: "删除索引：同名交付稿（2026-04-18 10:30）",
      }),
    ).toBeVisible();
    expect(
      screen.getByRole("button", {
        name: "删除索引：同名交付稿（2026-04-19 09:15）",
      }),
    ).toBeVisible();

    // Start deferred select on portA, then switch to portB while active={false}.
    await user.click(screen.getByRole("button", { name: "发布校验" }));
    rerender(<ProjectHome port={portB} active={false} />);
    expect(readB).not.toHaveBeenCalled();

    // Late portA resolution must be completely ignored.
    portASelectDeferred.resolve({
      projects: viewA.projects,
      current: buildProjectA({ name: "过期项目甲" }),
    });
    expect(screen.queryByRole("heading", { name: "过期项目甲" })).toBeNull();
    expect(screen.queryByRole("heading", { name: "首页重构" })).toBeNull();

    // Activating portB reads portB cleanly.
    rerender(<ProjectHome port={portB} active={true} />);
    expect(
      await screen.findByRole("heading", { name: "发布校验" }),
    ).toBeVisible();
    expect(readB).toHaveBeenCalledTimes(1);
  });
});
