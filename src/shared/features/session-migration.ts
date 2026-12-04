import * as z from "zod/mini";

// ─── Core Enums & Types ──────────────────────────────────────────

export type MessageKind = "userText" | "assistantFinal";
export const messageKindSchema = z.enum(["userText", "assistantFinal"]);

export type PathFamily = "posix" | "windows" | "unknown";
export const pathFamilySchema = z.enum(["posix", "windows", "unknown"]);

export type RestoreRequestKind = "defaultImport" | "saveAsNewCopy";
export const restoreRequestKindSchema = z.enum([
  "defaultImport",
  "saveAsNewCopy",
]);

export type RestoreStage =
  | "packageVerified"
  | "nativeWritePending"
  | "nativeWritten"
  | "nativeReadbackVerified"
  | "targetOpened"
  | "restartReadbackVerified"
  | "nextTurnRequestVerified"
  | "nextTurnReplyVerified"
  | "needsReconciliation"
  | "ambiguous"
  | "failed";

export const restoreStageSchema = z.enum([
  "packageVerified",
  "nativeWritePending",
  "nativeWritten",
  "nativeReadbackVerified",
  "targetOpened",
  "restartReadbackVerified",
  "nextTurnRequestVerified",
  "nextTurnReplyVerified",
  "needsReconciliation",
  "ambiguous",
  "failed",
]);

// ─── Identity & Messages ─────────────────────────────────────────

export interface OriginIdentity {
  originId: string;
  providerId: string;
  sessionId?: string;
  cliVersion?: string;
  storeFingerprint?: string;
}

export const originIdentitySchema = z.strictObject({
  originId: z.string(),
  providerId: z.string(),
  sessionId: z.optional(z.string()),
  cliVersion: z.optional(z.string()),
  storeFingerprint: z.optional(z.string()),
});

export interface MigratableMessage {
  seq: number;
  kind: MessageKind;
  text: string;
  ts?: number;
}

export const migratableMessageSchema = z.strictObject({
  seq: z.number(),
  kind: messageKindSchema,
  text: z.string(),
  ts: z.optional(z.number()),
});

export interface OmittedCounts {
  toolEvents: number;
  reasoningBlocks: number;
  commentaryMessages: number;
  attachments: number;
  runtimeInjections: number;
  unknownBlocks: number;
}

export const omittedCountsSchema = z.strictObject({
  toolEvents: z.number(),
  reasoningBlocks: z.number(),
  commentaryMessages: z.number(),
  attachments: z.number(),
  runtimeInjections: z.number(),
  unknownBlocks: z.number(),
});

export interface ExtractionReport {
  ruleId: string;
  ruleVerifiedVersions: string[];
  openUserMessages: number[];
  omitted: OmittedCounts;
  sourcePathFamily: PathFamily;
}

export const extractionReportSchema = z.strictObject({
  ruleId: z.string(),
  ruleVerifiedVersions: z.array(z.string()),
  openUserMessages: z.array(z.number()),
  omitted: omittedCountsSchema,
  sourcePathFamily: pathFamilySchema,
});

export interface MigratableSession {
  snapshotId: string;
  contentDigest: string;
  origin: OriginIdentity;
  title?: string;
  createdAt?: number;
  lastActiveAt?: number;
  workspaceLabel?: string;
  messages: MigratableMessage[];
  extraction: ExtractionReport;
}

export const migratableSessionSchema = z.strictObject({
  snapshotId: z.string(),
  contentDigest: z.string(),
  origin: originIdentitySchema,
  title: z.optional(z.string()),
  createdAt: z.optional(z.number()),
  lastActiveAt: z.optional(z.number()),
  workspaceLabel: z.optional(z.string()),
  messages: z.array(migratableMessageSchema),
  extraction: extractionReportSchema,
});

export interface SessionPackage {
  schema: string;
  exportedAt: number;
  exporter: {
    app: string;
    appVersion: string;
    platform: string;
  };
  sessions: MigratableSession[];
}

export const sessionPackageSchema = z.strictObject({
  schema: z.literal("fyagent.session.v1"),
  exportedAt: z.number(),
  exporter: z.strictObject({
    app: z.string(),
    appVersion: z.string(),
    platform: z.string(),
  }),
  sessions: z.array(migratableSessionSchema),
});

export interface UserAttestation {
  attestedAt: number;
  claimedStage: RestoreStage;
  note?: string;
}

export const userAttestationSchema = z.strictObject({
  attestedAt: z.number(),
  claimedStage: restoreStageSchema,
  note: z.optional(z.string()),
});

export interface MigrationErrorPayload {
  code: string;
  detail?: Record<string, unknown>;
}

export const migrationErrorPayloadSchema = z.strictObject({
  code: z.string(),
  detail: z.optional(z.record(z.string(), z.unknown())),
});

export interface RestoreRequest {
  packagePath: string;
  requestId: string;
  snapshotIds: string[];
  targetProviderId: string;
  targetWorkspace: string;
  requestKind: RestoreRequestKind;
}

export const restoreRequestSchema = z.strictObject({
  packagePath: z.string(),
  requestId: z.string(),
  snapshotIds: z.array(z.string()),
  targetProviderId: z.string(),
  targetWorkspace: z.string(),
  requestKind: restoreRequestKindSchema,
});

export interface RestoreAttempt {
  attemptId: string;
  requestId: string;
  snapshotId: string;
  requestKind: RestoreRequestKind;
  idempotencySlot?: string;
  contentDigest: string;
  origin: OriginIdentity;
  targetProviderId: string;
  targetStoreId: string;
  targetNativeNonce: string;
  targetNativeId?: string;
  targetWorkspace?: string;
  stage: RestoreStage;
  attemptCount: number;
  userAttestation: UserAttestation | null;
  lastError?: MigrationErrorPayload;
  createdAt: number;
  updatedAt: number;
}

export const restoreAttemptSchema = z.strictObject({
  attemptId: z.string(),
  requestId: z.string(),
  snapshotId: z.string(),
  requestKind: restoreRequestKindSchema,
  idempotencySlot: z.optional(z.string()),
  contentDigest: z.string(),
  origin: originIdentitySchema,
  targetProviderId: z.string(),
  targetStoreId: z.string(),
  targetNativeNonce: z.string(),
  targetNativeId: z.optional(z.string()),
  targetWorkspace: z.optional(z.string()),
  stage: restoreStageSchema,
  attemptCount: z.number(),
  userAttestation: z.nullable(userAttestationSchema),
  lastError: z.optional(migrationErrorPayloadSchema),
  createdAt: z.number(),
  updatedAt: z.number(),
});

export interface ExtractionRuleInfo {
  ruleId: string;
  verifiedVersions: string[];
}

export const extractionRuleInfoSchema = z.strictObject({
  ruleId: z.string(),
  verifiedVersions: z.array(z.string()),
});

export interface ReleaseCapability {
  providerId: string;
  extractionRule: ExtractionRuleInfo | null;
  writeStrategy: string | null;
  verifiedStages: Array<[RestoreStage, string[]]>;
}

export const releaseCapabilitySchema = z.strictObject({
  providerId: z.string(),
  extractionRule: z.nullable(extractionRuleInfoSchema),
  writeStrategy: z.nullable(z.string()),
  verifiedStages: z.array(z.tuple([restoreStageSchema, z.array(z.string())])),
});

export interface LocalProviderProbe {
  providerId: string;
  installed: boolean;
  detectedVersion?: string;
  extractionSupported: boolean;
  writeSupported: boolean;
  reasonCode?: string;
}

export const localProviderProbeSchema = z.strictObject({
  providerId: z.string(),
  installed: z.boolean(),
  detectedVersion: z.optional(z.string()),
  extractionSupported: z.boolean(),
  writeSupported: z.boolean(),
  reasonCode: z.optional(z.string()),
});

export interface SessionPackageExportResult {
  path: string;
  sessionCount: number;
  byteLen: number;
  packageFileDigest: string;
}

export const sessionPackageExportResultSchema = z.strictObject({
  path: z.string(),
  sessionCount: z.number(),
  byteLen: z.number(),
  packageFileDigest: z.string(),
});

export interface ReadSessionPackageResult {
  package: SessionPackage;
  attempts: RestoreAttempt[];
}

export const readSessionPackageResultSchema = z.strictObject({
  package: sessionPackageSchema,
  attempts: z.array(restoreAttemptSchema),
});

// ─── Browsing Existing Sessions ──────────────────────────────────

export interface SessionMeta {
  providerId: string;
  sessionId: string;
  title?: string;
  summary?: string;
  projectDir?: string | null;
  createdAt?: number;
  lastActiveAt?: number;
  sourcePath?: string;
  resumeCommand?: string;
}

export const sessionMetaSchema = z.strictObject({
  providerId: z.string(),
  sessionId: z.string(),
  title: z.optional(z.string()),
  summary: z.optional(z.string()),
  projectDir: z.optional(z.nullable(z.string())),
  createdAt: z.optional(z.number()),
  lastActiveAt: z.optional(z.number()),
  sourcePath: z.optional(z.string()),
  resumeCommand: z.optional(z.string()),
});

export interface SessionMessage {
  role: string;
  content: string;
  ts?: number;
}

// 阅读消息允许后端扩展字段；导入包和恢复请求仍使用各自的严格校验。
const sessionBlockProjectionSchema = z.object({
  type: z.string(),
  text: z.nullish(z.string()),
  rawName: z.optional(z.string()),
  title: z.optional(z.string()),
  preview: z.optional(z.string()),
  image: z.optional(z.object({ mediaType: z.string(), size: z.number() })),
});

// 与后端 session_manager::model::project_content 保持相同投影规则。
function projectSessionContent(
  blocks: z.infer<typeof sessionBlockProjectionSchema>[],
): string {
  return blocks
    .map((block) => {
      switch (block.type) {
        case "text":
        case "event":
          return block.text ?? "";
        case "tool_call":
          return `[Tool: ${block.rawName ?? ""}]${block.title ? ` ${block.title}` : ""}`;
        case "tool_result":
          return block.preview ?? "";
        case "image":
          return block.image
            ? `[Image: ${block.image.mediaType} ${block.image.size}]`
            : "";
        default:
          return "";
      }
    })
    .filter((part) => part.trim().length > 0)
    .join("\n\n");
}

export const sessionMessageSchema = z.pipe(
  z.object({
    role: z.string(),
    content: z.optional(z.string()),
    ts: z.optional(z.number()),
    blocks: z.optional(z.array(sessionBlockProjectionSchema)),
  }),
  z.transform(
    ({ role, content, ts, blocks }): SessionMessage => ({
      role,
      content: content ?? projectSessionContent(blocks ?? []),
      ...(ts === undefined ? {} : { ts }),
    }),
  ),
);

// ─── Feature Port Interface ──────────────────────────────────────

export interface SessionMigrationPort {
  listSessions(): Promise<SessionMeta[]>;
  getSessionMessages(
    providerId: string,
    sourcePath: string,
  ): Promise<SessionMessage[]>;
  previewSessionMigration(
    providerId: string,
    sourcePath: string,
  ): Promise<MigratableSession>;
  exportSessionPackage(
    items: Array<{ providerId: string; sourcePath: string }>,
    targetPath: string,
  ): Promise<SessionPackageExportResult>;
  readSessionPackage(path: string): Promise<ReadSessionPackageResult>;
  probeLocalProvider(providerId: string): Promise<LocalProviderProbe>;
  getReleaseCapabilityMatrix(): Promise<ReleaseCapability[]>;
  restoreSessionPackage(request: RestoreRequest): Promise<RestoreAttempt[]>;
  verifyNativeReadback(attemptId: string): Promise<RestoreAttempt>;
  listRestoreAttempts(): Promise<RestoreAttempt[]>;
  reconcileRestoreAttempts(): Promise<RestoreAttempt[]>;
  recordUserAttestation(
    attemptId: string,
    claimedStage: RestoreStage,
    note?: string,
  ): Promise<RestoreAttempt>;
  openRestoredSession(attemptId: string): Promise<boolean>;
  pickDirectory(defaultPath?: string): Promise<string | null>;
  pickPackageFile(): Promise<string | null>;
  pickExportPath(defaultName: string): Promise<string | null>;
}

// ─── Provider Definitions & Constants ────────────────────────────

export const SUPPORTED_PROVIDER_IDS = [
  "codex",
  "opencode",
  "hermes",
  "gemini",
  "claude",
  "grokbuild",
  "openclaw",
] as const;

export type SupportedProviderId = (typeof SUPPORTED_PROVIDER_IDS)[number];

export const PROVIDER_LABELS: Record<string, string> = {
  codex: "Codex",
  opencode: "OpenCode",
  hermes: "Hermes",
  gemini: "Gemini",
  claude: "Claude Code",
  grokbuild: "Grok",
  openclaw: "OpenClaw",
};

export const RESTORE_STAGE_LABELS: Record<RestoreStage, string> = {
  packageVerified: "迁移包已核验",
  nativeWritePending: "等待写入目标软件",
  nativeWritten: "已写入目标存储 · 待读回验证",
  nativeReadbackVerified: "目标存储读回核验通过",
  targetOpened: "已在目标软件中拉起",
  restartReadbackVerified: "目标软件重启读回验证通过",
  nextTurnRequestVerified: "下轮请求历史核验通过",
  nextTurnReplyVerified: "真实模型续聊回复验证通过",
  needsReconciliation: "写入结果尚未确认",
  ambiguous: "状态歧义",
  failed: "恢复失败",
};

// ─── Helpers: Strict Final-Only & Verification Validation ────────

export interface CanExportResult {
  allowed: boolean;
  reason?: string;
}

export type ExtractionCompatibilityMode = "verified" | "tolerant";

export interface SessionExtractionCompatibility {
  mode: ExtractionCompatibilityMode;
  cliVersion?: string;
  badgeText?: string;
  detailHint?: string;
}

function normalizeSemverVersion(raw?: string): string | undefined {
  if (!raw) return undefined;
  const trimmed = raw.trim();
  if (!trimmed) return undefined;
  const normalized = trimmed.replace(/^[vV]/, "");
  return /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$/.test(
    normalized,
  )
    ? normalized
    : undefined;
}

function stripSemverBuildMetadata(version: string): string {
  const plusIndex = version.indexOf("+");
  return plusIndex === -1 ? version : version.slice(0, plusIndex);
}

function versionMatchesVerifiedRequirement(
  version: string,
  requirement: string,
): boolean {
  const trimmed = requirement.trim();
  if (!trimmed) return false;
  const exact = trimmed.startsWith("=") ? trimmed.slice(1).trim() : trimmed;
  const normalizedReq = normalizeSemverVersion(exact);
  return (
    normalizedReq !== undefined &&
    stripSemverBuildMetadata(normalizedReq) ===
      stripSemverBuildMetadata(version)
  );
}

/**
 * Classifies whether a session matched a fixture-verified CLI version or was
 * extracted through Codex's tolerant structural compatibility path.
 *
 * Non-Codex providers only admit verified versions, and verified Codex
 * versions (e.g. 0.154.0, 0.166.0) never display a compatibility tag.
 */
export function getSessionExtractionCompatibility(
  session: MigratableSession | null | undefined,
): SessionExtractionCompatibility {
  if (!session || session.origin.providerId !== "codex") {
    return { mode: "verified" };
  }
  const normalizedVersion = normalizeSemverVersion(session.origin.cliVersion);
  const isVerified =
    normalizedVersion !== undefined &&
    session.extraction.ruleVerifiedVersions.some((requirement) =>
      versionMatchesVerifiedRequirement(normalizedVersion, requirement),
    );
  if (isVerified) {
    return {
      mode: "verified",
      cliVersion: normalizedVersion,
    };
  }
  return {
    mode: "tolerant",
    cliVersion: normalizedVersion,
    badgeText: normalizedVersion
      ? `兼容模式提取（CLI v${normalizedVersion}）`
      : "已按兼容规则提取（未记录版本）",
    detailHint: normalizedVersion
      ? `该会话来自 Codex v${normalizedVersion}，当前已按兼容规则提取问答原文；建议导出前确认预览内容。`
      : "该会话未记录 Codex 版本号，当前已按兼容规则提取问答原文；建议导出前确认预览内容。",
  };
}

/**
 * Performs structural validation on an extracted migratable session.
 * Checks for at least one user prompt. Indeterminate or unfinalized responses
 * are caught and blocked during preview extraction RPC or error payload handling;
 * trailing unanswered user messages are preserved per contract.
 */
export function canExportSession(session: MigratableSession): CanExportResult {
  // Ensure there are at least user messages
  const userMessages = session.messages.filter((m) => m.kind === "userText");
  if (userMessages.length === 0) {
    return {
      allowed: false,
      reason: "会话中未检测到用户提示词，无法构成有效问答包。",
    };
  }

  return { allowed: true };
}

/**
 * Builds a clean, human-readable pure text preview of the user prompts and
 * assistant final answers for UI preview, omitting any tool logs or runtime details.
 * Consecutive user messages are rendered sequentially in distinct incomplete turns.
 */
export function buildPureTextPreview(session: MigratableSession): string {
  const lines: string[] = [];
  lines.push(
    `来源软件: ${PROVIDER_LABELS[session.origin.providerId] ?? session.origin.providerId}`,
  );
  if (session.workspaceLabel) {
    lines.push(`工作区标签: ${session.workspaceLabel}`);
  }
  lines.push(
    `已剔除工具事件: ${session.extraction.omitted.toolEvents} 条, 思考块: ${session.extraction.omitted.reasoningBlocks} 个`,
  );
  lines.push("─".repeat(50));
  lines.push("");

  let currentTurn = 1;
  let pendingUserMsg: MigratableMessage | undefined;

  for (const msg of session.messages) {
    if (msg.kind === "userText") {
      if (pendingUserMsg) {
        lines.push(`【第 ${currentTurn} 轮 · 用户原始提示词（未完成轮次）】`);
        lines.push(pendingUserMsg.text);
        lines.push("");
        lines.push("─".repeat(40));
        lines.push("");
        currentTurn += 1;
      }
      pendingUserMsg = msg;
    } else if (msg.kind === "assistantFinal") {
      if (pendingUserMsg) {
        lines.push(`【第 ${currentTurn} 轮 · 用户原始提示词】`);
        lines.push(pendingUserMsg.text);
        lines.push("");
      }
      lines.push(`【第 ${currentTurn} 轮 · AI最终答复原文】`);
      lines.push(msg.text);
      lines.push("");
      lines.push("─".repeat(40));
      lines.push("");
      currentTurn += 1;
      pendingUserMsg = undefined;
    }
  }

  if (pendingUserMsg) {
    lines.push(`【第 ${currentTurn} 轮 · 用户原始提示词（未完成轮次）】`);
    lines.push(pendingUserMsg.text);
    lines.push("");
    lines.push("─".repeat(40));
    lines.push("");
  }

  return lines.join("\n");
}

/**
 * Generates a stable key for a session that avoids collisions across different
 * providers or source paths sharing identical session IDs.
 */
export function getSessionStableKey(session: {
  providerId: string;
  sourcePath?: string;
  sessionId: string;
}): string {
  return `${session.providerId}::${session.sourcePath || ""}::${session.sessionId}`;
}

/**
 * Extracts the parent directory of an exported package path, preserving root
 * boundaries (`/` for `/package.json`, `D:\` for `D:\package.json`).
 */
export function getParentDirectory(filePath: string): string {
  const trimmed = filePath.trim();
  if (!trimmed) return "";
  if (/^[/\\]+$/.test(trimmed)) return trimmed[0];
  if (/^[A-Za-z]:[/\\]+$/.test(trimmed)) {
    return `${trimmed.slice(0, 2)}${trimmed[2]}`;
  }

  const normalized = trimmed.replace(/[/\\]+$/, "");
  const lastSlash = Math.max(
    normalized.lastIndexOf("/"),
    normalized.lastIndexOf("\\"),
  );
  if (lastSlash < 0) return normalized;
  if (lastSlash === 0) return normalized[0];
  if (lastSlash === 2 && /^[A-Za-z]:[/\\]/.test(normalized)) {
    return normalized.slice(0, 3);
  }
  return normalized.slice(0, lastSlash);
}

/**
 * Computes a deterministic binding key for a restore confirmation action.
 * If user parameters do not change, the exact same requestId must be reused for idempotency.
 * Note: packageDigest is excluded because selected snapshotIds already uniquely cover content.
 */
export function computeRestoreBindingKey(params: {
  packagePath: string;
  packageDigest?: string;
  targetProviderId: string;
  snapshotIds: string[];
  targetWorkspace: string;
  requestKind: RestoreRequestKind;
}): string {
  const sortedIds = [...params.snapshotIds].sort().join(",");
  return [
    params.packagePath.trim(),
    params.targetProviderId,
    sortedIds,
    params.targetWorkspace.trim(),
    params.requestKind,
  ].join("::");
}

export interface ParsedMigrationError {
  code: string;
  message: string;
  detail?: string;
}

const ERROR_CODE_MESSAGES: Record<string, string> = {
  sourceUnreadable:
    "无法读取源会话或迁移包，请检查文件是否存在、可读且使用有效 UTF-8 编码",
  sourceTooLarge: "源会话文件超过读取上限",
  extractionRuleUnavailable: "当前客户端没有可用的会话提取规则",
  extractionRuleVersionMismatch: "当前客户端版本未通过会话提取验证",
  finalAnswerIndeterminate: "无法确定最终答复，已阻止整包导出",
  runtimeInjectionUnclassified: "会话包含未能分类的运行内容，已阻止提取",
  packageSchemaUnsupported: "迁移包版本不受支持，请使用当前支持的会话包",
  packageUnknownField: "迁移包包含未知字段，已拒绝解析",
  packageMalformed: "迁移包格式、编码或内容校验未通过",
  packageTooLarge: "迁移包超过读取上限",
  jsonTooDeep: "迁移包嵌套层级超过上限",
  messageTooLarge: "会话消息超过大小上限",
  tooManyMessages: "会话消息数量超过上限",
  sessionTooLarge: "会话内容超过大小上限",
  tooManySessions: "迁移包会话数量超过上限",
  identityFieldInvalid: "迁移包的会话身份字段无效",
  packageWriteFailed: "无法保存迁移包，请检查保存位置与权限",
  capabilityProbeFailed: "无法核验目标客户端的恢复能力，请重新探测",
  targetStoreUnidentified: "目标存储身份尚未确认，已拒绝恢复",
  providerMismatch: "会话来源与目标客户端不一致，已拒绝恢复",
  targetDirectoryNotFound: "目标工作区目录不存在，请重新选择",
  nativeImportFailed: "目标客户端导入调用失败，请核对恢复记录",
  nativeProtocolFailed: "目标客户端协议调用失败，请核对恢复记录",
  nativeReadbackMismatch: "目标存储读回内容与会话快照不一致",
  sourceSnapshotConflict: "来源已有不同快照的恢复记录，请先核对已有记录",
  idempotencySlotTaken: "该会话已有恢复记录，请先核对已有记录",
  reconciliationRequired: "恢复结果尚未确认，请核对恢复记录",
  ambiguousNativeMatch: "目标会话映射存在歧义，请核对恢复记录",
  receiptStoreFailed: "无法读写导入记录，当前操作结果需进一步核对",
  attemptNotFound: "未找到指定的恢复记录",
  providerVersionUnsupported: "当前客户端版本尚未支持恢复迁移",
  provider_version_unsupported: "当前客户端版本尚未支持恢复迁移",
  unsupportedProvider: "不支持的客户端软件",
  unsupported_provider: "不支持的客户端软件",
  sessionNotFound: "未找到指定的本地会话",
  session_not_found: "未找到指定的本地会话",
  packageCorrupt: "迁移包数据损坏或格式不正确",
  invalidPackage: "迁移包校验失败，缺少必要字段",
  package_corrupted: "迁移包数据损坏",
  nativeWriteFailed: "写入目标软件本地存储失败",
  native_write_failed: "写入目标软件本地存储失败",
  readbackMismatch: "目标存储读回数据与迁移包不一致",
  readback_mismatch: "目标存储读回数据与迁移包不一致",
  idempotencyConflict: "当前恢复请求正在处理或已存在相同绑定",
  idempotency_conflict: "当前恢复请求正在处理或已存在相同绑定",
  needsReconciliation: "写入结果尚未确认，请核对恢复记录",
  needs_reconciliation: "写入结果尚未确认，请核对恢复记录",
  database_locked: "目标数据库正在被占用，请先关闭目标客户端",
  permission_denied: "文件系统权限不足，无法读写目标路径",
  workspace_not_found: "指定的工作区目录不存在",
  probeError: "探测本地客户端状态异常，请检查客户端配置",
  probe_error: "探测本地客户端状态异常，请检查客户端配置",
  probeFailed: "探测本地客户端状态失败",
  probe_failed: "探测本地客户端状态失败",
  providerNotInstalled: "本地未安装该客户端",
  provider_not_installed: "本地未安装该客户端",
};

const SAFE_SOURCE_UNREADABLE_EXACT_REASONS: ReadonlyMap<string, string> =
  new Map([
    [
      "会话中没有可提取的完整问答，需要一条用户提问和随后的最终回复。",
      "会话中没有可提取的完整问答，需要一条用户提问和随后的最终回复。",
    ],
    [
      "无法确认提问和最终回复属于同一轮，不能将不同轮次导出为一组问答。",
      "无法确认提问和最终回复属于同一轮，不能将不同轮次导出为一组问答。",
    ],
    ["会话文件为空", "会话文件为空，没有可导出的问答内容。"],
    [
      "会话文件应以唯一的 session_meta 会话头开头",
      "会话文件应以唯一的 session_meta 会话头开头。",
    ],
    ["会话头缺少有效的 payload 对象", "会话头缺少有效的 payload 对象。"],
    [
      "no user or final-answer message survived extraction",
      "会话中没有可提取的用户提问或最终答复。",
    ],
    ["session not found", "源存储中未找到该会话记录。"],
    ["orphaned native parts", "源存储存在孤立消息片段，结构不完整。"],
  ]);

const SAFE_INDETERMINATE_EXACT_REASONS: ReadonlySet<string> = new Set([
  "记录了最终回复事件，但找不到与之匹配的完整回复正文",
  "记录缺少有效的 payload 对象",
  "无法识别记录类型，或事件缺少 type 字段",
  "用户消息的来源标记无法识别或相互冲突",
  "用户消息的 content_item_kinds 必须为非空列表",
  "用户消息的逐块 provenance 无法识别或相互冲突",
  "用户消息的逐块 provenance 数量不匹配或格式损坏",
  "用户消息的 content_item_kinds 与逐块 provenance 冲突",
  "用户消息缺少可验证的来源标记 content_item_kinds",
  "用户消息缺少有效的 input_text 正文块",
  "最终回复缺少有效的 output_text 正文块",
  "缺少回复阶段 phase，无法确认最终回复",
  "用户消息事件缺少轮次 ID",
  "用户消息事件缺少内容列表",
  "用户消息事件缺少文本内容",
  "用户消息事件包含未知内容类型",
  "记录了用户消息事件，但找不到同一轮匹配的真实用户正文",
  "已完成事件缺少有效的 item.type",
  "助手消息事件缺少轮次 ID",
  "同一轮出现重复的开始事件",
  "同一轮出现重复的结束事件",
  "助手消息事件缺少消息 ID",
  "同一轮的助手消息事件 ID 重复",
  "同一轮出现多个相同 ID 的助手回复正文",
  "助手消息事件包含无法识别的回复阶段",
  "助手回复正文与同一消息事件的内容不一致",
  "助手回复正文和同一消息事件的阶段不一致",
  "助手消息事件与正文顺序不符合本轮记录",
  "记录了助手消息事件，但找不到同一轮同一消息 ID 的完整回复正文",
  "轮次结束事件记录了助手消息，但同轮回复正文缺失或内容不匹配",
  "同一轮存在多个与结束事件相同的正文，无法确认最终回复",
]);

function formatSafeDetailReason(
  code: string,
  detail: unknown,
): string | undefined {
  if (typeof detail !== "object" || detail === null) {
    return undefined;
  }
  const rawReason = (detail as Record<string, unknown>).reason;
  if (typeof rawReason !== "string") {
    return undefined;
  }
  const reason = rawReason.trim();
  if (!reason) {
    return undefined;
  }

  if (code === "sourceUnreadable") {
    const exact = SAFE_SOURCE_UNREADABLE_EXACT_REASONS.get(reason);
    if (exact) {
      return exact;
    }
    const malformedLine = reason.match(/^JSONL 第 (\d+) 行格式错误/);
    if (malformedLine) {
      return `会话文件 JSONL 第 ${malformedLine[1]} 行格式错误，请检查 JSON 语法或重复字段。`;
    }
    const badTimestampLine = reason.match(/^JSONL 第 (\d+) 行的时间戳无效/);
    if (badTimestampLine) {
      return `会话文件 JSONL 第 ${badTimestampLine[1]} 行的时间戳无效。`;
    }
    const unreadableLine = reason.match(/^无法读取 JSONL 第 (\d+) 行/);
    if (unreadableLine) {
      return `无法读取会话文件 JSONL 第 ${unreadableLine[1]} 行，请检查文件编码与完整性。`;
    }
    if (reason.startsWith("无法解压 Codex 会话")) {
      return "无法解压压缩格式的 Codex 会话文件，请检查文件是否完整。";
    }
    const headerField = reason.match(
      /^会话头的 (id|cli_version) 必须为非空字符串$/,
    );
    if (headerField) {
      return `会话头的 ${headerField[1]} 必须为非空字符串。`;
    }
    return undefined;
  }

  if (code === "finalAnswerIndeterminate") {
    if (SAFE_INDETERMINATE_EXACT_REASONS.has(reason)) {
      return `${ERROR_CODE_MESSAGES.finalAnswerIndeterminate}（${reason}）`;
    }
    if (reason.startsWith("无法识别的回复记录类型")) {
      return `${ERROR_CODE_MESSAGES.finalAnswerIndeterminate}（包含无法识别的回复记录类型）`;
    }
    if (reason.startsWith("无法识别的消息角色")) {
      return `${ERROR_CODE_MESSAGES.finalAnswerIndeterminate}（包含无法识别的消息角色）`;
    }
    if (reason.startsWith("无法识别的回复阶段")) {
      return `${ERROR_CODE_MESSAGES.finalAnswerIndeterminate}（包含无法识别的回复阶段）`;
    }
    return undefined;
  }

  return undefined;
}

/**
 * Parses structured error payloads or JSON strings from native Tauri IPC
 * into clean, user-friendly Chinese messages without raw internal JSON or jargon.
 */
export function parseMigrationError(err: unknown): ParsedMigrationError {
  if (!err) {
    return { code: "unknown", message: "未知错误" };
  }

  let rawObj: unknown = err;

  if (typeof err === "string") {
    const trimmed = err.trim();
    if (
      (trimmed.startsWith("{") && trimmed.endsWith("}")) ||
      (trimmed.startsWith("[") && trimmed.endsWith("]"))
    ) {
      try {
        rawObj = JSON.parse(trimmed);
      } catch {
        // Not valid JSON, keep as raw string
      }
    }
  } else if (err instanceof Error) {
    const trimmed = err.message.trim();
    if (trimmed.startsWith("{") && trimmed.endsWith("}")) {
      try {
        rawObj = JSON.parse(trimmed);
      } catch {
        rawObj = { message: err.message };
      }
    } else {
      rawObj = { message: err.message };
    }
  }

  if (typeof rawObj === "object" && rawObj !== null) {
    const rec = rawObj as Record<string, unknown>;
    const code =
      typeof rec.code === "string"
        ? rec.code
        : typeof rec.reasonCode === "string"
          ? rec.reasonCode
          : typeof rec.error === "string"
            ? rec.error
            : "error";

    let detailStr: string | undefined;
    if (typeof rec.detail === "string") {
      detailStr = rec.detail;
    } else if (typeof rec.detail === "object" && rec.detail !== null) {
      detailStr = JSON.stringify(rec.detail);
    }

    const knownMessage = Object.prototype.hasOwnProperty.call(
      ERROR_CODE_MESSAGES,
      code,
    )
      ? ERROR_CODE_MESSAGES[code]
      : undefined;
    const safeDetailMessage = knownMessage
      ? formatSafeDetailReason(code, rec.detail)
      : undefined;
    return {
      code: knownMessage ? code : "unknown",
      message:
        safeDetailMessage ||
        knownMessage ||
        "会话操作未完成，请检查当前状态后重试或核对恢复记录",
      detail: detailStr,
    };
  }

  return {
    code: "unknown",
    message: "会话操作未完成，请检查当前状态后重试或核对恢复记录",
  };
}

/**
 * Pure check whether a local provider probe allows session restore.
 */
export function isProviderRestoreSupported(probe?: LocalProviderProbe): {
  supported: boolean;
  reason?: string;
} {
  if (!probe) {
    return { supported: false, reason: "尚未探测到该客户端的安装状态" };
  }
  if (
    !probe.installed &&
    probe.reasonCode &&
    probe.reasonCode !== "providerNotInstalled"
  ) {
    return {
      supported: false,
      reason: parseMigrationError({ code: probe.reasonCode }).message,
    };
  }
  if (!probe.installed) {
    return { supported: false, reason: "本地未安装该客户端" };
  }
  // Native writeSupported already includes the writer's verified-version gate.
  // Extraction diagnostics must not veto importing an already validated package.
  if (!probe.writeSupported) {
    if (
      probe.providerId === "codex" &&
      probe.reasonCode === "targetStoreUnidentified"
    ) {
      return {
        supported: false,
        reason:
          "尚未确认 Codex 的本地存储。请在当前账号下启动 Codex，完成首次初始化后重新打开导入。",
      };
    }
    return {
      supported: false,
      reason:
        probe.reasonCode && !probe.reasonCode.startsWith("extractionRule")
          ? parseMigrationError({ code: probe.reasonCode }).message
          : "当前版本尚未支持会话写入恢复",
    };
  }
  return { supported: true };
}

export type RestoreResultKind =
  | "none"
  | "empty"
  | "cleanSuccess"
  | "needsReconciliation"
  | "failed"
  | "ambiguous"
  | "pending";

export interface RestoreClassification {
  kind: RestoreResultKind;
  isAllCleanSuccess: boolean;
  hasFailed: boolean;
  hasReconciliation: boolean;
  hasAmbiguous: boolean;
  hasPending: boolean;
  bannerTone: "success" | "error" | "warning" | "info";
  summaryTitle: string;
  summaryDescription: string;
}

/**
 * Classifies a set of restore attempts into unified status categories,
 * ensuring empty receipts fail-closed rather than falsely reporting success.
 */
export function classifyRestoreResults(
  attempts: RestoreAttempt[] | null | undefined,
  options?: { hasIncompleteSelection?: boolean; canRetryBatch?: boolean },
): RestoreClassification {
  if (!attempts) {
    return {
      kind: "none",
      isAllCleanSuccess: false,
      hasFailed: false,
      hasReconciliation: false,
      hasAmbiguous: false,
      hasPending: false,
      bannerTone: "info",
      summaryTitle: "",
      summaryDescription: "",
    };
  }

  if (options?.hasIncompleteSelection && attempts.length > 0) {
    return {
      kind: "needsReconciliation",
      isAllCleanSuccess: false,
      hasFailed: true,
      hasReconciliation: true,
      hasAmbiguous: false,
      hasPending: false,
      bannerTone: "error",
      summaryTitle: "尚未收到完整导入结果",
      summaryDescription:
        "部分所选会话尚未返回导入结果，请点击「重新核对导入结果」并检查目标会话列表，不要重复创建副本。",
    };
  }

  if (attempts.length === 0) {
    return {
      kind: "empty",
      isAllCleanSuccess: false,
      hasFailed: true,
      hasReconciliation: false,
      hasAmbiguous: false,
      hasPending: false,
      bannerTone: "error",
      summaryTitle: "暂无导入记录",
      summaryDescription:
        "尚未收到导入记录，请点击「重新核对导入结果」并检查目标会话列表，不要重复创建副本。",
    };
  }

  const hasReconciliation = attempts.some(
    (a) => a.stage === "needsReconciliation",
  );
  const hasFailed = attempts.some((a) => a.stage === "failed");
  const hasAmbiguous = attempts.some((a) => a.stage === "ambiguous");
  const hasPending = attempts.some(
    (a) =>
      a.stage === "nativeWritePending" ||
      a.stage === "packageVerified" ||
      a.stage === "nativeWritten",
  );

  const isAllCleanSuccess =
    !hasReconciliation &&
    !hasFailed &&
    !hasAmbiguous &&
    !hasPending &&
    attempts.length > 0 &&
    attempts.every(
      (a) =>
        a.stage === "nativeReadbackVerified" ||
        a.stage === "targetOpened" ||
        a.stage === "restartReadbackVerified" ||
        a.stage === "nextTurnRequestVerified" ||
        a.stage === "nextTurnReplyVerified",
    );

  if (isAllCleanSuccess) {
    return {
      kind: "cleanSuccess",
      isAllCleanSuccess: true,
      hasFailed: false,
      hasReconciliation: false,
      hasAmbiguous: false,
      hasPending: false,
      bannerTone: "success",
      summaryTitle: "恢复执行完成",
      summaryDescription: `已在目标软件中核对 ${attempts.length} 个会话的完整历史，可以打开后继续对话。`,
    };
  }

  if (hasReconciliation) {
    return {
      kind: "needsReconciliation",
      isAllCleanSuccess: false,
      hasFailed: false,
      hasReconciliation: true,
      hasAmbiguous,
      hasPending,
      bannerTone: "error",
      summaryTitle: "写入结果尚未确认",
      summaryDescription:
        "目前无法确认目标软件是否完整保存了会话，禁止盲目重试。请先核对恢复记录。",
    };
  }

  if (hasFailed) {
    return {
      kind: "failed",
      isAllCleanSuccess: false,
      hasFailed: true,
      hasReconciliation: false,
      hasAmbiguous,
      hasPending,
      bannerTone: "error",
      summaryTitle: "恢复未完全成功",
      summaryDescription: options?.canRetryBatch
        ? "所选会话均未写入目标位置，可直接点击「重试同一恢复」重新执行。"
        : "有会话未完成恢复。请逐项核对阶段与写入范围，保留已完成的记录，不要重新提交整个批次。",
    };
  }

  if (hasAmbiguous) {
    return {
      kind: "ambiguous",
      isAllCleanSuccess: false,
      hasFailed: false,
      hasReconciliation: false,
      hasAmbiguous: true,
      hasPending,
      bannerTone: "warning",
      summaryTitle: "恢复操作待确认",
      summaryDescription:
        "恢复状态未完全确认，请勿重复提交，建议前往目标客户端核对或查看历史记录。",
    };
  }

  return {
    kind: "pending",
    isAllCleanSuccess: false,
    hasFailed: false,
    hasReconciliation: false,
    hasAmbiguous: false,
    hasPending: true,
    bannerTone: "warning",
    summaryTitle: attempts.some((a) => a.stage === "nativeWritten")
      ? "已写入，待读回验证"
      : "恢复处理中",
    summaryDescription: attempts.some((a) => a.stage === "nativeWritten")
      ? "目标软件尚未确认完整历史。请在恢复记录中核验后继续对话。"
      : "恢复操作尚未完成，请查看恢复记录，不要重复创建副本。",
  };
}
