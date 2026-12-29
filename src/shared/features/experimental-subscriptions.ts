import type { AgentCatalogResult, AgentOfficialLink } from "./agents";
import type { AgentCatalogId } from "./directory";
import type {
  ManagedAuthAccountSummary,
  ManagedAuthBillingIdentity,
} from "./managed-auth";

export const EXPERIMENTAL_SUBSCRIPTIONS_QUERY_KEY = [
  "fyagent",
  "experimental-subscriptions",
] as const;

export const EXPERIMENTAL_TARGET_LABELS: Record<
  ExperimentalSubscriptionTarget,
  string
> = {
  claude: "Claude Code",
  codex: "Codex",
  grokbuild: "Grok Build",
  opencode: "OpenCode",
  workbuddy: "WorkBuddy",
};

export const EXPERIMENTAL_PROVIDER_LABELS: Record<
  ExperimentalSubscriptionProvider,
  string
> = {
  openai: "ChatGPT",
  xai: "xAI 设备码",
};

export const EXPERIMENTAL_CAPABILITY_PROVIDER_LABELS: Record<
  ExperimentalSubscriptionCapabilityProvider,
  string
> = {
  openai: "ChatGPT",
  xai: "xAI 设备码",
  claude: "Claude 订阅",
  gemini: "Gemini 订阅",
};

export const EXPERIMENTAL_TARGET_CONFIG_HINTS: Record<
  ExperimentalSubscriptionTarget,
  string
> = {
  claude: "~/.claude/settings.json（恢复接管前配置，保留后续普通模型）",
  codex: "~/.codex/config.toml 与模型目录（恢复接管前配置，保留后续普通模型）",
  grokbuild: "~/.grok/config.toml（恢复接管前配置，保留后续普通模型）",
  opencode:
    "~/.config/opencode/opencode.json（恢复默认模型，保留后续第三方模型）",
  workbuddy: "~/.workbuddy/models.json（移除订阅模型，保留后续自定义模型）",
};

const PROVIDER_CATALOG_ID: Record<
  ExperimentalSubscriptionProvider,
  AgentCatalogId
> = {
  openai: "codex",
  xai: "grokbuild",
};

const TARGET_CATALOG_ID: Record<
  ExperimentalSubscriptionTarget,
  AgentCatalogId
> = {
  claude: "claude-code",
  codex: "codex",
  grokbuild: "grokbuild",
  opencode: "opencode",
  workbuddy: "workbuddy",
};

export const EXPERIMENTAL_SUBSCRIPTION_ADAPTER = "managed_proxy" as const;

export const EXPERIMENTAL_SUBSCRIPTION_PROVIDERS = ["openai", "xai"] as const;
export type ExperimentalSubscriptionProvider =
  (typeof EXPERIMENTAL_SUBSCRIPTION_PROVIDERS)[number];

export const EXPERIMENTAL_SUBSCRIPTION_BLOCKED_PROVIDERS = [
  "claude",
  "gemini",
] as const;
export type ExperimentalSubscriptionBlockedProvider =
  (typeof EXPERIMENTAL_SUBSCRIPTION_BLOCKED_PROVIDERS)[number];

export const EXPERIMENTAL_SUBSCRIPTION_CAPABILITY_PROVIDERS = [
  ...EXPERIMENTAL_SUBSCRIPTION_PROVIDERS,
  ...EXPERIMENTAL_SUBSCRIPTION_BLOCKED_PROVIDERS,
] as const;
export type ExperimentalSubscriptionCapabilityProvider =
  (typeof EXPERIMENTAL_SUBSCRIPTION_CAPABILITY_PROVIDERS)[number];

export const EXPERIMENTAL_SUBSCRIPTION_REASON_CODES = [
  "paused_by_maintainer",
  "vendor_subscription_proxy_blocked",
] as const;
export type ExperimentalSubscriptionReasonCode =
  (typeof EXPERIMENTAL_SUBSCRIPTION_REASON_CODES)[number];

export const EXPERIMENTAL_SUBSCRIPTION_ALTERNATIVES = [
  "official_login_or_api_key",
] as const;
export type ExperimentalSubscriptionAlternative =
  (typeof EXPERIMENTAL_SUBSCRIPTION_ALTERNATIVES)[number];

export const EXPERIMENTAL_SUBSCRIPTION_CONFLICT_REASON_CODES = [
  "external_drift_conflict",
  "restore_proof_unavailable",
  "config_unreadable",
  "restore_state_incomplete",
] as const;
export type ExperimentalSubscriptionConflictReasonCode =
  (typeof EXPERIMENTAL_SUBSCRIPTION_CONFLICT_REASON_CODES)[number];

export const EXPERIMENTAL_CONFLICT_REASON_LABELS: Record<
  ExperimentalSubscriptionConflictReasonCode,
  string
> = {
  external_drift_conflict: "检测到外部配置修改冲突",
  restore_proof_unavailable: "缺少完整恢复依据",
  config_unreadable: "目标配置或恢复记录无法读取",
  restore_state_incomplete: "本地恢复状态尚未确认完成",
};

export const EXPERIMENTAL_SUBSCRIPTION_TARGETS = [
  "codex",
  "claude",
  "grokbuild",
  "opencode",
  "workbuddy",
] as const;
export type ExperimentalSubscriptionTarget =
  (typeof EXPERIMENTAL_SUBSCRIPTION_TARGETS)[number];

export const EXPERIMENTAL_SUBSCRIPTION_POLICIES = [
  "opt_in_with_consent",
  "paused_by_maintainer",
  "hard_blocked",
] as const;
export type ExperimentalSubscriptionPolicy =
  (typeof EXPERIMENTAL_SUBSCRIPTION_POLICIES)[number];

export const EXPERIMENTAL_SUBSCRIPTION_ERROR_CODES = [
  "experimental_subscription_policy_blocked",
  "risk_version_mismatch",
  "account_unavailable",
  "invalid_request",
] as const;
export type ExperimentalSubscriptionErrorCode =
  (typeof EXPERIMENTAL_SUBSCRIPTION_ERROR_CODES)[number];

export interface ExperimentalSubscriptionCapability {
  provider: ExperimentalSubscriptionCapabilityProvider;
  target: ExperimentalSubscriptionTarget;
  policy: ExperimentalSubscriptionPolicy;
  adapter?: typeof EXPERIMENTAL_SUBSCRIPTION_ADAPTER;
  reasonCode?: ExperimentalSubscriptionReasonCode;
  recommendedAlternative?: ExperimentalSubscriptionAlternative;
  termsUrl?: string;
}

export interface ExperimentalSubscriptionsSnapshot {
  visible: boolean;
  riskVersion: string;
  capabilities: ExperimentalSubscriptionCapability[];
}

export interface AcceptExperimentalSubscriptionRequest {
  provider: ExperimentalSubscriptionProvider;
  target: ExperimentalSubscriptionTarget;
  accountId: string;
  riskVersion: string;
}

export interface ExperimentalSubscriptionConsent {
  consentId: string;
  riskVersion: string;
}

export interface XaiManagedModelsScope {
  target: ExperimentalSubscriptionTarget;
  consentId: string;
}

export interface ExperimentalSubscriptionDisconnectConflict {
  reasonCode: ExperimentalSubscriptionConflictReasonCode;
  affectedPaths: string[];
  guidance: string;
}

export interface ExperimentalSubscriptionDisconnectResult {
  disconnected: boolean;
  restored: boolean;
  conflict?: ExperimentalSubscriptionDisconnectConflict;
}

export interface ExperimentalSubscriptionBinding {
  target: ExperimentalSubscriptionTarget;
  provider: ExperimentalSubscriptionProvider;
  status: "active" | "paused" | "unknown";
}

export interface ExperimentalSubscriptionPauseResult {
  paused: boolean;
}

export interface ExperimentalSubscriptionsPort {
  listBindings(): Promise<ExperimentalSubscriptionBinding[]>;
  pause(
    target: ExperimentalSubscriptionTarget,
  ): Promise<ExperimentalSubscriptionPauseResult>;
  disconnect(
    target: ExperimentalSubscriptionTarget,
  ): Promise<ExperimentalSubscriptionDisconnectResult>;
  get(): Promise<ExperimentalSubscriptionsSnapshot>;
  setVisible(visible: boolean): Promise<ExperimentalSubscriptionsSnapshot>;
  accept(
    request: AcceptExperimentalSubscriptionRequest,
  ): Promise<ExperimentalSubscriptionConsent>;
}

export interface ActiveExperimentalConsent {
  consentId: string;
  provider: ExperimentalSubscriptionProvider;
  target: ExperimentalSubscriptionTarget;
  accountId: string;
  riskVersion: string;
}

export type EffectiveExperimentalPolicy =
  | ExperimentalSubscriptionPolicy
  | "hidden"
  | "unregistered";

const UUID_V4_PATTERN =
  /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/u;
const OPAQUE_VERSION_PATTERN = /^[A-Za-z0-9][A-Za-z0-9:._-]{0,127}$/u;
const MANAGED_ACCOUNT_ID_PATTERN = /^ma1:[0-9a-f]{32}$/u;

const MAX_CAPABILITIES =
  EXPERIMENTAL_SUBSCRIPTION_CAPABILITY_PROVIDERS.length *
  EXPERIMENTAL_SUBSCRIPTION_TARGETS.length;

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function hasExactKeys(
  value: Record<string, unknown>,
  keys: readonly string[],
): boolean {
  const actual = Object.keys(value).sort();
  const expected = [...keys].sort();
  return (
    actual.length === expected.length &&
    actual.every((key, index) => key === expected[index])
  );
}

function hasRequiredAndOptionalKeys(
  value: Record<string, unknown>,
  required: readonly string[],
  optional: readonly string[],
): boolean {
  const allowed = new Set([...required, ...optional]);
  return (
    required.every((key) => key in value) &&
    Object.keys(value).every((key) => allowed.has(key))
  );
}

function isSafeHttpsTermsUrl(value: unknown): value is string {
  if (
    typeof value !== "string" ||
    !value ||
    value.length > 256 ||
    /[\s\r\n\0]/u.test(value)
  ) {
    return false;
  }
  try {
    const parsed = new URL(value);
    return (
      parsed.protocol === "https:" &&
      !parsed.username &&
      !parsed.password &&
      Boolean(parsed.hostname)
    );
  } catch {
    return false;
  }
}

function isOneOf<T extends string>(
  value: unknown,
  candidates: readonly T[],
): value is T {
  return (
    typeof value === "string" &&
    candidates.some((candidate) => candidate === value)
  );
}

export function isConsentId(value: unknown): value is string {
  return typeof value === "string" && UUID_V4_PATTERN.test(value);
}

export function isRiskVersion(value: unknown): value is string {
  return typeof value === "string" && OPAQUE_VERSION_PATTERN.test(value);
}

export function isExperimentalManagedAccountId(
  value: unknown,
): value is string {
  return typeof value === "string" && MANAGED_ACCOUNT_ID_PATTERN.test(value);
}

export function isExperimentalSubscriptionProvider(
  value: unknown,
): value is ExperimentalSubscriptionProvider {
  return isOneOf(value, EXPERIMENTAL_SUBSCRIPTION_PROVIDERS);
}

export function isExperimentalSubscriptionTarget(
  value: unknown,
): value is ExperimentalSubscriptionTarget {
  return isOneOf(value, EXPERIMENTAL_SUBSCRIPTION_TARGETS);
}

export function isExperimentalSubscriptionPolicy(
  value: unknown,
): value is ExperimentalSubscriptionPolicy {
  return isOneOf(value, EXPERIMENTAL_SUBSCRIPTION_POLICIES);
}

export function isExperimentalSubscriptionCapabilityProvider(
  value: unknown,
): value is ExperimentalSubscriptionCapabilityProvider {
  return isOneOf(value, EXPERIMENTAL_SUBSCRIPTION_CAPABILITY_PROVIDERS);
}

export function isExperimentalSubscriptionConflictReasonCode(
  value: unknown,
): value is ExperimentalSubscriptionConflictReasonCode {
  return isOneOf(value, EXPERIMENTAL_SUBSCRIPTION_CONFLICT_REASON_CODES);
}

export function experimentalSubscriptionErrorCode(
  value: unknown,
): ExperimentalSubscriptionErrorCode | null {
  if (isOneOf(value, EXPERIMENTAL_SUBSCRIPTION_ERROR_CODES)) return value;
  if (!isRecord(value)) return null;
  const keys = Object.keys(value);
  if (keys.length !== 1 || keys[0] !== "code") return null;
  return isOneOf(value.code, EXPERIMENTAL_SUBSCRIPTION_ERROR_CODES)
    ? value.code
    : null;
}

export function parseExperimentalSubscriptionsSnapshot(
  value: unknown,
): ExperimentalSubscriptionsSnapshot {
  if (
    !isRecord(value) ||
    !hasExactKeys(value, ["visible", "riskVersion", "capabilities"]) ||
    typeof value.visible !== "boolean" ||
    !isRiskVersion(value.riskVersion) ||
    !Array.isArray(value.capabilities) ||
    value.capabilities.length > MAX_CAPABILITIES
  ) {
    throw new Error("Experimental subscriptions policy is unavailable");
  }
  const seen = new Set<string>();
  const capabilities: ExperimentalSubscriptionCapability[] =
    value.capabilities.map((entry) => {
      if (
        !isRecord(entry) ||
        !hasRequiredAndOptionalKeys(
          entry,
          ["provider", "target", "policy"],
          ["adapter", "reasonCode", "recommendedAlternative", "termsUrl"],
        ) ||
        !isExperimentalSubscriptionCapabilityProvider(entry.provider) ||
        !isExperimentalSubscriptionTarget(entry.target) ||
        !isExperimentalSubscriptionPolicy(entry.policy) ||
        (entry.adapter !== undefined &&
          entry.adapter !== EXPERIMENTAL_SUBSCRIPTION_ADAPTER) ||
        (entry.reasonCode !== undefined &&
          !isOneOf(entry.reasonCode, EXPERIMENTAL_SUBSCRIPTION_REASON_CODES)) ||
        (entry.recommendedAlternative !== undefined &&
          !isOneOf(
            entry.recommendedAlternative,
            EXPERIMENTAL_SUBSCRIPTION_ALTERNATIVES,
          )) ||
        (entry.termsUrl !== undefined && !isSafeHttpsTermsUrl(entry.termsUrl))
      ) {
        throw new Error("Experimental subscriptions policy is unavailable");
      }
      const key = `${entry.provider}:${entry.adapter ?? EXPERIMENTAL_SUBSCRIPTION_ADAPTER}:${entry.target}`;
      if (seen.has(key)) {
        throw new Error("Experimental subscriptions policy is unavailable");
      }
      seen.add(key);
      return {
        provider: entry.provider,
        target: entry.target,
        policy: entry.policy,
        ...(entry.adapter !== undefined ? { adapter: entry.adapter } : {}),
        ...(entry.reasonCode !== undefined
          ? { reasonCode: entry.reasonCode }
          : {}),
        ...(entry.recommendedAlternative !== undefined
          ? { recommendedAlternative: entry.recommendedAlternative }
          : {}),
        ...(entry.termsUrl !== undefined ? { termsUrl: entry.termsUrl } : {}),
      };
    });
  return {
    visible: value.visible,
    riskVersion: value.riskVersion,
    capabilities,
  };
}

export function assertAcceptExperimentalSubscriptionRequest(
  request: AcceptExperimentalSubscriptionRequest,
): AcceptExperimentalSubscriptionRequest {
  if (
    !isRecord(request) ||
    !hasExactKeys(request, [
      "provider",
      "target",
      "accountId",
      "riskVersion",
    ]) ||
    !isExperimentalSubscriptionProvider(request.provider) ||
    !isExperimentalSubscriptionTarget(request.target) ||
    !isExperimentalManagedAccountId(request.accountId) ||
    !isRiskVersion(request.riskVersion)
  ) {
    throw new Error("Experimental subscription consent request is invalid");
  }
  return {
    provider: request.provider,
    target: request.target,
    accountId: request.accountId,
    riskVersion: request.riskVersion,
  };
}

export function parseExperimentalSubscriptionConsent(
  value: unknown,
  expectedRiskVersion: string,
): ExperimentalSubscriptionConsent {
  if (
    !isRecord(value) ||
    !hasExactKeys(value, ["consentId", "riskVersion"]) ||
    !isConsentId(value.consentId) ||
    !isRiskVersion(value.riskVersion) ||
    value.riskVersion !== expectedRiskVersion
  ) {
    throw new Error("Experimental subscription consent is unavailable");
  }
  return {
    consentId: value.consentId,
    riskVersion: value.riskVersion,
  };
}

export function resolveExperimentalPolicy(
  snapshot: ExperimentalSubscriptionsSnapshot | undefined,
  provider: ExperimentalSubscriptionProvider,
  target: ExperimentalSubscriptionTarget,
): EffectiveExperimentalPolicy {
  if (!snapshot || !snapshot.visible) return "hidden";
  const found = snapshot.capabilities.find(
    (entry) => entry.provider === provider && entry.target === target,
  );
  return found ? found.policy : "unregistered";
}

export function isConsentValidForSelection(
  consent: ActiveExperimentalConsent | null,
  selection: {
    snapshot: ExperimentalSubscriptionsSnapshot | undefined;
    provider: ExperimentalSubscriptionProvider | null;
    target: ExperimentalSubscriptionTarget;
    accountId: string;
    accountReady: boolean;
  },
): boolean {
  if (
    !consent ||
    !selection.accountReady ||
    !selection.snapshot?.visible ||
    selection.provider === null
  ) {
    return false;
  }
  return (
    isConsentId(consent.consentId) &&
    consent.provider === selection.provider &&
    consent.target === selection.target &&
    consent.accountId === selection.accountId &&
    consent.riskVersion === selection.snapshot.riskVersion &&
    resolveExperimentalPolicy(
      selection.snapshot,
      selection.provider,
      selection.target,
    ) === "opt_in_with_consent"
  );
}

export function experimentalSubscriptionsQueryOptions(
  port: ExperimentalSubscriptionsPort,
  enabled: boolean,
) {
  return {
    queryKey: EXPERIMENTAL_SUBSCRIPTIONS_QUERY_KEY,
    queryFn: port.get,
    enabled,
    retry: false as const,
    staleTime: 0,
    refetchOnWindowFocus: false,
  };
}

export function resolveVerifiedTermsLinks(
  catalog: AgentCatalogResult | undefined,
  provider: ExperimentalSubscriptionProvider | null,
  target: ExperimentalSubscriptionTarget,
): {
  providerTermsLink: AgentOfficialLink | null;
  targetTermsLink: AgentOfficialLink | null;
} {
  if (!provider || !catalog) {
    return { providerTermsLink: null, targetTermsLink: null };
  }
  const findTerms = (agentId: AgentCatalogId) =>
    catalog.agents
      .find((entry) => entry.id === agentId)
      ?.officialLinks.find((link) => link.id === "terms") ?? null;

  const providerTermsLink = findTerms(PROVIDER_CATALOG_ID[provider]);
  const targetTermsCandidate = findTerms(TARGET_CATALOG_ID[target]);
  const targetTermsLink =
    targetTermsCandidate && targetTermsCandidate.url !== providerTermsLink?.url
      ? targetTermsCandidate
      : null;

  return { providerTermsLink, targetTermsLink };
}

const BILLING_TAG_PATTERN = /^[0-9a-f]{8}$/u;
const ALREADY_MASKED_LOGIN_PATTERN =
  /^(?:账号 [0-9a-f]{8}|[\p{L}\p{N}]•••@[a-zA-Z0-9.-]{1,100})$/u;
const SAFE_EMAIL_DOMAIN_PATTERN = /^[a-zA-Z0-9.-]{1,100}$/u;
const FIRST_ALNUM_PATTERN = /^[\p{L}\p{N}]/u;
const LEGACY_SUBJECT_PLACEHOLDER_PATTERN = /^(?:ChatGPT|xAI)\s*\([^)]*\)$/u;
const UNSAFE_DISPLAY_TOKEN_PATTERN =
  /(?:^|\b)(?:ma1:|mcred1:|mc1:|mp1:|mr1:|member-v2:|unverified-v2:|auth0\||google-oauth2\||oauth2\||Bearer\s+\S+|access_token|refresh_token|id_token|client_secret)|(?:^|\b)(?:sk-|xai-|eyJ)[A-Za-z0-9_-]{8,}|^(?:user_|org-|ws_|acct_|sub_)[A-Za-z0-9_-]{6,}$|^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/u;
const OPAQUE_SUBJECT_PATTERN = /^[A-Za-z0-9._~+/=|-]{24,}$/u;

export type ExperimentalBillingBlockReason =
  | "missing_billing_identity"
  | "proxy_not_ready"
  | "missing_billing_and_proxy";

export interface ExperimentalBillingEligibility {
  billingIdentity: ManagedAuthBillingIdentity | null;
  hasBillingIdentity: boolean;
  proxyReady: boolean;
  eligible: boolean;
  blockReason: ExperimentalBillingBlockReason | null;
}

export function getVerifiedExperimentalBillingIdentity(
  account:
    | Pick<
        ManagedAuthAccountSummary,
        "accountId" | "provider" | "billingIdentity"
      >
    | null
    | undefined,
): ManagedAuthBillingIdentity | null {
  if (
    !account ||
    !isExperimentalSubscriptionProvider(account.provider) ||
    !isExperimentalManagedAccountId(account.accountId) ||
    !isRecord(account.billingIdentity) ||
    !hasExactKeys(account.billingIdentity, ["workspaceLabel", "memberTag"])
  ) {
    return null;
  }
  const { workspaceLabel, memberTag } = account.billingIdentity;
  if (
    typeof workspaceLabel !== "string" ||
    typeof memberTag !== "string" ||
    !BILLING_TAG_PATTERN.test(workspaceLabel) ||
    !BILLING_TAG_PATTERN.test(memberTag) ||
    memberTag !== account.accountId.slice(-8)
  ) {
    return null;
  }
  return { workspaceLabel, memberTag };
}

export function verifyExperimentalBillingEligibility(
  account:
    | Pick<
        ManagedAuthAccountSummary,
        "accountId" | "provider" | "billingIdentity" | "proxyReady"
      >
    | null
    | undefined,
): ExperimentalBillingEligibility {
  const billingIdentity = getVerifiedExperimentalBillingIdentity(account);
  const hasBillingIdentity = billingIdentity !== null;
  const proxyReady = Boolean(
    account &&
      isExperimentalSubscriptionProvider(account.provider) &&
      isExperimentalManagedAccountId(account.accountId) &&
      account.proxyReady === true,
  );
  const eligible = hasBillingIdentity && proxyReady;
  const blockReason: ExperimentalBillingBlockReason | null = eligible
    ? null
    : !hasBillingIdentity && !proxyReady
      ? "missing_billing_and_proxy"
      : !hasBillingIdentity
        ? "missing_billing_identity"
        : "proxy_not_ready";
  return {
    billingIdentity,
    hasBillingIdentity,
    proxyReady,
    eligible,
    blockReason,
  };
}

function maskExperimentalLogin(
  login: string,
  memberTag: string | null,
): string {
  const trimmed = login.trim();
  if (trimmed === "账号待核对" || ALREADY_MASKED_LOGIN_PATTERN.test(trimmed)) {
    return trimmed;
  }
  const atIndex = trimmed.indexOf("@");
  if (atIndex > 0 && trimmed.lastIndexOf("@") === atIndex) {
    const local = trimmed.slice(0, atIndex);
    const domain = trimmed.slice(atIndex + 1);
    const first = Array.from(local)[0];
    if (
      first &&
      FIRST_ALNUM_PATTERN.test(first) &&
      SAFE_EMAIL_DOMAIN_PATTERN.test(domain) &&
      !domain.startsWith(".") &&
      !domain.endsWith(".")
    ) {
      return `${first}•••@${domain}`;
    }
  }
  return memberTag ? `账号 ${memberTag}` : "账号待核对";
}

function sanitizeExperimentalDisplayName(
  displayName: string | null,
  rawLogin: string,
  accountId: string,
  maskedLogin: string,
): string | null {
  if (!displayName) return null;
  const trimmed = displayName.trim();
  if (
    !trimmed ||
    /[\r\n\0\t]/u.test(trimmed) ||
    trimmed.includes("@") ||
    trimmed === rawLogin.trim() ||
    trimmed === accountId ||
    trimmed === maskedLogin ||
    trimmed === "账号待核对" ||
    ALREADY_MASKED_LOGIN_PATTERN.test(trimmed) ||
    LEGACY_SUBJECT_PLACEHOLDER_PATTERN.test(trimmed) ||
    UNSAFE_DISPLAY_TOKEN_PATTERN.test(trimmed) ||
    OPAQUE_SUBJECT_PATTERN.test(trimmed)
  ) {
    return null;
  }
  return trimmed;
}

export function formatExperimentalAccountMember(
  account: Pick<
    ManagedAuthAccountSummary,
    "accountId" | "provider" | "displayName" | "login" | "billingIdentity"
  >,
): string {
  const billingIdentity = getVerifiedExperimentalBillingIdentity(account);
  const maskedLogin = maskExperimentalLogin(
    account.login,
    billingIdentity?.memberTag ?? null,
  );
  const safeDisplayName = sanitizeExperimentalDisplayName(
    account.displayName,
    account.login,
    account.accountId,
    maskedLogin,
  );
  if (safeDisplayName && safeDisplayName !== maskedLogin) {
    return `${safeDisplayName}（${maskedLogin}）`;
  }
  return maskedLogin;
}

export function formatExperimentalBillingMarkers(
  account: Pick<
    ManagedAuthAccountSummary,
    "accountId" | "provider" | "billingIdentity"
  >,
): string {
  const billingIdentity = getVerifiedExperimentalBillingIdentity(account);
  if (!billingIdentity) {
    return account.provider === "openai"
      ? "工作区与成员标识未识别"
      : "账号与成员标识未识别";
  }
  const scopeLabel = account.provider === "openai" ? "工作区标识" : "账号标识";
  return `${scopeLabel} ${billingIdentity.workspaceLabel} · 成员标识 ${billingIdentity.memberTag}`;
}

export function formatExperimentalAccountIdentity(
  account: Pick<
    ManagedAuthAccountSummary,
    "accountId" | "provider" | "displayName" | "login" | "billingIdentity"
  >,
): string {
  return `${formatExperimentalAccountMember(account)} · ${formatExperimentalBillingMarkers(account)}`;
}

export function formatExperimentalAccountHealth(
  accountOrHealth:
    | Pick<ManagedAuthAccountSummary, "health" | "proxyReady">
    | ManagedAuthAccountSummary["health"],
  explicitProxyReady?: boolean,
): string {
  const health =
    typeof accountOrHealth === "string"
      ? accountOrHealth
      : accountOrHealth.health;
  const proxyReady =
    typeof accountOrHealth === "string"
      ? explicitProxyReady
      : accountOrHealth.proxyReady;

  if (proxyReady === true) {
    switch (health) {
      case "ready":
        return "本机转发可用";
      case "requires_reauth":
        return "本机转发可用（其他原生登录需重新登录）";
      case "checking":
        return "本机转发可用（其他登录检查中）";
      default:
        return "本机转发可用（其他登录暂不可用）";
    }
  }
  if (proxyReady === false) {
    switch (health) {
      case "ready":
        return "本机转发未就绪";
      case "requires_reauth":
        return "本机转发需要重新登录";
      case "checking":
        return "本机转发检查中";
      default:
        return "本机转发暂不可用";
    }
  }
  switch (health) {
    case "ready":
      return "本机转发状态待核对";
    case "requires_reauth":
      return "本机转发状态待核对（需要重新登录）";
    case "checking":
      return "本机转发状态检查中";
    default:
      return "本机转发暂不可用";
  }
}

export function formatExperimentalAccountOptionSuffix(
  account: Pick<
    ManagedAuthAccountSummary,
    "accountId" | "provider" | "health" | "billingIdentity" | "proxyReady"
  >,
  policy: EffectiveExperimentalPolicy,
): string {
  if (policy !== "opt_in_with_consent" && policy !== "hidden") {
    return experimentalPolicyStatusSuffix(policy);
  }
  const eligibility = verifyExperimentalBillingEligibility(account);
  if (eligibility.eligible) {
    return "";
  }
  if (eligibility.blockReason === "missing_billing_identity") {
    return "（暂不可确认）";
  }
  if (eligibility.blockReason === "missing_billing_and_proxy") {
    return "（本机转发未就绪）";
  }
  switch (account.health) {
    case "ready":
      return "（本机转发未就绪）";
    case "requires_reauth":
      return "（本机转发需重新登录）";
    case "checking":
      return "（本机转发检查中）";
    default:
      return "（本机转发暂不可用）";
  }
}

export function formatExperimentalBillingBlockMessage(
  account: Pick<
    ManagedAuthAccountSummary,
    "accountId" | "provider" | "health" | "billingIdentity" | "proxyReady"
  >,
  target: ExperimentalSubscriptionTarget,
): string | null {
  const eligibility = verifyExperimentalBillingEligibility(account);
  if (eligibility.eligible) {
    return null;
  }
  const fallback =
    target === "workbuddy"
      ? "或改用 API Key 配置。"
      : "或改用官方原生登录 / API Key。";
  const markerName =
    account.provider === "openai" ? "工作区与成员标识" : "账号与成员标识";

  if (eligibility.blockReason === "missing_billing_identity") {
    return `暂无法识别此账号的${markerName}，不能进入风险确认。下一步：请前往「账号与认证」重新登录该账号并在登录核对页核对${markerName}，完成后返回刷新订阅账号；${fallback}`;
  }
  if (eligibility.blockReason === "missing_billing_and_proxy") {
    return `此账号当前未就绪本机转发，且暂无法识别${markerName}，不能进入风险确认。下一步：请前往「账号与认证」为本机代理重新登录该账号，并在登录核对页核对${markerName}后返回刷新；${fallback}`;
  }
  if (account.health === "ready") {
    return `此账号的本机转发未就绪，暂不能进入风险确认。请稍后刷新订阅账号。如果仍不可用，请在「账号与认证」检查本机转发状态，${fallback}`;
  }
  if (account.health === "requires_reauth") {
    return `此账号的本机转发登录已过期，暂不能进入风险确认。下一步：请前往「账号与认证」重新登录本机代理用途，完成后返回刷新订阅账号；${fallback}`;
  }
  if (account.health === "checking") {
    return "此账号的本机转发状态仍在检查中，暂不能进入风险确认。下一步：请稍后刷新状态，或前往「账号与认证」查看进度。";
  }
  return `此账号的本机转发状态当前不可用或待核对，暂不能进入风险确认。下一步：请前往「账号与认证」检查并重新登录本机代理用途，完成后返回刷新订阅账号；${fallback}`;
}

export function experimentalPolicyStatusSuffix(
  policy: EffectiveExperimentalPolicy,
): string {
  switch (policy) {
    case "paused_by_maintainer":
      return "（已暂停）";
    case "hard_blocked":
      return "（不支持本机转发）";
    case "unregistered":
      return "（未开放）";
    default:
      return "";
  }
}
