import { describe, expect, it } from "vitest";

import {
  buildCloneFieldPlans,
  computeOverviewFingerprint,
} from "@/pages/models/cloneFieldPlan";
import type {
  BatchSetupTargetId,
  TargetModelSnapshot,
} from "@/shared/features/types";

const TARGET_LABELS: Readonly<Record<BatchSetupTargetId, string>> = {
  workbuddy: "WorkBuddy",
  codex: "Codex",
  claude: "Claude Code",
  opencode: "OpenCode",
  omp: "Oh My Pi (omp)",
  grokbuild: "Grok Build",
};

function makeSnapshot(
  overrides: Partial<TargetModelSnapshot> & { target: BatchSetupTargetId },
): TargetModelSnapshot {
  return {
    configured: false,
    providerId: null,
    providerName: null,
    baseUrl: null,
    endpointHost: null,
    modelId: null,
    protocol: null,
    modelCount: 0,
    credentialSource: "none",
    canProbe: false,
    canCloneSource: false,
    canRotateKey: false,
    ...overrides,
  };
}

describe("cloneFieldPlan", () => {
  it("marks OpenCode multi-model clone to unconfigured OMP as lossy because native clone only sends one primary model", () => {
    const opencodeSource = makeSnapshot({
      target: "opencode",
      configured: true,
      providerId: "custom-gw",
      providerName: "Custom GW",
      baseUrl: "https://gw.example/v1",
      endpointHost: "gw.example",
      modelId: "deepseek-v4-pro",
      protocol: "chat",
      modelCount: 3,
      credentialSource: "api_key",
      canProbe: true,
      canCloneSource: true,
      canRotateKey: true,
    });
    const ompDest = makeSnapshot({ target: "omp", configured: false });
    const targetsById = new Map<BatchSetupTargetId, TargetModelSnapshot>([
      ["opencode", opencodeSource],
      ["omp", ompDest],
    ]);

    const result = buildCloneFieldPlans(
      opencodeSource,
      targetsById,
      [
        {
          target: "omp",
          paths: ["~/.omp/agent/models.yml", "~/.omp/agent/config.yml"],
          baseUrl: "https://gw.example/v1",
          modelId: "deepseek-v4-pro",
          ready: true,
        },
      ],
      TARGET_LABELS,
    );

    expect(result.hasLossyChanges).toBe(true);
    expect(result.plans).toHaveLength(1);
    expect(result.plans[0].isLossy).toBe(true);
    expect(result.plans[0].dropped.join("；")).toMatch(/其余\s*2\s*个模型/);
    expect(result.plans[0].overwritten.join("；")).toMatch(
      /不等于目标软件已真实采用|真实采用/,
    );
    expect(result.plans[0].overwritten.join("；")).not.toContain("已生效");
  });

  it("preserves Chat protocol when cloning Chat source to Codex instead of falsely claiming conversion to Responses", () => {
    const workbuddySource = makeSnapshot({
      target: "workbuddy",
      configured: true,
      providerId: null,
      providerName: "DeepSeek",
      baseUrl: "https://api.deepseek.com/v1",
      endpointHost: "api.deepseek.com",
      modelId: "deepseek-chat",
      protocol: "chat",
      modelCount: 1,
      credentialSource: "api_key",
      canProbe: true,
      canCloneSource: true,
      canRotateKey: true,
    });
    const codexDest = makeSnapshot({ target: "codex", configured: false });
    const targetsById = new Map<BatchSetupTargetId, TargetModelSnapshot>([
      ["workbuddy", workbuddySource],
      ["codex", codexDest],
    ]);

    const result = buildCloneFieldPlans(
      workbuddySource,
      targetsById,
      [
        {
          target: "codex",
          paths: ["~/.codex/config.toml", "~/.codex/auth.json"],
          baseUrl: "https://api.deepseek.com/v1",
          modelId: "deepseek-chat",
          ready: true,
        },
      ],
      TARGET_LABELS,
    );

    const plan = result.plans[0];
    expect(plan.converted.join("；")).not.toContain("Responses");
    expect(plan.converted).toEqual([]);
    expect(plan.dropped).toEqual([]);
    expect(plan.isLossy).toBe(false);
    expect(plan.preserved.join("；")).toContain("OpenAI Chat Completions");
  });

  it("reports protocol conversion when cloning Responses source to OMP (native clone writes Chat / openai-completions)", () => {
    const codexSource = makeSnapshot({
      target: "codex",
      configured: true,
      providerId: "p-codex",
      providerName: "Company GW",
      baseUrl: "https://gw.example/v1",
      endpointHost: "gw.example",
      modelId: "gpt-5.4",
      protocol: "responses",
      modelCount: 1,
      credentialSource: "api_key",
      canProbe: true,
      canCloneSource: true,
      canRotateKey: true,
    });
    const ompDest = makeSnapshot({ target: "omp", configured: false });
    const targetsById = new Map<BatchSetupTargetId, TargetModelSnapshot>([
      ["codex", codexSource],
      ["omp", ompDest],
    ]);

    const result = buildCloneFieldPlans(
      codexSource,
      targetsById,
      [
        {
          target: "omp",
          paths: ["~/.omp/agent/models.yml", "~/.omp/agent/config.yml"],
          baseUrl: "https://gw.example/v1",
          modelId: "gpt-5.4",
          ready: true,
        },
      ],
      TARGET_LABELS,
    );

    const plan = result.plans[0];
    expect(plan.converted.join("；")).toContain(
      "OpenAI Responses → OpenAI Chat Completions",
    );
    expect(plan.dropped.join("；")).toContain("Codex 专属扩展项");
    expect(plan.dropped.join("；")).toContain("跨协议转换");
    expect(plan.isLossy).toBe(true);
  });

  it("warns honestly when cloning Chat source to Grok Build instead of claiming Responses conversion", () => {
    const opencodeSource = makeSnapshot({
      target: "opencode",
      configured: true,
      providerId: "gw",
      providerName: "GW",
      baseUrl: "https://gw.example/v1",
      endpointHost: "gw.example",
      modelId: "deepseek-chat",
      protocol: "chat",
      modelCount: 1,
      credentialSource: "api_key",
      canProbe: true,
      canCloneSource: true,
      canRotateKey: true,
    });
    const grokDest = makeSnapshot({ target: "grokbuild", configured: false });
    const targetsById = new Map<BatchSetupTargetId, TargetModelSnapshot>([
      ["opencode", opencodeSource],
      ["grokbuild", grokDest],
    ]);

    const result = buildCloneFieldPlans(
      opencodeSource,
      targetsById,
      [
        {
          target: "grokbuild",
          paths: ["~/.grok/config.toml"],
          baseUrl: "https://gw.example/v1",
          modelId: "deepseek-chat",
          ready: true,
        },
      ],
      TARGET_LABELS,
    );

    const plan = result.plans[0];
    expect(plan.converted.join("；")).not.toContain("→ OpenAI Responses");
    expect(plan.dropped.join("；")).toMatch(/Grok Build.*仅支持.*Responses/);
    expect(plan.warning).toMatch(/Grok Build.*Responses/);
    expect(plan.isLossy).toBe(true);
  });

  it("flags env/command credential reference loss and sanitizes secret-like warnings or URL userinfo", () => {
    const ompSource = makeSnapshot({
      target: "omp",
      configured: true,
      providerId: "cmd-gw",
      providerName: "Cmd GW",
      baseUrl: "https://user:secret-pass-999@gw.example/v1",
      endpointHost: "gw.example",
      modelId: "gpt-5.4",
      protocol: "chat",
      modelCount: 1,
      credentialSource: "env_or_command",
      canProbe: true,
      canCloneSource: true,
      canRotateKey: false,
    });
    const workbuddyDest = makeSnapshot({
      target: "workbuddy",
      configured: false,
    });
    const targetsById = new Map<BatchSetupTargetId, TargetModelSnapshot>([
      ["omp", ompSource],
      ["workbuddy", workbuddyDest],
    ]);

    const result = buildCloneFieldPlans(
      ompSource,
      targetsById,
      [
        {
          target: "workbuddy",
          paths: ["~/.workbuddy/models.json"],
          baseUrl: "https://gw.example/v1",
          modelId: "gpt-5.4",
          ready: true,
          warning: "Error: Authorization Bearer sk-secret-token-1234567890",
        },
      ],
      TARGET_LABELS,
    );

    const plan = result.plans[0];
    expect(plan.isLossy).toBe(true);
    expect(plan.dropped.join("；")).toMatch(/环境变量|命令/);
    expect(plan.converted.join("；")).not.toContain("secret-pass-999");
    expect(plan.warning).toBeDefined();
    expect(plan.warning).not.toContain("sk-secret-token-1234567890");
    expect(plan.warning).not.toContain("Bearer");
  });

  it("keeps non-lossy 1-model Responses OMP -> unconfigured Grok Build plan non-lossy and reflects providerName/cloneability in fingerprint", () => {
    const ompSource = makeSnapshot({
      target: "omp",
      configured: true,
      providerId: "custom-gw",
      providerName: "Company GW",
      baseUrl: "https://gw.internal.example/v1",
      endpointHost: "gw.internal.example",
      modelId: "gpt-5.4-mini",
      protocol: "responses",
      modelCount: 1,
      credentialSource: "api_key",
      canProbe: true,
      canCloneSource: true,
      canRotateKey: true,
    });
    const grokDest = makeSnapshot({ target: "grokbuild", configured: false });
    const targetsById = new Map<BatchSetupTargetId, TargetModelSnapshot>([
      ["omp", ompSource],
      ["grokbuild", grokDest],
    ]);

    const result = buildCloneFieldPlans(
      ompSource,
      targetsById,
      [
        {
          target: "grokbuild",
          paths: ["~/.grok/config.toml"],
          baseUrl: "https://gw.internal.example/v1",
          modelId: "gpt-5.4-mini",
          ready: true,
        },
      ],
      TARGET_LABELS,
    );

    expect(result.hasLossyChanges).toBe(false);
    expect(result.plans[0].dropped).toEqual([]);

    const fp1 = computeOverviewFingerprint(100, [ompSource, grokDest]);
    const fp2 = computeOverviewFingerprint(100, [
      { ...ompSource, providerName: "Renamed GW" },
      grokDest,
    ]);
    expect(fp1).not.toBe(fp2);
  });
});
