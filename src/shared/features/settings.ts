import type { UpdateSourceMode } from "./app-updater-contract";

export type { GlobalProxyConfig } from "../../domain/configuration/types/proxy";

export type FeatureSettings = Record<string, unknown> & {
  updateSourceMode?: UpdateSourceMode;
  customUpdateMirrorUrl?: string;
  startupCheckUpdate?: boolean;
  codexExperienceEnabled?: boolean;
  skippedVersion?: string;
  skillSyncMethod?: "auto" | "symlink" | "copy";
  skillStorageLocation?: "fyagent" | "unified";
};
