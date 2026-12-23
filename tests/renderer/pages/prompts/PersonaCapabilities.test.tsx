import {
  cleanup,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { usePersonaCapabilities } from "@/pages/prompts/PersonaCapabilities";
import type { CatalogEntry } from "@/pages/prompts/persona-catalog";
import {
  resetBulkAssignmentPendingLocks,
  type BatchAssignmentMutationArgs,
  type BatchAssignmentMutationResponse,
} from "@/shared/features/bulk-assignment";
import { resetUndoToastStore } from "@/shared/features/change-snapshots-ui/undoToastStore";
import type { PendingAssignment } from "@/shared/features/change-snapshots";
import { FeatureProvider } from "@/shared/features/provider";
import {
  createAssignments,
  createMcpAssignments,
  SKILLHUB_MARKET_OWNER,
  type AgentCatalogId,
  type InstalledSkill,
  type McpServer,
} from "@/shared/features/types";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { mockReadiness, readinessFixture } from "../mcp/assignmentReadiness";

afterEach(() => {
  cleanup();
  resetUndoToastStore();
  resetBulkAssignmentPendingLocks();
});

function makeSkill(
  id: string,
  name: string,
  overrides: Partial<InstalledSkill> = {},
): InstalledSkill {
  return {
    id,
    name,
    directory: id,
    description: `${name} 的简介`,
    contentHash: `hash-${id}`,
    sourceRevision: "a".repeat(64),
    apps: createAssignments([]),
    installedAt: 1_700_000_000,
    updatedAt: 1_700_000_100,
    readOnly: false,
    readOnlyTargets: [],
    ...overrides,
  };
}

function makeServer(
  id: string,
  name: string,
  overrides: Partial<McpServer> = {},
): McpServer {
  return {
    id,
    name,
    description: `${name} 的工具简介`,
    server: {
      type: "stdio",
      command: "npx",
    },
    apps: createMcpAssignments([]),
    ...overrides,
  };
}

function CapabilityHarness({
  initialEnabled = true,
  defaultExpandedIds = [],
}: {
  initialEnabled?: boolean;
  defaultExpandedIds?: string[];
}) {
  const [enabled, setEnabled] = useState(initialEnabled);
  const [expanded, setExpanded] = useState<Record<string, boolean>>(() =>
    Object.fromEntries(defaultExpandedIds.map((id) => [id, true])),
  );
  const source = usePersonaCapabilities(enabled);

  return (
    <div>
      <div data-testid="source-meta">
        <span data-testid="source-loading">{String(source.loading)}</span>
        <span data-testid="source-count">{source.entries.length}</span>
        {source.error && <div data-testid="source-error">{source.error}</div>}
        <button type="button" onClick={() => setEnabled((v) => !v)}>
          切换启用
        </button>
        <button type="button" onClick={source.refresh}>
          全部刷新
        </button>
      </div>

      <ul data-testid="catalog-list">
        {source.entries.map((entry: CatalogEntry) => (
          <li
            key={entry.id}
            data-testid={`entry-${entry.id}`}
            data-kind={entry.kind}
            data-scope={entry.scope}
            data-usage={entry.usage}
            data-state={entry.state}
            data-targets={entry.targets.join(",")}
            data-selectable={String(entry.selectable)}
            data-condition={entry.condition ?? ""}
          >
            <div className="row-head">
              <button
                type="button"
                aria-expanded={Boolean(expanded[entry.id])}
                onClick={() =>
                  setExpanded((curr) => ({
                    ...curr,
                    [entry.id]: !curr[entry.id],
                  }))
                }
              >
                {entry.title}
              </button>
              <span data-testid={`source-${entry.id}`}>{entry.source}</span>
              <span data-testid={`body-${entry.id}`}>{entry.body}</span>
              <div data-testid={`actions-${entry.id}`}>{entry.actions}</div>
            </div>
            {expanded[entry.id] && (
              <div data-testid={`detail-${entry.id}`}>{entry.detail}</div>
            )}
          </li>
        ))}
      </ul>

      {source.overlay}
    </div>
  );
}

describe("usePersonaCapabilities unified skills and tools catalog", () => {
  it("stays idle when disabled and loads unified skill: and tool: entries when enabled", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { codex: "installed", "claude-code": "installed" });
    const getSkills = vi.fn(async () => [
      makeSkill("alpha-skill", "Alpha 技能", {
        repoOwner: SKILLHUB_MARKET_OWNER,
        repoName: "alpha",
        apps: {
          ...createAssignments(["codex"]),
          openclaw: true,
          "claude-desktop": true,
        },
      }),
      makeSkill("unassigned-skill", "未分配技能", {
        repoOwner: "octocat",
        repoName: "my-skill",
        description: undefined,
        apps: createAssignments([]),
        preconfiguredTargets: ["opencode"],
      }),
    ]);
    const getMcp = vi.fn(async () => ({
      "docs-mcp": makeServer("docs-mcp", "文档检索服务", {
        sources: ["codex", "claude"],
        apps: {
          ...createMcpAssignments(["claude"]),
          gemini: true,
          hermes: true,
        } as McpServer["apps"],
      }),
      "idle-mcp": makeServer("idle-mcp", "未启用工具", {
        description: undefined,
        source: "catalog-publisher-that-must-not-fake-origin",
        apps: createMcpAssignments([]),
        preconfiguredTargets: ["workbuddy"],
      }),
    }));
    const pendingAssignments = vi.fn(async () => []);

    ports.skills.getInstalled = getSkills;
    ports.mcp.getAll = getMcp;
    ports.changeSnapshots.pendingAssignments = pendingAssignments;

    render(
      <FeatureProvider ports={ports}>
        <CapabilityHarness initialEnabled={false} />
      </FeatureProvider>,
    );

    expect(screen.getByTestId("source-loading")).toHaveTextContent("false");
    expect(screen.getByTestId("source-count")).toHaveTextContent("0");
    expect(getSkills).not.toHaveBeenCalled();
    expect(getMcp).not.toHaveBeenCalled();
    expect(ports.agentInstallReadiness.get).not.toHaveBeenCalled();
    expect(pendingAssignments).not.toHaveBeenCalled();

    await user.click(screen.getByRole("button", { name: "切换启用" }));

    await waitFor(() => {
      expect(screen.getByTestId("source-count")).toHaveTextContent("4");
    });

    const alphaRow = screen.getByTestId("entry-skill:alpha-skill");
    expect(alphaRow).toHaveAttribute("data-kind", "skill");
    expect(alphaRow).toHaveAttribute("data-scope", "shared");
    expect(alphaRow).toHaveAttribute("data-usage", "conditional");
    expect(alphaRow).toHaveAttribute("data-condition", "");
    expect(alphaRow).toHaveAttribute("data-state", "assigned");
    // Must not fabricate support for openclaw or claude-desktop
    expect(alphaRow).toHaveAttribute("data-targets", "codex");
    expect(alphaRow).toHaveAttribute("data-selectable", "false");
    expect(screen.getByTestId("source-skill:alpha-skill")).toHaveTextContent(
      "SkillHub",
    );

    // Preconfigured-only skill is NOT active/assigned; must not claim success
    const unassignedSkillRow = screen.getByTestId(
      "entry-skill:unassigned-skill",
    );
    expect(unassignedSkillRow).toHaveAttribute("data-state", "kept");
    expect(unassignedSkillRow).toHaveAttribute("data-targets", "");
    expect(
      screen.getByTestId("source-skill:unassigned-skill"),
    ).toHaveTextContent("GitHub 仓库");
    expect(screen.getByTestId("body-skill:unassigned-skill")).toHaveTextContent(
      "GitHub 仓库 octocat/my-skill",
    );

    const docsToolRow = screen.getByTestId("entry-tool:docs-mcp");
    expect(docsToolRow).toHaveAttribute("data-kind", "tool");
    expect(docsToolRow).toHaveAttribute("data-scope", "shared");
    expect(docsToolRow).toHaveAttribute("data-usage", "conditional");
    expect(docsToolRow).toHaveAttribute("data-state", "assigned");
    // Must exclude compatibility-only gemini/hermes targets from supported targets
    expect(docsToolRow).toHaveAttribute("data-targets", "claude");
    expect(screen.getByTestId("source-tool:docs-mcp")).toHaveTextContent(
      "Codex、Claude Code",
    );

    const idleToolRow = screen.getByTestId("entry-tool:idle-mcp");
    expect(idleToolRow).toHaveAttribute("data-state", "kept");
    expect(idleToolRow).toHaveAttribute("data-targets", "");
    expect(screen.getByTestId("source-tool:idle-mcp")).toHaveTextContent(
      "未记录导入来源",
    );

    // Row actions must be Button components (data-pressable="true")
    const actionButtons = within(
      screen.getByTestId("actions-tool:idle-mcp"),
    ).getAllByRole("button");
    expect(actionButtons.length).toBeGreaterThanOrEqual(2);
    for (const btn of actionButtons) {
      expect(btn).toHaveAttribute("data-pressable", "true");
    }

    // Expand unassigned entries and verify honest non-enabled status copy
    await user.click(screen.getByRole("button", { name: "未启用工具" }));
    const idleDetail = screen.getByTestId("detail-tool:idle-mcp");
    expect(within(idleDetail).getByText("未启用")).toBeVisible();
    expect(
      within(idleDetail).getByText(/尚未在已安装软件中启用/),
    ).toBeVisible();
  });

  it("never exposes secrets, environment variables, or configuration parameters", async () => {
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { codex: "installed" });

    ports.skills.getInstalled = vi.fn(async () => [
      makeSkill("sec-skill", "安全技能", {
        path: "/Users/alice/private-skill-folder/sec-skill",
        readmeUrl:
          "https://example.com/readme.md?access_token=skill_url_secret_999",
      }),
    ]);

    ports.mcp.getAll = vi.fn(async () => ({
      "secret-mcp": makeServer("secret-mcp", "内部数据网关", {
        description: undefined,
        tags: ["内部检索"],
        homepage: "https://internal.example.com?api_key=homepage_secret_111",
        docs: "https://docs.example.com/guide#token=docs_fragment_secret_222",
        server: {
          type: "stdio",
          command: "/opt/private/mcp-runner",
          args: [
            "--workspace=/Users/alice/company-repo",
            "--api-key",
            "sk-arg-secret-333333",
            "--mode=strict-param",
          ],
          cwd: "/Users/alice/secret-cwd",
          env: {
            OPENAI_API_KEY: "sk-env-secret-444444",
            INTERNAL_CLUSTER_ENV: "prod-cluster-alpha",
          },
          url: "https://gateway.example.com/mcp?token=url_query_secret_555&region=cn-north",
          headers: {
            Authorization: "Bearer jwt_header_secret_666",
            "X-Tenant-Param": "tenant-777",
          },
        },
      }),
    }));

    const { container } = render(
      <FeatureProvider ports={ports}>
        <CapabilityHarness
          defaultExpandedIds={["skill:sec-skill", "tool:secret-mcp"]}
        />
      </FeatureProvider>,
    );

    await waitFor(() => {
      expect(screen.getByTestId("detail-tool:secret-mcp")).toBeVisible();
      expect(screen.getByTestId("detail-skill:sec-skill")).toBeVisible();
    });

    const renderedText = container.innerHTML;
    const forbiddenLeaks = [
      "skill_url_secret_999",
      "homepage_secret_111",
      "docs_fragment_secret_222",
      "/opt/private/mcp-runner",
      "--workspace",
      "company-repo",
      "sk-arg-secret-333333",
      "--mode",
      "strict-param",
      "secret-cwd",
      "OPENAI_API_KEY",
      "sk-env-secret-444444",
      "INTERNAL_CLUSTER_ENV",
      "prod-cluster-alpha",
      "url_query_secret_555",
      "region=cn-north",
      "Authorization",
      "jwt_header_secret_666",
      "X-Tenant-Param",
      "tenant-777",
      "/Users/alice/private-skill-folder/sec-skill",
    ];

    for (const leak of forbiddenLeaks) {
      expect(renderedText).not.toContain(leak);
    }
  });

  it("executes direct assignment toggles with authoritative readback, WorkBuddy trust disclosure, and skill/tool removal", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, {
      codex: "installed",
      workbuddy: "installed",
    });

    let skillsDb: InstalledSkill[] = [
      makeSkill("writer-skill", "写作技能", {
        apps: createAssignments([]),
      }),
    ];
    let mcpDb: Record<string, McpServer> = {
      "search-mcp": makeServer("search-mcp", "搜索服务", {
        apps: createMcpAssignments([]),
      }),
    };
    const recordedOps = new Map<string, PendingAssignment>();

    ports.skills.getInstalled = vi.fn(async () =>
      skillsDb.map((item) => ({ ...item, apps: { ...item.apps } })),
    );
    ports.skills.uninstall = vi.fn(async (id: string) => {
      skillsDb = skillsDb.filter((item) => item.id !== id);
      return {};
    });
    ports.mcp.getAll = vi.fn(async () =>
      Object.fromEntries(
        Object.entries(mcpDb).map(([k, v]) => [
          k,
          { ...v, apps: { ...v.apps } },
        ]),
      ),
    );
    ports.mcp.delete = vi.fn(async (id: string) => {
      delete mcpDb[id];
      return true;
    });

    ports.changeSnapshots.assign = vi.fn(
      async (
        targetId: "skill.bulk" | "mcp.bulk" | "mcp.toggle",
        args: BatchAssignmentMutationArgs,
      ): Promise<BatchAssignmentMutationResponse> => {
        const snapshotId = "11111111-1111-4111-8111-111111111199";
        if (targetId === "skill.bulk") {
          skillsDb = skillsDb.map((skill) =>
            args.ids.includes(skill.id)
              ? {
                  ...skill,
                  apps: { ...skill.apps, [args.target]: args.enabled },
                }
              : skill,
          );
        } else {
          mcpDb = Object.fromEntries(
            Object.entries(mcpDb).map(([id, srv]) => [
              id,
              args.ids.includes(id)
                ? {
                    ...srv,
                    apps: { ...srv.apps, [args.target]: args.enabled },
                  }
                : srv,
            ]),
          );
        }
        if (args.operationId) {
          recordedOps.set(args.operationId, {
            operationId: args.operationId,
            targetId,
            preconfigureOnly: Boolean(args.preconfigureOnly),
            operations: args.ids.map((id) => ({
              id,
              target: args.target,
              enabled: args.enabled,
            })),
            state: "confirmed",
            missingCount: 0,
            changedIndices: [0],
            snapshotId,
          });
        }
        return {
          snapshotId,
          operationId: args.operationId,
        };
      },
    );
    ports.changeSnapshots.acknowledgeAssignment = vi.fn(async (opId) => {
      const rec = recordedOps.get(opId) ?? null;
      recordedOps.delete(opId);
      return rec;
    });

    render(
      <FeatureProvider ports={ports}>
        <CapabilityHarness />
      </FeatureProvider>,
    );

    await waitFor(() => {
      expect(screen.getByTestId("entry-skill:writer-skill")).toHaveAttribute(
        "data-state",
        "kept",
      );
    });

    // 1. Assign Skill directly from row action button (without expanding detail)
    await user.click(screen.getByRole("button", { name: "分配 写作技能" }));
    const assignDialog = await screen.findByRole("dialog", {
      name: "分配 写作技能",
    });
    const codexSwitch = within(assignDialog).getByRole("switch", {
      name: /Codex.*写作技能/,
    });
    expect(codexSwitch).not.toBeChecked();
    await user.click(codexSwitch);

    await waitFor(() => {
      expect(screen.getByTestId("entry-skill:writer-skill")).toHaveAttribute(
        "data-state",
        "assigned",
      );
      expect(screen.getByTestId("entry-skill:writer-skill")).toHaveAttribute(
        "data-targets",
        "codex",
      );
    });
    await user.click(
      within(assignDialog).getByRole("button", { name: "完成" }),
    );

    // 2. Toggle MCP in expanded detail for WorkBuddy -> triggers WorkBuddyTrustDialog
    await user.click(screen.getByRole("button", { name: "搜索服务" }));
    const mcpDetail = screen.getByTestId("detail-tool:search-mcp");
    const workbuddySwitch = within(mcpDetail).getByRole("switch", {
      name: /WorkBuddy.*搜索服务/,
    });
    await user.click(workbuddySwitch);

    await waitFor(() => {
      expect(screen.getByTestId("entry-tool:search-mcp")).toHaveAttribute(
        "data-state",
        "assigned",
      );
      expect(screen.getByTestId("entry-tool:search-mcp")).toHaveAttribute(
        "data-targets",
        "workbuddy",
      );
    });
    const trustDialog = await screen.findByRole("dialog", {
      name: "需要在 WorkBuddy 中信任 MCP",
    });
    await user.click(
      within(trustDialog).getByRole("button", { name: "知道了" }),
    );

    // 3. Uninstall Skill and Delete MCP from row actions
    await user.click(screen.getByRole("button", { name: "卸载 写作技能" }));
    const uninstallDialog = await screen.findByRole("dialog", {
      name: "卸载 写作技能",
    });
    await user.click(
      within(uninstallDialog).getByRole("button", { name: "确认" }),
    );
    await waitFor(() => {
      expect(
        screen.queryByTestId("entry-skill:writer-skill"),
      ).not.toBeInTheDocument();
    });

    await user.click(screen.getByRole("button", { name: "删除 搜索服务" }));
    const deleteDialog = await screen.findByRole("dialog", {
      name: "删除 搜索服务",
    });
    await user.click(
      within(deleteDialog).getByRole("button", { name: "确认" }),
    );
    await waitFor(() => {
      expect(
        screen.queryByTestId("entry-tool:search-mcp"),
      ).not.toBeInTheDocument();
    });
  });

  it("marks entries with pending verification locks as review state and reconciles from row action", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, { codex: "installed" });

    const pendingOpId = "22222222-2222-4222-8222-222222222201";
    let pendingState: PendingAssignment["state"] = "pending_verification";

    const skillsDb: InstalledSkill[] = [
      makeSkill("review-skill", "待核对技能", {
        apps: createAssignments(["codex"]),
      }),
    ];
    ports.skills.getInstalled = vi.fn(async () => skillsDb);
    ports.mcp.getAll = vi.fn(async () => ({}));

    const buildRecord = (): PendingAssignment => ({
      operationId: pendingOpId,
      targetId: "skill.bulk",
      preconfigureOnly: false,
      operations: [{ id: "review-skill", target: "codex", enabled: true }],
      state: pendingState,
      missingCount: 0,
      changedIndices: pendingState === "confirmed" ? [0] : [],
      snapshotId:
        pendingState === "confirmed"
          ? "22222222-2222-4222-8222-222222222299"
          : null,
    });

    ports.changeSnapshots.pendingAssignments = vi.fn(async (kind) =>
      kind === "skill" ? [buildRecord()] : [],
    );
    ports.changeSnapshots.acknowledgeAssignment = vi.fn(async (opId) =>
      opId === pendingOpId ? buildRecord() : null,
    );

    render(
      <FeatureProvider ports={ports}>
        <CapabilityHarness defaultExpandedIds={["skill:review-skill"]} />
      </FeatureProvider>,
    );

    await waitFor(() => {
      expect(screen.getByTestId("entry-skill:review-skill")).toHaveAttribute(
        "data-state",
        "review",
      );
    });

    expect(
      within(screen.getByTestId("detail-skill:review-skill")).getByText(
        "待核对",
      ),
    ).toBeVisible();

    // Backend operation settles -> clicking row action "刷新核对" resolves review -> assigned
    pendingState = "confirmed";
    const verifyRowBtn = within(
      screen.getByTestId("actions-skill:review-skill"),
    ).getByRole("button", { name: "刷新核对 待核对技能" });
    await user.click(verifyRowBtn);

    await waitFor(() => {
      expect(screen.getByTestId("entry-skill:review-skill")).toHaveAttribute(
        "data-state",
        "assigned",
      );
    });
  });

  it("handles partial query errors and extra-loaded readiness/update query errors with full refresh recovery", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();

    let mcpShouldFail = true;
    let readinessShouldFail = true;
    let updatesShouldFail = true;

    ports.skills.getInstalled = vi.fn(async () => [
      makeSkill("kept-skill", "常驻技能", {
        apps: createAssignments(["codex"]),
      }),
    ]);
    ports.mcp.getAll = vi.fn(async () => {
      if (mcpShouldFail) {
        throw new Error("mcp storage disconnected");
      }
      return {
        "recovered-mcp": makeServer("recovered-mcp", "恢复后的工具", {
          apps: createMcpAssignments(["codex"]),
        }),
      };
    });
    ports.agentInstallReadiness.get = vi.fn(async (agentId: AgentCatalogId) => {
      if (readinessShouldFail && agentId === "codex") {
        throw new Error("disk probe failed");
      }
      return readinessFixture(agentId, "installed");
    });
    ports.skills.checkUpdates = vi.fn(async () => {
      if (updatesShouldFail) {
        throw new Error("update check failed");
      }
      return [
        {
          id: "kept-skill",
          name: "常驻技能",
          currentHash: "hash-kept-skill",
          remoteHash: "hash-new",
        },
      ];
    });

    render(
      <FeatureProvider ports={ports}>
        <CapabilityHarness defaultExpandedIds={["skill:kept-skill"]} />
      </FeatureProvider>,
    );

    // Partial failure keeps loaded skills visible while reporting MCP + readiness errors
    await waitFor(
      () => {
        expect(
          screen.getByTestId("entry-skill:kept-skill"),
        ).toBeInTheDocument();
        const sourceError = screen.getByTestId("source-error");
        expect(sourceError).toHaveTextContent("无法加载 MCP 服务");
        expect(sourceError).toHaveTextContent("无法读取部分目标软件的安装状态");
      },
      { timeout: 2500 },
    );

    // Trigger on-demand extra updatesQuery which initially fails
    const skillDetail = screen.getByTestId("detail-skill:kept-skill");
    await user.click(
      within(skillDetail).getByRole("button", { name: "检查更新" }),
    );

    await waitFor(
      () => {
        expect(screen.getByTestId("source-error")).toHaveTextContent(
          "检查 Skill 更新失败",
        );
        expect(within(skillDetail).getByText(/检查更新失败/)).toBeVisible();
      },
      { timeout: 2500 },
    );

    // Recover all failing queries and invoke CatalogSource.refresh()
    mcpShouldFail = false;
    readinessShouldFail = false;
    updatesShouldFail = false;

    await user.click(screen.getByRole("button", { name: "全部刷新" }));

    await waitFor(() => {
      expect(
        screen.getByTestId("entry-tool:recovered-mcp"),
      ).toBeInTheDocument();
      expect(screen.queryByTestId("source-error")).not.toBeInTheDocument();
      expect(
        within(screen.getByTestId("detail-skill:kept-skill")).getByText(
          "有更新",
        ),
      ).toBeVisible();
    });

    // Cached refresh failure preserves previous entries while surfacing refresh warning
    mcpShouldFail = true;
    await user.click(screen.getByRole("button", { name: "全部刷新" }));

    await waitFor(
      () => {
        expect(
          screen.getByTestId("entry-tool:recovered-mcp"),
        ).toBeInTheDocument();
        expect(screen.getByTestId("source-error")).toHaveTextContent(
          "刷新 MCP 服务失败，当前显示上次加载的数据",
        );
      },
      { timeout: 2500 },
    );
  });
  it("supports preconfiguration for uninstalled targets and keeps delete confirmation open on MCP delete failure", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    mockReadiness(ports, {
      codex: "installed",
      opencode: "not_installed",
    });

    let skillsDb: InstalledSkill[] = [
      makeSkill("preconf-skill", "预配置技能", {
        apps: createAssignments([]),
      }),
    ];
    ports.skills.getInstalled = vi.fn(async () =>
      skillsDb.map((s) => ({
        ...s,
        apps: { ...s.apps },
        preconfiguredTargets: s.preconfiguredTargets
          ? [...s.preconfiguredTargets]
          : undefined,
      })),
    );
    ports.mcp.getAll = vi.fn(async () => ({
      "fragile-mcp": makeServer("fragile-mcp", "受限服务", {
        apps: createMcpAssignments(["codex"]),
      }),
    }));
    ports.mcp.delete = vi.fn(async () => false);

    const recordedOps = new Map<string, PendingAssignment>();
    ports.changeSnapshots.assign = vi.fn(
      async (
        targetId: "skill.bulk" | "mcp.bulk" | "mcp.toggle",
        args: BatchAssignmentMutationArgs,
      ): Promise<BatchAssignmentMutationResponse> => {
        const snapshotId = "33333333-3333-4333-8333-333333333301";
        if (targetId === "skill.bulk" && args.preconfigureOnly) {
          skillsDb = skillsDb.map((s) =>
            args.ids.includes(s.id)
              ? {
                  ...s,
                  preconfiguredTargets: args.enabled ? [args.target] : [],
                }
              : s,
          );
        }
        if (args.operationId) {
          recordedOps.set(args.operationId, {
            operationId: args.operationId,
            targetId,
            preconfigureOnly: Boolean(args.preconfigureOnly),
            operations: args.ids.map((id) => ({
              id,
              target: args.target,
              enabled: args.enabled,
            })),
            state: "confirmed",
            missingCount: 0,
            changedIndices: [0],
            snapshotId,
          });
        }
        return { snapshotId, operationId: args.operationId };
      },
    );
    ports.changeSnapshots.acknowledgeAssignment = vi.fn(async (opId) => {
      const rec = recordedOps.get(opId) ?? null;
      recordedOps.delete(opId);
      return rec;
    });

    render(
      <FeatureProvider ports={ports}>
        <CapabilityHarness defaultExpandedIds={["skill:preconf-skill"]} />
      </FeatureProvider>,
    );

    const detail = await screen.findByTestId("detail-skill:preconf-skill");
    const expandMissingBtn = await within(detail).findByRole("button", {
      name: /展开未安装软件/,
    });
    await user.click(expandMissingBtn);
    await user.click(
      within(detail).getByRole("button", {
        name: "为 OpenCode 保存预配置",
      }),
    );

    const preconfDialog = await screen.findByRole("dialog", {
      name: "为未安装软件预配置 Skill",
    });
    await user.click(
      within(preconfDialog).getByRole("checkbox", { name: "仅保存预配置" }),
    );
    await user.click(
      within(preconfDialog).getByRole("button", { name: "确认保存预配置" }),
    );

    // Preconfigured target must still keep entry state as "kept" (not "assigned" or active)
    await waitFor(() => {
      expect(screen.getByTestId("entry-skill:preconf-skill")).toHaveAttribute(
        "data-state",
        "kept",
      );
      expect(screen.getByTestId("entry-skill:preconf-skill")).toHaveAttribute(
        "data-targets",
        "",
      );
      expect(within(detail).getByText("已保存预配置（未安装）")).toBeVisible();
      expect(
        within(detail).getByText("未启用（已保存预配置：OpenCode）"),
      ).toBeVisible();
    });

    // MCP delete failure keeps dialog open with honest warning
    await user.click(screen.getByRole("button", { name: "删除 受限服务" }));
    const deleteDialog = await screen.findByRole("dialog", {
      name: "删除 受限服务",
    });
    await user.click(
      within(deleteDialog).getByRole("button", { name: "确认" }),
    );

    await waitFor(() => {
      expect(
        screen.getByRole("dialog", { name: "删除 受限服务" }),
      ).toBeVisible();
      expect(
        within(deleteDialog).getByText(
          /无法确认是否已删除，部分目标可能已更改/,
        ),
      ).toBeVisible();
    });
  });
});
