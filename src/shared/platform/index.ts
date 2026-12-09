export { signalFrontendReady } from "./lifecycle";
export {
  detectNativePlatform,
  detectRuntime,
  shouldShowMacOverlayDragStrip,
} from "./runtime";
export {
  detectShortcutPlatform,
  detectShortcutPlatformFromNavigator,
  formatPrimaryShortcut,
  formatQuitAppHint,
  matchesPrimaryShortcutModifier,
  type ShortcutNavigatorIdentity,
  type ShortcutPlatform,
  type ShortcutPlatformScope,
} from "./shortcuts";
export type { RuntimeEnvironment, WindowPlatform } from "./types";
