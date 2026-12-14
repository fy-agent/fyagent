import {
  cleanup,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";

import { McpPage } from "@/pages/mcp/Page";
import { findCatalogItem } from "@/pages/mcp/catalog";
import { currentMcpLaunchPlatform } from "@/shared/features/mcpLaunch";
import { FeatureProvider } from "@/shared/features/provider";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { mockReadiness } from "./assignmentReadiness";

const scope = "123e4567-e89b-12d3-a456-426614174000";
vi.mock("@/shared/features/active-project", () => ({
  useActiveProject: () => ({ data: { id: "example", scope }, isError: false }),
}));
afterEach(cleanup);

it("矩阵按权限预设和本地变更筛选，不会探测或触发写入", async () => {
  const user = userEvent.setup();
  const ports = createBrowserFeaturePorts();
  mockReadiness(ports, { codex: "installed" });
  const gitee = findCatalogItem("gitee")!.build(
    { token: "synthetic-marker", access: "full" },
    ["codex"],
    currentMcpLaunchPlatform(),
  );
  const other = { ...gitee, id: "custom", name: "自定义服务" };
  ports.mcp.getAll = vi.fn(async () => ({ gitee, custom: other }));
  ports.toolCatalog.readDrift = vi.fn(
    async () => new Map([["custom", "changed" as const]]),
  );
  ports.toolCatalog.read = vi.fn();
  ports.toolCatalog.probe = vi.fn();
  ports.changeSnapshots.batchToggleMcpApp = vi.fn();
  render(
    <FeatureProvider ports={ports}>
      <McpPage />
    </FeatureProvider>,
  );
  const open = await screen.findByRole("button", { name: "分配矩阵" });
  expect(ports.toolCatalog.readDrift).not.toHaveBeenCalled();
  await user.click(open);
  const matrix = within(
    await screen.findByTestId("resource-assignment-matrix"),
  );
  const filter = matrix.getByRole("combobox", { name: "权限与变化" });
  await waitFor(() =>
    expect(ports.toolCatalog.readDrift).toHaveBeenCalledWith(scope),
  );
  await user.selectOptions(filter, "可写或外发预设");
  expect(
    matrix.getByRole("checkbox", { name: "Gitee MCP · Codex" }),
  ).toBeVisible();
  expect(
    matrix.queryByRole("checkbox", { name: "自定义服务 · Codex" }),
  ).toBeNull();
  await user.selectOptions(filter, "已变化");
  expect(
    matrix.getByRole("checkbox", { name: "自定义服务 · Codex" }),
  ).toBeVisible();
  expect(
    matrix.queryByRole("checkbox", { name: "Gitee MCP · Codex" }),
  ).toBeNull();
  expect(ports.toolCatalog.readDrift).toHaveBeenCalledTimes(1);
  expect(ports.toolCatalog.read).not.toHaveBeenCalled();
  expect(ports.toolCatalog.probe).not.toHaveBeenCalled();
  expect(ports.changeSnapshots.batchToggleMcpApp).not.toHaveBeenCalled();
  expect(document.body).not.toHaveTextContent("synthetic-marker");
});

it("目录记录暂不可用时仍可核对变化未知的绑定，不把它们当成已验证", async () => {
  const user = userEvent.setup();
  const ports = createBrowserFeaturePorts();
  mockReadiness(ports, { codex: "installed" });
  const gitee = findCatalogItem("gitee")!.build(
    { token: "synthetic-marker", access: "readonly" },
    ["codex"],
    currentMcpLaunchPlatform(),
  );
  ports.mcp.getAll = vi.fn(async () => ({ gitee }));
  ports.toolCatalog.readDrift = vi
    .fn()
    .mockRejectedValue(new Error("synthetic-marker"));
  ports.toolCatalog.probe = vi.fn();
  render(
    <FeatureProvider ports={ports}>
      <McpPage />
    </FeatureProvider>,
  );
  await user.click(await screen.findByRole("button", { name: "分配矩阵" }));
  const matrix = within(
    await screen.findByTestId("resource-assignment-matrix"),
  );
  const filter = matrix.getByRole("combobox", { name: "权限与变化" });
  await waitFor(() =>
    expect(ports.toolCatalog.readDrift).toHaveBeenCalledWith(scope),
  );
  await user.selectOptions(filter, "只读预设");
  expect(
    matrix.getByRole("checkbox", { name: "Gitee MCP · Codex" }),
  ).toBeChecked();
  await user.selectOptions(filter, "变化待核对");
  expect(
    matrix.getByRole("checkbox", { name: "Gitee MCP · Codex" }),
  ).toBeChecked();
  await user.selectOptions(filter, "已变化");
  expect(
    matrix.queryByRole("checkbox", { name: "Gitee MCP · Codex" }),
  ).toBeNull();
  expect(document.body).not.toHaveTextContent("synthetic-marker");
  expect(ports.toolCatalog.probe).not.toHaveBeenCalled();
});
