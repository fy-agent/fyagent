import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router-dom";
import { describe, expect, it, vi } from "vitest";

import { AgentConfiguration } from "@/pages/agents/AgentConfiguration";
import { DirectoryFixture } from "./DirectoryFixture";
import { AgentsPage } from "@/pages/agents/Page";
import {
  AGENT_INSTALL_READINESS_CONTRACT_VERSION,
  type AgentInstallationInventory,
  type AgentInstallReadiness,
  type AgentInstallState,
} from "@/shared/features/agent-install-readiness";
import { PRODUCT_DIRECTORY } from "@/shared/features/directory";
import type { CodexDesktopPort, FeaturePorts } from "@/shared/features/ports";
import { FeatureProvider } from "@/shared/features/provider";
import {
  AGENT_CATALOG_CONTRACT_VERSION,
  AGENT_CATALOG_IDS,
  createMcpAssignments,
  createSkillAssignments,
  type AgentCapabilityId,
  type AgentCatalogEntry,
  type AgentCatalogId,
  type AgentCatalogResult,
} from "@/shared/features/types";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { PersistentSurface } from "@/shared/ui/PersistentSurface";

const CAPABILITY_IDS: readonly AgentCapabilityId[] = [
  "product.open",
  "app.detect",
  "app.launch",
  "skills.read",
  "skills.write",
  "hooks.read",
  "hooks.write",
  "models.validate",
  "models.write",
  "mcp.validate",
  "mcp.write",
];

const VARIANT_BY_ID = {
  qoderwork: "qoderwork-cn",
  "trae-work": "trae-work-cn",
  workbuddy: "workbuddy",
  grokbuild: "grokbuild",
  codex: "codex",
  "claude-code": "claude-code",
  opencode: "opencode",
  omp: "omp",
} as const;

const CANONICAL_NAMES = [
  "WorkBuddy",
  "Codex",
  "Claude Code",
  "OpenCode",
  "Oh My Pi (omp)",
  "Grok Build",
  "QoderWork CN",
  "TRAE Work CN",
] as const;

function catalogEntry(
  id: AgentCatalogId,
  displayName: string,
): AgentCatalogEntry {
  return {
    id,
    variantId: VARIANT_BY_ID[id],
    displayName,
    description: `${displayName} 目录说明`,
    officialLinks: [
      {
        id: "product",
        label: `打开 ${displayName} 官方页面`,
        url: `https://example.test/${id}`,
      },
    ],
    capabilities: CAPABILITY_IDS.map((capabilityId) => {
      const qoderModel =
        id === "qoderwork" &&
        (capabilityId === "models.validate" || capabilityId === "models.write");
      const traeModel =
        id === "trae-work" &&
        (capabilityId === "models.validate" || capabilityId === "models.write");
      return {
        id: capabilityId,
        mode: qoderModel ? "unsupported" : traeModel ? "assisted" : "direct",
        reasonCode: qoderModel
          ? "vendor_private_storage_unsupported"
          : traeModel
            ? "vendor_ui_required"
            : "dedicated_native_contract",
        evidenceIds: ["p0_scope"],
      };
    }),
  };
}

function catalog(): AgentCatalogResult {
  return {
    contractVersion: AGENT_CATALOG_CONTRACT_VERSION,
    reviewedAt: "2026-08-26",
    agents: [
      catalogEntry("qoderwork", "QoderWork CN"),
      catalogEntry("trae-work", "TRAE Work CN"),
      catalogEntry("workbuddy", "WorkBuddy"),
      catalogEntry("grokbuild", "Grok Build"),
      catalogEntry("codex", "Codex"),
      catalogEntry("claude-code", "Claude Code"),
      catalogEntry("opencode", "OpenCode"),
      catalogEntry("omp", "Oh My Pi (omp)"),
    ],
  };
}

function readiness(
  agentId: AgentCatalogId,
  installState: AgentInstallState = "installed",
  overrides: Partial<AgentInstallReadiness> = {},
): AgentInstallReadiness {
  return {
    contractVersion: AGENT_INSTALL_READINESS_CONTRACT_VERSION,
    configurationEligibility:
      installState === "installed" || installState === "installed_not_runnable"
        ? { state: "eligible", evidence: "installation_detected" }
        : {
            state:
              installState === "not_installed" ? "not_detected" : installState,
            evidence: "none",
          },
    reviewedAt: "2026-08-29",
    inventoryState: installState === "installed" ? "single" : "not_observed",
    requiresTargetSelection: false,
    updateState: installState === "installed" ? "up_to_date" : "unknown",
    releaseId: null,
    localVersion:
      installState === "installed" || installState === "installed_not_runnable"
        ? "1.0.0"
        : null,
    remoteVersion: null,
    authOwnership: "agent_owned",
    authState: "unknown",
    sourceKind: "managed_desktop",
    allowedActions: [],
    reasonCodes: ["auth_state_unknown"],
    ...overrides,
    agentId,
    installState,
  };
}

function inventory(agentId: AgentCatalogId): AgentInstallationInventory {
  return {
    contractVersion: 1,
    inventoryId: `i1:${"a".repeat(32)}`,
    agentId,
    state: "single",
    candidates: [
      {
        candidateId: `c1:${"b".repeat(32)}`,
        candidateRevision: `r1:${"c".repeat(64)}`,
        agentId,
        scope: "current_user",
        owner: "vendor_installer",
        packageKind: "app_bundle",
        localVersion: "1.0.0",
        launchEligible: true,
        installEligible: false,
        updateEligible: true,
        reasonCodes: [],
        evidenceCodes: ["bundle_identity"],
        locationLabel: "当前用户安装",
      },
    ],
    freshDestinations: [
      {
        destinationId: `d1:${"d".repeat(32)}`,
        destinationRevision: `r1:${"e".repeat(64)}`,
        scope: "current_user",
        owner: "vendor_installer",
        packageKind: "app_bundle",
        requiresElevation: false,
        writable: true,
        eligible: true,
        reasonCodes: [],
        locationLabel: "当前用户应用目录",
      },
    ],
    reasonCodes: [],
  };
}

function createPorts(): FeaturePorts {
  const ports = createBrowserFeaturePorts();
  ports.settings.getFirstUseGuideState = vi.fn(
    async () => "dismissed" as const,
  );
  ports.catalog.get = vi.fn(async () => catalog());
  ports.agentInstallReadiness.get = vi.fn(async (agentId) =>
    readiness(agentId, "installed"),
  );
  ports.agentInstallReadiness.getInventory = vi.fn(async (agentId) =>
    inventory(agentId),
  );
  ports.skills.getInstalled = vi.fn(async () => [
    {
      id: "review",
      name: "Review Companion",
      description: "代码审查",
      directory: "review",
      repoOwner: "fyagent",
      repoName: "skills-review",
      apps: createSkillAssignments(["codex"]),
      installedAt: 1,
      updatedAt: 2,
    },
  ]);
  ports.mcp.getAll = vi.fn(async () => ({
    context: {
      id: "context",
      name: "Context Server",
      description: "上下文服务",
      source: "fixture",
      server: { type: "stdio" as const, command: "context-server" },
      apps: createMcpAssignments(["codex"]),
    },
  }));
  ports.traeWork.getModelIds = vi.fn(async () => ({
    modelIds: ["trae-official-1"],
    revision: "trae-rev",
    truncated: false,
  }));
  ports.workbuddy.getStatus = vi.fn(async () => ({
    path: "~/.workbuddy/models.json",
    backupPath: "~/.workbuddy/models.json.backup",
    exists: true,
    modelCount: 2,
    revision: "wb-rev",
    backupExists: true,
    format: "objectRoot" as const,
  }));
  ports.workbuddy.getModelIds = vi.fn(async () => ({
    ids: ["wb-model-1", "wb-model-2"],
    revision: "wb-rev",
  }));
  ports.opencodeModels.getSnapshot = vi.fn(async () => ({
    providers: [],
    revision: "oc-rev",
    path: "~/.config/opencode/opencode.json",
    backupPath: "~/.config/opencode/opencode.json.backup",
    exists: true,
  }));
  ports.ompModels.readConfig = vi.fn(async () => ({
    profile: "default",
    modelsPath: "~/.omp/models.yml",
    configPath: "~/.omp/config.yml",
    modelsRevision: "m1",
    configRevision: "c1",
    defaultModel: null,
    modelsFileStatus: "ok" as const,
    configFileStatus: "ok" as const,
    providers: [],
  }));
  ports.providers.getSummary = vi.fn(async (app) => ({
    currentId: "",
    providers: {},
    writeTargets: [],
    live: {
      target: app,
      state: "missing" as const,
      exists: false as const,
      connection: null,
    },
  }));
  ports.managedAuth.getOverview = vi.fn(async () => ({
    contractVersion: 1 as const,
    checkedAt: "2026-09-03T08:00:00Z",
    providers: [],
    accounts: [],
    connections: [],
    activeSessions: [],
    reasonCodes: [],
  }));
  const codexVersion = {
    kind: "windows_msix" as const,
    major: 1,
    minor: 2,
    build: 3,
    revision: 4,
  };
  ports.codexDesktop = {
    getLocalStatus: async () => ({
      state: "installed",
      application: {
        stableIdentity: "codex-desktop",
        displayName: "Codex",
        displayVersion: "1.2.3.4",
        platformVersion: codexVersion,
        architecture: "x86_64",
      },
    }),
    checkLatest: async () => ({
      releaseId: `v1:${"a".repeat(64)}`,
      displayVersion: "1.2.3.4",
      platformVersion: codexVersion,
      downloadSizeHint: 4096,
      checkedAt: "2026-08-26T00:00:00.000Z",
    }),
    getJob: async () => null,
    prepareInstall: vi.fn(),
    startInstall: vi.fn(),
    cancelInstall: vi.fn(),
    launch: vi.fn(),
    openLogDirectory: vi.fn(),
    subscribeJobUpdates: async () => () => undefined,
  } satisfies CodexDesktopPort;
  return ports;
}

function createNoRetryQueryClient() {
  return new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((resolvePromise, rejectPromise) => {
    resolve = resolvePromise;
    reject = rejectPromise;
  });
  return { promise, resolve, reject };
}

function renderAgentsPage(ports: FeaturePorts, initialEntry = "/agents") {
  const queryClient = createNoRetryQueryClient();
  return render(
    <MemoryRouter initialEntries={[initialEntry]}>
      <FeatureProvider ports={ports}>
        <QueryClientProvider client={queryClient}>
          {initialEntry === "/agents" ? <DirectoryFixture /> : <AgentsPage />}
        </QueryClientProvider>
      </FeatureProvider>
    </MemoryRouter>,
  );
}

function overviewRow(overview: HTMLElement, label: string): HTMLElement {
  const row = within(overview).getByText(label).closest("div");
  if (!row) throw new Error(`missing overview row ${label}`);
  return row;
}

function directoryCard(name: (typeof CANONICAL_NAMES)[number]): HTMLElement {
  const article = screen.getByRole("heading", { name }).closest("article");
  if (!article) throw new Error(`missing card ${name}`);
  return article;
}

function groupArticleNames(
  groupName: "已安装" | "可安装" | "待确认",
): string[] {
  const section = screen.getByRole("region", { name: groupName });
  return within(section)
    .queryAllByRole("article")
    .map(
      (article) =>
        within(article).getByRole("heading", { level: 2 }).textContent ?? "",
    );
}

describe("AgentConfiguration four-dimensional state honesty", () => {
  it("separates QoderWork official-only capability from installation, saved count, and read status without inferring configured", async () => {
    const ports = createPorts();
    ports.agentInstallReadiness.get = vi.fn(async (agentId) =>
      readiness(
        agentId,
        agentId === "qoderwork" ? "installed" : "not_installed",
      ),
    );

    renderAgentsPage(ports, "/agents?target=qoderwork&section=models");

    const detail = await screen.findByRole("region", {
      name: "QoderWork CN 配置",
    });
    const overview = within(detail).getByRole("region", {
      name: "当前配置与下一步",
    });

    expect(
      await within(overviewRow(overview, "安装状态")).findByText("已安装"),
    ).toBeVisible();
    expect(
      within(overviewRow(overview, "能力限制")).getByText("仅支持官方模型"),
    ).toBeVisible();
    expect(
      within(overviewRow(overview, "已保存配置")).getByText(/未知/),
    ).toBeVisible();
    expect(
      within(overviewRow(overview, "读取状态")).getByText(/不支持读取/),
    ).toBeVisible();
    expect(
      within(overviewRow(overview, "当前配置")).getByText(/未知/),
    ).toBeVisible();
    expect(
      within(overviewRow(overview, "当前配置")).queryByText("仅支持官方模型"),
    ).not.toBeInTheDocument();
  });

  it("shows 未知 on read failures for TRAE Work and Codex instead of inferring configured or falling back to stale saved plans", async () => {
    const ports = createPorts();
    ports.traeWork.getModelIds = vi.fn(async () => {
      throw new Error("trae storage unreadable");
    });

    const traeView = renderAgentsPage(
      ports,
      "/agents?target=trae-work&section=models",
    );
    const traeOverview = await screen.findByRole("region", {
      name: "当前配置与下一步",
    });
    expect(
      await within(overviewRow(traeOverview, "读取状态")).findByText(
        "读取失败",
      ),
    ).toBeVisible();
    expect(
      within(overviewRow(traeOverview, "能力限制")).getByText("仅支持官方模型"),
    ).toBeVisible();
    expect(
      within(overviewRow(traeOverview, "已保存配置")).getByText("未知"),
    ).toBeVisible();
    expect(
      within(overviewRow(traeOverview, "当前配置")).getByText("未知"),
    ).toBeVisible();
    traeView.unmount();

    ports.providers.getSummary = vi.fn(async () => ({
      currentId: "saved-1",
      providers: {
        "saved-1": {
          id: "saved-1",
          name: "Saved Plan",
          modelId: "stale-saved-model",
        },
      },
      writeTargets: [],
    }));

    const codexView = renderAgentsPage(
      ports,
      "/agents?target=codex&section=models",
    );
    const codexOverview = await screen.findByRole("region", {
      name: "当前配置与下一步",
    });
    expect(
      await within(overviewRow(codexOverview, "已保存配置")).findByText(
        "1 个方案",
      ),
    ).toBeVisible();
    expect(
      within(overviewRow(codexOverview, "读取状态")).getByText(
        "无法确认实际配置",
      ),
    ).toBeVisible();
    expect(
      within(overviewRow(codexOverview, "当前配置")).getByText("未知"),
    ).toBeVisible();
    expect(
      within(codexOverview).queryByText("stale-saved-model"),
    ).not.toBeInTheDocument();
    expect(
      within(codexOverview).queryByText(/配置已就绪/),
    ).not.toBeInTheDocument();
    codexView.unmount();
  });

  it("distinguishes WorkBuddy saved model count from editing draft count and marks unknown drafts conservatively", async () => {
    const ports = createPorts();
    const view = renderAgentsPage(
      ports,
      "/agents?target=workbuddy&section=models",
    );
    const overview = await screen.findByRole("region", {
      name: "当前配置与下一步",
    });
    const savedRow = overviewRow(overview, "已保存配置");
    expect(await within(savedRow).findByText(/已保存 2 个/)).toBeVisible();
    expect(within(savedRow).getByText(/编辑中草稿：未知/)).toBeVisible();
    view.unmount();

    ports.workbuddy.getModelIds = vi.fn(async () => ({
      ids: [],
      revision: "empty",
    }));
    const wbEntry = PRODUCT_DIRECTORY.find(
      (item) => item.agentId === "workbuddy",
    )!;
    const wbCatalog = catalog().agents.find((item) => item.id === "workbuddy")!;
    const queryClient = createNoRetryQueryClient();
    render(
      <MemoryRouter
        initialEntries={["/agents?target=workbuddy&section=models"]}
      >
        <FeatureProvider ports={ports}>
          <QueryClientProvider client={queryClient}>
            <AgentConfiguration
              entry={wbEntry}
              catalogEntry={wbCatalog}
              installReadiness={readiness("workbuddy", "installed")}
              workBuddyDraftCount={3}
              section="models"
              onSectionChange={vi.fn()}
              onBack={vi.fn()}
            />
          </QueryClientProvider>
        </FeatureProvider>
      </MemoryRouter>,
    );
    const directOverview = await screen.findByRole("region", {
      name: "当前配置与下一步",
    });
    const directSavedRow = overviewRow(directOverview, "已保存配置");
    expect(
      await within(directSavedRow).findByText(/已保存 0 个/),
    ).toBeVisible();
    expect(within(directSavedRow).getByText(/编辑中草稿 3 个/)).toBeVisible();
    expect(
      within(overviewRow(directOverview, "当前配置")).getByText("尚未配置"),
    ).toBeVisible();
    expect(
      within(directOverview).getByRole("button", { name: "去配置模型" }),
    ).toBeVisible();
  });

  it("marks uninstalled omp as 可提前配置，安装后生效 even when configurationEligibility is eligible", async () => {
    const ports = createPorts();
    ports.agentInstallReadiness.get = vi.fn(async (agentId) =>
      agentId === "omp"
        ? readiness("omp", "not_installed", {
            configurationEligibility: {
              state: "eligible",
              evidence: "installation_detected",
            },
          })
        : readiness(agentId, "installed"),
    );

    renderAgentsPage(ports, "/agents?target=omp&section=models");

    const detail = await screen.findByRole("region", {
      name: "Oh My Pi (omp) 配置",
    });
    const overview = within(detail).getByRole("region", {
      name: "当前配置与下一步",
    });
    expect(
      await within(overviewRow(overview, "安装状态")).findByText(
        /未安装.*可提前配置，安装后生效/,
      ),
    ).toBeVisible();
    expect(
      within(detail).getByText(/尚未安装，可提前配置，安装后生效/),
    ).toBeVisible();
    expect(
      within(overview).getByRole("button", { name: "去配置模型" }),
    ).toBeVisible();
    expect(
      within(overview).queryByRole("button", { name: "返回软件目录安装" }),
    ).not.toBeInTheDocument();
  });
});

describe("AgentDirectory stable 3-group layout, in-place updates, and confirmed versioned updates", () => {
  it("shows update button only when a confirmed newer version exists and displays that version", async () => {
    const ports = createPorts();
    ports.agentInstallReadiness.get = vi.fn(async (agentId) => {
      if (agentId === "opencode") {
        return readiness("opencode", "installed", {
          updateState: "update_available",
          allowedActions: ["update"],
          localVersion: "1.0.0",
          remoteVersion: "1.3.0",
        });
      }
      if (agentId === "claude-code") {
        return readiness("claude-code", "installed", {
          updateState: "update_available",
          allowedActions: ["update"],
          localVersion: "1.0.0",
          remoteVersion: null,
        });
      }
      if (agentId === "grokbuild") {
        return readiness("grokbuild", "installed", {
          updateState: "update_available",
          allowedActions: ["update"],
          localVersion: "1.0.0",
          remoteVersion: "1.0.0",
        });
      }
      if (agentId === "omp") {
        return readiness("omp", "installed", {
          updateState: "latest_unknown",
          allowedActions: ["update"],
          localVersion: "1.0.0",
          remoteVersion: "1.2.0",
        });
      }
      return readiness(agentId, "installed");
    });

    renderAgentsPage(ports);
    expect(
      await screen.findByRole("button", { name: "重新扫描" }),
    ).toBeEnabled();

    expect(
      await within(directoryCard("OpenCode")).findByRole("button", {
        name: "更新到 1.3.0",
      }),
    ).toBeVisible();
    expect(
      within(directoryCard("Claude Code")).queryByRole("button", {
        name: /更新/,
      }),
    ).not.toBeInTheDocument();
    expect(
      within(directoryCard("Grok Build")).queryByRole("button", {
        name: /更新/,
      }),
    ).not.toBeInTheDocument();
    expect(
      within(directoryCard("Oh My Pi (omp)")).queryByRole("button", {
        name: /更新/,
      }),
    ).not.toBeInTheDocument();
  });

  it("keeps 3 fixed groups without jumping during slow scan or continuous tab switches and regroups only after manual refresh completes", async () => {
    const user = userEvent.setup();
    const ports = createPorts();
    const queryClient = createNoRetryQueryClient();

    let round = 1;
    const round1 = {} as Record<
      AgentCatalogId,
      ReturnType<typeof deferred<AgentInstallReadiness>>
    >;
    const round2 = {} as Record<
      AgentCatalogId,
      ReturnType<typeof deferred<AgentInstallReadiness>>
    >;
    for (const id of AGENT_CATALOG_IDS) {
      round1[id] = deferred<AgentInstallReadiness>();
      round2[id] = deferred<AgentInstallReadiness>();
    }
    ports.agentInstallReadiness.get = vi.fn((agentId: AgentCatalogId) =>
      round === 1 ? round1[agentId].promise : round2[agentId].promise,
    );

    const view = (active: boolean) => (
      <MemoryRouter initialEntries={["/agents"]}>
        <FeatureProvider ports={ports}>
          <QueryClientProvider client={queryClient}>
            <PersistentSurface active={active}>
              <DirectoryFixture />
            </PersistentSurface>
          </QueryClientProvider>
        </FeatureProvider>
      </MemoryRouter>
    );

    const rendered = render(view(true));
    expect(
      await screen.findByRole("heading", { name: "我的 AI 软件" }),
    ).toBeVisible();

    // Fixed 3 groups present from the start; all 8 start in 待确认 in canonical order.
    expect(groupArticleNames("已安装")).toEqual([]);
    expect(groupArticleNames("可安装")).toEqual([]);
    expect(groupArticleNames("待确认")).toEqual([...CANONICAL_NAMES]);

    // Partial slow scan completion updates badges in place without jumping groups.
    await act(async () => {
      round1.qoderwork.resolve(readiness("qoderwork", "installed"));
      round1.workbuddy.resolve(readiness("workbuddy", "installed"));
    });
    await waitFor(() =>
      expect(
        within(directoryCard("QoderWork CN")).getByText("已安装"),
      ).toBeVisible(),
    );
    expect(
      within(directoryCard("WorkBuddy")).getByText("已安装"),
    ).toBeVisible();
    expect(groupArticleNames("已安装")).toEqual([]);
    expect(groupArticleNames("待确认")).toEqual([...CANONICAL_NAMES]);

    // Continuous tab switches while remaining slow scan items settle.
    rendered.rerender(view(false));
    await act(async () => {
      round1["claude-code"].resolve(readiness("claude-code", "installed"));
      round1.opencode.resolve(readiness("opencode", "installed"));
      round1.codex.resolve(readiness("codex", "not_installed"));
      round1.omp.resolve(
        readiness("omp", "not_installed", {
          configurationEligibility: {
            state: "eligible",
            evidence: "installation_detected",
          },
        }),
      );
      round1.grokbuild.resolve(readiness("grokbuild", "not_installed"));
      round1["trae-work"].resolve(readiness("trae-work", "unknown"));
    });
    rendered.rerender(view(true));
    rendered.rerender(view(false));
    rendered.rerender(view(true));

    expect(
      await screen.findByRole("button", { name: "重新扫描" }),
    ).toBeEnabled();
    expect(ports.agentInstallReadiness.get).toHaveBeenCalledTimes(8);

    // Auto-scan completed: badges updated in place, omp shows pre-config note, ZERO jump!
    expect(groupArticleNames("已安装")).toEqual([]);
    expect(groupArticleNames("可安装")).toEqual([]);
    expect(groupArticleNames("待确认")).toEqual([...CANONICAL_NAMES]);
    expect(
      within(directoryCard("Oh My Pi (omp)")).getByText("未安装"),
    ).toBeVisible();
    expect(
      within(directoryCard("Oh My Pi (omp)")).getByText(
        /可提前配置，安装后生效/,
      ),
    ).toBeVisible();
    expect(
      within(directoryCard("TRAE Work CN")).getByText("状态未知"),
    ).toBeVisible();

    // User clicks manual refresh: still no mid-scan jump while refreshing.
    round = 2;
    await user.click(screen.getByRole("button", { name: "重新扫描" }));
    expect(screen.getByRole("button", { name: "扫描中…" })).toBeDisabled();
    expect(groupArticleNames("待确认")).toEqual([...CANONICAL_NAMES]);

    await act(async () => {
      round2.workbuddy.resolve(readiness("workbuddy", "installed"));
      round2["claude-code"].resolve(readiness("claude-code", "installed"));
      round2.opencode.resolve(readiness("opencode", "installed"));
      round2.qoderwork.resolve(readiness("qoderwork", "installed"));
      round2.codex.resolve(readiness("codex", "not_installed"));
      round2.omp.resolve(
        readiness("omp", "not_installed", {
          configurationEligibility: {
            state: "eligible",
            evidence: "installation_detected",
          },
        }),
      );
      round2.grokbuild.resolve(readiness("grokbuild", "not_installed"));
      round2["trae-work"].resolve(readiness("trae-work", "unknown"));
    });

    await waitFor(() =>
      expect(screen.getByRole("button", { name: "重新扫描" })).toBeEnabled(),
    );

    // Only after manual refresh finishes do the 3 groups regroup cleanly!
    expect(groupArticleNames("已安装")).toEqual([
      "WorkBuddy",
      "Claude Code",
      "OpenCode",
      "QoderWork CN",
    ]);
    expect(groupArticleNames("可安装")).toEqual([
      "Codex",
      "Oh My Pi (omp)",
      "Grok Build",
    ]);
    expect(groupArticleNames("待确认")).toEqual(["TRAE Work CN"]);
  });
});
