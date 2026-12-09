import { describe, expect, it } from "vitest";

import {
  detectShortcutPlatform,
  detectShortcutPlatformFromNavigator,
  formatPrimaryShortcut,
  formatQuitAppHint,
  matchesPrimaryShortcutModifier,
} from "@/shared/platform/shortcuts";

describe("Cross-platform shortcut formatting", () => {
  it("detects Windows and macOS from userAgentData, platform, and userAgent hints", () => {
    expect(
      detectShortcutPlatform({
        navigator: { userAgentData: { platform: "Windows" } },
      }),
    ).toBe("windows");
    expect(
      detectShortcutPlatform({
        navigator: { userAgentData: { platform: "macOS" } },
      }),
    ).toBe("macos");
    expect(
      detectShortcutPlatform({
        navigator: { platform: "Win32" },
      }),
    ).toBe("windows");
    expect(
      detectShortcutPlatform({
        navigator: { platform: "MacIntel" },
      }),
    ).toBe("macos");
    expect(
      detectShortcutPlatform({
        navigator: {
          userAgent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64)",
        },
      }),
    ).toBe("windows");
    expect(
      detectShortcutPlatform({
        navigator: {
          userAgent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)",
        },
      }),
    ).toBe("macos");
    expect(
      detectShortcutPlatform({
        navigator: {
          userAgent: "Mozilla/5.0 (FyAgentTestOS)",
        },
      }),
    ).toBe("other");
  });

  it("prioritizes userAgentData.platform over legacy platform and userAgent fields", () => {
    expect(
      detectShortcutPlatformFromNavigator({
        userAgentData: { platform: "Windows" },
        platform: "MacIntel",
        userAgent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)",
      }),
    ).toBe("windows");
    expect(
      detectShortcutPlatformFromNavigator({
        userAgentData: { platform: "macOS" },
        platform: "Win32",
        userAgent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64)",
      }),
    ).toBe("macos");
  });

  it("formats primary shortcuts without Mac symbols on Windows and other platforms", () => {
    expect(formatPrimaryShortcut("I", "macos")).toBe("⌘I");
    expect(formatPrimaryShortcut("e", "macos")).toBe("⌘E");

    expect(formatPrimaryShortcut("I", "windows")).toBe("Ctrl+I");
    expect(formatPrimaryShortcut("e", "windows")).toBe("Ctrl+E");
    expect(formatPrimaryShortcut("I", "windows")).not.toContain("⌘");

    expect(formatPrimaryShortcut("I", "other")).toBe("Ctrl+I");
    expect(formatPrimaryShortcut("E", "other")).toBe("Ctrl+E");
  });

  it("formats desktop quit guidance per platform without leaking ⌘Q onto Windows", () => {
    expect(formatQuitAppHint("macos")).toBe("（按 ⌘Q 退出）");
    expect(formatQuitAppHint("windows")).toBe("（从系统托盘退出）");
    expect(formatQuitAppHint("windows")).not.toContain("⌘");
    expect(formatQuitAppHint("other")).toBe("");
  });

  it("matches only the platform primary modifier and rejects combined Ctrl+Meta chords", () => {
    expect(
      matchesPrimaryShortcutModifier(
        { metaKey: true, ctrlKey: false, altKey: false, shiftKey: false },
        "macos",
      ),
    ).toBe(true);
    expect(
      matchesPrimaryShortcutModifier(
        { metaKey: true, ctrlKey: true, altKey: false, shiftKey: false },
        "macos",
      ),
    ).toBe(false);
    expect(
      matchesPrimaryShortcutModifier(
        { metaKey: false, ctrlKey: true, altKey: false, shiftKey: false },
        "macos",
      ),
    ).toBe(false);

    expect(
      matchesPrimaryShortcutModifier(
        { metaKey: false, ctrlKey: true, altKey: false, shiftKey: false },
        "windows",
      ),
    ).toBe(true);
    expect(
      matchesPrimaryShortcutModifier(
        { metaKey: true, ctrlKey: true, altKey: false, shiftKey: false },
        "windows",
      ),
    ).toBe(false);
    expect(
      matchesPrimaryShortcutModifier(
        { metaKey: true, ctrlKey: false, altKey: false, shiftKey: false },
        "windows",
      ),
    ).toBe(false);
    expect(
      matchesPrimaryShortcutModifier(
        { metaKey: false, ctrlKey: true, altKey: true, shiftKey: false },
        "other",
      ),
    ).toBe(false);
    expect(
      matchesPrimaryShortcutModifier(
        { metaKey: false, ctrlKey: true, altKey: false, shiftKey: true },
        "other",
      ),
    ).toBe(false);
  });
});
