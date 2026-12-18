import { createHash } from "node:crypto";
import { describe, expect, it } from "vitest";

import { resolveModelMetadata } from "@/domain/configuration/modelMetadata";
import { providerPresets as claudeProviderPresets } from "@/domain/configuration/presets/claudeProviderPresets";
import { codexProviderPresets } from "@/domain/configuration/presets/codexProviderPresets";
import { hermesProviderPresets } from "@/domain/configuration/presets/hermesProviderPresets";
import { openclawProviderPresets } from "@/domain/configuration/presets/openclawProviderPresets";
import { opencodeProviderPresets } from "@/domain/configuration/presets/opencodeProviderPresets";
import {
  codexPresetModelSources,
  hermesPresetModelSources,
  openclawPresetModelSources,
  opencodePresetModelSources,
} from "@/domain/configuration/presets/presetModelMetadata";

function compareCodeUnits(left: string, right: string): number {
  if (left < right) return -1;
  if (left > right) return 1;
  return 0;
}

function canonicalSerialize(
  value: unknown,
  seen: Set<object> = new Set(),
): string {
  if (value === null) return "null";
  if (value === undefined) return "undefined";

  switch (typeof value) {
    case "boolean":
      return value ? "true" : "false";
    case "number":
      if (Object.is(value, -0)) return "-0";
      if (Number.isNaN(value)) return "NaN";
      if (!Number.isFinite(value)) return value > 0 ? "Infinity" : "-Infinity";
      return JSON.stringify(value);
    case "bigint":
      return `${value.toString()}n`;
    case "string":
      // JSON.stringify escapes quotes, backslashes, and control characters
      // while quoting strings, keeping them disjoint from unquoted type tokens
      // and eliminating key/value concatenation ambiguity.
      return JSON.stringify(value);
    case "function":
    case "symbol":
      throw new TypeError(
        `Unsupported value type in canonical preset serialization: ${typeof value}`,
      );
    case "object":
      break;
  }

  if (seen.has(value)) {
    throw new TypeError("Circular reference in canonical preset serialization");
  }
  seen.add(value);

  try {
    if (Array.isArray(value)) {
      const elements: string[] = [];
      for (let index = 0; index < value.length; index += 1) {
        if (!(index in value)) {
          elements.push("<hole>");
        } else {
          elements.push(canonicalSerialize(value[index], seen));
        }
      }
      return `[${elements.join(",")}]`;
    }

    if (value instanceof Map) {
      const entries = [...value.entries()].map(
        ([entryKey, entryValue]) =>
          `[${canonicalSerialize(entryKey, seen)},${canonicalSerialize(entryValue, seen)}]`,
      );
      return `Map([${entries.join(",")}])`;
    }

    if (value instanceof Set) {
      const entries = [...value.values()].map((entryValue) =>
        canonicalSerialize(entryValue, seen),
      );
      return `Set([${entries.join(",")}])`;
    }

    const prototype = Object.getPrototypeOf(value);
    if (prototype !== Object.prototype && prototype !== null) {
      throw new TypeError(
        `Unsupported non-plain object in canonical preset serialization: ${
          value.constructor?.name ?? "Object"
        }`,
      );
    }

    if (Object.getOwnPropertySymbols(value).length > 0) {
      throw new TypeError(
        "Symbol-keyed properties are unsupported in canonical preset serialization",
      );
    }

    const record = value as Record<string, unknown>;
    const keys = Object.keys(record).sort(compareCodeUnits);
    const entries = keys.map(
      (key) => `${JSON.stringify(key)}:${canonicalSerialize(record[key], seen)}`,
    );
    return `{${entries.join(",")}}`;
  } finally {
    seen.delete(value);
  }
}

function sha256Canonical(value: unknown): string {
  return createHash("sha256").update(canonicalSerialize(value)).digest("hex");
}

function summarizePresets(presets: readonly { name: string; id?: string }[]) {
  return {
    count: presets.length,
    orderedNamesOrIds: presets.map(({ name, id }) => id ?? name),
    sha256: sha256Canonical(presets),
  };
}

function summarizeModelSources(
  sources: readonly { baseUrl: string; models: ReadonlyMap<string, unknown> }[],
) {
  return {
    sourceCount: sources.length,
    totalModelEntries: sources.reduce(
      (total, source) => total + source.models.size,
      0,
    ),
    sha256: sha256Canonical(sources),
  };
}

describe("runtime preset equivalence", () => {
  it("normalizes nested object key order while preserving strict structural distinctions", () => {
    expect(
      canonicalSerialize({
        z: ["1", 1, true, null, undefined],
        a: { b: 2, explicitUndefined: undefined, a: 1 },
      }),
    ).toBe(
      '{"a":{"a":1,"b":2,"explicitUndefined":undefined},"z":["1",1,true,null,undefined]}',
    );
    expect(sha256Canonical({ b: 2, a: { y: 1, x: 2 } })).toBe(
      sha256Canonical({ a: { x: 2, y: 1 }, b: 2 }),
    );
  });

  it("detects structural mutations across primitives, arrays, nested keys, and edge types", () => {
    // undefined vs null vs omitted property vs sparse array hole vs string literals
    expect(sha256Canonical([undefined])).toBe(
      sha256Canonical(Array.from({ length: 1 }, () => undefined)),
    );
    const uniqueArrayHashes = new Set([
      sha256Canonical([undefined]),
      sha256Canonical([null]),
      sha256Canonical(new Array(1)),
      sha256Canonical(["undefined"]),
      sha256Canonical(["null"]),
      sha256Canonical(["<hole>"]),
    ]);
    expect(uniqueArrayHashes.size).toBe(6);

    const uniqueObjectHashes = new Set([
      sha256Canonical({ a: undefined }),
      sha256Canonical({ a: null }),
      sha256Canonical({}),
      sha256Canonical({ a: "undefined" }),
    ]);
    expect(uniqueObjectHashes.size).toBe(4);

    // Array order sensitivity
    expect(sha256Canonical([1, 2])).not.toBe(sha256Canonical([2, 1]));

    // Special IEEE-754 numbers and bigint vs number/null/string
    const uniqueNumericHashes = new Set([
      sha256Canonical(0),
      sha256Canonical(-0),
      sha256Canonical(Number.NaN),
      sha256Canonical(Number.POSITIVE_INFINITY),
      sha256Canonical(Number.NEGATIVE_INFINITY),
      sha256Canonical(null),
      sha256Canonical(0n),
      sha256Canonical("0"),
      sha256Canonical("NaN"),
    ]);
    expect(uniqueNumericHashes.size).toBe(9);

    // Key/value concatenation ambiguity cannot collide due to JSON escaping
    expect(sha256Canonical({ "a,b": 1 })).not.toBe(
      sha256Canonical({ a: 1, b: 1 }),
    );
    expect(sha256Canonical({ 'a":1,"b': 2 })).not.toBe(
      sha256Canonical({ a: 1, b: 2 }),
    );
    expect(sha256Canonical(["a,b"])).not.toBe(sha256Canonical(["a", "b"]));

    // Map / Set sensitivity
    expect(sha256Canonical(new Map([["a", 1]]))).not.toBe(sha256Canonical({}));
    expect(
      sha256Canonical(
        new Map([
          ["a", 1],
          ["b", 2],
        ]),
      ),
    ).not.toBe(
      sha256Canonical(
        new Map([
          ["b", 2],
          ["a", 1],
        ]),
      ),
    );
    expect(sha256Canonical(new Set(["a"]))).not.toBe(sha256Canonical(["a"]));

    // Mutating nested modelCatalog and templateValues on cloned live presets changes the digest
    const codexClone = structuredClone(codexProviderPresets);
    const catalogTarget = codexClone.find(
      (preset) => (preset.modelCatalog?.length ?? 0) > 0,
    );
    expect(catalogTarget).toBeDefined();
    const firstCatalogEntry = catalogTarget!.modelCatalog![0];
    catalogTarget!.modelCatalog![0] = {
      ...firstCatalogEntry,
      contextWindow:
        typeof firstCatalogEntry.contextWindow === "number"
          ? firstCatalogEntry.contextWindow + 1
          : 1,
    };
    expect(sha256Canonical(codexClone)).not.toBe(
      sha256Canonical(codexProviderPresets),
    );

    const openclawClone = structuredClone(openclawProviderPresets);
    const templateTarget = openclawClone.find(
      (preset) =>
        preset.templateValues && Object.keys(preset.templateValues).length > 0,
    );
    expect(templateTarget).toBeDefined();
    const [firstTemplateKey] = Object.keys(templateTarget!.templateValues!);
    templateTarget!.templateValues = {
      ...templateTarget!.templateValues,
      [`${firstTemplateKey}_mutated`]:
        templateTarget!.templateValues![firstTemplateKey],
    };
    expect(sha256Canonical(openclawClone)).not.toBe(
      sha256Canonical(openclawProviderPresets),
    );

    // Unsupported runtime types fail closed instead of silently dropping or coercing to null
    expect(() => canonicalSerialize(() => 1)).toThrow(TypeError);
    expect(() => canonicalSerialize([() => 1])).toThrow(TypeError);
    expect(() => canonicalSerialize({ toJSON: () => "spoof" })).toThrow(
      TypeError,
    );
    expect(() => canonicalSerialize(Symbol("preset"))).toThrow(TypeError);
    expect(() => canonicalSerialize({ [Symbol("hidden")]: 1 })).toThrow(
      TypeError,
    );
    expect(() => canonicalSerialize(/pattern/)).toThrow(TypeError);
    expect(() => canonicalSerialize(new Date("2026-01-01T00:00:00Z"))).toThrow(
      TypeError,
    );
    const cyclic: Record<string, unknown> = {};
    cyclic.self = cyclic;
    expect(() => canonicalSerialize(cyclic)).toThrow(TypeError);
  });

  // Baselines captured from the live exports before removing unused presets.
  it("locks Claude presets", () => {
    expect(summarizePresets(claudeProviderPresets)).toMatchInlineSnapshot(`
      {
        "count": 99,
        "orderedNamesOrIds": [
          "Claude Official",
          "Kimi",
          "Kimi Global",
          "Kimi For Coding",
          "Kimi For Coding Global",
          "PackyCode",
          "ZetaAPI",
          "APINebula",
          "AICodeMirror",
          "PatewayAI",
          "FennoAI",
          "RunAPI",
          "Unity2.ai",
          "Shengsuanyun",
          "AIGoCode",
          "Qiniu",
          "AICoding",
          "SubRouter",
          "APIKEY.FUN",
          "APIKEY.FUN",
          "9527CODE",
          "ClaudeAPI",
          "Code0",
          "TeamoRouter",
          "PPIO",
          "ClaudeCN",
          "火山Agentplan",
          "BytePlus",
          "Volcengine Doubao",
          "SiliconFlow",
          "SiliconFlow en",
          "NekoCode",
          "A6API",
          "AtlasCloud",
          "Compshare",
          "Compshare Coding Plan",
          "CCSub",
          "SSSAiCode",
          "SoleAPI",
          "Micu",
          "RightCode",
          "ETok.ai",
          "Cubence",
          "CrazyRouter",
          "DMXAPI",
          "Qiniu",
          "SudoCode.chat",
          "SudoCode.us",
          "Amux",
          "AtlasCloud",
          "Soshow",
          "Gemini Native",
          "DeepSeek",
          "OpenCode Go",
          "OpenCode Zen",
          "Tencent Token Plan",
          "Tencent Token Plan (Intl)",
          "Tencent Token Plan Enterprise Pro",
          "Tencent Token Plan Enterprise Pro (Intl)",
          "Tencent Token Plan Enterprise Lite",
          "Tencent Token Plan Enterprise Lite (Intl)",
          "Zhipu GLM",
          "Zhipu GLM en",
          "Baidu Qianfan Coding Plan",
          "Baidu Qianfan Token Plan",
          "千问AI平台",
          "千问AI平台 Coding Plan",
          "千问AI平台 Token Plan",
          "QwenCloud",
          "QwenCloud For Coding",
          "QwenCloud Token Plan",
          "StepFun",
          "StepFun en",
          "ModelScope",
          "KAT-Coder",
          "Longcat",
          "MiniMax",
          "MiniMax en",
          "BaiLing",
          "AiHubMix",
          "CherryIN",
          "RelaxyCode",
          "E-FlowCode",
          "OpenRouter",
          "TheRouter",
          "Novita AI",
          "GitHub Copilot",
          "Codex",
          "xAI (Grok)",
          "Nvidia",
          "PIPELLM",
          "Xiaomi MiMo",
          "Xiaomi MiMo Token Plan (China)",
          "AWS Bedrock (AKSK)",
          "AWS Bedrock (API Key)",
          "JieKou AI",
          "AICodeWith",
          "Command Code",
          "模力方舟",
        ],
        "sha256": "90ae2d2fd5fad032c1f569b20479feb78a4a6e2782e46ef8ad9f29b2b0989763",
      }
    `);
  });

  it("locks Codex presets", () => {
    expect(summarizePresets(codexProviderPresets)).toMatchInlineSnapshot(`
      {
        "count": 98,
        "orderedNamesOrIds": [
          "OpenAI Official",
          "Kimi",
          "Kimi Global",
          "Kimi For Coding",
          "Kimi For Coding Global",
          "PackyCode",
          "ZetaAPI",
          "APINebula",
          "AICodeMirror",
          "PatewayAI",
          "FennoAI",
          "RunAPI",
          "Unity2.ai",
          "Shengsuanyun",
          "AIGoCode",
          "Qiniu",
          "AICoding",
          "SubRouter",
          "FluxA Token Plan",
          "APIKEY.FUN",
          "9527CODE",
          "Code0",
          "TeamoRouter",
          "PPIO",
          "ClaudeCN",
          "火山Agentplan",
          "火山 Coding Plan",
          "BytePlus",
          "Volcengine Doubao",
          "SiliconFlow",
          "SiliconFlow en",
          "NekoCode",
          "A6API",
          "AtlasCloud",
          "Compshare",
          "Compshare Coding Plan",
          "CCSub",
          "SSSAiCode",
          "SoleAPI",
          "Micu",
          "RightCode",
          "ETok.ai",
          "Cubence",
          "CrazyRouter",
          "DMXAPI",
          "Qiniu",
          "SudoCode.chat",
          "SudoCode.us",
          "Amux",
          "Soshow",
          "Azure OpenAI",
          "DeepSeek",
          "Zhipu GLM",
          "Zhipu GLM en",
          "Baidu Qianfan",
          "Baidu Qianfan Coding Plan",
          "Baidu Qianfan Token Plan",
          "千问AI平台",
          "千问AI平台 Token Plan",
          "QwenCloud",
          "QwenCloud For Coding",
          "QwenCloud Token Plan",
          "Tencent Hunyuan",
          "Tencent Token Plan",
          "Tencent Token Plan (Intl)",
          "Tencent Token Plan Enterprise Pro",
          "Tencent Token Plan Enterprise Pro (Intl)",
          "Tencent Token Plan Enterprise Lite",
          "Tencent Token Plan Enterprise Lite (Intl)",
          "StepFun API",
          "StepFun API en",
          "StepFun",
          "StepFun en",
          "ModelScope",
          "Longcat",
          "MiniMax",
          "MiniMax en",
          "Astron Coding Plan",
          "BaiLing",
          "Xiaomi MiMo",
          "Xiaomi MiMo Token Plan (China)",
          "Novita AI",
          "xAI (Grok)",
          "xAI (Grok) OAuth",
          "Nvidia",
          "OpenCode Go",
          "OpenCode Zen",
          "AiHubMix",
          "CherryIN",
          "RelaxyCode",
          "E-FlowCode",
          "PIPELLM",
          "OpenRouter",
          "TheRouter",
          "JieKou AI",
          "AICodeWith",
          "Command Code",
          "模力方舟",
        ],
        "sha256": "b30d75b7aad5ea4794f92c1b23d2134f30b6fd52dbc5458e3f6c71950a49364a",
      }
    `);
  });

  it("locks Hermes presets", () => {
    expect(summarizePresets(hermesProviderPresets)).toMatchInlineSnapshot(`
      {
        "count": 86,
        "orderedNamesOrIds": [
          "Kimi",
          "Kimi Global",
          "Kimi For Coding",
          "Kimi For Coding Global",
          "PackyCode",
          "ZetaAPI",
          "APINebula",
          "AICodeMirror",
          "FennoAI",
          "RunAPI",
          "Unity2.ai",
          "Shengsuanyun",
          "AIGoCode",
          "Qiniu",
          "AICoding",
          "SubRouter",
          "FluxA Token Plan",
          "APIKEY.FUN",
          "9527CODE",
          "Code0",
          "TeamoRouter",
          "PPIO",
          "ClaudeCN",
          "火山Agentplan",
          "火山 Coding Plan",
          "BytePlus",
          "Volcengine Doubao",
          "SiliconFlow",
          "SiliconFlow en",
          "NekoCode",
          "A6API",
          "AtlasCloud",
          "Compshare",
          "Compshare Coding Plan",
          "CCSub",
          "SSSAiCode",
          "SoleAPI",
          "Micu",
          "RightCode",
          "ETok.ai",
          "Cubence",
          "CrazyRouter",
          "DMXAPI",
          "Qiniu",
          "SudoCode.chat",
          "SudoCode.us",
          "Amux",
          "AtlasCloud",
          "Soshow",
          "OpenRouter",
          "DeepSeek",
          "Together AI",
          "Nous Research",
          "Zhipu GLM",
          "Zhipu GLM en",
          "Tencent Token Plan",
          "Tencent Token Plan (Intl)",
          "Tencent Token Plan Enterprise Pro",
          "Tencent Token Plan Enterprise Pro (Intl)",
          "Tencent Token Plan Enterprise Lite",
          "Tencent Token Plan Enterprise Lite (Intl)",
          "Baidu Qianfan Token Plan",
          "千问AI平台",
          "千问AI平台 Coding Plan",
          "千问AI平台 Token Plan",
          "QwenCloud",
          "QwenCloud For Coding",
          "QwenCloud Token Plan",
          "StepFun",
          "ModelScope",
          "KAT-Coder",
          "Longcat",
          "MiniMax",
          "MiniMax en",
          "BaiLing",
          "AiHubMix",
          "CherryIN",
          "E-FlowCode",
          "TheRouter",
          "Novita AI",
          "Nvidia",
          "PIPELLM",
          "Xiaomi MiMo",
          "Xiaomi MiMo Token Plan (China)",
          "JieKou AI",
          "AICodeWith",
        ],
        "sha256": "8351892ad9f10591b783102d9d67845c4e03a80d236d1dabfb62c5c879225dc2",
      }
    `);
  });

  it("locks OpenClaw presets", () => {
    expect(summarizePresets(openclawProviderPresets)).toMatchInlineSnapshot(`
      {
        "count": 86,
        "orderedNamesOrIds": [
          "Kimi",
          "Kimi Global",
          "Kimi For Coding",
          "Kimi For Coding Global",
          "PackyCode",
          "ZetaAPI",
          "APINebula",
          "AICodeMirror",
          "FennoAI",
          "RunAPI",
          "Unity2.ai",
          "Shengsuanyun",
          "AIGoCode",
          "Qiniu",
          "AICoding",
          "SubRouter",
          "APIKEY.FUN",
          "APIKEY.FUN",
          "9527CODE",
          "Code0",
          "TeamoRouter",
          "PPIO",
          "ClaudeCN",
          "火山Agentplan",
          "火山 Coding Plan",
          "BytePlus",
          "Volcengine Doubao",
          "SiliconFlow",
          "SiliconFlow en",
          "NekoCode",
          "A6API",
          "AtlasCloud",
          "Compshare",
          "Compshare Coding Plan",
          "CCSub",
          "SSSAiCode",
          "SoleAPI",
          "Micu",
          "RightCode",
          "ETok.ai",
          "Cubence",
          "CrazyRouter",
          "DMXAPI",
          "Qiniu",
          "SudoCode.chat",
          "SudoCode.us",
          "Amux",
          "AtlasCloud",
          "Soshow",
          "DeepSeek",
          "Zhipu GLM",
          "Zhipu GLM en",
          "Tencent Token Plan",
          "Tencent Token Plan (Intl)",
          "Tencent Token Plan Enterprise Pro",
          "Tencent Token Plan Enterprise Pro (Intl)",
          "Tencent Token Plan Enterprise Lite",
          "Tencent Token Plan Enterprise Lite (Intl)",
          "Baidu Qianfan Token Plan",
          "千问AI平台",
          "千问AI平台 Token Plan",
          "QwenCloud",
          "QwenCloud For Coding",
          "QwenCloud Token Plan",
          "StepFun",
          "StepFun en",
          "MiniMax",
          "MiniMax en",
          "KAT-Coder",
          "Longcat",
          "BaiLing",
          "Xiaomi MiMo",
          "Xiaomi MiMo Token Plan (China)",
          "AiHubMix",
          "CherryIN",
          "OpenRouter",
          "TheRouter",
          "ModelScope",
          "Novita AI",
          "Nvidia",
          "PIPELLM",
          "E-FlowCode",
          "AWS Bedrock",
          "JieKou AI",
          "AICodeWith",
          "模力方舟",
        ],
        "sha256": "c4cf5c0297408bfbaa053e55939ac76b3ed0dbb1665b5c7796f84b5a1a5be629",
      }
    `);
  });

  it("locks OpenCode presets", () => {
    expect(summarizePresets(opencodeProviderPresets)).toMatchInlineSnapshot(`
      {
        "count": 85,
        "orderedNamesOrIds": [
          "Kimi",
          "Kimi Global",
          "Kimi For Coding",
          "Kimi For Coding Global",
          "PackyCode",
          "ZetaAPI",
          "APINebula",
          "AICodeMirror",
          "FennoAI",
          "RunAPI",
          "Unity2.ai",
          "Shengsuanyun",
          "AIGoCode",
          "Qiniu",
          "AICoding",
          "SubRouter",
          "FluxA Token Plan",
          "APIKEY.FUN",
          "9527CODE",
          "Code0",
          "TeamoRouter",
          "PPIO",
          "ClaudeCN",
          "火山Agentplan",
          "BytePlus",
          "Volcengine Doubao",
          "NekoCode",
          "A6API",
          "AtlasCloud",
          "CCSub",
          "SSSAiCode",
          "SoleAPI",
          "Micu",
          "RightCode",
          "ETok.ai",
          "Cubence",
          "CrazyRouter",
          "DMXAPI",
          "Qiniu",
          "SudoCode.chat",
          "SudoCode.us",
          "Amux",
          "AtlasCloud",
          "Soshow",
          "DeepSeek",
          "Zhipu GLM",
          "Zhipu GLM en",
          "Tencent Token Plan",
          "Tencent Token Plan (Intl)",
          "Tencent Token Plan Enterprise Pro",
          "Tencent Token Plan Enterprise Pro (Intl)",
          "Tencent Token Plan Enterprise Lite",
          "Tencent Token Plan Enterprise Lite (Intl)",
          "Baidu Qianfan Token Plan",
          "千问AI平台",
          "千问AI平台 Token Plan",
          "QwenCloud",
          "QwenCloud For Coding",
          "QwenCloud Token Plan",
          "StepFun",
          "StepFun en",
          "StepFun Step Plan",
          "ModelScope",
          "KAT-Coder",
          "Longcat",
          "MiniMax",
          "MiniMax en",
          "BaiLing",
          "Xiaomi MiMo",
          "Xiaomi MiMo Token Plan (China)",
          "OpenCode Go",
          "AiHubMix",
          "CherryIN",
          "OpenRouter",
          "TheRouter",
          "Novita AI",
          "Nvidia",
          "PIPELLM",
          "E-FlowCode",
          "AWS Bedrock",
          "Oh My OpenCode",
          "Oh My OpenCode Slim",
          "JieKou AI",
          "AICodeWith",
          "模力方舟",
        ],
        "sha256": "6099f6496f428fac82b874f5c6e4759d9854bb49f4fc2923b362b3b5c01e2bb6",
      }
    `);
  });

  it("locks full preset model metadata source tables", () => {
    expect({
      codex: summarizeModelSources(codexPresetModelSources()),
      hermes: summarizeModelSources(hermesPresetModelSources()),
      openclaw: summarizeModelSources(openclawPresetModelSources()),
      opencode: summarizeModelSources(opencodePresetModelSources()),
    }).toMatchInlineSnapshot(`
      {
        "codex": {
          "sha256": "3e2e5b20238d589f1f998a7e9a0c8b6e633e81874575e3dfc25fc0b7031aceaa",
          "sourceCount": 56,
          "totalModelEntries": 186,
        },
        "hermes": {
          "sha256": "36b742c8ee07f82fdee05971b0dc9e12c0b55c743780774a5692bc40121a0a10",
          "sourceCount": 43,
          "totalModelEntries": 101,
        },
        "openclaw": {
          "sha256": "2db7660d23e8328878e81a641f0e26955e9b45b93344ac88da2f6043a66415d8",
          "sourceCount": 84,
          "totalModelEntries": 231,
        },
        "opencode": {
          "sha256": "c59ad4fc52e3dfbee8644594463d6a5ab42d9da5c4774207403c4d9fb1859301",
          "sourceCount": 74,
          "totalModelEntries": 232,
        },
      }
    `);
  });

  it("locks representative preset model metadata lookups", () => {
    expect({
      codex: resolveModelMetadata("glm-5.2", {
        baseUrl: "https://api.baiduqianfan.ai/v2/tokenplan/team",
        presets: codexPresetModelSources(),
      }),
      hermes: resolveModelMetadata("kimi-k3", {
        baseUrl: "https://api.moonshot.cn/v1",
        presets: hermesPresetModelSources(),
      }),
      openclaw: resolveModelMetadata("LongCat-2.0", {
        baseUrl: "https://api.longcat.chat/openai/v1",
        presets: openclawPresetModelSources(),
      }),
      opencode: resolveModelMetadata("kimi-k2.6", {
        baseUrl: "https://api.moonshot.cn/v1",
        presets: opencodePresetModelSources(),
      }),
      unknownModel: resolveModelMetadata("no-such-preset-model", {
        baseUrl: "https://api.moonshot.cn/v1",
        presets: opencodePresetModelSources(),
      }),
    }).toMatchInlineSnapshot(`
      {
        "codex": {
          "contextWindow": 500000,
          "inputModalities": [
            "text",
          ],
          "sources": [
            "preset",
          ],
        },
        "hermes": {
          "contextWindow": 1048576,
          "sources": [
            "preset",
          ],
        },
        "openclaw": {
          "contextWindow": 1048576,
          "cost": {
            "cacheRead": 0.015,
            "input": 0.75,
            "output": 2.95,
          },
          "inputModalities": [
            "text",
          ],
          "maxOutputTokens": 131072,
          "reasoning": false,
          "sources": [
            "preset",
          ],
        },
        "opencode": {
          "contextWindow": 262144,
          "inputModalities": [
            "text",
            "image",
          ],
          "maxOutputTokens": 262144,
          "outputModalities": [
            "text",
          ],
          "reasoning": true,
          "sources": [
            "preset",
          ],
        },
        "unknownModel": null,
      }
    `);
  });
});
