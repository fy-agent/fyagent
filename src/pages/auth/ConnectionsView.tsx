import type { ReactNode } from "react";
import { codexExternalLogin } from "../../shared/features/managed-auth";
import type {
  ManagedAuthConnectionAction,
  ManagedAuthConnectionSummary,
  ManagedAuthConsumer,
  ManagedAuthOverview,
} from "../../shared/features/managed-auth";
import {
  CatalogDetail,
  CatalogList,
  CatalogMasterDetail,
  CatalogRail,
} from "../../shared/ui/catalog";
import { Button } from "../../shared/ui/Button";
import type { DialogOriginRef } from "../../shared/ui/dialogOrigin";
import { EmptyState } from "../../shared/ui/primitives";
import { PersistentSurface } from "../../shared/ui/PersistentSurface";
import {
  connectionPresentation,
  summarizeConnections,
  summarizeVisibleSoftware,
} from "./summary";
import { GrokOfficialLogin } from "./GrokOfficialLogin";
import {
  AuthListItem,
  ConsumerBrandMark,
  DefinitionRow,
  ProviderMark,
  ReasonList,
  StatusBadge,
} from "./common";
import {
  connectionActionLabel,
  connectionPhaseCopy,
  formatVerifiedAt,
  managedAuthConsumerLabel,
  managedAuthManagerLabel,
  managedAuthProviderLabel,
  requestModeLabel,
} from "./presentation";

function ConnectionCard({
  originRef,
  connection,
  overview,
  lastVerifiedAt,
  mutationBusy,
  onAction,
  onStartLogin,
  onRefreshOverview,
}: {
  connection: ManagedAuthConnectionSummary;
  originRef?: DialogOriginRef;
  overview: ManagedAuthOverview;
  lastVerifiedAt?: number | null;
  mutationBusy: boolean;
  onAction: (
    connection: ManagedAuthConnectionSummary,
    action: ManagedAuthConnectionAction,
  ) => void;
  onStartLogin?: (connection: ManagedAuthConnectionSummary) => void;
  onRefreshOverview?: () => void;
}) {
  const account = connection.accountId
    ? (overview.accounts.find(
        (candidate) => candidate.accountId === connection.accountId,
      ) ?? null)
    : null;
  const status = connectionPresentation(connection, account);
  const phase = connectionPhaseCopy(connection, account);
  const isUnconfiguredUnknown =
    connection.requestMode === "unknown" &&
    connection.accountId === null &&
    connection.authStatus === "disconnected";
  const inlineOfficialAction: ManagedAuthConnectionAction | null =
    connection.consumer === "codex" &&
    (connection.requestMode === "third_party_api" ||
      connection.requestMode === "provider_connections")
      ? connection.allowedActions.includes("switch_to_official")
        ? "switch_to_official"
        : connection.allowedActions.includes("connect_account")
          ? "connect_account"
          : null
      : null;
  const bottomActions = inlineOfficialAction
    ? connection.allowedActions.filter(
        (action) => action !== inlineOfficialAction,
      )
    : connection.allowedActions;
  const canStartDirectLogin =
    onStartLogin !== undefined &&
    connection.authStatus === "disconnected" &&
    connection.accountId === null &&
    connection.provider !== null &&
    !connection.allowedActions.includes("connect_account") &&
    !connection.allowedActions.includes("switch_account") &&
    !codexExternalLogin(connection) &&
    !connection.reasonCodes.includes("native_projection_unavailable") &&
    !connection.reasonCodes.includes("connection_unavailable") &&
    !connection.reasonCodes.includes("observer_unavailable") &&
    overview.providers.some(
      (provider) =>
        provider.provider === connection.provider &&
        provider.available &&
        provider.consumers.includes(connection.consumer),
    );
  const visibleReasonCodes = connection.reasonCodes.filter(
    (reason) =>
      reason !== phase.explainedReason &&
      !(
        connection.accountId === null &&
        reason === "native_projection_unavailable"
      ),
  );

  const canRepairUnknownSource =
    connection.requestMode === "unknown" &&
    !(
      isUnconfiguredUnknown &&
      connection.reasonCodes.includes("native_projection_unavailable")
    ) &&
    !connection.allowedActions.includes("refresh") &&
    Boolean(onRefreshOverview);

  return (
    <article className="fy-auth-consumer-connection">
      <div className="fy-auth-connection-card-heading">
        <div className="fy-auth-connection-identity">
          {connection.provider ? (
            <ProviderMark provider={connection.provider} />
          ) : null}
          <div>
            <h3>
              {connection.provider
                ? managedAuthProviderLabel(connection.provider)
                : "软件状态"}
            </h3>
            {connection.targetLabel ? <p>{connection.targetLabel}</p> : null}
          </div>
        </div>
        <StatusBadge {...status} />
      </div>
      <div className="fy-auth-phase-row">
        <p className="fy-auth-phase">
          <strong>{phase.title}</strong>
          {phase.next}
        </p>
        {inlineOfficialAction ? (
          <Button
            dialogOriginRef={originRef}
            disabled={mutationBusy}
            onClick={() => onAction(connection, inlineOfficialAction)}
          >
            切回官方
          </Button>
        ) : null}
      </div>

      <dl className="fy-feature-definition fy-auth-definition">
        <DefinitionRow label="当前账号">
          {account
            ? `${managedAuthProviderLabel(account.provider)} · ${account.login}`
            : "未关联账号"}
        </DefinitionRow>
        <DefinitionRow label="当前模型来源">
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
        <DefinitionRow label="核验时间">
          {formatVerifiedAt(connection.checkedAt || lastVerifiedAt)}
        </DefinitionRow>
        {connection.officialSessionPreserved !== null ? (
          <DefinitionRow label="官方登录">
            {connection.officialSessionPreserved ? "已保留" : "未保留"}
          </DefinitionRow>
        ) : null}
        <DefinitionRow label="自动续期">
          {managedAuthManagerLabel(connection.credentialManager)}
        </DefinitionRow>
      </dl>

      <ReasonList reasons={visibleReasonCodes} />

      {canStartDirectLogin ||
      bottomActions.length > 0 ||
      canRepairUnknownSource ? (
        <div className="fy-feature-actions">
          {canStartDirectLogin && connection.provider ? (
            <Button
              className="fy-control-button-primary"
              dialogOriginRef={originRef}
              disabled={mutationBusy}
              onClick={() => onStartLogin(connection)}
            >
              登录 {managedAuthProviderLabel(connection.provider)} 账号
            </Button>
          ) : null}
          {bottomActions.map((action) => (
            <Button
              key={action}
              dialogOriginRef={originRef}
              className={
                action === "disconnect"
                  ? "fy-control-button-danger-subtle"
                  : undefined
              }
              disabled={mutationBusy}
              onClick={() => onAction(connection, action)}
            >
              {connectionActionLabel(action, connection)}
            </Button>
          ))}
          {canRepairUnknownSource && onRefreshOverview ? (
            <Button disabled={mutationBusy} onClick={onRefreshOverview}>
              刷新核验
            </Button>
          ) : null}
        </div>
      ) : null}
    </article>
  );
}

export function ConnectionsView({
  active = true,
  originRef,
  overview,
  lastVerifiedAt,
  selectedConsumer,
  mutationBusy,
  onSelectConsumer,
  onClearSelection,
  onAction,
  onStartLogin,
  onRefreshOverview,
  codexSourceControls,
}: {
  active?: boolean;
  overview: ManagedAuthOverview;
  lastVerifiedAt?: number | null;
  selectedConsumer: ManagedAuthConsumer | null;
  originRef?: DialogOriginRef;
  mutationBusy: boolean;
  onSelectConsumer: (consumer: ManagedAuthConsumer) => void;
  onClearSelection: () => void;
  codexSourceControls?: ReactNode;
  onAction: (
    connection: ManagedAuthConnectionSummary,
    action: ManagedAuthConnectionAction,
  ) => void;
  onStartLogin?: (connection: ManagedAuthConnectionSummary) => void;
  onRefreshOverview?: () => void;
}) {
  const accountsById = new Map(
    overview.accounts.map((account) => [account.accountId, account]),
  );
  const visibleSoftware = summarizeVisibleSoftware(overview);
  const selectedConnections = selectedConsumer
    ? overview.connections.filter(
        (connection) => connection.consumer === selectedConsumer,
      )
    : [];
  return (
    <CatalogMasterDetail
      className="fy-auth-master-detail"
      defaultRailWidth={316}
    >
      <CatalogRail
        ariaLabel="软件连接列表"
        title="软件连接"
        meta={visibleSoftware.countsLabel}
        className="fy-auth-rail"
      >
        <CatalogList>
          {visibleSoftware.visibleConsumers.map((consumer) => {
            const connections = overview.connections.filter(
              (connection) => connection.consumer === consumer,
            );
            const status = summarizeConnections(connections, accountsById);
            return (
              <AuthListItem
                key={consumer}
                selected={consumer === selectedConsumer}
                label={managedAuthConsumerLabel(consumer)}
                leading={<ConsumerBrandMark consumer={consumer} size="list" />}
                summary={status.summary}
                onSelect={() => onSelectConsumer(consumer)}
                testId={`managed-auth-consumer-${consumer}`}
              />
            );
          })}
        </CatalogList>
      </CatalogRail>
      <CatalogDetail
        ariaLabel={
          selectedConsumer
            ? `${managedAuthConsumerLabel(selectedConsumer)} 连接详情`
            : "软件连接详情"
        }
        className="fy-auth-detail"
      >
        {selectedConsumer ? (
          <>
            <Button className="fy-auth-mobile-back" onClick={onClearSelection}>
              返回软件连接列表
            </Button>
            <header className="fy-auth-consumer-header">
              <div>
                <h2>{managedAuthConsumerLabel(selectedConsumer)}</h2>
              </div>
              {selectedConnections.length > 1 ? (
                <StatusBadge
                  {...summarizeConnections(selectedConnections, accountsById)}
                />
              ) : null}
            </header>
            {selectedConnections.length === 0 ? (
              <EmptyState
                title="暂时没有可管理的连接"
                description="安装或配置状态更新后，请刷新此页面。"
              />
            ) : (
              <div className="fy-auth-consumer-connections">
                {selectedConnections.map((connection) => (
                  <ConnectionCard
                    originRef={originRef}
                    key={connection.connectionId}
                    connection={connection}
                    overview={overview}
                    lastVerifiedAt={lastVerifiedAt}
                    mutationBusy={mutationBusy}
                    onAction={onAction}
                    onStartLogin={onStartLogin}
                    onRefreshOverview={onRefreshOverview}
                  />
                ))}
              </div>
            )}
          </>
        ) : (
          <EmptyState title="选择一个软件" />
        )}
        <PersistentSurface active={selectedConsumer === "codex"}>
          {codexSourceControls}
        </PersistentSurface>
        <PersistentSurface active={active && selectedConsumer === "grokbuild"}>
          <GrokOfficialLogin />
        </PersistentSurface>
      </CatalogDetail>
    </CatalogMasterDetail>
  );
}
