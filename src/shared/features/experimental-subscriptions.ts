import type { AgentCatalogResult, AgentOfficialLink } from "./agents";
import type { AgentCatalogId } from "./directory";
import type { ManagedAuthAccountSummary } from "./managed-auth";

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
  provider: ExperimentalSubscriptionProvider;
  target: ExperimentalSubscriptionTarget;
  policy: ExperimentalSubscriptionPolicy;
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

export interface ExperimentalSubscriptionDisconnectResult {
  disconnected: boolean;
  restored: boolean;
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
  EXPERIMENTAL_SUBSCRIPTION_PROVIDERS.length *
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

export function experimentalSubscriptionErrorCode(
  value: unknown,
): ExperimentalSubscriptionErrorCode | null {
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
        !hasExactKeys(entry, ["provider", "target", "policy"]) ||
        !isExperimentalSubscriptionProvider(entry.provider) ||
        !isExperimentalSubscriptionTarget(entry.target) ||
        !isExperimentalSubscriptionPolicy(entry.policy)
      ) {
        throw new Error("Experimental subscriptions policy is unavailable");
      }
      const key = `${entry.provider}:${entry.target}`;
      if (seen.has(key)) {
        throw new Error("Experimental subscriptions policy is unavailable");
      }
      seen.add(key);
      return {
        provider: entry.provider,
        target: entry.target,
        policy: entry.policy,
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

export function hasPausedCapabilityForTarget(
  snapshot: ExperimentalSubscriptionsSnapshot | undefined,
  target: ExperimentalSubscriptionTarget,
): boolean {
  if (!snapshot) return false;
  return snapshot.capabilities.some(
    (entry) =>
      entry.target === target && entry.policy === "paused_by_maintainer",
  );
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

export function formatExperimentalAccountIdentity(
  account: Pick<ManagedAuthAccountSummary, "displayName" | "login">,
): string {
  if (account.displayName && account.displayName !== account.login) {
    return `${account.displayName}（${account.login}）`;
  }
  return account.displayName ?? account.login;
}

export function formatExperimentalAccountHealth(
  health: ManagedAuthAccountSummary["health"],
): string {
  switch (health) {
    case "ready":
      return "可用";
    case "requires_reauth":
      return "需要重新登录";
    case "checking":
      return "检查中";
    default:
      return "暂不可用";
  }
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
