import { readFileSync } from "node:fs";
import path from "node:path";

import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import {
  PersonaWriteTree,
  type WriteBranch,
  type WriteTreeProps,
} from "@/pages/prompts/PersonaWriteTree";

const writeTreeCss = readFileSync(
  path.resolve(process.cwd(), "src/pages/prompts/persona-write-tree.css"),
  "utf8",
);

function makeBranch(overrides: Partial<WriteBranch> = {}): WriteBranch {
  return {
    id: "branch-1",
    title: "编程风格偏好",
    status: "running",
    elapsedMs: 1200,
    steps: [
      { label: "核对原有内容", status: "done" },
      { label: "写入通用指令", status: "active" },
    ],
    summary: "",
    paths: ["/Users/demo/.codex/AGENTS.md"],
    verifiedPaths: [],
    ...overrides,
  };
}

function renderTree(overrides: Partial<WriteTreeProps> = {}) {
  const props: WriteTreeProps = {
    branches: [makeBranch()],
    intent: "把这 2 条偏好写入 Codex",
    phase: "running",
    onStop: vi.fn(),
    onRetry: vi.fn(),
    ...overrides,
  };
  return {
    ...render(<PersonaWriteTree {...props} />),
    props,
  };
}

function mockReducedMotion(matches: boolean): () => void {
  const original = window.matchMedia;
  const listeners = new Set<() => void>();
  window.matchMedia = vi.fn((query: string) => ({
    matches: query === "(prefers-reduced-motion: reduce)" ? matches : false,
    media: query,
    onchange: null,
    addEventListener: (
      _event: string,
      listener: EventListenerOrEventListenerObject,
    ) => {
      if (typeof listener === "function") listeners.add(listener as () => void);
    },
    removeEventListener: (
      _event: string,
      listener: EventListenerOrEventListenerObject,
    ) => {
      if (typeof listener === "function")
        listeners.delete(listener as () => void);
    },
    addListener: () => undefined,
    removeListener: () => undefined,
    dispatchEvent: () => false,
  })) as unknown as typeof window.matchMedia;
  return () => {
    window.matchMedia = original;
  };
}

afterEach(() => {
  vi.useRealTimers();
});

describe("PersonaWriteTree", () => {
  it("renders inline without creating its own dialog, deduplicates shared file counts, and formats coordinator elapsedMs", () => {
    const sharedPath = "/Users/demo/.codex/AGENTS.md";
    const { container } = renderTree({
      intent: "把这 2 条偏好写入 Codex",
      phase: "running",
      branches: [
        makeBranch({
          id: "b1",
          title: "回答简洁原则",
          status: "running",
          elapsedMs: 42,
          paths: [sharedPath],
        }),
        makeBranch({
          id: "b2",
          title: "调研核对要求",
          status: "waiting",
          elapsedMs: 0,
          steps: [],
          paths: [sharedPath, "/Users/demo/.codex/research.md"],
        }),
      ],
    });

    expect(container.querySelector("dialog")).toBeNull();
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(screen.getByText("把这 2 条偏好写入 Codex")).toBeVisible();
    expect(screen.getByText("2 项内容，涉及 2 个文件")).toBeVisible();
    expect(screen.getByText("共 2 项 · 2 个文件")).toBeVisible();
    expect(screen.getAllByText("42ms").length).toBeGreaterThanOrEqual(2);
    expect(screen.getByText("0.0s")).toBeVisible();
    expect(screen.getByText("1 项处理中")).toBeVisible();
  });

  it("auto-collapses each verified branch independently after 680ms without resetting on sibling ticks, and reveals concrete paths on manual expand", () => {
    vi.useFakeTimers();

    const firstRunning = makeBranch({
      id: "b1",
      title: "回答简洁原则",
      status: "running",
      elapsedMs: 400,
      steps: [{ label: "正在写入通用指令", status: "active" }],
      paths: ["/Users/demo/.codex/AGENTS.md"],
    });
    const secondRunning = makeBranch({
      id: "b2",
      title: "调研核对要求",
      status: "running",
      elapsedMs: 300,
      steps: [{ label: "正在写入调研规则", status: "active" }],
      paths: ["/Users/demo/.codex/research.md"],
    });

    const { rerender, props } = renderTree({
      branches: [firstRunning, secondRunning],
      phase: "running",
    });

    const firstToggle = screen.getByRole("button", { name: /回答简洁原则/ });
    const secondToggle = screen.getByRole("button", { name: /调研核对要求/ });
    expect(firstToggle).toHaveAttribute("aria-expanded", "true");
    expect(secondToggle).toHaveAttribute("aria-expanded", "true");

    // Branch 1 verifies while Branch 2 keeps ticking elapsedMs.
    const firstVerified: WriteBranch = {
      ...firstRunning,
      status: "verified",
      elapsedMs: 950,
      steps: [
        { label: "已写入通用指令", status: "done" },
        { label: "重新读取，与预览一致", status: "done" },
      ],
      summary: "已写入 Codex 通用指令",
    };

    rerender(
      <PersonaWriteTree
        {...props}
        branches={[firstVerified, { ...secondRunning, elapsedMs: 600 }]}
        phase="running"
      />,
    );

    expect(firstToggle).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByText("已写入 Codex 通用指令")).toBeVisible();

    act(() => {
      vi.advanceTimersByTime(400);
    });
    // Coordinator ticks elapsedMs on Branch 2; Branch 1's 680ms countdown must not reset.
    rerender(
      <PersonaWriteTree
        {...props}
        branches={[firstVerified, { ...secondRunning, elapsedMs: 1000 }]}
        phase="running"
      />,
    );
    expect(firstToggle).toHaveAttribute("aria-expanded", "true");

    act(() => {
      vi.advanceTimersByTime(279);
    });
    expect(firstToggle).toHaveAttribute("aria-expanded", "true");

    act(() => {
      vi.advanceTimersByTime(1);
    });
    expect(firstToggle).toHaveAttribute("aria-expanded", "false");
    expect(secondToggle).toHaveAttribute("aria-expanded", "true");
    expect(
      screen.queryByText("/Users/demo/.codex/AGENTS.md"),
    ).not.toBeVisible();

    // Manual expand stays open and shows concrete file paths.
    fireEvent.click(firstToggle);
    expect(firstToggle).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByText("/Users/demo/.codex/AGENTS.md")).toBeVisible();

    act(() => {
      vi.advanceTimersByTime(1000);
    });
    expect(firstToggle).toHaveAttribute("aria-expanded", "true");
  });

  it("collapses verified branches immediately when prefers-reduced-motion is enabled while keeping manual expansion available", () => {
    const restoreMatchMedia = mockReducedMotion(true);
    try {
      const runningBranch = makeBranch({
        id: "b1",
        status: "running",
        elapsedMs: 500,
      });
      const { rerender, props } = renderTree({
        branches: [runningBranch],
        phase: "running",
      });

      const toggle = screen.getByRole("button", { name: /编程风格偏好/ });
      expect(toggle).toHaveAttribute("aria-expanded", "true");

      rerender(
        <PersonaWriteTree
          {...props}
          branches={[
            {
              ...runningBranch,
              status: "verified",
              elapsedMs: 800,
              steps: [{ label: "已写入通用指令", status: "done" }],
              summary: "已写入并核对",
            },
          ]}
          phase="finished"
        />,
      );

      expect(toggle).toHaveAttribute("aria-expanded", "false");
      fireEvent.click(toggle);
      expect(toggle).toHaveAttribute("aria-expanded", "true");
      expect(screen.getByText("/Users/demo/.codex/AGENTS.md")).toBeVisible();
    } finally {
      restoreMatchMedia();
    }
  });

  it("shows failed errors in place in red and blocks retry until the run finishes", () => {
    const onRetry = vi.fn();
    const failedBranch = makeBranch({
      id: "b-err",
      title: "调研核对要求",
      status: "failed",
      elapsedMs: 1450,
      steps: [
        { label: "核对原有内容", status: "done" },
        { label: "文件内容已被其他程序改动", status: "error" },
      ],
      summary: "检测到外部改动，已保留原文件",
      paths: ["/Users/demo/.codex/research.md"],
    });
    const runningSibling = makeBranch({
      id: "b-run",
      title: "代码规范",
      status: "running",
      elapsedMs: 1450,
    });

    const { rerender, props, container } = renderTree({
      branches: [failedBranch, runningSibling],
      phase: "running",
      onRetry,
    });

    const failedTree = container.querySelector('[data-status="failed"]');
    expect(failedTree).toHaveAttribute("data-state", "bad");
    const errorStep = container.querySelector('[data-error="true"]');
    expect(errorStep).not.toBeNull();
    expect(errorStep).toHaveTextContent("文件内容已被其他程序改动");
    expect(screen.getByText("/Users/demo/.codex/research.md")).toBeVisible();

    const inlineRetry = screen.getByRole("button", { name: "重新预览" });
    expect(inlineRetry).toBeDisabled();
    fireEvent.click(inlineRetry);
    expect(onRetry).not.toHaveBeenCalled();

    rerender(
      <PersonaWriteTree
        {...props}
        branches={[
          failedBranch,
          {
            ...runningSibling,
            status: "restored",
            summary: "已恢复原状",
          },
        ]}
        phase="finished"
      />,
    );

    const retryButtons = screen.getAllByRole("button", { name: "重新预览" });
    expect(retryButtons).toHaveLength(2);
    for (const button of retryButtons) {
      expect(button).toBeEnabled();
    }
    fireEvent.click(retryButtons[0]);
    expect(onRetry).toHaveBeenCalledTimes(1);
  });

  it("handles bottom stop, stopping, verifying, restored, stopped, and uncertain states accurately", () => {
    const onStop = vi.fn();
    const { rerender, props } = renderTree({
      phase: "running",
      onStop,
    });

    const stopButton = screen.getByRole("button", { name: "停止" });
    expect(stopButton).toBeEnabled();
    fireEvent.click(stopButton);
    expect(onStop).toHaveBeenCalledTimes(1);

    rerender(<PersonaWriteTree {...props} phase="stopping" />);
    const stoppingButton = screen.getByRole("button", { name: "正在停止" });
    expect(stoppingButton).toBeDisabled();

    rerender(<PersonaWriteTree {...props} phase="verifying" />);
    const verifyingButton = screen.getByRole("button", { name: "正在核对" });
    expect(verifyingButton).toBeDisabled();
    expect(screen.getByText("正在核对全部文件")).toBeVisible();

    rerender(
      <PersonaWriteTree
        {...props}
        phase="finished"
        branches={[
          makeBranch({
            id: "u1",
            title: "项目规则",
            status: "uncertain",
            elapsedMs: 2100,
            steps: [{ label: "写入后未能核实文件内容", status: "error" }],
            summary: "结果待核对",
            paths: ["/Users/demo/project/AGENTS.md"],
          }),
        ]}
      />,
    );

    expect(screen.getAllByText("写入结果待核对").length).toBeGreaterThanOrEqual(
      2,
    );
    expect(screen.getAllByText("—")).toHaveLength(2);
    expect(screen.getByText("/Users/demo/project/AGENTS.md")).toBeVisible();
  });

  it("supports read-only playback of completed steps without ever triggering onStop or onRetry", () => {
    vi.useFakeTimers();

    const onStop = vi.fn();
    const onRetry = vi.fn();
    const { container } = renderTree({
      phase: "finished",
      onStop,
      onRetry,
      branches: [
        makeBranch({
          id: "b1",
          title: "代码规范",
          status: "verified",
          elapsedMs: 1200,
          steps: [
            { label: "核对原有内容", status: "done" },
            { label: "已写入通用指令", status: "done" },
            { label: "未执行的后续占位", status: "pending" },
          ],
          summary: "已写入 Codex 通用指令",
          paths: ["/Users/demo/.codex/AGENTS.md"],
        }),
      ],
    });

    const section = container.querySelector("section.fyw");
    expect(section).toHaveAttribute("data-mode", "live");

    fireEvent.click(screen.getByRole("button", { name: "回看过程" }));
    expect(section).toHaveAttribute("data-mode", "replay");
    expect(screen.getByRole("button", { name: "结束回放" })).toBeVisible();
    expect(screen.queryByRole("button", { name: "停止" })).toBeNull();
    expect(screen.queryByRole("button", { name: "重新预览" })).toBeNull();

    // Advance through all replay frames; unexecuted pending steps must not be replayed.
    act(() => {
      vi.advanceTimersByTime(5000);
    });
    expect(screen.queryByText("未执行的后续占位")).toBeNull();
    expect(screen.getAllByText("回放完成").length).toBeGreaterThanOrEqual(1);

    // Finish replay by clicking "结束回放".
    fireEvent.click(screen.getByRole("button", { name: "结束回放" }));
    expect(section).toHaveAttribute("data-mode", "live");
    expect(screen.getByRole("button", { name: "回看过程" })).toBeVisible();
    expect(onStop).not.toHaveBeenCalled();
    expect(onRetry).not.toHaveBeenCalled();

    const footer = container.querySelector("footer.fw-foot");
    expect(footer).not.toBeNull();
    expect(within(footer as HTMLElement).getByText("1.2s")).toBeVisible();
  });

  it("renders stopped and restored branch semantics cleanly and cancels replay if a new run starts", () => {
    const onRetry = vi.fn();
    const { container, rerender, props } = renderTree({
      phase: "finished",
      onRetry,
      branches: [
        makeBranch({
          id: "b-restored",
          title: "已写后回退的偏好",
          status: "restored",
          elapsedMs: 650,
          steps: [{ label: "已写入通用指令", status: "done" }],
          summary: "",
        }),
        makeBranch({
          id: "b-stopped",
          title: "尚未写入的偏好",
          status: "stopped",
          elapsedMs: 0,
          steps: [],
          summary: "",
        }),
      ],
    });

    const restoredTree = container.querySelector('[data-status="restored"]');
    const stoppedTree = container.querySelector('[data-status="stopped"]');
    expect(restoredTree).toHaveAttribute("data-state", "quiet");
    expect(stoppedTree).toHaveAttribute("data-state", "quiet");
    expect(screen.getAllByText("已恢复原状").length).toBeGreaterThanOrEqual(2);
    expect(screen.getByText("已停止，未写入")).toBeVisible();
    expect(screen.getByText("已停止并恢复原状")).toBeVisible();

    fireEvent.click(screen.getByRole("button", { name: "回看过程" }));
    expect(container.querySelector("section.fyw")).toHaveAttribute(
      "data-mode",
      "replay",
    );

    rerender(
      <PersonaWriteTree
        {...props}
        phase="running"
        branches={[makeBranch({ id: "b-new", status: "running" })]}
      />,
    );
    expect(container.querySelector("section.fyw")).toHaveAttribute(
      "data-mode",
      "live",
    );
    expect(onRetry).not.toHaveBeenCalled();
  });

  it("counts verified files from verifiedPaths in live and replay modes for a partial mixed branch", () => {
    vi.useFakeTimers();

    const pathA = "/Users/demo/.codex/a.md";
    const pathB = "/Users/demo/.codex/b.md";
    const { container } = renderTree({
      phase: "finished",
      branches: [
        makeBranch({
          id: "b-mixed",
          title: "多端规则文档",
          status: "failed",
          elapsedMs: 920,
          steps: [
            { label: "已写入 a.md", status: "done" },
            { label: "写入 b.md 时发现冲突", status: "error" },
          ],
          summary: "部分文件未能写入",
          paths: [pathA, pathB],
          verifiedPaths: [pathA, pathA, "/Users/demo/.codex/outside.md"],
        }),
      ],
    });

    const readStats = () => {
      const footer = container.querySelector("footer.fw-foot");
      expect(footer).not.toBeNull();
      return Array.from(
        (footer as HTMLElement).querySelectorAll(".fw-stat"),
      ).map((node) => [
        node.querySelector("span")?.textContent,
        node.querySelector("b")?.textContent,
      ]);
    };

    expect(readStats()).toContainEqual(["已核对", "0/1"]);
    expect(readStats()).toContainEqual(["文件", "1/2"]);

    fireEvent.click(screen.getByRole("button", { name: "回看过程" }));
    act(() => {
      vi.advanceTimersByTime(5000);
    });

    expect(container.querySelector("section.fyw")).toHaveAttribute(
      "data-mode",
      "replay",
    );
    expect(readStats()).toContainEqual(["已核对", "0/1"]);
    expect(readStats()).toContainEqual(["文件", "1/2"]);
  });

  it("preserves confirmed CSS geometry, dark theme selectors, reduced motion rules, and no standalone dialog overlay", () => {
    expect(writeTreeCss).toContain("width: min(524px, 100%)");
    expect(writeTreeCss).toContain("--fy-write-frame-radius: 30px");
    expect(writeTreeCss).toContain("--fy-write-paper-radius: 17px");
    expect(writeTreeCss).toContain("--pitch: 28px");
    expect(writeTreeCss).toContain(':root[data-theme="dark"] .fyw');
    expect(writeTreeCss).toContain("@media (prefers-reduced-motion: reduce)");
    expect(writeTreeCss).toContain("overflow: auto");
    expect(writeTreeCss).toContain("overflow-wrap: anywhere");
    expect(writeTreeCss).not.toContain("dialog.fyw-dialog");
    expect(writeTreeCss).not.toContain("::backdrop");
  });
});
