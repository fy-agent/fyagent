import {
  AGENT_DISPLAY_ORDER,
  isOfficialOnlyAgent,
} from "../../../shared/features/directory";
import type { FeaturePorts } from "../../../shared/features/ports";
import type {
  AgentCatalogEntry,
  AgentCatalogId,
  AgentInstallReadiness,
} from "../../../shared/features/types";
import type {
  FirstUseBillingSource,
  FirstUseModelEndpointSummary,
  FirstUseProbePhase,
} from "./contracts";

export type AgentConfigInspection =
  | {
      status: "configured";
      summary: string;
      modelId?: string | null;
      baseUrl?: string | null;
      isLocalModel?: boolean;
    }
  | { status: "empty" }
  | { status: "unknown"; message?: string };

export interface InstalledMissingAccountObservation {
  readonly entry: AgentCatalogEntry;
  readonly installState: "installed" | "installed_not_runnable";
  readonly configStatus: "empty" | "unknown" | "official_only";
  readonly message?: string;
}

export interface FirstUseEnvironmentSnapshot {
  readonly phase: Exclude<FirstUseProbePhase, "probing">;
  readonly isOnline: boolean;
  readonly readyEndpoints: readonly FirstUseModelEndpointSummary[];
  readonly localReadyEndpoints: readonly FirstUseModelEndpointSummary[];
  readonly installedMissingAccount: readonly InstalledMissingAccountObservation[];
  readonly notInstalledEntries: readonly AgentCatalogEntry[];
  readonly unconfirmedEntries: readonly AgentCatalogEntry[];
  readonly checkedAtMs: number;
}

export interface ClassifyFirstUseStateInput {
  readonly isOnline: boolean;
  readonly readyCount: number;
  readonly installedMissingCount: number;
  readonly notInstalledCount: number;
  readonly unconfirmedCount: number;
}

const LOOPBACK_HOSTS = new Set(["localhost", "127.0.0.1", "::1", "[::1]"]);

export function isLoopbackBaseUrl(url: string | null | undefined): boolean {
  if (!url || !url.trim()) return false;
  try {
    const parsed = new URL(url.trim());
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
      return false;
    }
    return LOOPBACK_HOSTS.has(parsed.hostname.toLowerCase());
  } catch {
    return false;
  }
}

function billingDisclosureFor(
  displayName: string,
  source: FirstUseBillingSource,
): string {
  switch (source) {
    case "local_model":
      return `计费源：本机 ${displayName} 本地模型接口（不外发云端，无云端 API 计费）`;
    case "official_account":
      return `计费源：沿用你在 ${displayName} 中已登录的官方账号额度，FyAgent 不代扣费`;
    case "personal_api_key":
      return "计费源：使用你自己的个人 API Key 结算，FyAgent 不提供云端代付";
    case "custom_gateway":
      return "计费源：使用你指定的自定义网关结算，FyAgent 不提供云端代付";
    case "existing_live_config":
      return `计费源：沿用本机 ${displayName} 现有配置文件中的账号或接口计费，FyAgent 不代扣费`;
  }
}

/**
 * Read-only live configuration inspection (#510 + frontend/first-use-guide spec).
 * Never mutates config files, never probes remote models, and never mistakes
 * DB-only records or absent/unreadable live reads for real configuration.
 */
export async function inspectExistingAgentConfiguration(
  ports: FeaturePorts,
  agentId: AgentCatalogId,
): Promise<AgentConfigInspection> {
  try {
    if (
      agentId === "codex" ||
      agentId === "claude-code" ||
      agentId === "grokbuild"
    ) {
      const app = agentId === "claude-code" ? "claude" : agentId;
      const summary = await ports.providers.getSummary(app);
      const live = summary.live;
      if (!live || live.target !== app || live.state === "unreadable") {
        return {
          status: "unknown",
          message: "无法读取实际配置文件，请重试或进入软件详情查看。",
        };
      }
      if (live.state === "configured") {
        const modelId = live.connection.modelId ?? null;
        const baseUrl = live.connection.baseUrl ?? null;
        const details = [
          modelId ? `模型：${modelId}` : null,
          baseUrl ? `服务地址：${baseUrl}` : null,
        ].filter(Boolean);
        return {
          status: "configured",
          summary: details.join("；") || "实际配置文件中已有连接设置",
          modelId,
          baseUrl,
          isLocalModel: isLoopbackBaseUrl(baseUrl),
        };
      }
      return { status: "empty" };
    }

    if (agentId === "workbuddy") {
      const modelIds = await ports.workbuddy.getModelIds();
      if (modelIds?.ids && modelIds.ids.length > 0) {
        return {
          status: "configured",
          summary: `实际配置文件：已配置 ${modelIds.ids.length} 个模型`,
          modelId: modelIds.ids[0] ?? null,
          baseUrl: null,
          isLocalModel: false,
        };
      }
      return { status: "empty" };
    }

    if (agentId === "opencode") {
      const snapshot = await ports.opencodeModels.getSnapshot();
      if (snapshot?.exists && snapshot.providers?.length > 0) {
        const firstProvider = snapshot.providers[0];
        const firstModel =
          snapshot.selectedModel ?? firstProvider?.modelIds?.[0] ?? null;
        return {
          status: "configured",
          summary: `实际配置文件：已配置 ${snapshot.providers.length} 个模型提供商`,
          modelId: firstModel,
          baseUrl: null,
          isLocalModel: false,
        };
      }
      return { status: "empty" };
    }

    if (agentId === "omp") {
      const config = await ports.ompModels.readConfig();
      if (config.providers.length > 0) {
        const firstProvider = config.providers[0];
        const baseUrl = firstProvider?.baseUrl ?? null;
        const hasLocal = config.providers.some((provider) =>
          isLoopbackBaseUrl(provider.baseUrl),
        );
        return {
          status: "configured",
          summary: `实际配置文件：已配置 ${config.providers.length} 个模型提供商`,
          modelId:
            config.defaultModel ?? firstProvider?.models?.[0]?.id ?? null,
          baseUrl,
          isLocalModel: hasLocal,
        };
      }
      return { status: "empty" };
    }

    return { status: "empty" };
  } catch {
    return {
      status: "unknown",
      message: "读取当前配置失败，请重试或进入软件详情查看。",
    };
  }
}

export function classifyFirstUseState(
  input: ClassifyFirstUseStateInput,
): Exclude<FirstUseProbePhase, "probing"> {
  if (!input.isOnline) {
    return "offline";
  }
  if (input.readyCount > 0) {
    return "ready";
  }
  if (input.installedMissingCount > 0) {
    return "missing_account";
  }
  if (input.notInstalledCount > 0 && input.unconfirmedCount === 0) {
    return "not_installed";
  }
  return "unconfirmed";
}

function orderEntriesByPriority(
  entries: readonly AgentCatalogEntry[],
): AgentCatalogEntry[] {
  const rank = new Map<AgentCatalogId, number>(
    AGENT_DISPLAY_ORDER.map((id, index) => [id, index]),
  );
  return [...entries].sort(
    (a, b) =>
      (rank.get(a.id) ?? Number.MAX_SAFE_INTEGER) -
      (rank.get(b.id) ?? Number.MAX_SAFE_INTEGER),
  );
}

/**
 * Strictly read-only local environment probe over AGENT_REGISTRY-backed entries.
 * Never mutates files, never triggers installation, never probes remote endpoints,
 * and never equates "installed" with "model ready".
 */
export async function probeFirstUseEnvironment(
  ports: FeaturePorts,
  entries: readonly AgentCatalogEntry[],
  options: {
    readonly isOnline: boolean;
    readonly now?: () => number;
  },
): Promise<FirstUseEnvironmentSnapshot> {
  const ordered = orderEntriesByPriority(entries);
  const readyEndpoints: FirstUseModelEndpointSummary[] = [];
  const installedMissingAccount: InstalledMissingAccountObservation[] = [];
  const notInstalledEntries: AgentCatalogEntry[] = [];
  const unconfirmedEntries: AgentCatalogEntry[] = [];

  await Promise.all(
    ordered.map(async (entry) => {
      let readiness: AgentInstallReadiness;
      try {
        readiness = await ports.agentInstallReadiness.get(entry.id);
      } catch {
        unconfirmedEntries.push(entry);
        return;
      }

      if (readiness.installState === "not_installed") {
        notInstalledEntries.push(entry);
        return;
      }

      if (
        readiness.installState === "unknown" ||
        readiness.installState === "unavailable"
      ) {
        unconfirmedEntries.push(entry);
        return;
      }

      if (readiness.installState === "installed_not_runnable") {
        installedMissingAccount.push({
          entry,
          installState: "installed_not_runnable",
          configStatus: "unknown",
          message: "检测到安装残留或运行环境不完整，尚不可直接运行。",
        });
        return;
      }

      // installState === "installed": verify real live config or official login!
      if (isOfficialOnlyAgent(entry.id)) {
        if (readiness.authState === "logged_in") {
          readyEndpoints.push({
            agentId: entry.id,
            displayName: entry.displayName,
            modelId: null,
            baseUrl: null,
            summary: "已检测官方账号登录状态",
            billingSource: "official_account",
            billingDisclosure: billingDisclosureFor(
              entry.displayName,
              "official_account",
            ),
            isLocalModel: false,
          });
        } else {
          installedMissingAccount.push({
            entry,
            installState: "installed",
            configStatus: "official_only",
            message: "该软件仅支持官方模型，需在软件内完成官方登录。",
          });
        }
        return;
      }

      const inspection = await inspectExistingAgentConfiguration(
        ports,
        entry.id,
      );
      if (inspection.status === "configured") {
        const isLocal = Boolean(inspection.isLocalModel);
        const billingSource: FirstUseBillingSource = isLocal
          ? "local_model"
          : "existing_live_config";
        readyEndpoints.push({
          agentId: entry.id,
          displayName: entry.displayName,
          modelId: inspection.modelId ?? null,
          baseUrl: inspection.baseUrl ?? null,
          summary: inspection.summary,
          billingSource,
          billingDisclosure: billingDisclosureFor(
            entry.displayName,
            billingSource,
          ),
          isLocalModel: isLocal,
        });
        return;
      }

      if (readiness.authState === "logged_in") {
        readyEndpoints.push({
          agentId: entry.id,
          displayName: entry.displayName,
          modelId: null,
          baseUrl: null,
          summary: "已检测官方账号登录状态",
          billingSource: "official_account",
          billingDisclosure: billingDisclosureFor(
            entry.displayName,
            "official_account",
          ),
          isLocalModel: false,
        });
        return;
      }

      installedMissingAccount.push({
        entry,
        installState: "installed",
        configStatus: inspection.status === "unknown" ? "unknown" : "empty",
        message:
          inspection.status === "unknown"
            ? inspection.message
            : "已安装软件，但尚未检测到可用的模型或账号连接。",
      });
    }),
  );

  // Preserve deterministic display priority after concurrent Promise.all resolution
  const priorityOrder = new Map<AgentCatalogId, number>(
    ordered.map((entry, index) => [entry.id, index]),
  );
  const byOrder = (a: AgentCatalogId, b: AgentCatalogId) =>
    (priorityOrder.get(a) ?? 0) - (priorityOrder.get(b) ?? 0);

  readyEndpoints.sort((a, b) => byOrder(a.agentId, b.agentId));
  installedMissingAccount.sort((a, b) => byOrder(a.entry.id, b.entry.id));
  notInstalledEntries.sort((a, b) => byOrder(a.id, b.id));
  unconfirmedEntries.sort((a, b) => byOrder(a.id, b.id));

  const localReadyEndpoints = readyEndpoints.filter(
    (endpoint) => endpoint.isLocalModel,
  );
  const phase = classifyFirstUseState({
    isOnline: options.isOnline,
    readyCount: readyEndpoints.length,
    installedMissingCount: installedMissingAccount.length,
    notInstalledCount: notInstalledEntries.length,
    unconfirmedCount: unconfirmedEntries.length,
  });

  return {
    phase,
    isOnline: options.isOnline,
    readyEndpoints,
    localReadyEndpoints,
    installedMissingAccount,
    notInstalledEntries,
    unconfirmedEntries,
    checkedAtMs: options.now ? options.now() : Date.now(),
  };
}
