import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useRef, useState } from "react";

import { classNames } from "../../shared/design-system/classNames";
import {
  EXPERIMENTAL_SUBSCRIPTIONS_QUERY_KEY,
  experimentalSubscriptionsQueryOptions,
} from "../../shared/features/experimental-subscriptions";
import { useFeatures } from "../../shared/features/provider";
import { Button } from "../../shared/ui/Button";
import { usePersistentVisibility } from "../../shared/ui/PersistentSurface";
import { InlineNotice, Spinner, Switch } from "../../shared/ui/primitives";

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
    tone: "error" | "warning";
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
    !active || policyQuery.isPending || unavailable || saving;

  const handleToggle = async (nextVisible: boolean) => {
    if (switchDisabled || lock.current) return;
    lock.current = true;
    setSaving(true);
    setFeedback(null);
    try {
      const updated =
        await ports.experimentalSubscriptions.setVisible(nextVisible);
      queryClient.setQueryData(EXPERIMENTAL_SUBSCRIPTIONS_QUERY_KEY, updated);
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
          message: "未能更新实验性订阅开关，请重试；未确认前保持当前状态。",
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
            默认关闭。开启后才会在模型页展示非官方兼容的订阅入口；具体账号与目标仍需逐项完成风险确认后才可执行。关闭后不影响已有绑定的退出与恢复。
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
            暂时无法读取实验性订阅策略，已默认隐藏正向入口（浏览器预览不支持此设置）。已有绑定的退出与恢复不受影响。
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
    </section>
  );
}

export default ExperimentalSubscriptionSettings;
