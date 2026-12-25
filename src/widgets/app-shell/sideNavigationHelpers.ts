import { useState, type KeyboardEvent } from "react";
import { useLocation } from "react-router-dom";

import {
  resolvePrimaryNavId,
  resolveLegacyRoute,
  type PrimaryNavItem,
} from "../../shared/config/navigation";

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
  // Keep an editor draft mounted across module changes. A click on the
  // active module itself always returns to the overview.
  const [lastEditor, setLastEditor] = useState<string | null>(null);
  if (pathname === "/connections/sources/models") {
    const candidate = resolveLegacyRoute("/models", search);
    const editor = candidate?.startsWith("/connections/sources/models?target=")
      ? candidate
      : null;
    if (lastEditor !== editor) setLastEditor(editor);
  } else if (activeNavId === "connections" && lastEditor) {
    setLastEditor(null);
  }
  const destinationFor = (item: PrimaryNavItem): string =>
    item.id === "connections" && activeNavId !== item.id && lastEditor
      ? lastEditor
      : item.defaultRoute;
  return { activeNavId, destinationFor };
}

export function handleNavigationKeyDown(
  event: KeyboardEvent<HTMLElement>,
  navigation: HTMLElement | null,
) {
  if (event.altKey || event.ctrlKey || event.metaKey) return;
  const target = event.target;
  if (!(target instanceof HTMLElement) || !navigation) return;
  if (
    ![
      "ArrowDown",
      "ArrowUp",
      "ArrowRight",
      "ArrowLeft",
      "Home",
      "End",
    ].includes(event.key)
  )
    return;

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
  const offset =
    event.key === "ArrowDown" || event.key === "ArrowRight" ? 1 : -1;
  const nextIndex = (currentIndex + offset + controls.length) % controls.length;
  controls[nextIndex]?.focus();
}
