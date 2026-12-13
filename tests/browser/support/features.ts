import { expect, type Page } from "@playwright/test";
import type {
  BatchToggleOperation,
  PendingAssignment,
} from "../../../src/shared/features/change-snapshots";
import type {
  McpServer,
  McpServersMap,
} from "../../../src/shared/features/mcp";
import type { InstalledSkill } from "../../../src/shared/features/skills";
import type { WriteRequest } from "../../../src/shared/features/write-receipts";
import type {
  ProviderAppId,
  ProviderLiveSummary,
} from "../../../src/shared/features/models";

export interface FeatureFixtureCall {
  command: string;
  payload: Record<string, unknown>;
}

export interface RichFeatureFixtureOptions {
  authSummaryScenario?: "mixed";
  firstUseGuideState?: "pending" | "dismissed";
  catalogFailure?: boolean;
  observationFailure?: "workbuddy" | "codex" | "claude";
  openExternalFailure?: boolean;
  existingQuickSetup?: "codex" | "claude";
  providerLive?: Partial<Record<ProviderAppId, ProviderLiveSummary>>;
  providerMutation?: "success" | "save_failure" | "switch_failure";
  providerWriteDelayMs?: number;
  holdProviderWrite?: boolean;
  holdAgentAuth?: boolean;
  xaiBindFailure?: boolean;
  aggregation?: boolean;
  workBuddySave?:
    | "saved"
    | "overwrite_then_saved"
    | "concurrent_modification"
    | "failure";
  workBuddySubscription?:
    | "saved"
    | "stale"
    | "readback_failed"
    | "wrong_account"
    | "wrong_route"
    | "wrong_model";
  workBuddyWriteDelayMs?: number;
  opencodeSavedProvider?: boolean;
}

declare global {
  interface Window {
    __FYAGENT_FEATURE_FIXTURE__: {
      calls: FeatureFixtureCall[];
      assignments: {
        skills: InstalledSkill[];
        servers: McpServersMap;
        failNextCommit?: boolean;
      };
      assignmentState: () => {
        pendingOperationIds: string[];
        previewOperationIds: string[];
      };
      releaseProviderWrite: () => void;
      releaseAgentAuth: () => void;
    };
    __TAURI_INTERNALS__: {
      metadata: {
        currentWindow: { label: string };
        currentWebview: { label: string; windowLabel: string };
      };
      transformCallback: (callback: (event: unknown) => void) => number;
      invoke: (
        command: string,
        payload?: Record<string, unknown>,
      ) => Promise<unknown>;
    };
    __TAURI_EVENT_PLUGIN_INTERNALS__: {
      unregisterListener: (event: string, eventId: number) => void;
    };
  }
}

export async function installRichTauriFeatureFixture(
  page: Page,
  options: RichFeatureFixtureOptions = {},
): Promise<void> {
  await page.addInitScript((fixtureOptions: RichFeatureFixtureOptions) => {
    // Browser-only persistence models the native device setting across reloads.
    const guideStorageKey = "fyagent-test-first-use-guide";
    let firstUseGuideState =
      localStorage.getItem(guideStorageKey) ??
      fixtureOptions.firstUseGuideState ??
      "dismissed";
    let releaseProviderWrite: () => void = () => undefined;
    let agentAuthHeld = fixtureOptions.holdAgentAuth === true;
    const providerWriteGate = new Promise<void>((resolve) => {
      releaseProviderWrite = resolve;
    });
    const mcpAssignments = (enabled: string[]) =>
      Object.fromEntries(
        [
          "qoderwork",
          "trae-work",
          "workbuddy",
          "grokbuild",
          "codex",
          "claude",
          "opencode",
        ].map((id) => [id, enabled.includes(id)]),
      ) as McpServer["apps"];
    const skills: InstalledSkill[] = [
      {
        id: "fixture-review",
        sourceRevision: "1".repeat(64),
        name: "Review Companion",
        description: "Deterministic browser acceptance fixture",
        directory: "review-companion",
        repoOwner: "fyagent-fixtures",
        repoName: "skills",
        repoBranch: "main",
        readmeUrl: "https://example.test/review-companion",
        apps: mcpAssignments(["claude", "opencode"]),
        installedAt: 1_700_000_000,
        contentHash: "fixture-local-hash",
        updatedAt: 1_700_000_100,
      },
      {
        id: "fixture-notes",
        sourceRevision: "2".repeat(64),
        name: "Release Notes",
        description: "Second populated list item",
        directory: "release-notes",
        apps: mcpAssignments(["codex"]),
        installedAt: 1_700_000_200,
        updatedAt: 1_700_000_300,
      },
    ];
    const mcpServers: McpServersMap = {
      "fixture-context": {
        id: "fixture-context",
        name: "Fixture Context Server",
        description: "Populated stdio MCP fixture",
        tags: ["fixture", "browser"],
        source: "acceptance",
        server: {
          type: "stdio",
          command: "fixture-mcp",
          args: ["--safe-mode"],
          env: {
            FIXTURE_TOKEN: "synthetic-secret-never-render",
          },
          fixtureExtension: {
            retained: true,
          },
        },
        apps: mcpAssignments(["claude", "codex"]),
      },
      "fixture-http": {
        id: "fixture-http",
        name: "Fixture HTTP Server",
        description: "Second populated MCP item",
        server: {
          type: "http",
          url: "https://example.test/mcp",
          headers: {
            Authorization: "Bearer synthetic-header-never-render",
          },
        },
        apps: mcpAssignments(["workbuddy"]),
      },
    };
    // In-page synthetic data only. Preview never changes a resource; the same
    // request and observed rows must be present when a ticket is consumed.
    type Assignment = Pick<
      PendingAssignment,
      "operationId" | "targetId" | "preconfigureOnly"
    > & { operations: BatchToggleOperation[] };
    const writeDigest = async (value: unknown) => {
      const bytes = new TextEncoder().encode(JSON.stringify(value));
      return Array.from(
        new Uint8Array(await crypto.subtle.digest("SHA-256", bytes)),
        (b) => b.toString(16).padStart(2, "0"),
      ).join("");
    };
    const previews = new Map<string, WriteRequest>();
    const receipts = new Map<string, ReturnType<typeof recordWrite>>();
    const inbox = new Map<string, PendingAssignment>();
    const deliveries = new Map<string, string>();
    const previewWrite = async (
      targetId: string,
      request: unknown,
      current: unknown,
      operationId: string = crypto.randomUUID(),
    ) => {
      if (receipts.has(operationId) || previews.has(operationId))
        throw Error("Duplicate fixture operation");
      const write = {
        operationId,
        targetId,
        previewId: crypto.randomUUID(),
        requestDigest: await writeDigest(request),
        expectedRevision: await writeDigest(current),
      };
      previews.set(operationId, write);
      return structuredClone(write);
    };
    const consumePreview = async (
      write: WriteRequest,
      request: unknown,
      current: unknown,
    ) => {
      const ticket = previews.get(write.operationId);
      if (
        !ticket ||
        ticket.targetId !== write.targetId ||
        ticket.previewId !== write.previewId ||
        ticket.requestDigest !== write.requestDigest ||
        ticket.expectedRevision !== write.expectedRevision ||
        write.requestDigest !== (await writeDigest(request)) ||
        write.expectedRevision !== (await writeDigest(current)) ||
        !previews.delete(write.operationId)
      )
        throw Error("Unmatched fixture preview");
    };
    function recordWrite(
      write: WriteRequest,
      changes: boolean[],
      failed = false,
    ) {
      const { operationId, targetId, requestDigest, previewId } = write;
      const snapshotId = changes.includes(true)
        ? crypto.randomUUID()
        : undefined;
      const receipt = {
        operationId,
        targetId,
        requestDigest,
        previewId,
        submittedCount: changes.length,
        confirmedNetChangedCount: changes.filter(Boolean).length,
        pendingVerificationCount: 0,
        conflictCount: 0,
        failedCount: failed ? changes.length : 0,
        ...(snapshotId ? { snapshotId } : {}),
        state: failed ? "failed" : snapshotId ? "confirmed" : "unchanged",
        items: changes.map((committed, index) => ({
          index,
          committed,
          state: failed ? "failed" : committed ? "confirmed" : "unchanged",
          ...(committed ? { snapshotId } : {}),
        })),
      };
      receipts.set(operationId, receipt);
      return structuredClone(receipt);
    }
    function assignmentRows({
      targetId,
      operations,
      preconfigureOnly,
    }: Assignment) {
      if (
        !["mcp.toggle", "mcp.bulk", "skill.bulk"].includes(targetId) ||
        !operations.length ||
        (targetId === "mcp.toggle" && operations.length !== 1) ||
        typeof preconfigureOnly !== "boolean"
      )
        throw Error("Invalid fixture assignment");
      const seen = new Set<string>();
      const { skills, servers } =
        window.__FYAGENT_FEATURE_FIXTURE__.assignments;
      return operations.map(({ id, target, enabled, expectedIdentity }) => {
        const row =
          targetId === "skill.bulk"
            ? skills.find((s) => s.id === id)
            : servers[id];
        const cell = JSON.stringify([id, target]);
        if (
          !row ||
          row.id !== id ||
          (!preconfigureOnly &&
            Array.isArray(row.readOnlyTargets) &&
            row.readOnlyTargets.includes(target)) ||
          seen.has(cell) ||
          typeof enabled !== "boolean" ||
          !Object.prototype.hasOwnProperty.call(mcpAssignments([]), target) ||
          JSON.stringify({
            ...row,
            apps: undefined,
            preconfiguredTargets: undefined,
            ...(targetId === "skill.bulk"
              ? { readOnly: undefined, readOnlyTargets: undefined }
              : {}),
          }) !== JSON.stringify(expectedIdentity)
        )
          throw Error("Stale fixture resource");
        seen.add(cell);
        return row;
      });
    }
    function assignmentValue(
      row: InstalledSkill | McpServer,
      target: BatchToggleOperation["target"],
      pref: boolean,
    ) {
      return pref
        ? row.preconfiguredTargets?.some((id) => id === target) === true
        : row.apps[target] === true;
    }
    const capabilityIds = [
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
    const catalogCapabilities = () =>
      capabilityIds.map((capabilityId) => ({
        id: capabilityId,
        mode:
          capabilityId === "app.detect" || capabilityId === "app.launch"
            ? "unverified"
            : "direct",
        reasonCode:
          capabilityId === "product.open"
            ? "official_link_reviewed"
            : capabilityId === "app.detect" || capabilityId === "app.launch"
              ? "trusted_runtime_identity_unavailable"
              : "dedicated_native_contract",
        evidenceIds: ["p0_scope"],
      }));
    // Mirror the reviewed IDs, order and URLs from commands/agent_catalog.rs.
    // The production platform parser deliberately rejects older partial lists.
    const catalog = {
      contractVersion: 6,
      reviewedAt: "2026-08-31",
      agents: [
        {
          id: "qoderwork",
          variantId: "qoderwork-cn",
          displayName: "QoderWork CN",
          description: "支持 Skills 同步与 MCP 直接分配。",
          officialLinks: [
            {
              id: "product",
              label: "打开 QoderWork 官方页面",
              url: "https://qoder.com.cn/qoderwork",
            },
            {
              id: "download",
              label: "打开 QoderWork 官方下载页",
              url: "https://qoder.com.cn/download",
            },
            {
              id: "terms",
              label: "Qoder 产品服务协议",
              url: "https://qoder.com.cn/product-service",
            },
          ],
          capabilities: catalogCapabilities(),
        },
        {
          id: "trae-work",
          variantId: "trae-work-cn",
          displayName: "TRAE Work CN",
          description:
            "支持 Skills 同步与 MCP 直接分配；自定义模型可在 TRAE Work CN 中添加。",
          officialLinks: [
            {
              id: "product",
              label: "打开 TRAE Work CN 官方页面",
              url: "https://www.trae.cn/work",
            },
            {
              id: "download",
              label: "打开 TRAE Work CN 官方下载页",
              url: "https://www.trae.cn/download",
            },
            {
              id: "terms",
              label: "TRAE 用户服务协议",
              url: "https://www.trae.cn/terms-of-service/cn",
            },
          ],
          capabilities: catalogCapabilities(),
        },
        {
          id: "workbuddy",
          variantId: "workbuddy",
          displayName: "WorkBuddy",
          description: "支持 Skills 同步、模型配置与 MCP 直接分配。",
          officialLinks: [
            {
              id: "product",
              label: "打开 WorkBuddy 官方页面",
              url: "https://www.workbuddy.cn/home",
            },
            {
              id: "download",
              label: "打开 WorkBuddy 官方下载页",
              url: "https://www.workbuddy.cn/home",
            },
            {
              id: "terms",
              label: "WorkBuddy 软件许可及服务协议",
              url: "https://www.workbuddy.cn/document/term",
            },
          ],
          capabilities: catalogCapabilities(),
        },
        {
          id: "grokbuild",
          variantId: "grokbuild",
          displayName: "Grok Build",
          description: "支持 Skills 同步、模型配置与 MCP 直接分配。",
          officialLinks: [
            {
              id: "product",
              label: "打开 Grok Build 官方页面",
              url: "https://x.ai/build",
            },
            {
              id: "docs",
              label: "打开 Grok Build 官方文档",
              url: "https://docs.x.ai/build/overview",
            },
            {
              id: "download",
              label: "Grok Build 源码与安装说明",
              url: "https://github.com/xai-org/grok-build/blob/main/README.md",
            },
            {
              id: "license",
              label: "开源许可证 (Apache-2.0)",
              url: "https://github.com/xai-org/grok-build/blob/main/LICENSE",
            },
          ],
          capabilities: catalogCapabilities(),
        },
        {
          id: "codex",
          variantId: "codex",
          displayName: "Codex",
          description: "支持桌面安装、Skills、模型配置与 MCP。",
          officialLinks: [
            {
              id: "product",
              label: "打开 OpenAI Codex 官方主页",
              url: "https://openai.com/codex/",
            },
            {
              id: "desktop",
              label: "Codex Desktop 官方页面",
              url: "https://openai.com/codex/",
            },
            {
              id: "download",
              label: "Codex CLI 安装与使用说明",
              url: "https://help.openai.com/en/articles/11096431",
            },
            {
              id: "terms",
              label: "OpenAI 使用条款",
              url: "https://openai.com/policies/terms-of-use/",
            },
          ],
          capabilities: catalogCapabilities(),
        },
        {
          id: "claude-code",
          variantId: "claude-code",
          displayName: "Claude Code",
          description:
            "支持 Claude Code CLI 安装、官方登录、Skills、模型配置与 MCP。",
          officialLinks: [
            {
              id: "product",
              label: "打开 Claude Code 官方页面",
              url: "https://code.claude.com/docs/en/setup",
            },
            {
              id: "download",
              label: "Claude Code CLI 安装说明",
              url: "https://code.claude.com/docs/en/setup",
            },
            {
              id: "terms",
              label: "Anthropic 消费者服务条款",
              url: "https://www.anthropic.com/legal/consumer-terms",
            },
          ],
          capabilities: catalogCapabilities(),
        },
        {
          id: "opencode",
          variantId: "opencode",
          displayName: "OpenCode",
          description: "支持 Skills、模型配置与 MCP。",
          officialLinks: [
            {
              id: "product",
              label: "打开 OpenCode 官方页面",
              url: "https://opencode.ai",
            },
            {
              id: "desktop",
              label: "打开 OpenCode 官方下载页",
              url: "https://opencode.ai/download",
            },
            {
              id: "license",
              label: "开源许可证 (MIT)",
              url: "https://github.com/anomalyco/opencode/blob/dev/LICENSE",
            },
            {
              id: "terms",
              label: "OpenCode 服务条款",
              url: "https://opencode.ai/legal/terms-of-service",
            },
          ],
          capabilities: catalogCapabilities(),
        },
        {
          id: "omp",
          variantId: "omp",
          displayName: "Oh My Pi (omp)",
          description:
            "支持 ~/.omp/agent/models.yml 与 config.yml 的保留注释模型配置。",
          officialLinks: [
            {
              id: "product",
              label: "打开 Oh My Pi 官方页面",
              url: "https://omp.sh/",
            },
            {
              id: "docs",
              label: "打开 Oh My Pi 模型配置文档",
              url: "https://github.com/can1357/oh-my-pi/blob/main/docs/models.md",
            },
            {
              id: "download",
              label: "打开 Oh My Pi 发布页面",
              url: "https://github.com/can1357/oh-my-pi/releases",
            },
            {
              id: "license",
              label: "Oh My Pi 源码与许可证",
              url: "https://github.com/can1357/oh-my-pi/blob/main/LICENSE",
            },
          ],
          capabilities: capabilityIds.map((capabilityId) => ({
            id: capabilityId,
            mode:
              capabilityId === "product.open" ||
              capabilityId === "models.validate" ||
              capabilityId === "models.write"
                ? "direct"
                : capabilityId === "app.detect"
                  ? "unverified"
                  : "unsupported",
            reasonCode:
              capabilityId === "product.open"
                ? "official_link_reviewed"
                : capabilityId === "models.validate"
                  ? "fyagent_model_validation"
                  : capabilityId === "models.write"
                    ? "dedicated_native_contract"
                    : capabilityId === "app.detect"
                      ? "trusted_runtime_identity_unavailable"
                      : "capability_not_applicable",
            evidenceIds: ["p0_scope"],
          })),
        },
      ],
    };
    const quickSetupIds = {
      grokbuild: "fyagent-v2-quick-setup-grokbuild",
      codex: "fyagent-v2-quick-setup-codex",
      claude: "fyagent-v2-quick-setup-claude",
    } as const;
    const providers: Record<string, Record<string, Record<string, unknown>>> = {
      codex: {
        "fixture-codex-current": {
          id: "fixture-codex-current",
          name: "Fixture Codex Current",
        },
      },
      claude: {
        "fixture-claude-current": {
          id: "fixture-claude-current",
          name: "Fixture Claude Current",
        },
      },
    };
    const currentProviderIds: Record<string, string> = {
      codex: "fixture-codex-current",
      claude: "fixture-claude-current",
    };
    const aggregationProviders: Record<
      string,
      Record<string, Record<string, unknown>>
    > = {};
    const appModes: Record<string, "direct" | "route" | "stack"> = {
      codex: "direct",
      claude: "direct",
    };
    const routeProviderIds = { ...currentProviderIds };
    const stackMembers: Record<string, Set<string>> = {
      codex: new Set(),
      claude: new Set(),
    };
    let staleDaemon = false;
    const customGatewayTemplates: Array<Record<string, unknown>> = [];
    for (const app of ["codex", "claude"]) {
      if (fixtureOptions.aggregation) {
        const id = `fixture-${app}-second`;
        providers[app][id] = { id, name: "第二家供应商" };
      }
      aggregationProviders[app] = Object.fromEntries(
        Object.entries(providers[app]).map(([id, provider]) => [
          id,
          {
            ...provider,
            category: "custom",
            settingsConfig:
              app === "codex"
                ? {
                    auth: { OPENAI_API_KEY: "browser-fixture-key" },
                    config:
                      'model_provider = "fixture"\nmodel = "gpt-fixture"\n[model_providers.fixture]\nname = "Fixture"\nbase_url = "https://codex.example.test/v1"\nwire_api = "responses"\n',
                    modelCatalog: { models: [{ model: "gpt-fixture" }] },
                  }
                : {
                    env: {
                      ANTHROPIC_BASE_URL: "https://claude.example.test",
                      ANTHROPIC_AUTH_TOKEN: "browser-fixture-key",
                      ANTHROPIC_MODEL: "claude-fixture",
                    },
                  },
            meta:
              app === "claude"
                ? { stackModels: [{ model: "claude-fixture" }] }
                : {},
          },
        ]),
      );
    }
    // File observations are explicit fixture state, independent of saved plans.
    const providerLive: Record<string, ProviderLiveSummary> = {
      codex: {
        target: "codex",
        state: "configured",
        exists: true,
        connection: {
          modelId: "fixture-codex-live-model",
          baseUrl: "https://codex.example.test/v1",
          protocol: "responses",
        },
      },
      claude: {
        target: "claude",
        state: "configured",
        exists: true,
        connection: {
          modelId: "fixture-claude-live-model",
          baseUrl: "https://claude.example.test",
          protocol: "anthropic",
        },
      },
      grokbuild: {
        target: "grokbuild",
        state: "missing",
        exists: false,
        connection: null,
      },
      ...fixtureOptions.providerLive,
    };
    if (fixtureOptions.existingQuickSetup) {
      const app = fixtureOptions.existingQuickSetup;
      const id = quickSetupIds[app];
      providers[app][id] = {
        id,
        name: `Existing ${app} quick setup`,
      };
    }
    let claudePreview: { id: string; request: Record<string, unknown> } | null =
      null;
    let workBuddyRevision = "fixture-revision-1";
    let openCodeSubscription: {
      editable: boolean;
      id: string;
      name: string;
      modelIds: string[];
    } | null = null;
    let openCodeSavedModelIds = ["grok-4.6", "grok-4.5"];
    let openCodeSavedRevision = "fixture-vibekey-revision-1";
    let workBuddyModelIds = ["existing-model"];
    let workBuddySubscriptionSource: {
      accountId: string;
      provider: "openai" | "xai";
      modelId: string;
      bindingVersion: number;
      localBaseUrl: string;
    } | null = null;
    let workBuddySubscriptionRequest: Record<string, unknown> | null = null;
    let workBuddySaveAttempts = 0;
    let workBuddyPlan: Record<string, unknown> | null = null;
    let workBuddySaveRequest: Record<string, unknown> | null = null;
    const installerReleaseId = `v1:${"a".repeat(64)}`;
    const installerRemote = {
      releaseId: installerReleaseId,
      displayVersion: "26.814.1000",
      platformVersion: {
        kind: "windows_msix",
        major: 26,
        minor: 814,
        build: 1000,
        revision: 0,
      },
      downloadSizeHint: 1_048_576,
      checkedAt: "2026-08-14T05:00:00Z",
    };
    const installerLocal = {
      state: "not_installed",
      platform: "windows",
      architecture: "x86_64",
    };
    let installerSequence = 0;
    let installerJob: Record<string, unknown> | null = null;
    let qoderHooksRevision = "fixture-qoder-hooks-revision-1";
    let qoderHookGroups: Array<Record<string, unknown>> = [];
    const traeRequestId = "123e4567-e89b-42d3-a456-426614174000";
    const makeInstallerJob = (
      stage: "checking" | "cancelled",
    ): Record<string, unknown> => ({
      jobId: "fixture-job-001",
      sequence: ++installerSequence,
      stage,
      release: structuredClone(installerRemote),
      startedAt: "2026-08-14T05:00:01Z",
      updatedAt: "2026-08-14T05:00:02Z",
      progress: null,
      cancellable: stage === "checking",
      result: null,
      error: null,
    });
    const calls: FeatureFixtureCall[] = [];
    let nextCallbackId = 1;
    const authAccountStates = new Map<string, "logged_in" | "logged_out">([
      ["claude-code", "logged_out"],
    ]);
    const authProviders = new Map<
      string,
      Array<{ providerId: string; label: string }>
    >([
      [
        "opencode",
        [
          {
            providerId: `p1:${"a".repeat(32)}`,
            label: "OpenAI",
          },
        ],
      ],
    ]);
    const authSessions = new Map<
      string,
      {
        snapshot: Record<string, unknown>;
        polls: number;
      }
    >();
    const authObservation = (agentId: string): Record<string, unknown> => {
      const base = {
        contractVersion: 1,
        agentId,
        checkedAt: "2026-08-30T00:00:00Z",
      };
      if (agentId === "claude-code") {
        return {
          kind: "account",
          ...base,
          ownership: "agent_owned",
          authority: "verified",
          state: authAccountStates.get(agentId) ?? "logged_out",
          allowedIntents: ["login", "logout"],
          reasonCodes: [],
        };
      }
      if (agentId === "opencode") {
        const providers = authProviders.get(agentId) ?? [];
        return {
          kind: "provider_connections",
          ...base,
          ownership: "provider_owned",
          authority: "verified",
          state: providers.length === 0 ? "empty" : "configured",
          providers: structuredClone(providers),
          allowedIntents: ["connect_provider", "logout"],
          reasonCodes: [],
        };
      }
      if (agentId === "codex") {
        return {
          kind: "fyagent_managed",
          ...base,
          ownership: "fyagent_managed",
          authority: "verified",
          destination: "auth_center",
          allowedIntents: [],
          reasonCodes: ["managed_by_auth_center"],
        };
      }
      if (
        ["grokbuild", "omp", "qoderwork", "trae-work", "workbuddy"].includes(
          agentId,
        )
      ) {
        return {
          kind: "handoff_only",
          ...base,
          ownership: "agent_owned",
          authority: "unverified",
          allowedIntents: ["login", "logout"],
          reasonCodes: ["handoff_only"],
        };
      }
      return {
        kind: "unavailable",
        ...base,
        ownership: "unavailable",
        authority: "unavailable",
        allowedIntents: [],
        reasonCodes: ["auth_observer_unavailable"],
      };
    };

    const delay = async (milliseconds = 0) => {
      if (milliseconds <= 0) return;
      await new Promise<void>((resolve) => {
        window.setTimeout(resolve, milliseconds);
      });
    };
    const digest = (value: string) => value.repeat(64);
    const changePlanNow = () => Math.floor(Date.now() / 1000);
    const upsertAdapter = {
      adapterId: "codex_provider_upsert_and_switch",
      adapterVersion: "1",
      operationType: "codex_provider_upsert_and_switch",
      phases: ["precheck", "snapshot", "managed_write", "readback", "finalize"],
      readSet: [
        "provider_db_current",
        "device_current",
        "target_definition",
        "codex_live_projection",
      ],
      writeSet: [
        "provider_db_current",
        "device_current",
        "codex_live_projection",
      ],
      idempotencyScope: "plan",
      cancelMode: "before_managed_write",
      compensationMode: "writer_owned_rollback",
      faultPoints: [
        "before_managed_write",
        "after_managed_write_before_record",
      ],
    };
    // Native summaries expose this allowlist only. Do not stash the upsert
    // request or infer confirmed settings from the selected provider ID.
    const publicConnection = (request: Record<string, unknown>) => ({
      baseUrl: String(request.baseUrl).trim(),
      modelId: String(request.modelId).trim(),
      protocol: request.protocol,
    });
    let codexConnection: ReturnType<typeof publicConnection> | undefined;
    let upsertPlan: Record<string, unknown> | null = null;
    let switchPlan: Record<string, unknown> | null = null;
    let changeJob: Record<string, unknown> | null = null;
    const makeUpsertPlan = (name: string) => {
      const createdAt = changePlanNow();
      return {
        planId: "plan-codex-upsert",
        operation: "codex_provider_upsert_and_switch",
        targetProviderId: "fyagent-v2-quick-setup-codex",
        targetProviderName: name,
        planDigest: digest("a"),
        baselineDigest: digest("b"),
        dbBaselineProviderId: null,
        deviceBaselineProviderId: currentProviderIds.codex ?? null,
        secretCapability: "no_new_credential_material",
        createdAt,
        expiresAt: createdAt + 900,
        status: "ready",
        adapter: upsertAdapter,
        currentProviderCode: "current_mixed",
        targetProviderCode: providers.codex?.["fyagent-v2-quick-setup-codex"]
          ? "quick_setup_update"
          : "quick_setup_create",
        restartExpectation: "recommended",
        risks: [
          { code: "local_configuration_write", severity: "notice" },
          { code: "save_provider_then_set_current", severity: "notice" },
        ],
        evidenceNote: "usage_not_observed",
      };
    };
    const workBuddyAdapter = {
      adapterId: "workbuddy_models_save",
      adapterVersion: "1",
      operationType: "workbuddy_models_save",
      phases: ["precheck", "snapshot", "managed_write", "readback", "finalize"],
      readSet: ["work_buddy_models_config", "work_buddy_backup"],
      writeSet: ["work_buddy_models_config", "work_buddy_backup"],
      idempotencyScope: "plan",
      cancelMode: "before_managed_write",
      compensationMode: "writer_owned_rollback",
      faultPoints: [
        "before_managed_write",
        "after_managed_write_before_record",
      ],
    };
    const makeWorkBuddyPlan = (overwrite: boolean) => {
      const createdAt = changePlanNow();
      return {
        planId: "plan-workbuddy-save",
        operation: "workbuddy_models_save",
        targetProviderId: "fyagent-v2-workbuddy-models",
        targetProviderName: "https://workbuddy.example.test/v1",
        planDigest: digest("c"),
        baselineDigest: digest("d"),
        dbBaselineProviderId: null,
        deviceBaselineProviderId: null,
        secretCapability: "no_new_credential_material",
        createdAt,
        expiresAt: createdAt + 900,
        status: "ready",
        adapter: workBuddyAdapter,
        currentProviderCode: "object_root",
        targetProviderCode: "object_root",
        restartExpectation: "not_required",
        risks: overwrite
          ? [
              { code: "local_configuration_write", severity: "notice" },
              {
                code: "existing_model_ids_will_be_updated",
                severity: "warning",
              },
            ]
          : [{ code: "local_configuration_write", severity: "notice" }],
        evidenceNote: "usage_not_observed",
      };
    };
    const makeWorkBuddyJob = (failed: boolean) => ({
      jobId: "job-workbuddy-save",
      executionId: "job-workbuddy-save",
      planId: "plan-workbuddy-save",
      idempotencyKey: "plan-workbuddy-save",
      targetProviderId: "fyagent-v2-workbuddy-models",
      revision: 5,
      eventSeq: 5,
      status: failed ? "failed" : "succeeded",
      resultCode: failed ? "writer_failed_baseline_restored" : "applied",
      adapterErrorCode: failed ? "writer_failed" : null,
      steps: failed
        ? [
            { kind: "precheck", status: "succeeded", code: "ok" },
            { kind: "snapshot", status: "succeeded", code: "ok" },
            { kind: "managed_write", status: "compensated", code: "ok" },
            { kind: "readback", status: "succeeded", code: "ok" },
            { kind: "finalize", status: "succeeded", code: "ok" },
          ]
        : [
            { kind: "precheck", status: "succeeded", code: "ok" },
            { kind: "snapshot", status: "succeeded", code: "ok" },
            { kind: "managed_write", status: "succeeded", code: "ok" },
            { kind: "readback", status: "succeeded", code: "ok" },
            { kind: "finalize", status: "succeeded", code: "ok" },
          ],
      resources: [
        { kind: "work_buddy_models_config", status: "matched", code: "ok" },
        { kind: "work_buddy_backup", status: "matched", code: "ok" },
      ],
      partialResult: failed
        ? {
            succeededSteps: ["precheck", "snapshot", "readback", "finalize"],
            compensatedSteps: ["managed_write"],
            unverifiedSteps: [],
            remainingEffects: [],
            manualActions: [],
          }
        : {
            succeededSteps: [
              "precheck",
              "snapshot",
              "managed_write",
              "readback",
              "finalize",
            ],
            compensatedSteps: [],
            unverifiedSteps: [],
            remainingEffects: [],
            manualActions: [],
          },
      events: [
        { sequence: 1, phase: "precheck", reasonCode: "ok", createdAt: 1 },
        { sequence: 2, phase: "snapshot", reasonCode: "ok", createdAt: 2 },
        {
          sequence: 3,
          phase: "managed_write",
          reasonCode: failed ? "writer_owned_rollback_confirmed" : "ok",
          createdAt: 3,
        },
        { sequence: 4, phase: "readback", reasonCode: "ok", createdAt: 4 },
        { sequence: 5, phase: "finalize", reasonCode: "ok", createdAt: 5 },
      ],
      restartRequirement: "not_required",
      usageEvidence: "not_observed",
      recoveryState: failed ? "succeeded" : "not_needed",
      diagnosticCode: null,
      liveConfigChanged: false,
      createdAt: 1,
      updatedAt: 5,
    });
    const makeTerminalJob = (failed: boolean) => ({
      jobId: "job-codex-upsert",
      executionId: "job-codex-upsert",
      planId: "plan-codex-upsert",
      idempotencyKey: "plan-codex-upsert",
      targetProviderId: "fyagent-v2-quick-setup-codex",
      revision: 5,
      eventSeq: 5,
      status: failed ? "failed" : "succeeded",
      resultCode: failed ? "writer_failed_baseline_restored" : "applied",
      adapterErrorCode: failed ? "writer_failed" : null,
      steps: failed
        ? [
            { kind: "precheck", status: "succeeded", code: "ok" },
            { kind: "snapshot", status: "succeeded", code: "ok" },
            {
              kind: "managed_write",
              status: "failed",
              code: "writer_failed",
            },
            { kind: "readback", status: "skipped", code: "skipped" },
            { kind: "finalize", status: "skipped", code: "skipped" },
          ]
        : [
            { kind: "precheck", status: "succeeded", code: "ok" },
            { kind: "snapshot", status: "succeeded", code: "ok" },
            { kind: "managed_write", status: "succeeded", code: "ok" },
            { kind: "readback", status: "succeeded", code: "ok" },
            { kind: "finalize", status: "succeeded", code: "ok" },
          ],
      resources: [
        { kind: "provider_db_current", status: "matched", code: "ok" },
        { kind: "device_current", status: "matched", code: "ok" },
        { kind: "target_definition", status: "matched", code: "ok" },
        { kind: "codex_live_projection", status: "matched", code: "ok" },
      ],
      partialResult: failed
        ? {
            succeededSteps: ["precheck", "snapshot"],
            compensatedSteps: ["managed_write"],
            unverifiedSteps: [],
            remainingEffects: [],
            manualActions: [],
          }
        : {
            succeededSteps: [
              "precheck",
              "snapshot",
              "managed_write",
              "readback",
              "finalize",
            ],
            compensatedSteps: [],
            unverifiedSteps: [],
            remainingEffects: [],
            manualActions: [],
          },
      events: [
        { sequence: 1, phase: "precheck", reasonCode: "ok", createdAt: 1 },
        { sequence: 2, phase: "snapshot", reasonCode: "ok", createdAt: 2 },
        {
          sequence: 3,
          phase: "managed_write",
          reasonCode: failed ? "writer_failed" : "ok",
          createdAt: 3,
        },
        {
          sequence: 4,
          phase: "readback",
          reasonCode: failed ? "skipped" : "ok",
          createdAt: 4,
        },
        {
          sequence: 5,
          phase: "finalize",
          reasonCode: failed ? "skipped" : "ok",
          createdAt: 5,
        },
      ],
      restartRequirement: failed ? "unknown" : "recommended",
      usageEvidence: "not_observed",
      recoveryState: failed ? "succeeded" : "not_needed",
      diagnosticCode: null,
      liveConfigChanged: !failed,
      createdAt: 1,
      updatedAt: 5,
    });

    const managedAuthAccountIds = {
      openai: `ma1:${"1".repeat(32)}`,
      xai: `ma1:${"2".repeat(32)}`,
    } as const;
    const managedAuthConnectionIds = {
      codex: `mc1:${"3".repeat(32)}`,
      proxy: `mc1:${"4".repeat(32)}`,
      grok: `mc1:${"5".repeat(32)}`,
      opencode: `mc1:${"6".repeat(32)}`,
    } as const;
    const managedRevision = (value: string) => `mr1:${value.repeat(64)}`;
    const managedNow = "2026-09-03T08:00:00Z";
    const managedAuthOverview = {
      contractVersion: 1,
      checkedAt: managedNow,
      providers: [
        {
          provider: "openai",
          available: true,
          loginMethods: ["browser_loopback", "device_code"],
          consumers: ["codex", "opencode", "fyagent_proxy"],
          reasonCodes: [],
        },
        {
          provider: "xai",
          available: true,
          loginMethods: ["device_code"],
          consumers: ["grokbuild", "opencode", "fyagent_proxy"],
          reasonCodes: [],
        },
        {
          provider: "github_copilot",
          available: true,
          loginMethods: ["device_code"],
          consumers: ["opencode", "fyagent_proxy"],
          reasonCodes: [],
        },
      ],
      accounts: [
        {
          accountId: managedAuthAccountIds.openai,
          revision: managedRevision("a"),
          provider: "openai",
          login: "browser-fixture@example.com",
          displayName: "Browser Fixture",
          health: "ready",
          proxyReady: true,
          billingIdentity: {
            workspaceLabel: "1000aaaa",
            memberTag: managedAuthAccountIds.openai.slice(-8),
          },
          isDefault: true,
          lastAuthenticatedAt: "2026-09-03T07:30:00Z",
          connectedConsumerCount: 2,
          planSummary: "ChatGPT Plus",
          quotaSummary: "额度正常",
          allowedActions: ["reauthenticate", "refresh", "remove"],
          reasonCodes: [],
        },
        {
          accountId: managedAuthAccountIds.xai,
          revision: managedRevision("c"),
          provider: "xai",
          login: "browser-xai@example.com",
          displayName: null,
          health: "ready",
          proxyReady: true,
          billingIdentity: {
            workspaceLabel: "2000bbbb",
            memberTag: managedAuthAccountIds.xai.slice(-8),
          },
          isDefault: true,
          lastAuthenticatedAt: "2026-09-02T20:00:00Z",
          connectedConsumerCount: 2,
          planSummary: null,
          quotaSummary: null,
          allowedActions: ["reauthenticate", "refresh", "remove"],
          reasonCodes: [],
        },
      ],
      connections: [
        {
          connectionId: managedAuthConnectionIds.codex,
          revision: managedRevision("b"),
          consumer: "codex",
          targetId: "target:codex:browser",
          targetLabel: "Codex",
          provider: "openai",
          accountId: managedAuthAccountIds.openai,
          authStatus: "connected",
          credentialManager: "codex",
          requestMode: "third_party_api",
          requestProviderLabel: "DeepSeek API",
          officialSessionPreserved: true,
          pendingRestart: false,
          allowedActions: [
            "switch_account",
            "disconnect",
            "refresh",
            "switch_to_official",
            "open_consumer",
          ],
          checkedAt: managedNow,
          reasonCodes: [],
        },
        {
          connectionId: managedAuthConnectionIds.proxy,
          revision: managedRevision("d"),
          consumer: "fyagent_proxy",
          targetId: null,
          targetLabel: null,
          provider: "openai",
          accountId: managedAuthAccountIds.openai,
          authStatus: "connected",
          credentialManager: "fyagent",
          requestMode: "official_subscription",
          requestProviderLabel: "OpenAI / Codex 订阅",
          officialSessionPreserved: null,
          pendingRestart: false,
          allowedActions: ["switch_account", "disconnect", "refresh"],
          checkedAt: managedNow,
          reasonCodes: [],
        },
        {
          connectionId: managedAuthConnectionIds.grok,
          revision: managedRevision("e"),
          consumer: "grokbuild",
          targetId: "target:grokbuild:browser",
          targetLabel: "Grok Build",
          provider: "xai",
          accountId: managedAuthAccountIds.xai,
          authStatus: "connected",
          credentialManager: "grokbuild",
          requestMode: "official_subscription",
          requestProviderLabel: "xAI 官方账号",
          officialSessionPreserved: null,
          pendingRestart: false,
          allowedActions: ["disconnect", "refresh", "open_consumer"],
          checkedAt: managedNow,
          reasonCodes: [],
        },
        {
          connectionId: managedAuthConnectionIds.opencode,
          revision: managedRevision("f"),
          consumer: "opencode",
          targetId: "target:opencode:browser",
          targetLabel: "OpenCode Desktop",
          provider: "xai",
          accountId: managedAuthAccountIds.xai,
          authStatus: "connected",
          credentialManager: "opencode",
          requestMode: "provider_connections",
          requestProviderLabel:
            fixtureOptions.authSummaryScenario === "mixed"
              ? null
              : "xAI Provider",
          officialSessionPreserved: null,
          pendingRestart: false,
          allowedActions: [
            "switch_account",
            "disconnect",
            "refresh",
            "open_consumer",
          ],
          checkedAt: managedNow,
          reasonCodes: [],
        },
      ],
      activeSessions: [] as Array<Record<string, unknown>>,
      reasonCodes: [],
    };
    if (fixtureOptions.authSummaryScenario === "mixed") {
      const original = managedAuthOverview.connections[0];
      managedAuthOverview.connections = [
        ...managedAuthOverview.connections,
        {
          ...original,
          connectionId: `mc1:${"7".repeat(32)}`,
          revision: managedRevision("7"),
          targetId: "target:codex:saved",
          targetLabel: "已保存位置",
          authStatus: "disconnected",
        },
        {
          ...original,
          connectionId: `mc1:${"8".repeat(32)}`,
          revision: managedRevision("8"),
          targetId: "target:codex:checking",
          targetLabel: "检查中位置",
          authStatus: "checking",
        },
      ];
      managedAuthOverview.connections[1].pendingRestart = true;
      managedAuthOverview.connections[1].authStatus = "pending_restart";
      managedAuthOverview.connections[2].authStatus = "requires_reauth";
      managedAuthOverview.connections[3].authStatus = "unavailable";
      managedAuthOverview.connections[3].requestMode = "unknown";
    }
    const managedAuthSessions = new Map<
      string,
      { snapshot: Record<string, unknown>; polls: number }
    >();
    const managedMutation = () => ({
      contractVersion: 1,
      operationId: crypto.randomUUID(),
      outcome: "completed",
      overview: structuredClone(managedAuthOverview),
      pendingRestartConsumers: [],
      reasonCode: null,
    });
    const experimentalRiskVersion = "2026-04-v1";
    const experimentalProviders = ["openai", "xai"] as const;
    const experimentalTargets = [
      "codex",
      "claude",
      "grokbuild",
      "opencode",
      "workbuddy",
    ] as const;
    let experimentalSubscriptionsVisible = false;
    let experimentalConsentSequence = 0;
    const experimentalConsents = new Map<
      string,
      {
        provider: (typeof experimentalProviders)[number];
        target: (typeof experimentalTargets)[number];
        accountId: string;
        riskVersion: string;
      }
    >();
    const experimentalBindings = new Map<
      (typeof experimentalTargets)[number],
      {
        target: (typeof experimentalTargets)[number];
        provider: (typeof experimentalProviders)[number];
        status: "active" | "paused" | "unknown";
      }
    >();
    const experimentalCapabilities = experimentalProviders.flatMap((provider) =>
      experimentalTargets.map((target) => ({
        provider,
        target,
        policy: "opt_in_with_consent" as const,
      })),
    );
    const experimentalSubscriptionsSnapshot = () => ({
      visible: experimentalSubscriptionsVisible,
      riskVersion: experimentalRiskVersion,
      capabilities: structuredClone(experimentalCapabilities),
    });
    const experimentalProviderForAccount = (
      accountId: unknown,
    ): (typeof experimentalProviders)[number] | null =>
      accountId === managedAuthAccountIds.openai
        ? "openai"
        : accountId === managedAuthAccountIds.xai
          ? "xai"
          : null;
    const nextExperimentalConsentId = () => {
      experimentalConsentSequence += 1;
      return `44444444-4444-4444-8444-${String(experimentalConsentSequence).padStart(12, "0")}`;
    };
    const hasValidExperimentalConsent = (
      consentId: unknown,
      provider: (typeof experimentalProviders)[number] | null,
      target: (typeof experimentalTargets)[number],
      accountId: unknown,
    ) => {
      if (
        !experimentalSubscriptionsVisible ||
        !provider ||
        typeof consentId !== "string"
      ) {
        return false;
      }
      const consent = experimentalConsents.get(consentId);
      return Boolean(
        consent &&
          consent.provider === provider &&
          consent.target === target &&
          consent.accountId === accountId &&
          consent.riskVersion === experimentalRiskVersion,
      );
    };

    window.__FYAGENT_FEATURE_FIXTURE__ = {
      calls,
      assignments: { skills, servers: mcpServers },
      assignmentState: () => ({
        pendingOperationIds: Array.from(inbox.keys()),
        previewOperationIds: Array.from(previews.keys()),
      }),
      releaseProviderWrite,
      releaseAgentAuth: () => {
        agentAuthHeld = false;
      },
    };
    window.__TAURI_EVENT_PLUGIN_INTERNALS__ = {
      unregisterListener: () => undefined,
    };
    window.__TAURI_INTERNALS__ = {
      metadata: {
        currentWindow: { label: "main" },
        currentWebview: { label: "main", windowLabel: "main" },
      },
      transformCallback: () => nextCallbackId++,
      invoke: async (
        command: string,
        payload: Record<string, unknown> = {},
      ) => {
        calls.push({
          command,
          payload: structuredClone(payload),
        });
        switch (command) {
          case "get_providers":
            return structuredClone(aggregationProviders[String(payload.app)]);
          case "get_current_provider":
            return currentProviderIds[String(payload.app)];
          case "switch_provider":
            currentProviderIds[String(payload.app)] = String(payload.id);
            return { warnings: [] };
          case "switch_provider_with_result":
            currentProviderIds[String(payload.app)] = String(payload.id);
            return {
              value: { warnings: [] },
              liveConfigChanged: true,
              app: String(payload.app),
              warningCodes: [],
              snapshotId: "snap-browser-switch",
            };
          case "add_provider":
          case "update_provider": {
            const app = String(payload.app);
            const provider = structuredClone(payload.provider) as Record<
              string,
              unknown
            >;
            const id = String(provider.id);
            aggregationProviders[app][id] = provider;
            providers[app][id] = { id, name: provider.name };
            return true;
          }
          case "add_provider_with_result":
          case "update_provider_with_result": {
            const app = String(payload.app);
            const provider = structuredClone(payload.provider) as Record<
              string,
              unknown
            >;
            const id = String(provider.id);
            aggregationProviders[app][id] = provider;
            providers[app][id] = { id, name: provider.name };
            return {
              value: true,
              liveConfigChanged: false,
              app,
              warningCodes: [],
              snapshotId: "snap-browser-provider-save",
            };
          }
          case "delete_provider": {
            const app = String(payload.app);
            const id = String(payload.id);
            delete aggregationProviders[app][id];
            delete providers[app][id];
            stackMembers[app].delete(id);
            return true;
          }
          case "get_app_mode": {
            const app = String(payload.appType);
            return {
              mode: appModes[app],
              attached: appModes[app] !== "direct",
              routeProviderId: routeProviderIds[app],
              directProviderId: currentProviderIds[app],
            };
          }
          case "get_proxy_stack": {
            const app = String(payload.appType);
            return {
              active: appModes[app] === "stack",
              members: [...stackMembers[app]].map((providerId) => ({
                providerId,
                modelIds: [`ccs-${providerId}/fixture-model`],
                route: providerId === routeProviderIds[app],
              })),
              ...(app === "codex"
                ? { staleClients: { daemon: staleDaemon, others: false } }
                : {}),
            };
          }
          case "set_proxy_takeover_for_app": {
            const app = String(payload.appType);
            if (app === "opencode" && payload.enabled === false) {
              openCodeSubscription = null;
              for (const [id, consent] of experimentalConsents) {
                if (consent.target === "opencode")
                  experimentalConsents.delete(id);
              }
              experimentalBindings.delete("opencode");
              return null;
            }
            appModes[app] = payload.enabled
              ? payload.stack
                ? "stack"
                : "route"
              : "direct";
            if (payload.route) routeProviderIds[app] = String(payload.route);
            if (appModes[app] === "stack") {
              stackMembers[app].add(routeProviderIds[app]);
            }
            staleDaemon = app === "codex";
            return null;
          }
          case "set_proxy_route": {
            const app = String(payload.appType);
            routeProviderIds[app] = String(payload.providerId);
            if (appModes[app] === "stack")
              stackMembers[app].add(String(payload.providerId));
            return null;
          }
          case "set_proxy_stack_member": {
            const app = String(payload.appType);
            if (payload.enabled)
              stackMembers[app].add(String(payload.providerId));
            else stackMembers[app].delete(String(payload.providerId));
            staleDaemon = app === "codex";
            return null;
          }
          case "adopt_codex_stack_catalog":
            return null;
          case "restart_codex_app_server_daemon":
            staleDaemon = false;
            return "restarted";
          case "update_tray_menu":
            return null;
          case "fetch_models_for_config":
            return [{ id: "gpt-fixture" }, { id: "gpt-fixture-second" }];
          case "managed_auth_get_overview":
            return structuredClone(managedAuthOverview);
          case "managed_auth_get_account_quota": {
            const accountId = String(payload.accountId);
            const account = (
              managedAuthOverview.accounts as Array<{
                accountId: string;
                provider: string;
              }>
            ).find((item) => item.accountId === accountId);
            if (
              !account ||
              (account.provider !== "openai" && account.provider !== "xai")
            ) {
              throw {
                contractVersion: 1,
                reasonCode: "provider_not_supported",
              };
            }
            return {
              contractVersion: 1,
              accountId,
              provider: account.provider,
              checkedAt: "2026-09-03T08:01:00Z",
              status: "available",
              reasonCode: null,
              windows: [
                {
                  windowId: "five_hour",
                  remainingPercent: 88,
                  resetsAt: "2026-09-03T13:00:00Z",
                },
              ],
            };
          }
          case "managed_auth_start_login": {
            const request = payload.request as {
              provider: "openai" | "xai" | "github_copilot";
              purpose: "save_only" | "connect_consumer" | "reauthenticate";
              consumer: string | null;
              method: "browser_loopback" | "device_code";
              accountId: string | null;
            };
            const sessionId = crypto.randomUUID();
            const host =
              request.provider === "openai"
                ? "auth.openai.com"
                : request.provider === "xai"
                  ? "auth.x.ai"
                  : "github.com";
            const snapshot: Record<string, unknown> = {
              contractVersion: 1,
              sessionId,
              provider: request.provider,
              purpose: request.purpose,
              consumer: request.consumer,
              method: request.method,
              stage:
                request.method === "browser_loopback"
                  ? "opening_browser"
                  : "awaiting_user",
              canCancel: true,
              canRetry: false,
              canSwitchToDeviceCode:
                request.provider === "openai" &&
                request.method === "browser_loopback",
              officialHost: host,
              userCode:
                request.method === "device_code" ? "BROWSER-2026" : null,
              verificationUri:
                request.method === "device_code"
                  ? request.provider === "openai"
                    ? "https://auth.openai.com/codex/device"
                    : request.provider === "xai"
                      ? "https://auth.x.ai/device"
                      : "https://github.com/login/device"
                  : null,
              expiresAt:
                request.method === "device_code"
                  ? "2026-09-03T08:15:00Z"
                  : null,
              accountId: request.accountId,
              connectionId: null,
              reasonCode: null,
              terminal: false,
            };
            managedAuthSessions.set(sessionId, { snapshot, polls: 0 });
            managedAuthOverview.activeSessions = [structuredClone(snapshot)];
            return structuredClone(snapshot);
          }
          case "managed_auth_get_login_session": {
            const record = managedAuthSessions.get(String(payload.sessionId));
            if (!record)
              throw new Error("fixture managed auth session not found");
            record.polls += 1;
            return structuredClone(record.snapshot);
          }
          case "managed_auth_cancel_login": {
            const record = managedAuthSessions.get(String(payload.sessionId));
            if (!record)
              throw new Error("fixture managed auth session not found");
            record.snapshot = {
              ...record.snapshot,
              stage: "cancelled",
              canCancel: false,
              canSwitchToDeviceCode: false,
              reasonCode: "cancelled",
              terminal: true,
            };
            managedAuthOverview.activeSessions = [];
            return structuredClone(record.snapshot);
          }
          case "managed_auth_reopen_login": {
            const record = managedAuthSessions.get(String(payload.sessionId));
            if (!record)
              throw new Error("fixture managed auth session not found");
            return structuredClone(record.snapshot);
          }
          case "managed_auth_switch_login_method": {
            const record = managedAuthSessions.get(String(payload.sessionId));
            if (!record)
              throw new Error("fixture managed auth session not found");
            record.snapshot = {
              ...record.snapshot,
              method: "device_code",
              stage: "awaiting_user",
              canSwitchToDeviceCode: false,
              userCode: "BROWSER-2026",
              verificationUri: "https://auth.openai.com/codex/device",
              expiresAt: "2026-09-03T08:15:00Z",
            };
            managedAuthOverview.activeSessions = [
              structuredClone(record.snapshot),
            ];
            return structuredClone(record.snapshot);
          }
          case "managed_auth_set_default_account":
          case "managed_auth_apply_connection_action":
            return managedMutation();
          case "managed_auth_preview_connection_action": {
            const request = payload.request as {
              connectionId: string;
              expectedRevision: string;
              action: string;
              accountId: string | null;
            };
            return {
              contractVersion: 1,
              previewId: "323e4567-e89b-42d3-a456-426614174000",
              ...request,
              writeTargets: [
                {
                  path: "~/.codex/auth.json",
                  backupPath: "~/.codex/auth.json.fyagent.backup",
                  exists: true,
                },
              ],
              preservedPaths: ["~/.codex/config.toml"],
              canApply: true,
              reasonCodes: [],
            };
          }
          case "managed_auth_preview_account_removal": {
            const request = payload.request as {
              accountId: string;
              expectedRevision: string;
            };
            return {
              contractVersion: 1,
              previewId: `mp1:${"7".repeat(32)}`,
              accountId: request.accountId,
              expectedRevision: request.expectedRevision,
              disconnects: [],
              preserved: [],
              canApply: true,
              reasonCodes: [],
            };
          }
          case "managed_auth_remove_account":
            return managedMutation();
          case "get_agent_catalog":
            if (fixtureOptions.catalogFailure) {
              throw new Error("fixture catalog unavailable");
            }
            return structuredClone(catalog);
          case "get_external_agent_status":
            return {
              agentId: payload.agentId,
              detected: null,
              running: null,
              version: null,
              installSource: null,
              capabilities: [
                {
                  id: "app.detect",
                  state: "unverified",
                  reasonCode: "trusted_runtime_identity_unavailable",
                },
                {
                  id: "app.launch",
                  state: "unverified",
                  reasonCode: "trusted_runtime_identity_unavailable",
                },
              ],
            };
          case "launch_external_agent":
            return {
              agentId: payload.agentId,
              destination: payload.destination,
              state: "unverified",
              reasonCode: "trusted_runtime_identity_unavailable",
            };
          case "get_qoderwork_hooks":
            return {
              revision: qoderHooksRevision,
              exists: qoderHookGroups.length > 0,
              groups: structuredClone(qoderHookGroups),
              restartRequired: true,
              supportedStructure: true,
            };
          case "save_qoderwork_hooks": {
            const request = payload.request as Record<string, unknown>;
            qoderHookGroups = structuredClone(
              (request.groups as Array<Record<string, unknown>>) ?? [],
            );
            qoderHooksRevision = "fixture-qoder-hooks-revision-2";
            return {
              state: "saved",
              snapshot: {
                revision: qoderHooksRevision,
                exists: true,
                groups: structuredClone(qoderHookGroups),
                restartRequired: true,
                supportedStructure: true,
              },
            };
          }
          case "validate_external_mcp_config": {
            const config = payload.config as {
              mcpServers?: Record<string, Record<string, unknown>>;
            };
            const findings = Object.entries(config.mcpServers ?? {}).map(
              ([serverId, server]) => ({
                serverId,
                transport: "url" in server ? "http" : "stdio",
                reasonCodes: ["TRAE_MCP_SERVER_VALID"],
                executableAvailable: "url" in server ? null : true,
                hasSecrets: "env" in server || "headers" in server,
              }),
            );
            const redactedServers = Object.fromEntries(
              Object.entries(config.mcpServers ?? {}).map(
                ([serverId, server]) => [
                  serverId,
                  {
                    ...server,
                    ...(server.env ? { env: { REDACTED: "<redacted>" } } : {}),
                    ...(server.headers
                      ? { headers: { REDACTED: "<redacted>" } }
                      : {}),
                  },
                ],
              ),
            );
            return {
              agentId: payload.agentId,
              valid: true,
              findings,
              redactedTemplate: { mcpServers: redactedServers },
            };
          }
          case "validate_traework_model_config":
            return {
              requestId: traeRequestId,
              state: "valid",
              reasonCode: "TRAE_MODEL_CONFIG_VALID",
              durationBucket: "lt_1s",
              statusClass: null,
            };
          case "test_traework_model_endpoint":
            return {
              requestId: payload.requestId,
              state: "reachable",
              reasonCode: "TRAE_ENDPOINT_REACHABLE",
              durationBucket: "1s_to_3s",
              statusClass: "2xx",
            };
          case "cancel_traework_model_endpoint":
            return { requestId: payload.requestId, cancelled: true };
          case "get_traework_model_ids":
            return {
              modelIds: ["fixture-model"],
              revision: "fixture-trae-revision",
              truncated: false,
            };
          case "get_opencode_model_snapshot":
            if (fixtureOptions.opencodeSavedProvider) {
              return {
                selectedModel: "vibekey/grok-4.6",
                providers: [
                  {
                    id: "vibekey",
                    name: "VibeKey",
                    editable: true,
                    modelIds: [...openCodeSavedModelIds],
                  },
                ],
                revision: openCodeSavedRevision,
                path: "~/.config/opencode/opencode.json",
                backupPath: "~/.config/opencode/opencode.json.backup",
                exists: true,
              };
            }
            return {
              selectedModel: openCodeSubscription
                ? `${openCodeSubscription.id}/${openCodeSubscription.modelIds[0]}`
                : null,
              providers: openCodeSubscription
                ? [structuredClone(openCodeSubscription)]
                : [],
              revision: openCodeSubscription
                ? "fixture-opencode-revision"
                : null,
              path: "~/.config/opencode/opencode.json",
              backupPath: "~/.config/opencode/opencode.json.backup",
              exists: true,
            };
          case "fetch_opencode_provider_models":
            if (fixtureOptions.opencodeSavedProvider) {
              return {
                models: [
                  { id: "grok-4.5" },
                  { id: "grok-4.6" },
                  { id: "grok-4.7" },
                  { id: "grok-imagine-image" },
                ],
                truncated: false,
              };
            }
            return {
              models: [{ id: "fixture-opencode-model" }],
              truncated: false,
            };
          case "save_opencode_models":
            if (fixtureOptions.opencodeSavedProvider) {
              const request = payload.request as {
                selectedModelIds: string[];
              };
              const previousCount = openCodeSavedModelIds.length;
              openCodeSavedModelIds = [
                ...new Set([
                  ...openCodeSavedModelIds,
                  ...request.selectedModelIds,
                ]),
              ];
              openCodeSavedRevision = "fixture-vibekey-revision-2";
              return {
                state: "saved",
                revision: openCodeSavedRevision,
                modelCount: openCodeSavedModelIds.length,
                createdEntries: openCodeSavedModelIds.length - previousCount,
                updatedEntries: 0,
              };
            }
            return {
              state: "saved",
              revision: "fixture-opencode-revision",
              modelCount: 1,
              createdEntries: 1,
              updatedEntries: 0,
            };
          case "codex_desktop_get_local_status":
            return structuredClone(installerLocal);
          case "codex_desktop_check_latest":
            return structuredClone(installerRemote);
          case "codex_desktop_get_job":
            return structuredClone(installerJob);
          case "codex_desktop_start_install":
            installerJob = makeInstallerJob("checking");
            return structuredClone(installerJob);
          case "codex_desktop_cancel_install":
            installerJob = makeInstallerJob("cancelled");
            return structuredClone(installerJob);
          case "codex_desktop_launch":
          case "codex_desktop_open_log_directory":
            return undefined;
          case "get_workbuddy_status":
            if (fixtureOptions.observationFailure === "workbuddy") {
              throw {
                code: "WORKBUDDY_CONFIG_READ_FAILED",
                messageKey: "workbuddy.error.configReadFailed",
                details: {},
              };
            }
            return {
              path: "~/.workbuddy/models.json",
              backupPath: "~/.workbuddy/models.json.backup",
              exists: true,
              modelCount: workBuddyModelIds.length,
              revision: workBuddyRevision,
              backupExists: true,
              format: "objectRoot",
            };
          case "get_workbuddy_model_ids":
            return {
              ids: structuredClone(workBuddyModelIds),
              revision: workBuddyRevision,
            };
          case "fetch_workbuddy_models":
            return {
              models: ["fixture-model-alpha", "fixture-model-beta"],
              truncated: false,
            };
          case "save_workbuddy_models": {
            await delay(fixtureOptions.workBuddyWriteDelayMs);
            workBuddySaveAttempts += 1;
            if (fixtureOptions.workBuddySave === "failure") {
              throw {
                code: "WORKBUDDY_CONFIG_WRITE_FAILED",
                messageKey: "workbuddy.error.configWriteFailed",
                details: {},
              };
            }
            if (fixtureOptions.workBuddySave === "concurrent_modification") {
              return { state: "concurrent_modification" };
            }
            const request = payload.request as
              | Record<string, unknown>
              | undefined;
            if (
              fixtureOptions.workBuddySave === "overwrite_then_saved" &&
              workBuddySaveAttempts === 1
            ) {
              return {
                state: "overwrite_confirmation_required",
                token: "fixture-opaque-overwrite-token",
                existingIds: ["existing-model"],
              };
            }
            if (
              fixtureOptions.workBuddySave === "overwrite_then_saved" &&
              request?.overwriteToken !== "fixture-opaque-overwrite-token"
            ) {
              throw {
                code: "WORKBUDDY_OVERWRITE_TOKEN_INVALID",
                messageKey: "workbuddy.error.overwriteTokenInvalid",
                details: {},
              };
            }
            workBuddyModelIds = [
              ...new Set(
                [
                  ...((request?.selectedModelIds as string[] | undefined) ??
                    []),
                  ...((request?.manualModelIds as string[] | undefined) ?? []),
                ].filter(Boolean),
              ),
            ];
            workBuddyRevision = `fixture-revision-${workBuddySaveAttempts + 1}`;
            return {
              state: "saved",
              revision: workBuddyRevision,
              modelCount: workBuddyModelIds.length,
              createdEntries: workBuddyModelIds.length,
              updatedEntries: 0,
            };
          }
          case "get_experimental_subscriptions":
            return experimentalSubscriptionsSnapshot();
          case "set_experimental_subscriptions_visible": {
            experimentalSubscriptionsVisible = Boolean(payload.visible);
            if (!experimentalSubscriptionsVisible) {
              experimentalConsents.clear();
              for (const binding of experimentalBindings.values()) {
                if (binding.status === "active") binding.status = "paused";
              }
            }
            return experimentalSubscriptionsSnapshot();
          }
          case "accept_experimental_subscription": {
            const request = payload.request as {
              provider: (typeof experimentalProviders)[number];
              target: (typeof experimentalTargets)[number];
              accountId: string;
              riskVersion: string;
            };
            if (request.riskVersion !== experimentalRiskVersion) {
              throw { code: "risk_version_mismatch" };
            }
            if (
              !experimentalSubscriptionsVisible ||
              !experimentalProviders.includes(request.provider) ||
              !experimentalTargets.includes(request.target)
            ) {
              throw { code: "experimental_subscription_policy_blocked" };
            }
            if (
              experimentalProviderForAccount(request.accountId) !==
              request.provider
            ) {
              throw { code: "account_unavailable" };
            }
            for (const [id, consent] of experimentalConsents) {
              if (consent.target === request.target)
                experimentalConsents.delete(id);
            }
            const consentId = nextExperimentalConsentId();
            experimentalConsents.set(consentId, {
              provider: request.provider,
              target: request.target,
              accountId: request.accountId,
              riskVersion: experimentalRiskVersion,
            });
            return {
              consentId,
              riskVersion: experimentalRiskVersion,
            };
          }
          case "list_experimental_subscription_bindings":
            return [...experimentalBindings.values()].map((binding) => ({
              ...binding,
            }));
          case "pause_experimental_subscription": {
            const target = String(
              payload.target,
            ) as (typeof experimentalTargets)[number];
            for (const [id, consent] of experimentalConsents) {
              if (consent.target === target) experimentalConsents.delete(id);
            }
            const existing = experimentalBindings.get(target);
            if (!existing || existing.status !== "active") {
              return { paused: false };
            }
            existing.status = "paused";
            return { paused: true };
          }
          case "disconnect_experimental_subscription": {
            const target = String(
              payload.target,
            ) as (typeof experimentalTargets)[number];
            for (const [id, consent] of experimentalConsents) {
              if (consent.target === target) experimentalConsents.delete(id);
            }
            const existed = experimentalBindings.delete(target);
            if (target === "workbuddy") {
              workBuddySubscriptionSource = null;
            } else if (target === "opencode") {
              openCodeSubscription = null;
            }
            return { disconnected: existed, restored: existed };
          }
          case "get_xai_oauth_models": {
            const scope = payload.scope as
              | {
                  target?: (typeof experimentalTargets)[number];
                  consentId?: string;
                }
              | undefined;
            if (
              !scope?.target ||
              !hasValidExperimentalConsent(
                scope.consentId,
                "xai",
                scope.target,
                payload.accountId,
              )
            ) {
              throw { code: "experimental_subscription_policy_blocked" };
            }
            if (payload.accountId !== managedAuthAccountIds.xai)
              throw { code: "account_unavailable" };
            return [
              { id: "grok-subscription-fixture-1" },
              { id: "grok-subscription-fixture-2" },
            ];
          }
          case "bind_opencode_managed_proxy": {
            const request = payload.request as Record<string, unknown>;
            const provider = experimentalProviderForAccount(request.accountId);
            if (
              !hasValidExperimentalConsent(
                request.consentId,
                provider,
                "opencode",
                request.accountId,
              )
            )
              throw { code: "experimental_subscription_policy_blocked" };
            if (fixtureOptions.xaiBindFailure || !provider)
              throw { code: "account_unavailable" };
            const revision = openCodeSubscription
              ? "fixture-opencode-revision"
              : null;
            if (request.expectedRevision !== revision)
              throw { code: "provider_conflict" };
            const alreadyBound = openCodeSubscription !== null;
            openCodeSubscription = {
              editable: true,
              id: `fyagent-${provider}-opencode-fixture`,
              name: "OpenCode subscription",
              modelIds: [String(request.modelId)],
            };
            experimentalBindings.set("opencode", {
              target: "opencode",
              provider,
              status: "active",
            });
            return {
              providerId: openCodeSubscription.id,
              providerName: openCodeSubscription.name,
              app: "opencode",
              alreadyBound,
              activated: true,
            };
          }
          case "get_proxy_restore_preview": {
            const app = String(payload.app);
            return {
              app,
              enabled: false,
              canRestore: false,
              targets: [],
            };
          }
          case "bind_xai_managed_provider":
          case "bind_managed_proxy_provider": {
            const request = payload.request as Record<string, unknown>;
            const app = String(request.app);
            const providerApp = app === "claude-desktop" ? "claude" : app;
            const provider = experimentalProviderForAccount(request.accountId);
            const target =
              providerApp === "claude" ||
              providerApp === "codex" ||
              providerApp === "grokbuild"
                ? providerApp
                : null;
            if (
              !target ||
              !hasValidExperimentalConsent(
                request.consentId,
                provider,
                target,
                request.accountId,
              )
            )
              throw { code: "experimental_subscription_policy_blocked" };
            if (
              fixtureOptions.xaiBindFailure ||
              (request.accountId !== managedAuthAccountIds.xai &&
                (command !== "bind_managed_proxy_provider" ||
                  request.accountId !== managedAuthAccountIds.openai))
            )
              throw { code: "account_unavailable" };
            const providerId = `subscription-fixture-${app}`;
            const alreadyBound = Boolean(providers[providerApp]?.[providerId]);
            providers[providerApp] ??= {};
            providers[providerApp][providerId] = {
              id: providerId,
              name: `SuperGrok ${app}`,
              modelId: String(request.modelId),
            };
            if (app === "claude" || app === "grokbuild") {
              currentProviderIds[app] = providerId;
              if (provider) {
                experimentalBindings.set(target, {
                  target,
                  provider,
                  status: "active",
                });
              }
            }
            return {
              providerId,
              providerName: `SuperGrok ${app}`,
              app,
              alreadyBound,
              activated: app === "claude" || app === "grokbuild",
            };
          }
          case "get_provider_summary": {
            const app = String(payload.app);
            if (fixtureOptions.observationFailure === app) {
              throw new Error(
                `fixture ${app} Provider observation unavailable`,
              );
            }
            const writeTargets = [
              {
                path: `~/.config/${app}/config`,
                backupPath: `~/.config/${app}/config.fyagent.backup`,
                exists: true,
              },
            ];
            return {
              providers: Object.fromEntries(
                Object.entries(providers[app] ?? {}).map(([id, provider]) => [
                  id,
                  { ...structuredClone(provider), writeTargets },
                ]),
              ),
              currentId: currentProviderIds[app] ?? "",
              writeTargets,
              live: structuredClone(providerLive[app]),
            };
          }
          case "list_recoverable_change_jobs":
            return [];
          case "create_codex_provider_switch_plan": {
            const createdAt = changePlanNow();
            switchPlan = {
              planId: "plan-codex-switch",
              operation: "codex_provider_switch",
              targetProviderId: String(payload.targetProviderId),
              targetProviderName:
                providers.codex?.[String(payload.targetProviderId)]?.name ??
                "Fixture Codex Switch",
              planDigest: digest("c"),
              baselineDigest: digest("d"),
              dbBaselineProviderId: currentProviderIds.codex ?? null,
              deviceBaselineProviderId: currentProviderIds.codex ?? null,
              secretCapability: "no_new_credential_material",
              createdAt,
              expiresAt: createdAt + 900,
              status: "ready",
              adapter: {
                ...upsertAdapter,
                adapterId: "codex_provider_switch",
                operationType: "codex_provider_switch",
              },
              currentProviderCode: "current_mixed",
              targetProviderCode: "existing_provider",
              restartExpectation: "recommended",
              risks: [
                { code: "local_configuration_write", severity: "notice" },
              ],
              evidenceNote: "usage_not_observed",
            };
            return structuredClone(switchPlan);
          }
          case "create_codex_provider_upsert_plan": {
            if (fixtureOptions.holdProviderWrite) await providerWriteGate;
            else await delay(fixtureOptions.providerWriteDelayMs);
            const request = payload.request as
              | Record<string, unknown>
              | undefined;
            codexConnection = request && publicConnection(request);
            upsertPlan = makeUpsertPlan(String(request?.name ?? "Codex"));
            changeJob = null;
            return structuredClone(upsertPlan);
          }
          case "get_workbuddy_subscription_source": {
            if (
              workBuddySubscriptionSource &&
              fixtureOptions.workBuddySubscription === "readback_failed"
            )
              throw new Error("fixture source readback failed");
            const source = workBuddySubscriptionSource
              ? { ...workBuddySubscriptionSource }
              : null;
            if (
              source &&
              fixtureOptions.workBuddySubscription === "wrong_account"
            )
              source.accountId = `ma1:${"3".repeat(32)}`;
            if (
              source &&
              fixtureOptions.workBuddySubscription === "wrong_route"
            )
              source.localBaseUrl = "http://127.0.0.1:15721/other/v1";
            if (
              source &&
              fixtureOptions.workBuddySubscription === "wrong_model"
            )
              source.modelId = "other-model";
            return {
              revision: workBuddyRevision,
              bindingVersion: source?.bindingVersion ?? null,
              source,
            };
          }
          case "create_workbuddy_subscription_plan": {
            const request = payload.request as Record<string, unknown>;
            const provider = experimentalProviderForAccount(request.accountId);
            if (
              !hasValidExperimentalConsent(
                request.consentId,
                provider,
                "workbuddy",
                request.accountId,
              )
            ) {
              throw { code: "experimental_subscription_policy_blocked" };
            }
            workBuddySubscriptionRequest = structuredClone(request);
            workBuddyPlan = {
              ...makeWorkBuddyPlan(true),
              planId: "plan-workbuddy-subscription",
              operation: "workbuddy_subscription_save",
              targetProviderName: "http://127.0.0.1:15721/workbuddy/v1",
              adapter: {
                ...workBuddyAdapter,
                adapterId: "workbuddy_subscription_save",
                operationType: "workbuddy_subscription_save",
                readSet: [
                  ...workBuddyAdapter.readSet,
                  "work_buddy_subscription_binding",
                ],
                writeSet: [
                  ...workBuddyAdapter.writeSet,
                  "work_buddy_subscription_binding",
                ],
              },
            };
            changeJob = null;
            return structuredClone(workBuddyPlan);
          }
          case "create_workbuddy_save_plan": {
            const request = payload.request as
              | Record<string, unknown>
              | undefined;
            workBuddySaveRequest = structuredClone(request ?? {});
            workBuddyPlan = makeWorkBuddyPlan(
              fixtureOptions.workBuddySave === "overwrite_then_saved",
            );
            changeJob = null;
            return structuredClone(workBuddyPlan);
          }
          case "apply_change_plan": {
            if (switchPlan && payload.planId === switchPlan.planId) {
              if (payload.planDigest !== switchPlan.planDigest)
                return { kind: "rejected", errorCode: "stale" };
              currentProviderIds.codex = String(switchPlan.targetProviderId);
              switchPlan = { ...switchPlan, status: "consumed" };
              changeJob = {
                ...makeTerminalJob(false),
                jobId: "job-codex-switch",
                executionId: "job-codex-switch",
                planId: switchPlan.planId,
                idempotencyKey: switchPlan.planId,
                targetProviderId: switchPlan.targetProviderId,
              };
              return { kind: "admitted", job: structuredClone(changeJob) };
            }
            if (workBuddyPlan && payload.planId === workBuddyPlan.planId) {
              if (payload.planDigest !== workBuddyPlan.planDigest) {
                return { kind: "rejected", errorCode: "stale" };
              }
              if (
                workBuddyPlan.operation === "workbuddy_subscription_save" &&
                workBuddySubscriptionRequest
              ) {
                const request = workBuddySubscriptionRequest;
                const provider = experimentalProviderForAccount(
                  request.accountId,
                );
                if (
                  fixtureOptions.workBuddySubscription === "stale" ||
                  !provider ||
                  !hasValidExperimentalConsent(
                    request.consentId,
                    provider,
                    "workbuddy",
                    request.accountId,
                  )
                )
                  return { kind: "rejected", errorCode: "stale" };
                workBuddySubscriptionSource = {
                  accountId: String(request.accountId),
                  provider,
                  modelId: String(request.modelId),
                  bindingVersion:
                    Number(request.expectedBindingVersion ?? 0) + 1,
                  localBaseUrl: String(workBuddyPlan.targetProviderName),
                };
                experimentalBindings.set("workbuddy", {
                  target: "workbuddy",
                  provider,
                  status: "active",
                });
                workBuddyRevision = "fixture-revision-subscription";
                workBuddyModelIds = [
                  ...new Set([...workBuddyModelIds, String(request.modelId)]),
                ];
                changeJob = {
                  ...makeWorkBuddyJob(false),
                  planId: workBuddyPlan.planId,
                  idempotencyKey: workBuddyPlan.planId,
                  resources: [
                    ...makeWorkBuddyJob(false).resources,
                    {
                      kind: "work_buddy_subscription_binding",
                      status: "matched",
                      code: "target_matched",
                    },
                  ],
                };
                workBuddyPlan = { ...workBuddyPlan, status: "consumed" };
                return { kind: "admitted", job: structuredClone(changeJob) };
              }
              if (fixtureOptions.workBuddySave === "concurrent_modification") {
                return { kind: "rejected", errorCode: "stale" };
              }
              const failed = fixtureOptions.workBuddySave === "failure";
              if (!failed && workBuddySaveRequest) {
                workBuddyModelIds = [
                  ...new Set(
                    [
                      ...((workBuddySaveRequest.selectedModelIds as
                        | string[]
                        | undefined) ?? []),
                      ...((workBuddySaveRequest.manualModelIds as
                        | string[]
                        | undefined) ?? []),
                    ].filter(Boolean),
                  ),
                ];
                workBuddyRevision = "fixture-revision-applied";
              }
              workBuddyPlan = { ...workBuddyPlan, status: "consumed" };
              changeJob = makeWorkBuddyJob(failed);
              return {
                kind: "admitted",
                job: structuredClone(changeJob),
              };
            }
            if (
              !upsertPlan ||
              payload.planId !== upsertPlan.planId ||
              payload.planDigest !== upsertPlan.planDigest
            ) {
              return { kind: "rejected", errorCode: "stale" };
            }
            const failed = fixtureOptions.providerMutation === "switch_failure";
            if (!failed) {
              const providerId = "fyagent-v2-quick-setup-codex";
              providers.codex ??= {};
              providers.codex[providerId] = {
                id: providerId,
                name: String(upsertPlan.targetProviderName),
                connection: codexConnection,
              };
              currentProviderIds.codex = providerId;
            }
            upsertPlan = { ...upsertPlan, status: "consumed" };
            changeJob = makeTerminalJob(failed);
            return {
              kind: "admitted",
              job: structuredClone(changeJob),
            };
          }
          case "read_change_plan_receipts": {
            const input = payload.input as Record<string, unknown> | undefined;
            if (
              Object.keys(payload).length !== 1 ||
              !input ||
              typeof input !== "object" ||
              Array.isArray(input)
            )
              throw new Error("Invalid receipt query");
            const { operation, planId, beforePlanId } = input;
            const cursor = planId ?? beforePlanId;
            const fields = Object.keys(input).sort().join(",");
            if (
              typeof operation !== "string" ||
              ![
                "codex_provider_switch",
                "codex_provider_upsert_and_switch",
                "workbuddy_models_save",
                "workbuddy_subscription_save",
              ].includes(operation) ||
              (fields !== "operation" &&
                ((fields !== "operation,planId" &&
                  fields !== "beforePlanId,operation") ||
                  typeof cursor !== "string" ||
                  !/^[A-Za-z0-9_][A-Za-z0-9_.-]{0,127}$/u.test(cursor)))
            )
              throw new Error("Invalid receipt query");

            // This fixture keeps one job and reuses plan IDs. A fresh preview
            // must never inherit the previous admission for the same ID.
            const plan = [switchPlan, upsertPlan, workBuddyPlan].find(
              (candidate) => candidate?.operation === operation,
            );
            if (
              beforePlanId ||
              !changeJob ||
              plan?.status !== "consumed" ||
              changeJob.planId !== plan.planId ||
              changeJob.targetProviderId !== plan.targetProviderId ||
              (planId && planId !== plan.planId)
            )
              return { items: [], nextBeforePlanId: null };

            const name = String(plan.targetProviderName).trim();
            const targetProviderName =
              !name || /[/\\\p{Cc}]|^(?:[A-Za-z]:|file:)/iu.test(name)
                ? "Provider"
                : Array.from(name).slice(0, 80).join("");
            return {
              items: [
                {
                  operation,
                  targetProviderName,
                  job: structuredClone(changeJob),
                },
              ],
              nextBeforePlanId: null,
            };
          }
          case "get_change_job":
            if (!changeJob || payload.jobId !== changeJob.jobId) {
              throw new Error("fixture Change Job not found");
            }
            return structuredClone(changeJob);
          case "cancel_change_job":
            return {
              accepted: true,
              code: "accepted",
              jobId: String(payload.jobId),
            };
          case "preview_claude_quick_setup": {
            claudePreview = {
              id: crypto.randomUUID(),
              request: structuredClone(
                payload.request as Record<string, unknown>,
              ),
            };
            return {
              contractVersion: 1,
              previewId: claudePreview.id,
              writeTargets: [
                {
                  path: "~/.claude/settings.json",
                  backupPath: "~/.claude/settings.json.fyagent.backup",
                  exists: true,
                },
                {
                  path: "~/.claude.json",
                  backupPath: "~/.claude.json.fyagent.backup",
                  exists: true,
                },
              ],
              preservedPaths: [],
            };
          }
          case "apply_claude_quick_setup_preview": {
            const request = payload.request as Record<string, unknown>;
            if (
              !claudePreview ||
              request.previewId !== claudePreview.id ||
              Object.keys(request).length !== 1
            ) {
              throw new Error("fixture Claude preview identity rejected");
            }
            const draft = claudePreview.request;
            claudePreview = null;
            const providerId = "fyagent-v2-quick-setup-claude";
            providers.claude[providerId] = {
              id: providerId,
              name: String(draft.name),
              connection: publicConnection(draft),
            };
            currentProviderIds.claude = providerId;
            return {
              contractVersion: 1,
              overall: "applied",
              providerState: "applied",
              files: [
                { target: "claude_settings", state: "applied" },
                { target: "claude_mcp", state: "applied" },
              ],
            };
          }
          case "apply_provider_quick_setup_with_result": {
            await delay(fixtureOptions.providerWriteDelayMs);
            if (fixtureOptions.providerMutation === "save_failure") {
              throw new Error("fixture Provider atomic apply rejected");
            }
            if (fixtureOptions.providerMutation === "switch_failure") {
              throw {
                code: "APPLY_FAILED_ROLLED_BACK",
                message: "fixture Provider atomic apply rolled back",
              };
            }
            const app = String(payload.app);
            const request = structuredClone(
              payload.request as Record<string, unknown>,
            );
            const providerId = `fyagent-v2-quick-setup-${app}`;
            providers[app] ??= {};
            providers[app][providerId] = {
              id: providerId,
              name: String(request.name),
              connection: publicConnection(request),
            };
            currentProviderIds[app] = providerId;
            return {
              value: { warnings: [] },
              liveConfigChanged: app === "codex",
              app,
              warningCodes:
                app === "codex" ? ["CODEX_WEBSOCKET_NON_GPT_MODEL"] : [],
            };
          }
          case "open_external":
            if (fixtureOptions.openExternalFailure) {
              throw new Error("fixture external open rejected");
            }
            return undefined;
          case "list_pending_assignments": {
            const { kind } = payload;
            if (kind !== "mcp" && kind !== "skill")
              throw new Error("unexpected assignment domain");
            return structuredClone(
              Array.from(inbox.values()).filter((row) =>
                row.targetId.startsWith(kind + "."),
              ),
            );
          }
          case "preview_assignment_write": {
            const request = payload.request as Assignment;
            const rows = assignmentRows(request);
            const { operationId, targetId, operations, preconfigureOnly } =
              request;
            if (payload.verifyOnly === true)
              return {
                operationId,
                verified: operations.every(
                  ({ target, enabled }, i) =>
                    assignmentValue(rows[i], target, preconfigureOnly) ===
                    enabled,
                ),
              };
            return previewWrite(targetId, request, rows, operationId);
          }
          case "apply_assignment_write": {
            const request = payload.request as Assignment;
            const rows = assignmentRows(request);
            const write = payload.write as WriteRequest;
            const { operationId, targetId, operations, preconfigureOnly } =
              request;
            if (
              operationId !== write.operationId ||
              targetId !== write.targetId
            )
              throw Error("Unexpected assignment ticket");
            await consumePreview(write, request, rows);
            const assignments = window.__FYAGENT_FEATURE_FIXTURE__.assignments;
            const failed = assignments.failNextCommit === true;
            assignments.failNextCommit = false;
            const changes = operations.map(({ target, enabled }, i) => {
              if (failed) return false;
              const row = rows[i];
              if (assignmentValue(row, target, preconfigureOnly) === enabled)
                return false;
              if (preconfigureOnly) {
                const saved = new Set<string>(row.preconfiguredTargets);
                if (enabled) saved.add(target);
                else saved.delete(target);
                row.preconfiguredTargets = Array.from(
                  saved,
                ) as McpServer["preconfiguredTargets"];
              } else row.apps[target] = enabled;
              return true;
            });
            const receipt = recordWrite(write, changes, failed);
            inbox.set(operationId, {
              operationId,
              targetId,
              preconfigureOnly,
              operations: operations.map(({ id, target, enabled }) => ({
                id,
                target,
                enabled,
              })),
              changedIndices: changes.flatMap((yes, i) => (yes ? [i] : [])),
              missingCount: 0,
              state: failed
                ? "failed"
                : receipt.snapshotId
                  ? "confirmed"
                  : "unchanged",
              snapshotId: receipt.snapshotId ?? null,
            });
            return receipt;
          }
          case "get_write_operation_receipt": {
            const id = String(payload.operationId),
              receipt = receipts.get(id),
              row = inbox.get(id);
            if (payload.resolveAssignment && row)
              return structuredClone({
                receipt,
                ids: row.operations.map((o) => o.id),
                preconfigureOnly: row.preconfigureOnly,
              });
            return structuredClone(receipt ?? null);
          }
          case "acknowledge_assignment": {
            const operationId = String(payload.operationId),
              record = inbox.get(operationId);
            if (!record) throw Error("Unknown assignment");
            const deliveryId = await writeDigest(record);
            if (payload.deliveryId === undefined) {
              deliveries.set(operationId, deliveryId);
              return {
                operationId,
                acknowledged: true,
                deliveryId,
                record: structuredClone(record),
              };
            }
            if (
              deliveries.get(operationId) !== deliveryId ||
              payload.deliveryId !== deliveryId
            )
              throw Error("Unmatched assignment delivery");
            inbox.delete(operationId);
            deliveries.delete(operationId);
            return { operationId, deliveryId, delivered: true };
          }
          case "get_installed_skills":
            return structuredClone(
              skills.map((skill) => ({
                ...skill,
                readOnly: false,
                readOnlyTargets: [],
              })),
            );
          case "probe_mcp_runtimes":
            return { node: true, npx: true };
          case "preview_user_config_write": {
            const request = payload.request as {
              targetId: string;
              createOnly?: boolean;
              server: McpServer;
            };
            if (
              request.targetId !== "mcp.upsert" ||
              request.createOnly !== true ||
              !request.server.id ||
              request.server.id in mcpServers
            )
              throw Error("Expected a new fixture MCP server");
            return previewWrite(request.targetId, request, mcpServers);
          }
          case "upsert_mcp_server": {
            const { server, createOnly, write } = payload as {
              server: McpServer;
              createOnly: boolean;
              write: WriteRequest;
            };
            if (
              write.targetId !== "mcp.upsert" ||
              !createOnly ||
              server.id in mcpServers
            )
              throw Error("Unexpected fixture MCP update");
            await consumePreview(
              write,
              { server, createOnly, targetId: write.targetId },
              mcpServers,
            );
            mcpServers[server.id] = structuredClone(server);
            return recordWrite(write, [true]);
          }
          case "get_mcp_servers":
            return structuredClone(mcpServers);
          case "toggle_skill_app":
          case "toggle_mcp_app":
          case "batch_toggle_skill_app":
          case "batch_toggle_mcp_app":
            throw new Error(`Unexpected legacy assignment write: ${command}`);
          case "probe_remote_mcp_server": {
            const id = String(payload.id ?? "");
            const server = mcpServers[id as keyof typeof mcpServers];
            const url =
              server &&
              "url" in server.server &&
              typeof server.server.url === "string"
                ? server.server.url
                : "";
            if (!url) {
              throw new Error(
                "仅支持对远程 HTTP/SSE MCP 服务器发起主动握手，本地 stdio 请使用本地协议诊断",
              );
            }
            return {
              category: "handshake_ok",
              ok: true,
              latencyMs: 142,
              httpStatus: 200,
              message: "远程 MCP initialize 握手通过 · 142ms",
              serverName: "fixture-http-mcp",
              serverVersion: "1.2.0",
              protocolVersion: "2025-03-26",
              verifiedAtMs: 1764000000000,
              plaintextHttp: url.startsWith("http://"),
            };
          }
          case "get_skill_backups":
          case "scan_unmanaged_skills":
          case "discover_available_skills":
          case "check_skill_updates":
          case "get_skill_repos":
            return [];
          case "discover_available_skills_page":
            return { skills: [], totalCount: 0 };
          case "search_skillhub":
            return {
              skills: [],
              totalCount: 0,
              query: payload.query ?? "",
              categories: [],
            };
          case "install_skillhub":
            return [];
          case "get_agent_installation_inventory": {
            const agentId = String(payload.agentId);
            const installed = agentId === "codex";
            return {
              contractVersion: 1,
              inventoryId: `i1:${"a".repeat(32)}`,
              agentId,
              state: installed
                ? "single"
                : agentId === "opencode"
                  ? "not_observed"
                  : "unsupported",
              candidates: installed
                ? [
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
                      updateEligible: false,
                      reasonCodes: [],
                      evidenceCodes: ["bundle_identity"],
                      locationLabel: "当前用户安装",
                    },
                  ]
                : [],
              freshDestinations: [],
              reasonCodes: [],
            };
          }
          case "get_agent_install_readiness": {
            const agentId = String(payload.agentId);
            const grokCli =
              agentId === "grokbuild" ||
              agentId === "claude-code" ||
              agentId === "omp";
            return {
              contractVersion: 5,
              configurationEligibility: {
                state: "eligible",
                evidence: grokCli ? "cli_runnable" : "installation_detected",
              },
              agentId,
              reviewedAt: "2026-08-29",
              installState: "installed",
              inventoryState: "single",
              requiresTargetSelection: false,
              updateState: "up_to_date",
              releaseId: null,
              localVersion: "1.0.0",
              remoteVersion: null,
              authOwnership:
                agentId === "codex" ? "fyagent_managed" : "agent_owned",
              authState: "unknown",
              sourceKind:
                agentId === "codex"
                  ? "codex_desktop"
                  : grokCli
                    ? "cli_tooling"
                    : "managed_desktop",
              allowedActions: [],
              reasonCodes: ["auth_state_unknown"],
            };
          }
          case "get_agent_auth_observation":
            return structuredClone(authObservation(String(payload.agentId)));
          case "get_active_agent_auth_session": {
            const agentId = String(payload.agentId);
            const record = [...authSessions.values()].find(
              ({ snapshot }) =>
                snapshot.agentId === agentId &&
                ![
                  "verified",
                  "handoff_complete",
                  "failed",
                  "cancelled",
                  "timed_out",
                ].includes(String(snapshot.stage)),
            );
            return record ? structuredClone(record.snapshot) : null;
          }
          case "start_agent_auth_session": {
            const request = payload.request as {
              agentId: string;
              intent: "login" | "logout" | "connect_provider";
              providerId?: string;
            };
            const sessionId = crypto.randomUUID();
            if (request.agentId === "codex") {
              throw { reasonCode: "managed_by_auth_center" };
            }
            if (request.agentId === "opencode") {
              const providers = authProviders.get("opencode") ?? [];
              if (request.intent === "logout" && request.providerId) {
                authProviders.set(
                  "opencode",
                  providers.filter(
                    (provider) => provider.providerId !== request.providerId,
                  ),
                );
              } else if (request.intent === "connect_provider") {
                authProviders.set("opencode", [
                  ...providers,
                  {
                    providerId: `p1:${"b".repeat(32)}`,
                    label: "Anthropic",
                  },
                ]);
              }
              return {
                contractVersion: 1,
                sessionId,
                agentId: request.agentId,
                intent: request.intent,
                stage: "verified",
                canStopWaiting: false,
                outcome: "verified_provider_change",
                observation: authObservation(request.agentId),
                reasonCode: null,
              };
            }
            if (request.agentId !== "claude-code") {
              return {
                contractVersion: 1,
                sessionId,
                agentId: request.agentId,
                intent: request.intent,
                stage: "handoff_complete",
                canStopWaiting: false,
                outcome: "handoff_only",
                observation: authObservation(request.agentId),
                reasonCode: "handoff_only",
              };
            }
            const snapshot = {
              contractVersion: 1,
              sessionId,
              agentId: request.agentId,
              intent: request.intent,
              stage: "awaiting_user",
              canStopWaiting: true,
              outcome: null,
              observation: authObservation(request.agentId),
              reasonCode: null,
            };
            authSessions.set(sessionId, { snapshot, polls: 0 });
            return structuredClone(snapshot);
          }
          case "get_agent_auth_session": {
            const sessionId = String(payload.sessionId);
            const record = authSessions.get(sessionId);
            if (!record) throw { reasonCode: "operation_conflict" };
            record.polls += 1;
            if (record.polls >= 1 && !agentAuthHeld) {
              const intent = String(record.snapshot.intent);
              authAccountStates.set(
                "claude-code",
                intent === "logout" ? "logged_out" : "logged_in",
              );
              record.snapshot = {
                ...record.snapshot,
                stage: "verified",
                canStopWaiting: false,
                outcome:
                  intent === "logout"
                    ? "verified_logged_out"
                    : "verified_logged_in",
                observation: authObservation("claude-code"),
              };
            }
            return structuredClone(record.snapshot);
          }
          case "stop_waiting_for_agent_auth": {
            const sessionId = String(payload.sessionId);
            const record = authSessions.get(sessionId);
            if (!record) throw { reasonCode: "operation_conflict" };
            record.snapshot = {
              ...record.snapshot,
              stage: "cancelled",
              canStopWaiting: false,
              outcome: "cancelled",
              reasonCode: "monitoring_stopped",
            };
            return structuredClone(record.snapshot);
          }
          case "get_first_use_guide_state":
            return firstUseGuideState;
          case "dismiss_first_use_guide":
            firstUseGuideState = "dismissed";
            localStorage.setItem(guideStorageKey, firstUseGuideState);
            return firstUseGuideState;
          // Read-only synthetic sessions exercise the real route/DTO path.
          // No restore or filesystem mutation is admitted by this fixture.
          case "list_sessions":
            return [
              {
                providerId: "codex",
                sessionId: "browser-session-alpha",
                title: "浏览器会话 Alpha",
                summary: "受控导航与草稿保活样本",
                projectDir: "/browser-fixture/workspace",
                sourcePath: "/browser-fixture/session-alpha.jsonl",
                createdAt: 1791324000000,
                lastActiveAt: 1791324000000,
              },
              {
                providerId: "claude",
                sessionId: "browser-session-beta",
                title: "浏览器会话 Beta",
                sourcePath: "/browser-fixture/session-beta.jsonl",
              },
            ];
          case "list_restore_attempts":
            return [];
          case "probe_local_provider": {
            const providerId = String(payload.providerId);
            if (
              ![
                "codex",
                "opencode",
                "hermes",
                "gemini",
                "claude",
                "grokbuild",
                "openclaw",
              ].includes(providerId)
            )
              throw new Error("Unsupported fixture session provider");
            return {
              providerId,
              installed: false,
              extractionSupported: false,
              writeSupported: false,
              reasonCode: "browser_fixture_no_native_runtime",
            };
          }
          case "get_codex_reload_status":
            return staleDaemon ? { daemon: true, others: false } : null;
          case "probe_saved_model":
            return {
              category: "ok",
              ok: true,
              latencyMs: 120,
              httpStatus: 200,
              message: "端点有效响应 · 120ms",
              verifiedAtMs: 1764000000000,
              verificationStage: "endpoint_verified",
            };
          case "read_omp_config":
            return {
              profile: "default",
              modelsPath: "~/.omp/agent/models.yml",
              configPath: "~/.omp/agent/config.yml",
              modelsRevision: `o1:${"a".repeat(64)}`,
              configRevision: `o1:${"b".repeat(64)}`,
              providers: [
                {
                  id: "deepseek",
                  baseUrl: "https://api.deepseek.com/v1",
                  api: "openai-completions",
                  auth: "apiKey",
                  hasApiKey: true,
                  hasCommandKey: false,
                  models: [{ id: "deepseek-chat", name: "DeepSeek Chat" }],
                },
              ],
              defaultModel: "deepseek/deepseek-chat",
              modelsFileStatus: "ok",
              configFileStatus: "ok",
            };
          case "discover_omp_cli":
            return {
              detected: true,
              version: "16.17.0",
              executablePath: "/usr/local/bin/omp",
            };
          case "preview_batch_provider_setup": {
            const req = payload.request as {
              targets: Array<{
                target: string;
                baseUrl: string;
                modelId: string;
              }>;
            };
            return {
              previewId: crypto.randomUUID(),
              items: (req.targets ?? []).map((t) => ({
                target: t.target,
                paths: [`~/.config/${t.target}/config`],
                baseUrl: t.baseUrl,
                modelId: t.modelId,
                ready: true,
              })),
            };
          }
          case "apply_batch_provider_setup": {
            const req = payload.request as {
              targets: Array<{ target: string }>;
            };
            return {
              outcomes: (req.targets ?? []).map((t) => ({
                target: t.target,
                status: "applied",
                message: "已写入并生效",
                paths: [`~/.config/${t.target}/config`],
              })),
            };
          }
          case "get_model_health_overview":
            return {
              targets: [
                {
                  target: "codex",
                  configured: true,
                  providerId: "fyagent-v2-quick-setup-codex",
                  providerName: "DeepSeek",
                  baseUrl: "https://api.deepseek.com",
                  endpointHost: "api.deepseek.com",
                  modelId: "deepseek-flash",
                  protocol: "responses",
                  modelCount: 1,
                  credentialSource: "api_key",
                  canProbe: true,
                  canCloneSource: true,
                  canRotateKey: true,
                },
                {
                  target: "claude",
                  configured: true,
                  providerId: "fyagent-v2-quick-setup-claude",
                  providerName: "DeepSeek",
                  baseUrl: "https://api.deepseek.com/anthropic",
                  endpointHost: "api.deepseek.com",
                  modelId: "deepseek-v4-pro",
                  protocol: "anthropic",
                  modelCount: 1,
                  credentialSource: "api_key",
                  canProbe: true,
                  canCloneSource: true,
                  canRotateKey: true,
                },
                {
                  target: "workbuddy",
                  configured: false,
                  providerId: null,
                  providerName: null,
                  baseUrl: null,
                  endpointHost: null,
                  modelId: null,
                  protocol: null,
                  modelCount: 0,
                  credentialSource: "none",
                  canProbe: false,
                  canCloneSource: false,
                  canRotateKey: false,
                },
                {
                  target: "opencode",
                  configured: false,
                  providerId: null,
                  providerName: null,
                  baseUrl: null,
                  endpointHost: null,
                  modelId: null,
                  protocol: null,
                  modelCount: 0,
                  credentialSource: "none",
                  canProbe: false,
                  canCloneSource: false,
                  canRotateKey: false,
                },
                {
                  target: "omp",
                  configured: false,
                  providerId: null,
                  providerName: null,
                  baseUrl: null,
                  endpointHost: null,
                  modelId: null,
                  protocol: null,
                  modelCount: 0,
                  credentialSource: "none",
                  canProbe: false,
                  canCloneSource: false,
                  canRotateKey: false,
                },
                {
                  target: "grokbuild",
                  configured: false,
                  providerId: null,
                  providerName: null,
                  baseUrl: null,
                  endpointHost: null,
                  modelId: null,
                  protocol: null,
                  modelCount: 0,
                  credentialSource: "none",
                  canProbe: false,
                  canCloneSource: false,
                  canRotateKey: false,
                },
              ],
            };
          case "preview_clone_model_config": {
            const req = payload.request as {
              destinationTargets: string[];
              modelIdOverride?: string;
            };
            return {
              previewId: crypto.randomUUID(),
              items: (req.destinationTargets ?? []).map((target) => ({
                target,
                paths: [`~/.config/${target}/config`],
                baseUrl: "https://api.deepseek.com/v1",
                modelId: req.modelIdOverride || "deepseek-flash",
                ready: true,
              })),
            };
          }
          case "apply_clone_model_config": {
            const req = payload.request as { destinationTargets: string[] };
            return {
              outcomes: (req.destinationTargets ?? []).map((target) => ({
                target,
                status: "applied",
                message: "已写入并生效",
                paths: [`~/.config/${target}/config`],
              })),
            };
          }
          case "preview_api_key_rotation": {
            const req = payload.request as { targets: string[] };
            return {
              items: (req.targets ?? []).map((target) => ({
                target,
                paths: [`~/.config/${target}/config`],
                baseUrl: "https://api.deepseek.com",
                modelId: "deepseek-flash",
                ready: true,
              })),
            };
          }
          case "apply_api_key_rotation": {
            const req = payload.request as { targets: string[] };
            return {
              outcomes: (req.targets ?? []).map((target) => ({
                target,
                status: "applied",
                message: "已写入并生效",
                paths: [`~/.config/${target}/config`],
              })),
            };
          }
          case "list_custom_gateway_templates":
            return [...customGatewayTemplates];
          case "save_custom_gateway_template": {
            const req = payload.request as Record<string, unknown>;
            const saved: Record<string, unknown> = {
              id: String(
                req.id || `custom-fixture-${customGatewayTemplates.length + 1}`,
              ),
              name: String(req.name || "自定义网关"),
              summary: String(req.summary || ""),
              baseUrl: String(req.baseUrl || "https://relay.example/v1"),
              defaultModelId: String(req.defaultModelId || "gpt-5.4"),
              codexProtocol:
                req.codexProtocol === "chat" ? "chat" : "responses",
              updatedAt: 1763550000,
              ...(typeof req.anthropicBaseUrl === "string" &&
              req.anthropicBaseUrl
                ? { anthropicBaseUrl: req.anthropicBaseUrl }
                : {}),
            };
            const existingIdx = customGatewayTemplates.findIndex(
              (item) => item.id === saved.id,
            );
            if (existingIdx >= 0) {
              customGatewayTemplates[existingIdx] = saved;
            } else {
              customGatewayTemplates.unshift(saved);
            }
            return saved;
          }
          case "delete_custom_gateway_template": {
            const id = String(payload.id ?? "");
            const before = customGatewayTemplates.length;
            for (let i = customGatewayTemplates.length - 1; i >= 0; i -= 1) {
              if (customGatewayTemplates[i].id === id) {
                customGatewayTemplates.splice(i, 1);
              }
            }
            return customGatewayTemplates.length < before;
          }
          case "pick_workspace_pack_export_path":
            return "/tmp/fyagent-export.fyagent-pack";
          case "pick_workspace_pack_file":
            return "/tmp/fyagent-import.fyagent-pack";
          case "preview_workspace_pack_export":
            return {
              counts: {
                models: 2,
                customTemplates: 1,
                mcpServers: 2,
                prompts: 2,
                skills: 3,
                sessionsIncluded: 18,
                sessionsExcluded: 0,
              },
              apiKeyCount: 2,
              breakdown: {
                modelsBytes: 1024,
                templatesBytes: 512,
                mcpBytes: 2048,
                promptsBytes: 4096,
                skillsBytes: 65536,
                sessionsBytes: 420000,
                totalUncompressedBytes: 493216,
                estimatedCompressedBytes: 98304,
                softWarningBytes: 80 * 1024 * 1024,
                hardLimitBytes: 100 * 1024 * 1024,
                withinHardLimit: true,
              },
              warnings: [],
            };
          case "export_workspace_pack":
            return {
              path: "/tmp/fyagent-export.fyagent-pack",
              packId: "fypk-browser-fixture",
              compressedBytes: 98304,
              uncompressedBytes: 493216,
              fileSha256: "a".repeat(64),
              hasEncryptedSecrets: true,
              counts: {
                models: 2,
                customTemplates: 1,
                mcpServers: 2,
                prompts: 2,
                skills: 3,
                sessionsIncluded: 18,
                sessionsExcluded: 0,
              },
              warnings: [],
            };
          case "inspect_workspace_pack": {
            const req = payload.request as { passphrase?: string | null };
            const unlocked = Boolean(req.passphrase);
            return {
              path: "/tmp/fyagent-import.fyagent-pack",
              manifest: {
                schema: "fyagent-workspace-pack/v1",
                packId: "fypk-browser-fixture",
                exportedAt: 1763550000,
                appVersion: "0.4.16",
                platform: "macos",
                hasEncryptedSecrets: true,
                sessionProjectionMode: "full_dialogue",
                payloadSha256: "b".repeat(64),
                uncompressedBytes: 493216,
                compressedBytes: 98304,
                budgetLimitBytes: 100 * 1024 * 1024,
                counts: {
                  models: 2,
                  customTemplates: 1,
                  mcpServers: 2,
                  prompts: 2,
                  skills: 3,
                  sessionsIncluded: 18,
                  sessionsExcluded: 0,
                },
                warnings: [],
              },
              secretsLocked: !unlocked,
              decryptedApiKeyTargets: unlocked ? ["codex", "claude"] : [],
              modelTargets: ["codex", "claude"],
              strictSessionCount: 10,
              portableSessionCount: 8,
              warnings: [],
            };
          }
          case "apply_workspace_pack_import":
            return {
              modelsApplied: 2,
              modelsSkipped: 0,
              templatesImported: 1,
              mcpImported: 2,
              promptsImported: 2,
              skillsImported: 3,
              sessionsArchived: 18,
              sessionArchiveDir:
                "~/.fyagent/imported-sessions/fypk-browser-fixture",
              warnings: [],
            };
          case "list_ssh_hosts":
            return [
              {
                alias: "dev-box",
                hostName: "10.0.0.12",
                user: "dev",
                port: 22,
                identityFile: "~/.ssh/id_ed25519",
              },
            ];
          case "list_ssh_push_profiles":
            return [
              {
                id: "ssh-profile-gpu",
                name: "GPU 开发机",
                host: "10.0.0.88",
                user: "dev",
                port: 2222,
                identityFile: "~/.ssh/id_ed25519",
                pathMapping: { homeRoot: "~/work-env" },
                updatedAt: 1764000000,
              },
            ];
          case "save_ssh_push_profile": {
            const req = payload.request as {
              id?: string;
              name: string;
              host: string;
              user?: string | null;
              port?: number | null;
              identityFile?: string | null;
              pathMapping?: Record<string, string | null> | null;
            };
            return {
              id: req.id || "ssh-profile-fixture-new",
              name: req.name,
              host: req.host,
              user: req.user ?? undefined,
              port: req.port ?? undefined,
              identityFile: req.identityFile ?? undefined,
              pathMapping: req.pathMapping ?? {},
              updatedAt: 1764000100,
            };
          }
          case "delete_ssh_push_profile":
            return true;
          case "list_wsl_distros":
            return {
              supported: true,
              available: true,
              distros: [
                {
                  name: "DevEnv-24",
                  state: "Running",
                  version: 2,
                  isDefault: true,
                },
                {
                  name: "WorkBox-2",
                  state: "Stopped",
                  version: 2,
                  isDefault: false,
                },
              ],
            };
          case "preview_wsl_config_sync": {
            const req = payload.request as { distro: string };
            return {
              destination: `WSL:${req.distro || "DevEnv-24"}`,
              remoteHome: "/Users/dev",
              reachable: true,
              files: [
                {
                  remotePath: "~/.codex/config.toml",
                  category: "model_config",
                  bytes: 420,
                  mode: "644",
                  containsSecret: false,
                  action: "update",
                  summary: "Codex · 模型 deepseek-flash · api.deepseek.com",
                },
                {
                  remotePath: "~/.codex/auth.json",
                  category: "model_config",
                  bytes: 64,
                  mode: "600",
                  containsSecret: true,
                  action: "create",
                  summary: "Codex API 凭据 · api.deepseek.com（密钥已隐藏）",
                },
              ],
              totalBytes: 484,
              warnings: [],
            };
          }
          case "apply_wsl_config_sync":
            return {
              ok: true,
              backupDir: "~/.fyagent-wsl-backups/20261125T180000Z",
              outcomes: [
                {
                  remotePath: "~/.codex/config.toml",
                  ok: true,
                  action: "updated",
                  message: "已备份原文件并更新生效",
                },
                {
                  remotePath: "~/.codex/auth.json",
                  ok: true,
                  action: "created",
                  message: "已创建并生效",
                },
              ],
              warnings: [],
            };
          case "test_ssh_target":
            return {
              ok: true,
              remoteHome: "/Users/dev",
              message: "SSH 连通正常，远端支持无客户端直接写入配置",
            };
          case "preview_ssh_config_push": {
            const req = payload.request as { target: { host: string } };
            return {
              destination: req.target.host || "dev-box",
              remoteHome: "/Users/dev",
              reachable: true,
              files: [
                {
                  remotePath: "~/.codex/config.toml",
                  category: "model_config",
                  bytes: 420,
                  mode: "644",
                  containsSecret: false,
                  action: "update",
                  summary: "Codex · 模型 deepseek-flash · api.deepseek.com",
                },
                {
                  remotePath: "~/.codex/auth.json",
                  category: "model_config",
                  bytes: 64,
                  mode: "600",
                  containsSecret: true,
                  action: "create",
                  summary: "Codex API 凭据 · api.deepseek.com（密钥已隐藏）",
                },
              ],
              totalBytes: 484,
              warnings: [],
            };
          }
          case "apply_ssh_config_push":
            return {
              ok: true,
              backupDir: "/Users/dev/.fyagent-remote-backups/20261119T143000Z",
              outcomes: [
                {
                  remotePath: "~/.codex/config.toml",
                  ok: true,
                  action: "updated",
                  message: "已备份原文件并更新生效",
                },
                {
                  remotePath: "~/.codex/auth.json",
                  ok: true,
                  action: "created",
                  message: "已创建并生效",
                },
              ],
              warnings: [],
            };
          case "get_settings":
            return {
              skillSyncMethod: "auto",
              skillStorageLocation: "fyagent",
            };
          case "set_window_theme":
            if (!["light", "dark", "system"].includes(String(payload.theme)))
              throw new Error("Invalid theme preference");
            return undefined;
          case "plugin:event|listen":
            return payload.handler;
          case "plugin:event|emit":
          case "plugin:event|unlisten":
            return undefined;
          default:
            throw new Error(`Unexpected fixture command: ${command}`);
        }
      },
    };
  }, options);
}

export async function featureFixtureCalls(
  page: Page,
): Promise<FeatureFixtureCall[]> {
  return page.evaluate(() => window.__FYAGENT_FEATURE_FIXTURE__.calls);
}

const LEGACY_ASSIGNMENT_COMMANDS = [
  "toggle_skill_app",
  "toggle_mcp_app",
  "batch_toggle_skill_app",
  "batch_toggle_mcp_app",
] as const;

/** Prove the actual projected cell, the post-write read and both receipt phases. */
export async function expectSingleAssignment(
  page: Page,
  targetId: "skill.bulk" | "mcp.toggle",
  operation: BatchToggleOperation,
  fromIndex = 0,
): Promise<number> {
  await expect
    .poll(() =>
      page.evaluate((start) => {
        const fixture = window.__FYAGENT_FEATURE_FIXTURE__;
        const acks = fixture.calls
          .slice(start)
          .filter((c) => c.command === "acknowledge_assignment");
        const operationId =
          acks.length === 2 && typeof acks[1].payload.operationId === "string"
            ? acks[1].payload.operationId
            : null;
        const state = fixture.assignmentState();
        return {
          ackCount: acks.length,
          delivered:
            operationId !== null &&
            !state.pendingOperationIds.includes(operationId) &&
            !state.previewOperationIds.includes(operationId),
        };
      }, fromIndex),
    )
    .toEqual({ ackCount: 2, delivered: true });
  const allCalls = await featureFixtureCalls(page);
  const calls = allCalls.slice(fromIndex);
  const events = calls.filter((c) =>
    [
      "preview_assignment_write",
      "apply_assignment_write",
      "acknowledge_assignment",
      ...LEGACY_ASSIGNMENT_COMMANDS,
    ].includes(c.command),
  );
  expect(events.map((e) => e.command)).toEqual([
    "preview_assignment_write",
    "apply_assignment_write",
    "acknowledge_assignment",
    "acknowledge_assignment",
  ]);
  const [preview, apply, ack, delivery] = events;
  const operationId = ack.payload.operationId;
  expect(operationId).toEqual(expect.any(String));
  expect(preview.payload.verifyOnly).toBeUndefined();
  expect(preview.payload.request).toMatchObject({
    operationId,
    targetId,
    operations: [
      {
        ...operation,
        expectedIdentity: {
          id: operation.id,
          ...operation.expectedIdentity,
        },
      },
    ],
    preconfigureOnly: false,
  });
  expect(apply.payload.request).toEqual(preview.payload.request);
  expect(apply.payload.write).toMatchObject({
    operationId,
    targetId,
    previewId: expect.any(String),
    requestDigest: expect.stringMatching(/^[0-9a-f]{64}$/u),
    expectedRevision: expect.stringMatching(/^[0-9a-f]{64}$/u),
  });
  const read =
    targetId === "skill.bulk" ? "get_installed_skills" : "get_mcp_servers";
  expect(
    calls.slice(0, calls.indexOf(preview)).some((c) => c.command === read),
  ).toBe(true);
  expect(
    calls
      .slice(calls.indexOf(apply) + 1, calls.indexOf(ack))
      .some((c) => c.command === read),
  ).toBe(true);
  expect(ack.payload).toEqual({ operationId });
  expect(delivery.payload).toEqual({
    operationId,
    deliveryId: expect.stringMatching(/^[0-9a-f]{64}$/u),
  });
  const projected = await page.evaluate(
    ({ kind, id, target }) => {
      const { skills, servers } =
        window.__FYAGENT_FEATURE_FIXTURE__.assignments;
      const row =
        kind === "skill.bulk"
          ? skills.find((skill) => skill.id === id)
          : servers[id];
      return row?.apps[target];
    },
    { kind: targetId, id: operation.id, target: operation.target },
  );
  expect(projected).toBe(operation.enabled);
  return allCalls.length;
}
