import { getCurrentWebview } from "@tauri-apps/api/webview";

export type NativeFileDropEvent =
  | { type: "enter"; paths: string[] }
  | { type: "over" }
  | { type: "drop"; paths: string[] }
  | { type: "leave" };

/**
 * Subscribes to Tauri v2 native webview drag-and-drop events.
 * Gracefully degrades to a no-op outside a live Tauri webview (browser / test mocks).
 */
export function subscribeTauriFileDrop(
  onEvent: (event: NativeFileDropEvent) => void,
): () => void {
  if (typeof window === "undefined" || !("__TAURI_INTERNALS__" in window)) {
    return () => {};
  }

  let disposed = false;
  let unlisten: (() => void) | null = null;

  try {
    const webview = getCurrentWebview();
    if (!webview || typeof webview.onDragDropEvent !== "function") {
      return () => {};
    }

    void webview
      .onDragDropEvent((event) => {
        if (disposed) return;
        const payload = event.payload;
        if (payload.type === "enter") {
          onEvent({ type: "enter", paths: payload.paths });
        } else if (payload.type === "over") {
          onEvent({ type: "over" });
        } else if (payload.type === "drop") {
          onEvent({ type: "drop", paths: payload.paths });
        } else if (payload.type === "leave") {
          onEvent({ type: "leave" });
        }
      })
      .then((fn) => {
        if (disposed) {
          fn();
        } else {
          unlisten = fn;
        }
      })
      .catch(() => {
        // Fallback silently to HTML5 drag-and-drop when native webview event listener is unavailable.
      });
  } catch {
    return () => {};
  }

  return () => {
    disposed = true;
    unlisten?.();
    unlisten = null;
  };
}
