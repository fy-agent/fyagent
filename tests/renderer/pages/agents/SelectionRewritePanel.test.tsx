import { act, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, it, vi, expect } from "vitest";
import { SelectionRewritePanel } from "@/pages/agents/selection-rewrite";
import type {
  SelectionRewritePort,
  Snapshot,
  Review,
} from "@/pages/agents/selection-rewrite/types";

const text = "前🙂原文后";
const snapshot: Snapshot = {
  text,
  documentRevision: 1,
  pendingId: null,
  draft: null,
  receipt: null,
};
const review: Review = {
  documentRevision: 1,
  draftId: "draft-1",
  draftVersion: 1,
  original: "🙂原文",
  model: "本机模型 A",
  billing: "本机运行",
};
const generated: Snapshot = {
  ...snapshot,
  draft: {
    draftId: review.draftId,
    draftVersion: 1,
    original: review.original,
    proposed: "🙂新版",
  },
};
const replaced = (actionId: string): Snapshot => ({
  ...generated,
  text: "前🙂新版后",
  documentRevision: 2,
  receipt: { kind: "replace", actionId, confirmedVersion: 2 },
});
function ports(): SelectionRewritePort {
  return {
    read: vi.fn(async () => snapshot),
    save: vi.fn(async (req) => ({
      ...snapshot,
      text: req.text,
      documentRevision: req.documentRevision + 1,
    })),
    prepare: vi.fn(async () => review),
    generate: vi.fn(async () => generated),
    replace: vi.fn(async (req) => replaced(req.actionId)),
    undo: vi.fn(async (req) => ({
      ...generated,
      documentRevision: 3,
      receipt: {
        kind: "undo" as const,
        actionId: req.actionId,
        confirmedVersion: 3,
      },
    })),
    copy: vi.fn(async () => undefined),
  };
}

const button = (name: string) => screen.getByRole("button", { name });
async function open(port: SelectionRewritePort) {
  const user = userEvent.setup();
  const view = render(<SelectionRewritePanel port={port} />);
  const body = await screen.findByDisplayValue<HTMLTextAreaElement>(text);
  body.focus();
  return { user, body, ...view };
}
function select(body: HTMLTextAreaElement, start = 1, end = 5) {
  body.focus();
  body.setSelectionRange(start, end);
  fireEvent.select(body);
}
async function generate(port: SelectionRewritePort) {
  const view = await open(port);
  select(view.body);
  await view.user.click(button("检查选区"));
  await view.user.click(button("确认发送"));
  await screen.findByText("新版");
  return view;
}

describe("工作台划词改写", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });
  it("安全输入、组合输入、空选区、半个表情和其他控件均不采集", async () => {
    const port = ports();
    const { body, user } = await open(port);
    await user.click(button("检查选区"));
    select(body, 2, 5);
    await user.click(button("检查选区"));
    select(body);
    fireEvent.compositionStart(body);
    await user.click(button("检查选区"));
    fireEvent.compositionEnd(body);
    body.setAttribute("type", "password");
    await user.click(button("检查选区"));
    body.removeAttribute("type");
    const other = document.createElement("input");
    other.type = "password";
    document.body.append(other);
    try {
      other.focus();
      fireEvent.click(button("检查选区"));
      await user.click(button("检查选区"));
    } finally {
      other.remove();
    }
    expect(port.prepare).not.toHaveBeenCalled();
    expect(port.generate).not.toHaveBeenCalled();
    expect(port.copy).not.toHaveBeenCalled();
    expect(port.save).not.toHaveBeenCalled();
  });

  it.each([
    "未授权",
    "密码框",
    "只读",
    "一次性码",
    "隐藏区域",
    "组合输入",
    "空选区",
  ])("AC-5B 在读取正文前拒绝%s", async (reason) => {
    const port = ports();
    render(<SelectionRewritePanel port={port} />);
    const body = await screen.findByDisplayValue<HTMLTextAreaElement>(text);
    const trigger = button("检查选区");
    if (reason !== "未授权") select(body, 1, reason === "空选区" ? 1 : 5);
    else body.setSelectionRange(1, 5);
    trigger.focus();
    if (reason === "密码框") body.setAttribute("type", "password");
    if (reason === "只读") body.readOnly = true;
    if (reason === "一次性码")
      body.setAttribute("autocomplete", "one-time-code");
    if (reason === "隐藏区域") body.parentElement!.hidden = true;
    if (reason === "组合输入") fireEvent.compositionStart(body);
    const value = vi.spyOn(body, "value", "get");
    const start = vi.spyOn(body, "selectionStart", "get");
    const end = vi.spyOn(body, "selectionEnd", "get");
    // Check both the handler and React's synchronous commit of the feedback.
    act(() => {
      trigger.click();
      expect(value).not.toHaveBeenCalled();
      if (reason !== "空选区") {
        expect(start).not.toHaveBeenCalled();
        expect(end).not.toHaveBeenCalled();
      }
    });
    expect(value).not.toHaveBeenCalled();
    expect(screen.getByText(/请在正文框内选中|请结束安全输入/)).toBeVisible();
    for (const fn of [
      port.prepare,
      port.save,
      port.generate,
      port.replace,
      port.copy,
    ])
      expect(fn).not.toHaveBeenCalled();
  });

  it.each(["预览", "受保护", "指针", "移开焦点", "滚动位置变化"])(
    "AC-5B 检查后只显示键盘用户仍在等待的结果 · %s",
    async (mode) => {
      const port = ports();
      let finish!: (value: Review) => void;
      vi.mocked(port.prepare).mockImplementation(
        () =>
          new Promise<Review>((resolve) => {
            finish = resolve;
          }),
      );
      const { body } = await open(port);
      select(body);
      const check = button("检查选区");
      check.focus();
      if (mode === "受保护") body.setAttribute("autocomplete", "one-time-code");
      const previous = Object.getOwnPropertyDescriptor(
        HTMLElement.prototype,
        "scrollIntoView",
      );
      const reveal = vi.fn();
      Object.defineProperty(HTMLElement.prototype, "scrollIntoView", {
        configurable: true,
        value: reveal,
      });
      try {
        fireEvent.click(check, { detail: mode === "指针" ? 1 : 0 });
        if (mode !== "受保护") {
          if (mode === "移开焦点") act(() => body.focus());
          if (mode === "滚动位置变化")
            vi.spyOn(check, "getBoundingClientRect").mockReturnValue({
              ...check.getBoundingClientRect(),
              top: 100,
            });
          if (mode === "预览") {
            expect(check).toHaveAttribute("aria-disabled", "true");
            expect(check).toBeEnabled();
            fireEvent.click(check);
          }
          reveal.mockClear();
          await act(async () => finish(review));
          expect(port.prepare).toHaveBeenCalledTimes(1);
        }
        if (mode === "预览" || mode === "受保护") {
          const expected =
            mode === "预览"
              ? screen.getByText("仅发送以下选中文字")
              : screen.getByText(/请结束安全输入/);
          expect(reveal).toHaveBeenCalledExactlyOnceWith({
            block: "nearest",
            inline: "nearest",
          });
          expect(reveal.mock.contexts[0]).toBe(expected);
          expect(check).toHaveFocus();
        } else {
          expect(reveal).not.toHaveBeenCalled();
          if (mode === "移开焦点") expect(body).toHaveFocus();
        }
        expect(port.generate).not.toHaveBeenCalled();
      } finally {
        if (previous)
          Object.defineProperty(
            HTMLElement.prototype,
            "scrollIntoView",
            previous,
          );
        else Reflect.deleteProperty(HTMLElement.prototype, "scrollIntoView");
      }
    },
  );

  it("AC-5B 正文获得焦点后只按最近边界显示，不触发选区预览", async () => {
    const port = ports();
    render(<SelectionRewritePanel port={port} />);
    const body = await screen.findByDisplayValue<HTMLTextAreaElement>(text);
    const reveal = vi.fn();
    body.scrollIntoView = reveal;
    body.focus();
    expect(reveal).toHaveBeenCalledExactlyOnceWith({
      block: "nearest",
      inline: "nearest",
    });
    expect(body).toHaveFocus();
    expect(port.prepare).not.toHaveBeenCalled();
    expect(port.generate).not.toHaveBeenCalled();
  });

  it("AC-5B 预览后正文变成受保护输入，不能重新读取或发送", async () => {
    const port = ports();
    const { body, user } = await open(port);
    select(body);
    await user.click(button("检查选区"));
    const send = await screen.findByRole("button", { name: "确认发送" });
    body.setAttribute("autocomplete", "current-password");
    const value = vi.spyOn(body, "value", "get");
    act(() => {
      send.click();
      expect(value).not.toHaveBeenCalled();
    });
    expect(value).not.toHaveBeenCalled();
    expect(screen.getByText(/请结束安全输入/)).toBeVisible();
    expect(screen.queryByRole("button", { name: "确认发送" })).toBeNull();
    expect(port.generate).not.toHaveBeenCalled();
    expect(port.copy).not.toHaveBeenCalled();
  });

  it("AC-5B 其他密码框持有焦点时不读取任何输入，随后也不能复用旧选区", async () => {
    const port = ports();
    const { body } = await open(port);
    select(body);
    const outside = document.createElement("input");
    outside.type = "password";
    document.body.append(outside);
    try {
      act(() => outside.focus());
      const trigger = button("检查选区");
      const external = vi.spyOn(outside, "value", "get");
      const start = vi.spyOn(outside, "selectionStart", "get");
      const end = vi.spyOn(outside, "selectionEnd", "get");
      const internal = vi.spyOn(body, "value", "get");
      act(() => {
        trigger.click();
        // React saves the active caret during its later commit, outside the action.
        for (const getter of [internal, external, start, end])
          expect(getter).not.toHaveBeenCalled();
      });
      expect(screen.getByText(/请结束安全输入/)).toBeVisible();
      trigger.focus();
      internal.mockClear();
      act(() => {
        trigger.click();
        expect(internal).not.toHaveBeenCalled();
      });
      for (const fn of [external, port.prepare, port.generate])
        expect(fn).not.toHaveBeenCalled();
    } finally {
      outside.remove();
    }
  });

  it("AC-5B 受保护输入的变更不能保留为正文并在稍后保存", async () => {
    const port = ports();
    const { body, user } = await open(port);
    body.setAttribute("autocomplete", "new-password");
    fireEvent.change(body, { target: { value: "受保护内容" } });
    body.setAttribute("autocomplete", "off");
    expect(body).toHaveValue(text);
    await user.click(button("保存草稿"));
    expect(port.save).toHaveBeenCalledExactlyOnceWith({
      text,
      documentRevision: 1,
    });
  });

  it("AC-5B 离开工作台后不恢复上次发送确认，即使重新选择相同文本", async () => {
    const port = ports();
    const { user, body, rerender } = await open(port);
    select(body);
    await user.click(button("检查选区"));
    expect(
      await screen.findByRole("button", { name: "确认发送" }),
    ).toBeVisible();
    rerender(<SelectionRewritePanel port={port} active={false} />);
    rerender(<SelectionRewritePanel port={port} />);
    select(body);
    expect(screen.queryByRole("button", { name: "确认发送" })).toBeNull();
    expect(port.generate).not.toHaveBeenCalled();
    expect(port.prepare).toHaveBeenCalledTimes(1);
  });

  it("AC-5B 核对待定请求只能确认本机快照，其他受保护输入聚焦时拒绝", async () => {
    const port = ports();
    vi.mocked(port.read).mockResolvedValueOnce({
      ...snapshot,
      pendingId: "pending-local",
    });
    const { body, user } = await open(port);
    const confirm = button("我已核对本次请求");
    const outside = document.createElement("input");
    outside.type = "password";
    document.body.append(outside);
    try {
      act(() => outside.focus());
      await act(async () => confirm.click());
      expect(port.save).not.toHaveBeenCalled();
      expect(body).toHaveAttribute("readonly");
      await user.click(confirm);
      expect(port.save).toHaveBeenCalledExactlyOnceWith({
        documentRevision: 1,
        text,
        acknowledgePendingId: "pending-local",
      });
    } finally {
      outside.remove();
    }
  });

  it("确认前显示发送范围、模型与计费，显式替换仅改变选区且可撤销", async () => {
    const port = ports();
    const { body, user } = await open(port);
    select(body);
    expect(port.prepare).not.toHaveBeenCalled();
    await user.tab();
    expect(button("检查选区")).toHaveFocus();
    vi.stubGlobal("PointerEvent", MouseEvent);
    await user.keyboard("{Enter}");
    expect(port.prepare).toHaveBeenCalledWith({
      text,
      documentRevision: 1,
      start: 1,
      end: 5,
    });
    const disclosure = within(
      await screen.findByRole("region", { name: "发送前确认" }),
    );
    for (const value of [review.original, review.model, review.billing])
      expect(disclosure.getByText(value)).toBeVisible();
    expect(port.generate).not.toHaveBeenCalled();
    await user.click(button("确认发送"));
    expect(port.generate).toHaveBeenCalledWith({
      draftId: "draft-1",
      draftVersion: 1,
      documentRevision: 1,
      start: 1,
      end: 5,
    });
    expect((await screen.findByText("原文")).tagName).toBe("DEL");
    expect(screen.getByText("新版").tagName).toBe("INS");
    expect(body).toHaveValue(text);
    expect(port.replace).not.toHaveBeenCalled();
    expect(port.copy).not.toHaveBeenCalled();
    await user.click(button("确认替换"));
    expect(body).toHaveValue("前🙂新版后");
    expect(port.replace).toHaveBeenCalledTimes(1);
    await user.click(button("撤销替换"));
    expect(body).toHaveValue(text);
    expect(port.undo).toHaveBeenCalledTimes(1);
    expect(port.copy).not.toHaveBeenCalled();
  });

  it.each(["编辑后恢复", "改选", "失焦"] as const)(
    "%s 后留下可复制草稿，阻止旧替换",
    async (reason) => {
      const port = ports();
      const { body, user } = await generate(port);
      if (reason === "编辑后恢复") {
        fireEvent.change(body, { target: { value: "改动原文" } });
        fireEvent.change(body, { target: { value: text } });
        select(body);
      } else if (reason === "改选") {
        select(body, 3, 5);
      } else {
        vi.mocked(port.replace).mockRejectedValueOnce("not_focused");
        await user.click(button("确认替换"));
      }
      if (reason !== "失焦") expect(port.replace).not.toHaveBeenCalled();
      expect(screen.queryByRole("button", { name: "确认替换" })).toBeNull();
      expect(body).toHaveValue(text);
      expect(port.copy).not.toHaveBeenCalled();
      await user.click(button("复制结果"));
      expect(port.copy).toHaveBeenCalledWith("🙂新版");
    },
  );

  it("未收到替换回复时只能按回执核对，重复点击不会重发", async () => {
    const port = ports();
    const { body, user } = await generate(port);
    let release!: () => void;
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    vi.mocked(port.replace).mockImplementationOnce(async (req) => {
      await gate;
      vi.mocked(port.read).mockResolvedValueOnce(replaced(req.actionId));
      throw new Error("PRIVATE_NATIVE_ERROR");
    });
    const replace = button("确认替换");
    fireEvent.click(replace);
    fireEvent.click(replace);
    expect(port.replace).toHaveBeenCalledTimes(1);
    await act(async () => release());
    expect(body).toHaveValue(text);
    expect(screen.queryByText(/PRIVATE_NATIVE_ERROR/)).toBeNull();
    await user.click(button("重新核对"));
    expect(body).toHaveValue("前🙂新版后");
    expect(port.replace).toHaveBeenCalledTimes(1);
    expect(port.undo).not.toHaveBeenCalled();
  });

  it("重启后旧草稿只能复制，未知投递明确核对后才能继续", async () => {
    const port = ports();
    vi.mocked(port.read).mockResolvedValueOnce({
      ...generated,
      pendingId: "uncertain",
    });
    const { user } = await open(port);
    expect(screen.queryByRole("button", { name: "确认替换" })).toBeNull();
    await user.click(button("复制结果"));
    expect(port.copy).toHaveBeenCalledWith("🙂新版");
    expect(button("检查选区")).toBeDisabled();
    await user.click(button("我已核对本次请求"));
    expect(port.save).toHaveBeenCalledWith({
      text,
      documentRevision: 1,
      acknowledgePendingId: "uncertain",
    });
    expect(port.generate).not.toHaveBeenCalled();
    expect(port.replace).not.toHaveBeenCalled();
  });

  it("缺少真实投递能力时保留本地正文，禁止编造结果", async () => {
    const port = ports();
    vi.mocked(port.prepare).mockRejectedValueOnce("unavailable");
    const { body, user } = await open(port);
    select(body);
    await user.click(button("检查选区"));
    expect(await screen.findByText(/暂无可用的改写模型/)).toBeVisible();
    expect(body).toHaveValue(text);
    expect(port.generate).not.toHaveBeenCalled();
    expect(port.replace).not.toHaveBeenCalled();
    await user.click(button("保存草稿"));
    expect(port.save).toHaveBeenCalledWith({ text, documentRevision: 1 });
  });

  it("隐藏页面不读正文，检查选区的晚到结果也不能跨页面授权", async () => {
    const port = ports();
    const user = userEvent.setup();
    let resolve!: (value: Review) => void;
    vi.mocked(port.prepare).mockImplementationOnce(
      () =>
        new Promise<Review>((accept) => {
          resolve = accept;
        }),
    );
    const view = render(<SelectionRewritePanel port={port} active={false} />);
    expect(port.read).not.toHaveBeenCalled();
    view.rerender(<SelectionRewritePanel port={port} />);
    const body = await screen.findByDisplayValue<HTMLTextAreaElement>(text);
    select(body);
    await user.click(button("检查选区"));
    view.rerender(<SelectionRewritePanel port={port} active={false} />);
    await act(async () => resolve(review));
    view.rerender(<SelectionRewritePanel port={port} />);
    expect(screen.queryByRole("button", { name: "确认发送" })).toBeNull();
    expect(port.generate).not.toHaveBeenCalled();
  });

  it("保存失败后重新核对不能用旧正文覆盖尚未保存的输入", async () => {
    const port = ports();
    vi.mocked(port.save).mockRejectedValueOnce("storage");
    const { body, user } = await open(port);
    fireEvent.change(body, { target: { value: "尚未保存的文字" } });
    await user.click(button("保存草稿"));
    await user.click(button("重新核对"));
    expect(body).toHaveValue("尚未保存的文字");
    expect(port.save).toHaveBeenCalledTimes(1);
  });

  it("外部修改导致旧版本回执时不声称成功，不自动重试", async () => {
    const port = ports();
    vi.mocked(port.replace).mockResolvedValueOnce(replaced("different-action"));
    const { user, body } = await generate(port);
    await user.click(button("确认替换"));
    expect(body).toHaveValue(text);
    expect(screen.queryByText(/已替换正文/)).toBeNull();
    expect(button("重新核对")).toBeEnabled();
    expect(port.replace).toHaveBeenCalledTimes(1);
    expect(port.copy).not.toHaveBeenCalled();
  });

  it("正文控件内容与已保存版本不符时，即使选区范围和选中文字相同仍拒绝替换", async () => {
    const port = ports();
    const { body } = await generate(port);
    body.value = "前🙂原文变";
    body.setSelectionRange(1, 5);
    fireEvent.click(button("确认替换"));
    expect(port.replace).not.toHaveBeenCalled();
    expect(button("复制结果")).toBeEnabled();
  });

  it("改写请求超时后只允许核对，迟到结果不能恢复旧替换许可", async () => {
    const port = ports();
    const { body, user } = await open(port);
    select(body);
    await user.click(button("检查选区"));
    let finish!: (snapshot: Snapshot) => void;
    vi.mocked(port.generate).mockImplementationOnce(
      () =>
        new Promise<Snapshot>((resolve) => {
          finish = resolve;
        }),
    );
    vi.useFakeTimers();
    try {
      fireEvent.click(button("确认发送"));
      await act(async () => {
        await vi.advanceTimersByTimeAsync(90000);
      });
      expect(button("重新核对")).toBeEnabled();
      expect(button("检查选区")).toBeDisabled();
      await act(async () => finish(generated));
      expect(screen.queryByRole("button", { name: "确认替换" })).toBeNull();
      expect(port.generate).toHaveBeenCalledTimes(1);
      expect(port.replace).not.toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });
});
