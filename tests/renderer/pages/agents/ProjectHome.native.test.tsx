import { useState } from "react";
import {
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { ProjectHome } from "../../../../src/pages/agents/project-home";
import {
  type ProjectDetail,
  type ProjectHomePort,
  type ProjectHomeView,
  type ProjectOutcomeContent,
} from "../../../../src/shared/features/project-home";
import { createProjectHomePort } from "../../../../src/shared/platform/tauri/feature-ports/projectHome";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

const SCOPE_1 = "11111111-1111-4111-8111-111111111111";
const SCOPE_2 = "22222222-2222-4222-8222-222222222222";
const PROJ_A_ID = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const PROJ_B_ID = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
const SEAT_A_ID = "10000000-0000-4000-8000-000000000001";
const SEAT_B_ID = "20000000-0000-4000-8000-000000000002";
const ITEM_A1_ID = "30000000-0000-4000-8000-000000000001";
const ITEM_B1_ID = "40000000-0000-4000-8000-000000000001";
const REV_A1 = "a".repeat(64);
const REV_A2 = "1".repeat(64);
const REV_B1 = "b".repeat(64);
const TS = 1_760_000_000_000;

function createDeferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function buildProjectA(overrides: Partial<ProjectDetail> = {}): ProjectDetail {
  return {
    id: PROJ_A_ID,
    name: "首页重构",
    revision: REV_A1,
    updatedAtMs: TS,
    resume: {
      atMs: TS,
      lastCompletedItemId: ITEM_A1_ID,
      lastCompletedTitle: "架构定稿",
      nextStep: "初始下一步",
      source: "ai_inferred",
      pendingCount: 0,
    },
    seats: [
      {
        id: SEAT_A_ID,
        agentId: "codex",
        status: "ready",
        modelLabel: "gpt-5.4",
      },
    ],
    items: [
      {
        id: ITEM_A1_ID,
        title: "架构定稿",
        stage: "completed",
        atMs: TS,
        kind: "document",
        agentId: "codex",
        seatId: SEAT_A_ID,
        fileState: "present",
        openable: true,
      },
    ],
    ...overrides,
  };
}

function buildProjectB(overrides: Partial<ProjectDetail> = {}): ProjectDetail {
  return {
    id: PROJ_B_ID,
    name: "发布校验",
    revision: REV_B1,
    updatedAtMs: TS,
    resume: {
      atMs: TS,
      lastCompletedItemId: ITEM_B1_ID,
      lastCompletedTitle: "发布清单",
      nextStep: "项目乙下一步",
      source: "native",
      pendingCount: 0,
    },
    seats: [
      {
        id: SEAT_B_ID,
        agentId: "claude-code",
        status: "ready",
        modelLabel: "claude-sonnet",
      },
    ],
    items: [
      {
        id: ITEM_B1_ID,
        title: "发布清单",
        stage: "completed",
        atMs: TS,
        kind: "result",
        agentId: "claude-code",
        seatId: SEAT_B_ID,
        fileState: "present",
        openable: true,
      },
    ],
    ...overrides,
  };
}

function makeViewA(overrides: Partial<ProjectHomeView> = {}): ProjectHomeView {
  return {
    scope: SCOPE_1,
    projects: [
      { id: PROJ_A_ID, name: "首页重构", updatedAtMs: TS },
      { id: PROJ_B_ID, name: "发布校验", updatedAtMs: TS },
    ],
    current: buildProjectA(),
    ...overrides,
  };
}

function makeViewB(overrides: Partial<ProjectHomeView> = {}): ProjectHomeView {
  return {
    scope: SCOPE_2,
    projects: [
      { id: PROJ_A_ID, name: "首页重构", updatedAtMs: TS },
      { id: PROJ_B_ID, name: "发布校验", updatedAtMs: TS },
    ],
    current: buildProjectB(),
    ...overrides,
  };
}

function createFullMockPort(initialView: ProjectHomeView) {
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
  const saveNextStep = vi
    .fn<NonNullable<ProjectHomePort["saveNextStep"]>>()
    .mockResolvedValue(initialView);
  const openItem = vi
    .fn<ProjectHomePort["openItem"]>()
    .mockResolvedValue(undefined);
  const exportHistory = vi
    .fn<ProjectHomePort["exportHistory"]>()
    .mockResolvedValue({
      projectId: initialView.current?.id ?? PROJ_A_ID,
      status: "exported",
    });

  return {
    port: {
      read,
      create,
      select,
      removeIndex,
      saveNextStep,
      openItem,
      exportHistory,
    } satisfies ProjectHomePort,
    read,
    create,
    select,
    removeIndex,
    saveNextStep,
    openItem,
    exportHistory,
  };
}

describe("ProjectHome native integration: onView, real saveNextStep, and read-only outcome dialog", () => {
  beforeEach(() => {
    invoke.mockReset();
  });

  it("calls onView only when validated state is applied and never loops with unstable inline callbacks", async () => {
    const user = userEvent.setup();
    const viewA = makeViewA();
    const viewB = makeViewB();
    const { port, read, select } = createFullMockPort(viewA);
    select
      .mockResolvedValueOnce(viewA) // forged: asked for B, returned A -> must NOT trigger onView
      .mockResolvedValueOnce(viewB);

    const observed: Array<string | null> = [];
    function HostHarness() {
      const [boundId, setBoundId] = useState<string | null>(null);
      return (
        <div>
          <span data-testid="bound-project">{boundId ?? "none"}</span>
          <ProjectHome
            port={port}
            active={true}
            onView={(nextView) => {
              const id = nextView.current?.id ?? null;
              observed.push(id);
              setBoundId(id);
            }}
          />
        </div>
      );
    }

    render(<HostHarness />);
    expect(
      await screen.findByRole("heading", { name: "首页重构" }),
    ).toBeVisible();
    expect(screen.getByTestId("bound-project")).toHaveTextContent(PROJ_A_ID);
    expect(read).toHaveBeenCalledTimes(1);
    expect(observed).toEqual([PROJ_A_ID]);

    // Forged select response (returns A when switching to B) must NOT fire onView.
    await user.click(screen.getByRole("button", { name: "发布校验" }));
    expect(await screen.findByText(/切换结果与目标项目不一致/)).toBeVisible();
    expect(observed).toEqual([PROJ_A_ID]);

    // Authentic switch to B fires onView once with B, with zero extra reads.
    await user.click(screen.getByRole("button", { name: "发布校验" }));
    expect(
      await screen.findByRole("heading", { name: "发布校验" }),
    ).toBeVisible();
    expect(screen.getByTestId("bound-project")).toHaveTextContent(PROJ_B_ID);
    expect(observed).toEqual([PROJ_A_ID, PROJ_B_ID]);
    expect(read).toHaveBeenCalledTimes(1);
  });

  it("saves nextStep via real port, validates 1-400 chars, keeps draft on failure without bleeding across projects, and never claims saved on legacy mocks", async () => {
    const user = userEvent.setup();
    const viewA = makeViewA();
    const viewB = makeViewB();
    const savedViewA = makeViewA({
      current: buildProjectA({
        revision: REV_A2,
        resume: {
          atMs: TS,
          lastCompletedItemId: ITEM_A1_ID,
          lastCompletedTitle: "架构定稿",
          nextStep: "核对回读并完成验收",
          source: "native",
          pendingCount: 0,
        },
      }),
    });

    const { port, saveNextStep, select } = createFullMockPort(viewA);
    saveNextStep
      .mockRejectedValueOnce(new Error("SQLITE_BUSY /Users/secret/db.sqlite"))
      .mockResolvedValueOnce(viewB) // cross-project spoof!
      .mockResolvedValueOnce(savedViewA);
    select.mockResolvedValueOnce(viewB);

    const onView = vi.fn();
    render(<ProjectHome port={port} active={true} onView={onView} />);
    const resumeRegion = await screen.findByRole("region", {
      name: "跨日续作摘要",
    });

    await user.click(
      within(resumeRegion).getByRole("button", { name: "纠正摘要" }),
    );
    const input = within(resumeRegion).getByLabelText("更正下一步");

    // 401 chars rejected locally before IPC, preserving editor.
    await user.clear(input);
    await user.click(input);
    await user.paste("字".repeat(401));
    await user.click(
      within(resumeRegion).getByRole("button", { name: "应用更正" }),
    );
    expect(saveNextStep).not.toHaveBeenCalled();
    expect(within(resumeRegion).getByText(/400/)).toBeVisible();
    expect(input).toHaveValue("字".repeat(401));

    // Real failure preserves draft and sanitizes raw error message.
    await user.clear(input);
    await user.type(input, "核对回读并完成验收");
    await user.click(
      within(resumeRegion).getByRole("button", { name: "应用更正" }),
    );

    expect(saveNextStep).toHaveBeenCalledWith({
      projectId: PROJ_A_ID,
      nextStep: "核对回读并完成验收",
      revision: REV_A1,
    });
    expect(
      await within(resumeRegion).findByText(/未能保存下一步/),
    ).toBeVisible();
    expect(screen.queryByText(/SQLITE_BUSY|\/Users\/secret/)).toBeNull();
    expect(screen.queryByText("下一步已保存。")).toBeNull();
    expect(within(resumeRegion).queryByText(/已保存/)).toBeNull();
    expect(within(resumeRegion).getByLabelText("更正下一步")).toHaveValue(
      "核对回读并完成验收",
    );

    // Cross-project spoofed readback is rejected and preserves draft without switching to B!
    await user.click(
      within(resumeRegion).getByRole("button", { name: "应用更正" }),
    );
    expect(await within(resumeRegion).findByText(/未能确认/)).toBeVisible();
    expect(screen.getByRole("heading", { name: "首页重构" })).toBeVisible();
    expect(within(resumeRegion).getByLabelText("更正下一步")).toHaveValue(
      "核对回读并完成验收",
    );

    // Successful save with exact readback closes editor, updates view, notifies onView, and reports saved.
    await user.click(
      within(resumeRegion).getByRole("button", { name: "应用更正" }),
    );
    expect(await screen.findByText("下一步已保存。")).toBeVisible();
    expect(within(resumeRegion).getByText("核对回读并完成验收")).toBeVisible();
    expect(within(resumeRegion).queryByLabelText("更正下一步")).toBeNull();
    expect(onView).toHaveBeenLastCalledWith(savedViewA);

    // Fail on edit again, then switch to Project B -> Project A's unsaved draft MUST NOT leak onto Project B!
    saveNextStep.mockRejectedValueOnce(new Error("network/disk error"));
    await user.click(
      within(resumeRegion).getByRole("button", { name: "纠正摘要" }),
    );
    const input2 = within(resumeRegion).getByLabelText("更正下一步");
    await user.clear(input2);
    await user.type(input2, "仅属于项目甲的失败草稿");
    await user.click(
      within(resumeRegion).getByRole("button", { name: "应用更正" }),
    );
    expect(
      await within(resumeRegion).findByText(/未能保存下一步/),
    ).toBeVisible();
    expect(input2).toHaveValue("仅属于项目甲的失败草稿");

    await user.click(screen.getByRole("button", { name: "发布校验" }));
    expect(
      await screen.findByRole("heading", { name: "发布校验" }),
    ).toBeVisible();
    expect(screen.queryByText("仅属于项目甲的失败草稿")).toBeNull();
    expect(screen.queryByLabelText("更正下一步")).toBeNull();
    expect(screen.getByText("项目乙下一步")).toBeVisible();
  });

  it("displays native outcome as pure plain text without HTML injection, clears on close, and drops late or cross-project outcome receipts", async () => {
    const user = userEvent.setup();
    const viewA = makeViewA();
    const viewB = makeViewB();
    const lateOpenDeferred = createDeferred<ProjectOutcomeContent>();
    const { port, openItem, select } = createFullMockPort(viewA);
    select.mockResolvedValueOnce(viewB);

    const htmlPayload =
      '<script>window.__xss=1</script><img src=x onerror="alert(1)"><b>纯文本正文</b>';
    openItem
      .mockResolvedValueOnce({
        projectId: PROJ_B_ID,
        itemId: ITEM_A1_ID,
        outputText: "跨项目伪回执正文",
      })
      .mockResolvedValueOnce({
        projectId: PROJ_A_ID,
        itemId: ITEM_A1_ID,
        outputText: htmlPayload,
      })
      .mockImplementationOnce(() => lateOpenDeferred.promise);

    const consoleLogSpy = vi.spyOn(console, "log").mockImplementation(() => {});
    const consoleInfoSpy = vi
      .spyOn(console, "info")
      .mockImplementation(() => {});

    render(<ProjectHome port={port} active={true} />);
    await screen.findByRole("heading", { name: "首页重构" });

    // 1. Cross-project spoofed outcome DTO must be rejected and never shown.
    await user.click(
      screen.getByRole("button", { name: "打开原成果：架构定稿" }),
    );
    expect(await screen.findByText(/成果正文无效/)).toBeVisible();
    expect(screen.queryByText("跨项目伪回执正文")).toBeNull();
    expect(screen.queryByRole("dialog")).toBeNull();

    // 2. Valid HTML text opens read-only Dialog as plain text with ZERO HTML injection.
    await user.click(
      screen.getByRole("button", { name: "打开原成果：架构定稿" }),
    );
    const dialog = await screen.findByRole("dialog", { name: /架构定稿/ });
    expect(within(dialog).getByText(htmlPayload)).toBeVisible();
    expect(dialog.querySelector("script")).toBeNull();
    expect(dialog.querySelector("img")).toBeNull();
    expect(dialog.querySelector("b")).toBeNull();
    expect(consoleLogSpy).not.toHaveBeenCalled();
    expect(consoleInfoSpy).not.toHaveBeenCalled();

    // 3. Closing the dialog immediately clears the outcome text from DOM.
    await user.click(within(dialog).getByRole("button", { name: "关闭" }));
    await waitFor(() => {
      expect(screen.queryByRole("dialog")).toBeNull();
    });
    expect(screen.queryByText(htmlPayload)).toBeNull();

    // 4. Start deferred openItem on Project A, switch to Project B before receipt arrives -> late content MUST be dropped!
    await user.click(
      screen.getByRole("button", { name: "打开原成果：架构定稿" }),
    );
    await user.click(screen.getByRole("button", { name: "发布校验" }));
    expect(
      await screen.findByRole("heading", { name: "发布校验" }),
    ).toBeVisible();

    lateOpenDeferred.resolve({
      projectId: PROJ_A_ID,
      itemId: ITEM_A1_ID,
      outputText: "晚到的项目甲敏感正文",
    });
    await waitFor(() => {
      expect(screen.queryByRole("dialog")).toBeNull();
    });
    expect(screen.queryByText("晚到的项目甲敏感正文")).toBeNull();

    consoleLogSpy.mockRestore();
    consoleInfoSpy.mockRestore();
  });

  it("integrates ProjectHome end-to-end with createProjectHomePort() against malformed DTOs and real native commands", async () => {
    const user = userEvent.setup();
    const nativePort = createProjectHomePort();
    const viewA = makeViewA();

    // 1st read returns malformed DTO (missing scope) -> UI shows safe error and stays clean.
    invoke.mockResolvedValueOnce({
      projects: viewA.projects,
      current: viewA.current,
    });
    render(<ProjectHome port={nativePort} active={true} />);
    expect(await screen.findByText("暂未读取到项目数据")).toBeVisible();

    // Retry read succeeds with valid native DTO.
    invoke.mockResolvedValueOnce(viewA);
    await user.click(screen.getByRole("button", { name: "重新读取" }));
    expect(
      await screen.findByRole("heading", { name: "首页重构" }),
    ).toBeVisible();

    // Open item through real native port -> displays plain text in Dialog.
    invoke.mockResolvedValueOnce({
      projectId: PROJ_A_ID,
      itemId: ITEM_A1_ID,
      outputText: "原生核验结果正文",
    });
    await user.click(
      screen.getByRole("button", { name: "打开原成果：架构定稿" }),
    );
    const dialog = await screen.findByRole("dialog", { name: /架构定稿/ });
    expect(within(dialog).getByText("原生核验结果正文")).toBeVisible();

    // Closing dialog and testing native export receipts (cancelled, path leak rejected, exported).
    await user.click(within(dialog).getByRole("button", { name: "关闭" }));
    await waitFor(() => {
      expect(screen.queryByRole("dialog")).toBeNull();
    });

    invoke
      .mockResolvedValueOnce({
        projectId: PROJ_A_ID,
        status: "exported",
        path: "/Users/secret/export.json",
      })
      .mockResolvedValueOnce({
        projectId: PROJ_A_ID,
        status: "cancelled",
      })
      .mockResolvedValueOnce({
        projectId: PROJ_A_ID,
        status: "exported",
      });

    await user.click(screen.getByRole("button", { name: "导出本地历史" }));
    expect(
      await screen.findByText(
        "导出回执无效，无法确认本地历史是否已导出，请先核对目标文件。",
      ),
    ).toBeVisible();
    expect(screen.queryByText(/\/Users\/secret/)).toBeNull();
    expect(screen.queryByText("本地历史已导出。")).toBeNull();
    expect(screen.queryByText(/未能导出|请重试|请稍后重试/)).toBeNull();

    await user.click(screen.getByRole("button", { name: "导出本地历史" }));
    expect(await screen.findByText("已取消导出。")).toBeVisible();
    expect(screen.queryByText("本地历史已导出。")).toBeNull();

    await user.click(screen.getByRole("button", { name: "导出本地历史" }));
    expect(await screen.findByText("本地历史已导出。")).toBeVisible();
    expect(screen.queryByText(/导出回执无效/)).toBeNull();
  });

  it("clears read-only outcome dialog on revision change or deactivation, rejects oversized >65536 UTF-8 text, and never claims saved on legacy mock without saveNextStep", async () => {
    const user = userEvent.setup();
    const viewA = makeViewA();
    const viewARev2 = makeViewA({
      current: buildProjectA({ revision: REV_A2 }),
    });
    const { port, read, openItem } = createFullMockPort(viewA);
    read.mockResolvedValueOnce(viewA).mockResolvedValueOnce(viewARev2);

    const oversizeUtf8 = "中".repeat(21846);
    openItem
      .mockResolvedValueOnce({
        projectId: PROJ_A_ID,
        itemId: ITEM_A1_ID,
        outputText: oversizeUtf8,
      })
      .mockResolvedValueOnce({
        projectId: PROJ_A_ID,
        itemId: ITEM_A1_ID,
        outputText: "版本一敏感只读正文",
      });

    const { rerender } = render(<ProjectHome port={port} active={true} />);
    await screen.findByRole("heading", { name: "首页重构" });

    // Oversized >65536 UTF-8 byte outcome rejected without opening dialog.
    await user.click(
      screen.getByRole("button", { name: "打开原成果：架构定稿" }),
    );
    expect(await screen.findByText(/成果正文无效/)).toBeVisible();
    expect(screen.queryByRole("dialog")).toBeNull();

    // Valid open shows dialog; hiding & returning with new revision clears content!
    await user.click(
      screen.getByRole("button", { name: "打开原成果：架构定稿" }),
    );
    expect(
      await screen.findByRole("dialog", { name: /架构定稿/ }),
    ).toBeVisible();
    expect(screen.getByText("版本一敏感只读正文")).toBeVisible();

    rerender(<ProjectHome port={port} active={false} />);
    expect(screen.queryByText("版本一敏感只读正文")).toBeNull();

    rerender(<ProjectHome port={port} active={true} />);
    await waitFor(() => {
      expect(read).toHaveBeenCalledTimes(2);
    });
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(screen.queryByText("版本一敏感只读正文")).toBeNull();

    // Legacy port without saveNextStep must NEVER claim saved.
    const legacyPort: ProjectHomePort = {
      read: vi.fn().mockResolvedValue(viewA),
      create: vi.fn().mockResolvedValue(viewA),
      select: vi.fn().mockResolvedValue(viewA),
      removeIndex: vi.fn().mockResolvedValue(viewA),
      openItem: vi.fn().mockResolvedValue(undefined),
      exportHistory: vi.fn().mockResolvedValue(undefined),
    };
    rerender(<ProjectHome port={legacyPort} active={true} />);
    const resumeRegion = await screen.findByRole("region", {
      name: "跨日续作摘要",
    });
    await user.click(
      within(resumeRegion).getByRole("button", { name: "纠正摘要" }),
    );
    const input = within(resumeRegion).getByLabelText("更正下一步");
    await user.clear(input);
    await user.type(input, "仅本地更正不下结论");
    await user.click(
      within(resumeRegion).getByRole("button", { name: "应用更正" }),
    );
    expect(within(resumeRegion).getByText("仅本地更正不下结论")).toBeVisible();
    expect(
      within(resumeRegion).getByText("已由你更正（仅当前视图）"),
    ).toBeVisible();
    expect(screen.queryByText("下一步已保存。")).toBeNull();
    expect(within(resumeRegion).queryByText(/已保存/)).toBeNull();
  });
});

it("protects typed input while editing and permits switching once the draft is verified", async () => {
  const { port } = createFullMockPort(makeViewA());
  const { rerender } = render(<ProjectHome port={port} protectDraft />);
  const switcher = await screen.findByRole("button", { name: "发布校验" });
  expect(switcher).toBeDisabled();
  expect(screen.getByRole("button", { name: "新建项目" })).toBeDisabled();
  expect(screen.getByText(/先保存.*草稿/)).toBeVisible();
  rerender(<ProjectHome port={port} />);
  expect(switcher).toBeEnabled();
});

describe("ProjectHome #511 regression suite (switch/create ACK loss, export pending_verification, limits/truncation, pending review callbacks)", () => {
  beforeEach(() => {
    invoke.mockReset();
  });

  it("1. prevents double-click B or B->C during in-flight switch and reconciles dropped-ACK select/create via targetless read() and hide/show without resending or reviving old confirmations", async () => {
    const user = userEvent.setup();
    const projCId = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
    const revC1 = "c".repeat(64);
    const projectsABC = [
      { id: PROJ_A_ID, name: "首页重构", updatedAtMs: TS },
      { id: PROJ_B_ID, name: "发布校验", updatedAtMs: TS },
      { id: projCId, name: "归档验收", updatedAtMs: TS },
    ];
    const viewA = makeViewA({ projects: projectsABC });
    const viewB = makeViewB({ projects: projectsABC });
    const viewC: ProjectHomeView = {
      scope: SCOPE_2,
      projects: projectsABC,
      current: {
        id: projCId,
        name: "归档验收",
        revision: revC1,
        seats: [],
        items: [],
      },
    };

    const nativePort = createProjectHomePort();
    const selectBDeferred = createDeferred<unknown>();
    invoke
      .mockResolvedValueOnce(viewA) // initial read
      .mockImplementationOnce(() => selectBDeferred.promise); // 1st select(B)

    const { rerender } = render(
      <ProjectHome port={nativePort} active={true} />,
    );
    await screen.findByRole("heading", { name: "首页重构" });

    // Click B and immediately fire synchronous B & C clicks in the same tick before re-render -> function-level guard MUST block 2nd select!
    const btnB = screen.getByRole("button", { name: "发布校验" });
    const btnC = screen.getByRole("button", { name: "归档验收" });
    fireEvent.click(btnB);
    fireEvent.click(btnB);
    fireEvent.click(btnC);
    await waitFor(() => {
      expect(btnB).toBeDisabled();
      expect(btnC).toBeDisabled();
      expect(screen.getByRole("button", { name: "首页重构" })).toBeDisabled();
    });
    expect(invoke).toHaveBeenCalledTimes(2); // read + select(B) only

    selectBDeferred.resolve(viewB);
    expect(
      await screen.findByRole("heading", { name: "发布校验" }),
    ).toBeVisible();

    // Dropped-ACK select(C): backend persisted C, select rejects -> auto targetless read() reconciles directly to C!
    invoke
      .mockRejectedValueOnce(new Error("IPC ACK dropped"))
      .mockResolvedValueOnce(viewC);
    await user.click(screen.getByRole("button", { name: "归档验收" }));
    expect(
      await screen.findByRole("heading", { name: "归档验收" }),
    ).toBeVisible();
    expect(invoke).toHaveBeenLastCalledWith("read_workbench_project", {
      request: { projectId: null },
    });

    // Dropped-ACK select(A) AND immediate read() ALSO fails -> manual Refresh and hide->show use targetless read() without auto-resending select!
    invoke
      .mockRejectedValueOnce(new Error("IPC ACK dropped"))
      .mockRejectedValueOnce(new Error("transient read error"))
      .mockResolvedValueOnce(viewA); // hide -> show targetless reverify succeeds!

    const selectCallsBefore = invoke.mock.calls.filter(
      ([cmd]) => cmd === "select_workbench_project",
    ).length;

    await user.click(screen.getByRole("button", { name: "首页重构" }));
    expect(await screen.findByText(/尚未确认/)).toBeVisible();
    // Manual Refresh MUST stay enabled so user can recover.
    expect(screen.getByRole("button", { name: "刷新" })).toBeEnabled();

    // Hide -> show triggers targetless read(), does NOT resend select_workbench_project!
    rerender(<ProjectHome port={nativePort} active={false} />);
    rerender(<ProjectHome port={nativePort} active={true} />);
    expect(
      await screen.findByRole("heading", { name: "首页重构" }),
    ).toBeVisible();
    expect(invoke).toHaveBeenLastCalledWith("read_workbench_project", {
      request: { projectId: null },
    });
    const selectCallsAfter = invoke.mock.calls.filter(
      ([cmd]) => cmd === "select_workbench_project",
    ).length;
    expect(selectCallsAfter).toBe(selectCallsBefore + 1);

    // Dropped-ACK create("新项目D") + failed immediate read() -> manual Refresh uses targetless read() (never old projectId!) and reconciles!
    const projDId = "dddddddd-dddd-4ddd-8ddd-dddddddddddd";
    const viewD: ProjectHomeView = {
      scope: SCOPE_2,
      projects: [
        ...projectsABC,
        { id: projDId, name: "新项目D", updatedAtMs: TS },
      ],
      current: {
        id: projDId,
        name: "新项目D",
        revision: "d".repeat(64),
        seats: [],
        items: [],
      },
    };
    invoke
      .mockRejectedValueOnce(new Error("create ACK dropped"))
      .mockRejectedValueOnce(new Error("read failed"))
      .mockResolvedValueOnce(viewD);

    await user.click(screen.getByRole("button", { name: "新建项目" }));
    await user.type(screen.getByLabelText("新项目名称"), "新项目D");
    await user.click(screen.getByRole("button", { name: "创建项目" }));
    expect(await screen.findByText(/创建结果尚未确认/)).toBeVisible();

    const refreshBtn = screen.getByRole("button", { name: "刷新" });
    expect(refreshBtn).toBeEnabled();
    await user.click(refreshBtn);
    expect(
      await screen.findByRole("heading", { name: "新项目D" }),
    ).toBeVisible();
    expect(invoke).toHaveBeenLastCalledWith("read_workbench_project", {
      request: { projectId: null },
    });
  });

  it("2. preserves unconfirmed export state on pending_verification and dropped ACK, advises checking target file, and only suggests retry when provably not written", async () => {
    const user = userEvent.setup();
    const nativePort = createProjectHomePort();
    const viewA = makeViewA();
    const viewB = makeViewB();

    invoke.mockResolvedValueOnce(viewA);
    const { rerender } = render(
      <ProjectHome port={nativePort} active={true} />,
    );
    await screen.findByRole("heading", { name: "首页重构" });

    // A. Native pending_verification -> unconfirmed state, prompts checking target file, NO "未导出" or "请重试"!
    invoke.mockRejectedValueOnce("pending_verification");
    await user.click(screen.getByRole("button", { name: "导出本地历史" }));
    expect(await screen.findByText(/导出结果尚未确认/)).toBeVisible();
    expect(screen.getByText(/核对目标文件/)).toBeVisible();
    expect(screen.queryByText(/未导出|未能导出|请重试|请稍后重试/)).toBeNull();

    // Unconfirmed state is PRESERVED across refresh & hide/show!
    invoke.mockResolvedValueOnce(viewA).mockResolvedValueOnce(viewA);
    await user.click(screen.getByRole("button", { name: "刷新" }));
    await waitFor(() => {
      expect(invoke).toHaveBeenCalledWith("read_workbench_project", {
        request: { projectId: null },
      });
    });
    expect(screen.getByText(/导出结果尚未确认/)).toBeVisible();

    rerender(<ProjectHome port={nativePort} active={false} />);
    rerender(<ProjectHome port={nativePort} active={true} />);
    await waitFor(() => {
      expect(screen.getByText(/导出结果尚未确认/)).toBeVisible();
    });

    // B. Confirmed export clears the unconfirmed state!
    invoke.mockResolvedValueOnce({ projectId: PROJ_A_ID, status: "exported" });
    await user.click(screen.getByRole("button", { name: "导出本地历史" }));
    expect(await screen.findByText("本地历史已导出。")).toBeVisible();
    expect(screen.queryByText(/导出结果尚未确认/)).toBeNull();

    // C. Dropped ACK after submit (arbitrary transport error with secret) -> unconfirmed state, NO secret leak, NO "未导出/请重试"!
    invoke.mockRejectedValueOnce(
      new Error("IPC lost /Users/secret/export.json"),
    );
    await user.click(screen.getByRole("button", { name: "导出本地历史" }));
    expect(await screen.findByText(/导出结果尚未确认/)).toBeVisible();
    expect(screen.queryByText(/\/Users\/secret/)).toBeNull();
    expect(
      screen.queryByText(/未导出|未能导出|请重试|请稍后重试|已取消导出/),
    ).toBeNull();

    // Failed switch back to A preserves Project A's unconfirmed export notice!
    invoke
      .mockRejectedValueOnce(new Error("select failed"))
      .mockResolvedValueOnce(viewA);
    await user.click(screen.getByRole("button", { name: "发布校验" }));
    expect(await screen.findByText(/仍停留在当前项目/)).toBeVisible();
    expect(screen.getByText(/导出结果尚未确认/)).toBeVisible();

    // Switching to Project B clears Project A's unconfirmed export banner!
    invoke.mockResolvedValueOnce(viewB);
    await user.click(screen.getByRole("button", { name: "发布校验" }));
    expect(
      await screen.findByRole("heading", { name: "发布校验" }),
    ).toBeVisible();
    expect(screen.queryByText(/导出结果尚未确认/)).toBeNull();

    // D. Provably not-written native pre-write error ("unsafe_input") -> advises retry without leaking raw error!
    invoke.mockRejectedValueOnce("unsafe_input");
    await user.click(screen.getByRole("button", { name: "导出本地历史" }));
    expect(await screen.findByText(/未写入目标文件.*请稍后重试/)).toBeVisible();
    expect(screen.queryByText(/unsafe_input/)).toBeNull();
  });

  it("3. shows historyTruncated notice, validates 80-char control-free project names, enforces 500-project cap, and renders long billingIdentity", async () => {
    const user = userEvent.setup();
    const longBilling = `官方订阅账号（${"计费说明".repeat(60)}）`;
    expect(longBilling.length).toBeGreaterThan(200);

    const viewWithTruncation = {
      ...makeViewA({
        current: buildProjectA({
          seats: [
            {
              id: SEAT_A_ID,
              agentId: "codex",
              status: "ready",
              modelLabel: "gpt-5.4",
              billingIdentity: longBilling,
            },
          ],
        }),
      }),
      historyTruncated: true,
    } as ProjectHomeView;

    const nativePort = createProjectHomePort();
    invoke.mockResolvedValueOnce(viewWithTruncation).mockResolvedValueOnce({
      ...viewWithTruncation,
      historyTruncated: false,
    });
    render(<ProjectHome port={nativePort} active={true} />);
    expect(
      await screen.findByText("这里只显示最近的记录，导出历史可查看全部。"),
    ).toBeVisible();
    expect(
      screen.getByText(new RegExp(longBilling.slice(0, 40))),
    ).toBeVisible();

    // When historyTruncated becomes false on refresh, truncation notice disappears.
    await user.click(screen.getByRole("button", { name: "刷新" }));
    await waitFor(() => {
      expect(
        screen.queryByText("这里只显示最近的记录，导出历史可查看全部。"),
      ).toBeNull();
    });

    // Client-side validation rejects >80 chars and control characters before IPC.
    await user.click(screen.getByRole("button", { name: "新建项目" }));
    const nameInput = screen.getByLabelText("新项目名称");
    await user.click(nameInput);
    await user.paste("名".repeat(81));
    await user.click(screen.getByRole("button", { name: "创建项目" }));
    expect(await screen.findByText(/最多 80 字/)).toBeVisible();
    expect(invoke).toHaveBeenCalledTimes(2);

    await user.clear(nameInput);
    await user.click(nameInput);
    await user.paste("非法\u0085名称");
    await user.click(screen.getByRole("button", { name: "创建项目" }));
    expect(await screen.findByText(/控制字符/)).toBeVisible();
    expect(invoke).toHaveBeenCalledTimes(2);

    // 500-project cap disables creation and informs user.
    const fullProjects = Array.from({ length: 500 }, (_, i) => ({
      id: `${String(i + 1).padStart(8, "0")}-aaaa-4aaa-8aaa-aaaaaaaaaaaa`,
      name: `项目${i + 1}`,
    }));
    const fullPort = createFullMockPort({
      projects: fullProjects,
      current: buildProjectA({
        id: fullProjects[0].id,
        name: fullProjects[0].name,
      }),
    });
    render(<ProjectHome port={fullPort.port} active={true} />);
    expect(await screen.findByText(/项目数量已达上限.*500/)).toBeVisible();
    expect(
      screen.getAllByRole("button", { name: "新建项目" }).at(-1),
    ).toBeDisabled();
  });

  it("4. routes unresolved Rust pendingItems to onReviewTask / onReviewRewrite when provided, and falls back to honest locate without misleading file-unopenable copy", async () => {
    const user = userEvent.setup();
    const taskReqId = "70000000-0000-4000-8000-000000000001";
    const rewriteReqId = "70000000-0000-4000-8000-000000000002";
    const viewWithPending = makeViewA({
      current: buildProjectA({
        pendingItems: [
          {
            id: taskReqId,
            title: "核对上次请求的结果",
            atMs: TS,
            itemId: taskReqId,
            agentId: "codex",
          },
          {
            id: rewriteReqId,
            title: "核对上次请求的结果",
            atMs: TS + 60_000,
            itemId: rewriteReqId,
            agentId: "codex",
          },
        ],
        items: [
          {
            id: taskReqId,
            title: "工作台任务",
            stage: "unknown",
            atMs: TS,
            kind: "result",
            taskLabel: "工作台任务",
            agentId: "codex",
            seatId: SEAT_A_ID,
            evidenceNote: "暂未核实结果，请先查看服务记录",
            openable: false,
          },
          {
            id: rewriteReqId,
            title: "选区改写",
            stage: "unknown",
            atMs: TS + 60_000,
            kind: "result",
            taskLabel: "选区改写",
            agentId: "codex",
            seatId: SEAT_A_ID,
            evidenceNote: "暂未核实结果，请先查看服务记录",
            openable: false,
          },
        ],
      }),
    });

    const onReviewTask = vi.fn();
    const onReviewRewrite = vi.fn();
    const { port, openItem } = createFullMockPort(viewWithPending);

    // With both callbacks injected -> both show "核对请求" and route to their respective callback.
    const { rerender } = render(
      <ProjectHome
        port={port}
        active={true}
        onReviewTask={onReviewTask}
        onReviewRewrite={onReviewRewrite}
      />,
    );
    const resumeRegion = await screen.findByRole("region", {
      name: "跨日续作摘要",
    });
    const reviewButtons = within(resumeRegion).getAllByRole("button", {
      name: /^核对请求/,
    });
    expect(reviewButtons).toHaveLength(2);

    await user.click(reviewButtons[0]);
    expect(onReviewTask).toHaveBeenCalledWith(taskReqId);
    expect(onReviewRewrite).not.toHaveBeenCalled();

    await user.click(reviewButtons[1]);
    expect(onReviewRewrite).toHaveBeenCalledWith(rewriteReqId);
    expect(openItem).not.toHaveBeenCalled();
    // Never fabricates verified/completed count!
    expect(screen.getByTestId("project-completed-count")).toHaveTextContent(
      "0",
    );
    expect(within(resumeRegion).queryByText(/已核实|已完成/)).toBeNull();
    expect(
      within(screen.getByRole("list", { name: "成果列表" })).queryByText(
        /已核实|已完成/,
      ),
    ).toBeNull();

    // Only onReviewTask injected -> task shows "核对请求", rewrite falls back to locate without calling onReviewTask!
    onReviewTask.mockClear();
    onReviewRewrite.mockClear();
    rerender(
      <ProjectHome port={port} active={true} onReviewTask={onReviewTask} />,
    );
    expect(
      within(resumeRegion).getAllByRole("button", { name: /^核对请求/ }),
    ).toHaveLength(1);
    const partialLocateBtns = within(resumeRegion).getAllByRole("button", {
      name: /^定位本地记录/,
    });
    expect(partialLocateBtns).toHaveLength(1);
    await user.click(partialLocateBtns[0]);
    expect(onReviewTask).not.toHaveBeenCalled();
    expect(
      screen.queryByText(/文件.*不可.*打开|原文件当前不可直接打开/),
    ).toBeNull();

    // Only onReviewRewrite injected -> rewrite shows "核对请求", task falls back to locate without calling onReviewRewrite!
    rerender(
      <ProjectHome
        port={port}
        active={true}
        onReviewRewrite={onReviewRewrite}
      />,
    );
    const rewriteOnlyBtn = within(resumeRegion).getByRole("button", {
      name: /^核对请求/,
    });
    await user.click(rewriteOnlyBtn);
    expect(onReviewRewrite).toHaveBeenCalledWith(rewriteReqId);

    // Without callbacks injected -> retains locate action and NEVER shows misleading "文件不可打开" copy!
    rerender(<ProjectHome port={port} active={true} />);
    const locateButtons = within(resumeRegion).getAllByRole("button", {
      name: /^定位本地记录/,
    });
    expect(locateButtons).toHaveLength(2);
    await user.click(locateButtons[0]);
    expect(openItem).not.toHaveBeenCalled();
    const locatedRow = screen
      .getByRole("list", { name: "成果列表" })
      .querySelector(`li[data-outcome-item-id="${taskReqId}"]`);
    expect(locatedRow).toHaveAttribute("data-located", "true");
    expect(
      screen.queryByText(/文件.*不可.*打开|原文件当前不可直接打开/),
    ).toBeNull();
  });

  it("1b. supports empty-state dropped-ACK create recovery via manual Refresh & hide/show without auto-resending, and never revives old delete confirmations on hide/show", async () => {
    const user = userEvent.setup();
    const emptyView: ProjectHomeView = {
      scope: null,
      projects: [],
      current: null,
    };
    const createdId = "eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee";
    const createdView: ProjectHomeView = {
      scope: SCOPE_1,
      projects: [{ id: createdId, name: "首个项目", updatedAtMs: TS }],
      current: {
        id: createdId,
        name: "首个项目",
        revision: "e".repeat(64),
        seats: [],
        items: [
          {
            id: ITEM_A1_ID,
            title: "初始交付",
            stage: "completed",
            atMs: TS,
            fileState: "present",
            openable: true,
          },
        ],
      },
    };

    const nativePort = createProjectHomePort();
    invoke
      .mockResolvedValueOnce(emptyView) // initial empty read
      .mockRejectedValueOnce(new Error("create ACK lost")) // create drops ACK
      .mockRejectedValueOnce(new Error("auto read failed")) // immediate read fails
      .mockResolvedValueOnce(createdView); // manual Refresh targetless read succeeds!

    const { rerender } = render(
      <ProjectHome port={nativePort} active={true} />,
    );
    expect(await screen.findByText("还没有项目")).toBeVisible();

    await user.type(screen.getByLabelText("新项目名称"), "首个项目");
    await user.click(screen.getByRole("button", { name: "创建项目" }));
    expect(await screen.findByText(/创建结果尚未确认/)).toBeVisible();

    // Empty state exposes manual Refresh button -> targetless read() reconciles to created project without resending create!
    const refreshBtn = screen.getByRole("button", { name: "刷新" });
    expect(refreshBtn).toBeEnabled();
    await user.click(refreshBtn);
    expect(
      await screen.findByRole("heading", { name: "首个项目" }),
    ).toBeVisible();
    expect(
      invoke.mock.calls.filter(([cmd]) => cmd === "create_workbench_project"),
    ).toHaveLength(1);

    // Open delete confirmation dialog, hide -> show even when reverify returns SAME revision -> old confirmation MUST NOT revive!
    invoke.mockResolvedValueOnce(createdView);
    await user.click(
      screen.getByRole("button", { name: /删除索引：初始交付/ }),
    );
    expect(
      await screen.findByRole("dialog", { name: "确认删除这条索引？" }),
    ).toBeVisible();

    rerender(<ProjectHome port={nativePort} active={false} />);
    rerender(<ProjectHome port={nativePort} active={true} />);
    await waitFor(() => {
      expect(
        screen.queryByRole("dialog", { name: "确认删除这条索引？" }),
      ).toBeNull();
    });
  });
});
