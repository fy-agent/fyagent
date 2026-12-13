import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import { WorkbenchMethods } from "@/pages/agents/methods";
import { MethodsDialog } from "@/pages/agents/methods/MethodsDialog";
import {
  WORKBENCH_METHOD_PACKAGE_FORMAT,
  type MethodContent,
  type WorkbenchMethodChange,
  type WorkbenchMethodItem,
  type WorkbenchMethodsPort,
  type WorkbenchMethodsSnapshot,
} from "@/shared/features/workbench-methods";

const SCOPE_A = "a1111111-1111-4111-8111-11111111111a";
const SCOPE_B = "b2222222-2222-4222-8222-22222222222b";
const METHOD_A = "c3333333-3333-4333-8333-33333333333c";
const METHOD_B = "d4444444-4444-4444-8444-44444444444d";
const REQ_A = "a1111111-1111-4111-8111-11111111111e";
const REQ_B = "b2222222-2222-4222-8222-22222222222f";
const RUN_TOKEN = "e5555555-5555-4555-8555-55555555555e";
const EXPORT_TOKEN = "f6666666-6666-4666-8666-66666666666f";
const REF_ID = "99999999-9999-4999-8999-999999999999";
const NIL_UUID = "00000000-0000-0000-0000-000000000000";

function makeMethodItem(id: string, title: string): WorkbenchMethodItem {
  return {
    id,
    currentRevision: 1,
    revisions: [
      {
        revision: 1,
        parentRevision: null,
        restoredFrom: null,
        createdAtMs: 1_760_000_000_000,
        content: {
          kind: "method",
          title,
          inputs: ["日期"],
          steps: ["汇总 {{日期}} 进展"],
          checklist: ["核对关键指标"],
          contextRefs: [],
          capabilityLockRefs: [],
        },
        requiresRebind: false,
        verified: false,
        completedRuns: 0,
      },
    ],
  };
}

function makeSnapshot(
  scope: string,
  items: WorkbenchMethodItem[] = [makeMethodItem(METHOD_A, "既有周报方法")],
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

function makeDraftContent(
  overrides: Partial<MethodContent> = {},
): MethodContent {
  return {
    kind: "method",
    title: "复盘 {{日期}} 项目交付",
    inputs: ["日期", "项目名"],
    steps: ["梳理 {{日期}} {{项目名}} 已完成事项", "归纳阻塞项与下步计划"],
    checklist: ["核对所有数据口径", "确认不含内部敏感信息"],
    contextRefs: [],
    capabilityLockRefs: [],
    ...overrides,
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

function makePort(options?: {
  initial?: WorkbenchMethodsSnapshot;
  withDraftFromResult?: boolean;
  draftContent?: MethodContent;
}) {
  let current = options?.initial ?? makeSnapshot(SCOPE_A);
  const draftFromResult = vi.fn<
    (scope: string, requestId: string) => Promise<MethodContent>
  >(async () => options?.draftContent ?? makeDraftContent());

  const port: WorkbenchMethodsPort = {
    read: vi.fn(async (scope) =>
      scope === current.scope
        ? current
        : makeSnapshot(scope, [makeMethodItem(METHOD_B, "项目乙方法")]),
    ),
    update: vi.fn(async (scope, change: WorkbenchMethodChange) => {
      if (change.op !== "save") return current;
      const created: WorkbenchMethodItem = {
        id: change.id,
        currentRevision: 1,
        revisions: [
          {
            revision: 1,
            parentRevision: null,
            restoredFrom: null,
            createdAtMs: 1_760_000_050_000,
            content: change.content,
            requiresRebind: false,
            verified: false,
            completedRuns: 0,
          },
        ],
      };
      current = {
        ...current,
        scope,
        items: [...current.items, created],
      };
      return current;
    }),
    preview: vi.fn(async (scope, req) => ({
      scope,
      id: req.id,
      revision: req.revision,
      text: "预览文本",
      sample: req.sample,
      requiresRebind: false,
      runToken: req.sample ? null : RUN_TOKEN,
    })),
    previewExport: vi.fn(async (scope, req) => ({
      scope,
      id: req.id,
      revision: req.revision,
      content: JSON.stringify({
        format: WORKBENCH_METHOD_PACKAGE_FORMAT,
        content: {
          kind: "method",
          title: "既有周报方法",
          inputs: ["日期"],
          steps: ["汇总 {{日期}} 进展"],
          checklist: ["核对关键指标"],
          needsContext: false,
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
    import: vi.fn(async () => null),
    ...(options?.withDraftFromResult === false ? {} : { draftFromResult }),
  };

  return { port, draftFromResult };
}

describe("WorkbenchMethods 从刚确认的成果起草", () => {
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it("仅在合法 requestId 且端口提供 draftFromResult 时显示顶栏按钮，且点开前绝不提前调用", async () => {
    const { port: legacyPort } = makePort({ withDraftFromResult: false });
    const { rerender } = render(
      <WorkbenchMethods
        scope={SCOPE_A}
        active
        port={legacyPort}
        draftSourceRequestId={REQ_A}
        onUse={vi.fn()}
      />,
    );
    await screen.findByRole("heading", { name: "既有周报方法" });
    expect(
      screen.queryByRole("button", { name: "从刚确认的成果起草" }),
    ).toBeNull();

    const { port, draftFromResult } = makePort();
    for (const badId of [
      undefined,
      null,
      "",
      NIL_UUID,
      REQ_A.toUpperCase(),
      "not-a-uuid",
    ]) {
      rerender(
        <WorkbenchMethods
          scope={SCOPE_A}
          active
          port={port}
          draftSourceRequestId={badId}
          onUse={vi.fn()}
        />,
      );
      await screen.findByRole("heading", { name: "既有周报方法" });
      expect(
        screen.queryByRole("button", { name: "从刚确认的成果起草" }),
      ).toBeNull();
    }

    rerender(
      <WorkbenchMethods
        scope={SCOPE_A}
        active
        port={port}
        draftSourceRequestId={REQ_A}
        onUse={vi.fn()}
      />,
    );
    expect(
      await screen.findByRole("button", { name: "从刚确认的成果起草" }),
    ).toBeEnabled();
    expect(draftFromResult).not.toHaveBeenCalled();
    expect(port.update).not.toHaveBeenCalled();
  });

  it("空方法库下点击起草仅发原生预览，进入新建方法编辑态、展示无原始资料/授权/历史提示，审核后显式保存为新条目", async () => {
    const { port, draftFromResult } = makePort({
      initial: makeSnapshot(SCOPE_A, []),
    });
    const onDirtyChange = vi.fn();
    const user = userEvent.setup();

    render(
      <WorkbenchMethods
        scope={SCOPE_A}
        active
        port={port}
        draftSourceRequestId={REQ_A}
        onUse={vi.fn()}
        onDirtyChange={onDirtyChange}
      />,
    );

    const draftBtn = await screen.findByRole("button", {
      name: "从刚确认的成果起草",
    });
    expect(draftFromResult).not.toHaveBeenCalled();

    await user.click(draftBtn);

    expect(draftFromResult).toHaveBeenCalledTimes(1);
    expect(draftFromResult).toHaveBeenCalledWith(SCOPE_A, REQ_A);
    expect(port.update).not.toHaveBeenCalled();

    const titleInput = await screen.findByLabelText("标题");
    expect(titleInput).toHaveValue("复盘 {{日期}} 项目交付");
    expect(titleInput).toHaveFocus();
    expect(screen.getByLabelText("步骤 1")).toHaveValue(
      "梳理 {{日期}} {{项目名}} 已完成事项",
    );
    expect(screen.getByLabelText("检查项 1")).toHaveValue("核对所有数据口径");
    expect(screen.getByText(/不会带入原始资料、授权或历史/)).toBeVisible();
    expect(screen.getByText(/核对.*步骤.*变量/)).toBeVisible();
    expect(onDirtyChange).toHaveBeenLastCalledWith(true);

    // Topbar create/draft/import actions locked while reviewing unsaved draft
    expect(draftBtn).toBeDisabled();
    expect(screen.getByRole("button", { name: "新建工作方法" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "导入分享包" })).toBeDisabled();

    // User edits before explicit save -> still zero update calls
    await user.type(screen.getByLabelText("检查项 2"), "并附结论");
    expect(port.update).not.toHaveBeenCalled();

    await user.click(screen.getByRole("button", { name: "保存新版本" }));

    expect(port.update).toHaveBeenCalledTimes(1);
    const [saveScope, change] = vi.mocked(port.update).mock.calls[0]!;
    expect(saveScope).toBe(SCOPE_A);
    expect(change).toMatchObject({
      op: "save",
      expectedRevision: 0,
      content: {
        kind: "method",
        title: "复盘 {{日期}} 项目交付",
        inputs: ["日期", "项目名"],
        steps: ["梳理 {{日期}} {{项目名}} 已完成事项", "归纳阻塞项与下步计划"],
        checklist: ["核对所有数据口径", "确认不含内部敏感信息并附结论"],
        contextRefs: [],
        capabilityLockRefs: [],
      },
    });
    expect(
      await screen.findByRole("heading", { name: "复盘 {{日期}} 项目交付" }),
    ).toBeVisible();
    expect(document.activeElement).toHaveTextContent(/^已保存为 v1。$/);
    expect(onDirtyChange).toHaveBeenLastCalledWith(false);
  });

  it("支持键盘触发起草，取消编辑不调用 update 并返焦至起草按钮（来源消失时回退到新建按钮）", async () => {
    vi.stubGlobal("PointerEvent", MouseEvent);
    const { port, draftFromResult } = makePort();
    const onDirtyChange = vi.fn();
    const user = userEvent.setup();

    const { rerender } = render(
      <WorkbenchMethods
        scope={SCOPE_A}
        active
        port={port}
        draftSourceRequestId={REQ_A}
        onUse={vi.fn()}
        onDirtyChange={onDirtyChange}
      />,
    );

    await screen.findByRole("heading", { name: "既有周报方法" });
    const triggerBtn = screen.getByRole("button", {
      name: "从刚确认的成果起草",
    });
    const scrollSpy = vi.fn();
    triggerBtn.scrollIntoView = scrollSpy;

    triggerBtn.focus();
    await user.keyboard("{Enter}");

    expect(await screen.findByLabelText("标题")).toHaveValue(
      "复盘 {{日期}} 项目交付",
    );
    expect(draftFromResult).toHaveBeenCalledTimes(1);

    await user.click(screen.getByRole("button", { name: "取消编辑" }));

    expect(port.update).not.toHaveBeenCalled();
    expect(onDirtyChange).toHaveBeenLastCalledWith(false);
    await waitFor(() => expect(triggerBtn).toHaveFocus());
    expect(scrollSpy).toHaveBeenCalled();

    // Open again, then remove source while editing -> cancel keeps draft clean and focuses fallback button
    await user.click(triggerBtn);
    await screen.findByLabelText("标题");

    rerender(
      <WorkbenchMethods
        scope={SCOPE_A}
        active
        port={port}
        draftSourceRequestId={null}
        onUse={vi.fn()}
        onDirtyChange={onDirtyChange}
      />,
    );
    // Existing unsaved draft must remain intact when draft source disappears
    expect(screen.getByLabelText("标题")).toHaveValue("复盘 {{日期}} 项目交付");

    await user.click(screen.getByRole("button", { name: "取消编辑" }));
    const newMethodBtn = screen.getByRole("button", { name: "新建工作方法" });
    await waitFor(() => expect(newMethodBtn).toHaveFocus());
    expect(port.update).not.toHaveBeenCalled();
  });

  it("MethodsDialog 关闭未保存的成果起草会弹放弃确认，放弃后不写入 update", async () => {
    const { port } = makePort();
    const user = userEvent.setup();

    render(
      <MethodsDialog
        scope={SCOPE_A}
        port={port}
        draftSourceRequestId={REQ_A}
        draft="已有工作台正文"
        disabled={false}
        onApply={vi.fn()}
      />,
    );

    // Before opening dialog, neither read nor draftFromResult is called
    expect(port.read).not.toHaveBeenCalled();
    expect(port.draftFromResult).not.toHaveBeenCalled();

    await user.click(screen.getByRole("button", { name: "工作方法与指令" }));
    const draftBtn = await screen.findByRole("button", {
      name: "从刚确认的成果起草",
    });
    expect(port.draftFromResult).not.toHaveBeenCalled();

    await user.click(draftBtn);
    expect(await screen.findByLabelText("标题")).toHaveValue(
      "复盘 {{日期}} 项目交付",
    );

    const title = screen.getByLabelText("标题");
    await user.type(title, "保留修改");
    await user.keyboard("{Escape}");
    await screen.findByRole("button", { name: "放弃修改" });
    await user.keyboard("{Escape}");
    await waitFor(() => expect(title).toHaveFocus());
    expect(title).toHaveValue("复盘 {{日期}} 项目交付保留修改");
    expect(port.update).not.toHaveBeenCalled();

    await user.keyboard("{Escape}");
    const confirmDiscard = await screen.findByRole("button", {
      name: "放弃修改",
    });
    await user.click(confirmDiscard);

    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );
    expect(port.update).not.toHaveBeenCalled();
  });

  it("并发防护：重复点击只发一次、来源变化/项目切换/关闭的迟到成功或失败均不覆盖也不误报", async () => {
    const pendingA = deferred<MethodContent>();
    const pendingB = deferred<MethodContent>();
    const pendingFail = deferred<MethodContent>();
    const { port, draftFromResult } = makePort();
    draftFromResult
      .mockImplementationOnce(() => pendingA.promise)
      .mockImplementationOnce(() => pendingB.promise)
      .mockImplementationOnce(() => pendingFail.promise);

    const { rerender } = render(
      <WorkbenchMethods
        scope={SCOPE_A}
        active
        port={port}
        draftSourceRequestId={REQ_A}
        onUse={vi.fn()}
      />,
    );

    await screen.findByRole("heading", { name: "既有周报方法" });
    const draftBtn = screen.getByRole("button", { name: "从刚确认的成果起草" });

    // 1) Rapid double-click sends only once
    fireEvent.click(draftBtn);
    fireEvent.click(draftBtn);
    expect(draftFromResult).toHaveBeenCalledTimes(1);
    expect(draftBtn).toBeDisabled();

    // 2) Source changes from REQ_A to REQ_B while REQ_A is in flight -> UI unblocks and late REQ_A is ignored
    rerender(
      <WorkbenchMethods
        scope={SCOPE_A}
        active
        port={port}
        draftSourceRequestId={REQ_B}
        onUse={vi.fn()}
      />,
    );

    expect(
      screen.getByRole("button", { name: "从刚确认的成果起草" }),
    ).toBeEnabled();

    await act(async () => {
      pendingA.resolve(makeDraftContent({ title: "过期成果A草稿" }));
      await Promise.resolve();
    });
    expect(screen.queryByLabelText("标题")).toBeNull();
    expect(screen.queryByRole("alert")).toBeNull();

    // 3) Start REQ_B, then switch project scope SCOPE_A -> SCOPE_B -> late resolve from SCOPE_A ignored
    fireEvent.click(screen.getByRole("button", { name: "从刚确认的成果起草" }));
    expect(draftFromResult).toHaveBeenCalledTimes(2);
    expect(draftFromResult).toHaveBeenLastCalledWith(SCOPE_A, REQ_B);

    rerender(
      <WorkbenchMethods
        scope={SCOPE_B}
        active
        port={port}
        draftSourceRequestId={REQ_B}
        onUse={vi.fn()}
      />,
    );
    expect(
      await screen.findByRole("heading", { name: "项目乙方法" }),
    ).toBeVisible();

    await act(async () => {
      pendingB.resolve(makeDraftContent({ title: "跨项目污染草稿" }));
      await Promise.resolve();
    });
    expect(screen.queryByLabelText("标题")).toBeNull();
    expect(screen.queryByText("跨项目污染草稿")).toBeNull();

    // 4) Start in SCOPE_B, then close (active=false) -> late reject MUST NOT falsely report error
    fireEvent.click(screen.getByRole("button", { name: "从刚确认的成果起草" }));
    expect(draftFromResult).toHaveBeenCalledTimes(3);

    rerender(
      <WorkbenchMethods
        scope={SCOPE_B}
        active={false}
        port={port}
        draftSourceRequestId={REQ_B}
        onUse={vi.fn()}
      />,
    );

    await act(async () => {
      pendingFail.reject("not_found");
      await Promise.resolve();
    });

    rerender(
      <WorkbenchMethods
        scope={SCOPE_B}
        active
        port={port}
        draftSourceRequestId={REQ_B}
        onUse={vi.fn()}
      />,
    );
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.queryByText(/未找到刚确认的任务记录/)).toBeNull();
  });

  it("已有未保存修改时禁用并阻断起草，不会覆盖正在编辑的内容", async () => {
    const { port, draftFromResult } = makePort();
    const user = userEvent.setup();

    render(
      <WorkbenchMethods
        scope={SCOPE_A}
        active
        port={port}
        draftSourceRequestId={REQ_A}
        onUse={vi.fn()}
      />,
    );

    await screen.findByRole("heading", { name: "既有周报方法" });
    await user.click(screen.getByRole("button", { name: "编辑为新版本" }));
    const titleInput = screen.getByLabelText("标题");
    await user.clear(titleInput);
    await user.type(titleInput, "手工未保存修改");

    const draftBtn = screen.getByRole("button", { name: "从刚确认的成果起草" });
    expect(draftBtn).toBeDisabled();
    fireEvent.click(draftBtn);

    expect(draftFromResult).not.toHaveBeenCalled();
    expect(screen.getByLabelText("标题")).toHaveValue("手工未保存修改");
  });

  it("超时后结束忙碌并提示重试，迟到响应不覆盖也不置为 unverified，之后可重试", async () => {
    vi.useFakeTimers();
    const slowDraft = deferred<MethodContent>();
    const { port, draftFromResult } = makePort();
    draftFromResult
      .mockImplementationOnce(() => slowDraft.promise)
      .mockResolvedValueOnce(makeDraftContent({ title: "重试成功的新草稿" }));

    render(
      <WorkbenchMethods
        scope={SCOPE_A}
        active
        port={port}
        draftSourceRequestId={REQ_A}
        onUse={vi.fn()}
      />,
    );

    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(screen.getByRole("heading", { name: "既有周报方法" })).toBeVisible();

    const draftBtn = screen.getByRole("button", { name: "从刚确认的成果起草" });
    fireEvent.click(draftBtn);
    expect(draftBtn).toBeDisabled();

    await act(async () => {
      vi.advanceTimersByTime(60_000);
    });

    expect(screen.getByText(/等待时间较长/)).toBeVisible();
    expect(draftBtn).toBeEnabled();
    expect(
      screen.queryByRole("button", { name: "重新核对本机内容" }),
    ).toBeNull();

    // Late resolution after timeout MUST NOT open editor or clobber notice
    await act(async () => {
      slowDraft.resolve(makeDraftContent({ title: "超时后迟到草稿" }));
      await Promise.resolve();
    });
    expect(screen.queryByLabelText("标题")).toBeNull();

    // Retry immediately works
    fireEvent.click(draftBtn);
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(screen.getByLabelText("标题")).toHaveValue("重试成功的新草稿");
    expect(port.update).not.toHaveBeenCalled();
  });

  it("拦截恶意/不合法/含敏感词的端口返回值且不透出原始报错或密钥", async () => {
    const rawSecret = "sk-proj-00000000000000000000";
    const { port, draftFromResult } = makePort();
    draftFromResult
      .mockResolvedValueOnce({
        ...makeDraftContent(),
        contextRefs: [REF_ID],
      })
      .mockResolvedValueOnce({
        ...makeDraftContent(),
        title: `泄露 ${rawSecret} {{日期}}`,
      })
      .mockRejectedValueOnce(
        new Error(`RUST_INTERNAL /Users/private/db ${rawSecret}`),
      );
    const user = userEvent.setup();

    render(
      <WorkbenchMethods
        scope={SCOPE_A}
        active
        port={port}
        draftSourceRequestId={REQ_A}
        onUse={vi.fn()}
      />,
    );

    await screen.findByRole("heading", { name: "既有周报方法" });
    const draftBtn = screen.getByRole("button", { name: "从刚确认的成果起草" });

    // 1) Non-empty contextRefs blocked in UI defense-in-depth
    await user.click(draftBtn);
    expect(await screen.findByRole("alert")).toHaveTextContent(
      /不完整或不符合安全要求/,
    );
    expect(document.activeElement).toHaveTextContent(/^返回的方法草稿不完整/);
    expect(screen.queryByLabelText("标题")).toBeNull();

    // 2) Sensitive content blocked without echoing raw secret
    await user.click(draftBtn);
    const sensitiveAlert = await screen.findByRole("alert");
    expect(sensitiveAlert).toHaveTextContent(/疑似敏感信息/);
    expect(sensitiveAlert).not.toHaveTextContent(rawSecret);
    expect(screen.queryByLabelText("标题")).toBeNull();

    // 3) Raw backend error sanitized
    await user.click(draftBtn);
    const errorAlert = await screen.findByRole("alert");
    expect(errorAlert).not.toHaveTextContent("RUST_INTERNAL");
    expect(errorAlert).not.toHaveTextContent("/Users/private/db");
    expect(errorAlert).not.toHaveTextContent(rawSecret);
    expect(port.update).not.toHaveBeenCalled();
  });
});
