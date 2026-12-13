import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useId, useRef, useState } from "react";
import type {
  ChangeJobSnapshot,
  ChangePlan,
} from "../../shared/features/change-plans";
import { isActiveJobStatus } from "../../shared/features/change-plans-ui/changePlanErrors";
import {
  hasUnconfirmedAuthority,
  type SaveReconciliation,
} from "../../shared/features/change-plans-ui/view-model";
import { isChangeSnapshotId } from "../../shared/features/change-snapshots";
import { notifyUndoableChange } from "../../shared/features/change-snapshots-ui/undoToastStore";
import {
  EXPERIMENTAL_SUBSCRIPTIONS_QUERY_KEY,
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
  ModelWriteTarget,
  WorkBuddySubscriptionPlanRequest,
} from "../../shared/features/models";
import {
  ExperimentalSubscriptionExit,
  useExperimentalExitRevision,
} from "../../shared/features/controls/ExperimentalSubscriptionSettings";
import { CopyablePath } from "../../shared/features/controls/CopyablePath";
import { useFeatures } from "../../shared/features/provider";
import { useManagedAuthOverview } from "../../shared/features/queries";
import { isXaiSubscriptionModelId } from "../../shared/features/xai-subscription";
import { Button } from "../../shared/ui/Button";
import { usePersistentVisibility } from "../../shared/ui/PersistentSurface";
import { InlineNotice, Input, Spinner } from "../../shared/ui/primitives";
import {
  ExperimentalBillingEligibilityNotice,
  ExperimentalPolicyNotice,
  ExperimentalSubscriptionRiskGate,
  SelectedAccountIdentityCard,
} from "./ExperimentalSubscriptionRiskGate";
import { hasElevatedPlanRisk } from "./apply/planRisk";
import { WorkBuddySubscriptionPlanWorkspace } from "./apply/WorkBuddySubscriptionPlanWorkspace";
import { FieldFeedback, ModelsSection, type Notice } from "./feedback";
import { GroupedModelChips } from "./modelChips";

type PendingSubscription = {
  request: WorkBuddySubscriptionPlanRequest;
  plan: ChangePlan;
  provider: "openai" | "xai";
  accountName: string;
};

type Props = {
  active: boolean;
  disabled: boolean;
  writeTargets: readonly ModelWriteTarget[];
  onBeginWrite: () => boolean;
  onEndWrite: () => void;
  onUnconfirmed: () => void;
  onSaved: () => void;
};

export function WorkBuddySubscriptionSection(props: Props) {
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
  const id = useId();
  const [accountId, setAccountId] = useState("");
  const [consentState, setConsentState] = useState<{
    scopeKey: string;
    consent: ActiveExperimentalConsent;
  } | null>(null);
  const [modelsState, setModelsState] = useState<{
    scopeKey: string;
    ids: string[];
  } | null>(null);
  const [modelInputState, setModelInputState] = useState<{
    scopeKey: string;
    value: string;
  } | null>(null);
  const [riskOpenScope, setRiskOpenScope] = useState<string | null>(null);
  const [riskErrorState, setRiskErrorState] = useState<{
    scopeKey: string;
    notice: Notice;
  } | null>(null);
  const [consentSubmitting, setConsentSubmitting] = useState(false);
  const [pendingState, setPendingState] = useState<{
    scopeKey: string;
    value: PendingSubscription;
  } | null>(null);
  const [hasAttemptedApply, setHasAttemptedApply] = useState(false);
  const [autoJob, setAutoJob] = useState<ChangeJobSnapshot | null>(null);
  const [reconciliation, setReconciliation] = useState<SaveReconciliation>({
    status: "pending",
  });
  const [busy, setBusy] = useState(false);
  const [noticeState, setNoticeState] = useState<{
    scopeKey: string;
    notice: Notice;
  } | null>(null);
  const [blocked, setBlocked] = useState(false);
  const generation = useRef(0);
  const consentGeneration = useRef(0);
  const catalogGeneration = useRef(0);
  const readbackGeneration = useRef(0);
  const localLock = useRef(false);
  const consentLock = useRef(false);
  const attempted = useRef(false);
  const uncertain = useRef(false);
  const mounted = useRef(true);
  const latestScopeKey = useRef("");
  const onEndWriteRef = useRef(props.onEndWrite);
  const riskTriggerRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  useEffect(() => {
    onEndWriteRef.current = props.onEndWrite;
  }, [props.onEndWrite]);

  const accounts =
    overview.data?.accounts.filter(
      (a) => a.provider === "openai" || a.provider === "xai",
    ) ?? [];
  const selected = accounts.find((a) => a.accountId === accountId);
  const selectedProvider: ExperimentalSubscriptionProvider | null =
    selected && (selected.provider === "openai" || selected.provider === "xai")
      ? selected.provider
      : null;
  const selectedEligibility = verifyExperimentalBillingEligibility(selected);
  const ready = !overview.isError && selectedEligibility.eligible;
  const selectedPolicy = selectedProvider
    ? resolveExperimentalPolicy(policyData, selectedProvider, "workbuddy")
    : null;

  const [sessionEpoch, setSessionEpoch] = useState(0);
  const exitRevision = useExperimentalExitRevision("workbuddy");
  const authorizationKey = `${selectedProvider ?? ""}|${selectedEligibility.billingIdentity?.workspaceLabel ?? ""}|${selectedEligibility.billingIdentity?.memberTag ?? ""}|${ready ? "1" : "0"}|${selectedPolicy ?? ""}|${policyData?.riskVersion ?? ""}`;
  const liveSessionKey = `${exitRevision}|${props.active ? "1" : "0"}|${experimentalVisible ? "1" : "0"}|${authorizationKey}`;
  const [prevSessionKey, setPrevSessionKey] = useState(liveSessionKey);
  if (prevSessionKey !== liveSessionKey) {
    setPrevSessionKey(liveSessionKey);
    setSessionEpoch((epoch) => epoch + 1);
  }

  const panelScopeKey = `${sessionEpoch}|${props.active ? "1" : "0"}|${experimentalVisible ? "1" : "0"}|${accountId}`;
  const consentScopeKey = `${panelScopeKey}|${authorizationKey}`;
  const reviewNoticeKey = `review|${accountId}`;

  const activeConsent =
    consentState !== null &&
    consentState.scopeKey === consentScopeKey &&
    isConsentValidForSelection(consentState.consent, {
      snapshot: policyData,
      provider: selectedProvider,
      target: "workbuddy",
      accountId,
      accountReady: ready,
    })
      ? consentState.consent
      : null;
  const hasValidConsent = activeConsent !== null;
  const activeConsentId = activeConsent?.consentId ?? null;

  const pending =
    pendingState !== null &&
    (pendingState.scopeKey === consentScopeKey || hasAttemptedApply)
      ? pendingState.value
      : null;

  useEffect(() => {
    latestScopeKey.current = consentScopeKey;
    consentGeneration.current++;
    catalogGeneration.current++;
    if (
      localLock.current &&
      pending === null &&
      !busy &&
      !attempted.current &&
      !uncertain.current
    ) {
      generation.current++;
      localLock.current = false;
      onEndWriteRef.current();
    }
  }, [busy, consentScopeKey, pending]);

  const models =
    hasValidConsent && modelsState?.scopeKey === consentScopeKey
      ? modelsState.ids
      : [];
  const modelId =
    hasValidConsent && modelInputState?.scopeKey === consentScopeKey
      ? modelInputState.value
      : "";
  const riskOpen =
    ready &&
    riskOpenScope === consentScopeKey &&
    selectedPolicy === "opt_in_with_consent";
  const riskError =
    riskErrorState?.scopeKey === consentScopeKey ? riskErrorState.notice : null;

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

  const locked =
    !props.active ||
    props.disabled ||
    busy ||
    consentSubmitting ||
    pending !== null ||
    blocked;

  const exitSection = (
    <ExperimentalSubscriptionExit
      target="workbuddy"
      disabled={locked}
      onBeginWrite={props.onBeginWrite}
      onEndWrite={props.onEndWrite}
      onUnconfirmed={props.onUnconfirmed}
    >
      {props.writeTargets.map(({ path }) => (
        <CopyablePath key={path} label="相关配置" value={path} />
      ))}
    </ExperimentalSubscriptionExit>
  );
  if (!experimentalVisible) {
    return (
      <ModelsSection>
        {policyQuery.isPending ? (
          <Spinner label="正在检查实验性订阅状态" />
        ) : (
          <InlineNotice tone="info">
            实验性订阅入口当前未开启或暂不可用。如需使用，请先在「系统与安全 →
            实验功能」中开启「显示实验性订阅」。你也可以继续使用上方的 API Key
            配置。
          </InlineNotice>
        )}
        {exitSection}
      </ModelsSection>
    );
  }

  const markUnconfirmed = () => {
    uncertain.current = true;
    setReconciliation({ status: "unconfirmed" });
    setBlocked(true);
    props.onUnconfirmed();
    setNoticeState({
      scopeKey: panelScopeKey,
      notice: {
        tone: "warning",
        title: "当前配置待确认",
        description: "已暂停修改。请重新打开页面并检查当前配置后再设置。",
      },
    });
  };

  const selectAccount = (nextId: string) => {
    if (locked) return;
    setAccountId(nextId);
    setConsentState(null);
    setModelsState(null);
    setModelInputState(null);
    setRiskOpenScope(null);
    setRiskErrorState(null);
    setNoticeState(null);
  };

  const fetchXaiModelsAfterConsent = async (
    targetAccountId: string,
    accepted: ActiveExperimentalConsent,
    expectedScopeKey: string,
    expectedConsentGen: number,
  ) => {
    const revision = ++catalogGeneration.current;
    try {
      const result = await ports.providers.fetchXaiManagedModels(
        targetAccountId,
        {
          target: "workbuddy",
          consentId: accepted.consentId,
        },
      );
      if (
        !mounted.current ||
        revision !== catalogGeneration.current ||
        expectedConsentGen !== consentGeneration.current ||
        latestScopeKey.current !== expectedScopeKey
      ) {
        return;
      }
      setModelsState({ scopeKey: expectedScopeKey, ids: result.models });
      if (result.models.length > 0) {
        setNoticeState({
          scopeKey: expectedScopeKey,
          notice: {
            tone: "info",
            title: `已加载 ${result.models.length} 个示例模型选项`,
            description:
              "这些选项来自官方示例模型，并非你的账号真实可用模型名单，也可以手动填写模型 ID。",
          },
        });
      }
    } catch (error) {
      if (
        !mounted.current ||
        revision !== catalogGeneration.current ||
        expectedConsentGen !== consentGeneration.current ||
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
        setModelsState(null);
        setModelInputState(null);
        setNoticeState({
          scopeKey: panelScopeKey,
          notice: {
            tone: "warning",
            title: "当前订阅组合已被策略拦截",
            description:
              "该组合可能已暂停、受限或风险确认已失效。请刷新状态后重试，或改用 API Key 配置。",
          },
        });
        void queryClient.invalidateQueries({
          queryKey: EXPERIMENTAL_SUBSCRIPTIONS_QUERY_KEY,
        });
        return;
      }
      setNoticeState({
        scopeKey: expectedScopeKey,
        notice: {
          tone: "warning",
          title: "无法加载模型选项",
          description: "可以手动填写订阅支持的模型 ID。",
        },
      });
    }
  };

  // A refreshed policy retires the old consent scope. Keep the reason for
  // re-confirmation visible for this account after its dialog closes.
  const requireNewConsent = () => {
    consentGeneration.current++;
    catalogGeneration.current++;
    setConsentState(null);
    setModelsState(null);
    setModelInputState(null);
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
      !ready ||
      !policyData?.visible ||
      selectedPolicy !== "opt_in_with_consent" ||
      locked ||
      consentLock.current
    ) {
      return;
    }
    const submittedProvider = selectedProvider;
    const submittedAccountId = selected.accountId;
    const submittedRiskVersion = policyData.riskVersion;
    const submittedScopeKey = consentScopeKey;
    const attempt = ++consentGeneration.current;
    consentLock.current = true;
    setConsentSubmitting(true);
    setRiskErrorState(null);
    let accepted: ActiveExperimentalConsent | null = null;
    try {
      const result = await ports.experimentalSubscriptions.accept({
        provider: submittedProvider,
        target: "workbuddy",
        accountId: submittedAccountId,
        riskVersion: submittedRiskVersion,
      });
      if (
        !mounted.current ||
        attempt !== consentGeneration.current ||
        latestScopeKey.current !== submittedScopeKey ||
        result.riskVersion !== submittedRiskVersion ||
        !isConsentId(result.consentId)
      ) {
        return;
      }
      accepted = {
        consentId: result.consentId,
        provider: submittedProvider,
        target: "workbuddy",
        accountId: submittedAccountId,
        riskVersion: result.riskVersion,
      };
      setConsentState({ scopeKey: submittedScopeKey, consent: accepted });
      setNoticeState(null);
      setRiskOpenScope(null);
      setRiskErrorState(null);
    } catch (error) {
      if (
        !mounted.current ||
        attempt !== consentGeneration.current ||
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
              "该组合可能已暂停或受限。请关闭弹窗并查看最新状态，或改用 API Key 配置。",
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
      consentLock.current = false;
      if (mounted.current) setConsentSubmitting(false);
    }
    if (accepted && accepted.provider === "xai") {
      void fetchXaiModelsAfterConsent(
        submittedAccountId,
        accepted,
        submittedScopeKey,
        attempt,
      );
    }
  };

  const terminal = async (
    job: ChangeJobSnapshot,
    context: PendingSubscription | null = pending,
    releaseWriteLock = false,
  ) => {
    if (!context) return;
    const revision = generation.current;
    const readbackRevision = ++readbackGeneration.current;
    const submittedScopeKey = consentScopeKey;
    setReconciliation({ status: "pending" });
    if (
      job.planId !== context.plan.planId ||
      job.targetProviderId !== context.plan.targetProviderId ||
      hasUnconfirmedAuthority(job) ||
      !["succeeded", "warning"].includes(job.status) ||
      job.resources.some((resource) => resource.status !== "matched") ||
      !job.resources.some(
        (resource) =>
          resource.kind === "work_buddy_subscription_binding" &&
          resource.code === "target_matched",
      ) ||
      (job.partialResult?.unverifiedSteps.length ?? 0) > 0 ||
      (job.partialResult?.remainingEffects.length ?? 0) > 0
    ) {
      markUnconfirmed();
      return;
    }
    try {
      // Bypass cached query data: only this post-job native read can confirm saving.
      const result = await ports.workbuddy.getSubscriptionSource();
      if (!mounted.current || revision !== generation.current) return;
      if (readbackRevision !== readbackGeneration.current || uncertain.current)
        return;
      const source = result.source;
      if (
        !source ||
        !result.revision ||
        source.accountId !== context.request.accountId ||
        source.provider !== context.provider ||
        source.modelId !== context.request.modelId ||
        source.localBaseUrl !== context.plan.targetProviderName ||
        result.bindingVersion !== source.bindingVersion ||
        source.bindingVersion !==
          (context.request.expectedBindingVersion ?? 0) + 1
      ) {
        markUnconfirmed();
        return;
      }
      attempted.current = false;
      setHasAttemptedApply(false);
      setReconciliation({
        status: "confirmed",
        jobId: job.jobId,
        revision: job.revision,
      });
      if (isChangeSnapshotId(job.snapshotId)) {
        notifyUndoableChange({
          snapshotId: job.snapshotId,
          summary: "保存 WorkBuddy 订阅模型配置",
          apps: ["workbuddy"],
        });
      }
      setNoticeState({
        scopeKey: submittedScopeKey,
        notice: {
          tone: "info",
          title: "WorkBuddy 订阅配置已保存",
          description:
            "请保持 FyAgent 运行，并在 WorkBuddy 中检查模型。保存配置不代表对话调用成功。",
        },
      });
      if (releaseWriteLock) {
        localLock.current = false;
        props.onEndWrite();
      }
      props.onSaved();
    } catch {
      if (
        mounted.current &&
        revision === generation.current &&
        readbackRevision === readbackGeneration.current
      )
        markUnconfirmed();
    }
  };

  const save = async () => {
    if (
      locked ||
      localLock.current ||
      !selected ||
      !ready ||
      !hasValidConsent ||
      !activeConsentId ||
      !isXaiSubscriptionModelId(modelId.trim()) ||
      !props.writeTargets.length ||
      !props.onBeginWrite()
    )
      return;
    const submittedScopeKey = consentScopeKey;
    const submittedPanelScopeKey = panelScopeKey;
    localLock.current = true;
    attempted.current = false;
    setHasAttemptedApply(false);
    uncertain.current = false;
    setReconciliation({ status: "pending" });
    setAutoJob(null);
    setBusy(true);
    setNoticeState(null);
    const revision = ++generation.current;
    const provider = selected.provider;
    if (provider !== "openai" && provider !== "xai") {
      localLock.current = false;
      props.onEndWrite();
      setBusy(false);
      return;
    }
    // A preview is read-only. If consent or identity changed during either
    // read, release the writer without applying even a ready plan.
    const canContinuePreview = () => {
      if (revision !== generation.current) return false;
      if (mounted.current && latestScopeKey.current === submittedScopeKey)
        return true;
      localLock.current = false;
      props.onEndWrite();
      if (mounted.current) setBusy(false);
      return false;
    };
    let context: PendingSubscription;
    try {
      const source = await ports.workbuddy.getSubscriptionSource();
      if (!canContinuePreview()) return;
      const request: WorkBuddySubscriptionPlanRequest = {
        accountId,
        modelId: modelId.trim(),
        expectedRevision: source.revision,
        expectedBindingVersion: source.bindingVersion,
        consentId: activeConsentId,
      };
      const plan =
        await ports.changePlans.createWorkBuddySubscriptionPlan(request);
      if (!canContinuePreview()) return;
      // The native plan must disclose its frozen route, never a renderer guess.
      const route = new URL(plan.targetProviderName);
      if (
        plan.operation !== "workbuddy_subscription_save" ||
        !["http:", "https:"].includes(route.protocol) ||
        route.username ||
        route.password ||
        route.search ||
        route.hash
      )
        throw new Error("invalid-route-preview");
      context = {
        request,
        plan,
        provider,
        accountName: formatExperimentalAccountIdentity(selected),
      };
    } catch (error) {
      if (!canContinuePreview()) return;
      localLock.current = false;
      props.onEndWrite();
      const expCode = experimentalSubscriptionErrorCode(error);
      if (expCode === "risk_version_mismatch") {
        requireNewConsent();
      } else if (expCode === "experimental_subscription_policy_blocked") {
        setConsentState(null);
        setModelsState(null);
        setModelInputState(null);
        setNoticeState({
          scopeKey: submittedPanelScopeKey,
          notice: {
            tone: "warning",
            title: "当前订阅组合已被策略拦截",
            description:
              "该组合可能已暂停、受限或风险确认已失效。请刷新状态后重新确认，或改用 API Key 配置。",
          },
        });
        void queryClient.invalidateQueries({
          queryKey: EXPERIMENTAL_SUBSCRIPTIONS_QUERY_KEY,
        });
      } else {
        setNoticeState({
          scopeKey: submittedPanelScopeKey,
          notice: {
            tone: "error",
            title: "无法保存订阅设置",
            description: "请检查账号和当前配置后重试。",
          },
        });
      }
      setBusy(false);
      return;
    }
    if (context.plan.status === "ready" && !hasElevatedPlanRisk(context.plan)) {
      attempted.current = true;
      setHasAttemptedApply(true);
      try {
        const outcome = await ports.changePlans.applyChangePlan({
          planId: context.plan.planId,
          planDigest: context.plan.planDigest,
        });
        if (!mounted.current || revision !== generation.current) return;
        if (outcome.kind === "rejected") {
          markUnconfirmed();
          return;
        }
        let finalJob = outcome.job;
        try {
          finalJob = await ports.changePlans.getChangeJob(outcome.job.jobId);
        } catch {
          if (mounted.current && revision === generation.current)
            markUnconfirmed();
          return;
        }
        if (!mounted.current || revision !== generation.current) return;
        if (isActiveJobStatus(finalJob.status)) {
          setAutoJob(finalJob);
          setPendingState({
            scopeKey: submittedScopeKey,
            value: {
              ...context,
              plan: { ...context.plan, status: "consumed" },
            },
          });
          return;
        }
        await terminal(finalJob, context, true);
      } catch {
        if (mounted.current && revision === generation.current)
          markUnconfirmed();
      } finally {
        if (mounted.current && revision === generation.current) setBusy(false);
      }
      return;
    }
    setPendingState({ scopeKey: submittedScopeKey, value: context });
    if (mounted.current && revision === generation.current) setBusy(false);
  };

  const dismiss = () => {
    generation.current++;
    setPendingState(null);
    setHasAttemptedApply(false);
    setAutoJob(null);
    localLock.current = false;
    if (attempted.current || uncertain.current) markUnconfirmed();
    else props.onEndWrite();
  };

  return (
    <ModelsSection title="使用账号订阅（实验性）" ariaLabel="账号订阅设置">
      <p className="fy-models-muted">
        使用订阅时需要 FyAgent 保持运行；退出后停止转发。OpenAI
        请填写账号可用的模型 ID，xAI 示例模型不代表账号真实可用性。
      </p>
      {exitSection}
      {overview.isError ? <p>无法读取订阅账号，请刷新后重试。</p> : null}
      {!overview.isPending && accounts.length === 0 ? (
        <p>请先到账号与认证登录 ChatGPT 或 xAI 账号。</p>
      ) : null}
      <fieldset disabled={locked || overview.isError}>
        <legend>订阅账号</legend>
        {accounts.map((a) => {
          const accountPolicy =
            a.provider === "openai" || a.provider === "xai"
              ? resolveExperimentalPolicy(policyData, a.provider, "workbuddy")
              : "unregistered";
          return (
            <label key={a.accountId} className="fy-models-checkbox-row">
              <input
                type="radio"
                name={`${id}-account`}
                checked={a.accountId === accountId}
                onChange={() => selectAccount(a.accountId)}
              />
              {a.provider === "openai" ? "ChatGPT" : "xAI"} ·{" "}
              {formatExperimentalAccountIdentity(a)}
              {formatExperimentalAccountOptionSuffix(a, accountPolicy)}
            </label>
          );
        })}
      </fieldset>
      {selected ? (
        <SelectedAccountIdentityCard account={selected} target="workbuddy" />
      ) : null}
      {selectedProvider &&
      selectedPolicy &&
      selectedPolicy !== "opt_in_with_consent" &&
      selectedPolicy !== "hidden" ? (
        <ExperimentalPolicyNotice
          policy={selectedPolicy}
          provider={selectedProvider}
          target="workbuddy"
        />
      ) : null}
      {selected && selectedPolicy === "opt_in_with_consent" && !ready ? (
        <ExperimentalBillingEligibilityNotice
          account={selected}
          target="workbuddy"
        />
      ) : null}
      {ready && selectedPolicy === "opt_in_with_consent" && !hasValidConsent ? (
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
      <GroupedModelChips
        ids={models}
        selectedId={modelId}
        onSelect={
          locked || !ready || !hasValidConsent
            ? undefined
            : (value) =>
                setModelInputState({ scopeKey: consentScopeKey, value })
        }
        emptyLabel="完成风险确认后可选择示例模型或手动填写模型 ID"
      />
      <label className="fy-control-field" htmlFor={`${id}-model`}>
        订阅模型 ID
      </label>
      <Input
        id={`${id}-model`}
        value={modelId}
        maxLength={128}
        disabled={locked || !ready || !hasValidConsent}
        onChange={(e) => {
          setModelInputState({
            scopeKey: consentScopeKey,
            value: e.target.value,
          });
          setNoticeState(null);
        }}
      />
      <Button
        disabled={
          locked ||
          !ready ||
          !hasValidConsent ||
          !isXaiSubscriptionModelId(modelId.trim()) ||
          !props.writeTargets.length
        }
        onClick={() => void save()}
      >
        {busy ? "保存中…" : "保存 WorkBuddy 订阅设置"}
      </Button>
      <FieldFeedback notice={notice} />
      {pending ? (
        <>
          <p>
            账号：{pending.accountName} · 模型：{pending.request.modelId}
          </p>
          <WorkBuddySubscriptionPlanWorkspace
            reconciliation={reconciliation}
            active={props.active}
            initialJob={autoJob}
            request={pending.request}
            plan={pending.plan}
            writeTargets={props.writeTargets}
            previewError={null}
            canApply={
              !blocked &&
              !overview.isError &&
              hasValidConsent &&
              accounts.some(
                (a) =>
                  a.accountId === pending.request.accountId &&
                  verifyExperimentalBillingEligibility(a).eligible,
              )
            }
            onApplyStart={() => {
              attempted.current = true;
              setHasAttemptedApply(true);
            }}
            onApplyError={markUnconfirmed}
            onPlanChange={(plan) => {
              if (plan)
                setPendingState((current) =>
                  current
                    ? { ...current, value: { ...current.value, plan } }
                    : null,
                );
            }}
            onTerminal={(job) => void terminal(job, pending, false)}
            onDismiss={dismiss}
          />
        </>
      ) : null}
      <ExperimentalSubscriptionRiskGate
        open={riskOpen}
        originRef={riskTriggerRef}
        account={selected ?? null}
        provider={selectedProvider}
        target="workbuddy"
        riskVersion={policyData?.riskVersion ?? null}
        submitting={consentSubmitting}
        errorNotice={riskError}
        onCancel={() => {
          if (!consentSubmitting) {
            setRiskOpenScope(null);
            setRiskErrorState(null);
          }
        }}
        onConfirm={() => void confirmRisk()}
      />
    </ModelsSection>
  );
}
