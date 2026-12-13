import { useEffect, useMemo, useRef, useState } from "react";

import type {
  ManagedAuthAccountSummary,
  ManagedAuthConnectionSummary,
  ManagedAuthConsumer,
  ManagedAuthLoginPurpose,
  ManagedAuthProvider,
  ManagedAuthProviderSummary,
} from "../../shared/features/managed-auth";
import { useFeatures, useOpenExternal } from "../../shared/features/provider";
import { Button, PressableButton } from "../../shared/ui/Button";
import { Checkbox } from "../../shared/ui/Checkbox";
import { Dialog } from "../../shared/ui/Dialog";
import type { DialogOriginRef } from "../../shared/ui/dialogOrigin";
import { InlineNotice, Spinner } from "../../shared/ui/primitives";
import { ProviderMark, ReasonList, StatusBadge } from "./common";
import {
  applyProvidersForGeneration,
  chooseSaveOnlyFromUnsupported,
  consumerSupportsConnectionHandoff,
  createLoginDraft,
  resetLoginDraft,
  resolveSafeDraftPhase,
  selectDraftConsumer,
  selectDraftMethod,
  setDraftConfirmConnection,
  setDraftPhase,
  switchDraftProvider,
  type LoginDraftEntry,
} from "./loginDraft";
import {
  loginSessionHeading,
  loginSessionTargetCopy,
  managedAuthCommandErrorCopy,
  managedAuthConsumerLabel,
  managedAuthProviderLabel,
  managedAuthReasonCopy,
  type LoginOverviewVerificationState,
} from "./presentation";
import type { ManagedAuthLoginController } from "./useManagedAuthLoginSession";

export type { LoginOverviewVerificationState };

const providerDescriptions: Record<ManagedAuthProvider, string> = {
  openai: "用于 Codex、FyAgent Local Proxy 或 OpenCode Desktop",
  xai: "xAI 设备码账号；与 Grok 官方 CLI 登录、API Key 配置分别管理",
  github_copilot: "用于支持 GitHub Copilot 的 Provider",
};

interface LoginDialogProps {
  originRef?: DialogOriginRef;
  open: boolean;
  providers: ManagedAuthProviderSummary[];
  providersLoading?: boolean;
  providersError?: string | null;
  onRetryProviders?: (
    draftGeneration: number,
  ) => void | Promise<ManagedAuthProviderSummary[] | void | unknown>;
  onDraftGenerationChange?: (draftGeneration: number) => void;
  connections?: readonly ManagedAuthConnectionSummary[];
  initialConsumer: ManagedAuthConsumer | null;
  initialProvider?: ManagedAuthProvider | null;
  reauthenticateAccount: ManagedAuthAccountSummary | null;
  controller: ManagedAuthLoginController;
  verificationState?: LoginOverviewVerificationState;
  onRetryVerification?: () => void | Promise<unknown>;
  onWillStartLogin?: (options: {
    provider: ManagedAuthProvider;
    purpose: ManagedAuthLoginPurpose;
    consumer: ManagedAuthConsumer | null;
    expectedAccountId: string | null;
    confirmConnectionOnComplete: boolean;
    draftGeneration: number;
  }) => void;
  onWillRetryLogin?: () => void;
  onOpenChange: (open: boolean) => void;
  onFinished: () => void;
}

export function LoginDialog({
  originRef,
  open,
  providers,
  providersLoading = false,
  providersError = null,
  onRetryProviders,
  onDraftGenerationChange,
  connections = [],
  initialConsumer,
  initialProvider = null,
  reauthenticateAccount,
  controller,
  verificationState = { status: "idle" },
  onRetryVerification,
  onWillStartLogin,
  onWillRetryLogin,
  onOpenChange,
  onFinished,
}: LoginDialogProps) {
  const { notify } = useFeatures();
  const { openExternal, openingUrl } = useOpenExternal();

  const entry: LoginDraftEntry = useMemo(
    () => ({
      initialConsumer,
      initialProvider,
      reauthenticateAccount,
    }),
    [initialConsumer, initialProvider, reauthenticateAccount],
  );
  const entryKey = `${reauthenticateAccount?.accountId ?? "new"}:${initialConsumer ?? "none"}:${initialProvider ?? "auto"}`;
  const incomingContext = useMemo(
    () => ({
      providers,
      connections,
      providersLoading,
      providersError,
    }),
    [providers, connections, providersLoading, providersError],
  );

  const [draft, setDraft] = useState(() =>
    createLoginDraft(entry, incomingContext, 1),
  );
  const [effectiveProviders, setEffectiveProviders] = useState(providers);
  const [propSyncGeneration, setPropSyncGeneration] = useState(
    draft.draftGeneration,
  );
  const [prevOpen, setPrevOpen] = useState(open);
  const [prevEntryKey, setPrevEntryKey] = useState(entryKey);
  const [prevProvidersInput, setPrevProvidersInput] = useState({
    providers,
    providersLoading,
    providersError,
  });
  const [reauthChoice, setReauthChoice] = useState<ManagedAuthConsumer | null>(
    null,
  );
  const [copied, setCopied] = useState(false);
  const [retryingGeneration, setRetryingGeneration] = useState<number | null>(
    null,
  );
  const [retryProvidersError, setRetryProvidersError] = useState<string | null>(
    null,
  );
  const draftGenerationRef = useRef(draft.draftGeneration);
  const finishRef = useRef<HTMLButtonElement>(null);
  const retryVerificationRef = useRef<HTMLButtonElement>(null);
  const prevOpenEffectRef = useRef(open);

  // Reset draft synchronously before paint on open/close/entry-change when no
  // backend session exists so reopened dialogs never flash stale choices or
  // retain a stuck retry-pending flag from an older generation. Reconcile
  // incoming capabilities after Page has discarded stale retry responses.
  if (prevOpen !== open || (open && prevEntryKey !== entryKey)) {
    setPrevOpen(open);
    setPrevEntryKey(entryKey);
    setPrevProvidersInput({ providers, providersLoading, providersError });
    if (!controller.snapshot) {
      const nextDraft = resetLoginDraft(draft, entry, incomingContext);
      setDraft(nextDraft);
      setEffectiveProviders(providers);
      setPropSyncGeneration(nextDraft.draftGeneration);
      setReauthChoice(null);
      setCopied(false);
      setRetryingGeneration(null);
      setRetryProvidersError(null);
    }
  } else if (
    open &&
    !controller.snapshot &&
    (prevProvidersInput.providers !== providers ||
      prevProvidersInput.providersLoading !== providersLoading ||
      prevProvidersInput.providersError !== providersError)
  ) {
    setPrevProvidersInput({ providers, providersLoading, providersError });
    if (propSyncGeneration === draft.draftGeneration) {
      setEffectiveProviders(providers);
      setDraft(
        applyProvidersForGeneration(
          draft,
          propSyncGeneration,
          entry,
          incomingContext,
        ),
      );
    }
  }

  useEffect(() => {
    draftGenerationRef.current = draft.draftGeneration;
    onDraftGenerationChange?.(draft.draftGeneration);
  }, [draft.draftGeneration, onDraftGenerationChange]);

  // Invalidate draft errors when closing without a backend session.
  // Active-session reopen reads are owned solely by Page.tsx (openLogin /
  // reopenActiveLoginDialog) to prevent duplicate getLoginSession calls.
  const invalidateDraft = controller.invalidateDraft;
  useEffect(() => {
    const wasOpen = prevOpenEffectRef.current;
    prevOpenEffectRef.current = open;
    if (!open && wasOpen && !controller.snapshot) {
      invalidateDraft?.(draftGenerationRef.current);
    }
  }, [open, controller.snapshot, invalidateDraft]);

  const session = controller.snapshot;
  const isCheckingVerification =
    (session?.stage === "completed" || session?.stage === "partial") &&
    verificationState.status === "checking";
  const isPendingVerification =
    (session?.stage === "completed" || session?.stage === "partial") &&
    (verificationState.status === "pending_verification" ||
      verificationState.status === "idle");

  // Restore focus once a terminal stage is ready for user interaction (never
  // focus a disabled button while overview verification is still in flight).
  useEffect(() => {
    if (!open || !session?.terminal || isCheckingVerification) return;
    const frame = window.requestAnimationFrame(() => {
      const target =
        isPendingVerification &&
        retryVerificationRef.current &&
        !retryVerificationRef.current.disabled
          ? retryVerificationRef.current
          : finishRef.current && !finishRef.current.disabled
            ? finishRef.current
            : null;
      target?.focus();
    });
    return () => window.cancelAnimationFrame(frame);
  }, [
    open,
    session?.terminal,
    session?.stage,
    isCheckingVerification,
    isPendingVerification,
  ]);

  useEffect(() => {
    if (!copied) return;
    const timer = window.setTimeout(() => setCopied(false), 1_600);
    return () => window.clearTimeout(timer);
  }, [copied]);

  const retryingProviders = retryingGeneration === draft.draftGeneration;
  const safePhase = resolveSafeDraftPhase(
    draft,
    effectiveProviders,
    providersLoading,
  );
  const selectedProvider = effectiveProviders.find(
    (item) => item.provider === draft.provider,
  );
  const availableConsumers = selectedProvider?.consumers ?? [];
  const purpose: ManagedAuthLoginPurpose = reauthenticateAccount
    ? "reauthenticate"
    : draft.saveOnly
      ? "save_only"
      : "connect_consumer";
  const reauthOptions = reauthenticateAccount?.reauthConsumers ?? [];
  const reauthTarget =
    reauthOptions.length === 1
      ? reauthOptions[0]
      : reauthChoice && reauthOptions.includes(reauthChoice)
        ? reauthChoice
        : null;
  const canContinueFromUse =
    (reauthOptions.length === 0 || reauthTarget !== null) &&
    draft.provider !== null &&
    selectedProvider?.available === true &&
    selectedProvider.loginMethods.includes(draft.method) &&
    (purpose !== "connect_consumer" ||
      (draft.consumer !== null && availableConsumers.includes(draft.consumer)));

  const supportsConnectionHandoff =
    !reauthenticateAccount &&
    !draft.saveOnly &&
    consumerSupportsConnectionHandoff(
      draft.consumer,
      draft.provider,
      connections,
    );

  const handleSelectProvider = (next: ManagedAuthProvider) => {
    const updated = switchDraftProvider(draft, next, effectiveProviders);
    draftGenerationRef.current = updated.draftGeneration;
    onDraftGenerationChange?.(updated.draftGeneration);
    setDraft(updated);
    setPropSyncGeneration(updated.draftGeneration);
    setRetryingGeneration(null);
    setRetryProvidersError(null);
    invalidateDraft?.(updated.draftGeneration);
  };

  const handleRetryProviders = async () => {
    if (!onRetryProviders || retryingProviders) return;
    const capturedGeneration = draft.draftGeneration;
    draftGenerationRef.current = capturedGeneration;
    setRetryingGeneration(capturedGeneration);
    setRetryProvidersError(null);
    try {
      const result = await onRetryProviders(capturedGeneration);
      if (capturedGeneration !== draftGenerationRef.current) return;
      if (Array.isArray(result)) {
        const nextProviders = result as ManagedAuthProviderSummary[];
        setEffectiveProviders(nextProviders);
        setPropSyncGeneration(capturedGeneration);
        setDraft((current) =>
          applyProvidersForGeneration(current, capturedGeneration, entry, {
            ...incomingContext,
            providers: nextProviders,
            providersLoading: false,
            providersError: null,
          }),
        );
      }
    } catch (cause) {
      if (capturedGeneration !== draftGenerationRef.current) return;
      setRetryProvidersError(managedAuthCommandErrorCopy(cause));
    } finally {
      setRetryingGeneration((current) =>
        current === capturedGeneration ? null : current,
      );
    }
  };

  const startLogin = async () => {
    if (!draft.provider || !canContinueFromUse || controller.submitting) return;
    const selectedConsumer =
      purpose === "connect_consumer"
        ? draft.consumer
        : purpose === "reauthenticate"
          ? reauthTarget
          : null;
    const expectedAccountId =
      purpose === "reauthenticate"
        ? (reauthenticateAccount?.accountId ?? null)
        : null;
    const generation = draft.draftGeneration;
    onWillStartLogin?.({
      provider: draft.provider,
      purpose,
      consumer: selectedConsumer,
      expectedAccountId,
      confirmConnectionOnComplete:
        supportsConnectionHandoff && draft.confirmConnectionOnComplete,
      draftGeneration: generation,
    });
    await controller.start(
      {
        provider: draft.provider,
        purpose,
        consumer: selectedConsumer,
        method: draft.method,
        accountId: expectedAccountId,
      },
      { draftGeneration: generation },
    );
  };

  const copyUserCode = async () => {
    const userCode = controller.snapshot?.userCode;
    if (!userCode) return;
    try {
      await navigator.clipboard.writeText(userCode);
      setCopied(true);
    } catch {
      notify({ tone: "error", title: "无法复制设备码" });
    }
  };

  const finish = () => {
    onFinished();
    controller.reset(draft.draftGeneration + 1);
  };

  const sessionHeading = session
    ? loginSessionHeading(session, verificationState)
    : null;
  const sessionTargetCopy = session
    ? loginSessionTargetCopy(session, verificationState)
    : null;
  const sessionBadgeTone = (() => {
    if (!session || !session.terminal) return "neutral" as const;
    if (session.stage === "completed" || session.stage === "partial") {
      if (verificationState.status === "confirmed") return "accent" as const;
      if (verificationState.status === "checking") return "neutral" as const;
      return "warning" as const;
    }
    return "warning" as const;
  })();
  const unavailableProviderReasons = effectiveProviders.flatMap(
    (item) => item.reasonCodes,
  );
  const reauthProviderSummary = reauthenticateAccount
    ? effectiveProviders.find(
        (item) => item.provider === reauthenticateAccount.provider,
      )
    : undefined;

  const actions = (() => {
    if (session) {
      if (session.terminal) {
        return (
          <>
            {isPendingVerification && onRetryVerification ? (
              <Button
                ref={retryVerificationRef}
                disabled={controller.submitting}
                onClick={() => void onRetryVerification()}
              >
                重新核验
              </Button>
            ) : null}
            {session.canRetry ? (
              <Button
                disabled={controller.submitting}
                onClick={() => {
                  onWillRetryLogin?.();
                  void controller.retry();
                }}
              >
                重新登录
              </Button>
            ) : null}
            <Button
              className="fy-control-button-primary"
              ref={finishRef}
              disabled={isCheckingVerification}
              onClick={finish}
            >
              {isCheckingVerification ? "正在核验…" : "完成"}
            </Button>
          </>
        );
      }
      if (session.review) {
        const review = session.review;
        return (
          <>
            <Button
              disabled={controller.submitting}
              onClick={() => void controller.cancel()}
            >
              取消登录
            </Button>
            {review.matchesExpected ? (
              <Button
                className="fy-control-button-primary"
                disabled={controller.submitting}
                onClick={() => void controller.confirm(review.confirmationId)}
              >
                {review.replacesExisting
                  ? "确认更新登录"
                  : review.verifiedMember
                    ? "确认保存账号"
                    : "单独保存新账号"}
              </Button>
            ) : null}
          </>
        );
      }
      if (!session.canCancel)
        return <Button onClick={() => onOpenChange(false)}>后台继续</Button>;
      return (
        <>
          {session.canSwitchToDeviceCode ? (
            <Button
              disabled={controller.submitting}
              onClick={() => void controller.switchMethod("device_code")}
            >
              改用设备码
            </Button>
          ) : null}
          <Button
            disabled={controller.submitting}
            onClick={() => void controller.reopen()}
          >
            重新打开官方页面
          </Button>
          <Button onClick={() => onOpenChange(false)}>后台继续</Button>
          {session.canCancel ? (
            <Button
              className="fy-control-button-danger-subtle"
              disabled={controller.submitting}
              onClick={() => void controller.cancel()}
            >
              取消登录
            </Button>
          ) : null}
        </>
      );
    }

    if (safePhase === "loading_providers") {
      return <Button onClick={() => onOpenChange(false)}>取消</Button>;
    }

    if (safePhase === "providers_error") {
      return (
        <>
          <Button onClick={() => onOpenChange(false)}>取消</Button>
          {onRetryProviders ? (
            <Button
              className="fy-control-button-primary"
              disabled={retryingProviders}
              onClick={() => void handleRetryProviders()}
            >
              {retryingProviders ? "正在重试…" : "重试"}
            </Button>
          ) : null}
        </>
      );
    }

    if (safePhase === "reauth_unavailable") {
      return (
        <>
          <Button onClick={() => onOpenChange(false)}>取消</Button>
          {onRetryProviders ? (
            <Button
              disabled={retryingProviders}
              onClick={() => void handleRetryProviders()}
            >
              {retryingProviders ? "正在刷新…" : "刷新状态"}
            </Button>
          ) : null}
        </>
      );
    }

    if (safePhase === "unsupported_consumer") {
      return (
        <>
          <Button onClick={() => onOpenChange(false)}>取消</Button>
          <Button
            className="fy-control-button-primary"
            onClick={() => {
              const updated = chooseSaveOnlyFromUnsupported(
                draft,
                effectiveProviders,
              );
              draftGenerationRef.current = updated.draftGeneration;
              onDraftGenerationChange?.(updated.draftGeneration);
              setDraft(updated);
            }}
          >
            选择服务商，仅保存账号
          </Button>
        </>
      );
    }

    if (safePhase === "select_provider") {
      return (
        <>
          <Button onClick={() => onOpenChange(false)}>取消</Button>
          <Button
            className="fy-control-button-primary"
            disabled={draft.provider === null || !selectedProvider?.available}
            onClick={() =>
              setDraft((current) => setDraftPhase(current, "configure_use"))
            }
          >
            下一步
          </Button>
        </>
      );
    }

    if (safePhase === "configure_use") {
      return (
        <>
          <Button onClick={() => onOpenChange(false)}>取消</Button>
          {!reauthenticateAccount ? (
            <Button
              onClick={() =>
                setDraft((current) => setDraftPhase(current, "select_provider"))
              }
            >
              上一步
            </Button>
          ) : null}
          <Button
            className="fy-control-button-primary"
            disabled={!canContinueFromUse}
            onClick={() =>
              setDraft((current) => setDraftPhase(current, "confirm_launch"))
            }
          >
            下一步
          </Button>
        </>
      );
    }

    return (
      <>
        <Button
          disabled={controller.submitting}
          onClick={() => onOpenChange(false)}
        >
          取消
        </Button>
        <Button
          disabled={controller.submitting}
          onClick={() =>
            setDraft((current) => setDraftPhase(current, "configure_use"))
          }
        >
          上一步
        </Button>
        <Button
          className="fy-control-button-primary"
          disabled={controller.submitting || !canContinueFromUse}
          onClick={() => void startLogin()}
        >
          {controller.submitting ? "正在启动…" : "继续"}
        </Button>
      </>
    );
  })();

  const unsupportedConsumerName = draft.entryConsumer
    ? managedAuthConsumerLabel(draft.entryConsumer)
    : "此软件";

  const initialFocusRef =
    session?.terminal && !isCheckingVerification
      ? isPendingVerification && onRetryVerification
        ? retryVerificationRef
        : finishRef
      : undefined;

  return (
    <Dialog
      originRef={originRef}
      presentationKey={
        session ? `session:${session.stage}` : `phase:${safePhase}`
      }
      exitContent={session ? "clear" : "fade"}
      open={open}
      initialFocusRef={initialFocusRef}
      onOpenChange={onOpenChange}
      title={
        reauthenticateAccount
          ? `重新登录 ${reauthenticateAccount.login}`
          : session?.purpose === "reauthenticate"
            ? "重新登录原账号"
            : "添加官方账号"
      }
      actions={actions}
      size="comfortable"
    >
      {session && sessionHeading ? (
        <div className="fy-auth-login-session" data-stage={session.stage}>
          <div className="fy-auth-login-stage-heading">
            {(!session.terminal && !session.review) ||
            isCheckingVerification ? (
              <Spinner label={sessionHeading.title} />
            ) : null}
            <div>
              <h3>{sessionHeading.title}</h3>
              {sessionHeading.description ? (
                <p>{sessionHeading.description}</p>
              ) : null}
            </div>
          </div>
          <div className="fy-auth-login-summary">
            <StatusBadge
              label={managedAuthProviderLabel(session.provider)}
              tone={sessionBadgeTone}
            />
            {sessionTargetCopy ? <span>{sessionTargetCopy}</span> : null}
          </div>
          {session.review ? (
            <section aria-label="核对登录身份">
              <p>
                登录成员{"\u3000"}
                {session.review.memberLabel} · 成员标识{" "}
                {session.review.memberTag}
              </p>
              {session.provider === "openai" ? (
                <p>
                  工作区标识{"\u3000"}
                  {session.review.workspaceLabel}
                </p>
              ) : (
                <p>
                  账号标识{"\u3000"}
                  {session.review.workspaceLabel}
                </p>
              )}
              <p>
                登录成功并不代表已确认费用归属。请在服务商官网核对工作区和付款账号。
              </p>
              {!session.review.matchesExpected ? (
                <InlineNotice tone="warning">
                  本次登录与原账号不符。请取消后改用原账号登录，或单独添加这个账号。
                </InlineNotice>
              ) : !session.review.verifiedMember ? (
                <InlineNotice tone="warning">
                  无法核实成员身份。继续会单独保存新账号，已有账号保持不变。
                </InlineNotice>
              ) : (
                <InlineNotice tone="info">
                  {session.review.replacesExisting
                    ? "确认后将更新这个账号的登录信息。"
                    : "确认后会在本机保存账号。"}
                  软件连接保持不变。
                </InlineNotice>
              )}
            </section>
          ) : !session.terminal && session.canCancel ? (
            <InlineNotice tone="info">
              授权会在后台继续；收起窗口不会中断本次登录，取消也不保证撤销已在浏览器中完成的授权。
            </InlineNotice>
          ) : null}
          {isPendingVerification ? (
            <InlineNotice tone="warning">
              暂未确认此账号可用，不会自动写入软件配置。请先刷新并核验账号状态。
            </InlineNotice>
          ) : null}
          {session.method === "device_code" && session.userCode ? (
            <section className="fy-auth-device-code" aria-label="设备码登录">
              <p>在 {session.officialHost} 的官方页面输入以下设备码：</p>
              <div>
                <code aria-label={`设备码 ${session.userCode}`}>
                  {session.userCode}
                </code>
                <Button
                  aria-label={copied ? "已复制设备码" : "复制设备码"}
                  onClick={() => void copyUserCode()}
                >
                  {copied ? "已复制" : "复制"}
                </Button>
              </div>
              <p>只使用你刚刚在 FyAgent 中请求的设备码。</p>
              {session.verificationUri ? (
                <Button
                  disabled={openingUrl === session.verificationUri}
                  onClick={() =>
                    void openExternal(session.verificationUri as string, {
                      errorTitle: "无法打开官方验证页",
                    })
                  }
                >
                  打开官方页面
                </Button>
              ) : null}
            </section>
          ) : null}
          {session.reasonCode ? (
            <InlineNotice
              tone={
                session.stage === "completed" &&
                verificationState.status === "confirmed"
                  ? "info"
                  : "warning"
              }
            >
              {managedAuthReasonCopy(session.reasonCode)}
            </InlineNotice>
          ) : null}
        </div>
      ) : safePhase === "loading_providers" ? (
        <div className="fy-auth-dialog-loading" role="status">
          <Spinner label="正在加载服务商" />
          <span>正在加载可用的官方登录服务商…</span>
        </div>
      ) : safePhase === "providers_error" ? (
        <div className="fy-auth-login-use">
          <InlineNotice tone="warning">
            {retryProvidersError ??
              providersError ??
              "当前没有可用的官方登录服务商。请检查桌面环境或刷新状态后重试。"}
          </InlineNotice>
          {unavailableProviderReasons.length > 0 ? (
            <ReasonList reasons={unavailableProviderReasons} />
          ) : null}
        </div>
      ) : safePhase === "reauth_unavailable" && reauthenticateAccount ? (
        <div className="fy-auth-login-use">
          <div className="fy-auth-login-provider-summary">
            <ProviderMark provider={reauthenticateAccount.provider} />
            <div>
              <strong>
                {managedAuthProviderLabel(reauthenticateAccount.provider)}
              </strong>
              <span>{reauthenticateAccount.login}</span>
            </div>
          </div>
          <InlineNotice tone="warning">
            原服务商 {managedAuthProviderLabel(reauthenticateAccount.provider)}{" "}
            当前不可用，暂时无法重新登录此账号。不会自动切换为其他服务商。
          </InlineNotice>
          {reauthProviderSummary &&
          reauthProviderSummary.reasonCodes.length > 0 ? (
            <ReasonList reasons={reauthProviderSummary.reasonCodes} />
          ) : null}
        </div>
      ) : safePhase === "unsupported_consumer" ? (
        <div className="fy-auth-login-use">
          <p>
            <strong>当前目标：{unsupportedConsumerName}</strong>
          </p>
          <p>请在 {unsupportedConsumerName} 应用内完成官方登录。</p>
          <p>你也可以先将其他服务商账号保存在 FyAgent 中，稍后再绑定。</p>
        </div>
      ) : safePhase === "select_provider" ? (
        <div className="fy-auth-login-use">
          <div
            className="fy-auth-login-options"
            role="group"
            aria-label="账号类型"
          >
            {effectiveProviders.map((item) => (
              <PressableButton
                key={item.provider}
                type="button"
                aria-pressed={draft.provider === item.provider}
                disabled={!item.available}
                onClick={() => handleSelectProvider(item.provider)}
              >
                <ProviderMark provider={item.provider} size="detail" />
                <span>
                  <strong>{managedAuthProviderLabel(item.provider)}</strong>
                  <small>{providerDescriptions[item.provider]}</small>
                  {!item.available ? <small>当前不可用</small> : null}
                </span>
              </PressableButton>
            ))}
          </div>
          {draft.incompatibilityNotice ? (
            <InlineNotice tone="info">
              {draft.incompatibilityNotice}
            </InlineNotice>
          ) : null}
        </div>
      ) : safePhase === "configure_use" && draft.provider ? (
        <div className="fy-auth-login-use">
          <div className="fy-auth-login-provider-summary">
            <ProviderMark provider={draft.provider} />
            <div>
              <strong>{managedAuthProviderLabel(draft.provider)}</strong>
              <span>{providerDescriptions[draft.provider]}</span>
              {draft.provider === "xai" ? (
                <span>
                  当前可用于：
                  {availableConsumers
                    .map(managedAuthConsumerLabel)
                    .join("、") || "仅保存账号"}
                  。
                </span>
              ) : null}
            </div>
          </div>
          {draft.incompatibilityNotice ? (
            <InlineNotice tone="info">
              {draft.incompatibilityNotice}
            </InlineNotice>
          ) : null}
          {reauthenticateAccount ? (
            <>
              <InlineNotice>
                将更新此账号的登录凭据。使用独立登录的其他软件不受影响。
              </InlineNotice>
              {reauthOptions.length > 1 ? (
                <fieldset>
                  <legend>选择要重新登录的用途</legend>
                  {reauthOptions.map((consumer) => (
                    <label key={consumer}>
                      <input
                        type="radio"
                        name="reauth-consumer"
                        checked={reauthTarget === consumer}
                        onChange={() => setReauthChoice(consumer)}
                      />
                      {managedAuthConsumerLabel(consumer)}
                    </label>
                  ))}
                </fieldset>
              ) : null}
            </>
          ) : (
            <fieldset>
              <legend>这次登录用于</legend>
              <label>
                <input
                  type="radio"
                  name="managed-auth-purpose"
                  checked={draft.saveOnly}
                  onChange={() =>
                    setDraft((current) => selectDraftConsumer(current, null))
                  }
                />
                仅保存账号
              </label>
              {availableConsumers.map((candidate) => (
                <label key={candidate}>
                  <input
                    type="radio"
                    name="managed-auth-purpose"
                    checked={!draft.saveOnly && draft.consumer === candidate}
                    onChange={() =>
                      setDraft((current) =>
                        selectDraftConsumer(current, candidate),
                      )
                    }
                  />
                  连接 {managedAuthConsumerLabel(candidate)}
                </label>
              ))}
              {supportsConnectionHandoff ? (
                <label className="fy-auth-auto-apply-checkbox">
                  <Checkbox
                    checked={draft.confirmConnectionOnComplete}
                    onCheckedChange={(checked) =>
                      setDraft((current) =>
                        setDraftConfirmConnection(current, checked),
                      )
                    }
                  />
                  <span>授权完成后打开连接确认</span>
                </label>
              ) : null}
            </fieldset>
          )}
          {selectedProvider && selectedProvider.loginMethods.length > 1 ? (
            <fieldset>
              <legend>登录方式</legend>
              {selectedProvider.loginMethods.includes("browser_loopback") ? (
                <label>
                  <input
                    type="radio"
                    name="managed-auth-method"
                    checked={draft.method === "browser_loopback"}
                    onChange={() =>
                      setDraft((current) =>
                        selectDraftMethod(current, "browser_loopback"),
                      )
                    }
                  />
                  浏览器登录（推荐）
                </label>
              ) : null}
              {selectedProvider.loginMethods.includes("device_code") ? (
                <label>
                  <input
                    type="radio"
                    name="managed-auth-method"
                    checked={draft.method === "device_code"}
                    onChange={() =>
                      setDraft((current) =>
                        selectDraftMethod(current, "device_code"),
                      )
                    }
                  />
                  设备码登录
                </label>
              ) : null}
            </fieldset>
          ) : null}
        </div>
      ) : draft.provider ? (
        <div className="fy-auth-login-confirmation">
          <ProviderMark provider={draft.provider} size="detail" />
          <div>
            {reauthTarget ? (
              <p>更新 {managedAuthConsumerLabel(reauthTarget)} 的登录</p>
            ) : null}
            <h3>
              即将打开 {managedAuthProviderLabel(draft.provider)} 官方登录页
            </h3>
            <p>
              域名：
              {draft.provider === "openai"
                ? "auth.openai.com / chatgpt.com"
                : draft.provider === "xai"
                  ? "auth.x.ai"
                  : "github.com"}
            </p>
            <p>
              {draft.method === "browser_loopback"
                ? "完成后浏览器会返回此设备。"
                : "浏览器会要求确认由 FyAgent 生成的设备码。"}
            </p>
          </div>
        </div>
      ) : (
        <div className="fy-auth-login-use">
          <InlineNotice tone="warning">
            暂时无法确定可用的官方登录服务商，请关闭后重试。
          </InlineNotice>
        </div>
      )}
      {controller.error ? (
        <InlineNotice tone="warning">{controller.error}</InlineNotice>
      ) : null}
    </Dialog>
  );
}
