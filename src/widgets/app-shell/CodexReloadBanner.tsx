import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";

import { useFeatures } from "../../shared/features/provider";
import { featureKeys } from "../../shared/features/queries";
import { formatQuitAppHint } from "../../shared/platform/shortcuts";
import { Button } from "../../shared/ui/Button";
import "./codex-reload-banner.css";

export default function CodexReloadBanner() {
  const { ports } = useFeatures();
  const queryClient = useQueryClient();
  const [dismissedAt, setDismissedAt] = useState<number | null>(null);
  const [restarting, setRestarting] = useState(false);
  const [notice, setNotice] = useState<{
    text: string;
    checkedAt: number;
  } | null>(null);

  const statusQuery = useQuery({
    queryKey: featureKeys.codexReloadStatus,
    queryFn: () => ports.providers.getCodexReloadStatus(),
    retry: false,
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
  });

  const status = statusQuery.isError ? null : statusQuery.data;
  const feedback =
    notice?.checkedAt === statusQuery.dataUpdatedAt ? notice.text : null;
  const setFeedback = (text: string | null) =>
    setNotice(
      text === null
        ? null
        : {
            text,
            checkedAt:
              queryClient.getQueryState(featureKeys.codexReloadStatus)
                ?.dataUpdatedAt ?? 0,
          },
    );
  const dismissed = dismissedAt === statusQuery.dataUpdatedAt;
  const hasStale = Boolean(status && (status.daemon || status.others));
  if ((!hasStale && !feedback) || dismissed) return null;

  const handleRestartDaemon = async () => {
    if (restarting) return;
    setRestarting(true);
    setFeedback(null);
    try {
      const outcome = await ports.providers.restartCodexDaemon();
      await Promise.all([
        queryClient.invalidateQueries({
          queryKey: featureKeys.codexReloadStatus,
        }),
        queryClient.invalidateQueries({
          queryKey: featureKeys.providerStack("codex"),
        }),
      ]);
      setFeedback(
        outcome === "restarted"
          ? "已重启 Codex 命令行后台服务，新模型已生效。"
          : "Codex 命令行后台服务当前未运行，无需重启。",
      );
    } catch {
      setFeedback("重启 Codex 服务未成功，可点击重试或重新打开软件。");
    } finally {
      setRestarting(false);
    }
  };

  const quitHint = formatQuitAppHint();
  const message = feedback
    ? feedback
    : status?.daemon && status?.others
      ? `检测到运行中的 Codex 客户端仍在使用旧模型配置：可一键重启命令行服务；Codex 桌面端或插件请完全退出后重开${quitHint}。`
      : status?.daemon
        ? "检测到 Codex 命令行后台服务仍在使用旧模型配置，重启后立即生效。"
        : `检测到运行中的 Codex 桌面端或插件仍在使用旧模型配置，请完全退出后重新打开${quitHint}。`;

  return (
    <div
      className="fy-codex-reload-banner"
      role="region"
      aria-label="Codex 配置生效提示"
      data-testid="codex-reload-banner"
    >
      <p className="fy-codex-reload-banner-copy">{message}</p>
      <div className="fy-codex-reload-banner-actions">
        {status?.daemon ? (
          <Button
            className="fy-control-button-primary"
            disabled={restarting}
            onClick={() => void handleRestartDaemon()}
          >
            {restarting ? "重启中…" : "一键重启命令行服务"}
          </Button>
        ) : null}
        <Button
          onClick={() => {
            setDismissedAt(statusQuery.dataUpdatedAt);
            setFeedback(null);
          }}
        >
          知道了
        </Button>
      </div>
    </div>
  );
}
