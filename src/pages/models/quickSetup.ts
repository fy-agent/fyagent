import { MODEL_DIRECTORY_IDS } from "../../shared/features/directory";
import {
  apiProtocolsForTarget,
  isApiProtocol,
  providerApiCredentialError,
  type ApiProtocol,
} from "../../domain/configuration/providerApi";

export const MODEL_TARGETS = MODEL_DIRECTORY_IDS;

export type ModelTarget = (typeof MODEL_TARGETS)[number];
export type ProviderQuickSetupTarget = Extract<
  ModelTarget,
  "claude" | "codex" | "grokbuild"
>;

export const QUICK_SETUP_PROVIDER_IDS: Record<
  ProviderQuickSetupTarget,
  string
> = {
  claude: "fyagent-v2-quick-setup-claude",
  codex: "fyagent-v2-quick-setup-codex",
  grokbuild: "fyagent-v2-quick-setup-grokbuild",
};

export interface QuickSetupFormInput {
  name: string;
  baseUrl: string;
  apiKey: string;
  modelId: string;
  protocol?: ApiProtocol;
}

export type QuickSetupField = keyof QuickSetupFormInput;
export type QuickSetupErrors = Partial<Record<QuickSetupField, string>>;

export interface NormalizedQuickSetupInput {
  name: string;
  baseUrl: string;
  apiKey: string;
  modelId: string;
  protocol?: ApiProtocol;
}

export type QuickSetupValidation =
  | { ok: true; value: NormalizedQuickSetupInput }
  | { ok: false; errors: QuickSetupErrors };

export const isHttpUrl = (value: string): boolean => {
  try {
    const parsed = new URL(value);
    return (
      (parsed.protocol === "http:" || parsed.protocol === "https:") &&
      Boolean(parsed.hostname) &&
      parsed.username === "" &&
      parsed.password === "" &&
      parsed.search === "" &&
      parsed.hash === ""
    );
  } catch {
    return false;
  }
};

export const CLAUDE_EXPLICIT_V1_WARNING =
  "服务地址已包含 /v1。Claude 会继续追加版本路径，可能请求到 /v1/v1/…。通常应填写不含末尾 /v1 的地址；请按服务商文档确认。";

export function invalidBaseUrlMessage(
  target?: ProviderQuickSetupTarget,
): string {
  if (target === "claude") {
    return "请输入有效的 http(s) 服务地址（例如 https://api.anthropic.com，无需末尾 /v1）";
  }
  return "请输入只带 /v1 的 https 接口地址（例如 https://api.deepseek.com/v1）";
}

export function claudeBaseUrlHasExplicitV1Path(value: string): boolean {
  try {
    const parsed = new URL(value.trim());
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:")
      return false;
    return parsed.pathname.split("/").some((segment) => segment === "v1");
  } catch {
    return false;
  }
}

export function parseExplicitModelTarget(
  value: string | null,
): ModelTarget | null {
  return MODEL_TARGETS.includes(value as ModelTarget)
    ? (value as ModelTarget)
    : null;
}

export function parseModelTarget(value: string | null): ModelTarget {
  return parseExplicitModelTarget(value) ?? "claude";
}

export function validateQuickSetup(
  input: QuickSetupFormInput,
  target?: ProviderQuickSetupTarget,
  retainCodexCredential = false,
): QuickSetupValidation {
  const value: NormalizedQuickSetupInput = {
    name: input.name.trim(),
    baseUrl: input.baseUrl.trim(),
    apiKey: input.apiKey.trim(),
    modelId: input.modelId.trim(),
    ...(input.protocol !== undefined ? { protocol: input.protocol } : {}),
  };
  const errors: QuickSetupErrors = {};
  if (
    input.protocol !== undefined &&
    (!isApiProtocol(input.protocol) ||
      (target && !apiProtocolsForTarget(target).includes(input.protocol)))
  )
    errors.protocol = "当前目标不支持所选协议。";

  if (!value.name) errors.name = "请输入配置名称";
  if (!isHttpUrl(value.baseUrl)) errors.baseUrl = invalidBaseUrlMessage(target);
  if (!value.apiKey && !(target === "codex" && retainCodexCredential))
    errors.apiKey = "请输入 API Key";
  const credentialError = providerApiCredentialError(
    value.baseUrl,
    value.apiKey,
    value.protocol,
  );
  if (credentialError) errors.apiKey = credentialError;
  if (!value.modelId) errors.modelId = "请输入模型 ID";
  if (value.apiKey && value.name.includes(value.apiKey))
    errors.name = "配置名称不能包含 API Key";
  if (value.apiKey && value.modelId.includes(value.apiKey))
    errors.modelId = "模型 ID 不能包含 API Key";
  if (
    target &&
    value.apiKey &&
    QUICK_SETUP_PROVIDER_IDS[target].includes(value.apiKey)
  )
    errors.apiKey = "API Key 不能使用该值";
  if (value.apiKey && isHttpUrl(value.baseUrl)) {
    const parsed = new URL(value.baseUrl);
    const pathCollision = parsed.pathname.split("/").some((segment) => {
      if (segment.includes(value.apiKey)) return true;
      try {
        return decodeURIComponent(segment).includes(value.apiKey);
      } catch {
        return false;
      }
    });
    if (
      parsed.hostname.includes(value.apiKey.toLocaleLowerCase("en-US")) ||
      pathCollision
    )
      errors.baseUrl = "服务地址不能包含 API Key";
  }

  return Object.keys(errors).length
    ? { ok: false, errors }
    : { ok: true, value };
}

export function buildQuickSetupRequest(
  target: ProviderQuickSetupTarget,
  input: NormalizedQuickSetupInput,
  codexFeatures?: import("../../shared/features/types").ProviderQuickSetupRequest["codexFeatures"],
): import("../../shared/features/types").ProviderQuickSetupRequest {
  return {
    name: input.name,
    baseUrl: input.baseUrl,
    apiKey: input.apiKey,
    modelId: input.modelId,
    ...(input.protocol !== undefined ? { protocol: input.protocol } : {}),
    ...(target === "codex" && codexFeatures ? { codexFeatures } : {}),
  };
}

export function parseManualModelIds(value: string): string[] {
  const seen = new Set<string>();
  const result: string[] = [];

  for (const candidate of value.split(/[\n,]/u)) {
    const id = candidate.trim();
    if (!id || seen.has(id)) continue;
    seen.add(id);
    result.push(id);
  }

  return result;
}
