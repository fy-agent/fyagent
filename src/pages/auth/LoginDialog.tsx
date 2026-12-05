import { useEffect, useRef, useState } from "react";

import type {
  ManagedAuthAccountSummary,
  ManagedAuthConnectionSummary,
  ManagedAuthConsumer,
  ManagedAuthLoginMethod,
  ManagedAuthProvider,
  ManagedAuthProviderSummary,
} from "../../shared/features/managed-auth";
import { useFeatures, useOpenExternal } from "../../shared/features/provider";
import { Button, PressableButton } from "../../shared/ui/Button";
import { Dialog } from "../../shared/ui/Dialog";
import type { DialogOriginRef } from "../../shared/ui/dialogOrigin";
import { InlineNotice, Spinner } from "../../shared/ui/primitives";
import { ProviderMark, StatusBadge } from "./common";
import {
  loginStagePresentation,
  managedAuthConsumerLabel,
  managedAuthProviderLabel,
  managedAuthReasonCopy,
} from "./presentation";
import type { ManagedAuthLoginController } from "./useManagedAuthLoginSession";

const providerDescriptions: Record<ManagedAuthProvider, string> = {
  openai: "用于 Codex、FyAgent Local Proxy 或 OpenCode Desktop",
  xai: "xAI 设备码账号；与 Grok 官方 CLI 登录、API Key 配置分别管理",
  github_copilot: "用于支持 GitHub Copilot 的 Provider",
};

function preferredMethod(
  provider: ManagedAuthProvider,
  summary: ManagedAuthProviderSummary | undefined,
): ManagedAuthLoginMethod {
  return provider === "openai" &&
    summary?.loginMethods.includes("browser_loopback")
    ? "browser_loopback"
    : "device_code";
}

export type LoginAutoApplyState =
  | { status: "idle" }
  | { status: "applying" }
  | { status: "applied"; pendingRestart?: boolean }
  | { status: "partial"; message: string }
  | { status: "failed"; message: string };

function consumerSupportsImmediateApply(
  consumer: ManagedAuthConsumer | null,
  provider: ManagedAuthProvider | null,
  connections: readonly ManagedAuthConnectionSummary[],
): boolean {
  if (!consumer || !provider) return false;
  if (consumer === "fyagent_proxy" || consumer === "grokbuild") return false;
  const match = connections.find(
    (item) =>
      item.consumer === consumer &&
      (item.provider === null || item.provider === provider),
  );
  if (
    match &&
    (match.reasonCodes.includes("native_projection_unavailable") ||
      match.reasonCodes.includes("connection_unavailable"))
  ) {
    return false;
  }
  return true;
}

interface LoginDialogProps {
  originRef?: DialogOriginRef;
  open: boolean;
  providers: ManagedAuthProviderSummary[];
  connections?: readonly ManagedAuthConnectionSummary[];
  initialConsumer: ManagedAuthConsumer | null;
  reauthenticateAccount: ManagedAuthAccountSummary | null;
  controller: ManagedAuthLoginController;
  autoApplyState?: LoginAutoApplyState;
  onWillStartLogin?: (options: {
    provider: ManagedAuthProvider;
    consumer: ManagedAuthConsumer | null;
    autoApply: boolean;
  }) => void;
  onWillRetryLogin?: () => void;
  onOpenChange: (open: boolean) => void;
  onFinished: () => void;
}

export function LoginDialog(props: LoginDialogProps) {
  const key = `${props.reauthenticateAccount?.accountId ?? "new"}:${props.initialConsumer ?? "none"}`;
  return <LoginDialogContent key={key} {...props} />;
}

function LoginDialogContent({
  originRef,
  open,
  providers,
  connections = [],
  initialConsumer,
  reauthenticateAccount,
  controller,
  autoApplyState = { status: "idle" },
  onWillStartLogin,
  onWillRetryLogin,
  onOpenChange,
  onFinished,
}: LoginDialogProps) {
  const { notify } = useFeatures();
  const { openExternal, openingUrl } = useOpenExternal();
  const initialProvider =
    reauthenticateAccount?.provider ??
    providers.find(
      (item) =>
        item.available &&
        (initialConsumer === null || item.consumers.includes(initialConsumer)),
    )?.provider ??
    null;
  const initialProviderSummary = providers.find(
    (item) => item.provider === initialProvider,
  );
  const defaultConsumer = reauthenticateAccount
    ? null
    : (initialConsumer ??
      initialProviderSummary?.consumers.find((candidate) =>
        consumerSupportsImmediateApply(candidate, initialProvider, connections),
      ) ??
      initialProviderSummary?.consumers[0] ??
      null);
  const [step, setStep] = useState<1 | 2 | 3>(
    reauthenticateAccount || initialConsumer ? 2 : 1,
  );
  const [provider, setProvider] = useState<ManagedAuthProvider | null>(
    initialProvider,
  );
  const [consumer, setConsumer] = useState<ManagedAuthConsumer | null>(
    defaultConsumer,
  );
  const [saveOnly, setSaveOnly] = useState(
    reauthenticateAccount ? false : defaultConsumer === null,
  );
  const [autoApplyOnComplete, setAutoApplyOnComplete] = useState(true);
  const [method, setMethod] = useState<ManagedAuthLoginMethod>(() =>
    initialProvider
      ? preferredMethod(initialProvider, initialProviderSummary)
      : "device_code",
  );
  const [copied, setCopied] = useState(false);
  const wasOpen = useRef(open);
  const finishRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (!open || !controller.snapshot?.terminal) return;
    const frame = window.requestAnimationFrame(() =>
      finishRef.current?.focus(),
    );
    return () => window.cancelAnimationFrame(frame);
  }, [open, controller.snapshot?.terminal]);

  useEffect(() => {
    const justOpened = open && !wasOpen.current;
    wasOpen.current = open;
    if (!justOpened || controller.snapshot) return;
    setStep(reauthenticateAccount || initialConsumer ? 2 : 1);
    setCopied(false);
  }, [controller.snapshot, initialConsumer, open, reauthenticateAccount]);

  useEffect(() => {
    if (!copied) return;
    const timer = window.setTimeout(() => setCopied(false), 1_600);
    return () => window.clearTimeout(timer);
  }, [copied]);

  const selectedProvider = providers.find((item) => item.provider === provider);
  const availableConsumers = selectedProvider?.consumers ?? [];
  const purpose = reauthenticateAccount
    ? "reauthenticate"
    : saveOnly
      ? "save_only"
      : "connect_consumer";
  const canContinueFromUse =
    provider !== null &&
    selectedProvider?.available === true &&
    selectedProvider.loginMethods.includes(method) &&
    (purpose !== "connect_consumer" ||
      (consumer !== null && availableConsumers.includes(consumer)));

  const supportsImmediateApply =
    !reauthenticateAccount &&
    !saveOnly &&
    consumerSupportsImmediateApply(consumer, provider, connections);

  const selectProvider = (next: ManagedAuthProvider) => {
    const summary = providers.find((item) => item.provider === next);
    setProvider(next);
    setMethod(preferredMethod(next, summary));
    if (reauthenticateAccount) return;
    const consumers = summary?.consumers ?? [];
    if (consumers.length === 0) {
      setConsumer(null);
      setSaveOnly(true);
    } else if (consumer === null || !consumers.includes(consumer)) {
      setConsumer(
        consumers.find((candidate) =>
          consumerSupportsImmediateApply(candidate, next, connections),
        ) ?? consumers[0],
      );
      setSaveOnly(false);
    }
  };

  const startLogin = async () => {
    if (!provider || !canContinueFromUse) return;
    const selectedConsumer = purpose === "connect_consumer" ? consumer : null;
    onWillStartLogin?.({
      provider,
      consumer: selectedConsumer,
      autoApply: supportsImmediateApply && autoApplyOnComplete,
    });
    await controller.start({
      provider,
      purpose,
      consumer: selectedConsumer,
      method,
      accountId: reauthenticateAccount?.accountId ?? null,
    });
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
    controller.reset();
  };

  const session = controller.snapshot;
  const sessionPresentation = session
    ? loginStagePresentation(session.stage)
    : null;

  const actions = (() => {
    if (session) {
      if (session.terminal) {
        return (
          <>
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
              disabled={autoApplyState.status === "applying"}
              onClick={finish}
            >
              {autoApplyState.status === "applying" ? "正在应用…" : "完成"}
            </Button>
          </>
        );
      }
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
    if (step === 1) {
      return (
        <>
          <Button onClick={() => onOpenChange(false)}>取消</Button>
          <Button
            className="fy-control-button-primary"
            disabled={provider === null}
            onClick={() => setStep(2)}
          >
            下一步
          </Button>
        </>
      );
    }
    if (step === 2) {
      return (
        <>
          {!reauthenticateAccount ? (
            <Button onClick={() => setStep(1)}>上一步</Button>
          ) : (
            <Button onClick={() => onOpenChange(false)}>取消</Button>
          )}
          <Button
            className="fy-control-button-primary"
            disabled={!canContinueFromUse}
            onClick={() => setStep(3)}
          >
            下一步
          </Button>
        </>
      );
    }
    return (
      <>
        <Button onClick={() => setStep(2)}>上一步</Button>
        <Button
          className="fy-control-button-primary"
          disabled={controller.submitting}
          onClick={() => void startLogin()}
        >
          {controller.submitting ? "正在启动…" : "继续"}
        </Button>
      </>
    );
  })();

  return (
    <Dialog
      originRef={originRef}
      presentationKey={session ? `session:${session.stage}` : `step:${step}`}
      exitContent={session ? "clear" : "fade"}
      open={open}
      initialFocusRef={session?.terminal ? finishRef : undefined}
      onOpenChange={onOpenChange}
      title={
        reauthenticateAccount
          ? `重新登录 ${reauthenticateAccount.login}`
          : "添加官方账号"
      }
      actions={actions}
      size="comfortable"
    >
      {session && sessionPresentation ? (
        <div className="fy-auth-login-session" data-stage={session.stage}>
          <div className="fy-auth-login-stage-heading">
            {!session.terminal ? (
              <Spinner label={sessionPresentation.title} />
            ) : null}
            <div>
              <h3>{sessionPresentation.title}</h3>
              {sessionPresentation.description ? (
                <p>{sessionPresentation.description}</p>
              ) : null}
            </div>
          </div>
          <div className="fy-auth-login-summary">
            <StatusBadge
              label={managedAuthProviderLabel(session.provider)}
              tone={session.terminal ? "accent" : "neutral"}
            />
            {session.consumer ? (
              <span>
                {autoApplyState.status === "applying"
                  ? `正在将账号应用到 ${managedAuthConsumerLabel(session.consumer)}…`
                  : autoApplyState.status === "applied"
                    ? autoApplyState.pendingRestart
                      ? `已自动应用到 ${managedAuthConsumerLabel(session.consumer)}（重启后生效）`
                      : `已自动应用到 ${managedAuthConsumerLabel(session.consumer)}`
                    : autoApplyState.status === "partial"
                      ? `账号已保存；自动应用仅部分完成，请到软件连接核对 ${managedAuthConsumerLabel(session.consumer)}`
                      : autoApplyState.status === "failed"
                        ? `账号已保存；未能自动应用到 ${managedAuthConsumerLabel(session.consumer)}`
                        : supportsImmediateApply &&
                            autoApplyOnComplete &&
                            !session.terminal
                          ? `授权完成后将立即应用到 ${managedAuthConsumerLabel(session.consumer)}`
                          : `保存用于 ${managedAuthConsumerLabel(session.consumer)} 的账号；连接前仍需确认文件更改`}
              </span>
            ) : (
              <span>仅保存账号</span>
            )}
          </div>
          {autoApplyState.status === "partial" ||
          autoApplyState.status === "failed" ? (
            <InlineNotice tone="warning">{autoApplyState.message}</InlineNotice>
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
              tone={session.stage === "completed" ? "info" : "warning"}
            >
              {managedAuthReasonCopy(session.reasonCode)}
            </InlineNotice>
          ) : null}
        </div>
      ) : step === 1 ? (
        <div
          className="fy-auth-login-options"
          role="group"
          aria-label="账号类型"
        >
          {providers.map((item) => (
            <PressableButton
              key={item.provider}
              type="button"
              aria-pressed={provider === item.provider}
              disabled={!item.available}
              onClick={() => selectProvider(item.provider)}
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
      ) : step === 2 && provider ? (
        <div className="fy-auth-login-use">
          <div className="fy-auth-login-provider-summary">
            <ProviderMark provider={provider} />
            <div>
              <strong>{managedAuthProviderLabel(provider)}</strong>
              <span>{providerDescriptions[provider]}</span>
              {provider === "xai" ? (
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
          {reauthenticateAccount ? (
            <InlineNotice>
              将更新此账号的登录凭据。使用独立登录的其他软件不受影响。
            </InlineNotice>
          ) : (
            <fieldset>
              <legend>这次登录用于</legend>
              <label>
                <input
                  type="radio"
                  name="managed-auth-purpose"
                  checked={saveOnly}
                  onChange={() => {
                    setSaveOnly(true);
                    setConsumer(null);
                  }}
                />
                仅保存账号
              </label>
              {availableConsumers.map((candidate) => (
                <label key={candidate}>
                  <input
                    type="radio"
                    name="managed-auth-purpose"
                    checked={!saveOnly && consumer === candidate}
                    onChange={() => {
                      setSaveOnly(false);
                      setConsumer(candidate);
                    }}
                  />
                  连接 {managedAuthConsumerLabel(candidate)}
                </label>
              ))}
              {supportsImmediateApply ? (
                <label className="fy-auth-auto-apply-checkbox">
                  <input
                    type="checkbox"
                    checked={autoApplyOnComplete}
                    onChange={(event) =>
                      setAutoApplyOnComplete(event.currentTarget.checked)
                    }
                  />
                  授权完成后立即应用到所选软件
                </label>
              ) : null}
            </fieldset>
          )}
          {provider === "openai" &&
          selectedProvider?.loginMethods.length === 2 ? (
            <fieldset>
              <legend>登录方式</legend>
              <label>
                <input
                  type="radio"
                  name="managed-auth-method"
                  checked={method === "browser_loopback"}
                  onChange={() => setMethod("browser_loopback")}
                />
                浏览器登录（推荐）
              </label>
              <label>
                <input
                  type="radio"
                  name="managed-auth-method"
                  checked={method === "device_code"}
                  onChange={() => setMethod("device_code")}
                />
                设备码登录
              </label>
            </fieldset>
          ) : null}
        </div>
      ) : provider ? (
        <div className="fy-auth-login-confirmation">
          <ProviderMark provider={provider} size="detail" />
          <div>
            <h3>即将打开 {managedAuthProviderLabel(provider)} 官方登录页</h3>
            <p>
              域名：
              {provider === "openai"
                ? "auth.openai.com / chatgpt.com"
                : provider === "xai"
                  ? "auth.x.ai"
                  : "github.com"}
            </p>
            <p>
              {method === "browser_loopback"
                ? "完成后浏览器会返回此设备。"
                : "浏览器会要求确认由 FyAgent 生成的设备码。"}
            </p>
          </div>
        </div>
      ) : null}
      {controller.error ? (
        <InlineNotice tone="warning">{controller.error}</InlineNotice>
      ) : null}
    </Dialog>
  );
}
