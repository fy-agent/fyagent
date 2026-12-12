import { lazy, Suspense } from "react";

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
  const macosOverlay = shouldShowMacOverlayDragStrip();
  const shell = useOptionalShellContext();
  const shellMode = shell?.shellMode ?? "wide";

  return (
    <div
      className={classNames(
        "fy-app-shell",
        macosOverlay && "fy-app-shell-macos-overlay",
        `fy-app-shell-${shellMode}`,
      )}
      data-testid="app-shell"
      data-shell-mode={shellMode}
    >
      <TopBar />
      <Suspense fallback={null}>
        <CodexReloadBanner />
      </Suspense>
      <PrimaryBlockerProvider>
        <div className="fy-shell-body">
          <SideNavigation />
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
