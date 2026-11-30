import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import * as z from "zod/mini";

import type { AppUpdaterPort } from "../../features/app-updater";

const count = z.int().check(z.minimum(0));
const text = z.nullable(z.string());
const cache = z.strictObject({
  totalBytes: count,
  fileCount: count,
  downloadsBytes: count,
  hasPartialDownload: z.boolean(),
  hasVerifiedInstaller: z.boolean(),
});
const snapshot = z.strictObject({
  status: z.enum([
    "idle",
    "upToDate",
    "checking",
    "available",
    "downloading",
    "verifying",
    "readyToInstall",
    "error",
  ]),
  requestRevision: count,
  currentVersion: z.string(),
  platform: z.string(),
  architecture: z.string(),
  sourceMode: z.enum(["auto", "official", "custom"]),
  customMirrorUrl: text,
  startupCheckUpdate: z.boolean(),
  skippedVersion: text,
  hasChecked: z.boolean(),
  checkedAt: text,
  latestVersion: text,
  releaseTag: text,
  publishedAt: text,
  releaseNotes: text,
  assetName: text,
  assetSizeBytes: z.nullable(count),
  assetSha256: text,
  activeChannel: z.nullable(
    z.enum(["ghProxy", "githubOfficial", "customMirror"]),
  ),
  activeChannelLabel: text,
  downloadedBytes: count,
  totalBytes: z.nullable(count),
  progressPercent: z.nullable(z.number().check(z.minimum(0), z.maximum(100))),
  speedBytesPerSec: z.nullable(count),
  verifiedFilePath: text,
  errorStage: z.nullable(
    z.enum(["check", "download", "verify", "apply", "cache"]),
  ),
  errorCode: text,
  errorMessage: text,
  cacheInfo: cache,
});
const applyResult = z.strictObject({
  outcome: z.enum([
    "handoffScheduled",
    "openedDmg",
    "revealedInFinder",
    "confirmationRequired",
  ]),
  message: z.optional(z.string()),
  activeJobSummary: z.optional(z.string()),
});

export const appUpdaterPort: AppUpdaterPort = {
  isSupported: true,
  getState: async () => snapshot.parse(await invoke("get_app_update_state")),
  checkForUpdate: async (options) =>
    snapshot.parse(await invoke("check_app_update", { options })),
  skipVersion: async (version) =>
    snapshot.parse(await invoke("skip_app_update_version", { version })),
  downloadUpdate: async (options) =>
    snapshot.parse(await invoke("download_app_update", { options })),
  cancelDownload: async () =>
    snapshot.parse(await invoke("cancel_app_update_download")),
  applyUpdate: async (options) =>
    applyResult.parse(await invoke("apply_app_update", { options })),
  getCacheInfo: async () => cache.parse(await invoke("get_updater_cache_info")),
  clearCache: async () => cache.parse(await invoke("clear_updater_cache")),
  subscribe: (listener) =>
    listen<unknown>("app-updater-state", ({ payload }) => {
      const parsed = snapshot.safeParse(payload);
      if (parsed.success) listener(parsed.data);
    }),
};
