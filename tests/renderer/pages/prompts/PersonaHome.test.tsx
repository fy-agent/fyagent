import fs from "node:fs";
import path from "node:path";

import {
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import postcss from "postcss";
import { afterEach, describe, expect, it, vi } from "vitest";

import { PersonaHome } from "@/pages/prompts/PersonaHome";
import type {
  CatalogEntry,
  PersonaHomeProps,
} from "@/pages/prompts/persona-catalog";

function makeEntry(overrides: Partial<CatalogEntry> = {}): CatalogEntry {
  return {
    id: "entry-1",
    kind: "instruction",
    title: "代码审查先检查边界条件",
    body: "提交前先检查空值、错误分支与权限边界，再给出修改建议。",
    source: "codex",
    scope: "personal",
    usage: "always",
    targets: ["codex"],
    state: "kept",
    actions: <button type="button">保留</button>,
    selectable: true,
    ...overrides,
  };
}

function renderHome(overrides: Partial<PersonaHomeProps> = {}) {
  const props: PersonaHomeProps = {
    entries: [],
    loading: false,
    toolbar: <button type="button">原模块入口</button>,
    onRefresh: vi.fn(),
    onNew: vi.fn(),
    onAssign: vi.fn(),
    busy: false,
    ...overrides,
  };
  return { ...render(<PersonaHome {...props} />), props };
}

afterEach(() => {
  cleanup();
});

describe("PersonaHome", () => {
  it("keeps recovery actions inside the home and outside the scrolling list", () => {
    const { container } = renderHome({
      overlay: <button type="button">重新读取核对</button>,
    });
    const recovery = screen.getByRole("button", { name: "重新读取核对" });
    const scroll = container.querySelector(".fy-ph-scroll");
    expect(scroll?.parentElement).toContainElement(recovery);
    expect(scroll).not.toContainElement(recovery);
  });

  it("renders default all view, mascot, 7 real kinds and 4 states with live counts", () => {
    const entries: CatalogEntry[] = [
      makeEntry({ id: "e-ins", kind: "instruction", state: "kept" }),
      makeEntry({ id: "e-role", kind: "role", state: "review" }),
      makeEntry({ id: "e-method", kind: "method", state: "assigned" }),
      makeEntry({
        id: "e-rule",
        kind: "rule",
        scope: "project",
        state: "kept",
      }),
      makeEntry({
        id: "e-mem",
        kind: "memory",
        usage: "conditional",
        state: "review",
      }),
      makeEntry({
        id: "e-skill",
        kind: "skill",
        usage: "manual",
        scope: "shared",
        state: "shelved",
      }),
      makeEntry({
        id: "e-tool",
        kind: "tool",
        usage: "manual",
        scope: "shared",
        state: "assigned",
      }),
    ];

    renderHome({ entries });

    const nav = screen.getByLabelText("数字人格导航");
    expect(within(nav).getByText("芙柚")).toBeInTheDocument();

    const allButton = within(nav).getByRole("button", { name: /全部内容/ });
    expect(allButton).toHaveAttribute("aria-current", "page");
    expect(allButton).toHaveTextContent("7");

    for (const label of [
      "指令",
      "角色设定",
      "工作方式",
      "项目规则",
      "长期记忆",
      "技能",
      "工具",
    ]) {
      const btn = within(nav).getByRole("button", { name: new RegExp(label) });
      expect(btn).toHaveTextContent("1");
    }

    expect(
      within(nav).getByRole("button", { name: /待核对/ }),
    ).toHaveTextContent("2");
    expect(
      within(nav).getByRole("button", { name: /已保留/ }),
    ).toHaveTextContent("2");
    expect(
      within(nav).getByRole("button", { name: /已分配/ }),
    ).toHaveTextContent("2");
    expect(
      within(nav).getByRole("button", { name: /已搁置/ }),
    ).toHaveTextContent("1");
  });

  it("filters by kind, state, usage mode, scope/source select, and search query", async () => {
    const user = userEvent.setup();
    const entries: CatalogEntry[] = [
      makeEntry({
        id: "m-tz",
        kind: "memory",
        title: "常用时区为亚洲上海",
        body: "常用时区为亚洲上海，UTC+8。跨时区安排仍需核对当次地点。",
        source: "openclaw",
        scope: "personal",
        usage: "conditional",
        condition: "安排日程或换算时间时",
        targets: ["codex"],
        state: "review",
      }),
      makeEntry({
        id: "r-proj",
        kind: "rule",
        title: "当前项目严禁修改构建锁文件",
        body: "只在明确升级依赖时改动锁文件。",
        source: "manual",
        scope: "project",
        usage: "always",
        targets: ["opencode"],
        state: "assigned",
      }),
      makeEntry({
        id: "s-pdf",
        kind: "skill",
        title: "PDF 文档提取",
        body: "处理 PDF 表单和页面渲染。",
        source: "hermes",
        scope: "shared",
        usage: "manual",
        targets: [],
        state: "kept",
      }),
    ];

    renderHome({ entries });

    // Usage filter
    const usageGroup = screen.getByRole("group", { name: "按使用方式筛选" });
    await user.click(
      within(usageGroup).getByRole("button", { name: /按需使用/ }),
    );
    expect(screen.getByText("常用时区为亚洲上海")).toBeInTheDocument();
    expect(screen.queryByText("PDF 文档提取")).not.toBeInTheDocument();
    expect(
      screen.getByText(/点开一条，看什么时候用、什么时候跳过/),
    ).toBeInTheDocument();

    await user.click(within(usageGroup).getByRole("button", { name: /^全部/ }));
    expect(screen.getByText("PDF 文档提取")).toBeInTheDocument();

    // Scope select filter
    const scopeSelect = screen.getByLabelText("筛选范围与来源");
    await user.selectOptions(scopeSelect, "scope:project");
    expect(screen.getByText("当前项目严禁修改构建锁文件")).toBeInTheDocument();
    expect(screen.queryByText("常用时区为亚洲上海")).not.toBeInTheDocument();

    // Clear filter from finding bar
    await user.click(screen.getByRole("button", { name: "清除筛选" }));
    expect(screen.getByText("常用时区为亚洲上海")).toBeInTheDocument();

    // Search + Esc clear + Cmd+K focus
    const searchInput = screen.getByLabelText("搜索数字人格内容");
    fireEvent.keyDown(window, { key: "k", metaKey: true });
    expect(searchInput).toHaveFocus();

    await user.type(searchInput, "UTC+8");
    expect(screen.getByText("常用时区为亚洲上海")).toBeInTheDocument();
    expect(screen.queryByText("PDF 文档提取")).not.toBeInTheDocument();

    await user.type(searchInput, "不存在的关键词");
    expect(screen.getByText("没有符合条件的内容")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "清除筛选" }));
    expect(screen.getByText("PDF 文档提取")).toBeInTheDocument();

    // Category & state nav
    const nav = screen.getByLabelText("数字人格导航");
    await user.click(within(nav).getByRole("button", { name: /待核对/ }));
    expect(screen.getByText("常用时区为亚洲上海")).toBeInTheDocument();
    expect(
      screen.queryByText("当前项目严禁修改构建锁文件"),
    ).not.toBeInTheDocument();
  });

  it("expands entry body, condition, detail, and places overflowing actions cleanly in expanded area without duplicating nodes", async () => {
    const user = userEvent.setup();
    const onPrimary = vi.fn();
    const onSecondary = vi.fn();
    const onDanger = vi.fn();
    const onGroupEdit = vi.fn();

    const entries: CatalogEntry[] = [
      makeEntry({
        id: "multi-frag",
        title: "多操作指令",
        body: "这是一段完整的展开正文内容，需要点开查看全部上下文。",
        condition: "执行代码评审任务时",
        detail: (
          <div data-testid="custom-detail">来源路径：~/.codex/AGENTS.md</div>
        ),
        actions: (
          <>
            <button type="button" onClick={onPrimary}>
              保留
            </button>
            <button type="button" onClick={onSecondary}>
              编辑
            </button>
            <button type="button" onClick={onDanger}>
              搁置
            </button>
          </>
        ),
      }),
      makeEntry({
        id: "wrapped-group",
        title: "容器型多按钮条目",
        body: "容器型多按钮正文",
        actions: (
          <div data-testid="wrapped-actions">
            <button type="button" onClick={onGroupEdit}>
              改写
            </button>
            <button type="button">复制</button>
            <button type="button">移除</button>
          </div>
        ),
      }),
    ];

    renderHome({ entries });

    // Clicking primary action should not expand the row
    await user.click(screen.getByRole("button", { name: "保留" }));
    expect(onPrimary).toHaveBeenCalledTimes(1);
    expect(screen.queryByTestId("custom-detail")).not.toBeInTheDocument();

    // Overflowing Fragment buttons sit behind expand
    expect(
      screen.queryByRole("button", { name: "编辑" }),
    ).not.toBeInTheDocument();
    await user.click(
      screen.getByRole("button", { name: /展开 多操作指令 更多操作与详情/ }),
    );
    expect(screen.getByTestId("custom-detail")).toBeInTheDocument();
    expect(screen.getByText("执行代码评审任务时")).toBeInTheDocument();
    expect(screen.getAllByRole("button", { name: "保留" })).toHaveLength(1);
    expect(screen.getAllByRole("button", { name: "编辑" })).toHaveLength(1);
    await user.click(screen.getByRole("button", { name: "编辑" }));
    expect(onSecondary).toHaveBeenCalledTimes(1);
    await user.click(screen.getByRole("button", { name: "搁置" }));
    expect(onDanger).toHaveBeenCalledTimes(1);

    // Wrapped action container stays mounted once both collapsed and expanded
    expect(screen.getAllByTestId("wrapped-actions")).toHaveLength(1);
    await user.click(screen.getByRole("button", { name: /容器型多按钮正文/ }));
    expect(screen.getAllByTestId("wrapped-actions")).toHaveLength(1);
    await user.click(screen.getByRole("button", { name: "改写" }));
    expect(onGroupEdit).toHaveBeenCalledTimes(1);
  });

  it("enforces selectable=true and same-scope restriction in multi-select and returns ids via onAssign", async () => {
    const user = userEvent.setup();
    const entries: CatalogEntry[] = [
      makeEntry({
        id: "p-1",
        title: "个人条一",
        scope: "personal",
        selectable: true,
      }),
      makeEntry({
        id: "p-2",
        title: "个人条二",
        scope: "personal",
        selectable: true,
      }),
      makeEntry({
        id: "proj-1",
        title: "项目条一",
        scope: "project",
        selectable: true,
      }),
      makeEntry({
        id: "locked-1",
        title: "不可选条目",
        scope: "personal",
        selectable: false,
      }),
    ];

    const { props } = renderHome({ entries });

    await user.click(screen.getByRole("button", { name: "多选" }));

    // Non-selectable entry has no checkbox
    expect(
      screen.queryByRole("checkbox", { name: "选择 不可选条目" }),
    ).not.toBeInTheDocument();

    const cbP1 = screen.getByRole("checkbox", { name: "选择 个人条一" });
    const cbP2 = screen.getByRole("checkbox", { name: "选择 个人条二" });
    const cbProj = screen.getByRole("checkbox", { name: "选择 项目条一" });

    // Pick personal entry -> project entry becomes disabled
    await user.click(cbP1);
    expect(cbP1).toBeChecked();
    expect(cbProj).toBeDisabled();
    expect(cbP2).not.toBeDisabled();

    // Select all picks all personal selectable entries without crossing scope
    const selectAll = screen.getByRole("checkbox", { name: /全选个人范围/ });
    await user.click(selectAll);
    expect(cbP1).toBeChecked();
    expect(cbP2).toBeChecked();
    expect(cbProj).not.toBeChecked();

    await user.click(screen.getByRole("button", { name: "选 Agent (2)" }));
    expect(props.onAssign).toHaveBeenCalledTimes(1);
    expect(props.onAssign).toHaveBeenCalledWith(["p-1", "p-2"]);

    // Clearing unlocks project scope
    await user.click(screen.getByRole("button", { name: "清空已选" }));
    expect(cbProj).not.toBeDisabled();
    await user.click(cbProj);
    expect(cbP1).toBeDisabled();

    await user.click(screen.getByRole("button", { name: "选 Agent (1)" }));
    expect(props.onAssign).toHaveBeenLastCalledWith(["proj-1"]);
  });

  it("renders toolbar, empty/loading/error states, busy locks, and guide dialog cleanly", async () => {
    const user = userEvent.setup();
    const onNew = vi.fn();
    const onRefresh = vi.fn();

    const { rerender } = renderHome({
      entries: [],
      loading: false,
      onNew,
      onRefresh,
      toolbar: <button type="button">编辑管理</button>,
    });

    expect(
      screen.getByRole("button", { name: "编辑管理" }),
    ).toBeInTheDocument();
    expect(screen.getByText("还没有数字人格内容")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "多选" })).toBeDisabled();

    await user.click(screen.getByRole("button", { name: "新建内容" }));
    expect(onNew).toHaveBeenCalledTimes(1);

    await user.click(screen.getByRole("button", { name: "刷新列表" }));
    expect(onRefresh).toHaveBeenCalledTimes(1);

    // Guide dialog
    await user.click(
      within(screen.getByLabelText("数字人格导航")).getByRole("button", {
        name: "整理依据",
      }),
    );
    expect(
      screen.getByRole("dialog", { name: "整理依据" }),
    ).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "知道了" }));

    // Error + busy state
    rerender(
      <PersonaHome
        entries={[makeEntry()]}
        loading={false}
        error="无法刷新最新状态"
        toolbar={<button type="button">编辑管理</button>}
        onRefresh={onRefresh}
        onNew={onNew}
        onAssign={vi.fn()}
        busy={true}
      />,
    );

    expect(screen.getByRole("alert")).toHaveTextContent("无法刷新最新状态");
    expect(screen.getByRole("button", { name: "新建" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "刷新列表" })).toBeDisabled();

    // Loading state without entries
    rerender(
      <PersonaHome
        entries={[]}
        loading={true}
        toolbar={null}
        onRefresh={onRefresh}
        onNew={onNew}
        onAssign={vi.fn()}
        busy={false}
      />,
    );
    expect(screen.getByText("正在读取本机数字人格内容…")).toBeInTheDocument();

    // Mobile drawer navigation trigger
    const drawerTrigger = document.querySelector(
      ".fy-ph-mobile-trigger",
    ) as HTMLButtonElement;
    expect(drawerTrigger).not.toBeNull();
    await user.click(drawerTrigger);
    const drawer = screen.getByRole("dialog", { name: "选择分类与状态" });
    await user.click(within(drawer).getByRole("button", { name: /技能/ }));
    expect(screen.getByRole("region", { name: "技能" })).toBeInTheDocument();
  });

  it("keeps persona-home.css compliant with design-token and selector-prefix contracts", () => {
    const cssPath = path.resolve(
      process.cwd(),
      "src/pages/prompts/persona-home.css",
    );
    const root = postcss.parse(fs.readFileSync(cssPath, "utf8"), {
      from: cssPath,
    });

    const badRadius: string[] = [];
    const badTiming: string[] = [];
    const badBackdrop: string[] = [];
    const unscopedSelectors: string[] = [];

    root.walkDecls("border-radius", (decl) => {
      if (decl.value === "inherit" || decl.value === "0") return;
      if (!decl.value.includes("var(--fy-")) {
        badRadius.push(`${decl.source?.start?.line}: ${decl.value}`);
      }
    });

    root.walkDecls((decl) => {
      if (
        /^(transition|animation)(-|$)/.test(decl.prop) &&
        /\b\d+(?:\.\d+)?m?s\b/.test(decl.value)
      ) {
        badTiming.push(`${decl.prop}: ${decl.value}`);
      }
      if (
        /^(?:-webkit-)?backdrop-filter$/.test(decl.prop) &&
        decl.value !== "none"
      ) {
        badBackdrop.push(`${decl.prop}: ${decl.value}`);
      }
    });

    root.walkRules((rule) => {
      if (rule.parent?.type === "atrule" && rule.parent.name === "keyframes") {
        return;
      }
      for (const selector of rule.selectors) {
        if (!/\.fy-persona-home\b|\.fy-ph-/.test(selector)) {
          unscopedSelectors.push(selector);
        }
      }
    });

    expect(badRadius).toEqual([]);
    expect(badTiming).toEqual([]);
    expect(badBackdrop).toEqual([]);
    expect(unscopedSelectors).toEqual([]);
  });
});
