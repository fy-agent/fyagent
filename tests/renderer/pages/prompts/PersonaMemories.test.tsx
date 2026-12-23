import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { usePersonaMemories } from "@/pages/prompts/PersonaMemories";
import type { CatalogSource } from "@/pages/prompts/persona-catalog";
import { FeatureProvider } from "@/shared/features/provider";
import type {
  Capture,
  Item,
  WorkbenchMemorySnapshot,
  WorkbenchMemoryUpdateRequest,
} from "@/shared/features/workbench-memory";
import type { WorkbenchRulesPreview } from "@/shared/features/workbench-rules";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";

const SCOPE_A = "a1111111-1111-4111-8111-11111111111a";
const SCOPE_B = "b2222222-2222-4222-8222-22222222222b";
const REV_1 = "c3333333-3333-4333-8333-33333333333c";
const REV_2 = "c3333333-3333-4333-8333-33333333333d";
const CAPTURE_1 = "d4444444-4444-4444-8444-44444444444d";
const ITEM_1 = "e5555555-5555-4555-8555-55555555555e";
const ITEM_2 = "f6666666-6666-4666-8666-66666666666f";
const ITEM_EXPIRED = "a7777777-7777-4777-8777-77777777777a";
const TOKEN_1 = "b8888888-8888-4888-8888-88888888888b";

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
    text: "结论先列要点再给文件定位。",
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
    allowedAgents: ["codex", "claude-code"],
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

function createHarnessPorts(
  initialSnapshot: WorkbenchMemorySnapshot,
  projectScope: string | null = SCOPE_A,
) {
  const ports = createBrowserFeaturePorts();
  const row = { id: "proj-1", name: "数字人格工作台" };
  ports.projectHome.read = vi.fn(async () => ({
    scope: projectScope,
    current:
      projectScope !== null
        ? { ...row, revision: "1", seats: [], items: [] }
        : null,
    projects: projectScope !== null ? [row] : [],
  }));
  ports.workbenchMemory.read = vi.fn(async () => initialSnapshot);
  ports.workbenchMemory.update = vi.fn(async () => initialSnapshot);
  ports.workbenchRules.preview = vi.fn(async () => null);
  ports.workbenchRules.confirm = vi.fn(async () => ({
    scope: SCOPE_A,
    token: TOKEN_1,
    status: "verified" as const,
  }));
  ports.persona.save = vi.fn(ports.persona.save);
  return ports;
}

function PersonaMemoriesHarness({ enabled }: { readonly enabled: boolean }) {
  const source = usePersonaMemories(enabled);
  const catalogCheck: CatalogSource = source;
  const [expandedIds, setExpandedIds] = useState<Record<string, boolean>>({});

  return (
    <div data-testid="persona-memories-harness">
      <div data-testid="toolbar">
        {source.create}
        <button type="button" onClick={catalogCheck.refresh}>
          刷新列表
        </button>
      </div>
      {catalogCheck.loading ? <div role="status">加载记忆中</div> : null}
      {catalogCheck.error ? (
        <div role="alert" data-testid="catalog-error">
          {catalogCheck.error}
        </div>
      ) : null}
      <ul data-testid="entries">
        {catalogCheck.entries.map((entry) => {
          const isExpanded = Boolean(expandedIds[entry.id]);
          return (
            <li
              key={entry.id}
              data-testid={`entry-${entry.id}`}
              data-kind={entry.kind}
              data-scope={entry.scope}
              data-usage={entry.usage}
              data-state={entry.state}
              data-selectable={String(Boolean(entry.selectable))}
              data-targets={entry.targets.join(",")}
            >
              <button
                type="button"
                aria-expanded={isExpanded}
                onClick={() =>
                  setExpandedIds((prev) => ({
                    ...prev,
                    [entry.id]: !isExpanded,
                  }))
                }
              >
                <span>{entry.title}</span>
                <span>{entry.source}</span>
                <span>{entry.body}</span>
                {entry.condition ? <small>{entry.condition}</small> : null}
              </button>
              <div data-testid={`actions-${entry.id}`}>{entry.actions}</div>
              {isExpanded && entry.detail ? (
                <div data-testid={`detail-${entry.id}`}>{entry.detail}</div>
              ) : null}
            </li>
          );
        })}
      </ul>
      {catalogCheck.overlay}
    </div>
  );
}

describe("usePersonaMemories", () => {
  let errorSpy: ReturnType<typeof vi.spyOn>;
  let warnSpy: ReturnType<typeof vi.spyOn>;

  beforeEach(() => {
    errorSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    warnSpy = vi.spyOn(console, "warn").mockImplementation(() => {});
  });

  afterEach(() => {
    cleanup();
    vi.useRealTimers();
    errorSpy.mockRestore();
    warnSpy.mockRestore();
  });

  it("stays idle while disabled and loads project memory when enabled", async () => {
    const ports = createHarnessPorts(
      makeSnapshot(SCOPE_A, {
        revision: REV_1,
        captures: [makeCapture({ reviewDue: true })],
        items: [
          makeItem(),
          makeItem({
            id: ITEM_2,
            origin: "repository",
            locator: "AGENTS.md",
            scope: "personal",
            allowedAgents: ["codex"],
            paused: true,
          }),
        ],
      }),
    );

    const { rerender } = render(
      <FeatureProvider ports={ports}>
        <PersonaMemoriesHarness enabled={false} />
      </FeatureProvider>,
    );

    expect(ports.projectHome.read).not.toHaveBeenCalled();
    expect(ports.workbenchMemory.read).not.toHaveBeenCalled();

    rerender(
      <FeatureProvider ports={ports}>
        <PersonaMemoriesHarness enabled={true} />
      </FeatureProvider>,
    );

    await waitFor(() => {
      expect(ports.workbenchMemory.read).toHaveBeenCalledWith(SCOPE_A);
    });

    const captureRow = await screen.findByTestId(`entry-memory:${CAPTURE_1}`);
    expect(captureRow).toHaveAttribute("data-kind", "memory");
    expect(captureRow).toHaveAttribute("data-state", "review");
    expect(captureRow).toHaveAttribute("data-scope", "project");
    expect(captureRow).toHaveAttribute("data-usage", "manual");
    expect(captureRow).toHaveAttribute("data-selectable", "false");

    const activeRow = screen.getByTestId(`entry-memory:${ITEM_1}`);
    expect(activeRow).toHaveAttribute("data-kind", "memory");
    expect(activeRow).toHaveAttribute("data-state", "assigned");
    expect(activeRow).toHaveAttribute("data-scope", "project");
    expect(activeRow).toHaveAttribute("data-usage", "conditional");
    expect(activeRow).toHaveAttribute("data-targets", "codex,claude-code");
    expect(activeRow).toHaveAttribute("data-selectable", "false");

    const pausedRow = screen.getByTestId(`entry-memory:${ITEM_2}`);
    expect(pausedRow).toHaveAttribute("data-state", "shelved");
    expect(pausedRow).toHaveAttribute("data-scope", "personal");
    expect(pausedRow).toHaveTextContent("AGENTS.md 受管区段");
    expect(ports.persona.save).not.toHaveBeenCalled();
  });

  it("rejects invalid project scope without reading workbenchMemory", async () => {
    const ports = createHarnessPorts(
      makeSnapshot(SCOPE_A),
      SCOPE_A.toUpperCase(),
    );

    render(
      <FeatureProvider ports={ports}>
        <PersonaMemoriesHarness enabled={true} />
      </FeatureProvider>,
    );

    expect(await screen.findByTestId("catalog-error")).toHaveTextContent(
      "项目标识无效",
    );
    expect(ports.workbenchMemory.read).not.toHaveBeenCalled();
  });

  it("supports proactive memory capture from toolbar create button even when empty, then confirms candidate", async () => {
    const user = userEvent.setup();
    const empty = makeSnapshot(SCOPE_A);
    const captured = makeSnapshot(SCOPE_A, {
      revision: REV_1,
      captures: [makeCapture({ text: "跨时区排期先注明 UTC+8。" })],
    });
    const confirmed = makeSnapshot(SCOPE_A, {
      revision: REV_2,
      captures: [],
      items: [
        makeItem({
          id: CAPTURE_1,
          version: 2,
          text: "跨时区排期先注明 UTC+8。",
          scope: "personal",
          allowedAgents: ["codex"],
          ruleKey: "时区约定",
        }),
      ],
    });

    const ports = createHarnessPorts(empty);
    const updateMock = vi.mocked(ports.workbenchMemory.update);
    updateMock.mockResolvedValueOnce(captured).mockResolvedValueOnce(confirmed);

    render(
      <FeatureProvider ports={ports}>
        <PersonaMemoriesHarness enabled={true} />
      </FeatureProvider>,
    );

    await waitFor(() => {
      expect(ports.workbenchMemory.read).toHaveBeenCalledWith(SCOPE_A);
    });
    expect(screen.getByTestId("entries").children).toHaveLength(0);

    const createBtn = screen.getByRole("button", { name: "新增记忆" });
    expect(createBtn).toBeEnabled();
    await user.click(createBtn);

    const createDialog = await screen.findByRole("dialog", {
      name: "新增记忆",
    });
    const input = within(createDialog).getByLabelText("待审记忆正文");

    // Sensitive content blocked locally
    fireEvent.change(input, {
      target: { value: "密码：MySuperSecret2026" },
    });
    expect(within(createDialog).getByRole("alert")).toHaveTextContent(
      "敏感信息",
    );
    expect(
      within(createDialog).getByRole("button", { name: "加入待审" }),
    ).toBeDisabled();

    // Valid capture submits only to pending inbox (no automatic confirm)
    fireEvent.change(input, {
      target: { value: "跨时区排期先注明 UTC+8。" },
    });
    await user.click(
      within(createDialog).getByRole("button", { name: "加入待审" }),
    );

    await waitFor(() => {
      expect(updateMock).toHaveBeenCalledTimes(1);
    });
    expect(updateMock).toHaveBeenNthCalledWith(1, SCOPE_A, {
      expectedRevision: null,
      change: { kind: "capture", text: "跨时区排期先注明 UTC+8。" },
    });

    // Now review and confirm the candidate row
    const candidateRow = await screen.findByTestId(`entry-memory:${CAPTURE_1}`);
    await user.click(
      within(candidateRow).getByRole("button", { name: "审核并确认" }),
    );

    const confirmDialog = await screen.findByRole("dialog", {
      name: "核对并确认记忆",
    });
    await user.click(within(confirmDialog).getByLabelText("个人通用"));
    fireEvent.change(within(confirmDialog).getByLabelText("规则键（可选）"), {
      target: { value: "时区约定" },
    });
    await user.click(
      within(confirmDialog).getByRole("button", { name: "确认保存记忆" }),
    );

    await waitFor(() => {
      expect(updateMock).toHaveBeenCalledTimes(2);
    });
    const [, secondReq] = updateMock.mock.calls[1] as [
      string,
      WorkbenchMemoryUpdateRequest,
    ];
    expect(secondReq).toEqual({
      expectedRevision: REV_1,
      change: {
        kind: "confirm",
        id: CAPTURE_1,
        version: 1,
        text: "跨时区排期先注明 UTC+8。",
        scope: "personal",
        allowedAgents: ["codex"],
        expiresAtMs: null,
        ruleKey: "时区约定",
      },
    });

    const confirmedRow = await screen.findByTestId(`entry-memory:${CAPTURE_1}`);
    expect(confirmedRow).toHaveAttribute("data-state", "assigned");
    expect(confirmedRow).toHaveAttribute("data-scope", "personal");
    expect(confirmedRow).toHaveAttribute("data-usage", "always");
    expect(ports.persona.save).not.toHaveBeenCalled();
  });

  it("enforces expiry, pause/resume, narrow-only agent permissions, detail expansion, rules sync eligibility, and withdraw", async () => {
    const user = userEvent.setup();
    const activeProjectItem = makeItem({
      id: ITEM_1,
      version: 2,
      scope: "project",
      allowedAgents: ["codex", "claude-code"],
      expiresAtMs: null,
      ruleKey: "代码规范",
    });
    const expiredItem = makeItem({
      id: ITEM_EXPIRED,
      version: 4,
      text: "旧阶段冲刺约定已到期。",
      scope: "project",
      allowedAgents: ["codex"],
      expiresAtMs: 1_750_000_000_000,
      expired: true,
      paused: false,
      ruleKey: "代码规范",
    });

    const initial = makeSnapshot(SCOPE_A, {
      revision: REV_1,
      items: [activeProjectItem, expiredItem],
      cleanupPending: 1,
    });
    const pausedSnapshot = makeSnapshot(SCOPE_A, {
      revision: REV_2,
      items: [{ ...activeProjectItem, version: 3, paused: true }, expiredItem],
      cleanupPending: 0,
    });
    const narrowedSnapshot = makeSnapshot(SCOPE_A, {
      revision: REV_1,
      items: [
        {
          ...activeProjectItem,
          version: 4,
          paused: false,
          allowedAgents: ["codex"],
        },
        expiredItem,
      ],
      cleanupPending: 0,
    });
    const withdrawnSnapshot = makeSnapshot(SCOPE_A, {
      revision: REV_2,
      items: [expiredItem],
      cleanupPending: 0,
    });

    const ports = createHarnessPorts(initial);
    const updateMock = vi.mocked(ports.workbenchMemory.update);
    updateMock
      .mockResolvedValueOnce(pausedSnapshot)
      .mockResolvedValueOnce(narrowedSnapshot)
      .mockResolvedValueOnce(withdrawnSnapshot);

    const previewPayload: WorkbenchRulesPreview = {
      scope: SCOPE_A,
      token: TOKEN_1,
      itemId: ITEM_1,
      filename: "AGENTS.md",
      folder: "memories",
      status: "bind",
      current: null,
      proposed:
        "<!-- fyagent:managed:start -->\n默认用简洁中文回复，保留必要技术名词。\n<!-- fyagent:managed:end -->",
    };
    vi.mocked(ports.workbenchRules.preview).mockResolvedValueOnce(
      previewPayload,
    );

    render(
      <FeatureProvider ports={ports}>
        <PersonaMemoriesHarness enabled={true} />
      </FeatureProvider>,
    );

    const activeRow = await screen.findByTestId(`entry-memory:${ITEM_1}`);
    const expiredRow = screen.getByTestId(`entry-memory:${ITEM_EXPIRED}`);

    // Cleanup pending banner is surfaced in overlay
    expect(screen.getByText(/1 项清理还没完成/)).toBeInTheDocument();

    // Expired item MUST NOT expose pause/resume button
    expect(
      within(expiredRow).queryByRole("button", { name: /暂停使用|恢复使用/ }),
    ).not.toBeInTheDocument();
    expect(within(expiredRow).getByText("已到期")).toBeInTheDocument();

    // Expand detail on both rows
    await user.click(
      within(activeRow).getByRole("button", { expanded: false }),
    );
    await user.click(
      within(expiredRow).getByRole("button", { expanded: false }),
    );

    const activeDetail = screen.getByTestId(`detail-memory:${ITEM_1}`);
    const expiredDetail = screen.getByTestId(`detail-memory:${ITEM_EXPIRED}`);

    // Duplicate ruleKey conflict badge shown in expanded detail
    expect(within(activeDetail).getByText("同名规则键")).toBeInTheDocument();

    // Eligible project item offers AGENTS.md & CLAUDE.md rules preview; expired 1-agent item offers neither & disables narrow
    expect(
      within(activeDetail).getByRole("button", {
        name: "预览同步 AGENTS.md",
      }),
    ).toBeEnabled();
    expect(
      within(expiredDetail).queryByRole("button", {
        name: /预览同步/,
      }),
    ).not.toBeInTheDocument();
    expect(
      within(expiredDetail).getByRole("button", { name: "缩小授权" }),
    ).toBeDisabled();

    // Open rules preview dialog and cancel cleanly
    await user.click(
      within(activeDetail).getByRole("button", {
        name: "预览同步 AGENTS.md",
      }),
    );
    const rulesDialog = await screen.findByRole("dialog", {
      name: /规则文件同步预览/,
    });
    await user.click(within(rulesDialog).getByRole("button", { name: "取消" }));

    // Pause active item
    await user.click(
      within(activeRow).getByRole("button", { name: "暂停使用" }),
    );
    await waitFor(() => {
      expect(updateMock).toHaveBeenNthCalledWith(1, SCOPE_A, {
        expectedRevision: REV_1,
        change: { kind: "pause", id: ITEM_1, version: 2, paused: true },
      });
    });
    expect(
      within(activeRow).getByRole("button", { name: "恢复使用" }),
    ).toBeInTheDocument();

    // Narrow allowedAgents strictly from 2 agents down to 1
    await user.click(
      within(screen.getByTestId(`detail-memory:${ITEM_1}`)).getByRole(
        "button",
        { name: "缩小授权" },
      ),
    );
    const narrowDialog = await screen.findByRole("dialog", {
      name: "缩小授权范围",
    });
    await user.click(
      within(narrowDialog).getByLabelText("Claude Code（接力/预留）"),
    );
    await user.click(
      within(narrowDialog).getByRole("button", { name: "确认缩小授权" }),
    );
    await waitFor(() => {
      expect(updateMock).toHaveBeenNthCalledWith(2, SCOPE_A, {
        expectedRevision: REV_2,
        change: {
          kind: "narrow",
          id: ITEM_1,
          version: 3,
          allowedAgents: ["codex"],
        },
      });
    });

    // Withdraw item via confirmation dialog
    await user.click(within(activeRow).getByRole("button", { name: "撤回" }));
    const withdrawDialog = await screen.findByRole("dialog", {
      name: "撤回这条记忆？",
    });
    await user.click(
      within(withdrawDialog).getByRole("button", { name: "确认撤回" }),
    );
    await waitFor(() => {
      expect(updateMock).toHaveBeenNthCalledWith(3, SCOPE_A, {
        expectedRevision: REV_1,
        change: { kind: "withdraw", id: ITEM_1, version: 4 },
      });
    });
    await waitFor(() => {
      expect(
        screen.queryByTestId(`entry-memory:${ITEM_1}`),
      ).not.toBeInTheDocument();
    });
  });

  it("locks writes without auto-retry on uncertain failure and unlocks after authoritative refresh", async () => {
    const user = userEvent.setup();
    const initial = makeSnapshot(SCOPE_A, {
      revision: REV_1,
      items: [makeItem()],
    });
    const ports = createHarnessPorts(initial);
    vi.mocked(ports.workbenchMemory.update).mockRejectedValueOnce(
      new Error("pending_verification"),
    );

    render(
      <FeatureProvider ports={ports}>
        <PersonaMemoriesHarness enabled={true} />
      </FeatureProvider>,
    );

    const row = await screen.findByTestId(`entry-memory:${ITEM_1}`);
    await user.click(within(row).getByRole("button", { name: "暂停使用" }));

    expect(await screen.findByRole("alert")).toHaveTextContent("不会自动重发");
    expect(ports.workbenchMemory.update).toHaveBeenCalledTimes(1);
    expect(
      within(row).getByRole("button", { name: "暂停使用" }),
    ).toBeDisabled();

    await user.click(screen.getByRole("button", { name: "重新读取核对" }));
    await waitFor(() => {
      expect(ports.workbenchMemory.read).toHaveBeenCalledTimes(2);
    });
    expect(within(row).getByRole("button", { name: "暂停使用" })).toBeEnabled();
  });

  it("supports dismissing candidates, retrying cleanup, and completing rules sync confirmation", async () => {
    const user = userEvent.setup();
    const initial = makeSnapshot(SCOPE_A, {
      revision: REV_1,
      captures: [makeCapture({ version: 3 })],
      items: [makeItem()],
      cleanupPending: 1,
      cleanupTargets: [
        {
          targetId: ITEM_1,
          filename: "AGENTS.md",
          folder: "memories",
          status: "offline",
        },
      ],
    });
    const afterDismiss = makeSnapshot(SCOPE_A, {
      revision: REV_2,
      captures: [],
      items: [makeItem()],
      cleanupPending: 1,
    });
    const afterCleanup = makeSnapshot(SCOPE_A, {
      revision: REV_1,
      captures: [],
      items: [makeItem()],
      cleanupPending: 0,
    });

    const ports = createHarnessPorts(initial);
    const updateMock = vi.mocked(ports.workbenchMemory.update);
    updateMock
      .mockResolvedValueOnce(afterDismiss)
      .mockResolvedValueOnce(afterCleanup);
    vi.mocked(ports.workbenchMemory.read)
      .mockResolvedValueOnce(initial)
      .mockResolvedValueOnce(afterCleanup);

    vi.mocked(ports.workbenchRules.preview).mockResolvedValueOnce({
      scope: SCOPE_A,
      token: TOKEN_1,
      itemId: ITEM_1,
      filename: "AGENTS.md",
      folder: "memories",
      status: "bind",
      current: null,
      proposed:
        "<!-- fyagent:managed:start -->\n默认用简洁中文回复，保留必要技术名词。\n<!-- fyagent:managed:end -->",
    });

    render(
      <FeatureProvider ports={ports}>
        <PersonaMemoriesHarness enabled={true} />
      </FeatureProvider>,
    );

    const captureRow = await screen.findByTestId(`entry-memory:${CAPTURE_1}`);
    expect(screen.getByText(/暂时无法读取，请接回目录/)).toBeInTheDocument();

    await user.click(within(captureRow).getByRole("button", { name: "丢弃" }));
    await waitFor(() => {
      expect(updateMock).toHaveBeenNthCalledWith(1, SCOPE_A, {
        expectedRevision: REV_1,
        change: { kind: "dismiss", id: CAPTURE_1, version: 3 },
      });
    });

    await user.click(screen.getByRole("button", { name: "重试清理" }));
    await waitFor(() => {
      expect(updateMock).toHaveBeenNthCalledWith(2, SCOPE_A, {
        expectedRevision: REV_2,
        change: { kind: "retryCleanup" },
      });
    });

    const itemRow = screen.getByTestId(`entry-memory:${ITEM_1}`);
    await user.click(within(itemRow).getByRole("button", { expanded: false }));
    await user.click(
      within(screen.getByTestId(`detail-memory:${ITEM_1}`)).getByRole(
        "button",
        { name: "预览同步 AGENTS.md" },
      ),
    );
    const syncDialog = await screen.findByRole("dialog", {
      name: /规则文件同步预览/,
    });
    await user.click(within(syncDialog).getByRole("checkbox"));
    await user.click(
      within(syncDialog).getByRole("button", { name: "确认绑定并写入" }),
    );

    await waitFor(() => {
      expect(ports.workbenchRules.confirm).toHaveBeenCalledWith(SCOPE_A, {
        token: TOKEN_1,
        decision: "bind",
      });
      expect(ports.workbenchMemory.read).toHaveBeenCalledTimes(2);
    });
  });

  it("handles missing active project gracefully without blocking catalog error and stops pending timers when disabled", async () => {
    const user = userEvent.setup();
    const ports = createHarnessPorts(makeSnapshot(SCOPE_A), null);

    const { rerender } = render(
      <FeatureProvider ports={ports}>
        <PersonaMemoriesHarness enabled={true} />
      </FeatureProvider>,
    );

    await waitFor(() => {
      expect(ports.projectHome.read).toHaveBeenCalledTimes(1);
    });
    expect(screen.queryByTestId("catalog-error")).not.toBeInTheDocument();
    expect(ports.workbenchMemory.read).not.toHaveBeenCalled();

    // Clicking create opens non-blocking project guidance and allows retrying project detection
    const activeScope: string | null = SCOPE_B;
    vi.mocked(ports.projectHome.read).mockImplementation(async () => ({
      scope: activeScope,
      current:
        activeScope !== null
          ? {
              id: "proj-2",
              name: "新项目",
              revision: "1",
              seats: [],
              items: [],
            }
          : null,
      projects: activeScope !== null ? [{ id: "proj-2", name: "新项目" }] : [],
    }));
    const pendingRead = createDeferred<WorkbenchMemorySnapshot>();
    vi.mocked(ports.workbenchMemory.read).mockReturnValueOnce(
      pendingRead.promise,
    );

    await user.click(screen.getByRole("button", { name: "新增记忆" }));
    const createDialog = await screen.findByRole("dialog", {
      name: "新增记忆",
    });
    expect(
      within(createDialog).getByText(/当前未打开工作台项目/),
    ).toBeInTheDocument();

    await user.click(
      within(createDialog).getByRole("button", { name: "重新读取项目" }),
    );
    await waitFor(() => {
      expect(ports.workbenchMemory.read).toHaveBeenCalledWith(SCOPE_B);
    });

    // Disabling while a read is in flight cancels timers and ignores late resolution
    rerender(
      <FeatureProvider ports={ports}>
        <PersonaMemoriesHarness enabled={false} />
      </FeatureProvider>,
    );
    pendingRead.resolve(
      makeSnapshot(SCOPE_B, {
        revision: REV_1,
        items: [makeItem({ text: "迟到结果不应在禁用态触发异常" })],
      }),
    );
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });
});
