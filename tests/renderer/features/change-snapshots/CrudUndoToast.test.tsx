import {
  act,
  cleanup,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createMemoryRouter, RouterProvider } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { AgentPromptsSection } from "@/pages/agents/AgentPromptsSection";
import { McpPage } from "@/pages/mcp/Page";
import { PromptsPage } from "@/pages/prompts/Page";
import { UndoToastRegion } from "@/shared/features/change-snapshots-ui/UndoToastRegion";
import { resetUndoToastStore } from "@/shared/features/change-snapshots-ui/undoToastStore";
import {
  PRODUCT_DIRECTORY,
  type McpTargetId,
} from "@/shared/features/directory";
import type { FeaturePorts } from "@/shared/features/ports";
import { FeatureProvider } from "@/shared/features/provider";
import {
  PROMPT_APP_IDS,
  type ManagedPrompt,
  type McpServer,
  type PromptAppId,
} from "@/shared/features/types";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { PrimaryBlockerProvider } from "@/shared/ui/PrimaryBlocker";
import { mockReadiness } from "../../pages/mcp/assignmentReadiness";

const SNAPSHOT_CREATE = "11111111-1111-4111-8111-111111111111";
const SNAPSHOT_UPDATE = "22222222-2222-4222-8222-222222222222";
const SNAPSHOT_DELETE = "33333333-3333-4333-8333-333333333333";
const SNAPSHOT_ENABLE = "44444444-4444-4444-8444-444444444444";

function makeMcpApps(enabled: readonly McpTargetId[] = []): McpServer["apps"] {
  return {
    claude: enabled.includes("claude"),
    codex: enabled.includes("codex"),
    gemini: false,
    grokbuild: enabled.includes("grokbuild"),
    opencode: enabled.includes("opencode"),
    hermes: false,
    workbuddy: enabled.includes("workbuddy"),
    qoderwork: enabled.includes("qoderwork"),
    "trae-work": enabled.includes("trae-work"),
  };
}

function mockInstalledReadiness(ports: FeaturePorts) {
  mockReadiness(ports, {
    "claude-code": "installed",
    codex: "installed",
    grokbuild: "installed",
    opencode: "installed",
    workbuddy: "installed",
    qoderwork: "installed",
    "trae-work": "installed",
  });
}

function makePrompt(id: string, name: string, enabled = false): ManagedPrompt {
  return {
    id,
    name,
    description: `${name} 描述`,
    content: `${name} 正文`,
    enabled,
    createdAt: 1_700_000_000,
    updatedAt: 1_700_000_100,
  };
}

function makeStatefulPromptPorts(
  initial: Partial<Record<PromptAppId, ManagedPrompt[]>>,
  snapshotByOp: {
    upsert?: string | null;
    enable?: string | null;
    delete?: string | null;
  },
) {
  const stores = Object.fromEntries(
    PROMPT_APP_IDS.map((app) => [
      app,
      (initial[app] ?? []).map((item) => ({ ...item })),
    ]),
  ) as Record<PromptAppId, ManagedPrompt[]>;
  const ports = createBrowserFeaturePorts();
  ports.prompts.getAll = vi.fn(async (app: PromptAppId) =>
    stores[app].map((item) => ({ ...item })),
  );
  ports.prompts.getCurrentFileContent = vi.fn(async (app: PromptAppId) => {
    const active = stores[app].find((item) => item.enabled);
    return active ? active.content : null;
  });
  ports.prompts.upsert = vi.fn(
    async (app: PromptAppId, item: ManagedPrompt) => {
      const existingIndex = stores[app].findIndex((row) => row.id === item.id);
      if (existingIndex >= 0) {
        stores[app][existingIndex] = { ...item };
      } else {
        stores[app].push({ ...item });
      }
      return snapshotByOp.upsert !== undefined
        ? { changed: true, snapshotId: snapshotByOp.upsert }
        : undefined;
    },
  );
  ports.prompts.enable = vi.fn(async (app: PromptAppId, id: string) => {
    stores[app] = stores[app].map((row) => ({
      ...row,
      enabled: row.id === id,
    }));
    return snapshotByOp.enable !== undefined
      ? { changed: true, snapshotId: snapshotByOp.enable }
      : undefined;
  });
  ports.prompts.delete = vi.fn(async (app: PromptAppId, id: string) => {
    stores[app] = stores[app].filter((row) => row.id !== id);
    return snapshotByOp.delete !== undefined
      ? { changed: true, snapshotId: snapshotByOp.delete }
      : undefined;
  });
  return { ports, stores };
}

function renderPromptsWithToasts(ports: FeaturePorts) {
  const router = createMemoryRouter(
    [
      {
        path: "/prompts",
        element: (
          <PrimaryBlockerProvider>
            <PromptsPage />
            <UndoToastRegion />
          </PrimaryBlockerProvider>
        ),
      },
    ],
    { initialEntries: ["/prompts?target=claude"] },
  );
  return render(
    <FeatureProvider ports={ports}>
      <RouterProvider router={router} />
    </FeatureProvider>,
  );
}

beforeEach(() => {
  resetUndoToastStore();
});

afterEach(() => {
  cleanup();
  resetUndoToastStore();
});

describe("MCP CRUD undo toast", () => {
  it("emits [撤销] toast on MCP create, upsert, and delete when snapshotId is returned", async () => {
    const user = userEvent.setup();
    const store: Record<string, McpServer> = {};
    const ports = createBrowserFeaturePorts();
    mockInstalledReadiness(ports);
    ports.mcp.getAll = vi.fn(async () => structuredClone(store));
    ports.mcp.create = vi.fn(async (server: McpServer) => {
      store[server.id] = structuredClone(server);
      return { changed: true, snapshotId: SNAPSHOT_CREATE };
    });
    ports.mcp.upsert = vi.fn(async (server: McpServer) => {
      store[server.id] = structuredClone(server);
      return { changed: true, snapshotId: SNAPSHOT_UPDATE };
    });
    ports.mcp.delete = vi.fn(async (id: string) => {
      delete store[id];
      return { changed: true, snapshotId: SNAPSHOT_DELETE };
    });

    render(
      <FeatureProvider ports={ports}>
        <McpPage />
        <UndoToastRegion />
      </FeatureProvider>,
    );

    // 1. Create
    await screen.findByText("还没有 MCP 服务");
    await user.click(screen.getAllByRole("button", { name: "添加 MCP" })[0]);
    const createDialog = screen.getByRole("dialog", { name: "添加 MCP" });
    await user.type(
      within(createDialog).getByLabelText("ID", { exact: true }),
      "docs-mcp",
    );
    await user.type(
      within(createDialog).getByLabelText("名称", { exact: true }),
      "Docs MCP",
    );
    await user.type(
      within(createDialog).getByLabelText("命令", { exact: true }),
      "npx",
    );
    await user.click(
      within(createDialog).getByRole("button", { name: "保存" }),
    );

    await waitFor(() =>
      expect(screen.queryByRole("dialog", { name: "添加 MCP" })).toBeNull(),
    );
    const createToast = await screen.findByTestId("undo-toast");
    expect(createToast).toHaveTextContent("已应用：添加 MCP「Docs MCP」");
    expect(
      within(createToast).getByRole("button", { name: "撤销" }),
    ).toBeVisible();

    // 2. Edit (upsert)
    act(() => resetUndoToastStore());
    await user.click(screen.getByRole("button", { name: "编辑" }));
    const editDialog = await screen.findByRole("dialog", {
      name: /编辑/u,
    });
    const nameField = within(editDialog).getByLabelText("名称", {
      exact: true,
    });
    await user.clear(nameField);
    await user.type(nameField, "Docs MCP v2");
    await user.click(within(editDialog).getByRole("button", { name: "保存" }));

    await waitFor(() =>
      expect(screen.queryByRole("dialog", { name: /编辑/u })).toBeNull(),
    );
    const updateToast = await screen.findByTestId("undo-toast");
    expect(updateToast).toHaveTextContent("已应用：更新 MCP「Docs MCP v2」");
    expect(
      within(updateToast).getByRole("button", { name: "撤销" }),
    ).toBeVisible();

    // 3. Delete
    act(() => resetUndoToastStore());
    await user.click(screen.getByRole("button", { name: "删除" }));
    const deleteDialog = await screen.findByRole("dialog", {
      name: "删除 Docs MCP v2",
    });
    await user.click(
      within(deleteDialog).getByRole("button", { name: "确认" }),
    );
    await waitFor(() =>
      expect(
        screen.queryByRole("dialog", { name: "删除 Docs MCP v2" }),
      ).toBeNull(),
    );
    const deleteToast = await screen.findByTestId("undo-toast");
    expect(deleteToast).toHaveTextContent("已应用：删除 MCP「Docs MCP v2」");
    expect(
      within(deleteToast).getByRole("button", { name: "撤销" }),
    ).toBeVisible();
  });

  it("does NOT emit [撤销] toast on MCP create/upsert/delete when snapshotId is null or absent", async () => {
    const user = userEvent.setup();
    const existing: McpServer = {
      id: "demo",
      name: "Demo MCP",
      apps: makeMcpApps(["claude"]),
      server: { type: "stdio", command: "npx" },
    };
    const store: Record<string, McpServer> = { demo: existing };
    const ports = createBrowserFeaturePorts();
    mockInstalledReadiness(ports);
    ports.mcp.getAll = vi.fn(async () => structuredClone(store));
    ports.mcp.create = vi.fn(async (server: McpServer) => {
      store[server.id] = structuredClone(server);
      return { changed: true, snapshotId: null };
    });
    ports.mcp.upsert = vi.fn(async (server: McpServer) => {
      store[server.id] = structuredClone(server);
      return { changed: true, snapshotId: null };
    });
    ports.mcp.delete = vi.fn(async (id: string) => {
      delete store[id];
      return true;
    });

    render(
      <FeatureProvider ports={ports}>
        <McpPage />
        <UndoToastRegion />
      </FeatureProvider>,
    );

    await screen.findByRole("heading", { name: "Demo MCP" });
    await user.click(screen.getAllByRole("button", { name: "添加 MCP" })[0]);
    const createDialog = screen.getByRole("dialog", { name: "添加 MCP" });
    await user.type(
      within(createDialog).getByLabelText("ID", { exact: true }),
      "extra-mcp",
    );
    await user.type(
      within(createDialog).getByLabelText("名称", { exact: true }),
      "Extra MCP",
    );
    await user.type(
      within(createDialog).getByLabelText("命令", { exact: true }),
      "npx",
    );
    await user.click(
      within(createDialog).getByRole("button", { name: "保存" }),
    );
    await waitFor(() =>
      expect(screen.queryByRole("dialog", { name: "添加 MCP" })).toBeNull(),
    );
    expect(screen.queryByTestId("undo-toast")).toBeNull();

    await user.click(screen.getByRole("button", { name: "编辑" }));
    const editDialog = await screen.findByRole("dialog", { name: /编辑/u });
    const nameField = within(editDialog).getByLabelText("名称", {
      exact: true,
    });
    await user.clear(nameField);
    await user.type(nameField, "Demo MCP 2");
    await user.click(within(editDialog).getByRole("button", { name: "保存" }));
    await waitFor(() =>
      expect(screen.queryByRole("dialog", { name: /编辑/u })).toBeNull(),
    );
    expect(screen.queryByTestId("undo-toast")).toBeNull();

    await user.click(screen.getByRole("button", { name: "删除" }));
    const deleteDialog = await screen.findByRole("dialog", {
      name: "删除 Demo MCP 2",
    });
    await user.click(
      within(deleteDialog).getByRole("button", { name: "确认" }),
    );
    await waitFor(() =>
      expect(
        screen.queryByRole("dialog", { name: "删除 Demo MCP 2" }),
      ).toBeNull(),
    );
    expect(screen.queryByTestId("undo-toast")).toBeNull();
  });
});

describe("Prompt CRUD undo toast", () => {
  it("emits [撤销] toast on prompt create, enable/disable, and delete when snapshotId is returned", async () => {
    const user = userEvent.setup();
    const { ports } = makeStatefulPromptPorts(
      { claude: [makePrompt("p-1", "代码审查", false)] },
      {
        upsert: SNAPSHOT_CREATE,
        enable: SNAPSHOT_ENABLE,
        delete: SNAPSHOT_DELETE,
      },
    );

    renderPromptsWithToasts(ports);
    await screen.findByRole("heading", { name: "代码审查" });

    // 1. Create draft prompt
    await user.click(screen.getByRole("button", { name: "新建提示词" }));
    const createDialog = await screen.findByRole("dialog", {
      name: "新建 Claude Code 提示词",
    });
    await user.type(within(createDialog).getByLabelText("名称"), "安全审计");
    await user.type(
      within(createDialog).getByRole("textbox", { name: "内容" }),
      "先做威胁建模",
    );
    await user.click(
      within(createDialog).getByRole("button", { name: "仅保存草稿" }),
    );
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    const createToast = await screen.findByTestId("undo-toast");
    expect(createToast).toHaveTextContent("已应用：创建提示词「安全审计」");
    expect(createToast).toHaveTextContent("Claude Code");
    expect(
      within(createToast).getByRole("button", { name: "撤销" }),
    ).toBeVisible();

    // 2. Enable prompt via toggle
    act(() => resetUndoToastStore());
    await user.click(screen.getByRole("switch", { name: "启用安全审计" }));
    const enableToast = await screen.findByTestId("undo-toast");
    expect(enableToast).toHaveTextContent("已应用：启用提示词「安全审计」");
    expect(
      within(enableToast).getByRole("button", { name: "撤销" }),
    ).toBeVisible();

    // 3. Disable prompt via toggle (uses upsert)
    act(() => resetUndoToastStore());
    await user.click(screen.getByRole("switch", { name: "停用安全审计" }));
    const disableToast = await screen.findByTestId("undo-toast");
    expect(disableToast).toHaveTextContent("已应用：停用提示词「安全审计」");

    // 4. Delete prompt
    act(() => resetUndoToastStore());
    await user.click(screen.getByRole("button", { name: "删除" }));
    const deleteDialog = await screen.findByRole("dialog", {
      name: "删除 安全审计",
    });
    await user.click(
      within(deleteDialog).getByRole("button", { name: "确认" }),
    );
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    const deleteToast = await screen.findByTestId("undo-toast");
    expect(deleteToast).toHaveTextContent("已应用：删除提示词「安全审计」");
    expect(
      within(deleteToast).getByRole("button", { name: "撤销" }),
    ).toBeVisible();
  });

  it("does NOT emit [撤销] toast on prompt CRUD when snapshotId is null or absent", async () => {
    const user = userEvent.setup();
    const { ports } = makeStatefulPromptPorts(
      { claude: [makePrompt("p-1", "草稿提示词", false)] },
      { upsert: null, enable: null },
    );

    renderPromptsWithToasts(ports);
    await screen.findByRole("heading", { name: "草稿提示词" });

    await user.click(screen.getByRole("switch", { name: "启用草稿提示词" }));
    await waitFor(() => expect(ports.prompts.enable).toHaveBeenCalledOnce());
    expect(screen.queryByTestId("undo-toast")).toBeNull();

    await user.click(screen.getByRole("switch", { name: "停用草稿提示词" }));
    await waitFor(() => expect(ports.prompts.upsert).toHaveBeenCalledOnce());
    expect(screen.queryByTestId("undo-toast")).toBeNull();

    await user.click(screen.getByRole("button", { name: "删除" }));
    const deleteDialog = await screen.findByRole("dialog", {
      name: "删除 草稿提示词",
    });
    await user.click(
      within(deleteDialog).getByRole("button", { name: "确认" }),
    );
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(screen.queryByTestId("undo-toast")).toBeNull();
  });

  it("emits [撤销] toast from AgentPromptsSection when enabling returns snapshotId", async () => {
    const user = userEvent.setup();
    const codexEntry = PRODUCT_DIRECTORY.find(
      (entry) => entry.agentId === "codex",
    )!;
    const { ports } = makeStatefulPromptPorts(
      { codex: [makePrompt("p-codex", "Codex 规范", false)] },
      { enable: SNAPSHOT_ENABLE },
    );

    render(
      <FeatureProvider ports={ports}>
        <AgentPromptsSection
          entry={codexEntry}
          onOpenManagement={() => undefined}
        />
        <UndoToastRegion />
      </FeatureProvider>,
    );

    await screen.findByRole("heading", { name: "Codex 规范" });
    await user.click(screen.getByRole("button", { name: "启用" }));
    const toast = await screen.findByTestId("undo-toast");
    expect(toast).toHaveTextContent("已应用：启用提示词「Codex 规范」");
    expect(toast).toHaveTextContent("Codex");
  });
});
