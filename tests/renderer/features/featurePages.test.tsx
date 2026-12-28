import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent, { type UserEvent } from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import { McpEditor } from "@/pages/mcp/McpEditor";
import { McpPage } from "@/pages/mcp/Page";
import { SkillsPage } from "@/pages/skills/Page";
import {
  AGENT_INSTALL_READINESS_CONTRACT_VERSION,
  type AgentInstallReadiness,
  type AgentInstallState,
} from "@/shared/features/agent-install-readiness";
import {
  resetBulkAssignmentPendingLocks,
  type BatchAssignmentMutationArgs,
  type BatchAssignmentMutationResponse,
} from "@/shared/features/bulk-assignment";
import { resetUndoToastStore } from "@/shared/features/change-snapshots-ui/undoToastStore";
import type { FeaturePorts } from "@/shared/features/ports";
import { FeatureProvider } from "@/shared/features/provider";
import {
  createAssignments,
  createMcpAssignments,
  MCP_TARGETS,
  SKILLHUB_MARKET_OWNER,
  SKILL_TARGETS,
  type AgentCatalogId,
  type InstalledSkill,
  type McpServer,
  type SkillHubSkill,
  type UnmanagedSkill,
} from "@/shared/features/types";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import type { McpImportReport } from "@/shared/features/mcp";

const MCP_SNAPSHOT_ID = "44444444-4444-4444-8444-444444444444";

afterEach(() => {
  cleanup();
  resetUndoToastStore();
  resetBulkAssignmentPendingLocks();
});

function readinessFixture(
  agentId: AgentCatalogId,
  installState: AgentInstallState,
): AgentInstallReadiness {
  return {
    contractVersion: AGENT_INSTALL_READINESS_CONTRACT_VERSION,
    agentId,
    reviewedAt: "2026-08-29",
    installState,
    configurationEligibility:
      installState === "installed"
        ? { state: "eligible", evidence: "cli_detected" }
        : { state: "not_detected", evidence: "none" },
    inventoryState: installState === "installed" ? "single" : "not_observed",
    requiresTargetSelection: false,
    updateState: "up_to_date",
    releaseId: null,
    localVersion: installState === "installed" ? "1.0.0" : null,
    remoteVersion: null,
    authOwnership: "agent_owned",
    authState: "unknown",
    sourceKind: "cli_tooling",
    allowedActions: [],
    reasonCodes: [],
  };
}

function mockReadiness(
  ports: FeaturePorts,
  states: Partial<Record<AgentCatalogId, AgentInstallState>>,
) {
  ports.agentInstallReadiness.get = vi.fn(async (agentId: AgentCatalogId) =>
    readinessFixture(agentId, states[agentId] ?? "not_installed"),
  );
}

function confirmedAssignReceipt(
  args: BatchAssignmentMutationArgs,
  snapshotId = MCP_SNAPSHOT_ID,
): BatchAssignmentMutationResponse {
  return {
    snapshotId,
    contractVersion: 2,
    operationId: args.operationId,
    submittedCount: args.ids.length,
    confirmedNetChangedCount: args.ids.length,
    pendingVerificationCount: 0,
    conflictCount: 0,
    failedCount: 0,
    items: args.ids.map((id) => ({ id, status: "confirmed" as const })),
  };
}

function appearsBefore(first: HTMLElement, second: HTMLElement) {
  expect(
    first.compareDocumentPosition(second) & Node.DOCUMENT_POSITION_FOLLOWING,
  ).not.toBe(0);
}

function renderFeature(page: React.ReactNode, ports: FeaturePorts) {
  return render(<FeatureProvider ports={ports}>{page}</FeatureProvider>);
}

async function confirmMcpImport(user: UserEvent) {
  await user.click(screen.getByRole("button", { name: "导入现有" }));
  const dialog = await screen.findByRole("dialog", {
    name: "选择 MCP 导入来源",
  });
  await user.click(within(dialog).getByRole("checkbox", { name: "QoderWork" }));
  await user.click(within(dialog).getByRole("button", { name: "开始导入" }));
}

async function confirmInstallPath(
  user: UserEvent,
  dialog: HTMLElement,
  path: string,
  confirmName = "确认安装",
) {
  await user.click(within(dialog).getByRole("button", { name: "下一步" }));
  expect(dialog).toHaveTextContent(path);
  expect(
    within(dialog).queryByRole("group", { name: "安装目标" }),
  ).not.toBeInTheDocument();
  await user.click(within(dialog).getByRole("button", { name: confirmName }));
}

async function confirmDirectInstall(
  user: UserEvent,
  dialog: HTMLElement,
  path: string,
  confirmName = "安装",
) {
  expect(
    within(dialog).queryByRole("button", { name: "下一步" }),
  ).not.toBeInTheDocument();
  await user.click(within(dialog).getByText(/查看写入路径/));
  expect(dialog).toHaveTextContent(path);
  await user.click(within(dialog).getByRole("button", { name: confirmName }));
}

function installedSkill(
  id: string,
  name: string,
  overrides: Partial<InstalledSkill> = {},
): InstalledSkill {
  return {
    id,
    name,
    directory: id,
    apps: createAssignments(["claude"]),
    installedAt: 1,
    updatedAt: 1,
    ...overrides,
  };
}

function marketSkill(overrides: Partial<SkillHubSkill> = {}): SkillHubSkill {
  return {
    key: "skillhub:review-skill",
    slug: "review-skill",
    name: "Review Skill",
    description: "Review changes",
    directory: "review-skill",
    repoOwner: "skillhub.cn",
    repoName: "review-skill",
    repoBranch: "skillhub",
    version: "1.0.0",
    ownerName: "acme",
    homepageUrl: "https://skillhub.cn/skills/review-skill",
    readmeUrl: "https://skillhub.cn/skills/review-skill",
    ...overrides,
  };
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((resolvePromise) => {
    resolve = resolvePromise;
  });
  return { promise, resolve };
}

describe("MCP management", () => {
  it("copies Inspector configuration only after an explicit action without mutating MCP state", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.mcp.getAll = async () => ({
      local: {
        id: "local",
        name: "Local MCP",
        apps: createMcpAssignments(["codex"]),
        server: {
          type: "stdio",
          command: "node",
          args: ["server.js"],
          env: { API_KEY: "fixture-secret" },
        },
      },
    });
    const upsert = vi.spyOn(ports.mcp, "upsert");
    const toggle = vi.spyOn(ports.mcp, "toggleApp");
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });
    renderFeature(<McpPage />, ports);
    await screen.findByRole("heading", { name: "Local MCP" });
    expect(writeText).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", { name: "终端调试命令" }));
    const dialog = await screen.findByRole("dialog", { name: "终端调试命令" });
    expect(dialog).toHaveTextContent("可能包含凭据");
    expect(dialog).toHaveTextContent("尚未在本机运行测试");
    expect(dialog).toHaveTextContent("Ctrl+C");
    expect(dialog).not.toHaveTextContent("fixture-secret");
    expect(writeText).not.toHaveBeenCalled();
    await user.click(
      within(dialog).getByRole("button", { name: "复制第 1 步命令" }),
    );
    expect(
      await within(dialog).findByText(
        "已复制第 1 步命令，请粘贴到本机终端运行",
      ),
    ).toBeVisible();
    expect(writeText.mock.calls[0][0]).toContain("--method initialize");
    await user.click(
      within(dialog).getByRole("button", { name: "复制第 2 步命令" }),
    );
    expect(
      await within(dialog).findByText(
        "已复制第 2 步命令，请粘贴到本机终端运行",
      ),
    ).toBeVisible();
    expect(writeText.mock.calls[1][0]).toContain("--method tools/list");
    await user.click(
      within(dialog).getByRole("button", { name: "复制 Inspector 配置" }),
    );
    expect(
      await within(dialog).findByText(
        "配置已复制，请保存为本机文件 mcp-inspector.json",
      ),
    ).toBeVisible();
    expect(
      JSON.parse(writeText.mock.calls[2][0]).mcpServers["fyagent-diagnostic"]
        .env.API_KEY,
    ).toBe("••••••");
    expect(upsert).not.toHaveBeenCalled();
    expect(toggle).not.toHaveBeenCalled();
    expect(screen.getByText("已分配 1 个目标")).toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "关闭" }));
    expect(
      screen.queryByRole("dialog", { name: "终端调试命令" }),
    ).not.toBeInTheDocument();
  });

  it("keeps Inspector export retryable after a clipboard failure", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.mcp.getAll = async () => ({
      local: {
        id: "local",
        name: "Local MCP",
        apps: createMcpAssignments(),
        server: { command: "node" },
      },
    });
    const writeText = vi
      .fn()
      .mockRejectedValueOnce(new Error("denied"))
      .mockResolvedValueOnce(undefined);
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });
    renderFeature(<McpPage />, ports);
    await screen.findByRole("heading", { name: "Local MCP" });
    await user.click(screen.getByRole("button", { name: "终端调试命令" }));
    const dialog = await screen.findByRole("dialog", { name: "终端调试命令" });
    const copy = within(dialog).getByRole("button", {
      name: "复制 Inspector 配置",
    });
    await user.click(copy);
    expect(await within(dialog).findByText(/无法复制配置/)).toBeVisible();
    await user.click(copy);
    expect(
      await within(dialog).findByText(
        "配置已复制，请保存为本机文件 mcp-inspector.json",
      ),
    ).toBeVisible();
    expect(writeText).toHaveBeenCalledTimes(2);
  });

  it("keeps editor errors beside actions, focuses a correction field, and preserves the draft", async () => {
    const ports = createBrowserFeaturePorts();
    ports.mcp.getAll = async () => ({});
    ports.mcp.create = vi.fn(async () => {
      throw new Error("IO 错误: private-path: private-secret");
    });
    ports.mcp.upsert = vi.fn(async () => undefined);
    const user = userEvent.setup();
    renderFeature(<McpPage />, ports);
    await screen.findByText("还没有 MCP 服务");
    await user.click(screen.getAllByRole("button", { name: "添加 MCP" })[0]);
    const dialog = screen.getByRole("dialog", { name: "添加 MCP" });
    const fields = within(dialog);
    await user.click(fields.getByRole("button", { name: "保存" }));
    expect(fields.getByLabelText("ID", { exact: true })).toHaveFocus();
    expect(ports.mcp.create).not.toHaveBeenCalled();
    expect(ports.mcp.upsert).not.toHaveBeenCalled();
    expect(fields.getByRole("alert").closest("footer")).not.toBeNull();
    await user.type(fields.getByLabelText("ID", { exact: true }), "draft");
    await user.type(
      fields.getByLabelText("名称", { exact: true }),
      "Draft name",
    );
    await user.type(
      fields.getByLabelText("命令", { exact: true }),
      "draft-command",
    );
    await user.click(fields.getByRole("button", { name: "保存" }));
    await waitFor(() => expect(ports.mcp.create).toHaveBeenCalledOnce());
    expect(ports.mcp.upsert).not.toHaveBeenCalled();
    await waitFor(() =>
      expect(fields.getByRole("alert")).toHaveTextContent(
        "未能确认保存结果，请核对管理列表和目标配置后再重试。",
      ),
    );
    expect(fields.getByRole("alert").closest("footer")).not.toBeNull();
    expect(fields.getByLabelText("命令", { exact: true })).toHaveValue(
      "draft-command",
    );
    expect(document.body).not.toHaveTextContent("private-path");
    expect(document.body).not.toHaveTextContent("private-secret");
    expect(fields.getByRole("button", { name: "保存" })).toBeEnabled();
    expect(screen.queryByText("MCP 已添加失败")).not.toBeInTheDocument();
    expect(fields.getByLabelText("名称", { exact: true })).toHaveFocus();
  });

  it("keeps failed single deletion open without declaring all targets removed", async () => {
    const server: McpServer = {
      id: "docs",
      name: "Docs server",
      apps: createMcpAssignments(["claude"]),
      server: { type: "stdio", command: "npx" },
    };
    const ports = createBrowserFeaturePorts();
    ports.mcp.getAll = async () => ({ docs: server });
    ports.mcp.delete = vi.fn(async () => {
      throw new Error("private-delete-detail");
    });
    const user = userEvent.setup();
    renderFeature(<McpPage />, ports);
    await screen.findByRole("heading", { name: "Docs server" });
    await user.click(screen.getByRole("button", { name: "删除" }));
    const dialog = screen.getByRole("dialog", { name: "删除 Docs server" });
    await user.click(within(dialog).getByRole("button", { name: "确认" }));
    await waitFor(() => expect(dialog).toHaveTextContent("部分目标可能已更改"));
    expect(within(dialog).getByRole("button", { name: "取消" })).toBeEnabled();
    expect(document.body).not.toHaveTextContent("private-delete-detail");
  });

  it.each([undefined, "codex"] as const)(
    "creates with only the explicit target %s",
    async (creationTarget) => {
      const store: Record<string, McpServer> = {};
      const ports = createBrowserFeaturePorts();
      mockReadiness(ports, { codex: "installed" });
      ports.mcp.getAll = vi.fn(async () => structuredClone(store));
      ports.mcp.create = vi.fn(async (server: McpServer) => {
        store[server.id] = structuredClone(server);
      });
      ports.mcp.upsert = vi.fn(async () => undefined);
      const user = userEvent.setup();
      renderFeature(<McpPage creationTarget={creationTarget} />, ports);
      await screen.findByText("还没有 MCP 服务");
      await user.click(screen.getAllByRole("button", { name: "添加 MCP" })[0]);
      const dialog = screen.getByRole("dialog", { name: "添加 MCP" });
      const fields = within(dialog);
      expect(
        fields
          .getAllByRole("switch")
          .filter((item) => item.getAttribute("aria-checked") === "true"),
      ).toHaveLength(creationTarget ? 1 : 0);
      if (!creationTarget)
        expect(
          fields.getByText("仅保存到 MCP 库，尚未分配给任何 Agent。"),
        ).toBeVisible();
      await user.type(
        fields.getByLabelText("ID", { exact: true }),
        "fixture-mcp",
      );
      await user.type(
        fields.getByLabelText("名称", { exact: true }),
        "Fixture MCP",
      );
      await user.type(
        fields.getByLabelText("命令", { exact: true }),
        "fixture-command",
      );
      await user.click(fields.getByRole("button", { name: "保存" }));
      await waitFor(() => expect(ports.mcp.create).toHaveBeenCalledOnce());
      expect(ports.mcp.upsert).not.toHaveBeenCalled();
      expect(vi.mocked(ports.mcp.create).mock.calls[0][0].apps).toEqual(
        createMcpAssignments(creationTarget ? [creationTarget] : []),
      );
      await waitFor(() =>
        expect(
          screen.queryByRole("dialog", { name: "添加 MCP" }),
        ).not.toBeInTheDocument(),
      );
      expect(
        await screen.findByRole("heading", { name: "Fixture MCP" }),
      ).toBeVisible();
    },
  );

  it("confirms pasted multi-service creations separately from rejected items and retries only unconfirmed ones without echoing secrets", async () => {
    const store: Record<string, McpServer> = {};
    const ports = createBrowserFeaturePorts();
    let failSecondOnce = true;
    const create = vi.fn(async (server: McpServer) => {
      if (server.id === "second" && failSecondOnce) {
        failSecondOnce = false;
        throw new Error("create failed: paste-secret-backend");
      }
      store[server.id] = structuredClone(server);
    });
    const upsert = vi.fn(async () => undefined);
    ports.mcp.getAll = vi.fn(async () => structuredClone(store));
    ports.mcp.create = create;
    ports.mcp.upsert = upsert;
    const user = userEvent.setup();
    renderFeature(<McpPage />, ports);
    await screen.findByText("还没有 MCP 服务");

    await user.click(screen.getAllByRole("button", { name: "添加 MCP" })[0]);
    const dialog = screen.getByRole("dialog", { name: "添加 MCP" });
    const fields = within(dialog);
    const snippet = JSON.stringify({
      mcpServers: {
        first: {
          command: "/paste-secret-dir/npx",
          args: ["--token=paste-secret-arg"],
          env: { API_KEY: "paste-secret-env" },
        },
        second: {
          url: "https://paste-secret-user@mcp.example.test/paste-secret-path?key=paste-secret-query",
          headers: { Authorization: "Bearer paste-secret-header" },
        },
      },
    });
    fireEvent.change(fields.getByLabelText("粘贴 MCP JSON 配置"), {
      target: { value: snippet },
    });
    await user.click(fields.getByRole("button", { name: "解析并预览" }));

    expect(fields.getByText("共 2 个服务，已选 0 个")).toBeVisible();
    expect(fields.getByRole("button", { name: "保存" })).toBeDisabled();
    expect(document.body).not.toHaveTextContent("paste-secret");

    await user.click(fields.getByRole("checkbox", { name: "选择服务 1" }));
    await user.click(fields.getByRole("checkbox", { name: "选择服务 2" }));
    expect(create).not.toHaveBeenCalled();

    await user.click(fields.getByRole("button", { name: "保存" }));
    expect(
      await fields.findByText(
        "已确认保存 1 个服务，其余结果请在管理列表核对。",
      ),
    ).toBeVisible();
    const partialAlert = fields.getByRole("alert");
    expect(partialAlert.closest("footer")).not.toBeNull();
    expect(partialAlert.closest(".fy-mcp-editor-error")).toHaveFocus();
    expect(
      fields.queryByLabelText("ID", { exact: true }),
    ).not.toBeInTheDocument();
    expect(
      fields.queryByLabelText("名称", { exact: true }),
    ).not.toBeInTheDocument();
    expect(screen.getByRole("dialog", { name: "添加 MCP" })).toBeVisible();
    expect(create.mock.calls.map(([server]) => server.id)).toEqual([
      "first",
      "second",
    ]);
    expect(upsert).not.toHaveBeenCalled();
    expect(fields.getByText("共 1 个服务，已选 1 个")).toBeVisible();
    expect(dialog).not.toHaveTextContent("paste-secret");
    for (const secret of [
      "paste-secret-arg",
      "paste-secret-env",
      "paste-secret-user",
      "paste-secret-path",
      "paste-secret-query",
      "paste-secret-header",
      "paste-secret-backend",
    ]) {
      expect(document.body).not.toHaveTextContent(secret);
    }

    await user.click(fields.getByRole("button", { name: "保存" }));
    await waitFor(() =>
      expect(
        screen.queryByRole("dialog", { name: "添加 MCP" }),
      ).not.toBeInTheDocument(),
    );
    expect(create.mock.calls.map(([server]) => server.id)).toEqual([
      "first",
      "second",
      "second",
    ]);
    expect(upsert).not.toHaveBeenCalled();
    for (const secret of [
      "paste-secret-arg",
      "paste-secret-env",
      "paste-secret-user",
      "paste-secret-query",
      "paste-secret-header",
      "paste-secret-backend",
    ]) {
      expect(document.body).not.toHaveTextContent(secret);
    }
    expect(await screen.findByRole("heading", { name: "first" })).toBeVisible();
    expect(screen.getByRole("button", { name: /second/ })).toBeVisible();
  });

  it("focuses the name field when editing into a duplicate name with id disabled and keeps edit save failures safe", async () => {
    const store: Record<string, McpServer> = {
      alpha: {
        id: "alpha",
        name: "Alpha MCP",
        apps: createMcpAssignments(["claude"]),
        server: { type: "stdio", command: "npx" },
      },
      beta: {
        id: "beta",
        name: "Beta MCP",
        apps: createMcpAssignments(),
        server: { type: "stdio", command: "uvx" },
      },
    };
    const upsert = vi.fn(async () => {
      throw new Error("IO 错误: /private/edit-path: edit-secret-token");
    });
    const ports = createBrowserFeaturePorts();
    ports.mcp.getAll = vi.fn(async () => structuredClone(store));
    ports.mcp.upsert = upsert;
    const user = userEvent.setup();
    renderFeature(<McpPage />, ports);

    await screen.findByRole("heading", { name: "Alpha MCP" });
    await user.click(screen.getByRole("button", { name: "编辑" }));
    const dialog = screen.getByRole("dialog", { name: "编辑 Alpha MCP" });
    const fields = within(dialog);
    const idInput = fields.getByLabelText("ID", { exact: true });
    const nameInput = fields.getByLabelText("名称", { exact: true });
    expect(idInput).toBeDisabled();

    await user.clear(nameInput);
    await user.type(nameInput, " beta mcp ");
    await user.click(fields.getByRole("button", { name: "保存" }));
    expect(upsert).not.toHaveBeenCalled();
    const duplicateAlert = fields.getByRole("alert");
    expect(duplicateAlert).toHaveTextContent("服务名称已存在，请更换后重试。");
    expect(duplicateAlert.closest("footer")).not.toBeNull();
    expect(nameInput).toHaveFocus();

    await user.clear(nameInput);
    await user.type(nameInput, "Alpha MCP Revised");
    await user.click(fields.getByRole("button", { name: "保存" }));
    await waitFor(() => expect(upsert).toHaveBeenCalledOnce());
    await waitFor(() =>
      expect(fields.getByRole("alert")).toHaveTextContent(
        "未能确认保存结果，请核对管理列表和目标配置后再重试。",
      ),
    );
    expect(fields.getByRole("alert").closest("footer")).not.toBeNull();
    expect(nameInput).toHaveValue("Alpha MCP Revised");
    expect(nameInput).toHaveFocus();
    expect(fields.getByRole("button", { name: "保存" })).toBeEnabled();
    expect(document.body).not.toHaveTextContent("/private/edit-path");
    expect(document.body).not.toHaveTextContent("edit-secret-token");
  });

  it("focuses the existing error row for multi-service duplicate selections when no text inputs exist", async () => {
    const store: Record<string, McpServer> = {
      first: {
        id: "first",
        name: "First MCP",
        apps: createMcpAssignments(),
        server: { type: "stdio", command: "npx" },
      },
    };
    const create = vi.fn(async () => undefined);
    const ports = createBrowserFeaturePorts();
    ports.mcp.getAll = vi.fn(async () => structuredClone(store));
    ports.mcp.create = create;
    const user = userEvent.setup();
    renderFeature(<McpPage />, ports);

    await screen.findByRole("heading", { name: "First MCP" });
    await user.click(screen.getByRole("button", { name: "添加 MCP" }));
    const dialog = screen.getByRole("dialog", { name: "添加 MCP" });
    const fields = within(dialog);

    await user.click(fields.getByRole("button", { name: "保存" }));
    expect(fields.getByLabelText("ID", { exact: true })).toHaveFocus();

    fireEvent.change(fields.getByLabelText("粘贴 MCP JSON 配置"), {
      target: {
        value: JSON.stringify({
          mcpServers: {
            first: { command: "npx" },
            second: { url: "https://mcp.example.test/second" },
          },
        }),
      },
    });
    await user.click(fields.getByRole("button", { name: "解析并预览" }));
    expect(
      fields.queryByLabelText("ID", { exact: true }),
    ).not.toBeInTheDocument();
    expect(
      fields.queryByLabelText("名称", { exact: true }),
    ).not.toBeInTheDocument();

    await user.click(fields.getByRole("checkbox", { name: "选择服务 1" }));
    await user.click(fields.getByRole("checkbox", { name: "选择服务 2" }));
    await user.click(fields.getByRole("button", { name: "保存" }));

    expect(create).not.toHaveBeenCalled();
    const alert = fields.getByRole("alert");
    expect(alert).toHaveTextContent(
      "所选服务的 ID 或名称已存在，请取消勾选重名项或更名后重新粘贴。",
    );
    expect(alert.closest("footer")).not.toBeNull();
    expect(alert.closest(".fy-mcp-editor-error")).toHaveFocus();
  });

  it("focuses a valid field or existing error row on async rejections and partial confirmations without leaking private details", async () => {
    const user = userEvent.setup();
    const existing: McpServer = {
      id: "alpha",
      name: "Alpha MCP",
      apps: createMcpAssignments(["claude"]),
      server: { type: "stdio", command: "npx" },
    };
    const onCloseEdit = vi.fn();
    const onSave = vi.fn(async () => {
      throw new Error("backend rejected: /secret/edit-file bearer-edit-secret");
    });

    const editView = render(
      <McpEditor
        initial={existing}
        existingIds={new Set([existing.id])}
        existingNames={new Set([existing.name])}
        busy={false}
        onClose={onCloseEdit}
        onSave={onSave}
      />,
    );
    const editFields = within(
      screen.getByRole("dialog", { name: "编辑 Alpha MCP" }),
    );
    const commandInput = editFields.getByLabelText("命令", { exact: true });
    await user.clear(commandInput);
    await user.click(editFields.getByRole("button", { name: "保存" }));
    expect(commandInput).toHaveFocus();

    await user.type(commandInput, "node");
    await user.click(editFields.getByRole("button", { name: "保存" }));
    await waitFor(() => expect(onSave).toHaveBeenCalledOnce());
    await waitFor(() =>
      expect(editFields.getByRole("alert")).toHaveTextContent(
        "未能确认保存结果，请核对管理列表和目标配置后再重试。",
      ),
    );
    expect(editFields.getByRole("alert").closest("footer")).not.toBeNull();
    expect(editFields.getByLabelText("名称", { exact: true })).toHaveFocus();
    expect(commandInput).toHaveValue("node");
    expect(editFields.getByRole("button", { name: "保存" })).toBeEnabled();
    expect(onCloseEdit).not.toHaveBeenCalled();
    expect(document.body).not.toHaveTextContent("backend rejected");
    expect(document.body).not.toHaveTextContent("/secret/edit-file");
    expect(document.body).not.toHaveTextContent("bearer-edit-secret");
    editView.unmount();

    const onCloseMany = vi.fn();
    const onSaveMany = vi
      .fn<
        (
          servers: readonly McpServer[],
        ) => Promise<{ confirmedIds: string[]; failed: boolean }>
      >()
      .mockRejectedValueOnce(
        new Error("rpc failure: /secret/batch-file api_key=batch-secret-token"),
      )
      .mockResolvedValueOnce({ confirmedIds: ["first"], failed: false });

    render(
      <McpEditor
        initial={null}
        existingIds={new Set()}
        existingNames={new Set()}
        busy={false}
        onClose={onCloseMany}
        onSave={vi.fn(async () => null)}
        onSaveMany={onSaveMany}
      />,
    );
    const createFields = within(
      screen.getByRole("dialog", { name: "添加 MCP" }),
    );
    await user.click(createFields.getByRole("button", { name: "保存" }));
    expect(createFields.getByLabelText("ID", { exact: true })).toHaveFocus();

    fireEvent.change(createFields.getByLabelText("粘贴 MCP JSON 配置"), {
      target: {
        value: JSON.stringify({
          mcpServers: {
            first: { command: "npx" },
            second: { url: "https://mcp.example.test/second" },
          },
        }),
      },
    });
    await user.click(createFields.getByRole("button", { name: "解析并预览" }));
    expect(
      createFields.queryByLabelText("ID", { exact: true }),
    ).not.toBeInTheDocument();
    expect(
      createFields.queryByLabelText("名称", { exact: true }),
    ).not.toBeInTheDocument();

    await user.click(
      createFields.getByRole("checkbox", { name: "选择服务 1" }),
    );
    await user.click(
      createFields.getByRole("checkbox", { name: "选择服务 2" }),
    );
    await user.click(createFields.getByRole("button", { name: "保存" }));

    await waitFor(() => expect(onSaveMany).toHaveBeenCalledTimes(1));
    await waitFor(() =>
      expect(createFields.getByRole("alert")).toHaveTextContent(
        "未能确认保存结果，请核对管理列表和目标配置后再重试。",
      ),
    );
    expect(createFields.getByRole("alert").closest("footer")).not.toBeNull();
    expect(
      createFields.getByRole("alert").closest(".fy-mcp-editor-error"),
    ).toHaveFocus();
    expect(createFields.getByText("共 2 个服务，已选 2 个")).toBeVisible();
    expect(createFields.getByRole("button", { name: "保存" })).toBeEnabled();
    expect(onCloseMany).not.toHaveBeenCalled();
    expect(document.body).not.toHaveTextContent("rpc failure");
    expect(document.body).not.toHaveTextContent("/secret/batch-file");
    expect(document.body).not.toHaveTextContent("batch-secret-token");

    await user.click(createFields.getByRole("button", { name: "保存" }));
    await waitFor(() => expect(onSaveMany).toHaveBeenCalledTimes(2));
    await waitFor(() =>
      expect(createFields.getByRole("alert")).toHaveTextContent(
        "已确认保存 1 个服务，其余结果请在管理列表核对。",
      ),
    );
    expect(createFields.getByRole("alert").closest("footer")).not.toBeNull();
    expect(
      createFields.getByRole("alert").closest(".fy-mcp-editor-error"),
    ).toHaveFocus();
    expect(createFields.getByText("共 1 个服务，已选 1 个")).toBeVisible();
    expect(createFields.getByRole("button", { name: "保存" })).toBeEnabled();
    expect(onCloseMany).not.toHaveBeenCalled();
  });

  it("keeps import actions on the same header row as Installed/Discover", async () => {
    const ports = createBrowserFeaturePorts();
    renderFeature(<McpPage />, ports);

    const header = document.querySelector("header.fy-feature-header");
    expect(header).not.toBeNull();
    if (!(header instanceof HTMLElement)) {
      throw new Error("expected feature header");
    }
    const tabs = screen.getByRole("tablist", { name: "MCP 视图" });
    expect(header).toContainElement(tabs);
    expect(
      within(header).getByRole("button", { name: "导入现有" }),
    ).toBeVisible();
    expect(
      within(header).getByRole("button", { name: "添加 MCP" }),
    ).toBeVisible();

    await userEvent.setup().click(screen.getByRole("tab", { name: "发现" }));
    expect(
      within(header).getByRole("button", { name: "导入现有" }),
    ).toBeVisible();
    expect(
      within(header).getByRole("button", { name: "添加 MCP" }),
    ).toBeVisible();
  });

  it("keeps secrets out of ordinary UI and preserves advanced extensions", async () => {
    const user = userEvent.setup();
    const secret = "ultra-private-token";
    const server: McpServer = {
      id: "docs",
      name: "Docs server",
      description: "Documentation helper",
      apps: {
        ...createMcpAssignments(["claude"]),
        gemini: true,
        hermes: true,
        hiddenClient: true,
      },
      server: {
        type: "stdio",
        command: "npx",
        env: { SECRET_TOKEN: secret },
        extension: { keep: true },
      },
    };
    const store: Record<string, McpServer> = { docs: structuredClone(server) };
    const create = vi.fn(async () => undefined);
    const upsert = vi.fn(async (serverToSave: McpServer) => {
      store[serverToSave.id] = structuredClone(serverToSave);
    });
    const ports = createBrowserFeaturePorts();
    ports.mcp.getAll = async () => structuredClone(store);
    ports.mcp.create = create;
    ports.mcp.upsert = upsert;

    renderFeature(<McpPage />, ports);

    expect(
      await screen.findByRole("heading", { name: "Docs server" }),
    ).toBeVisible();
    expect(document.body).not.toHaveTextContent(secret);
    expect(screen.getAllByRole("switch")).toHaveLength(7);
    expect(
      screen
        .getAllByRole("switch")
        .map((node) => node.getAttribute("aria-label")),
    ).toEqual(MCP_TARGETS.map((app) => `${app.label} MCP 分配`));
    expect(
      screen.queryByRole("region", { name: "MCP 列表" }),
    ).not.toBeInTheDocument();
    expect(screen.getByText("已分配 3 个目标")).toBeVisible();
    const detail = screen.getByRole("region", { name: "MCP 详情" });
    expect(
      within(detail).getAllByText("未记录导入来源", { exact: true }).length,
    ).toBeGreaterThan(0);
    expect(within(detail).getAllByText("stdio", { exact: true })).toHaveLength(
      1,
    );
    expect(screen.queryByText("无本地安装目录")).not.toBeInTheDocument();
    expect(
      screen.queryByRole("region", { name: "当前分配" }),
    ).not.toBeInTheDocument();
    expect(
      screen.getByRole("switch", { name: "Claude Code MCP 分配" }),
    ).toBeChecked();
    expect(detail.querySelectorAll(".fy-feature-info-card")).toHaveLength(1);
    expect(screen.getByRole("region", { name: "安装信息" })).toHaveTextContent(
      "npx",
    );
    const installationToggle = screen.getByRole("button", { name: "安装信息" });
    expect(installationToggle).toHaveAttribute("aria-expanded", "false");
    expect(
      within(detail).getByText("npx").closest("[aria-hidden=true]"),
    ).not.toBeNull();
    await user.click(installationToggle);
    expect(installationToggle).toHaveAttribute("aria-expanded", "true");
    appearsBefore(
      screen.getByRole("button", { name: "编辑" }),
      screen.getByRole("region", { name: "安装信息" }),
    );
    appearsBefore(
      screen.getByRole("button", { name: "删除" }),
      screen.getByRole("region", { name: "安装信息" }),
    );

    await user.click(screen.getByRole("button", { name: "编辑" }));
    const dialog = screen.getByRole("dialog", { name: "编辑 Docs server" });
    // Extension fields cannot be shown by the quick form, so editing opens
    // the JSON view instead of hiding them (#488).
    expect(
      within(dialog).getByRole("tab", { name: "JSON 编辑" }),
    ).toHaveAttribute("aria-selected", "true");
    expect(dialog).toHaveTextContent(/快速配置不支持的字段：extension/);
    const advanced = within(dialog).getByLabelText("单个服务配置（JSON）");
    const advancedValue = JSON.parse((advanced as HTMLTextAreaElement).value);
    expect(advancedValue.env).toEqual({ SECRET_TOKEN: secret });
    advancedValue.secondExtension = "preserved";
    fireEvent.change(advanced, {
      target: { value: JSON.stringify(advancedValue) },
    });
    await user.click(within(dialog).getByRole("tab", { name: "快速配置" }));
    expect(
      within(dialog).getByRole("tab", { name: "JSON 编辑" }),
    ).toHaveAttribute("aria-selected", "true");
    expect(
      within(dialog).getByRole("button", {
        name: "移除额外字段并切到快速配置",
      }),
    ).toBeVisible();
    expect((advanced as HTMLTextAreaElement).value).toContain(
      "secondExtension",
    );

    await user.click(within(dialog).getByRole("button", { name: "保存" }));
    await waitFor(() => expect(upsert).toHaveBeenCalledTimes(1));
    expect(create).not.toHaveBeenCalled();
    expect(upsert.mock.calls[0][0]).toMatchObject({
      apps: {
        claude: true,
        gemini: true,
        grokbuild: false,
        hermes: true,
        hiddenClient: true,
      },
      server: {
        env: { SECRET_TOKEN: secret },
        extension: { keep: true },
        secondExtension: "preserved",
      },
    });
    await waitFor(() =>
      expect(
        screen.queryByRole("dialog", { name: "编辑 Docs server" }),
      ).not.toBeInTheDocument(),
    );
  });

  it("distinguishes a zero-result import", async () => {
    const user = userEvent.setup();
    let reads = 0;
    const ports = createBrowserFeaturePorts();
    ports.mcp.getAll = vi.fn(async () => {
      reads += 1;
      if (reads === 1) return {};
      throw new Error("MCP refresh unavailable");
    });
    ports.mcp.importFromApps = vi.fn(
      async (): Promise<McpImportReport> => ({
        contractVersion: 1,
        projectionFailed: 0,
        projectionFailures: [],
        sources: [
          {
            source: "qoderwork",
            added: 0,
            assignmentChanged: 0,
            unchanged: 0,
            disabledSkipped: 0,
            failureCode: null,
          },
        ],
      }),
    );

    renderFeature(<McpPage />, ports);
    await screen.findByText("还没有 MCP 服务");
    await confirmMcpImport(user);

    expect(
      await screen.findByRole("region", { name: "MCP 导入结果" }),
    ).toHaveTextContent("新增 0 · 分配状态变化 0");
    expect(screen.queryByText("没有发现可导入的 MCP")).not.toBeInTheDocument();
    expect(
      await screen.findByText(/刷新失败，正在显示上一次成功数据/, undefined, {
        timeout: 4_000,
      }),
    ).toHaveTextContent("请稍后重试。");
    expect(document.body).not.toHaveTextContent("MCP refresh unavailable");
    expect(screen.getByText("还没有 MCP 服务")).toBeVisible();
    expect(screen.queryByText("无法加载 MCP")).not.toBeInTheDocument();
  });

  it("selects import sources without writes and reports flag-only changes separately from skipped or failed sources", async () => {
    const user = userEvent.setup();
    let server: McpServer = {
      id: "time",
      name: "Imported Time",
      apps: createMcpAssignments(),
      server: { command: "echo", env: { TOKEN: "source-secret" } },
    };
    const ports = createBrowserFeaturePorts();
    ports.mcp.getAll = vi.fn(async () => ({ time: structuredClone(server) }));
    ports.mcp.create = vi.fn(async () => undefined);
    ports.mcp.upsert = vi.fn(async () => undefined);
    ports.mcp.toggleApp = vi.fn(async () => undefined);
    ports.changeSnapshots.assign = vi.fn(async (_kind, args) =>
      confirmedAssignReceipt(args),
    );
    ports.mcp.importFromApps = vi.fn(async (): Promise<McpImportReport> => {
      server = {
        ...server,
        sources: ["qoderwork"],
        apps: createMcpAssignments(["qoderwork"]),
      };
      return {
        contractVersion: 1,
        projectionFailed: 1,
        projectionFailures: [
          { target: "qoderwork", serverId: "time", reason: "invalid_config" },
        ],
        sources: [
          {
            source: "qoderwork",
            added: 0,
            assignmentChanged: 1,
            unchanged: 2,
            disabledSkipped: 1,
            failureCode: null,
          },
          {
            source: "codex",
            added: 0,
            assignmentChanged: 0,
            unchanged: 0,
            disabledSkipped: 0,
            failureCode: "source_failed",
          },
        ],
      };
    });
    const rendered = renderFeature(<McpPage />, ports);
    await screen.findByRole("heading", { name: "Imported Time" });
    expect(screen.getByRole("region", { name: "MCP 详情" })).toHaveTextContent(
      "尚未分配",
    );
    await user.click(screen.getByRole("button", { name: "导入现有" }));
    let dialog = await screen.findByRole("dialog", {
      name: "选择 MCP 导入来源",
    });
    expect(
      within(dialog).getByRole("button", { name: "开始导入" }),
    ).toBeDisabled();
    await user.click(
      within(dialog).getByRole("checkbox", { name: "QoderWork" }),
    );
    expect(ports.mcp.importFromApps).not.toHaveBeenCalled();
    await user.click(within(dialog).getByRole("button", { name: "取消" }));
    await waitFor(() =>
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument(),
    );
    expect(ports.mcp.importFromApps).not.toHaveBeenCalled();
    expect(ports.mcp.create).not.toHaveBeenCalled();
    expect(ports.mcp.upsert).not.toHaveBeenCalled();
    expect(ports.mcp.toggleApp).not.toHaveBeenCalled();
    expect(ports.changeSnapshots.assign).not.toHaveBeenCalled();

    await user.click(screen.getByRole("button", { name: "导入现有" }));
    dialog = await screen.findByRole("dialog", { name: "选择 MCP 导入来源" });
    expect(
      within(dialog).getByRole("checkbox", { name: "QoderWork" }),
    ).not.toBeChecked();
    await user.click(
      within(dialog).getByRole("checkbox", { name: "QoderWork" }),
    );
    await user.click(within(dialog).getByRole("checkbox", { name: "Codex" }));
    await user.click(within(dialog).getByRole("button", { name: "开始导入" }));
    const result = await screen.findByRole("region", { name: "MCP 导入结果" });
    expect(result).toHaveTextContent(
      "新增 0 · 分配状态变化 1 · 未变化 2 · 来源停用，未收录 1",
    );
    expect(result).toHaveTextContent(
      "Codex：来源读取或配置冲突校验失败，本来源未写入",
    );
    expect(result).toHaveTextContent("工具配置写入失败 1 项");
    expect(result).toHaveTextContent("QoderWork：配置格式或服务定义无效");
    expect(
      await screen.findByText(
        "MCP 导入完成，1 个来源失败，1 项工具配置写入失败",
      ),
    ).toBeVisible();
    expect(ports.mcp.importFromApps).toHaveBeenCalledWith([
      "qoderwork",
      "codex",
    ]);
    await waitFor(() => {
      expect(
        screen.getByRole("region", { name: "MCP 详情" }),
      ).toHaveTextContent("已分配 1 个目标");
    });
    expect(server.apps).toEqual(createMcpAssignments(["qoderwork"]));
    expect(
      screen
        .getAllByRole("switch")
        .map((node) => node.getAttribute("aria-label")),
    ).toEqual(MCP_TARGETS.map((target) => `${target.label} MCP 分配`));
    expect(document.body).not.toHaveTextContent("source-secret");
    expect(screen.queryByText("没有发现可导入的 MCP")).not.toBeInTheDocument();
    rendered.unmount();
    renderFeature(<McpPage />, ports);
    const reopened = await screen.findByRole("region", { name: "MCP 详情" });
    expect(reopened).toHaveTextContent("QoderWork");
    expect(reopened).toHaveTextContent("已分配 1 个目标");
    expect(document.body).not.toHaveTextContent("source-secret");
  });

  it("shows projection partial failure while keeping accepted imports visible", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    const server: McpServer = {
      id: "time",
      name: "Imported Time",
      apps: createMcpAssignments(["qoderwork"]),
      server: { command: "echo" },
    };
    ports.mcp.getAll = vi.fn(async () => ({ time: server }));
    ports.mcp.importFromApps = vi.fn(
      async (): Promise<McpImportReport> => ({
        contractVersion: 1,
        projectionFailed: 1,
        projectionFailures: [
          { target: "qoderwork", serverId: "time", reason: "io_failed" },
        ],
        sources: [
          {
            source: "qoderwork",
            added: 1,
            assignmentChanged: 0,
            unchanged: 0,
            disabledSkipped: 0,
            failureCode: null,
          },
        ],
      }),
    );
    renderFeature(<McpPage />, ports);
    await screen.findByRole("heading", { name: "Imported Time" });
    await confirmMcpImport(user);
    const result = await screen.findByRole("region", { name: "MCP 导入结果" });
    expect(result).toHaveTextContent("新增 1 · 分配状态变化 0");
    expect(result).toHaveTextContent("工具配置写入失败 1 项");
    expect(result).toHaveTextContent("QoderWork：配置文件读写失败");
    expect(result).toHaveTextContent("已收录的数据仍保留");
    expect(
      await screen.findByText("MCP 导入完成，部分工具配置写入失败"),
    ).toBeVisible();
    expect(
      screen.getByRole("heading", { name: "Imported Time" }),
    ).toBeVisible();
    expect(result).not.toHaveTextContent("本来源未写入");
  });

  it("keeps cached MCP data visible when a write-triggered refresh fails", async () => {
    const user = userEvent.setup();
    const server: McpServer = {
      id: "docs",
      name: "Docs server",
      apps: createMcpAssignments(["claude"]),
      server: { type: "stdio", command: "npx" },
    };
    let assigned = false;
    const getAll = vi.fn(async () => {
      if (!assigned) return { docs: structuredClone(server) };
      throw new Error("MCP refresh unavailable");
    });
    const assign = vi.fn(
      async (
        _kind: "mcp.bulk" | "mcp.toggle" | "skill.bulk",
        args: BatchAssignmentMutationArgs,
      ) => {
        assigned = true;
        return confirmedAssignReceipt(args);
      },
    );
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { "claude-code": "installed" });
    ports.mcp.getAll = getAll;
    ports.mcp.toggleApp = vi.fn(async () => undefined);
    ports.changeSnapshots.assign = assign;

    renderFeature(<McpPage />, ports);
    expect(
      await screen.findByRole("heading", { name: "Docs server" }),
    ).toBeVisible();

    const assignment = screen.getByRole("switch", {
      name: "Claude Code MCP 分配",
    });
    await user.click(assignment);

    await waitFor(() => expect(assign).toHaveBeenCalledTimes(1));
    expect(assign).toHaveBeenCalledWith(
      "mcp.toggle",
      expect.objectContaining({
        ids: ["docs"],
        target: "claude",
        enabled: false,
      }),
    );
    expect(ports.mcp.toggleApp).not.toHaveBeenCalled();
    expect(await screen.findByText(/已提交，待核对/)).toBeVisible();
    expect(screen.getByRole("button", { name: "刷新核对" })).toBeEnabled();
    expect(assignment).toBeDisabled();
    expect(
      await screen.findByText(/刷新失败，正在显示上一次成功数据/, undefined, {
        timeout: 4_000,
      }),
    ).toHaveTextContent("请稍后重试。");
    expect(document.body).not.toHaveTextContent("MCP refresh unavailable");
    expect(screen.getByRole("heading", { name: "Docs server" })).toBeVisible();
    expect(assignment).toBeChecked();
    expect(screen.queryByText("无法加载 MCP")).not.toBeInTheDocument();
  });

  it("redacts backend configuration details from import and toggle errors", async () => {
    const user = userEvent.setup();
    const secret = "sk-sentinel-secret";
    const server: McpServer = {
      id: "docs",
      name: "Docs server",
      apps: createMcpAssignments(["claude"]),
      server: { type: "stdio", command: "npx" },
    };
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { "claude-code": "installed" });
    ports.mcp.getAll = async () => ({ docs: structuredClone(server) });
    ports.mcp.importFromApps = vi.fn(async () => {
      throw new Error(`parser source: OPENAI_API_KEY = ${secret}`);
    });
    ports.mcp.toggleApp = vi.fn(async () => {
      throw new Error(`parser source: OPENAI_API_KEY = ${secret}`);
    });
    const assign = vi.fn(async () => {
      throw new Error(`parser source: OPENAI_API_KEY = ${secret}`);
    });
    const lookupAssignment = vi.fn(async () => null);
    ports.changeSnapshots.assign = assign;
    ports.changeSnapshots.lookupAssignment = lookupAssignment;

    renderFeature(<McpPage />, ports);
    await screen.findByRole("heading", { name: "Docs server" });
    await confirmMcpImport(user);
    expect(
      await screen.findByText(
        "无法确认 MCP 操作是否完成，请检查敏感字段格式并核对目标配置",
      ),
    ).toBeVisible();
    expect(document.body).not.toHaveTextContent(secret);

    const claudeSwitch = screen.getByRole("switch", {
      name: "Claude Code MCP 分配",
    });
    await user.click(claudeSwitch);
    await waitFor(() => expect(assign).toHaveBeenCalledTimes(1));
    expect(assign).toHaveBeenCalledWith(
      "mcp.toggle",
      expect.objectContaining({
        ids: ["docs"],
        target: "claude",
        enabled: false,
      }),
    );
    expect(ports.mcp.toggleApp).not.toHaveBeenCalled();
    expect(await screen.findByText(/无法确认是否已更新/)).toBeVisible();
    expect(claudeSwitch).toBeDisabled();
    expect(document.body).not.toHaveTextContent(secret);
    expect(document.body).not.toHaveTextContent("OPENAI_API_KEY");

    await user.click(screen.getByRole("button", { name: "刷新核对" }));
    await waitFor(() => expect(lookupAssignment).toHaveBeenCalledTimes(1));
    expect(assign).toHaveBeenCalledTimes(1);
    expect(
      await screen.findByText(
        "核对完成：尚未写入更改，已解除锁定，可重新操作。",
      ),
    ).toBeVisible();
    expect(claudeSwitch).toBeEnabled();
    expect(claudeSwitch).toBeChecked();
  });

  it("explains WorkBuddy connector trust after a successful assignment", async () => {
    const user = userEvent.setup();
    const store: Record<string, McpServer> = {
      docs: {
        id: "docs",
        name: "Docs server",
        apps: createMcpAssignments(["claude"]),
        server: { type: "stdio", command: "npx" },
      },
    };
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, {
      "claude-code": "installed",
      workbuddy: "installed",
    });
    ports.mcp.getAll = vi.fn(async () => structuredClone(store));
    ports.mcp.toggleApp = vi.fn(async () => undefined);
    const assign = vi.fn(
      async (
        _kind: "mcp.bulk" | "mcp.toggle" | "skill.bulk",
        args: BatchAssignmentMutationArgs,
      ) => {
        for (const id of args.ids) {
          store[id] = {
            ...store[id],
            apps: { ...store[id].apps, [args.target]: args.enabled },
          };
        }
        return confirmedAssignReceipt(args);
      },
    );
    ports.changeSnapshots.assign = assign;

    renderFeature(<McpPage />, ports);
    await screen.findByRole("heading", { name: "Docs server" });
    await user.click(
      screen.getByRole("switch", { name: "WorkBuddy MCP 分配" }),
    );

    await waitFor(() => expect(assign).toHaveBeenCalledTimes(1));
    expect(assign).toHaveBeenCalledWith(
      "mcp.toggle",
      expect.objectContaining({
        ids: ["docs"],
        target: "workbuddy",
        enabled: true,
      }),
    );
    expect(ports.mcp.toggleApp).not.toHaveBeenCalled();
    const trust = await screen.findByRole("status", {
      name: "WorkBuddy 信任提示",
    });
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(trust).toHaveTextContent("连接器 → 自定义连接器");
    await user.click(within(trust).getByRole("button", { name: "知道了" }));
    await waitFor(() =>
      expect(
        screen.queryByRole("status", { name: "WorkBuddy 信任提示" }),
      ).not.toBeInTheDocument(),
    );
  });

  it("does not repeat WorkBuddy trust guidance when bulk assignment changes nothing", async () => {
    const user = userEvent.setup();
    const originalMatchMedia = window.matchMedia;
    window.matchMedia = (query: string) =>
      ({
        matches: true,
        media: query,
        onchange: null,
        addEventListener() {},
        removeEventListener() {},
        addListener() {},
        removeListener() {},
        dispatchEvent() {
          return false;
        },
      }) as MediaQueryList;
    const server: McpServer = {
      id: "docs",
      name: "Docs server",
      apps: createMcpAssignments(["workbuddy"]),
      server: { type: "stdio", command: "npx" },
    };
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { workbuddy: "installed" });
    ports.changeSnapshots.verifyAssignment = vi.fn(async () => true);
    ports.changeSnapshots.assign = vi.fn(async (_kind, args) =>
      confirmedAssignReceipt(args),
    );
    ports.mcp.getAll = vi.fn(async () => ({ docs: server }));
    ports.mcp.toggleApp = vi.fn(async () => undefined);

    try {
      renderFeature(<McpPage />, ports);
      await screen.findByRole("heading", { name: "Docs server" });
      await user.click(screen.getByRole("button", { name: "批量分配" }));
      const bulkDialog = screen.getByRole("dialog", { name: "MCP 批量分配" });
      await user.selectOptions(
        within(bulkDialog).getByRole("combobox", { name: "目标软件" }),
        "workbuddy",
      );
      await user.click(
        within(bulkDialog).getByRole("button", { name: "选择筛选结果" }),
      );
      await user.click(
        within(bulkDialog).getByRole("button", { name: "预览所选 · 1" }),
      );
      expect(
        within(bulkDialog).getByRole("button", { name: "确认执行 · 0" }),
      ).toBeDisabled();
      expect(
        await within(bulkDialog).findByText("已保存的配置相同，无需更改"),
      ).toBeVisible();
      await user.click(
        within(bulkDialog).getByRole("button", { name: "关闭" }),
      );
      expect(ports.changeSnapshots.verifyAssignment).toHaveBeenCalledTimes(1);
      expect(ports.changeSnapshots.assign).not.toHaveBeenCalled();
      expect(ports.mcp.toggleApp).not.toHaveBeenCalled();
      expect(
        screen.queryByRole("status", {
          name: "WorkBuddy 信任提示",
        }),
      ).not.toBeInTheDocument();
    } finally {
      window.matchMedia = originalMatchMedia;
    }
  });

  it("keeps cross-app import conflicts actionable without echoing the server ID", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.mcp.importFromApps = vi.fn(async () => {
      throw new Error(
        "MCP 服务器 'secret-shaped-server-id' 在多个应用中的配置冲突；未合并 codex 分配",
      );
    });

    renderFeature(<McpPage />, ports);
    await screen.findByText("还没有 MCP 服务");
    await confirmMcpImport(user);

    expect(
      await screen.findByText(
        "检测到同名 MCP 服务器的配置冲突，未合并 Codex 分配；请统一两端配置或更改服务器 ID",
      ),
    ).toBeVisible();
    expect(document.body).not.toHaveTextContent("secret-shaped-server-id");
  });

  it("redacts secret-bearing MCP URLs and arguments in ordinary details", async () => {
    const user = userEvent.setup();
    const secret = "amap-query-secret";
    const server: McpServer = {
      id: "amap",
      name: "高德地图 MCP",
      apps: createAssignments(["claude"]),
      server: {
        type: "http",
        url: `https://mcp.amap.com/mcp?key=${secret}`,
        args: ["mcp", "-s", "feishu-app-secret"],
      },
    };
    const ports = createBrowserFeaturePorts();
    ports.mcp.getAll = async () => ({ amap: server });
    renderFeature(<McpPage />, ports);

    expect(
      await screen.findByRole("heading", { name: "高德地图 MCP" }),
    ).toBeVisible();
    await user.click(screen.getByRole("button", { name: "安装信息" }));
    expect(document.body).not.toHaveTextContent(secret);
    expect(document.body).not.toHaveTextContent("feishu-app-secret");
    expect(document.body).toHaveTextContent(
      "https://mcp.amap.com/mcp?key=••••••",
    );
    expect(
      within(screen.getByRole("region", { name: "MCP 详情" })).getAllByText(
        "未记录导入来源",
        { exact: true },
      ),
    ).not.toHaveLength(0);
    expect(screen.queryByText("无本地安装目录")).not.toBeInTheDocument();
    expect(
      screen.queryByRole("region", { name: "当前分配" }),
    ).not.toBeInTheDocument();
    expect(
      screen.getByRole("switch", { name: "Claude Code MCP 分配" }),
    ).toBeChecked();
    appearsBefore(
      screen.getByRole("button", { name: "编辑" }),
      screen.getByRole("region", { name: "安装信息" }),
    );
  });

  it("shows a copyable MCP install directory for an absolute command", async () => {
    const user = userEvent.setup();
    const command =
      "C:\\Users\\xk\\AppData\\Local\\OpenAI\\Codex\\runtimes\\cua_node\\node.exe";
    const directory =
      "C:\\Users\\xk\\AppData\\Local\\OpenAI\\Codex\\runtimes\\cua_node";
    const server: McpServer = {
      id: "node_repl",
      name: "node_repl",
      apps: createAssignments(["codex"]),
      server: { type: "stdio", command },
    };
    const ports = createBrowserFeaturePorts();
    ports.mcp.getAll = async () => ({ node_repl: server });
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });
    renderFeature(<McpPage />, ports);

    expect(
      await screen.findByRole("heading", { name: "node_repl" }),
    ).toBeVisible();
    expect(
      screen.queryByRole("button", { name: "复制安装目录" }),
    ).not.toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "安装信息" }));
    const copyButton = screen.getByRole("button", { name: "复制安装目录" });
    const pathControl = copyButton.closest(".fy-feature-path");
    expect(pathControl).not.toBeNull();
    expect(pathControl).not.toHaveTextContent(directory);
    expect(pathControl?.querySelector(".fy-feature-path-value")).toBeNull();
    expect(screen.getByRole("region", { name: "安装信息" })).toHaveTextContent(
      command,
    );
    expect(screen.queryByText("无本地安装目录")).not.toBeInTheDocument();
    await user.click(copyButton);
    expect(writeText).toHaveBeenCalledWith(directory);
  });

  it("installs a zero-config catalog item onto the chosen MCP target", async () => {
    const user = userEvent.setup();
    const store: Record<string, McpServer> = {};
    const create = vi.fn(async (server: McpServer) => {
      store[server.id] = structuredClone(server);
    });
    const upsert = vi.fn(async () => undefined);
    const ports = createBrowserFeaturePorts();
    ports.mcp.getAll = vi.fn(async () => structuredClone(store));
    ports.mcp.create = create;
    ports.mcp.upsert = upsert;
    renderFeature(<McpPage />, ports);

    await screen.findByText("还没有 MCP 服务");
    await user.click(screen.getByRole("tab", { name: "发现" }));
    const card = screen
      .getByRole("heading", { name: "Time" })
      .closest("article");
    expect(card).not.toBeNull();
    await user.click(
      within(card as HTMLElement).getByRole("button", { name: "安装" }),
    );

    const picker = await screen.findByRole("dialog", { name: "安装 Time" });
    expect(
      within(picker).getByRole("group", { name: "安装目标" }),
    ).toBeVisible();
    expect(
      within(picker)
        .getAllByRole("checkbox")
        .map((option) => option.getAttribute("aria-label")),
    ).toEqual(MCP_TARGETS.map((app) => app.label));
    // Uncheck default Claude Code and check WorkBuddy
    await user.click(
      within(picker).getByRole("checkbox", { name: "Claude Code" }),
    );
    await user.click(
      within(picker).getByRole("checkbox", { name: "WorkBuddy" }),
    );
    expect(
      within(picker).queryByRole("button", { name: "下一步" }),
    ).not.toBeInTheDocument();
    await user.click(within(picker).getByText("查看写入路径（1 个软件）"));
    expect(create).not.toHaveBeenCalled();
    expect(upsert).not.toHaveBeenCalled();
    expect(picker).toHaveTextContent("~/.workbuddy/mcp.json");
    await user.click(within(picker).getByRole("button", { name: "安装" }));

    await waitFor(() => expect(create).toHaveBeenCalledTimes(1));
    expect(upsert).not.toHaveBeenCalled();
    expect(create.mock.calls[0]?.[0]).toMatchObject({
      id: "time",
      apps: createMcpAssignments(["workbuddy"]),
      server: { type: "stdio", command: "uvx", args: ["mcp-server-time"] },
    });
    await waitFor(() =>
      expect(
        screen.queryByRole("dialog", { name: "安装 Time" }),
      ).not.toBeInTheDocument(),
    );
    const trust = await screen.findByRole("status", {
      name: "WorkBuddy 信任提示",
    });
    expect(trust).toHaveTextContent("连接器");
    expect(trust).toHaveTextContent("自定义连接器");
    await user.click(within(trust).getByRole("button", { name: "知道了" }));
    await waitFor(() =>
      expect(
        screen.queryByRole("status", { name: "WorkBuddy 信任提示" }),
      ).not.toBeInTheDocument(),
    );
  });

  it("opens discover docs through the shared external-link outlet", async () => {
    const user = userEvent.setup();
    const openExternal = vi.fn(async () => undefined);
    const ports = createBrowserFeaturePorts();
    ports.settings.openExternal = openExternal;
    renderFeature(<McpPage />, ports);

    await user.click(await screen.findByRole("tab", { name: "发现" }));
    const card = screen
      .getByRole("heading", { name: "Time" })
      .closest("article");
    expect(card).not.toBeNull();
    await user.click(
      within(card as HTMLElement).getByRole("button", { name: "文档" }),
    );
    expect(openExternal).toHaveBeenCalledWith(
      "https://github.com/modelcontextprotocol/servers/tree/main/src/time",
    );
  });

  it("does not silently overwrite a conflicting catalog id", async () => {
    const user = userEvent.setup();
    const existing: McpServer = {
      id: "time",
      name: "Custom time",
      apps: createMcpAssignments(["claude"]),
      server: { type: "stdio", command: "python", args: ["time.py"] },
    };
    const store: Record<string, McpServer> = {
      time: structuredClone(existing),
    };
    const create = vi.fn(async () => undefined);
    const upsert = vi.fn(async (server: McpServer) => {
      store[server.id] = structuredClone(server);
    });
    const ports = createBrowserFeaturePorts();
    ports.mcp.getAll = vi.fn(async () => structuredClone(store));
    ports.mcp.create = create;
    ports.mcp.upsert = upsert;
    renderFeature(<McpPage />, ports);

    await screen.findByRole("heading", { name: "Custom time" });
    await user.click(screen.getByRole("tab", { name: "发现" }));
    const card = screen
      .getByRole("heading", { name: "Time" })
      .closest("article");
    expect(card).not.toBeNull();
    expect(
      within(card as HTMLElement).getByRole("button", { name: "已存在" }),
    ).toBeDisabled();
    expect(upsert).not.toHaveBeenCalled();
    expect(create).not.toHaveBeenCalled();

    await user.click(
      within(card as HTMLElement).getByRole("button", { name: "重新配置" }),
    );
    await user.click(screen.getByRole("button", { name: "确认" }));
    const picker = await screen.findByRole("dialog", {
      name: "重新配置 Time",
    });
    await confirmInstallPath(user, picker, "~/.claude.json", "确认覆盖安装");
    await waitFor(() =>
      expect(upsert).toHaveBeenCalledWith(
        expect.objectContaining({
          id: "time",
          server: {
            type: "stdio",
            command: "uvx",
            args: ["mcp-server-time"],
          },
        }),
        expect.objectContaining({ original: existing }),
      ),
    );
    expect(create).not.toHaveBeenCalled();
    await waitFor(() =>
      expect(
        screen.queryByRole("dialog", { name: "重新配置 Time" }),
      ).not.toBeInTheDocument(),
    );
  });

  it("keeps catalog install dialogs free of launch-command details", async () => {
    const user = userEvent.setup();
    const store: Record<string, McpServer> = {};
    const create = vi.fn(async (server: McpServer) => {
      store[server.id] = structuredClone(server);
    });
    const upsert = vi.fn(async () => undefined);
    const ports = createBrowserFeaturePorts();
    ports.mcp.getAll = vi.fn(async () => structuredClone(store));
    ports.mcp.create = create;
    ports.mcp.upsert = upsert;
    renderFeature(<McpPage />, ports);

    await screen.findByText("还没有 MCP 服务");
    await user.click(screen.getByRole("tab", { name: "发现" }));
    const card = screen
      .getByRole("heading", { name: "高德地图 MCP" })
      .closest("article");
    expect(card).not.toBeNull();
    await user.click(
      within(card as HTMLElement).getByRole("button", { name: "配置并安装" }),
    );

    const dialog = await screen.findByRole("dialog", {
      name: "安装 高德地图 MCP",
    });
    expect(dialog).not.toHaveTextContent("npx");
    expect(dialog).not.toHaveTextContent("cmd");
    expect(dialog).not.toHaveTextContent("mcp.amap.com");
    expect(
      within(dialog).getByRole("group", { name: "安装目标" }),
    ).toBeVisible();
    await user.type(
      within(dialog).getByLabelText(/API Key/),
      "amap-query-secret",
    );
    await confirmInstallPath(user, dialog, "~/.claude.json");
    await waitFor(() =>
      expect(create).toHaveBeenCalledWith(
        expect.objectContaining({
          id: "amap",
          server: {
            type: "http",
            url: "https://mcp.amap.com/mcp?key=amap-query-secret",
          },
        }),
      ),
    );
    expect(upsert).not.toHaveBeenCalled();
    await waitFor(() =>
      expect(
        screen.queryByRole("dialog", { name: "安装 高德地图 MCP" }),
      ).not.toBeInTheDocument(),
    );
    expect(document.body).not.toHaveTextContent("amap-query-secret");
  });

  it("installs a zero-config China catalog item onto the chosen MCP target", async () => {
    const user = userEvent.setup();
    const store: Record<string, McpServer> = {};
    const create = vi.fn(async (server: McpServer) => {
      store[server.id] = structuredClone(server);
    });
    const upsert = vi.fn(async () => undefined);
    const probeRuntimes = vi.fn(async () => ({ node: true, npx: true }));
    const ports = createBrowserFeaturePorts();
    ports.mcp.getAll = vi.fn(async () => structuredClone(store));
    ports.mcp.create = create;
    ports.mcp.upsert = upsert;
    ports.mcp.probeRuntimes = probeRuntimes;
    renderFeature(<McpPage />, ports);

    await screen.findByText("还没有 MCP 服务");
    await user.click(screen.getByRole("tab", { name: "发现" }));
    const card = screen
      .getByRole("heading", { name: "AntV 图表 MCP" })
      .closest("article");
    expect(card).not.toBeNull();
    await waitFor(() => expect(probeRuntimes).toHaveBeenCalledTimes(1));
    expect(
      await within(card as HTMLElement).findByText(
        /已找到 Node\.js · 已找到 npx/,
      ),
    ).toBeVisible();
    await user.click(
      within(card as HTMLElement).getByRole("button", { name: "安装" }),
    );

    const picker = await screen.findByRole("dialog", {
      name: "安装 AntV 图表 MCP",
    });
    await confirmDirectInstall(user, picker, "~/.claude.json");

    await waitFor(() => expect(create).toHaveBeenCalledTimes(1));
    expect(upsert).not.toHaveBeenCalled();
    const installed = create.mock.calls[0]?.[0];
    expect(installed?.id).toBe("antv-chart");
    expect(installed?.apps).toEqual(createMcpAssignments(["claude"]));
    expect(installed?.server.type).toBe("stdio");
    expect(installed?.server.args).toEqual(
      expect.arrayContaining(["-y", "@antv/mcp-server-chart"]),
    );
    await waitFor(() =>
      expect(
        screen.queryByRole("dialog", { name: "安装 AntV 图表 MCP" }),
      ).not.toBeInTheDocument(),
    );
    expect(
      screen.queryByRole("status", { name: "WorkBuddy 信任提示" }),
    ).not.toBeInTheDocument();
  });

  it("filters the discovery catalog by install mode", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    renderFeature(<McpPage />, ports);

    await screen.findByText("还没有 MCP 服务");
    await user.click(screen.getByRole("tab", { name: "发现" }));
    await user.selectOptions(screen.getByLabelText("分类筛选"), "ready");
    expect(
      screen.getByRole("heading", { name: "Playwright MCP" }),
    ).toBeVisible();
    expect(
      screen.queryByRole("heading", { name: "高德地图 MCP" }),
    ).not.toBeInTheDocument();

    await user.selectOptions(screen.getByLabelText("分类筛选"), "configure");
    expect(screen.getByRole("heading", { name: "高德地图 MCP" })).toBeVisible();
    expect(
      screen.queryByRole("heading", { name: "Playwright MCP" }),
    ).not.toBeInTheDocument();

    await user.selectOptions(screen.getByLabelText("分类筛选"), "fde");
    expect(
      screen.getByRole("heading", { name: "腾讯云 CloudBase MCP" }),
    ).toBeVisible();
    expect(
      screen.getByRole("heading", { name: "飞书 OpenAPI MCP" }),
    ).toBeVisible();
    expect(
      screen.queryByRole("heading", { name: "HowToCook 菜谱 MCP" }),
    ).not.toBeInTheDocument();
    await user.type(
      screen.getByRole("searchbox", { name: "搜索精选 MCP" }),
      "DMS",
    );
    expect(
      screen.getByRole("heading", { name: "阿里云 DMS MCP" }),
    ).toBeVisible();
    expect(
      screen.queryByRole("heading", { name: "腾讯云 CloudBase MCP" }),
    ).not.toBeInTheDocument();
  });
});

describe("Skills management", () => {
  it("keeps check-update actions on the same header row after switching to Discover", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    renderFeature(<SkillsPage />, ports);

    const header = document.querySelector("header.fy-feature-header");
    expect(header).not.toBeNull();
    if (!(header instanceof HTMLElement)) {
      throw new Error("expected feature header");
    }
    expect(header).toContainElement(
      screen.getByRole("tablist", { name: "Skills 视图" }),
    );
    expect(
      within(header).getByRole("button", { name: "导入本地 Skill" }),
    ).toBeVisible();
    expect(
      within(header).getByRole("button", { name: "从 ZIP 安装" }),
    ).toBeVisible();
    expect(
      within(header).getByRole("button", { name: "检查更新" }),
    ).toBeVisible();
    expect(within(header).getByRole("button", { name: "更多" })).toBeVisible();

    await user.click(screen.getByRole("tab", { name: "发现" }));
    expect(
      within(header).getByRole("button", { name: "导入本地 Skill" }),
    ).toBeVisible();
    expect(
      within(header).getByRole("button", { name: "从 ZIP 安装" }),
    ).toBeVisible();
    expect(
      within(header).getByRole("button", { name: "检查更新" }),
    ).toBeVisible();
    expect(within(header).getByRole("button", { name: "更多" })).toBeVisible();
  });

  it("submits the supported foundIn intersection when importing unmanaged Skills", async () => {
    const user = userEvent.setup();
    const unmanaged: UnmanagedSkill = {
      directory: "review-skill",
      name: "Review Skill",
      foundIn: ["Claude", "CODEX", "openclaw"],
      path: "C:/tmp/review-skill",
    };
    const importFromApps = vi.fn(
      async (
        imports: Parameters<FeaturePorts["skills"]["importFromApps"]>[0],
      ) => {
        void imports;
        return [];
      },
    );
    const ports = createBrowserFeaturePorts();
    ports.skills.scanUnmanaged = async () => [unmanaged];
    ports.skills.importFromApps = vi.fn(async (imports) => {
      await importFromApps(imports);
      return [];
    });

    renderFeature(<SkillsPage />, ports);
    await screen.findByText("还没有安装 Skill");
    expect(
      screen.queryByRole("button", { name: "管理仓库" }),
    ).not.toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "导入本地 Skill" }));

    const dialog = await screen.findByRole("dialog", {
      name: "导入本地 Skills",
    });
    expect(
      within(dialog).getByRole("switch", { name: "Claude Code Skill 分配" }),
    ).toBeChecked();
    expect(
      within(dialog).getByRole("switch", { name: "Codex Skill 分配" }),
    ).toBeChecked();
    expect(
      within(dialog).getByRole("switch", { name: "OpenCode Skill 分配" }),
    ).not.toBeChecked();
    expect(
      within(dialog)
        .getAllByRole("switch")
        .map((node) => node.getAttribute("aria-label")),
    ).toEqual(SKILL_TARGETS.map((app) => `${app.label} Skill 分配`));

    await user.click(
      within(dialog).getByRole("checkbox", { name: "选择 Review Skill" }),
    );
    await user.click(
      within(dialog).getByRole("button", { name: "预览导入 · 1" }),
    );
    expect(importFromApps).not.toHaveBeenCalled();
    await user.click(
      within(dialog).getByRole("button", { name: "确认导入 · 1" }),
    );
    await waitFor(() => expect(importFromApps).toHaveBeenCalledTimes(1));
    expect(importFromApps).toHaveBeenCalledWith([
      {
        directory: "review-skill",
        apps: expect.objectContaining({
          claude: true,
          codex: true,
          opencode: false,
          qoderwork: false,
          "trae-work": false,
          workbuddy: false,
        }),
      },
    ]);
    await waitFor(() =>
      expect(
        within(dialog).getByRole("button", { name: "取消" }),
      ).toBeEnabled(),
    );
    expect(dialog).toHaveTextContent(
      "导入未完成；可重新选择仍未管理的项目并预览重试。",
    );
    await user.click(within(dialog).getByRole("button", { name: "取消" }));
    await user.click(screen.getByRole("tab", { name: "发现" }));
    expect(screen.queryByText("尚未配置仓库")).not.toBeInTheDocument();
    expect(screen.queryByRole("tab", { name: "仓库" })).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "管理仓库" }),
    ).not.toBeInTheDocument();
  });

  it("keeps cached Skills visible when a write-triggered refresh fails", async () => {
    const user = userEvent.setup();
    const skill = installedSkill("review-skill", "Review Skill");
    let written = false;
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { "claude-code": "installed" });
    ports.skills.getInstalled = vi.fn(async () => {
      if (!written) return [skill];
      throw new Error("Skills refresh unavailable");
    });
    ports.changeSnapshots.assign = vi.fn(async (kind, args) => {
      expect(kind).toBe("skill.bulk");
      written = true;
      return confirmedAssignReceipt(args);
    });

    renderFeature(<SkillsPage />, ports);
    expect(
      await screen.findByRole("heading", { name: "Review Skill" }),
    ).toBeVisible();
    const assignment = await screen.findByRole("switch", {
      name: "Claude Code Skill 分配",
    });
    await user.click(assignment);

    expect(
      await screen.findByText(
        /刷新失败，正在显示上一次成功加载的数据/,
        undefined,
        { timeout: 4_000 },
      ),
    ).toHaveTextContent("请稍后重试。");
    expect(document.body).not.toHaveTextContent("Skills refresh unavailable");
    expect(screen.getByRole("heading", { name: "Review Skill" })).toBeVisible();
    expect(assignment).toBeChecked();
    expect(screen.queryByText("无法加载 Skills")).not.toBeInTheDocument();
  });

  it("refreshes update availability after a partially successful batch", async () => {
    const user = userEvent.setup();
    const alpha = installedSkill("alpha", "Alpha Skill");
    const beta = installedSkill("beta", "Beta Skill");
    let updateReads = 0;
    const checkUpdates = vi.fn(async () => {
      updateReads += 1;
      return updateReads === 1
        ? [
            { id: alpha.id, name: alpha.name, remoteHash: "alpha-next" },
            { id: beta.id, name: beta.name, remoteHash: "beta-next" },
          ]
        : [{ id: beta.id, name: beta.name, remoteHash: "beta-next" }];
    });
    const update = vi.fn(async (id: string) => {
      if (id === beta.id) throw new Error("Beta update failed");
      return alpha;
    });
    const ports = createBrowserFeaturePorts();
    ports.skills.getInstalled = async () => [alpha, beta];
    ports.skills.checkUpdates = checkUpdates;
    ports.skills.update = update;

    renderFeature(<SkillsPage />, ports);
    await screen.findByRole("heading", { name: "Alpha Skill" });
    await user.click(screen.getByRole("button", { name: "检查更新" }));
    const updateAll = await screen.findByRole("button", {
      name: "更新全部 · 2",
    });

    await user.click(updateAll);
    await user.click(screen.getByRole("button", { name: "确认" }));

    expect(
      await screen.findByRole("button", { name: "更新全部 · 1" }),
    ).toBeVisible();
    expect(update).toHaveBeenCalledTimes(2);
    expect(checkUpdates).toHaveBeenCalledTimes(2);
    expect(screen.getByText("批量更新完成失败")).toBeVisible();
    expect(screen.getByText("1 项失败，1 项成功")).toBeVisible();
  });

  it("keeps skill actions visible and reveals installation metadata on demand", async () => {
    const user = userEvent.setup();
    const remote: InstalledSkill = {
      ...installedSkill("review-skill", "Review Skill"),
      description: "Review changes in pull requests",
      repoOwner: "acme",
      repoName: "skills",
      repoBranch: "main",
      apps: createAssignments(["claude", "codex"]),
      path: "C:\\Users\\xk\\AppData\\Roaming\\fyagent\\skills\\review-skill",
    };
    const local: InstalledSkill = {
      ...installedSkill("local-notes", "Local Notes"),
      apps: createAssignments(),
      installedAt: 0,
    };
    const market: InstalledSkill = {
      ...installedSkill("market-review", "Market Review"),
      repoOwner: SKILLHUB_MARKET_OWNER,
      repoName: "review-skill",
      repoBranch: "skillhub",
    };
    const openExternal = vi.fn(async () => undefined);
    const ports = createBrowserFeaturePorts();
    ports.skills.getInstalled = async () => [remote, local, market];
    ports.settings.openExternal = openExternal;

    renderFeature(<SkillsPage />, ports);

    const detail = await screen.findByRole("region", { name: "Skill 详情" });
    expect(
      within(detail).getAllByText("GitHub 仓库", { exact: true }),
    ).toHaveLength(1);
    expect(detail.querySelectorAll(".fy-feature-info-card")).toHaveLength(1);
    expect(screen.getByRole("region", { name: "安装信息" })).toHaveTextContent(
      "acme/skills",
    );
    const installationToggle = screen.getByRole("button", { name: "安装信息" });
    expect(installationToggle).toHaveAttribute("aria-expanded", "false");
    expect(
      screen.queryByRole("button", { name: "复制安装目录" }),
    ).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "卸载" })).toBeVisible();
    await user.click(installationToggle);
    expect(installationToggle).toHaveAttribute("aria-expanded", "true");
    expect(
      within(screen.getByRole("region", { name: "Skill 详情" })).getByText(
        "Review changes in pull requests",
      ),
    ).toBeVisible();
    expect(
      screen.queryByRole("region", { name: "当前分配" }),
    ).not.toBeInTheDocument();
    expect(
      screen.getByRole("switch", { name: "Claude Code Skill 分配" }),
    ).toBeChecked();
    expect(
      screen.getByRole("switch", { name: "Codex Skill 分配" }),
    ).toBeChecked();
    expect(
      screen.queryByRole("switch", { name: /Gemini/ }),
    ).not.toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "打开仓库" }));
    expect(openExternal).toHaveBeenCalledWith("https://github.com/acme/skills");

    const installPath =
      "C:\\Users\\xk\\AppData\\Roaming\\fyagent\\skills\\review-skill";
    expect(
      screen.getByRole("region", { name: "安装信息" }),
    ).not.toHaveTextContent(installPath);
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });
    await user.click(screen.getByRole("button", { name: "复制安装目录" }));
    expect(writeText).toHaveBeenCalledWith(installPath);
    await user.click(installationToggle);
    expect(installationToggle).toHaveAttribute("aria-expanded", "false");
    expect(
      screen.queryByRole("button", { name: "复制安装目录" }),
    ).not.toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: /Local Notes/ }));
    expect(
      screen.getByRole("region", { name: "Skill 详情" }),
    ).toHaveTextContent("本地导入");
    for (const assignment of screen.getAllByRole("switch")) {
      expect(assignment).not.toBeChecked();
    }
    expect(screen.getByRole("button", { name: "安装信息" })).toHaveAttribute(
      "aria-expanded",
      "false",
    );
    await user.click(screen.getByRole("button", { name: "安装信息" }));
    expect(
      screen.getByRole("region", { name: "安装信息" }),
    ).not.toHaveTextContent("安装时间");
    appearsBefore(
      screen.getByRole("button", { name: "卸载" }),
      screen.getByRole("region", { name: "安装信息" }),
    );

    await user.click(screen.getByRole("button", { name: /Market Review/ }));
    expect(screen.getByRole("button", { name: "安装信息" })).toHaveAttribute(
      "aria-expanded",
      "false",
    );
    await user.click(screen.getByRole("button", { name: "安装信息" }));
    expect(
      within(screen.getByRole("region", { name: "Skill 详情" })).getAllByText(
        "Skill 市场",
        { exact: true },
      ),
    ).toHaveLength(1);
    expect(
      screen.getByRole("region", { name: "安装信息" }),
    ).not.toHaveTextContent("GitHub 仓库");
    expect(
      screen.getByRole("region", { name: "安装信息" }),
    ).not.toHaveTextContent(`${SKILLHUB_MARKET_OWNER}/review-skill`);
    expect(
      screen.queryByRole("button", { name: "打开仓库" }),
    ).not.toBeInTheDocument();
  });

  it("keeps discovery installation locked until authority refresh completes", async () => {
    const user = userEvent.setup();
    const discoverable = marketSkill();
    const installed = {
      ...installedSkill("review-skill", "Review Skill"),
      repoOwner: discoverable.repoOwner,
      repoName: discoverable.repoName,
    };
    const refreshed = deferred<InstalledSkill[]>();
    let installedReads = 0;
    const ports = createBrowserFeaturePorts();
    ports.skills.getInstalled = vi.fn(() => {
      installedReads += 1;
      return installedReads === 1 ? Promise.resolve([]) : refreshed.promise;
    });
    ports.skills.searchSkillHub = async () => ({
      query: "",
      skills: [discoverable],
      totalCount: 1,
    });
    ports.skills.installSkillHub = vi.fn(async () => [installed]);

    renderFeature(<SkillsPage />, ports);
    await screen.findByText("还没有安装 Skill");
    await user.click(screen.getByRole("tab", { name: "发现" }));
    const install = await screen.findByRole("button", {
      name: "安装",
    });

    await user.click(install);
    const picker = await screen.findByRole("dialog", {
      name: "安装 Review Skill",
    });
    await confirmDirectInstall(user, picker, "~/.claude/skills/review-skill");
    await waitFor(() => expect(install).toBeDisabled());
    fireEvent.click(install);
    expect(ports.skills.installSkillHub).toHaveBeenCalledTimes(1);

    refreshed.resolve([installed]);
    expect(
      await screen.findByRole("button", { name: "已安装" }),
    ).toBeDisabled();
    expect(ports.skills.getInstalled).toHaveBeenCalledTimes(2);
  });

  it("refreshes authority after a partially failed discovery installation", async () => {
    const user = userEvent.setup();
    const discoverable = marketSkill();
    const installed = {
      ...installedSkill("review-skill", "Review Skill"),
      repoOwner: discoverable.repoOwner,
      repoName: discoverable.repoName,
    };
    let backendInstalled = false;
    const getInstalled = vi.fn(async () =>
      backendInstalled ? [installed] : [],
    );
    const ports = createBrowserFeaturePorts();
    ports.skills.getInstalled = getInstalled;
    ports.skills.searchSkillHub = async () => ({
      query: "",
      skills: [discoverable],
      totalCount: 1,
    });
    ports.skills.installSkillHub = vi.fn(async () => {
      backendInstalled = true;
      throw new Error("partial install");
    });

    renderFeature(<SkillsPage />, ports);
    await screen.findByText("还没有安装 Skill");
    await user.click(screen.getByRole("tab", { name: "发现" }));
    await user.click(await screen.findByRole("button", { name: "安装" }));
    await confirmDirectInstall(
      user,
      await screen.findByRole("dialog", { name: "安装 Review Skill" }),
      "~/.claude/skills/review-skill",
    );

    expect(await screen.findByText("请稍后重试。")).toBeVisible();
    expect(screen.queryByText("partial install")).not.toBeInTheDocument();
    expect(
      await screen.findByRole("button", { name: "已安装" }),
    ).toBeDisabled();
    expect(getInstalled).toHaveBeenCalledTimes(2);
  });

  it("renders Skill discovery as a marketplace card grid without select switchers", async () => {
    const user = userEvent.setup();
    const discoverable = marketSkill();
    const ports = createBrowserFeaturePorts();
    const openExternal = vi.fn(async () => undefined);
    const installSkillHub = vi.fn(async () => []);
    ports.settings.openExternal = openExternal;
    ports.skills.installSkillHub = installSkillHub;
    ports.skills.searchSkillHub = async () => ({
      query: "",
      skills: [discoverable],
      totalCount: 1,
    });

    renderFeature(<SkillsPage />, ports);
    await screen.findByText("还没有安装 Skill");
    await user.click(screen.getByRole("tab", { name: "发现" }));

    expect(
      screen.queryByRole("combobox", { name: "安装目标" }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("tablist", { name: "安装目标" }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "管理仓库" }),
    ).not.toBeInTheDocument();
    expect(screen.queryByText(/将安装到 /)).not.toBeInTheDocument();
    expect(
      screen.getByRole("searchbox", { name: "搜索 Skill 市场" }),
    ).toBeVisible();
    expect(
      screen.queryByRole("tab", { name: "Skill 市场" }),
    ).not.toBeInTheDocument();
    expect(screen.queryByRole("tab", { name: "仓库" })).not.toBeInTheDocument();
    expect(
      screen.queryByText(/Skill 市场 · \d+ \/ \d+/),
    ).not.toBeInTheDocument();
    expect(screen.getByRole("tablist", { name: "分类筛选" })).toBeVisible();
    expect(
      within(screen.getByRole("tablist", { name: "分类筛选" })).getByRole(
        "tab",
        { name: "全部", selected: true },
      ),
    ).toBeVisible();
    expect(screen.getByRole("tab", { name: "办公效率" })).toBeVisible();
    expect(screen.getByRole("tab", { name: "开发编程" })).toBeVisible();
    expect(screen.getByRole("tab", { name: "IT 运维与安全" })).toBeVisible();
    const card = await screen.findByRole("heading", { name: "Review Skill" });
    const article = card.closest("article");
    expect(article).not.toBeNull();
    expect(
      within(article as HTMLElement).getByText("Review changes"),
    ).toBeVisible();
    expect(
      within(article as HTMLElement).queryByText("acme/skills"),
    ).not.toBeInTheDocument();
    await user.click(
      within(article as HTMLElement).getByRole("button", { name: "主页" }),
    );
    expect(openExternal).toHaveBeenCalledWith(discoverable.homepageUrl);
    await user.click(await screen.findByRole("button", { name: "安装" }));
    const picker = await screen.findByRole("dialog", {
      name: "安装 Review Skill",
    });
    expect(
      within(picker)
        .getAllByRole("checkbox")
        .map((option) => option.getAttribute("aria-label")),
    ).toEqual(SKILL_TARGETS.map((app) => app.label));
    expect(
      within(picker).getByRole("checkbox", {
        name: "Claude Code",
      }),
    ).toBeChecked();
    expect(
      picker.querySelectorAll("img.fy-feature-assignment-icon"),
    ).toHaveLength(SKILL_TARGETS.length);
    await user.click(
      within(picker).getByRole("checkbox", { name: "Claude Code" }),
    );
    await user.click(
      within(picker).getByRole("checkbox", { name: "WorkBuddy" }),
    );
    await confirmDirectInstall(
      user,
      picker,
      "~/.workbuddy/skills/review-skill",
    );
    await waitFor(() =>
      expect(installSkillHub).toHaveBeenCalledWith("review-skill", "workbuddy"),
    );
  });

  it("opens the full discovery description in a details dialog", async () => {
    const user = userEvent.setup();
    const longDescription =
      "Review changes across a long skill summary that must not stretch the discovery card. ".repeat(
        8,
      );
    const ports = createBrowserFeaturePorts();
    ports.skills.searchSkillHub = async () => ({
      query: "",
      skills: [{ ...marketSkill(), description: longDescription }],
      totalCount: 1,
    });

    renderFeature(<SkillsPage />, ports);
    await screen.findByText("还没有安装 Skill");
    await user.click(screen.getByRole("tab", { name: "发现" }));
    const card = (
      await screen.findByRole("heading", { name: "Review Skill" })
    ).closest("article");
    expect(card).not.toBeNull();
    expect(
      within(card as HTMLElement).getByRole("button", { name: "详情" }),
    ).toBeVisible();
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    await user.click(
      within(card as HTMLElement).getByRole("button", { name: "详情" }),
    );
    const dialog = await screen.findByRole("dialog", { name: "Review Skill" });
    expect(dialog).toHaveTextContent(longDescription.trim());
    expect(dialog).toHaveTextContent("Skill 市场");
    expect(dialog).toHaveTextContent("review-skill");
    await user.click(within(dialog).getByRole("button", { name: "关闭" }));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it("renders Skill 市场 results with Chinese copy, author, and homepage", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    const openExternal = vi.fn(async () => undefined);
    const installSkillHub = vi.fn(async () => []);
    ports.settings.openExternal = openExternal;
    ports.skills.installSkillHub = installSkillHub;
    ports.skills.searchSkillHub = async () => ({
      query: "",
      totalCount: 48,
      skills: [
        {
          key: "skillhub:tencent-docs",
          slug: "tencent-docs",
          name: "腾讯文档",
          description: "腾讯文档在线云文档平台",
          directory: "tencent-docs",
          repoOwner: "skillhub.cn",
          repoName: "tencent-docs",
          repoBranch: "1.0.41",
          version: "1.0.41",
          ownerName: "tencent-adm",
          installs: 8107,
          homepageUrl: "https://skillhub.cn/skills/tencent-docs",
          readmeUrl: "https://skillhub.cn/skills/tencent-docs",
          category: "office-efficiency",
        },
      ],
    });

    renderFeature(<SkillsPage />, ports);
    await screen.findByText("还没有安装 Skill");
    await user.click(screen.getByRole("tab", { name: "发现" }));

    expect(
      screen.getByRole("searchbox", { name: "搜索 Skill 市场" }),
    ).toBeVisible();
    expect(
      screen.queryByRole("tab", { name: "Skill 市场" }),
    ).not.toBeInTheDocument();
    expect(screen.queryByRole("tab", { name: "仓库" })).not.toBeInTheDocument();
    expect(
      screen.queryByText(/Skill 市场 · \d+ \/ \d+/),
    ).not.toBeInTheDocument();
    const card = await screen.findByRole("heading", { name: "腾讯文档" });
    const article = card.closest("article");
    expect(article).not.toBeNull();
    expect(
      within(article as HTMLElement).getByText("腾讯文档在线云文档平台"),
    ).toBeVisible();
    expect(
      within(article as HTMLElement).queryByText(/来自 /),
    ).not.toBeInTheDocument();
    expect(
      within(article as HTMLElement).getByText(
        "办公效率 · v1.0.41 · tencent-adm",
      ),
    ).toBeVisible();
    expect(screen.queryByText(/将安装到 /)).not.toBeInTheDocument();
    expect(
      screen.queryByRole("heading", { name: /skillhub\.cn/ }),
    ).not.toBeInTheDocument();
    await user.click(
      within(article as HTMLElement).getByRole("button", { name: "主页" }),
    );
    expect(openExternal).toHaveBeenCalledWith(
      "https://skillhub.cn/skills/tencent-docs",
    );
    await user.click(
      within(article as HTMLElement).getByRole("button", { name: "详情" }),
    );
    const dialog = await screen.findByRole("dialog", { name: "腾讯文档" });
    expect(dialog).toHaveTextContent("Skill 市场");
    expect(dialog).toHaveTextContent("办公效率");
    expect(dialog).toHaveTextContent("tencent-docs");
    expect(dialog).toHaveTextContent("tencent-adm");
    await user.click(within(dialog).getByRole("button", { name: "关闭" }));
    await user.click(
      within(article as HTMLElement).getByRole("button", { name: "安装" }),
    );
    await confirmDirectInstall(
      user,
      await screen.findByRole("dialog", { name: "安装 腾讯文档" }),
      "~/.claude/skills/tencent-docs",
    );
    await waitFor(() =>
      expect(installSkillHub).toHaveBeenCalledWith("tencent-docs", "claude"),
    );
  });

  it("blocks discovery installation when installed authority is unavailable", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.skills.getInstalled = vi.fn(async () => {
      throw new Error("installed authority unavailable");
    });
    ports.skills.searchSkillHub = async () => ({
      query: "",
      skills: [marketSkill()],
      totalCount: 1,
    });

    renderFeature(<SkillsPage />, ports);
    await user.click(screen.getByRole("tab", { name: "发现" }));

    expect(
      await screen.findByText("无法加载已安装 Skills", undefined, {
        timeout: 5_000,
      }),
    ).toBeVisible();
    expect(
      screen.queryByRole("button", { name: "安装" }),
    ).not.toBeInTheDocument();
  });

  it("paginates Skill 市场 discovery with page size 21", async () => {
    const user = userEvent.setup();
    const all = Array.from({ length: 60 }, (_, index) =>
      marketSkill({
        key: `skillhub:skill-${index}`,
        slug: `skill-${index}`,
        name: `Paged Skill ${index + 1}`,
        directory: `skill-${index}`,
        repoName: `skill-${index}`,
        homepageUrl: `https://skillhub.cn/skills/skill-${index}`,
        readmeUrl: `https://skillhub.cn/skills/skill-${index}`,
      }),
    );
    const searchSkillHub = vi.fn(
      async (_query: string, limit: number, offset: number) => ({
        query: _query,
        skills: all.slice(offset, offset + limit),
        totalCount: all.length,
      }),
    );
    const ports = createBrowserFeaturePorts();
    ports.skills.searchSkillHub = searchSkillHub;

    renderFeature(<SkillsPage />, ports);
    await screen.findByText("还没有安装 Skill");
    await user.click(screen.getByRole("tab", { name: "发现" }));
    expect(
      await screen.findByRole("heading", { name: "Paged Skill 1" }),
    ).toBeVisible();
    expect(
      screen.queryByRole("heading", { name: "Paged Skill 22" }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByText(/Skill 市场 · \d+ \/ \d+/),
    ).not.toBeInTheDocument();

    const pagination = screen.getByRole("navigation", {
      name: "Skill 市场分页",
    });
    await user.click(within(pagination).getByRole("button", { name: "3" }));

    expect(
      await screen.findByRole("heading", { name: "Paged Skill 43" }),
    ).toBeVisible();
    expect(
      await screen.findByRole("heading", { name: "Paged Skill 51" }),
    ).toBeVisible();
    await waitFor(() =>
      expect(searchSkillHub).toHaveBeenCalledWith("", 21, 42, ""),
    );
  });

  it("filters Skill 市场 discovery by official category", async () => {
    const user = userEvent.setup();
    const searchSkillHub = vi.fn(
      async (
        _query: string,
        _limit: number,
        _offset: number,
        category = "",
      ) => ({
        query: _query,
        skills: [
          marketSkill({
            name:
              category === "office-efficiency" ? "办公 Skill" : "全部 Skill",
            category: category || undefined,
          }),
        ],
        totalCount: 1,
      }),
    );
    const ports = createBrowserFeaturePorts();
    ports.skills.searchSkillHub = searchSkillHub;

    renderFeature(<SkillsPage />, ports);
    await screen.findByText("还没有安装 Skill");
    await user.click(screen.getByRole("tab", { name: "发现" }));
    expect(
      await screen.findByRole("heading", { name: "全部 Skill" }),
    ).toBeVisible();
    await waitFor(() =>
      expect(searchSkillHub).toHaveBeenCalledWith("", 21, 0, ""),
    );

    await user.click(screen.getByRole("tab", { name: "办公效率" }));
    expect(
      await screen.findByRole("heading", { name: "办公 Skill" }),
    ).toBeVisible();
    await waitFor(() =>
      expect(searchSkillHub).toHaveBeenCalledWith(
        "",
        21,
        0,
        "office-efficiency",
      ),
    );
    expect(
      screen.queryByRole("tab", { name: "Skill 市场" }),
    ).not.toBeInTheDocument();
    expect(screen.queryByRole("tab", { name: "仓库" })).not.toBeInTheDocument();
  });

  it("resets Skill 市场 discovery to page 1 when search changes", async () => {
    const user = userEvent.setup();
    const all = Array.from({ length: 22 }, (_, index) =>
      marketSkill({
        key: `skillhub:skill-${index}`,
        slug: `skill-${index}`,
        name: `Paged Skill ${index + 1}`,
        directory: `skill-${index}`,
        repoName: `skill-${index}`,
      }),
    );
    const searchSkillHub = vi.fn(
      async (query: string, limit: number, offset: number) => ({
        query,
        skills: all.slice(offset, offset + limit),
        totalCount: all.length,
      }),
    );
    const ports = createBrowserFeaturePorts();
    ports.skills.searchSkillHub = searchSkillHub;

    renderFeature(<SkillsPage />, ports);
    await screen.findByText("还没有安装 Skill");
    await user.click(screen.getByRole("tab", { name: "发现" }));
    await screen.findByRole("heading", { name: "Paged Skill 1" });
    await user.click(
      within(
        screen.getByRole("navigation", { name: "Skill 市场分页" }),
      ).getByRole("button", { name: "2" }),
    );
    await screen.findByRole("heading", { name: "Paged Skill 22" });

    await user.type(
      screen.getByRole("searchbox", { name: "搜索 Skill 市场" }),
      "paged",
    );

    await waitFor(
      () => expect(searchSkillHub).toHaveBeenCalledWith("paged", 21, 0, ""),
      { timeout: 2_000 },
    );
  });

  it("treats a cancelled ZIP picker as a no-op", async () => {
    const user = userEvent.setup();
    const getInstalled = vi.fn(async () => []);
    const ports = createBrowserFeaturePorts();
    ports.skills.getInstalled = getInstalled;
    ports.skills.pickZip = vi.fn(async () => null);
    ports.skills.installFromZip = vi.fn(async () => []);

    renderFeature(<SkillsPage />, ports);
    await screen.findByText("还没有安装 Skill");
    await user.click(screen.getByRole("button", { name: "从 ZIP 安装" }));

    await waitFor(() => expect(ports.skills.pickZip).toHaveBeenCalledTimes(1));
    expect(ports.skills.installFromZip).not.toHaveBeenCalled();
    expect(getInstalled).toHaveBeenCalledTimes(1);
    expect(screen.queryByText("ZIP 安装完成")).not.toBeInTheDocument();
  });

  it("picks multiple ZIP install targets in one step with AssignmentPanel before installing", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.skills.pickZip = vi.fn(async () => "C:/skills/review.zip");
    const created = installedSkill("zip-skill", "Zip Skill", {
      contentHash: "hash",
      sourceRevision: "a".repeat(64),
    });
    created.apps = createAssignments(["workbuddy"]);
    const installFromZip = vi.fn(async () => [created]);
    const toggleApp = vi.fn(async () => true);
    ports.skills.getInstalled = vi.fn(async () =>
      installFromZip.mock.calls.length
        ? [{ ...structuredClone(created), sourceRevision: "a".repeat(64) }]
        : [],
    );
    const assign = vi.fn<FeaturePorts["changeSnapshots"]["assign"]>(
      async (_, args) => {
        created.apps.claude = true;
        return confirmedAssignReceipt(args);
      },
    );
    ports.changeSnapshots.assign = assign;
    ports.skills.installFromZip = installFromZip;
    ports.skills.toggleApp = toggleApp;

    renderFeature(<SkillsPage />, ports);
    await screen.findByText("还没有安装 Skill");
    await user.click(screen.getByRole("button", { name: "从 ZIP 安装" }));

    const picker = await screen.findByRole("dialog", { name: "从 ZIP 安装" });
    expect(
      within(picker).getByRole("group", { name: "安装目标" }),
    ).toBeVisible();
    expect(
      within(picker)
        .getAllByRole("checkbox")
        .map((option) => option.getAttribute("aria-label")),
    ).toEqual(SKILL_TARGETS.map((app) => app.label));
    await user.click(
      within(picker).getByRole("checkbox", { name: "WorkBuddy" }),
    );
    expect(
      within(picker).queryByRole("button", { name: "下一步" }),
    ).not.toBeInTheDocument();
    await user.click(within(picker).getByText("查看写入路径（2 个软件）"));
    expect(installFromZip).not.toHaveBeenCalled();
    expect(picker).toHaveTextContent("~/.workbuddy/skills");
    expect(picker).toHaveTextContent("~/.claude/skills");
    expect(picker).toHaveTextContent("具体文件夹名由 ZIP 内的 Skill 决定。");
    mockReadiness(ports, {
      workbuddy: "installed",
      "claude-code": "installed",
    });
    await user.click(within(picker).getByRole("button", { name: "安装" }));
    await waitFor(() =>
      expect(installFromZip).toHaveBeenCalledWith(
        "C:/skills/review.zip",
        "workbuddy",
      ),
    );
    await waitFor(() =>
      expect(assign).toHaveBeenCalledWith(
        "skill.bulk",
        expect.objectContaining({
          ids: ["zip-skill"],
          target: "claude",
          enabled: true,
          operationId: expect.any(String),
          expectedVersions: { "zip-skill": "a".repeat(64) },
        }),
      ),
    );
    expect(toggleApp).not.toHaveBeenCalled();
  });

  it("picks a backup restore target with AssignmentPanel", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.skills.getBackups = async () => [
      {
        backupId: "backup-a",
        backupPath: "C:/backups/backup-a",
        createdAt: 1,
        skill: installedSkill("review-skill", "Review Skill"),
      },
    ];
    const restoreBackup = vi.fn(async () =>
      installedSkill("review-skill", "Review Skill"),
    );
    ports.skills.restoreBackup = restoreBackup;

    renderFeature(<SkillsPage />, ports);
    await screen.findByText("还没有安装 Skill");
    await user.click(screen.getByRole("button", { name: "更多" }));
    await user.click(screen.getByRole("button", { name: "备份恢复" }));

    const dialog = await screen.findByRole("dialog", { name: "备份恢复" });
    expect(
      within(dialog).getByRole("radiogroup", { name: "恢复目标" }),
    ).toBeVisible();
    expect(
      within(dialog)
        .getAllByRole("radio")
        .map((option) => option.textContent?.replace(/\s+/g, " ").trim()),
    ).toEqual(SKILL_TARGETS.map((app) => app.label));
    await user.click(
      within(dialog).getByRole("radio", { name: "QoderWork CN" }),
    );
    await user.click(within(dialog).getByRole("button", { name: "恢复" }));
    await waitFor(() =>
      expect(restoreBackup).toHaveBeenCalledWith("backup-a", "qoderwork"),
    );
  });

  it("does not overwrite a conflicted unmanaged extra target during multi-target Skill install (P1-3)", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    const created = installedSkill("zip-review", "Zip Review", {
      directory: "review-skill",
    });
    let managed = false;
    ports.skills.pickZip = vi.fn(async () => "C:/skills/review.zip");
    ports.skills.scanUnmanaged = vi.fn(async () =>
      managed
        ? []
        : [
            {
              directory: "review-skill",
              name: "Modified OpenCode Copy",
              foundIn: ["opencode"],
              path: "~/.config/opencode/skills/review-skill",
            },
          ],
    );
    ports.skills.installFromZip = vi.fn(async () => {
      managed = true;
      return [created];
    });
    const toggleApp = vi.fn(async () => true);
    ports.skills.toggleApp = toggleApp;

    renderFeature(<SkillsPage />, ports);
    await screen.findByText("还没有安装 Skill");
    await user.click(screen.getByRole("button", { name: "从 ZIP 安装" }));
    const picker = await screen.findByRole("dialog", { name: "从 ZIP 安装" });
    // Default is Claude Code; add OpenCode (comes after Claude Code in SKILL_TARGETS)
    await user.click(
      within(picker).getByRole("checkbox", { name: "OpenCode" }),
    );
    await user.click(within(picker).getByRole("button", { name: "安装" }));

    await waitFor(() =>
      expect(ports.skills.installFromZip).toHaveBeenCalledWith(
        "C:/skills/review.zip",
        "claude",
      ),
    );
    expect(toggleApp).not.toHaveBeenCalledWith("zip-review", "opencode", true);
    expect(
      await screen.findByText(/存在同名本地目录已跳过（未覆盖）：OpenCode/),
    ).toBeVisible();
  });

  it.each(["other-author", "skillhub.cn"])(
    "does not use a list entry from %s instead of a missing SkillHub install receipt (P1-4)",
    async (owner) => {
      const user = userEvent.setup();
      const ports = createBrowserFeaturePorts();
      const otherAuthorsSkill = installedSkill(
        "other-owner/shared-name/shared-name",
        "Other Author Skill",
        {
          directory: "shared-name",
          repoOwner: "other-author",
          contentHash: "hash",
          sourceRevision: "a".repeat(64),
          apps: createAssignments(["claude"]),
          repoName: "shared-name",
        },
      );
      ports.skills.getInstalled = vi.fn(async () => [otherAuthorsSkill]);
      ports.skills.installSkillHub = vi.fn(async () => {
        if (owner === "skillhub.cn")
          ports.skills.getInstalled = vi.fn(async () => [
            {
              ...otherAuthorsSkill,
              id: "skillhub:shared-name",
              repoOwner: owner,
              name: "Official Shared Skill",
            },
          ]);
        return [];
      });
      const assign = vi.fn<typeof ports.changeSnapshots.assign>();
      ports.changeSnapshots.assign = assign;
      const toggleApp = vi.fn(async () => true);
      ports.skills.toggleApp = toggleApp;
      ports.skills.searchSkillHub = async () => ({
        query: "",
        totalCount: 1,
        skills: [
          {
            ...marketSkill(),
            key: "skillhub:shared-name",
            slug: "shared-name",
            name: "Official Shared Skill",
            directory: "shared-name",
            repoOwner: "skillhub.cn",
            repoName: "shared-name",
          },
        ],
      });

      renderFeature(<SkillsPage />, ports);
      await screen.findByRole("heading", { name: "Other Author Skill" });
      await user.click(screen.getByRole("tab", { name: "发现" }));
      await user.click(await screen.findByRole("button", { name: "安装" }));
      const picker = await screen.findByRole("dialog", {
        name: "安装 Official Shared Skill",
      });
      await user.click(
        within(picker).getByRole("checkbox", { name: "OpenCode" }),
      );
      mockReadiness(ports, {
        "claude-code": "installed",
        opencode: "installed",
      });
      await user.click(within(picker).getByRole("button", { name: "安装" }));

      await waitFor(() =>
        expect(ports.skills.installSkillHub).toHaveBeenCalledWith(
          "shared-name",
          "claude",
        ),
      );
      expect(toggleApp).not.toHaveBeenCalled();
      expect(assign).not.toHaveBeenCalled();
      expect(
        await screen.findByText(/首目标已存在同名目录或未返回新安装的 Skill/),
      ).toBeVisible();
    },
  );

  it("reports skipped ZIP installs honestly instead of claiming success (P2-5)", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    ports.skills.pickZip = vi.fn(async () => "C:/skills/already-installed.zip");
    ports.skills.installFromZip = vi.fn(async () => []);

    renderFeature(<SkillsPage />, ports);
    await screen.findByText("还没有安装 Skill");
    await user.click(screen.getByRole("button", { name: "从 ZIP 安装" }));
    const picker = await screen.findByRole("dialog", { name: "从 ZIP 安装" });
    await user.click(within(picker).getByRole("button", { name: "安装" }));

    expect(
      await screen.findByText("ZIP 中的 Skill已存在，已跳过重复安装"),
    ).toBeVisible();
    expect(screen.queryByText("ZIP 安装完成")).not.toBeInTheDocument();
  });

  it("reports MCP install notice based on readback and readiness without claiming unconfigured Grok Build wrote files (P2-6)", async () => {
    const user = userEvent.setup();
    const store: Record<string, McpServer> = {};
    const create = vi.fn(async (server: McpServer) => {
      store[server.id] = structuredClone(server);
    });
    const upsert = vi.fn(async () => undefined);
    const ports = createBrowserFeaturePorts();
    ports.mcp.getAll = vi.fn(async () => structuredClone(store));
    ports.mcp.create = create;
    ports.mcp.upsert = upsert;
    mockReadiness(ports, { "claude-code": "installed" });

    renderFeature(<McpPage />, ports);
    await screen.findByText("还没有 MCP 服务");
    await user.click(screen.getByRole("tab", { name: "发现" }));
    const card = screen
      .getByRole("heading", { name: "Time" })
      .closest("article");
    await user.click(
      within(card as HTMLElement).getByRole("button", { name: "安装" }),
    );
    const picker = await screen.findByRole("dialog", { name: "安装 Time" });
    await user.click(
      within(picker).getByRole("checkbox", { name: "Grok Build" }),
    );
    await user.click(within(picker).getByRole("button", { name: "安装" }));

    await waitFor(() => expect(create).toHaveBeenCalledTimes(1));
    expect(upsert).not.toHaveBeenCalled();
    expect(await screen.findByText("MCP 已保存到 Claude Code")).toBeVisible();
    expect(
      await screen.findByText(/Grok Build 无法确认本地安装或外部配置/),
    ).toBeVisible();
    expect(
      screen.queryByText(/MCP 已安装到 .*Grok Build/),
    ).not.toBeInTheDocument();
  });
});
