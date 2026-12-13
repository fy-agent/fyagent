import { forwardRef, useImperativeHandle, useRef } from "react";
import { Link } from "react-router-dom";

import type {
  PrimaryNavId,
  PrimaryNavItem,
} from "../../shared/config/navigation";
import { classNames } from "../../shared/design-system/classNames";
import { usePrimaryNavigationOrigin } from "../../shared/ui/PrimaryBlocker";
import { Tooltip } from "../../shared/ui/primitives";
import { SelectionLens } from "../../shared/ui/SelectionLens";
import { usePressFeedback } from "../../shared/ui/usePressFeedback";
import { ConnectionsIcon, KnowledgeIcon, WorkbenchIcon } from "./ShellIcons";

function PrimaryNavIcon({ id }: { id: PrimaryNavId }) {
  switch (id) {
    case "workbench":
      return <WorkbenchIcon size={20} />;
    case "knowledge":
      return <KnowledgeIcon size={20} />;
    case "connections":
      return <ConnectionsIcon size={20} />;
  }
}

export const PrimaryNavigationLink = forwardRef<
  HTMLAnchorElement,
  {
    item: PrimaryNavItem;
    destination: string;
    active: boolean;
    iconOnly: boolean;
    onNavigate?: () => void;
  }
>(function PrimaryNavigationLink(
  { item, destination, active, iconOnly, onNavigate },
  forwardedRef,
) {
  const linkRef = useRef<HTMLAnchorElement>(null);
  const labelRef = useRef<HTMLSpanElement>(null);
  const captureOrigin = usePrimaryNavigationOrigin();
  useImperativeHandle(forwardedRef, () => linkRef.current!);
  usePressFeedback(linkRef, false, labelRef);

  const link = (
    <Link
      ref={linkRef}
      to={destination}
      aria-current={active ? "page" : undefined}
      aria-label={item.label}
      data-selection-material="text-only"
      data-nav-id={item.id}
      className={classNames(
        "fy-side-navigation-item",
        active && "fy-side-navigation-item-selected",
      )}
      onClick={(event) => {
        if (
          !event.defaultPrevented &&
          event.button === 0 &&
          !event.metaKey &&
          !event.ctrlKey &&
          !event.altKey &&
          !event.shiftKey
        ) {
          captureOrigin(event.currentTarget, destination);
        }
        onNavigate?.();
      }}
    >
      <SelectionLens active={active} />
      <span ref={labelRef} className="fy-side-navigation-item-label">
        <span className="fy-side-navigation-item-icon">
          <PrimaryNavIcon id={item.id} />
        </span>
        <span
          className={classNames(
            "fy-side-navigation-item-text",
            iconOnly && "fy-sr-only",
          )}
        >
          {item.label}
        </span>
      </span>
    </Link>
  );

  return iconOnly ? <Tooltip label={item.label}>{link}</Tooltip> : link;
});
