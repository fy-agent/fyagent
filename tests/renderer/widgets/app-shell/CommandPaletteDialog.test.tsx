import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  PaletteImportPortError,
  type PaletteImportApplyResult,
  type PaletteImportPort,
  type PaletteImportPreview,
  type PaletteImportReceipt,
} from "@/shared/features/palette-import";
import { FeatureProvider } from "@/shared/features/provider";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import type { DialogOriginRef } from "@/shared/ui/dialogOrigin";
import type { ComponentProps } from "react";
import { CommandPaletteDialog } from "@/widgets/app-shell/CommandPaletteDialog";

const TICKET_1 = "11111111-1111-4111-8111-111111111111";
const TICKET_2 = "22222222-2222-4222-8222-222222222222";
const ORDER_1 = "33333333-3333-4333-8333-333333333333";
const ORDER_2 = "44444444-4444-4444-8444-444444444444";
const ORDER_3 = "55555555-5555-4555-8555-555555555555";
const RECEIPT_TS_1 = 1_765_612_800; // 2025-12-13T08:00:00.000Z
const RECEIPT_TS_2 = 1_765_612_700; // 2025-12-13T07:58:20.000Z
const RECEIPT_TS_3 = 1_765_612_600; // 2025-12-13T07:56:40.000Z

function createDeferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function makePreview(
  overrides: Partial<PaletteImportPreview> = {},
): PaletteImportPreview {
  return {
    ticket: TICKET_1,
    orderId: ORDER_1,
    expiresAt: Date.now() + 60_000,
    disposition: "create",
    model: "gpt-5.4",
    ...overrides,
  };
}

function makeDesktopPort(
  overrides: Partial<PaletteImportPort> = {},
): PaletteImportPort {
  return {
    isSupported: true,
    begin: vi.fn(async () => TICKET_1),
    preview: vi.fn(async (ticket) => makePreview({ ticket })),
    cancel: vi.fn(async () => null),
    apply: vi.fn(async ({ orderId }) => ({
      orderId,
      status: "saved" as const,
    })),
    getReceipts: vi.fn(async () => []),
    ...overrides,
  };
}

function renderPalette(options?: {
  open?: boolean;
  paletteImport?: PaletteImportPort;
  withProvider?: boolean;
  onOpenChange?: (open: boolean) => void;
  onOpenShellDialog?: ComponentProps<
    typeof CommandPaletteDialog
  >["onOpenShellDialog"];
}) {
  const open = options?.open ?? true;
  const onOpenChange = options?.onOpenChange ?? vi.fn();
  const onOpenShellDialog =
    options?.onOpenShellDialog ??
    vi.fn<ComponentProps<typeof CommandPaletteDialog>["onOpenShellDialog"]>();
  const originRef: DialogOriginRef = { current: null };
  const ports = createBrowserFeaturePorts();
  const effectivePorts = options?.paletteImport
    ? { ...ports, paletteImport: options.paletteImport }
    : ports;

  const content = (
    <MemoryRouter initialEntries={["/workbench"]}>
      <CommandPaletteDialog
        open={open}
        onOpenChange={onOpenChange}
        originRef={originRef}
        onOpenShellDialog={onOpenShellDialog}
      />
    </MemoryRouter>
  );

  const view = render(
    options?.withProvider === false ? (
      content
    ) : (
      <FeatureProvider ports={effectivePorts}>{content}</FeatureProvider>
    ),
  );

  return {
    view,
    onOpenChange,
    onOpenShellDialog,
    originRef,
    rerenderOpen(nextOpen: boolean, nextPort?: PaletteImportPort) {
      const nextPorts = nextPort
        ? { ...ports, paletteImport: nextPort }
        : effectivePorts;
      const nextContent = (
        <MemoryRouter initialEntries={["/workbench"]}>
          <CommandPaletteDialog
            open={nextOpen}
            onOpenChange={onOpenChange}
            originRef={originRef}
            onOpenShellDialog={onOpenShellDialog}
          />
        </MemoryRouter>
      );
      view.rerender(
        options?.withProvider === false ? (
          nextContent
        ) : (
          <FeatureProvider ports={nextPorts}>{nextContent}</FeatureProvider>
        ),
      );
    },
  };
}

beforeEach(() => {
  vi.stubGlobal("PointerEvent", MouseEvent);
});

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("CommandPaletteDialog #515 native clipboard import UX and guardrails", () => {
  it("hides clipboard preview entry in browser runtime and without FeatureProvider", async () => {
    const browserRun = renderPalette();
    const dialog = await screen.findByRole("dialog", {
      name: "全局导航与命令",
    });
    expect(
      within(dialog).queryByRole("button", { name: "从剪贴板预览 Codex 配置" }),
    ).not.toBeInTheDocument();
    expect(
      within(dialog).queryByRole("button", { name: "核对导入记录" }),
    ).not.toBeInTheDocument();
    browserRun.view.unmount();

    const standaloneRun = renderPalette({ withProvider: false });
    const standaloneDialog = await screen.findByRole("dialog", {
      name: "全局导航与命令",
    });
    expect(
      within(standaloneDialog).queryByRole("button", {
        name: "从剪贴板预览 Codex 配置",
      }),
    ).not.toBeInTheDocument();
    expect(
      within(standaloneDialog).queryByRole("button", { name: "核对导入记录" }),
    ).not.toBeInTheDocument();
    standaloneRun.view.unmount();
  });

  it("shows explicit desktop preview entry with pre-click disclosure and never auto-reads on mount, typing, paste, drop, dragover, or beforeinput", async () => {
    const user = userEvent.setup();
    const port = makeDesktopPort();
    const clipboardReadSpy = vi.fn();
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { readText: clipboardReadSpy, read: clipboardReadSpy },
    });

    renderPalette({ paletteImport: port });
    const dialog = await screen.findByRole("dialog", {
      name: "全局导航与命令",
    });
    const input = within(dialog).getByRole("combobox", {
      name: "输入本地页面或软件名称",
    });
    const palette = within(dialog).getByTestId("command-palette");
    const previewBtn = within(dialog).getByRole("button", {
      name: "从剪贴板预览 Codex 配置",
    });

    expect(previewBtn).toBeVisible();
    expect(dialog).toHaveTextContent("OpenAI 官方地址");
    expect(dialog).toHaveTextContent("OPENAI_API_KEY");
    expect(dialog).toHaveTextContent("OPENAI_BASE_URL");
    expect(dialog).toHaveTextContent("OPENAI_MODEL");
    expect(dialog).toHaveTextContent("仅在本机处理");
    expect(dialog).toHaveTextContent("不发送");

    // Zero calls on mount/open or normal typing
    await user.type(input, "Codex");
    expect(port.begin).not.toHaveBeenCalled();
    expect(port.preview).not.toHaveBeenCalled();

    // Prevent paste / drop / dragover on input AND palette container without reading clipboardData/dataTransfer
    const throwingGetter = () => {
      throw new Error("must not access clipboardData or dataTransfer");
    };

    const pasteEvent = new Event("paste", { bubbles: true, cancelable: true });
    Object.defineProperty(pasteEvent, "clipboardData", { get: throwingGetter });
    act(() => {
      input.dispatchEvent(pasteEvent);
    });
    expect(pasteEvent.defaultPrevented).toBe(true);
    expect(input).toHaveValue("");
    expect(within(dialog).getByRole("alert")).toHaveTextContent("阻止粘贴");

    const dropEvent = new Event("drop", { bubbles: true, cancelable: true });
    Object.defineProperty(dropEvent, "dataTransfer", { get: throwingGetter });
    act(() => {
      input.dispatchEvent(dropEvent);
    });
    expect(dropEvent.defaultPrevented).toBe(true);
    expect(within(dialog).getByRole("alert")).toHaveTextContent("阻止拖放");

    const dragOverEvent = new Event("dragover", {
      bubbles: true,
      cancelable: true,
    });
    Object.defineProperty(dragOverEvent, "dataTransfer", {
      get: throwingGetter,
    });
    act(() => {
      input.dispatchEvent(dragOverEvent);
    });
    expect(dragOverEvent.defaultPrevented).toBe(true);

    // Container-level drop/dragover/paste must also be prevented
    const containerDrop = new Event("drop", {
      bubbles: true,
      cancelable: true,
    });
    Object.defineProperty(containerDrop, "dataTransfer", {
      get: throwingGetter,
    });
    act(() => {
      palette.dispatchEvent(containerDrop);
    });
    expect(containerDrop.defaultPrevented).toBe(true);

    const containerDragOver = new Event("dragover", {
      bubbles: true,
      cancelable: true,
    });
    act(() => {
      palette.dispatchEvent(containerDragOver);
    });
    expect(containerDragOver.defaultPrevented).toBe(true);

    // beforeinput insertFromPaste / insertFromDrop must be prevented; insertText allowed
    for (const inputType of [
      "insertFromPaste",
      "insertFromPasteAsQuotation",
      "insertFromDrop",
    ]) {
      const beforeInput = new Event("beforeinput", {
        bubbles: true,
        cancelable: true,
      });
      Object.defineProperty(beforeInput, "inputType", { value: inputType });
      Object.defineProperty(beforeInput, "dataTransfer", {
        get: throwingGetter,
      });
      act(() => {
        input.dispatchEvent(beforeInput);
      });
      expect(beforeInput.defaultPrevented).toBe(true);
    }

    const normalBeforeInput = new Event("beforeinput", {
      bubbles: true,
      cancelable: true,
    });
    Object.defineProperty(normalBeforeInput, "inputType", {
      value: "insertText",
    });
    act(() => {
      input.dispatchEvent(normalBeforeInput);
    });
    expect(normalBeforeInput.defaultPrevented).toBe(false);

    expect(clipboardReadSpy).not.toHaveBeenCalled();
    expect(port.begin).not.toHaveBeenCalled();
    expect(port.preview).not.toHaveBeenCalled();
    expect(port.getReceipts).not.toHaveBeenCalled();
  });

  it("renders three-line summary and redacted diff for create and reuse without leaking ticket/orderId, and confirms only once", async () => {
    const user = userEvent.setup();
    const applyDeferred = createDeferred<PaletteImportApplyResult>();
    const port = makeDesktopPort({
      preview: vi.fn(async (ticket) =>
        makePreview({ ticket, disposition: "create", model: "gpt-5.4" }),
      ),
      apply: vi.fn(() => applyDeferred.promise),
    });

    renderPalette({ paletteImport: port });
    const dialog = await screen.findByRole("dialog", {
      name: "全局导航与命令",
    });

    // Pure keyboard navigation: Tab from search input to preview button, press Enter
    const input = within(dialog).getByRole("combobox", {
      name: "输入本地页面或软件名称",
    });
    expect(input).toHaveFocus();
    await user.tab();
    const previewBtn = within(dialog).getByRole("button", {
      name: "从剪贴板预览 Codex 配置",
    });
    expect(previewBtn).toHaveFocus();
    await user.keyboard("{Enter}");

    const summary = await within(dialog).findByTestId(
      "change-plan-three-line-summary",
    );
    expect(
      within(summary).getByRole("heading", { name: "本次变更摘要" }),
    ).toHaveFocus();
    await user.tab();
    expect(within(dialog).getByRole("button", { name: "取消" })).toHaveFocus();
    expect(summary).toHaveTextContent("仅影响本机 Codex 全局");
    expect(summary).toHaveTextContent("新增");
    expect(summary).toHaveTextContent("API Key");
    expect(summary).toHaveTextContent("无额外工具授权");
    expect(summary).toHaveTextContent("api.openai.com/v1");
    expect(summary).toHaveTextContent("gpt-5.4");
    expect(summary).toHaveTextContent("后续使用可能由该密钥计费");
    expect(summary).toHaveTextContent("未联网试调");

    // Opaque ticket / orderId must never leak into visible DOM text
    expect(dialog.textContent).not.toContain(TICKET_1);
    expect(dialog.textContent).not.toContain(ORDER_1);

    // Navigation listbox remains intact
    expect(
      within(dialog).getByRole("listbox", { name: "本地导航候选项" }),
    ).toBeVisible();

    const confirmBtn = within(dialog).getByRole("button", {
      name: /确认新增并切换 Codex 配置/,
    });
    await user.click(confirmBtn);
    // Second rapid click must not trigger a second write
    fireEvent.click(confirmBtn);
    expect(port.apply).toHaveBeenCalledTimes(1);
    expect(port.apply).toHaveBeenCalledWith({
      ticket: TICKET_1,
      orderId: ORDER_1,
    });

    await act(async () => {
      applyDeferred.resolve({ orderId: ORDER_1, status: "saved" });
      await applyDeferred.promise;
    });

    await waitFor(() => {
      expect(dialog).toHaveTextContent("已保存本机 Codex 配置");
    });
    expect(dialog).toHaveTextContent("gpt-5.4");
    expect(dialog).toHaveTextContent("api.openai.com/v1");
    // After confirmation is sent, no write or retry button remains
    expect(
      within(dialog).queryByRole("button", { name: /确认/ }),
    ).not.toBeInTheDocument();
    expect(
      within(dialog).queryByRole("button", { name: "从剪贴板预览 Codex 配置" }),
    ).not.toBeInTheDocument();
    expect(port.cancel).not.toHaveBeenCalled();
  });

  it("shows reuse copy for reuse disposition and omits confirmation for unchanged disposition", async () => {
    const user = userEvent.setup();
    const reusePort = makeDesktopPort({
      preview: vi.fn(async (ticket) =>
        makePreview({ ticket, disposition: "reuse", model: "gpt-5-mini" }),
      ),
    });

    const first = renderPalette({ paletteImport: reusePort });
    const dialog = await screen.findByRole("dialog", {
      name: "全局导航与命令",
    });
    await user.click(
      within(dialog).getByRole("button", { name: "从剪贴板预览 Codex 配置" }),
    );
    const summary = await within(dialog).findByTestId(
      "change-plan-three-line-summary",
    );
    expect(summary).toHaveTextContent("优先复用现有完全匹配来源并切换");
    expect(summary).toHaveTextContent("gpt-5-mini");
    expect(
      within(dialog).getByRole("button", { name: /确认复用并切换 Codex 配置/ }),
    ).toBeVisible();
    first.view.unmount();

    const unchangedPort = makeDesktopPort({
      preview: vi.fn(async (ticket) =>
        makePreview({ ticket, disposition: "unchanged", model: "gpt-4o" }),
      ),
    });
    renderPalette({ paletteImport: unchangedPort });
    const dialog2 = await screen.findByRole("dialog", {
      name: "全局导航与命令",
    });
    await user.click(
      within(dialog2).getByRole("button", { name: "从剪贴板预览 Codex 配置" }),
    );
    await within(dialog2).findByTestId("change-plan-three-line-summary");
    expect(dialog2).toHaveTextContent("已一致");
    expect(
      within(dialog2).queryByRole("button", { name: /确认/ }),
    ).not.toBeInTheDocument();
    await waitFor(() => {
      expect(unchangedPort.cancel).toHaveBeenCalledWith(TICKET_1);
    });
  });

  it("shows static notice without backend data on preview/apply rejection, and prompts record check without auto-retry on disconnect or review", async () => {
    const user = userEvent.setup();

    // 1. Preview rejected with sensitive backend string
    const rejectedPreviewPort = makeDesktopPort({
      preview: vi.fn(async () => {
        throw new Error("backend raw secret sk-proj-should-never-appear");
      }),
    });
    const r1 = renderPalette({ paletteImport: rejectedPreviewPort });
    const d1 = await screen.findByRole("dialog", { name: "全局导航与命令" });
    await user.click(
      within(d1).getByRole("button", { name: "从剪贴板预览 Codex 配置" }),
    );
    await waitFor(() => {
      expect(within(d1).getByRole("alert")).toHaveTextContent(
        "未能从剪贴板识别",
      );
    });
    expect(within(d1).getByRole("alert").parentElement).toHaveFocus();
    expect(d1.textContent).not.toContain("should-never-appear");
    expect(rejectedPreviewPort.cancel).toHaveBeenCalledWith(TICKET_1);
    r1.view.unmount();

    // 2. Apply disconnected -> verify existing records, never auto-retry, never claim saved
    const disconnectedPort = makeDesktopPort({
      apply: vi.fn(async () => {
        throw new PaletteImportPortError("disconnected");
      }),
    });
    const r2 = renderPalette({ paletteImport: disconnectedPort });
    const d2 = await screen.findByRole("dialog", { name: "全局导航与命令" });
    await user.click(
      within(d2).getByRole("button", { name: "从剪贴板预览 Codex 配置" }),
    );
    const confirm2 = await within(d2).findByRole("button", {
      name: /确认新增并切换 Codex 配置/,
    });
    await user.click(confirm2);
    await waitFor(() => {
      expect(d2).toHaveTextContent("核对已有记录");
    });
    expect(d2.textContent).not.toContain("已保存本机 Codex 配置");
    expect(d2.textContent).not.toContain("已生效");
    expect(disconnectedPort.apply).toHaveBeenCalledTimes(1);
    expect(
      within(d2).queryByRole("button", { name: /重试|确认/ }),
    ).not.toBeInTheDocument();
    r2.view.unmount();

    // 3. Apply returns "review" -> verify existing records, never claim saved
    const reviewPort = makeDesktopPort({
      apply: vi.fn(async ({ orderId }) => ({
        orderId,
        status: "review" as const,
      })),
    });
    const r3 = renderPalette({ paletteImport: reviewPort });
    const d3 = await screen.findByRole("dialog", { name: "全局导航与命令" });
    await user.click(
      within(d3).getByRole("button", { name: "从剪贴板预览 Codex 配置" }),
    );
    await user.click(
      await within(d3).findByRole("button", {
        name: /确认新增并切换 Codex 配置/,
      }),
    );
    await waitFor(() => {
      expect(d3).toHaveTextContent("核对已有记录");
    });
    expect(d3.textContent).not.toContain("已保存本机 Codex 配置");
    r3.view.unmount();

    // 4. Apply returns "rejected" -> static notice, no write button
    const rejectedApplyPort = makeDesktopPort({
      apply: vi.fn(async ({ orderId }) => ({
        orderId,
        status: "rejected" as const,
      })),
    });
    const r4 = renderPalette({ paletteImport: rejectedApplyPort });
    const d4 = await screen.findByRole("dialog", { name: "全局导航与命令" });
    await user.click(
      within(d4).getByRole("button", { name: "从剪贴板预览 Codex 配置" }),
    );
    await user.click(
      await within(d4).findByRole("button", {
        name: /确认新增并切换 Codex 配置/,
      }),
    );
    await waitFor(() => {
      expect(within(d4).getByRole("alert")).toHaveTextContent("已被拒绝");
    });
    expect(
      within(d4).queryByRole("button", { name: /确认/ }),
    ).not.toBeInTheDocument();
    r4.view.unmount();
  });

  it("closes confirmation and releases ticket after 60s expiry", async () => {
    vi.useFakeTimers();
    const port = makeDesktopPort({
      preview: vi.fn(async (ticket) =>
        makePreview({ ticket, expiresAt: Date.now() + 60_000 }),
      ),
    });

    renderPalette({ paletteImport: port });
    const dialog = screen.getByRole("dialog", { name: "全局导航与命令" });
    fireEvent.click(
      within(dialog).getByRole("button", { name: "从剪贴板预览 Codex 配置" }),
    );

    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(
      within(dialog).getByRole("button", { name: /确认新增并切换 Codex 配置/ }),
    ).toBeVisible();

    await act(async () => {
      vi.advanceTimersByTime(60_000);
      await Promise.resolve();
    });

    expect(
      within(dialog).queryByRole("button", {
        name: /确认新增并切换 Codex 配置/,
      }),
    ).not.toBeInTheDocument();
    expect(dialog).toHaveTextContent("已过期");
    expect(port.cancel).toHaveBeenCalledTimes(1);
    expect(port.cancel).toHaveBeenCalledWith(TICKET_1);
    expect(port.apply).not.toHaveBeenCalled();
  });

  it("releases ticket on cancel, close, window blur, unmount, and late begin/preview responses", async () => {
    const user = userEvent.setup();

    // 1. Cancel click
    const cancelPort = makeDesktopPort();
    const c1 = renderPalette({ paletteImport: cancelPort });
    const d1 = await screen.findByRole("dialog", { name: "全局导航与命令" });
    await user.click(
      within(d1).getByRole("button", { name: "从剪贴板预览 Codex 配置" }),
    );
    await within(d1).findByTestId("change-plan-three-line-summary");
    await user.click(within(d1).getByRole("button", { name: "取消" }));
    expect(cancelPort.cancel).toHaveBeenCalledTimes(1);
    expect(cancelPort.cancel).toHaveBeenCalledWith(TICKET_1);
    c1.view.unmount();

    // 2. Dialog close (open -> false)
    const closePort = makeDesktopPort();
    const c2 = renderPalette({ paletteImport: closePort });
    const d2 = await screen.findByRole("dialog", { name: "全局导航与命令" });
    await user.click(
      within(d2).getByRole("button", { name: "从剪贴板预览 Codex 配置" }),
    );
    await within(d2).findByTestId("change-plan-three-line-summary");
    c2.rerenderOpen(false);
    await waitFor(() => {
      expect(closePort.cancel).toHaveBeenCalledTimes(1);
      expect(closePort.cancel).toHaveBeenCalledWith(TICKET_1);
    });
    c2.view.unmount();

    // 3. Window blur closes confirmation and releases ticket
    const blurPort = makeDesktopPort();
    const c3 = renderPalette({ paletteImport: blurPort });
    const d3 = await screen.findByRole("dialog", { name: "全局导航与命令" });
    await user.click(
      within(d3).getByRole("button", { name: "从剪贴板预览 Codex 配置" }),
    );
    await within(d3).findByTestId("change-plan-three-line-summary");
    act(() => {
      window.dispatchEvent(new Event("blur"));
    });
    await waitFor(() => {
      expect(blurPort.cancel).toHaveBeenCalledTimes(1);
      expect(blurPort.cancel).toHaveBeenCalledWith(TICKET_1);
    });
    expect(
      within(d3).queryByTestId("change-plan-three-line-summary"),
    ).not.toBeInTheDocument();
    c3.view.unmount();

    // 4. Unmount releases ticket
    const unmountPort = makeDesktopPort();
    const c4 = renderPalette({ paletteImport: unmountPort });
    const d4 = await screen.findByRole("dialog", { name: "全局导航与命令" });
    await user.click(
      within(d4).getByRole("button", { name: "从剪贴板预览 Codex 配置" }),
    );
    await within(d4).findByTestId("change-plan-three-line-summary");
    c4.view.unmount();
    expect(unmountPort.cancel).toHaveBeenCalledTimes(1);
    expect(unmountPort.cancel).toHaveBeenCalledWith(TICKET_1);

    // 5. Late begin() resolution after close cleans up the late ticket and never calls preview
    const lateBegin = createDeferred<string>();
    const lateBeginPort = makeDesktopPort({
      begin: vi.fn(() => lateBegin.promise),
    });
    const c5 = renderPalette({ paletteImport: lateBeginPort });
    const d5 = await screen.findByRole("dialog", { name: "全局导航与命令" });
    await user.click(
      within(d5).getByRole("button", { name: "从剪贴板预览 Codex 配置" }),
    );
    c5.rerenderOpen(false);
    await act(async () => {
      lateBegin.resolve(TICKET_2);
      await lateBegin.promise;
    });
    await waitFor(() => {
      expect(lateBeginPort.cancel).toHaveBeenCalledTimes(1);
      expect(lateBeginPort.cancel).toHaveBeenCalledWith(TICKET_2);
    });
    expect(lateBeginPort.preview).not.toHaveBeenCalled();
    c5.view.unmount();

    // 6. Late preview() resolution after window blur does not reopen confirmation and releases ticket once
    const latePreview = createDeferred<PaletteImportPreview>();
    const latePreviewPort = makeDesktopPort({
      preview: vi.fn(() => latePreview.promise),
    });
    const c6 = renderPalette({ paletteImport: latePreviewPort });
    const d6 = await screen.findByRole("dialog", { name: "全局导航与命令" });
    await user.click(
      within(d6).getByRole("button", { name: "从剪贴板预览 Codex 配置" }),
    );
    await waitFor(() => {
      expect(latePreviewPort.preview).toHaveBeenCalledWith(TICKET_1);
    });
    act(() => {
      window.dispatchEvent(new Event("blur"));
    });
    expect(latePreviewPort.cancel).toHaveBeenCalledTimes(1);
    expect(latePreviewPort.cancel).toHaveBeenCalledWith(TICKET_1);

    await act(async () => {
      latePreview.resolve(makePreview({ ticket: TICKET_1 }));
      await latePreview.promise;
    });
    expect(
      within(d6).queryByTestId("change-plan-three-line-summary"),
    ).not.toBeInTheDocument();
    expect(latePreviewPort.cancel).toHaveBeenCalledTimes(1);
    c6.view.unmount();

    // 7. document.hidden visibilitychange releases ticket and closes confirmation
    const hiddenPort = makeDesktopPort();
    const c7 = renderPalette({ paletteImport: hiddenPort });
    const d7 = await screen.findByRole("dialog", { name: "全局导航与命令" });
    await user.click(
      within(d7).getByRole("button", { name: "从剪贴板预览 Codex 配置" }),
    );
    await within(d7).findByTestId("change-plan-three-line-summary");
    const originalHidden = Object.getOwnPropertyDescriptor(
      Document.prototype,
      "hidden",
    );
    Object.defineProperty(document, "hidden", {
      configurable: true,
      get: () => true,
    });
    try {
      act(() => {
        document.dispatchEvent(new Event("visibilitychange"));
      });
      await waitFor(() => {
        expect(hiddenPort.cancel).toHaveBeenCalledTimes(1);
        expect(hiddenPort.cancel).toHaveBeenCalledWith(TICKET_1);
      });
      expect(
        within(d7).queryByTestId("change-plan-three-line-summary"),
      ).not.toBeInTheDocument();
    } finally {
      if (originalHidden) {
        Object.defineProperty(document, "hidden", originalHidden);
      } else {
        Reflect.deleteProperty(document, "hidden");
      }
      c7.view.unmount();
    }

    // 8. Re-clicking preview while an older preview is open releases the first ticket cleanly
    let beginCount = 0;
    const rePreviewPort = makeDesktopPort({
      begin: vi.fn(async () => (++beginCount === 1 ? TICKET_1 : TICKET_2)),
      preview: vi.fn(async (ticket) =>
        makePreview({
          ticket,
          model: ticket === TICKET_1 ? "gpt-5.4" : "gpt-5.5",
        }),
      ),
    });
    const c8 = renderPalette({ paletteImport: rePreviewPort });
    const d8 = await screen.findByRole("dialog", { name: "全局导航与命令" });
    await user.click(
      within(d8).getByRole("button", { name: "从剪贴板预览 Codex 配置" }),
    );
    await within(d8).findByTestId("change-plan-three-line-summary");
    expect(d8).toHaveTextContent("gpt-5.4");
    await user.click(
      within(d8).getByRole("button", { name: "从剪贴板预览 Codex 配置" }),
    );
    await waitFor(() => {
      expect(rePreviewPort.cancel).toHaveBeenCalledTimes(1);
      expect(rePreviewPort.cancel).toHaveBeenCalledWith(TICKET_1);
      expect(d8).toHaveTextContent("gpt-5.5");
    });
    c8.view.unmount();
    expect(rePreviewPort.cancel).toHaveBeenCalledWith(TICKET_2);
  });

  it("matches only the current disconnected orderId on explicit click, shows other records strictly as history with Unix-second times, and never claims live effect or auto-writes", async () => {
    const user = userEvent.setup();
    const receipts: PaletteImportReceipt[] = [
      { orderId: ORDER_2, createdAt: RECEIPT_TS_2, status: "rejected" },
      { orderId: ORDER_1, createdAt: RECEIPT_TS_1, status: "saved" },
      { orderId: ORDER_3, createdAt: RECEIPT_TS_3, status: "review" },
    ];
    const port = makeDesktopPort({
      apply: vi.fn(async () => {
        throw new PaletteImportPortError("disconnected");
      }),
      getReceipts: vi.fn(async () => receipts),
    });

    renderPalette({ paletteImport: port });
    const dialog = await screen.findByRole("dialog", {
      name: "全局导航与命令",
    });

    await user.click(
      within(dialog).getByRole("button", { name: "从剪贴板预览 Codex 配置" }),
    );
    await user.click(
      await within(dialog).findByRole("button", {
        name: /确认新增并切换 Codex 配置/,
      }),
    );

    const checkBtn = await within(dialog).findByRole("button", {
      name: "核对导入记录",
    });
    expect(checkBtn).toHaveFocus();
    // Must not auto-call getReceipts on disconnect
    expect(port.getReceipts).not.toHaveBeenCalled();

    await user.click(checkBtn);

    const matched = await within(dialog).findByTestId(
      "palette-import-receipt-matched",
    );
    expect(port.getReceipts).toHaveBeenCalledTimes(1);
    expect(matched).toHaveAttribute("data-status", "saved");
    expect(matched).toHaveTextContent("本次提交确认结果");
    expect(matched).toHaveTextContent("已确认保存");
    const matchedTime = matched.querySelector("time");
    expect(matchedTime).not.toBeNull();
    expect(matchedTime).toHaveAttribute("dateTime", "2025-12-13T08:00:00.000Z");
    expect(matchedTime?.textContent).toContain("2025");

    const history = within(dialog).getByTestId(
      "palette-import-receipt-history",
    );
    const historyRows = within(history).getAllByRole("listitem");
    expect(historyRows).toHaveLength(2);
    expect(historyRows[0]).toHaveAttribute("data-status", "rejected");
    expect(historyRows[0]).toHaveTextContent("已拒绝");
    expect(historyRows[0].querySelector("time")).toHaveAttribute(
      "dateTime",
      "2025-12-13T07:58:20.000Z",
    );
    expect(historyRows[1]).toHaveAttribute("data-status", "review");
    expect(historyRows[1]).toHaveTextContent("待核对");
    expect(historyRows[1].querySelector("time")).toHaveAttribute(
      "dateTime",
      "2025-12-13T07:56:40.000Z",
    );

    const receiptsPanel = within(dialog).getByTestId("palette-import-receipts");
    expect(receiptsPanel).toContainElement(
      document.activeElement as HTMLElement,
    );
    expect(receiptsPanel).toHaveTextContent("当前项目");
    expect(receiptsPanel).toHaveTextContent("Codex");
    expect(receiptsPanel.textContent).not.toContain("已生效");
    expect(receiptsPanel.textContent).not.toContain("实时生效");
    expect(dialog.textContent).not.toContain(ORDER_1);
    expect(dialog.textContent).not.toContain(ORDER_2);
    expect(dialog.textContent).not.toContain(ORDER_3);
    expect(port.apply).toHaveBeenCalledTimes(1);
    expect(
      within(dialog).queryByRole("button", { name: /重试|确认/ }),
    ).not.toBeInTheDocument();
  });

  it("never mistakes another order's receipt for a disconnected submission and explains empty receipts do not mean unsubmitted", async () => {
    const user = userEvent.setup();

    // 1. Disconnected ORDER_1, backend only has ORDER_2 ("saved")
    const otherOrderPort = makeDesktopPort({
      apply: vi.fn(async () => {
        throw new PaletteImportPortError("disconnected");
      }),
      getReceipts: vi.fn(async () => [
        { orderId: ORDER_2, createdAt: RECEIPT_TS_2, status: "saved" as const },
      ]),
    });

    const r1 = renderPalette({ paletteImport: otherOrderPort });
    const d1 = await screen.findByRole("dialog", { name: "全局导航与命令" });
    await user.click(
      within(d1).getByRole("button", { name: "从剪贴板预览 Codex 配置" }),
    );
    await user.click(
      await within(d1).findByRole("button", {
        name: /确认新增并切换 Codex 配置/,
      }),
    );
    await user.click(
      await within(d1).findByRole("button", { name: "核对导入记录" }),
    );

    const panel1 = await within(d1).findByTestId("palette-import-receipts");
    expect(
      within(d1).queryByTestId("palette-import-receipt-matched"),
    ).not.toBeInTheDocument();
    expect(panel1).toHaveTextContent("未找到本次提交的对应记录");
    expect(panel1).toHaveTextContent("没有记录不代表本次未提交");
    expect(panel1).toHaveTextContent("其他近期历史记录");
    const history1 = within(d1).getByTestId("palette-import-receipt-history");
    expect(within(history1).getAllByRole("listitem")).toHaveLength(1);
    expect(otherOrderPort.apply).toHaveBeenCalledTimes(1);
    r1.view.unmount();

    // 2. Disconnected ORDER_1, backend returns []
    const emptyPort = makeDesktopPort({
      apply: vi.fn(async () => {
        throw new PaletteImportPortError("disconnected");
      }),
      getReceipts: vi.fn(async () => []),
    });

    const r2 = renderPalette({ paletteImport: emptyPort });
    const d2 = await screen.findByRole("dialog", { name: "全局导航与命令" });
    await user.click(
      within(d2).getByRole("button", { name: "从剪贴板预览 Codex 配置" }),
    );
    await user.click(
      await within(d2).findByRole("button", {
        name: /确认新增并切换 Codex 配置/,
      }),
    );
    await user.click(
      await within(d2).findByRole("button", { name: "核对导入记录" }),
    );

    const panel2 = await within(d2).findByTestId("palette-import-receipts");
    expect(
      within(d2).queryByTestId("palette-import-receipt-matched"),
    ).not.toBeInTheDocument();
    expect(
      within(d2).queryByTestId("palette-import-receipt-history"),
    ).not.toBeInTheDocument();
    expect(panel2).toHaveTextContent("没有记录不代表本次未提交");
    expect(emptyPort.apply).toHaveBeenCalledTimes(1);
    r2.view.unmount();
  });

  it("supports explicit post-restart receipt check via keyboard without treating history rows as a current submission", async () => {
    const user = userEvent.setup();
    const port = makeDesktopPort({
      getReceipts: vi
        .fn<PaletteImportPort["getReceipts"]>()
        .mockResolvedValueOnce([])
        .mockResolvedValueOnce([
          { orderId: ORDER_2, createdAt: RECEIPT_TS_1, status: "saved" },
          { orderId: ORDER_3, createdAt: RECEIPT_TS_2, status: "review" },
        ]),
    });

    renderPalette({ paletteImport: port });
    const dialog = await screen.findByRole("dialog", {
      name: "全局导航与命令",
    });

    // Keyboard Tab order: input -> preview button -> receipt check button
    const input = within(dialog).getByRole("combobox", {
      name: "输入本地页面或软件名称",
    });
    expect(input).toHaveFocus();
    await user.tab();
    expect(
      within(dialog).getByRole("button", { name: "从剪贴板预览 Codex 配置" }),
    ).toHaveFocus();
    await user.tab();
    const checkBtn = within(dialog).getByRole("button", {
      name: "核对导入记录",
    });
    expect(checkBtn).toHaveFocus();
    expect(port.getReceipts).not.toHaveBeenCalled();

    // First click: empty list still states no record != unsubmitted
    await user.keyboard("{Enter}");
    const emptyPanel = await within(dialog).findByTestId(
      "palette-import-receipts",
    );
    expect(emptyPanel).toHaveTextContent("没有记录不代表之前未提交");
    expect(
      within(dialog).queryByTestId("palette-import-receipt-matched"),
    ).not.toBeInTheDocument();

    // Second click: history rows shown strictly as history, never as matched
    await user.click(checkBtn);
    const history = await within(dialog).findByTestId(
      "palette-import-receipt-history",
    );
    expect(
      within(dialog).queryByTestId("palette-import-receipt-matched"),
    ).not.toBeInTheDocument();
    expect(within(history).getAllByRole("listitem")).toHaveLength(2);
    expect(dialog.textContent).not.toContain(ORDER_2);
    expect(dialog.textContent).not.toContain(ORDER_3);
    expect(dialog.textContent).not.toContain("已生效");
    expect(port.begin).not.toHaveBeenCalled();
    expect(port.preview).not.toHaveBeenCalled();
    expect(port.apply).not.toHaveBeenCalled();
  });

  it("rejects protocol errors, read failures, and delayed or candidate-switched receipt responses without auto-writing", async () => {
    const user = userEvent.setup();

    // 1. Read failure hides native error message and never auto-writes
    const failedPort = makeDesktopPort({
      getReceipts: vi.fn(async () => {
        throw new Error("sqlite error sk-proj-never-leak-receipt");
      }),
    });
    const r1 = renderPalette({ paletteImport: failedPort });
    const d1 = await screen.findByRole("dialog", { name: "全局导航与命令" });
    await user.click(within(d1).getByRole("button", { name: "核对导入记录" }));
    await waitFor(() => {
      expect(within(d1).getByRole("alert")).toHaveTextContent(
        "无法读取导入记录",
      );
    });
    expect(within(d1).getByRole("alert").parentElement).toHaveFocus();
    expect(d1.textContent).not.toContain("never-leak-receipt");
    expect(failedPort.apply).not.toHaveBeenCalled();
    r1.view.unmount();

    // 2. Malformed protocol payload returned directly by port is rejected in UI
    const badProtocolPort = makeDesktopPort({
      getReceipts: vi.fn(
        async () =>
          [
            {
              orderId: ORDER_1,
              createdAt: 0,
              status: "saved",
              apiKey: "sk-proj-bad-payload",
            },
          ] as unknown as PaletteImportReceipt[],
      ),
    });
    const r2 = renderPalette({ paletteImport: badProtocolPort });
    const d2 = await screen.findByRole("dialog", { name: "全局导航与命令" });
    await user.click(within(d2).getByRole("button", { name: "核对导入记录" }));
    await waitFor(() => {
      expect(within(d2).getByRole("alert")).toHaveTextContent("格式异常");
    });
    expect(
      within(d2).queryByTestId("palette-import-receipts"),
    ).not.toBeInTheDocument();
    expect(d2.textContent).not.toContain("bad-payload");
    expect(badProtocolPort.apply).not.toHaveBeenCalled();
    r2.view.unmount();

    // 3. Delayed receipt response is ignored after candidate switch (preview 1 -> preview 2)
    let beginCount = 0;
    const staleCandidateReceipt = createDeferred<PaletteImportReceipt[]>();
    const switchPort = makeDesktopPort({
      begin: vi.fn(async () => (++beginCount === 1 ? TICKET_1 : TICKET_2)),
      preview: vi.fn(async (ticket) =>
        makePreview({
          ticket,
          orderId: ticket === TICKET_1 ? ORDER_1 : ORDER_2,
          model: ticket === TICKET_1 ? "gpt-5.4" : "gpt-5.5",
        }),
      ),
      getReceipts: vi.fn(() => staleCandidateReceipt.promise),
    });
    const r3 = renderPalette({ paletteImport: switchPort });
    const d3 = await screen.findByRole("dialog", { name: "全局导航与命令" });
    await user.click(
      within(d3).getByRole("button", { name: "从剪贴板预览 Codex 配置" }),
    );
    await within(d3).findByTestId("change-plan-three-line-summary");
    expect(d3).toHaveTextContent("gpt-5.4");

    await user.click(within(d3).getByRole("button", { name: "核对导入记录" }));
    expect(switchPort.getReceipts).toHaveBeenCalledTimes(1);

    // Switch candidate while receipt read is still pending
    await user.click(
      within(d3).getByRole("button", { name: "从剪贴板预览 Codex 配置" }),
    );
    await waitFor(() => {
      expect(d3).toHaveTextContent("gpt-5.5");
    });

    await act(async () => {
      staleCandidateReceipt.resolve([
        { orderId: ORDER_1, createdAt: RECEIPT_TS_1, status: "saved" },
      ]);
      await staleCandidateReceipt.promise;
    });

    expect(
      within(d3).queryByTestId("palette-import-receipts"),
    ).not.toBeInTheDocument();
    expect(switchPort.apply).not.toHaveBeenCalled();
    r3.view.unmount();

    // 4. Delayed receipt response from before dialog close/reopen does not overwrite newer read
    const slowOldRead = createDeferred<PaletteImportReceipt[]>();
    const fastNewRead = createDeferred<PaletteImportReceipt[]>();
    let readCall = 0;
    const delayedPort = makeDesktopPort({
      getReceipts: vi.fn(() =>
        ++readCall === 1 ? slowOldRead.promise : fastNewRead.promise,
      ),
    });
    const r4 = renderPalette({ paletteImport: delayedPort });
    const d4 = await screen.findByRole("dialog", { name: "全局导航与命令" });
    await user.click(within(d4).getByRole("button", { name: "核对导入记录" }));
    r4.rerenderOpen(false);
    r4.rerenderOpen(true);

    const d4Reopened = await screen.findByRole("dialog", {
      name: "全局导航与命令",
    });
    await user.click(
      within(d4Reopened).getByRole("button", { name: "核对导入记录" }),
    );
    await act(async () => {
      fastNewRead.resolve([
        { orderId: ORDER_3, createdAt: RECEIPT_TS_3, status: "review" },
      ]);
      await fastNewRead.promise;
    });
    const freshHistory = await within(d4Reopened).findByTestId(
      "palette-import-receipt-history",
    );
    expect(within(freshHistory).getAllByRole("listitem")).toHaveLength(1);
    expect(freshHistory).toHaveTextContent("待核对");

    // Now the stale first request resolves with a different row and must be ignored
    await act(async () => {
      slowOldRead.resolve([
        { orderId: ORDER_1, createdAt: RECEIPT_TS_1, status: "saved" },
        { orderId: ORDER_2, createdAt: RECEIPT_TS_2, status: "rejected" },
      ]);
      await slowOldRead.promise;
    });
    expect(within(freshHistory).getAllByRole("listitem")).toHaveLength(1);
    expect(freshHistory).toHaveTextContent("待核对");
    expect(freshHistory).not.toHaveTextContent("已确认保存");
    expect(delayedPort.apply).not.toHaveBeenCalled();
    r4.view.unmount();

    // 5. Delayed receipt read started during preview is rejected once user confirms apply
    const preConfirmReceipt = createDeferred<PaletteImportReceipt[]>();
    const confirmRacePort = makeDesktopPort({
      apply: vi.fn(async () => {
        throw new PaletteImportPortError("disconnected");
      }),
      getReceipts: vi.fn(() => preConfirmReceipt.promise),
    });
    const r5 = renderPalette({ paletteImport: confirmRacePort });
    const d5 = await screen.findByRole("dialog", { name: "全局导航与命令" });
    await user.click(
      within(d5).getByRole("button", { name: "从剪贴板预览 Codex 配置" }),
    );
    await within(d5).findByTestId("change-plan-three-line-summary");
    await user.click(within(d5).getByRole("button", { name: "核对导入记录" }));
    await user.click(
      within(d5).getByRole("button", { name: /确认新增并切换 Codex 配置/ }),
    );
    await waitFor(() => {
      expect(d5).toHaveTextContent("提交期间连接中断");
    });
    await act(async () => {
      preConfirmReceipt.resolve([
        { orderId: ORDER_1, createdAt: RECEIPT_TS_1, status: "saved" },
      ]);
      await preConfirmReceipt.promise;
    });
    expect(
      within(d5).queryByTestId("palette-import-receipts"),
    ).not.toBeInTheDocument();
    expect(confirmRacePort.apply).toHaveBeenCalledTimes(1);
    r5.view.unmount();
  });
});
