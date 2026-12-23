import { useLocation } from "react-router-dom";
import { isPersonaHome } from "../../shared/config/navigation";
import { lazy, Suspense } from "react";

import { useActiveProject } from "../../shared/features/active-project";
import { classNames } from "../../shared/design-system/classNames";
import { UndoToastRegion } from "../../shared/features/change-snapshots-ui/UndoToastRegion";
import { shouldShowMacOverlayDragStrip } from "../../shared/platform";
import { PrimaryBlockerProvider } from "../../shared/ui/PrimaryBlocker";
import { TooltipProvider } from "../../shared/ui/primitives";
import { ContentViewport } from "./ContentViewport";
import { ShellProvider } from "./ShellProvider";
import { useOptionalShellContext } from "./shellState";
import { SideNavigation } from "./SideNavigation";
import { TopBar } from "./TopBar";

const CodexReloadBanner = lazy(() => import("./CodexReloadBanner"));

function AppShellFrame() {
  const { pathname, search } = useLocation();
  const personaHome = isPersonaHome(pathname, search);
  const macosOverlay = shouldShowMacOverlayDragStrip();
  const { data: project } = useActiveProject(false);
  const shell = useOptionalShellContext();
  const shellMode = shell?.shellMode ?? "wide";

  return (
    <div
      className={classNames(
        "fy-app-shell",
        personaHome && "fy-app-shell-persona",
        macosOverlay && "fy-app-shell-macos-overlay",
        `fy-app-shell-${shellMode}`,
      )}
      data-testid="app-shell"
      data-shell-mode={shellMode}
    >
      <TopBar
        personaHome={personaHome}
        projects={
          project
            ? [
                {
                  id: project.id,
                  label: project.name,
                  summary:
                    "当前项目的草稿和成果保存在本机。软件配置仍由本机共享。",
                  active: true,
                },
              ]
            : undefined
        }
      />
      <Suspense fallback={null}>
        <CodexReloadBanner />
      </Suspense>
      <PrimaryBlockerProvider>
        <div className="fy-shell-body">
          {!personaHome && <SideNavigation />}
          <ContentViewport />
        </div>
      </PrimaryBlockerProvider>
      <UndoToastRegion />
    </div>
  );
}

export function AppShell() {
  return (
    <TooltipProvider delayDuration={250} skipDelayDuration={100}>
      <ShellProvider>
        <AppShellFrame />
      </ShellProvider>
    </TooltipProvider>
  );
}
