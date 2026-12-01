export function isWindowsShortcutPlatform(): boolean {
  if (typeof navigator === "undefined") return false;
  const nav = navigator as Navigator & {
    userAgentData?: { platform?: string };
  };
  const platform = (
    nav.userAgentData?.platform ||
    nav.platform ||
    nav.userAgent ||
    ""
  ).toLowerCase();
  if (!platform) return false;
  if (platform.includes("mac") || platform.includes("darwin")) return false;
  return platform.includes("win");
}

export function formatPrimaryShortcut(key: string): string {
  const normalized = key.toUpperCase();
  return isWindowsShortcutPlatform() ? `Ctrl+${normalized}` : `⌘${normalized}`;
}

export function formatQuitAppHint(): string {
  return isWindowsShortcutPlatform()
    ? "从系统托盘完全退出后重新打开"
    : "按 ⌘Q 完全退出后重新打开";
}
