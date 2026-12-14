import { fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { readFileSync } from "node:fs";
import path from "node:path";
import { useState } from "react";
import { describe, expect, it, vi } from "vitest";

import { FeatureList, FeatureListItem } from "@/shared/ui/FeatureList";
import {
  buildFeaturePaginationItems,
  FeaturePagination,
} from "@/shared/ui/FeaturePagination";
import { FeatureSearch } from "@/shared/ui/FeatureSearch";
import { FeatureTabPanel, FeatureTabs } from "@/shared/ui/FeatureTabs";

describe("FeatureTabs", () => {
  it("keeps one selected tab and reports the next id", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    render(
      <FeatureTabs
        id="demo-tabs"
        label="演示页签"
        value="one"
        onChange={onChange}
        options={[
          { id: "one", label: "已安装" },
          { id: "two", label: "发现" },
        ]}
      />,
    );

    expect(screen.getByRole("tab", { name: "已安装" })).toHaveAttribute(
      "aria-selected",
      "true",
    );
    await user.click(screen.getByRole("tab", { name: "发现" }));
    expect(onChange).toHaveBeenCalledWith("two");
  });

  it.each(["automatic", "manual"] as const)(
    "lets Tab enter at the selected button and leave once in %s mode",
    async (activationMode) => {
      const user = userEvent.setup();
      function Demo() {
        const [value, setValue] = useState<"long" | "daily" | "work">("daily");
        return (
          <>
            <button>之前</button>
            <FeatureTabs
              id="memory"
              label="记忆类型"
              activationMode={activationMode}
              value={value}
              onChange={setValue}
              options={[
                { id: "long", label: "长期记忆" },
                { id: "daily", label: "每日记忆" },
                { id: "work", label: "工作台记忆" },
              ]}
            />
            <button>之后</button>
          </>
        );
      }

      render(<Demo />);
      const [long, daily, work] = screen.getAllByRole("tab");
      const list = screen.getByRole("tablist");
      // The list uses display: contents and cannot receive focus in WebKit.
      expect(list.tabIndex).toBe(-1);
      expect([long.tabIndex, daily.tabIndex, work.tabIndex]).toEqual([
        -1, 0, -1,
      ]);
      await user.tab();
      expect(screen.getByText("之前")).toHaveFocus();
      await user.tab();
      expect(daily).toHaveFocus();

      await user.keyboard("{ArrowLeft}");
      expect(long).toHaveFocus();
      const selected = activationMode === "manual" ? daily : long;
      expect(selected).toHaveAttribute("aria-selected", "true");
      await user.tab();
      expect(screen.getByText("之后")).toHaveFocus();
      await user.tab({ shift: true });
      expect(selected).toHaveFocus();

      await user.keyboard("{ArrowRight}");
      const next = activationMode === "manual" ? work : daily;
      expect(next).toHaveFocus();
      if (activationMode === "manual") await user.keyboard(" ");
      expect(next).toHaveAttribute("aria-selected", "true");
      await user.tab({ shift: true });
      expect(screen.getByText("之前")).toHaveFocus();
      await user.tab();
      expect(next).toHaveFocus();
      expect([long, daily, work].filter((tab) => tab.tabIndex === 0)).toEqual([
        next,
      ]);
    },
  );

  it("uses Radix roving focus and stable tab-panel relationships", async () => {
    const user = userEvent.setup();

    function Demo() {
      const [value, setValue] = useState<"one" | "two" | "three">("one");
      const options = [
        { id: "one" as const, label: "One" },
        { id: "two" as const, label: "Two" },
        { id: "three" as const, label: "Three" },
      ];
      return (
        <>
          <FeatureTabs
            id="keyboard-tabs"
            label="Keyboard tabs"
            value={value}
            onChange={setValue}
            options={options}
          />
          {options.map((option) => (
            <FeatureTabPanel
              key={option.id}
              tabsId="keyboard-tabs"
              layout="flow"
              value={option.id}
              active={value === option.id}
            >
              {option.label} panel
            </FeatureTabPanel>
          ))}
        </>
      );
    }

    render(<Demo />);
    const one = screen.getByRole("tab", { name: "One" });
    const two = screen.getByRole("tab", { name: "Two" });
    const three = screen.getByRole("tab", { name: "Three" });

    expect(one).toHaveAttribute("aria-controls", "keyboard-tabs-panel-one");
    expect(screen.getByRole("tabpanel")).toHaveAttribute(
      "aria-labelledby",
      "keyboard-tabs-trigger-one",
    );

    await user.click(one);
    await user.keyboard("{ArrowRight}");
    expect(two).toHaveFocus();
    expect(two).toHaveAttribute("aria-selected", "true");
    expect(screen.getByRole("tabpanel")).toHaveTextContent("Two panel");

    await user.keyboard("{End}");
    expect(three).toHaveFocus();
    expect(three).toHaveAttribute("aria-selected", "true");

    await user.keyboard("{Home}");
    expect(one).toHaveFocus();
    expect(one).toHaveAttribute("aria-selected", "true");
  });
});

describe("FeatureSearch", () => {
  it("continues typing after clearing the search", async () => {
    const user = userEvent.setup();
    function Search() {
      const [value, setValue] = useState("alpha");
      return (
        <FeatureSearch
          value={value}
          onValueChange={setValue}
          placeholder="搜索名称"
          ariaLabel="搜索项目"
        />
      );
    }
    render(<Search />);
    const input = screen.getByRole("searchbox", { name: "搜索项目" });
    await user.click(screen.getByRole("button", { name: "清除搜索" }));
    expect(input).toHaveFocus();
    await user.keyboard("beta");
    expect(input).toHaveValue("beta");
  });

  it("reports input changes with an accessible search field", () => {
    const onValueChange = vi.fn();
    render(
      <FeatureSearch
        value=""
        onValueChange={onValueChange}
        placeholder="搜索名称"
        ariaLabel="搜索项目"
        clearLabel="清除搜索"
      />,
    );

    const input = screen.getByRole("searchbox", { name: "搜索项目" });
    expect(input).toHaveAttribute("placeholder", "搜索名称");
    fireEvent.change(input, { target: { value: "alpha" } });
    expect(onValueChange).toHaveBeenCalledWith("alpha");
    expect(
      screen.queryByRole("button", { name: "清除搜索" }),
    ).not.toBeInTheDocument();
  });

  it("clears a non-empty search from the button or Escape", () => {
    const onValueChange = vi.fn();
    render(
      <FeatureSearch
        value="alpha"
        onValueChange={onValueChange}
        placeholder="搜索名称"
        ariaLabel="搜索项目"
        clearLabel="清除搜索"
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "清除搜索" }));
    expect(onValueChange).toHaveBeenCalledWith("");

    fireEvent.keyDown(screen.getByRole("searchbox", { name: "搜索项目" }), {
      key: "Escape",
    });
    expect(onValueChange).toHaveBeenLastCalledWith("");
  });
});

describe("FeatureList", () => {
  it("marks the selected row and keeps one overlay pill", () => {
    function List() {
      const [current, setCurrent] = useState("one");
      return (
        <FeatureList id="demo-list">
          <FeatureListItem
            selected={current === "one"}
            title="One"
            onSelect={() => setCurrent("one")}
          >
            <span>first</span>
          </FeatureListItem>
          <FeatureListItem
            selected={current === "two"}
            title="Two"
            onSelect={() => setCurrent("two")}
          >
            <span>second</span>
          </FeatureListItem>
        </FeatureList>
      );
    }

    render(<List />);
    expect(screen.getByRole("button", { name: /One/ })).toHaveAttribute(
      "aria-current",
      "true",
    );
    expect(screen.getAllByTestId("selection-lens")).toHaveLength(1);
    fireEvent.click(screen.getByRole("button", { name: /Two/ }));
    expect(screen.getByRole("button", { name: /Two/ })).toHaveAttribute(
      "aria-current",
      "true",
    );
  });

  it("uses a column flex track so the overlay lens is not a grid item", () => {
    const featuresCss = readFileSync(
      path.resolve(process.cwd(), "src", "app", "styles", "features.css"),
      "utf8",
    );
    expect(featuresCss).toMatch(
      /\.fy-feature-list\s*\{[^}]*display:\s*flex;[^}]*flex-direction:\s*column;/s,
    );
    expect(featuresCss).not.toMatch(
      /\.fy-feature-list\s*\{[^}]*display:\s*grid;/s,
    );
  });

  it("keeps copy-only path actions inside compact info cards", () => {
    const featuresCss = readFileSync(
      path.resolve(process.cwd(), "src", "app", "styles", "features.css"),
      "utf8",
    );
    const definitionBlock =
      featuresCss.match(/\.fy-feature-definition\s*\{[^}]*\}/s)?.[0] ?? "";
    expect(definitionBlock).toMatch(
      /grid-template-columns:\s*fit-content\(var\(--fy-definition-label-cap\)\)\s+minmax\(\s*0,\s*1fr\s*\)/,
    );
    expect(definitionBlock).not.toMatch(/minmax\(90px/);
    expect(featuresCss).toMatch(
      /\.fy-feature-definition\s+dt,\s*\.fy-feature-definition\s+dd\s*\{[^}]*border-bottom:\s*var\(--fy-radius-separator\)\s+solid\s+var\(--fy-divider\);/s,
    );
    expect(featuresCss).toMatch(
      /\.fy-feature-definition\s+dt:has\(\+\s*dd\s+\.fy-feature-path\),\s*\.fy-feature-definition\s+dd:has\(\.fy-feature-path\)\s*\{[^}]*border-bottom:\s*none;/s,
    );
    expect(featuresCss).toMatch(
      /\.fy-feature-path:not\(:has\(\.fy-feature-path-value\)\)|\.fy-feature-path\s*\{[^}]*justify-content:\s*flex-end;/s,
    );
    expect(featuresCss).not.toMatch(
      /\.fy-feature-definition\s+dd:has\(\s*>\s*\.fy-feature-path:not\(:has\(\.fy-feature-path-value\)\)\s*\)\s*\{[^}]*min-width:\s*min-content;/s,
    );
  });
});

describe("buildFeaturePaginationItems", () => {
  it("lists every page when the total fits in the window", () => {
    expect(buildFeaturePaginationItems(2, 4)).toEqual([
      { type: "page", page: 1 },
      { type: "page", page: 2 },
      { type: "page", page: 3 },
      { type: "page", page: 4 },
    ]);
  });

  it("keeps first and last pages and inserts ellipsis around the current window", () => {
    expect(buildFeaturePaginationItems(5, 8)).toEqual([
      { type: "page", page: 1 },
      { type: "ellipsis", id: "start" },
      { type: "page", page: 4 },
      { type: "page", page: 5 },
      { type: "page", page: 6 },
      { type: "ellipsis", id: "end" },
      { type: "page", page: 8 },
    ]);
  });

  it("omits the near-edge ellipsis on the first and last pages", () => {
    expect(buildFeaturePaginationItems(1, 8)).toEqual([
      { type: "page", page: 1 },
      { type: "page", page: 2 },
      { type: "ellipsis", id: "end" },
      { type: "page", page: 8 },
    ]);
    expect(buildFeaturePaginationItems(8, 8)).toEqual([
      { type: "page", page: 1 },
      { type: "ellipsis", id: "start" },
      { type: "page", page: 7 },
      { type: "page", page: 8 },
    ]);
  });
});

describe("FeaturePagination", () => {
  it("keeps the current page selected and reports the next page", () => {
    function Pager() {
      const [page, setPage] = useState(5);
      return (
        <FeaturePagination
          page={page}
          totalPages={8}
          ariaLabel="演示分页"
          onPageChange={setPage}
        />
      );
    }

    render(<Pager />);
    const current = screen.getByRole("button", { name: "5" });
    expect(current).toHaveAttribute("aria-current", "page");
    expect(screen.getByText("第 5 / 8 页")).toBeVisible();
    expect(screen.getByRole("button", { name: "1" })).toBeVisible();
    expect(screen.getByRole("button", { name: "4" })).toBeVisible();
    expect(screen.getByRole("button", { name: "6" })).toBeVisible();
    expect(screen.getByRole("button", { name: "8" })).toBeVisible();
    expect(screen.queryByRole("button", { name: "2" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "3" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "7" })).not.toBeInTheDocument();
    expect(screen.getAllByText("…")).toHaveLength(2);
    fireEvent.click(screen.getByRole("button", { name: "6" }));
    expect(screen.getByRole("button", { name: "6" })).toHaveAttribute(
      "aria-current",
      "page",
    );
    expect(screen.getByText("第 6 / 8 页")).toBeVisible();
  });

  it("disables previous on the first page and next on the last page", () => {
    function Pager() {
      const [page, setPage] = useState(1);
      return (
        <FeaturePagination
          page={page}
          totalPages={4}
          ariaLabel="演示分页"
          onPageChange={setPage}
        />
      );
    }

    render(<Pager />);
    expect(screen.getByRole("button", { name: "上一页" })).toBeDisabled();
    fireEvent.click(screen.getByRole("button", { name: "下一页" }));
    expect(screen.getByRole("button", { name: "2" })).toHaveAttribute(
      "aria-current",
      "page",
    );
    fireEvent.click(screen.getByRole("button", { name: "4" }));
    expect(screen.getByRole("button", { name: "下一页" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "上一页" })).toBeEnabled();
  });

  it("hides when there is only one page", () => {
    render(
      <FeaturePagination
        page={1}
        totalPages={1}
        ariaLabel="演示分页"
        onPageChange={() => undefined}
      />,
    );
    expect(screen.queryByRole("navigation", { name: "演示分页" })).toBeNull();
  });

  it("clamps discovery card copy to three lines so the grid stays aligned", () => {
    const featuresCss = readFileSync(
      path.resolve(process.cwd(), "src", "app", "styles", "features.css"),
      "utf8",
    );
    const bodyBlock =
      featuresCss.match(/\.fy-feature-card-body\s*\{[^}]*\}/s)?.[0] ?? "";
    expect(bodyBlock).toContain(".fy-feature-card-body");
    expect(bodyBlock).toMatch(/display:\s*-webkit-box/);
    expect(bodyBlock).toMatch(/overflow:\s*hidden/);
    expect(bodyBlock).toMatch(/-webkit-line-clamp:\s*3/);
    expect(featuresCss).toMatch(
      /\.fy-feature-card\s*\{[^}]*display:\s*flex;[^}]*flex-direction:\s*column;/s,
    );
    expect(featuresCss).toMatch(
      /\.fy-feature-grid\s*\{[^}]*align-items:\s*stretch;/s,
    );
  });

  it("gives discovery cards an independent scroller and leaves detail scroll without overflow", () => {
    const featuresCss = readFileSync(
      path.resolve(process.cwd(), "src", "app", "styles", "features.css"),
      "utf8",
    );
    expect(featuresCss).toMatch(
      /\.fy-feature-discovery-scroll\s*\{[^}]*overflow:\s*auto;/s,
    );
    const detailBlock =
      featuresCss.match(/\.fy-feature-detail-scroll\s*\{[^}]*\}/s)?.[0] ?? "";
    expect(detailBlock).toContain(".fy-feature-detail-scroll");
    expect(detailBlock).not.toMatch(/overflow\s*:/);
  });
});
