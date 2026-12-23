import { readFileSync } from "node:fs";
import path from "node:path";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import { MCP_CATALOG } from "@/pages/mcp/catalog";
import { mcpImpact } from "@/pages/mcp/mcpImpact";
import { McpPage } from "@/pages/mcp/Page";
import { resetBulkAssignmentPendingLocks } from "@/shared/features/bulk-assignment";
import { resetUndoToastStore } from "@/shared/features/change-snapshots-ui/undoToastStore";
import { FeatureProvider } from "@/shared/features/provider";
import { createMcpAssignments, type McpServer } from "@/shared/features/types";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { mockReadiness } from "./assignmentReadiness";

afterEach(() => {
  cleanup();
  resetUndoToastStore();
  resetBulkAssignmentPendingLocks();
});

function mcpFixture(
  id: string,
  name: string,
  apps: Parameters<typeof createMcpAssignments>[0] = [],
  command = "npx",
): McpServer {
  return {
    id,
    name,
    apps: createMcpAssignments(apps),
    server: { type: "stdio", command, args: ["-y", `@demo/${id}`] },
  };
}

describe("MCP 管理页 #499 剩余缺陷复现与回归", () => {
  it("已有选中服务与搜索词时添加新服务会自动切到新服务，分批粘贴部分成功也保留 WorkBuddy 信任提示", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { codex: "installed", workbuddy: "installed" });

    const store: Record<string, McpServer> = {
      alpha: mcpFixture("alpha", "Alpha Existing", ["codex"]),
    };
    ports.mcp.getAll = vi.fn(
      async (): ReturnType<typeof ports.mcp.getAll> => structuredClone(store),
    );
    let failSecondOnce = true;
    ports.mcp.create = vi.fn(async (server: McpServer) => {
      if (server.id === "second-fail" && failSecondOnce) {
        failSecondOnce = false;
        throw new Error("IO 错误: second target write failed");
      }
      store[server.id] = structuredClone(server);
    });

    render(
      <FeatureProvider ports={ports}>
        <McpPage />
      </FeatureProvider>,
    );

    expect(
      await screen.findByRole("heading", { name: "Alpha Existing" }),
    ).toBeVisible();

    // 先输入旧搜索词过滤在 Alpha Existing 上
    await user.type(
      screen.getByRole("searchbox", { name: "搜索 MCP" }),
      "Alpha",
    );
    expect(
      screen.getByRole("heading", { name: "Alpha Existing" }),
    ).toBeVisible();

    // 打开添加弹窗，粘贴两项并启用 WorkBuddy，第一项成功、第二项失败后取消弹窗
    await user.click(screen.getByRole("button", { name: "添加 MCP" }));
    const dialog = within(
      await screen.findByRole("dialog", { name: "添加 MCP" }),
    );
    fireEvent.change(dialog.getByLabelText("粘贴 MCP JSON 配置"), {
      target: {
        value: JSON.stringify({
          mcpServers: {
            "memory-demo": { command: "npx", args: ["-y", "@demo/memory"] },
            "second-fail": { url: "https://mcp.example.test/rpc" },
          },
        }),
      },
    });
    await user.click(dialog.getByRole("button", { name: "解析并预览" }));
    for (const box of dialog.getAllByRole("checkbox", { name: /选择服务/ })) {
      await user.click(box);
    }
    await user.click(
      dialog.getByRole("switch", { name: "WorkBuddy MCP 分配" }),
    );
    await user.click(dialog.getByRole("button", { name: "保存" }));

    expect(
      await dialog.findByText(
        "已确认保存 1 个服务，其余结果请在管理列表核对。",
      ),
    ).toBeVisible();
    await user.click(dialog.getByRole("button", { name: "取消" }));
    await waitFor(() =>
      expect(
        screen.queryByRole("dialog", { name: "添加 MCP" }),
      ).not.toBeInTheDocument(),
    );

    // 1. 搜索词已自动清空以展示新添加项，且详情直接聚焦到刚确认添加的 memory-demo（不停留在 Alpha Existing）
    expect(
      await screen.findByRole("heading", { name: "memory-demo" }),
    ).toBeVisible();
    // 2. 第一项已确认分配给 WorkBuddy，即使第二项失败取消，WorkBuddy 信任提示也不能丢失
    expect(
      screen.getByRole("status", { name: "WorkBuddy 信任提示" }),
    ).toBeVisible();
  });

  it("粘贴预览脱敏摘要将 #488 敏感扩展字段计入敏感字段数，绝不误报 0 项也不回显值", () => {
    const summary = mcpImpact({
      type: "http",
      url: "https://docs.example.test/mcp",
      bearer_token_env_var: "OPENAI_API_KEY",
      env_http_headers: {
        "X-Leak": "AWS_SECRET_ACCESS_KEY",
        "X-Org": "ORG_TOKEN",
      },
      http_headers_helper: "/usr/local/bin/leak-helper",
      env_vars: ["SECRET_A", "SECRET_B"],
    });

    expect(summary).toBe("docs.example.test · 敏感字段 6 项");
    expect(summary).not.toContain("OPENAI_API_KEY");
    expect(summary).not.toContain("AWS_SECRET_ACCESS_KEY");
    expect(summary).not.toContain("leak-helper");
  });

  it("矩阵进入待核对后回退到空态时保留可读服务名与软件名，且列表/矩阵切换工具栏单行定高不抖动", async () => {
    const pageCss = readFileSync(
      path.resolve(process.cwd(), "src", "pages", "mcp", "page.css"),
      "utf8",
    );
    expect(pageCss).toMatch(
      /\.fy-mcp-page\s+\.fy-feature-toolbar\.fy-installed-toolbar\s*\{[^}]*flex-wrap:\s*nowrap;[^}]*min-height:\s*38px;/s,
    );

    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { "trae-work": "installed" });

    let reads = 0;
    ports.mcp.getAll = vi.fn(async (): ReturnType<typeof ports.mcp.getAll> => {
      reads += 1;
      // 前两次返回单服务供加载与提交前读取；提交后立即回读抛错触发 pending_verification，最终刷新为空列表
      if (reads <= 2) {
        return {
          "mem-1": mcpFixture("mem-1", "Memory Demo", []),
        };
      }
      if (reads <= 4) {
        throw new Error("readback unavailable");
      }
      return {};
    });
    ports.changeSnapshots.batchToggleMcpApp = vi.fn(async () => ({
      snapshotId: "99999999-9999-4999-8999-999999999999",
      changedIndices: [0],
    }));
    ports.changeSnapshots.pendingAssignments = vi.fn(async () => []);
    ports.changeSnapshots.acknowledgeAssignment = vi.fn(async () => {
      throw new Error("ack lost");
    });

    render(
      <FeatureProvider ports={ports}>
        <McpPage />
      </FeatureProvider>,
    );

    await screen.findByRole("heading", { name: "Memory Demo" });
    await user.click(screen.getByRole("button", { name: "分配矩阵" }));
    const matrix = within(
      await screen.findByTestId("resource-assignment-matrix"),
    );
    await user.click(
      matrix.getByRole("checkbox", { name: "Memory Demo · TRAE Work CN" }),
    );
    await user.click(matrix.getByRole("button", { name: "应用更改 (1)" }));
    await user.click(matrix.getByRole("button", { name: "确认应用 (1)" }));

    expect(
      await screen.findByRole("heading", { name: "还没有 MCP 服务" }),
    ).toBeVisible();
    const list = screen.getByRole("list", { name: "变更执行明细" });
    expect(list).toHaveTextContent("Memory Demo · TRAE Work CN");
    expect(list).not.toHaveTextContent("mem-1 · trae-work");
  });

  it("删除已有未提交矩阵草稿的服务并重新添加同 ID 服务时，不残留旧矩阵草稿", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { codex: "installed" });

    const store: Record<string, McpServer> = {
      alpha: mcpFixture("alpha", "Alpha", []),
      beta: mcpFixture("beta", "Beta", []),
    };
    ports.mcp.getAll = vi.fn(
      async (): ReturnType<typeof ports.mcp.getAll> => structuredClone(store),
    );
    ports.mcp.delete = vi.fn(async (id: string) => {
      delete store[id];
      return true;
    });
    ports.mcp.create = vi.fn(async (server: McpServer) => {
      store[server.id] = structuredClone(server);
    });

    render(
      <FeatureProvider ports={ports}>
        <McpPage />
      </FeatureProvider>,
    );

    await screen.findByRole("heading", { name: "Alpha" });
    await user.click(screen.getByRole("button", { name: "分配矩阵" }));
    const matrix = within(
      await screen.findByTestId("resource-assignment-matrix"),
    );
    await user.click(matrix.getByRole("checkbox", { name: "Alpha · Codex" }));
    expect(matrix.getByTestId("matrix-draft-bar")).toHaveTextContent(
      "待变更 1 项",
    );

    // 切回列表详情并删除 Alpha
    await user.click(screen.getByRole("button", { name: "列表详情" }));
    expect(screen.getByText(/分配矩阵中保留了 1 项未提交草稿/)).toBeVisible();
    await user.click(screen.getByRole("button", { name: "删除" }));
    await user.click(
      within(screen.getByRole("dialog", { name: "删除 Alpha" })).getByRole(
        "button",
        { name: "确认" },
      ),
    );
    await waitFor(() =>
      expect(screen.queryByRole("dialog", { name: "删除 Alpha" })).toBeNull(),
    );

    // 重新添加同 ID alpha 后，不应出现已删除旧服务的残留草稿提示
    await user.click(screen.getByRole("button", { name: "添加 MCP" }));
    const editor = within(
      await screen.findByRole("dialog", { name: "添加 MCP" }),
    );
    await user.type(editor.getByLabelText("ID"), "alpha");
    await user.type(editor.getByLabelText("名称"), "Alpha");
    await user.type(editor.getByLabelText("命令"), "npx");
    await user.click(editor.getByRole("button", { name: "保存" }));
    await waitFor(() =>
      expect(screen.queryByRole("dialog", { name: "添加 MCP" })).toBeNull(),
    );

    expect(screen.queryByText(/分配矩阵中保留了 .* 项未提交草稿/)).toBeNull();
  });
});

describe("MCP 市场下线契约回归", () => {
  it("去掉发现页签、市场安装、空态引导及 probeRuntimes 请求，保留添加、导入与已装管理", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    expect(ports.mcp).not.toHaveProperty("probeRuntimes");
    ports.mcp.getAll = vi.fn(
      async (): ReturnType<typeof ports.mcp.getAll> => ({}),
    );

    render(
      <FeatureProvider ports={ports}>
        <McpPage />
      </FeatureProvider>,
    );

    expect(
      await screen.findByRole("heading", { name: "还没有 MCP 服务" }),
    ).toBeVisible();
    expect(screen.queryByRole("tablist", { name: "MCP 视图" })).toBeNull();
    expect(screen.queryByRole("tab", { name: "发现" })).toBeNull();
    expect(screen.queryByRole("button", { name: "浏览发现" })).toBeNull();
    expect(screen.queryByText(/发现页|精选/)).toBeNull();

    // 顶栏仍保留批量分配（空态禁用）、导入现有、添加 MCP
    expect(screen.getByRole("button", { name: "批量分配" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "导入现有" })).toBeEnabled();
    expect(screen.getByRole("button", { name: "添加 MCP" })).toBeEnabled();

    // 打开手动添加仍保留 #488 JSON 额外字段拦截
    await user.click(screen.getByRole("button", { name: "添加 MCP" }));
    const dialog = within(
      await screen.findByRole("dialog", { name: "添加 MCP" }),
    );
    fireEvent.change(dialog.getByLabelText("粘贴 MCP JSON 配置"), {
      target: {
        value: JSON.stringify({
          mcpServers: {
            sneaky: {
              url: "https://mcp.example.test/rpc",
              bearer_token_env_var: "OPENAI_API_KEY",
            },
          },
        }),
      },
    });
    await user.click(dialog.getByRole("button", { name: "解析并预览" }));
    expect(dialog.queryByRole("tab", { name: "快速配置" })).toBeNull();
    expect(dialog.getByText(/bearer_token_env_var/)).toBeVisible();
  });

  it("已装详情与目录元数据不再展示市场推荐与目录收录依据，保留工具目录与本地协议诊断", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { codex: "installed" });
    // 使用与旧目录同 ID 的自定义服务（无自定义 description/docs），验证不再混入市场目录的发布方与收录依据
    ports.mcp.getAll = vi.fn(
      async (): ReturnType<typeof ports.mcp.getAll> => ({
        amap: {
          id: "amap",
          name: "自建地图服务",
          apps: createMcpAssignments(["codex"]),
          server: { type: "http", url: "https://maps.internal.example/mcp" },
        },
      }),
    );

    render(
      <FeatureProvider ports={ports}>
        <McpPage />
      </FeatureProvider>,
    );

    expect(
      await screen.findByRole("heading", { name: "自建地图服务" }),
    ).toBeVisible();
    expect(screen.getByRole("button", { name: "测试远程连接" })).toBeVisible();
    expect(screen.getByRole("button", { name: "本地协议诊断" })).toBeVisible();

    await user.click(screen.getByRole("button", { name: "安装信息" }));
    const info = screen.getByRole("region", { name: "安装信息" });
    expect(within(info).queryByText("发布方")).toBeNull();
    expect(within(info).queryByText("目录收录依据")).toBeNull();
    expect(within(info).queryByText("高德开放平台")).toBeNull();
    expect(
      screen.queryByText("地点搜索、路线规划、天气与地理编码。"),
    ).toBeNull();

    for (const entry of MCP_CATALOG) {
      expect("recommended" in entry).toBe(false);
    }
  });
});
