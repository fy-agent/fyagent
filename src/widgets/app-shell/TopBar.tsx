import { Link } from "react-router-dom";
import { PERSONA_HOME } from "../../shared/config/navigation";
import { ThemeToggle } from "./ThemeToggle";
import { formatPrimaryShortcut } from "../../shared/platform/shortcuts";
import { lazy, Suspense, useEffect, useRef, useState } from "react";

import { classNames } from "../../shared/design-system/classNames";
import { useAppUpdaterBadge } from "../../shared/features/app-updater";
import { subscribeChangeHistoryRequest } from "../../shared/features/change-snapshots-ui/undoToastStore";
import { useFeatures } from "../../shared/features/provider";
import { shouldShowMacOverlayDragStrip } from "../../shared/platform";
import { Button } from "../../shared/ui/Button";
import type { DialogOriginRef } from "../../shared/ui/dialogOrigin";
import { Brand } from "./Brand";
import {
  FingerprintIcon,
  HistoryIcon,
  ConnectionsIcon,
  SettingsIcon,
  AlertIcon,
  ChevronDownIcon,
  MenuIcon,
  SearchIcon,
} from "./ShellIcons";
import {
  useOptionalShellContext,
  useShellController,
  type ProjectContextOption,
  type ShellAnomalySignal,
} from "./shellState";
import "./top-bar-actions.css";

const AboutDialog = lazy(() => import("./AboutDialog"));
const CommandPaletteDialog = lazy(async () => ({
  default: (await import("./AboutDialog")).CommandPaletteDialog,
}));
const CompactNavMenuDialog = lazy(async () => ({
  default: (await import("./AboutDialog")).CompactNavMenuDialog,
}));
const ProjectContextDialog = lazy(async () => ({
  default: (await import("./AboutDialog")).ProjectContextDialog,
}));
const SystemSafetyDialog = lazy(async () => ({
  default: (await import("./AboutDialog")).SystemSafetyDialog,
}));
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

const DEFAULT_PROJECT_CONTEXT: ProjectContextOption = {
  id: "local-default",
  label: "本机默认环境",
  summary: "管理当前设备已安装的 AI 软件、模型来源与本地配置。",
  active: true,
};

export function TopBar({
  personaHome,
  projects = [DEFAULT_PROJECT_CONTEXT],
  anomalySignal,
}: {
  personaHome?: boolean;
  projects?: readonly ProjectContextOption[];
  anomalySignal?: ShellAnomalySignal | null;
}) {
  const { hasUpdateBadge, latestVersion } = useAppUpdaterBadge();
  const showMacOverlayDragStrip = shouldShowMacOverlayDragStrip();
  const shell = useOptionalShellContext();
  const localShell = useShellController();
  const {
    shellMode,
    activeDialog,
    mountedDialogs,
    originRefs,
    registerShellAnchor,
    openDialog,
    closeDialog,
  } = shell ?? localShell;

  const commandTriggerRef = useRef<HTMLButtonElement>(null);
  const [focusDiagnostics, setFocusDiagnostics] = useState(false);
  if (focusDiagnostics && activeDialog !== "system-safety") {
    setFocusDiagnostics(false);
  }

  useEffect(
    () =>
      subscribeChangeHistoryRequest((origin) => {
        openDialog("change-history", origin);
      }),
    [openDialog],
  );

  // Global ⌘K / Ctrl+K safe local command palette shortcut (#515 entry)
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (
        event.defaultPrevented ||
        event.isComposing ||
        event.repeat ||
        (personaHome && !activeDialog)
      )
        return;
      if (
        (event.metaKey || event.ctrlKey) &&
        !event.altKey &&
        !event.shiftKey &&
        event.key.toLowerCase() === "k"
      ) {
        const hasOtherModal =
          activeDialog !== "command-palette" &&
          document.querySelector(
            '[role="dialog"][data-state="open"], [role="alertdialog"][data-state="open"]',
          ) !== null;
        if (hasOtherModal) return;
        event.preventDefault();
        if (activeDialog === "command-palette") {
          closeDialog("command-palette");
        } else {
          openDialog("command-palette", commandTriggerRef.current);
        }
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [activeDialog, closeDialog, openDialog, personaHome]);

  const activeProject =
    projects.find((item) => item.active) ?? DEFAULT_PROJECT_CONTEXT;

  const anomalyTone =
    anomalySignal?.tone ?? (hasUpdateBadge && latestVersion ? "accent" : null);
  const anomalyLabel =
    anomalySignal?.label ??
    (hasUpdateBadge && latestVersion ? `新版本 v${latestVersion}` : null);

  return (
    <header
      className={classNames(
        "fy-top-bar",
        showMacOverlayDragStrip && "fy-top-bar-macos-overlay",
      )}
      data-testid="top-bar"
      data-shell-mode={shellMode}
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
          {shellMode === "compact-menu" ? (
            <Button
              ref={(node) => registerShellAnchor("compact-nav", node)}
              className="fy-compact-menu-trigger"
              data-testid="compact-nav-menu-trigger"
              aria-label="打开主导航菜单"
              aria-haspopup="dialog"
              aria-expanded={activeDialog === "compact-nav"}
              dialogOriginRef={originRefs["compact-nav"]}
              onClick={(event) =>
                openDialog("compact-nav", event.currentTarget)
              }
            >
              <MenuIcon size={18} />
            </Button>
          ) : null}
          <Brand />
          <Button
            className="fy-project-switcher"
            data-testid="project-switcher"
            aria-label={`当前工作区：${activeProject.label}`}
            aria-haspopup="dialog"
            aria-expanded={activeDialog === "project-context"}
            dialogOriginRef={originRefs["project-context"]}
            onClick={(event) =>
              openDialog("project-context", event.currentTarget)
            }
          >
            <span className="fy-project-switcher-label">
              {activeProject.label}
            </span>
            <ChevronDownIcon size={13} />
          </Button>
        </div>

        {personaHome && shellMode !== "compact-menu" && (
          <nav className="fy-persona-nav" aria-label="主导航">
            <Link to={PERSONA_HOME} aria-current="page">
              <FingerprintIcon size={18} />
              数字人格
            </Link>
            <Link to="/connections/software">
              <ConnectionsIcon size={18} />
              软件与连接
            </Link>
            <Link to="/workbench">工作台</Link>
          </nav>
        )}
        <div className="fy-top-bar-actions">
          {personaHome === false && (
            <Link
              className="fy-persona-return"
              to={PERSONA_HOME}
              aria-label="数字人格"
              title="数字人格"
            >
              <FingerprintIcon size={18} />
              <span>数字人格</span>
            </Link>
          )}
          {personaHome && shellMode !== "compact-menu" && (
            <>
              <Button
                type="button"
                aria-label="变更记录"
                title="变更记录"
                dialogOriginRef={originRefs["change-history"]}
                onClick={(event) =>
                  openDialog("change-history", event.currentTarget)
                }
              >
                <HistoryIcon size={18} />
              </Button>
              <ThemeToggle />
              <Button
                type="button"
                aria-label="系统与安全"
                title="系统与安全"
                dialogOriginRef={originRefs["system-safety"]}
                onClick={(event) =>
                  openDialog("system-safety", event.currentTarget)
                }
              >
                <SettingsIcon size={18} />
              </Button>
            </>
          )}
          <Button
            ref={commandTriggerRef}
            className="fy-command-bar-trigger"
            data-testid="command-palette-trigger"
            aria-label={
              personaHome
                ? "全局导航与命令"
                : `全局导航与命令（快捷键 ${formatPrimaryShortcut("K")}）`
            }
            aria-haspopup="dialog"
            aria-expanded={activeDialog === "command-palette"}
            aria-keyshortcuts={personaHome ? undefined : "Meta+K Control+K"}
            dialogOriginRef={originRefs["command-palette"]}
            onClick={(event) =>
              openDialog("command-palette", event.currentTarget)
            }
          >
            <SearchIcon size={15} />
            <span className="fy-command-bar-placeholder">快速跳转…</span>
            <kbd className="fy-command-bar-kbd" aria-hidden="true">
              {formatPrimaryShortcut("K")}
            </kbd>
          </Button>

          {anomalyTone && anomalyLabel ? (
            <Button
              className={classNames(
                "fy-anomaly-capsule",
                `fy-anomaly-capsule-${anomalyTone}`,
              )}
              data-testid="anomaly-capsule"
              aria-label={anomalyLabel}
              onClick={(event) => {
                if (anomalySignal) {
                  anomalySignal.onActivate();
                } else {
                  openDialog("about", event.currentTarget);
                }
              }}
            >
              <AlertIcon size={14} />
              <span>{anomalyLabel}</span>
            </Button>
          ) : null}
        </div>
      </div>

      {mountedDialogs.has("compact-nav") ? (
        <Suspense fallback={null}>
          <CompactNavMenuDialog
            open={activeDialog === "compact-nav"}
            onOpenChange={(next) => !next && closeDialog("compact-nav")}
            originRef={originRefs["compact-nav"]}
            onOpenSystemSafety={() =>
              openDialog("system-safety", originRefs["compact-nav"].current)
            }
          />
        </Suspense>
      ) : null}

      {mountedDialogs.has("project-context") ? (
        <Suspense fallback={null}>
          <ProjectContextDialog
            open={activeDialog === "project-context"}
            onOpenChange={(next) => !next && closeDialog("project-context")}
            originRef={originRefs["project-context"]}
            projects={projects}
          />
        </Suspense>
      ) : null}

      {mountedDialogs.has("command-palette") ? (
        <Suspense fallback={null}>
          <CommandPaletteDialog
            open={activeDialog === "command-palette"}
            onOpenChange={(next) => !next && closeDialog("command-palette")}
            originRef={originRefs["command-palette"]}
            onOpenShellDialog={(kind, origin, section) => {
              setFocusDiagnostics(section === "diagnostics");
              openDialog(kind, origin);
            }}
          />
        </Suspense>
      ) : null}

      {mountedDialogs.has("system-safety") ? (
        <Suspense fallback={null}>
          <SystemSafetyDialog
            open={activeDialog === "system-safety"}
            focusDiagnostics={focusDiagnostics}
            onOpenChange={(next) => !next && closeDialog("system-safety")}
            originRef={originRefs["system-safety"]}
            onOpenChildDialog={(kind, origin) => openDialog(kind, origin)}
          />
        </Suspense>
      ) : null}

      {mountedDialogs.has("about") ? (
        <Suspense fallback={null}>
          <AboutDialog
            open={activeDialog === "about"}
            onOpenChange={(next) => !next && closeDialog("about")}
            originRef={originRefs.about}
            databaseRecoveryOriginRef={originRefs["database-recovery"]}
            onOpenDatabaseRecovery={() =>
              openDialog("database-recovery", originRefs.about.current)
            }
            changeHistoryOriginRef={originRefs["change-history"]}
            onOpenChangeHistory={() =>
              openDialog("change-history", originRefs.about.current)
            }
          />
        </Suspense>
      ) : null}

      {mountedDialogs.has("change-history") ? (
        <Suspense fallback={null}>
          <ChangeHistoryDialog
            open={activeDialog === "change-history"}
            originRef={originRefs["change-history"]}
            onClose={() => closeDialog("change-history")}
          />
        </Suspense>
      ) : null}

      {mountedDialogs.has("database-recovery") ? (
        <Suspense fallback={null}>
          <DatabaseRecoveryEntry
            open={activeDialog === "database-recovery"}
            originRef={originRefs["database-recovery"]}
            onClose={() => closeDialog("database-recovery")}
          />
        </Suspense>
      ) : null}

      {mountedDialogs.has("workspace-transfer") ? (
        <Suspense fallback={null}>
          <WorkspaceTransferDialog
            open={activeDialog === "workspace-transfer"}
            originRef={originRefs["workspace-transfer"]}
            onOpenChange={(next) => !next && closeDialog("workspace-transfer")}
          />
        </Suspense>
      ) : null}

      {mountedDialogs.has("usage-quota") ? (
        <Suspense fallback={null}>
          <UsageQuotaDialog
            open={activeDialog === "usage-quota"}
            originRef={originRefs["usage-quota"]}
            onOpenChange={(next) => !next && closeDialog("usage-quota")}
          />
        </Suspense>
      ) : null}
    </header>
  );
}
