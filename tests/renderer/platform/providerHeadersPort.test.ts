import { beforeEach, describe, expect, it, vi } from "vitest";

import type {
  HeaderApply,
  HeaderDraft,
  HeaderPreview,
  HeaderSummary,
} from "@/shared/features/provider-headers";
import {
  createBrowserFeaturePorts,
  NATIVE_ONLY_ERROR,
} from "@/shared/platform/browser/features";
import { createChangePlansPort } from "@/shared/platform/tauri/feature-ports/changePlans";
import { createModelFeaturePorts } from "@/shared/platform/tauri/feature-ports/models";
import { createTauriFeaturePorts } from "@/shared/platform/tauri/features";
import { changeJobWire, changePlanUpsertWire } from "../fixtures/changePlans";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

const VALID_DRAFT: HeaderDraft = {
  target: "codex",
  providerId: "fyagent-v2-quick-setup-codex",
  expectedVersion: 1,
  rules: [
    {
      id: "hdr_team",
      name: "X-Team-Id",
      source: { kind: "literal", value: "team-a" },
    },
    {
      id: "hdr_secret",
      name: "X-Gateway-Auth",
      source: { kind: "credential", refId: "hc_ref_01" },
      userMarkedSensitive: true,
    },
  ],
};

const VALID_SUMMARY: HeaderSummary = {
  version: 1,
  origin: "https://gateway.example.com",
  rules: [
    {
      id: "hdr_team",
      name: "X-Team-Id",
      sensitive: false,
      source: { kind: "literal", value: "team-a" },
      state: "ready",
    },
    {
      id: "hdr_secret",
      name: "X-Gateway-Auth",
      sensitive: true,
      source: { kind: "credential", refId: "hc_ref_01" },
      state: "ready",
    },
  ],
};

const VALID_PREVIEW: HeaderPreview = {
  previewId: "hpv_01",
  expectedVersion: 1,
  origin: "https://gateway.example.com",
  client: "codex",
  file: "config.toml",
  added: ["X-Team-Id"],
  changed: [],
  removed: [],
  preserved: ["X-Handwritten"],
  plaintext: [{ id: "hdr_secret", name: "X-Gateway-Auth" }],
  externalRedirectRisk: false,
};

const VALID_APPROVAL: HeaderApply = {
  operationId: "12345678-1234-4234-8234-123456789abc",
  previewId: "hpv_01",
  draft: VALID_DRAFT,
  plaintextConfirmedIds: ["hdr_secret"],
  externalRedirectRiskConfirmed: false,
};

const VALID_PROBE_RESULT = {
  category: "ok" as const,
  ok: true,
  latencyMs: 84,
  httpStatus: 200,
  message: "端点有效响应",
  verifiedAtMs: 1_700_000_000_000,
  verificationStage: "endpoint_verified" as const,
};

describe("#502 provider headers Tauri and Browser port wiring", () => {
  beforeEach(() => invoke.mockReset());

  it("never includes an inline key alongside a temporary trial", async () => {
    const { providers } = createModelFeaturePorts();
    const baseUrl = "https://gateway.example.test/v1";
    const probe = {
      baseUrl,
      apiKey: "",
      modelId: "gpt-5",
      protocol: "responses" as const,
      requestHeaderDraft: VALID_DRAFT,
      useSession: true as const,
    };
    invoke
      .mockResolvedValueOnce([{ id: "gpt-5" }])
      .mockResolvedValueOnce(VALID_PROBE_RESULT);
    await providers.fetchModels(baseUrl, "", { useSession: true });
    await providers.probeCodexDraft(probe);
    expect(invoke.mock.calls).toEqual([
      ["fetch_models_for_config", { baseUrl, apiKey: "", useSession: true }],
      ["probe_codex_draft", probe],
    ]);
    await expect(
      providers.fetchModels(baseUrl, "inline", { useSession: true }),
    ).rejects.toThrow();
    await expect(
      providers.probeCodexDraft({ ...probe, apiKey: "inline" }),
    ).rejects.toThrow();
    expect(invoke).toHaveBeenCalledTimes(2);
  });

  it("submits a separate placement only with an explicit plaintext disclosure", async () => {
    const port = createChangePlansPort();
    const request = {
      name: "Gateway",
      baseUrl: "https://gateway.example.test/v1",
      apiKey: "synthetic",
      modelId: "gpt-5",
    };
    const credentialStorage = {
      kind: "localVault" as const,
      revision: 5,
      plaintextConfirmed: true as const,
    };
    invoke.mockResolvedValue(changePlanUpsertWire);
    await port.createCodexProviderUpsertPlan(
      request,
      undefined,
      credentialStorage,
    );
    expect(invoke).toHaveBeenCalledWith("create_codex_provider_upsert_plan", {
      request,
      credentialStorage,
    });
    await expect(
      port.createCodexProviderUpsertPlan(request, undefined, {
        ...credentialStorage,
        plaintextConfirmed: false,
      } as never),
    ).rejects.toThrow();
    expect(invoke).toHaveBeenCalledTimes(1);
  });

  it("wires get_provider_header_summary and retry_provider_headers with exact camelCase args and passthrough errors", async () => {
    const { providers } = createModelFeaturePorts();
    invoke
      .mockResolvedValueOnce(VALID_SUMMARY)
      .mockResolvedValueOnce(VALID_SUMMARY);

    expect(
      await providers.getProviderHeaderSummary("fyagent-v2-quick-setup-codex"),
    ).toEqual(VALID_SUMMARY);
    expect(await providers.retryProviderHeaders()).toEqual(VALID_SUMMARY);

    expect(invoke.mock.calls).toEqual([
      [
        "get_provider_header_summary",
        { providerId: "fyagent-v2-quick-setup-codex" },
      ],
      ["retry_provider_headers", {}],
    ]);

    const structuredError = {
      code: "credential_locked",
      rowId: "hdr_secret",
    };
    invoke.mockRejectedValueOnce(structuredError);
    await expect(
      providers.getProviderHeaderSummary("fyagent-v2-quick-setup-codex"),
    ).rejects.toBe(structuredError);

    invoke.mockRejectedValueOnce("unsupported_client");
    await expect(providers.retryProviderHeaders()).rejects.toBe(
      "unsupported_client",
    );
  });

  it("wires fetch_models_for_config preserving legacy payload and rejecting requestHeaders + requestHeaderDraft together", async () => {
    const { providers } = createModelFeaturePorts();
    invoke
      .mockResolvedValueOnce([{ id: "gpt-5" }])
      .mockResolvedValueOnce([{ id: "gpt-5" }]);

    await providers.fetchModels("https://gateway.example.com/v1", "sk-test");
    await providers.fetchModels("https://gateway.example.com/v1", "sk-test", {
      requestHeaderDraft: VALID_DRAFT,
    });

    expect(invoke.mock.calls).toEqual([
      [
        "fetch_models_for_config",
        { baseUrl: "https://gateway.example.com/v1", apiKey: "sk-test" },
      ],
      [
        "fetch_models_for_config",
        {
          baseUrl: "https://gateway.example.com/v1",
          apiKey: "sk-test",
          requestHeaderDraft: VALID_DRAFT,
        },
      ],
    ]);

    await expect(
      providers.fetchModels("https://gateway.example.com/v1", "sk-test", {
        requestHeaders: {},
        requestHeaderDraft: VALID_DRAFT,
      }),
    ).rejects.toThrow();
    await expect(
      providers.fetchModels("https://gateway.example.com/v1", "sk-test", {
        requestHeaders: { "X-Old": "1" },
        requestHeaderDraft: VALID_DRAFT,
      }),
    ).rejects.toThrow();
    expect(invoke).toHaveBeenCalledTimes(2);

    invoke.mockRejectedValueOnce("origin_confirmation_required");
    await expect(
      providers.fetchModels("https://gateway.example.com/v1", "sk-test", {
        requestHeaderDraft: VALID_DRAFT,
      }),
    ).rejects.toBe("origin_confirmation_required");
  });

  it("wires probe_codex_draft and probe_saved_model with top-level requestHeaderDraft and no extra fields when omitted", async () => {
    const { providers } = createModelFeaturePorts();
    invoke
      .mockResolvedValueOnce(VALID_PROBE_RESULT)
      .mockResolvedValueOnce(VALID_PROBE_RESULT)
      .mockResolvedValueOnce(VALID_PROBE_RESULT);

    expect(
      await providers.probeCodexDraft({
        baseUrl: "https://gateway.example.com/v1",
        apiKey: "sk-test",
        modelId: "gpt-5",
        protocol: "responses",
        requestHeaderDraft: VALID_DRAFT,
      }),
    ).toEqual(VALID_PROBE_RESULT);

    await providers.probeSavedModel({
      target: "codex",
      providerId: "fyagent-v2-quick-setup-codex",
      modelId: "gpt-5",
    });

    await providers.probeSavedModel(
      {
        target: "codex",
        providerId: "fyagent-v2-quick-setup-codex",
        modelId: "gpt-5",
      },
      VALID_DRAFT,
    );

    expect(invoke.mock.calls).toEqual([
      [
        "probe_codex_draft",
        {
          baseUrl: "https://gateway.example.com/v1",
          apiKey: "sk-test",
          modelId: "gpt-5",
          protocol: "responses",
          requestHeaderDraft: VALID_DRAFT,
        },
      ],
      [
        "probe_saved_model",
        {
          request: {
            target: "codex",
            providerId: "fyagent-v2-quick-setup-codex",
            modelId: "gpt-5",
          },
        },
      ],
      [
        "probe_saved_model",
        {
          request: {
            target: "codex",
            providerId: "fyagent-v2-quick-setup-codex",
            modelId: "gpt-5",
          },
          requestHeaderDraft: VALID_DRAFT,
        },
      ],
    ]);

    await expect(
      providers.probeSavedModel({
        target: "codex",
        modelId: "gpt-5",
        requestHeaderDraft: VALID_DRAFT,
      } as never),
    ).rejects.toThrow("Saved model probe request is invalid");
  });

  it("wires create_codex_provider_upsert_plan and apply_change_plan with top-level header draft/approval while keeping legacy calls untouched", async () => {
    const port = createChangePlansPort();
    const request = {
      name: "Gateway",
      baseUrl: "https://gateway.example.com/v1",
      apiKey: "sk-test",
      modelId: "gpt-5",
      protocol: "responses" as const,
    };
    const planWithPreview = {
      ...changePlanUpsertWire,
      requestHeaderPreview: VALID_PREVIEW,
    };

    invoke
      .mockResolvedValueOnce(changePlanUpsertWire)
      .mockResolvedValueOnce(planWithPreview)
      .mockResolvedValueOnce({ kind: "admitted", job: changeJobWire })
      .mockResolvedValueOnce({ kind: "admitted", job: changeJobWire });

    await port.createCodexProviderUpsertPlan(request);
    expect(
      await port.createCodexProviderUpsertPlan(request, VALID_DRAFT),
    ).toEqual(planWithPreview);

    await port.applyChangePlan({
      planId: "plan-1",
      planDigest: "a".repeat(64),
    });
    await port.applyChangePlan({
      planId: "plan-1",
      planDigest: "a".repeat(64),
      requestHeaderApproval: VALID_APPROVAL,
    });

    expect(invoke.mock.calls).toEqual([
      ["create_codex_provider_upsert_plan", { request }],
      [
        "create_codex_provider_upsert_plan",
        { request, requestHeaderDraft: VALID_DRAFT },
      ],
      ["apply_change_plan", { planId: "plan-1", planDigest: "a".repeat(64) }],
      [
        "apply_change_plan",
        {
          planId: "plan-1",
          planDigest: "a".repeat(64),
          requestHeaderApproval: VALID_APPROVAL,
        },
      ],
    ]);

    await expect(
      port.createCodexProviderUpsertPlan({
        ...request,
        requestHeaderDraft: VALID_DRAFT,
      } as never),
    ).rejects.toThrow("Change Plan upsert request is invalid");

    await expect(
      port.applyChangePlan({
        planId: "plan-1",
        planDigest: "a".repeat(64),
        requestHeaderApproval: {
          ...VALID_APPROVAL,
          operationId: VALID_APPROVAL.operationId.toUpperCase(),
        },
      }),
    ).rejects.toThrow();

    const headerErr = { code: "preview_expired" };
    invoke.mockRejectedValueOnce(headerErr);
    await expect(
      port.applyChangePlan({
        planId: "plan-1",
        planDigest: "a".repeat(64),
        requestHeaderApproval: VALID_APPROVAL,
      }),
    ).rejects.toBe(headerErr);
  });

  it("exposes new methods on createTauriFeaturePorts and explicitly marks browser port native-only", async () => {
    invoke.mockResolvedValueOnce(VALID_SUMMARY);
    const tauriPorts = createTauriFeaturePorts();
    expect(
      await tauriPorts.providers.getProviderHeaderSummary(
        "fyagent-v2-quick-setup-codex",
      ),
    ).toEqual(VALID_SUMMARY);

    const browserPorts = createBrowserFeaturePorts();
    await expect(
      browserPorts.providers.getProviderHeaderSummary(
        "fyagent-v2-quick-setup-codex",
      ),
    ).rejects.toThrow(NATIVE_ONLY_ERROR);
    await expect(browserPorts.providers.retryProviderHeaders()).rejects.toThrow(
      NATIVE_ONLY_ERROR,
    );
    await expect(
      browserPorts.providers.probeCodexDraft({
        baseUrl: "https://gateway.example.com/v1",
        apiKey: "sk-test",
        modelId: "gpt-5",
        protocol: "responses",
        requestHeaderDraft: VALID_DRAFT,
      }),
    ).rejects.toThrow(NATIVE_ONLY_ERROR);
  });
});
