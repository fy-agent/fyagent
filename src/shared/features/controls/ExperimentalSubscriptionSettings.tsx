import { skipToken, useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useRef, useState, type ReactNode } from "react";

import { classNames } from "../../design-system/classNames";
import {
  EXPERIMENTAL_SUBSCRIPTIONS_QUERY_KEY,
  EXPERIMENTAL_SUBSCRIPTION_TARGETS,
  EXPERIMENTAL_TARGET_LABELS,
  isExperimentalSubscriptionTarget,
  type ExperimentalSubscriptionTarget,
  experimentalSubscriptionsQueryOptions,
} from "../experimental-subscriptions";
import { useFeatures } from "../provider";
import { featureKeys } from "../queries";
import {
  ExperimentalSubscriptionBindings,
  bindingKeys,
} from "./ExperimentalSubscriptionBindings";
import { Dialog } from "../../ui/Dialog";
import { Button } from "../../ui/Button";
import { usePersistentVisibility } from "../../ui/PersistentSurface";
import { InlineNotice, Spinner, Switch } from "../../ui/primitives";

export interface ExperimentalSubscriptionSettingsProps {
  active?: boolean;
  className?: string;
}

export function ExperimentalSubscriptionSettings({
  active = true,
  className,
}: ExperimentalSubscriptionSettingsProps) {
  const { ports } = useFeatures();
  const queryClient = useQueryClient();
  const surfaceVisible = usePersistentVisibility();
  const policyQuery = useQuery(
    experimentalSubscriptionsQueryOptions(
      ports.experimentalSubscriptions,
      active && surfaceVisible,
    ),
  );
  const [saving, setSaving] = useState(false);
  const [feedback, setFeedback] = useState<{
    tone: "error" | "warning" | "info";
    message: string;
  } | null>(null);
  const lock = useRef(false);
  const mounted = useRef(true);

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  const visible = policyQuery.isSuccess ? policyQuery.data.visible : false;
  const unavailable = policyQuery.isError;
  const switchDisabled =
    !active ||
    !surfaceVisible ||
    policyQuery.isPending ||
    unavailable ||
    saving;

  const handleToggle = async (nextVisible: boolean) => {
    if (switchDisabled || lock.current) return;
    lock.current = true;
    setSaving(true);
    setFeedback(null);
    try {
      const updated =
        await ports.experimentalSubscriptions.setVisible(nextVisible);
      // A policy read started before the toggle must not undo its result.
      void queryClient.cancelQueries({
        queryKey: EXPERIMENTAL_SUBSCRIPTIONS_QUERY_KEY,
        exact: true,
      });
      queryClient.setQueryData(EXPERIMENTAL_SUBSCRIPTIONS_QUERY_KEY, updated);
      // Closing revokes consent. Only an open management view needs a new list.
      void queryClient.cancelQueries({
        queryKey: bindingKeys.list,
        exact: true,
      });
      void queryClient.invalidateQueries({
        queryKey: bindingKeys.list,
        exact: true,
      });
      if (mounted.current && updated.visible !== nextVisible) {
        setFeedback({
          tone: "warning",
          message:
            "当前策略不允许开启实验性订阅入口，已保持隐藏。正式官方登录与 API Key 不受影响。",
        });
      }
    } catch {
      if (mounted.current) {
        setFeedback({
          tone: "error",
          message: "未能更新实验性订阅开关，请重新打开设置核对后再试。",
        });
      }
    } finally {
      lock.current = false;
      if (mounted.current) setSaving(false);
    }
  };

  return (
    <section
      className={classNames("fy-models-section", className)}
      aria-label="实验性订阅设置"
    >
      <div className="fy-models-config-heading">
        <div>
          <h3 className="fy-models-section-title">显示实验性订阅</h3>
          <p className="fy-models-muted">
            默认关闭。开启后可在模型页了解非官方接入的风险。关闭会停止所有实验性订阅的本机转发，已有确认随即失效。重新开启后需重新确认风险。各软件仍需单独退出订阅才能恢复原配置。
          </p>
        </div>
        <Switch
          checked={visible}
          disabled={switchDisabled}
          label="显示实验性订阅"
          onCheckedChange={(checked) => void handleToggle(checked)}
        />
      </div>

      {policyQuery.isPending ? (
        <Spinner label="正在读取实验性订阅设置" />
      ) : null}

      {saving ? (
        <p className="fy-models-muted" role="status">
          正在保存设置…
        </p>
      ) : null}

      {unavailable ? (
        <InlineNotice tone="warning">
          <p>
            暂时无法读取设置，已默认隐藏新增订阅的入口。已有订阅仍可在桌面客户端退出和恢复。
          </p>
          <Button
            disabled={policyQuery.isFetching}
            onClick={() => void policyQuery.refetch()}
          >
            {policyQuery.isFetching ? "正在读取…" : "重新读取"}
          </Button>
        </InlineNotice>
      ) : null}

      {feedback ? (
        <InlineNotice tone={feedback.tone}>{feedback.message}</InlineNotice>
      ) : null}
      <ExperimentalSubscriptionBindings
        disabled={!active || !surfaceVisible}
        renderExit={(target, disabled) => (
          <ExperimentalSubscriptionExit
            target={target}
            disabled={disabled}
            onNotice={target ? setFeedback : undefined}
          />
        )}
      />
    </section>
  );
}

export default ExperimentalSubscriptionSettings;

const exitKey = bindingKeys.session;

// A panel behind the settings dialog must discard consent and model results
// for the affected target without starting any new reads.
export function useExperimentalExitRevision(
  target: ExperimentalSubscriptionTarget,
) {
  return (
    useQuery<number>({ queryKey: exitKey(target), queryFn: skipToken }).data ??
    0
  );
}

function affectedQueries(target: ExperimentalSubscriptionTarget) {
  if (target === "workbuddy")
    return [
      featureKeys.workbuddyStatus,
      featureKeys.workbuddyModelIds,
      featureKeys.workbuddySubscriptionSource,
    ];
  if (target === "opencode") return [featureKeys.openCodeModelSnapshot];
  return [
    featureKeys.providerSummary(target),
    featureKeys.providerProxyRestorePreview(target),
  ];
}

type ExitNotice = { tone: "warning" | "info"; message: string } | null;

export function ExperimentalSubscriptionExit({
  target,
  disabled,
  onBeginWrite,
  onEndWrite,
  onUnconfirmed,
  onNotice,
  children,
}: {
  target?: ExperimentalSubscriptionTarget;
  disabled: boolean;
  onBeginWrite?: () => boolean;
  onEndWrite?: () => void;
  onUnconfirmed?: () => void;
  onNotice?: (notice: ExitNotice) => void;
  children?: ReactNode;
}) {
  const { ports, notify } = useFeatures();
  const queries = useQueryClient();
  const surfaceVisible = usePersistentVisibility();
  const origin = useRef<HTMLButtonElement>(null);
  const cancel = useRef<HTMLButtonElement>(null);
  const lock = useRef(false);
  const [choice, setChoice] = useState<ExperimentalSubscriptionTarget>();
  const [pending, setPending] = useState<ExperimentalSubscriptionTarget>();
  const [busy, setBusy] = useState(false);
  const [notice, setLocalNotice] = useState<ExitNotice>(null);
  // A binding can disappear as soon as the list is refreshed after disconnect.
  const setNotice = onNotice ?? setLocalNotice;
  const current = target ?? choice;
  const label = current && EXPERIMENTAL_TARGET_LABELS[current];
  const blocked = disabled || !surfaceVisible || busy;

  const disconnect = async () => {
    if (!pending || pending !== current || blocked || lock.current) return;
    if (onBeginWrite && !onBeginWrite()) {
      setPending(undefined);
      setNotice({
        tone: "warning",
        message: `${label} 还有配置待确认。请先核对后再重试。`,
      });
      return;
    }
    lock.current = true;
    setBusy(true);
    setNotice(null);
    let mayHaveChanged = true;
    let restored = false;
    try {
      const result = await ports.experimentalSubscriptions.disconnect(pending);
      mayHaveChanged = result.disconnected;
      if (!result.disconnected) {
        setNotice({
          tone: "warning",
          message: `未识别到 ${label} 的实验性订阅，本次未更改任何配置。`,
        });
      } else if (!result.restored) {
        setNotice({
          tone: "warning",
          message: `已停止 ${label} 的实验性订阅转发，原配置未恢复。请保留当前修改，在模型管理中核对配置。`,
        });
        onUnconfirmed?.();
      } else {
        restored = true;
        const message = `已退出 ${label} 实验性订阅并恢复原配置。请重新打开 ${label}。`;
        // The model page can remove its restore controls on the next preview.
        if (target) notify({ tone: "success", title: message });
        else setNotice({ tone: "info", message });
      }
    } catch {
      setNotice({
        tone: "warning",
        message: `无法确认 ${label} 的退出结果。请保留当前配置，在模型管理中核对后再决定是否重试。`,
      });
      onUnconfirmed?.();
    } finally {
      void queries.invalidateQueries({
        queryKey: bindingKeys.list,
        exact: true,
      });
      if (mayHaveChanged) {
        queries.setQueryData<number>(
          exitKey(pending),
          (previous = 0) => previous + 1,
        );
        for (const queryKey of [
          featureKeys.managedAuthOverview,
          ...affectedQueries(pending),
        ]) {
          void queries.cancelQueries({ queryKey, exact: true });
          void queries.invalidateQueries({
            queryKey,
            exact: true,
            refetchType: restored ? "active" : "none",
          });
        }
      }
      lock.current = false;
      setPending(undefined);
      setBusy(false);
      onEndWrite?.();
    }
  };

  return (
    <>
      {!target && (
        <label className="fy-control-field">
          <span>要退出的软件</span>
          <select
            className="fy-control-select"
            aria-label="要退出的软件"
            disabled={blocked || Boolean(pending)}
            value={choice ?? ""}
            onChange={(event) => {
              const value = event.currentTarget.value;
              setChoice(
                isExperimentalSubscriptionTarget(value) ? value : undefined,
              );
              setNotice(null);
            }}
          >
            <option value="">请选择软件</option>
            {EXPERIMENTAL_SUBSCRIPTION_TARGETS.map((id) => (
              <option key={id} value={id}>
                {EXPERIMENTAL_TARGET_LABELS[id]}
              </option>
            ))}
          </select>
        </label>
      )}
      <Button
        ref={origin}
        aria-haspopup="dialog"
        disabled={blocked || !current}
        onClick={() => setPending(current)}
      >
        {target ? `退出 ${label} 实验性订阅` : "退出并恢复原配置"}
      </Button>
      {notice && (
        <InlineNotice tone={notice.tone}>{notice.message}</InlineNotice>
      )}
      <Dialog
        open={Boolean(pending) && pending === current}
        originRef={origin}
        initialFocusRef={cancel}
        title={`退出 ${label} 实验性订阅`}
        dismissible={!busy}
        onOpenChange={(open) => {
          if (!open && !lock.current) setPending(undefined);
        }}
        actions={
          <>
            <Button
              ref={cancel}
              disabled={busy}
              onClick={() => setPending(undefined)}
            >
              取消
            </Button>
            <Button disabled={blocked} onClick={() => void disconnect()}>
              {busy ? "正在退出…" : "确认退出并恢复"}
            </Button>
          </>
        }
      >
        <p>
          仅停止 {label}{" "}
          的实验性订阅转发，并尝试恢复接入前的配置。保留后来添加的普通模型，不影响其他软件。
        </p>
        {children}
        <p>退出仅解除本机转发与配置，不等于在服务商侧撤销账号授权。</p>
      </Dialog>
    </>
  );
}
