import { type FocusEvent, useCallback, useEffect, useRef } from "react";

// The scroll owner can change at a breakpoint. Re-resolve it after layout,
// without moving focus. Stop at the first scroll owner for form controls.
export function revealField(
  field: HTMLElement,
  scope: HTMLElement,
  stickyHeader?: Element | null,
) {
  for (let pane = field.parentElement; pane; pane = pane.parentElement) {
    if (
      pane.scrollHeight <= pane.clientHeight ||
      !["auto", "scroll"].includes(getComputedStyle(pane).overflowY)
    )
      continue;
    const box = field.getBoundingClientRect();
    if (!box.height || box.height > pane.clientHeight) return;
    const start = pane.getBoundingClientRect().top + pane.clientTop;
    const bottom = start + pane.clientHeight;
    const top =
      pane === scope && stickyHeader
        ? Math.max(start, stickyHeader.getBoundingClientRect().bottom)
        : start;
    if (box.top < top) pane.scrollTop += Math.floor(box.top - top) - 4;
    else if (box.bottom > bottom)
      pane.scrollTop += Math.ceil(box.bottom - bottom) + 4;
    // A table can also be clipped by the page when the viewport shrinks.
    if (pane !== scope || !stickyHeader) return;
  }
}

export function useVisibleFocus(
  reveal: (field: HTMLElement, scope: HTMLElement) => void = revealField,
) {
  const cleanup = useRef<() => void>();
  const stop = useCallback(() => {
    cleanup.current?.();
    cleanup.current = undefined;
  }, []);
  useEffect(() => stop, [stop]);
  function onFocusCapture({ target, currentTarget }: FocusEvent<HTMLElement>) {
    if (!currentTarget.contains(target)) return;
    stop();
    let frame: number | undefined;
    function schedule() {
      if (frame !== undefined) return;
      frame = window.requestAnimationFrame(() => {
        frame = undefined;
        if (document.activeElement === target && currentTarget.contains(target))
          reveal(target, currentTarget);
      });
    }
    // Only watch the focused branch. Ordinary scrolling must stay user-owned.
    const observer =
      typeof ResizeObserver === "undefined"
        ? undefined
        : new ResizeObserver(schedule);
    for (
      let element: HTMLElement | null = target;
      element;
      element = element.parentElement
    ) {
      observer?.observe(element);
      if (element === currentTarget) break;
    }
    window.addEventListener("resize", schedule);
    cleanup.current = () => {
      if (frame !== undefined) window.cancelAnimationFrame(frame);
      observer?.disconnect();
      window.removeEventListener("resize", schedule);
    };
    schedule();
  }
  return { onFocusCapture, onBlurCapture: stop };
}
