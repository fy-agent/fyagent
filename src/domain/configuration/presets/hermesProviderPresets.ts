/**
 * Hermes Agent provider presets configuration
 * Hermes uses custom_providers array in config.yaml
 */
import type { ProviderCategory } from "../types";
import type { TemplateValueConfig } from "./claudeProviderPresets";
import {
  a6ApiVendor,
  aiCodeMirrorVendor,
  aiCodeWithVendor,
  aiCodingVendor,
  aiGoCodeVendor,
  aiHubMixVendor,
  amuxVendor,
  apiNebulaVendor,
  apikeyFunVendor,
  atlasCloudVendor,
  baiLingVendor,
  baiduQianfanTokenPlanVendor,
  bytePlusVendor,
  ccSubVendor,
  cherryInVendor,
  claudeCnVendor,
  code0Vendor,
  code9527Vendor,
  compshareCodingPlanVendor,
  compshareVendor,
  crazyRouterVendor,
  cubenceVendor,
  deepSeekVendor,
  dmxApiVendor,
  eFlowCodeVendor,
  eTokAiVendor,
  fennoAiVendor,
  fluxaTokenPlanVendor,
  jieKouAiVendor,
  katCoderVendor,
  kimiForCodingGlobalVendor,
  kimiForCodingVendor,
  kimiGlobalVendor,
  kimiVendor,
  longcatVendor,
  micuVendor,
  miniMaxEnVendor,
  miniMaxVendor,
  modelScopeVendor,
  nekoCodeVendor,
  novitaAiVendor,
  nvidiaVendor,
  openRouterVendor,
  packyCodeVendor,
  pipellmVendor,
  ppioVendor,
  qianwenCodingPlanVendor,
  qianwenTokenPlanVendor,
  qianwenVendor,
  qiniuVendor,
  qwenCloudForCodingVendor,
  qwenCloudTokenPlanVendor,
  qwenCloudVendor,
  rightCodeVendor,
  runApiVendor,
  shengsuanyunVendor,
  siliconFlowEnVendor,
  siliconFlowVendor,
  soleApiVendor,
  soshowVendor,
  sssAiCodeVendor,
  subRouterVendor,
  sudoCodeChatVendor,
  sudoCodeUsVendor,
  teamoRouterVendor,
  tencentTokenPlanEnterpriseLiteIntlVendor,
  tencentTokenPlanEnterpriseLiteVendor,
  tencentTokenPlanEnterpriseProIntlVendor,
  tencentTokenPlanEnterpriseProVendor,
  tencentTokenPlanIntlVendor,
  tencentTokenPlanVendor,
  theRouterVendor,
  unity2AiVendor,
  volcengineAgentPlanVendor,
  volcengineCodingPlanVendor,
  volcengineDoubaoVendor,
  xiaomiMimoTokenPlanChinaVendor,
  xiaomiMimoVendor,
  zetaApiVendor,
  zhipuGlmEnVendor,
  zhipuGlmVendor,
  withoutVendorFields,
  type PresetTheme,
} from "./vendorRegistry";
import type { PresetFamilyFields } from "./presetFamilies";

/**
 * Marker field and source values that `hermes_config.rs::get_providers`
 * injects onto each settings payload. Kept in sync with the Rust constants
 * `PROVIDER_SOURCE_FIELD` / `PROVIDER_SOURCE_CUSTOM_LIST` / `PROVIDER_SOURCE_DICT`.
 */
export const HERMES_PROVIDER_SOURCE_FIELD = "_cc_source";
export const HERMES_PROVIDER_SOURCE_CUSTOM_LIST = "custom_providers";
export const HERMES_PROVIDER_SOURCE_DICT = "providers_dict";

/**
 * True when the provider was sourced from Hermes' v12+ `providers:` dict —
 * FyAgent renders those read-only and routes edits to Hermes Web UI.
 */
export function isHermesReadOnlyProvider(settingsConfig: unknown): boolean {
  if (!settingsConfig || typeof settingsConfig !== "object") {
    return false;
  }
  const marker = (settingsConfig as Record<string, unknown>)[
    HERMES_PROVIDER_SOURCE_FIELD
  ];
  return marker === HERMES_PROVIDER_SOURCE_DICT;
}

/**
 * A model entry under a Hermes custom_provider.
 *
 * Serialized to YAML as a dict keyed by `id`:
 *
 * ```yaml
 * models:
 *   anthropic/claude-opus-5:
 *     context_length: 200000
 * ```
 *
 * Hermes' `_VALID_CUSTOM_PROVIDER_FIELDS` (hermes_cli/config.py) does not include
 * `max_tokens` at the per-model level — writing it produces an "unknown field"
 * warning on Hermes startup. Max tokens is a per-request parameter, not a
 * provider-level config.
 */
export interface HermesModel {
  /** Model ID — becomes the YAML key and the value written to top-level model.default. */
  id: string;
  /** Optional display label (UI only, not serialized to YAML). */
  name?: string;
  /** Override the auto-detected context window. */
  context_length?: number;
}

/**
 * Top-level `model:` defaults suggested by a preset.
 *
 * Written to the YAML `model:` section when the user switches to this provider.
 * Per-model `context_length` lives on the individual `HermesModel` entries and
 * flows through `custom_providers[].models`, not this object.
 */
export interface HermesSuggestedDefaults {
  model: {
    /** Model ID for `model.default`. Typically equals `models[0].id`. */
    default: string;
    /** Value for `model.provider`. Omit to use the custom_provider name. */
    provider?: string;
  };
}

/** Hermes custom_provider protocol mode. Always written explicitly. */
export type HermesApiMode =
  | "chat_completions"
  | "anthropic_messages"
  | "codex_responses"
  | "bedrock_converse";

/** Default mode used when a provider has no stored value yet. */
export const HERMES_DEFAULT_API_MODE: HermesApiMode = "chat_completions";

/** Dropdown options for the API Mode selector. `labelKey` is looked up in i18n. */
export const hermesApiModes: Array<{
  value: HermesApiMode;
  labelKey: string;
}> = [
  { value: "chat_completions", labelKey: "hermes.form.apiModeChatCompletions" },
  {
    value: "anthropic_messages",
    labelKey: "hermes.form.apiModeAnthropicMessages",
  },
  { value: "codex_responses", labelKey: "hermes.form.apiModeCodexResponses" },
  {
    value: "bedrock_converse",
    labelKey: "hermes.form.apiModeBedrockConverse",
  },
];

export interface HermesProviderPreset extends PresetFamilyFields {
  name: string;
  nameKey?: string;
  websiteUrl: string;
  apiKeyUrl?: string;
  settingsConfig: HermesProviderSettingsConfig;
  isOfficial?: boolean;
  category?: ProviderCategory;
  templateValues?: Record<string, TemplateValueConfig>;
  theme?: PresetTheme;
  icon?: string;
  iconColor?: string;
  isCustomTemplate?: boolean;
  /** Optional top-level `model:` defaults written on switch. */
  suggestedDefaults?: HermesSuggestedDefaults;
}

export interface HermesProviderSettingsConfig {
  name: string;
  base_url?: string;
  api_key?: string;
  api_mode?: HermesApiMode;
  /** UI-side ordered list; serialized to YAML as a dict keyed by id. */
  models?: HermesModel[];
  /** Delay in seconds between consecutive requests to this provider. */
  rate_limit_delay?: number;
  [key: string]: unknown;
}

const buildHermesProviderPresets = (): HermesProviderPreset[] => [
  {
    ...withoutVendorFields(kimiVendor, "apiKeyUrl"),
    settingsConfig: {
      name: "kimi",
      base_url: "https://api.moonshot.cn/v1",
      api_key: "",
      api_mode: "chat_completions",
      models: [
        { id: "kimi-k2.7-code", name: "Kimi K2.7 Code" },
        { id: "kimi-k3", name: "Kimi K3", context_length: 1048576 },
        {
          id: "kimi-k2.7-code-highspeed",
          name: "Kimi K2.7 Code HighSpeed",
          context_length: 262144,
        },
        { id: "kimi-k2.6", name: "Kimi K2.6", context_length: 262144 },
      ],
    },
    suggestedDefaults: {
      model: { default: "kimi-k2.7-code", provider: "kimi" },
    },
  },
  // API 开放平台海外/Global 变体：platform.kimi.ai + api.moonshot.ai 端点
  {
    ...withoutVendorFields(kimiGlobalVendor, "apiKeyUrl"),
    settingsConfig: {
      name: "kimi",
      base_url: "https://api.moonshot.ai/v1",
      api_key: "",
      api_mode: "chat_completions",
      models: [
        { id: "kimi-k2.7-code", name: "Kimi K2.7 Code" },
        { id: "kimi-k3", name: "Kimi K3", context_length: 1048576 },
        {
          id: "kimi-k2.7-code-highspeed",
          name: "Kimi K2.7 Code HighSpeed",
          context_length: 262144,
        },
        { id: "kimi-k2.6", name: "Kimi K2.6", context_length: 262144 },
      ],
    },
    suggestedDefaults: {
      model: { default: "kimi-k2.7-code", provider: "kimi" },
    },
  },
  {
    ...withoutVendorFields(kimiForCodingVendor, "apiKeyUrl"),
    settingsConfig: {
      name: "kimi_coding",
      base_url: "https://api.kimi.com/coding/",
      api_key: "",
      api_mode: "anthropic_messages",
      models: [{ id: "kimi-for-coding", name: "Kimi For Coding" }],
    },
    suggestedDefaults: {
      model: { default: "kimi-for-coding", provider: "kimi_coding" },
    },
  },
  // 海外/Global 变体：kimi.ai/code + api.kimi.ai 端点，其余与国内版一致
  {
    ...withoutVendorFields(kimiForCodingGlobalVendor, "apiKeyUrl"),
    settingsConfig: {
      name: "kimi_coding",
      base_url: "https://api.kimi.ai/coding/",
      api_key: "",
      api_mode: "anthropic_messages",
      models: [{ id: "kimi-for-coding", name: "Kimi For Coding" }],
    },
    suggestedDefaults: {
      model: { default: "kimi-for-coding", provider: "kimi_coding" },
    },
  },
  {
    ...packyCodeVendor,
    settingsConfig: {
      name: "packycode",
      base_url: "https://www.packyapi.ai",
      api_key: "",
      api_mode: "anthropic_messages",
      models: [
        { id: "claude-opus-5", name: "Claude Opus 5" },
        { id: "claude-sonnet-5", name: "Claude Sonnet 5" },
        { id: "claude-haiku-4-5-20251001", name: "Claude Haiku 4.5" },
        {
          id: "claude-opus-5-5",
          name: "Claude Opus 5.5",
          context_length: 1000000,
        },
        {
          id: "claude-fable-5-1",
          name: "Claude Fable 5.1",
          context_length: 1000000,
        },
      ],
    },
    suggestedDefaults: {
      model: { default: "claude-opus-5", provider: "packycode" },
    },
  },
  {
    ...zetaApiVendor,
    settingsConfig: {
      name: "zetaapi",
      base_url: "https://api.zetaapi.ai/v1",
      api_key: "",
      api_mode: "chat_completions",
      models: [{ id: "gpt-5.6-sol", name: "GPT-5.6 Sol" }],
    },
    suggestedDefaults: {
      model: { default: "gpt-5.6-sol", provider: "zetaapi" },
    },
  },
  {
    ...apiNebulaVendor,
    settingsConfig: {
      name: "apinebula",
      base_url: "https://apinebula.ai/v1",
      api_key: "",
      api_mode: "chat_completions",
      models: [
        {
          id: "gpt-5.6-sol",
          name: "GPT-5.6 Sol",
        },
        { id: "gpt-6-astra", name: "GPT-6 Astra", context_length: 1050000 },
      ],
    },
    suggestedDefaults: {
      model: { default: "gpt-5.6-sol", provider: "apinebula" },
    },
  },
  {
    ...aiCodeMirrorVendor,
    settingsConfig: {
      name: "aicodemirror",
      base_url: "https://api.aicodemirror.ai/api/claudecode",
      api_key: "",
      api_mode: "anthropic_messages",
      models: [
        { id: "claude-opus-5", name: "Claude Opus 5" },
        { id: "claude-sonnet-5", name: "Claude Sonnet 5" },
        { id: "claude-haiku-4-5-20251001", name: "Claude Haiku 4.5" },
      ],
    },
    suggestedDefaults: {
      model: { default: "claude-opus-5", provider: "aicodemirror" },
    },
  },
  {
    ...fennoAiVendor,
    settingsConfig: {
      name: "fenno",
      base_url: "https://api.fenno.ai/v1",
      api_key: "",
      api_mode: "chat_completions",
      models: [{ id: "gpt-5.6-sol", name: "GPT-5.6 Sol" }],
    },
    suggestedDefaults: {
      model: { default: "gpt-5.6-sol", provider: "fenno" },
    },
  },
  {
    ...runApiVendor,
    settingsConfig: {
      name: "runapi",
      base_url: "https://runapi.host",
      api_key: "",
      api_mode: "anthropic_messages",
      models: [
        { id: "claude-opus-5", name: "Claude Opus 5" },
        { id: "claude-sonnet-5", name: "Claude Sonnet 5" },
        { id: "claude-haiku-4-5", name: "Claude Haiku 4.5" },
        {
          id: "claude-opus-5-5",
          name: "Claude Opus 5.5",
          context_length: 1000000,
        },
        {
          id: "claude-fable-5-1",
          name: "Claude Fable 5.1",
          context_length: 1000000,
        },
      ],
    },
    templateValues: {
      apiKey: {
        label: "API Key",
        placeholder: "",
        editorValue: "",
      },
    },
    suggestedDefaults: {
      model: { default: "claude-sonnet-5", provider: "runapi" },
    },
  },
  {
    ...unity2AiVendor,
    settingsConfig: {
      name: "unity2",
      base_url: "https://api.unity2.ai/v1",
      api_key: "",
      api_mode: "chat_completions",
      models: [
        {
          id: "gpt-5.6-sol",
          name: "GPT-5.6 Sol",
          context_length: 400000,
        },
      ],
    },
    suggestedDefaults: {
      model: { default: "gpt-5.6-sol", provider: "unity2" },
    },
  },
  {
    ...shengsuanyunVendor,
    settingsConfig: {
      name: "shengsuanyun",
      base_url: "https://router.shengsuanyun.com/api/v1",
      api_key: "",
      api_mode: "chat_completions",
      models: [
        { id: "openai/gpt-5.6-sol", name: "GPT-5.6 Sol" },
        {
          id: "openai/gpt-6-astra",
          name: "GPT-6 Astra",
          context_length: 1050000,
        },
      ],
    },
    suggestedDefaults: {
      model: { default: "openai/gpt-5.6-sol", provider: "shengsuanyun" },
    },
  },
  {
    ...aiGoCodeVendor,
    settingsConfig: {
      name: "aigocode",
      base_url: "https://api.aigocode.app",
      api_key: "",
      api_mode: "anthropic_messages",
      models: [
        { id: "claude-opus-5", name: "Claude Opus 5" },
        { id: "claude-sonnet-5", name: "Claude Sonnet 5" },
        { id: "claude-haiku-4-5-20251001", name: "Claude Haiku 4.5" },
      ],
    },
    suggestedDefaults: {
      model: { default: "claude-opus-5", provider: "aigocode" },
    },
  },
  {
    ...qiniuVendor,
    settingsConfig: {
      name: "qiniu",
      base_url: "https://api.qnaigc.com/v1",
      api_key: "",
      api_mode: "chat_completions",
      models: [
        { id: "gpt-6-astra", name: "GPT-6 Astra", context_length: 1050000 },
        { id: "moonshotai/kimi-k3", name: "Kimi K3", context_length: 1048576 },
        { id: "z-ai/glm-5.3", name: "GLM-5.3", context_length: 1048576 },
        {
          id: "z-ai/glm-5.3-flash",
          name: "GLM-5.3-Flash",
          context_length: 1048576,
        },
      ],
    },
    suggestedDefaults: {
      model: { default: "gpt-6-astra", provider: "qiniu" },
    },
  },
  {
    ...aiCodingVendor,
    settingsConfig: {
      name: "aicoding",
      base_url: "https://api.aicoding.inc",
      api_key: "",
      api_mode: "anthropic_messages",
      models: [
        { id: "claude-opus-5", name: "Claude Opus 5" },
        { id: "claude-sonnet-5", name: "Claude Sonnet 5" },
        { id: "claude-haiku-4-5-20251001", name: "Claude Haiku 4.5" },
      ],
    },
    suggestedDefaults: {
      model: { default: "claude-opus-5", provider: "aicoding" },
    },
  },
  {
    ...subRouterVendor,
    settingsConfig: {
      name: "subrouter",
      base_url: "https://subrouter.ai/v1",
      api_key: "",
      api_mode: "chat_completions",
      models: [
        {
          id: "gpt-5.6-sol",
          name: "GPT-5.6 Sol",
          context_length: 400000,
        },
        { id: "gpt-6-astra", name: "GPT-6 Astra", context_length: 1050000 },
      ],
    },
    suggestedDefaults: {
      model: { default: "gpt-5.6-sol", provider: "subrouter" },
    },
  },
  {
    // FluxA AgentMarket 以合作价转售的百度智能云 TokenPlan：产品页写明
    // "purchase it through AgentMarket, then use Baidu AI Cloud's endpoint and
    // API key directly"，端点取其所链的百度国际站 Token Plan Enterprise 文档
    // （2026-09-16 版）team 专属基址 —— 与国内个人版 qianfan.baidubce.com/
    // .../personal 是两套部署，勿合并。OpenAI 兼容基址走
    // chat_completions。阵容与窗口按 FluxA 产品页模型表
    // （glm-5.2 500k ≠ 国内版千帆平台 1M，国际 team 部署口径，勿按国内预设
    // "修正"）；标注 Coming soon 的 deepseek-v4-pro-0813 / glm-5.3 不收。
    // Kimi K2.6 是定稿赞助文案点名的模型，FluxA 产品页模型表与百度国际站
    // team 文档都没列它：id / 窗口取 FluxA baidu-ai-cloud 模型目录（categories
    // 只有 text）与国内 Token Plan 预设（262144）双重印证，非臆造
    ...fluxaTokenPlanVendor,
    settingsConfig: {
      name: "fluxa_tokenplan",
      base_url: "https://api.baiduqianfan.ai/v2/tokenplan/team",
      api_key: "",
      api_mode: "chat_completions",
      models: [
        { id: "deepseek-v4-pro", name: "DeepSeek V4 Pro" },
        { id: "deepseek-v4-flash-0731", name: "DeepSeek V4 Flash 0731" },
        { id: "deepseek-v4-flash", name: "DeepSeek V4 Flash" },
        { id: "deepseek-v3.2", name: "DeepSeek V3.2" },
        { id: "glm-5.2", name: "GLM-5.2" },
        { id: "glm-5.1", name: "GLM-5.1" },
        { id: "glm-5", name: "GLM-5" },
        { id: "kimi-k2.6", name: "Kimi K2.6" },
      ],
    },
    suggestedDefaults: {
      model: { default: "deepseek-v4-pro", provider: "fluxa_tokenplan" },
    },
  },
  {
    ...apikeyFunVendor,
    settingsConfig: {
      name: "apikeyfun",
      base_url: "https://api.apikey.fan",
      api_key: "",
      api_mode: "anthropic_messages",
      models: [
        {
          id: "claude-opus-5",
          name: "Claude Opus 5",
          context_length: 1000000,
        },
        {
          id: "claude-sonnet-5",
          name: "Claude Sonnet 5",
          context_length: 1000000,
        },
        {
          id: "claude-haiku-4-5",
          name: "Claude Haiku 4.5",
          context_length: 200000,
        },
      ],
    },
    suggestedDefaults: {
      model: { default: "claude-opus-5", provider: "apikeyfun" },
    },
  },
  {
    ...code9527Vendor,
    settingsConfig: {
      name: "9527code",
      base_url: "https://9527.codes",
      api_key: "",
      api_mode: "anthropic_messages",
      models: [
        {
          id: "claude-opus-5",
          name: "Claude Opus 5",
          context_length: 1000000,
        },
        {
          id: "claude-sonnet-5",
          name: "Claude Sonnet 5",
          context_length: 1000000,
        },
        {
          id: "claude-haiku-4-5",
          name: "Claude Haiku 4.5",
          context_length: 200000,
        },
        {
          id: "claude-opus-5-5",
          name: "Claude Opus 5.5",
          context_length: 1000000,
        },
        {
          id: "claude-fable-5-1",
          name: "Claude Fable 5.1",
          context_length: 1000000,
        },
      ],
    },
    suggestedDefaults: {
      model: { default: "claude-opus-5", provider: "9527code" },
    },
  },
  {
    ...code0Vendor,
    settingsConfig: {
      name: "code0",
      base_url: "https://code0.ai/v1",
      api_key: "",
      api_mode: "chat_completions",
      models: [
        { id: "gpt-5.6-sol", name: "GPT-5.6 Sol" },
        { id: "gpt-6-astra", name: "GPT-6 Astra", context_length: 1050000 },
      ],
    },
    suggestedDefaults: {
      model: { default: "gpt-5.6-sol", provider: "code0" },
    },
  },
  {
    ...teamoRouterVendor,
    settingsConfig: {
      name: "teamorouter",
      base_url: "https://api.teamorouter.cn/v1",
      api_key: "",
      api_mode: "chat_completions",
      models: [{ id: "gpt-5.6-sol", name: "GPT-5.6 Sol" }],
    },
    suggestedDefaults: {
      model: { default: "gpt-5.6-sol", provider: "teamorouter" },
    },
  },
  {
    ...ppioVendor,
    settingsConfig: {
      name: "ppio",
      base_url: "https://api.ppio.com/openai/v1",
      api_key: "",
      api_mode: "chat_completions",
      models: [
        {
          id: "deepseek/deepseek-v4-flash-0731",
          name: "Deepseek V4 Flash 0731",
          context_length: 1048576,
        },
      ],
    },
    suggestedDefaults: {
      model: {
        default: "deepseek/deepseek-v4-flash-0731",
        provider: "ppio",
      },
    },
  },
  {
    ...claudeCnVendor,
    settingsConfig: {
      name: "claudecn",
      base_url: "https://claudecn.top",
      api_key: "",
      api_mode: "anthropic_messages",
      models: [
        { id: "claude-opus-5", name: "Claude Opus 5" },
        { id: "claude-sonnet-5", name: "Claude Sonnet 5" },
        { id: "claude-haiku-4-5", name: "Claude Haiku 4.5" },
        {
          id: "claude-opus-5-5",
          name: "Claude Opus 5.5",
          context_length: 1000000,
        },
        {
          id: "claude-fable-5-1",
          name: "Claude Fable 5.1",
          context_length: 1000000,
        },
      ],
    },
    templateValues: {
      apiKey: {
        label: "API Key",
        placeholder: "",
        editorValue: "",
      },
    },
    suggestedDefaults: {
      model: { default: "claude-sonnet-5", provider: "claudecn" },
    },
  },
  {
    ...volcengineAgentPlanVendor,
    settingsConfig: {
      name: "ark_agentplan",
      base_url: "https://ark.cn-beijing.volces.com/api/plan",
      api_key: "",
      api_mode: "anthropic_messages",
      models: [
        {
          id: "ark-code-latest",
          name: "Ark Code Latest",
        },
      ],
    },
    suggestedDefaults: {
      model: {
        default: "ark-code-latest",
        provider: "ark_agentplan",
      },
    },
  },
  {
    ...volcengineCodingPlanVendor,
    settingsConfig: {
      name: "ark_codingplan",
      base_url: "https://ark.cn-beijing.volces.com/api/coding",
      api_key: "",
      api_mode: "anthropic_messages",
      models: [
        {
          id: "ark-code-latest",
          name: "Ark Code Latest",
        },
      ],
    },
    suggestedDefaults: {
      model: {
        default: "ark-code-latest",
        provider: "ark_codingplan",
      },
    },
  },
  {
    ...bytePlusVendor,
    settingsConfig: {
      name: "byteplus",
      base_url: "https://ark.ap-southeast.bytepluses.com/api/coding",
      api_key: "",
      api_mode: "anthropic_messages",
      models: [
        {
          id: "ark-code-latest",
          name: "Ark Code Latest",
        },
      ],
    },
    suggestedDefaults: {
      model: {
        default: "ark-code-latest",
        provider: "byteplus",
      },
    },
  },
  {
    ...volcengineDoubaoVendor,
    settingsConfig: {
      name: "doubao_seed",
      base_url: "https://ark.cn-beijing.volces.com/api/compatible",
      api_key: "",
      api_mode: "anthropic_messages",
      models: [
        {
          id: "doubao-seed-2-1-pro-260628",
          name: "Doubao Seed 2.1 Pro",
        },
      ],
    },
    suggestedDefaults: {
      model: {
        default: "doubao-seed-2-1-pro-260628",
        provider: "doubao_seed",
      },
    },
  },
  {
    ...siliconFlowVendor,
    settingsConfig: {
      name: "siliconflow",
      base_url: "https://api.siliconflow.cn/v1",
      api_key: "",
      api_mode: "chat_completions",
      models: [
        {
          id: "Pro/MiniMaxAI/MiniMax-M2.5",
          name: "Pro / MiniMax M2.5",
        },
      ],
    },
    suggestedDefaults: {
      model: {
        default: "Pro/MiniMaxAI/MiniMax-M2.5",
        provider: "siliconflow",
      },
    },
  },
  {
    ...siliconFlowEnVendor,
    settingsConfig: {
      name: "siliconflow_en",
      base_url: "https://api.siliconflow.com/v1",
      api_key: "",
      api_mode: "chat_completions",
      models: [{ id: "MiniMaxAI/MiniMax-M3", name: "MiniMax M3" }],
    },
    suggestedDefaults: {
      model: {
        default: "MiniMaxAI/MiniMax-M3",
        provider: "siliconflow_en",
      },
    },
  },
  {
    ...nekoCodeVendor,
    settingsConfig: {
      name: "nekocode",
      base_url: "https://nekocode.ai/v1",
      api_key: "",
      api_mode: "chat_completions",
      models: [{ id: "gpt-5.6-sol", name: "GPT-5.6 Sol" }],
    },
    suggestedDefaults: {
      model: { default: "gpt-5.6-sol", provider: "nekocode" },
    },
  },
  {
    ...a6ApiVendor,
    settingsConfig: {
      name: "a6api",
      base_url: "https://api.a6api.com/v1",
      api_key: "",
      api_mode: "chat_completions",
      models: [
        { id: "gpt-5.6-sol", name: "GPT-5.6 Sol" },
        { id: "gpt-6-astra", name: "GPT-6 Astra", context_length: 1050000 },
      ],
    },
    suggestedDefaults: {
      model: { default: "gpt-5.6-sol", provider: "a6api" },
    },
  },
  {
    ...atlasCloudVendor,
    settingsConfig: {
      name: "atlascloud",
      base_url: "https://api.atlascloud.ai/v1",
      api_key: "",
      api_mode: "chat_completions",
      models: [
        {
          id: "zai-org/glm-5.1",
          name: "GLM 5.1",
        },
      ],
    },
    suggestedDefaults: {
      model: { default: "zai-org/glm-5.1", provider: "atlascloud" },
    },
  },
  {
    ...compshareVendor,
    settingsConfig: {
      name: "compshare",
      base_url: "https://api.modelverse.cn/v1",
      api_key: "",
      api_mode: "chat_completions",
      models: [
        { id: "gpt-6-astra", name: "GPT-6 Astra", context_length: 1050000 },
        { id: "kimi-k3", name: "Kimi K3", context_length: 1048576 },
      ],
    },
    suggestedDefaults: {
      model: { default: "gpt-6-astra", provider: "compshare" },
    },
  },
  {
    ...compshareCodingPlanVendor,
    settingsConfig: {
      name: "compshare_coding",
      base_url: "https://cp.compshare.cn/v1",
      api_key: "",
      api_mode: "chat_completions",
      models: [{ id: "gpt-5.6-sol", name: "GPT-5.6 Sol" }],
    },
    suggestedDefaults: {
      model: { default: "gpt-5.6-sol", provider: "compshare_coding" },
    },
  },
  {
    ...ccSubVendor,
    settingsConfig: {
      name: "ccsub",
      base_url: "https://www.ccsub.net/v1",
      api_key: "",
      api_mode: "chat_completions",
      models: [
        {
          id: "gpt-6-astra",
          name: "GPT-6 Astra",
          context_length: 1050000,
        },
      ],
    },
    suggestedDefaults: {
      model: { default: "gpt-6-astra", provider: "ccsub" },
    },
  },
  {
    ...sssAiCodeVendor,
    settingsConfig: {
      name: "sssaicode",
      base_url: "https://node-hk.sssaicodeapi.com/api",
      api_key: "",
      api_mode: "anthropic_messages",
      models: [
        { id: "claude-opus-5", name: "Claude Opus 5" },
        { id: "claude-sonnet-5", name: "Claude Sonnet 5" },
        { id: "claude-haiku-4-5-20251001", name: "Claude Haiku 4.5" },
      ],
    },
    suggestedDefaults: {
      model: { default: "claude-opus-5", provider: "sssaicode" },
    },
  },
  {
    ...soleApiVendor,
    settingsConfig: {
      name: "soleapi",
      base_url: "https://soleapi.com",
      api_key: "",
      api_mode: "anthropic_messages",
      models: [
        {
          id: "claude-opus-5",
          name: "Claude Opus 5",
          context_length: 1000000,
        },
        {
          id: "claude-sonnet-5",
          name: "Claude Sonnet 5",
          context_length: 1000000,
        },
        {
          id: "claude-haiku-4-5-20251001",
          name: "Claude Haiku 4.5",
          context_length: 200000,
        },
      ],
    },
    suggestedDefaults: {
      model: { default: "claude-opus-5", provider: "soleapi" },
    },
  },
  {
    ...micuVendor,
    settingsConfig: {
      name: "micu",
      base_url: "https://www.micuapi.ai",
      api_key: "",
      api_mode: "anthropic_messages",
      models: [
        { id: "claude-opus-5", name: "Claude Opus 5" },
        { id: "claude-sonnet-5", name: "Claude Sonnet 5" },
        { id: "claude-haiku-4-5-20251001", name: "Claude Haiku 4.5" },
      ],
    },
    suggestedDefaults: {
      model: { default: "claude-opus-5", provider: "micu" },
    },
  },
  {
    ...rightCodeVendor,
    settingsConfig: {
      name: "rightcode",
      base_url: "https://www.rightapi.ai/claude",
      api_key: "",
      api_mode: "anthropic_messages",
      models: [
        { id: "claude-opus-5", name: "Claude Opus 5" },
        { id: "claude-sonnet-5", name: "Claude Sonnet 5" },
        { id: "claude-haiku-4-5-20251001", name: "Claude Haiku 4.5" },
      ],
    },
    suggestedDefaults: {
      model: { default: "claude-opus-5", provider: "rightcode" },
    },
  },
  {
    ...eTokAiVendor,
    settingsConfig: {
      name: "etok",
      base_url: "https://api.etok.ai",
      api_key: "",
      api_mode: "anthropic_messages",
      models: [
        { id: "claude-opus-5", name: "Claude Opus 5" },
        { id: "claude-sonnet-5", name: "Claude Sonnet 5" },
        { id: "claude-haiku-4-5-20251001", name: "Claude Haiku 4.5" },
      ],
    },
    suggestedDefaults: {
      model: { default: "claude-opus-5", provider: "etok" },
    },
  },
  {
    ...cubenceVendor,
    settingsConfig: {
      name: "cubence",
      base_url: "https://api.cubence.com",
      api_key: "",
      api_mode: "anthropic_messages",
      models: [
        { id: "claude-opus-5", name: "Claude Opus 5" },
        { id: "claude-sonnet-5", name: "Claude Sonnet 5" },
        { id: "claude-haiku-4-5-20251001", name: "Claude Haiku 4.5" },
      ],
    },
    suggestedDefaults: {
      model: { default: "claude-opus-5", provider: "cubence" },
    },
  },
  {
    ...crazyRouterVendor,
    settingsConfig: {
      name: "crazyrouter",
      base_url: "https://cn.crazyrouter.com",
      api_key: "",
      api_mode: "anthropic_messages",
      models: [
        { id: "claude-opus-5", name: "Claude Opus 5" },
        { id: "claude-sonnet-5", name: "Claude Sonnet 5" },
        { id: "claude-haiku-4-5-20251001", name: "Claude Haiku 4.5" },
        {
          id: "claude-fable-5-1",
          name: "Claude Fable 5.1",
          context_length: 1000000,
        },
      ],
    },
    suggestedDefaults: {
      model: { default: "claude-opus-5", provider: "crazyrouter" },
    },
  },
  {
    ...dmxApiVendor,
    settingsConfig: {
      name: "dmxapi",
      base_url: "https://www.dmxapi.cn/v1",
      api_key: "",
      api_mode: "chat_completions",
      models: [{ id: "gpt-5.6-sol", name: "GPT-5.6 Sol" }],
    },
    suggestedDefaults: {
      model: { default: "gpt-5.6-sol", provider: "dmxapi" },
    },
  },
  {
    ...qiniuVendor,
    settingsConfig: {
      name: "qiniu",
      base_url: "https://api.qnaigc.com/v1",
      api_key: "",
      api_mode: "chat_completions",
      models: [{ id: "gpt-5.6-sol", name: "GPT-5.6 Sol" }],
    },
    suggestedDefaults: {
      model: { default: "gpt-5.6-sol", provider: "qiniu" },
    },
  },
  {
    ...sudoCodeChatVendor,
    settingsConfig: {
      name: "sudocode",
      base_url: "https://api.sudocode.chat/v1",
      api_key: "",
      api_mode: "codex_responses",
      models: [
        {
          id: "gpt-5.6-sol",
          name: "GPT-5.6 Sol",
        },
        { id: "gpt-6-sol", name: "GPT-6 Sol", context_length: 1050000 },
        { id: "gpt-6-luna", name: "GPT-6 Luna", context_length: 1050000 },
        { id: "gpt-6-astra", name: "GPT-6 Astra", context_length: 1050000 },
      ],
    },
    suggestedDefaults: {
      model: { default: "gpt-5.6-sol", provider: "sudocode" },
    },
  },
  {
    ...sudoCodeUsVendor,
    settingsConfig: {
      name: "sudocode_us",
      base_url: "https://sudocode.us/v1",
      api_key: "",
      api_mode: "codex_responses",
      models: [
        {
          id: "gpt-5.6-sol",
          name: "GPT-5.6 Sol",
        },
        { id: "gpt-6-sol", name: "GPT-6 Sol", context_length: 1050000 },
        { id: "gpt-6-astra", name: "GPT-6 Astra", context_length: 1050000 },
      ],
    },
    suggestedDefaults: {
      model: { default: "gpt-5.6-sol", provider: "sudocode_us" },
    },
  },
  {
    ...amuxVendor,
    settingsConfig: {
      name: "amux",
      base_url: "https://api.amux.ai/v1",
      api_key: "",
      api_mode: "chat_completions",
      models: [
        { id: "gpt-5.6-sol", name: "GPT-5.6 Sol" },
        { id: "gpt-6-astra", name: "GPT-6 Astra", context_length: 1050000 },
      ],
    },
    suggestedDefaults: {
      model: { default: "gpt-5.6-sol", provider: "amux" },
    },
  },
  {
    ...atlasCloudVendor,
    settingsConfig: {
      name: "atlascloud",
      base_url: "https://api.atlascloud.ai/v1",
      api_key: "",
      api_mode: "chat_completions",
      models: [
        {
          id: "zai-org/glm-5.1",
          name: "GLM 5.1",
        },
      ],
    },
    suggestedDefaults: {
      model: { default: "zai-org/glm-5.1", provider: "atlascloud" },
    },
  },
  {
    ...soshowVendor,
    settingsConfig: {
      name: "soshow",
      base_url: "https://maas.so-show.com",
      api_key: "",
      api_mode: "anthropic_messages",
      models: [
        { id: "claude-opus-5", name: "Claude Opus 5" },
        { id: "claude-sonnet-5", name: "Claude Sonnet 5" },
      ],
    },
    suggestedDefaults: {
      model: { default: "claude-opus-5", provider: "soshow" },
    },
  },
  {
    ...openRouterVendor,
    nameKey: "providerForm.presets.openrouter",
    settingsConfig: {
      name: "openrouter",
      base_url: "https://openrouter.ai/api/v1",
      api_key: "",
      api_mode: "chat_completions",
      models: [
        {
          id: "anthropic/claude-opus-5",
          name: "Claude Opus 5",
          context_length: 1000000,
        },
        {
          id: "anthropic/claude-sonnet-5",
          name: "Claude Sonnet 5",
          context_length: 1000000,
        },
        {
          id: "anthropic/claude-haiku-4.5",
          name: "Claude Haiku 4.5",
          context_length: 200000,
        },
        {
          id: "openai/gpt-5.6-sol",
          name: "GPT-5.6 Sol",
          context_length: 400000,
        },
        {
          id: "google/gemini-3.6-flash",
          name: "Gemini 3.6 Flash",
          context_length: 1000000,
        },
        {
          id: "anthropic/claude-opus-5.5",
          name: "Claude Opus 5.5",
          context_length: 1000000,
        },
        {
          id: "anthropic/claude-fable-5.1",
          name: "Claude Fable 5.1",
          context_length: 1000000,
        },
        {
          id: "openai/gpt-6-astra",
          name: "GPT-6 Astra",
          context_length: 1050000,
        },
        {
          id: "google/gemini-3.8-flash",
          name: "Gemini 3.8 Flash",
          context_length: 1048576,
        },
      ],
    },
    iconColor: "#6366F1",
    suggestedDefaults: {
      model: { default: "anthropic/claude-opus-5", provider: "openrouter" },
    },
  },
  {
    ...deepSeekVendor,
    nameKey: "providerForm.presets.deepseek",
    settingsConfig: {
      name: "deepseek",
      base_url: "https://api.deepseek.com",
      api_key: "",
      api_mode: "chat_completions",
      models: [
        {
          id: "deepseek-v4-pro",
          name: "DeepSeek V4 Pro",
          context_length: 1000000,
        },
        {
          id: "deepseek-flash",
          name: "DeepSeek V4.1 Flash",
          context_length: 1000000,
        },
      ],
    },
    iconColor: "#4D6BFE",
    suggestedDefaults: {
      model: { default: "deepseek-flash", provider: "deepseek" },
    },
  },
  {
    name: "Together AI",
    nameKey: "providerForm.presets.together",
    websiteUrl: "https://together.ai",
    apiKeyUrl: "https://api.together.ai/settings/api-keys",
    settingsConfig: {
      name: "together",
      base_url: "https://api.together.xyz/v1",
      api_key: "",
      api_mode: "chat_completions",
      models: [
        {
          id: "Qwen/Qwen3-Coder-480B-A35B-Instruct",
          name: "Qwen3 Coder 480B",
          context_length: 262144,
        },
        {
          id: "deepseek-ai/DeepSeek-V3.2",
          name: "DeepSeek V3.2",
          context_length: 64000,
        },
        {
          id: "meta-llama/Llama-4-Maverick-17B-128E-Instruct-FP8",
          name: "Llama 4 Maverick",
          context_length: 131072,
        },
      ],
    },
    category: "aggregator",
    icon: "together",
    iconColor: "#0F6FFF",
    suggestedDefaults: {
      model: {
        default: "Qwen/Qwen3-Coder-480B-A35B-Instruct",
        provider: "together",
      },
    },
  },
  {
    name: "Nous Research",
    websiteUrl: "https://nousresearch.com",
    apiKeyUrl: "https://portal.nousresearch.com/",
    settingsConfig: {
      name: "nous",
      base_url: "https://inference-api.nousresearch.com/v1",
      api_key: "",
      api_mode: "chat_completions",
      models: [
        {
          id: "Hermes-4-405B",
          name: "Hermes 4 405B",
          context_length: 131072,
        },
        {
          id: "Hermes-4-70B",
          name: "Hermes 4 70B",
          context_length: 131072,
        },
      ],
    },
    isOfficial: true,
    category: "official",
    icon: "hermes",
    iconColor: "#7C3AED",
    suggestedDefaults: {
      model: { default: "Hermes-4-405B", provider: "nous" },
    },
  },

  // 字段映射：env.ANTHROPIC_BASE_URL → base_url；env.ANTHROPIC_AUTH_TOKEN → api_key；
  // apiFormat "anthropic"(默认) → api_mode "anthropic_messages"；
  // apiFormat "openai_chat" → api_mode "chat_completions"；
  // ANTHROPIC_MODEL / DEFAULT_HAIKU / SONNET / OPUS_MODEL 去重后塞进 models[]。
  {
    ...zhipuGlmVendor,
    settingsConfig: {
      name: "zhipu_glm",
      base_url: "https://open.bigmodel.cn/api/coding/paas/v4",
      api_key: "",
      api_mode: "chat_completions",
      models: [
        { id: "glm-5.3", name: "GLM-5.3" },
        { id: "glm-5.3-flash", name: "GLM-5.3-Flash", context_length: 1048576 },
      ],
    },
    suggestedDefaults: {
      model: { default: "glm-5.3", provider: "zhipu_glm" },
    },
  },
  {
    ...zhipuGlmEnVendor,
    settingsConfig: {
      name: "zhipu_glm_en",
      base_url: "https://api.z.ai/api/coding/paas/v4",
      api_key: "",
      api_mode: "chat_completions",
      models: [
        { id: "glm-5.3", name: "GLM-5.3" },
        { id: "glm-5.3-flash", name: "GLM-5.3-Flash", context_length: 1048576 },
      ],
    },
    suggestedDefaults: {
      model: { default: "glm-5.3", provider: "zhipu_glm_en" },
    },
  },
  {
    // 腾讯云 Token Plan 个人版（1823/130060，2026-08-21 版）：通用 + Hy 两
    // 系列共用同一端点与 API Key，模型合并两系列；Auto 智能路由调用 ID 是
    // tc-code-latest。官方未发 Hermes 专属接入页，按工具无关的 /plan/v3
    // OpenAI Chat 端点收录（与市场线 1300/80643 的 chat_completions 模式
    // 一致）。kimi-k2.5 官方 2026-08-31 下线不收；minimax-m2.5 真 Key
    // 实测可用（2026-08-31）照实收
    ...tencentTokenPlanVendor,
    settingsConfig: {
      name: "tencent_token_plan",
      base_url: "https://api.lkeap.cloud.tencent.com/plan/v3",
      api_key: "",
      api_mode: "chat_completions",
      models: [
        { id: "tc-code-latest", name: "Auto" },
        { id: "deepseek-v4-flash-202605", name: "DeepSeek V4 Flash" },
        { id: "deepseek-v4-pro-202606", name: "DeepSeek V4 Pro" },
        { id: "minimax-m2.7", name: "MiniMax M2.7" },
        { id: "glm-5", name: "GLM-5" },
        { id: "glm-5.1", name: "GLM-5.1" },
        { id: "glm-5.2", name: "GLM-5.2" },
        { id: "hy3", name: "Hy3" },
        { id: "hy3-preview", name: "Hy3 Preview" },
      ],
    },
    suggestedDefaults: {
      model: { default: "tc-code-latest", provider: "tencent_token_plan" },
    },
  },
  {
    // 国际站（新加坡地域）个人版（intl 1300/81315，2026-08-20 版）：Auto
    // 调用 ID 是 auto（≠国内 tc-code-latest），阵容不同（无 GLM-5/5.1/
    // Hy3）。端点用国际站文档钦定的 tencentcloudmaas.com 域；Key 按站独立
    ...tencentTokenPlanIntlVendor,
    settingsConfig: {
      name: "tencent_token_plan_intl",
      base_url: "https://tokenhub-intl.tencentcloudmaas.com/plan/v3",
      api_key: "",
      api_mode: "chat_completions",
      models: [
        { id: "auto", name: "Auto" },
        { id: "glm-5.2", name: "GLM-5.2" },
        { id: "kimi-k2.6", name: "Kimi K2.6" },
        { id: "deepseek-v4-pro-202606", name: "DeepSeek V4 Pro" },
        { id: "deepseek-v4-flash-202605", name: "DeepSeek V4 Flash" },
        { id: "minimax-m3", name: "MiniMax M3" },
      ],
    },
    suggestedDefaults: {
      model: { default: "auto", provider: "tencent_token_plan_intl" },
    },
  },
  {
    // Token Plan 企业版专业套餐（1823/130659，2026-08-25 版，广州地域）：
    // kimi-k2.5 官方 2026-08-31 下线不收；minimax-m2.5 文档已除名但真 Key
    // 实测可用（2026-08-31），照实收录
    ...tencentTokenPlanEnterpriseProVendor,
    settingsConfig: {
      name: "tencent_token_plan_enterprise_pro",
      base_url: "https://tokenhub.tencentmaas.com/plan/v3",
      api_key: "",
      api_mode: "chat_completions",
      models: [
        { id: "auto", name: "Auto" },
        { id: "glm-5.3", name: "GLM-5.3" },
        { id: "glm-5.2", name: "GLM-5.2" },
        { id: "glm-5", name: "GLM-5" },
        { id: "glm-5.1", name: "GLM-5.1" },
        { id: "glm-5-turbo", name: "GLM-5 Turbo" },
        { id: "kimi-k2.7-code", name: "Kimi K2.7 Code" },
        { id: "kimi-k2.7-code-highspeed", name: "Kimi K2.7 Code HighSpeed" },
        { id: "kimi-k2.6", name: "Kimi K2.6" },
        { id: "minimax-m2.7", name: "MiniMax M2.7" },
        { id: "minimax-m3", name: "MiniMax M3" },
        { id: "deepseek-v4-flash", name: "DeepSeek V4 Flash" },
        { id: "deepseek-v4-pro", name: "DeepSeek V4 Pro" },
        { id: "deepseek-v4-flash-0731", name: "DeepSeek V4 Flash 0731 GA" },
        { id: "deepseek-v4-pro-0813", name: "DeepSeek V4 Pro 0813 GA" },
        { id: "deepseek-v4-flash-202605", name: "DeepSeek V4 Flash Official" },
        { id: "deepseek-v4-pro-202606", name: "DeepSeek V4 Pro Official" },
      ],
    },
    suggestedDefaults: {
      model: {
        default: "auto",
        provider: "tencent_token_plan_enterprise_pro",
      },
    },
  },
  {
    // 国际站企业版专业套餐（intl 1300/81489，2026-08-26 版，新加坡地域）：
    // 阵容为广州地域子集（无 GLM-5/5.1/5-Turbo、Kimi-K2.6、MiniMax-M2.7）
    ...tencentTokenPlanEnterpriseProIntlVendor,
    settingsConfig: {
      name: "tencent_token_plan_enterprise_pro_intl",
      base_url: "https://tokenhub-intl.tencentcloudmaas.com/plan/v3",
      api_key: "",
      api_mode: "chat_completions",
      models: [
        { id: "auto", name: "Auto" },
        { id: "glm-5.3", name: "GLM-5.3" },
        { id: "glm-5.2", name: "GLM-5.2" },
        { id: "minimax-m3", name: "MiniMax M3" },
        { id: "kimi-k2.7-code", name: "Kimi K2.7 Code" },
        { id: "kimi-k2.7-code-highspeed", name: "Kimi K2.7 Code HighSpeed" },
        { id: "deepseek-v4-flash", name: "DeepSeek V4 Flash" },
        { id: "deepseek-v4-pro", name: "DeepSeek V4 Pro" },
        { id: "deepseek-v4-flash-0731", name: "DeepSeek V4 Flash 0731 GA" },
        { id: "deepseek-v4-pro-0813", name: "DeepSeek V4 Pro 0813 GA" },
        { id: "deepseek-v4-flash-202605", name: "DeepSeek V4 Flash Official" },
        { id: "deepseek-v4-pro-202606", name: "DeepSeek V4 Pro Official" },
      ],
    },
    suggestedDefaults: {
      model: {
        default: "auto",
        provider: "tencent_token_plan_enterprise_pro_intl",
      },
    },
  },
  {
    // Token Plan 企业版轻享套餐（1823/131173，2026-08-28 版）：仅 Auto 模型
    ...tencentTokenPlanEnterpriseLiteVendor,
    settingsConfig: {
      name: "tencent_token_plan_enterprise_lite",
      base_url: "https://tokenhub.tencentmaas.com/plan/v3",
      api_key: "",
      api_mode: "chat_completions",
      models: [{ id: "auto", name: "Auto" }],
    },
    suggestedDefaults: {
      model: {
        default: "auto",
        provider: "tencent_token_plan_enterprise_lite",
      },
    },
  },
  {
    // 国际站企业版轻享套餐（intl 1300/81490）：新加坡地域（资源调度范围
    // Global），仅 Auto 模型
    ...tencentTokenPlanEnterpriseLiteIntlVendor,
    settingsConfig: {
      name: "tencent_token_plan_enterprise_lite_intl",
      base_url: "https://tokenhub-intl.tencentcloudmaas.com/plan/v3",
      api_key: "",
      api_mode: "chat_completions",
      models: [{ id: "auto", name: "Auto" }],
    },
    suggestedDefaults: {
      model: {
        default: "auto",
        provider: "tencent_token_plan_enterprise_lite_intl",
      },
    },
  },
  {
    // 千帆 Token Plan 个人版（2026-07-13 起替代 Coding Plan 发售）：官方
    // Hermes 接入页确认 /v2/tokenplan/personal、默认 deepseek-v4-pro（其
    // api_mode 写 "openai_messages"，本仓 OpenAI Chat 端点惯例统一映射为
    // chat_completions）；阵容=Token Plan 主文档 2026-08-14 版六模型
    ...withoutVendorFields(baiduQianfanTokenPlanVendor, "family", "planKey"),
    settingsConfig: {
      name: "qianfan_tokenplan",
      base_url: "https://qianfan.baidubce.com/v2/tokenplan/personal",
      api_key: "",
      api_mode: "chat_completions",
      models: [
        { id: "deepseek-v4-pro", name: "DeepSeek V4 Pro" },
        { id: "deepseek-v4-flash", name: "DeepSeek V4 Flash" },
        { id: "deepseek-v4-flash-0731", name: "DeepSeek V4 Flash 0731" },
        { id: "glm-5.2", name: "GLM-5.2" },
        { id: "glm-5.1", name: "GLM-5.1" },
        { id: "kimi-k2.6", name: "Kimi K2.6" },
      ],
    },
    suggestedDefaults: {
      model: { default: "deepseek-v4-pro", provider: "qianfan_tokenplan" },
    },
  },
  {
    ...qianwenVendor,
    settingsConfig: {
      name: "qianwenai",
      base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1",
      api_key: "",
      api_mode: "chat_completions",
      models: [
        { id: "qwen3.8-max", name: "Qwen3.8 Max", context_length: 983616 },
        { id: "qwen3.8-flash", name: "Qwen3.8 Flash", context_length: 983616 },
      ],
    },
    suggestedDefaults: {
      model: { default: "qwen3.8-max", provider: "qianwenai" },
    },
  },
  {
    ...qianwenCodingPlanVendor,
    settingsConfig: {
      name: "qianwenai_coding_plan",
      base_url: "https://coding.dashscope.aliyuncs.com/apps/anthropic",
      api_key: "",
      api_mode: "anthropic_messages",
      models: [
        { id: "qwen3-coder-plus", name: "Qwen3 Coder Plus" },
        { id: "qwen3-max", name: "Qwen3 Max" },
      ],
    },
    suggestedDefaults: {
      model: {
        default: "qwen3-coder-plus",
        provider: "qianwenai_coding_plan",
      },
    },
  },
  {
    ...qianwenTokenPlanVendor,
    settingsConfig: {
      name: "qianwenai_token_plan",
      base_url:
        "https://token-plan.cn-beijing.maas.aliyuncs.com/apps/anthropic",
      api_key: "",
      api_mode: "anthropic_messages",
      models: [
        { id: "qwen3.8-max", name: "Qwen3.8 Max", context_length: 983616 },
        { id: "qwen3.8-flash", name: "Qwen3.8 Flash", context_length: 983616 },
      ],
    },
    suggestedDefaults: {
      model: { default: "qwen3.8-max", provider: "qianwenai_token_plan" },
    },
  },
  // ===== QwenCloud（DashScope 国际站）=====
  // 与上面国内条目是两套独立站点：域名、控制台、密钥互不通用。
  // QwenCloud 与 Token Plan 都用 anthropic_messages，地址不带 /v1（与官方
  // hermes 文档一致，这点和 OpenCode / OpenClaw 不同，勿互相照搬）。
  {
    ...qwenCloudVendor,
    settingsConfig: {
      name: "qwencloud",
      base_url: "https://dashscope-intl.aliyuncs.com/apps/anthropic",
      api_key: "",
      api_mode: "anthropic_messages",
      models: [
        { id: "qwen3.8-max", name: "Qwen3.8 Max", context_length: 983616 },
        { id: "qwen3.8-flash", name: "Qwen3.8 Flash", context_length: 983616 },
        { id: "qwen3.7-max", name: "Qwen3.7 Max", context_length: 1000000 },
      ],
    },
    suggestedDefaults: {
      model: { default: "qwen3.8-max", provider: "qwencloud" },
    },
  },
  {
    ...qwenCloudForCodingVendor,
    settingsConfig: {
      name: "qwencloud_coding",
      base_url: "https://coding-intl.dashscope.aliyuncs.com/apps/anthropic",
      api_key: "",
      api_mode: "anthropic_messages",
      models: [
        { id: "qwen3.7-plus", name: "Qwen3.7 Plus", context_length: 1000000 },
        { id: "qwen3.6-plus", name: "Qwen3.6 Plus", context_length: 1000000 },
        {
          id: "qwen3-coder-plus",
          name: "Qwen3 Coder Plus",
          context_length: 131072,
        },
      ],
    },
    suggestedDefaults: {
      model: { default: "qwen3.7-plus", provider: "qwencloud_coding" },
    },
  },
  {
    ...qwenCloudTokenPlanVendor,
    settingsConfig: {
      name: "qwencloud_token_plan",
      base_url:
        "https://token-plan.ap-southeast-1.maas.aliyuncs.com/apps/anthropic",
      api_key: "",
      api_mode: "anthropic_messages",
      models: [
        { id: "qwen3.8-max", name: "Qwen3.8 Max", context_length: 983616 },
        { id: "qwen3.8-flash", name: "Qwen3.8 Flash", context_length: 983616 },
        { id: "qwen3.7-max", name: "Qwen3.7 Max", context_length: 1000000 },
        { id: "qwen3.7-plus", name: "Qwen3.7 Plus", context_length: 1000000 },
        { id: "qwen3.6-plus", name: "Qwen3.6 Plus", context_length: 1000000 },
        { id: "qwen3.6-flash", name: "Qwen3.6 Flash", context_length: 1000000 },
      ],
    },
    suggestedDefaults: {
      model: { default: "qwen3.8-max", provider: "qwencloud_token_plan" },
    },
  },
  {
    name: "StepFun",
    websiteUrl: "https://platform.stepfun.ai",
    apiKeyUrl: "https://platform.stepfun.ai/interface-key",
    settingsConfig: {
      name: "stepfun",
      base_url: "https://api.stepfun.ai/v1",
      api_key: "",
      api_mode: "chat_completions",
      models: [
        { id: "step-3.5-flash", name: "Step 3.5 Flash" },
        {
          id: "step-3.7-flash",
          name: "Step 3.7 Flash",
          context_length: 256000,
        },
        {
          id: "step-5-preview",
          name: "Step 5 Preview",
          context_length: 1000000,
        },
      ],
    },
    category: "cn_official",
    icon: "stepfun",
    iconColor: "#005AFF",
    suggestedDefaults: {
      model: { default: "step-3.5-flash", provider: "stepfun" },
    },
  },
  {
    ...withoutVendorFields(modelScopeVendor, "apiKeyUrl"),
    settingsConfig: {
      name: "modelscope",
      base_url: "https://api-inference.modelscope.cn/v1",
      api_key: "",
      api_mode: "chat_completions",
      models: [{ id: "ZhipuAI/GLM-5.2", name: "ZhipuAI / GLM-5.2" }],
    },
    suggestedDefaults: {
      model: { default: "ZhipuAI/GLM-5.2", provider: "modelscope" },
    },
  },
  {
    ...katCoderVendor,
    settingsConfig: {
      name: "kat_coder",
      base_url:
        "https://vanchin.streamlake.ai/api/gateway/v1/endpoints/${ENDPOINT_ID}/claude-code-proxy",
      api_key: "",
      api_mode: "anthropic_messages",
      models: [
        { id: "KAT-Coder-Pro V1", name: "KAT-Coder Pro V1" },
        { id: "KAT-Coder-Air V1", name: "KAT-Coder Air V1" },
      ],
    },
    templateValues: {
      ENDPOINT_ID: {
        label: "Vanchin Endpoint ID",
        placeholder: "ep-xxx-xxx",
        defaultValue: "",
        editorValue: "",
      },
    },
    suggestedDefaults: {
      model: { default: "KAT-Coder-Pro V1", provider: "kat_coder" },
    },
  },
  {
    ...longcatVendor,
    settingsConfig: {
      name: "longcat",
      base_url: "https://api.longcat.chat/openai/v1",
      api_key: "",
      api_mode: "chat_completions",
      models: [{ id: "LongCat-2.0", name: "LongCat 2.0" }],
    },
    suggestedDefaults: {
      model: { default: "LongCat-2.0", provider: "longcat" },
    },
  },
  {
    ...miniMaxVendor,
    settingsConfig: {
      name: "minimax",
      base_url: "https://api.minimax.cn/v1",
      api_key: "",
      api_mode: "chat_completions",
      models: [{ id: "MiniMax-M3", name: "MiniMax M3" }],
    },
    suggestedDefaults: {
      model: { default: "MiniMax-M3", provider: "minimax" },
    },
  },
  {
    ...miniMaxEnVendor,
    settingsConfig: {
      name: "minimax_en",
      base_url: "https://api.minimax.io/v1",
      api_key: "",
      api_mode: "chat_completions",
      models: [{ id: "MiniMax-M3", name: "MiniMax M3" }],
    },
    suggestedDefaults: {
      model: { default: "MiniMax-M3", provider: "minimax_en" },
    },
  },
  {
    ...baiLingVendor,
    settingsConfig: {
      name: "bailing",
      base_url: "https://api.ant-ling.com/anthropic",
      api_key: "",
      api_mode: "anthropic_messages",
      models: [{ id: "Ling-2.6-1T", name: "Ling 2.6 1T" }],
    },
    suggestedDefaults: {
      model: { default: "Ling-2.6-1T", provider: "bailing" },
    },
  },
  {
    ...aiHubMixVendor,
    settingsConfig: {
      name: "aihubmix",
      base_url: "https://aihubmix.com/v1",
      api_key: "",
      api_mode: "chat_completions",
      models: [
        { id: "gpt-5.6-sol", name: "GPT-5.6 Sol" },
        { id: "gpt-6-astra", name: "GPT-6 Astra", context_length: 1050000 },
      ],
    },
    suggestedDefaults: {
      model: { default: "gpt-5.6-sol", provider: "aihubmix" },
    },
  },
  {
    ...cherryInVendor,
    settingsConfig: {
      name: "cherryin",
      base_url: "https://open.cherryin.net",
      api_key: "",
      api_mode: "anthropic_messages",
      models: [
        { id: "anthropic/claude-opus-5", name: "Claude Opus 5" },
        { id: "anthropic/claude-sonnet-5", name: "Claude Sonnet 5" },
        {
          id: "anthropic/claude-fable-5.1",
          name: "Claude Fable 5.1",
          context_length: 1000000,
        },
      ],
    },
    suggestedDefaults: {
      model: { default: "anthropic/claude-opus-5", provider: "cherryin" },
    },
  },
  {
    ...eFlowCodeVendor,
    settingsConfig: {
      name: "eflowcode",
      base_url: "https://e-flowcode.cc",
      api_key: "",
      api_mode: "anthropic_messages",
      models: [
        { id: "claude-opus-5", name: "Claude Opus 5" },
        { id: "claude-sonnet-5", name: "Claude Sonnet 5" },
        { id: "claude-haiku-4-5-20251001", name: "Claude Haiku 4.5" },
        {
          id: "claude-opus-5-5",
          name: "Claude Opus 5.5",
          context_length: 1000000,
        },
        {
          id: "claude-fable-5-1",
          name: "Claude Fable 5.1",
          context_length: 1000000,
        },
      ],
    },
    suggestedDefaults: {
      model: { default: "claude-opus-5", provider: "eflowcode" },
    },
  },
  {
    ...theRouterVendor,
    settingsConfig: {
      name: "therouter",
      base_url: "https://api.therouter.ai/v1",
      api_key: "",
      api_mode: "chat_completions",
      models: [
        { id: "openai/gpt-5.6-sol", name: "GPT-5.6 Sol" },
        { id: "openai/gpt-5.4-mini", name: "GPT-5.4 mini" },
        { id: "openai/gpt-5.4-nano", name: "GPT-5.4 nano" },
      ],
    },
    suggestedDefaults: {
      model: {
        default: "openai/gpt-5.6-sol",
        provider: "therouter",
      },
    },
  },
  {
    ...novitaAiVendor,
    settingsConfig: {
      name: "novita",
      base_url: "https://api.novita.ai/v3/openai",
      api_key: "",
      api_mode: "chat_completions",
      models: [
        { id: "zai-org/glm-5.1", name: "Zai-Org / GLM-5.1" },
        { id: "zai-org/glm-5.3", name: "GLM-5.3", context_length: 1048576 },
        {
          id: "zai-org/glm-5.3-flash",
          name: "GLM-5.3-Flash",
          context_length: 1048576,
        },
        { id: "moonshotai/kimi-k3", name: "Kimi K3", context_length: 1048576 },
      ],
    },
    suggestedDefaults: {
      model: { default: "zai-org/glm-5.1", provider: "novita" },
    },
  },
  {
    ...nvidiaVendor,
    settingsConfig: {
      name: "nvidia",
      base_url: "https://integrate.api.nvidia.com",
      api_key: "",
      api_mode: "chat_completions",
      models: [
        {
          id: "moonshotai/kimi-k3",
          name: "Moonshot Kimi K3",
          context_length: 1048576,
        },
        { id: "z-ai/glm-5.3", name: "GLM-5.3", context_length: 1048576 },
        {
          id: "z-ai/glm-5.3-flash",
          name: "GLM-5.3-Flash",
          context_length: 1048576,
        },
      ],
    },
    suggestedDefaults: {
      model: { default: "moonshotai/kimi-k3", provider: "nvidia" },
    },
  },
  {
    ...pipellmVendor,
    settingsConfig: {
      name: "pipellm",
      base_url: "https://cc-api.pipellm.ai",
      api_key: "",
      api_mode: "anthropic_messages",
      models: [
        { id: "claude-opus-5", name: "Claude Opus 5" },
        { id: "claude-sonnet-5", name: "Claude Sonnet 5" },
        {
          id: "claude-haiku-4-5-20251001",
          name: "Claude Haiku 4.5",
        },
      ],
    },
    suggestedDefaults: {
      model: { default: "claude-opus-5", provider: "pipellm" },
    },
  },
  {
    ...xiaomiMimoVendor,
    settingsConfig: {
      name: "xiaomi_mimo",
      base_url: "https://api.xiaomimimo.com/v1",
      api_key: "",
      api_mode: "chat_completions",
      models: [
        { id: "mimo-v2.6-pro", name: "MiMo V2.6 Pro", context_length: 1048576 },
        {
          id: "mimo-v2.6-flash",
          name: "MiMo V2.6 Flash",
          context_length: 1048576,
        },
        {
          id: "mimo-v2.6-pro-ultraspeed",
          name: "MiMo V2.6 Pro UltraSpeed",
          context_length: 1048576,
        },
        { id: "mimo-v2.5-pro", name: "MiMo v2.5 Pro" },
      ],
    },
    suggestedDefaults: {
      model: { default: "mimo-v2.6-pro", provider: "xiaomi_mimo" },
    },
  },
  {
    ...xiaomiMimoTokenPlanChinaVendor,
    settingsConfig: {
      name: "xiaomi_mimo_token_plan",
      base_url: "https://token-plan-cn.xiaomimimo.com/v1",
      api_key: "",
      api_mode: "chat_completions",
      models: [
        { id: "mimo-v2.6-pro", name: "MiMo V2.6 Pro", context_length: 1048576 },
        {
          id: "mimo-v2.6-flash",
          name: "MiMo V2.6 Flash",
          context_length: 1048576,
        },
        { id: "mimo-v2.5-pro", name: "MiMo v2.5 Pro" },
        { id: "mimo-v2.5", name: "MiMo v2.5" },
      ],
    },
    suggestedDefaults: {
      model: { default: "mimo-v2.6-pro", provider: "xiaomi_mimo_token_plan" },
    },
  },
  {
    ...jieKouAiVendor,
    settingsConfig: {
      name: "jiekou",
      base_url: "https://api.jiekou.ai/openai/v1",
      api_key: "",
      api_mode: "chat_completions",
      models: [
        {
          id: "claude-fable-5",
          name: "Claude Fable 5",
          context_length: 1000000,
        },
        {
          id: "claude-opus-5-5",
          name: "Claude Opus 5.5",
          context_length: 1000000,
        },
        {
          id: "claude-fable-5-1",
          name: "Claude Fable 5.1",
          context_length: 1000000,
        },
      ],
    },
    suggestedDefaults: {
      model: { default: "claude-fable-5", provider: "jiekou" },
    },
  },
  {
    ...aiCodeWithVendor,
    settingsConfig: {
      name: "aicodewith",
      base_url: "https://api.aicodewith.ai/v1",
      api_key: "",
      api_mode: "codex_responses",
      models: [
        {
          id: "gpt-5.6-sol",
          name: "GPT-5.6 Sol",
        },
        { id: "gpt-6-sol", name: "GPT-6 Sol", context_length: 1050000 },
        { id: "gpt-6-astra", name: "GPT-6 Astra", context_length: 1050000 },
      ],
    },
    suggestedDefaults: {
      model: { default: "gpt-5.6-sol", provider: "aicodewith" },
    },
  },
];

export const hermesProviderPresets: HermesProviderPreset[] =
  /* @__PURE__ */ buildHermesProviderPresets();
