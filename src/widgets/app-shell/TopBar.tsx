import { ClockCounterClockwiseIcon } from "@phosphor-icons/react/dist/csr/ClockCounterClockwise";
import { lazy, Suspense, useEffect, useRef, useState } from "react";
import { classNames } from "../../shared/design-system/classNames";
import { useAppUpdaterBadge } from "../../shared/features/app-updater";
import { subscribeChangeHistoryRequest } from "../../shared/features/change-snapshots-ui/undoToastStore";
import { useFeatures } from "../../shared/features/provider";
import { shouldShowMacOverlayDragStrip } from "../../shared/platform";
import { Button } from "../../shared/ui/Button";
import type { DialogOriginRef } from "../../shared/ui/dialogOrigin";
import { Brand } from "./Brand";
import { ThemeToggle } from "./ThemeToggle";
import "./top-bar-actions.css";

const AboutDialog = lazy(() => import("./AboutDialog"));
const ChangeHistoryDialog = lazy(async () => {
  const { ChangeHistoryDialog } = await import(
    "../../shared/features/change-snapshots-ui/ChangeHistoryDialog"
  );
  return { default: ChangeHistoryDialog };
});
const DatabaseRecoveryDialog = lazy(async () => {
  const { DatabaseRecoveryDialog } = await import(
    "../../shared/features/database-recovery-ui/DatabaseRecoveryDialog"
  );
  return { default: DatabaseRecoveryDialog };
});
const WorkspaceTransferDialog = lazy(async () => {
  const { WorkspaceTransferDialog } = await import(
    "../../shared/features/workspace-transfer-ui/WorkspaceTransferDialog"
  );
  return { default: WorkspaceTransferDialog };
});
const UsageQuotaDialog = lazy(async () => {
  const { UsageQuotaDialog } = await import(
    "../../shared/features/usage-quota-ui/UsageQuotaDialog"
  );
  return { default: UsageQuotaDialog };
});

function DatabaseRecoveryEntry({
  open,
  originRef,
  onClose,
}: {
  open: boolean;
  originRef: DialogOriginRef;
  onClose: () => void;
}) {
  const { ports } = useFeatures();
  return (
    <DatabaseRecoveryDialog
      open={open}
      originRef={originRef}
      onClose={onClose}
      port={ports.databaseRecovery}
    />
  );
}

export function TopBar() {
  const { hasUpdateBadge, latestVersion } = useAppUpdaterBadge();
  const showMacOverlayDragStrip = shouldShowMacOverlayDragStrip();
  const [aboutOpen, setAboutOpen] = useState<boolean | null>(null);
  const aboutOrigin = useRef<HTMLElement | null>(null);
  const [changeHistoryOpen, setChangeHistoryOpen] = useState<boolean | null>(
    null,
  );
  const changeHistoryOrigin = useRef<HTMLElement | null>(null);
  const [databaseRecoveryOpen, setDatabaseRecoveryOpen] = useState<
    boolean | null
  >(null);
  const databaseRecoveryOrigin = useRef<HTMLElement | null>(null);
  const [transferOpen, setTransferOpen] = useState<boolean | null>(null);
  const transferOrigin = useRef<HTMLElement | null>(null);
  const [usageQuotaOpen, setUsageQuotaOpen] = useState<boolean | null>(null);
  const usageQuotaOrigin = useRef<HTMLElement | null>(null);

  useEffect(
    () =>
      subscribeChangeHistoryRequest((origin) => {
        changeHistoryOrigin.current = origin;
        setAboutOpen(false);
        setChangeHistoryOpen(true);
      }),
    [],
  );

  return (
    <header
      className={classNames(
        "fy-top-bar",
        showMacOverlayDragStrip && "fy-top-bar-macos-overlay",
      )}
      data-testid="top-bar"
    >
      {showMacOverlayDragStrip ? (
        <div
          className="fy-titlebar-drag-strip"
          data-testid="titlebar-drag-region"
        >
          <div className="fy-titlebar-traffic-light-space" aria-hidden="true" />
          <div className="fy-titlebar-drag-surface" data-tauri-drag-region />
        </div>
      ) : null}
      <div className="fy-top-bar-chrome">
        <div className="fy-top-bar-leading">
          <Brand />
        </div>
        <div className="fy-top-bar-actions">
          <ThemeToggle />
          <Button
            className="fy-about-trigger"
            data-testid="usage-quota-trigger"
            aria-label="Token 用量与套餐额度"
            aria-haspopup="dialog"
            dialogOriginRef={usageQuotaOrigin}
            onClick={() => {
              setUsageQuotaOpen(true);
            }}
          >
            用量与额度
          </Button>
          <Button
            className="fy-about-trigger"
            data-testid="change-history-trigger"
            aria-haspopup="dialog"
            dialogOriginRef={changeHistoryOrigin}
            onClick={() => {
              setChangeHistoryOpen(true);
            }}
          >
            <ClockCounterClockwiseIcon
              size={15}
              weight="regular"
              aria-hidden="true"
            />
            变更历史
          </Button>
          <Button
            className="fy-about-trigger"
            data-testid="workspace-transfer"
            aria-label="环境迁移与远程推送"
            aria-haspopup="dialog"
            dialogOriginRef={transferOrigin}
            onClick={() => {
              setTransferOpen(true);
            }}
          >
            迁移与同步
          </Button>
          <Button
            className="fy-about-trigger"
            aria-label={
              hasUpdateBadge && latestVersion
                ? `关于 FyAgent（发现新版本 v${latestVersion}）`
                : "关于 FyAgent"
            }
            aria-haspopup="dialog"
            dialogOriginRef={aboutOrigin}
            onClick={() => {
              setAboutOpen(true);
            }}
          >
            关于
            {hasUpdateBadge && (
              <span className="fy-about-update-dot" aria-hidden="true" />
            )}
          </Button>
        </div>
      </div>
      {aboutOpen !== null ? (
        <Suspense fallback={null}>
          <AboutDialog
            open={aboutOpen}
            onOpenChange={setAboutOpen}
            originRef={aboutOrigin}
            databaseRecoveryOriginRef={databaseRecoveryOrigin}
            onOpenDatabaseRecovery={() => {
              setAboutOpen(false);
              setDatabaseRecoveryOpen(true);
            }}
            changeHistoryOriginRef={changeHistoryOrigin}
            onOpenChangeHistory={() => {
              setAboutOpen(false);
              setChangeHistoryOpen(true);
            }}
          />
        </Suspense>
      ) : null}
      {changeHistoryOpen !== null ? (
        <Suspense fallback={null}>
          <ChangeHistoryDialog
            open={changeHistoryOpen}
            originRef={changeHistoryOrigin}
            onClose={() => setChangeHistoryOpen(false)}
            databaseRecoveryOriginRef={databaseRecoveryOrigin}
            onOpenDatabaseRecovery={() => {
              setChangeHistoryOpen(false);
              setDatabaseRecoveryOpen(true);
            }}
          />
        </Suspense>
      ) : null}
      {databaseRecoveryOpen !== null ? (
        <Suspense fallback={null}>
          <DatabaseRecoveryEntry
            open={databaseRecoveryOpen}
            originRef={databaseRecoveryOrigin}
            onClose={() => setDatabaseRecoveryOpen(false)}
          />
        </Suspense>
      ) : null}
      {transferOpen !== null ? (
        <Suspense fallback={null}>
          <WorkspaceTransferDialog
            open={transferOpen}
            originRef={transferOrigin}
            onOpenChange={setTransferOpen}
          />
        </Suspense>
      ) : null}
      {usageQuotaOpen !== null ? (
        <Suspense fallback={null}>
          <UsageQuotaDialog
            open={usageQuotaOpen}
            originRef={usageQuotaOrigin}
            onOpenChange={setUsageQuotaOpen}
          />
        </Suspense>
      ) : null}
    </header>
  );
}
