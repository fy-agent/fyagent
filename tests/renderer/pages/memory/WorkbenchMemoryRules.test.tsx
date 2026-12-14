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
} from "@/shared/features/workbench-memory";
import {
  WORKBENCH_RULES_PREVIEW_TTL_MS,
  WORKBENCH_RULES_REQUEST_TIMEOUT_MS,
  isWorkbenchRulesPreviewCurrent,
  type WorkbenchRulesConfirmResult,
  type WorkbenchRulesPort,
  type WorkbenchRulesPreview,
} from "@/shared/features/workbench-rules";

const SCOPE_A = "a1111111-1111-4111-8111-11111111111a";
const SCOPE_B = "b2222222-2222-4222-8222-22222222222b";
const REV_1 = "c3333333-3333-4333-8333-33333333333c";
const REV_2 = "c3333333-3333-4333-8333-33333333333d";
const CAPTURE_1 = "d4444444-4444-4444-8444-44444444444d";
const CAPTURE_2 = "d4444444-4444-4444-8444-44444444444e";
const ITEM_1 = "e5555555-5555-4555-8555-55555555555e";
const ITEM_2 = "e5555555-5555-4555-8555-55555555555f";
const ITEM_3 = "e5555555-5555-4555-8555-555555555560";
const ITEM_4 = "e5555555-5555-4555-8555-555555555561";
const ITEM_5 = "e5555555-5555-4555-8555-555555555562";
const TOKEN_1 = "f7777777-7777-4777-8777-77777777777a";
const TOKEN_2 = "f7777777-7777-4777-8777-77777777777b";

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
    text: "结论先列要点再展开细节。",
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
    text: "本项目回复保持简洁中文，不加多余客套。",
    origin: "manual",
    locator: "manual",
    capturedAtMs: 1_760_000_005_000,
    confidence: "user_confirmed",
    scope: "project",
    allowedAgents: ["codex", "claude-code"],
    expiresAtMs: null,
    ruleKey: null,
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
    revision: REV_1,
    captures: [],
    items: [],
    cleanupPending: 0,
    ...overrides,
  };
}

function makePreview(
  overrides: Partial<WorkbenchRulesPreview> = {},
): WorkbenchRulesPreview {
  return {
    scope: SCOPE_A,
    token: TOKEN_1,
    itemId: ITEM_1,
    filename: "AGENTS.md",
    folder: "fyagent",
    status: "bind",
    current: null,
    proposed:
      "<!-- fyagent:managed:start -->\n本项目回复保持简洁中文，不加多余客套。\n<!-- fyagent:managed:end -->",
    ...overrides,
  };
}

function createMemoryPort(initial: WorkbenchMemorySnapshot) {
  const read = vi.fn<WorkbenchMemoryPort["read"]>(async () => initial);
  const update = vi.fn<WorkbenchMemoryPort["update"]>(async () => initial);
  const port: WorkbenchMemoryPort = { read, update };
  return { port, read, update };
}

function createRulesPort() {
  const preview = vi.fn<WorkbenchRulesPort["preview"]>(async () => null);
  const confirm = vi.fn<WorkbenchRulesPort["confirm"]>(async () => ({
    scope: SCOPE_A,
    token: TOKEN_1,
    status: "verified",
  }));
  const rules: WorkbenchRulesPort = { preview, confirm };
  return { rules, preview, confirm };
}

describe("<WorkbenchMemory /> rules sync preview & confirm", () => {
  let errorSpy: ReturnType<typeof vi.spyOn>;
  let warnSpy: ReturnType<typeof vi.spyOn>;
  let logSpy: ReturnType<typeof vi.spyOn>;

  beforeEach(() => {
    errorSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    warnSpy = vi.spyOn(console, "warn").mockImplementation(() => {});
    logSpy = vi.spyOn(console, "log").mockImplementation(() => {});
  });

  afterEach(() => {
    vi.useRealTimers();
    errorSpy.mockRestore();
    warnSpy.mockRestore();
    logSpy.mockRestore();
  });

  it("distinguishes AGENTS.md/CLAUDE.md managed sections from manual notes by origin and locator", async () => {
    const snapshot = makeSnapshot(SCOPE_A, {
      captures: [
        makeCapture({
          id: CAPTURE_1,
          text: "来自仓库 AGENTS 规则的待审条目。",
          origin: "repository",
          locator: "AGENTS.md",
        }),
        makeCapture({
          id: CAPTURE_2,
          text: "这是手记内容，即使 locator 提到 AGENTS.md 也应显示为手记。",
          origin: "manual",
          locator: "AGENTS.md",
        }),
      ],
      items: [
        makeItem({
          id: ITEM_1,
          text: "来自仓库 CLAUDE 规则的已确认条目。",
          origin: "repository",
          locator: "CLAUDE.md#managed",
        }),
        makeItem({
          id: ITEM_2,
          text: "来自手工记录的已确认条目。",
          origin: "manual",
          locator: "本人在工作台记录",
        }),
      ],
    });
    const { port } = createMemoryPort(snapshot);

    render(<WorkbenchMemory port={port} scope={SCOPE_A} active={true} />);

    const inbox = await screen.findByRole("region", { name: "待审收件箱" });
    const confirmed = screen.getByRole("region", { name: "已确认记忆" });

    const repoCaptureCard = (
      await within(inbox).findByText("来自仓库 AGENTS 规则的待审条目。")
    ).closest("article")!;
    expect(
      within(repoCaptureCard).getByText("AGENTS.md 受管区段"),
    ).toBeInTheDocument();

    const manualCaptureCard = within(inbox)
      .getByText("这是手记内容，即使 locator 提到 AGENTS.md 也应显示为手记。")
      .closest("article")!;
    expect(within(manualCaptureCard).getByText("手记")).toBeInTheDocument();
    expect(
      within(manualCaptureCard).queryByText("AGENTS.md 受管区段"),
    ).not.toBeInTheDocument();

    const repoItemCard = within(confirmed)
      .getByText("来自仓库 CLAUDE 规则的已确认条目。")
      .closest("article")!;
    expect(
      within(repoItemCard).getByText("CLAUDE.md 受管区段"),
    ).toBeInTheDocument();

    const manualItemCard = within(confirmed)
      .getByText("来自手工记录的已确认条目。")
      .closest("article")!;
    expect(within(manualItemCard).getByText("手记")).toBeInTheDocument();
  });

  it("only offers AGENTS.md / CLAUDE.md sync preview for active, non-expiring, project-scoped items authorized for codex / claude-code", async () => {
    const eligibleBoth = makeItem({
      id: ITEM_1,
      text: "符合双向同步条件的条目。",
      allowedAgents: ["codex", "claude-code"],
    });
    const codexOnlyItem = makeItem({
      id: "e5555555-5555-4555-8555-555555555563",
      text: "仅授权 Codex 的项目条目。",
      allowedAgents: ["codex"],
    });
    const claudeOnlyItem = makeItem({
      id: "e5555555-5555-4555-8555-555555555564",
      text: "仅授权 Claude Code 的项目条目。",
      allowedAgents: ["claude-code"],
    });
    const pausedItem = makeItem({
      id: ITEM_2,
      text: "已暂停的条目。",
      paused: true,
    });
    const expiringItem = makeItem({
      id: ITEM_3,
      text: "设置了到期时间的条目。",
      expiresAtMs: Date.now() + 86_400_000,
      expired: false,
    });
    const personalItem = makeItem({
      id: ITEM_4,
      text: "个人通用条目。",
      scope: "personal",
    });
    const otherAgentItem = makeItem({
      id: ITEM_5,
      text: "仅授权其他软件的条目。",
      allowedAgents: ["opencode"],
    });

    const { port } = createMemoryPort(
      makeSnapshot(SCOPE_A, {
        items: [
          eligibleBoth,
          codexOnlyItem,
          claudeOnlyItem,
          pausedItem,
          expiringItem,
          personalItem,
          otherAgentItem,
        ],
      }),
    );
    const { rules } = createRulesPort();

    render(
      <WorkbenchMemory
        port={port}
        rules={rules}
        scope={SCOPE_A}
        active={true}
      />,
    );

    const eligibleCard = (
      await screen.findByText("符合双向同步条件的条目。")
    ).closest("article")!;
    expect(
      within(eligibleCard).getByRole("button", { name: "预览同步 AGENTS.md" }),
    ).toBeEnabled();
    expect(
      within(eligibleCard).getByRole("button", { name: "预览同步 CLAUDE.md" }),
    ).toBeEnabled();

    const codexCard = screen
      .getByText("仅授权 Codex 的项目条目。")
      .closest("article")!;
    expect(
      within(codexCard).getByRole("button", { name: "预览同步 AGENTS.md" }),
    ).toBeEnabled();
    expect(
      within(codexCard).queryByRole("button", { name: "预览同步 CLAUDE.md" }),
    ).not.toBeInTheDocument();

    const claudeCard = screen
      .getByText("仅授权 Claude Code 的项目条目。")
      .closest("article")!;
    expect(
      within(claudeCard).queryByRole("button", { name: "预览同步 AGENTS.md" }),
    ).not.toBeInTheDocument();
    expect(
      within(claudeCard).getByRole("button", { name: "预览同步 CLAUDE.md" }),
    ).toBeEnabled();

    for (const ineligibleText of [
      "已暂停的条目。",
      "设置了到期时间的条目。",
      "个人通用条目。",
      "仅授权其他软件的条目。",
    ]) {
      const card = screen.getByText(ineligibleText).closest("article")!;
      expect(
        within(card).queryByRole("button", { name: /预览同步/ }),
      ).not.toBeInTheDocument();
    }
  });

  it("handles cancelled folder picker (null) quietly without opening dialog or locking writes", async () => {
    const user = userEvent.setup();
    const { port } = createMemoryPort(
      makeSnapshot(SCOPE_A, { items: [makeItem()] }),
    );
    const { rules, preview, confirm } = createRulesPort();
    preview.mockResolvedValueOnce(null);

    render(
      <WorkbenchMemory
        port={port}
        rules={rules}
        scope={SCOPE_A}
        active={true}
      />,
    );

    await user.click(
      await screen.findByRole("button", { name: "预览同步 AGENTS.md" }),
    );

    await waitFor(() => {
      expect(preview).toHaveBeenCalledWith(SCOPE_A, {
        expectedRevision: REV_1,
        itemId: ITEM_1,
        version: 2,
        filename: "AGENTS.md",
      });
    });
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(confirm).not.toHaveBeenCalled();
    expect(
      screen.getByRole("button", { name: "预览同步 AGENTS.md" }),
    ).toBeEnabled();
  });

  it("shows full bind preview with mandatory disclosures, enforces explicit non-default secondary confirmation, sends bind decision, and re-reads memory on success", async () => {
    const user = userEvent.setup();
    const initial = makeSnapshot(SCOPE_A, {
      revision: REV_1,
      items: [makeItem()],
    });
    const refreshed = makeSnapshot(SCOPE_A, {
      revision: REV_2,
      items: [makeItem({ version: 3 })],
    });
    const read = vi
      .fn<WorkbenchMemoryPort["read"]>()
      .mockResolvedValueOnce(initial)
      .mockResolvedValueOnce(refreshed);
    const update = vi.fn<WorkbenchMemoryPort["update"]>();
    const { rules, preview, confirm } = createRulesPort();
    preview.mockResolvedValueOnce(
      makePreview({ status: "bind", current: null }),
    );
    confirm.mockResolvedValueOnce({
      scope: SCOPE_A,
      token: TOKEN_1,
      status: "verified",
    });

    render(
      <WorkbenchMemory
        port={{ read, update }}
        rules={rules}
        scope={SCOPE_A}
        active={true}
      />,
    );

    await user.click(
      await screen.findByRole("button", { name: "预览同步 AGENTS.md" }),
    );

    const dialog = await screen.findByRole("dialog", {
      name: /AGENTS\.md/,
    });
    // Folder name shown, full proposed shown, empty current explanation shown
    expect(within(dialog).getByText("文件夹：fyagent")).toBeInTheDocument();
    expect(
      within(dialog).getByText(/当前文件中尚无受管区段/),
    ).toBeInTheDocument();
    expect(
      within(dialog).getByText(/本项目回复保持简洁中文，不加多余客套。/),
    ).toBeInTheDocument();

    // All mandatory disclosures present
    const disclosures = within(dialog).getByRole("region", {
      name: "同步边界说明",
    });
    expect(
      within(disclosures).getByText(/只保留一个受管区段/),
    ).toBeInTheDocument();
    expect(within(disclosures).getByText(/不会改动.*手写/)).toBeInTheDocument();
    expect(
      within(disclosures).getByText(/项目归属须自行确认/),
    ).toBeInTheDocument();
    expect(within(disclosures).getByText(/可被外部软件/)).toBeInTheDocument();
    expect(
      within(disclosures).getByText(/撤回、缩小授权或暂停.*自动清理/),
    ).toBeInTheDocument();
    expect(within(disclosures).getByText(/持续提示待清理/)).toBeInTheDocument();

    // Explicit secondary confirmation: unchecked by default, confirm button disabled, focus on Cancel!
    const cancelBtn = within(dialog).getByRole("button", { name: "取消" });
    const ackCheckbox = within(dialog).getByRole("checkbox");
    const confirmBtn = within(dialog).getByRole("button", {
      name: "确认绑定并写入",
    });
    expect(cancelBtn).toHaveFocus();
    expect(ackCheckbox).not.toBeChecked();
    expect(confirmBtn).toBeDisabled();

    // Keyboard-accessible scrollable preview area
    const proposedPre = within(dialog).getByLabelText("建议全文");
    expect(proposedPre).toHaveAttribute("tabindex", "0");

    // Check explicit confirmation -> enables confirm button
    await user.click(ackCheckbox);
    expect(confirmBtn).toBeEnabled();
    await user.click(confirmBtn);

    await waitFor(() => {
      expect(confirm).toHaveBeenCalledWith(SCOPE_A, {
        token: TOKEN_1,
        decision: "bind",
      });
    });
    await waitFor(() => {
      expect(read).toHaveBeenCalledTimes(2);
    });
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(screen.getByRole("status")).toHaveTextContent("已核实同步");
  });

  it("maps adopt -> bind, update -> sync, and unchanged -> sync with full current and proposed text", async () => {
    const user = userEvent.setup();
    const cases = [
      {
        status: "adopt" as const,
        expectedDecision: "bind" as const,
        buttonName: "确认接管并写入",
      },
      {
        status: "update" as const,
        expectedDecision: "sync" as const,
        buttonName: "确认更新同步",
      },
      {
        status: "unchanged" as const,
        expectedDecision: "sync" as const,
        buttonName: "确认核实同步",
      },
    ];

    for (const testCase of cases) {
      const initial = makeSnapshot(SCOPE_A, { items: [makeItem()] });
      const { port, read } = createMemoryPort(initial);
      const { rules, preview, confirm } = createRulesPort();
      preview.mockResolvedValueOnce(
        makePreview({
          filename: "CLAUDE.md",
          status: testCase.status,
          current: "当前受管正文样例",
          proposed: "建议受管正文样例",
        }),
      );
      confirm.mockResolvedValueOnce({
        scope: SCOPE_A,
        token: TOKEN_1,
        status: "verified",
      });

      const { unmount } = render(
        <WorkbenchMemory
          port={port}
          rules={rules}
          scope={SCOPE_A}
          active={true}
        />,
      );

      await user.click(
        await screen.findByRole("button", { name: "预览同步 CLAUDE.md" }),
      );
      const dialog = await screen.findByRole("dialog");
      expect(within(dialog).getByText("当前受管正文样例")).toBeInTheDocument();
      expect(within(dialog).getByText("建议受管正文样例")).toBeInTheDocument();

      const confirmBtn = within(dialog).getByRole("button", {
        name: testCase.buttonName,
      });
      expect(confirmBtn).toBeDisabled();
      await user.click(within(dialog).getByRole("checkbox"));
      await user.click(confirmBtn);

      await waitFor(() => {
        expect(confirm).toHaveBeenCalledWith(SCOPE_A, {
          token: TOKEN_1,
          decision: testCase.expectedDecision,
        });
      });
      await waitFor(() => {
        expect(read).toHaveBeenCalledTimes(2);
      });
      unmount();
    }
  });

  it("handles import status by importing managed section to pending inbox without overwriting file and re-reading memory", async () => {
    const user = userEvent.setup();
    const initial = makeSnapshot(SCOPE_A, {
      revision: REV_1,
      items: [makeItem()],
    });
    const afterImport = makeSnapshot(SCOPE_A, {
      revision: REV_2,
      captures: [
        makeCapture({
          id: CAPTURE_2,
          text: "外部改动后的规则正文。",
          origin: "repository",
          locator: "AGENTS.md",
        }),
      ],
      items: [makeItem()],
    });
    const read = vi
      .fn<WorkbenchMemoryPort["read"]>()
      .mockResolvedValueOnce(initial)
      .mockResolvedValueOnce(afterImport);
    const update = vi.fn<WorkbenchMemoryPort["update"]>();
    const { rules, preview, confirm } = createRulesPort();
    preview.mockResolvedValueOnce(
      makePreview({
        status: "import",
        current: "外部改动后的规则正文。",
        proposed: "本地已确认正文。",
      }),
    );
    confirm.mockResolvedValueOnce({
      scope: SCOPE_A,
      token: TOKEN_1,
      status: "captured",
    });

    render(
      <WorkbenchMemory
        port={{ read, update }}
        rules={rules}
        scope={SCOPE_A}
        active={true}
      />,
    );

    await user.click(
      await screen.findByRole("button", { name: "预览同步 AGENTS.md" }),
    );
    const dialog = await screen.findByRole("dialog");

    expect(
      within(dialog).getByText("发现文件变更（仅导入待审）"),
    ).toBeInTheDocument();
    expect(within(dialog).getByRole("status")).toHaveTextContent(
      /不会覆盖或修改 AGENTS\.md/,
    );
    expect(
      within(dialog).getByText("外部改动后的规则正文。"),
    ).toBeInTheDocument();

    const importBtn = within(dialog).getByRole("button", {
      name: "确认导入到待审",
    });
    expect(importBtn).toBeDisabled();
    await user.click(within(dialog).getByRole("checkbox"));
    await user.click(importBtn);

    await waitFor(() => {
      expect(confirm).toHaveBeenCalledWith(SCOPE_A, {
        token: TOKEN_1,
        decision: "import",
      });
    });
    await waitFor(() => {
      expect(read).toHaveBeenCalledTimes(2);
    });

    const inbox = screen.getByRole("region", { name: "待审收件箱" });
    expect(
      within(inbox).getByText("外部改动后的规则正文。"),
    ).toBeInTheDocument();
    expect(within(inbox).getByText("AGENTS.md 受管区段")).toBeInTheDocument();
    expect(screen.getByRole("status")).toHaveTextContent("已加入待审");
  });

  it("blocks submission on conflict (read-only stop-write) and allows fresh re-preview after editing file", async () => {
    const user = userEvent.setup();
    const { port } = createMemoryPort(
      makeSnapshot(SCOPE_A, { items: [makeItem()] }),
    );
    const { rules, preview, confirm } = createRulesPort();
    preview
      .mockResolvedValueOnce(
        makePreview({
          token: TOKEN_1,
          status: "conflict",
          current: "冲突的现有区段文本",
          proposed: "建议区段文本",
        }),
      )
      .mockResolvedValueOnce(
        makePreview({
          token: TOKEN_2,
          status: "update",
          current: "修复后的现有区段文本",
          proposed: "建议区段文本",
        }),
      );
    confirm.mockResolvedValueOnce({
      scope: SCOPE_A,
      token: TOKEN_2,
      status: "verified",
    });

    render(
      <WorkbenchMemory
        port={port}
        rules={rules}
        scope={SCOPE_A}
        active={true}
      />,
    );

    await user.click(
      await screen.findByRole("button", { name: "预览同步 AGENTS.md" }),
    );
    const dialog = await screen.findByRole("dialog");

    expect(
      within(dialog).getByText("检测到冲突（只读停写）"),
    ).toBeInTheDocument();
    expect(within(dialog).getByRole("alert")).toHaveTextContent(
      /只读停写且不可提交/,
    );
    expect(within(dialog).getByText("冲突的现有区段文本")).toBeInTheDocument();
    expect(within(dialog).getByText("建议区段文本")).toBeInTheDocument();
    expect(within(dialog).queryByRole("checkbox")).not.toBeInTheDocument();
    expect(
      within(dialog).queryByRole("button", { name: /确认/ }),
    ).not.toBeInTheDocument();
    expect(confirm).not.toHaveBeenCalled();

    // User fixes file and clicks re-preview -> fresh preview request with new token
    await user.click(within(dialog).getByRole("button", { name: "重新预览" }));

    await waitFor(() => {
      expect(preview).toHaveBeenCalledTimes(2);
    });
    const refreshedDialog = await screen.findByRole("dialog");
    expect(
      await within(refreshedDialog).findByText("修复后的现有区段文本"),
    ).toBeInTheDocument();
    await user.click(within(refreshedDialog).getByRole("checkbox"));
    await user.click(
      within(refreshedDialog).getByRole("button", { name: "确认更新同步" }),
    );

    await waitFor(() => {
      expect(confirm).toHaveBeenCalledWith(SCOPE_A, {
        token: TOKEN_2,
        decision: "sync",
      });
    });
  });

  it("enforces single-flight lock so concurrent preview/read requests cannot overlap", async () => {
    const user = userEvent.setup();
    const deferredPreview = createDeferred<WorkbenchRulesPreview | null>();
    const { port, read } = createMemoryPort(
      makeSnapshot(SCOPE_A, { items: [makeItem()] }),
    );
    const { rules, preview } = createRulesPort();
    preview.mockImplementationOnce(() => deferredPreview.promise);

    render(
      <WorkbenchMemory
        port={port}
        rules={rules}
        scope={SCOPE_A}
        active={true}
      />,
    );

    const agentsBtn = await screen.findByRole("button", {
      name: "预览同步 AGENTS.md",
    });
    const claudeBtn = screen.getByRole("button", {
      name: "预览同步 CLAUDE.md",
    });
    const refreshBtn = screen.getByRole("button", { name: "重新读取" });

    await user.click(agentsBtn);
    expect(preview).toHaveBeenCalledTimes(1);
    expect(agentsBtn).toBeDisabled();
    expect(claudeBtn).toBeDisabled();
    expect(refreshBtn).toBeDisabled();

    fireEvent.click(claudeBtn);
    fireEvent.click(refreshBtn);
    expect(preview).toHaveBeenCalledTimes(1);
    expect(read).toHaveBeenCalledTimes(1);

    await act(async () => {
      deferredPreview.resolve(null);
      await deferredPreview.promise;
    });
    expect(agentsBtn).toBeEnabled();
  });

  it("invalidates preview on hide, scope switch, refresh, and TTL timeout without ever reusing stale tokens", async () => {
    const user = userEvent.setup();
    const snapshotA = makeSnapshot(SCOPE_A, { items: [makeItem()] });
    const snapshotB = makeSnapshot(SCOPE_B, {
      items: [makeItem({ id: ITEM_2, text: "项目B记忆" })],
    });
    const read = vi.fn<WorkbenchMemoryPort["read"]>(async (scope) =>
      scope === SCOPE_A ? snapshotA : snapshotB,
    );
    const update = vi.fn<WorkbenchMemoryPort["update"]>();
    const { rules, preview, confirm } = createRulesPort();
    preview.mockResolvedValue(makePreview());

    const { rerender } = render(
      <WorkbenchMemory
        port={{ read, update }}
        rules={rules}
        scope={SCOPE_A}
        active={true}
      />,
    );

    // 1) Open preview then hide tab -> closes immediately and never flashes on return
    await user.click(
      await screen.findByRole("button", { name: "预览同步 AGENTS.md" }),
    );
    expect(await screen.findByRole("dialog")).toBeInTheDocument();

    rerender(
      <WorkbenchMemory
        port={{ read, update }}
        rules={rules}
        scope={SCOPE_A}
        active={false}
      />,
    );
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();

    rerender(
      <WorkbenchMemory
        port={{ read, update }}
        rules={rules}
        scope={SCOPE_A}
        active={true}
      />,
    );
    await screen.findByRole("button", { name: "预览同步 AGENTS.md" });
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();

    // 2) Open preview in A then switch to scope B -> dialog gone, never leaks into B
    await user.click(
      screen.getByRole("button", { name: "预览同步 AGENTS.md" }),
    );
    expect(await screen.findByRole("dialog")).toBeInTheDocument();

    rerender(
      <WorkbenchMemory
        port={{ read, update }}
        rules={rules}
        scope={SCOPE_B}
        active={true}
      />,
    );
    expect(await screen.findByText("项目B记忆")).toBeInTheDocument();
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(confirm).not.toHaveBeenCalled();
  });

  it("drops late in-flight preview after switching project scope", async () => {
    const user = userEvent.setup();
    const deferredPreviewA = createDeferred<WorkbenchRulesPreview | null>();
    const read = vi.fn<WorkbenchMemoryPort["read"]>(async (scope) =>
      scope === SCOPE_A
        ? makeSnapshot(SCOPE_A, { items: [makeItem({ text: "项目A条目" })] })
        : makeSnapshot(SCOPE_B, {
            items: [makeItem({ id: ITEM_2, text: "项目B条目" })],
          }),
    );
    const update = vi.fn<WorkbenchMemoryPort["update"]>();
    const { rules, preview } = createRulesPort();
    preview.mockImplementationOnce(() => deferredPreviewA.promise);

    const { rerender } = render(
      <WorkbenchMemory
        port={{ read, update }}
        rules={rules}
        scope={SCOPE_A}
        active={true}
      />,
    );

    await user.click(
      await screen.findByRole("button", { name: "预览同步 AGENTS.md" }),
    );
    rerender(
      <WorkbenchMemory
        port={{ read, update }}
        rules={rules}
        scope={SCOPE_B}
        active={true}
      />,
    );
    expect(await screen.findByText("项目B条目")).toBeInTheDocument();

    await act(async () => {
      deferredPreviewA.resolve(makePreview({ scope: SCOPE_A }));
      await deferredPreviewA.promise;
    });
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it("expires open preview on timeout and refuses to reuse it", async () => {
    vi.useFakeTimers();
    const initial = makeSnapshot(SCOPE_A, { items: [makeItem()] });
    const { port } = createMemoryPort(initial);
    const { rules, preview, confirm } = createRulesPort();
    preview.mockResolvedValueOnce(makePreview());

    render(
      <WorkbenchMemory
        port={port}
        rules={rules}
        scope={SCOPE_A}
        active={true}
      />,
    );

    await act(async () => {
      await vi.advanceTimersByTimeAsync(10);
    });
    fireEvent.click(screen.getByRole("button", { name: "预览同步 AGENTS.md" }));
    await act(async () => {
      await Promise.resolve();
    });
    expect(screen.getByRole("dialog")).toBeInTheDocument();

    await act(async () => {
      await vi.advanceTimersByTimeAsync(WORKBENCH_RULES_PREVIEW_TTL_MS + 100);
    });

    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(screen.getByRole("status")).toHaveTextContent("超时失效");
    expect(confirm).not.toHaveBeenCalled();
  });

  it("locks writes with fixed enum message without auto-resend or raw error leak when confirm disconnects", async () => {
    const user = userEvent.setup();
    const initial = makeSnapshot(SCOPE_A, { items: [makeItem()] });
    const { port, read } = createMemoryPort(initial);
    const { rules, preview, confirm } = createRulesPort();
    preview.mockResolvedValueOnce(makePreview());
    confirm.mockRejectedValueOnce(
      new Error("BROKEN_PIPE /Users/alice/private/AGENTS.md"),
    );

    render(
      <WorkbenchMemory
        port={port}
        rules={rules}
        scope={SCOPE_A}
        active={true}
      />,
    );

    await user.click(
      await screen.findByRole("button", { name: "预览同步 AGENTS.md" }),
    );
    const dialog = await screen.findByRole("dialog");
    await user.click(within(dialog).getByRole("checkbox"));
    await user.click(
      within(dialog).getByRole("button", { name: "确认绑定并写入" }),
    );

    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("重新读取核对");
    expect(alert).toHaveTextContent("不会自动重发");
    expect(alert.textContent).not.toContain("BROKEN_PIPE");
    expect(alert.textContent).not.toContain("/Users/alice");
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(confirm).toHaveBeenCalledTimes(1);
    expect(
      screen.getByRole("button", { name: "预览同步 AGENTS.md" }),
    ).toBeDisabled();
    expect(errorSpy).not.toHaveBeenCalled();

    // User clicks re-read verification -> reads memory only, never resends confirm
    await user.click(screen.getByRole("button", { name: "重新读取核对" }));
    await waitFor(() => {
      expect(read).toHaveBeenCalledTimes(2);
    });
    expect(confirm).toHaveBeenCalledTimes(1);
    expect(
      screen.getByRole("button", { name: "预览同步 AGENTS.md" }),
    ).toBeEnabled();
  });

  it("does not auto-resend confirm and requires re-read if mandatory post-confirm memory refresh fails", async () => {
    const user = userEvent.setup();
    const initial = makeSnapshot(SCOPE_A, { items: [makeItem()] });
    const read = vi
      .fn<WorkbenchMemoryPort["read"]>()
      .mockResolvedValueOnce(initial)
      .mockRejectedValueOnce(new Error("SQLITE_BUSY /tmp/secret.db"))
      .mockResolvedValueOnce(initial);
    const update = vi.fn<WorkbenchMemoryPort["update"]>();
    const { rules, preview, confirm } = createRulesPort();
    preview.mockResolvedValueOnce(makePreview());
    confirm.mockResolvedValueOnce({
      scope: SCOPE_A,
      token: TOKEN_1,
      status: "verified",
    });

    render(
      <WorkbenchMemory
        port={{ read, update }}
        rules={rules}
        scope={SCOPE_A}
        active={true}
      />,
    );

    await user.click(
      await screen.findByRole("button", { name: "预览同步 AGENTS.md" }),
    );
    const dialog = await screen.findByRole("dialog");
    await user.click(within(dialog).getByRole("checkbox"));
    await user.click(
      within(dialog).getByRole("button", { name: "确认绑定并写入" }),
    );

    await waitFor(() => {
      expect(read).toHaveBeenCalledTimes(2);
    });
    expect(confirm).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    const notice = screen.getByRole("status");
    expect(notice).toHaveTextContent("重新读取核对");
    expect(notice.textContent).not.toContain("SQLITE_BUSY");
    expect(
      screen.getByRole("button", { name: "预览同步 AGENTS.md" }),
    ).toBeDisabled();

    await user.click(screen.getByRole("button", { name: "重新读取核对" }));
    await waitFor(() => {
      expect(read).toHaveBeenCalledTimes(3);
    });
    expect(confirm).toHaveBeenCalledTimes(1);
    expect(
      screen.getByRole("button", { name: "预览同步 AGENTS.md" }),
    ).toBeEnabled();
  });

  it("blocks untrusted preview payload (path in folder or sensitive content) directly in UI", async () => {
    const user = userEvent.setup();
    const { port } = createMemoryPort(
      makeSnapshot(SCOPE_A, { items: [makeItem()] }),
    );
    const { rules, preview } = createRulesPort();
    preview
      .mockResolvedValueOnce(
        makePreview({ folder: "/Users/alice/secret-repo" }),
      )
      .mockResolvedValueOnce(
        makePreview({
          status: "update",
          current: "API_KEY=sk-proj-1234567890abcdef123456",
        }),
      );

    render(
      <WorkbenchMemory
        port={port}
        rules={rules}
        scope={SCOPE_A}
        active={true}
      />,
    );

    const btn = await screen.findByRole("button", {
      name: "预览同步 AGENTS.md",
    });

    await user.click(btn);
    expect(await screen.findByRole("alert")).toHaveTextContent("拦截");
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(screen.queryByText(/secret-repo/)).not.toBeInTheDocument();

    await user.click(btn);
    expect(await screen.findByRole("alert")).toHaveTextContent("敏感信息");
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(screen.queryByText(/sk-proj-/)).not.toBeInTheDocument();
  });

  it("ignores late preview resolution after preview request timeout", async () => {
    vi.useFakeTimers();
    const deferredPreview = createDeferred<WorkbenchRulesPreview | null>();
    const { port } = createMemoryPort(
      makeSnapshot(SCOPE_A, { items: [makeItem()] }),
    );
    const { rules, preview } = createRulesPort();
    preview.mockImplementationOnce(() => deferredPreview.promise);

    render(
      <WorkbenchMemory
        port={port}
        rules={rules}
        scope={SCOPE_A}
        active={true}
      />,
    );

    await act(async () => {
      await vi.advanceTimersByTimeAsync(10);
    });
    fireEvent.click(screen.getByRole("button", { name: "预览同步 AGENTS.md" }));

    await act(async () => {
      await vi.advanceTimersByTimeAsync(
        WORKBENCH_RULES_REQUEST_TIMEOUT_MS + 10,
      );
    });
    expect(screen.getByRole("alert")).toHaveTextContent("超时");
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();

    // Late resolution must never reopen the timed-out preview
    await act(async () => {
      deferredPreview.resolve(makePreview());
      await deferredPreview.promise;
    });
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it("locks writes on confirm timeout, never auto-resends, and ignores late confirm resolution", async () => {
    vi.useFakeTimers();
    const deferredConfirm = createDeferred<WorkbenchRulesConfirmResult>();
    const initial = makeSnapshot(SCOPE_A, { items: [makeItem()] });
    const { port, read } = createMemoryPort(initial);
    const { rules, preview, confirm } = createRulesPort();
    preview.mockResolvedValueOnce(makePreview());
    confirm.mockImplementationOnce(() => deferredConfirm.promise);

    render(
      <WorkbenchMemory
        port={port}
        rules={rules}
        scope={SCOPE_A}
        active={true}
      />,
    );

    await act(async () => {
      await vi.advanceTimersByTimeAsync(10);
    });
    fireEvent.click(screen.getByRole("button", { name: "预览同步 AGENTS.md" }));
    await act(async () => {
      await Promise.resolve();
    });
    const dialog = screen.getByRole("dialog");
    fireEvent.click(within(dialog).getByRole("checkbox"));
    fireEvent.click(
      within(dialog).getByRole("button", { name: "确认绑定并写入" }),
    );
    expect(confirm).toHaveBeenCalledTimes(1);

    await act(async () => {
      await vi.advanceTimersByTimeAsync(
        WORKBENCH_RULES_REQUEST_TIMEOUT_MS + 10,
      );
    });
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(screen.getByRole("alert")).toHaveTextContent("重新读取核对");
    expect(screen.getByRole("alert")).toHaveTextContent("不会自动重发");
    expect(confirm).toHaveBeenCalledTimes(1);

    // Late confirm resolution must be ignored and must not trigger automatic refresh or resend
    await act(async () => {
      deferredConfirm.resolve({
        scope: SCOPE_A,
        token: TOKEN_1,
        status: "verified",
      });
      await deferredConfirm.promise;
    });
    expect(confirm).toHaveBeenCalledTimes(1);
    expect(read).toHaveBeenCalledTimes(1);
  });

  it("invalidates preview immediately whenever snapshot revision, item version, or eligibility changes", () => {
    const baseItem = makeItem({ version: 2 });
    const baseSnapshot = makeSnapshot(SCOPE_A, {
      revision: REV_1,
      items: [baseItem],
    });
    const preview = makePreview({ itemId: ITEM_1, filename: "AGENTS.md" });

    expect(
      isWorkbenchRulesPreviewCurrent({
        preview,
        expectedRevision: REV_1,
        itemVersion: 2,
        snapshot: baseSnapshot,
        nowMs: 1_000,
        expiresAtMs: 5_000,
      }),
    ).toBe(true);

    // Revision changed (refresh / update)
    expect(
      isWorkbenchRulesPreviewCurrent({
        preview,
        expectedRevision: REV_1,
        itemVersion: 2,
        snapshot: { ...baseSnapshot, revision: REV_2 },
        nowMs: 1_000,
        expiresAtMs: 5_000,
      }),
    ).toBe(false);

    // Local item version changed
    expect(
      isWorkbenchRulesPreviewCurrent({
        preview,
        expectedRevision: REV_1,
        itemVersion: 2,
        snapshot: {
          ...baseSnapshot,
          items: [{ ...baseItem, version: 3 }],
        },
        nowMs: 1_000,
        expiresAtMs: 5_000,
      }),
    ).toBe(false);

    // Item paused / narrowed away codex / added expiry
    expect(
      isWorkbenchRulesPreviewCurrent({
        preview,
        expectedRevision: REV_1,
        itemVersion: 2,
        snapshot: {
          ...baseSnapshot,
          items: [{ ...baseItem, paused: true }],
        },
        nowMs: 1_000,
        expiresAtMs: 5_000,
      }),
    ).toBe(false);

    // Timed out
    expect(
      isWorkbenchRulesPreviewCurrent({
        preview,
        expectedRevision: REV_1,
        itemVersion: 2,
        snapshot: baseSnapshot,
        nowMs: 5_000,
        expiresAtMs: 5_000,
      }),
    ).toBe(false);
  });
});
