import type { ApiProtocol } from "../providerApi";

export const BATCH_SETUP_TARGET_IDS = [
  "workbuddy",
  "codex",
  "claude",
  "opencode",
  "omp",
  "grokbuild",
] as const;
export type BatchSetupTargetId = (typeof BATCH_SETUP_TARGET_IDS)[number];

export interface BatchSetupTargetSpec {
  target: BatchSetupTargetId;
  providerId: string;
  providerName: string;
  baseUrl: string;
  modelId: string;
  extraModelIds?: string[];
  protocol?: ApiProtocol;
}

export interface CustomGatewayTemplate {
  id: string;
  name: string;
  summary: string;
  baseUrl: string;
  anthropicBaseUrl?: string;
  defaultModelId: string;
  codexProtocol: ApiProtocol;
  apiKeyUrl?: string;
  updatedAt: number;
}

export interface SaveCustomGatewayTemplateRequest {
  id?: string;
  name: string;
  summary?: string;
  baseUrl: string;
  anthropicBaseUrl?: string;
  defaultModelId: string;
  codexProtocol?: ApiProtocol;
  apiKeyUrl?: string;
}

export interface DesktopPresetTargetMapping {
  baseUrl: string;
  modelId: string;
  extraModelIds?: readonly string[];
  protocol: ApiProtocol;
}

export interface DesktopPresetTemplate {
  id: string;
  name: string;
  summary: string;
  apiKeyUrl: string;
  optionalDefaultApiKey?: string;
  targets: Partial<Record<BatchSetupTargetId, DesktopPresetTargetMapping>>;
}

export const BATCH_CONFIGURABLE_TARGETS: readonly {
  id: BatchSetupTargetId;
  label: string;
  defaultChecked: boolean;
  modelSelection: "primary" | "list";
  defaultProtocol: ApiProtocol;
}[] = [
  {
    id: "workbuddy",
    label: "WorkBuddy",
    defaultChecked: true,
    modelSelection: "list",
    defaultProtocol: "chat",
  },
  {
    id: "codex",
    label: "Codex",
    defaultChecked: true,
    modelSelection: "primary",
    defaultProtocol: "responses",
  },
  {
    id: "claude",
    label: "Claude Code",
    defaultChecked: true,
    modelSelection: "primary",
    defaultProtocol: "anthropic",
  },
  {
    id: "opencode",
    label: "OpenCode",
    defaultChecked: true,
    modelSelection: "list",
    defaultProtocol: "chat",
  },
  {
    id: "omp",
    label: "Oh My Pi (omp)",
    defaultChecked: true,
    modelSelection: "list",
    defaultProtocol: "chat",
  },
  {
    id: "grokbuild",
    label: "Grok Build",
    defaultChecked: false,
    modelSelection: "primary",
    defaultProtocol: "responses",
  },
];

export const DESKTOP_PRESET_TEMPLATES: readonly DesktopPresetTemplate[] = [
  {
    id: "deepseek",
    name: "DeepSeek",
    summary: "原生支持 Anthropic 与 OpenAI 协议，兼顾主力编码与快速推理",
    apiKeyUrl: "https://platform.deepseek.com/api_keys",
    targets: {
      workbuddy: {
        baseUrl: "https://api.deepseek.com/v1",
        modelId: "deepseek-v4-pro",
        extraModelIds: ["deepseek-flash"],
        protocol: "chat",
      },
      codex: {
        baseUrl: "https://api.deepseek.com",
        modelId: "deepseek-flash",
        protocol: "responses",
      },
      claude: {
        baseUrl: "https://api.deepseek.com/anthropic",
        modelId: "deepseek-v4-pro",
        protocol: "anthropic",
      },
      opencode: {
        baseUrl: "https://api.deepseek.com/v1",
        modelId: "deepseek-v4-pro",
        extraModelIds: ["deepseek-flash"],
        protocol: "chat",
      },
      omp: {
        baseUrl: "https://api.deepseek.com/v1",
        modelId: "deepseek-v4-pro",
        extraModelIds: ["deepseek-flash"],
        protocol: "chat",
      },
      grokbuild: {
        baseUrl: "https://api.deepseek.com",
        modelId: "deepseek-flash",
        protocol: "responses",
      },
    },
  },
  {
    id: "openai",
    name: "OpenAI",
    summary: "OpenAI 官方 Responses / Chat 接口，支持 GPT 系列主力模型",
    apiKeyUrl: "https://platform.openai.com/api-keys",
    targets: {
      workbuddy: {
        baseUrl: "https://api.openai.com/v1",
        modelId: "gpt-5.4",
        extraModelIds: ["gpt-5.4-mini"],
        protocol: "chat",
      },
      codex: {
        baseUrl: "https://api.openai.com/v1",
        modelId: "gpt-5.4",
        protocol: "responses",
      },
      opencode: {
        baseUrl: "https://api.openai.com/v1",
        modelId: "gpt-5.4",
        extraModelIds: ["gpt-5.4-mini"],
        protocol: "chat",
      },
      omp: {
        baseUrl: "https://api.openai.com/v1",
        modelId: "gpt-5.4",
        extraModelIds: ["gpt-5.4-mini"],
        protocol: "chat",
      },
      grokbuild: {
        baseUrl: "https://api.openai.com/v1",
        modelId: "gpt-5.4",
        protocol: "responses",
      },
    },
  },
  {
    id: "anthropic",
    name: "Anthropic (Claude)",
    summary: "Anthropic 官方 Messages 接口，直连 Claude 旗舰编码模型",
    apiKeyUrl: "https://console.anthropic.com/settings/keys",
    targets: {
      claude: {
        baseUrl: "https://api.anthropic.com",
        modelId: "claude-sonnet-4-6",
        protocol: "anthropic",
      },
    },
  },
  {
    id: "gemini",
    name: "Google Gemini",
    summary: "Google AI Studio OpenAI 兼容接口，直连 Gemini 2.5 系列模型",
    apiKeyUrl: "https://aistudio.google.com/apikey",
    targets: {
      workbuddy: {
        baseUrl: "https://generativelanguage.googleapis.com/v1beta/openai",
        modelId: "gemini-2.5-pro",
        extraModelIds: ["gemini-2.5-flash"],
        protocol: "chat",
      },
      codex: {
        baseUrl: "https://generativelanguage.googleapis.com/v1beta/openai",
        modelId: "gemini-2.5-pro",
        protocol: "chat",
      },
      opencode: {
        baseUrl: "https://generativelanguage.googleapis.com/v1beta/openai",
        modelId: "gemini-2.5-pro",
        extraModelIds: ["gemini-2.5-flash"],
        protocol: "chat",
      },
      omp: {
        baseUrl: "https://generativelanguage.googleapis.com/v1beta/openai",
        modelId: "gemini-2.5-pro",
        extraModelIds: ["gemini-2.5-flash"],
        protocol: "chat",
      },
    },
  },
  {
    id: "xai",
    name: "xAI (Grok)",
    summary: "xAI 官方 API，原生支持 Responses 与 OpenAI 兼容协议",
    apiKeyUrl: "https://console.x.ai/",
    targets: {
      workbuddy: {
        baseUrl: "https://api.x.ai/v1",
        modelId: "grok-4",
        extraModelIds: ["grok-3-mini"],
        protocol: "chat",
      },
      codex: {
        baseUrl: "https://api.x.ai/v1",
        modelId: "grok-4",
        protocol: "responses",
      },
      opencode: {
        baseUrl: "https://api.x.ai/v1",
        modelId: "grok-4",
        extraModelIds: ["grok-3-mini"],
        protocol: "chat",
      },
      omp: {
        baseUrl: "https://api.x.ai/v1",
        modelId: "grok-4",
        extraModelIds: ["grok-3-mini"],
        protocol: "chat",
      },
      grokbuild: {
        baseUrl: "https://api.x.ai/v1",
        modelId: "grok-4",
        protocol: "responses",
      },
    },
  },
  {
    id: "ollama",
    name: "Ollama (本地模型)",
    summary: "本机 127.0.0.1:11434 离线推理，默认无需外部 API Key",
    apiKeyUrl: "https://ollama.com/download",
    optionalDefaultApiKey: "ollama",
    targets: {
      workbuddy: {
        baseUrl: "http://127.0.0.1:11434/v1",
        modelId: "qwen2.5-coder:14b",
        protocol: "chat",
      },
      codex: {
        baseUrl: "http://127.0.0.1:11434/v1",
        modelId: "qwen2.5-coder:14b",
        protocol: "chat",
      },
      claude: {
        baseUrl: "http://127.0.0.1:11434",
        modelId: "qwen2.5-coder:14b",
        protocol: "anthropic",
      },
      opencode: {
        baseUrl: "http://127.0.0.1:11434/v1",
        modelId: "qwen2.5-coder:14b",
        protocol: "chat",
      },
      omp: {
        baseUrl: "http://127.0.0.1:11434/v1",
        modelId: "qwen2.5-coder:14b",
        protocol: "chat",
      },
    },
  },
  {
    id: "kimi",
    name: "Kimi (月之暗面)",
    summary: "Kimi K2.7 Code 编码模型，全平台兼容直连",
    apiKeyUrl: "https://platform.kimi.com/console/api-keys",
    targets: {
      workbuddy: {
        baseUrl: "https://api.moonshot.cn/v1",
        modelId: "kimi-k2.7-code",
        protocol: "chat",
      },
      codex: {
        baseUrl: "https://api.moonshot.cn/v1",
        modelId: "kimi-k2.7-code",
        protocol: "responses",
      },
      claude: {
        baseUrl: "https://api.moonshot.cn/anthropic",
        modelId: "kimi-k2.7-code",
        protocol: "anthropic",
      },
      opencode: {
        baseUrl: "https://api.moonshot.cn/v1",
        modelId: "kimi-k2.7-code",
        protocol: "chat",
      },
      omp: {
        baseUrl: "https://api.moonshot.cn/v1",
        modelId: "kimi-k2.7-code",
        protocol: "chat",
      },
      grokbuild: {
        baseUrl: "https://api.moonshot.cn/v1",
        modelId: "kimi-k2.7-code",
        protocol: "responses",
      },
    },
  },
  {
    id: "zhipu",
    name: "智谱 GLM (BigModel)",
    summary: "自动按客户端协议匹配 /api/anthropic、/api/v1 与 /api/paas/v4",
    apiKeyUrl: "https://www.bigmodel.cn/claude-code",
    targets: {
      workbuddy: {
        baseUrl: "https://open.bigmodel.cn/api/paas/v4",
        modelId: "glm-5.3",
        extraModelIds: ["glm-5.3-flash"],
        protocol: "chat",
      },
      codex: {
        baseUrl: "https://open.bigmodel.cn/api/v1",
        modelId: "glm-5.3",
        protocol: "responses",
      },
      claude: {
        baseUrl: "https://open.bigmodel.cn/api/anthropic",
        modelId: "glm-5.3",
        protocol: "anthropic",
      },
      opencode: {
        baseUrl: "https://open.bigmodel.cn/api/coding/paas/v4",
        modelId: "glm-5.3",
        extraModelIds: ["glm-5.3-flash"],
        protocol: "chat",
      },
      omp: {
        baseUrl: "https://open.bigmodel.cn/api/paas/v4",
        modelId: "glm-5.3",
        extraModelIds: ["glm-5.3-flash"],
        protocol: "chat",
      },
      grokbuild: {
        baseUrl: "https://open.bigmodel.cn/api/v1",
        modelId: "glm-5.3",
        protocol: "responses",
      },
    },
  },
  {
    id: "dashscope",
    name: "阿里云百炼 (通义千问)",
    summary: "Qwen 3.8 系列旗舰与极速模型，支持办公与研发全场景",
    apiKeyUrl: "https://bailian.console.aliyun.com/",
    targets: {
      workbuddy: {
        baseUrl: "https://dashscope.aliyuncs.com/compatible-mode/v1",
        modelId: "qwen3.8-max",
        extraModelIds: ["qwen3.8-flash"],
        protocol: "chat",
      },
      codex: {
        baseUrl: "https://dashscope.aliyuncs.com/compatible-mode/v1",
        modelId: "qwen3.8-max",
        protocol: "chat",
      },
      claude: {
        baseUrl: "https://dashscope.aliyuncs.com/apps/anthropic",
        modelId: "qwen3.8-max",
        protocol: "anthropic",
      },
      opencode: {
        baseUrl: "https://dashscope.aliyuncs.com/compatible-mode/v1",
        modelId: "qwen3.8-max",
        extraModelIds: ["qwen3.8-flash"],
        protocol: "chat",
      },
      omp: {
        baseUrl: "https://dashscope.aliyuncs.com/compatible-mode/v1",
        modelId: "qwen3.8-max",
        extraModelIds: ["qwen3.8-flash"],
        protocol: "chat",
      },
    },
  },
  {
    id: "volcengine",
    name: "火山方舟 (豆包)",
    summary: "Doubao Seed Pro 模型，原生支持 /api/v3 Responses 与兼容接口",
    apiKeyUrl:
      "https://console.volcengine.com/ark/region:ark+cn-beijing/apiKey",
    targets: {
      workbuddy: {
        baseUrl: "https://ark.cn-beijing.volces.com/api/v3",
        modelId: "doubao-seed-2-1-pro-260628",
        protocol: "chat",
      },
      codex: {
        baseUrl: "https://ark.cn-beijing.volces.com/api/v3",
        modelId: "doubao-seed-2-1-pro-260628",
        protocol: "responses",
      },
      claude: {
        baseUrl: "https://ark.cn-beijing.volces.com/api/compatible",
        modelId: "doubao-seed-2-1-pro-260628",
        protocol: "anthropic",
      },
      opencode: {
        baseUrl: "https://ark.cn-beijing.volces.com/api/v3",
        modelId: "doubao-seed-2-1-pro-260628",
        protocol: "chat",
      },
      omp: {
        baseUrl: "https://ark.cn-beijing.volces.com/api/v3",
        modelId: "doubao-seed-2-1-pro-260628",
        protocol: "chat",
      },
      grokbuild: {
        baseUrl: "https://ark.cn-beijing.volces.com/api/v3",
        modelId: "doubao-seed-2-1-pro-260628",
        protocol: "responses",
      },
    },
  },
  {
    id: "minimax",
    name: "MiniMax",
    summary: "MiniMax-M3 超长上下文模型，支持原生 Responses 与 Anthropic 接口",
    apiKeyUrl: "https://platform.minimax.cn/subscribe/token-plan",
    targets: {
      workbuddy: {
        baseUrl: "https://api.minimax.cn/v1",
        modelId: "MiniMax-M3",
        protocol: "chat",
      },
      codex: {
        baseUrl: "https://api.minimax.cn/v1",
        modelId: "MiniMax-M3",
        protocol: "responses",
      },
      claude: {
        baseUrl: "https://api.minimax.cn/anthropic",
        modelId: "MiniMax-M3[1M]",
        protocol: "anthropic",
      },
      opencode: {
        baseUrl: "https://api.minimax.cn/v1",
        modelId: "MiniMax-M3",
        protocol: "chat",
      },
      omp: {
        baseUrl: "https://api.minimax.cn/v1",
        modelId: "MiniMax-M3",
        protocol: "chat",
      },
      grokbuild: {
        baseUrl: "https://api.minimax.cn/v1",
        modelId: "MiniMax-M3",
        protocol: "responses",
      },
    },
  },
  {
    id: "siliconflow",
    name: "硅基流动 (SiliconFlow)",
    summary: "聚合主流开源旗舰模型，一个 Key 调用多厂商推理能力",
    apiKeyUrl: "https://cloud.siliconflow.cn/",
    targets: {
      workbuddy: {
        baseUrl: "https://api.siliconflow.cn/v1",
        modelId: "deepseek-ai/DeepSeek-V4-Flash",
        protocol: "chat",
      },
      codex: {
        baseUrl: "https://api.siliconflow.cn/v1",
        modelId: "deepseek-ai/DeepSeek-V4-Flash",
        protocol: "chat",
      },
      claude: {
        baseUrl: "https://api.siliconflow.cn",
        modelId: "Pro/MiniMaxAI/MiniMax-M2.5",
        protocol: "anthropic",
      },
      opencode: {
        baseUrl: "https://api.siliconflow.cn/v1",
        modelId: "deepseek-ai/DeepSeek-V4-Flash",
        protocol: "chat",
      },
      omp: {
        baseUrl: "https://api.siliconflow.cn/v1",
        modelId: "deepseek-ai/DeepSeek-V4-Flash",
        protocol: "chat",
      },
    },
  },
  {
    id: "openrouter",
    name: "OpenRouter",
    summary: "全球主流大模型统一聚合路由，支持 Claude / GPT / Gemini 等",
    apiKeyUrl: "https://openrouter.ai/keys",
    targets: {
      workbuddy: {
        baseUrl: "https://openrouter.ai/api/v1",
        modelId: "anthropic/claude-sonnet-5",
        extraModelIds: ["gpt-5.6-sol"],
        protocol: "chat",
      },
      codex: {
        baseUrl: "https://openrouter.ai/api/v1",
        modelId: "gpt-5.6-sol",
        protocol: "responses",
      },
      claude: {
        baseUrl: "https://openrouter.ai/api",
        modelId: "anthropic/claude-sonnet-5",
        protocol: "anthropic",
      },
      opencode: {
        baseUrl: "https://openrouter.ai/api/v1",
        modelId: "anthropic/claude-sonnet-5",
        extraModelIds: ["gpt-5.6-sol"],
        protocol: "chat",
      },
      omp: {
        baseUrl: "https://openrouter.ai/api/v1",
        modelId: "anthropic/claude-sonnet-5",
        extraModelIds: ["gpt-5.6-sol"],
        protocol: "chat",
      },
      grokbuild: {
        baseUrl: "https://openrouter.ai/api/v1",
        modelId: "gpt-5.6-sol",
        protocol: "responses",
      },
    },
  },
];

export function customGatewayToDesktopPreset(
  template: CustomGatewayTemplate,
): DesktopPresetTemplate {
  const codexProtocol: ApiProtocol =
    template.codexProtocol === "chat" ? "chat" : "responses";
  return {
    id: template.id,
    name: template.name,
    summary: template.summary || template.baseUrl,
    apiKeyUrl: template.apiKeyUrl ?? "",
    targets: {
      workbuddy: {
        baseUrl: template.baseUrl,
        modelId: template.defaultModelId,
        protocol: "chat",
      },
      codex: {
        baseUrl: template.baseUrl,
        modelId: template.defaultModelId,
        protocol: codexProtocol,
      },
      claude: {
        baseUrl: template.anthropicBaseUrl || template.baseUrl,
        modelId: template.defaultModelId,
        protocol: "anthropic",
      },
      opencode: {
        baseUrl: template.baseUrl,
        modelId: template.defaultModelId,
        protocol: "chat",
      },
      omp: {
        baseUrl: template.baseUrl,
        modelId: template.defaultModelId,
        protocol: "chat",
      },
      grokbuild: {
        baseUrl: template.baseUrl,
        modelId: template.defaultModelId,
        protocol: codexProtocol,
      },
    },
  };
}

export function buildBatchTargetSpecs(
  preset: DesktopPresetTemplate,
  selectedTargets: readonly BatchSetupTargetId[],
): BatchSetupTargetSpec[] {
  const specs: BatchSetupTargetSpec[] = [];
  for (const target of selectedTargets) {
    const mapping = preset.targets[target];
    if (!mapping) continue;
    specs.push({
      target,
      providerId: preset.id,
      providerName: preset.name,
      baseUrl: mapping.baseUrl,
      modelId: mapping.modelId,
      extraModelIds: mapping.extraModelIds ? [...mapping.extraModelIds] : [],
      protocol: mapping.protocol,
    });
  }
  return specs;
}
