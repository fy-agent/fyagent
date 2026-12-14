export interface BillingIdentity {
  kind: "personal" | "team" | "enterprise";
  orgId: string;
  billingEntity: string;
  region: string;
  complianceDomain: string;
}

export interface BackupSource {
  id: string;
  name: string;
  origin: string;
  model: string;
  revision: string;
}

export interface BackupParty {
  id: string;
  revision: string;
  billing: BillingIdentity;
  fixedUsdMicros: number;
}

export interface BackupPolicy {
  primary: BackupParty;
  backup: BackupParty;
  capUsdMicros: number;
  expiresAtMs: number;
  scope: "codex_plain_text";
  confirmed: boolean;
}

export interface BackupAttempt {
  id: string;
  version: string;
  atMs: number;
  primaryId: string;
  backupId: string;
  reservedUsdMicros: number;
  outcome: "unknown" | "received" | "rejected" | "not_sent";
}

export interface BackupOverview {
  version: string | null;
  policy: BackupPolicy | null;
  usedUsdMicros: number;
  sources: BackupSource[];
  activeId: string | null;
  eligible: boolean;
  attempts: BackupAttempt[];
}

export interface ByokBackupPort {
  read(): Promise<BackupOverview>;
  update(request: {
    expectedVersion: string | null;
    policy: BackupPolicy | null;
  }): Promise<BackupOverview>;
}

export const BYOK_BACKUP_SCOPE = "codex_plain_text" as const;
export const USD_MICROS_PER_USD = 1_000_000;
export const MAX_USD_MICROS = 10_000_000_000;
export const MAX_USD_DECIMALS = 6;
export const BILLING_FIELD_MIN_LENGTH = 1;
export const BILLING_FIELD_MAX_LENGTH = 80;
export const MAX_EXPIRY_WINDOW_MS = 30 * 24 * 60 * 60 * 1000;

export const BILLING_KIND_OPTIONS: ReadonlyArray<{
  readonly value: BillingIdentity["kind"];
  readonly label: string;
}> = [
  { value: "personal", label: "个人（Personal）" },
  { value: "team", label: "团队（Team）" },
  { value: "enterprise", label: "企业（Enterprise）" },
];

export const BILLING_KIND_LABELS: Readonly<
  Record<BillingIdentity["kind"], string>
> = {
  personal: "个人",
  team: "团队",
  enterprise: "企业",
};

export const ATTEMPT_OUTCOME_META: Readonly<
  Record<
    BackupAttempt["outcome"],
    {
      readonly label: string;
      readonly tone: "ok" | "neutral" | "warning" | "danger";
    }
  >
> = {
  received: { label: "已收到响应", tone: "ok" },
  not_sent: { label: "未发送（已中止）", tone: "neutral" },
  rejected: { label: "已拒绝切换", tone: "warning" },
  unknown: { label: "结果未知（已停止）", tone: "danger" },
};

export const BYOK_BACKUP_ERRORS = {
  readFailed: "暂时无法读取备用容灾状态，请稍后重新检查。",
  invalidOverview:
    "读取到的备用容灾状态格式异常，已暂停保存与撤销。请稍后重新检查。",
  saveUnconfirmedReadFailed:
    "保存请求已发出，但重新检查最新状态失败。为避免覆盖现有配置，已暂停保存与撤销，请先检查当前状态。",
  revokeUnconfirmedReadFailed:
    "撤销请求已发出，但重新检查最新状态失败。为避免覆盖现有配置，已暂停保存与撤销，请先检查当前状态。",
  updateFailedReadFailed:
    "操作结果无法确认，且重新检查当前状态失败。为避免覆盖现有配置，已暂停保存与撤销，请先检查当前状态。",
  updateFailedVersionChanged:
    "上次提交未收到确认响应，重新检查发现配置版本已更新。系统未自动重新提交，请核对下方最新状态。",
  updateFailedUnchanged:
    "本次操作未生效，当前版本与配置未变化。系统未自动重试，请核对信息后再决定是否提交。",
  saveMismatch:
    "提交后重新检查发现当前生效配置与本次填写不一致。系统未自动重新提交，请核对下方最新状态。",
  revokeMismatch:
    "撤销后重新检查发现授权仍存在或版本已变化。系统未自动重新提交，请核对下方最新状态。",
} as const;

export interface BillingDraft {
  kind: "" | BillingIdentity["kind"];
  orgId: string;
  billingEntity: string;
  region: string;
  complianceDomain: string;
}

export interface ByokBackupDraft {
  backupId: string;
  primaryBilling: BillingDraft;
  backupBilling: BillingDraft;
  primaryFixedUsd: string;
  backupFixedUsd: string;
  capUsd: string;
  expiresAtInput: string;
}

export type ByokBackupFieldKey =
  | "backupId"
  | "primaryKind"
  | "primaryOrgId"
  | "primaryBillingEntity"
  | "primaryRegion"
  | "primaryComplianceDomain"
  | "primaryFixedUsd"
  | "backupKind"
  | "backupOrgId"
  | "backupBillingEntity"
  | "backupRegion"
  | "backupComplianceDomain"
  | "backupFixedUsd"
  | "capUsd"
  | "expiresAtInput"
  | "consent";

export interface ByokBackupValidationResult {
  readonly ok: boolean;
  readonly policy: BackupPolicy | null;
  readonly primarySource: BackupSource | null;
  readonly backupSource: BackupSource | null;
  readonly primaryMicros: number | null;
  readonly backupMicros: number | null;
  readonly capMicros: number | null;
  readonly capBelowBackupWarning: boolean;
  readonly blockerError: string | null;
  readonly fieldErrors: Readonly<Partial<Record<ByokBackupFieldKey, string>>>;
  readonly mismatchErrors: readonly string[];
}

const BILLING_KINDS = new Set<BillingIdentity["kind"]>([
  "personal",
  "team",
  "enterprise",
]);
const ATTEMPT_OUTCOMES = new Set<BackupAttempt["outcome"]>([
  "unknown",
  "received",
  "rejected",
  "not_sent",
]);
const CONTROL_CHAR_RE = /\p{Cc}/u;
const USD_PATTERN = /^(\d+)(?:\.(\d+))?$/;
const LOCAL_DATE_TIME_PATTERN =
  /^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2})(?::(\d{2}))?$/;

export function createEmptyBillingDraft(): BillingDraft {
  return {
    kind: "",
    orgId: "",
    billingEntity: "",
    region: "",
    complianceDomain: "",
  };
}

export function createEmptyByokBackupDraft(): ByokBackupDraft {
  return {
    backupId: "",
    primaryBilling: createEmptyBillingDraft(),
    backupBilling: createEmptyBillingDraft(),
    primaryFixedUsd: "",
    backupFixedUsd: "",
    capUsd: "",
    expiresAtInput: "",
  };
}

function isPlainRecord(value: unknown): value is Record<string, unknown> {
  if (value === null || typeof value !== "object" || Array.isArray(value)) {
    return false;
  }
  const proto: unknown = Object.getPrototypeOf(value);
  return proto === Object.prototype || proto === null;
}

export function isOpaqueNonEmptyString(value: unknown): value is string {
  return (
    typeof value === "string" && value.length > 0 && value.trim().length > 0
  );
}

export function isBillingKind(
  value: unknown,
): value is BillingIdentity["kind"] {
  return (
    typeof value === "string" &&
    BILLING_KINDS.has(value as BillingIdentity["kind"])
  );
}

function isAttemptOutcome(value: unknown): value is BackupAttempt["outcome"] {
  return (
    typeof value === "string" &&
    ATTEMPT_OUTCOMES.has(value as BackupAttempt["outcome"])
  );
}

export function validateBillingTextField(
  raw: string,
  fieldLabel: string,
): { ok: true; value: string } | { ok: false; error: string } {
  if (CONTROL_CHAR_RE.test(raw)) {
    return { ok: false, error: `${fieldLabel}不能包含控制字符` };
  }
  const trimmed = raw.trim();
  if (trimmed.length < BILLING_FIELD_MIN_LENGTH) {
    return { ok: false, error: `请填写${fieldLabel}` };
  }
  if (Array.from(trimmed).length > BILLING_FIELD_MAX_LENGTH) {
    return {
      ok: false,
      error: `${fieldLabel}不能超过 ${BILLING_FIELD_MAX_LENGTH} 个字符`,
    };
  }
  return { ok: true, value: trimmed };
}

export function parseUsdToMicros(
  raw: string,
  fieldLabel: string,
): { ok: true; micros: number } | { ok: false; error: string } {
  const trimmed = raw.trim();
  if (!trimmed) {
    return { ok: false, error: `请填写${fieldLabel}` };
  }
  if (trimmed.startsWith("-")) {
    return { ok: false, error: `${fieldLabel}必须大于 0 美元` };
  }
  const match = USD_PATTERN.exec(trimmed);
  if (!match) {
    return {
      ok: false,
      error: `${fieldLabel}格式无效，请输入最多 ${MAX_USD_DECIMALS} 位小数的正数美元`,
    };
  }
  const [, intRaw, fracRaw = ""] = match;
  if (fracRaw.length > MAX_USD_DECIMALS) {
    return {
      ok: false,
      error: `${fieldLabel}最多支持 ${MAX_USD_DECIMALS} 位小数`,
    };
  }
  const intNormalized = intRaw.replace(/^0+(?=\d)/, "");
  if (intNormalized.length > 5) {
    return { ok: false, error: `${fieldLabel}不能超过 10000 美元` };
  }
  const intValue = Number(intNormalized);
  const fracValue = Number(fracRaw.padEnd(MAX_USD_DECIMALS, "0"));
  const micros = intValue * USD_MICROS_PER_USD + fracValue;
  if (!Number.isSafeInteger(micros) || micros <= 0) {
    return { ok: false, error: `${fieldLabel}必须大于 0 美元` };
  }
  if (micros > MAX_USD_MICROS) {
    return { ok: false, error: `${fieldLabel}不能超过 10000 美元` };
  }
  return { ok: true, micros };
}

export function formatUsdMicros(micros: number): string {
  if (!Number.isFinite(micros)) return "$0.00";
  const sign = micros < 0 ? "-" : "";
  const abs = Math.abs(Math.trunc(micros));
  const whole = Math.floor(abs / USD_MICROS_PER_USD);
  const rem = abs % USD_MICROS_PER_USD;
  const trimmedFrac = String(rem)
    .padStart(MAX_USD_DECIMALS, "0")
    .replace(/0+$/, "");
  const frac =
    trimmedFrac.length < 2 ? trimmedFrac.padEnd(2, "0") : trimmedFrac;
  return `${sign}$${whole}.${frac}`;
}

export function formatUsdMicrosDifference(
  primaryMicros: number,
  backupMicros: number,
): string {
  const delta = backupMicros - primaryMicros;
  if (delta === 0) {
    return "与主来源单价相同（差额 $0.00）";
  }
  if (delta > 0) {
    return `备用来源单次高于主来源 +${formatUsdMicros(delta)}`;
  }
  return `备用来源单次低于主来源 -${formatUsdMicros(-delta)}`;
}

function pad2(value: number): string {
  return String(value).padStart(2, "0");
}

export function parseLocalDateTimeInput(raw: string): number | null {
  const trimmed = raw.trim();
  const match = LOCAL_DATE_TIME_PATTERN.exec(trimmed);
  if (!match) return null;
  const year = Number(match[1]);
  const month = Number(match[2]);
  const day = Number(match[3]);
  const hour = Number(match[4]);
  const minute = Number(match[5]);
  const second = match[6] ? Number(match[6]) : 0;
  const date = new Date(year, month - 1, day, hour, minute, second, 0);
  if (
    Number.isNaN(date.getTime()) ||
    date.getFullYear() !== year ||
    date.getMonth() !== month - 1 ||
    date.getDate() !== day ||
    date.getHours() !== hour ||
    date.getMinutes() !== minute ||
    date.getSeconds() !== second
  ) {
    return null;
  }
  const ms = date.getTime();
  return Number.isSafeInteger(ms) ? ms : null;
}

export function formatLocalDateTimeInput(ms: number): string {
  const date = new Date(ms);
  return `${date.getFullYear()}-${pad2(date.getMonth() + 1)}-${pad2(date.getDate())}T${pad2(date.getHours())}:${pad2(date.getMinutes())}`;
}

export function formatDisplayTimestamp(ms: number): string {
  if (!Number.isFinite(ms)) return "时间未知";
  const date = new Date(ms);
  if (Number.isNaN(date.getTime())) return "时间未知";
  return `${date.getFullYear()}-${pad2(date.getMonth() + 1)}-${pad2(date.getDate())} ${pad2(date.getHours())}:${pad2(date.getMinutes())}:${pad2(date.getSeconds())}`;
}

export function validateExpiresAtMs(
  expiresAtMs: number | null,
  nowMs: number,
): { ok: true; expiresAtMs: number } | { ok: false; error: string } {
  if (expiresAtMs === null || !Number.isSafeInteger(expiresAtMs)) {
    return { ok: false, error: "请选择有效的授权截止时间" };
  }
  if (expiresAtMs <= nowMs) {
    return { ok: false, error: "授权有效期必须晚于当前时间" };
  }
  if (expiresAtMs > nowMs + MAX_EXPIRY_WINDOW_MS) {
    return { ok: false, error: "授权有效期不能超过未来 30 天" };
  }
  return { ok: true, expiresAtMs };
}

function parseBillingIdentity(raw: unknown): BillingIdentity | null {
  if (!isPlainRecord(raw)) return null;
  if (!isBillingKind(raw.kind)) return null;
  if (
    typeof raw.orgId !== "string" ||
    typeof raw.billingEntity !== "string" ||
    typeof raw.region !== "string" ||
    typeof raw.complianceDomain !== "string"
  ) {
    return null;
  }
  return {
    kind: raw.kind,
    orgId: raw.orgId,
    billingEntity: raw.billingEntity,
    region: raw.region,
    complianceDomain: raw.complianceDomain,
  };
}

function parseBackupSource(raw: unknown): BackupSource | null {
  if (!isPlainRecord(raw)) return null;
  if (
    !isOpaqueNonEmptyString(raw.id) ||
    !isOpaqueNonEmptyString(raw.revision) ||
    typeof raw.name !== "string" ||
    typeof raw.origin !== "string" ||
    typeof raw.model !== "string"
  ) {
    return null;
  }
  return {
    id: raw.id,
    name: raw.name,
    origin: raw.origin,
    model: raw.model,
    revision: raw.revision,
  };
}

function parseBackupParty(raw: unknown): BackupParty | null {
  if (!isPlainRecord(raw)) return null;
  const billing = parseBillingIdentity(raw.billing);
  if (
    !billing ||
    !isOpaqueNonEmptyString(raw.id) ||
    !isOpaqueNonEmptyString(raw.revision) ||
    typeof raw.fixedUsdMicros !== "number" ||
    !Number.isSafeInteger(raw.fixedUsdMicros) ||
    raw.fixedUsdMicros <= 0 ||
    raw.fixedUsdMicros > MAX_USD_MICROS
  ) {
    return null;
  }
  return {
    id: raw.id,
    revision: raw.revision,
    billing,
    fixedUsdMicros: raw.fixedUsdMicros,
  };
}

function parseBackupPolicy(raw: unknown): BackupPolicy | null {
  if (!isPlainRecord(raw)) return null;
  const primary = parseBackupParty(raw.primary);
  const backup = parseBackupParty(raw.backup);
  if (
    !primary ||
    !backup ||
    raw.scope !== BYOK_BACKUP_SCOPE ||
    typeof raw.confirmed !== "boolean" ||
    typeof raw.capUsdMicros !== "number" ||
    !Number.isSafeInteger(raw.capUsdMicros) ||
    raw.capUsdMicros <= 0 ||
    raw.capUsdMicros > MAX_USD_MICROS ||
    typeof raw.expiresAtMs !== "number" ||
    !Number.isSafeInteger(raw.expiresAtMs) ||
    raw.expiresAtMs <= 0
  ) {
    return null;
  }
  return {
    primary,
    backup,
    capUsdMicros: raw.capUsdMicros,
    expiresAtMs: raw.expiresAtMs,
    scope: BYOK_BACKUP_SCOPE,
    confirmed: raw.confirmed,
  };
}

function parseBackupAttempt(raw: unknown): BackupAttempt | null {
  if (!isPlainRecord(raw)) return null;
  if (
    !isOpaqueNonEmptyString(raw.id) ||
    !isOpaqueNonEmptyString(raw.version) ||
    !isOpaqueNonEmptyString(raw.primaryId) ||
    !isOpaqueNonEmptyString(raw.backupId) ||
    typeof raw.atMs !== "number" ||
    !Number.isSafeInteger(raw.atMs) ||
    raw.atMs < 0 ||
    typeof raw.reservedUsdMicros !== "number" ||
    !Number.isSafeInteger(raw.reservedUsdMicros) ||
    raw.reservedUsdMicros < 0 ||
    !isAttemptOutcome(raw.outcome)
  ) {
    return null;
  }
  return {
    id: raw.id,
    version: raw.version,
    atMs: raw.atMs,
    primaryId: raw.primaryId,
    backupId: raw.backupId,
    reservedUsdMicros: raw.reservedUsdMicros,
    outcome: raw.outcome,
  };
}

export function parseBackupOverview(raw: unknown): BackupOverview | null {
  if (!isPlainRecord(raw)) return null;
  if (raw.version !== null && !isOpaqueNonEmptyString(raw.version)) return null;
  if (raw.activeId !== null && !isOpaqueNonEmptyString(raw.activeId)) {
    return null;
  }
  if (typeof raw.eligible !== "boolean") return null;
  if (
    typeof raw.usedUsdMicros !== "number" ||
    !Number.isSafeInteger(raw.usedUsdMicros) ||
    raw.usedUsdMicros < 0
  ) {
    return null;
  }
  if (!Array.isArray(raw.sources) || !Array.isArray(raw.attempts)) return null;

  const sources: BackupSource[] = [];
  for (const item of raw.sources) {
    const parsed = parseBackupSource(item);
    if (!parsed) return null;
    sources.push(parsed);
  }

  let policy: BackupPolicy | null = null;
  if (raw.policy !== null) {
    policy = parseBackupPolicy(raw.policy);
    if (!policy) return null;
  }

  const attempts: BackupAttempt[] = [];
  for (const item of raw.attempts) {
    const parsed = parseBackupAttempt(item);
    if (!parsed) return null;
    attempts.push(parsed);
  }

  return {
    version: raw.version,
    policy,
    usedUsdMicros: raw.usedUsdMicros,
    sources,
    activeId: raw.activeId,
    eligible: raw.eligible,
    attempts,
  };
}

function billingIdentitiesEqual(
  a: BillingIdentity,
  b: BillingIdentity,
): boolean {
  return (
    a.kind === b.kind &&
    a.orgId === b.orgId &&
    a.billingEntity === b.billingEntity &&
    a.region === b.region &&
    a.complianceDomain === b.complianceDomain
  );
}

function backupPartiesEqual(a: BackupParty, b: BackupParty): boolean {
  return (
    a.id === b.id &&
    a.revision === b.revision &&
    a.fixedUsdMicros === b.fixedUsdMicros &&
    billingIdentitiesEqual(a.billing, b.billing)
  );
}

export function policiesEqual(
  a: BackupPolicy | null,
  b: BackupPolicy | null,
): boolean {
  if (a === null || b === null) return a === b;
  return (
    a.scope === b.scope &&
    a.confirmed === b.confirmed &&
    a.capUsdMicros === b.capUsdMicros &&
    a.expiresAtMs === b.expiresAtMs &&
    backupPartiesEqual(a.primary, b.primary) &&
    backupPartiesEqual(a.backup, b.backup)
  );
}

export function computeDraftConsentKey(
  overview: BackupOverview,
  draft: ByokBackupDraft,
): string {
  const primarySource =
    overview.activeId !== null
      ? (overview.sources.find((source) => source.id === overview.activeId) ??
        null)
      : null;
  const backupSource = draft.backupId
    ? (overview.sources.find((source) => source.id === draft.backupId) ?? null)
    : null;
  return JSON.stringify([
    overview.version,
    overview.activeId,
    primarySource?.revision ?? null,
    primarySource?.model ?? null,
    draft.backupId,
    backupSource?.revision ?? null,
    backupSource?.model ?? null,
    draft.primaryBilling,
    draft.backupBilling,
    draft.primaryFixedUsd,
    draft.backupFixedUsd,
    draft.capUsd,
    draft.expiresAtInput,
  ]);
}

export function validateByokBackupDraft(
  overview: BackupOverview,
  draft: ByokBackupDraft,
  consentChecked: boolean,
  nowMs: number,
): ByokBackupValidationResult {
  const fieldErrors: Partial<Record<ByokBackupFieldKey, string>> = {};
  const mismatchErrors: string[] = [];

  if (overview.policy !== null) {
    return {
      ok: false,
      policy: null,
      primarySource: null,
      backupSource: null,
      primaryMicros: null,
      backupMicros: null,
      capMicros: null,
      capBelowBackupWarning: false,
      blockerError: "当前已有备用容灾授权，请先撤销现有授权后再重新设置。",
      fieldErrors,
      mismatchErrors,
    };
  }

  if (overview.activeId === null) {
    return {
      ok: false,
      policy: null,
      primarySource: null,
      backupSource: null,
      primaryMicros: null,
      backupMicros: null,
      capMicros: null,
      capBelowBackupWarning: false,
      blockerError:
        "本机当前未接管可用的 Codex 自备 API 来源，无法设置备用容灾授权。",
      fieldErrors,
      mismatchErrors,
    };
  }

  const primarySource =
    overview.sources.find((source) => source.id === overview.activeId) ?? null;
  if (!primarySource) {
    return {
      ok: false,
      policy: null,
      primarySource: null,
      backupSource: null,
      primaryMicros: null,
      backupMicros: null,
      capMicros: null,
      capBelowBackupWarning: false,
      blockerError:
        "当前接管的来源不在已核实的原生自备 API 列表中，无法作为容灾主来源。",
      fieldErrors,
      mismatchErrors,
    };
  }

  if (!primarySource.model.trim()) {
    return {
      ok: false,
      policy: null,
      primarySource,
      backupSource: null,
      primaryMicros: null,
      backupMicros: null,
      capMicros: null,
      capBelowBackupWarning: false,
      blockerError: "当前主来源未提供明确模型名称，无法核验主备模型一致性。",
      fieldErrors,
      mismatchErrors,
    };
  }

  const backupSource = draft.backupId
    ? (overview.sources.find((source) => source.id === draft.backupId) ?? null)
    : null;
  if (!draft.backupId) {
    fieldErrors.backupId = "请选择备用来源";
  } else if (!backupSource) {
    fieldErrors.backupId = "所选备用来源已不可用，请重新选择";
  } else if (backupSource.id === primarySource.id) {
    fieldErrors.backupId = "备用来源不能与主来源相同";
  } else if (backupSource.model !== primarySource.model) {
    fieldErrors.backupId = `备用来源的模型必须与主来源完全一致（主来源：${primarySource.model}，所选备用：${backupSource.model || "未指定"}）`;
  }

  // Primary billing validation
  const primaryKindValid = isBillingKind(draft.primaryBilling.kind);
  if (!primaryKindValid) {
    fieldErrors.primaryKind = "请选择主来源主体类型";
  }
  const primaryOrg = validateBillingTextField(
    draft.primaryBilling.orgId,
    "主来源组织标识",
  );
  if (!primaryOrg.ok) fieldErrors.primaryOrgId = primaryOrg.error;
  const primaryEntity = validateBillingTextField(
    draft.primaryBilling.billingEntity,
    "主来源付款主体",
  );
  if (!primaryEntity.ok) fieldErrors.primaryBillingEntity = primaryEntity.error;
  const primaryRegion = validateBillingTextField(
    draft.primaryBilling.region,
    "主来源地区",
  );
  if (!primaryRegion.ok) fieldErrors.primaryRegion = primaryRegion.error;
  const primaryDomain = validateBillingTextField(
    draft.primaryBilling.complianceDomain,
    "主来源合规域",
  );
  if (!primaryDomain.ok) {
    fieldErrors.primaryComplianceDomain = primaryDomain.error;
  }

  // Backup billing validation
  const backupKindValid = isBillingKind(draft.backupBilling.kind);
  if (!backupKindValid) {
    fieldErrors.backupKind = "请选择备用来源主体类型";
  }
  const backupOrg = validateBillingTextField(
    draft.backupBilling.orgId,
    "备用来源组织标识",
  );
  if (!backupOrg.ok) fieldErrors.backupOrgId = backupOrg.error;
  const backupEntity = validateBillingTextField(
    draft.backupBilling.billingEntity,
    "备用来源付款主体",
  );
  if (!backupEntity.ok) fieldErrors.backupBillingEntity = backupEntity.error;
  const backupRegion = validateBillingTextField(
    draft.backupBilling.region,
    "备用来源地区",
  );
  if (!backupRegion.ok) fieldErrors.backupRegion = backupRegion.error;
  const backupDomain = validateBillingTextField(
    draft.backupBilling.complianceDomain,
    "备用来源合规域",
  );
  if (!backupDomain.ok) {
    fieldErrors.backupComplianceDomain = backupDomain.error;
  }

  // Cross-party billing identity equality checks
  if (
    primaryKindValid &&
    backupKindValid &&
    draft.primaryBilling.kind !== draft.backupBilling.kind
  ) {
    mismatchErrors.push(
      "主来源与备用来源的账号类型必须一致，禁止跨主体（例如企业与个人）切换。",
    );
  }
  if (primaryOrg.ok && backupOrg.ok && primaryOrg.value !== backupOrg.value) {
    mismatchErrors.push("主来源与备用来源的组织标识必须一致。");
  }
  if (
    primaryEntity.ok &&
    backupEntity.ok &&
    primaryEntity.value !== backupEntity.value
  ) {
    mismatchErrors.push("主来源与备用来源的付款主体必须一致。");
  }
  if (
    primaryRegion.ok &&
    backupRegion.ok &&
    primaryRegion.value !== backupRegion.value
  ) {
    mismatchErrors.push("主来源与备用来源的地区必须一致。");
  }
  if (
    primaryDomain.ok &&
    backupDomain.ok &&
    primaryDomain.value !== backupDomain.value
  ) {
    mismatchErrors.push("主来源与备用来源的合规域必须一致。");
  }

  // Amounts
  const primaryPrice = parseUsdToMicros(
    draft.primaryFixedUsd,
    "主来源固定单次报价",
  );
  if (!primaryPrice.ok) fieldErrors.primaryFixedUsd = primaryPrice.error;

  const backupPrice = parseUsdToMicros(
    draft.backupFixedUsd,
    "备用来源固定单次报价",
  );
  if (!backupPrice.ok) fieldErrors.backupFixedUsd = backupPrice.error;

  const capPrice = parseUsdToMicros(draft.capUsd, "授权总额上限");
  if (!capPrice.ok) fieldErrors.capUsd = capPrice.error;

  // Expiry
  const parsedExpiryMs = parseLocalDateTimeInput(draft.expiresAtInput);
  const expiryResult = validateExpiresAtMs(parsedExpiryMs, nowMs);
  if (!expiryResult.ok) fieldErrors.expiresAtInput = expiryResult.error;

  // Consent
  if (!consentChecked) {
    fieldErrors.consent = "请先勾选明确同意授权条款后再保存";
  }

  const primaryMicros = primaryPrice.ok ? primaryPrice.micros : null;
  const backupMicros = backupPrice.ok ? backupPrice.micros : null;
  const capMicros = capPrice.ok ? capPrice.micros : null;
  const capBelowBackupWarning = Boolean(
    capMicros !== null && backupMicros !== null && capMicros < backupMicros,
  );

  const hasErrors =
    Object.keys(fieldErrors).length > 0 || mismatchErrors.length > 0;

  if (
    hasErrors ||
    !backupSource ||
    !primaryKindValid ||
    !backupKindValid ||
    !primaryOrg.ok ||
    !primaryEntity.ok ||
    !primaryRegion.ok ||
    !primaryDomain.ok ||
    !backupOrg.ok ||
    !backupEntity.ok ||
    !backupRegion.ok ||
    !backupDomain.ok ||
    !primaryPrice.ok ||
    !backupPrice.ok ||
    !capPrice.ok ||
    !expiryResult.ok
  ) {
    return {
      ok: false,
      policy: null,
      primarySource,
      backupSource,
      primaryMicros,
      backupMicros,
      capMicros,
      capBelowBackupWarning,
      blockerError: null,
      fieldErrors,
      mismatchErrors,
    };
  }

  const policy: BackupPolicy = {
    primary: {
      id: primarySource.id,
      revision: primarySource.revision,
      billing: {
        kind: draft.primaryBilling.kind as BillingIdentity["kind"],
        orgId: primaryOrg.value,
        billingEntity: primaryEntity.value,
        region: primaryRegion.value,
        complianceDomain: primaryDomain.value,
      },
      fixedUsdMicros: primaryPrice.micros,
    },
    backup: {
      id: backupSource.id,
      revision: backupSource.revision,
      billing: {
        kind: draft.backupBilling.kind as BillingIdentity["kind"],
        orgId: backupOrg.value,
        billingEntity: backupEntity.value,
        region: backupRegion.value,
        complianceDomain: backupDomain.value,
      },
      fixedUsdMicros: backupPrice.micros,
    },
    capUsdMicros: capPrice.micros,
    expiresAtMs: expiryResult.expiresAtMs,
    scope: BYOK_BACKUP_SCOPE,
    confirmed: true,
  };

  return {
    ok: true,
    policy,
    primarySource,
    backupSource,
    primaryMicros,
    backupMicros,
    capMicros,
    capBelowBackupWarning,
    blockerError: null,
    fieldErrors,
    mismatchErrors,
  };
}
