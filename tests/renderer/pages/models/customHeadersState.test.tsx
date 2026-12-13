import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";

import { CodexSavePlanWorkspace } from "@/pages/models/apply/CodexSavePlanWorkspace";
import { CodexDraftProbeDialog } from "@/pages/models/CodexDraftProbeDialog";
import { CodexHeaderSavePreview } from "@/pages/models/CodexHeaderSavePreview";
import { CustomHeadersSection } from "@/pages/models/CustomHeadersSection";
import {
  buildHeaderDraft,
  createEmptyHeaderRow,
  describeHeaderError,
  editableRowsFromSummary,
  getOriginAuthorizationState,
  isRowSensitive,
  switchHeaderRowSource,
  updateHeaderRowName,
  validateEditableHeaderRows,
  type EditableHeaderRow,
} from "@/pages/models/customHeadersState";
import {
  parseHeaderError,
  MAX_HEADER_RULES,
  MAX_HEADER_VALUE_BYTES,
  type HeaderDraft,
  type HeaderPreview,
  type HeaderSummary,
} from "@/shared/features/provider-headers";
import { FeatureProvider } from "@/shared/features/provider";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { changePlanUpsertWire } from "../../fixtures/changePlans";

const SUMMARY: HeaderSummary = {
  version: 3,
  origin: "https://old.gateway.example",
  rules: [
    {
      id: "hdr_public",
      name: "X-Team-Id",
      sensitive: false,
      source: { kind: "literal", value: "team-a" },
      state: "ready",
    },
    {
      id: "hdr_secret",
      name: "X-Gateway-Auth",
      sensitive: true,
      source: { kind: "credential", refId: "hc_stored_01" },
      state: "ready",
    },
    {
      id: "hdr_env",
      name: "CF-Access-Client-Id",
      sensitive: false,
      source: { kind: "env", variable: "CF_CLIENT_ID" },
      state: "ready",
    },
  ],
};

const PREVIEW_WITH_PLAINTEXT: HeaderPreview = {
  previewId: "hpv_preview_01",
  expectedVersion: 3,
  origin: "https://old.gateway.example",
  client: "codex",
  file: "config.toml",
  added: ["X-New-Flag"],
  changed: ["X-Gateway-Auth"],
  removed: ["X-Old-Tag"],
  preserved: ["X-Handwritten-Keep"],
  plaintext: [
    { id: "hdr_secret", name: "X-Gateway-Auth" },
    { id: "hdr_token", name: "X-Secondary-Token" },
  ],
  externalRedirectRisk: true,
};

describe("#502 customHeadersState pure logic", () => {
  it("generates stable ASCII row IDs independent of array index", () => {
    const r1 = createEmptyHeaderRow([]);
    const r2 = createEmptyHeaderRow([r1.id]);
    expect(r1.id).toMatch(/^[A-Za-z0-9_-]{1,80}$/u);
    expect(r2.id).toMatch(/^[A-Za-z0-9_-]{1,80}$/u);
    expect(r1.id).not.toBe(r2.id);
    expect(r1.id).not.toBe("0");
    expect(r2.id).not.toBe("1");
  });

  it("blocks RFC 7230 invalid names, control chars, reserved headers, case-insensitive duplicates, auth conflicts, >64 rows, and >2480 bytes (AC-H1-2)", () => {
    const rows: EditableHeaderRow[] = [
      {
        ...createEmptyHeaderRow([]),
        id: "r_ctrl",
        name: "X-Bad",
        value: "ok\r\nEvil: 1",
      },
      {
        ...createEmptyHeaderRow([]),
        id: "r_reserved",
        name: "Transfer-Encoding",
        value: "chunked",
      },
      {
        ...createEmptyHeaderRow([]),
        id: "r_auth",
        name: "Authorization",
        value: "Bearer x",
      },
      {
        ...createEmptyHeaderRow([]),
        id: "r_dup1",
        name: "X-Team-Id",
        value: "a",
      },
      {
        ...createEmptyHeaderRow([]),
        id: "r_dup2",
        name: "x-team-id",
        value: "b",
      },
      {
        ...createEmptyHeaderRow([]),
        id: "r_long",
        name: "X-Long",
        value: "a".repeat(MAX_HEADER_VALUE_BYTES + 1),
      },
      {
        ...createEmptyHeaderRow([]),
        id: "r_env_bad",
        name: "X-Env",
        sourceKind: "env",
        variable: "1BAD-VAR",
      },
    ];

    const result = validateEditableHeaderRows(rows, {
      savedOrigin: "",
      currentBaseUrl: "https://api.example.com/v1",
      authorizedByRowId: {},
    });
    expect(result.ok).toBe(false);
    if (result.ok) return;
    expect(result.rowErrors.r_ctrl?.value).toContain("控制字符");
    expect(result.rowErrors.r_reserved?.name).toContain("保留");
    expect(result.rowErrors.r_auth?.name).toContain("API Key");
    expect(result.rowErrors.r_dup1?.name).toContain("重复");
    expect(result.rowErrors.r_dup2?.name).toContain("重复");
    expect(result.rowErrors.r_long?.value).toContain("2480");
    expect(result.rowErrors.r_env_bad?.value).toContain("环境变量");

    const tooMany = Array.from({ length: MAX_HEADER_RULES + 1 }, (_, i) => ({
      ...createEmptyHeaderRow([]),
      id: `row_${i}`,
      name: `X-Row-${i}`,
      value: "v",
    }));
    const limitResult = validateEditableHeaderRows(tooMany, {
      savedOrigin: "",
      currentBaseUrl: "https://api.example.com/v1",
      authorizedByRowId: {},
    });
    expect(limitResult.ok).toBe(false);
    if (!limitResult.ok) {
      expect(limitResult.summaryError).toContain("64");
    }
  });

  it("detaches credential refId when header name changes and prevents fabricating refIds", () => {
    const rows = editableRowsFromSummary(SUMMARY);
    const secretRow = rows[1]!;
    expect(secretRow.sourceKind).toBe("credential");
    expect(secretRow.refId).toBe("hc_stored_01");
    expect(isRowSensitive(secretRow)).toBe(true);

    const renamed = updateHeaderRowName(secretRow, "X-Other-Auth");
    expect(renamed.sourceKind).toBe("literal");
    expect(renamed.refId).toBe("");
    expect(renamed.boundRefId).toBeNull();
    expect(renamed.userMarkedSensitive).toBe(true);

    // Cannot switch back to credential after renaming
    const tryRestore = switchHeaderRowSource(renamed, "credential");
    expect(tryRestore.sourceKind).toBe("literal");
  });

  it("pauses sensitive rows on origin change, clears authorizations when origin changes again, and flags HTTPS downgrade (AC-H4-1)", () => {
    const rows = editableRowsFromSummary(SUMMARY);

    const changed = getOriginAuthorizationState(
      rows,
      SUMMARY.origin,
      "https://new.gateway.example:8443/v1",
      {},
    );
    expect(changed.originChanged).toBe(true);
    expect(changed.currentOrigin).toBe("https://new.gateway.example:8443");
    expect(changed.requiredRowIds).toEqual(["hdr_secret"]);
    expect(changed.pendingRowIds).toEqual(["hdr_secret"]);
    expect(changed.isHttpsDowngrade).toBe(false);

    const authorizedForSecond = getOriginAuthorizationState(
      rows,
      SUMMARY.origin,
      "https://new.gateway.example:8443/v1",
      { hdr_secret: "https://new.gateway.example:8443" },
    );
    expect(authorizedForSecond.pendingRowIds).toEqual([]);
    expect(authorizedForSecond.authorizedForOrigin).toEqual([
      { id: "hdr_secret", origin: "https://new.gateway.example:8443" },
    ]);

    // Switching again to a third HTTP origin invalidates the second authorization and flags downgrade
    const thirdDowngrade = getOriginAuthorizationState(
      rows,
      SUMMARY.origin,
      "http://third.gateway.example/v1",
      { hdr_secret: "https://new.gateway.example:8443" },
    );
    expect(thirdDowngrade.pendingRowIds).toEqual(["hdr_secret"]);
    expect(thirdDowngrade.authorizedForOrigin).toEqual([]);
    expect(thirdDowngrade.isHttpsDowngrade).toBe(true);
  });

  it("omits credentialStore by default (native) and only includes localVault when explicitly chosen", () => {
    const rows = editableRowsFromSummary(SUMMARY);
    const defaultDraft = buildHeaderDraft({
      providerId: "fyagent-v2-quick-setup-codex",
      expectedVersion: SUMMARY.version,
      rows,
      authorizedForOrigin: [],
      credentialStore: "native",
    });
    expect(defaultDraft.credentialStore).toBeUndefined();

    const vaultDraft = buildHeaderDraft({
      providerId: "fyagent-v2-quick-setup-codex",
      expectedVersion: SUMMARY.version,
      rows,
      authorizedForOrigin: [],
      credentialStore: "localVault",
    });
    expect(vaultDraft.credentialStore).toBe("localVault");
  });

  it.each([
    ["environment_missing", "环境变量未定义"],
    ["env_var_missing", "环境变量未定义"],
    ["missing_env_var", "环境变量未定义"],
    ["invalid_environment", "环境变量名无效"],
    ["credential_missing", "关联凭据缺失"],
    ["credential_denied", "无权读取关联凭据"],
    ["unsupported_client", "当前客户端暂不支持自定义请求头"],
    ["extension_conflict", "与内置生图扩展请求头冲突"],
    ["legacy_extension_conflict", "与内置生图扩展请求头冲突"],
    ["external_conflict", "与现有请求头配置冲突"],
    ["external_header_conflict", "与外部手写请求头重名"],
  ])(
    "maps native header failure %s without echoing the response",
    (code, title) => {
      for (const input of [
        code,
        new Error(code),
        { code },
        { code, rowId: "hdr_1" },
      ]) {
        const result = parseHeaderError(input);
        expect(result?.code).toBe(code);
        expect(describeHeaderError(result!).title).toBe(title);
      }
      expect(parseHeaderError({ code, message: "raw-fixture" })).toBeNull();
      expect(parseHeaderError(code + " raw-fixture")).toBeNull();
    },
  );

  it("maps closed header errors to plain Chinese copy with accurate recovery actions", () => {
    expect(
      describeHeaderError({ code: "origin_confirmation_required" }).action,
    ).toBe("authorize_origin");
    expect(describeHeaderError({ code: "preview_expired" }).action).toBe(
      "refresh_preview",
    );
    expect(describeHeaderError({ code: "stale" }).action).toBe(
      "refresh_preview",
    );
    expect(describeHeaderError({ code: "unknown" }).action).toBe(
      "recheck_state",
    );
    expect(describeHeaderError({ code: "credential_locked" }).action).toBe(
      "retry_credentials",
    );
    expect(describeHeaderError({ code: "unsupported_client" }).title).toContain(
      "暂不支持",
    );
  });
});

describe("#502 CodexHeaderSavePreview & CodexSavePlanWorkspace", () => {
  const draft: HeaderDraft = {
    target: "codex",
    providerId: "fyagent-v2-quick-setup-codex",
    expectedVersion: 3,
    rules: [
      {
        id: "hdr_secret",
        name: "X-Gateway-Auth",
        source: { kind: "literal", value: "top-secret-never-render" },
        userMarkedSensitive: true,
      },
    ],
  };

  it("shows added/changed/removed/preserved keys without secrets, requires per-item plaintext + redirect confirmation, and resets on previewId change", async () => {
    const user = userEvent.setup();
    const onConfirm = vi.fn();
    const onDismiss = vi.fn();
    const onRefresh = vi.fn();

    const { rerender } = render(
      <CodexHeaderSavePreview
        key={PREVIEW_WITH_PLAINTEXT.previewId}
        plan={{
          ...changePlanUpsertWire,
          requestHeaderPreview: PREVIEW_WITH_PLAINTEXT,
        }}
        preview={PREVIEW_WITH_PLAINTEXT}
        draft={draft}
        busy={false}
        error={null}
        onConfirm={onConfirm}
        onRefresh={onRefresh}
        onRecheckUnknown={vi.fn()}
        onDismiss={onDismiss}
      />,
    );

    expect(screen.getByText("X-New-Flag")).toBeVisible();
    expect(screen.getByText("X-Old-Tag")).toBeVisible();
    expect(screen.getByText("X-Handwritten-Keep")).toBeVisible();
    expect(screen.getAllByText(/config\.toml/).length).toBeGreaterThan(0);
    expect(document.body.textContent ?? "").not.toContain(
      "top-secret-never-render",
    );

    const confirmBtn = screen.getByRole("button", { name: "确认并保存" });
    expect(confirmBtn).toBeDisabled();

    // Check first plaintext item -> still disabled
    await user.click(screen.getByRole("checkbox", { name: /X-Gateway-Auth/ }));
    expect(confirmBtn).toBeDisabled();

    // Check second plaintext item -> still disabled because externalRedirectRisk is true
    await user.click(
      screen.getByRole("checkbox", { name: /X-Secondary-Token/ }),
    );
    expect(confirmBtn).toBeDisabled();

    // Check external redirect risk -> now enabled!
    await user.click(screen.getByRole("checkbox", { name: /跨域/ }));
    expect(confirmBtn).toBeEnabled();

    await user.click(confirmBtn);
    expect(onConfirm).toHaveBeenCalledTimes(1);
    const approval = onConfirm.mock.calls[0]![0];
    expect(approval.previewId).toBe("hpv_preview_01");
    expect(approval.operationId).toMatch(
      /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/u,
    );
    expect(approval.plaintextConfirmedIds).toEqual(["hdr_secret", "hdr_token"]);
    expect(approval.externalRedirectRiskConfirmed).toBe(true);

    // Rerender with a fresh previewId -> confirmations MUST reset!
    const refreshedPreview: HeaderPreview = {
      ...PREVIEW_WITH_PLAINTEXT,
      previewId: "hpv_preview_02",
    };
    rerender(
      <CodexHeaderSavePreview
        key={refreshedPreview.previewId}
        plan={{
          ...changePlanUpsertWire,
          planId: "plan-upsert-2",
          requestHeaderPreview: refreshedPreview,
        }}
        preview={refreshedPreview}
        draft={draft}
        busy={false}
        error={null}
        onConfirm={onConfirm}
        onRefresh={onRefresh}
        onRecheckUnknown={vi.fn()}
        onDismiss={onDismiss}
      />,
    );

    expect(screen.getByRole("button", { name: "确认并保存" })).toBeDisabled();
  });

  it("routes CodexSavePlanWorkspace to header preview when requestHeaderPreview exists and handles stale/unknown states", async () => {
    const user = userEvent.setup();
    const ports = createBrowserFeaturePorts();
    const onRefresh = vi.fn();
    const onRecheck = vi.fn();

    const { rerender } = render(
      <FeatureProvider ports={ports}>
        <CodexSavePlanWorkspace
          active
          request={{
            name: "Gateway",
            baseUrl: "https://old.gateway.example/v1",
            apiKey: "sk-test",
            modelId: "gpt-5",
          }}
          requestHeaderDraft={draft}
          plan={{
            ...changePlanUpsertWire,
            requestHeaderPreview: PREVIEW_WITH_PLAINTEXT,
          }}
          previewError={null}
          headerApplyError={{ code: "preview_expired" }}
          onRefreshHeaderPreview={onRefresh}
          onConfirmWithHeaderApproval={vi.fn()}
          onRecheckUnknownHeaders={onRecheck}
          onPlanChange={vi.fn()}
          onTerminal={vi.fn()}
          onDismiss={vi.fn()}
        />
      </FeatureProvider>,
    );

    expect(screen.getByText(/保存预览已失效/)).toBeVisible();
    await user.click(screen.getByRole("button", { name: "刷新预览" }));
    expect(onRefresh).toHaveBeenCalledTimes(1);

    rerender(
      <FeatureProvider ports={ports}>
        <CodexSavePlanWorkspace
          active
          request={{
            name: "Gateway",
            baseUrl: "https://old.gateway.example/v1",
            apiKey: "sk-test",
            modelId: "gpt-5",
          }}
          requestHeaderDraft={draft}
          plan={{
            ...changePlanUpsertWire,
            requestHeaderPreview: PREVIEW_WITH_PLAINTEXT,
          }}
          previewError={null}
          headerApplyError={{ code: "unknown" }}
          onRefreshHeaderPreview={onRefresh}
          onConfirmWithHeaderApproval={vi.fn()}
          onRecheckUnknownHeaders={onRecheck}
          onPlanChange={vi.fn()}
          onTerminal={vi.fn()}
          onDismiss={vi.fn()}
        />
      </FeatureProvider>,
    );

    expect(screen.getByText(/无法确认本次保存结果/)).toBeVisible();
    const history = vi.fn(async () => ({ items: [], nextBeforePlanId: null }));
    ports.changePlans.readChangePlanReceipts = history;
    await user.click(screen.getByRole("button", { name: "查看本次结果" }));
    expect(await screen.findByText(/暂未找到这次记录/)).toBeVisible();
    expect(history).toHaveBeenCalledWith({
      operation: "codex_provider_upsert_and_switch",
      planId: changePlanUpsertWire.planId,
    });
    expect(onRecheck).not.toHaveBeenCalled();
    await user.keyboard("{Escape}");
    await user.click(screen.getByRole("button", { name: "重新读取当前状态" }));
    expect(onRecheck).toHaveBeenCalledTimes(1);
  });
});

describe("#502 CodexDraftProbeDialog & CustomHeadersSection disclosures", () => {
  it("never auto-probes on open and invokes probe only after explicit manual confirmation without exposing secret values", async () => {
    const user = userEvent.setup();
    const onProbe = vi.fn(async () => ({
      category: "ok" as const,
      ok: true,
      latencyMs: 65,
      httpStatus: 200,
      message: "端点有效响应",
      verifiedAtMs: 1_700_000_000_000,
      verificationStage: "endpoint_verified" as const,
    }));

    const rows: EditableHeaderRow[] = [
      {
        ...createEmptyHeaderRow([]),
        id: "hdr_sec",
        name: "X-Gateway-Auth",
        value: "secret-literal-9988",
        userMarkedSensitive: true,
      },
    ];

    render(
      <CodexDraftProbeDialog
        baseUrl="https://gateway.example.com/v1"
        modelId="gpt-5"
        protocolLabel="OpenAI Responses"
        rows={rows}
        disabled={false}
        onPrepare={() => true}
        onProbe={onProbe}
      />,
    );

    expect(onProbe).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", { name: "试调当前草稿" }));
    expect(onProbe).not.toHaveBeenCalled();
    expect(screen.getByText(/X-Gateway-Auth/)).toBeVisible();
    expect(document.body.textContent ?? "").not.toContain(
      "secret-literal-9988",
    );

    await user.click(screen.getByRole("button", { name: "确认发起试调" }));
    await waitFor(() => expect(onProbe).toHaveBeenCalledTimes(1));
    expect(await screen.findByText(/仅本次草稿试调，尚未保存/)).toBeVisible();
  });

  it("explicitly discloses non-Codex unsupported clients and browser-unavailable state without faking capability", () => {
    const { rerender } = render(
      <CustomHeadersSection
        app="claude"
        baseUrl="https://api.anthropic.com"
        rows={[]}
        summaryOrigin=""
        loadState="idle"
        loadError={null}
        rowErrors={{}}
        summaryError={null}
        authorizedByRowId={{}}
        credentialStore="native"
        disabled={false}
        onAddRow={vi.fn()}
        onUpdateRow={vi.fn()}
        onRemoveRow={vi.fn()}
        onToggleOriginAuth={vi.fn()}
        onCredentialStoreChange={vi.fn()}
        onReload={vi.fn()}
        onRetryCredentials={vi.fn()}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: /自定义请求头/ }));
    expect(screen.getByText(/目前仅支持 Codex/)).toBeVisible();
    expect(screen.queryByRole("button", { name: "添加请求头" })).toBeNull();

    rerender(
      <CustomHeadersSection
        app="codex"
        baseUrl="https://gateway.example.com/v1"
        rows={[]}
        summaryOrigin=""
        loadState="native_only"
        loadError={null}
        rowErrors={{}}
        summaryError={null}
        authorizedByRowId={{}}
        credentialStore="native"
        disabled={false}
        onAddRow={vi.fn()}
        onUpdateRow={vi.fn()}
        onRemoveRow={vi.fn()}
        onToggleOriginAuth={vi.fn()}
        onCredentialStoreChange={vi.fn()}
        onReload={vi.fn()}
        onRetryCredentials={vi.fn()}
      />,
    );

    expect(screen.getByText(/仅在 FyAgent 桌面应用中可用/)).toBeVisible();
    expect(screen.queryByRole("button", { name: "添加请求头" })).toBeNull();
  });
});
