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
  if (error) return "暂无法读取";
  return total > 0 ? `${assigned} / ${total} 个` : "0 个";
}

function AgentOverviewCard({
  entry,
  installReadiness,
  effectiveSection,
  onSectionChange,
  onBack,
}: {
  entry: ProductDirectoryEntry;
  installReadiness?: AgentInstallReadiness;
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
  const savedProvider =
    providerApp !== null && providerSummary.data?.currentId
      ? providerSummary.data.providers[providerSummary.data.currentId]
      : undefined;

  let configValue = "尚未配置";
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
      if (providerSummary.isPending && managedOverview.isPending) {
        configValue = "读取中…";
      } else if (codexOfficialActive) {
        configValue =
          live?.state === "configured" && live.connection.modelId
            ? `官方订阅 · ${live.connection.modelId}`
            : "官方订阅";
        hasConfiguredModel = true;
      } else if (live?.state === "unreadable") {
        configValue = "实际配置不可读";
      } else if (live?.state === "configured") {
        const modelId = live.connection.modelId;
        configValue =
          codexForwardedLabel && modelId
            ? `${codexForwardedLabel} · ${modelId}`
            : (modelId ?? codexForwardedLabel ?? "已生效");
        hasConfiguredModel = true;
      } else if (
        providerSummary.isPending ||
        (managedOverview.isPending && managedOverview.failureCount === 0)
      ) {
        configValue = "读取中…";
      } else if (
        live?.state === "missing" ||
        live?.state === "not_configured"
      ) {
        configValue = "尚未配置";
      } else if (codexForwardedLabel) {
        configValue = codexForwardedLabel;
        hasConfiguredModel = true;
      } else if (live === undefined && savedProvider) {
        configValue = savedProvider.modelId ?? savedProvider.name;
        hasConfiguredModel = true;
      } else if (providerSummary.isError) {
        configValue = "暂无法读取";
      }
      break;
    }
    case "claude-code":
    case "grokbuild": {
      if (providerSummary.isPending) {
        configValue = "读取中…";
      } else if (providerSummary.isError) {
        configValue = "暂无法读取";
      } else if (live?.state === "unreadable") {
        configValue = "实际配置不可读";
      } else if (
        live?.state === "missing" ||
        live?.state === "not_configured"
      ) {
        configValue = "尚未配置";
      } else if (live?.state === "configured") {
        configValue = live.connection.modelId ?? "已生效";
        hasConfiguredModel = true;
      } else if (live === undefined && savedProvider) {
        configValue = savedProvider.modelId ?? savedProvider.name;
        hasConfiguredModel = true;
      }
      break;
    }
    case "workbuddy": {
      const count = workBuddyModels.data?.ids.length ?? 0;
      if (workBuddyModels.isPending) configValue = "读取中…";
      else if (workBuddyModels.isError) configValue = "暂无法读取";
      else if (count > 0) {
        configValue = `已配置 ${count} 个模型`;
        hasConfiguredModel = true;
      }
      break;
    }
    case "trae-work": {
      const count = traeModels.data?.modelIds.length ?? 0;
      if (traeModels.isPending) configValue = "读取中…";
      else if (traeModels.isError) configValue = "仅支持官方模型";
      else {
        configValue = count > 0 ? `官方模型 · ${count} 个` : "仅支持官方模型";
        hasConfiguredModel = true;
      }
      break;
    }
    case "qoderwork": {
      configValue = "仅支持官方模型";
      hasConfiguredModel = true;
      break;
    }
    case "opencode": {
      const selectedModel = openCodeModels.data?.selectedModel;
      const providerCount = openCodeModels.data?.providers.length ?? 0;
      if (openCodeModels.isPending) configValue = "读取中…";
      else if (openCodeModels.isError) configValue = "暂无法读取";
      else if (selectedModel) {
        configValue = selectedModel;
        hasConfiguredModel = true;
      } else if (providerCount > 0) {
        configValue = `已连接 ${providerCount} 个服务商`;
        hasConfiguredModel = true;
      }
      break;
    }
    case "omp": {
      const defaultModel = ompConfig.data?.defaultModel;
      const providerCount = ompConfig.data?.providers.length ?? 0;
      if (ompConfig.isPending) configValue = "读取中…";
      else if (ompConfig.isError) configValue = "暂无法读取";
      else if (defaultModel) {
        configValue = defaultModel;
        hasConfiguredModel = true;
      } else if (providerCount > 0) {
        configValue = `已配置 ${providerCount} 个服务商`;
        hasConfiguredModel = true;
      }
      break;
    }
  }

  const notInstalled =
    installReadiness?.installState === "not_installed" &&
    installReadiness.configurationEligibility.state !== "eligible";
  if (notInstalled && !hasConfiguredModel && configValue === "尚未配置") {
    configValue = "未安装";
  }

  let authValue = "暂无法确认";
  if (entry.agentId === "omp") {
    if (ompConfig.isPending) {
      authValue = "读取中…";
    } else if (ompConfig.isError) {
      authValue = "暂无法读取";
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
        authValue = "尚未配置";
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
    } else if (managedOverview.isError || !primaryManagedConnection) {
      authValue = "未检测到连接";
    } else if (primaryManagedConnection.authStatus === "disconnected") {
      authValue = "未连接";
    }
  } else if (authObservation.isPending) {
    authValue = "读取中…";
  } else if (authObservation.data) {
    const obs = authObservation.data;
    if (obs.kind === "account" && obs.authority === "verified") {
      authValue =
        obs.state === "logged_in"
          ? "已登录"
          : obs.state === "logged_out"
            ? "未登录"
            : "状态待确认";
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

  let nextStep: { label: string; hint: string; onAction: () => void };
  if (notInstalled) {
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
  } else if (!hasConfiguredModel && entry.modelCapability === "configurable") {
    nextStep = {
      label: "去配置模型",
      hint: "尚未检测到生效模型，前往模型管理完成配置。",
      onAction: openModels,
    };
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
      hint: "配置已就绪，可按需切换模型或测试连通性。",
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
        data-columns={supportsAssignments ? "4" : "2"}
      >
        <div>
          <dt>当前配置</dt>
          <dd>{configValue}</dd>
        </div>
        <div>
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
  section,
  onSectionChange,
  onBack,
  keepingCurrent = false,
}: {
  entry: ProductDirectoryEntry;
  catalogEntry: AgentCatalogEntry;
  installReadiness?: AgentInstallReadiness;
  section: AgentSection;
  onSectionChange: (section: AgentSection) => void;
  onBack: () => void;
  keepingCurrent?: boolean;
}) {
  const navigate = useNavigate();
  const notInstalled =
    installReadiness?.installState === "not_installed" &&
    installReadiness.configurationEligibility.state !== "eligible";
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
        </div>
        <Button onClick={onBack}>返回</Button>
      </header>

      {keepingCurrent ? (
        <InlineNotice tone="info">
          已保留当前设置。下面仅查看已保存配置；未更改目标文件或发起模型检查。
        </InlineNotice>
      ) : null}

      <AgentOverviewCard
        entry={entry}
        installReadiness={installReadiness}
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
