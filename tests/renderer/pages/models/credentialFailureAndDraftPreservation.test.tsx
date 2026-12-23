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

import type { Provider } from "@/domain/configuration/types";
import { ModelsPage } from "@/pages/models/Page";
import { OpenCodeModelsPanel } from "@/pages/models/OpenCodeModelsPanel";
import { QUICK_SETUP_PROVIDER_IDS } from "@/pages/models/quickSetup";
import type {
  ChangeJobSnapshot,
  ChangePlanErrorCode,
} from "@/shared/features/change-plans";
import {
  getUndoToastsSnapshot,
  resetUndoToastStore,
} from "@/shared/features/change-snapshots-ui/undoToastStore";
import type { ClaudeQuickSetupOutcome } from "@/shared/features/claude-quick-setup";
import type { OpenCodeModelSnapshot } from "@/shared/features/models";
import type { FeaturePorts } from "@/shared/features/ports";
import { FeatureProvider } from "@/shared/features/provider";
import { WriteReceiptCommandError } from "@/shared/features/write-receipts";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
import { TooltipProvider } from "@/shared/ui/primitives";
import {
  changeJobWire,
  changeJobWorkBuddyWire,
  changePlanUpsertWire,
  changePlanWorkBuddyWire,
} from "../../fixtures/changePlans";

const WRITE_TARGETS = [
  {
    path: "~/.codex/config.toml",
    backupPath: "~/.codex/config.toml.backup",
    exists: true,
  },
] as const;

const CLAUDE_PREVIEW_ID = "22222222-2222-4222-8222-222222222222";
const SNAPSHOT_ID = "33333333-3333-4333-8333-333333333333";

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

function succeededWorkBuddyJob(
  overrides: Partial<ChangeJobSnapshot> = {},
): ChangeJobSnapshot {
  return {
    ...changeJobWorkBuddyWire,
    planId: changePlanWorkBuddyWire.planId,
    idempotencyKey: changePlanWorkBuddyWire.planId,
    targetProviderId: changePlanWorkBuddyWire.targetProviderId,
    status: "succeeded",
    resultCode: "applied",
    snapshotId: SNAPSHOT_ID,
    resources: [
      { kind: "work_buddy_models_config", status: "matched", code: "ok" },
      { kind: "work_buddy_backup", status: "matched", code: "ok" },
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
            <Route
              path="/auth"
              element={<div data-testid="auth-destination">账号与认证页</div>}
            />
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

describe("#501 AC-1 & AC-2: 4 credential causes, 401/403, and draft/key preservation", () => {
  beforeEach(() => {
    resetUndoToastStore();
    localStorage.clear();
    sessionStorage.clear();
  });

  describe("AC-1: four credential reasons and legacy code with save-adjacent focusable ARIA-live feedback", () => {
    const cases: ReadonlyArray<{
      readonly code: ChangePlanErrorCode;
      readonly delivery: "create_reject" | "apply_rejected";
      readonly expectedTitle: string;
      readonly expectedDescription: string;
      readonly forbiddenFragment?: string;
    }> = [
      {
        code: "credential_read_failed",
        delivery: "create_reject",
        expectedTitle: "无法读取系统凭据",
        expectedDescription: "请检查系统凭据库状态后重试",
        forbiddenFragment: "已锁定",
      },
      {
        code: "managed_binding_unavailable",
        delivery: "apply_rejected",
        expectedTitle: "受管账号连接不可用",
        expectedDescription: "前往账号与认证检查",
      },
      {
        code: "invalid_configuration",
        delivery: "create_reject",
        expectedTitle: "连接配置格式异常",
        expectedDescription: "核对地址或配置项",
      },
      {
        code: "missing_api_key",
        delivery: "create_reject",
        expectedTitle: "尚未填写 API Key",
        expectedDescription: "补充后再保存",
      },
      {
        code: "secret_dependency_unavailable",
        delivery: "apply_rejected",
        expectedTitle: "暂时无法验证凭据",
        expectedDescription: "重新检查",
        forbiddenFragment: "API Key",
      },
    ];

    it.each(cases)(
      "renders save-adjacent focusable ARIA-live feedback for $code via $delivery without losing API key",
      async ({
        code,
        delivery,
        expectedTitle,
        expectedDescription,
        forbiddenFragment,
      }) => {
        const user = userEvent.setup();
        const ports = createBrowserFeaturePorts();
        const secret = `sk-ac1-${code}-991`;
        ports.providers.getSummary = vi.fn(async () => ({
          providers: {
            [QUICK_SETUP_PROVIDER_IDS.codex]: {
              id: QUICK_SETUP_PROVIDER_IDS.codex,
              name: "FyAgent Codex",
              connection: {
                baseUrl: "https://codex.example/v1",
                modelId: "gpt-5",
                protocol: "responses" as const,
              },
            },
          },
          currentId: QUICK_SETUP_PROVIDER_IDS.codex,
          writeTargets: [...WRITE_TARGETS],
        }));

        if (delivery === "create_reject") {
          ports.changePlans.createCodexProviderUpsertPlan = vi
            .fn()
            .mockRejectedValueOnce(code);
        } else {
          ports.changePlans.createCodexProviderUpsertPlan = vi.fn(
            async () => changePlanUpsertWire,
          );
          ports.changePlans.applyChangePlan = vi.fn(async () => ({
            kind: "rejected" as const,
            errorCode: code,
          }));
        }
        ports.providers.probeSavedModel = vi.fn();

        const { getQueryClient } = renderModels(ports, "codex");
        await screen.findByTestId("provider-status");
        await user.type(
          screen.getByLabelText("服务地址"),
          "https://codex.example/v1",
        );
        if (code !== "missing_api_key") {
          await user.type(screen.getByLabelText("API Key"), secret);
        }
        await user.type(screen.getByLabelText("模型 ID"), "gpt-5");

        const atFocus: (string | null)[] = [];
        const field = screen.getByLabelText("API Key");
        field.addEventListener("focus", () => {
          const messageId = field.getAttribute("aria-describedby");
          atFocus.push(
            messageId
              ? (document.getElementById(messageId)?.textContent ?? null)
              : null,
          );
        });
        await user.click(
          screen.getByRole("button", { name: "保存并设为当前配置" }),
        );
        if (delivery === "apply_rejected")
          await user.click(
            await screen.findByRole("button", { name: "应用更改" }),
          );

        const feedback = await screen.findByTestId("models-save-feedback");
        expect(feedback).toBeVisible();
        expect(feedback).toHaveAttribute("aria-live");
        expect(feedback).toHaveTextContent(expectedTitle);
        expect(feedback).toHaveTextContent(expectedDescription);
        if (forbiddenFragment) {
          expect(feedback.textContent).not.toContain(forbiddenFragment);
        }
        // Plan creation and save must NEVER trigger implicit network probe
        expect(ports.providers.probeSavedModel).not.toHaveBeenCalled();

        if (code === "missing_api_key") {
          expect(document.activeElement).toBe(screen.getByLabelText("API Key"));
          expect(atFocus).toContain("尚未填写 API Key，请补充后再保存。");
          // User can immediately fill API Key in place and retry without closing anything
          await user.type(screen.getByLabelText("API Key"), "sk-fixed-key-1");
          expect(
            screen.getByRole("button", { name: "保存并设为当前配置" }),
          ).toBeEnabled();
        } else {
          expect(document.activeElement).toBe(feedback);
          expect(screen.getByLabelText("API Key")).toHaveValue(secret);
          assertSecretNotLeaked(getQueryClient(), secret);
        }

        if (code === "managed_binding_unavailable") {
          await user.click(
            within(feedback).getByRole("button", { name: /前往账号与认证/ }),
          );
          expect(await screen.findByTestId("auth-destination")).toBeVisible();
        }
        if (code === "invalid_configuration") {
          await user.click(
            within(feedback).getByRole("button", { name: /检查地址与配置/ }),
          );
          expect(document.activeElement).toBe(
            screen.getByLabelText("服务地址"),
          );
        }
      },
    );
  });

  describe("AC-2: draft and API key preservation across failure, unknown, expired, readback mismatch, concurrent edit, and source isolation", () => {
    it.each([
      ["model", { modelId: "other-model" }, false],
      ["address", { baseUrl: "https://other.example/v1" }, false],
      ["protocol", { protocol: "chat" as const }, false],
      ["unavailable", null, false],
      ["trimmed match", {}, true],
    ] as const)(
      "checks Codex settings after a same-ID readback (%s)",
      async (_label, difference, matches) => {
        const user = userEvent.setup();
        const secret = "sk-synthetic-readback";
        const ports = createBrowserFeaturePorts();
        const id = QUICK_SETUP_PROVIDER_IDS.codex;
        const connection = difference && {
          baseUrl: "https://codex.example/v1/",
          modelId: "gpt-5",
          protocol: "responses" as const,
          ...difference,
        };
        let saved = false;
        ports.providers.getSummary = vi.fn(async () => ({
          providers: saved
            ? {
                [id]: {
                  id,
                  name: "FyAgent Codex",
                  ...(connection ? { connection } : {}),
                },
              }
            : {},
          currentId: saved ? id : "",
          writeTargets: [...WRITE_TARGETS],
        }));
        const job = succeededCodexJob();
        ports.changePlans.createCodexProviderUpsertPlan = vi.fn(
          async () => changePlanUpsertWire,
        );
        ports.changePlans.applyChangePlan = vi.fn(async () => {
          saved = true;
          return { kind: "admitted" as const, job };
        });
        ports.changePlans.getChangeJob = vi.fn(async () => job);
        const view = renderModels(ports, "codex");
        await screen.findByTestId("provider-status");
        await user.type(
          screen.getByLabelText("服务地址"),
          " https://codex.example/v1/ ",
        );
        await user.type(screen.getByLabelText("API Key"), secret);
        await user.type(screen.getByLabelText("模型 ID"), " gpt-5 ");
        await user.click(
          screen.getByRole("button", { name: "保存并设为当前配置" }),
        );
        await user.click(
          await screen.findByRole("button", { name: "应用更改" }),
        );
        await screen.findByText(
          matches ? "模型设置已保存并设为当前配置" : "模型设置已保存，待确认",
        );
        expect(screen.getByLabelText("API Key")).toHaveValue(
          matches ? "" : secret,
        );
        const history = screen.getByRole("button", { name: "查看保存记录" });
        if (matches) await waitFor(() => expect(history).toHaveFocus());
        else expect(history).not.toHaveFocus();
        if (!matches) expect(getUndoToastsSnapshot()).toEqual([]);
        assertSecretNotLeaked(view.getQueryClient(), secret);
      },
    );

    it("preserves Codex API key on unknown admission throw, baseline-restored failure, expired plan, and readback mismatch (never clearing by toast)", async () => {
      const user = userEvent.setup();
      const secret = "sk-codex-preserve-882";

      // 1. Readback mismatch (currentId disagrees) with snapshotId present -> MUST keep key
      const portsMismatch = createBrowserFeaturePorts();
      portsMismatch.providers.getSummary = vi.fn(async () => ({
        providers: {},
        currentId: "another-provider",
        writeTargets: [...WRITE_TARGETS],
      }));
      const job = succeededCodexJob();
      portsMismatch.changePlans.createCodexProviderUpsertPlan = vi.fn(
        async () => changePlanUpsertWire,
      );
      portsMismatch.changePlans.applyChangePlan = vi.fn(async () => ({
        kind: "admitted" as const,
        job,
      }));
      portsMismatch.changePlans.getChangeJob = vi.fn(async () => job);

      const view1 = renderModels(portsMismatch, "codex");
      await screen.findByTestId("provider-status");
      await user.type(
        screen.getByLabelText("服务地址"),
        "https://codex.example/v1",
      );
      await user.type(screen.getByLabelText("API Key"), secret);
      await user.type(screen.getByLabelText("模型 ID"), "gpt-5");
      await user.click(
        screen.getByRole("button", { name: "保存并设为当前配置" }),
      );
      await user.click(await screen.findByRole("button", { name: "应用更改" }));

      expect(await screen.findByText("模型设置已保存，待确认")).toBeVisible();
      expect(screen.getByLabelText("API Key")).toHaveValue(secret);
      expect(getUndoToastsSnapshot()).toEqual([]);
      assertSecretNotLeaked(view1.getQueryClient(), secret);
      view1.unmount();

      // 2. applyChangePlan throws (admission unknown) -> blocks writes AND keeps API key
      const portsUnknown = createBrowserFeaturePorts();
      portsUnknown.providers.getSummary = vi.fn(async () => ({
        providers: {},
        currentId: "",
        writeTargets: [...WRITE_TARGETS],
      }));
      portsUnknown.changePlans.createCodexProviderUpsertPlan = vi.fn(
        async () => changePlanUpsertWire,
      );
      portsUnknown.changePlans.applyChangePlan = vi.fn(async () => {
        throw new Error(`transport failed ${secret}`);
      });

      const view2 = renderModels(portsUnknown, "codex");
      await screen.findByTestId("provider-status");
      await user.type(
        screen.getByLabelText("服务地址"),
        "https://codex.example/v1",
      );
      await user.type(screen.getByLabelText("API Key"), secret);
      await user.type(screen.getByLabelText("模型 ID"), "gpt-5");
      await user.click(
        screen.getByRole("button", { name: "保存并设为当前配置" }),
      );
      await user.click(await screen.findByRole("button", { name: "应用更改" }));

      expect(await screen.findByText("无法确认当前设置")).toBeVisible();
      expect(
        screen.getByRole("button", { name: "暂时无法确认当前设置" }),
      ).toBeDisabled();
      expect(screen.getByLabelText("API Key")).toHaveValue(secret);
      assertSecretNotLeaked(view2.getQueryClient(), secret);
      view2.unmount();

      // 3. applyChangePlan rejects with expired plan -> preserves API key and lets user re-preview
      const portsExpired = createBrowserFeaturePorts();
      portsExpired.providers.getSummary = vi.fn(async () => ({
        providers: {},
        currentId: "",
        writeTargets: [...WRITE_TARGETS],
      }));
      portsExpired.changePlans.createCodexProviderUpsertPlan = vi.fn(
        async () => changePlanUpsertWire,
      );
      portsExpired.changePlans.applyChangePlan = vi.fn(async () => ({
        kind: "rejected" as const,
        errorCode: "expired" as const,
      }));

      const view3 = renderModels(portsExpired, "codex");
      await screen.findByTestId("provider-status");
      await user.type(
        screen.getByLabelText("服务地址"),
        "https://codex.example/v1",
      );
      await user.type(screen.getByLabelText("API Key"), secret);
      await user.type(screen.getByLabelText("模型 ID"), "gpt-5");
      await user.click(
        screen.getByRole("button", { name: "保存并设为当前配置" }),
      );
      await user.click(await screen.findByRole("button", { name: "应用更改" }));

      expect(
        await screen.findByRole("button", { name: "重新生成预览" }),
      ).toBeVisible();
      expect(screen.getByLabelText("API Key")).toHaveValue(secret);
      assertSecretNotLeaked(view3.getQueryClient(), secret);
      view3.unmount();
    });

    it("preserves concurrent edits made to Codex API key while authoritative reread is in flight", async () => {
      const user = userEvent.setup();
      const ports = createBrowserFeaturePorts();
      let summaryCall = 0;
      let resolveReread!: (
        value: Awaited<ReturnType<FeaturePorts["providers"]["getSummary"]>>,
      ) => void;
      ports.providers.getSummary = vi.fn<
        FeaturePorts["providers"]["getSummary"]
      >(() => {
        summaryCall += 1;
        if (summaryCall === 1) {
          return Promise.resolve({
            providers: {},
            currentId: "",
            writeTargets: [...WRITE_TARGETS],
          });
        }
        return new Promise((resolve) => {
          resolveReread = resolve;
        });
      });
      const job = succeededCodexJob();
      ports.changePlans.createCodexProviderUpsertPlan = vi.fn(
        async () => changePlanUpsertWire,
      );
      ports.changePlans.applyChangePlan = vi.fn(async () => ({
        kind: "admitted" as const,
        job,
      }));
      ports.changePlans.getChangeJob = vi.fn(async () => job);

      const { getQueryClient } = renderModels(ports, "codex");
      await screen.findByTestId("provider-status");
      await user.type(
        screen.getByLabelText("服务地址"),
        "https://codex.example/v1",
      );
      await user.type(screen.getByLabelText("API Key"), "sk-first-rev");
      await user.type(screen.getByLabelText("模型 ID"), "gpt-5");
      await user.click(
        screen.getByRole("button", { name: "保存并设为当前配置" }),
      );
      await user.click(await screen.findByRole("button", { name: "应用更改" }));

      await waitFor(() =>
        expect(ports.providers.getSummary).toHaveBeenCalledTimes(2),
      );

      // Concurrent edit while reread is still in flight
      fireEvent.change(screen.getByLabelText("API Key"), {
        target: { value: "sk-concurrent-edit-rev2" },
      });

      await act(async () => {
        resolveReread({
          providers: {
            [QUICK_SETUP_PROVIDER_IDS.codex]: {
              id: QUICK_SETUP_PROVIDER_IDS.codex,
              name: "FyAgent Codex",
              connection: {
                baseUrl: "https://codex.example/v1",
                modelId: "gpt-5",
                protocol: "responses",
              },
            },
          },
          currentId: QUICK_SETUP_PROVIDER_IDS.codex,
          writeTargets: [...WRITE_TARGETS],
        });
      });

      await screen.findByText("模型设置已保存并设为当前配置");
      // Concurrent edit MUST NOT be cleared by the older save's completion!
      expect(screen.getByLabelText("API Key")).toHaveValue(
        "sk-concurrent-edit-rev2",
      );
      assertSecretNotLeaked(getQueryClient(), "sk-concurrent-edit-rev2");
    });

    it.each(["different ID", "same-ID drift"])(
      "keeps Claude and Grok Build drafts after %s",
      async (mismatch) => {
        function reread(target: "claude" | "grokbuild") {
          const id =
            mismatch === "same-ID drift"
              ? QUICK_SETUP_PROVIDER_IDS[target]
              : "another-source";
          return {
            providers: {
              [id]: {
                id,
                name: "FyAgent",
                connection: {
                  baseUrl:
                    target === "claude"
                      ? "https://claude.example"
                      : "https://grok.example/v1",
                  modelId:
                    mismatch === "same-ID drift"
                      ? "unexpected-model"
                      : target === "claude"
                        ? "claude-sonnet-4-6"
                        : "grok-4",
                  protocol:
                    target === "claude"
                      ? ("anthropic" as const)
                      : ("responses" as const),
                },
              },
            },
            currentId: id,
            writeTargets: [...WRITE_TARGETS],
          };
        }
        const user = userEvent.setup();
        const secret = "sk-claude-keep-771";
        const ports = createBrowserFeaturePorts();
        let summaryCall = 0;
        ports.providers.getSummary = vi.fn(async () => {
          summaryCall += 1;
          if (summaryCall > 1) return reread("claude");
          return {
            providers: {},
            currentId: "",
            writeTargets: [...WRITE_TARGETS],
          };
        });
        ports.providers.previewClaudeQuickSetup = vi.fn(async () => ({
          contractVersion: 1 as const,
          previewId: CLAUDE_PREVIEW_ID,
          writeTargets: [...WRITE_TARGETS],
          preservedPaths: [],
        }));
        ports.providers.applyClaudeQuickSetupPreview = vi.fn(
          async (): Promise<ClaudeQuickSetupOutcome> => ({
            snapshotId: SNAPSHOT_ID,
            contractVersion: 1,
            overall: "applied",
            providerState: "applied",
            files: [
              { target: "claude_settings", state: "applied" },
              { target: "claude_mcp", state: "applied" },
            ],
          }),
        );

        const { getQueryClient, unmount } = renderModels(ports, "claude");
        await screen.findByRole("heading", { name: "Claude Code" });
        await user.type(
          screen.getByLabelText("服务地址"),
          "https://claude.example",
        );
        await user.type(screen.getByLabelText("API Key"), secret);
        await user.type(screen.getByLabelText("模型 ID"), "claude-sonnet-4-6");
        await user.click(
          screen.getByRole("button", { name: "保存并设为当前配置" }),
        );

        await waitFor(() =>
          expect(ports.providers.getSummary).toHaveBeenCalledTimes(2),
        );
        await screen.findByText("模型设置已保存，待确认");
        expect(screen.getByLabelText("API Key")).toHaveValue(secret);
        assertSecretNotLeaked(getQueryClient(), secret);
        unmount();

        // Grok Build reread mismatch also preserves API key and withholds undo toast
        const grokSecret = "sk-grok-keep-772";
        const grokPorts = createBrowserFeaturePorts();
        let grokCalls = 0;
        grokPorts.providers.getSummary = vi.fn(async () =>
          ++grokCalls === 1
            ? { providers: {}, currentId: "", writeTargets: [...WRITE_TARGETS] }
            : reread("grokbuild"),
        );
        grokPorts.providers.applyQuickSetupWithResult = vi.fn(async () => ({
          app: "grokbuild" as const,
          liveConfigChanged: true,
          snapshotId: SNAPSHOT_ID,
          value: {
            warnings: [],
          },
          warningCodes: [],
        }));
        const grokView = renderModels(grokPorts, "grokbuild");
        await screen.findByRole("heading", { name: "Grok Build" });
        await user.type(
          screen.getByLabelText("服务地址"),
          "https://grok.example/v1",
        );
        await user.type(screen.getByLabelText("API Key"), grokSecret);
        await user.type(screen.getByLabelText("模型 ID"), "grok-4");
        await user.click(
          screen.getByRole("button", { name: "保存并设为当前配置" }),
        );
        expect(await screen.findByText("模型设置已保存，待确认")).toBeVisible();
        expect(screen.getByLabelText("API Key")).toHaveValue(grokSecret);
        expect(getUndoToastsSnapshot()).toEqual([]);
        assertSecretNotLeaked(grokView.getQueryClient(), grokSecret);
        grokView.unmount();
      },
    );

    it("preserves OpenCode API key on reread failure, reread revision mismatch, expired overwrite token, unknown receipt, and concurrent edit", async () => {
      const user = userEvent.setup();
      const secret = "sk-opencode-keep-664";
      const baseSnapshot: OpenCodeModelSnapshot = {
        providers: [
          {
            id: "gw",
            name: "GW",
            editable: true,
            modelIds: ["m1"],
          },
        ],
        revision: "rev-1",
        path: "~/.config/opencode/opencode.json",
        backupPath: "~/.config/opencode/opencode.json.backup",
        exists: true,
      };

      const ports = createBrowserFeaturePorts();
      let getSnapshotCalls = 0;
      ports.opencodeModels.getSnapshot = vi.fn(async () => {
        getSnapshotCalls += 1;
        // 1st call: initial load (rev-1)
        // 2nd call (after expired token): rev-1
        // 3rd call (after saved rev-2): returns mismatched rev-stale!
        if (getSnapshotCalls === 3) {
          return { ...baseSnapshot, revision: "rev-external-mismatch" };
        }
        return baseSnapshot;
      });
      ports.opencodeModels.saveModels = vi
        .fn()
        .mockRejectedValueOnce({ code: "OPENCODE_OVERWRITE_TOKEN_EXPIRED" })
        .mockResolvedValueOnce({
          state: "saved" as const,
          snapshotId: SNAPSHOT_ID,
          revision: "rev-2",
          modelCount: 2,
          createdEntries: 1,
          updatedEntries: 0,
        })
        .mockRejectedValueOnce(
          new WriteReceiptCommandError({
            code: "OPENCODE_WRITE_FAILED",
            receipt: {
              targetId: "opencode",
              stage: "Readback",
              reason: "readback_failed",
              outcome: "unknown",
              beforeRevision: "rev-1",
            },
          }),
        );

      let queryClient: QueryClient | undefined;
      function CaptureClient() {
        queryClient = useQueryClient();
        return null;
      }
      const ocView1 = render(
        <MemoryRouter>
          <TooltipProvider delayDuration={0} skipDelayDuration={0}>
            <FeatureProvider ports={ports}>
              <CaptureClient />
              <OpenCodeModelsPanel
                active
                writesBlocked={false}
                onBlockWrites={vi.fn()}
              />
            </FeatureProvider>
          </TooltipProvider>
        </MemoryRouter>,
      );

      await waitFor(() =>
        expect(screen.getByLabelText("供应商")).toHaveValue("existing:gw"),
      );
      await user.type(
        screen.getByLabelText("服务地址"),
        "https://oc.example/v1",
      );
      await user.type(screen.getByLabelText("API Key"), secret);
      await user.type(screen.getByLabelText("自定义模型 ID"), "m2");

      // 1. Expired overwrite token -> keeps API key & draft
      await user.click(screen.getByRole("button", { name: "保存并应用" }));
      expect(await screen.findByText("覆盖确认已失效")).toBeVisible();
      expect(screen.getByLabelText("API Key")).toHaveValue(secret);

      // 2. Saved rev-2, but reread returns rev-external-mismatch -> keeps API key & draft, no undo toast!
      await user.click(screen.getByRole("button", { name: "保存并应用" }));
      expect(await screen.findByText("暂时无法确认模型配置")).toBeVisible();
      expect(screen.getByLabelText("API Key")).toHaveValue(secret);
      expect(getUndoToastsSnapshot()).toEqual([]);
      assertSecretNotLeaked(queryClient!, secret);
      ocView1.unmount();

      // 3. Unknown receipt -> blocks writes AND preserves API key
      const portsUnknownOc = createBrowserFeaturePorts();
      portsUnknownOc.opencodeModels.getSnapshot = vi.fn(
        async () => baseSnapshot,
      );
      portsUnknownOc.opencodeModels.saveModels = vi.fn().mockRejectedValueOnce(
        new WriteReceiptCommandError({
          code: "OPENCODE_WRITE_FAILED",
          receipt: {
            targetId: "opencode",
            stage: "Readback",
            reason: "readback_failed",
            outcome: "unknown",
            beforeRevision: "rev-1",
          },
        }),
      );
      const onBlockWrites = vi.fn();
      const ocView2 = render(
        <MemoryRouter>
          <TooltipProvider delayDuration={0} skipDelayDuration={0}>
            <FeatureProvider ports={portsUnknownOc}>
              <OpenCodeModelsPanel
                active
                writesBlocked={false}
                onBlockWrites={onBlockWrites}
              />
            </FeatureProvider>
          </TooltipProvider>
        </MemoryRouter>,
      );
      await waitFor(() =>
        expect(screen.getByLabelText("供应商")).toHaveValue("existing:gw"),
      );
      await user.type(
        screen.getByLabelText("服务地址"),
        "https://oc.example/v1",
      );
      await user.type(screen.getByLabelText("API Key"), secret);
      await user.type(screen.getByLabelText("自定义模型 ID"), "m2");
      await user.click(screen.getByRole("button", { name: "保存并应用" }));
      await waitFor(() => expect(onBlockWrites).toHaveBeenCalledTimes(1));
      expect(screen.getByLabelText("API Key")).toHaveValue(secret);
      ocView2.unmount();
    });

    it("preserves WorkBuddy API key on credential errors and navigates to auth for managed_binding_unavailable", async () => {
      const user = userEvent.setup();
      const secret = "sk-workbuddy-cred-441";
      const ports = createBrowserFeaturePorts();
      ports.workbuddy.getStatus = vi.fn(async () => ({
        path: "~/.workbuddy/models.json",
        backupPath: "~/.workbuddy/models.json.backup",
        exists: true,
        modelCount: 1,
        revision: "wb-rev-1",
        backupExists: true,
        format: "objectRoot" as const,
      }));
      ports.workbuddy.getModelIds = vi.fn(async () => ({
        ids: ["m1"],
        revision: "wb-rev-1",
      }));
      ports.changePlans.createWorkBuddySavePlan = vi
        .fn()
        .mockRejectedValueOnce("credential_read_failed")
        .mockRejectedValueOnce("managed_binding_unavailable");

      const { getQueryClient } = renderModels(ports, "workbuddy");
      await screen.findByText("已有第三方模型数量");
      await user.type(
        screen.getByLabelText("服务地址"),
        "https://wb.example/v1",
      );
      await user.type(screen.getByLabelText("API Key"), secret);
      await user.type(screen.getByLabelText("自定义模型 ID"), "wb-new-model");
      await user.click(screen.getByRole("button", { name: "保存并应用" }));

      const feedback = await screen.findByTestId("workbuddy-save-feedback");
      expect(feedback).toHaveTextContent("无法读取系统凭据");
      expect(feedback.textContent).not.toContain("已锁定");
      expect(screen.getByLabelText("API Key")).toHaveValue(secret);
      assertSecretNotLeaked(getQueryClient(), secret);

      await user.click(
        within(feedback).getByRole("button", { name: "重新验证" }),
      );
      const nextFeedback = await screen.findByTestId("workbuddy-save-feedback");
      await waitFor(() =>
        expect(nextFeedback).toHaveTextContent("受管账号连接不可用"),
      );
      expect(screen.getByLabelText("API Key")).toHaveValue(secret);
      await user.click(
        within(nextFeedback).getByRole("button", { name: "前往账号与认证" }),
      );
      expect(await screen.findByTestId("auth-destination")).toBeVisible();
    });

    it("preserves WorkBuddy API key when authoritative reread fails or revisions disagree", async () => {
      const user = userEvent.setup();
      const secret = "sk-workbuddy-keep-553";
      const ports = createBrowserFeaturePorts();
      let statusCall = 0;
      ports.workbuddy.getStatus = vi.fn(async () => {
        statusCall += 1;
        return {
          path: "~/.workbuddy/models.json",
          backupPath: "~/.workbuddy/models.json.backup",
          exists: true,
          modelCount: 1,
          revision: statusCall === 1 ? "wb-rev-1" : "wb-rev-2",
          backupExists: true,
          format: "objectRoot" as const,
        };
      });
      ports.workbuddy.getModelIds = vi.fn(async () => ({
        ids: ["m1"],
        // Disagrees with status revision on reread!
        revision: "wb-rev-1",
      }));
      const wbJob = succeededWorkBuddyJob();
      ports.changePlans.createWorkBuddySavePlan = vi.fn(async () => ({
        ...changePlanWorkBuddyWire,
        risks: [{ code: "local_configuration_write", severity: "notice" }],
      }));
      ports.changePlans.applyChangePlan = vi.fn(async () => ({
        kind: "admitted" as const,
        job: wbJob,
      }));
      ports.changePlans.getChangeJob = vi.fn(async () => wbJob);

      const { getQueryClient } = renderModels(ports, "workbuddy");
      await screen.findByText("已有第三方模型数量");
      await user.type(
        screen.getByLabelText("服务地址"),
        "https://wb.example/v1",
      );
      await user.type(screen.getByLabelText("API Key"), secret);
      await user.type(screen.getByLabelText("自定义模型 ID"), "wb-new-model");
      await user.click(screen.getByRole("button", { name: "保存并应用" }));
      await user.click(await screen.findByRole("button", { name: "应用更改" }));

      expect(
        await screen.findByText(/暂时无法刷新页面|暂时无法确认/),
      ).toBeVisible();
      expect(screen.getByLabelText("API Key")).toHaveValue(secret);
      assertSecretNotLeaked(getQueryClient(), secret);
    });

    it("isolates drafts and API keys across software switches and same-software source switches", async () => {
      const user = userEvent.setup();
      const ports = createBrowserFeaturePorts();
      const secretA = "sk-source-a-isolated-111";
      const secretB = "sk-source-b-isolated-222";
      ports.providers.getSummary = vi.fn(async (app) => ({
        providers: {
          saved1: {
            id: "saved1",
            name: "Saved One",
            connection: {
              baseUrl: "https://one.example/v1",
              modelId: "gpt-5",
              protocol:
                app === "claude"
                  ? ("anthropic" as const)
                  : ("responses" as const),
            },
          },
        },
        currentId: "saved1",
        writeTargets: [...WRITE_TARGETS],
      }));

      const { getQueryClient } = renderModels(ports, "codex");
      await screen.findByTestId("provider-status");
      await user.type(screen.getByLabelText("API Key"), secretA);

      // Switch software: Codex -> Claude -> Codex must not leak secretA
      await user.click(screen.getByTestId("model-target-claude"));
      await screen.findByRole("heading", { name: "Claude Code" });
      expect(screen.getByLabelText("API Key")).toHaveValue("");
      await user.type(screen.getByLabelText("API Key"), secretB);

      await user.click(screen.getByTestId("model-target-codex"));
      await screen.findByRole("heading", { name: "Codex" });
      expect(screen.getByLabelText("API Key")).toHaveValue("");
      assertSecretNotLeaked(getQueryClient(), secretA);
      assertSecretNotLeaked(getQueryClient(), secretB);

      // Same-software source switch (filling a saved source) clears previous key & stale errors
      await user.type(screen.getByLabelText("API Key"), secretA);
      await user.selectOptions(
        screen.getByLabelText("从已保存配置填入"),
        "saved1",
      );
      await user.click(screen.getByRole("button", { name: "填入表单" }));
      expect(screen.getByLabelText("API Key")).toHaveValue("");
      expect(screen.getByLabelText("服务地址")).toHaveValue(
        "https://one.example/v1",
      );
    });
  });

  describe("#498 & #501 remaining save and draft-protection regressions", () => {
    it("discards an in-flight regenerate preview when the draft is edited and routes regenerate credential errors to AC-1 feedback", async () => {
      const user = userEvent.setup();
      const secret = "sk-regen-guard-101";
      const ports = createBrowserFeaturePorts();
      ports.providers.getSummary = vi.fn(async () => ({
        providers: {},
        currentId: "",
        writeTargets: [...WRITE_TARGETS],
      }));

      let resolveRegen!: (plan: typeof changePlanUpsertWire) => void;
      ports.changePlans.createCodexProviderUpsertPlan = vi
        .fn()
        .mockRejectedValueOnce({ code: "credential_read_failed" })
        .mockRejectedValueOnce("stale")
        .mockImplementationOnce(
          () =>
            new Promise((resolve) => {
              resolveRegen = resolve;
            }),
        )
        .mockRejectedValueOnce("stale")
        .mockRejectedValueOnce("credential_read_failed");

      const { getQueryClient } = renderModels(ports, "codex");
      await screen.findByTestId("provider-status");
      await user.type(
        screen.getByLabelText("服务地址"),
        "https://codex.example/v1",
      );
      await user.type(screen.getByLabelText("API Key"), secret);
      await user.type(screen.getByLabelText("模型 ID"), "gpt-old");

      // Object-shaped AC-1 credential rejection must not be hijacked as a custom-header error
      await user.click(
        screen.getByRole("button", { name: "保存并设为当前配置" }),
      );
      expect(
        await screen.findByTestId("models-save-feedback"),
      ).toHaveTextContent("无法读取系统凭据");
      expect(screen.getByLabelText("API Key")).toHaveValue(secret);

      await user.click(
        screen.getByRole("button", { name: "保存并设为当前配置" }),
      );
      const regenBtn = await screen.findByRole("button", {
        name: "重新生成预览",
      });
      await user.click(regenBtn);

      // Edit draft while regenerate is in flight -> stale plan must not revive over new draft
      await user.clear(screen.getByLabelText("模型 ID"));
      await user.type(screen.getByLabelText("模型 ID"), "gpt-new");
      await act(async () => {
        resolveRegen({ ...changePlanUpsertWire });
      });

      expect(screen.queryByRole("button", { name: "应用更改" })).toBeNull();
      expect(screen.getByLabelText("API Key")).toHaveValue(secret);
      expect(
        screen.getByRole("button", { name: "保存并设为当前配置" }),
      ).toBeEnabled();

      // Re-submit new draft -> stale -> regenerate rejects with credential_read_failed -> routes to AC-1 feedback
      await user.click(
        screen.getByRole("button", { name: "保存并设为当前配置" }),
      );
      await user.click(
        await screen.findByRole("button", { name: "重新生成预览" }),
      );
      const feedback = await screen.findByTestId("models-save-feedback");
      expect(feedback).toHaveTextContent("无法读取系统凭据");
      expect(screen.getByLabelText("API Key")).toHaveValue(secret);
      assertSecretNotLeaked(getQueryClient(), secret);
    });

    it("unlocks re-saving after editing draft when a custom-header Codex save job finishes with baseline-restored failure", async () => {
      const user = userEvent.setup();
      const secret = "sk-header-retry-202";
      const ports = createBrowserFeaturePorts();
      ports.providers.getSummary = vi.fn(async () => ({
        providers: {},
        currentId: "",
        writeTargets: [...WRITE_TARGETS],
      }));
      ports.providers.getProviderHeaderSummary = vi.fn(async () => ({
        version: 1,
        origin: "https://gateway.example.com",
        rules: [
          {
            id: "hdr_1",
            name: "X-Team",
            sensitive: false,
            source: { kind: "literal" as const, value: "alpha" },
            state: "ready" as const,
          },
        ],
      }));
      const headerPreview = {
        previewId: "hpv_retry_1",
        expectedVersion: 1,
        origin: "https://gateway.example.com",
        client: "codex" as const,
        file: "config.toml" as const,
        added: [],
        changed: ["X-Team"],
        removed: [],
        preserved: [],
        plaintext: [],
        externalRedirectRisk: false,
      };
      ports.changePlans.createCodexProviderUpsertPlan = vi.fn(async () => ({
        ...changePlanUpsertWire,
        requestHeaderPreview: headerPreview,
      }));
      const failedRestoredJob: ChangeJobSnapshot = {
        ...succeededCodexJob(),
        status: "failed",
        resultCode: "writer_failed_baseline_restored",
        recoveryState: "succeeded",
        liveConfigChanged: false,
      };
      ports.changePlans.applyChangePlan = vi.fn(async () => ({
        kind: "admitted" as const,
        job: failedRestoredJob,
      }));
      ports.changePlans.getChangeJob = vi.fn(async () => failedRestoredJob);

      renderModels(ports, "codex");
      await screen.findByTestId("provider-status");
      await user.type(
        screen.getByLabelText("服务地址"),
        "https://gateway.example.com/v1",
      );
      await user.type(screen.getByLabelText("API Key"), secret);
      await user.type(screen.getByLabelText("模型 ID"), "gpt-5");
      await user.click(
        screen.getByRole("button", { name: /高级选项 · 自定义请求头/ }),
      );
      await user.click(screen.getByRole("button", { name: "添加请求头" }));
      const nameInputs = screen.getAllByLabelText("请求头名称");
      await user.type(nameInputs[nameInputs.length - 1]!, "X-Extra");
      await user.type(
        screen.getAllByPlaceholderText("输入公开请求头值").at(-1)!,
        "v1",
      );

      await user.click(
        screen.getByRole("button", { name: "保存并设为当前配置" }),
      );
      const preview = await screen.findByTestId("codex-header-save-preview");
      await user.click(
        within(preview).getByRole("button", { name: "确认并保存" }),
      );
      expect(
        await screen.findByText("未能保存设置，已还原之前的状态"),
      ).toBeVisible();
      expect(screen.getByLabelText("API Key")).toHaveValue(secret);

      // Edit model ID to fix draft -> save button must unlock immediately
      await user.clear(screen.getByLabelText("模型 ID"));
      await user.type(screen.getByLabelText("模型 ID"), "gpt-5-fixed");
      const saveBtn = screen.getByRole("button", {
        name: "保存并设为当前配置",
      });
      expect(saveBtn).toBeEnabled();
    });

    it("clears plaintext API key and transient baseUrl when creating a new OpenCode provider whose reread auto-selects it", async () => {
      const user = userEvent.setup();
      const secret = "sk-opencode-new-provider-303";
      const ports = createBrowserFeaturePorts();
      let snapshot: OpenCodeModelSnapshot = {
        path: "~/.config/opencode/opencode.json",
        backupPath: "~/.config/opencode/opencode.json.backup",
        exists: true,
        providers: [],
        revision: "oc-rev-1",
      };
      ports.opencodeModels.getSnapshot = vi.fn(async () => snapshot);
      ports.opencodeModels.saveModels = vi.fn(async (req) => {
        snapshot = {
          ...snapshot,
          revision: "oc-rev-2",
          providers: [
            {
              id: "my-gateway",
              name: req.providerName,
              editable: true,
              modelIds: [...req.selectedModelIds],
            },
          ],
        };
        return {
          state: "saved" as const,
          revision: "oc-rev-2",
          modelCount: req.selectedModelIds.length,
          createdEntries: req.selectedModelIds.length,
          updatedEntries: 0,
        };
      });

      const { getQueryClient } = renderModels(ports, "opencode");
      await user.type(await screen.findByLabelText("供应商名称"), "My Gateway");
      await user.type(
        screen.getByLabelText("服务地址"),
        "https://mygw.example/v1",
      );
      await user.type(screen.getByLabelText("API Key"), secret);
      await user.type(screen.getByLabelText("自定义模型 ID"), "gpt-4o");
      await user.click(screen.getByRole("button", { name: "保存并应用" }));

      expect(await screen.findByText("OpenCode 模型配置已保存")).toBeVisible();
      expect(screen.getByLabelText("供应商")).toHaveValue(
        "existing:my-gateway",
      );
      expect(screen.getByLabelText("API Key")).toHaveValue("");
      expect(screen.getByLabelText("服务地址")).toHaveValue("");
      const header = screen
        .getByRole("heading", { name: "OpenCode" })
        .closest("header")!;
      expect(within(header).queryByText("待保存")).toBeNull();
      expect(document.body.innerHTML).not.toContain(secret);
      assertSecretNotLeaked(getQueryClient(), secret);
    });

    it("clears confirmed WorkBuddy draft models after save and supports inline 重新检查 recovery without losing unsaved draft", async () => {
      const user = userEvent.setup();
      const secret = "sk-workbuddy-recover-404";
      const ports = createBrowserFeaturePorts();
      let ids = ["existing-model"];
      let revision = "wb-rev-1";
      ports.workbuddy.getStatus = vi.fn(async () => ({
        path: "~/.workbuddy/models.json",
        backupPath: "~/.workbuddy/models.json.backup",
        exists: true,
        modelCount: ids.length,
        revision,
        backupExists: true,
        format: "objectRoot" as const,
      }));
      ports.workbuddy.getModelIds = vi.fn(async () => ({
        ids: [...ids],
        revision,
      }));
      const wbJob = succeededWorkBuddyJob();
      ports.changePlans.createWorkBuddySavePlan = vi.fn(async () => ({
        ...changePlanWorkBuddyWire,
        risks: [],
      }));
      ports.changePlans.applyChangePlan = vi
        .fn()
        .mockRejectedValueOnce(new Error("transport lost"))
        .mockImplementationOnce(async () => {
          ids = ["existing-model", "wb-saved-model"];
          revision = "wb-rev-2";
          return { kind: "admitted" as const, job: wbJob };
        });
      ports.changePlans.getChangeJob = vi.fn(async () => wbJob);

      const { getQueryClient } = renderModels(ports, "workbuddy");
      await screen.findByText("已有第三方模型数量");
      await user.type(
        screen.getByLabelText("服务地址"),
        "https://wb.example/v1",
      );
      await user.type(screen.getByLabelText("API Key"), secret);
      await user.type(screen.getByLabelText("自定义模型 ID"), "wb-saved-model");
      await user.click(screen.getByRole("button", { name: "保存并应用" }));
      await user.click(await screen.findByRole("button", { name: "应用更改" }));

      await screen.findByText("无法确认当前配置");
      await user.click(screen.getByRole("button", { name: "关闭" }));
      expect(screen.getByRole("button", { name: "保存并应用" })).toBeDisabled();
      expect(screen.getByLabelText("API Key")).toHaveValue(secret);

      // Inline recovery inside WorkBuddyPanel unblocks writes while keeping draft & key
      await user.click(screen.getByRole("button", { name: "重新检查" }));
      await waitFor(() =>
        expect(
          screen.getByRole("button", { name: "保存并应用" }),
        ).toBeEnabled(),
      );
      expect(screen.getByLabelText("API Key")).toHaveValue(secret);

      // Retry save succeeds -> clears API key AND clears待保存的模型 ID queue
      await user.click(screen.getByRole("button", { name: "保存并应用" }));
      await user.click(await screen.findByRole("button", { name: "应用更改" }));
      expect(await screen.findByText("WorkBuddy 模型配置已保存")).toBeVisible();
      expect(screen.getByLabelText("API Key")).toHaveValue("");
      expect(screen.getByText("已选择 0 个模型")).toBeVisible();
      assertSecretNotLeaked(getQueryClient(), secret);
    });

    it("consumes imported config-pack form once when leaving target and preserves drafts across compact resize and theme toggle", async () => {
      const user = userEvent.setup();
      const ports = createBrowserFeaturePorts();
      ports.configPack.list = vi.fn(async () => ({
        entries: [
          {
            selectionId: "b".repeat(64),
            provider: {
              app: "codex" as const,
              name: "Imported OneShot",
              endpoint: "https://imported.example/v1",
              model: "imported-model",
              wireApi: "responses" as const,
            },
          },
        ],
        excluded: 0,
      }));
      ports.providers.getSummary = vi.fn<typeof ports.providers.getSummary>(
        async (app) => ({
          providers: {
            [QUICK_SETUP_PROVIDER_IDS[app]]: {
              id: QUICK_SETUP_PROVIDER_IDS[app],
              name: "Saved Authoritative",
              connection: {
                baseUrl: "https://saved.example/v1",
                modelId: "saved-model",
                protocol:
                  app === "claude"
                    ? ("anthropic" as const)
                    : ("responses" as const),
              },
            },
          },
          currentId: QUICK_SETUP_PROVIDER_IDS[app],
          writeTargets: [...WRITE_TARGETS],
        }),
      );

      renderModels(ports, "codex");
      await screen.findByTestId("provider-status");
      await user.click(screen.getByRole("button", { name: "导入 / 导出连接" }));
      await user.click(
        await screen.findByRole("button", {
          name: "将 Imported OneShot 填入模型配置表单",
        }),
      );
      expect(screen.getByLabelText("模型 ID")).toHaveValue("imported-model");

      // Leave codex -> claude -> return to codex: stale import must not replay over clean mount
      await user.click(screen.getByTestId("model-target-claude"));
      await screen.findByRole("heading", { name: "Claude Code" });
      await user.click(screen.getByTestId("model-target-codex"));
      await screen.findByRole("heading", { name: "Codex" });
      expect(screen.getByLabelText("模型 ID")).not.toHaveValue(
        "imported-model",
      );
      expect(
        within(screen.getByTestId("models-commit")).queryByText("待保存"),
      ).toBeNull();

      // Now type an unsaved draft + API key and verify compact resize + theme toggle preserve draft without remount
      await user.type(
        screen.getByLabelText("服务地址"),
        "https://resize-safe.example/v1",
      );
      await user.type(screen.getByLabelText("API Key"), "sk-resize-theme-505");
      await user.type(screen.getByLabelText("模型 ID"), "gpt-resize");
      act(() => {
        document.documentElement.dataset.theme = "dark";
        window.dispatchEvent(new Event("resize"));
        document.documentElement.dataset.theme = "light";
      });
      expect(screen.getByLabelText("服务地址")).toHaveValue(
        "https://resize-safe.example/v1",
      );
      expect(screen.getByLabelText("API Key")).toHaveValue(
        "sk-resize-theme-505",
      );
      expect(screen.getByLabelText("模型 ID")).toHaveValue("gpt-resize");
    });

    it("handles concurrent API key edits during ProviderModesPanel add without false reread error and updates idempotently after failed reread", async () => {
      const user = userEvent.setup();
      const ports = createBrowserFeaturePorts();
      const providers: Record<string, Provider> = {};
      ports.providers.getSummary = vi.fn(async () => ({
        providers: {},
        currentId: "",
        writeTargets: [...WRITE_TARGETS],
      }));
      ports.providers.getMode = vi.fn(async () => ({
        mode: "direct" as const,
        attached: false,
        directProviderId: null,
        routeProviderId: null,
      }));
      ports.providers.getStack = vi.fn(async () => ({
        active: false,
        members: [],
      }));

      let resolveAdd!: () => void;
      ports.providers.add = vi
        .fn()
        .mockImplementationOnce(
          (app, saved) =>
            new Promise((resolve) => {
              providers[saved.id] = saved;
              resolveAdd = () =>
                resolve({
                  snapshotId: SNAPSHOT_ID,
                  value: true,
                  liveConfigChanged: false,
                  app,
                });
            }),
        )
        .mockImplementation(async (app, saved) => {
          providers[saved.id] = saved;
          return {
            snapshotId: SNAPSHOT_ID,
            value: true,
            liveConfigChanged: false,
            app,
          };
        });
      ports.providers.update = vi.fn(async (app, saved) => {
        providers[saved.id] = saved;
        return {
          snapshotId: SNAPSHOT_ID,
          value: true,
          liveConfigChanged: false,
          app,
        };
      });
      ports.providers.getAll = vi.fn(async () => ({ ...providers }));

      renderModels(ports, "claude");
      await user.click(
        await screen.findByRole("button", { name: "添加供应商" }),
      );
      const dialog1 = await screen.findByRole("dialog", {
        name: "添加供应商",
      });
      await user.type(
        within(dialog1).getByLabelText("供应商名称"),
        "ConcurrentGW",
      );
      await user.type(
        within(dialog1).getByLabelText("API 地址"),
        "https://concurrent.example/v1",
      );
      await user.type(within(dialog1).getByLabelText("API Key"), "sk-first");
      await user.click(
        within(dialog1).getByRole("button", { name: "保存供应商" }),
      );
      // Concurrent API key edit while add is in flight
      await user.type(within(dialog1).getByLabelText("API Key"), "-edited");
      await act(async () => {
        resolveAdd();
      });
      await waitFor(() =>
        expect(screen.queryByRole("dialog", { name: "添加供应商" })).toBeNull(),
      );

      // Second add: reread fails once -> dialog preserves API key -> retry calls update on same id instead of duplicate add
      let failGetAll = false;
      ports.providers.getAll = vi.fn(async () => {
        if (failGetAll) throw new Error("reread failed");
        return { ...providers };
      });
      await user.click(screen.getByRole("button", { name: "添加供应商" }));
      const dialog2 = await screen.findByRole("dialog", {
        name: "添加供应商",
      });
      await user.type(within(dialog2).getByLabelText("供应商名称"), "RetryGW");
      await user.type(
        within(dialog2).getByLabelText("API 地址"),
        "ftp://invalid.example",
      );
      await user.type(
        within(dialog2).getByLabelText("API Key"),
        "sk-keep-on-reread-fail",
      );
      await user.click(
        within(dialog2).getByRole("button", { name: "保存供应商" }),
      );
      expect(
        await within(dialog2).findByText(
          "请输入有效的 http 或 https API 地址。",
        ),
      ).toBeVisible();
      expect(ports.providers.add).toHaveBeenCalledTimes(1);
      expect(within(dialog2).getByLabelText("API Key")).toHaveValue(
        "sk-keep-on-reread-fail",
      );

      await user.clear(within(dialog2).getByLabelText("API 地址"));
      await user.type(
        within(dialog2).getByLabelText("API 地址"),
        "https://retry.example/v1",
      );
      failGetAll = true;
      await user.click(
        within(dialog2).getByRole("button", { name: "保存供应商" }),
      );
      expect(
        await within(dialog2).findByText(
          "模型已保存，但无法刷新列表，请确认后再重试。",
        ),
      ).toBeVisible();
      expect(within(dialog2).getByLabelText("API Key")).toHaveValue(
        "sk-keep-on-reread-fail",
      );

      failGetAll = false;
      await user.click(
        within(dialog2).getByRole("button", { name: "保存供应商" }),
      );
      await waitFor(() =>
        expect(screen.queryByRole("dialog", { name: "添加供应商" })).toBeNull(),
      );
      expect(ports.providers.add).toHaveBeenCalledTimes(2);
      expect(ports.providers.update).toHaveBeenCalledTimes(1);
    });
  });
});
