import { QueryClient, useQueryClient } from "@tanstack/react-query";
import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { ModelsPage } from "@/pages/models/Page";
import { QUICK_SETUP_PROVIDER_IDS } from "@/pages/models/quickSetup";
import type { ChangeJobSnapshot } from "@/shared/features/change-plans";
import { resetUndoToastStore } from "@/shared/features/change-snapshots-ui/undoToastStore";
import { isLowercaseUuidV4 } from "@/shared/features/credential-vault";
import type { FeaturePorts } from "@/shared/features/ports";
import type {
  HeaderDraft,
  HeaderPreview,
  HeaderSummary,
} from "@/shared/features/provider-headers";
import { FeatureProvider } from "@/shared/features/provider";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { PersistentSurface } from "@/shared/ui/PersistentSurface";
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
  const page = (active: boolean) => (
    <MemoryRouter initialEntries={[`/models?target=${target}`]}>
      <TooltipProvider delayDuration={0} skipDelayDuration={0}>
        <FeatureProvider ports={ports}>
          <CaptureClient />
          <Routes>
            <Route
              path="/models"
              element={
                <PersistentSurface active={active}>
                  <ModelsPage />
                </PersistentSurface>
              }
            />
            <Route path="/auth" element={<div>账号与认证</div>} />
          </Routes>
        </FeatureProvider>
      </TooltipProvider>
    </MemoryRouter>
  );
  const view = render(page(true));
  return {
    ...view,
    setActive: (active: boolean) => view.rerender(page(active)),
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
  it.each(["transport", "running", "mismatch", "read-error"])(
    "protects Codex from a detached header approval (%s)",
    async (stage) => {
      const ports = makeBaseCodexPorts({
        version: 2,
        origin: "https://gateway.example.com",
        rules: [
          {
            id: "hdr_old",
            name: "X-Old",
            sensitive: false,
            source: { kind: "literal", value: "test" },
            state: "ready",
          },
        ],
      });
      const requestHeaderPreview: HeaderPreview = {
        previewId: "hpv_delete",
        expectedVersion: 2,
        origin: "https://gateway.example.com",
        client: "codex",
        file: "config.toml",
        added: [],
        changed: [],
        removed: ["X-Old"],
        preserved: [],
        plaintext: [],
        externalRedirectRisk: false,
      };
      ports.changePlans.createCodexProviderUpsertPlan = vi.fn(async () => ({
        ...changePlanUpsertWire,
        requestHeaderPreview,
      }));
      let release!: () => void;
      const gate = new Promise<void>((resolve) => {
        release = resolve;
      });
      const job = succeededCodexJob();
      ports.changePlans.applyChangePlan = vi.fn(async () => {
        if (stage !== "read-error") await gate;
        if (stage === "transport") throw new Error("disconnected");
        return {
          kind: "admitted" as const,
          job:
            stage === "running"
              ? {
                  ...job,
                  status: "running" as const,
                  resultCode: "running" as const,
                }
              : stage === "mismatch"
                ? { ...job, targetProviderId: "other" }
                : job,
        };
      });
      ports.changePlans.getChangeJob = vi.fn(async () => {
        await gate;
        if (stage === "running")
          return {
            ...job,
            status: "running" as const,
            resultCode: "running" as const,
          };
        if (stage === "mismatch") return job;
        throw new Error("read lost");
      });
      renderModels(ports);
      await screen.findByTestId("provider-status");
      for (const [label, value] of [
        ["服务地址", "https://gateway.example.com/v1"],
        ["API Key", "synthetic"],
        ["模型 ID", "model-a"],
      ] as const)
        fireEvent.change(screen.getByLabelText(label), { target: { value } });
      fireEvent.click(
        screen.getByRole("button", { name: /高级选项 · 自定义请求头/ }),
      );
      fireEvent.click(
        await screen.findByRole("button", { name: "删除请求头 X-Old" }),
      );
      fireEvent.click(
        screen.getByRole("button", { name: "保存并设为当前配置" }),
      );
      const confirm = await screen.findByRole("button", { name: "确认并保存" });
      await act(async () => {
        fireEvent.click(confirm);
      });
      expect(ports.changePlans.applyChangePlan).toHaveBeenCalledOnce();
      if (stage === "read-error")
        expect(ports.changePlans.getChangeJob).toHaveBeenCalledOnce();
      fireEvent.click(screen.getByTestId("model-target-claude"));
      await screen.findByRole("heading", { name: "Claude Code" });
      await act(async () => release());
      if (stage === "mismatch")
        expect(ports.changePlans.getChangeJob).not.toHaveBeenCalled();
      fireEvent.click(screen.getByTestId("model-target-codex"));
      await screen.findByTestId("provider-status");
      expect(
        screen.getByRole("button", { name: "暂时无法确认当前设置" }),
      ).toBeDisabled();
      expect(ports.changePlans.applyChangePlan).toHaveBeenCalledOnce();
    },
  );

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

  it("AC-H2-1 & H3-1: explains native draft failures without retrying or applying a plan", async () => {
    const user = userEvent.setup();
    const ports = makeBaseCodexPorts({
      version: 1,
      origin: "https://gateway.example.com",
      rules: [
        {
          id: "hdr_env",
          name: "X-Flags",
          sensitive: true,
          source: { kind: "env", variable: "FIXTURE_FLAGS" },
          state: "ready",
        },
      ],
    });
    vi.mocked(ports.providers.fetchModels).mockRejectedValueOnce(
      "environment_missing",
    );
    vi.mocked(ports.providers.probeCodexDraft).mockRejectedValueOnce(
      "environment_missing",
    );
    ports.changePlans.createCodexProviderUpsertPlan = vi
      .fn()
      .mockRejectedValueOnce({ code: "extension_conflict" })
      .mockRejectedValueOnce({ code: "external_conflict", rowId: "hdr_env" });
    ports.changePlans.applyChangePlan = vi.fn();
    renderModels(ports);
    await screen.findByTestId("provider-status");
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://gateway.example.com/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "fixture-preserved");
    await user.type(screen.getByLabelText("模型 ID"), "gpt-5");
    await user.click(screen.getByRole("button", { name: "拉取模型" }));
    expect(await screen.findByText("环境变量未定义")).toBeVisible();
    expect(screen.getByTestId("models-save-feedback")).toHaveFocus();
    expect(ports.providers.fetchModels).toHaveBeenCalledTimes(1);
    await user.click(screen.getByRole("button", { name: "试调当前草稿" }));
    expect(ports.providers.probeCodexDraft).not.toHaveBeenCalled();
    const probe = within(await screen.findByRole("dialog"));
    await user.click(probe.getByRole("button", { name: "确认发起试调" }));
    expect(await probe.findByText("环境变量未定义")).toBeVisible();
    expect(ports.providers.probeCodexDraft).toHaveBeenCalledTimes(1);
    await user.click(probe.getByRole("button", { name: "关闭" }));
    const save = () =>
      user.click(screen.getByRole("button", { name: "保存并设为当前配置" }));
    await save();
    expect(await screen.findByText("与内置生图扩展请求头冲突")).toBeVisible();
    expect(screen.getByTestId("models-save-feedback")).toHaveFocus();
    await save();
    expect(await screen.findByText("与现有请求头配置冲突")).toBeVisible();
    expect(screen.getByTestId("models-save-feedback")).toHaveFocus();
    expect(
      within(screen.getByTestId("header-row-hdr_env")).getByRole("alert"),
    ).toHaveTextContent("X-Flags");
    expect(screen.getByLabelText("API Key")).toHaveValue("fixture-preserved");
    expect(screen.getByDisplayValue("FIXTURE_FLAGS")).toBeVisible();
    expect(
      ports.changePlans.createCodexProviderUpsertPlan,
    ).toHaveBeenCalledTimes(2);
    expect(ports.changePlans.applyChangePlan).not.toHaveBeenCalled();
  });

  it("does not steal focus from an edit after a late header failure", async () => {
    const user = userEvent.setup();
    const ports = makeBaseCodexPorts({
      version: 1,
      origin: "https://gateway.example.com",
      rules: [],
    });
    let rejectFetch!: (reason: string) => void;
    vi.mocked(ports.providers.fetchModels).mockImplementationOnce(
      () =>
        new Promise((_, reject) => {
          rejectFetch = reject;
        }),
    );
    renderModels(ports);
    await screen.findByTestId("provider-status");
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://gateway.example.com/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "fixture-preserved");
    await user.click(screen.getByRole("button", { name: "拉取模型" }));
    const field = screen.getByLabelText("模型 ID");
    await user.click(field);
    rejectFetch("environment_missing");
    expect(await screen.findByText("环境变量未定义")).toBeVisible();
    expect(field).toHaveFocus();
  });

  it("AC-H2-1: pinpoints backend { code, rowId } environment_missing while preserving draft, supports explicit localVault, and keeps browser-unavailable honest without breaking base saves", async () => {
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
        code: "environment_missing",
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

describe("#506 temporary trials and local-only copies", () => {
  beforeEach(() => {
    resetUndoToastStore();
    localStorage.clear();
    sessionStorage.clear();
  });

  const TRIAL_REVISION = "6eaa7c4e-b7d4-4897-87f5-d2c60d7a1111";
  const AFTER_LOCK = "8eaa7c4e-b7d4-4897-87f5-d2c60d7a2222";

  async function trial(legacy = false) {
    const user = userEvent.setup();
    const ports = makeBaseCodexPorts({ version: 0, origin: "", rules: [] });
    ports.providers.getSummary = vi.fn(async () => ({
      providers: {},
      currentId: "",
      writeTargets: [...WRITE_TARGETS],
    }));
    const status: import("@/shared/features/credential-vault").CredentialVaultStatus =
      {
        native: "unavailable",
        vault: {
          state: "unlocked",
          revision: 4,
          epoch: 1,
          entries: 0,
          retryAfterSeconds: 0,
          idleSeconds: 900,
        },
        wrappingRevision: null,
        ...(legacy ? {} : { trialRevision: TRIAL_REVISION }),
        hasSession: false,
        connections: [],
        reset: null,
        pendingMigration: null,
      };
    ports.credentialVault.status = vi.fn(async () => ({
      ...status,
      vault: { ...status.vault },
      connections: [...status.connections],
    }));
    ports.credentialVault.perform = vi.fn(async (action) => {
      if (action.kind === "sessionOnly") status.hasSession = true;
      if (action.kind === "clearSession") status.hasSession = false;
      if (action.kind === "saveOnly") {
        status.connections.push({
          providerId: "local-" + action.operationId,
          name: action.request.name,
          storage: "localVault",
          canMigrate: false,
        });
      }
      return {
        ...status,
        vault: { ...status.vault },
        connections: [...status.connections],
      };
    });
    ports.changePlans.createCodexProviderUpsertPlan = vi.fn(
      async () => changePlanUpsertWire,
    );
    ports.changePlans.applyChangePlan = vi.fn();
    const view = renderModels(ports, "codex");
    await screen.findByTestId("provider-status");
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://gateway.example.com/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "trial-fixture-529");
    await user.type(screen.getByLabelText("模型 ID"), "gpt-5");
    return { user, ports, view, status };
  }

  it("reads a missing trial revision without submitting a key until another explicit click", async () => {
    const { user, ports, status } = await trial(true);
    status.trialRevision = TRIAL_REVISION;
    const tryOnce = () =>
      user.click(screen.getByRole("button", { name: "仅本次运行试用" }));
    await tryOnce();
    expect(ports.credentialVault.perform).not.toHaveBeenCalled();
    expect(ports.credentialVault.status).toHaveBeenCalledTimes(2);
    expect(screen.getByText(/试用状态已变化/)).toBeVisible();
    expect(screen.getByLabelText("API Key")).toHaveValue("trial-fixture-529");
    await tryOnce();
    expect(ports.credentialVault.perform).toHaveBeenCalledTimes(1);
    expect(ports.credentialVault.perform).toHaveBeenCalledWith(
      expect.objectContaining({
        kind: "sessionOnly",
        expectedTrialRevision: TRIAL_REVISION,
      }),
    );
    expect(screen.getByLabelText("API Key")).toHaveValue("");
  });

  it.each(["rejected", "replaced"] as const)(
    "does not silently retry or adopt a trial across a system lock (%s)",
    async (outcome) => {
      const { user, ports, status } = await trial();
      ports.credentialVault.perform = vi.fn(async (action) => {
        if (action.kind === "sessionOnly") {
          status.trialRevision = AFTER_LOCK;
          if (outcome === "rejected") throw new Error("stale");
          status.hasSession = true;
        }
        return { ...status };
      });
      await user.click(screen.getByRole("button", { name: "仅本次运行试用" }));
      const calls = vi
        .mocked(ports.credentialVault.perform)
        .mock.calls.map(([action]) => action);
      const start = calls[0]!;
      expect(start).toMatchObject({
        kind: "sessionOnly",
        expectedTrialRevision: TRIAL_REVISION,
      });
      if (start.kind !== "sessionOnly") throw new Error("Expected a trial");
      expect(calls).toEqual([
        start,
        { kind: "clearSession", expectedOperationId: start.operationId },
      ]);
      expect(screen.getByLabelText("API Key")).toHaveValue("trial-fixture-529");
      expect(screen.queryByTestId("codex-session-only-card")).toBeNull();
      expect(ports.credentialVault.status).toHaveBeenCalledTimes(1);
      expect(ports.providers.fetchModels).not.toHaveBeenCalled();
    },
  );

  it.each([false, true])(
    "clears a trial after a lost reply without touching another session (replaced=%s)",
    async (replaced) => {
      const { user, ports, view, status } = await trial();
      let owner: string | undefined;
      ports.credentialVault.perform = vi.fn(async (action) => {
        if (action.kind === "sessionOnly") {
          status.hasSession = true;
          owner = replaced ? SNAPSHOT_ID : action.operationId;
          throw new Error("synthetic-delivery-loss");
        }
        if (
          action.kind === "clearSession" &&
          (!action.expectedOperationId || action.expectedOperationId === owner)
        ) {
          status.hasSession = false;
        }
        return { ...status };
      });
      await user.click(
        await screen.findByRole("button", { name: "仅本次运行试用" }),
      );
      await screen.findByText(/未能启用仅本次运行/);
      expect(screen.getByLabelText("API Key")).toHaveValue("trial-fixture-529");
      expect(ports.changePlans.applyChangePlan).not.toHaveBeenCalled();
      view.unmount();
      expect(status.hasSession).toBe(replaced);
      const calls = vi
        .mocked(ports.credentialVault.perform)
        .mock.calls.map(([action]) => action);
      const start = calls[0]!;
      if (start.kind !== "sessionOnly") throw new Error("Expected a trial");
      expect(isLowercaseUuidV4(start.operationId)).toBe(true);
      expect(calls).toEqual([
        start,
        { kind: "clearSession", expectedOperationId: start.operationId },
      ]);
    },
  );

  it("retries failed owner-specific cleanup when the Codex panel becomes inactive", async () => {
    const { user, ports, status, view } = await trial();
    let attempts = 0;
    ports.credentialVault.perform = vi.fn(async (action) => {
      if (action.kind === "sessionOnly") {
        status.hasSession = true;
        throw new Error("synthetic-delivery-loss");
      }
      if (action.kind === "clearSession") {
        if (++attempts === 1) throw new Error("synthetic-cleanup-unavailable");
        status.hasSession = false;
      }
      return { ...status };
    });
    await user.click(
      await screen.findByRole("button", { name: "仅本次运行试用" }),
    );
    await screen.findByText(/未能启用仅本次运行/);
    expect(status.hasSession).toBe(true);
    expect(attempts).toBe(1);
    view.setActive(false);
    await waitFor(() => expect(status.hasSession).toBe(false));
    const [start] = vi.mocked(ports.credentialVault.perform).mock.calls[0]!;
    if (start.kind !== "sessionOnly") throw new Error("Expected a trial");
    expect(
      vi.mocked(ports.credentialVault.perform).mock.calls.slice(1),
    ).toEqual([
      [{ kind: "clearSession", expectedOperationId: start.operationId }],
      [{ kind: "clearSession", expectedOperationId: start.operationId }],
    ]);
  });

  it("keeps the local binding after native recovery and requires renewed consent on key edits", async () => {
    const user = userEvent.setup();
    const ports = makeBaseCodexPorts({ version: 0, origin: "", rules: [] });
    ports.credentialVault.status = vi.fn(async () => ({
      native: "ready" as const,
      vault: {
        state: "unlocked" as const,
        revision: 9,
        epoch: 1,
        entries: 1,
        retryAfterSeconds: 0,
        idleSeconds: 900,
      },
      wrappingRevision: null,
      hasSession: false,
      connections: [
        {
          providerId: QUICK_SETUP_PROVIDER_IDS.codex,
          name: "FyAgent Codex",
          storage: "localVault" as const,
          canMigrate: true,
        },
      ],
      reset: null,
      pendingMigration: null,
    }));
    ports.changePlans.createCodexProviderUpsertPlan = vi.fn(
      async () => changePlanUpsertWire,
    );
    ports.changePlans.applyChangePlan = vi.fn();
    const view = renderModels(ports);
    await screen.findByTestId("provider-status");
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://gateway.example.com/v1",
    );
    await user.type(screen.getByLabelText("模型 ID"), "gpt-5");
    await user.type(screen.getByLabelText("API Key"), "test-only-67");
    expect(screen.queryByText("系统凭据不可用")).toBeNull();
    expect(screen.queryByRole("button", { name: "重试系统钥匙串" })).toBeNull();
    expect(
      screen.getByRole("button", { name: "仅本次运行试用" }),
    ).toBeDisabled();
    const save = () =>
      screen.getByRole("button", { name: "保存并设为当前配置" });
    expect(save()).toBeDisabled();
    await user.click(screen.getByRole("button", { name: "使用本地加密仓" }));
    expect(
      screen.getByRole("button", { name: "仅保存到 FyAgent" }),
    ).toBeDisabled();
    const consent = () =>
      screen.getByRole("checkbox", {
        name: /允许 Codex 在本机配置文件中保存明文密钥/,
      });
    await user.click(consent());
    expect(save()).toBeEnabled();
    await user.type(screen.getByLabelText("API Key"), "-edited");
    expect(consent()).not.toBeChecked();
    expect(save()).toBeDisabled();
    await user.click(consent());
    view.setActive(false);
    view.setActive(true);
    await waitFor(() =>
      expect(ports.credentialVault.status).toHaveBeenCalledTimes(2),
    );
    expect(consent()).not.toBeChecked();
    expect(save()).toBeDisabled();
    await user.click(consent());
    await user.click(save());
    await waitFor(() =>
      expect(
        ports.changePlans.createCodexProviderUpsertPlan,
      ).toHaveBeenCalledWith(
        expect.objectContaining({ apiKey: "test-only-67-edited" }),
        undefined,
        { kind: "localVault", revision: 9, plaintextConfirmed: true },
      ),
    );
    expect(ports.changePlans.applyChangePlan).not.toHaveBeenCalled();
  });

  it("retains a cancelled draft, then removes the key from the field and cache for a trial", async () => {
    const { user, ports, view } = await trial();
    await user.click(
      await screen.findByRole("button", { name: "取消并保留草稿" }),
    );
    expect(ports.credentialVault.perform).not.toHaveBeenCalled();
    expect(screen.getByLabelText("API Key")).toHaveValue("trial-fixture-529");
    await user.click(screen.getByRole("button", { name: "选择密钥保存方式" }));
    await user.click(
      await screen.findByRole("button", { name: "仅本次运行试用" }),
    );
    await waitFor(() =>
      expect(screen.getByLabelText("API Key")).toHaveValue(""),
    );
    await user.click(screen.getByRole("button", { name: "拉取模型" }));
    expect(ports.providers.fetchModels).toHaveBeenCalledWith(
      "https://gateway.example.com/v1",
      "",
      { useSession: true },
    );
    expect(
      screen.getByRole("button", { name: "保存并设为当前配置" }),
    ).toBeDisabled();
    expect(
      ports.changePlans.createCodexProviderUpsertPlan,
    ).not.toHaveBeenCalled();
    assertSecretNotLeaked(view.getQueryClient(), "trial-fixture-529");
  });

  it("keeps a local copy without applying or writing the client's plaintext key", async () => {
    const { user, ports, view } = await trial();
    await user.click(
      await screen.findByRole("button", { name: "使用本地加密仓" }),
    );
    expect(
      screen.getByRole("button", { name: "保存并设为当前配置" }),
    ).toBeDisabled();
    await user.click(screen.getByRole("button", { name: "仅保存到 FyAgent" }));
    await screen.findByText(/已保存到 FyAgent，未更改 Codex/);
    expect(ports.credentialVault.perform).toHaveBeenCalledWith(
      expect.objectContaining({ kind: "saveOnly", revision: 4 }),
    );
    expect(screen.getByLabelText("API Key")).toHaveValue("");
    expect(screen.getByLabelText("服务地址")).toHaveValue(
      "https://gateway.example.com/v1",
    );
    expect(screen.getByLabelText("模型 ID")).toHaveValue("gpt-5");
    expect(
      ports.changePlans.createCodexProviderUpsertPlan,
    ).not.toHaveBeenCalled();
    expect(ports.changePlans.applyChangePlan).not.toHaveBeenCalled();
    assertSecretNotLeaked(view.getQueryClient(), "trial-fixture-529");
  });

  it("separates storage choice from permission to write a plaintext key", async () => {
    const { user, ports } = await trial();
    await user.click(
      await screen.findByRole("button", { name: "使用本地加密仓" }),
    );
    await user.click(
      screen.getByRole("checkbox", {
        name: /允许 Codex 在本机配置文件中保存明文密钥/,
      }),
    );
    await user.click(
      screen.getByRole("button", { name: "保存并设为当前配置" }),
    );
    await waitFor(() =>
      expect(
        ports.changePlans.createCodexProviderUpsertPlan,
      ).toHaveBeenCalledWith(
        expect.objectContaining({ apiKey: "trial-fixture-529" }),
        undefined,
        { kind: "localVault", revision: 4, plaintextConfirmed: true },
      ),
    );
    expect(ports.changePlans.applyChangePlan).not.toHaveBeenCalled();
  });

  it("reads vault status only on codex and keeps normal ready path untouched", async () => {
    const user = userEvent.setup();
    const claudePorts = createBrowserFeaturePorts();
    claudePorts.providers.getSummary = vi.fn(async () => ({
      providers: {},
      currentId: "",
      writeTargets: [],
    }));
    claudePorts.credentialVault.status = vi.fn();
    const claudeView = renderModels(claudePorts, "claude");
    await screen.findByTestId("provider-status");
    expect(claudePorts.credentialVault.status).not.toHaveBeenCalled();
    claudeView.unmount();

    const readyPorts = makeBaseCodexPorts({
      version: 0,
      origin: "",
      rules: [],
    });
    readyPorts.providers.getSummary = vi.fn(async () => ({
      providers: {},
      currentId: "",
      writeTargets: [...WRITE_TARGETS],
    }));
    readyPorts.credentialVault.status = vi.fn(async () => ({
      native: "ready" as const,
      vault: {
        state: "absent" as const,
        revision: 0,
        epoch: 0,
        entries: 0,
        retryAfterSeconds: 0,
        idleSeconds: 900,
      },
      wrappingRevision: 1,
      hasSession: false,
      connections: [],
      reset: null,
      pendingMigration: null,
    }));
    const job = succeededCodexJob();
    readyPorts.changePlans.createCodexProviderUpsertPlan = vi.fn(
      async () => changePlanUpsertWire,
    );
    readyPorts.changePlans.applyChangePlan = vi.fn(async () => ({
      kind: "admitted" as const,
      job,
    }));
    readyPorts.changePlans.getChangeJob = vi.fn(async () => job);

    const readyView = renderModels(readyPorts, "codex");
    await screen.findByTestId("provider-status");
    await waitFor(() =>
      expect(readyPorts.credentialVault.status).toHaveBeenCalledTimes(1),
    );
    expect(screen.queryByRole("button", { name: "取消并保留草稿" })).toBeNull();
    expect(
      screen.queryByRole("button", { name: "仅保存到 FyAgent" }),
    ).toBeNull();
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://gateway.example.com/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "sk-normal-ready-1");
    await user.type(screen.getByLabelText("模型 ID"), "gpt-5");
    await user.click(
      screen.getByRole("button", { name: "保存并设为当前配置" }),
    );
    await waitFor(() =>
      expect(
        readyPorts.changePlans.createCodexProviderUpsertPlan,
      ).toHaveBeenCalledTimes(1),
    );
    expect(
      vi.mocked(readyPorts.changePlans.createCodexProviderUpsertPlan).mock
        .calls[0]!,
    ).toHaveLength(1);
    readyView.unmount();
  });

  it("blocks bypass for native locked/denied/missing or native-bound connections, while allowing unlock and selection for localVault-bound connections", async () => {
    const user = userEvent.setup();

    for (const nativeState of ["locked", "denied", "missing"] as const) {
      const ports = makeBaseCodexPorts({ version: 0, origin: "", rules: [] });
      ports.providers.getSummary = vi.fn(async () => ({
        providers: {},
        currentId: "",
        writeTargets: [...WRITE_TARGETS],
      }));
      ports.credentialVault.status = vi.fn(async () => ({
        native: nativeState,
        vault: {
          state: "unlocked" as const,
          revision: 2,
          epoch: 1,
          entries: 0,
          retryAfterSeconds: 0,
          idleSeconds: 900,
        },
        wrappingRevision: null,
        hasSession: false,
        connections: [],
        reset: null,
        pendingMigration: null,
      }));
      const view = renderModels(ports, "codex");
      await screen.findByRole("button", { name: "重试系统钥匙串" });
      expect(
        screen.queryByRole("button", { name: /使用本地加密仓|创建本地加密仓/ }),
      ).toBeNull();
      expect(
        screen.queryByRole("button", { name: "仅本次运行试用" }),
      ).toBeNull();
      await user.type(
        screen.getByLabelText("服务地址"),
        "https://gateway.example.com/v1",
      );
      await user.type(screen.getByLabelText("API Key"), "sk-blocked");
      await user.type(screen.getByLabelText("模型 ID"), "gpt-5");
      expect(
        screen.getByRole("button", { name: "保存并设为当前配置" }),
      ).toBeDisabled();
      view.unmount();
    }

    // Bound to native keychain under unavailable -> cannot bypass
    const boundNativePorts = makeBaseCodexPorts({
      version: 0,
      origin: "",
      rules: [],
    });
    boundNativePorts.credentialVault.status = vi.fn(async () => ({
      native: "unavailable" as const,
      vault: {
        state: "unlocked" as const,
        revision: 3,
        epoch: 1,
        entries: 0,
        retryAfterSeconds: 0,
        idleSeconds: 900,
      },
      wrappingRevision: null,
      hasSession: false,
      connections: [
        {
          providerId: QUICK_SETUP_PROVIDER_IDS.codex,
          name: "FyAgent Codex",
          storage: "native" as const,
          canMigrate: false,
        },
      ],
      reset: null,
      pendingMigration: null,
    }));
    const boundNativeView = renderModels(boundNativePorts, "codex");
    await screen.findByText("保留已有凭据绑定");
    expect(screen.queryByRole("button", { name: "使用本地加密仓" })).toBeNull();
    expect(screen.queryByRole("button", { name: "仅本次运行试用" })).toBeNull();
    boundNativeView.unmount();

    // Bound to localVault (locked) -> can unlock and select localVault, but sessionOnly & saveOnly are disabled
    const boundVaultStatus: import("@/shared/features/credential-vault").CredentialVaultStatus =
      {
        native: "unavailable",
        vault: {
          state: "locked",
          revision: 6,
          epoch: 2,
          entries: 1,
          retryAfterSeconds: 0,
          idleSeconds: 900,
        },
        wrappingRevision: null,
        hasSession: false,
        connections: [
          {
            providerId: QUICK_SETUP_PROVIDER_IDS.codex,
            name: "FyAgent Codex",
            storage: "localVault",
            canMigrate: false,
          },
        ],
        reset: null,
        pendingMigration: null,
      };
    const boundLocalPorts = makeBaseCodexPorts({
      version: 0,
      origin: "",
      rules: [],
    });
    boundLocalPorts.credentialVault.status = vi.fn(async () => ({
      ...boundVaultStatus,
      vault: { ...boundVaultStatus.vault },
      connections: [...boundVaultStatus.connections],
    }));
    boundLocalPorts.credentialVault.perform = vi.fn(async (action) => {
      if (action.kind === "unlock") {
        boundVaultStatus.vault.state = "unlocked";
      }
      return {
        ...boundVaultStatus,
        vault: { ...boundVaultStatus.vault },
        connections: [...boundVaultStatus.connections],
      };
    });
    const boundLocalView = renderModels(boundLocalPorts, "codex");
    await screen.findByRole("button", { name: "解锁本地加密仓" });
    expect(
      screen.getByRole("button", { name: "仅本次运行试用" }),
    ).toBeDisabled();
    await user.type(screen.getByLabelText("主口令"), "correct-horse-battery");
    await user.click(screen.getByRole("button", { name: "解锁本地加密仓" }));
    await user.click(
      await screen.findByRole("button", { name: "使用本地加密仓" }),
    );
    expect(
      screen.getByRole("button", { name: "仅保存到 FyAgent" }),
    ).toBeDisabled();
    expect(
      screen.getByRole("button", { name: "保存并设为当前配置" }),
    ).toBeDisabled();
    boundLocalView.unmount();
  });

  it("supports sessionOnly probeCodexDraft, disables checkModel, clears session on URL/key/leave changes, and fences late responses", async () => {
    const { user, ports, view } = await trial();

    // Start sessionOnly
    await user.click(
      await screen.findByRole("button", { name: "仅本次运行试用" }),
    );
    await waitFor(() =>
      expect(screen.getByLabelText("API Key")).toHaveValue(""),
    );

    // checkModel ("测试连通") and save are disabled
    expect(screen.getByRole("button", { name: "测试连通" })).toBeDisabled();
    expect(
      screen.getByRole("button", { name: "保存并设为当前配置" }),
    ).toBeDisabled();

    // probeCodexDraft uses apiKey:"" and useSession:true
    await user.click(
      screen.getByRole("button", { name: /高级选项 · 自定义请求头/ }),
    );
    await user.click(screen.getByRole("button", { name: "试调当前草稿" }));
    await user.click(screen.getByRole("button", { name: "确认发起试调" }));
    await waitFor(() =>
      expect(ports.providers.probeCodexDraft).toHaveBeenCalledWith(
        expect.objectContaining({
          baseUrl: "https://gateway.example.com/v1",
          apiKey: "",
          modelId: "gpt-5",
          useSession: true,
        }),
      ),
    );
    await user.click(screen.getByRole("button", { name: "关闭" }));

    // Late fetchModels response after changing baseUrl must NOT cross-contaminate
    let resolveLateFetch!: (value: Array<{ id: string }>) => void;
    ports.providers.fetchModels = vi.fn(
      () =>
        new Promise<Array<{ id: string }>>((resolve) => {
          resolveLateFetch = resolve;
        }),
    );
    await user.click(screen.getByRole("button", { name: "拉取模型" }));
    await waitFor(() =>
      expect(ports.providers.fetchModels).toHaveBeenCalledTimes(1),
    );

    // Changing baseUrl immediately clears session
    await user.type(screen.getByLabelText("服务地址"), "/extra");
    await waitFor(() =>
      expect(ports.credentialVault.perform).toHaveBeenCalledWith({
        kind: "clearSession",
        expectedOperationId: expect.any(String),
      }),
    );

    resolveLateFetch([{ id: "stale-model-from-old-session" }]);
    await waitFor(() =>
      expect(screen.queryByText("stale-model-from-old-session")).toBeNull(),
    );

    // Unmount while sessionOnly is active also clears session
    await user.clear(screen.getByLabelText("服务地址"));
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://gateway.example.com/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "trial-second-key-99");
    await user.click(
      await screen.findByRole("button", { name: "仅本次运行试用" }),
    );
    await waitFor(() =>
      expect(screen.getByLabelText("API Key")).toHaveValue(""),
    );
    const clearCallsBeforeUnmount = vi
      .mocked(ports.credentialVault.perform)
      .mock.calls.filter(([arg]) => arg.kind === "clearSession").length;
    view.unmount();
    await waitFor(() =>
      expect(
        vi
          .mocked(ports.credentialVault.perform)
          .mock.calls.filter(([arg]) => arg.kind === "clearSession").length,
      ).toBe(clearCallsBeforeUnmount + 1),
    );
  });

  it("does not clear key if sessionOnly returns hasSession:false, and validates URL/key strictly", async () => {
    const user = userEvent.setup();
    const ports = makeBaseCodexPorts({ version: 0, origin: "", rules: [] });
    ports.providers.getSummary = vi.fn(async () => ({
      providers: {},
      currentId: "",
      writeTargets: [...WRITE_TARGETS],
    }));
    const status: import("@/shared/features/credential-vault").CredentialVaultStatus =
      {
        native: "unavailable",
        vault: {
          state: "unlocked",
          revision: 4,
          epoch: 1,
          entries: 0,
          retryAfterSeconds: 0,
          idleSeconds: 900,
        },
        wrappingRevision: null,
        trialRevision: TRIAL_REVISION,
        hasSession: false,
        connections: [],
        reset: null,
        pendingMigration: null,
      };
    ports.credentialVault.status = vi.fn(async () => ({ ...status }));
    ports.credentialVault.perform = vi.fn(async () => ({
      ...status,
      hasSession: false,
    }));

    const view = renderModels(ports, "codex");
    await screen.findByRole("button", { name: "仅本次运行试用" });

    // Invalid URL -> blocks before perform
    await user.type(screen.getByLabelText("服务地址"), "ftp://invalid.example");
    await user.type(screen.getByLabelText("API Key"), "sk-stay-1");
    await user.click(screen.getByRole("button", { name: "仅本次运行试用" }));
    expect(ports.credentialVault.perform).not.toHaveBeenCalled();

    // Valid URL + key, but host responds with hasSession:false -> key MUST remain
    await user.clear(screen.getByLabelText("服务地址"));
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://gateway.example.com/v1",
    );
    await user.click(screen.getByRole("button", { name: "仅本次运行试用" }));
    await screen.findByText(/未能启用仅本次运行/);
    expect(screen.getByLabelText("API Key")).toHaveValue("sk-stay-1");
    view.unmount();
  });

  it("handles saveOnly exception via single status readback without blind resend, and disables saveOnly when headers exist", async () => {
    const { user, ports, status } = await trial();

    // Adding a header draft disables saveOnly
    await user.click(
      await screen.findByRole("button", { name: "使用本地加密仓" }),
    );
    await user.click(
      screen.getByRole("button", { name: /高级选项 · 自定义请求头/ }),
    );
    await user.click(screen.getByRole("button", { name: "添加请求头" }));
    expect(
      screen.getByRole("button", { name: "仅保存到 FyAgent" }),
    ).toBeDisabled();

    // Remove the header row -> saveOnly re-enabled
    await user.click(screen.getByRole("button", { name: /删除请求头/ }));
    expect(
      screen.getByRole("button", { name: "仅保存到 FyAgent" }),
    ).toBeEnabled();

    // Case 1: saveOnly throws after backend actually persisted -> single status() confirms without resending
    ports.credentialVault.perform = vi.fn(async (action) => {
      if (action.kind === "saveOnly") {
        status.connections.push({
          providerId: "local-" + action.operationId,
          name: action.request.name,
          storage: "localVault",
          canMigrate: false,
        });
      }
      throw new Error("IPC_TIMEOUT_RAW_SECRET_PATH");
    });
    const statusCallsBefore = vi.mocked(ports.credentialVault.status).mock.calls
      .length;
    await user.click(screen.getByRole("button", { name: "仅保存到 FyAgent" }));
    await screen.findByText(/已保存到 FyAgent，未更改 Codex/);
    expect(ports.credentialVault.perform).toHaveBeenCalledTimes(1);
    expect(vi.mocked(ports.credentialVault.status).mock.calls.length).toBe(
      statusCallsBefore + 1,
    );
    expect(screen.getByLabelText("API Key")).toHaveValue("");

    // Case 2: saveOnly throws and backend did NOT persist -> keeps key & shows closed error copy
    await user.type(screen.getByLabelText("API Key"), "sk-keep-on-fail-77");
    ports.credentialVault.perform = vi.fn(async () => {
      throw new Error("storage");
    });
    await user.click(screen.getByRole("button", { name: "仅保存到 FyAgent" }));
    await screen.findByText(/无法读写本地加密仓/);
    expect(ports.credentialVault.perform).toHaveBeenCalledTimes(1);
    expect(screen.getByLabelText("API Key")).toHaveValue("sk-keep-on-fail-77");
    expect(document.body.textContent ?? "").not.toContain(
      "IPC_TIMEOUT_RAW_SECRET_PATH",
    );
  });

  it("clears plaintext confirmation on sensitive draft edits and keeps storage intent across preview refresh and plan regeneration", async () => {
    const { user, ports } = await trial();
    await user.click(
      await screen.findByRole("button", { name: "使用本地加密仓" }),
    );
    const consentBox = screen.getByRole("checkbox", {
      name: /允许 Codex 在本机配置文件中保存明文密钥/,
    });
    await user.click(consentBox);
    expect(consentBox).toBeChecked();

    // Editing API key clears plaintext confirmation and disables save
    await user.type(screen.getByLabelText("API Key"), "x");
    expect(consentBox).not.toBeChecked();
    expect(
      screen.getByRole("button", { name: "保存并设为当前配置" }),
    ).toBeDisabled();

    // Re-confirm, edit baseUrl -> clears plaintext confirmation again
    await user.click(consentBox);
    expect(consentBox).toBeChecked();
    await user.type(screen.getByLabelText("服务地址"), "/v2");
    expect(consentBox).not.toBeChecked();

    // Re-confirm -> create plan -> apply returns stale -> regenerate keeps storage intent!
    await user.click(consentBox);
    ports.changePlans.applyChangePlan = vi.fn(async () => ({
      kind: "rejected" as const,
      errorCode: "stale" as const,
    }));
    await user.click(
      screen.getByRole("button", { name: "保存并设为当前配置" }),
    );
    const applyBtn = await screen.findByRole("button", { name: "应用更改" });
    await user.click(applyBtn);
    const regenBtn = await screen.findByRole("button", {
      name: "重新生成预览",
    });
    await user.click(regenBtn);
    await waitFor(() =>
      expect(
        ports.changePlans.createCodexProviderUpsertPlan,
      ).toHaveBeenCalledTimes(2),
    );
    expect(
      vi.mocked(ports.changePlans.createCodexProviderUpsertPlan).mock.calls[1],
    ).toEqual([
      expect.objectContaining({ apiKey: "trial-fixture-529x" }),
      undefined,
      { kind: "localVault", revision: 4, plaintextConfirmed: true },
    ]);
  });

  it("preserves storage intent on header preview refresh and clears orphaned late sessionOnly responses", async () => {
    const { user, ports, status } = await trial();

    // 1. Late sessionOnly resolving after baseUrl changed -> must call clearSession and keep user's new key
    type VaultStatus =
      import("@/shared/features/credential-vault").CredentialVaultStatus;
    let resolveLateSession!: (value: VaultStatus) => void;
    ports.credentialVault.perform = vi.fn((action): Promise<VaultStatus> => {
      if (action.kind === "sessionOnly") {
        return new Promise<VaultStatus>((resolve) => {
          resolveLateSession = resolve;
        });
      }
      if (action.kind === "clearSession") status.hasSession = false;
      return Promise.resolve({
        ...status,
        vault: { ...status.vault },
        connections: [...status.connections],
      });
    });

    await user.click(
      await screen.findByRole("button", { name: "仅本次运行试用" }),
    );
    await waitFor(() =>
      expect(ports.credentialVault.perform).toHaveBeenCalledWith(
        expect.objectContaining({ kind: "sessionOnly" }),
      ),
    );
    await user.type(screen.getByLabelText("服务地址"), "/changed");
    await user.clear(screen.getByLabelText("API Key"));
    await user.type(screen.getByLabelText("API Key"), "fresh-key-after-edit");

    resolveLateSession({
      ...status,
      hasSession: true,
      vault: { ...status.vault },
      connections: [...status.connections],
    });
    await waitFor(() =>
      expect(ports.credentialVault.perform).toHaveBeenCalledWith({
        kind: "clearSession",
        expectedOperationId: expect.any(String),
      }),
    );
    expect(screen.getByLabelText("API Key")).toHaveValue(
      "fresh-key-after-edit",
    );

    // 2. With custom headers + localVault + plaintext consent, refreshing header preview keeps 3rd arg storage intent
    const headerPreview: HeaderPreview = {
      previewId: "hpv_local_1",
      expectedVersion: 0,
      origin: "https://gateway.example.com",
      client: "codex",
      file: "config.toml",
      added: ["X-Team"],
      changed: [],
      removed: [],
      preserved: [],
      plaintext: [],
      externalRedirectRisk: false,
    };
    ports.changePlans.createCodexProviderUpsertPlan = vi
      .fn()
      .mockResolvedValueOnce({
        ...changePlanUpsertWire,
        requestHeaderPreview: headerPreview,
      })
      .mockResolvedValueOnce({
        ...changePlanUpsertWire,
        planId: "plan-upsert-2",
        requestHeaderPreview: { ...headerPreview, previewId: "hpv_local_2" },
      });
    ports.changePlans.applyChangePlan = vi
      .fn()
      .mockRejectedValueOnce({ code: "preview_expired" });

    await user.click(
      screen.getByRole("button", { name: /高级选项 · 自定义请求头/ }),
    );
    await user.click(screen.getByRole("button", { name: "添加请求头" }));
    const nameInputs = screen.getAllByLabelText("请求头名称");
    await user.type(nameInputs[nameInputs.length - 1]!, "X-Team");
    await user.type(screen.getByPlaceholderText("输入公开请求头值"), "team-z");

    await user.click(
      await screen.findByRole("button", { name: "使用本地加密仓" }),
    );
    await user.click(
      screen.getByRole("checkbox", {
        name: /允许 Codex 在本机配置文件中保存明文密钥/,
      }),
    );
    await user.click(
      screen.getByRole("button", { name: "保存并设为当前配置" }),
    );
    const previewEl = await screen.findByTestId("codex-header-save-preview");
    await user.click(
      within(previewEl).getByRole("button", { name: "确认并保存" }),
    );
    await user.click(await screen.findByRole("button", { name: "刷新预览" }));
    await waitFor(() =>
      expect(
        ports.changePlans.createCodexProviderUpsertPlan,
      ).toHaveBeenCalledTimes(2),
    );
    expect(
      vi.mocked(ports.changePlans.createCodexProviderUpsertPlan).mock.calls[1],
    ).toEqual([
      expect.objectContaining({ apiKey: "fresh-key-after-edit" }),
      expect.objectContaining({ rules: expect.any(Array) }),
      { kind: "localVault", revision: 4, plaintextConfirmed: true },
    ]);
  });

  it("supports create -> unlock -> select localVault, sessionOnly fetchModels with header draft, and clearing session on end/key edit", async () => {
    const user = userEvent.setup();
    const ports = makeBaseCodexPorts({ version: 0, origin: "", rules: [] });
    ports.providers.getSummary = vi.fn(async () => ({
      providers: {},
      currentId: "",
      writeTargets: [...WRITE_TARGETS],
    }));
    const status: import("@/shared/features/credential-vault").CredentialVaultStatus =
      {
        native: "unavailable",
        vault: {
          state: "absent",
          revision: 0,
          epoch: 0,
          entries: 0,
          retryAfterSeconds: 0,
          idleSeconds: 900,
        },
        wrappingRevision: null,
        trialRevision: TRIAL_REVISION,
        hasSession: false,
        connections: [],
        reset: null,
        pendingMigration: null,
      };
    ports.credentialVault.status = vi.fn(async () => ({
      ...status,
      vault: { ...status.vault },
      connections: [...status.connections],
    }));
    ports.credentialVault.perform = vi.fn(async (action) => {
      if (action.kind === "create") {
        status.vault.state = "locked";
        status.vault.revision = 1;
        status.vault.epoch = 1;
      } else if (action.kind === "unlock") {
        status.vault.state = "unlocked";
      } else if (action.kind === "sessionOnly") {
        status.hasSession = true;
      } else if (action.kind === "clearSession") {
        status.hasSession = false;
      }
      return {
        ...status,
        vault: { ...status.vault },
        connections: [...status.connections],
      };
    });

    const view = renderModels(ports, "codex");
    await screen.findByTestId("provider-status");
    await user.type(
      screen.getByLabelText("服务地址"),
      "https://gateway.example.com/v1",
    );
    await user.type(screen.getByLabelText("API Key"), "sk-session-header-1");
    await user.type(screen.getByLabelText("模型 ID"), "gpt-5");

    // 1. sessionOnly + header draft sends useSession:true and requestHeaderDraft to fetchModels
    await user.click(
      screen.getByRole("button", { name: /高级选项 · 自定义请求头/ }),
    );
    await user.click(screen.getByRole("button", { name: "添加请求头" }));
    const nameInputs = screen.getAllByLabelText("请求头名称");
    await user.type(nameInputs[nameInputs.length - 1]!, "X-Session-Tag");
    await user.type(screen.getByPlaceholderText("输入公开请求头值"), "alpha");

    await user.click(
      await screen.findByRole("button", { name: "仅本次运行试用" }),
    );
    await waitFor(() =>
      expect(screen.getByLabelText("API Key")).toHaveValue(""),
    );
    await user.click(screen.getByRole("button", { name: "拉取模型" }));
    expect(ports.providers.fetchModels).toHaveBeenCalledWith(
      "https://gateway.example.com/v1",
      "",
      expect.objectContaining({
        useSession: true,
        requestHeaderDraft: expect.objectContaining({
          rules: expect.arrayContaining([
            expect.objectContaining({ name: "X-Session-Tag" }),
          ]),
        }),
      }),
    );

    // 2. Typing a new API key exits sessionOnly and calls clearSession while keeping the typed key
    await user.type(screen.getByLabelText("API Key"), "sk-replacement");
    await waitFor(() =>
      expect(ports.credentialVault.perform).toHaveBeenCalledWith({
        kind: "clearSession",
        expectedOperationId: expect.any(String),
      }),
    );
    expect(screen.getByLabelText("API Key")).toHaveValue("sk-replacement");

    // 3. Create local vault -> locked -> unlock -> select localVault
    await user.click(
      await screen.findByRole("button", { name: "创建本地加密仓" }),
    );
    await user.type(screen.getByLabelText("主口令"), "correct-horse-battery");
    await user.type(
      screen.getByLabelText("确认主口令"),
      "correct-horse-battery",
    );
    await user.click(screen.getByRole("checkbox", { name: /无法找回/ }));
    await user.click(
      screen.getByRole("button", { name: "确认创建本地加密仓" }),
    );
    await screen.findByRole("button", { name: "解锁本地加密仓" });
    await user.type(screen.getByLabelText("主口令"), "correct-horse-battery");
    await user.click(screen.getByRole("button", { name: "解锁本地加密仓" }));
    await user.click(
      await screen.findByRole("button", { name: "使用本地加密仓" }),
    );
    expect(
      screen.getByRole("checkbox", {
        name: /允许 Codex 在本机配置文件中保存明文密钥/,
      }),
    ).not.toBeChecked();
    view.unmount();
  });
});
