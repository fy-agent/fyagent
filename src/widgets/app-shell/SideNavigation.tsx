import { useRef } from "react";

import { primaryNavigationItems } from "../../shared/config/navigation";
import { classNames } from "../../shared/design-system/classNames";
import { Button } from "../../shared/ui/Button";
import { Tooltip } from "../../shared/ui/primitives";
import { SelectionLensGroup } from "../../shared/ui/SelectionLens";
import { PrimaryNavigationLink } from "./PrimaryNavigationLink";
import { SettingsIcon } from "./ShellIcons";
import {
  useDetectedShellMode,
  useOptionalShellContext,
  type ShellLayoutMode,
} from "./shellState";
import {
  handleNavigationKeyDown,
  useNavDestinations,
} from "./sideNavigationHelpers";
import { ThemeToggle } from "./ThemeToggle";

export function SideNavigation({
  onOpenSystemSafety,
}: {
  onOpenSystemSafety?: (origin: HTMLElement) => void;
}) {
  const shell = useOptionalShellContext();
  const detectedMode = useDetectedShellMode();
  const shellMode: ShellLayoutMode = shell?.shellMode ?? detectedMode;
  const navigationRef = useRef<HTMLElement>(null);
  const { activeNavId, destinationFor } = useNavDestinations();

  if (shellMode === "compact-menu") {
    return null;
  }

  const iconOnly = shellMode === "icon-rail";
  const systemSafetyButton = (
    <Button
      ref={(node) => shell?.registerShellAnchor("side-safety", node)}
      className={classNames(
        "fy-side-navigation-utility",
        iconOnly && "fy-side-navigation-utility-icon",
      )}
      data-testid="system-safety-trigger"
      aria-label="系统与安全"
      aria-haspopup="dialog"
      aria-expanded={shell?.activeDialog === "system-safety"}
      onClick={(event) => {
        if (onOpenSystemSafety) {
          onOpenSystemSafety(event.currentTarget);
          return;
        }
        shell?.openDialog("system-safety", event.currentTarget);
      }}
    >
      <SettingsIcon size={19} />
      <span className={iconOnly ? "fy-sr-only" : undefined}>系统与安全</span>
    </Button>
  );

  return (
    <nav
      ref={navigationRef}
      className={classNames(
        "fy-side-navigation",
        iconOnly && "fy-side-navigation-icon-rail",
      )}
      aria-label="主导航"
      data-testid="side-navigation"
      data-shell-mode={shellMode}
      onKeyDown={(event) =>
        handleNavigationKeyDown(event, navigationRef.current)
      }
    >
      <SelectionLensGroup
        id="side-navigation"
        geometry="position"
        layoutKey={shellMode}
        className="fy-side-navigation-track"
        inset={1}
      >
        <section
          className="fy-side-navigation-group"
          data-navigation-group="primary"
        >
          {primaryNavigationItems.map((item) => (
            <PrimaryNavigationLink
              key={item.id}
              item={item}
              destination={destinationFor(item)}
              active={activeNavId === item.id}
              iconOnly={iconOnly}
            />
          ))}
        </section>

        <section
          className="fy-side-navigation-group fy-side-navigation-group-footer"
          data-navigation-group="system-safety"
        >
          {iconOnly ? (
            <Tooltip label="系统与安全">{systemSafetyButton}</Tooltip>
          ) : (
            systemSafetyButton
          )}
          <ThemeToggle />
        </section>
      </SelectionLensGroup>
    </nav>
  );
}
