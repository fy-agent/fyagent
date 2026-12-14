import type { KeyboardEvent } from "react";
import { useLocation } from "react-router-dom";

import {
  resolvePrimaryNavId,
  softwareDestinationFromReturn,
  type PrimaryNavItem,
} from "../../shared/config/navigation";
import {
  agentReturnDescriptorFromManagementSearch,
  agentReturnDescriptorFromSearch,
  appendAgentReturnToPath,
} from "../../shared/features/agent-navigation";

function visibleNavigationControls(navigation: HTMLElement): HTMLElement[] {
  return Array.from(
    navigation.querySelectorAll<HTMLElement>(
      'a[href], button:not([disabled]), [tabindex]:not([tabindex="-1"])',
    ),
  ).filter(
    (control) =>
      control.closest("[hidden]") === null &&
      control.closest("[inert]") === null &&
      control.closest('[aria-hidden="true"]') === null,
  );
}

export function useNavDestinations() {
  const { pathname, search } = useLocation();
  const activeNavId = resolvePrimaryNavId(pathname);
  const agentReturnDescriptor =
    pathname === "/connections/software"
      ? agentReturnDescriptorFromSearch(search)
      : agentReturnDescriptorFromManagementSearch(search);

  const destinationFor = (item: PrimaryNavItem): string => {
    if (item.id === "connections") {
      return pathname !== "/connections/software" && agentReturnDescriptor
        ? softwareDestinationFromReturn(
            agentReturnDescriptor.agentId,
            agentReturnDescriptor.section,
          )
        : item.defaultRoute;
    }
    if (item.id === "knowledge" && agentReturnDescriptor) {
      return appendAgentReturnToPath(item.defaultRoute, agentReturnDescriptor);
    }
    return item.defaultRoute;
  };

  return { activeNavId, destinationFor };
}

export function handleNavigationKeyDown(
  event: KeyboardEvent<HTMLElement>,
  navigation: HTMLElement | null,
) {
  if (event.altKey || event.ctrlKey || event.metaKey) return;
  const target = event.target;
  if (!(target instanceof HTMLElement) || !navigation) return;
  if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) return;

  const controls = visibleNavigationControls(navigation);
  const currentIndex = controls.indexOf(target);
  if (currentIndex < 0 || controls.length === 0) return;

  event.preventDefault();
  if (event.key === "Home") {
    controls[0]?.focus();
    return;
  }
  if (event.key === "End") {
    controls.at(-1)?.focus();
    return;
  }
  const offset = event.key === "ArrowDown" ? 1 : -1;
  const nextIndex = (currentIndex + offset + controls.length) % controls.length;
  controls[nextIndex]?.focus();
}
