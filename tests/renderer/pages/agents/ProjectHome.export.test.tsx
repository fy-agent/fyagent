import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { it, expect, vi } from "vitest";
import { ProjectHome } from "@/pages/agents/project-home";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";

it("keeps an uncertain export tied to its project after a failed switch", async () => {
  const user = userEvent.setup();
  const { projectHome: port } = createBrowserFeaturePorts();
  const a = { id: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa", name: "上一个项目" };
  const b = { id: "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb", name: "下一个项目" };
  const view = {
    scope: "11111111-1111-4111-8111-111111111111",
    projects: [a, b],
    current: {
      ...a,
      revision: "a".repeat(64),
      items: [],
      seats: [],
      pendingItems: [],
    },
  };
  port.read = vi.fn(async () => view);
  port.select = vi.fn(async () => {
    throw new Error("stale");
  });
  let fail!: (reason: string) => void;
  port.exportHistory = vi.fn(
    () =>
      new Promise<never>((_, reject) => {
        fail = reject;
      }),
  );
  render(<ProjectHome port={port} active />);
  const button = await screen.findByRole("button", { name: "下一个项目" });
  await user.click(screen.getByRole("button", { name: "导出本地历史" }));
  expect(port.exportHistory).toHaveBeenCalledTimes(1);
  await user.click(button);
  expect(port.select).toHaveBeenCalledTimes(1);
  expect(await screen.findByText(/仍停留在当前项目/)).toBeVisible();
  expect(screen.getByRole("button", { name: "导出中…" })).toBeDisabled();
  fail("pending_verification");
  expect(await screen.findByText(/还不能确定是否已导出/)).toBeVisible();
  expect(button).toBeEnabled();
});
