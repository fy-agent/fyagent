import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { WorkbenchMemory } from "@/pages/memory/workbench";
import type {
  Capture,
  Item,
  WorkbenchMemoryPort,
  WorkbenchMemorySnapshot,
  WorkbenchMemoryUpdateRequest,
} from "@/shared/features/workbench-memory";

const SCOPE_A = "a1111111-1111-4111-8111-11111111111a";
const SCOPE_B = "b2222222-2222-4222-8222-22222222222b";
const REV_1 = "c3333333-3333-4333-8333-33333333333c";
const REV_2 = "c3333333-3333-4333-8333-33333333333d";
const REV_3 = "c3333333-3333-4333-8333-33333333333e";
const CAPTURE_1 = "d4444444-4444-4444-8444-44444444444d";
const ITEM_1 = "e5555555-5555-4555-8555-55555555555e";
const ITEM_2 = "f6666666-6666-4666-8666-66666666666f";

function createDeferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function makeCapture(overrides: Partial<Capture> = {}): Capture {
  return {
    id: CAPTURE_1,
    version: 1,
    text: "结论先用要点列出，再说明下一步。",
    origin: "manual",
    locator: "manual",
    capturedAtMs: 1_760_000_000_000,
    confidence: "unknown",
    reviewDue: false,
    ...overrides,
  };
}

function makeItem(overrides: Partial<Item> = {}): Item {
  return {
    id: ITEM_1,
    version: 2,
    text: "默认用简洁中文回复，保留必要技术名词。",
    origin: "manual",
    locator: "manual",
    capturedAtMs: 1_760_000_005_000,
    confidence: "user_confirmed",
    scope: "project",
    allowedAgents: ["codex", "claude-code", "opencode"],
    expiresAtMs: null,
    ruleKey: "回复风格",
    paused: false,
    expired: false,
    ...overrides,
  };
}

function makeSnapshot(
  scope: string,
  overrides: Partial<WorkbenchMemorySnapshot> = {},
): WorkbenchMemorySnapshot {
  return {
    scope,
    revision: null,
    captures: [],
    items: [],
    cleanupPending: 0,
    ...overrides,
  };
}

function createMockPort(initial: WorkbenchMemorySnapshot) {
  const read = vi.fn<WorkbenchMemoryPort["read"]>(async () => initial);
  const update = vi.fn<WorkbenchMemoryPort["update"]>(async () => initial);
  const port: WorkbenchMemoryPort = { read, update };
  return { port, read, update };
}

describe("<WorkbenchMemory />", () => {
  let errorSpy: ReturnType<typeof vi.spyOn>;
  let warnSpy: ReturnType<typeof vi.spyOn>;
  let logSpy: ReturnType<typeof vi.spyOn>;

  beforeEach(() => {
    errorSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    warnSpy = vi.spyOn(console, "warn").mockImplementation(() => {});
    logSpy = vi.spyOn(console, "log").mockImplementation(() => {});
  });

  afterEach(() => {
    errorSpy.mockRestore();
    warnSpy.mockRestore();
    logSpy.mockRestore();
  });

  it("does not read while inactive and loads once activated", async () => {
    const { port, read } = createMockPort(makeSnapshot(SCOPE_A));

    const { rerender } = render(
      <WorkbenchMemory port={port} scope={SCOPE_A} active={false} />,
    );
    expect(read).not.toHaveBeenCalled();

    rerender(<WorkbenchMemory port={port} scope={SCOPE_A} active={true} />);

    await waitFor(() => {
      expect(read).toHaveBeenCalledTimes(1);
      expect(read).toHaveBeenCalledWith(SCOPE_A);
    });
    expect(await screen.findByText("待审收件箱")).toBeInTheDocument();
  });

  it("refuses invalid scope without calling port.read", () => {
    const { port, read } = createMockPort(makeSnapshot(SCOPE_A));

    render(
      <WorkbenchMemory
        port={port}
        scope={SCOPE_A.toUpperCase()}
        active={true}
      />,
    );

    expect(read).not.toHaveBeenCalled();
    expect(screen.getByRole("alert")).toHaveTextContent("项目标识无效");
  });

  it("captures text into pending inbox only, enforces 4000 Unicode chars & rejects sensitive content", async () => {
    const user = userEvent.setup();
    const empty = makeSnapshot(SCOPE_A);
    const afterCapture = makeSnapshot(SCOPE_A, {
      revision: REV_1,
      captures: [makeCapture({ text: "保持提交说明精炼。" })],
    });
    const { port, update } = createMockPort(empty);
    update.mockResolvedValueOnce(afterCapture);

    render(<WorkbenchMemory port={port} scope={SCOPE_A} active={true} />);
    const input = await screen.findByLabelText("待审记忆正文");

    expect(screen.getByText(/绝不会自动使用/)).toBeInTheDocument();

    // Sensitive content blocked locally without invoking update
    fireEvent.change(input, {
      target: { value: "我的令牌 sk-proj-1234567890abcdef123456" },
    });
    expect(screen.getByRole("alert")).toHaveTextContent("敏感信息");
    expect(screen.getByRole("button", { name: "加入待审" })).toBeDisabled();

    // 4001 Unicode chars blocked
    fireEvent.change(input, { target: { value: "🙂".repeat(4001) } });
    expect(screen.getByRole("alert")).toHaveTextContent("4000");
    expect(screen.getByRole("button", { name: "加入待审" })).toBeDisabled();

    // Valid capture submits
    fireEvent.change(input, { target: { value: "保持提交说明精炼。" } });
    await user.click(screen.getByRole("button", { name: "加入待审" }));

    await waitFor(() => {
      expect(update).toHaveBeenCalledWith(SCOPE_A, {
        expectedRevision: null,
        change: { kind: "capture", text: "保持提交说明精炼。" },
      });
    });

    const inbox = screen.getByRole("region", { name: "待审收件箱" });
    const confirmed = screen.getByRole("region", { name: "已确认记忆" });
    expect(within(inbox).getByText("保持提交说明精炼。")).toBeInTheDocument();
    expect(
      within(confirmed).queryByText("保持提交说明精炼。"),
    ).not.toBeInTheDocument();
  });

  it.each([
    ["lead", "以后这样写", "开头先给出是否建议合作的判断。"],
    ["check", "以后这样检查", "单列没有官方依据的优惠。"],
  ] as const)(
    "adopts only the proposed %s with the displayed source and no rule sync",
    async (proposal, label, text) => {
      const user = userEvent.setup();
      const capture = makeCapture({ proposal, proposalSource: "source-A" });
      const initial = makeSnapshot(SCOPE_A, {
        revision: REV_1,
        captures: [capture],
      });
      const { port, read, update } = createMockPort(initial);
      const result = createDeferred<WorkbenchMemorySnapshot>();
      update.mockReturnValueOnce(result.promise);
      render(
        <WorkbenchMemory
          port={port}
          scope={SCOPE_A}
          active
          rules={{ preview: vi.fn(), confirm: vi.fn() }}
        />,
      );
      const button = await screen.findByRole("button", { name: label });
      expect(button).toHaveAccessibleDescription(expect.stringContaining(text));
      expect(screen.getByRole("button", { name: "审核并确认" })).toBeEnabled();
      expect(screen.queryByText(/source-A/)).not.toBeInTheDocument();
      await user.dblClick(button);
      expect(button).toBeDisabled();
      expect(update).toHaveBeenCalledTimes(1);
      expect(update).toHaveBeenCalledWith(SCOPE_A, {
        expectedRevision: REV_1,
        change: {
          kind: "adoptProposal",
          id: CAPTURE_1,
          version: 1,
          proposal,
          proposalSource: "source-A",
        },
      });
      result.resolve(
        makeSnapshot(SCOPE_A, {
          revision: REV_2,
          items: [
            makeItem({
              id: CAPTURE_1,
              proposal,
              text,
              ruleKey: null,
              allowedAgents: ["codex"],
            }),
          ],
        }),
      );
      expect(await screen.findByText(text)).toBeInTheDocument();
      expect(screen.getByText(/限采用时的 Codex 来源/)).toBeInTheDocument();
      expect(
        screen.queryByRole("button", { name: /预览同步/ }),
      ).not.toBeInTheDocument();
      expect(screen.getByRole("button", { name: "暂停使用" })).toBeEnabled();
      expect(screen.getByRole("button", { name: "撤回" })).toBeEnabled();
      expect(read).toHaveBeenCalledTimes(1);
    },
  );

  it("only allows scoped adoption or dismissal of confirmed Codex speech", async () => {
    const source = {
      origin: "conversation",
      locator: "Codex 本人发言",
      proposal: "check",
    } as const;
    const capture = makeCapture({
      ...source,
      proposalSource: "source-C",
      text: "以后把没有官方依据的优惠单列出来。",
    });
    const { port, update } = createMockPort(
      makeSnapshot(SCOPE_A, {
        revision: REV_1,
        captures: [capture],
      }),
    );
    update.mockResolvedValueOnce(
      makeSnapshot(SCOPE_A, {
        revision: REV_2,
        items: [
          makeItem({
            ...source,
            id: capture.id,
            text: "单列没有官方依据的优惠。",
            ruleKey: null,
            allowedAgents: ["codex"],
          }),
        ],
      }),
    );
    render(<WorkbenchMemory port={port} scope={SCOPE_A} active />);
    await screen.findByRole("button", { name: "以后这样检查" });
    const inbox = within(screen.getByRole("region", { name: "待审收件箱" }));
    expect(inbox.getByText(source.locator)).toBeVisible();
    expect(inbox.getAllByRole("button").map((b) => b.textContent)).toEqual([
      "以后这样检查",
      "丢弃",
    ]);
    await userEvent
      .setup()
      .click(inbox.getByRole("button", { name: "以后这样检查" }));
    expect(update).toHaveBeenCalledWith(SCOPE_A, {
      expectedRevision: REV_1,
      change: {
        kind: "adoptProposal",
        id: CAPTURE_1,
        version: 1,
        proposal: "check",
        proposalSource: "source-C",
      },
    });
    const confirmed = within(
      screen.getByRole("region", { name: "已确认记忆" }),
    );
    expect(await confirmed.findByText(source.locator)).toBeVisible();
    expect(confirmed.queryByText("个人通用")).not.toBeInTheDocument();
  });

  it("never infers proposals from text and locks uncertain adoption until refresh", async () => {
    const user = userEvent.setup();
    const capture = makeCapture({
      text: "以后写招商方案，开头先告诉我建不建议合作。",
    });
    const { port, update } = createMockPort(
      makeSnapshot(SCOPE_A, {
        revision: REV_1,
        captures: [
          capture,
          {
            ...capture,
            id: ITEM_2,
            proposal: "lead",
            proposalSource: "source-A",
          },
        ],
      }),
    );
    render(<WorkbenchMemory port={port} scope={SCOPE_A} active />);
    const button = await screen.findByRole("button", { name: "以后这样写" });
    await user.click(button);
    expect(
      await screen.findByRole("button", { name: "重新读取核对" }),
    ).toBeEnabled();
    expect(button).toBeDisabled();
    expect(screen.queryByText(/已保存这条要求/)).not.toBeInTheDocument();
    expect(update).toHaveBeenCalledTimes(1);
  });

  it("dismisses a pending capture with expected revision and capture version", async () => {
    const user = userEvent.setup();
    const initial = makeSnapshot(SCOPE_A, {
      revision: REV_1,
      captures: [makeCapture({ version: 3, reviewDue: true })],
    });
    const afterDismiss = makeSnapshot(SCOPE_A, {
      revision: REV_2,
      captures: [],
    });
    const { port, update } = createMockPort(initial);
    update.mockResolvedValueOnce(afterDismiss);

    render(<WorkbenchMemory port={port} scope={SCOPE_A} active={true} />);
    expect(await screen.findByText("需要尽快审核")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "丢弃" }));

    await waitFor(() => {
      expect(update).toHaveBeenCalledWith(SCOPE_A, {
        expectedRevision: REV_1,
        change: { kind: "dismiss", id: CAPTURE_1, version: 3 },
      });
    });
    expect(screen.getByText("暂无待审记忆。")).toBeInTheDocument();
  });

  it("reviews & explicitly confirms a capture with project default, Codex direct notice, ruleKey conflict hint, and optional expiry", async () => {
    const user = userEvent.setup();
    const existing = makeItem({ ruleKey: "回复风格" });
    const initial = makeSnapshot(SCOPE_A, {
      revision: REV_1,
      captures: [makeCapture()],
      items: [existing],
    });
    const confirmedItem = makeItem({
      id: CAPTURE_1,
      version: 2,
      text: "修订后的项目记忆正文。",
      scope: "project",
      allowedAgents: ["codex", "claude-code"],
      ruleKey: "回复风格",
      expiresAtMs: Date.now() + 7 * 86_400_000,
    });
    const afterConfirm = makeSnapshot(SCOPE_A, {
      revision: REV_2,
      captures: [],
      items: [existing, confirmedItem],
    });
    const { port, update } = createMockPort(initial);
    update.mockResolvedValueOnce(afterConfirm);

    render(<WorkbenchMemory port={port} scope={SCOPE_A} active={true} />);
    await user.click(await screen.findByRole("button", { name: "审核并确认" }));

    const dialog = await screen.findByRole("dialog", {
      name: "核对并确认记忆",
    });
    // Honest Codex direct-connect disclosure
    expect(within(dialog).getByText(/仅直连 Codex/)).toBeInTheDocument();
    // Default scope is project, default agent is Codex checked
    expect(within(dialog).getByLabelText("本项目")).toBeChecked();
    expect(within(dialog).getByLabelText("Codex（当前直连）")).toBeChecked();

    // Edit wording
    const textInput = within(dialog).getByLabelText("记忆正文");
    fireEvent.change(textInput, {
      target: { value: "修订后的项目记忆正文。" },
    });

    // Multi-select an additional relay/reserved agent
    await user.click(within(dialog).getByLabelText("Claude Code（接力/预留）"));

    // Enter duplicate Chinese ruleKey with surrounding spaces -> shows conflict hint
    const ruleKeyInput = within(dialog).getByLabelText("规则键（可选）");
    fireEvent.change(ruleKeyInput, { target: { value: "  回复风格  " } });
    expect(within(dialog).getByText(/已有同名规则键/)).toBeInTheDocument();

    // Choose 7-day expiry
    const expirySelect = within(dialog).getByLabelText("有效期限");
    await user.selectOptions(expirySelect, "7d");

    await user.click(
      within(dialog).getByRole("button", { name: "确认保存记忆" }),
    );

    await waitFor(() => {
      expect(update).toHaveBeenCalledTimes(1);
    });
    const [calledScope, calledReq] = update.mock.calls[0] as [
      string,
      WorkbenchMemoryUpdateRequest,
    ];
    expect(calledScope).toBe(SCOPE_A);
    expect(calledReq.expectedRevision).toBe(REV_1);
    expect(calledReq.change).toMatchObject({
      kind: "confirm",
      id: CAPTURE_1,
      version: 1,
      text: "修订后的项目记忆正文。",
      scope: "project",
      allowedAgents: ["codex", "claude-code"],
      ruleKey: "回复风格",
    });
    if (calledReq.change.kind === "confirm") {
      expect(typeof calledReq.change.expiresAtMs).toBe("number");
      expect(calledReq.change.expiresAtMs).toBeGreaterThan(Date.now());
    }

    // Both items share ruleKey -> conflict badge visible
    expect(screen.getAllByText("同名规则键").length).toBeGreaterThanOrEqual(2);
  });

  it("supports pause/resume, strict non-empty narrow subset, withdraw consequence disclosure, expired item state, and retryCleanup", async () => {
    const user = userEvent.setup();
    const multiAgentItem = makeItem({
      id: ITEM_1,
      version: 2,
      allowedAgents: ["codex", "claude-code"],
      paused: false,
      expired: false,
    });
    const singleExpiredItem = makeItem({
      id: ITEM_2,
      version: 1,
      text: "这条历史约定已经到期。",
      allowedAgents: ["codex"],
      expiresAtMs: 1_700_000_000_000,
      ruleKey: null,
      paused: false,
      expired: true,
    });
    const initial = makeSnapshot(SCOPE_A, {
      revision: REV_1,
      items: [multiAgentItem, singleExpiredItem],
      cleanupPending: 2,
    });
    const afterPause = makeSnapshot(SCOPE_A, {
      revision: REV_2,
      items: [
        { ...multiAgentItem, version: 3, paused: true },
        singleExpiredItem,
      ],
      cleanupPending: 2,
    });
    const afterNarrow = makeSnapshot(SCOPE_A, {
      revision: REV_3,
      items: [
        {
          ...multiAgentItem,
          version: 4,
          paused: true,
          allowedAgents: ["codex"],
        },
        singleExpiredItem,
      ],
      cleanupPending: 2,
    });
    const afterWithdraw = makeSnapshot(SCOPE_A, {
      revision: REV_1,
      items: [singleExpiredItem],
      cleanupPending: 3,
      cleanupTargets: [
        {
          targetId: ITEM_1,
          folder: "项目甲",
          filename: "AGENTS.md",
          status: "offline",
        },
        {
          targetId: CAPTURE_1,
          folder: "项目乙",
          filename: "CLAUDE.md",
          status: "cleared",
        },
      ],
    });
    const afterCleanup = makeSnapshot(SCOPE_A, {
      revision: REV_2,
      items: [singleExpiredItem],
      cleanupPending: 0,
    });

    const { port, update } = createMockPort(initial);
    update
      .mockResolvedValueOnce(afterPause)
      .mockResolvedValueOnce(afterNarrow)
      .mockResolvedValueOnce(afterWithdraw)
      .mockResolvedValueOnce(afterCleanup);

    render(<WorkbenchMemory port={port} scope={SCOPE_A} active={true} />);
    await screen.findByText(multiAgentItem.text);

    // Expired item displays expired badge and cannot narrow single agent
    expect(screen.getByText("已到期（停用）")).toBeInTheDocument();

    // Pause active item
    await user.click(screen.getByRole("button", { name: "暂停使用" }));
    await waitFor(() => {
      expect(update).toHaveBeenNthCalledWith(1, SCOPE_A, {
        expectedRevision: REV_1,
        change: { kind: "pause", id: ITEM_1, version: 2, paused: true },
      });
    });

    // Narrow authorization: must enforce strict non-empty subset
    const narrowButtons = screen.getAllByRole("button", { name: "缩小授权" });
    expect(narrowButtons[1]).toBeDisabled();
    await user.click(narrowButtons[0]!);

    const narrowDialog = await screen.findByRole("dialog", {
      name: "缩小授权范围",
    });
    expect(
      within(narrowDialog).getByText(/外部软件的历史记录不会被删除/),
    ).toBeInTheDocument();
    const confirmNarrowBtn = within(narrowDialog).getByRole("button", {
      name: "确认缩小授权",
    });
    // Initially all agents checked -> NOT a strict subset -> disabled
    expect(confirmNarrowBtn).toBeDisabled();

    // Uncheck both -> empty -> disabled
    await user.click(within(narrowDialog).getByLabelText("Codex（当前直连）"));
    await user.click(
      within(narrowDialog).getByLabelText("Claude Code（接力/预留）"),
    );
    expect(confirmNarrowBtn).toBeDisabled();

    // Re-check Codex -> strict non-empty subset ["codex"] -> enabled
    await user.click(within(narrowDialog).getByLabelText("Codex（当前直连）"));
    expect(confirmNarrowBtn).toBeEnabled();
    await user.click(confirmNarrowBtn);

    await waitFor(() => {
      expect(update).toHaveBeenNthCalledWith(2, SCOPE_A, {
        expectedRevision: REV_2,
        change: {
          kind: "narrow",
          id: ITEM_1,
          version: 3,
          allowedAgents: ["codex"],
        },
      });
    });

    // Withdraw requires explicit confirmation stating external history is not deleted
    const withdrawButtons = screen.getAllByRole("button", { name: "撤回" });
    await user.click(withdrawButtons[0]!);
    const withdrawDialog = await screen.findByRole("dialog", {
      name: "撤回这条记忆？",
    });
    expect(
      within(withdrawDialog).getByText(/不会删除已发送到外部软件的历史记录/),
    ).toBeInTheDocument();
    await user.click(
      within(withdrawDialog).getByRole("button", { name: "确认撤回" }),
    );

    await waitFor(() => {
      expect(update).toHaveBeenNthCalledWith(3, SCOPE_A, {
        expectedRevision: REV_3,
        change: { kind: "withdraw", id: ITEM_1, version: 4 },
      });
    });

    // Retry pending cleanup
    expect(screen.getByText(/3 项清理还没完成/)).toBeInTheDocument();
    expect(screen.getByText(/项目甲.*AGENTS.*接回目录/)).toBeVisible();
    expect(screen.getByText(/项目乙.*CLAUDE.*已清理/)).toBeVisible();
    await user.click(screen.getByRole("button", { name: "重试清理" }));
    await waitFor(() => {
      expect(update).toHaveBeenNthCalledWith(4, SCOPE_A, {
        expectedRevision: REV_1,
        change: { kind: "retryCleanup" },
      });
    });
  });

  it("locks writes and offers re-read verification only (no auto-resend, no raw error leak) on unknown update failure", async () => {
    const user = userEvent.setup();
    const initial = makeSnapshot(SCOPE_A, {
      revision: REV_1,
      captures: [makeCapture()],
    });
    const refreshed = makeSnapshot(SCOPE_A, {
      revision: REV_2,
      captures: [makeCapture({ version: 2 })],
    });
    const read = vi
      .fn<WorkbenchMemoryPort["read"]>()
      .mockResolvedValueOnce(initial)
      .mockResolvedValueOnce(refreshed);
    const update = vi
      .fn<WorkbenchMemoryPort["update"]>()
      .mockRejectedValueOnce(new Error("SQLITE_BUSY /Users/secret/raw-error"));

    render(
      <WorkbenchMemory port={{ read, update }} scope={SCOPE_A} active={true} />,
    );
    await screen.findByText(makeCapture().text);

    await user.click(screen.getByRole("button", { name: "丢弃" }));

    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("重新读取核对");
    expect(alert.textContent).not.toContain("SQLITE_BUSY");
    expect(alert.textContent).not.toContain("/Users/secret");

    // Must NOT auto-resend update and must lock further mutations until re-read
    expect(update).toHaveBeenCalledTimes(1);
    expect(screen.getByRole("button", { name: "丢弃" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "审核并确认" })).toBeDisabled();
    expect(errorSpy).not.toHaveBeenCalled();

    // User clicks re-read verification -> calls read only, never update
    await user.click(screen.getByRole("button", { name: "重新读取核对" }));
    await waitFor(() => {
      expect(read).toHaveBeenCalledTimes(2);
    });
    expect(update).toHaveBeenCalledTimes(1);
    expect(screen.getByRole("button", { name: "丢弃" })).toBeEnabled();
  });

  it("prevents late responses from crossing projects and clears unsaved drafts on scope switch", async () => {
    const readA = createDeferred<WorkbenchMemorySnapshot>();
    const readB = createDeferred<WorkbenchMemorySnapshot>();
    const read = vi.fn<WorkbenchMemoryPort["read"]>((scope) => {
      if (scope === SCOPE_A) return readA.promise;
      return readB.promise;
    });
    const update = vi.fn<WorkbenchMemoryPort["update"]>();
    const port: WorkbenchMemoryPort = { read, update };

    const { rerender } = render(
      <WorkbenchMemory port={port} scope={SCOPE_A} active={true} />,
    );

    // Switch to project B before project A resolves
    rerender(<WorkbenchMemory port={port} scope={SCOPE_B} active={true} />);

    // Resolve B first
    await act(async () => {
      readB.resolve(
        makeSnapshot(SCOPE_B, {
          revision: REV_2,
          captures: [makeCapture({ text: "项目B待审内容" })],
        }),
      );
      await readB.promise;
    });
    expect(await screen.findByText("项目B待审内容")).toBeInTheDocument();

    // Type an unreviewed draft in B
    const input = screen.getByLabelText("待审记忆正文");
    fireEvent.change(input, { target: { value: "项目B未提交草稿" } });
    expect(input).toHaveValue("项目B未提交草稿");

    // Late response from A resolves -> MUST be completely ignored
    await act(async () => {
      readA.resolve(
        makeSnapshot(SCOPE_A, {
          revision: REV_1,
          captures: [makeCapture({ text: "项目A机密待审不应出现" })],
        }),
      );
      await readA.promise;
    });
    expect(screen.queryByText("项目A机密待审不应出现")).not.toBeInTheDocument();
    expect(screen.getByText("项目B待审内容")).toBeInTheDocument();

    // Switching back to A clears B's unsaved draft so it never leaks into A
    const readA2 = createDeferred<WorkbenchMemorySnapshot>();
    read.mockImplementationOnce(() => readA2.promise);
    rerender(<WorkbenchMemory port={port} scope={SCOPE_A} active={true} />);
    await act(async () => {
      readA2.resolve(makeSnapshot(SCOPE_A));
      await readA2.promise;
    });
    expect(await screen.findByLabelText("待审记忆正文")).toHaveValue("");
    expect(screen.queryByText("项目B待审内容")).not.toBeInTheDocument();
  });

  it("rejects mismatched scope returned directly by a buggy port", async () => {
    const { port } = createMockPort(
      makeSnapshot(SCOPE_B, {
        revision: REV_1,
        captures: [makeCapture({ text: "错位项目未审项" })],
      }),
    );

    render(<WorkbenchMemory port={port} scope={SCOPE_A} active={true} />);

    expect(await screen.findByRole("alert")).toHaveTextContent("重新读取");
    expect(screen.queryByText("错位项目未审项")).not.toBeInTheDocument();
  });

  it("ignores a late update(scopeA) response after switching to scopeB", async () => {
    const user = userEvent.setup();
    const updateA = createDeferred<WorkbenchMemorySnapshot>();
    const read = vi.fn<WorkbenchMemoryPort["read"]>(async (scope) =>
      scope === SCOPE_A
        ? makeSnapshot(SCOPE_A, {
            revision: REV_1,
            captures: [makeCapture({ text: "项目A待审" })],
          })
        : makeSnapshot(SCOPE_B, {
            revision: REV_2,
            items: [makeItem({ text: "项目B已确认记忆" })],
          }),
    );
    const update = vi.fn<WorkbenchMemoryPort["update"]>(() => updateA.promise);
    const port: WorkbenchMemoryPort = { read, update };

    const { rerender } = render(
      <WorkbenchMemory port={port} scope={SCOPE_A} active={true} />,
    );
    await screen.findByText("项目A待审");

    // Start dismiss in A (in flight)
    await user.click(screen.getByRole("button", { name: "丢弃" }));
    expect(update).toHaveBeenCalledTimes(1);

    // Switch to B before A's update finishes
    rerender(<WorkbenchMemory port={port} scope={SCOPE_B} active={true} />);
    expect(await screen.findByText("项目B已确认记忆")).toBeInTheDocument();

    // Late A update resolves -> must not overwrite B or leak A captures
    await act(async () => {
      updateA.resolve(
        makeSnapshot(SCOPE_A, {
          revision: REV_3,
          captures: [makeCapture({ text: "项目A迟到泄露项" })],
        }),
      );
      await updateA.promise;
    });

    expect(screen.queryByText("项目A迟到泄露项")).not.toBeInTheDocument();
    expect(screen.getByText("项目B已确认记忆")).toBeInTheDocument();
  });

  it("resumes a paused item and closes confirm dialog into re-read lock on stale update", async () => {
    const user = userEvent.setup();
    const pausedItem = makeItem({ paused: true, version: 5 });
    const initial = makeSnapshot(SCOPE_A, {
      revision: REV_1,
      captures: [makeCapture()],
      items: [pausedItem],
    });
    const afterResume = makeSnapshot(SCOPE_A, {
      revision: REV_2,
      captures: [makeCapture()],
      items: [{ ...pausedItem, paused: false, version: 6 }],
    });
    const { port, update } = createMockPort(initial);
    update.mockResolvedValueOnce(afterResume).mockRejectedValueOnce("stale");

    render(<WorkbenchMemory port={port} scope={SCOPE_A} active={true} />);
    await screen.findByText("已暂停");

    await user.click(screen.getByRole("button", { name: "恢复使用" }));
    await waitFor(() => {
      expect(update).toHaveBeenNthCalledWith(1, SCOPE_A, {
        expectedRevision: REV_1,
        change: { kind: "pause", id: ITEM_1, version: 5, paused: false },
      });
    });
    expect(await screen.findByText("生效中")).toBeInTheDocument();

    // Open confirm dialog, submit, receive "stale" -> dialog closes & re-read-only lock activates
    await user.click(screen.getByRole("button", { name: "审核并确认" }));
    const dialog = await screen.findByRole("dialog", {
      name: "核对并确认记忆",
    });
    await user.click(within(dialog).getByLabelText("个人通用"));
    await user.click(
      within(dialog).getByRole("button", { name: "确认保存记忆" }),
    );

    await waitFor(() => {
      expect(
        screen.queryByRole("dialog", { name: "核对并确认记忆" }),
      ).not.toBeInTheDocument();
    });
    expect(screen.getByRole("alert")).toHaveTextContent("重新读取核对");
    expect(
      screen.getByRole("button", { name: "重新读取核对" }),
    ).toBeInTheDocument();
    expect(update).toHaveBeenCalledTimes(2);
  });

  it("closes open dialog when tab becomes inactive and does not flash it on reactivation", async () => {
    const user = userEvent.setup();
    const initial = makeSnapshot(SCOPE_A, {
      revision: REV_1,
      captures: [makeCapture()],
    });
    const { port } = createMockPort(initial);

    const { rerender } = render(
      <WorkbenchMemory port={port} scope={SCOPE_A} active={true} />,
    );
    await user.click(await screen.findByRole("button", { name: "审核并确认" }));
    expect(
      await screen.findByRole("dialog", { name: "核对并确认记忆" }),
    ).toBeInTheDocument();

    rerender(<WorkbenchMemory port={port} scope={SCOPE_A} active={false} />);
    expect(
      screen.queryByRole("dialog", { name: "核对并确认记忆" }),
    ).not.toBeInTheDocument();

    rerender(<WorkbenchMemory port={port} scope={SCOPE_A} active={true} />);
    await screen.findByText("待审收件箱");
    expect(
      screen.queryByRole("dialog", { name: "核对并确认记忆" }),
    ).not.toBeInTheDocument();
  });
});
