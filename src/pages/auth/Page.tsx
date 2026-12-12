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
import {
  LoginDialog,
  type LoginOverviewVerificationState,
} from "./LoginDialog";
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

interface PostLoginConfirmationIntent {
  confirmConnectionOnComplete: boolean;
  provider: ManagedAuthProvider | null;
  consumer: ManagedAuthConsumer | null;
}

const EMPTY_POST_LOGIN_INTENT: PostLoginConfirmationIntent = {
  confirmConnectionOnComplete: false,
  provider: null,
  consumer: null,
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
  const urlConsumer = authConsumer(searchParams.get("consumer"));
  const agentReturnConsumer = consumerForAgent(searchParams.get("agentReturn"));
  const requestedConsumer = urlConsumer ?? agentReturnConsumer;
  const [dismissedPreferredConsumer, setDismissedPreferredConsumer] =
    useState<ManagedAuthConsumer | null>(null);
  const [prevRequestedConsumer, setPrevRequestedConsumer] =
    useState<ManagedAuthConsumer | null>(requestedConsumer);
  if (prevRequestedConsumer !== requestedConsumer) {
    setPrevRequestedConsumer(requestedConsumer);
    if (requestedConsumer !== dismissedPreferredConsumer) {
      setDismissedPreferredConsumer(null);
    }
  }
  const effectivePreferredConsumer =
    requestedConsumer !== null &&
    requestedConsumer !== dismissedPreferredConsumer
      ? requestedConsumer
      : null;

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
  const [loginProvider, setLoginProvider] =
    useState<ManagedAuthProvider | null>(null);
  const postLoginIntentRef = useRef<PostLoginConfirmationIntent>(
    EMPTY_POST_LOGIN_INTENT,
  );
  const [verificationState, setVerificationState] =
    useState<LoginOverviewVerificationState>({ status: "idle" });
  const verificationGenerationRef = useRef(0);
  const pendingVerificationRef = useRef<{
    snapshot: ManagedAuthLoginSessionSnapshot;
    intent: PostLoginConfirmationIntent;
  } | null>(null);
  const resetLoginSessionRef = useRef<(() => void) | null>(null);
  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      verificationGenerationRef.current += 1;
    };
  }, []);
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

  const verifyCompletedLogin = useCallback(
    async (
      snapshot: ManagedAuthLoginSessionSnapshot,
      intent: PostLoginConfirmationIntent,
    ) => {
      if (snapshot.stage !== "completed" || snapshot.accountId === null) {
        return;
      }
      const targetAccountId = snapshot.accountId;
      const gen = ++verificationGenerationRef.current;
      pendingVerificationRef.current = { snapshot, intent };
      setVerificationState({ status: "checking" });
      try {
        const refreshed = await refetchOverview();
        if (!mountedRef.current || gen !== verificationGenerationRef.current) {
          return;
        }
        const confirmed =
          !refreshed.isError &&
          refreshed.data !== undefined &&
          refreshed.data.accounts.some(
            (account) => account.accountId === targetAccountId,
          );
        if (!confirmed) {
          setVerificationState({
            status: "pending_verification",
            accountId: targetAccountId,
            message: refreshed.isError
              ? "暂时无法刷新账号列表，账号状态待核验。请点击「重新核验」重试。"
              : "暂未在账号列表中确认此账号，状态待核验。请点击「重新核验」刷新状态。",
          });
          return;
        }
        pendingVerificationRef.current = null;
        setVerificationState({
          status: "confirmed",
          accountId: targetAccountId,
        });
        // Completion only confirms the saved account. Never trigger automatic
        // projection or file writes; when the user opted in to confirm a
        // connection, hand off to the existing independent ConnectionActionDialog.
        if (
          intent.confirmConnectionOnComplete &&
          snapshot.consumer !== null &&
          refreshed.data
        ) {
          const targetConnection = findMatchingConnection(
            refreshed.data.connections,
            snapshot.consumer,
            snapshot.provider,
            snapshot.connectionId,
          );
          if (targetConnection) {
            const action: ManagedAuthConnectionAction | null =
              targetConnection.allowedActions.includes("connect_account")
                ? "connect_account"
                : targetConnection.allowedActions.includes("switch_account")
                  ? "switch_account"
                  : null;
            if (action) {
              setLoginOpen(false);
              resetLoginSessionRef.current?.();
              setVerificationState({ status: "idle" });
              setLoginAccount(null);
              setLoginConsumer(null);
              setLoginProvider(null);
              setConnectionAction({
                connection: targetConnection,
                action,
                preferredAccountId: targetAccountId,
              });
            }
          }
        }
      } catch {
        if (!mountedRef.current || gen !== verificationGenerationRef.current) {
          return;
        }
        setVerificationState({
          status: "pending_verification",
          accountId: targetAccountId,
          message:
            "暂时无法刷新账号列表，账号状态待核验。请点击「重新核验」重试。",
        });
      }
    },
    [refetchOverview, setConnectionAction],
  );

  const handleLoginTerminal = useCallback(
    (snapshot: ManagedAuthLoginSessionSnapshot) => {
      invalidateRequestSources();
      if (snapshot.stage !== "completed" || snapshot.accountId === null) {
        // Keep postLoginIntentRef intact so clicking "重新登录" preserves
        // the user's explicit confirmation-handoff choice across retries.
        setVerificationState({ status: "idle" });
        void refetchOverview();
        return;
      }
      const intent = postLoginIntentRef.current;
      postLoginIntentRef.current = EMPTY_POST_LOGIN_INTENT;
      void verifyCompletedLogin(snapshot, intent);
    },
    [invalidateRequestSources, refetchOverview, verifyCompletedLogin],
  );

  const loginController = useManagedAuthLoginSession({
    port: ports.managedAuth,
    active: visible,
    onTerminal: handleLoginTerminal,
  });
  useEffect(() => {
    resetLoginSessionRef.current = loginController.reset;
  }, [loginController.reset]);
  const resumableSession =
    overviewQuery.data?.activeSessions.find((session) => !session.terminal) ??
    overviewQuery.data?.activeSessions[0] ??
    null;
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

  const clearPreferredConsumer = useCallback(() => {
    setDismissedPreferredConsumer(requestedConsumer);
    updateRoute({ consumer: null });
  }, [requestedConsumer, updateRoute]);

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
              : "此连接操作已完成并校验生效。"
          : (managedAuthReasonCopy(result.reasonCode) ??
              "此连接结果待核对，请检查当前状态后重试。"),
        connection?.revision ?? target?.connection.revision,
      );
      return result;
    } catch (cause) {
      const message = managedAuthCommandErrorCopy(cause);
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
    provider: ManagedAuthProvider | null = null,
  ) => {
    if (mutationBusyRef.current || sourceBusyRef.current) return;
    const activeSession =
      (loginController.snapshot && !loginController.snapshot.terminal
        ? loginController.snapshot
        : null) ??
      overviewQuery.data?.activeSessions.find((session) => !session.terminal) ??
      null;
    if (activeSession) {
      loginController.resume(activeSession);
      void loginController.refreshSession(activeSession.sessionId);
      setLoginOpen(true);
      return;
    }
    loginController.reset();
    verificationGenerationRef.current += 1;
    pendingVerificationRef.current = null;
    postLoginIntentRef.current = EMPTY_POST_LOGIN_INTENT;
    setVerificationState({ status: "idle" });
    setLoginAccount(account);
    setLoginConsumer(consumer);
    setLoginProvider(provider);
    setLoginOpen(true);
  };

  const reopenActiveLoginDialog = () => {
    if (loginController.snapshot && !loginController.snapshot.terminal) {
      void loginController.refreshSession(loginController.snapshot.sessionId);
    }
    setLoginOpen(true);
  };

  const closeLogin = (nextOpen: boolean) => {
    setLoginOpen(nextOpen);
    if (!nextOpen) {
      verificationGenerationRef.current += 1;
      pendingVerificationRef.current = null;
      if (!loginController.snapshot || loginController.snapshot.terminal) {
        loginController.reset();
        postLoginIntentRef.current = EMPTY_POST_LOGIN_INTENT;
        setVerificationState({ status: "idle" });
        setLoginAccount(null);
        setLoginConsumer(null);
        setLoginProvider(null);
      }
    }
  };

  const finishLogin = () => {
    setLoginOpen(false);
    verificationGenerationRef.current += 1;
    pendingVerificationRef.current = null;
    postLoginIntentRef.current = EMPTY_POST_LOGIN_INTENT;
    setVerificationState({ status: "idle" });
    setLoginAccount(null);
    setLoginConsumer(null);
    setLoginProvider(null);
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
  const summary = summarizeAuthOverview(overview);
  const visibleConsumers = summary.connections.visibleConsumers;
  const selectedConsumer =
    requestedConsumer !== null && visibleConsumers.includes(requestedConsumer)
      ? requestedConsumer
      : (visibleConsumers[0] ?? null);
  const mobileDetailSelected =
    view === "accounts"
      ? requestedAccountId !== null && selectedAccountId !== null
      : searchParams.get("consumer") !== null && selectedConsumer !== null;
  const hideHeaderAddAccount =
    view === "accounts" && overview.accounts.length === 0;
  const headerAddConsumer =
    view === "connections" ? selectedConsumer : effectivePreferredConsumer;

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
        {!hideHeaderAddAccount ? (
          <div className="fy-feature-actions">
            <Button
              className="fy-control-button-primary"
              disabled={mutationBusy || loginController.busy || sourceBusy}
              dialogOriginRef={dialogOriginRef}
              onClick={() => openLogin(null, headerAddConsumer)}
            >
              添加账号
            </Button>
          </div>
        ) : null}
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
                next === "connections"
                  ? (selectedConsumer ?? visibleConsumers[0] ?? "codex")
                  : null,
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
          Codex 配置切换结果待核对，请先在软件连接中检查结果。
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
              onClick={reopenActiveLoginDialog}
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
          preferredConsumer={effectivePreferredConsumer}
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
          onClearPreferredConsumer={clearPreferredConsumer}
          onAddAccount={() => openLogin(null, effectivePreferredConsumer)}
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
            openLogin(null, connection.consumer, connection.provider);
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
          onSelectConsumer={(consumer) => {
            setDismissedPreferredConsumer(null);
            updateRoute({ consumer, view: "connections" });
          }}
          onClearSelection={() => updateRoute({ consumer: null })}
          onAction={requestConnectionAction}
          onStartLogin={(connection) =>
            openLogin(null, connection.consumer, connection.provider)
          }
        />
      </FeatureTabPanel>

      <LoginDialog
        originRef={dialogOriginRef}
        open={loginOpen}
        providers={overview.providers}
        providersLoading={
          overviewQuery.isFetching && overview.providers.length === 0
        }
        providersError={
          overviewQuery.isError && overview.providers.length === 0
            ? errorMessage(overviewQuery.error)
            : null
        }
        onRetryProviders={async () => {
          const refreshed = await refetchOverview();
          return refreshed.data?.providers;
        }}
        connections={overview.connections}
        initialConsumer={loginConsumer}
        initialProvider={loginProvider}
        reauthenticateAccount={loginAccount}
        controller={loginController}
        verificationState={verificationState}
        onRetryVerification={() => {
          const pending = pendingVerificationRef.current;
          if (pending) {
            return verifyCompletedLogin(pending.snapshot, pending.intent);
          }
          return refetchOverview();
        }}
        onWillStartLogin={({
          provider,
          consumer,
          confirmConnectionOnComplete,
        }) => {
          postLoginIntentRef.current = {
            confirmConnectionOnComplete,
            provider,
            consumer,
          };
          setVerificationState({ status: "idle" });
        }}
        onWillRetryLogin={() => {
          setVerificationState({ status: "idle" });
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
