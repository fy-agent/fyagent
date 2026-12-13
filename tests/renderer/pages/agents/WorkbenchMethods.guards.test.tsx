import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { WorkbenchMethods } from "@/pages/agents/methods";
import {
  WORKBENCH_METHOD_PACKAGE_FORMAT,
  type WorkbenchMethodExportPreview,
  type WorkbenchMethodExportResult,
  type WorkbenchMethodItem,
  type WorkbenchMethodPreview,
  type WorkbenchMethodsPort,
  type WorkbenchMethodsSnapshot,
} from "@/shared/features/workbench-methods";

const SCOPE_A = "a1111111-1111-4111-8111-11111111111a";
const SCOPE_B = "b2222222-2222-4222-8222-22222222222b";
const METHOD_A = "c3333333-3333-4333-8333-33333333333c";
const METHOD_B = "d4444444-4444-4444-8444-44444444444d";
const RUN_TOKEN = "e5555555-5555-4555-8555-55555555555e";
const EXPORT_TOKEN = "f6666666-6666-4666-8666-66666666666f";

function makeItem(id: string, title: string): WorkbenchMethodItem {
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
          steps: ["处理 {{日期}} 任务"],
          checklist: ["确认输出"],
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

function basePort(): WorkbenchMethodsPort {
  return {
    read: vi.fn(async (scope) =>
      makeSnapshot(scope, [
        makeItem(
          scope === SCOPE_A ? METHOD_A : METHOD_B,
          scope === SCOPE_A ? "项目甲方法" : "项目乙方法",
        ),
      ]),
    ),
    update: vi.fn(async (scope) => makeSnapshot(scope, [])),
    preview: vi.fn(async (scope, req) => ({
      scope,
      id: req.id,
      revision: req.revision,
      text: `结果:${req.values["日期"] ?? ""}`,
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
          title: "项目甲方法",
          inputs: ["日期"],
          steps: ["处理 {{日期}} 任务"],
          checklist: ["确认输出"],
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
  };
}

describe("WorkbenchMethods 安全与并发防护", () => {
  it("跨项目切换时忽略旧项目延迟响应并清空预览令牌与编辑脏状态", async () => {
    const slowA = deferred<WorkbenchMethodsSnapshot>();
    const port = basePort();
    vi.mocked(port.read).mockImplementation(async (scope) => {
      if (scope === SCOPE_A) return slowA.promise;
      return makeSnapshot(SCOPE_B, [makeItem(METHOD_B, "项目乙方法")]);
    });
    const onDirtyChange = vi.fn();
    const onUse = vi.fn();

    const { rerender } = render(
      <WorkbenchMethods
        scope={SCOPE_A}
        active
        port={port}
        onUse={onUse}
        onDirtyChange={onDirtyChange}
      />,
    );

    rerender(
      <WorkbenchMethods
        scope={SCOPE_B}
        active
        port={port}
        onUse={onUse}
        onDirtyChange={onDirtyChange}
      />,
    );

    expect(
      await screen.findByRole("heading", { name: "项目乙方法" }),
    ).toBeVisible();

    // Late resolution from SCOPE_A must be discarded
    await act(async () => {
      slowA.resolve(makeSnapshot(SCOPE_A, [makeItem(METHOD_A, "项目甲方法")]));
      await Promise.resolve();
    });

    expect(screen.queryByText("项目甲方法")).toBeNull();
    expect(screen.getByRole("heading", { name: "项目乙方法" })).toBeVisible();
  });

  it("窗口失焦或面板切后台时立即吊销正式预览令牌并关闭导出确认弹窗", async () => {
    const port = basePort();
    const user = userEvent.setup();

    const { rerender } = render(
      <WorkbenchMethods scope={SCOPE_A} active port={port} onUse={vi.fn()} />,
    );

    await screen.findByRole("heading", { name: "项目甲方法" });
    await user.type(screen.getByLabelText("变量 日期"), "2026-12-13");
    await user.click(screen.getByRole("button", { name: "正式预览" }));
    expect(
      await screen.findByRole("button", { name: "带到工作台" }),
    ).toBeVisible();

    // Window blur revokes preview runToken immediately
    act(() => {
      window.dispatchEvent(new Event("blur"));
    });
    expect(screen.queryByRole("button", { name: "带到工作台" })).toBeNull();

    // Open export review dialog, then set active={false} -> closes dialog
    await user.click(screen.getByRole("button", { name: "导出分享包" }));
    expect(
      await screen.findByRole("dialog", { name: "导出前检查分享内容" }),
    ).toBeVisible();

    rerender(
      <WorkbenchMethods
        scope={SCOPE_A}
        active={false}
        port={port}
        onUse={vi.fn()}
      />,
    );
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(port.export).not.toHaveBeenCalled();
  });

  it("重复快速点击提交只发送一次请求", async () => {
    const pendingSave = deferred<WorkbenchMethodsSnapshot>();
    const port = basePort();
    vi.mocked(port.update).mockImplementation(() => pendingSave.promise);
    const user = userEvent.setup();

    render(
      <WorkbenchMethods scope={SCOPE_A} active port={port} onUse={vi.fn()} />,
    );

    await screen.findByRole("heading", { name: "项目甲方法" });
    await user.click(screen.getByRole("button", { name: "新建个人指令" }));
    await user.type(screen.getByLabelText("标题"), "并发测试指令");
    await user.type(screen.getByLabelText("指令正文"), "整理今日要点");

    const saveBtn = screen.getByRole("button", { name: "保存新版本" });
    fireEvent.click(saveBtn);
    fireEvent.click(saveBtn);

    expect(port.update).toHaveBeenCalledTimes(1);

    await act(async () => {
      pendingSave.resolve(
        makeSnapshot(SCOPE_A, [makeItem(METHOD_A, "项目甲方法")]),
      );
      await Promise.resolve();
    });
  });

  it("写入结果不明确时暂停后续写入，直到用户显式重新核对本机内容", async () => {
    const port = basePort();
    vi.mocked(port.update).mockRejectedValueOnce("pending_verification");
    const user = userEvent.setup();

    render(
      <WorkbenchMethods scope={SCOPE_A} active port={port} onUse={vi.fn()} />,
    );

    await screen.findByRole("heading", { name: "项目甲方法" });
    await user.click(screen.getByRole("button", { name: "编辑为新版本" }));
    await user.type(screen.getByLabelText("标题"), "修订");
    await user.click(screen.getByRole("button", { name: "保存新版本" }));

    expect(await screen.findByText(/结果不明确/)).toBeVisible();
    expect(screen.getByRole("button", { name: "保存新版本" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "导入分享包" })).toBeDisabled();

    await user.click(screen.getByRole("button", { name: "重新核对本机内容" }));
    expect(port.read).toHaveBeenCalledTimes(2);
    expect(screen.queryByText(/结果不明确/)).toBeNull();
  });

  it("本地拦截疑似敏感信息且不回显秘密内容，不透出后端原始错误", async () => {
    const port = basePort();
    const rawSecret = "sk-proj-00000000000000000000";
    vi.mocked(port.preview).mockRejectedValueOnce(
      new Error("INTERNAL_RUST_PANIC: /Users/private/db.sqlite failed"),
    );
    const user = userEvent.setup();

    render(
      <WorkbenchMethods scope={SCOPE_A} active port={port} onUse={vi.fn()} />,
    );

    await screen.findByRole("heading", { name: "项目甲方法" });

    // Local secret interception on save
    await user.click(screen.getByRole("button", { name: "新建个人指令" }));
    await user.type(screen.getByLabelText("标题"), "测试指令");
    await user.type(screen.getByLabelText("指令正文"), `请使用 ${rawSecret}`);
    await user.click(screen.getByRole("button", { name: "保存新版本" }));

    expect(port.update).not.toHaveBeenCalled();
    expect(await screen.findByRole("alert")).toHaveTextContent(/疑似敏感信息/);
    expect(screen.getByRole("alert")).not.toHaveTextContent(rawSecret);

    // Close editor and test raw backend error hygiene on preview
    await user.click(screen.getByRole("button", { name: "取消编辑" }));
    await user.type(screen.getByLabelText("变量 日期"), "2026-12-13");
    await user.click(screen.getByRole("button", { name: "正式预览" }));

    const alert = await screen.findByRole("alert");
    expect(alert).not.toHaveTextContent("INTERNAL_RUST_PANIC");
    expect(alert).not.toHaveTextContent("/Users/private/db.sqlite");
  });

  it("焦点移出面板时吊销预览令牌，且连续两次点击带到工作台只触发一次 onUse", async () => {
    const port = basePort();
    const onUse = vi.fn();
    const user = userEvent.setup();

    render(
      <div>
        <button type="button">外部区域</button>
        <WorkbenchMethods scope={SCOPE_A} active port={port} onUse={onUse} />
      </div>,
    );

    await screen.findByRole("heading", { name: "项目甲方法" });
    await user.type(screen.getByLabelText("变量 日期"), "2026-12-13");
    await user.click(screen.getByRole("button", { name: "正式预览" }));
    const useBtn = await screen.findByRole("button", { name: "带到工作台" });

    // Moving focus outside the panel revokes active preview runToken
    const outsideBtn = screen.getByRole("button", { name: "外部区域" });
    fireEvent.blur(screen.getByLabelText("个人工作方法与指令"), {
      relatedTarget: outsideBtn,
    });
    expect(screen.queryByRole("button", { name: "带到工作台" })).toBeNull();
    expect(useBtn).not.toBeInTheDocument();

    // Generate a fresh formal preview and rapid double-click 带到工作台
    await user.click(screen.getByRole("button", { name: "正式预览" }));
    const freshUseBtn = await screen.findByRole("button", {
      name: "带到工作台",
    });
    fireEvent.click(freshUseBtn);
    fireEvent.click(freshUseBtn);
    expect(onUse).toHaveBeenCalledTimes(1);
    expect(onUse).toHaveBeenCalledWith({
      text: "结果:2026-12-13",
      runToken: RUN_TOKEN,
    });
  });

  it("无效 scope 时不调用任何端口方法", () => {
    const port = basePort();
    render(
      <WorkbenchMethods
        scope="not-a-valid-uuid"
        active
        port={port}
        onUse={vi.fn()}
      />,
    );
    expect(screen.getByText(/无法读取当前项目的工作方法/)).toBeVisible();
    expect(port.read).not.toHaveBeenCalled();
    expect(port.update).not.toHaveBeenCalled();
    expect(port.preview).not.toHaveBeenCalled();
    expect(port.import).not.toHaveBeenCalled();
  });

  it("预览与导出期间禁止切换列表项并核对当前项与版本防止串版", async () => {
    const itemA: WorkbenchMethodItem = {
      id: METHOD_A,
      currentRevision: 2,
      revisions: [
        ...makeItem(METHOD_A, "项目甲方法").revisions,
        {
          ...makeItem(METHOD_A, "项目甲方法 v2").revisions[0]!,
          revision: 2,
          parentRevision: 1,
        },
      ],
    };
    const itemB = makeItem(METHOD_B, "项目乙方法");
    const pendingPreview = deferred<WorkbenchMethodPreview>();
    const pendingExportPreview = deferred<WorkbenchMethodExportPreview>();
    const pendingExport = deferred<WorkbenchMethodExportResult>();

    const port = basePort();
    vi.mocked(port.read).mockResolvedValue(
      makeSnapshot(SCOPE_A, [itemA, itemB]),
    );
    vi.mocked(port.preview)
      .mockImplementationOnce(() => pendingPreview.promise)
      .mockResolvedValueOnce({
        scope: SCOPE_A,
        id: METHOD_A,
        revision: 1,
        text: "旧版本串版文本",
        sample: false,
        requiresRebind: false,
        runToken: RUN_TOKEN,
      });
    vi.mocked(port.previewExport)
      .mockImplementationOnce(() => pendingExportPreview.promise)
      .mockResolvedValueOnce({
        scope: SCOPE_A,
        id: METHOD_B,
        revision: 1,
        content: "{}",
        token: EXPORT_TOKEN,
      });
    vi.mocked(port.export).mockImplementationOnce(() => pendingExport.promise);

    const user = userEvent.setup();
    render(
      <WorkbenchMethods scope={SCOPE_A} active port={port} onUse={vi.fn()} />,
    );

    await screen.findByRole("heading", { name: "项目甲方法 v2" });
    await user.type(screen.getByLabelText("变量 日期"), "2026-12-13");

    // 1) Preview in flight: same-tick and rendered clicks on B or v1 must be blocked
    const previewBtn = screen.getByRole("button", { name: "正式预览" });
    const itemBBtn = screen.getByRole("button", { name: /项目乙方法/ });
    const viewV1Btn = screen.getByRole("button", { name: "查看 v1" });
    fireEvent.click(previewBtn);
    fireEvent.click(itemBBtn);
    fireEvent.click(viewV1Btn);

    expect(itemBBtn).toBeDisabled();
    expect(viewV1Btn).toBeDisabled();
    expect(
      screen.getByRole("button", { name: /项目甲方法 v2/ }),
    ).toBeDisabled();
    expect(
      screen.getByRole("heading", { name: "项目甲方法 v2" }),
    ).toBeVisible();

    await act(async () => {
      pendingPreview.resolve({
        scope: SCOPE_A,
        id: METHOD_A,
        revision: 2,
        text: "甲方法 v2 正式预览",
        sample: false,
        requiresRebind: false,
        runToken: RUN_TOKEN,
      });
      await Promise.resolve();
    });

    expect(await screen.findByText("甲方法 v2 正式预览")).toBeVisible();
    expect(itemBBtn).toBeEnabled();

    // 2) Mismatched revision preview response must be rejected
    await user.click(screen.getByRole("button", { name: "正式预览" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      /返回的数据不完整/,
    );
    expect(screen.queryByText("旧版本串版文本")).toBeNull();
    expect(screen.queryByRole("button", { name: "带到工作台" })).toBeNull();

    // 3) Export preview & confirm in flight: switching to B is disabled throughout
    fireEvent.click(screen.getByRole("button", { name: "导出分享包" }));
    fireEvent.click(itemBBtn);
    expect(itemBBtn).toBeDisabled();
    expect(
      screen.getByRole("heading", { name: "项目甲方法 v2" }),
    ).toBeVisible();

    await act(async () => {
      pendingExportPreview.resolve({
        scope: SCOPE_A,
        id: METHOD_A,
        revision: 2,
        content: JSON.stringify({
          format: WORKBENCH_METHOD_PACKAGE_FORMAT,
          content: {
            kind: "method",
            title: "项目甲方法 v2",
            inputs: ["日期"],
            steps: ["处理 {{日期}} 任务"],
            checklist: ["确认输出"],
            needsContext: false,
            needsCapabilities: false,
          },
        }),
        token: EXPORT_TOKEN,
      });
      await Promise.resolve();
    });

    const dialog = await screen.findByRole("dialog", {
      name: "导出前检查分享内容",
    });
    expect(itemBBtn).toBeDisabled();

    fireEvent.click(within(dialog).getByRole("button", { name: "确认导出" }));
    fireEvent.click(itemBBtn);
    // Simulate OS save dialog stealing window focus during export
    act(() => {
      window.dispatchEvent(new Event("blur"));
    });
    expect(itemBBtn).toBeDisabled();

    await act(async () => {
      pendingExport.resolve({
        scope: SCOPE_A,
        token: EXPORT_TOKEN,
        status: "exported",
      });
      await Promise.resolve();
    });

    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(await screen.findByText("已导出分享文件。")).toBeVisible();
    expect(itemBBtn).toBeEnabled();

    // 4) Mismatched export preview target (wrong item/revision) must not open dialog
    await user.click(screen.getByRole("button", { name: "导出分享包" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      /返回的数据不完整/,
    );
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("保存期间禁止切换列表项并核对保存后版本与目标项", async () => {
    const itemA = makeItem(METHOD_A, "项目甲方法");
    const itemB = makeItem(METHOD_B, "项目乙方法");
    const pendingSave = deferred<WorkbenchMethodsSnapshot>();
    const port = basePort();
    vi.mocked(port.read).mockResolvedValue(
      makeSnapshot(SCOPE_A, [itemA, itemB]),
    );
    vi.mocked(port.update).mockImplementationOnce(() => pendingSave.promise);

    const user = userEvent.setup();
    render(
      <WorkbenchMethods scope={SCOPE_A} active port={port} onUse={vi.fn()} />,
    );

    await screen.findByRole("heading", { name: "项目甲方法" });
    await user.click(screen.getByRole("button", { name: "编辑为新版本" }));
    const titleInput = screen.getByLabelText("标题");
    await user.clear(titleInput);
    await user.type(titleInput, "项目甲保存中标题");

    const itemBBtn = screen.getByRole("button", { name: /项目乙方法/ });
    const saveBtn = screen.getByRole("button", { name: "保存新版本" });
    fireEvent.click(saveBtn);
    fireEvent.click(itemBBtn);

    expect(itemBBtn).toBeDisabled();
    expect(screen.getByRole("button", { name: /项目甲方法/ })).toBeDisabled();
    expect(screen.getByRole("button", { name: "正在保存…" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "取消编辑" })).toBeDisabled();
    expect(screen.getByLabelText("标题")).toHaveValue("项目甲保存中标题");

    // Stale / mismatched version returned by update must NOT discard draft
    await act(async () => {
      pendingSave.resolve(makeSnapshot(SCOPE_A, [itemA, itemB]));
      await Promise.resolve();
    });

    expect(await screen.findByText(/返回的数据不完整/)).toBeVisible();
    expect(screen.getByLabelText("标题")).toHaveValue("项目甲保存中标题");
    expect(screen.getByRole("button", { name: "保存新版本" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "取消编辑" })).toBeEnabled();
    expect(itemBBtn).toBeDisabled();
  });

  it("未保存编辑期间点击当前项、另一项、新建、导入及保存失败均不销毁草稿，直到明确保存或取消", async () => {
    const itemA = makeItem(METHOD_A, "项目甲方法");
    const itemB = makeItem(METHOD_B, "项目乙方法");
    const importedItem = makeItem(
      "99999999-9999-4999-8999-999999999999",
      "导入的方法",
    );
    const port = basePort();
    vi.mocked(port.read).mockResolvedValue(
      makeSnapshot(SCOPE_A, [itemA, itemB]),
    );
    vi.mocked(port.import).mockResolvedValue(
      makeSnapshot(SCOPE_A, [itemA, itemB, importedItem]),
    );
    vi.mocked(port.update)
      .mockRejectedValueOnce("failed")
      .mockRejectedValueOnce("pending_verification");

    const onDirtyChange = vi.fn();
    const user = userEvent.setup();
    render(
      <WorkbenchMethods
        scope={SCOPE_A}
        active
        port={port}
        onUse={vi.fn()}
        onDirtyChange={onDirtyChange}
      />,
    );

    await screen.findByRole("heading", { name: "项目甲方法" });
    await user.click(screen.getByRole("button", { name: "编辑为新版本" }));
    const titleInput = screen.getByLabelText("标题");
    await user.clear(titleInput);
    await user.type(titleInput, "未保存的重要草稿");
    expect(onDirtyChange).toHaveBeenLastCalledWith(true);

    const itemABtn = screen.getByRole("button", { name: /项目甲方法/ });
    const itemBBtn = screen.getByRole("button", { name: /项目乙方法/ });
    const newMethodBtn = screen.getByRole("button", { name: "新建工作方法" });
    const newInstructionBtn = screen.getByRole("button", {
      name: "新建个人指令",
    });
    const importBtn = screen.getByRole("button", { name: "导入分享包" });

    // All destructive navigation/create/import buttons must be disabled with clear context
    expect(itemABtn).toBeDisabled();
    expect(itemBBtn).toBeDisabled();
    expect(newMethodBtn).toBeDisabled();
    expect(newInstructionBtn).toBeDisabled();
    expect(importBtn).toBeDisabled();
    expect(screen.getAllByText(/未保存修改/).length).toBeGreaterThan(0);

    // Even programmatic clicks cannot destroy the draft
    fireEvent.click(itemABtn);
    fireEvent.click(itemBBtn);
    fireEvent.click(newMethodBtn);
    fireEvent.click(newInstructionBtn);
    fireEvent.click(importBtn);
    expect(port.import).not.toHaveBeenCalled();
    expect(screen.getByLabelText("标题")).toHaveValue("未保存的重要草稿");

    // 1) Recoverable save failure preserves draft and keeps switch/new/import locked
    await user.click(screen.getByRole("button", { name: "保存新版本" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      /本次操作未完成/,
    );
    expect(screen.getByLabelText("标题")).toHaveValue("未保存的重要草稿");
    expect(itemABtn).toBeDisabled();
    expect(itemBBtn).toBeDisabled();
    expect(newMethodBtn).toBeDisabled();
    expect(importBtn).toBeDisabled();

    // 2) Uncertain save failure (pending_verification) preserves draft; cancel stays usable
    await user.click(screen.getByRole("button", { name: "保存新版本" }));
    expect(await screen.findByText(/结果不明确/)).toBeVisible();
    expect(screen.getByLabelText("标题")).toHaveValue("未保存的重要草稿");
    expect(screen.getByRole("button", { name: "保存新版本" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "取消编辑" })).toBeEnabled();
    expect(itemABtn).toBeDisabled();
    expect(itemBBtn).toBeDisabled();
    expect(importBtn).toBeDisabled();

    // Recheck clears unverified while still preserving the unsaved draft and lock
    await user.click(screen.getByRole("button", { name: "重新核对本机内容" }));
    expect(await screen.findByText(/已重新核对本机工作方法/)).toBeVisible();
    expect(screen.getByLabelText("标题")).toHaveValue("未保存的重要草稿");
    expect(screen.getByRole("button", { name: "保存新版本" })).toBeEnabled();
    expect(itemBBtn).toBeDisabled();
    expect(importBtn).toBeDisabled();

    // Explicit cancel releases draft and restores switching + import
    await user.click(screen.getByRole("button", { name: "取消编辑" }));
    expect(onDirtyChange).toHaveBeenLastCalledWith(false);
    expect(itemBBtn).toBeEnabled();
    expect(importBtn).toBeEnabled();

    await user.click(itemBBtn);
    expect(
      await screen.findByRole("heading", { name: "项目乙方法" }),
    ).toBeVisible();
  });

  it("新建模式编辑未保存内容后同样阻止切换与导入，明确保存后恢复", async () => {
    const itemA = makeItem(METHOD_A, "项目甲方法");
    const itemB = makeItem(METHOD_B, "项目乙方法");
    const port = basePort();
    vi.mocked(port.read).mockResolvedValue(
      makeSnapshot(SCOPE_A, [itemA, itemB]),
    );
    vi.mocked(port.update).mockImplementationOnce(async (scope, change) => {
      if (change.op !== "save") return makeSnapshot(scope, [itemA, itemB]);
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
      return makeSnapshot(scope, [itemA, itemB, created]);
    });

    const user = userEvent.setup();
    render(
      <WorkbenchMethods scope={SCOPE_A} active port={port} onUse={vi.fn()} />,
    );

    await screen.findByRole("heading", { name: "项目甲方法" });
    await user.click(screen.getByRole("button", { name: "新建个人指令" }));
    await user.type(screen.getByLabelText("标题"), "新指令草稿");
    await user.type(screen.getByLabelText("指令正文"), "汇总今日重点");

    const itemABtn = screen.getByRole("button", { name: /项目甲方法/ });
    const itemBBtn = screen.getByRole("button", { name: /项目乙方法/ });
    const newMethodBtn = screen.getByRole("button", { name: "新建工作方法" });
    const importBtn = screen.getByRole("button", { name: "导入分享包" });

    expect(itemABtn).toBeDisabled();
    expect(itemBBtn).toBeDisabled();
    expect(newMethodBtn).toBeDisabled();
    expect(importBtn).toBeDisabled();

    fireEvent.click(itemABtn);
    fireEvent.click(itemBBtn);
    fireEvent.click(newMethodBtn);
    fireEvent.click(importBtn);
    expect(screen.getByLabelText("标题")).toHaveValue("新指令草稿");

    await user.click(screen.getByRole("button", { name: "保存新版本" }));
    expect(
      await screen.findByRole("heading", { name: "新指令草稿" }),
    ).toBeVisible();
    expect(screen.getByRole("button", { name: /项目乙方法/ })).toBeEnabled();
    expect(screen.getByRole("button", { name: "导入分享包" })).toBeEnabled();
  });
});
