export function isWindowsOrLinuxShortcutPlatform(): boolean {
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
  return (
    platform.includes("win") ||
    platform.includes("linux") ||
    platform.includes("x11")
  );
}

export function formatPrimaryShortcut(key: string): string {
  const normalized = key.toUpperCase();
  return isWindowsOrLinuxShortcutPlatform()
    ? `Ctrl+${normalized}`
    : `⌘${normalized}`;
}

export function formatQuitAppHint(): string {
  return isWindowsOrLinuxShortcutPlatform()
    ? "从系统托盘完全退出后重新打开"
    : "按 ⌘Q 完全退出后重新打开";
}
