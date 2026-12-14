import { describe, expect, it } from "vitest";

import { providerPresets } from "@/domain/configuration/presets/claudeProviderPresets";
import {
  DESKTOP_PRESET_TEMPLATES,
  buildBatchTargetSpecs,
} from "@/domain/configuration/presets/desktopPresetTemplates";

describe("Desktop preset templates", () => {
  it("aligns Claude Anthropic endpoints with authoritative claudeProviderPresets", () => {
    const claudeNameMap: Record<string, string> = {
      deepseek: "DeepSeek",
      kimi: "Kimi",
      zhipu: "Zhipu GLM",
      dashscope: "千问AI平台",
      volcengine: "Volcengine Doubao",
      minimax: "MiniMax",
      siliconflow: "SiliconFlow",
      openrouter: "OpenRouter",
    };

    const directClaudeTargets = {
      anthropic: {
        baseUrl: "https://api.anthropic.com",
        modelId: "claude-sonnet-4-6",
        protocol: "anthropic",
      },
      ollama: {
        baseUrl: "http://127.0.0.1:11434",
        modelId: "qwen2.5-coder:14b",
        protocol: "anthropic",
      },
    };
    const withoutClaude = ["openai", "gemini", "xai"];
    expect(DESKTOP_PRESET_TEMPLATES.map(({ id }) => id).sort()).toEqual(
      [
        ...Object.keys(claudeNameMap),
        ...Object.keys(directClaudeTargets),
        ...withoutClaude,
      ].sort(),
    );
    for (const template of DESKTOP_PRESET_TEMPLATES) {
      expect(template.apiKeyUrl).toMatch(/^https:\/\//u);
      if (template.id === "anthropic" || template.id === "ollama") {
        expect(template.targets.claude).toEqual(
          directClaudeTargets[template.id],
        );
        continue;
      }
      if (withoutClaude.includes(template.id)) {
        expect(template.targets.claude, template.id).toBeUndefined();
        continue;
      }
      const claudePreset = providerPresets.find(
        (p) => p.name === claudeNameMap[template.id],
      );
      expect(claudePreset, template.id).toBeDefined();
      const env = (
        claudePreset!.settingsConfig as { env: Record<string, string> }
      ).env;
      expect(template.targets.claude?.baseUrl, template.id).toBe(
        env.ANTHROPIC_BASE_URL,
      );
      expect(template.targets.claude?.modelId, template.id).toBe(
        env.ANTHROPIC_MODEL,
      );
    }
  });

  it("builds compliant per-target specs only for supported targets", () => {
    const dashscope = DESKTOP_PRESET_TEMPLATES.find(
      (p) => p.id === "dashscope",
    )!;
    const specs = buildBatchTargetSpecs(dashscope, [
      "workbuddy",
      "codex",
      "claude",
      "grokbuild",
    ]);
    expect(specs.map((s) => s.target)).toEqual([
      "workbuddy",
      "codex",
      "claude",
    ]);
  });
});
