import { useRef, useState, type RefObject } from "react";
import {
  formatBytes,
  formatRate,
  splitReleaseNotes,
} from "../../../domain/updater";
import { Button } from "../../ui/Button";
import { ConfirmDialog } from "../../ui/Dialog";
import { Badge } from "../../ui/primitives";
import {
  useAppUpdaterController,
  type AppUpdateStateSnapshot,
  type ApplyAppUpdateAction,
  type UpdaterErrorStage,
} from "../app-updater";
import { ExternalLinkButton } from "../controls/ExternalLinkButton";
import { useAppVersion } from "../useAppVersion";
import { UpdateSettings } from "./UpdateSettings";
import "./update-section.css";

type Controller = ReturnType<typeof useAppUpdaterController>;
type ReturnRef = RefObject<HTMLElement>;
const stageLabels: Record<UpdaterErrorStage, string> = {
  check: "检查更新",
  download: "下载安装包",
  verify: "核验安装包",
  apply: "安装更新",
  cache: "更新缓存",
};

function statusText(s: AppUpdateStateSnapshot) {
  switch (s.status) {
    case "idle":
      return s.hasChecked ? "已检查" : "尚未检查";
    case "upToDate":
      return "检查完成";
    case "checking":
      return "检查中";
    case "available":
      return s.latestVersion
        ? `● 发现新版本 v${s.latestVersion}`
        : "● 发现新版本";
    case "downloading":
      return "下载中";
    case "verifying":
      return "核验中";
    case "readyToInstall":
      return "● 已核验就绪";
    case "error":
      return "更新失败";
  }
}
function description(s: AppUpdateStateSnapshot) {
  switch (s.status) {
    case "idle":
      return "点击右侧检查新版本";
    case "checking":
      return "正在检查更新…";
    case "upToDate":
      return "已是最新版本";
    case "available": {
      const source = {
        auto: "默认加速源：gh-proxy.com",
        official: "下载源：GitHub 官方",
        custom: "下载源：自定义镜像",
      }[s.sourceMode];
      return [
        s.assetSizeBytes !== null
          ? `安装包 ${formatBytes(s.assetSizeBytes)}`
          : "安装包",
        source,
      ].join(" · ");
    }
    case "downloading":
      return `当前通道：${s.activeChannelLabel ?? (s.activeChannel ? { ghProxy: "gh-proxy.com 镜像加速", githubOfficial: "GitHub 官方", customMirror: "自定义镜像" }[s.activeChannel] : "正在连接…")}`;
    case "verifying":
      return "正在核验 SHA-256 完整性与代码签名…";
    case "readyToInstall":
      return s.platform === "macos"
        ? "安装包已核验通过，请挂载后拖入 Applications 替换"
        : "安装包已核验通过，退出后将自动覆盖升级并重启";
    case "error":
      return [
        s.errorStage ? stageLabels[s.errorStage] : "更新",
        s.errorMessage || s.errorCode || "操作未完成",
      ].join("：");
  }
}

function Version({ currentVersion }: { currentVersion: string }) {
  const fallback = useAppVersion(!currentVersion);
  const version = currentVersion || fallback.data;
  return (
    <div className="fy-update-version">
      {version ? (
        <strong>当前版本 v{version.replace(/^v/, "")}</strong>
      ) : (
        <>
          <strong>当前版本</strong>
          {fallback.isError ? (
            <>
              <span>版本信息暂不可用</span>
              <Button
                disabled={fallback.isFetching}
                onClick={() => void fallback.refetch()}
              >
                {fallback.isFetching ? "正在读取…" : "重新读取"}
              </Button>
            </>
          ) : (
            <span>正在读取…</span>
          )}
        </>
      )}
    </div>
  );
}

function InstallActions({
  controller,
  dialogReturnRef,
}: {
  controller: Controller;
  dialogReturnRef: ReturnRef;
}) {
  const originRef = useRef<HTMLElement | null>(null);
  const [confirmation, setConfirmation] = useState<{
    description: string;
    token: string;
  } | null>(null);
  const [pending, setPending] = useState(false);
  const windows = controller.snapshot.platform === "windows";
  async function apply(
    action: ApplyAppUpdateAction,
    confirmationToken?: string,
  ) {
    setPending(true);
    try {
      const result = await controller.applyUpdate({
        action,
        ...(confirmationToken ? { confirmationToken } : {}),
      });
      setConfirmation(
        result?.confirmationToken
          ? {
              token: result.confirmationToken,
              description: [
                result.message ||
                  "本机仍有安装作业在运行。确认后 FyAgent 将退出并覆盖安装。",
                result.activeJobSummary,
              ]
                .filter(Boolean)
                .join(" "),
            }
          : null,
      );
    } finally {
      setPending(false);
    }
  }
  return (
    <>
      <Button
        className="fy-control-button-primary"
        disabled={pending}
        dialogOriginRef={windows ? originRef : undefined}
        dialogReturnRef={dialogReturnRef}
        onClick={() => void apply(windows ? "install" : "openDmg")}
      >
        {windows ? "退出并覆盖安装" : "打开安装包 (.dmg)"}
      </Button>
      {!windows && (
        <Button disabled={pending} onClick={() => void apply("revealInFinder")}>
          在 Finder 中显示
        </Button>
      )}
      <ConfirmDialog
        open={confirmation !== null}
        title="退出并覆盖安装？"
        description={confirmation?.description ?? ""}
        pending={pending}
        originRef={originRef}
        confirmLabel="确认安装"
        danger={false}
        onCancel={() => setConfirmation(null)}
        onConfirm={() =>
          confirmation && void apply("install", confirmation.token)
        }
      />
    </>
  );
}

function Action({
  controller,
  dialogReturnRef,
}: {
  controller: Controller;
  dialogReturnRef: ReturnRef;
}) {
  const {
    snapshot,
    isSupported,
    checkForUpdate,
    cancelDownload,
    downloadUpdate,
  } = controller;
  switch (snapshot.status) {
    case "idle":
    case "upToDate":
      return (
        <Button disabled={!isSupported} onClick={() => void checkForUpdate()}>
          检查更新
        </Button>
      );
    case "checking":
      return <Button disabled>正在检查…</Button>;
    case "available":
      return (
        <Button
          className="fy-control-button-primary"
          onClick={() => void downloadUpdate()}
        >
          立即下载更新
        </Button>
      );
    case "downloading":
      return <Button onClick={() => void cancelDownload()}>取消下载</Button>;
    case "verifying":
      return <Button disabled>正在核验…</Button>;
    case "readyToInstall":
      return (
        <InstallActions
          controller={controller}
          dialogReturnRef={dialogReturnRef}
        />
      );
    case "error":
      return (
        <>
          <Button
            onClick={() =>
              void ((snapshot.errorStage === "download" ||
                snapshot.errorStage === "verify") &&
              snapshot.latestVersion
                ? downloadUpdate()
                : checkForUpdate())
            }
          >
            重试
          </Button>
          <ExternalLinkButton url="https://github.com/fy-agent/fyagent/releases">
            前往 GitHub Releases 手动下载
          </ExternalLinkButton>
        </>
      );
  }
}

export default function UpdateSection({
  dialogReturnRef,
}: {
  dialogReturnRef: ReturnRef;
}) {
  const controller = useAppUpdaterController();
  const { snapshot, isSupported, actionError } = controller;
  const { status } = snapshot;
  const lines =
    status === "available" ? splitReleaseNotes(snapshot.releaseNotes) : [];
  const percent =
    snapshot.progressPercent === null
      ? null
      : Math.round(snapshot.progressPercent);
  return (
    <section aria-label="软件更新" className="fy-about-update-card">
      <div className="fy-update-row">
        <div className="fy-update-identity">
          <Version
            currentVersion={isSupported ? snapshot.currentVersion : ""}
          />
          {isSupported && (
            <span role="status">
              <Badge
                tone={
                  status === "error"
                    ? "warning"
                    : status === "available" || status === "readyToInstall"
                      ? "accent"
                      : "neutral"
                }
              >
                {statusText(snapshot)}
              </Badge>
            </span>
          )}
        </div>
        <div className="fy-update-actions">
          <Action controller={controller} dialogReturnRef={dialogReturnRef} />
        </div>
      </div>
      {status === "downloading" && (
        <div className="fy-update-progress">
          <progress
            aria-label="安装包下载进度"
            value={percent ?? undefined}
            aria-valuenow={percent ?? undefined}
            max={100}
          />
          <span>
            {percent !== null && `${percent}% `}(
            {formatBytes(snapshot.downloadedBytes)} /{" "}
            {snapshot.totalBytes === null
              ? "大小未知"
              : formatBytes(snapshot.totalBytes)}
            {snapshot.speedBytesPerSec !== null &&
              ` · ${formatRate(snapshot.speedBytesPerSec)}`}
            )
          </span>
        </div>
      )}
      <p className="fy-update-description">
        {isSupported ? description(snapshot) : "仅桌面客户端支持应用内更新"}
      </p>
      {status === "available" && (
        <div>
          <div className="fy-update-row">
            {lines.length > 0 && <strong>新版特性摘要</strong>}
            <Button
              className="fy-control-button-ghost"
              onClick={() =>
                void controller.skipVersion(snapshot.latestVersion ?? undefined)
              }
            >
              跳过此版本
            </Button>
          </div>
          {lines.length > 0 && (
            <div
              className="fy-update-notes"
              role="region"
              aria-label="新版特性摘要"
              tabIndex={0}
            >
              <ul>
                {lines.map((line, index) => (
                  <li key={index}>{line}</li>
                ))}
              </ul>
            </div>
          )}
        </div>
      )}
      {actionError && (
        <p className="fy-update-error" role="alert">
          {actionError}
        </p>
      )}
      <UpdateSettings controller={controller} />
    </section>
  );
}
