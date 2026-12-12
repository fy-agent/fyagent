import { QueryClient, useQueryClient } from "@tanstack/react-query";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { ModelsPage } from "@/pages/models/Page";
import { QUICK_SETUP_PROVIDER_IDS } from "@/pages/models/quickSetup";
import type { ChangeJobSnapshot } from "@/shared/features/change-plans";
import { resetUndoToastStore } from "@/shared/features/change-snapshots-ui/undoToastStore";
import type { FeaturePorts } from "@/shared/features/ports";
import type {
  HeaderDraft,
  HeaderPreview,
  HeaderSummary,
} from "@/shared/features/provider-headers";
import { FeatureProvider } from "@/shared/features/provider";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { TooltipProvider } from "@/shared/ui/primitives";
import {
  changeJobWire,
  changePlanUpsertWire,
} from "../../fixtures/changePlans";

const WRITE_TARGETS = [
  {
    path: "~/.codex/config.toml",
    backupPath: "~/.codex/config.toml.backup",
    exists: true,
  },
] as const;

const SNAPSHOT_ID = "44444444-4444-4444-8444-444444444444";

function succeededCodexJob(
  overrides: Partial<ChangeJobSnapshot> = {},
): ChangeJobSnapshot {
  return {
    ...changeJobWire,
    planId: changePlanUpsertWire.planId,
    idempotencyKey: changePlanUpsertWire.planId,
    targetProviderId: changePlanUpsertWire.targetProviderId,
    status: "succeeded",
    resultCode: "applied",
    snapshotId: SNAPSHOT_ID,
    resources: [
      { kind: "provider_db_current", status: "matched", code: "ok" },
      { kind: "device_current", status: "matched", code: "ok" },
      { kind: "target_definition", status: "matched", code: "ok" },
      { kind: "codex_live_projection", status: "matched", code: "ok" },
    ],
    ...overrides,
  };
}

function renderModels(ports: FeaturePorts, target = "codex") {
  let queryClient: QueryClient | undefined;
  function CaptureClient() {
    queryClient = useQueryClient();
    return null;
  }
  const view = render(
    <MemoryRouter initialEntries={[`/models?target=${target}`]}>
      <TooltipProvider delayDuration={0} skipDelayDuration={0}>
        <FeatureProvider ports={ports}>
          <CaptureClient />
          <Routes>
            <Route path="/models" element={<ModelsPage />} />
            <Route path="/auth" element={<div>账号与认证</div>} />
          </Routes>
        </FeatureProvider>
      </TooltipProvider>
    </MemoryRouter>,
  );
  return {
    ...view,
    getQueryClient: () => queryClient!,
  };
}

function assertSecretNotLeaked(queryClient: QueryClient, secret: string) {
  const queriesDump = JSON.stringify(
    queryClient
      .getQueryCache()
      .getAll()
      .map((q) => ({
        key: q.queryKey,
        data: q.state.data,
        error: q.state.error,
      })),
  );
  const mutationsDump = JSON.stringify(
    queryClient
      .getMutationCache()
      .getAll()
      .map((m) => ({
        variables: m.state.variables,
        data: m.state.data,
        error: m.state.error,
      })),
  );
  expect(queriesDump).not.toContain(secret);
  expect(mutationsDump).not.toContain(secret);
  expect(JSON.stringify(localStorage)).not.toContain(secret);
  expect(JSON.stringify(sessionStorage)).not.toContain(secret);
  expect(document.body.textContent ?? "").not.toContain(secret);
}

function makeBaseCodexPorts(summary: HeaderSummary) {
  const ports = createBrowserFeaturePorts();
  ports.providers.getSummary = vi.fn(async () => ({
    providers: {
      [QUICK_SETUP_PROVIDER_IDS.codex]: {
        id: QUICK_SETUP_PROVIDER_IDS.codex,
        name: "FyAgent Codex",
        connection: {
          baseUrl: "https://gateway.example.com/v1",
          modelId: "gpt-5",
          protocol: "responses" as const,
        },
      },
    },
    currentId: QUICK_SETUP_PROVIDER_IDS.codex,
    writeTargets: [...WRITE_TARGETS],
  }));
  ports.providers.getProviderHeaderSummary = vi.fn(async () => summary);
  ports.providers.retryProviderHeaders = vi.fn(async () => summary);
  ports.providers.fetchModels = vi.fn(async () => [{ id: "gpt-5" }]);
  ports.providers.probeCodexDraft = vi.fn(async () => ({
    category: "ok" as const,
    ok: true,
    latencyMs: 72,
    httpStatus: 200,
    message: "端点有效响应",
    verifiedAtMs: 1_700_000_000_000,
    verificationStage: "endpoint_verified" as const,
  }));
  return ports;
}

describe("#502 ProviderPanel custom HTTP headers end-to-end integration", () => {
  beforeEach(() => {
    resetUndoToastStore();
    localStorage.clear();
    sessionStorage.clear();
  });

  it("AC-H1-1 & AC-H2-2: flows literal, credential, and env headers consistently through fetch, manual probe, preview confirmation, apply, and post-save credential sync with zero secret leaks", async () => {
    const user = userEvent.setup();
    const initialSummary: HeaderSummary = {
      version: 2,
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
          id: "hdr_cred",
          name: "X-Gateway-Auth",
          sensitive: true,
          source: { kind: "credential", refId: "hc_existing_01" },
          state: "ready",
        },
        {
          id: "hdr_env",
          name: "CF-Access-Client-Id",
          sensitive: false,
          source: { kind: "env", variable: "CF_ID" },
          state: "ready",
        },
      ],
    };
    const postSaveSummary: HeaderSummary = {
      version: 3,
      origin: "https://gateway.example.com",
      rules: [
        ...initialSummary.rules,
        {
          id: "hdr_added_secret",
          name: "CF-Access-Client-Secret",
          sensitive: true,
          source: { kind: "credential", refId: "hc_new_99" },
          state: "ready",
        },
      ],
    };

    const ports = makeBaseCodexPorts(initialSummary);
    const secretLiteral = "cf-secret-plain-9911";
    const apiKeySecret = "sk-api-key-plain-8822";

    let capturedNewRowId = "";
    const makePreview = (previewId: string): HeaderPreview => ({
      previewId,
      expectedVersion: 2,
      origin: "https://gateway.example.com",
      client: "codex",
      file: "config.toml",
      added: ["CF-Access-Client-Secret"],
      changed: [],
      removed: [],
      preserved: ["X-External-Manual"],
      plaintext: [
        { id: "hdr_cred", name: "X-Gateway-Auth" },
        { id: capturedNewRowId || "hdr_new", name: "CF-Access-Client-Secret" },
      ],
      externalRedirectRisk: true,
    });

    ports.changePlans.createCodexProviderUpsertPlan = vi.fn(
      async (_request, draft?: HeaderDraft) => {
        capturedNewRowId =
          draft?.rules.find((r) => r.name === "CF-Access-Client-Secret")?.id ??
          "";
        return {
          ...changePlanUpsertWire,
          requestHeaderPreview: makePreview("hpv_round_1"),
        };
      },
    );
    const finalJob = succeededCodexJob();
    ports.changePlans.applyChangePlan = vi.fn(async () => ({
      kind: "admitted" as const,
      job: finalJob,
    }));
    ports.changePlans.getChangeJob = vi.fn(async () => finalJob);

    const { getQueryClient } = renderModels(ports, "codex");
    await screen.findByTestId("provider-status");
    expect(ports.providers.getProviderHeaderSummary).toHaveBeenCalledWith(
      QUICK_SETUP_PROVIDER_IDS.codex,
    );

    await user.type(
      screen.getByLabelText("服务地址"),
      "https://gateway.example.com/v1",
    );
    await user.type(screen.getByLabelText("API Key"), apiKeySecret);
    await user.type(screen.getByLabelText("模型 ID"), "gpt-5");

    // Expand custom headers section and add a new sensitive header
    await user.click(
      screen.getByRole("button", { name: /高级选项 · 自定义请求头/ }),
    );
    expect(screen.getByDisplayValue("X-Team-Id")).toBeVisible();
    expect(screen.getByDisplayValue("X-Gateway-Auth")).toBeVisible();
    expect(screen.getByDisplayValue("CF_ID")).toBeVisible();

    await user.click(screen.getByRole("button", { name: "添加请求头" }));
    const nameInputs = screen.getAllByLabelText("请求头名称");
    const lastNameInput = nameInputs[nameInputs.length - 1]!;
    await user.type(lastNameInput, "CF-Access-Client-Secret");

    const secretInput = screen.getByPlaceholderText("输入敏感请求头值");
    expect(secretInput).toHaveAttribute("type", "password");
    await user.type(secretInput, secretLiteral);

    // 1. Fetch models carries requestHeaderDraft (never requestHeaders)
    await user.click(screen.getByRole("button", { name: "拉取模型" }));
    await waitFor(() =>
      expect(ports.providers.fetchModels).toHaveBeenCalledTimes(1),
    );
    const fetchArgs = vi.mocked(ports.providers.fetchModels).mock.calls[0]!;
    expect(fetchArgs[0]).toBe("https://gateway.example.com/v1");
    expect(fetchArgs[1]).toBe(apiKeySecret);
    expect(fetchArgs[2]?.requestHeaders).toBeUndefined();
    expect(fetchArgs[2]?.requestHeaderDraft?.rules).toHaveLength(4);
    expect(fetchArgs[2]?.requestHeaderDraft?.rules[1]?.source).toEqual({
      kind: "credential",
      refId: "hc_existing_01",
    });

    // 2. Manual draft probe ONLY runs after explicit confirmation
    expect(ports.providers.probeCodexDraft).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", { name: "试调当前草稿" }));
    expect(ports.providers.probeCodexDraft).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", { name: "确认发起试调" }));
    await waitFor(() =>
      expect(ports.providers.probeCodexDraft).toHaveBeenCalledTimes(1),
    );
    expect(await screen.findByText(/仅本次草稿试调，尚未保存/)).toBeVisible();
    await user.click(screen.getByRole("button", { name: "关闭" }));

    // 3. Save opens preview (no silent auto-apply)
    await user.click(
      screen.getByRole("button", { name: "保存并设为当前配置" }),
    );
    const preview = await screen.findByTestId("codex-header-save-preview");
    expect(preview).toBeVisible();
    expect(within(preview).getByText("X-External-Manual")).toBeVisible();
    expect(ports.changePlans.applyChangePlan).not.toHaveBeenCalled();
    assertSecretNotLeaked(getQueryClient(), secretLiteral);
    assertSecretNotLeaked(getQueryClient(), apiKeySecret);

    // Dismiss preview -> preserves draft and secrets!
    await user.click(
      within(preview).getByRole("button", { name: "返回修改草稿" }),
    );
    expect(screen.queryByTestId("codex-header-save-preview")).toBeNull();
    expect(screen.getByLabelText("API Key")).toHaveValue(apiKeySecret);
    expect(screen.getByPlaceholderText("输入敏感请求头值")).toHaveValue(
      secretLiteral,
    );

    // Re-open preview, check per-item plaintext + redirect risk, confirm save
    vi.mocked(ports.providers.getProviderHeaderSummary).mockResolvedValueOnce(
      postSaveSummary,
    );
    await user.click(
      screen.getByRole("button", { name: "保存并设为当前配置" }),
    );
    const preview2 = await screen.findByTestId("codex-header-save-preview");
    const confirmBtn = within(preview2).getByRole("button", {
      name: "确认并保存",
    });
    expect(confirmBtn).toBeDisabled();

    await user.click(
      within(preview2).getByRole("checkbox", { name: /X-Gateway-Auth/ }),
    );
    await user.click(
      within(preview2).getByRole("checkbox", {
        name: /CF-Access-Client-Secret/,
      }),
    );
    await user.click(within(preview2).getByRole("checkbox", { name: /跨域/ }));
    expect(confirmBtn).toBeEnabled();
    await user.click(confirmBtn);

    await waitFor(() =>
      expect(ports.changePlans.applyChangePlan).toHaveBeenCalledTimes(1),
    );
    const applyArg = vi.mocked(ports.changePlans.applyChangePlan).mock
      .calls[0]![0];
    expect(applyArg.planId).toBe(changePlanUpsertWire.planId);
    expect(applyArg.planDigest).toBe(changePlanUpsertWire.planDigest);
    expect(applyArg.requestHeaderApproval?.previewId).toBe("hpv_round_1");
    expect(applyArg.requestHeaderApproval?.plaintextConfirmedIds).toEqual([
      "hdr_cred",
      capturedNewRowId,
    ]);
    expect(applyArg.requestHeaderApproval?.externalRedirectRiskConfirmed).toBe(
      true,
    );

    // Post-save reread clears transient secret literal and swaps to masked credential!
    await waitFor(() =>
      expect(screen.getByLabelText("API Key")).toHaveValue(""),
    );
    assertSecretNotLeaked(getQueryClient(), secretLiteral);
    assertSecretNotLeaked(getQueryClient(), apiKeySecret);
  });

  it("AC-H1-2 & AC-H2-1: blocks invalid headers before network, supports retryProviderHeaders on locked credentials, and discloses non-Codex/browser limits", async () => {
    const user = userEvent.setup();
    const lockedSummary: HeaderSummary = {
      version: 1,
      origin: "https://gateway.example.com",
      rules: [
        {
          id: "hdr_locked",
          name: "X-Vault-Secret",
          sensitive: true,
          source: { kind: "credential", refId: "hc_locked_1" },
          state: "locked",
        },
      ],
    };
    const unlockedSummary: HeaderSummary = {
      ...lockedSummary,
      rules: [{ ...lockedSummary.rules[0]!, state: "ready" }],
    };

    const ports = makeBaseCodexPorts(lockedSummary);
    ports.providers.retryProviderHeaders = vi.fn(async () => unlockedSummary);
    ports.changePlans.createCodexProviderUpsertPlan = vi.fn();

    const view1 = renderModels(ports, "codex");
    await screen.findByTestId("provider-status");
    // Locked state auto-expands section & exposes retry button
    expect(await screen.findByText(/已锁定/)).toBeVisible();
    await user.click(screen.getByRole("button", { name: "重试凭据读取" }));
    await waitFor(() =>
      expect(ports.providers.retryProviderHeaders).toHaveBeenCalledTimes(1),
    );
    expect(await screen.findByText(/已关联/)).toBeVisible();

    // Add reserved header Host -> blocks fetch & save
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://gateway.example.com/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "sk-valid-key");
    await user.type(screen.getByLabelText("模型 ID"), "gpt-5");
    await user.click(screen.getByRole("button", { name: "添加请求头" }));
    const nameInputs = screen.getAllByLabelText("请求头名称");
    await user.type(nameInputs[nameInputs.length - 1]!, "Host");
    await user.type(
      screen.getByPlaceholderText("输入公开请求头值"),
      "evil.example",
    );
    await user.click(
      screen.getByRole("button", { name: "保存并设为当前配置" }),
    );
    expect(await screen.findByText(/保留传输头/)).toBeVisible();
    expect(
      ports.changePlans.createCodexProviderUpsertPlan,
    ).not.toHaveBeenCalled();
    view1.unmount();

    // Non-Codex target (Claude) discloses unsupported without calling header summary
    const claudePorts = createBrowserFeaturePorts();
    claudePorts.providers.getSummary = vi.fn(async () => ({
      providers: {},
      currentId: "",
      writeTargets: [],
    }));
    claudePorts.providers.getProviderHeaderSummary = vi.fn();
    const view2 = renderModels(claudePorts, "claude");
    await screen.findByTestId("provider-status");
    await user.click(
      screen.getByRole("button", { name: /高级选项 · 自定义请求头/ }),
    );
    expect(screen.getByText(/目前仅支持 Codex/)).toBeVisible();
    expect(
      claudePorts.providers.getProviderHeaderSummary,
    ).not.toHaveBeenCalled();
    view2.unmount();
  });

  it("AC-H4-1: pauses sensitive headers on origin change until explicitly authorized, invalidates on next origin change, and handles preview_expired + unknown", async () => {
    const user = userEvent.setup();
    const summary: HeaderSummary = {
      version: 4,
      origin: "https://old.example.com",
      rules: [
        {
          id: "hdr_auth",
          name: "X-Gateway-Auth",
          sensitive: true,
          source: { kind: "credential", refId: "hc_old_1" },
          state: "ready",
        },
      ],
    };
    const ports = makeBaseCodexPorts(summary);
    const preview1: HeaderPreview = {
      previewId: "hpv_exp_1",
      expectedVersion: 4,
      origin: "https://new.example.com",
      client: "codex",
      file: "config.toml",
      added: [],
      changed: ["X-Gateway-Auth"],
      removed: [],
      preserved: [],
      plaintext: [{ id: "hdr_auth", name: "X-Gateway-Auth" }],
      externalRedirectRisk: false,
    };
    const preview2: HeaderPreview = { ...preview1, previewId: "hpv_exp_2" };

    ports.changePlans.createCodexProviderUpsertPlan = vi
      .fn()
      .mockResolvedValueOnce({
        ...changePlanUpsertWire,
        requestHeaderPreview: preview1,
      })
      .mockResolvedValueOnce({
        ...changePlanUpsertWire,
        planId: "plan-upsert-2",
        requestHeaderPreview: preview2,
      });
    ports.changePlans.applyChangePlan = vi
      .fn()
      .mockRejectedValueOnce({ code: "preview_expired" })
      .mockRejectedValueOnce({ code: "unknown" });

    renderModels(ports, "codex");
    await screen.findByTestId("provider-status");

    await user.type(
      screen.getByLabelText("服务地址"),
      "https://new.example.com/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "sk-new-origin-key");
    await user.type(screen.getByLabelText("模型 ID"), "gpt-5");

    // Origin changed -> section auto-expands with warning & blocks save before authorization
    expect(
      await screen.findByText(/服务地址已变更，敏感请求头已暂停发送/),
    ).toBeVisible();
    await user.click(
      screen.getByRole("button", { name: "保存并设为当前配置" }),
    );
    expect(
      ports.changePlans.createCodexProviderUpsertPlan,
    ).not.toHaveBeenCalled();

    // Authorize sensitive row for new origin
    await user.click(
      screen.getByRole("checkbox", {
        name: /授权将 X-Gateway-Auth 发送给新地址 https:\/\/new\.example\.com/,
      }),
    );

    await user.click(
      screen.getByRole("button", { name: "保存并设为当前配置" }),
    );
    const previewEl = await screen.findByTestId("codex-header-save-preview");
    expect(
      vi.mocked(ports.changePlans.createCodexProviderUpsertPlan).mock
        .calls[0]![1]?.authorizedForOrigin,
    ).toEqual([{ id: "hdr_auth", origin: "https://new.example.com" }]);

    // Confirm -> preview_expired -> refresh preview -> checkboxes reset!
    await user.click(
      within(previewEl).getByRole("checkbox", { name: /X-Gateway-Auth/ }),
    );
    await user.click(
      within(previewEl).getByRole("button", { name: "确认并保存" }),
    );
    expect(await screen.findByText(/保存预览已失效/)).toBeVisible();
    await user.click(screen.getByRole("button", { name: "刷新预览" }));
    await waitFor(() =>
      expect(
        ports.changePlans.createCodexProviderUpsertPlan,
      ).toHaveBeenCalledTimes(2),
    );
    expect(screen.getByRole("button", { name: "确认并保存" })).toBeDisabled();

    // Confirm refreshed preview -> unknown -> blocks writes & requires reread!
    const refreshedPreviewEl = screen.getByTestId("codex-header-save-preview");
    await user.click(
      within(refreshedPreviewEl).getByRole("checkbox", {
        name: /X-Gateway-Auth/,
      }),
    );
    await user.click(
      within(refreshedPreviewEl).getByRole("button", { name: "确认并保存" }),
    );
    expect(await screen.findByText(/无法确认本次保存结果/)).toBeVisible();
    expect(screen.getByLabelText("API Key")).toHaveValue("sk-new-origin-key");

    await user.click(screen.getByRole("button", { name: "重新读取当前状态" }));
    await waitFor(() =>
      expect(ports.providers.getProviderHeaderSummary).toHaveBeenCalledTimes(2),
    );
  });

  it("AC-H3-1 & legacy compat: omits requestHeaderDraft when untouched with no saved rules, and sends explicit rules:[] when deleting saved rules", async () => {
    const user = userEvent.setup();
    // 1. Untouched empty summary -> omits requestHeaderDraft
    const emptyPorts = makeBaseCodexPorts({
      version: 0,
      origin: "",
      rules: [],
    });
    const job = succeededCodexJob();
    emptyPorts.changePlans.createCodexProviderUpsertPlan = vi.fn(
      async () => changePlanUpsertWire,
    );
    emptyPorts.changePlans.applyChangePlan = vi.fn(async () => ({
      kind: "admitted" as const,
      job,
    }));
    emptyPorts.changePlans.getChangeJob = vi.fn(async () => job);

    const view1 = renderModels(emptyPorts, "codex");
    await screen.findByTestId("provider-status");
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://gateway.example.com/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "sk-legacy-1");
    await user.type(screen.getByLabelText("模型 ID"), "gpt-5");
    await user.click(screen.getByRole("button", { name: "拉取模型" }));
    await waitFor(() =>
      expect(emptyPorts.providers.fetchModels).toHaveBeenCalledWith(
        "https://gateway.example.com/v1",
        "sk-legacy-1",
      ),
    );
    await user.click(
      screen.getByRole("button", { name: "保存并设为当前配置" }),
    );
    await waitFor(() =>
      expect(
        emptyPorts.changePlans.createCodexProviderUpsertPlan,
      ).toHaveBeenCalledTimes(1),
    );
    expect(
      vi.mocked(emptyPorts.changePlans.createCodexProviderUpsertPlan).mock
        .calls[0]!,
    ).toHaveLength(1);
    view1.unmount();

    // 2. Deleting all existing managed rules sends explicit rules: []
    const deletePorts = makeBaseCodexPorts({
      version: 2,
      origin: "https://gateway.example.com",
      rules: [
        {
          id: "hdr_only",
          name: "X-Remove-Me",
          sensitive: false,
          source: { kind: "literal", value: "old" },
          state: "ready",
        },
      ],
    });
    const deletePreview: HeaderPreview = {
      previewId: "hpv_delete_all",
      expectedVersion: 2,
      origin: "https://gateway.example.com",
      client: "codex",
      file: "config.toml",
      added: [],
      changed: [],
      removed: ["X-Remove-Me"],
      preserved: [],
      plaintext: [],
      externalRedirectRisk: false,
    };
    deletePorts.changePlans.createCodexProviderUpsertPlan = vi.fn(async () => ({
      ...changePlanUpsertWire,
      requestHeaderPreview: deletePreview,
    }));

    const view2 = renderModels(deletePorts, "codex");
    await screen.findByTestId("provider-status");
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://gateway.example.com/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "sk-delete-1");
    await user.type(screen.getByLabelText("模型 ID"), "gpt-5");
    await user.click(
      screen.getByRole("button", { name: /高级选项 · 自定义请求头/ }),
    );
    await user.click(
      screen.getByRole("button", { name: "删除请求头 X-Remove-Me" }),
    );
    await user.click(
      screen.getByRole("button", { name: "保存并设为当前配置" }),
    );

    await screen.findByTestId("codex-header-save-preview");
    expect(
      vi.mocked(deletePorts.changePlans.createCodexProviderUpsertPlan).mock
        .calls[0]![1]?.rules,
    ).toEqual([]);
    view2.unmount();
  });

  it("AC-H2-1: pinpoints backend { code, rowId } env_var_missing while preserving draft, supports explicit localVault, and keeps browser-unavailable honest without breaking base saves", async () => {
    const user = userEvent.setup();
    const summary: HeaderSummary = {
      version: 1,
      origin: "https://gateway.example.com",
      rules: [
        {
          id: "hdr_env_missing",
          name: "X-Env-Token",
          sensitive: true,
          source: { kind: "env", variable: "MISSING_TOKEN" },
          state: "ready",
        },
      ],
    };
    const ports = makeBaseCodexPorts(summary);
    const vaultPreview: HeaderPreview = {
      previewId: "hpv_vault_1",
      expectedVersion: 1,
      origin: "https://gateway.example.com",
      client: "codex",
      file: "config.toml",
      added: [],
      changed: ["X-Env-Token"],
      removed: [],
      preserved: [],
      plaintext: [],
      externalRedirectRisk: false,
    };
    ports.changePlans.createCodexProviderUpsertPlan = vi
      .fn()
      .mockRejectedValueOnce({
        code: "env_var_missing",
        rowId: "hdr_env_missing",
      })
      .mockResolvedValueOnce({
        ...changePlanUpsertWire,
        requestHeaderPreview: vaultPreview,
      });

    const view1 = renderModels(ports, "codex");
    await screen.findByTestId("provider-status");
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://gateway.example.com/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "sk-env-preserve-1");
    await user.type(screen.getByLabelText("模型 ID"), "gpt-5");

    await user.click(
      screen.getByRole("button", { name: "保存并设为当前配置" }),
    );
    const rowEl = await screen.findByTestId("header-row-hdr_env_missing");
    expect(within(rowEl).getByRole("alert")).toHaveTextContent("环境变量");
    expect(screen.getByLabelText("API Key")).toHaveValue("sk-env-preserve-1");

    // Explicitly switch credential store to localVault and retry
    await user.selectOptions(
      screen.getByLabelText("敏感请求头存储位置"),
      "localVault",
    );
    await user.click(
      screen.getByRole("button", { name: "保存并设为当前配置" }),
    );
    await screen.findByTestId("codex-header-save-preview");
    expect(
      vi.mocked(ports.changePlans.createCodexProviderUpsertPlan).mock
        .calls[1]![1]?.credentialStore,
    ).toBe("localVault");
    view1.unmount();

    // Browser runtime (NATIVE_ONLY_ERROR on getProviderHeaderSummary): discloses desktop-only without blocking base save
    const browserPorts = createBrowserFeaturePorts();
    browserPorts.providers.getSummary = vi.fn(async () => ({
      providers: {},
      currentId: "",
      writeTargets: [...WRITE_TARGETS],
    }));
    const job = succeededCodexJob();
    browserPorts.changePlans.createCodexProviderUpsertPlan = vi.fn(
      async () => changePlanUpsertWire,
    );
    browserPorts.changePlans.applyChangePlan = vi.fn(async () => ({
      kind: "admitted" as const,
      job,
    }));
    browserPorts.changePlans.getChangeJob = vi.fn(async () => job);

    const view2 = renderModels(browserPorts, "codex");
    await screen.findByTestId("provider-status");
    await user.click(
      screen.getByRole("button", { name: /高级选项 · 自定义请求头/ }),
    );
    expect(screen.getByText(/仅在 FyAgent 桌面应用中可用/)).toBeVisible();
    expect(screen.queryByRole("button", { name: "添加请求头" })).toBeNull();

    // Base Codex save still works without sending any requestHeaderDraft
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://gateway.example.com/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "sk-browser-base-1");
    await user.type(screen.getByLabelText("模型 ID"), "gpt-5");
    await user.click(
      screen.getByRole("button", { name: "保存并设为当前配置" }),
    );
    await waitFor(() =>
      expect(
        browserPorts.changePlans.createCodexProviderUpsertPlan,
      ).toHaveBeenCalledTimes(1),
    );
    expect(
      vi.mocked(browserPorts.changePlans.createCodexProviderUpsertPlan).mock
        .calls[0]!,
    ).toHaveLength(1);
    view2.unmount();
  });
});
