import { detectRuntime } from "./runtime";

export type ShortcutPlatform = "macos" | "windows" | "other";

export interface ShortcutNavigatorIdentity {
  platform?: string;
  userAgent?: string;
  userAgentData?: {
    platform?: string;
  };
}

export interface ShortcutPlatformScope {
  isTauri?: unknown;
  __TAURI_INTERNALS__?: unknown;
  navigator?: ShortcutNavigatorIdentity;
}

function matchPlatformHint(value: string | undefined): ShortcutPlatform | null {
  if (typeof value !== "string") return null;
  const normalized = value.trim().toLowerCase();
  if (!normalized) return null;
  if (/windows|win32|win64/.test(normalized)) {
    return "windows";
  }
  if (/macintosh|mac os|macintel|macos/.test(normalized)) {
    return "macos";
  }
  return null;
}

export function detectShortcutPlatformFromNavigator(
  navigatorIdentity?: ShortcutNavigatorIdentity,
): ShortcutPlatform {
  return (
    matchPlatformHint(navigatorIdentity?.userAgentData?.platform) ??
    matchPlatformHint(navigatorIdentity?.platform) ??
    matchPlatformHint(navigatorIdentity?.userAgent) ??
    "other"
  );
}

export function detectShortcutPlatform(
  scope?: ShortcutPlatformScope,
): ShortcutPlatform {
  if (scope !== undefined) {
    return detectShortcutPlatformFromNavigator(scope.navigator);
  }
  if (typeof detectRuntime === "function") {
    const runtime = detectRuntime();
    if (runtime.platform === "macos" || runtime.platform === "windows") {
      return runtime.platform;
    }
  }
  return detectShortcutPlatformFromNavigator(
    (globalThis as ShortcutPlatformScope).navigator,
  );
}

export function formatPrimaryShortcut(
  key: string,
  platform: ShortcutPlatform = detectShortcutPlatform(),
): string {
  const normalizedKey = key.trim().toUpperCase();
  return platform === "macos" ? `⌘${normalizedKey}` : `Ctrl+${normalizedKey}`;
}

export function formatQuitAppHint(
  platform: ShortcutPlatform = detectShortcutPlatform(),
): string {
  if (platform === "macos") return "（按 ⌘Q 退出）";
  if (platform === "windows") return "（从系统托盘退出）";
  return "";
}

export function matchesPrimaryShortcutModifier(
  event: Pick<KeyboardEvent, "metaKey" | "ctrlKey" | "altKey" | "shiftKey">,
  platform: ShortcutPlatform = detectShortcutPlatform(),
): boolean {
  if (event.altKey || event.shiftKey) return false;
  if (platform === "macos") {
    return event.metaKey && !event.ctrlKey;
  }
  return event.ctrlKey && !event.metaKey;
}
