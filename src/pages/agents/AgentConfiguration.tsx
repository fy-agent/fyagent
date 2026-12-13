import { useNavigate } from "react-router-dom";

import { getAgentBrand } from "../../shared/assets/agents";
import {
  appendAgentReturnToPath,
  type AgentReturnDescriptor,
} from "../../shared/features/agent-navigation";
import type { AgentInstallReadiness } from "../../shared/features/agent-install-readiness";
import type { ProductDirectoryEntry } from "../../shared/features/directory";
import type { ManagedAuthConsumer } from "../../shared/features/managed-auth";
import {
  useAgentAuthObservation,
  useInstalledSkills,
  useManagedAuthOverview,
  useMcpServers,
  useOmpConfig,
  useOpenCodeModelSnapshot,
  useProviderSummary,
  useTraeWorkModelIds,
  useWorkBuddyModelIds,
} from "../../shared/features/queries";
import type {
  AgentCatalogEntry,
  AgentCatalogId,
  ProviderAppId,
} from "../../shared/features/types";
import { FeatureTabPanel, FeatureTabs } from "../../shared/ui/FeatureTabs";
import { BrandIconFrame } from "../../shared/ui/catalog";
import { Button } from "../../shared/ui/Button";
import { EmptyState, InlineNotice } from "../../shared/ui/primitives";

import { AgentMcpSection, AgentSkillsSection } from "./AgentAssignmentSections";
import { AgentAuthStatusPanel } from "./AgentAuthStatusPanel";
import { AgentModelsSection } from "./AgentModelsSection";
import { AgentPromptsSection } from "./AgentPromptsSection";
import { AgentSourceLinks } from "./AgentSourceLinks";
import {
  isAgentExistenceProven,
  type AgentDirectoryRowObservation,
} from "./agentDirectoryScanProjection";
import type { AgentSection } from "./agentSections";

const ALL_SECTION_OPTIONS: ReadonlyArray<{ id: AgentSection; label: string }> =
  [
    { id: "models", label: "模型" },
    { id: "skills", label: "Skills" },
    { id: "mcp", label: "MCP" },
    { id: "prompts", label: "提示词" },
  ];

const MANAGED_AUTH_CONSUMER_BY_AGENT: Partial<
  Record<AgentCatalogId, ManagedAuthConsumer>
> = {
  codex: "codex",
  grokbuild: "grokbuild",
  opencode: "opencode",
};

type InstallDimensionState =
  | "pending"
  | "installed"
  | "installed_not_runnable"
  | "not_installed"
  | "unknown";

type ReadDimensionState =
  | "loading"
  | "ok"
  | "failed"
  | "unknown"
  | "unsupported";

function providerAppForAgent(agentId: AgentCatalogId): ProviderAppId | null {
  if (agentId === "claude-code") return "claude";
  if (agentId === "codex" || agentId === "grokbuild") return agentId;
  return null;
}

function formatAssignmentCount(
  pending: boolean,
  error: boolean,
  assigned: number,
  total: number,
): string {
  if (pending) return "读取中…";
  if (error) return "未知";
  return total > 0 ? `${assigned} / ${total} 个` : "0 个";
}

function resolveInstallDimension(
  agentId: AgentCatalogId,
  installReadiness: AgentInstallReadiness | undefined,
  installObservation: AgentDirectoryRowObservation | undefined,
): {
  state: InstallDimensionState;
  label: string;
  canPreconfigure: boolean;
} {
  const effectiveReadiness = installReadiness ?? installObservation?.readiness;
  if (!effectiveReadiness) {
    if (installObservation?.kind === "pending" && installObservation.scanning) {
      return { state: "pending", label: "扫描中…", canPreconfigure: false };
    }
    return { state: "unknown", label: "未知", canPreconfigure: false };
  }
  if (
    installObservation?.readFailed &&
    !isAgentExistenceProven(effectiveReadiness.installState)
  ) {
    return { state: "unknown", label: "未知", canPreconfigure: false };
  }
  switch (effectiveReadiness.installState) {
    case "installed":
      return { state: "installed", label: "已安装", canPreconfigure: false };
    case "installed_not_runnable":
      return {
        state: "installed_not_runnable",
        label: "已检测（暂不可运行）",
        canPreconfigure: false,
      };
    case "not_installed":
      if (agentId === "omp") {
        return {
          state: "not_installed",
          label: "未安装（可提前配置，安装后生效）",
          canPreconfigure: true,
        };
      }
      return {
        state: "not_installed",
        label: "未安装",
        canPreconfigure: false,
      };
    case "unavailable":
      return {
        state: "unknown",
        label: "未知（当前不可用）",
        canPreconfigure: false,
      };
    case "unknown":
      return { state: "unknown", label: "未知", canPreconfigure: false };
  }
}

function formatWorkBuddyDraftLabel(
  workBuddyDraftCount: number | null | undefined,
): string {
  if (
    typeof workBuddyDraftCount === "number" &&
    Number.isFinite(workBuddyDraftCount) &&
    workBuddyDraftCount >= 0
  ) {
    return `编辑中草稿 ${Math.floor(workBuddyDraftCount)} 个`;
  }
  return "编辑中草稿：未知";
}

function AgentOverviewCard({
  entry,
  installReadiness,
  installObservation,
  workBuddyDraftCount,
  effectiveSection,
  onSectionChange,
  onBack,
}: {
  entry: ProductDirectoryEntry;
  installReadiness?: AgentInstallReadiness;
  installObservation?: AgentDirectoryRowObservation;
  workBuddyDraftCount?: number | null;
  effectiveSection: AgentSection;
  onSectionChange: (section: AgentSection) => void;
  onBack: () => void;
}) {
  const navigate = useNavigate();
  const managedConsumer = MANAGED_AUTH_CONSUMER_BY_AGENT[entry.agentId] ?? null;
  const providerApp = providerAppForAgent(entry.agentId);
  const providerSummary = useProviderSummary(
    providerApp ?? "codex",
    providerApp !== null,
  );
  const workBuddyModels = useWorkBuddyModelIds(entry.agentId === "workbuddy");
  const traeModels = useTraeWorkModelIds(entry.agentId === "trae-work");
  const openCodeModels = useOpenCodeModelSnapshot(entry.agentId === "opencode");
  const ompConfig = useOmpConfig(entry.agentId === "omp");
  const managedOverview = useManagedAuthOverview(managedConsumer !== null);
  const authObservation = useAgentAuthObservation(
    entry.agentId,
    entry.agentId !== "omp" &&
      (managedConsumer === null || entry.agentId === "opencode"),
  );
  const supportsAssignments = entry.assignmentId !== null;
  const skillsQuery = useInstalledSkills(supportsAssignments);
  const mcpQuery = useMcpServers(supportsAssignments);

  const returnDescriptor = {
    agentId: entry.agentId,
    section: effectiveSection,
  } satisfies AgentReturnDescriptor;

  const openModels = () => {
    navigate(
      appendAgentReturnToPath(
        `/models?target=${encodeURIComponent(entry.modelTarget)}`,
        returnDescriptor,
      ),
    );
  };
  const openAuthConnections = (consumer: ManagedAuthConsumer) => {
    navigate(
      appendAgentReturnToPath(
        `/auth?consumer=${encodeURIComponent(consumer)}&view=connections`,
        returnDescriptor,
      ),
    );
  };

  const managedConnections = managedConsumer
    ? (managedOverview.data?.connections.filter(
        (connection) => connection.consumer === managedConsumer,
      ) ?? [])
    : [];
  const primaryManagedConnection =
    managedConnections.find((c) => c.authStatus === "requires_reauth") ??
    managedConnections.find(
      (c) => c.pendingRestart || c.authStatus === "pending_restart",
    ) ??
    managedConnections.find((c) => c.authStatus === "connected") ??
    managedConnections[0] ??
    null;

  const live =
    providerApp !== null && providerSummary.data?.live?.target === providerApp
      ? providerSummary.data.live
      : undefined;

  const installDimension = resolveInstallDimension(
    entry.agentId,
    installReadiness,
    installObservation,
  );
  const capabilityLabel =
    entry.modelCapability === "official-only"
      ? "仅支持官方模型"
      : "可配置自有模型";

  let configValue = "尚未配置";
  let savedConfigLabel = "0 个";
  let readStatus: { state: ReadDimensionState; label: string } = {
    state: "ok",
    label: "已读取",
  };
  let hasConfiguredModel = false;

  switch (entry.agentId) {
    case "codex": {
      const codexOfficialActive =
        primaryManagedConnection?.requestMode === "official_subscription" &&
        (primaryManagedConnection.authStatus === "connected" ||
          primaryManagedConnection.authStatus === "pending_restart" ||
          primaryManagedConnection.pendingRestart);
      const liveUnavailable =
        live?.state === "missing" ||
        live?.state === "not_configured" ||
        live?.state === "unreadable";
      const codexForwardedLabel =
        !liveUnavailable &&
        (primaryManagedConnection?.requestMode === "third_party_api" ||
          primaryManagedConnection?.requestMode === "provider_connections")
          ? (primaryManagedConnection.requestProviderLabel ?? "第三方 API")
          : null;
      const savedCount = Object.keys(
        providerSummary.data?.providers ?? {},
      ).length;

      if (providerSummary.isPending) {
        savedConfigLabel = "读取中…";
        readStatus = { state: "loading", label: "读取中…" };
        if (codexOfficialActive) {
          configValue = "官方订阅";
          hasConfiguredModel = true;
        } else {
          configValue = "读取中…";
        }
      } else if (providerSummary.isError) {
        savedConfigLabel = "未知";
        readStatus = { state: "failed", label: "读取失败" };
        if (codexOfficialActive) {
          configValue = "官方订阅";
          hasConfiguredModel = true;
        } else {
          configValue = "未知";
        }
      } else {
        savedConfigLabel = `${savedCount} 个方案`;
        if (codexOfficialActive) {
          readStatus =
            live?.state === "unreadable"
              ? { state: "failed", label: "配置文件不可读" }
              : { state: "ok", label: "已读取" };
          configValue =
            live?.state === "configured" && live.connection.modelId
              ? `官方订阅 · ${live.connection.modelId}`
              : "官方订阅";
          hasConfiguredModel = true;
        } else if (live?.state === "unreadable") {
          readStatus = { state: "failed", label: "配置文件不可读" };
          configValue = "未知";
        } else if (live?.state === "configured") {
          const modelId = live.connection.modelId;
          readStatus = { state: "ok", label: "已读取" };
          configValue =
            codexForwardedLabel && modelId
              ? `${codexForwardedLabel} · ${modelId}`
              : (modelId ?? codexForwardedLabel ?? "已生效");
          hasConfiguredModel = true;
        } else if (
          managedOverview.isPending &&
          managedOverview.failureCount === 0
        ) {
          readStatus = { state: "loading", label: "读取中…" };
          configValue = "读取中…";
        } else if (
          live?.state === "missing" ||
          live?.state === "not_configured"
        ) {
          readStatus = { state: "ok", label: "已读取" };
          configValue = "尚未配置";
        } else if (codexForwardedLabel) {
          readStatus = { state: "ok", label: "已读取" };
          configValue = codexForwardedLabel;
          hasConfiguredModel = true;
        } else {
          readStatus = { state: "unknown", label: "无法确认实际配置" };
          configValue = "未知";
        }
      }
      break;
    }
    case "claude-code":
    case "grokbuild": {
      if (providerSummary.isPending) {
        savedConfigLabel = "读取中…";
        readStatus = { state: "loading", label: "读取中…" };
        configValue = "读取中…";
      } else if (providerSummary.isError) {
        savedConfigLabel = "未知";
        readStatus = { state: "failed", label: "读取失败" };
        configValue = "未知";
      } else {
        const savedCount = Object.keys(
          providerSummary.data?.providers ?? {},
        ).length;
        savedConfigLabel = `${savedCount} 个方案`;
        if (live?.state === "unreadable") {
          readStatus = { state: "failed", label: "配置文件不可读" };
          configValue = "未知";
        } else if (
          live?.state === "missing" ||
          live?.state === "not_configured"
        ) {
          readStatus = { state: "ok", label: "已读取" };
          configValue = "尚未配置";
        } else if (live?.state === "configured") {
          readStatus = { state: "ok", label: "已读取" };
          configValue = live.connection.modelId ?? "已生效";
          hasConfiguredModel = true;
        } else {
          readStatus = { state: "unknown", label: "无法确认实际配置" };
          configValue = "未知";
        }
      }
      break;
    }
    case "workbuddy": {
      const draftLabel = formatWorkBuddyDraftLabel(workBuddyDraftCount);
      if (workBuddyModels.isPending) {
        savedConfigLabel = "读取中…";
        readStatus = { state: "loading", label: "读取中…" };
        configValue = "读取中…";
      } else if (workBuddyModels.isError) {
        savedConfigLabel = `已保存：未知 · ${draftLabel}`;
        readStatus = { state: "failed", label: "读取失败" };
        configValue = "未知";
      } else {
        const count = workBuddyModels.data?.ids.length ?? 0;
        savedConfigLabel = `已保存 ${count} 个 · ${draftLabel}`;
        readStatus = { state: "ok", label: "已读取" };
        if (count > 0) {
          configValue = `已保存 ${count} 个模型`;
          hasConfiguredModel = true;
        } else {
          configValue = "尚未配置";
        }
      }
      break;
    }
    case "trae-work": {
      if (traeModels.isPending) {
        savedConfigLabel = "读取中…";
        readStatus = { state: "loading", label: "读取中…" };
        configValue = "读取中…";
      } else if (traeModels.isError) {
        savedConfigLabel = "未知";
        readStatus = { state: "failed", label: "读取失败" };
        configValue = "未知";
      } else {
        const count = traeModels.data?.modelIds.length ?? 0;
        savedConfigLabel = `已观测 ${count} 个`;
        readStatus = { state: "ok", label: "已读取" };
        if (count > 0) {
          configValue = `已观测 ${count} 个官方模型`;
          hasConfiguredModel = true;
        } else {
          configValue = "尚未配置";
        }
      }
      break;
    }
    case "qoderwork": {
      savedConfigLabel = "未知（仅官方应用内管理）";
      readStatus = { state: "unsupported", label: "不支持读取" };
      configValue = "未知（由官方应用管理）";
      hasConfiguredModel = false;
      break;
    }
    case "opencode": {
      if (openCodeModels.isPending) {
        savedConfigLabel = "读取中…";
        readStatus = { state: "loading", label: "读取中…" };
        configValue = "读取中…";
      } else if (openCodeModels.isError) {
        savedConfigLabel = "未知";
        readStatus = { state: "failed", label: "读取失败" };
        configValue = "未知";
      } else {
        const providers = openCodeModels.data?.providers ?? [];
        const selectedModel = openCodeModels.data?.selectedModel;
        const providerCount = providers.length;
        const modelCount = providers.reduce(
          (sum, provider) => sum + provider.modelIds.length,
          0,
        );
        readStatus = { state: "ok", label: "已读取" };
        savedConfigLabel =
          modelCount > 0
            ? `${modelCount} 个模型（${providerCount} 个服务商）`
            : `${providerCount} 个服务商`;
        if (selectedModel) {
          configValue = selectedModel;
          hasConfiguredModel = true;
        } else if (providerCount > 0) {
          configValue = `已连接 ${providerCount} 个服务商`;
          hasConfiguredModel = true;
        } else {
          configValue = "尚未配置";
        }
      }
      break;
    }
    case "omp": {
      if (ompConfig.isPending) {
        savedConfigLabel = "读取中…";
        readStatus = { state: "loading", label: "读取中…" };
        configValue = "读取中…";
      } else if (ompConfig.isError) {
        savedConfigLabel = "未知";
        readStatus = { state: "failed", label: "读取失败" };
        configValue = "未知";
      } else {
        const providers = ompConfig.data?.providers ?? [];
        const defaultModel = ompConfig.data?.defaultModel;
        const providerCount = providers.length;
        const modelCount = providers.reduce(
          (sum, provider) => sum + provider.models.length,
          0,
        );
        readStatus = { state: "ok", label: "已读取" };
        savedConfigLabel =
          modelCount > 0
            ? `${modelCount} 个模型（${providerCount} 个服务商）`
            : `${providerCount} 个服务商`;
        if (defaultModel) {
          configValue = defaultModel;
          hasConfiguredModel = true;
        } else if (providerCount > 0) {
          configValue = `已配置 ${providerCount} 个服务商`;
          hasConfiguredModel = true;
        } else {
          configValue = "尚未配置";
        }
      }
      break;
    }
  }

  let authValue = "未知";
  if (entry.agentId === "omp") {
    if (ompConfig.isPending) {
      authValue = "读取中…";
    } else if (ompConfig.isError) {
      authValue = "未知";
    } else {
      const providers = ompConfig.data?.providers ?? [];
      const defaultProviderId =
        ompConfig.data?.defaultModel?.split("/")[0] ?? null;
      const activeProvider =
        (defaultProviderId
          ? providers.find((item) => item.id === defaultProviderId)
          : undefined) ??
        providers[0] ??
        null;
      if (providers.length === 0) {
        authValue = "未配置鉴权";
      } else if (activeProvider?.auth === "none") {
        authValue = "本地无鉴权";
      } else if (activeProvider?.auth && activeProvider.auth !== "apiKey") {
        authValue =
          activeProvider.auth === "oauth"
            ? "OAuth 鉴权"
            : `${activeProvider.auth} 鉴权`;
      } else if (activeProvider?.hasCommandKey) {
        authValue = "命令凭据鉴权";
      } else if (
        activeProvider?.hasApiKey ||
        activeProvider?.auth === "apiKey"
      ) {
        authValue = "API Key 鉴权";
      } else if (providers.every((item) => item.auth === "none")) {
        authValue = "本地无鉴权";
      } else {
        authValue = "按服务商配置";
      }
    }
  } else if (managedConsumer) {
    const openCodeObservedProviders =
      entry.agentId === "opencode" &&
      authObservation.data?.kind === "provider_connections" &&
      authObservation.data.authority === "verified"
        ? authObservation.data.providers
        : [];
    if (
      managedOverview.isPending &&
      (entry.agentId !== "opencode" || authObservation.isPending)
    ) {
      authValue = "读取中…";
    } else if (primaryManagedConnection?.authStatus === "requires_reauth") {
      authValue = "需要重新登录";
    } else if (
      primaryManagedConnection &&
      (primaryManagedConnection.pendingRestart ||
        primaryManagedConnection.authStatus === "pending_restart")
    ) {
      authValue = "待重启生效";
    } else if (
      primaryManagedConnection?.authStatus === "connected" &&
      !primaryManagedConnection.reasonCodes.includes(
        "native_projection_unavailable",
      )
    ) {
      const account = primaryManagedConnection.accountId
        ? managedOverview.data?.accounts.find(
            (item) => item.accountId === primaryManagedConnection.accountId,
          )
        : null;
      authValue = account ? `已连接 · ${account.login}` : "已连接";
    } else if (openCodeObservedProviders.length > 0) {
      authValue = `已连接 ${openCodeObservedProviders.length} 个服务商`;
    } else if (
      primaryManagedConnection &&
      primaryManagedConnection.accountId !== null
    ) {
      authValue = "账号已保存（未连接）";
    } else if (
      primaryManagedConnection?.reasonCodes.includes(
        "native_projection_unavailable",
      )
    ) {
      authValue =
        entry.agentId === "grokbuild" ? "官方 CLI 登录" : "官方应用内登录";
    } else if (managedOverview.isError) {
      authValue = "未知";
    } else if (!primaryManagedConnection) {
      authValue = "未检测到连接";
    } else if (primaryManagedConnection.authStatus === "disconnected") {
      authValue = "未连接";
    }
  } else if (authObservation.isPending) {
    authValue = "读取中…";
  } else if (authObservation.isError) {
    authValue = "未知";
  } else if (authObservation.data) {
    const obs = authObservation.data;
    if (obs.kind === "account" && obs.authority === "verified") {
      authValue =
        obs.state === "logged_in"
          ? "已登录"
          : obs.state === "logged_out"
            ? "未登录"
            : "未知";
    } else if (obs.kind === "handoff_only") {
      authValue = "官方应用内登录";
    } else if (
      obs.kind === "provider_connections" &&
      obs.authority === "verified"
    ) {
      authValue =
        obs.providers.length > 0
          ? `已连接 ${obs.providers.length} 个`
          : "未连接";
    }
  }

  const skills = skillsQuery.data ?? [];
  const servers = Object.values(mcpQuery.data ?? {});
  const assignedSkills = entry.assignmentId
    ? skills.filter((skill) => Boolean(skill.apps[entry.assignmentId])).length
    : 0;
  const assignedMcp = entry.assignmentId
    ? servers.filter((server) => Boolean(server.apps[entry.assignmentId]))
        .length
    : 0;

  const blockedByNotInstalled =
    installDimension.state === "not_installed" &&
    !installDimension.canPreconfigure;
  const readUnconfirmed =
    readStatus.state === "failed" || readStatus.state === "unknown";

  let nextStep: { label: string; hint: string; onAction: () => void };
  if (blockedByNotInstalled) {
    nextStep = {
      label: "返回软件目录安装",
      hint: `尚未检测到已安装的 ${entry.displayName}，请返回软件目录完成安装后再配置。`,
      onAction: onBack,
    };
  } else if (
    managedConsumer &&
    primaryManagedConnection?.authStatus === "requires_reauth"
  ) {
    nextStep = {
      label: "重新登录账号",
      hint: "当前账号登录已失效，重新登录后可恢复使用。",
      onAction: () => openAuthConnections(managedConsumer),
    };
  } else if (
    entry.agentId === "codex" &&
    (primaryManagedConnection?.pendingRestart ||
      primaryManagedConnection?.authStatus === "pending_restart")
  ) {
    nextStep = {
      label: "查看连接状态",
      hint: "配置已写入，完全退出并重新打开 Codex 后生效。",
      onAction: () => openAuthConnections("codex"),
    };
  } else if (
    entry.agentId === "codex" &&
    primaryManagedConnection?.authStatus === "connected" &&
    primaryManagedConnection.officialSessionPreserved &&
    (primaryManagedConnection.requestMode === "third_party_api" ||
      primaryManagedConnection.requestMode === "provider_connections")
  ) {
    const canSwitchToOfficial =
      primaryManagedConnection.allowedActions.includes("switch_to_official") ||
      primaryManagedConnection.allowedActions.includes("connect_account");
    nextStep = {
      label: canSwitchToOfficial ? "切回官方账号" : "查看连接状态",
      hint: canSwitchToOfficial
        ? `当前请求走 ${primaryManagedConnection.requestProviderLabel ?? "第三方 API"}（官方登录已保留）。`
        : `当前请求走 ${primaryManagedConnection.requestProviderLabel ?? "第三方 API"}（官方登录已保留），可在软件连接中查看或调整来源。`,
      onAction: () => openAuthConnections("codex"),
    };
  } else if (readUnconfirmed) {
    if (entry.modelCapability === "configurable") {
      nextStep = {
        label: "查看模型配置",
        hint: "当前模型配置状态未知，请前往模型管理核对或稍后重试。",
        onAction: openModels,
      };
    } else {
      nextStep = {
        label: effectiveSection === "skills" ? "配置 MCP" : "配置 Skills",
        hint: "暂时无法读取官方模型状态（当前未知），可在此统一分配 Skills 与 MCP。",
        onAction: () =>
          onSectionChange(effectiveSection === "skills" ? "mcp" : "skills"),
      };
    }
  } else if (!hasConfiguredModel && entry.modelCapability === "configurable") {
    if (entry.agentId === "omp" && installDimension.state === "not_installed") {
      nextStep = {
        label: "去配置模型",
        hint: "尚未安装 Oh My Pi (omp)，可提前配置，安装后生效。",
        onAction: openModels,
      };
    } else if (
      entry.agentId === "workbuddy" &&
      typeof workBuddyDraftCount === "number" &&
      workBuddyDraftCount > 0
    ) {
      nextStep = {
        label: "去配置模型",
        hint: `已有 ${Math.floor(workBuddyDraftCount)} 个编辑中草稿尚未保存，前往模型管理完成保存。`,
        onAction: openModels,
      };
    } else {
      nextStep = {
        label: "去配置模型",
        hint: "尚未检测到生效模型，前往模型管理完成配置。",
        onAction: openModels,
      };
    }
  } else if (supportsAssignments && skills.length > 0 && assignedSkills === 0) {
    nextStep = {
      label: "去启用 Skills",
      hint: "已有可用 Skills，可直接为当前软件开启。",
      onAction: () => onSectionChange("skills"),
    };
  } else if (supportsAssignments && servers.length > 0 && assignedMcp === 0) {
    nextStep = {
      label: "去启用 MCP",
      hint: "已有可用 MCP 服务，可直接为当前软件开启。",
      onAction: () => onSectionChange("mcp"),
    };
  } else if (entry.modelCapability === "configurable") {
    nextStep = {
      label: "调整模型配置",
      hint:
        entry.agentId === "omp" && installDimension.state === "not_installed"
          ? "已提前保存配置，安装 Oh My Pi (omp) 后生效。"
          : "配置已就绪，可按需切换模型或测试连通性。",
      onAction: openModels,
    };
  } else {
    nextStep = {
      label: effectiveSection === "skills" ? "配置 MCP" : "配置 Skills",
      hint: "官方模型由应用内管理，可在此统一分配 Skills 与 MCP。",
      onAction: () =>
        onSectionChange(effectiveSection === "skills" ? "mcp" : "skills"),
    };
  }

  return (
    <section className="fy-agent-overview-card" aria-label="当前配置与下一步">
      <div className="fy-agent-overview-heading">
        <div>
          <h2>当前配置与下一步</h2>
          <p>{nextStep.hint}</p>
        </div>
        <Button
          className="fy-control-button-primary"
          onClick={nextStep.onAction}
        >
          {nextStep.label}
        </Button>
      </div>
      <dl
        className="fy-agent-overview-grid"
        data-columns={supportsAssignments ? "4" : "3"}
      >
        <div data-dimension="install">
          <dt>安装状态</dt>
          <dd>{installDimension.label}</dd>
        </div>
        <div data-dimension="capability">
          <dt>能力限制</dt>
          <dd>{capabilityLabel}</dd>
        </div>
        <div data-dimension="saved-config">
          <dt>已保存配置</dt>
          <dd>{savedConfigLabel}</dd>
        </div>
        <div data-dimension="read-status">
          <dt>读取状态</dt>
          <dd>{readStatus.label}</dd>
        </div>
        <div data-dimension="current-config">
          <dt>当前配置</dt>
          <dd>{configValue}</dd>
        </div>
        <div data-dimension="auth">
          <dt>认证状态</dt>
          <dd>{authValue}</dd>
        </div>
        {supportsAssignments ? (
          <>
            <div>
              <dt>已启用 Skills</dt>
              <dd>
                {formatAssignmentCount(
                  skillsQuery.isPending,
                  skillsQuery.isError,
                  assignedSkills,
                  skills.length,
                )}
              </dd>
            </div>
            <div>
              <dt>已启用 MCP</dt>
              <dd>
                {formatAssignmentCount(
                  mcpQuery.isPending,
                  mcpQuery.isError,
                  assignedMcp,
                  servers.length,
                )}
              </dd>
            </div>
          </>
        ) : null}
      </dl>
    </section>
  );
}

export function AgentConfiguration({
  entry,
  catalogEntry,
  installReadiness,
  installObservation,
  workBuddyDraftCount,
  section,
  onSectionChange,
  onBack,
  keepingCurrent = false,
}: {
  entry: ProductDirectoryEntry;
  catalogEntry: AgentCatalogEntry;
  installReadiness?: AgentInstallReadiness;
  installObservation?: AgentDirectoryRowObservation;
  workBuddyDraftCount?: number | null;
  section: AgentSection;
  onSectionChange: (section: AgentSection) => void;
  onBack: () => void;
  keepingCurrent?: boolean;
}) {
  const navigate = useNavigate();
  const installDimension = resolveInstallDimension(
    entry.agentId,
    installReadiness,
    installObservation,
  );
  const notInstalled = installDimension.state === "not_installed";
  const officialOnly = entry.modelCapability === "official-only";
  const sectionOptions = ALL_SECTION_OPTIONS.filter((option) => {
    if (option.id === "skills" || option.id === "mcp") {
      return entry.assignmentId !== null;
    }
    if (option.id === "prompts" && entry.assignmentId === null) {
      return entry.promptAppId !== null;
    }
    return true;
  });
  const effectiveSection = sectionOptions.some((opt) => opt.id === section)
    ? section
    : "models";
  const openManagement = () => {
    const returnDescriptor = {
      agentId: entry.agentId,
      section: effectiveSection,
    } satisfies AgentReturnDescriptor;
    switch (effectiveSection) {
      case "models":
        navigate(
          appendAgentReturnToPath(
            `/models?target=${encodeURIComponent(entry.modelTarget)}`,
            returnDescriptor,
          ),
        );
        break;
      case "skills":
        navigate(appendAgentReturnToPath("/skills", returnDescriptor));
        break;
      case "mcp":
        navigate(appendAgentReturnToPath("/mcp", returnDescriptor));
        break;
      case "prompts":
        navigate(
          appendAgentReturnToPath(
            entry.promptAppId
              ? `/prompts?target=${entry.promptAppId}`
              : "/prompts",
            returnDescriptor,
          ),
        );
        break;
    }
  };

  return (
    <section
      className="fy-agent-configuration"
      aria-label={`${entry.displayName} 配置`}
    >
      <header className="fy-agent-config-header">
        <div className="fy-agent-config-identity">
          <BrandIconFrame asset={getAgentBrand(entry.agentId)} size="list" />
          <h1>{entry.displayName}</h1>
          {notInstalled ? (
            <span
              className="fy-agent-directory-status"
              data-status="not-installed"
            >
              未安装
            </span>
          ) : null}
          {officialOnly ? (
            <span className="fy-agent-official-only-badge">仅支持官方模型</span>
          ) : null}
        </div>
        <Button onClick={onBack}>返回</Button>
      </header>

      {entry.agentId === "omp" && notInstalled ? (
        <InlineNotice tone="info">
          Oh My Pi (omp) 尚未安装，可提前配置，安装后生效。
        </InlineNotice>
      ) : null}

      {keepingCurrent ? (
        <InlineNotice tone="info">
          已保留当前设置。下面仅查看已保存配置；未更改目标文件或发起模型检查。
        </InlineNotice>
      ) : null}

      <AgentOverviewCard
        entry={entry}
        installReadiness={installReadiness}
        installObservation={installObservation}
        workBuddyDraftCount={workBuddyDraftCount}
        effectiveSection={effectiveSection}
        onSectionChange={onSectionChange}
        onBack={onBack}
      />

      <details key={entry.agentId} className="fy-agent-source-details">
        <summary>官方资料与许可</summary>
        <AgentSourceLinks catalogLinks={catalogEntry.officialLinks} />
      </details>

      <FeatureTabs
        id="agent-configuration-sections"
        label={`${entry.displayName} 配置分段`}
        value={effectiveSection}
        options={sectionOptions}
        onChange={onSectionChange}
        className="fy-agent-config-tabs"
      />

      <FeatureTabPanel
        tabsId="agent-configuration-sections"
        layout="flow"
        value={effectiveSection}
        active
        className="fy-agent-config-body"
      >
        {effectiveSection === "models" ? (
          <>
            {entry.agentId !== "omp" ? (
              <AgentAuthStatusPanel agentId={entry.agentId} />
            ) : null}
            <AgentModelsSection
              entry={entry}
              catalogEntry={catalogEntry}
              onOpenManagement={openManagement}
            />
          </>
        ) : effectiveSection === "skills" ? (
          entry.assignmentId !== null ? (
            <AgentSkillsSection
              entry={entry}
              onOpenManagement={openManagement}
            />
          ) : (
            <EmptyState title="此应用暂不支持通过 FyAgent 分配 Skills" />
          )
        ) : effectiveSection === "mcp" ? (
          entry.assignmentId !== null ? (
            <AgentMcpSection entry={entry} onOpenManagement={openManagement} />
          ) : (
            <EmptyState title="此应用暂不支持通过 FyAgent 分配 MCP" />
          )
        ) : (
          <AgentPromptsSection
            entry={entry}
            onOpenManagement={openManagement}
          />
        )}
      </FeatureTabPanel>
    </section>
  );
}
