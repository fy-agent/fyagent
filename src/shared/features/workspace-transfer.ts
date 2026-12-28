import type { BatchSetupTargetId } from "./models";

export const WORKSPACE_PACK_EXTENSION = ".fyagent-pack";

export const WORKSPACE_PACK_EXPORT_ERROR_CODES = [
  "workspace_pack_overwrite_confirmation_required",
  "workspace_pack_export_failed",
  "workspace_pack_export_unknown",
] as const;
export type WorkspacePackExportErrorCode =
  (typeof WORKSPACE_PACK_EXPORT_ERROR_CODES)[number];

const KNOWN_EXPORT_VALIDATION_MESSAGES = [
  "请先选择迁移包保存路径",
  "包含 API Key 或 MCP 凭证导出时必须设置加密口令（至少 6 位）",
] as const;

export class WorkspacePackExportError extends Error {
  constructor(
    readonly code: WorkspacePackExportErrorCode,
    readonly safeValidationMessage?: string,
    readonly suggestedFileName?: string,
  ) {
    super(code);
    this.name = "WorkspacePackExportError";
  }
}

function extractPathBasename(filePath: string): string {
  const trimmed = filePath.trim().replace(/[\\/]+$/u, "");
  const separatorIndex = Math.max(
    trimmed.lastIndexOf("/"),
    trimmed.lastIndexOf("\\"),
  );
  return separatorIndex >= 0 ? trimmed.slice(separatorIndex + 1) : trimmed;
}

/**
 * Aligns with Rust `Path::extension()` semantics:
 * a dotfile named exactly `.fyagent-pack` has no stem before the leading dot,
 * so `Path::extension()` returns `None` and Rust appends `.fyagent-pack`.
 */
export function hasWorkspacePackExtension(filePath: string): boolean {
  const base = extractPathBasename(filePath);
  if (!base.toLowerCase().endsWith(WORKSPACE_PACK_EXTENSION)) {
    return false;
  }
  return base.length > WORKSPACE_PACK_EXTENSION.length;
}

export function ensureWorkspacePackExtension(filePath: string): string {
  const trimmed = filePath.trim();
  if (!trimmed) return trimmed;
  return hasWorkspacePackExtension(trimmed)
    ? trimmed
    : `${trimmed}${WORKSPACE_PACK_EXTENSION}`;
}

export function normalizeExportPathKey(filePath: string): string {
  const canonical = ensureWorkspacePackExtension(filePath).replace(/\\/gu, "/");
  return /^[A-Za-z]:\//u.test(canonical) ? canonical.toLowerCase() : canonical;
}

export function normalizeWorkspacePackDefaultName(defaultName: string): string {
  const trimmed = defaultName.trim();
  const hasControl = [...trimmed].some((char) => {
    const code = char.codePointAt(0) ?? 0;
    return code <= 0x1f || (code >= 0x7f && code <= 0x9f);
  });
  if (
    !trimmed ||
    hasControl ||
    trimmed.includes("/") ||
    trimmed.includes("\\") ||
    trimmed.includes(":") ||
    trimmed === "." ||
    trimmed === ".." ||
    trimmed.toLowerCase() === WORKSPACE_PACK_EXTENSION
  ) {
    return `fyagent-workspace${WORKSPACE_PACK_EXTENSION}`;
  }
  const withExt = ensureWorkspacePackExtension(trimmed);
  if (withExt.length > 200 || !hasWorkspacePackExtension(withExt)) {
    return `fyagent-workspace${WORKSPACE_PACK_EXTENSION}`;
  }
  return withExt;
}

function isNonNegativeSafeInteger(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

function isPlainRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export function parseWorkspacePackExportOutcome(
  value: unknown,
): WorkspacePackExportOutcome | null {
  if (!isPlainRecord(value)) return null;
  if (
    typeof value.path !== "string" ||
    value.path.trim().length === 0 ||
    typeof value.packId !== "string" ||
    value.packId.trim().length === 0 ||
    !isNonNegativeSafeInteger(value.compressedBytes) ||
    !isNonNegativeSafeInteger(value.uncompressedBytes) ||
    typeof value.fileSha256 !== "string" ||
    value.fileSha256.trim().length === 0 ||
    typeof value.hasEncryptedSecrets !== "boolean" ||
    !isPlainRecord(value.counts) ||
    !Array.isArray(value.warnings) ||
    !value.warnings.every((item) => typeof item === "string")
  ) {
    return null;
  }
  const counts = value.counts;
  if (
    !isNonNegativeSafeInteger(counts.models) ||
    !isNonNegativeSafeInteger(counts.customTemplates) ||
    !isNonNegativeSafeInteger(counts.mcpServers) ||
    !isNonNegativeSafeInteger(counts.prompts) ||
    !isNonNegativeSafeInteger(counts.skills) ||
    !isNonNegativeSafeInteger(counts.sessionsIncluded) ||
    !isNonNegativeSafeInteger(counts.sessionsExcluded)
  ) {
    return null;
  }
  return {
    path: value.path,
    packId: value.packId,
    compressedBytes: value.compressedBytes,
    uncompressedBytes: value.uncompressedBytes,
    fileSha256: value.fileSha256,
    hasEncryptedSecrets: value.hasEncryptedSecrets,
    counts: {
      models: counts.models,
      customTemplates: counts.customTemplates,
      mcpServers: counts.mcpServers,
      prompts: counts.prompts,
      skills: counts.skills,
      sessionsIncluded: counts.sessionsIncluded,
      sessionsExcluded: counts.sessionsExcluded,
    },
    warnings: value.warnings,
  };
}

export function classifyWorkspacePackExportError(error: unknown): {
  code: WorkspacePackExportErrorCode;
  safeValidationMessage?: string;
  suggestedFileName?: string;
} {
  if (
    isPlainRecord(error) &&
    error.code === "workspace_pack_overwrite_confirmation_required"
  ) {
    const name = error.suggestedFileName;
    if (
      typeof name === "string" &&
      name.endsWith(WORKSPACE_PACK_EXTENSION) &&
      normalizeWorkspacePackDefaultName(name) === name
    ) {
      return { code: error.code, suggestedFileName: name };
    }
    return { code: error.code };
  }
  if (error instanceof WorkspacePackExportError) {
    return {
      code: error.code,
      ...(error.safeValidationMessage
        ? { safeValidationMessage: error.safeValidationMessage }
        : {}),
    };
  }
  const raw =
    typeof error === "string"
      ? error.trim()
      : error instanceof Error
        ? error.message.trim()
        : "";
  if (
    raw === "workspace_pack_overwrite_confirmation_required" ||
    raw === "workspace_pack_export_failed" ||
    raw === "workspace_pack_export_unknown"
  ) {
    return { code: raw };
  }
  const knownValidation = KNOWN_EXPORT_VALIDATION_MESSAGES.find(
    (item) => item === raw,
  );
  if (knownValidation) {
    return {
      code: "workspace_pack_export_failed",
      safeValidationMessage: knownValidation,
    };
  }
  return { code: "workspace_pack_export_unknown" };
}

export type SessionProjectionMode = "full_dialogue" | "compact_context";

export interface PackSectionCounts {
  models: number;
  customTemplates: number;
  mcpServers: number;
  prompts: number;
  skills: number;
  sessionsIncluded: number;
  sessionsExcluded: number;
}

export interface WorkspacePackExportOptions {
  includeModels: boolean;
  includeCustomTemplates: boolean;
  includeMcp: boolean;
  includePrompts: boolean;
  includeSkills: boolean;
  includeSessions: boolean;
  includeApiKeys: boolean;
  sessionMode: SessionProjectionMode;
  sessionMaxAgeDays?: number | null;
  sessionMaxCount?: number | null;
}

export interface WorkspacePackExportRequest {
  targetPath: string;
  options: WorkspacePackExportOptions;
  passphrase?: string | null;
}

export interface WorkspacePackBudgetBreakdown {
  modelsBytes: number;
  templatesBytes: number;
  mcpBytes: number;
  promptsBytes: number;
  skillsBytes: number;
  sessionsBytes: number;
  totalUncompressedBytes: number;
  estimatedCompressedBytes: number;
  softWarningBytes: number;
  hardLimitBytes: number;
  withinHardLimit: boolean;
}

export interface WorkspacePackExportPreview {
  counts: PackSectionCounts;
  apiKeyCount: number;
  breakdown: WorkspacePackBudgetBreakdown;
  warnings: string[];
}

export interface WorkspacePackExportOutcome {
  path: string;
  packId: string;
  compressedBytes: number;
  uncompressedBytes: number;
  fileSha256: string;
  hasEncryptedSecrets: boolean;
  counts: PackSectionCounts;
  warnings: string[];
}

export interface WorkspacePackManifest {
  schema: string;
  packId: string;
  exportedAt: number;
  appVersion: string;
  platform: string;
  hasEncryptedSecrets: boolean;
  sessionProjectionMode: SessionProjectionMode;
  payloadSha256: string;
  uncompressedBytes: number;
  compressedBytes: number;
  budgetLimitBytes: number;
  counts: PackSectionCounts;
  warnings: string[];
}

export interface WorkspacePackInspectRequest {
  path: string;
  passphrase?: string | null;
}

export interface WorkspacePackImportPreview {
  path: string;
  manifest: WorkspacePackManifest;
  secretsLocked: boolean;
  decryptedApiKeyTargets: BatchSetupTargetId[];
  modelTargets: BatchSetupTargetId[];
  strictSessionCount: number;
  portableSessionCount: number;
  warnings: string[];
}

export interface WorkspacePackImportRequest {
  path: string;
  passphrase?: string | null;
  importModels: boolean;
  importCustomTemplates: boolean;
  importMcp: boolean;
  importPrompts: boolean;
  importSkills: boolean;
  importSessions: boolean;
}

export interface WorkspacePackImportOutcome {
  modelsApplied: number;
  modelsSkipped: number;
  templatesImported: number;
  mcpImported: number;
  promptsImported: number;
  skillsImported: number;
  sessionsArchived: number;
  sessionArchiveDir?: string;
  nativeSessionPackagePath?: string;
  warnings: string[];
}

export interface SshHostEntry {
  alias: string;
  hostName?: string;
  user?: string;
  port?: number;
  identityFile?: string;
}

export interface SshTargetSpec {
  host: string;
  user?: string | null;
  port?: number | null;
  identityFile?: string | null;
}

export type SshHostKeyTrustStatus =
  | "known"
  | "unknown_first_time"
  | "probe_failed";

export interface SshHostKeyFingerprint {
  algorithm: string;
  fingerprintSha256: string;
}

export interface SshHostKeyCheck {
  status: SshHostKeyTrustStatus;
  lookupHost: string;
  fingerprints?: SshHostKeyFingerprint[];
  message?: string;
}

export interface SshHostKeyConfirmation {
  confirmed: boolean;
  expectedFingerprints: string[];
}

export interface SshConnectionTestResult {
  ok: boolean;
  remoteHome?: string;
  message: string;
  hostKey?: SshHostKeyCheck;
}

export type RemoteFileCategory =
  | "model_config"
  | "mcp_config"
  | "global_prompt"
  | "skill_file";

export type RemotePushFileAction = "create" | "update" | "unknown";

export interface RemotePushSelection {
  includeModels: boolean;
  includeMcp: boolean;
  includePrompts: boolean;
  includeSkills: boolean;
  modelTargets?: BatchSetupTargetId[];
}

export interface RemotePathMapping {
  homeRoot?: string | null;
  claudeDir?: string | null;
  codexDir?: string | null;
  opencodeDir?: string | null;
  ompDir?: string | null;
}

export interface SshPushProfile {
  id: string;
  name: string;
  host: string;
  user?: string;
  port?: number;
  identityFile?: string;
  pathMapping: RemotePathMapping;
  updatedAt: number;
}

export interface SaveSshPushProfileRequest {
  id?: string;
  name: string;
  host: string;
  user?: string | null;
  port?: number | null;
  identityFile?: string | null;
  pathMapping?: RemotePathMapping | null;
}

export interface WslDistroEntry {
  name: string;
  state: string;
  version: number;
  isDefault: boolean;
}

export interface WslEnvironmentStatus {
  supported: boolean;
  available: boolean;
  distros: WslDistroEntry[];
  message?: string;
}

export interface WslSyncRequest {
  distro: string;
  selection: RemotePushSelection;
  pathMapping?: RemotePathMapping | null;
}

export interface RemotePushRequest {
  target: SshTargetSpec;
  selection: RemotePushSelection;
  pathMapping?: RemotePathMapping | null;
  hostKeyConfirmation?: SshHostKeyConfirmation | null;
}

export interface RemotePushFilePreview {
  remotePath: string;
  category: RemoteFileCategory;
  bytes: number;
  mode: string;
  containsSecret: boolean;
  action: RemotePushFileAction;
  summary?: string;
}

export interface RemotePushPreviewResult {
  destination: string;
  remoteHome?: string;
  reachable: boolean;
  files: RemotePushFilePreview[];
  totalBytes: number;
  warnings: string[];
  hostKey?: SshHostKeyCheck;
}

export interface RemotePushFileOutcome {
  remotePath: string;
  ok: boolean;
  action: string;
  message: string;
}

export interface RemotePushApplyResult {
  ok: boolean;
  backupDir: string;
  outcomes: RemotePushFileOutcome[];
  warnings: string[];
}

export interface WorkspaceTransferPort {
  pickExportPath(defaultName: string): Promise<string | null>;
  pickImportFile(): Promise<string | null>;
  previewExport(
    options: WorkspacePackExportOptions,
  ): Promise<WorkspacePackExportPreview>;
  exportPack(
    request: WorkspacePackExportRequest,
  ): Promise<WorkspacePackExportOutcome>;
  inspectPack(
    request: WorkspacePackInspectRequest,
  ): Promise<WorkspacePackImportPreview>;
  applyImport(
    request: WorkspacePackImportRequest,
  ): Promise<WorkspacePackImportOutcome>;
  listSshHosts(): Promise<SshHostEntry[]>;
  testSshTarget(target: SshTargetSpec): Promise<SshConnectionTestResult>;
  previewSshPush(request: RemotePushRequest): Promise<RemotePushPreviewResult>;
  applySshPush(request: RemotePushRequest): Promise<RemotePushApplyResult>;
  listSshPushProfiles(): Promise<SshPushProfile[]>;
  saveSshPushProfile(
    request: SaveSshPushProfileRequest,
  ): Promise<SshPushProfile>;
  deleteSshPushProfile(id: string): Promise<boolean>;
  listWslDistros(): Promise<WslEnvironmentStatus>;
  previewWslSync(request: WslSyncRequest): Promise<RemotePushPreviewResult>;
  applyWslSync(request: WslSyncRequest): Promise<RemotePushApplyResult>;
}
