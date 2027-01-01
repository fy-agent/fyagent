import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import type { ChangeSnapshotSummary } from "@/shared/features/change-snapshots";
import { ChangeHistoryDialog } from "@/shared/features/change-snapshots-ui/ChangeHistoryDialog";
import { FeatureProvider } from "@/shared/features/provider";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { createChangeSnapshotsPort } from "@/shared/platform/tauri/feature-ports/changeSnapshots";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

const snapshotId = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaa1";
const reviewId = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbb2";
const other = "cccccccc-cccc-4ccc-8ccc-ccccccccccc3";
const interrupted: ChangeSnapshotSummary = {
  snapshotId,
  createdAt: "2026-12-02T01:40:00.000Z",
  actionType: "prompt.upsert",
  summary: "修改提示词",
  apps: ["claude"],
  affectedPaths: ["~/.claude/CLAUDE.md"],
  canUndo: false,
  undoneAt: null,
  interrupted: true,
};
const preview = {
  snapshotId,
  reviewId,
  filesChanged: true,
  databaseChanged: false,
};
const kept = { snapshotId, status: "kept" };
const check = { name: "核对中断操作" };
const keep = { name: "保留当前配置" };

beforeEach(() => {
  vi.stubGlobal("PointerEvent", MouseEvent);
  vi.stubGlobal("isTauri", true);
  invoke.mockReset();
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

function history(rows = [interrupted]) {
  const ports = createBrowserFeaturePorts();
  ports.changeSnapshots = createChangeSnapshotsPort();
  invoke.mockResolvedValueOnce(rows);
  render(
    <FeatureProvider ports={ports}>
      <ChangeHistoryDialog open onClose={vi.fn()} />
    </FeatureProvider>,
  );
  return userEvent.setup();
}

it("只给中断记录提供核对入口，键盘取消不写，普通历史仍可撤销和筛选", async () => {
  const base = { ...interrupted };
  delete base.interrupted;
  const user = history([
    interrupted,
    { ...base, snapshotId: other, summary: "普通变更", canUndo: true },
    { ...base, snapshotId: reviewId, summary: "旧版变更" },
  ]);
  await screen.findByText(interrupted.summary);
  const action = screen.getByRole("button", check);
  expect(screen.getAllByRole("button", { name: "撤销" })).toHaveLength(1);
  const legacyEntry = screen.getByText("旧版变更").closest("article")!;
  expect(within(legacyEntry).getByText("不可撤销")).toBeVisible();
  const interruptedEntry = screen
    .getByText(interrupted.summary)
    .closest("article")!;
  expect(within(interruptedEntry).getByText("待核对")).toBeVisible();
  expect(invoke).toHaveBeenCalledTimes(1);
  invoke.mockResolvedValueOnce(preview);
  action.focus();
  await user.keyboard("{Enter}");
  const review = within(await screen.findByRole("dialog", check));
  expect(review.getByText(/上次操作的结果仍不确定/)).toBeVisible();
  expect(review.getByText(/请先核对当前配置/)).toBeVisible();
  expect(review.getByText(/配置文件有变化/)).toHaveTextContent(
    "本机记录无变化",
  );
  expect(review.getByText("~/.claude/CLAUDE.md")).toBeVisible();
  await waitFor(() =>
    expect(review.getByRole("button", { name: "取消" })).toHaveFocus(),
  );
  await user.keyboard("{Escape}");
  await waitFor(() => expect(action).toHaveFocus());
  expect(invoke.mock.calls).toEqual([
    ["list_change_snapshots", { limit: 30 }],
    ["preview_interrupted_config", { snapshotId }],
  ]);
  await user.click(screen.getByRole("checkbox", { name: "仅看可撤销" }));
  expect(screen.queryByRole("button", check)).toBeNull();
  expect(screen.getByText("普通变更")).toBeVisible();
});

it("明确确认只使用本次核对编号，防重复提交，并在读回后说明解除范围", async () => {
  const user = history();
  const action = await screen.findByRole("button", check);
  let finish!: () => void;
  invoke
    .mockResolvedValueOnce({
      ...preview,
      filesChanged: false,
      databaseChanged: true,
    })
    .mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = () => resolve(kept);
        }),
    )
    .mockResolvedValueOnce([]);
  await user.click(action);
  const confirm = await screen.findByRole("button", keep);
  expect(screen.getByText(/配置文件无变化/)).toHaveTextContent(
    "本机记录有变化",
  );
  expect(screen.getByText(/不会重新执行/)).toBeVisible();
  expect(invoke).toHaveBeenCalledTimes(2);
  fireEvent.click(confirm);
  fireEvent.click(confirm);
  await waitFor(() => expect(invoke).toHaveBeenCalledTimes(3));
  await user.keyboard("{Escape}");
  expect(screen.getByRole("button", { name: "正在确认…" })).toBeDisabled();
  await act(async () => finish());
  expect(await screen.findByText(/已保留当前配置/)).toHaveTextContent("只解除");
  expect(screen.queryByRole("button", check)).toBeNull();
  expect(screen.queryByText(/已撤销|已应用|操作成功/)).toBeNull();
  expect(invoke.mock.calls).toEqual([
    ["list_change_snapshots", { limit: 30 }],
    ["preview_interrupted_config", { snapshotId }],
    ["keep_interrupted_config", { snapshotId, reviewId }],
    ["list_change_snapshots", { limit: 30 }],
  ]);
});

it.each(["expired", "lost", "wrongId", "stillPending"])(
  "确认后先重新读取，不能确认时不报成功或自动重写 (%s)",
  async (issue) => {
    const user = history();
    const action = await screen.findByRole("button", check);
    invoke.mockResolvedValueOnce(preview);
    if (issue === "expired" || issue === "lost")
      invoke.mockRejectedValueOnce(new Error("PRIVATE-RAW-" + issue));
    else
      invoke.mockResolvedValueOnce(
        issue === "wrongId" ? { ...kept, snapshotId: other } : kept,
      );
    invoke.mockResolvedValueOnce(issue === "lost" ? [] : [interrupted]);
    await user.click(action);
    await user.click(await screen.findByRole("button", keep));
    expect(await screen.findByText(/无法确认处理结果/)).toBeVisible();
    expect(screen.queryByText(/已保留当前配置|PRIVATE-RAW/)).toBeNull();
    expect(invoke.mock.calls.map(([name]) => name)).toEqual([
      "list_change_snapshots",
      "preview_interrupted_config",
      "keep_interrupted_config",
      "list_change_snapshots",
    ]);
    expect(screen.queryByRole("button", keep)).toBeNull();
    if (issue !== "lost") {
      invoke.mockResolvedValueOnce({ ...preview, reviewId: other });
      await user.click(screen.getByRole("button", check));
      await screen.findByRole("button", keep);
      expect(invoke).toHaveBeenLastCalledWith("preview_interrupted_config", {
        snapshotId,
      });
    }
  },
);

it("核对失败会刷新，列表读取失败时不能用旧核对继续", async () => {
  const user = history();
  const action = await screen.findByRole("button", check);
  invoke
    .mockRejectedValueOnce("PRIVATE-RAW")
    .mockRejectedValueOnce("PRIVATE-RAW");
  await user.click(action);
  expect(await screen.findByText(/无法读取变更历史/)).toBeVisible();
  expect(screen.queryByText(/PRIVATE-RAW/)).toBeNull();
  expect(screen.queryByRole("button", keep)).toBeNull();
  expect(invoke).toHaveBeenCalledTimes(3);
  expect(invoke).toHaveBeenLastCalledWith("list_change_snapshots", {
    limit: 30,
  });
});

it("取消读取后不接受旧核对的迟到回包", async () => {
  const user = history();
  const action = await screen.findByRole("button", check);
  let finish!: () => void;
  invoke
    .mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = () => resolve(preview);
        }),
    )
    .mockResolvedValueOnce({ ...preview, reviewId: other })
    .mockResolvedValueOnce(kept)
    .mockResolvedValueOnce([]);
  await user.click(action);
  await user.click(await screen.findByRole("button", { name: "取消" }));
  await user.click(action);
  await screen.findByRole("button", keep);
  await act(async () => finish());
  await user.click(screen.getByRole("button", keep));
  await screen.findByText(/已保留当前配置/);
  expect(invoke.mock.calls[3]).toEqual([
    "keep_interrupted_config",
    { snapshotId, reviewId: other },
  ]);
});

it("中断项出现矛盾的撤销标记时不允许写入，其他记录照常可用", async () => {
  const regular = {
    ...interrupted,
    snapshotId: other,
    canUndo: true,
    summary: "可用记录",
  };
  delete regular.interrupted;
  history([{ ...interrupted, canUndo: true }, regular]);
  const entry = (await screen.findByText(interrupted.summary)).closest(
    "article",
  )!;
  expect(within(entry).queryByRole("button", check)).toBeNull();
  expect(within(entry).queryByRole("button", { name: "撤销" })).toBeNull();
  expect(screen.getByRole("button", { name: "撤销" })).toBeEnabled();
  expect(screen.getByText(/可撤销 1 条/)).toBeVisible();
  expect(invoke).toHaveBeenCalledTimes(1);
});

it.each(["unavailable", "stale"])(
  "键盘核对失败后将焦点落在重读结果，再按 Tab 可重新核对 (%s)",
  async (issue) => {
    const user = history();
    const action = await screen.findByRole("button", check);
    if (issue === "stale") invoke.mockResolvedValueOnce(preview);
    invoke
      .mockRejectedValueOnce("PRIVATE-RAW")
      .mockResolvedValueOnce([interrupted]);
    action.focus();
    await user.keyboard("{Enter}");
    if (issue === "stale") {
      const confirm = await screen.findByRole("button", keep);
      await waitFor(() =>
        expect(screen.getByRole("button", { name: "取消" })).toHaveFocus(),
      );
      await user.tab();
      expect(confirm).toHaveFocus();
      await user.keyboard("{Enter}");
    }
    const message = await screen.findByText(
      issue === "stale" ? /无法确认处理结果/ : /暂时无法核对当前配置/,
    );
    await waitFor(() =>
      expect(document.activeElement?.textContent).toBe(message.textContent),
    );
    await user.tab();
    expect(await screen.findByRole("button", check)).toHaveFocus();
    expect(invoke).toHaveBeenCalledTimes(issue === "stale" ? 4 : 3);
  },
);

it("重读迟到时不会从用户已选择的筛选框抢走焦点", async () => {
  const user = history();
  const action = await screen.findByRole("button", check);
  let finish!: () => void;
  invoke.mockRejectedValueOnce("PRIVATE-RAW").mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finish = () => resolve([interrupted]);
      }),
  );
  await user.click(action);
  await waitFor(() => expect(invoke).toHaveBeenCalledTimes(3));
  const filter = await screen.findByRole("checkbox", { name: "仅看可撤销" });
  filter.focus();
  await act(async () => finish());
  await screen.findByText(/暂时无法核对当前配置/);
  expect(filter).toHaveFocus();
});

it("同一条记录再次核对后取消，返焦本次入口而非上一次的提示", async () => {
  const user = history();
  const action = await screen.findByRole("button", check);
  vi.spyOn(action, "getBoundingClientRect").mockReturnValue(
    new DOMRect(32, 130, 120, 36),
  );
  invoke
    .mockRejectedValueOnce("PRIVATE-RAW")
    .mockResolvedValueOnce([interrupted])
    .mockResolvedValueOnce(preview);
  await user.click(action);
  const message = await screen.findByText(/暂时无法核对当前配置/);
  await waitFor(() =>
    expect(document.activeElement?.textContent).toBe(message.textContent),
  );
  await user.tab();
  await act(
    () =>
      new Promise<void>((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
      ),
  );
  expect(action).toHaveFocus();
  await user.keyboard("{Enter}");
  await screen.findByRole("button", keep);
  await user.keyboard("{Escape}");
  await waitFor(() => expect(action).toHaveFocus());
  expect(screen.queryByText(/暂时无法核对当前配置/)).toBeNull();
  expect(invoke).toHaveBeenCalledTimes(4);
});
