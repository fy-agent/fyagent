import { useQueryClient } from "@tanstack/react-query";
import { useCallback, useEffect, useRef, useState } from "react";

import { errorMessage } from "../../shared/features/helpers";
import {
  MANAGED_AUTH_CONSUMERS,
  MANAGED_AUTH_PROVIDERS,
  parseManagedAuthCommandError,
  type ManagedAuthAccountRemovalPreview,
  type ManagedAuthAccountSummary,
  type ManagedAuthConnectionAction,
  type ManagedAuthConnectionSummary,
  type ManagedAuthConsumer,
  type ManagedAuthLoginSessionSnapshot,
  type ManagedAuthMutationResult,
  type ManagedAuthProvider,
} from "../../shared/features/managed-auth";
import { useFeatures } from "../../shared/features/provider";
import { useFrontendReady } from "../../shared/platform/useFrontendReady";
import {
  featureKeys,
  useManagedAuthAccountQuota,
  useManagedAuthOverview,
} from "../../shared/features/queries";
import { FeatureTabPanel, FeatureTabs } from "../../shared/ui/FeatureTabs";
import { usePersistentSearchParams } from "../../shared/ui/usePersistentSearchParams";
import { Button } from "../../shared/ui/Button";
import { useDialogState } from "../../shared/ui/useDialogState";
import { EmptyState, InlineNotice, Spinner } from "../../shared/ui/primitives";
import { AccountView } from "./AccountView";
import { ConnectionsView } from "./ConnectionsView";
import { ConnectionResults, type ConnectionResult } from "./ConnectionResults";
import { CodexRequestSource } from "./CodexRequestSource";
import { LoginDialog, type LoginAutoApplyState } from "./LoginDialog";
import { ConnectionActionDialog, RemoveAccountDialog } from "./MutationDialogs";
import { ReasonList } from "./common";
import {
  formatVerifiedAt,
  managedAuthCommandErrorCopy,
  managedAuthConsumerLabel,
  managedAuthReasonCopy,
  sessionSummary,
} from "./presentation";
import { useManagedAuthLoginSession } from "./useManagedAuthLoginSession";
import { summarizeAuthOverview } from "./summary";
import "./page.css";

type AuthView = "accounts" | "connections";

const AUTH_VIEWS: ReadonlyArray<{ id: AuthView; label: string }> = [
  { id: "accounts", label: "账号" },
  { id: "connections", label: "软件连接" },
];

function authView(value: string | null): AuthView | null {
  return value === "accounts" || value === "connections" ? value : null;
}

function authConsumer(value: string | null): ManagedAuthConsumer | null {
  return value !== null &&
    MANAGED_AUTH_CONSUMERS.includes(value as ManagedAuthConsumer)
    ? (value as ManagedAuthConsumer)
    : null;
}

interface AutoApplyIntent {
  enabled: boolean;
  provider: ManagedAuthProvider | null;
  consumer: ManagedAuthConsumer | null;
  initialRevision: string | null;
}

const EMPTY_AUTO_APPLY_INTENT: AutoApplyIntent = {
  enabled: false,
  provider: null,
  consumer: null,
  initialRevision: null,
};

function findMatchingConnection(
  connections: readonly ManagedAuthConnectionSummary[],
  consumer: ManagedAuthConsumer | null,
  provider: ManagedAuthProvider | null,
  connectionId?: string | null,
): ManagedAuthConnectionSummary | undefined {
  if (connectionId) {
    const byId = connections.find((item) => item.connectionId === connectionId);
    if (byId) return byId;
  }
  if (!consumer) return undefined;
  return connections.find(
    (item) =>
      item.consumer === consumer &&
      (provider === null ||
        item.provider === null ||
        item.provider === provider),
  );
}

function previewOverwritesConfigFile(
  writeTargets: readonly { path: string }[],
): boolean {
  return writeTargets.some((target) =>
    /(?:^|[/\\])config\.toml$/i.test(target.path),
  );
}

function consumerForAgent(value: string | null): ManagedAuthConsumer | null {
  switch (value) {
    case "codex":
      return "codex";
    case "grokbuild":
      return "grokbuild";
    case "opencode":
      return "opencode";
    default:
      return null;
  }
}

export function AuthPage() {
  const dialogOriginRef = useRef<HTMLElement | null>(null);
  const queryClient = useQueryClient();
  const { ports, notify } = useFeatures();
  const { visible, searchParams, setSearchParams } =
    usePersistentSearchParams();
  const overviewQuery = useManagedAuthOverview(visible);
  useFrontendReady(!overviewQuery.isPending);
  const requestedConsumer =
    authConsumer(searchParams.get("consumer")) ??
    consumerForAgent(searchParams.get("agentReturn"));
  const requestedView = authView(searchParams.get("view"));
  const view: AuthView =
    requestedView ?? (requestedConsumer ? "connections" : "accounts");
  const requestedAccountId = searchParams.get("account");
  const quotaAccount =
    overviewQuery.data?.accounts.find(
      (account) => account.accountId === requestedAccountId,
    ) ??
    overviewQuery.data?.accounts[0] ??
    null;
  const quotaQuery = useManagedAuthAccountQuota(
    quotaAccount?.accountId ?? null,
    quotaAccount?.revision ?? null,
    visible &&
      view === "accounts" &&
      (quotaAccount?.provider === "openai" || quotaAccount?.provider === "xai"),
  );
  const [accountSearch, setAccountSearch] = useState("");
  const [providerFilter, setProviderFilter] = useState<
    ManagedAuthProvider | "all"
  >("all");
  const [loginOpen, setLoginOpen] = useState(false);
  const [loginAccount, setLoginAccount] =
    useState<ManagedAuthAccountSummary | null>(null);
  const [loginConsumer, setLoginConsumer] =
    useState<ManagedAuthConsumer | null>(null);
  const autoApplyIntentRef = useRef<AutoApplyIntent>(EMPTY_AUTO_APPLY_INTENT);
  const [autoApplyState, setAutoApplyState] = useState<LoginAutoApplyState>({
    status: "idle",
  });
  const lastMutationErrorRef = useRef<string | null>(null);
  const resetLoginSessionRef = useRef<(() => void) | null>(null);
  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);
  const applyConnectionActionRef = useRef<
    | ((
        connection: ManagedAuthConnectionSummary,
        action: ManagedAuthConnectionAction,
        accountId: string | null,
        previewId?: string,
      ) => Promise<ManagedAuthMutationResult | null>)
    | null
  >(null);
  const [mutationBusy, setMutationBusy] = useState(false);
  const mutationBusyRef = useRef(false);
  const sourceBusyRef = useRef(false);
  const [sourceBusy, setSourceBusy] = useState(false);
  const handleSourceBusy = useCallback((busy: boolean) => {
    sourceBusyRef.current = busy;
    setSourceBusy(busy);
  }, []);
  const [mutationError, setMutationError] = useState<string | null>(null);
  type TrackedConnectionResult = ConnectionResult & {
    observedRevision?: string;
  };
  const [connectionResults, setConnectionResults] = useState<
    Record<string, TrackedConnectionResult>
  >({});
  const [removalAccount, setRemovalAccount] =
    useState<ManagedAuthAccountSummary | null>(null);
  const [removalPreview, setRemovalPreview] =
    useState<ManagedAuthAccountRemovalPreview | null>(null);
  const [removalPreviewLoading, setRemovalPreviewLoading] = useState(false);
  const removalGenerationRef = useRef(0);
  useEffect(
    () => () => {
      removalGenerationRef.current += 1;
    },
    [],
  );
  const [connectionAction, setConnectionAction] = useDialogState<{
    connection: ManagedAuthConnectionSummary;
    action: ManagedAuthConnectionAction;
    preferredAccountId?: string | null;
  }>(null);

  const refetchOverview = overviewQuery.refetch;
  const invalidateRequestSources = useCallback(() => {
    // Auth actions may change the native request source. Refresh its other
    // observers too; hidden observers remain stale until their next visit.
    for (const queryKey of [
      featureKeys.providerSummary("codex"),
      featureKeys.providerSummary("grokbuild"),
      featureKeys.openCodeModelSnapshot,
    ]) {
      void queryClient.invalidateQueries({ queryKey });
    }
  }, [queryClient]);
  const refreshSourceOverview = useCallback(
    () => refetchOverview({ throwOnError: true }),
    [refetchOverview],
  );
  const handleLoginTerminal = useCallback(
    (snapshot: ManagedAuthLoginSessionSnapshot) => {
      invalidateRequestSources();
      if (snapshot.stage !== "completed") {
        // Keep autoApplyIntentRef intact so clicking "重新登录" preserves the
        // user's immediate-apply choice across retries.
        void refetchOverview();
        return;
      }
      const intent = autoApplyIntentRef.current;
      autoApplyIntentRef.current = EMPTY_AUTO_APPLY_INTENT;
      const shouldAutoApply =
        intent.enabled &&
        snapshot.consumer !== null &&
        snapshot.accountId !== null;
      if (!shouldAutoApply) {
        void refetchOverview();
        return;
      }
      const targetConsumer = snapshot.consumer!;
      const targetAccountId = snapshot.accountId!;
      setAutoApplyState({ status: "applying" });
      void (async () => {
        const handOffToConfirmation = (
          connection: ManagedAuthConnectionSummary,
          action: ManagedAuthConnectionAction,
        ) => {
          setLoginOpen(false);
          resetLoginSessionRef.current?.();
          setAutoApplyState({ status: "idle" });
          setLoginAccount(null);
          setLoginConsumer(null);
          setConnectionAction({
            connection,
            action,
            preferredAccountId: targetAccountId,
          });
        };
        try {
          const refreshed = await refetchOverview();
          if (!mountedRef.current) return;
          const connections = refreshed.data?.connections ?? [];
          const targetConnection = findMatchingConnection(
            connections,
            targetConsumer,
            snapshot.provider,
            snapshot.connectionId,
          );
          if (!targetConnection) {
            setAutoApplyState({
              status: "failed",
              message: "未找到对应的软件连接，请前往软件连接手动绑定。",
            });
            return;
          }
          const action: ManagedAuthConnectionAction | null =
            targetConnection.allowedActions.includes("connect_account")
              ? "connect_account"
              : targetConnection.allowedActions.includes("switch_account")
                ? "switch_account"
                : null;
          if (!action) {
            if (
              targetConnection.consumer === "codex" &&
              targetConnection.authStatus === "connected" &&
              targetConnection.accountId === targetAccountId &&
              targetConnection.requestMode === "official_subscription" &&
              !targetConnection.reasonCodes.includes("external_change_detected")
            ) {
              setAutoApplyState({
                status: "applied",
                pendingRestart: targetConnection.pendingRestart,
              });
              return;
            }
            const reasonText = targetConnection.reasonCodes
              .map((reason) => managedAuthReasonCopy(reason))
              .filter(Boolean)
              .join("；");
            setAutoApplyState({
              status: "failed",
              message:
                reasonText ||
                "当前软件连接暂不支持直接绑定，请前往软件连接检查状态。",
            });
            return;
          }
          const revisionChangedDuringLogin =
            intent.initialRevision !== null &&
            targetConnection.revision !== intent.initialRevision;
          const codexHasNonOfficialRoute =
            targetConnection.consumer === "codex" &&
            targetConnection.requestMode !== "official_subscription";
          const overwritesExistingCredential =
            action !== "connect_account" ||
            targetConnection.authStatus !== "disconnected" ||
            targetConnection.reasonCodes.length > 0;
          if (
            revisionChangedDuringLogin ||
            codexHasNonOfficialRoute ||
            overwritesExistingCredential
          ) {
            handOffToConfirmation(targetConnection, action);
            return;
          }
          const preview = await ports.managedAuth.previewConnectionAction({
            connectionId: targetConnection.connectionId,
            expectedRevision: targetConnection.revision,
            action,
            accountId: targetAccountId,
          });
          if (!mountedRef.current) return;
          if (!preview.canApply) {
            const reasonText = preview.reasonCodes
              .map((reason) => managedAuthReasonCopy(reason))
              .filter(Boolean)
              .join("；");
            setAutoApplyState({
              status: "failed",
              message:
                reasonText ||
                "当前连接状态不允许自动应用，请前往软件连接查看原因。",
            });
            return;
          }
          if (
            previewOverwritesConfigFile(preview.writeTargets) ||
            preview.reasonCodes.length > 0
          ) {
            handOffToConfirmation(targetConnection, action);
            return;
          }
          if (!applyConnectionActionRef.current) {
            setAutoApplyState({
              status: "failed",
              message: "暂时无法执行自动应用，请前往软件连接手动绑定。",
            });
            return;
          }
          const result = await applyConnectionActionRef.current(
            targetConnection,
            action,
            targetAccountId,
            preview.previewId,
          );
          if (!mountedRef.current) return;
          if (!result) {
            setAutoApplyState({
              status: "failed",
              message:
                lastMutationErrorRef.current ??
                "自动应用未完成，请前往软件连接重试。",
            });
            return;
          }
          if (result.outcome === "partial") {
            setAutoApplyState({
              status: "partial",
              message:
                managedAuthReasonCopy(result.reasonCode) ??
                "凭据已写入，但部分状态尚未完全交接，请前往软件连接确认。",
            });
            return;
          }
          if (result.outcome !== "completed") {
            setAutoApplyState({
              status: "failed",
              message:
                managedAuthReasonCopy(result.reasonCode) ??
                "自动应用未完成，请前往软件连接确认。",
            });
            return;
          }
          setAutoApplyState({
            status: "applied",
            pendingRestart:
              result.pendingRestartConsumers.length > 0 ||
              result.reasonCode === "pending_restart",
          });
        } catch (cause) {
          if (mountedRef.current) {
            setAutoApplyState({
              status: "failed",
              message: managedAuthCommandErrorCopy(cause),
            });
          }
        }
      })();
    },
    [
      invalidateRequestSources,
      ports.managedAuth,
      refetchOverview,
      setConnectionAction,
    ],
  );
  const loginController = useManagedAuthLoginSession({
    port: ports.managedAuth,
    active: visible,
    onTerminal: handleLoginTerminal,
  });
  useEffect(() => {
    resetLoginSessionRef.current = loginController.reset;
  }, [loginController.reset]);
  const resumableSession = overviewQuery.data?.activeSessions[0] ?? null;
  const resumeLoginSession = loginController.resume;
  const currentLoginSessionId = loginController.snapshot?.sessionId;
  const currentLoginStage = loginController.snapshot?.stage;

  useEffect(() => {
    if (!resumableSession) return;
    if (
      currentLoginSessionId === resumableSession.sessionId &&
      currentLoginStage === resumableSession.stage
    ) {
      return;
    }
    resumeLoginSession(resumableSession);
  }, [
    currentLoginSessionId,
    currentLoginStage,
    resumableSession,
    resumeLoginSession,
  ]);

  const updateRoute = useCallback(
    (updates: Record<string, string | null>) => {
      setSearchParams((current) => {
        const next = new URLSearchParams(current);
        for (const [key, value] of Object.entries(updates)) {
          if (value === null) next.delete(key);
          else next.set(key, value);
        }
        return next;
      });
    },
    [setSearchParams],
  );

  const commitMutationResult = useCallback(
    (result: ManagedAuthMutationResult, successTitle: string) => {
      queryClient.setQueryData(
        featureKeys.managedAuthOverview,
        result.overview,
      );
      invalidateRequestSources();
      setMutationError(null);
      notify({
        tone: result.outcome === "completed" ? "success" : "info",
        title: successTitle,
        description:
          result.pendingRestartConsumers.length > 0
            ? `${result.pendingRestartConsumers
                .map(managedAuthConsumerLabel)
                .join("、")} 需要重新启动。`
            : undefined,
      });
    },
    [notify, queryClient, invalidateRequestSources],
  );

  const runMutation = async (
    action: () => Promise<ManagedAuthMutationResult>,
    successTitle: string,
    target?: Pick<ConnectionResult, "connection" | "action" | "accountId">,
  ) => {
    if (
      !visible ||
      overviewQuery.isError ||
      mutationBusyRef.current ||
      sourceBusyRef.current
    )
      return null;
    mutationBusyRef.current = true;
    setMutationBusy(true);
    setMutationError(null);
    lastMutationErrorRef.current = null;
    const record = (
      state: ConnectionResult["state"],
      message: string,
      observedRevision?: string,
    ) => {
      if (!target) return;
      setConnectionResults((current) => ({
        ...current,
        [target.connection.connectionId]: {
          ...target,
          state,
          message,
          observedRevision,
        },
      }));
    };
    record("pending", "正在处理此连接并读取结果…", target?.connection.revision);
    try {
      const result = await action();
      commitMutationResult(result, successTitle);
      const connection = result.overview.connections.find(
        (item) => item.connectionId === target?.connection.connectionId,
      );
      record(
        result.outcome,
        result.outcome === "completed"
          ? connection?.pendingRestart
            ? "配置已写入，等待重启。下一步：完全退出并重新打开该软件。重启完成前尚未生效。"
            : target?.action === "refresh"
              ? "已重新读取此连接的状态。"
              : "此连接操作已完成并回读。"
          : (managedAuthReasonCopy(result.reasonCode) ??
              "此连接尚未确认完成，请检查当前状态后重试。"),
        connection?.revision ?? target?.connection.revision,
      );
      return result;
    } catch (cause) {
      const message = managedAuthCommandErrorCopy(cause);
      lastMutationErrorRef.current = message;
      setMutationError(message);
      record("failed", message, target?.connection.revision);
      notify({ tone: "error", title: "账号操作未完成", description: message });
      if (target) await refetchOverview();
      return null;
    } finally {
      mutationBusyRef.current = false;
      setMutationBusy(false);
    }
  };

  const openLogin = (
    account: ManagedAuthAccountSummary | null,
    consumer: ManagedAuthConsumer | null,
  ) => {
    if (mutationBusyRef.current || sourceBusyRef.current) return;
    if (loginController.snapshot && !loginController.snapshot.terminal) {
      setLoginOpen(true);
      return;
    }
    loginController.reset();
    autoApplyIntentRef.current = EMPTY_AUTO_APPLY_INTENT;
    setAutoApplyState({ status: "idle" });
    setLoginAccount(account);
    setLoginConsumer(consumer);
    setLoginOpen(true);
  };

  const closeLogin = (nextOpen: boolean) => {
    setLoginOpen(nextOpen);
    if (!nextOpen && loginController.snapshot?.terminal) {
      loginController.reset();
      autoApplyIntentRef.current = EMPTY_AUTO_APPLY_INTENT;
      setAutoApplyState({ status: "idle" });
      setLoginAccount(null);
      setLoginConsumer(null);
    }
  };

  const finishLogin = () => {
    setLoginOpen(false);
    autoApplyIntentRef.current = EMPTY_AUTO_APPLY_INTENT;
    setAutoApplyState({ status: "idle" });
    setLoginAccount(null);
    setLoginConsumer(null);
    void overviewQuery.refetch();
  };

  const setDefaultAccount = async (account: ManagedAuthAccountSummary) => {
    await runMutation(
      () =>
        ports.managedAuth.setDefaultAccount(
          account.accountId,
          account.revision,
        ),
      `${account.login} 已设为默认账号`,
    );
  };

  const beginRemoveAccount = async (account: ManagedAuthAccountSummary) => {
    const generation = ++removalGenerationRef.current;
    setRemovalAccount(account);
    setRemovalPreview(null);
    setRemovalPreviewLoading(true);
    setMutationError(null);
    try {
      const preview = await ports.managedAuth.previewAccountRemoval(
        account.accountId,
        account.revision,
      );
      if (generation === removalGenerationRef.current)
        setRemovalPreview(preview);
    } catch (cause) {
      if (generation === removalGenerationRef.current)
        setMutationError(managedAuthCommandErrorCopy(cause));
    } finally {
      if (generation === removalGenerationRef.current)
        setRemovalPreviewLoading(false);
    }
  };

  const confirmRemoveAccount = async () => {
    if (!removalAccount || !removalPreview) return;
    const result = await runMutation(
      () =>
        ports.managedAuth.removeAccount(
          removalPreview.previewId,
          removalAccount.accountId,
          removalPreview.expectedRevision,
        ),
      `${removalAccount.login} 已移除`,
    );
    if (!result) return;
    setRemovalAccount(null);
    setRemovalPreview(null);
    if (requestedAccountId === removalAccount.accountId) {
      updateRoute({ account: null });
    }
  };

  const applyConnectionAction = async (
    connection: ManagedAuthConnectionSummary,
    action: ManagedAuthConnectionAction,
    accountId: string | null,
    previewId?: string,
  ) => {
    const result = await runMutation(
      () =>
        ports.managedAuth.applyConnectionAction(
          {
            connectionId: connection.connectionId,
            expectedRevision: connection.revision,
            action,
            accountId,
          },
          previewId,
        ),
      `${managedAuthConsumerLabel(connection.consumer)} 状态已更新`,
      action === "refresh" ? undefined : { connection, action, accountId },
    );
    // The native preview is single-use even when apply failed. Retain this
    // target's result, close the consumed preview and obtain a new one on retry.
    if (result || previewId) setConnectionAction(null);
    return result;
  };
  useEffect(() => {
    applyConnectionActionRef.current = applyConnectionAction;
  });

  const requestConnectionAction = (
    connection: ManagedAuthConnectionSummary,
    action: ManagedAuthConnectionAction,
    preferredAccountId?: string | null,
  ) => {
    if (
      action === "refresh" ||
      action === "restart" ||
      action === "open_consumer"
    ) {
      void applyConnectionAction(connection, action, null);
      return;
    }
    setConnectionAction({ connection, action, preferredAccountId });
  };

  if (overviewQuery.isPending) {
    return (
      <div
        className="fy-feature-page fy-auth-page"
        aria-label="账号与认证"
        data-testid="auth-page"
      >
        <EmptyState title="正在加载账号与认证">
          <Spinner label="正在加载账号与认证" />
        </EmptyState>
      </div>
    );
  }

  if (!overviewQuery.data) {
    return (
      <div
        className="fy-feature-page fy-auth-page"
        aria-label="账号与认证"
        data-testid="auth-page"
      >
        <EmptyState
          title="无法加载账号与认证"
          description={errorMessage(overviewQuery.error)}
          actions={
            <Button onClick={() => void overviewQuery.refetch()}>重试</Button>
          }
        />
      </div>
    );
  }

  const overview = overviewQuery.data;
  const overviewCheckedMs = Date.parse(overview.checkedAt);
  const lastVerifiedAt =
    Number.isFinite(overviewCheckedMs) && overviewCheckedMs > 0
      ? overviewCheckedMs
      : overviewQuery.dataUpdatedAt > 0
        ? overviewQuery.dataUpdatedAt
        : null;
  const quotaCheckedMs = quotaQuery.data?.checkedAt
    ? Date.parse(quotaQuery.data.checkedAt)
    : Number.NaN;
  const quotaVerifiedAt =
    Number.isFinite(quotaCheckedMs) && quotaCheckedMs > 0
      ? quotaCheckedMs
      : quotaQuery.dataUpdatedAt > 0
        ? quotaQuery.dataUpdatedAt
        : null;
  const activeConnectionResults: Record<string, ConnectionResult> = {};
  for (const [connectionId, entry] of Object.entries(connectionResults)) {
    const liveConnection = overview.connections.find(
      (item) => item.connectionId === connectionId,
    );
    if (
      entry.state !== "pending" &&
      (!liveConnection ||
        (entry.observedRevision &&
          liveConnection.revision !== entry.observedRevision))
    ) {
      continue;
    }
    activeConnectionResults[connectionId] = entry;
  }
  const selectedAccountId =
    overview.accounts.find(
      (account) => account.accountId === requestedAccountId,
    )?.accountId ??
    overview.accounts[0]?.accountId ??
    null;
  const selectedConsumer =
    requestedConsumer ?? MANAGED_AUTH_CONSUMERS[0] ?? null;
  const summary = summarizeAuthOverview(overview);
  const mobileDetailSelected =
    view === "accounts"
      ? requestedAccountId !== null && selectedAccountId !== null
      : searchParams.get("consumer") !== null && selectedConsumer !== null;

  return (
    <div
      className="fy-feature-page fy-split-page fy-auth-page"
      aria-label="账号与认证"
      data-testid="auth-page"
      data-view={view}
      data-mobile-detail={mobileDetailSelected ? "true" : "false"}
    >
      <header className="fy-feature-header fy-auth-page-header">
        <div>
          <h1>账号与认证</h1>
        </div>
        <div className="fy-feature-actions">
          <Button
            className="fy-control-button-primary"
            disabled={mutationBusy || loginController.busy || sourceBusy}
            dialogOriginRef={dialogOriginRef}
            onClick={() => openLogin(null, requestedConsumer)}
          >
            添加账号
          </Button>
        </div>
      </header>

      <div className="fy-auth-overview-strip">
        <FeatureTabs
          id="managed-auth-views"
          label="账号与认证视图"
          value={view}
          options={AUTH_VIEWS.map((option) => ({
            ...option,
            label:
              option.id === "accounts"
                ? `账号 ${overview.accounts.length}`
                : `软件连接 ${summary.connections.connected}/${summary.connections.total}`,
          }))}
          onChange={(next) =>
            updateRoute({
              view: next,
              account: next === "accounts" ? requestedAccountId : null,
              consumer:
                next === "connections" ? (requestedConsumer ?? "codex") : null,
            })
          }
        />
        <div className="fy-auth-overview-meta">
          <span
            data-testid="managed-auth-overview-summary"
            data-attention={summary.needsAttention ? "true" : undefined}
          >
            {summary.label}
          </span>
          <span
            className="fy-auth-verified-at"
            data-testid="managed-auth-last-verified"
          >
            上次核验：{formatVerifiedAt(lastVerifiedAt)}
          </span>
        </div>
      </div>

      {mutationError ? (
        <InlineNotice tone="warning">{mutationError}</InlineNotice>
      ) : null}
      {overviewQuery.isError ? (
        <InlineNotice tone="warning">
          账号状态更新失败，正在显示上次读取的结果。
          <Button onClick={() => void refetchOverview()}>刷新账号状态</Button>
        </InlineNotice>
      ) : null}
      {sourceBusy ? (
        <InlineNotice tone="info">
          Codex 配置切换尚未确认完成，请先在软件连接中检查结果。
        </InlineNotice>
      ) : null}
      <ConnectionResults
        results={activeConnectionResults}
        connections={overview.connections}
        disabled={
          mutationBusy ||
          sourceBusy ||
          loginController.busy ||
          overviewQuery.isError ||
          connectionAction !== null
        }
        originRef={dialogOriginRef}
        onRetry={(connection, result) =>
          requestConnectionAction(connection, result.action, result.accountId)
        }
        onRefresh={async () => {
          await refreshSourceOverview();
          invalidateRequestSources();
        }}
        onDismiss={(connectionId) =>
          setConnectionResults((current) => {
            const next = { ...current };
            delete next[connectionId];
            return next;
          })
        }
      />
      {overview.reasonCodes.length > 0 ? (
        <InlineNotice tone="warning">
          <span className="fy-auth-session-banner">
            <ReasonList reasons={overview.reasonCodes} />
            <Button onClick={() => void refetchOverview()}>刷新状态</Button>
          </span>
        </InlineNotice>
      ) : null}
      {loginController.snapshot && !loginOpen ? (
        <InlineNotice
          tone={loginController.snapshot.terminal ? "warning" : "info"}
        >
          <span className="fy-auth-session-banner">
            <span>{sessionSummary(loginController.snapshot)}</span>
            <Button
              dialogOriginRef={dialogOriginRef}
              onClick={() => setLoginOpen(true)}
            >
              {loginController.snapshot.terminal ? "查看结果" : "继续登录"}
            </Button>
          </span>
        </InlineNotice>
      ) : null}

      <FeatureTabPanel
        tabsId="managed-auth-views"
        value="accounts"
        layout="workspace"
        active={view === "accounts"}
        className="fy-auth-view-panel"
      >
        <AccountView
          originRef={dialogOriginRef}
          overview={overview}
          lastVerifiedAt={lastVerifiedAt}
          quotaVerifiedAt={quotaVerifiedAt}
          selectedAccountId={selectedAccountId}
          preferredConsumer={requestedConsumer}
          search={accountSearch}
          providerFilter={providerFilter}
          mutationBusy={
            mutationBusy ||
            loginController.busy ||
            sourceBusy ||
            overviewQuery.isError
          }
          quota={
            quotaQuery.isError ||
            quotaQuery.data?.accountId !== selectedAccountId
              ? null
              : quotaQuery.data
          }
          quotaPending={quotaQuery.isFetching}
          quotaReason={parseManagedAuthCommandError(quotaQuery.error)}
          onSearchChange={setAccountSearch}
          onProviderFilterChange={(next) => {
            if (next === "all" || MANAGED_AUTH_PROVIDERS.includes(next)) {
              setProviderFilter(next);
            }
          }}
          onSelectAccount={(accountId) => updateRoute({ account: accountId })}
          onClearSelection={() => updateRoute({ account: null })}
          onAddAccount={() => openLogin(null, requestedConsumer)}
          onReauthenticate={(account) => openLogin(account, null)}
          onSetDefault={(account) => void setDefaultAccount(account)}
          onRemove={(account) => void beginRemoveAccount(account)}
          onRefreshQuota={() => {
            void quotaQuery.refetch();
          }}
          onConnectionAction={(connection, action) =>
            requestConnectionAction(connection, action, selectedAccountId)
          }
          onConnectViaLogin={(connection) => {
            openLogin(null, connection.consumer);
          }}
        />
      </FeatureTabPanel>

      <FeatureTabPanel
        tabsId="managed-auth-views"
        value="connections"
        layout="workspace"
        active={view === "connections"}
        className="fy-auth-view-panel"
      >
        <ConnectionsView
          active={visible && view === "connections"}
          originRef={dialogOriginRef}
          overview={overview}
          lastVerifiedAt={lastVerifiedAt}
          selectedConsumer={selectedConsumer}
          mutationBusy={
            mutationBusy ||
            loginController.busy ||
            sourceBusy ||
            overviewQuery.isError
          }
          onRefreshOverview={() => void refetchOverview()}
          codexSourceControls={
            <CodexRequestSource
              active={
                visible &&
                view === "connections" &&
                selectedConsumer === "codex"
              }
              disabled={
                mutationBusy ||
                loginController.busy ||
                loginOpen ||
                connectionAction !== null ||
                removalAccount !== null ||
                overviewQuery.isError
              }
              onBusyChange={handleSourceBusy}
              onRefreshOverview={refreshSourceOverview}
            />
          }
          onSelectConsumer={(consumer) =>
            updateRoute({ consumer, view: "connections" })
          }
          onClearSelection={() => updateRoute({ consumer: null })}
          onAction={requestConnectionAction}
        />
      </FeatureTabPanel>

      <LoginDialog
        originRef={dialogOriginRef}
        open={loginOpen}
        providers={overview.providers}
        connections={overview.connections}
        initialConsumer={loginConsumer}
        reauthenticateAccount={loginAccount}
        controller={loginController}
        autoApplyState={autoApplyState}
        onWillStartLogin={({ provider, consumer, autoApply }) => {
          const currentConnection = findMatchingConnection(
            overviewQuery.data?.connections ?? [],
            consumer,
            provider,
          );
          autoApplyIntentRef.current = {
            enabled: autoApply,
            provider,
            consumer,
            initialRevision: currentConnection?.revision ?? null,
          };
          setAutoApplyState({ status: "idle" });
        }}
        onWillRetryLogin={() => {
          const current = autoApplyIntentRef.current;
          const refreshedConnection = findMatchingConnection(
            overviewQuery.data?.connections ?? [],
            current.consumer,
            current.provider,
          );
          autoApplyIntentRef.current = {
            ...current,
            initialRevision:
              refreshedConnection?.revision ?? current.initialRevision,
          };
          setAutoApplyState({ status: "idle" });
        }}
        onOpenChange={closeLogin}
        onFinished={finishLogin}
      />
      <RemoveAccountDialog
        originRef={dialogOriginRef}
        account={removalAccount}
        preview={removalPreview}
        loading={removalPreviewLoading}
        pending={mutationBusy}
        error={mutationError}
        onCancel={() => {
          removalGenerationRef.current += 1;
          setRemovalAccount(null);
          setRemovalPreview(null);
          setMutationError(null);
        }}
        onConfirm={() => void confirmRemoveAccount()}
      />
      <ConnectionActionDialog
        originRef={dialogOriginRef}
        connection={connectionAction?.connection ?? null}
        action={connectionAction?.action ?? null}
        overview={overview}
        pending={mutationBusy}
        preferredAccountId={connectionAction?.preferredAccountId}
        onCancel={() => setConnectionAction(null)}
        onConfirm={(accountId, previewId) => {
          if (!connectionAction) return;
          void applyConnectionAction(
            connectionAction.connection,
            connectionAction.action,
            accountId,
            previewId,
          );
        }}
      />
    </div>
  );
}

export default AuthPage;
