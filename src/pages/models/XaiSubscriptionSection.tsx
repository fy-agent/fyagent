import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useId, useRef, useState } from "react";
import { useLocation, useNavigate } from "react-router-dom";

import {
  appendAgentReturnToPath,
  agentReturnDescriptorFromManagementSearch,
} from "../../shared/features/agent-navigation";
import { isChangeSnapshotId } from "../../shared/features/change-snapshots";
import { formatSnapshotAppLabel } from "../../shared/features/change-snapshots-ui/formatters";
import { notifyUndoableChange } from "../../shared/features/change-snapshots-ui/undoToastStore";
import {
  EXPERIMENTAL_SUBSCRIPTIONS_QUERY_KEY,
  EXPERIMENTAL_TARGET_LABELS,
  experimentalSubscriptionErrorCode,
  experimentalSubscriptionsQueryOptions,
  formatExperimentalAccountIdentity,
  formatExperimentalAccountOptionSuffix,
  isConsentId,
  isConsentValidForSelection,
  resolveExperimentalPolicy,
  verifyExperimentalBillingEligibility,
  type ActiveExperimentalConsent,
  type ExperimentalSubscriptionProvider,
} from "../../shared/features/experimental-subscriptions";
import type {
  BindManagedProxyRequest,
  BindManagedProxyResult,
  BindOpenCodeManagedRequest,
  BindOpenCodeManagedResult,
  ModelWriteTarget,
  ProviderAppId,
} from "../../shared/features/models";
import { useExperimentalExitRevision } from "../../shared/features/controls/ExperimentalSubscriptionSettings";
import { useFeatures } from "../../shared/features/provider";
import {
  featureKeys,
  useManagedAuthOverview,
} from "../../shared/features/queries";
import {
  isXaiSubscriptionModelId,
  xaiBindErrorCode,
} from "../../shared/features/xai-subscription";
import { Button } from "../../shared/ui/Button";
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from "../../shared/ui/Collapsible";
import { usePersistentVisibility } from "../../shared/ui/PersistentSurface";
import { InlineNotice, Input, Spinner } from "../../shared/ui/primitives";
import {
  ExperimentalBillingEligibilityNotice,
  ExperimentalPolicyNotice,
  ExperimentalSubscriptionRiskGate,
  SelectedAccountIdentityCard,
} from "./ExperimentalSubscriptionRiskGate";
import { FieldFeedback, type Notice } from "./feedback";
import { GroupedModelChips } from "./modelChips";
import { ProviderSubscriptionRestore } from "./ProviderSubscriptionRestore";

type Props = {
  active: boolean;
  disabled: boolean;
  recoveryDisabled?: boolean;
  collapsible?: boolean;
  defaultExpanded?: boolean;
  writeTargets: readonly ModelWriteTarget[];
  onBeginWrite: () => boolean;
  onBeginRecovery?: () => boolean;
  onEndWrite: () => void;
  onUnconfirmed: () => void;
  onRecoveryConfirmed?: (app: ProviderAppId) => void;
} & (
  | { app: BindManagedProxyRequest["app"] }
  | { app: "opencode"; expectedRevision: string | null }
);

type CliBindRequest =
  | (BindManagedProxyRequest & { consentId: string })
  | (BindOpenCodeManagedRequest & { app: "opencode"; consentId: string });

export function XaiSubscriptionSection(props: Props) {
  const { ports } = useFeatures();
  const queryClient = useQueryClient();
  const surfaceVisible = usePersistentVisibility();
  const policyQuery = useQuery(
    experimentalSubscriptionsQueryOptions(
      ports.experimentalSubscriptions,
      props.active && surfaceVisible,
    ),
  );
  const policyData = policyQuery.isSuccess ? policyQuery.data : undefined;
  const experimentalVisible = Boolean(policyData?.visible);
  const overview = useManagedAuthOverview(props.active && experimentalVisible);
  const navigate = useNavigate();
  const { search } = useLocation();
  const id = useId();
  const [expanded, setExpanded] = useState(
    props.defaultExpanded ?? !props.collapsible,
  );
  const [accountSelection, setAccountSelection] = useState<{
    app: Props["app"];
    id: string;
  }>({ app: props.app, id: "" });
  const [consentState, setConsentState] = useState<{
    scopeKey: string;
    consent: ActiveExperimentalConsent;
  } | null>(null);
  const [fetchedModelsState, setFetchedModelsState] = useState<{
    scopeKey: string;
    ids: string[];
  } | null>(null);
  const [modelInputState, setModelInputState] = useState<{
    scopeKey: string;
    value: string;
  } | null>(null);
  const [manualModelScope, setManualModelScope] = useState<string | null>(null);
  const [riskOpenScope, setRiskOpenScope] = useState<string | null>(null);
  const [riskErrorState, setRiskErrorState] = useState<{
    scopeKey: string;
    notice: Notice;
  } | null>(null);
  const [fetchingScope, setFetchingScope] = useState<string | null>(null);
  const [busy, setBusy] = useState<"consent" | "bind" | "restore" | null>(null);
  const [noticeState, setNoticeState] = useState<{
    scopeKey: string;
    notice: Notice;
  } | null>(null);
  const [savedState, setSavedState] = useState<{
    scopeKey: string;
    result: BindManagedProxyResult | BindOpenCodeManagedResult;
  } | null>(null);
  const lock = useRef(false);
  const mounted = useRef(true);
  const consentGen = useRef(0);
  const catalogGen = useRef(0);
  const latestScopeKey = useRef("");
  const riskTriggerRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  const targetLabel = EXPERIMENTAL_TARGET_LABELS[props.app];
  const showBody = !props.collapsible || expanded;
  const accountId =
    accountSelection.app === props.app ? accountSelection.id : "";
  const accounts =
    overview.data?.accounts.filter(
      (item) => item.provider === "xai" || item.provider === "openai",
    ) ?? [];
  const selected = accounts.find((item) => item.accountId === accountId);
  const selectedProvider: ExperimentalSubscriptionProvider | null =
    selected && (selected.provider === "openai" || selected.provider === "xai")
      ? selected.provider
      : null;
  const selectedEligibility = verifyExperimentalBillingEligibility(selected);
  const accountReady = !overview.isError && selectedEligibility.eligible;
  const selectedPolicy = selectedProvider
    ? resolveExperimentalPolicy(policyData, selectedProvider, props.app)
    : null;

  const [sessionEpoch, setSessionEpoch] = useState(0);
  const exitRevision = useExperimentalExitRevision(props.app);
  const authorizationKey = `${selectedProvider ?? ""}|${selectedEligibility.billingIdentity?.workspaceLabel ?? ""}|${selectedEligibility.billingIdentity?.memberTag ?? ""}|${accountReady ? "1" : "0"}|${selectedPolicy ?? ""}|${policyData?.riskVersion ?? ""}`;
  const liveSessionKey = `${exitRevision}|${props.active ? "1" : "0"}|${experimentalVisible ? "1" : "0"}|${props.app}|${showBody ? "1" : "0"}|${authorizationKey}`;
  const [prevSessionKey, setPrevSessionKey] = useState(liveSessionKey);
  if (prevSessionKey !== liveSessionKey) {
    setPrevSessionKey(liveSessionKey);
    setSessionEpoch((epoch) => epoch + 1);
  }

  const panelScopeKey = `${sessionEpoch}|${props.active ? "1" : "0"}|${experimentalVisible ? "1" : "0"}|${props.app}|${showBody ? "1" : "0"}|${accountId}`;
  const consentScopeKey = `${panelScopeKey}|${authorizationKey}`;
  const reviewNoticeKey = `review|${props.app}|${accountId}`;

  useEffect(() => {
    latestScopeKey.current = consentScopeKey;
    consentGen.current++;
    catalogGen.current++;
  }, [consentScopeKey]);

  const activeConsent =
    consentState !== null &&
    consentState.scopeKey === consentScopeKey &&
    isConsentValidForSelection(consentState.consent, {
      snapshot: policyData,
      provider: selectedProvider,
      target: props.app,
      accountId,
      accountReady,
    })
      ? consentState.consent
      : null;
  const hasValidConsent = activeConsent !== null;
  const activeConsentId = activeConsent?.consentId ?? null;

  const modelIds =
    hasValidConsent && fetchedModelsState?.scopeKey === consentScopeKey
      ? fetchedModelsState.ids
      : [];
  const modelId =
    hasValidConsent && modelInputState?.scopeKey === consentScopeKey
      ? modelInputState.value
      : "";
  const manualModel = hasValidConsent && manualModelScope === consentScopeKey;
  const riskOpen =
    accountReady &&
    riskOpenScope === consentScopeKey &&
    selectedPolicy === "opt_in_with_consent";
  const riskError =
    riskErrorState?.scopeKey === consentScopeKey ? riskErrorState.notice : null;
  const fetchingModels = fetchingScope === consentScopeKey;
  const saved =
    savedState?.scopeKey === consentScopeKey ? savedState.result : null;

  const riskUpdate: Notice = {
    tone: "warning",
    title: "风险确认版本已更新",
    description: "请核对最新的风险说明并重新确认，再选择或填写模型。",
  };
  const versionUpgradedNotice: Notice | null =
    consentState !== null &&
    !hasValidConsent &&
    Boolean(policyData?.visible) &&
    policyData?.riskVersion !== consentState.consent.riskVersion &&
    consentState.consent.accountId === accountId &&
    consentState.consent.target === props.app &&
    showBody &&
    props.active
      ? riskUpdate
      : null;

  const notice =
    versionUpgradedNotice ??
    (noticeState &&
    (noticeState.scopeKey === consentScopeKey ||
      noticeState.scopeKey === panelScopeKey ||
      noticeState.scopeKey === reviewNoticeKey)
      ? noticeState.notice
      : null);

  const locked = !props.active || props.disabled || busy !== null;
  const recoveryLocked =
    !props.active ||
    (props.recoveryDisabled ?? props.disabled) ||
    busy !== null;
  const canBind =
    accountReady &&
    hasValidConsent &&
    activeConsentId !== null &&
    isXaiSubscriptionModelId(modelId.trim()) &&
    !locked;

  const restoreSection =
    props.app !== "opencode" ? (
      <ProviderSubscriptionRestore
        key={props.app}
        app={props.app}
        active={props.active}
        disabled={recoveryLocked}
        onBeginWrite={() => {
          if (
            lock.current ||
            recoveryLocked ||
            !(props.onBeginRecovery ?? props.onBeginWrite)()
          )
            return false;
          lock.current = true;
          setBusy("restore");
          return true;
        }}
        onEndWrite={() => {
          lock.current = false;
          props.onEndWrite();
          if (mounted.current) setBusy(null);
        }}
        onUnconfirmed={props.onUnconfirmed}
        onRecoveryConfirmed={props.onRecoveryConfirmed}
      />
    ) : null;

  if (!experimentalVisible && !restoreSection) return null;

  const openAuth = (connections = false) => {
    const descriptor = agentReturnDescriptorFromManagementSearch(search);
    const path = connections
      ? props.app === "codex"
        ? "/auth?consumer=codex&view=connections"
        : "/auth?view=connections"
      : "/auth?view=accounts";
    navigate(descriptor ? appendAgentReturnToPath(path, descriptor) : path);
  };

  const fetchModels = async (
    targetAccountId = accountId,
    explicitConsent?: ActiveExperimentalConsent,
    expectedScopeKey = consentScopeKey,
    expectedConsentGen = consentGen.current,
  ) => {
    const effectiveConsent = explicitConsent ?? activeConsent;
    const effectiveAccount = accounts.find(
      (account) => account.accountId === targetAccountId,
    );
    const effectiveProvider: ExperimentalSubscriptionProvider | null =
      effectiveAccount &&
      (effectiveAccount.provider === "openai" ||
        effectiveAccount.provider === "xai")
        ? effectiveAccount.provider
        : null;
    if (
      lock.current ||
      locked ||
      overview.isError ||
      !effectiveAccount ||
      !verifyExperimentalBillingEligibility(effectiveAccount).eligible ||
      !effectiveProvider ||
      !isConsentValidForSelection(effectiveConsent, {
        snapshot: policyData,
        provider: effectiveProvider,
        target: props.app,
        accountId: targetAccountId,
        accountReady: true,
      }) ||
      !effectiveConsent
    ) {
      return;
    }

    if (effectiveProvider === "openai") {
      setFetchedModelsState(null);
      setManualModelScope(expectedScopeKey);
      setNoticeState(null);
      return;
    }

    const fetchAttempt = ++catalogGen.current;
    setFetchingScope(expectedScopeKey);
    setNoticeState(null);
    try {
      const result = await ports.providers.fetchXaiManagedModels(
        targetAccountId,
        {
          target: props.app,
          consentId: effectiveConsent.consentId,
        },
      );
      if (
        !mounted.current ||
        fetchAttempt !== catalogGen.current ||
        expectedConsentGen !== consentGen.current ||
        latestScopeKey.current !== expectedScopeKey
      ) {
        return;
      }
      setFetchedModelsState({ scopeKey: expectedScopeKey, ids: result.models });
      setManualModelScope(result.models.length === 0 ? expectedScopeKey : null);
      setNoticeState({
        scopeKey: expectedScopeKey,
        notice: {
          tone: result.models.length ? "info" : "warning",
          title: result.models.length
            ? `已加载 ${result.models.length} 个示例模型选项`
            : "暂无示例模型选项",
          description:
            "这些选项来自 Grok CLI 官方示例模型，并非你的账号真实可用模型名单。请选择一个，或手动填写订阅支持的模型 ID；实际可用性以服务返回为准。",
        },
      });
    } catch (error) {
      if (
        !mounted.current ||
        fetchAttempt !== catalogGen.current ||
        expectedConsentGen !== consentGen.current ||
        latestScopeKey.current !== expectedScopeKey
      ) {
        return;
      }
      const expCode = experimentalSubscriptionErrorCode(error);
      if (expCode === "risk_version_mismatch") {
        requireNewConsent();
        return;
      } else if (expCode === "experimental_subscription_policy_blocked") {
        setConsentState(null);
        setFetchedModelsState(null);
        setModelInputState(null);
        setManualModelScope(null);
        setNoticeState({
          scopeKey: panelScopeKey,
          notice: {
            tone: "warning",
            title: "当前订阅组合已被策略拦截",
            description:
              "该组合可能已暂停、受限或风险确认已失效。请刷新状态后重试，或改用官方登录 / API Key。",
          },
        });
        void queryClient.invalidateQueries({
          queryKey: EXPERIMENTAL_SUBSCRIPTIONS_QUERY_KEY,
        });
        return;
      }
      setManualModelScope(expectedScopeKey);
      const raw = error instanceof Error ? error.message.toLowerCase() : "";
      const unavailable = raw.includes("unavailable");
      const invalid = raw.includes("invalid");
      setNoticeState({
        scopeKey: expectedScopeKey,
        notice: {
          tone: "error",
          title: unavailable
            ? "这个订阅账号当前不可用"
            : invalid
              ? "模型请求无效"
              : "无法加载模型选项",
          description: unavailable
            ? "下一步：到账号与认证检查登录状态，或在下方手动填写模型 ID。"
            : invalid
              ? "下一步：在下方手动填写订阅支持的模型 ID。实际可用性以服务返回为准。"
              : "请检查账号登录状态。也可以手动填写订阅支持的模型 ID。",
        },
      });
    } finally {
      if (mounted.current && fetchAttempt === catalogGen.current) {
        setFetchingScope(null);
      }
    }
  };

  // A refreshed policy retires the old consent scope. Keep the reason for
  // re-confirmation visible for this account after its dialog closes.
  const requireNewConsent = () => {
    consentGen.current++;
    catalogGen.current++;
    setConsentState(null);
    setFetchedModelsState(null);
    setModelInputState(null);
    setManualModelScope(null);
    setFetchingScope(null);
    setRiskOpenScope(null);
    setRiskErrorState(null);
    setNoticeState({ scopeKey: reviewNoticeKey, notice: riskUpdate });
    void queryClient.invalidateQueries({
      queryKey: EXPERIMENTAL_SUBSCRIPTIONS_QUERY_KEY,
    });
  };

  const confirmRisk = async () => {
    if (
      !selected ||
      !selectedProvider ||
      !accountReady ||
      !policyData?.visible ||
      selectedPolicy !== "opt_in_with_consent" ||
      locked ||
      lock.current
    ) {
      return;
    }
    const submittedProvider = selectedProvider;
    const submittedTarget = props.app;
    const submittedAccountId = selected.accountId;
    const submittedRiskVersion = policyData.riskVersion;
    const submittedScopeKey = consentScopeKey;
    const attempt = ++consentGen.current;
    lock.current = true;
    setBusy("consent");
    setRiskErrorState(null);
    let acceptedConsent: ActiveExperimentalConsent | null = null;
    try {
      const result = await ports.experimentalSubscriptions.accept({
        provider: submittedProvider,
        target: submittedTarget,
        accountId: submittedAccountId,
        riskVersion: submittedRiskVersion,
      });
      if (
        !mounted.current ||
        attempt !== consentGen.current ||
        latestScopeKey.current !== submittedScopeKey ||
        result.riskVersion !== submittedRiskVersion ||
        !isConsentId(result.consentId)
      ) {
        return;
      }
      acceptedConsent = {
        consentId: result.consentId,
        provider: submittedProvider,
        target: submittedTarget,
        accountId: submittedAccountId,
        riskVersion: result.riskVersion,
      };
      setConsentState({
        scopeKey: submittedScopeKey,
        consent: acceptedConsent,
      });
      setRiskOpenScope(null);
      setRiskErrorState(null);
      if (submittedProvider === "openai") {
        setFetchedModelsState(null);
        setManualModelScope(submittedScopeKey);
        setNoticeState(null);
      }
    } catch (error) {
      if (
        !mounted.current ||
        attempt !== consentGen.current ||
        latestScopeKey.current !== submittedScopeKey
      ) {
        return;
      }
      const code = experimentalSubscriptionErrorCode(error);
      if (code === "risk_version_mismatch") {
        requireNewConsent();
      } else if (code === "experimental_subscription_policy_blocked") {
        void queryClient.invalidateQueries({
          queryKey: EXPERIMENTAL_SUBSCRIPTIONS_QUERY_KEY,
        });
        setRiskErrorState({
          scopeKey: submittedScopeKey,
          notice: {
            tone: "warning",
            title: "当前订阅组合暂不可启用",
            description:
              "该组合可能已暂停或受限。请关闭弹窗并查看最新状态，或改用官方登录 / API Key 配置。",
          },
        });
      } else if (code === "account_unavailable") {
        setRiskErrorState({
          scopeKey: submittedScopeKey,
          notice: {
            tone: "error",
            title: "这个订阅账号当前不可用",
            description: "请先到账号与认证检查登录状态后重试。",
          },
        });
      } else {
        setRiskErrorState({
          scopeKey: submittedScopeKey,
          notice: {
            tone: "error",
            title: "未能完成风险确认",
            description: "请稍后重试；确认完成前不会拉取模型或修改任何配置。",
          },
        });
      }
    } finally {
      lock.current = false;
      if (mounted.current) setBusy(null);
    }
    if (acceptedConsent && acceptedConsent.provider === "xai") {
      void fetchModels(
        submittedAccountId,
        acceptedConsent,
        submittedScopeKey,
        attempt,
      );
    }
  };

  const executeBind = async (request: CliBindRequest) => {
    if (!accountReady || !hasValidConsent || locked || lock.current) return;
    if (!props.onBeginWrite()) return;
    const submittedScopeKey = consentScopeKey;
    const submittedPanelScopeKey = panelScopeKey;
    lock.current = true;
    setBusy("bind");
    setNoticeState(null);
    setSavedState(null);
    let bindingReturned = false;
    try {
      const result =
        request.app === "opencode"
          ? await ports.opencodeModels.bindManagedProxy({
              accountId: request.accountId,
              modelId: request.modelId,
              expectedRevision: request.expectedRevision,
              consentId: request.consentId,
            })
          : await ports.providers.bindManagedProxy({
              app: request.app,
              accountId: request.accountId,
              modelId: request.modelId,
              consentId: request.consentId,
            });
      bindingReturned = true;
      if (isChangeSnapshotId(result.snapshotId)) {
        notifyUndoableChange({
          snapshotId: result.snapshotId,
          summary: `切换 ${formatSnapshotAppLabel(request.app)} 模型为 ${result.providerName || request.modelId}`,
          apps: [request.app],
        });
      }
      const configKey =
        request.app === "opencode"
          ? featureKeys.openCodeModelSnapshot
          : featureKeys.providerSummary(request.app);
      await Promise.all([
        queryClient.invalidateQueries({
          queryKey: configKey,
          refetchType: "none",
        }),
        queryClient.invalidateQueries({
          queryKey: featureKeys.managedAuthOverview,
          refetchType: "none",
        }),
      ]);
      if (request.app !== "opencode") {
        await queryClient.invalidateQueries({
          queryKey: featureKeys.providerProxyRestorePreview(request.app),
        });
      }
      const readConfiguration = async () => {
        if (request.app === "opencode") {
          const snapshot = await queryClient.fetchQuery({
            queryKey: featureKeys.openCodeModelSnapshot,
            queryFn: ports.opencodeModels.getSnapshot,
          });
          return (
            snapshot.selectedModel ===
              `${result.providerId}/${request.modelId}` &&
            snapshot.providers.some(
              (provider) =>
                provider.id === result.providerId &&
                provider.modelIds.includes(request.modelId),
            )
          );
        }
        const app = request.app;
        const summary = await queryClient.fetchQuery({
          queryKey: featureKeys.providerSummary(app),
          queryFn: () => ports.providers.getSummary(app),
        });
        return (
          Boolean(summary.providers[result.providerId]) &&
          (!result.activated || summary.currentId === result.providerId)
        );
      };
      const [confirmed] = await Promise.all([
        readConfiguration(),
        queryClient.fetchQuery({
          queryKey: featureKeys.managedAuthOverview,
          queryFn: ports.managedAuth.getOverview,
        }),
      ]);
      if (!confirmed) {
        props.onUnconfirmed();
        if (mounted.current)
          setNoticeState({
            scopeKey: submittedPanelScopeKey,
            notice: {
              tone: "warning",
              title: "设置已保存，当前状态待确认",
              description: "请重新读取配置后再继续设置。",
            },
          });
        return;
      }
      if (!mounted.current) return;
      setSavedState({ scopeKey: submittedScopeKey, result });
      setNoticeState({
        scopeKey: submittedScopeKey,
        notice: result.activated
          ? {
              tone: "info",
              title: `已将账号订阅应用到 ${EXPERIMENTAL_TARGET_LABELS[request.app]}`,
              description:
                "本机配置已确认。请重新打开目标软件或新建会话；实际调用与额度使用以服务返回为准。",
            }
          : {
              tone: "info",
              title: `已保存 ${EXPERIMENTAL_TARGET_LABELS[request.app]} 订阅配置`,
              description: `尚未启用新配置。若更换了账号，原订阅转发可能已暂停。请前往账号与认证，选择「${result.providerName}」并预览、确认应用。`,
            },
      });
    } catch (error) {
      const expCode = experimentalSubscriptionErrorCode(error);
      if (!bindingReturned && expCode === "risk_version_mismatch") {
        if (mounted.current && latestScopeKey.current === submittedScopeKey)
          requireNewConsent();
        return;
      }
      if (
        !bindingReturned &&
        expCode === "experimental_subscription_policy_blocked"
      ) {
        if (mounted.current) {
          consentGen.current++;
          catalogGen.current++;
          setConsentState(null);
          setFetchedModelsState(null);
          setModelInputState(null);
          setManualModelScope(null);
          setNoticeState({
            scopeKey: submittedPanelScopeKey,
            notice: {
              tone: "warning",
              title: "当前订阅组合已被策略拦截",
              description:
                "该组合可能已暂停、受限或风险确认已失效。已清空本次确认，请刷新后重试，或改用官方登录 / API Key。",
            },
          });
        }
        await queryClient.invalidateQueries({
          queryKey: EXPERIMENTAL_SUBSCRIPTIONS_QUERY_KEY,
        });
        return;
      }
      const code = xaiBindErrorCode(error);
      const unconfirmed =
        bindingReturned ||
        code === null ||
        code === "rollback_partial_state_unknown";
      if (unconfirmed) props.onUnconfirmed();
      if (mounted.current)
        setNoticeState({
          scopeKey: submittedPanelScopeKey,
          notice: {
            tone: "error",
            title: unconfirmed ? "无法确认当前设置" : "未能应用订阅配置",
            description: unconfirmed
              ? "已暂停继续修改此目标。请重新打开模型页面，检查当前配置。"
              : code === "account_unavailable"
                ? "所选账号暂时不能用于本机转发。请到账号与认证检查登录状态，必要时重新登录。"
                : code === "provider_conflict"
                  ? "已有配置发生变化，请重新读取后再设置。"
                  : code === "apply_failed_rolled_back"
                    ? "之前的配置已恢复。请检查本机连接服务后重试。"
                    : "请重新选择账号和模型后再试。",
          },
        });
      await queryClient.invalidateQueries({
        queryKey: featureKeys.managedAuthOverview,
      });
      if (request.app === "opencode") {
        await queryClient.invalidateQueries({
          queryKey: featureKeys.openCodeModelSnapshot,
        });
      }
    } finally {
      lock.current = false;
      props.onEndWrite();
      if (mounted.current) setBusy(null);
    }
  };

  return (
    <section
      className={experimentalVisible ? "fy-models-section" : undefined}
      aria-label={experimentalVisible ? "账号订阅设置" : undefined}
    >
      {experimentalVisible && (
        <div className="fy-models-collapsible-header fy-models-config-heading">
          <div>
            <h3 className="fy-models-section-title">使用账号订阅（实验性）</h3>
            <p className="fy-models-muted">
              本机订阅转发：使用期间请保持 FyAgent 在后台运行（客户端显示
              API/custom 属正常）。
            </p>
          </div>
          {props.collapsible ? (
            <Button
              aria-expanded={expanded}
              onClick={() =>
                setExpanded((current) => {
                  const next = !current;
                  if (!next) {
                    setConsentState(null);
                    setFetchedModelsState(null);
                    setModelInputState(null);
                    setManualModelScope(null);
                    setRiskOpenScope(null);
                    setRiskErrorState(null);
                    setNoticeState(null);
                    setSavedState(null);
                  }
                  return next;
                })
              }
            >
              {expanded ? "收起" : "展开设置"}
            </Button>
          ) : null}
        </div>
      )}
      {/* Keep an open recovery dialog mounted while policy data arrives. */}
      {restoreSection}
      {experimentalVisible && showBody ? (
        <>
          <details className="fy-models-details">
            <summary>关于本机转发与切回官方</summary>
            <p className="fy-models-muted">
              {props.app === "codex"
                ? "此方式通过 FyAgent 本机转发订阅请求（不同于 Codex 原生直连）；完全退出 FyAgent 后会停止转发。若要让 Codex 切回官方账号，可使用本页的退出本机转发并恢复原配置，或前往账号与认证连接后完全退出并重新打开 Codex。账号是否支持调用及额度使用，以服务返回为准。"
                : props.app === "opencode"
                  ? "此方式通过 FyAgent 本机转发订阅请求（不同于 OpenCode 原生直连）；完全退出 FyAgent 后会停止转发。若要改回 OpenCode 原有来源，请在模型管理或账号与认证调整提供商连接后重启 OpenCode。账号是否支持调用及额度使用，以服务返回为准。"
                  : `此方式通过 FyAgent 本机转发订阅请求（不同于 ${targetLabel} 原生直连）；完全退出 FyAgent 后会停止转发。若要停用转发并恢复原先配置或改用官方登录，请直接使用本页的退出本机转发并恢复原配置，再在 ${targetLabel} 内使用官方账号登录。账号是否支持调用及额度使用，以服务返回为准。`}
            </p>
          </details>
          {overview.isPending ? <Spinner label="正在读取订阅账号" /> : null}
          {overview.isError ? (
            <InlineNotice tone="warning">
              无法读取已保存的账号，请刷新后重试。
            </InlineNotice>
          ) : null}
          {!overview.isPending && !overview.isError && accounts.length === 0 ? (
            <InlineNotice tone="info">
              还没有保存的 ChatGPT 或 xAI 设备码账号，请先到账号与认证登录。
            </InlineNotice>
          ) : null}
          {accounts.length > 0 ? (
            <fieldset
              className="fy-models-section"
              disabled={locked || overview.isError}
            >
              <legend>订阅账号</legend>
              {accounts.map((account) => {
                const accountPolicy =
                  account.provider === "openai" || account.provider === "xai"
                    ? resolveExperimentalPolicy(
                        policyData,
                        account.provider,
                        props.app,
                      )
                    : "unregistered";
                return (
                  <label
                    key={account.accountId}
                    className="fy-models-checkbox-row"
                  >
                    <input
                      type="radio"
                      name={`${id}-account`}
                      value={account.accountId}
                      checked={accountId === account.accountId}
                      onChange={() => {
                        if (locked) return;
                        setAccountSelection({
                          app: props.app,
                          id: account.accountId,
                        });
                        setConsentState(null);
                        setFetchedModelsState(null);
                        setModelInputState(null);
                        setManualModelScope(null);
                        setRiskOpenScope(null);
                        setRiskErrorState(null);
                        setNoticeState(null);
                        setSavedState(null);
                      }}
                    />
                    <span>
                      {account.provider === "openai"
                        ? "ChatGPT · "
                        : "xAI 设备码 · "}
                      {formatExperimentalAccountIdentity(account)}
                      {formatExperimentalAccountOptionSuffix(
                        account,
                        accountPolicy,
                      )}
                    </span>
                  </label>
                );
              })}
            </fieldset>
          ) : null}
          {selected ? (
            <SelectedAccountIdentityCard
              account={selected}
              target={props.app}
            />
          ) : null}
          {selectedProvider &&
          selectedPolicy &&
          selectedPolicy !== "opt_in_with_consent" &&
          selectedPolicy !== "hidden" ? (
            <ExperimentalPolicyNotice
              policy={selectedPolicy}
              provider={selectedProvider}
              target={props.app}
            />
          ) : null}
          {selected &&
          selectedPolicy === "opt_in_with_consent" &&
          !accountReady ? (
            <ExperimentalBillingEligibilityNotice
              account={selected}
              target={props.app}
            />
          ) : null}
          {accountReady &&
          selected?.provider === "openai" &&
          selectedPolicy === "opt_in_with_consent" ? (
            <InlineNotice tone="info">
              ChatGPT
              官方账号不能自动获取模型列表。下一步：完成风险确认后填写该账号在目标软件里可用的模型
              ID。这不会向模型目录发送登录凭据。
            </InlineNotice>
          ) : null}
          {accountReady &&
          selectedPolicy === "opt_in_with_consent" &&
          !hasValidConsent ? (
            <div className="fy-models-inline-fields">
              <Button
                ref={riskTriggerRef}
                disabled={locked}
                onClick={() => {
                  setRiskErrorState(null);
                  setRiskOpenScope(consentScopeKey);
                }}
              >
                了解风险并继续
              </Button>
            </div>
          ) : null}
          <div className="fy-models-inline-fields">
            <Button disabled={locked} onClick={() => openAuth()}>
              管理订阅账号
            </Button>
            <Button
              disabled={locked || overview.isFetching}
              onClick={() => void overview.refetch()}
            >
              刷新订阅账号
            </Button>
            <Button
              disabled={
                locked || fetchingModels || !accountReady || !hasValidConsent
              }
              onClick={() => void fetchModels()}
            >
              {fetchingModels ? "加载中…" : "查看模型选项"}
            </Button>
          </div>
          {modelIds.length > 0 ? (
            <GroupedModelChips
              ids={modelIds}
              selectedId={modelId}
              onSelect={
                locked || !hasValidConsent
                  ? undefined
                  : (value) => {
                      setModelInputState({ scopeKey: consentScopeKey, value });
                      setSavedState(null);
                    }
              }
              emptyLabel="尚未加载示例模型选项"
            />
          ) : null}
          {modelId ? (
            <p className="fy-models-muted">已选模型：{modelId}</p>
          ) : null}
          <Collapsible
            open={manualModel}
            onOpenChange={(next) => {
              if (hasValidConsent) {
                setManualModelScope(next ? consentScopeKey : null);
              }
            }}
          >
            <CollapsibleTrigger asChild>
              <Button
                disabled={locked || !accountReady || !hasValidConsent}
                aria-expanded={manualModel}
              >
                {manualModel ? "收起手动输入" : "手动填写模型 ID"}
              </Button>
            </CollapsibleTrigger>
            <CollapsibleContent open={manualModel}>
              <div className="fy-control-field">
                <label htmlFor={`${id}-model`}>订阅模型 ID</label>
                <Input
                  id={`${id}-model`}
                  value={modelId}
                  disabled={locked || !accountReady || !hasValidConsent}
                  maxLength={128}
                  onChange={(event) => {
                    setModelInputState({
                      scopeKey: consentScopeKey,
                      value: event.target.value,
                    });
                    setSavedState(null);
                  }}
                  aria-invalid={
                    modelId.length > 0 &&
                    !isXaiSubscriptionModelId(modelId.trim())
                  }
                  aria-describedby={`${id}-model-help`}
                />
                <p id={`${id}-model-help`} className="fy-models-muted">
                  填写订阅支持的模型 ID。
                </p>
              </div>
            </CollapsibleContent>
          </Collapsible>
          <div className="fy-models-inline-fields">
            <Button
              disabled={!canBind || props.writeTargets.length === 0}
              onClick={() => {
                if (!activeConsentId) return;
                void executeBind(
                  props.app === "opencode"
                    ? {
                        app: "opencode",
                        accountId,
                        modelId: modelId.trim(),
                        expectedRevision: props.expectedRevision,
                        consentId: activeConsentId,
                      }
                    : {
                        app: props.app,
                        accountId,
                        modelId: modelId.trim(),
                        consentId: activeConsentId,
                      },
                );
              }}
            >
              {busy === "bind"
                ? props.app === "codex"
                  ? "保存中…"
                  : "应用中…"
                : props.app === "codex"
                  ? `保存 ${targetLabel} 订阅配置`
                  : `应用到 ${targetLabel}`}
            </Button>
          </div>
          <FieldFeedback notice={notice} />
          {saved?.app === "codex" ? (
            <Button disabled={locked} onClick={() => openAuth(true)}>
              继续预览 {targetLabel} 配置
            </Button>
          ) : null}
          <ExperimentalSubscriptionRiskGate
            open={riskOpen}
            originRef={riskTriggerRef}
            account={selected ?? null}
            provider={selectedProvider}
            target={props.app}
            riskVersion={policyData?.riskVersion ?? null}
            submitting={busy === "consent"}
            errorNotice={riskError}
            onCancel={() => {
              if (busy !== "consent") {
                setRiskOpenScope(null);
                setRiskErrorState(null);
              }
            }}
            onConfirm={() => void confirmRisk()}
          />
        </>
      ) : null}
    </section>
  );
}
