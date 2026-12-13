import { useQueryClient } from "@tanstack/react-query";
import { useCallback, useEffect, useRef, useState } from "react";
import { useLocation, useNavigate } from "react-router-dom";

import {
  agentReturnDescriptorFromManagementSearch,
  appendAgentReturnToPath,
} from "../../shared/features/agent-navigation";
import { errorMessage } from "../../shared/features/helpers";
import {
  MANAGED_AUTH_CONSUMERS,
  MANAGED_AUTH_PROVIDERS,
  isCodexDriftAction,
  codexExternalLogin,
  parseManagedAuthCommandError,
  type ManagedAuthAccountRemovalPreview,
  type ManagedAuthAccountSummary,
  type ManagedAuthConnectionAction,
  type ManagedAuthConnectionSummary,
  type ManagedAuthConsumer,
  type ManagedAuthLoginPurpose,
  type ManagedAuthLoginSessionSnapshot,
  type ManagedAuthMutationResult,
  type ManagedAuthOverview,
  type ManagedAuthProvider,
} from "../../shared/features/managed-auth";
import { useFeatures } from "../../shared/features/provider";
import { useFrontendReady } from "../../shared/platform/useFrontendReady";
import {
  featureKeys,
  useManagedAuthAccountQuota,
  useManagedAuthOverview,
} from "../../shared/features/queries";
import {
  FeatureTabPanel,
  FeatureTabs,
  featureTabTriggerId,
} from "../../shared/ui/FeatureTabs";
import type { DialogOriginRef } from "../../shared/ui/dialogOrigin";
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
  accountQuotaCopy,
  formatVerifiedAt,
  managedAuthCommandErrorCopy,
  managedAuthConsumerLabel,
  managedAuthReasonCopy,
  sessionSummary,
} from "./presentation";
import { useManagedAuthLoginSession } from "./useManagedAuthLoginSession";
import { summarizeAuthOverview } from "./summary";
import {
  SourceSetupDialog,
  consumeSourceSetupHandoff,
  enqueueSourceSetupHandoff,
  readSourceSetupToken,
  type SourceSetupHandoff,
} from "../models/SourceSetupDialog";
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
  purpose: ManagedAuthLoginPurpose | null;
  provider: ManagedAuthProvider | null;
  consumer: ManagedAuthConsumer | null;
  expectedAccountId: string | null;
  confirmConnectionOnComplete: boolean;
}

const EMPTY_POST_LOGIN_INTENT: PostLoginConfirmationIntent = {
  purpose: null,
  provider: null,
  consumer: null,
  expectedAccountId: null,
  confirmConnectionOnComplete: false,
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
  const location = useLocation();
  const navigate = useNavigate();
  const dialogOriginRef: DialogOriginRef = useRef<HTMLElement | null>(null);
  const sourceSetupOriginRef = useRef<HTMLElement | null>(null);
  const sourceSetupTriggerRef = useRef<HTMLButtonElement | null>(null);
  const [sourceSetupOpen, setSourceSetupOpen] = useState(false);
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
  const requestedView = authView(searchParams.get("view"));
  const view: AuthView =
    requestedView ?? (requestedConsumer ? "connections" : "accounts");
  const requestedAccountId = searchParams.get("account");
  const quotaAccount =
    requestedAccountId === null
      ? overviewQuery.data?.accounts[0]
      : overviewQuery.data?.accounts.find(
          (account) => account.accountId === requestedAccountId,
        );
  const quotaRevision = quotaAccount?.quotaRevision ?? quotaAccount?.revision;
  const quotaQuery = useManagedAuthAccountQuota(
    quotaAccount?.accountId ?? null,
    quotaRevision ?? null,
    visible &&
      view === "accounts" &&
      (quotaAccount?.provider === "openai" || quotaAccount?.provider === "xai"),
  );
  const selectedAccountId = quotaAccount?.accountId ?? null;
  const quotaReason = parseManagedAuthCommandError(quotaQuery.error);
  const mayKeepQuota =
    !quotaQuery.isError ||
    quotaReason === "observer_unavailable" ||
    quotaReason === "refresh_rate_limited";
  const quota =
    mayKeepQuota &&
    quotaQuery.data?.accountId === selectedAccountId &&
    quotaQuery.data?.provider === quotaAccount?.provider
      ? quotaQuery.data
      : null;
  useEffect(() => {
    if (
      !visible ||
      view !== "accounts" ||
      !selectedAccountId ||
      !quotaRevision ||
      (!quota && !quotaQuery.isError)
    )
      return;
    const planSummary = quota?.planSummary ?? null;
    const quotaSummary = accountQuotaCopy({
      quota,
      pending: false,
      reason: quotaReason,
      compact: true,
    });
    // A refresh may finish after login, removal or selection changed. Patch only
    // the existing row from this query's revision. Never replace the overview.
    queryClient.setQueryData<ManagedAuthOverview>(
      featureKeys.managedAuthOverview,
      (current) => {
        const row = current?.accounts.find(
          (account) =>
            account.accountId === selectedAccountId &&
            (account.quotaRevision ?? account.revision) === quotaRevision,
        );
        if (
          !current ||
          !row ||
          (row.planSummary === planSummary && row.quotaSummary === quotaSummary)
        )
          return undefined;
        return {
          ...current,
          accounts: current.accounts.map((account) =>
            account === row
              ? { ...account, planSummary, quotaSummary }
              : account,
          ),
        };
      },
      {
        updatedAt: queryClient.getQueryState(featureKeys.managedAuthOverview)
          ?.dataUpdatedAt,
      },
    );
  }, [
    queryClient,
    quota,
    quotaQuery.isError,
    quotaReason,
    quotaRevision,
    selectedAccountId,
    view,
    visible,
  ]);
  const [accountSearch, setAccountSearch] = useState("");
  const [providerFilter, setProviderFilter] = useState<
    ManagedAuthProvider | "all"
  >("all");
  const [loginOpen, setLoginOpen] = useState(false);
  const loginOpenRef = useRef(false);
  const loginOpenNonceRef = useRef(0);
  const activeDraftGenerationRef = useRef(0);
  const [loginAccount, setLoginAccount] =
    useState<ManagedAuthAccountSummary | null>(null);
  const loginAccountRef = useRef<ManagedAuthAccountSummary | null>(null);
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
    loginOpenRef.current = loginOpen;
  }, [loginOpen]);
  useEffect(() => {
    loginAccountRef.current = loginAccount;
  }, [loginAccount]);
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
  const [removalReceipt, setRemovalReceipt] =
    useState<ManagedAuthMutationResult["removal"]>();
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
    driftReview?: "reading" | "ready" | "failed";
  }>(null);

  // The refreshed slot may no longer offer the original switch button.
  // Dialog prefers a surviving trigger and handles late focus changes itself.
  useEffect(() => {
    if (
      !connectionAction ||
      (!connectionAction.driftReview &&
        !isCodexDriftAction(connectionAction.action))
    )
      return;
    dialogOriginRef.returnTarget = document.getElementById(
      featureTabTriggerId("managed-auth-views", view),
    );
    dialogOriginRef.revealOnReturn = true;
  }, [connectionAction, dialogOriginRef, view]);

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
      if (
        (snapshot.stage !== "completed" && snapshot.stage !== "partial") ||
        snapshot.accountId === null
      ) {
        return;
      }
      const targetAccountId = snapshot.accountId;
      const gen = ++verificationGenerationRef.current;
      pendingVerificationRef.current = { snapshot, intent };
      setVerificationState({ status: "checking" });

      if (intent.purpose !== null && snapshot.purpose !== intent.purpose) {
        setVerificationState({
          status: "pending_verification",
          accountId: targetAccountId,
          message:
            "本次登录结果与发起时的用途不一致，状态待核验，不会自动应用。",
        });
        return;
      }
      if (intent.provider !== null && snapshot.provider !== intent.provider) {
        setVerificationState({
          status: "pending_verification",
          accountId: targetAccountId,
          message: "返回的服务商与预期不一致，状态待核验，不会自动应用。",
        });
        return;
      }
      const expectedAccountId =
        intent.expectedAccountId ??
        (snapshot.purpose === "reauthenticate"
          ? (loginAccountRef.current?.accountId ?? null)
          : null);
      if (
        (intent.consumer !== null && intent.consumer !== snapshot.consumer) ||
        (snapshot.purpose === "reauthenticate" && expectedAccountId === null) ||
        (expectedAccountId !== null && targetAccountId !== expectedAccountId)
      ) {
        setVerificationState({
          status: "pending_verification",
          accountId: targetAccountId,
          message:
            "返回的账号与原账号不一致，不会自动应用，请返回账号列表核对。",
        });
        return;
      }

      try {
        const refreshed = await refetchOverview();
        if (!mountedRef.current || gen !== verificationGenerationRef.current) {
          return;
        }
        const matchedAccount =
          !refreshed.isError && refreshed.data !== undefined
            ? refreshed.data.accounts.find(
                (account) => account.accountId === targetAccountId,
              )
            : undefined;
        if (!matchedAccount) {
          setVerificationState({
            status: "pending_verification",
            accountId: targetAccountId,
            message: refreshed.isError
              ? "暂时无法刷新账号列表，账号状态待核验。请点击「重新核验」重试。"
              : "暂未在账号列表中确认此账号，状态待核验。请点击「重新核验」刷新状态。",
          });
          return;
        }
        if (matchedAccount.provider !== snapshot.provider) {
          setVerificationState({
            status: "pending_verification",
            accountId: targetAccountId,
            message:
              "账号列表中的服务商信息与登录结果不一致，状态待核验，不会自动应用。",
          });
          return;
        }
        if (matchedAccount.health !== "ready") {
          setVerificationState({
            status: "pending_verification",
            accountId: targetAccountId,
            message:
              matchedAccount.health === "requires_reauth"
                ? "账号仍需重新登录，暂未确认可用，不会自动打开连接确认。"
                : "账号状态尚未就绪，待核验，不会自动打开连接确认。",
          });
          return;
        }

        pendingVerificationRef.current = null;
        setVerificationState({
          status: "confirmed",
          accountId: matchedAccount.accountId,
        });
        // Completion only confirms the saved, healthy, identity-matched account.
        // Never trigger automatic projection; only hand off to the existing
        // independent ConnectionActionDialog when the user opted in for a
        // matching connect_consumer flow.
        if (
          snapshot.stage === "completed" &&
          snapshot.purpose === "connect_consumer" &&
          intent.confirmConnectionOnComplete &&
          snapshot.consumer !== null &&
          (intent.consumer === null || snapshot.consumer === intent.consumer) &&
          refreshed.data
        ) {
          const targetConnection = findMatchingConnection(
            refreshed.data.connections,
            snapshot.consumer,
            matchedAccount.provider,
            snapshot.connectionId,
          );
          if (
            targetConnection &&
            (targetConnection.provider === null ||
              targetConnection.provider === matchedAccount.provider)
          ) {
            const action: ManagedAuthConnectionAction | null =
              targetConnection.allowedActions.includes("connect_account")
                ? "connect_account"
                : targetConnection.allowedActions.includes("switch_account")
                  ? "switch_account"
                  : null;
            if (action) {
              loginOpenRef.current = false;
              loginOpenNonceRef.current += 1;
              setLoginOpen(false);
              resetLoginSessionRef.current?.();
              setVerificationState({ status: "idle" });
              setLoginAccount(null);
              setLoginConsumer(null);
              setLoginProvider(null);
              setConnectionAction({
                connection: targetConnection,
                action,
                preferredAccountId: matchedAccount.accountId,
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
      if (
        (snapshot.stage !== "completed" && snapshot.stage !== "partial") ||
        snapshot.accountId === null
      ) {
        // Keep postLoginIntentRef intact so clicking "重新登录" preserves
        // the original identity, purpose, and confirmation-handoff choice across retries.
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
    loginController.needsStartCheck || loginController.submitting
      ? null
      : (overviewQuery.data?.activeSessions.find(
          (session) => !session.terminal,
        ) ?? null);
  const resumeLoginSession = loginController.resume;
  const hasTrackedSession = loginController.snapshot !== null;

  const bindResumedIntent = useCallback(
    (active: ManagedAuthLoginSessionSnapshot) => {
      postLoginIntentRef.current = {
        purpose: active.purpose,
        provider: active.provider,
        consumer: active.consumer,
        expectedAccountId:
          active.purpose === "reauthenticate" ? active.accountId : null,
        confirmConnectionOnComplete: false,
      };
      // A recovered session may finish before its dialog is opened. Bind its
      // original account now, but render the form only on an explicit open.
      loginAccountRef.current =
        active.purpose === "reauthenticate"
          ? (overviewQuery.data?.accounts.find(
              (item) =>
                item.accountId === active.accountId &&
                item.provider === active.provider,
            ) ?? null)
          : null;
    },
    [overviewQuery.data?.accounts],
  );

  // Adopt an active backend session from overview ONLY when no session is
  // currently tracked so cached overview snapshots never regress live polling
  // or method switches.
  useEffect(() => {
    if (!resumableSession || hasTrackedSession) return;
    bindResumedIntent(resumableSession);
    resumeLoginSession(resumableSession);
  }, [
    bindResumedIntent,
    hasTrackedSession,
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
        title:
          result.outcome === "completed"
            ? successTitle
            : "操作尚未完成，请核对当前状态",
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

  const dismissConnectionResult = (connectionId: string) => {
    setConnectionResults((current) => {
      const next = { ...current };
      delete next[connectionId];
      return next;
    });
  };

  // The selection belongs to this attempt, not the old connection revision.
  // Neither a late reread nor a changed account list can replace that choice.
  const reviewCodexChange = useCallback(
    (accountId: string | null) => {
      if (connectionAction?.connection.consumer !== "codex") return;
      const reading = {
        ...connectionAction,
        preferredAccountId: accountId ?? connectionAction.preferredAccountId,
        driftReview: "reading" as const,
      };
      setConnectionAction((current) =>
        current === connectionAction ? reading : current,
      );
      void refetchOverview().then(({ isError }) => {
        setConnectionAction((current) =>
          current === reading
            ? { ...reading, driftReview: isError ? "failed" : "ready" }
            : current,
        );
      });
    },
    [connectionAction, refetchOverview, setConnectionAction],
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
    setRemovalReceipt(undefined);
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
    const handleDrift = (reason: ManagedAuthMutationResult["reasonCode"]) => {
      if (
        reason !== "external_change_detected" ||
        target?.connection.consumer !== "codex" ||
        connectionAction?.connection !== target.connection
      )
        return false;
      dismissConnectionResult(target.connection.connectionId);
      reviewCodexChange(target.accountId);
      return true;
    };
    record("pending", "正在处理此连接并读取结果…", target?.connection.revision);
    try {
      const result = await action();
      commitMutationResult(result, successTitle);
      if (handleDrift(result.reasonCode)) return result;
      const connection = result.overview.connections.find(
        (item) => item.connectionId === target?.connection.connectionId,
      );
      record(
        result.outcome,
        result.outcome === "completed"
          ? connection?.pendingRestart
            ? "配置已写入，等待重启。下一步：完全退出并重新打开该软件。重启完成前尚未生效。"
            : target?.action === "adopt_external"
              ? "已保留 Codex 当前登录状态，未导入外部账号。原关联账号需要重新登录。"
              : target?.action === "reapply_account" &&
                  (connection?.accountId !== target.accountId ||
                    connection?.authStatus !== "connected")
                ? "请刷新连接状态，核对 Codex 正在使用的账号。"
                : target?.action === "refresh"
                  ? "已重新读取此连接的状态。"
                  : "此连接操作已完成并校验生效。"
          : (managedAuthReasonCopy(result.reasonCode) ??
              "此连接结果待核对，请检查当前状态后重试。"),
        connection?.revision ?? target?.connection.revision,
      );
      return result;
    } catch (cause) {
      if (handleDrift(parseManagedAuthCommandError(cause))) return null;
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
        : null) ?? resumableSession;
    if (activeSession) {
      loginOpenNonceRef.current += 1;
      loginOpenRef.current = true;
      if (loginController.snapshot?.sessionId !== activeSession.sessionId) {
        bindResumedIntent(activeSession);
      }
      setLoginAccount(loginAccountRef.current);
      loginController.resume(activeSession);
      void loginController.refreshSession(activeSession.sessionId);
      setLoginOpen(true);
      return;
    }
    loginOpenNonceRef.current += 1;
    loginOpenRef.current = true;
    loginController.reset();
    verificationGenerationRef.current += 1;
    pendingVerificationRef.current = null;
    postLoginIntentRef.current = EMPTY_POST_LOGIN_INTENT;
    setVerificationState({ status: "idle" });
    setLoginAccount(account);
    setLoginConsumer(consumer);
    setLoginProvider(provider);
    setLoginOpen(true);
    if (loginController.needsStartCheck) {
      const nonce = loginOpenNonceRef.current;
      void loginController.recoverPendingStart().then((session) => {
        if (
          !session ||
          !mountedRef.current ||
          nonce !== loginOpenNonceRef.current
        )
          return;
        bindResumedIntent(session);
        setLoginAccount(loginAccountRef.current);
      });
    }
  };
  const openLoginRef = useRef(openLogin);
  useEffect(() => {
    openLoginRef.current = openLogin;
  });
  const hasOverview = overviewQuery.data !== undefined;
  useEffect(() => {
    if (!visible || !hasOverview || mutationBusy || sourceBusy) return;
    const token = readSourceSetupToken(location.state);
    if (token === null) return;
    const handoff = consumeSourceSetupHandoff(token, ["official-login"]);
    if (!handoff) return;
    dialogOriginRef.current = sourceSetupTriggerRef.current;
    openLoginRef.current(null, handoff.consumer, handoff.provider);
  }, [hasOverview, location.state, mutationBusy, sourceBusy, visible]);

  const reopenActiveLoginDialog = () => {
    loginOpenNonceRef.current += 1;
    loginOpenRef.current = true;
    setLoginAccount(loginAccountRef.current);
    if (loginController.snapshot && !loginController.snapshot.terminal) {
      void loginController.refreshSession(loginController.snapshot.sessionId);
    }
    setLoginOpen(true);
  };

  const closeLogin = (nextOpen: boolean) => {
    loginOpenNonceRef.current += 1;
    loginOpenRef.current = nextOpen;
    setLoginOpen(nextOpen);
    if (!nextOpen) {
      if (!loginController.snapshot || loginController.snapshot.terminal) {
        verificationGenerationRef.current += 1;
        pendingVerificationRef.current = null;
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
    loginOpenNonceRef.current += 1;
    loginOpenRef.current = false;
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
    setRemovalReceipt(result.removal);
    setRemovalAccount(null);
    setRemovalPreview(null);
    if (result.outcome !== "completed") return;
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
    if (result || previewId)
      setConnectionAction((current) =>
        current === connectionAction ? null : current,
      );
    return result;
  };

  const requestConnectionAction = (
    connection: ManagedAuthConnectionSummary,
    action: ManagedAuthConnectionAction,
    preferredAccountId?: string | null,
  ) => {
    if (
      !connection.allowedActions.includes(action) ||
      (isCodexDriftAction(action) && !codexExternalLogin(connection))
    )
      return;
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
  const summary = summarizeAuthOverview(overview);
  const visibleConsumers = summary.connections.visibleConsumers;
  const unavailableConsumer =
    requestedConsumer !== null && !visibleConsumers.includes(requestedConsumer);
  const selectedConsumer = unavailableConsumer
    ? null
    : (requestedConsumer ?? visibleConsumers[0] ?? null);
  const effectivePreferredConsumer =
    unavailableConsumer || requestedConsumer === dismissedPreferredConsumer
      ? null
      : requestedConsumer;
  const mobileDetailSelected =
    view === "accounts"
      ? requestedAccountId !== null && selectedAccountId !== null
      : searchParams.get("consumer") !== null && selectedConsumer !== null;
  const hideHeaderAddAccount =
    view === "accounts" && overview.accounts.length === 0;
  const headerAddConsumer =
    view === "connections" ? selectedConsumer : effectivePreferredConsumer;

  const openModelSource = (
    intent: Exclude<SourceSetupHandoff, { kind: "official-login" }>,
  ) => {
    setSourceSetupOpen(false);
    const descriptor = agentReturnDescriptorFromManagementSearch(
      location.search,
    );
    const path =
      intent.kind === "single-source"
        ? `/connections/sources/models?target=${intent.options.target}`
        : "/connections/sources/models";
    navigate(descriptor ? appendAgentReturnToPath(path, descriptor) : path, {
      state: { sourceSetupToken: enqueueSourceSetupHandoff(intent) },
    });
  };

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
            ref={sourceSetupTriggerRef}
            disabled={mutationBusy || loginController.busy || sourceBusy}
            dialogOriginRef={sourceSetupOriginRef}
            onClick={() => {
              sourceSetupOriginRef.current = sourceSetupTriggerRef.current;
              setSourceSetupOpen(true);
            }}
          >
            新增来源
          </Button>
          {!hideHeaderAddAccount ? (
            <Button
              className="fy-control-button-primary"
              disabled={mutationBusy || loginController.busy || sourceBusy}
              dialogOriginRef={dialogOriginRef}
              onClick={() => openLogin(null, headerAddConsumer)}
            >
              添加账号
            </Button>
          ) : null}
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
            核验时间：{formatVerifiedAt(lastVerifiedAt)}
          </span>
        </div>
      </div>

      {unavailableConsumer ? (
        <InlineNotice tone="info">
          链接中的软件连接暂不可用。你可以先保存账号，或选择其他软件。
        </InlineNotice>
      ) : null}
      {removalReceipt ? (
        <InlineNotice
          tone={removalReceipt.local === "completed" ? "info" : "warning"}
        >
          <div>
            {removalReceipt.refresh === "completed"
              ? "已停止刷新。"
              : "无法确认是否已停止刷新，请解锁系统凭据库后重试。"}
          </div>
          <div>
            {removalReceipt.connections === "completed"
              ? "已断开 FyAgent 中的连接。"
              : removalReceipt.connections === "unknown"
                ? "部分连接可能仍在，请刷新后核对。"
                : "尚未断开连接。"}
            其他软件仍可能保持登录，请分别退出。
          </div>
          <div>
            {removalReceipt.local === "completed"
              ? "已清除本地凭据和账号记录。"
              : removalReceipt.local === "unknown"
                ? "本地记录可能未清除，请解锁系统凭据库后重新移除。"
                : "尚未清除本地记录。"}
          </div>
          <div>FyAgent 无法代为撤权。请到服务商的账号设置中撤销授权。</div>
        </InlineNotice>
      ) : null}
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
        onDismiss={dismissConnectionResult}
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
          tone={
            loginController.snapshot.terminal &&
            !(
              (loginController.snapshot.stage === "completed" ||
                loginController.snapshot.stage === "partial") &&
              (verificationState.status === "confirmed" ||
                verificationState.status === "checking")
            )
              ? "warning"
              : "info"
          }
        >
          <span className="fy-auth-session-banner">
            <span>
              {sessionSummary(loginController.snapshot, verificationState)}
            </span>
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
          quota={quota}
          quotaPending={quotaQuery.isFetching}
          quotaReason={quotaReason}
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

      <SourceSetupDialog
        open={sourceSetupOpen}
        originRef={sourceSetupOriginRef}
        onOpenChange={setSourceSetupOpen}
        currentManagedConsumer={headerAddConsumer}
        onOpenOfficialLogin={({ consumer, provider }) => {
          setSourceSetupOpen(false);
          dialogOriginRef.current = sourceSetupOriginRef.current;
          openLogin(null, consumer, provider);
        }}
        onOpenApiKeyBatch={() => openModelSource({ kind: "api-key-batch" })}
        onOpenCustomGatewayTemplate={() =>
          openModelSource({ kind: "gateway-template" })
        }
        onOpenSingleSourceCreate={(options) =>
          openModelSource({ kind: "single-source", options })
        }
        onOpenModelTarget={(target) => {
          setSourceSetupOpen(false);
          const descriptor = agentReturnDescriptorFromManagementSearch(
            location.search,
          );
          const path = `/connections/sources/models?target=${encodeURIComponent(target)}`;
          navigate(
            descriptor ? appendAgentReturnToPath(path, descriptor) : path,
          );
        }}
        onOpenSoftwarePage={(destination) => {
          setSourceSetupOpen(false);
          navigate(destination);
        }}
      />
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
        onDraftGenerationChange={(generation) => {
          activeDraftGenerationRef.current = generation;
        }}
        onRetryProviders={async (capturedGeneration) => {
          const capturedOpenNonce = loginOpenNonceRef.current;
          const nextOverview = await ports.managedAuth.getOverview();
          if (
            !mountedRef.current ||
            !loginOpenRef.current ||
            capturedOpenNonce !== loginOpenNonceRef.current ||
            capturedGeneration !== activeDraftGenerationRef.current
          ) {
            return undefined;
          }
          queryClient.setQueryData(
            featureKeys.managedAuthOverview,
            nextOverview,
          );
          return nextOverview.providers;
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
          purpose,
          consumer,
          expectedAccountId,
          confirmConnectionOnComplete,
        }) => {
          postLoginIntentRef.current = {
            purpose,
            provider,
            consumer,
            expectedAccountId,
            confirmConnectionOnComplete,
          };
          setVerificationState({ status: "idle" });
        }}
        onWillRetryLogin={() => {
          const currentSnapshot = loginController.snapshot;
          if (currentSnapshot && postLoginIntentRef.current.purpose === null) {
            postLoginIntentRef.current = {
              purpose: currentSnapshot.purpose,
              provider: currentSnapshot.provider,
              consumer:
                currentSnapshot.purpose === "connect_consumer"
                  ? currentSnapshot.consumer
                  : null,
              expectedAccountId:
                currentSnapshot.purpose === "reauthenticate"
                  ? currentSnapshot.accountId
                  : null,
              confirmConnectionOnComplete: false,
            };
          }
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
        driftReview={connectionAction?.driftReview}
        onReviewDrift={reviewCodexChange}
        onChooseDrift={requestConnectionAction}
        overviewUnavailable={overviewQuery.isError || overviewQuery.isFetching}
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
