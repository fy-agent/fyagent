import { lazy, Suspense, useRef, useState } from "react";

import { ExternalLinkButton } from "../../shared/features/controls/ExternalLinkButton";
import { Button } from "../../shared/ui/Button";
import { Dialog } from "../../shared/ui/Dialog";
import type { DialogOriginRef } from "../../shared/ui/dialogOrigin";
import "./about-dialog.css";

export { CommandPaletteDialog } from "./CommandPaletteDialog";
export { CompactNavMenuDialog } from "./CompactNavMenuDialog";
export { ProjectContextDialog } from "./ProjectContextDialog";
export { SystemSafetyDialog } from "./SystemSafetyDialog";

const UpdateSection = lazy(
  () => import("../../shared/features/app-updater-ui/UpdateSection"),
);

const SecuritySettings = lazy(
  () =>
    import("../../shared/features/controls/ExperimentalSubscriptionSettings"),
);

const projectUrl = "https://github.com/fy-agent/fyagent";

export default function AboutDialog({
  open,
  onOpenChange,
  originRef,
  databaseRecoveryOriginRef,
  onOpenDatabaseRecovery,
  changeHistoryOriginRef,
  onOpenChangeHistory,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  originRef: DialogOriginRef;
  databaseRecoveryOriginRef: DialogOriginRef;
  onOpenDatabaseRecovery: () => void;
  changeHistoryOriginRef?: DialogOriginRef;
  onOpenChangeHistory?: () => void;
}) {
  const closeRef = useRef<HTMLButtonElement>(null);
  const contentRef = useRef<HTMLDivElement>(null);

  return (
    <Dialog
      open={open}
      onOpenChange={onOpenChange}
      originRef={originRef}
      initialFocusRef={closeRef}
      size="comfortable"
      title="关于 FyAgent"
      description="在一个地方安装 AI 软件、连接模型，并管理项目所需的配置。"
      actions={
        <Button
          ref={closeRef}
          onClick={() => onOpenChange(false)}
          onKeyDown={(event) => {
            // WebKit can wrap Option+Tab from the footer back to the same button.
            if (
              event.key !== "Tab" ||
              event.defaultPrevented ||
              event.shiftKey ||
              event.ctrlKey ||
              event.metaKey
            )
              return;
            const first =
              contentRef.current?.querySelector<HTMLButtonElement>(
                "button:enabled",
              );
            if (!first) return;
            first.focus();
            if (first === document.activeElement) event.preventDefault();
          }}
        >
          关闭
        </Button>
      }
    >
      <div className="fy-about-content" ref={contentRef}>
        <Suspense fallback={<p aria-live="polite">正在读取更新信息…</p>}>
          <UpdateSection dialogReturnRef={closeRef} />
        </Suspense>
        <div className="fy-about-links">
          {onOpenChangeHistory ? (
            <Button
              aria-haspopup="dialog"
              dialogOriginRef={changeHistoryOriginRef}
              dialogReturnRef={originRef}
              onClick={onOpenChangeHistory}
            >
              变更历史
            </Button>
          ) : null}
          <Button
            aria-haspopup="dialog"
            dialogOriginRef={databaseRecoveryOriginRef}
            dialogReturnRef={originRef}
            onClick={onOpenDatabaseRecovery}
          >
            本机备份与恢复
          </Button>
          <ExternalLinkButton url={`${projectUrl}/issues`}>
            帮助与反馈
          </ExternalLinkButton>
        </div>
        {open && <SecurityDetails />}
        <details className="fy-about-details">
          <summary>发布与许可</summary>
          <div className="fy-about-links">
            <ExternalLinkButton url={projectUrl}>项目主页</ExternalLinkButton>
            <ExternalLinkButton url={`${projectUrl}/releases`}>
              GitHub Releases 手动下载
            </ExternalLinkButton>
            <ExternalLinkButton url={`${projectUrl}/blob/main/LICENSING.md`}>
              软件许可
            </ExternalLinkButton>
            <ExternalLinkButton
              url={`${projectUrl}/blob/main/THIRD_PARTY_NOTICES.md`}
            >
              第三方声明
            </ExternalLinkButton>
          </div>
        </details>
      </div>
    </Dialog>
  );
}

function SecurityDetails() {
  const [securityOpen, setSecurityOpen] = useState(false);
  return (
    <details
      className="fy-about-details"
      onToggle={(event) => setSecurityOpen(event.currentTarget.open)}
    >
      <summary>系统与安全</summary>
      {securityOpen ? (
        <Suspense fallback={<p aria-live="polite">正在读取实验功能设置…</p>}>
          <h3>实验功能</h3>
          <SecuritySettings />
        </Suspense>
      ) : null}
    </details>
  );
}
