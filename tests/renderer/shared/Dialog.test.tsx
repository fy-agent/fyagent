import { useState } from "react";
import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { Button } from "@/shared/ui/Button";
import { ConfirmDialog, Dialog } from "@/shared/ui/Dialog";
import { PersistentSurface } from "@/shared/ui/PersistentSurface";
import { TabsPrimitive } from "@/shared/ui/vendor";
import { AnimatePresence } from "@/shared/ui/motion";

describe("shared desktop dialog", () => {
  it.each(["visible", "hidden", "removed"] as const)(
    "resolves a %s explicit return target before a no-animation exit",
    async (targetState) => {
      const source = document.createElement("button");
      const anchor = document.createElement("button");
      document.body.append(source, anchor);
      vi.spyOn(
        HTMLElement.prototype,
        "getBoundingClientRect",
      ).mockImplementation(function (this: HTMLElement) {
        return this.getAttribute("role") === "dialog"
          ? new DOMRect(200, 160, 480, 320)
          : new DOMRect(600, 60, 100, 40);
      });
      const originRef = { current: source, returnTarget: anchor };
      const view = (open: boolean) => (
        <Dialog
          open={open}
          originRef={originRef}
          title="菜单操作"
          onOpenChange={() => undefined}
        />
      );
      const result = render(view(true));
      const dialog = screen.getByRole("dialog");
      await waitFor(() =>
        expect(dialog).toHaveAttribute("data-motion-settled", "true"),
      );
      source.remove();
      if (targetState === "hidden") anchor.hidden = true;
      if (targetState === "removed") anchor.remove();
      const exitOrigins: Array<string | undefined> = [];
      const observer = new MutationObserver(() => {
        if (dialog.dataset.motionPhase === "exit")
          exitOrigins.push(dialog.dataset.motionOrigin);
      });
      observer.observe(dialog, { attributes: true });
      result.rerender(view(false));
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
      observer.disconnect();
      anchor.remove();
      expect(exitOrigins.length).toBeGreaterThan(0);
      expect(new Set(exitOrigins)).toEqual(
        new Set([targetState === "visible" ? "trigger" : "neutral"]),
      );
      expect(document.body.style.pointerEvents).not.toBe("none");
    },
  );

  it("does not let a never-opened sibling retain an exiting modal owner", async () => {
    const user = userEvent.setup();
    function Pane({ close }: { close: () => void }) {
      return (
        <>
          <Dialog originRef={undefined} open title="设置" onOpenChange={close}>
            <Button onClick={close}>关闭设置</Button>
          </Dialog>
          <Dialog
            originRef={undefined}
            open={false}
            title="尚未打开的确认"
            onOpenChange={() => undefined}
          />
        </>
      );
    }
    function Example() {
      const [show, setShow] = useState(true);
      return (
        <AnimatePresence>
          {show && <Pane key="pane" close={() => setShow(false)} />}
        </AnimatePresence>
      );
    }
    render(<Example />);
    await user.click(screen.getByRole("button", { name: "关闭设置" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(document.body.style.pointerEvents).not.toBe("none");
  });

  it("does not take focus back after the user focuses an editor following dismissal", async () => {
    const frames: FrameRequestCallback[] = [];
    vi.spyOn(window, "requestAnimationFrame").mockImplementation((callback) => {
      frames.push(callback);
      return frames.length;
    });
    const user = userEvent.setup();
    function Example() {
      const [open, setOpen] = useState(false);
      return (
        <>
          <Button onClick={() => setOpen(true)}>打开确认</Button>
          <input aria-label="继续编辑" />
          <Dialog
            originRef={undefined}
            open={open}
            onOpenChange={setOpen}
            title="确认"
          >
            <Button onClick={() => setOpen(false)}>取消</Button>
          </Dialog>
        </>
      );
    }
    render(<Example />);
    await user.click(screen.getByRole("button", { name: "打开确认" }));
    await user.click(screen.getByRole("button", { name: "取消" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    const editor = screen.getByRole("textbox", { name: "继续编辑" });
    editor.focus();
    await act(async () => {
      frames.splice(0).forEach((callback) => callback(0));
    });
    expect(editor).toHaveFocus();
  });
  it("returns a rejected automatic tab change to the selected tab without reopening confirmation", async () => {
    const user = userEvent.setup();
    const frames: FrameRequestCallback[] = [];
    vi.spyOn(window, "requestAnimationFrame").mockImplementation((callback) => {
      frames.push(callback);
      return frames.length;
    });
    function Example() {
      const [value, setValue] = useState("one");
      const [candidate, setCandidate] = useState<string | null>(null);
      return (
        <>
          <TabsPrimitive.Root
            value={value}
            onValueChange={(next) => {
              if (next !== value) setCandidate(next);
            }}
          >
            <TabsPrimitive.List aria-label="编辑视图">
              <TabsPrimitive.Trigger value="one">
                当前编辑
              </TabsPrimitive.Trigger>
              <TabsPrimitive.Trigger value="two">
                其他编辑
              </TabsPrimitive.Trigger>
            </TabsPrimitive.List>
          </TabsPrimitive.Root>
          <ConfirmDialog
            open={candidate !== null}
            title="放弃更改？"
            description="编辑尚未保存。"
            onCancel={() => setCandidate(null)}
            onConfirm={() => {
              if (candidate) setValue(candidate);
              setCandidate(null);
            }}
          />
        </>
      );
    }
    render(<Example />);
    await user.tab();
    expect(screen.getByRole("tab", { name: "当前编辑" })).toHaveFocus();
    await user.keyboard("{ArrowRight}");
    await user.click(await screen.findByRole("button", { name: "取消" }));
    await waitFor(() => expect(frames.length).toBeGreaterThan(0));
    await act(async () => {
      frames.splice(0).forEach((callback) => callback(0));
    });
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(screen.getByRole("tab", { name: "当前编辑" })).toHaveFocus();
    expect(screen.getByRole("tab", { name: "当前编辑" })).toHaveAttribute(
      "aria-selected",
      "true",
    );
  });

  it("does not let an old close frame steal focus from a newly opened dialog", async () => {
    const user = userEvent.setup();
    const frames: FrameRequestCallback[] = [];
    vi.spyOn(window, "requestAnimationFrame").mockImplementation((callback) => {
      frames.push(callback);
      return frames.length;
    });
    function Example() {
      const [first, setFirst] = useState(false);
      const [second, setSecond] = useState(false);
      return (
        <>
          <Button onClick={() => setFirst(true)}>打开第一个</Button>
          <Dialog
            originRef={undefined}
            open={first}
            onOpenChange={setFirst}
            title="第一个"
          >
            <Button
              onClick={() => {
                setFirst(false);
                setSecond(true);
              }}
            >
              转到第二个
            </Button>
          </Dialog>
          <Dialog
            originRef={undefined}
            open={second}
            onOpenChange={setSecond}
            title="第二个"
          >
            <input aria-label="第二个输入" />
          </Dialog>
        </>
      );
    }
    render(<Example />);
    const trigger = screen.getByRole("button", { name: "打开第一个" });
    await user.click(trigger);
    await user.click(screen.getByRole("button", { name: "转到第二个" }));
    await screen.findByRole("dialog", { name: "第二个" });
    await waitFor(() => expect(frames.length).toBeGreaterThan(0));
    const focus = vi.spyOn(trigger, "focus");
    await act(async () => {
      frames.splice(0).forEach((callback) => callback(0));
    });
    expect(focus).not.toHaveBeenCalled();
    expect(screen.getByRole("textbox", { name: "第二个输入" })).toHaveFocus();
  });
  it("uses the decision description without a filler body and restores focus", async () => {
    const user = userEvent.setup();
    function Example() {
      const [open, setOpen] = useState(false);
      return (
        <>
          <Button onClick={() => setOpen(true)}>删除配置</Button>
          <ConfirmDialog
            open={open}
            title="删除此配置？"
            description="删除后需要重新添加。"
            onCancel={() => setOpen(false)}
            onConfirm={() => setOpen(false)}
          />
        </>
      );
    }
    render(<Example />);
    const trigger = screen.getByRole("button", { name: "删除配置" });
    await user.click(trigger);
    const dialog = screen.getByRole("dialog", { name: "删除此配置？" });
    expect(dialog).toHaveAccessibleDescription("删除后需要重新添加。");
    expect(dialog.querySelector(".fy-control-dialog-body")).toBeNull();
    expect(screen.queryByText("此操作需要你的明确确认。")).toBeNull();
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "取消" })).toHaveFocus(),
    );
    await user.keyboard("{Escape}");
    await waitFor(() => expect(trigger).toHaveFocus());
  });

  it("does not close or submit a pending confirmation", async () => {
    const onCancel = vi.fn();
    const onConfirm = vi.fn();
    render(
      <ConfirmDialog
        open
        pending
        title="删除配置？"
        description="正在处理此操作。"
        onCancel={onCancel}
        onConfirm={onConfirm}
      />,
    );
    expect(screen.getByRole("button", { name: "取消" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "处理中…" })).toBeDisabled();
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(onCancel).not.toHaveBeenCalled();
    expect(onConfirm).not.toHaveBeenCalled();
    expect(screen.getByRole("dialog")).toBeVisible();
  });

  it("supports a title-only dialog and never presents a hidden route's portal", () => {
    const { rerender } = render(
      <PersistentSurface active>
        <Dialog
          originRef={undefined}
          open
          title="详细信息"
          onOpenChange={vi.fn()}
          size="comfortable"
        >
          <p>内容</p>
        </Dialog>
      </PersistentSurface>,
    );
    expect(screen.getByRole("dialog")).not.toHaveAttribute("aria-describedby");
    expect(screen.getByRole("dialog")).toHaveClass(
      "fy-control-dialog-comfortable",
    );
    rerender(
      <PersistentSurface active={false}>
        <Dialog
          originRef={undefined}
          open
          title="详细信息"
          onOpenChange={vi.fn()}
        >
          <p>内容</p>
        </Dialog>
      </PersistentSurface>,
    );
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("pins header and close button outside the scrolling content region without stealing initial focus", async () => {
    const user = userEvent.setup();
    const onOpenChange = vi.fn();

    render(
      <Dialog
        originRef={undefined}
        open
        title="长内容弹窗"
        description="标题与关闭按钮必须保持固定"
        onOpenChange={onOpenChange}
        actions={<Button onClick={() => onOpenChange(false)}>确定</Button>}
      >
        <input aria-label="首项输入" />
        <div style={{ height: 1200 }}>长正文内容</div>
      </Dialog>,
    );

    const dialog = screen.getByRole("dialog", { name: "长内容弹窗" });
    const header = dialog.querySelector(".fy-control-dialog-header");
    const scrollRegion = dialog.querySelector(".fy-control-dialog-content");
    const body = dialog.querySelector(".fy-control-dialog-body");
    const closeBtn = screen.getByRole("button", { name: "关闭窗口" });

    expect(header).not.toBeNull();
    expect(scrollRegion).not.toBeNull();
    expect(body).not.toBeNull();
    expect(scrollRegion!.contains(header)).toBe(false);
    expect(header!.contains(closeBtn)).toBe(true);
    expect(scrollRegion!.contains(body)).toBe(true);

    // Initial focus must land on body control, not the header close button.
    await waitFor(() =>
      expect(screen.getByRole("textbox", { name: "首项输入" })).toHaveFocus(),
    );

    await user.click(closeBtn);
    expect(onOpenChange).toHaveBeenCalledWith(false);
  });

  it("disables the fixed header close button while ConfirmDialog is pending", async () => {
    const user = userEvent.setup();
    const onCancel = vi.fn();

    render(
      <ConfirmDialog
        open
        pending
        title="处理中确认"
        description="提交过程中禁止关闭"
        onCancel={onCancel}
        onConfirm={vi.fn()}
      />,
    );

    const closeBtn = screen.getByRole("button", { name: "关闭窗口" });
    expect(closeBtn).toBeDisabled();
    await user.click(closeBtn);
    expect(onCancel).not.toHaveBeenCalled();
  });

  it("falls back to live originRef when the original trigger unmounts while the dialog is open", async () => {
    const user = userEvent.setup();
    const frames: FrameRequestCallback[] = [];
    vi.spyOn(window, "requestAnimationFrame").mockImplementation((callback) => {
      frames.push(callback);
      return frames.length;
    });

    function ResponsiveTriggerFixture({ compact }: { compact: boolean }) {
      const [open, setOpen] = useState(false);
      const [originRef] = useState<{ current: HTMLElement | null }>({
        current: null,
      });

      return (
        <>
          {compact ? (
            <Button
              key="compact"
              ref={(node) => {
                if (compact) originRef.current = node;
              }}
              onClick={() => setOpen(true)}
            >
              更多 ▾
            </Button>
          ) : (
            <Button
              key="wide"
              ref={(node) => {
                if (!compact) originRef.current = node;
              }}
              onClick={() => setOpen(true)}
            >
              一键配置主流大模型
            </Button>
          )}
          <Dialog
            open={open}
            onOpenChange={setOpen}
            originRef={originRef}
            title="跨断点弹窗"
          >
            <Button onClick={() => setOpen(false)}>关闭测试</Button>
          </Dialog>
        </>
      );
    }

    const { rerender } = render(<ResponsiveTriggerFixture compact />);
    await user.click(screen.getByRole("button", { name: "更多 ▾" }));
    expect(screen.getByRole("dialog", { name: "跨断点弹窗" })).toBeVisible();

    // Unmount original trigger and mount wide trigger while dialog stays open
    rerender(<ResponsiveTriggerFixture compact={false} />);

    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await act(async () => {
      frames.splice(0).forEach((callback) => callback(0));
    });

    expect(
      screen.getByRole("button", { name: "一键配置主流大模型" }),
    ).toHaveFocus();
  });
});
