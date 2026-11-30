export type UpdateSourceMode = "auto" | "official" | "custom";

export type AppUpdateStatus =
  | "idle"
  | "upToDate"
  | "checking"
  | "available"
  | "downloading"
  | "verifying"
  | "readyToInstall"
  | "error";

export type UpdateChannel = "ghProxy" | "githubOfficial" | "customMirror";

export type UpdaterErrorStage =
  | "check"
  | "download"
  | "verify"
  | "apply"
  | "cache";

export interface UpdaterCacheInfo {
  totalBytes: number;
  fileCount: number;
  downloadsBytes: number;
  hasPartialDownload: boolean;
  hasVerifiedInstaller: boolean;
}

export interface AppUpdateStateSnapshot {
  status: AppUpdateStatus;
  requestRevision: number;
  currentVersion: string;
  platform: string;
  architecture: string;
  sourceMode: UpdateSourceMode;
  customMirrorUrl: string | null;
  startupCheckUpdate: boolean;
  skippedVersion: string | null;
  hasChecked: boolean;
  checkedAt: string | null;
  latestVersion: string | null;
  releaseTag: string | null;
  publishedAt: string | null;
  releaseNotes: string | null;
  assetName: string | null;
  assetSizeBytes: number | null;
  assetSha256: string | null;
  activeChannel: UpdateChannel | null;
  activeChannelLabel: string | null;
  downloadedBytes: number;
  totalBytes: number | null;
  progressPercent: number | null;
  speedBytesPerSec: number | null;
  verifiedFilePath: string | null;
  errorStage: UpdaterErrorStage | null;
  errorCode: string | null;
  errorMessage: string | null;
  cacheInfo: UpdaterCacheInfo;
}

export interface CheckAppUpdateOptions {
  manual?: boolean | null;
  sourceMode?: UpdateSourceMode | null;
  customMirrorUrl?: string | null;
  requestRevision?: number | null;
}

export interface DownloadAppUpdateOptions {
  sourceMode?: UpdateSourceMode | null;
  customMirrorUrl?: string | null;
  requestRevision?: number | null;
}

export type ApplyAppUpdateAction = "install" | "openDmg" | "revealInFinder";

export interface ApplyAppUpdateOptions {
  action?: ApplyAppUpdateAction | null;
  requestId?: string;
  confirmationToken?: string;
}

export type ApplyAppUpdateOutcome =
  | "handoffScheduled"
  | "openedDmg"
  | "revealedInFinder"
  | "confirmationRequired";

export interface ApplyAppUpdateResult {
  outcome: ApplyAppUpdateOutcome;
  message?: string;
  activeJobSummary?: string;
}

export interface AppUpdaterPort {
  isSupported: boolean;
  getState(): Promise<AppUpdateStateSnapshot>;
  checkForUpdate(
    options?: CheckAppUpdateOptions,
  ): Promise<AppUpdateStateSnapshot>;
  skipVersion(version?: string): Promise<AppUpdateStateSnapshot>;
  downloadUpdate(
    options?: DownloadAppUpdateOptions,
  ): Promise<AppUpdateStateSnapshot>;
  cancelDownload(): Promise<AppUpdateStateSnapshot>;
  applyUpdate(options?: ApplyAppUpdateOptions): Promise<ApplyAppUpdateResult>;
  getCacheInfo(): Promise<UpdaterCacheInfo>;
  clearCache(): Promise<UpdaterCacheInfo>;
  subscribe(
    listener: (snapshot: AppUpdateStateSnapshot) => void,
  ): Promise<() => void>;
}

export function createIdleUpdaterSnapshot(): AppUpdateStateSnapshot {
  return {
    status: "idle",
    requestRevision: 0,
    currentVersion: "",
    platform: "",
    architecture: "",
    sourceMode: "auto",
    customMirrorUrl: null,
    startupCheckUpdate: true,
    skippedVersion: null,
    hasChecked: false,
    checkedAt: null,
    latestVersion: null,
    releaseTag: null,
    publishedAt: null,
    releaseNotes: null,
    assetName: null,
    assetSizeBytes: null,
    assetSha256: null,
    activeChannel: null,
    activeChannelLabel: null,
    downloadedBytes: 0,
    totalBytes: null,
    progressPercent: null,
    speedBytesPerSec: null,
    verifiedFilePath: null,
    errorStage: null,
    errorCode: null,
    errorMessage: null,
    cacheInfo: {
      totalBytes: 0,
      fileCount: 0,
      downloadsBytes: 0,
      hasPartialDownload: false,
      hasVerifiedInstaller: false,
    },
  };
}
