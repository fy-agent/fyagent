import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import { WorkbenchMethods } from "@/pages/agents/methods";
import { MethodsDialog } from "@/pages/agents/methods/MethodsDialog";
import type {
  Item as WorkbenchMemoryItem,
  WorkbenchMemoryPort,
  WorkbenchMemorySnapshot,
} from "@/shared/features/workbench-memory";
import {
  WORKBENCH_METHOD_PACKAGE_FORMAT,
  type WorkbenchMethodChange,
  type WorkbenchMethodItem,
  type WorkbenchMethodsPort,
  type WorkbenchMethodsSnapshot,
} from "@/shared/features/workbench-methods";

const SCOPE_A = "a1111111-1111-4111-8111-11111111111a";
const SCOPE_B = "b2222222-2222-4222-8222-22222222222b";
const METHOD_REBIND_ID = "c3333333-3333-4333-8333-33333333333c";
const METHOD_MULTI_ID = "d4444444-4444-4444-8444-44444444444d";
const INSTRUCTION_ID = "e5555555-5555-4555-8555-55555555555e";
const RUN_TOKEN = "f6666666-6666-4666-8666-66666666666f";
const EXPORT_TOKEN = "f7777777-7777-4777-8777-77777777777f";
const MEM_REV = "90000000-0000-4000-8000-000000000001";
const NIL_UUID = "00000000-0000-0000-0000-000000000000";

function memId(index: number): string {
  return `10000000-0000-4000-8000-${String(index).padStart(12, "0")}`;
}

function makeMemoryItem(
  index: number,
  overrides: Partial<WorkbenchMemoryItem> = {},
): WorkbenchMemoryItem {
  return {
    id: memId(index),
    version: index,
    text: `本机有效资料条目 ${String(index)}：用于项目复盘口径说明`,
    origin: "manual",
    locator: `/Users/private/secret-repo-${String(index)}/AGENTS.md#section-${String(index)}`,
    capturedAtMs: 1_760_000_000_000 + index * 1000,
    confidence: "user_confirmed",
    scope: index % 2 === 1 ? "project" : "personal",
    allowedAgents: ["codex"],
    expiresAtMs: null,
    ruleKey: index % 2 === 1 ? `主题${String(index)}` : null,
    paused: false,
    expired: false,
    ...overrides,
  };
}

function makeMemorySnapshot(
  scope: string,
  items: WorkbenchMemoryItem[],
  captures: WorkbenchMemorySnapshot["captures"] = [],
): WorkbenchMemorySnapshot {
  return {
    scope,
    revision: items.length > 0 || captures.length > 0 ? MEM_REV : null,
    captures,
    items,
    cleanupPending: 0,
  };
}

function makeImportedMethod(
  overrides: Partial<WorkbenchMethodItem["revisions"][number]> = {},
  contextRefs: string[] = [],
): WorkbenchMethodItem {
  return {
    id: METHOD_REBIND_ID,
    currentRevision: 1,
    revisions: [
      {
        revision: 1,
        parentRevision: null,
        restoredFrom: null,
        createdAtMs: 1_760_000_010_000,
        content: {
          kind: "method",
          title: "导入的周报方法",
          inputs: ["日期"],
          steps: ["汇总 {{日期}} 项目进展"],
          checklist: ["确认无敏感信息"],
          contextRefs,
          capabilityLockRefs: [],
        },
        requiresRebind: true,
        verified: false,
        completedRuns: 0,
        ...overrides,
      },
    ],
  };
}

function makeMultiRevisionMethod(): WorkbenchMethodItem {
  return {
    id: METHOD_MULTI_ID,
    currentRevision: 2,
    revisions: [
      {
        revision: 1,
        parentRevision: null,
        restoredFrom: null,
        createdAtMs: 1_760_000_000_000,
        content: {
          kind: "method",
          title: "多版本方法",
          inputs: ["日期"],
          steps: ["旧版步骤 {{日期}}"],
          checklist: ["旧版检查"],
          contextRefs: [memId(1)],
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
        createdAtMs: 1_760_000_005_000,
        content: {
          kind: "method",
          title: "多版本方法",
          inputs: ["日期"],
          steps: ["新版步骤 {{日期}}"],
          checklist: ["新版检查"],
          contextRefs: [memId(1)],
          capabilityLockRefs: [],
        },
        requiresRebind: false,
        verified: true,
        completedRuns: 2,
      },
    ],
  };
}

const instructionItem: WorkbenchMethodItem = {
  id: INSTRUCTION_ID,
  currentRevision: 1,
  revisions: [
    {
      revision: 1,
      parentRevision: null,
      restoredFrom: null,
      createdAtMs: 1_760_000_020_000,
      content: {
        kind: "instruction",
        title: "个人指令示例",
        inputs: ["日期"],
        template: "整理 {{日期}} 纪要",
        shortcutTag: "周会",
      },
      requiresRebind: false,
      verified: false,
      completedRuns: 0,
    },
  ],
};

function makeMethodsSnapshot(
  scope: string,
  items: WorkbenchMethodItem[],
): WorkbenchMethodsSnapshot {
  return {
    scope,
    items,
    reuse: {
      eligibleUsers: 0,
      reusedUsers: 0,
      rate: null,
      pauseTemplateExpansion: true,
    },
  };
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function makePorts(options?: {
  methods?: WorkbenchMethodItem[];
  memoryItems?: WorkbenchMemoryItem[];
  memoryCaptures?: WorkbenchMemorySnapshot["captures"];
  keepRequiresRebindAfterBind?: boolean;
}) {
  let currentMethods = makeMethodsSnapshot(
    SCOPE_A,
    options?.methods ?? [makeImportedMethod()],
  );
  const memorySnapshot = makeMemorySnapshot(
    SCOPE_A,
    options?.memoryItems ?? [makeMemoryItem(1), makeMemoryItem(2)],
    options?.memoryCaptures ?? [],
  );

  const methodsPort: WorkbenchMethodsPort = {
    read: vi.fn(async () => currentMethods),
    update: vi.fn(async (_scope, change: WorkbenchMethodChange) => {
      if (change.op === "bindContext") {
        const existing = currentMethods.items.find(
          (item) => item.id === change.id,
        )!;
        const latest = existing.revisions[existing.revisions.length - 1]!;
        if (latest.content.kind !== "method") {
          throw "invalid";
        }
        const nextRevNumber = existing.currentRevision + 1;
        const nextRev = {
          revision: nextRevNumber,
          parentRevision: existing.currentRevision,
          restoredFrom: null,
          createdAtMs: latest.createdAtMs + 5000,
          content: {
            ...latest.content,
            contextRefs: change.bindings.map((b) => b.id),
          },
          requiresRebind: options?.keepRequiresRebindAfterBind ?? false,
          verified: false,
          completedRuns: 0,
        };
        currentMethods = {
          ...currentMethods,
          items: currentMethods.items.map((item) =>
            item.id === change.id
              ? {
                  ...item,
                  currentRevision: nextRevNumber,
                  revisions: [...item.revisions, nextRev],
                }
              : item,
          ),
        };
        return currentMethods;
      }
      return currentMethods;
    }),
    preview: vi.fn(async (scope, req) => {
      const item = currentMethods.items.find((entry) => entry.id === req.id);
      const rev = item?.revisions.find((r) => r.revision === req.revision);
      const requiresRebind = rev?.requiresRebind ?? false;
      return {
        scope,
        id: req.id,
        revision: req.revision,
        text: `预览:${req.values["日期"] ?? ""}`,
        sample: req.sample,
        requiresRebind,
        runToken: req.sample || requiresRebind ? null : RUN_TOKEN,
      };
    }),
    previewExport: vi.fn(async (scope, req) => ({
      scope,
      id: req.id,
      revision: req.revision,
      content: JSON.stringify({
        format: WORKBENCH_METHOD_PACKAGE_FORMAT,
        content: {
          kind: "method",
          title: "导入的周报方法",
          inputs: ["日期"],
          steps: ["汇总 {{日期}} 项目进展"],
          checklist: ["确认无敏感信息"],
          needsContext: true,
          needsCapabilities: false,
        },
      }),
      token: EXPORT_TOKEN,
    })),
    export: vi.fn(async (scope, req) => ({
      scope,
      token: req.token,
      status: "exported" as const,
    })),
    import: vi.fn(async () => currentMethods),
  };

  const memoryPort: WorkbenchMemoryPort = {
    read: vi.fn(async () => memorySnapshot),
    update: vi.fn(async () => memorySnapshot),
  };

  return { methodsPort, memoryPort };
}

describe("WorkbenchMethods 本机资料重绑 (AC-P1)", () => {
  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it("仅对最新已保存 method 显示绑定入口，点击前不读 WorkbenchMemoryPort，且过滤无效/暂停/过期/非 Codex 资料并零泄露定位符与内部 ID", async () => {
    const validProject = makeMemoryItem(1, {
      scope: "project",
      text: "项目口径：每周五 18:00 前汇总研发里程碑",
      ruleKey: "周报节奏",
      locator: "/Users/alice/secret-project/AGENTS.md",
      expiresAtMs: Date.now() + 86_400_000,
    });
    const validPersonal = makeMemoryItem(2, {
      scope: "personal",
      text: "个人写作偏好：结论先行并附风险清单",
      ruleKey: null,
      locator: "file:///private/personal/notes.md",
      allowedAgents: ["claude-code", "codex"],
    });
    const pausedItem = makeMemoryItem(3, {
      paused: true,
      text: "已暂停资料不应出现",
    });
    const expiredFlagItem = makeMemoryItem(4, {
      expired: true,
      expiresAtMs: Date.now() - 60_000,
      text: "已过期标记资料不应出现",
    });
    const pastTimestampItem = makeMemoryItem(5, {
      expired: false,
      expiresAtMs: Date.now() - 10_000,
      text: "时间已过资料不应出现",
    });
    const nonCodexItem = makeMemoryItem(6, {
      allowedAgents: ["claude-code"],
      text: "仅限其他软件资料不应出现",
    });
    const nilIdItem = makeMemoryItem(7, {
      id: NIL_UUID,
      text: "空标识资料不应出现",
    });
    const unconfirmedCapture = {
      id: memId(8),
      version: 1,
      text: "未确认待整理捕获不应出现",
      origin: "manual" as const,
      locator: "/Users/alice/capture.md",
      capturedAtMs: 1_760_000_000_000,
      confidence: "unknown" as const,
      reviewDue: false,
    };

    const { methodsPort, memoryPort } = makePorts({
      methods: [makeMultiRevisionMethod(), instructionItem],
      memoryItems: [
        validProject,
        validPersonal,
        pausedItem,
        expiredFlagItem,
        pastTimestampItem,
        nonCodexItem,
        nilIdItem,
        makeMemoryItem(19, {
          proposal: "check",
          text: "单列没有官方依据的优惠。",
          ruleKey: null,
        }),
      ],
      memoryCaptures: [unconfirmedCapture],
    });
    const user = userEvent.setup();

    render(
      <WorkbenchMethods
        scope={SCOPE_A}
        active
        port={methodsPort}
        memoryPort={memoryPort}
        onUse={vi.fn()}
      />,
    );

    // Latest saved method shows entry, without reading memoryPort eagerly
    await screen.findByRole("heading", { name: "多版本方法" });
    expect(screen.getByRole("button", { name: "绑定本机资料" })).toBeVisible();
    expect(memoryPort.read).not.toHaveBeenCalled();

    // Viewing historical revision v1 hides entry
    await user.click(screen.getByRole("button", { name: "查看 v1" }));
    expect(screen.queryByRole("button", { name: "绑定本机资料" })).toBeNull();
    expect(memoryPort.read).not.toHaveBeenCalled();

    // Switching to instruction hides entry
    await user.click(screen.getByRole("button", { name: /个人指令示例/ }));
    expect(screen.queryByRole("button", { name: "绑定本机资料" })).toBeNull();
    expect(memoryPort.read).not.toHaveBeenCalled();

    // Switch back to latest saved method and click entry -> reads memoryPort(scope) once
    await user.click(screen.getByRole("button", { name: /多版本方法/ }));
    await user.click(screen.getByRole("button", { name: "绑定本机资料" }));
    expect(memoryPort.read).toHaveBeenCalledTimes(1);
    expect(memoryPort.read).toHaveBeenCalledWith(SCOPE_A);

    const dialog = await screen.findByRole("dialog", { name: "绑定本机资料" });

    // Eligible project & personal items shown with clear excerpt
    expect(
      within(dialog).getByText(/项目口径：每周五 18:00 前汇总研发里程碑/),
    ).toBeVisible();
    expect(
      within(dialog).getByText(/个人写作偏好：结论先行并附风险清单/),
    ).toBeVisible();

    // Ineligible items & captures strictly excluded
    expect(within(dialog).queryByText(/已暂停资料不应出现/)).toBeNull();
    expect(within(dialog).queryByText(/已过期标记资料不应出现/)).toBeNull();
    expect(within(dialog).queryByText(/时间已过资料不应出现/)).toBeNull();
    expect(within(dialog).queryByText(/仅限其他软件资料不应出现/)).toBeNull();
    expect(within(dialog).queryByText(/空标识资料不应出现/)).toBeNull();
    expect(within(dialog).queryByText(/未确认待整理捕获不应出现/)).toBeNull();
    expect(within(dialog).queryByText("单列没有官方依据的优惠。")).toBeNull();

    // Zero leakage of locators or internal UUIDs anywhere in dialog HTML
    const html = dialog.innerHTML;
    expect(html).not.toContain("/Users/alice/secret-project/AGENTS.md");
    expect(html).not.toContain("file:///private/personal/notes.md");
    expect(html).not.toContain(validProject.id);
    expect(html).not.toContain(validPersonal.id);
    expect(html).not.toContain(METHOD_MULTI_ID);
    expect(html).not.toContain(SCOPE_A);

    // No silent pre-checking even though method v2 already has contextRefs: [memId(1)]
    const checkboxes = within(dialog).getAllByRole("checkbox");
    expect(checkboxes).toHaveLength(2);
    for (const checkbox of checkboxes) {
      expect(checkbox).not.toBeChecked();
    }
    expect(
      within(dialog).getByRole("button", { name: "保存绑定为新版本" }),
    ).toBeDisabled();

    // Explicit disclosures required by AC-P1
    expect(
      within(dialog).getByText(
        /确认后会追加保存为新版本 v3，不会修改已有版本或旧任务/,
      ),
    ).toBeVisible();
    expect(within(dialog).getByText(/工作台核对/)).toBeVisible();
    expect(within(dialog).getByText(/不会恢复.*工具权限/)).toBeVisible();
  });

  it("限制单次选择 1–8 条，通过 bindContext 保存新版本；若返回 requiresRebind=false 可正式预览，若仍为 true 则保留试算限制并提示工具是否已获授权", async () => {
    const nineItems = Array.from({ length: 9 }, (_, i) =>
      makeMemoryItem(i + 1),
    );
    const { methodsPort, memoryPort } = makePorts({
      methods: [makeImportedMethod()],
      memoryItems: nineItems,
      keepRequiresRebindAfterBind: true,
    });
    const onUse = vi.fn();
    const user = userEvent.setup();

    render(
      <WorkbenchMethods
        scope={SCOPE_A}
        active
        port={methodsPort}
        memoryPort={memoryPort}
        onUse={onUse}
      />,
    );

    await screen.findByRole("heading", { name: "导入的周报方法" });
    expect(screen.getByRole("button", { name: "正式预览" })).toBeDisabled();

    await user.click(screen.getByRole("button", { name: "绑定本机资料" }));
    const dialog = await screen.findByRole("dialog", { name: "绑定本机资料" });
    const checkboxes = within(dialog).getAllByRole("checkbox");
    expect(checkboxes).toHaveLength(9);

    // Select 8 items -> 9th becomes disabled, checked items remain toggleable
    for (let i = 0; i < 8; i += 1) {
      await user.click(checkboxes[i]!);
    }
    expect(checkboxes[8]!).toBeDisabled();
    expect(checkboxes[0]!).toBeEnabled();
    expect(within(dialog).getByText(/最多.*8 条/)).toBeVisible();

    // Uncheck 7 items so 1 remains selected, then submit bindContext
    for (let i = 1; i < 8; i += 1) {
      await user.click(checkboxes[i]!);
    }
    expect(checkboxes[8]!).toBeEnabled();

    await user.click(
      within(dialog).getByRole("button", { name: "保存绑定为新版本" }),
    );

    expect(methodsPort.update).toHaveBeenCalledTimes(1);
    expect(methodsPort.update).toHaveBeenCalledWith(SCOPE_A, {
      op: "bindContext",
      id: METHOD_REBIND_ID,
      expectedRevision: 1,
      bindings: [{ id: memId(1), version: 1 }],
    });
    expect(memoryPort.update).not.toHaveBeenCalled();
    expect(onUse).not.toHaveBeenCalled();

    // Dialog closes and advances to v2, but since requiresRebind is STILL true:
    // formal preview stays disabled, sample preview works, and notice warns about ungranted capabilities
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(screen.getAllByText(/工具是否已获授权/).length).toBeGreaterThan(0);
    const warning = await screen.findByText(/已保存为新版本 v2/);
    await waitFor(() => expect(warning.closest("[tabindex]")).toHaveFocus());
    expect(warning).toHaveTextContent(/核对.*资料/);
    expect(screen.getByRole("button", { name: "正式预览" })).toBeDisabled();
    // Historical v1 remains preserved in history list
    expect(screen.getByRole("button", { name: "查看 v1" })).toBeVisible();
    // No capability editing UI exposed
    expect(screen.queryByText(/capabilityLockRefs/i)).toBeNull();
    expect(
      screen.queryByRole("button", { name: /绑定能力|编辑权限/ }),
    ).toBeNull();

    const reopen = screen.getByRole("button", { name: "绑定本机资料" });
    await user.click(reopen);
    const again = await screen.findByRole("dialog", { name: "绑定本机资料" });
    await waitFor(() =>
      expect(within(again).getByRole("button", { name: "取消" })).toHaveFocus(),
    );
    await user.keyboard("{Escape}");
    await waitFor(() => expect(reopen).toHaveFocus());
    expect(methodsPort.update).toHaveBeenCalledTimes(1);
  });

  it("拦截与所选不一致或跨项目的绑定返回结果，不产生临时成功并锁定写入直到核对", async () => {
    const { methodsPort, memoryPort } = makePorts({
      methods: [makeImportedMethod()],
      memoryItems: [makeMemoryItem(1), makeMemoryItem(2)],
    });
    vi.mocked(methodsPort.update).mockResolvedValueOnce({
      scope: SCOPE_A,
      items: [
        {
          id: METHOD_REBIND_ID,
          currentRevision: 2,
          revisions: [
            ...makeImportedMethod().revisions,
            {
              revision: 2,
              parentRevision: 1,
              restoredFrom: null,
              createdAtMs: 1_760_000_020_000,
              content: {
                kind: "method",
                title: "导入的周报方法",
                inputs: ["日期"],
                steps: ["汇总 {{日期}} 项目进展"],
                checklist: ["确认无敏感信息"],
                // Mismatched ref: user picked memId(1), response returned memId(2)
                contextRefs: [memId(2)],
                capabilityLockRefs: [],
              },
              requiresRebind: false,
              verified: false,
              completedRuns: 0,
            },
          ],
        },
      ],
      reuse: {
        eligibleUsers: 0,
        reusedUsers: 0,
        rate: null,
        pauseTemplateExpansion: true,
      },
    });
    const user = userEvent.setup();

    render(
      <WorkbenchMethods
        scope={SCOPE_A}
        active
        port={methodsPort}
        memoryPort={memoryPort}
        onUse={vi.fn()}
      />,
    );

    await screen.findByRole("heading", { name: "导入的周报方法" });
    await user.click(screen.getByRole("button", { name: "绑定本机资料" }));
    const dialog = await screen.findByRole("dialog", { name: "绑定本机资料" });
    const checkboxes = within(dialog).getAllByRole("checkbox");
    await user.click(checkboxes[0]!);
    await user.click(
      within(dialog).getByRole("button", { name: "保存绑定为新版本" }),
    );

    // Must reject mismatched receipt, keep v1, and require recheck
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    const pending = await screen.findByText(/返回的数据不完整/);
    expect(pending).toBeVisible();
    await waitFor(() => expect(pending.closest("[tabindex]")).toHaveFocus());
    expect(
      screen.getByRole("button", { name: "重新核对本机内容" }),
    ).toBeVisible();
    expect(screen.getByRole("button", { name: "绑定本机资料" })).toBeDisabled();
    expect(screen.queryByRole("button", { name: "查看 v1" })).toBeNull();
  });

  it("处理所选资料提交前过期、后端返回 expired/stale/失败，且不污染状态或泄漏原始错误", async () => {
    const openedAt = Date.now();
    const clock = vi.spyOn(Date, "now").mockReturnValue(openedAt);
    const soonExpiring = makeMemoryItem(1, {
      expiresAtMs: openedAt + 50,
      expired: false,
    });
    const durable = makeMemoryItem(2);
    const { methodsPort, memoryPort } = makePorts({
      methods: [makeImportedMethod()],
      memoryItems: [soonExpiring, durable],
    });
    const user = userEvent.setup();

    render(
      <WorkbenchMethods
        scope={SCOPE_A}
        active
        port={methodsPort}
        memoryPort={memoryPort}
        onUse={vi.fn()}
      />,
    );

    await screen.findByRole("heading", { name: "导入的周报方法" });
    await user.click(screen.getByRole("button", { name: "绑定本机资料" }));
    const dialog = await screen.findByRole("dialog", { name: "绑定本机资料" });
    const checkboxes = within(dialog).getAllByRole("checkbox");
    await user.click(checkboxes[0]!);

    // Expire only after the user actually selected the item, even on slow hosts.
    expect(checkboxes[0]).toBeChecked();
    clock.mockReturnValue(openedAt + 80);
    await user.click(
      within(dialog).getByRole("button", { name: "保存绑定为新版本" }),
    );

    // Blocked locally without calling update
    expect(methodsPort.update).not.toHaveBeenCalled();
    expect(within(dialog).getByRole("alert")).toHaveTextContent(
      /部分所选本机资料已过期，本次未保存/,
    );

    // Now pick durable item and simulate backend rejecting with "expired", then raw Error
    const remainingBoxes = within(dialog).getAllByRole("checkbox");
    await user.click(remainingBoxes[0]!);
    vi.mocked(methodsPort.update).mockRejectedValueOnce("expired");
    await user.click(
      within(dialog).getByRole("button", { name: "保存绑定为新版本" }),
    );
    expect(methodsPort.update).toHaveBeenCalledTimes(1);
    expect(within(dialog).getByRole("alert")).toHaveTextContent(
      /所选本机资料已过期，本次未保存/,
    );

    vi.mocked(methodsPort.update).mockRejectedValueOnce(
      new Error("RUST_RAW_ERR /Users/secret/db.sqlite"),
    );
    await user.click(
      within(dialog).getByRole("button", { name: "保存绑定为新版本" }),
    );

    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(screen.queryByText(/RUST_RAW_ERR|\/Users\/secret/)).toBeNull();
    expect(
      screen.getByRole("button", { name: "重新核对本机内容" }),
    ).toBeVisible();
  });

  it("跨项目切换或取消弹窗时忽略迟到的资料读取与提交响应，且拦截跨项目资料快照", async () => {
    const slowMemoryRead = deferred<WorkbenchMemorySnapshot>();
    const { methodsPort, memoryPort } = makePorts({
      methods: [makeImportedMethod()],
    });
    vi.mocked(methodsPort.read).mockImplementation(async (scope) =>
      makeMethodsSnapshot(scope, [
        {
          ...makeImportedMethod(),
          revisions: [
            {
              ...makeImportedMethod().revisions[0]!,
              content: {
                kind: "method",
                title: scope === SCOPE_A ? "项目甲方法" : "项目乙方法",
                inputs: ["日期"],
                steps: ["执行 {{日期}}"],
                checklist: ["检查"],
                contextRefs: [],
                capabilityLockRefs: [],
              },
            },
          ],
        },
      ]),
    );
    vi.mocked(memoryPort.read)
      .mockImplementationOnce(() => slowMemoryRead.promise)
      .mockResolvedValueOnce(
        // Wrong scope returned for SCOPE_B
        makeMemorySnapshot(SCOPE_A, [makeMemoryItem(9)]),
      );

    const user = userEvent.setup();
    const { rerender } = render(
      <WorkbenchMethods
        scope={SCOPE_A}
        active
        port={methodsPort}
        memoryPort={memoryPort}
        onUse={vi.fn()}
      />,
    );

    await screen.findByRole("heading", { name: "项目甲方法" });
    await user.click(screen.getByRole("button", { name: "绑定本机资料" }));
    expect(
      await screen.findByRole("dialog", { name: "绑定本机资料" }),
    ).toBeVisible();

    // Switch scope to SCOPE_B while SCOPE_A memory read is still pending
    rerender(
      <WorkbenchMethods
        scope={SCOPE_B}
        active
        port={methodsPort}
        memoryPort={memoryPort}
        onUse={vi.fn()}
      />,
    );

    await screen.findByRole("heading", { name: "项目乙方法" });
    expect(screen.queryByRole("dialog")).toBeNull();

    // Resolve late SCOPE_A memory snapshot -> must NOT reopen dialog or pollute SCOPE_B
    await act(async () => {
      slowMemoryRead.resolve(
        makeMemorySnapshot(SCOPE_A, [
          makeMemoryItem(1, { text: "甲项目机密资料" }),
        ]),
      );
      await Promise.resolve();
    });
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(screen.queryByText(/甲项目机密资料/)).toBeNull();

    // In SCOPE_B, clicking bind triggers second read which returns wrong scope SCOPE_A -> must be rejected
    await user.click(screen.getByRole("button", { name: "绑定本机资料" }));
    const dialogB = await screen.findByRole("dialog", { name: "绑定本机资料" });
    expect(within(dialogB).queryByText(/本机有效资料条目 9/)).toBeNull();
    expect(within(dialogB).getByRole("alert")).toHaveTextContent(
      /不匹配|不完整/,
    );
  });

  it("支持键盘焦点归位（Cancel 优先焦点 + Escape 回到触发按钮并滚入视图）以及矮窗安全结构", async () => {
    const manyItems = Array.from({ length: 12 }, (_, i) =>
      makeMemoryItem(i + 1),
    );
    const { methodsPort, memoryPort } = makePorts({
      methods: [makeImportedMethod()],
      memoryItems: manyItems,
    });
    const user = userEvent.setup();

    render(
      <MethodsDialog
        scope={SCOPE_A}
        port={methodsPort}
        memoryPort={memoryPort}
        draft="已有工作台草稿"
        disabled={false}
        onApply={vi.fn()}
      />,
    );

    await user.click(screen.getByRole("button", { name: "工作方法与指令" }));
    const bindTrigger = await screen.findByRole("button", {
      name: "绑定本机资料",
    });
    await user.click(bindTrigger);

    const bindDialog = await screen.findByRole("dialog", {
      name: "绑定本机资料",
    });
    const cancelBtn = within(bindDialog).getByRole("button", { name: "取消" });
    await waitFor(() => expect(cancelBtn).toHaveFocus());

    // Short-window safe structure: list lives inside scrollable .fy-control-dialog-content,
    // while action footer sits in pinned .fy-control-dialog-actions outside scroll area.
    const scrollBody = bindDialog.querySelector(".fy-control-dialog-content");
    const actionFooter = bindDialog.querySelector(".fy-control-dialog-actions");
    expect(scrollBody).not.toBeNull();
    expect(actionFooter).not.toBeNull();
    expect(scrollBody!.contains(actionFooter)).toBe(false);
    expect(actionFooter!.contains(cancelBtn)).toBe(true);
    expect(
      actionFooter!.contains(
        within(bindDialog).getByRole("button", { name: "保存绑定为新版本" }),
      ),
    ).toBe(true);

    // Keyboard toggle checkbox works and Escape closes bind dialog restoring focus to trigger
    const firstCheckbox = within(bindDialog).getAllByRole("checkbox")[0]!;
    firstCheckbox.focus();
    await user.keyboard(" ");
    expect(firstCheckbox).toBeChecked();

    const reveal = vi.fn();
    bindTrigger.scrollIntoView = reveal;
    await user.keyboard("{Escape}");

    await waitFor(() =>
      expect(screen.queryByRole("dialog", { name: "绑定本机资料" })).toBeNull(),
    );
    await waitFor(() => expect(bindTrigger).toHaveFocus());
    expect(reveal).toHaveBeenCalled();
    expect(methodsPort.update).not.toHaveBeenCalled();
  });

  it("重复点击保存绑定只提交一次，且有未保存编辑草稿时不触发绑定覆盖", async () => {
    const pendingBind = deferred<WorkbenchMethodsSnapshot>();
    const { methodsPort, memoryPort } = makePorts({
      methods: [makeImportedMethod()],
      memoryItems: [makeMemoryItem(1)],
    });
    vi.mocked(methodsPort.update).mockImplementationOnce(
      () => pendingBind.promise,
    );
    const user = userEvent.setup();

    render(
      <WorkbenchMethods
        scope={SCOPE_A}
        active
        port={methodsPort}
        memoryPort={memoryPort}
        onUse={vi.fn()}
      />,
    );

    await screen.findByRole("heading", { name: "导入的周报方法" });
    await user.click(screen.getByRole("button", { name: "绑定本机资料" }));
    const dialog = await screen.findByRole("dialog", { name: "绑定本机资料" });
    await user.click(within(dialog).getAllByRole("checkbox")[0]!);

    const submitBtn = within(dialog).getByRole("button", {
      name: "保存绑定为新版本",
    });
    fireEvent.click(submitBtn);
    fireEvent.click(submitBtn);
    expect(methodsPort.update).toHaveBeenCalledTimes(1);

    await act(async () => {
      pendingBind.resolve({
        scope: SCOPE_A,
        items: [
          {
            id: METHOD_REBIND_ID,
            currentRevision: 2,
            revisions: [
              ...makeImportedMethod().revisions,
              {
                revision: 2,
                parentRevision: 1,
                restoredFrom: null,
                createdAtMs: 1_760_000_020_000,
                content: {
                  kind: "method",
                  title: "导入的周报方法",
                  inputs: ["日期"],
                  steps: ["汇总 {{日期}} 项目进展"],
                  checklist: ["确认无敏感信息"],
                  contextRefs: [memId(1)],
                  capabilityLockRefs: [],
                },
                requiresRebind: false,
                verified: false,
                completedRuns: 0,
              },
            ],
          },
        ],
        reuse: {
          eligibleUsers: 0,
          reusedUsers: 0,
          rate: null,
          pauseTemplateExpansion: true,
        },
      });
      await Promise.resolve();
    });

    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    // Now formal preview is enabled because authoritative requiresRebind became false
    expect(screen.getByRole("button", { name: "正式预览" })).toBeEnabled();

    // Entering editor hides bind button so unsaved draft cannot be overwritten
    await user.click(screen.getByRole("button", { name: "编辑为新版本" }));
    const titleInput = screen.getByLabelText("标题");
    await user.type(titleInput, "未保存草稿");
    expect(screen.queryByRole("button", { name: "绑定本机资料" })).toBeNull();
    expect(titleInput).toHaveValue("导入的周报方法未保存草稿");
  });

  it("资料读取失败不泄漏原始错误并支持重新读取，读取中取消弹窗不因迟到响应重新打开", async () => {
    const slowRead = deferred<WorkbenchMemorySnapshot>();
    const { methodsPort, memoryPort } = makePorts({
      methods: [makeImportedMethod()],
      memoryItems: [],
    });
    vi.mocked(memoryPort.read)
      .mockImplementationOnce(() => slowRead.promise)
      .mockRejectedValueOnce(new Error("SQLITE_CANTOPEN /Users/secret/mem.db"))
      .mockResolvedValueOnce(makeMemorySnapshot(SCOPE_A, []));

    const user = userEvent.setup();
    render(
      <WorkbenchMethods
        scope={SCOPE_A}
        active
        port={methodsPort}
        memoryPort={memoryPort}
        onUse={vi.fn()}
      />,
    );

    await screen.findByRole("heading", { name: "导入的周报方法" });

    // Open then cancel while read is still in flight
    await user.click(screen.getByRole("button", { name: "绑定本机资料" }));
    const loadingDialog = await screen.findByRole("dialog", {
      name: "绑定本机资料",
    });
    await user.click(
      within(loadingDialog).getByRole("button", { name: "取消" }),
    );
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

    // Late resolution after cancel must not reopen dialog
    await act(async () => {
      slowRead.resolve(makeMemorySnapshot(SCOPE_A, [makeMemoryItem(1)]));
      await Promise.resolve();
    });
    expect(screen.queryByRole("dialog")).toBeNull();

    // Reopen -> read fails with raw error -> sanitized message shown, then reload shows empty state
    await user.click(screen.getByRole("button", { name: "绑定本机资料" }));
    const errorDialog = await screen.findByRole("dialog", {
      name: "绑定本机资料",
    });
    const alert = await within(errorDialog).findByRole("alert");
    expect(alert).toHaveTextContent(/暂时无法读取本机资料/);
    expect(alert).not.toHaveTextContent("SQLITE_CANTOPEN");
    expect(alert).not.toHaveTextContent("/Users/secret/mem.db");

    await user.click(
      within(errorDialog).getByRole("button", { name: "重新读取资料" }),
    );
    expect(
      await within(errorDialog).findByText("暂无可绑定的本机资料"),
    ).toBeVisible();
    expect(
      within(errorDialog).getByRole("button", { name: "保存绑定为新版本" }),
    ).toBeDisabled();
  });
});
