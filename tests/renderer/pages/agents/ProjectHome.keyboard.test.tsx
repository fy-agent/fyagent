import {
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";

import { ProjectHome } from "../../../../src/pages/agents/project-home";
import type {
  ProjectHomePort,
  ProjectHomeView,
} from "../../../../src/shared/features/project-home";

const BASE_TIME = new Date(2026, 3, 19, 10, 0, 0).getTime();

const VIEW_A: ProjectHomeView = {
  projects: [
    { id: "proj-a", name: "项目甲" },
    { id: "proj-b", name: "项目乙" },
  ],
  current: {
    id: "proj-a",
    name: "项目甲",
    revision: "rev-a-1",
    seats: [
      {
        id: "seat-a",
        agentId: "codex",
        status: "ready",
        modelLabel: "gpt-5.4",
      },
    ],
    items: [
      {
        id: "item-a-1",
        title: "甲项目纪要",
        stage: "completed",
        atMs: BASE_TIME,
        taskLabel: "纪要整理",
        agentId: "codex",
        fileState: "present",
      },
    ],
  },
};

const VIEW_B: ProjectHomeView = {
  projects: VIEW_A.projects,
  current: {
    id: "proj-b",
    name: "项目乙",
    revision: "rev-b-1",
    seats: [
      {
        id: "seat-b",
        agentId: "claude-code",
        status: "ready",
        modelLabel: "claude-sonnet",
      },
    ],
    items: [
      {
        id: "item-b-1",
        title: "乙项目发布稿",
        stage: "saved",
        atMs: BASE_TIME,
        taskLabel: "发布准备",
        agentId: "claude-code",
        fileState: "present",
      },
    ],
  },
};

function makePort() {
  const read = vi.fn<ProjectHomePort["read"]>().mockResolvedValue(VIEW_A);
  const create = vi.fn<ProjectHomePort["create"]>().mockResolvedValue(VIEW_A);
  const select = vi
    .fn<ProjectHomePort["select"]>()
    .mockImplementation(async (projectId: string) =>
      projectId === "proj-b" ? VIEW_B : VIEW_A,
    );
  const removeIndex = vi
    .fn<ProjectHomePort["removeIndex"]>()
    .mockResolvedValue(VIEW_A);
  const openItem = vi
    .fn<ProjectHomePort["openItem"]>()
    .mockResolvedValue(undefined);
  const exportHistory = vi
    .fn<ProjectHomePort["exportHistory"]>()
    .mockResolvedValue(undefined);
  return {
    port: {
      read,
      create,
      select,
      removeIndex,
      openItem,
      exportHistory,
    } satisfies ProjectHomePort,
    read,
    create,
    select,
    removeIndex,
    openItem,
    exportHistory,
  };
}

describe("ProjectHome keyboard, visibility, blur, and project switch isolation", () => {
  const originalPointerEvent = globalThis.PointerEvent;

  beforeAll(() => {
    if (typeof globalThis.PointerEvent === "undefined") {
      // jsdom does not implement PointerEvent; motion-dom keyboard press fires one on Enter.
      Object.defineProperty(globalThis, "PointerEvent", {
        configurable: true,
        writable: true,
        value: MouseEvent,
      });
    }
  });

  afterAll(() => {
    if (originalPointerEvent === undefined) {
      Reflect.deleteProperty(globalThis, "PointerEvent");
    } else {
      Object.defineProperty(globalThis, "PointerEvent", {
        configurable: true,
        writable: true,
        value: originalPointerEvent,
      });
    }
  });
  it("defers read while hidden, removes shortcut listeners when deactivated, and preserves search on return", async () => {
    const user = userEvent.setup();
    const { port, read } = makePort();

    const { rerender } = render(<ProjectHome port={port} active={false} />);
    expect(read).not.toHaveBeenCalled();

    rerender(<ProjectHome port={port} active={true} />);
    await screen.findByRole("heading", { name: "项目甲" });
    expect(read).toHaveBeenCalledTimes(1);

    // `/` focuses search when page is visible and focus is not inside an editable field.
    const slashEvent = new KeyboardEvent("keydown", {
      key: "/",
      bubbles: true,
      cancelable: true,
    });
    window.dispatchEvent(slashEvent);
    const searchInput = screen.getByRole("searchbox", { name: "检索本地成果" });
    expect(slashEvent.defaultPrevented).toBe(true);
    expect(searchInput).toHaveFocus();

    await user.type(searchInput, "纪要");
    expect(searchInput).toHaveValue("纪要");

    // Hiding blurs the focused input and removes the window shortcut listener.
    rerender(<ProjectHome port={port} active={false} />);
    await waitFor(() => {
      expect(searchInput).not.toHaveFocus();
    });

    const hiddenSlash = new KeyboardEvent("keydown", {
      key: "/",
      bubbles: true,
      cancelable: true,
    });
    window.dispatchEvent(hiddenSlash);
    expect(hiddenSlash.defaultPrevented).toBe(false);

    // Returning re-verifies the same project via read("proj-a") and preserves search query.
    rerender(<ProjectHome port={port} active={true} />);
    await waitFor(() => {
      expect(read).toHaveBeenCalledTimes(2);
    });
    expect(read).toHaveBeenLastCalledWith("proj-a");
    expect(screen.getByRole("searchbox", { name: "检索本地成果" })).toHaveValue(
      "纪要",
    );
  });

  it("does not intercept `/` inside inputs or open dialogs, and Escape closes the seat drawer", async () => {
    const user = userEvent.setup();
    const { port, create } = makePort();

    render(<ProjectHome port={port} active={true} />);
    await screen.findByRole("heading", { name: "项目甲" });

    // Open inline create form, type, then blur -> must not auto-create or lose draft.
    await user.click(screen.getByRole("button", { name: "新建项目" }));
    const createInput = screen.getByLabelText("新项目名称");
    await user.type(createInput, "草稿项目/v1");
    expect(createInput).toHaveValue("草稿项目/v1");

    // Blurring the input must NOT trigger create.
    fireEvent.blur(createInput);
    expect(create).not.toHaveBeenCalled();
    expect(createInput).toHaveValue("草稿项目/v1");

    // Open seat drawer via keyboard and verify `/` does not steal focus while dialog is open.
    const seatTrigger = screen.getByRole("button", { name: /Codex/ });
    seatTrigger.focus();
    await user.keyboard("{Enter}");
    await screen.findByRole("dialog", { name: /Codex/ });

    const dialogSlash = new KeyboardEvent("keydown", {
      key: "/",
      bubbles: true,
      cancelable: true,
    });
    window.dispatchEvent(dialogSlash);
    expect(dialogSlash.defaultPrevented).toBe(false);

    await user.keyboard("{Escape}");
    await waitFor(() => {
      expect(screen.queryByRole("dialog", { name: /Codex/ })).toBeNull();
    });
  });

  it("clears project-scoped search, filters, and drawers on project switch to prevent cross-reading", async () => {
    const user = userEvent.setup();
    const { port } = makePort();

    render(<ProjectHome port={port} active={true} />);
    await screen.findByRole("heading", { name: "项目甲" });

    const searchInput = screen.getByRole("searchbox", { name: "检索本地成果" });
    await user.type(searchInput, "甲项目");
    expect(
      within(screen.getByRole("list", { name: "成果列表" })).getByText(
        "甲项目纪要",
      ),
    ).toBeVisible();

    // Switch to Project B -> Project A's filter must NOT filter out Project B's items!
    await user.click(screen.getByRole("button", { name: "项目乙" }));
    expect(
      await screen.findByRole("heading", { name: "项目乙" }),
    ).toBeVisible();
    expect(screen.getByRole("searchbox", { name: "检索本地成果" })).toHaveValue(
      "",
    );
    expect(
      within(screen.getByRole("list", { name: "成果列表" })).getByText(
        "乙项目发布稿",
      ),
    ).toBeVisible();
    expect(screen.queryByText("甲项目纪要")).toBeNull();
  });

  it("supports real keyboard Tab traversal, date/task filtering, Enter confirmation open, and Escape dismissal", async () => {
    const user = userEvent.setup();
    const day1 = new Date(2026, 3, 18, 11, 0, 0).getTime();
    const day2 = new Date(2026, 3, 19, 15, 0, 0).getTime();
    const multiView: ProjectHomeView = {
      projects: [{ id: "proj-a", name: "项目甲" }],
      current: {
        id: "proj-a",
        name: "项目甲",
        revision: "rev-a-1",
        seats: VIEW_A.current!.seats,
        items: [
          {
            id: "item-day1",
            title: "昨日架构纪要",
            stage: "completed",
            atMs: day1,
            taskLabel: "架构评审",
            agentId: "codex",
            fileState: "present",
          },
          {
            id: "item-day2",
            title: "今日联调报告",
            stage: "saved",
            atMs: day2,
            taskLabel: "联调验收",
            agentId: "claude-code",
            fileState: "present",
          },
        ],
      },
    };
    const { port, read, removeIndex } = makePort();
    read.mockResolvedValue(multiView);

    render(<ProjectHome port={port} active={true} />);
    await screen.findByRole("heading", { name: "项目甲" });

    // Real Tab traversal reaches search, date filter, and task filter.
    const searchInput = screen.getByRole("searchbox", { name: "检索本地成果" });
    const dateSelect = screen.getByRole("combobox", { name: "按日期筛选" });
    const taskSelect = screen.getByRole("combobox", { name: "按任务筛选" });

    let reachedSearch = false;
    let reachedDate = false;
    let reachedTask = false;
    for (let step = 0; step < 30; step += 1) {
      await user.tab();
      if (document.activeElement === searchInput) reachedSearch = true;
      if (document.activeElement === dateSelect) reachedDate = true;
      if (document.activeElement === taskSelect) reachedTask = true;
      if (reachedSearch && reachedDate && reachedTask) break;
    }
    expect(reachedSearch).toBe(true);
    expect(reachedDate).toBe(true);
    expect(reachedTask).toBe(true);

    // Filter by date, then by task, and verify outcome list reflects both filters.
    await user.selectOptions(dateSelect, "2026-04-18");
    const outcomeList = screen.getByRole("list", { name: "成果列表" });
    expect(within(outcomeList).getByText("昨日架构纪要")).toBeVisible();
    expect(within(outcomeList).queryByText("今日联调报告")).toBeNull();

    await user.selectOptions(dateSelect, "");
    await user.selectOptions(taskSelect, "联调验收");
    expect(within(outcomeList).getByText("今日联调报告")).toBeVisible();
    expect(within(outcomeList).queryByText("昨日架构纪要")).toBeNull();

    // Tab forward to the item's distinguishable delete button, press Enter to open confirm dialog, then Escape to cancel.
    const deleteBtn = screen.getByRole("button", {
      name: "删除索引：今日联调报告",
    });
    let reachedDelete = false;
    for (let step = 0; step < 15; step += 1) {
      await user.tab();
      if (document.activeElement === deleteBtn) {
        reachedDelete = true;
        break;
      }
    }
    expect(reachedDelete).toBe(true);

    await user.keyboard("{Enter}");
    expect(
      await screen.findByRole("dialog", { name: "确认删除这条索引？" }),
    ).toBeVisible();

    await user.keyboard("{Escape}");
    await waitFor(() => {
      expect(
        screen.queryByRole("dialog", { name: "确认删除这条索引？" }),
      ).toBeNull();
    });
    expect(removeIndex).not.toHaveBeenCalled();

    // Typing into search then pressing Escape clears the search query.
    searchInput.focus();
    await user.type(searchInput, "联调");
    expect(searchInput).toHaveValue("联调");
    await user.keyboard("{Escape}");
    expect(searchInput).toHaveValue("");
  });
});
