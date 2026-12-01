import { afterEach, describe, expect, it, vi } from "vitest";

import {
  formatPrimaryShortcut,
  formatQuitAppHint,
  isWindowsOrLinuxShortcutPlatform,
} from "@/shared/platform/shortcuts";

describe("platform shortcut formatting", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("renders Ctrl+ shortcuts and tray quit hint on Windows", () => {
    vi.spyOn(window.navigator, "platform", "get").mockReturnValue("Win32");
    expect(isWindowsOrLinuxShortcutPlatform()).toBe(true);
    expect(formatPrimaryShortcut("i")).toBe("Ctrl+I");
    expect(formatPrimaryShortcut("e")).toBe("Ctrl+E");
    expect(formatQuitAppHint()).toContain("托盘");
    expect(formatQuitAppHint()).not.toContain("⌘");
  });

  it("renders command glyph shortcuts on macOS", () => {
    vi.spyOn(window.navigator, "platform", "get").mockReturnValue("MacIntel");
    expect(isWindowsOrLinuxShortcutPlatform()).toBe(false);
    expect(formatPrimaryShortcut("i")).toBe("⌘I");
    expect(formatPrimaryShortcut("e")).toBe("⌘E");
    expect(formatQuitAppHint()).toContain("⌘Q");
  });
});
