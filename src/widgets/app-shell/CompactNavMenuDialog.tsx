import { useRef } from "react";

import { primaryNavigationItems } from "../../shared/config/navigation";
import { Button } from "../../shared/ui/Button";
import { Dialog } from "../../shared/ui/Dialog";
import type { DialogOriginRef } from "../../shared/ui/dialogOrigin";
import { PrimaryNavigationLink } from "./PrimaryNavigationLink";
import { SettingsIcon } from "./ShellIcons";
import { useOptionalShellContext } from "./shellState";
import {
  handleNavigationKeyDown,
  useNavDestinations,
} from "./sideNavigationHelpers";
import { ThemeToggle } from "./ThemeToggle";

export function CompactNavMenuDialog({
  open,
  onOpenChange,
  originRef,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  originRef: DialogOriginRef;
}) {
  const shell = useOptionalShellContext();
  const navRef = useRef<HTMLElement>(null);
  const closeRef = useRef<HTMLButtonElement>(null);
  const { activeNavId, destinationFor } = useNavDestinations();

  return (
    <Dialog
      open={open}
      onOpenChange={onOpenChange}
      originRef={originRef}
      initialFocusRef={closeRef}
      presentation="drawer"
      title="主导航"
      description="在工作台、资料与记忆、连接与能力之间切换。"
      actions={
        <Button ref={closeRef} onClick={() => onOpenChange(false)}>
          关闭
        </Button>
      }
    >
      <nav
        ref={navRef}
        className="fy-compact-nav-menu"
        aria-label="主导航菜单"
        onKeyDown={(event) => handleNavigationKeyDown(event, navRef.current)}
      >
        <div className="fy-compact-nav-links">
          {primaryNavigationItems.map((item) => (
            <PrimaryNavigationLink
              key={item.id}
              item={item}
              destination={destinationFor(item)}
              active={activeNavId === item.id}
              iconOnly={false}
              onNavigate={() => onOpenChange(false)}
            />
          ))}
        </div>
        <div className="fy-compact-nav-footer">
          <Button
            className="fy-side-navigation-utility"
            data-testid="compact-system-safety-trigger"
            aria-haspopup="dialog"
            onClick={() => {
              shell?.openDialog("system-safety", originRef.current);
            }}
          >
            <SettingsIcon size={18} />
            <span>系统与安全</span>
          </Button>
          <ThemeToggle />
        </div>
      </nav>
    </Dialog>
  );
}
