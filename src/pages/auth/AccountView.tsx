import type {
  ManagedAuthAccountQuota,
  ManagedAuthAccountSummary,
  ManagedAuthConnectionAction,
  ManagedAuthConnectionSummary,
  ManagedAuthConsumer,
  ManagedAuthOverview,
  ManagedAuthProvider,
  ManagedAuthReasonCode,
} from "../../shared/features/managed-auth";
import {
  CatalogDetail,
  CatalogList,
  CatalogMasterDetail,
  CatalogRail,
} from "../../shared/ui/catalog";
import { Button, PressableButton } from "../../shared/ui/Button";
import type { DialogOriginRef } from "../../shared/ui/dialogOrigin";
import { EmptyState, Input, InlineNotice } from "../../shared/ui/primitives";
import {
  AccountHealthBadge,
  AuthListItem,
  DefinitionRow,
  ProviderMark,
  ReasonList,
  StatusBadge,
} from "./common";
import {
  accountHealthPresentation,
  accountPageConnectionActionLabel,
  accountPageConnectionActions,
  connectableConnectionsForAccount,
  linkedConnectionsForAccount,
  connectionPhaseCopy,
  connectionStatusPresentation,
  loginRequiredConnectionsForAccount,
  formatAuthenticatedAt,
  accountQuotaCopy,
  formatVerifiedAt,
  managedAuthConsumerLabel,
  managedAuthManagerLabel,
  managedAuthProviderLabel,
  requestModeLabel,
  sortManagedAuthAccounts,
} from "./presentation";
import { summarizeConnections } from "./summary";

const PROVIDER_FILTERS: Array<ManagedAuthProvider | "all"> = [
  "all",
  "openai",
  "xai",
  "github_copilot",
];

function supportsAccountQuota(provider: ManagedAuthProvider): boolean {
  return provider === "openai" || provider === "xai";
}

function AccountConnection({
  originRef,
  account,
  connection,
  mutationBusy,
  actions,
  onAction,
  loginConnectLabel,
  onLoginConnect,
}: {
  account: ManagedAuthAccountSummary;
  connection: ManagedAuthConnectionSummary;
  mutationBusy: boolean;
  actions: ManagedAuthConnectionAction[];
  onAction: (
    connection: ManagedAuthConnectionSummary,
    action: ManagedAuthConnectionAction,
  ) => void;
  loginConnectLabel?: string;
  originRef?: DialogOriginRef;
  onLoginConnect?: () => void;
}) {
  const matchedAccount =
    connection.accountId === account.accountId ? account : null;
  const status = connectionStatusPresentation(
    connection.authStatus,
    connection.reasonCodes,
    connection.accountId,
  );
  const phase = connectionPhaseCopy(connection, matchedAccount);
  const isUnconfiguredUnknown =
    connection.requestMode === "unknown" &&
    connection.accountId === null &&
    connection.authStatus === "disconnected";
  const consumerLabel = managedAuthConsumerLabel(connection.consumer);
  const targetLabel = connection.targetLabel?.trim();
  const inlineSwitchToOfficial =
    connection.authStatus === "connected" &&
    connection.consumer === "codex" &&
    (connection.requestMode === "third_party_api" ||
      connection.requestMode === "provider_connections") &&
    actions.includes("switch_to_official");
  const bottomActions = inlineSwitchToOfficial
    ? actions.filter((action) => action !== "switch_to_official")
    : actions;
  return (
    <article className="fy-auth-connection-card">
      <div className="fy-auth-connection-card-heading">
        <div>
          <h4>{consumerLabel}</h4>
          {targetLabel && targetLabel !== consumerLabel ? (
            <p>{targetLabel}</p>
          ) : null}
        </div>
        <StatusBadge {...status} />
      </div>
      <div className="fy-auth-phase-row">
        <p className="fy-auth-phase">
          <strong>{phase.title}</strong>
          {phase.next}
        </p>
        {inlineSwitchToOfficial ? (
          <Button
            dialogOriginRef={originRef}
            disabled={mutationBusy}
            onClick={() => onAction(connection, "switch_to_official")}
          >
            {accountPageConnectionActionLabel("switch_to_official", connection)}
          </Button>
        ) : null}
      </div>
      <dl className="fy-feature-definition">
        <DefinitionRow label="当前请求">
          <span className="fy-auth-source-value">
            {isUnconfiguredUnknown ? (
              <StatusBadge label="未配置" tone="neutral" />
            ) : (
              <>
                <span>
                  {requestModeLabel(
                    connection.requestMode,
                    connection.requestProviderLabel,
                  )}
                </span>
                {connection.requestMode === "unknown" ? (
                  <StatusBadge label="来源未知" tone="warning" />
                ) : null}
              </>
            )}
          </span>
        </DefinitionRow>
        <DefinitionRow label="官方登录">
          {connection.officialSessionPreserved === null
            ? "不适用"
            : connection.officialSessionPreserved
              ? "已保留"
              : "未保留"}
        </DefinitionRow>
        <DefinitionRow label="自动续期">
          {managedAuthManagerLabel(connection.credentialManager)}
        </DefinitionRow>
      </dl>
      <ReasonList reasons={connection.reasonCodes} />
      {bottomActions.length > 0 || loginConnectLabel ? (
        <div className="fy-feature-actions">
          {bottomActions.map((action) => (
            <Button
              key={action}
              dialogOriginRef={originRef}
              disabled={mutationBusy}
              onClick={() => onAction(connection, action)}
            >
              {accountPageConnectionActionLabel(action, connection)}
            </Button>
          ))}
          {loginConnectLabel ? (
            <Button
              dialogOriginRef={originRef}
              disabled={mutationBusy}
              onClick={onLoginConnect}
            >
              {loginConnectLabel}
            </Button>
          ) : null}
        </div>
      ) : null}
    </article>
  );
}

function AccountDetail({
  originRef,
  account,
  connections,
  providers,
  lastVerifiedAt,
  quotaVerifiedAt,
  mutationBusy,
  quota,
  quotaPending,
  quotaReason,
  onBack,
  onReauthenticate,
  onSetDefault,
  onRemove,
  onRefreshQuota,
  onConnectionAction,
  onConnectViaLogin,
}: {
  account: ManagedAuthAccountSummary;
  originRef?: DialogOriginRef;
  connections: ManagedAuthConnectionSummary[];
  providers: ManagedAuthOverview["providers"];
  lastVerifiedAt?: number | null;
  quotaVerifiedAt?: number | null;
  mutationBusy: boolean;
  quota: ManagedAuthAccountQuota | null;
  quotaPending: boolean;
  quotaReason: ManagedAuthReasonCode | null;
  onBack: () => void;
  onReauthenticate: (account: ManagedAuthAccountSummary) => void;
  onSetDefault: (account: ManagedAuthAccountSummary) => void;
  onRemove: (account: ManagedAuthAccountSummary) => void;
  onRefreshQuota: () => void;
  onConnectionAction: (
    connection: ManagedAuthConnectionSummary,
    action: ManagedAuthConnectionAction,
  ) => void;
  onConnectViaLogin: (connection: ManagedAuthConnectionSummary) => void;
}) {
  const canReauthenticate = account.allowedActions.includes("reauthenticate");
  const canSetDefault = account.allowedActions.includes("set_default");
  const canRemove = account.allowedActions.includes("remove");
  const linkedConnections = linkedConnectionsForAccount(account, connections);
  const connectableConnections = connectableConnectionsForAccount(
    account,
    connections,
  );
  const loginRequiredConnections = loginRequiredConnectionsForAccount(
    account,
    connections,
    providers,
  );
  return (
    <CatalogDetail
      ariaLabel={`${account.login} 账号详情`}
      className="fy-auth-detail"
    >
      <Button className="fy-auth-mobile-back" onClick={onBack}>
        返回账号列表
      </Button>
      <header className="fy-auth-detail-header">
        <ProviderMark provider={account.provider} size="detail" />
        <div className="fy-auth-detail-title">
          <div className="fy-auth-detail-title-line">
            <h2 title={account.login}>{account.login}</h2>
            {account.isDefault ? (
              <StatusBadge label="默认账号" tone="neutral" />
            ) : null}
            <AccountHealthBadge health={account.health} />
          </div>
          <p>
            {managedAuthProviderLabel(account.provider)}
            {account.planSummary ? ` · ${account.planSummary}` : ""}
            {account.provider !== "github_copilot"
              ? ` · 成员标识 ${account.accountId.slice(-8)}`
              : ""}
          </p>
        </div>
      </header>

      <ReasonList reasons={account.reasonCodes} />

      <section
        className="fy-auth-section"
        aria-labelledby="fy-auth-account-status"
      >
        <div className="fy-auth-section-heading">
          <div>
            <h3 id="fy-auth-account-status">账号状态</h3>
          </div>
          <div className="fy-feature-actions">
            {canReauthenticate ? (
              <Button
                disabled={mutationBusy}
                onClick={() => onReauthenticate(account)}
                dialogOriginRef={originRef}
              >
                重新登录
              </Button>
            ) : null}
            {!account.isDefault && canSetDefault ? (
              <Button
                disabled={mutationBusy}
                onClick={() => onSetDefault(account)}
              >
                设为默认
              </Button>
            ) : null}
            {supportsAccountQuota(account.provider) ? (
              <Button
                disabled={mutationBusy || quotaPending}
                onClick={onRefreshQuota}
              >
                刷新额度
              </Button>
            ) : null}
          </div>
        </div>
        <dl className="fy-feature-definition fy-auth-definition">
          <DefinitionRow label="账号名称">
            {account.displayName ?? "未设置"}
          </DefinitionRow>
          <DefinitionRow label="上次认证">
            {formatAuthenticatedAt(account.lastAuthenticatedAt)}
          </DefinitionRow>
          <DefinitionRow label="核验时间">
            {formatVerifiedAt(lastVerifiedAt)}
          </DefinitionRow>
          <DefinitionRow label="额度状态">
            {supportsAccountQuota(account.provider)
              ? (() => {
                  const activeQuota =
                    quota?.accountId === account.accountId ? quota : null;
                  const text = accountQuotaCopy({
                    quota: activeQuota,
                    pending: quotaPending,
                    reason: quotaReason,
                  });
                  const effectiveQuotaVerifiedAt =
                    activeQuota?.checkedAt || quotaVerifiedAt;
                  return activeQuota?.windows.length && effectiveQuotaVerifiedAt
                    ? `${text}（核验于 ${formatVerifiedAt(effectiveQuotaVerifiedAt)}）`
                    : text;
                })()
              : (account.quotaSummary ?? "暂不可查")}
          </DefinitionRow>
        </dl>
      </section>

      <section
        className="fy-auth-section"
        aria-labelledby="fy-auth-account-connections"
      >
        <div className="fy-auth-section-heading">
          <div>
            <h3 id="fy-auth-account-connections">已连接软件</h3>
          </div>
        </div>
        {linkedConnections.length === 0 ? (
          <InlineNotice>
            <span>此账号尚未连接任何软件，可在下方选择绑定。</span>
          </InlineNotice>
        ) : (
          <div className="fy-auth-connection-grid">
            {linkedConnections.map((connection) => (
              <AccountConnection
                key={connection.connectionId}
                account={account}
                connection={connection}
                mutationBusy={mutationBusy}
                actions={accountPageConnectionActions(
                  connection,
                  account.accountId,
                )}
                onAction={onConnectionAction}
                originRef={originRef}
              />
            ))}
          </div>
        )}
      </section>

      {connectableConnections.length > 0 ||
      loginRequiredConnections.length > 0 ? (
        <section
          className="fy-auth-section"
          aria-labelledby="fy-auth-account-connect"
        >
          <div className="fy-auth-section-heading">
            <div>
              <h3 id="fy-auth-account-connect">连接到软件</h3>
            </div>
          </div>
          <div className="fy-auth-connection-grid">
            {connectableConnections.map((connection) => (
              <AccountConnection
                key={connection.connectionId}
                account={account}
                connection={connection}
                mutationBusy={mutationBusy}
                actions={accountPageConnectionActions(
                  connection,
                  account.accountId,
                )}
                onAction={onConnectionAction}
                originRef={originRef}
              />
            ))}
            {loginRequiredConnections.map((connection) => (
              <AccountConnection
                key={connection.connectionId}
                account={account}
                connection={connection}
                mutationBusy={mutationBusy}
                actions={[]}
                onAction={onConnectionAction}
                loginConnectLabel={`连接 ${managedAuthConsumerLabel(connection.consumer)}`}
                originRef={originRef}
                onLoginConnect={() => onConnectViaLogin(connection)}
              />
            ))}
          </div>
        </section>
      ) : null}

      {canRemove ? (
        <div className="fy-feature-actions">
          <Button
            className="fy-control-button-danger"
            disabled={mutationBusy}
            onClick={() => onRemove(account)}
            dialogOriginRef={originRef}
          >
            移除账号
          </Button>
        </div>
      ) : null}
    </CatalogDetail>
  );
}

export function AccountView({
  originRef,
  overview,
  lastVerifiedAt,
  quotaVerifiedAt,
  selectedAccountId,
  preferredConsumer,
  search,
  providerFilter,
  mutationBusy,
  quota,
  quotaPending,
  quotaReason,
  onSearchChange,
  onProviderFilterChange,
  onSelectAccount,
  onClearSelection,
  onClearPreferredConsumer,
  onAddAccount,
  onReauthenticate,
  onSetDefault,
  onRemove,
  onRefreshQuota,
  onConnectionAction,
  onConnectViaLogin,
}: {
  overview: ManagedAuthOverview;
  originRef?: DialogOriginRef;
  lastVerifiedAt?: number | null;
  quotaVerifiedAt?: number | null;
  selectedAccountId: string | null;
  preferredConsumer: ManagedAuthConsumer | null;
  search: string;
  providerFilter: ManagedAuthProvider | "all";
  mutationBusy: boolean;
  quota: ManagedAuthAccountQuota | null;
  quotaPending: boolean;
  quotaReason: ManagedAuthReasonCode | null;
  onSearchChange: (value: string) => void;
  onProviderFilterChange: (value: ManagedAuthProvider | "all") => void;
  onSelectAccount: (accountId: string) => void;
  onClearSelection: () => void;
  onClearPreferredConsumer?: () => void;
  onAddAccount: () => void;
  onReauthenticate: (account: ManagedAuthAccountSummary) => void;
  onSetDefault: (account: ManagedAuthAccountSummary) => void;
  onRemove: (account: ManagedAuthAccountSummary) => void;
  onRefreshQuota: () => void;
  onConnectionAction: (
    connection: ManagedAuthConnectionSummary,
    action: ManagedAuthConnectionAction,
  ) => void;
  onConnectViaLogin: (connection: ManagedAuthConnectionSummary) => void;
}) {
  const normalizedSearch = search.trim().toLocaleLowerCase();
  const sortedAccounts = sortManagedAuthAccounts(
    overview.accounts,
    overview.connections,
    preferredConsumer,
  );
  const accounts = sortedAccounts.filter((account) => {
    if (providerFilter !== "all" && account.provider !== providerFilter) {
      return false;
    }
    if (!normalizedSearch) return true;
    return [account.login, account.displayName, account.planSummary]
      .filter((value): value is string => value !== null)
      .some((value) => value.toLocaleLowerCase().includes(normalizedSearch));
  });
  const selectedAccount = overview.accounts.find(
    (account) => account.accountId === selectedAccountId,
  );

  if (overview.accounts.length === 0) {
    return (
      <EmptyState
        title={
          preferredConsumer === "codex"
            ? "Codex 还没有可用的 OpenAI 账号"
            : preferredConsumer
              ? `${managedAuthConsumerLabel(preferredConsumer)} 还没有可用账号`
              : "还没有官方账号"
        }
        description={
          preferredConsumer === "codex"
            ? "添加账号后可以在软件连接中绑定到 Codex。"
            : preferredConsumer
              ? `添加官方账号后，可在软件连接中查看 ${managedAuthConsumerLabel(preferredConsumer)} 的可用方式。`
              : "添加 OpenAI、xAI 或 GitHub Copilot 账号后，可以在支持的软件之间管理连接。"
        }
        actions={
          <div className="fy-feature-actions">
            {preferredConsumer && onClearPreferredConsumer ? (
              <Button
                type="button"
                aria-label={`清除筛选：${managedAuthConsumerLabel(preferredConsumer)}`}
                onClick={onClearPreferredConsumer}
              >
                筛选：{managedAuthConsumerLabel(preferredConsumer)} ×
              </Button>
            ) : null}
            <Button
              className="fy-control-button-primary"
              disabled={mutationBusy}
              dialogOriginRef={originRef}
              onClick={onAddAccount}
            >
              添加账号
            </Button>
          </div>
        }
      />
    );
  }

  return (
    <CatalogMasterDetail className="fy-auth-master-detail">
      <CatalogRail
        ariaLabel="官方账号列表"
        title="账号"
        meta={
          accounts.length !== overview.accounts.length
            ? `${accounts.length} / ${overview.accounts.length}`
            : undefined
        }
        className="fy-auth-rail"
      >
        <div className="fy-auth-account-toolbar">
          <Input
            type="search"
            value={search}
            onChange={(event) => onSearchChange(event.currentTarget.value)}
            placeholder="搜索账号"
            aria-label="搜索账号"
          />
          {preferredConsumer && onClearPreferredConsumer ? (
            <div
              className="fy-auth-filter-row"
              role="group"
              aria-label="当前软件筛选"
            >
              <PressableButton
                type="button"
                aria-pressed="true"
                aria-label={`清除筛选：${managedAuthConsumerLabel(preferredConsumer)}`}
                onClick={onClearPreferredConsumer}
              >
                筛选：{managedAuthConsumerLabel(preferredConsumer)} ×
              </PressableButton>
            </div>
          ) : null}
          <div className="fy-auth-filter-row" aria-label="按账号类型筛选">
            {PROVIDER_FILTERS.map((provider) => (
              <PressableButton
                key={provider}
                type="button"
                aria-pressed={providerFilter === provider}
                onClick={() => onProviderFilterChange(provider)}
              >
                {provider === "all"
                  ? "全部"
                  : managedAuthProviderLabel(provider)}
              </PressableButton>
            ))}
          </div>
        </div>
        {accounts.length === 0 ? (
          <InlineNotice>没有符合当前筛选条件的账号。</InlineNotice>
        ) : (
          <CatalogList>
            {accounts.map((account) => {
              const health = accountHealthPresentation(account.health);
              const linkedConnections = linkedConnectionsForAccount(
                account,
                overview.connections,
              );
              const consumers = linkedConnections
                .filter(
                  (connection) =>
                    connection.authStatus === "connected" &&
                    !connection.pendingRestart,
                )
                .map((connection) =>
                  managedAuthConsumerLabel(connection.consumer),
                );
              const connectionLabel =
                account.health === "ready"
                  ? consumers.length > 0
                    ? `已连接：${[...new Set(consumers)].join("、")}`
                    : linkedConnections.some(
                          (connection) =>
                            connection.pendingRestart ||
                            connection.authStatus === "pending_restart",
                        )
                      ? "配置已写入，等待重启"
                      : linkedConnections.length > 0
                        ? summarizeConnections(linkedConnections).label
                        : "账号已登录，尚未连接软件"
                  : health.label;
              const plan = account.planSummary;
              const summary = account.quotaSummary;
              const quotaLabel = summary
                ?.replace(/(\d+) 小时剩余 /g, "$1h余")
                .replace(/(\d+) 天剩余 /g, "$1d余");
              const fullLabel = [plan, summary, connectionLabel]
                .filter(Boolean)
                .join(" · ");
              return (
                <AuthListItem
                  key={account.accountId}
                  selected={account.accountId === selectedAccountId}
                  label={account.login}
                  leading={<ProviderMark provider={account.provider} />}
                  summary={
                    <span title={fullLabel}>
                      {plan && <span>{plan.replace(/^ChatGPT /, "")} · </span>}
                      {quotaLabel && <span>{quotaLabel} · </span>}
                      <span>{connectionLabel}</span>
                    </span>
                  }
                  trailing={
                    account.isDefault ? (
                      <StatusBadge label="默认" tone="neutral" />
                    ) : undefined
                  }
                  onSelect={() => onSelectAccount(account.accountId)}
                  testId={`managed-auth-account-${account.accountId}`}
                />
              );
            })}
          </CatalogList>
        )}
      </CatalogRail>
      {selectedAccount ? (
        <AccountDetail
          originRef={originRef}
          account={selectedAccount}
          connections={overview.connections}
          providers={overview.providers}
          lastVerifiedAt={lastVerifiedAt}
          quotaVerifiedAt={quotaVerifiedAt}
          mutationBusy={mutationBusy}
          quota={quota}
          quotaPending={quotaPending}
          quotaReason={quotaReason}
          onBack={onClearSelection}
          onReauthenticate={onReauthenticate}
          onSetDefault={onSetDefault}
          onRemove={onRemove}
          onRefreshQuota={onRefreshQuota}
          onConnectionAction={onConnectionAction}
          onConnectViaLogin={onConnectViaLogin}
        />
      ) : (
        <CatalogDetail ariaLabel="账号详情" className="fy-auth-detail">
          <EmptyState title="选择一个账号" />
        </CatalogDetail>
      )}
    </CatalogMasterDetail>
  );
}
