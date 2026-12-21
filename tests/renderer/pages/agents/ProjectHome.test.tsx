import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { ProjectHome } from "../../../../src/pages/agents/project-home";
import {
  collectCompletedLocalDays,
  countCompletedOutcomes,
  PROJECT_HOME_CANCELLED_CODE,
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
      source: "native",
      pendingCount: 1,
    },
    pendingItems: [
      {
        id: "pending-1",
        title: "待确认 Codex 席位记忆范围",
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
        capabilities: ["代码改动", "MCP"],
        pendingCount: 1,
        updatedAtMs: DAY_1_LATER_MS,
      },
      {
        id: "seat-claude",
        agentId: "claude-code",
        status: "unknown",
        modelLabel: null,
        billingIdentity: null,
        memoryScope: "未指定",
        capabilities: ["文档审校"],
        pendingCount: 0,
        updatedAtMs: null,
      },
    ],
    items: [
      {
        id: "item-done",
        title: "首页信息架构定稿",
        stage: "completed",
        atMs: DAY_1_LATER_MS,
        kind: "document",
        taskLabel: "信息架构",
        agentId: "claude-code",
        seatId: "seat-claude",
        fileState: "present",
        evidenceNote: "用户已确认终稿",
      },
      {
        id: "item-delivered",
        title: "席位契约草案",
        stage: "delivered",
        atMs: DAY_2_MS,
        kind: "change",
        taskLabel: "契约整理",
        agentId: "codex",
        seatId: "seat-codex",
        fileState: "present",
        evidenceNote: "接收端确认收到",
      },
      {
        id: "item-adopted",
        title: "样式令牌同步",
        stage: "adopted",
        atMs: DAY_2_MS,
        kind: "change",
        taskLabel: "样式对齐",
        agentId: "codex",
        seatId: "seat-codex",
        fileState: "unknown",
      },
      {
        id: "item-saved",
        title: "离线缓存草稿",
        stage: "saved",
        atMs: DAY_1_MS,
        kind: "document",
        taskLabel: "离线方案",
        agentId: "opencode",
        fileState: "present",
      },
      {
        id: "item-unknown-missing",
        title: "旧版原型截图包",
        stage: "unknown",
        atMs: DAY_1_MS,
        kind: "result",
        taskLabel: "历史归档",
        agentId: "codex",
        fileState: "missing",
        evidenceNote: "提交后未收到终态回执",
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
    seats: [
      {
        id: "seat-opencode",
        agentId: "opencode",
        status: "offline",
        modelLabel: "local-qwen",
        billingIdentity: "本机模型",
        memoryScope: "仅本项目",
        capabilities: ["本地检查"],
        pendingCount: 0,
      },
    ],
    items: [
      {
        id: "item-b-1",
        title: "打包清单复核",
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

function createMockPort(initialView: ProjectHomeView): {
  port: ProjectHomePort;
  read: ReturnType<typeof vi.fn<ProjectHomePort["read"]>>;
  create: ReturnType<typeof vi.fn<ProjectHomePort["create"]>>;
  select: ReturnType<typeof vi.fn<ProjectHomePort["select"]>>;
  removeIndex: ReturnType<typeof vi.fn<ProjectHomePort["removeIndex"]>>;
  openItem: ReturnType<typeof vi.fn<ProjectHomePort["openItem"]>>;
  exportHistory: ReturnType<typeof vi.fn<ProjectHomePort["exportHistory"]>>;
} {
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
    port: { read, create, select, removeIndex, openItem, exportHistory },
    read,
    create,
    select,
    removeIndex,
    openItem,
    exportHistory,
  };
}

describe("ProjectHome (AC-6A / AC-6C / AC-6D)", () => {
  it("AC-6A: shows cross-day resume summary with direct outcome/pending links and opens an in-place seat drawer without claiming delivery", async () => {
    const user = userEvent.setup();
    const projectA = buildProjectA();
    const { port, openItem } = createMockPort({
      projects: [
        { id: "proj-a", name: "首页重构" },
        { id: "proj-b", name: "发布校验" },
      ],
      current: projectA,
    });
    const onSeatSettings = vi.fn();
    const onHandoff = vi.fn();

    render(
      <ProjectHome
        port={port}
        active={true}
        onSeatSettings={onSeatSettings}
        onHandoff={onHandoff}
      />,
    );

    const resumeRegion = await screen.findByRole("region", {
      name: "跨日续作摘要",
    });
    expect(within(resumeRegion).getByText("首页信息架构定稿")).toBeVisible();
    expect(
      within(resumeRegion).getByText("核对席位抽屉和离线检索边界"),
    ).toBeVisible();
    expect(
      within(resumeRegion).getByText("待确认 Codex 席位记忆范围"),
    ).toBeVisible();

    await user.click(
      within(resumeRegion).getByRole("button", {
        name: "直达原成果：首页信息架构定稿",
      }),
    );
    expect(openItem).toHaveBeenCalledWith("proj-a", "item-done");

    const seatRegion = screen.getByRole("region", { name: "绑定软件席位" });
    const seatButton = within(seatRegion).getByRole("button", {
      name: /Codex/,
    });
    await user.click(seatButton);

    const drawer = await screen.findByRole("dialog", { name: /Codex/ });
    expect(within(drawer).getByText("gpt-5.4")).toBeVisible();
    expect(within(drawer).getByText("官方账号")).toBeVisible();
    expect(within(drawer).getByText("仅本项目")).toBeVisible();
    expect(within(drawer).getByText("代码改动")).toBeVisible();

    await user.click(
      within(drawer).getByRole("button", { name: "打开通用软件设置" }),
    );
    expect(onSeatSettings).toHaveBeenCalledWith("codex");

    await user.click(
      within(drawer).getByRole("button", { name: "检查会话交接" }),
    );
    expect(onHandoff).toHaveBeenCalledWith("proj-a", "seat-codex");
    expect(screen.queryByText(/已投递|交接成功|已发送成功/)).toBeNull();
  });

  it("AC-6A: marks AI-inferred resume summary as traceable and allows one-click local correction", async () => {
    const user = userEvent.setup();
    const projectA = buildProjectA({
      resume: {
        atMs: DAY_1_LATER_MS,
        lastCompletedItemId: "item-done",
        lastCompletedTitle: "首页信息架构定稿",
        nextStep: "AI 推断的待核对下一步",
        source: "ai_inferred",
        pendingCount: 1,
      },
    });
    const { port } = createMockPort({
      projects: [{ id: "proj-a", name: "首页重构" }],
      current: projectA,
    });

    render(<ProjectHome port={port} active={true} />);

    const resumeRegion = await screen.findByRole("region", {
      name: "跨日续作摘要",
    });
    expect(within(resumeRegion).getByText("AI 推断 · 待核对")).toBeVisible();

    await user.click(
      within(resumeRegion).getByRole("button", { name: "纠正摘要" }),
    );
    const correctionInput = within(resumeRegion).getByLabelText("更正下一步");
    await user.clear(correctionInput);
    await user.type(correctionInput, "先核对断网导出再整理权限");
    await user.click(
      within(resumeRegion).getByRole("button", { name: "应用更正" }),
    );

    expect(
      within(resumeRegion).getByText("先核对断网导出再整理权限"),
    ).toBeVisible();
    expect(within(resumeRegion).getByText(/已由你更正/)).toBeVisible();
  });

  it("AC-6C: enforces five-stage evidence honesty and counts only direct completed items", async () => {
    const user = userEvent.setup();
    const projectA = buildProjectA();
    const { port } = createMockPort({
      projects: [{ id: "proj-a", name: "首页重构" }],
      current: projectA,
    });

    expect(countCompletedOutcomes(projectA.items)).toBe(1);
    expect(
      collectCompletedLocalDays([
        { stage: "completed", atMs: DAY_1_MS },
        { stage: "completed", atMs: DAY_1_LATER_MS },
        { stage: "delivered", atMs: DAY_2_MS },
        { stage: "unknown", atMs: DAY_2_MS },
      ]),
    ).toHaveLength(1);

    render(<ProjectHome port={port} active={true} />);

    const outcomeList = await screen.findByRole("list", {
      name: "成果列表",
    });
    expect(within(outcomeList).getByText("已完成")).toBeVisible();
    expect(within(outcomeList).getByText("已送达")).toBeVisible();
    expect(within(outcomeList).getByText("已采用")).toBeVisible();
    expect(within(outcomeList).getByText("已保存")).toBeVisible();
    expect(within(outcomeList).getByText("结果未知")).toBeVisible();

    const completedStat = screen.getByTestId("project-completed-count");
    expect(completedStat).toHaveTextContent("1");

    // Opening an item or opening a seat drawer must never change completed count.
    await user.click(
      within(
        within(outcomeList)
          .getByText("席位契约草案")
          .closest("li") as HTMLElement,
      ).getByRole("button", { name: "打开原成果：席位契约草案" }),
    );
    expect(screen.getByTestId("project-completed-count")).toHaveTextContent(
      "1",
    );
  });

  it("AC-6C: blocks re-selecting while a switch is in flight and drops stale late read payloads after switching", async () => {
    const user = userEvent.setup();
    const projectA = buildProjectA();
    const projectB = buildProjectB();
    const initialView: ProjectHomeView = {
      projects: [
        { id: "proj-a", name: "首页重构" },
        { id: "proj-b", name: "发布校验" },
      ],
      current: projectA,
    };

    const deferredRefreshA = createDeferred<ProjectHomeView>();
    const deferredSelectB = createDeferred<ProjectHomeView>();

    const { port, read, select } = createMockPort(initialView);
    read
      .mockResolvedValueOnce(initialView)
      .mockImplementationOnce(() => deferredRefreshA.promise);
    select.mockImplementationOnce(() => deferredSelectB.promise);

    render(<ProjectHome port={port} active={true} />);
    await screen.findByRole("heading", { name: "首页重构" });

    // Start a slow refresh on A, then switch to B before refresh resolves.
    await user.click(screen.getByRole("button", { name: "刷新" }));
    await user.click(screen.getByRole("button", { name: "发布校验" }));

    // While switch to B is in flight, project switcher buttons MUST be disabled so no second select fires.
    expect(screen.getByRole("button", { name: "发布校验" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "首页重构" })).toBeDisabled();
    expect(select).toHaveBeenCalledTimes(1);
    expect(select).toHaveBeenCalledWith("proj-b");

    // Newer switch to B resolves first.
    deferredSelectB.resolve({
      projects: initialView.projects,
      current: projectB,
    });
    expect(
      await screen.findByRole("heading", { name: "发布校验" }),
    ).toBeVisible();
    expect(
      within(screen.getByRole("list", { name: "成果列表" })).getByText(
        "打包清单复核",
      ),
    ).toBeVisible();

    // Older refresh (A) arrives late and must be ignored without overwriting Project B.
    deferredRefreshA.resolve({
      projects: initialView.projects,
      current: buildProjectA({
        revision: "rev-a-2",
        items: [
          {
            id: "item-newer",
            title: "迟到的甲项目快照",
            stage: "completed",
            atMs: DAY_2_MS,
            fileState: "present",
          },
        ],
      }),
    });

    await waitFor(() => {
      expect(screen.getByRole("heading", { name: "发布校验" })).toBeVisible();
    });
    expect(
      within(screen.getByRole("list", { name: "成果列表" })).getByText(
        "打包清单复核",
      ),
    ).toBeVisible();
    expect(screen.queryByText("迟到的甲项目快照")).toBeNull();
  });

  it("AC-6D: supports offline filtering, marks external missing files honestly, and verifies readback before reporting index removal success", async () => {
    const user = userEvent.setup();
    const projectA = buildProjectA({
      items: buildProjectA().items.map((item) =>
        item.id === "item-unknown-missing"
          ? { ...item, manuallyReviewed: true }
          : item,
      ),
    });
    const initialView: ProjectHomeView = {
      projects: [{ id: "proj-a", name: "首页重构" }],
      current: projectA,
      offline: true,
    };
    const { port, removeIndex } = createMockPort(initialView);

    // First removal attempt returns a readback where item is STILL present (unconfirmed).
    removeIndex.mockResolvedValueOnce({
      ...initialView,
      current: projectA,
    });
    // Second removal attempt returns authoritative readback with item removed.
    removeIndex.mockResolvedValueOnce({
      ...initialView,
      current: buildProjectA({
        revision: "rev-a-2",
        items: projectA.items.filter(
          (item) => item.id !== "item-unknown-missing",
        ),
      }),
    });

    render(<ProjectHome port={port} active={true} />);

    expect(await screen.findByText(/离线模式/)).toBeVisible();

    const missingRow = screen
      .getByText("旧版原型截图包")
      .closest("li") as HTMLElement;
    expect(within(missingRow).getByText("原文件已缺失")).toBeVisible();
    expect(
      within(missingRow).getByRole("button", {
        name: "打开原成果：旧版原型截图包",
      }),
    ).toBeDisabled();

    // Filter by keyword, software, date, task, and stage.
    const outcomeList = screen.getByRole("list", { name: "成果列表" });
    const searchInput = screen.getByRole("searchbox", { name: "检索本地成果" });
    await user.type(searchInput, "原型截图");
    expect(within(outcomeList).getByText("旧版原型截图包")).toBeVisible();
    expect(within(outcomeList).queryByText("首页信息架构定稿")).toBeNull();

    // Also test software + stage filters.
    await user.selectOptions(
      screen.getByRole("combobox", { name: "按软件筛选" }),
      "codex",
    );
    await user.selectOptions(
      screen.getByRole("combobox", { name: "按状态筛选" }),
      "unknown",
    );
    expect(within(outcomeList).getByText("旧版原型截图包")).toBeVisible();

    // Attempt index removal -> confirm dialog must clarify original disk file is untouched.
    await user.click(
      within(missingRow).getByRole("button", {
        name: "删除索引：旧版原型截图包",
      }),
    );
    const confirmDialog = await screen.findByRole("dialog", {
      name: "确认删除这条索引？",
    });
    expect(within(confirmDialog).getByText(/不会删除磁盘/)).toBeVisible();

    await user.click(
      within(confirmDialog).getByRole("button", { name: "确认删除索引" }),
    );

    expect(removeIndex).toHaveBeenCalledWith({
      projectId: "proj-a",
      itemId: "item-unknown-missing",
      revision: "rev-a-1",
    });
    // Readback still had the item -> must NOT claim success.
    expect(
      await screen.findByText(
        "无法确认索引是否已删除。请先核对当前记录，再决定是否重试。",
      ),
    ).toBeVisible();
    expect(screen.queryByText(/已删除该条索引/)).toBeNull();

    // Retry removal -> readback confirms removal -> now report success.
    const rowAfterRetry = screen
      .getByText("旧版原型截图包")
      .closest("li") as HTMLElement;
    await user.click(
      within(rowAfterRetry).getByRole("button", {
        name: "删除索引：旧版原型截图包",
      }),
    );
    const retryDialog = await screen.findByRole("dialog", {
      name: "确认删除这条索引？",
    });
    await user.click(
      within(retryDialog).getByRole("button", { name: "确认删除索引" }),
    );

    expect(await screen.findByText(/已删除该条索引/)).toBeVisible();
    expect(screen.queryByText("旧版原型截图包")).toBeNull();
  });

  it("AC-6D: never reports export success when exportHistory is cancelled or superseded by project switch", async () => {
    const user = userEvent.setup();
    const exportDeferred = createDeferred<void>();
    const projectB = buildProjectB();
    const { port, exportHistory, select } = createMockPort({
      projects: [
        { id: "proj-a", name: "首页重构" },
        { id: "proj-b", name: "发布校验" },
      ],
      current: buildProjectA(),
    });
    const cancelError = Object.assign(new Error("User cancelled"), {
      code: PROJECT_HOME_CANCELLED_CODE,
    });
    exportHistory
      .mockRejectedValueOnce(cancelError)
      .mockImplementationOnce(() => exportDeferred.promise);
    select.mockResolvedValueOnce({
      projects: [
        { id: "proj-a", name: "首页重构" },
        { id: "proj-b", name: "发布校验" },
      ],
      current: projectB,
    });

    render(<ProjectHome port={port} active={true} />);
    await screen.findByRole("heading", { name: "首页重构" });

    await user.click(screen.getByRole("button", { name: "导出本地历史" }));
    expect(exportHistory).toHaveBeenCalledWith("proj-a");

    expect(await screen.findByText("已取消导出。")).toBeVisible();
    expect(screen.queryByText(/已导出|导出成功/)).toBeNull();

    // Start second export, switch to Project B before it finishes -> stale export resolution must not bleed onto Project B.
    await user.click(screen.getByRole("button", { name: "导出本地历史" }));
    await user.click(screen.getByRole("button", { name: "发布校验" }));
    await screen.findByRole("heading", { name: "发布校验" });

    exportDeferred.resolve(undefined);
    await waitFor(() => {
      expect(screen.queryByText("本地历史已导出。")).toBeNull();
    });
  });

  it("renders honest empty states with no fabricated examples and creates a new project on valid submit", async () => {
    const user = userEvent.setup();
    const emptyView: ProjectHomeView = { projects: [], current: null };
    const createdView: ProjectHomeView = {
      projects: [{ id: "proj-new", name: "文档归档" }],
      current: {
        id: "proj-new",
        name: "文档归档",
        revision: "rev-1",
        seats: [],
        items: [],
      },
    };
    const { port, create } = createMockPort(emptyView);
    create.mockResolvedValueOnce(createdView);

    render(<ProjectHome port={port} active={true} />);

    expect(await screen.findByText("还没有项目")).toBeVisible();

    const nameInput = screen.getByLabelText("新项目名称");
    await user.click(screen.getByRole("button", { name: "创建项目" }));
    expect(create).not.toHaveBeenCalled();
    expect(screen.getByText("请输入项目名称。")).toBeVisible();

    await user.type(nameInput, "  文档归档  ");
    await user.click(screen.getByRole("button", { name: "创建项目" }));

    expect(create).toHaveBeenCalledWith("文档归档");
    expect(
      await screen.findByRole("heading", { name: "文档归档" }),
    ).toBeVisible();
    expect(screen.getByText("当前项目尚未绑定软件席位。")).toBeVisible();
    expect(screen.getByText("当前项目还没有本地成果记录。")).toBeVisible();
  });

  it("sanitizes host errors without exposing raw Error.message and lets pending item jump straight to its seat drawer", async () => {
    const user = userEvent.setup();
    const { port, openItem } = createMockPort({
      projects: [{ id: "proj-a", name: "首页重构" }],
      current: buildProjectA(),
    });
    openItem.mockRejectedValueOnce(
      new Error("EACCES /Users/secret/private.md"),
    );

    render(<ProjectHome port={port} active={true} />);
    const resumeRegion = await screen.findByRole("region", {
      name: "跨日续作摘要",
    });

    // Direct open failure must never leak private path or raw error message.
    await user.click(
      within(resumeRegion).getByRole("button", {
        name: "直达原成果：首页信息架构定稿",
      }),
    );
    expect(
      await screen.findByText("未能打开该原成果，请确认原文件位置后重试。"),
    ).toBeVisible();
    expect(screen.queryByText(/EACCES|\/Users\/secret/)).toBeNull();

    // Pending item links directly to its seat drawer in-place.
    await user.click(
      within(resumeRegion).getByRole("button", {
        name: "查看席位：待确认 Codex 席位记忆范围",
      }),
    );
    expect(await screen.findByRole("dialog", { name: /Codex/ })).toBeVisible();
  });
});

it("AC-6B opens the project-bound manual handoff from the selected seat and returns without submitting", async () => {
  const user = userEvent.setup();
  const scope = "12345678-1234-4123-8123-123456789000";
  const { port } = createMockPort({
    scope,
    projects: [{ id: "proj-a", name: "首页重构" }],
    current: buildProjectA(),
  });
  const handoff = {
    preview: vi.fn().mockRejectedValue(new Error("ruleConflict")),
    prepare: vi.fn(),
  };
  render(<ProjectHome port={port} active handoff={handoff} />);
  const group = await screen.findByRole("region", { name: "绑定软件席位" });
  await user.click(within(group).getByRole("button", { name: /Codex/ }));
  const start = await screen.findByRole("button", { name: "检查会话交接" });
  await user.click(start);
  const dialog = await screen.findByRole("dialog", { name: "检查会话交接" });
  const field = within(dialog).getByRole("combobox");
  expect(handoff.preview).not.toHaveBeenCalled();
  await user.selectOptions(field, "claude-code");
  expect(handoff.preview).toHaveBeenCalledWith(
    scope,
    expect.objectContaining({ targetAgent: "claude-code" }),
  );
  await user.keyboard("{Escape}");
  await waitFor(() => expect(start).toHaveFocus());
  expect(handoff.prepare).not.toHaveBeenCalled();
});
