import { useEffect, useRef, useState } from "react";
import { useInRouterContext, useNavigate } from "react-router-dom";

import {
  applyTheme,
  parseThemePreference,
  persistTheme,
  readThemePreference,
  THEME_STORAGE_KEY,
  type ThemePreference,
} from "../../shared/design-system/appearance";
import {
  AGENT_DISPLAY_ORDER,
  directoryEntry,
  type AgentCatalogId,
  type ProductDirectoryEntry,
} from "../../shared/features/directory";
import { useOptionalFeatures } from "../../shared/features/provider";
import { CodexExperiencePreference } from "../../shared/features/controls/CodexExperiencePreference";
import { StateDiagnosticsPanel } from "../../shared/features/state-diagnostics-ui";
import { useAppUpdaterBadge } from "../../shared/features/app-updater";
import { synchronizeWindowTheme } from "../../shared/platform/theme";
import { detectRuntime } from "../../shared/platform/runtime";
import { Button } from "../../shared/ui/Button";
import { Dialog } from "../../shared/ui/Dialog";
import type { DialogOriginRef } from "../../shared/ui/dialogOrigin";
import { Badge } from "../../shared/ui/primitives";
import type { ShellDialogKind } from "./shellState";

const THEME_OPTIONS: ReadonlyArray<{
  id: ThemePreference;
  label: string;
}> = [
  { id: "light", label: "暖纸白（浅色）" },
  { id: "dark", label: "深石墨（深色）" },
  { id: "system", label: "跟随系统" },
];

const DIAGNOSTIC_TARGETS: readonly ProductDirectoryEntry[] =
  AGENT_DISPLAY_ORDER.map((id) => directoryEntry(id)).filter(
    (entry) => entry.auth === "managed" && entry.launch,
  );

function SystemSafetyInner({
  open,
  focusDiagnostics,
  onOpenChange,
  originRef,
  onOpenChildDialog,
  navigate,
}: {
  open: boolean;
  focusDiagnostics?: boolean;
  onOpenChange: (open: boolean) => void;
  originRef: DialogOriginRef;
  onOpenChildDialog: (
    kind: ShellDialogKind,
    origin?: HTMLElement | null,
  ) => void;
  navigate: ReturnType<typeof useNavigate> | null;
}) {
  const features = useOptionalFeatures();
  const [diagnostics, showDiagnostics] = useState<AgentCatalogId | null>(null);
  const firstThemeRef = useRef<HTMLButtonElement>(null);
  const firstDiagnosticRef = useRef<HTMLButtonElement>(null);
  const { hasUpdateBadge, latestVersion } = useAppUpdaterBadge();
  const [preference, setPreference] = useState<ThemePreference>(() =>
    readThemePreference(),
  );
  const [prevOpen, setPrevOpen] = useState(open);

  if (prevOpen !== open) {
    setPrevOpen(open);
    showDiagnostics(null);
    if (open) {
      setPreference(readThemePreference());
    }
  }

  useEffect(() => {
    const syncFromStorage = (event: StorageEvent) => {
      if (event.key === THEME_STORAGE_KEY || event.key === null) {
        setPreference(parseThemePreference(event.newValue));
      }
    };
    window.addEventListener("storage", syncFromStorage);
    return () => window.removeEventListener("storage", syncFromStorage);
  }, []);

  const selectTheme = (next: ThemePreference) => {
    applyTheme(next);
    persistTheme(next);
    void synchronizeWindowTheme(next);
    setPreference(next);
    if (typeof window !== "undefined") {
      window.dispatchEvent(
        new StorageEvent("storage", {
          key: THEME_STORAGE_KEY,
          newValue: next,
        }),
      );
    }
  };

  const jumpTo = (path: string) => {
    onOpenChange(false);
    if (navigate) {
      void navigate(path);
    }
  };

  return (
    <Dialog
      open={open}
      onOpenChange={onOpenChange}
      originRef={originRef}
      initialFocusRef={
        focusDiagnostics && features ? firstDiagnosticRef : firstThemeRef
      }
      presentation="drawer"
      title="系统与安全"
      description="统一管理外观与无障碍、凭据安全入口、变更历史、本机备份、换机迁移与应用信息。"
      actions={
        <Button
          tabIndex={0}
          onKeyDown={(event) => {
            // WKWebView uses Option+Tab for all controls. Radix only loops
            // unmodified Tab, so keep that alternate path inside the drawer.
            if (
              event.key === "Tab" &&
              event.altKey &&
              !event.shiftKey &&
              !event.ctrlKey &&
              !event.metaKey &&
              !event.defaultPrevented &&
              firstThemeRef.current
            ) {
              event.preventDefault();
              firstThemeRef.current.focus();
            }
          }}
          onClick={() => onOpenChange(false)}
        >
          关闭
        </Button>
      }
    >
      <div className="fy-system-safety-body" data-testid="system-safety-drawer">
        <section className="fy-system-safety-section">
          <h3>外观与无障碍</h3>
          <p>
            采用高对比实底表面，支持系统高对比、减弱透明、200%
            缩放与完整键盘操作。
          </p>
          <div
            className="fy-system-safety-row"
            role="group"
            aria-label="选择主题外观"
          >
            {THEME_OPTIONS.map((opt, index) => (
              <Button
                key={opt.id}
                ref={index === 0 ? firstThemeRef : undefined}
                tabIndex={0}
                aria-pressed={preference === opt.id}
                className={
                  preference === opt.id
                    ? "fy-control-button-primary"
                    : undefined
                }
                onClick={() => selectTheme(opt.id)}
              >
                {opt.label}
              </Button>
            ))}
          </div>
        </section>

        {open && features && detectRuntime().isNative && (
          <CodexExperiencePreference />
        )}

        <section className="fy-system-safety-section">
          <h3>凭据与安全</h3>
          <p>
            密钥仅可在专用密钥框中填写，快捷导航与普通输入框会自动阻止粘贴或泄漏。
          </p>
          <div className="fy-system-safety-row">
            <Button
              tabIndex={0}
              onClick={() => jumpTo("/connections/sources/auth")}
            >
              账号与认证
            </Button>
            <Button
              tabIndex={0}
              onClick={() => jumpTo("/connections/capabilities/mcp")}
            >
              能力与权限审计
            </Button>
          </div>
        </section>

        <section className="fy-system-safety-section">
          <h3>变更历史、备份与换机迁移</h3>
          <div className="fy-system-safety-row">
            <Button
              tabIndex={0}
              data-testid="usage-quota-trigger"
              aria-haspopup="dialog"
              onClick={() =>
                onOpenChildDialog("usage-quota", originRef.current)
              }
            >
              用量与额度
            </Button>
            <Button
              tabIndex={0}
              data-testid="change-history-trigger"
              aria-haspopup="dialog"
              onClick={() =>
                onOpenChildDialog("change-history", originRef.current)
              }
            >
              变更历史
            </Button>
            <Button
              tabIndex={0}
              data-testid="database-recovery-trigger"
              aria-haspopup="dialog"
              onClick={() =>
                onOpenChildDialog("database-recovery", originRef.current)
              }
            >
              本机备份与恢复
            </Button>
            <Button
              tabIndex={0}
              data-testid="workspace-transfer"
              aria-haspopup="dialog"
              onClick={() =>
                onOpenChildDialog("workspace-transfer", originRef.current)
              }
            >
              迁移与同步
            </Button>
          </div>
        </section>

        <section className="fy-system-safety-section">
          <div className="fy-system-safety-head">
            <h3>系统体检与关于</h3>
            {hasUpdateBadge && latestVersion ? (
              <Badge tone="accent">新版本 v{latestVersion}</Badge>
            ) : null}
          </div>
          {features && (
            <>
              <p>
                查看本机记录、配置文件和凭据状态，核对软件是否已采用。检查不会修改设置。
              </p>
              <div className="fy-system-safety-row">
                {DIAGNOSTIC_TARGETS.map((entry, index) => (
                  <Button
                    tabIndex={0}
                    key={entry.agentId}
                    ref={index === 0 ? firstDiagnosticRef : undefined}
                    onFocus={
                      focusDiagnostics
                        ? (event) =>
                            event.currentTarget.scrollIntoView?.({
                              block: "nearest",
                            })
                        : undefined
                    }
                    aria-pressed={diagnostics === entry.agentId}
                    onClick={() =>
                      showDiagnostics(
                        diagnostics === entry.agentId ? null : entry.agentId,
                      )
                    }
                  >
                    {`诊断 ${entry.displayName}`}
                  </Button>
                ))}
              </div>
              {diagnostics && (
                <StateDiagnosticsPanel
                  active={open}
                  allowRepairPreview
                  agentId={diagnostics}
                  port={features.ports.stateDiagnostics}
                />
              )}
            </>
          )}
          <div className="fy-system-safety-row">
            <Button
              tabIndex={0}
              aria-haspopup="dialog"
              aria-label={
                hasUpdateBadge && latestVersion
                  ? `关于 FyAgent（发现新版本 v${latestVersion}）`
                  : "关于 FyAgent"
              }
              onClick={() => onOpenChildDialog("about", originRef.current)}
            >
              关于 FyAgent
            </Button>
          </div>
        </section>
      </div>
    </Dialog>
  );
}

function SystemSafetyWithRouter(props: {
  open: boolean;
  focusDiagnostics?: boolean;
  onOpenChange: (open: boolean) => void;
  originRef: DialogOriginRef;
  onOpenChildDialog: (
    kind: ShellDialogKind,
    origin?: HTMLElement | null,
  ) => void;
}) {
  const navigate = useNavigate();
  return <SystemSafetyInner {...props} navigate={navigate} />;
}

export function SystemSafetyDialog(props: {
  open: boolean;
  focusDiagnostics?: boolean;
  onOpenChange: (open: boolean) => void;
  originRef: DialogOriginRef;
  onOpenChildDialog: (
    kind: ShellDialogKind,
    origin?: HTMLElement | null,
  ) => void;
}) {
  const inRouter = useInRouterContext();
  return inRouter ? (
    <SystemSafetyWithRouter {...props} />
  ) : (
    <SystemSafetyInner {...props} navigate={null} />
  );
}
