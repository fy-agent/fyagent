import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  REWRITE_ERRORS,
  type ConfirmRequest,
  type FirstUseDraftSnapshot,
  type ReplaceRequest,
  type Review,
  type SaveRequest,
  type SelectionRequest,
  type Snapshot,
  type UndoRequest,
  type WorkbenchRealTaskConfirmedMetricRequest,
  type WorkbenchReview,
  type WorkbenchSourceSummary,
  type WorkbenchTaskCompletedResult,
  type WorkbenchTaskSubmitRequest,
} from "@/shared/features/workbench-task";
import {
  createBrowserFeaturePorts,
  NATIVE_ONLY_ERROR,
} from "@/shared/platform/browser/features";
import { createTauriFeaturePorts } from "@/shared/platform/tauri/features";
import { createWorkbenchTaskPort } from "@/shared/platform/tauri/feature-ports/workbenchTask";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

const validRequestId = "11111111-1111-4111-8111-111111111111";
const validDraftRev1 = "66666666-6666-4666-8666-666666666661";
const validDraftRev2 = "66666666-6666-4666-8666-666666666662";
const validProjectScope = "77777777-7777-4777-8777-777777777771";
const validProjectScopeB = "77777777-7777-4777-8777-777777777772";

const validSource: WorkbenchSourceSummary = {
  agentId: "codex",
  displayName: "Codex",
  modelId: "gpt-5.4",
  baseUrl: "https://api.openai.com/v1",
  summary: "个人 API Key · gpt-5.4",
  billingSource: "personal_api_key",
  billingDisclosure: "计费源：使用你自己的个人 API Key 结算，FyAgent 不代付",
  isLocalModel: false,
  revision: "src-rev-1",
};

const validCompleted: WorkbenchTaskCompletedResult = {
  status: "completed",
  outputText: "整理后的三条待办事项",
  modelUsed: "gpt-5.4",
  billingDisclosure: validSource.billingDisclosure,
  deliveredAtMs: 1_700_000_005_000,
};

const validPendingReview: WorkbenchReview = {
  requestId: validRequestId,
  interactiveAtMs: 1_700_000_000_500,
  environment: "ready",
  agentId: "codex",
  modelLabel: "gpt-5.4",
  billingSource: "personal_api_key",
  billingDisclosure: validSource.billingDisclosure,
  completed: null,
};

const validCompletedReview: WorkbenchReview = {
  ...validPendingReview,
  billingSource: "custom_gateway",
  completed: validCompleted,
};

const validDraft: FirstUseDraftSnapshot = {
  content: "本地保存的任务草稿",
  preferredAgentId: "codex",
  updatedAtMs: 1_700_000_001_000,
};

const validSnapshot: Snapshot = {
  text: "前🙂原文后",
  documentRevision: 2,
  draft: {
    draftId: "draft-1",
    draftVersion: 1,
    original: "🙂原文",
    proposed: "🙂新版",
  },
  receipt: {
    kind: "replace",
    actionId: "22222222-2222-4222-8222-222222222222",
    confirmedVersion: 2,
  },
  pendingId: null,
};

const validReview: Review = {
  documentRevision: 2,
  draftId: "draft-1",
  draftVersion: 1,
  original: "🙂原文",
  model: "gpt-5.4",
  billing: "个人 API Key",
};

describe("workbenchTask browser native-only rejection", () => {
  it("rejects every workbenchTask, selectionRewrite, and forProject-bound method in browser fallback", async () => {
    const { workbenchTask } = createBrowserFeaturePorts();

    const assertAllRejected = async (
      port: typeof workbenchTask,
      expectedBound: boolean,
    ) => {
      expect(port.isProjectBound).toBe(expectedBound);
      await expect(port.getSource()).rejects.toThrow(NATIVE_ONLY_ERROR);
      await expect(
        port.submitTask({
          requestId: validRequestId,
          promptText: "你好",
          sourceRevision: "rev-1",
          explicitUserDispatch: true,
          interactiveAtMs: 1_000,
          environment: "ready",
        }),
      ).rejects.toThrow(NATIVE_ONLY_ERROR);
      await expect(port.lookupResult(validRequestId)).rejects.toThrow(
        NATIVE_ONLY_ERROR,
      );
      await expect(port.readReview()).rejects.toThrow(NATIVE_ONLY_ERROR);
      await expect(port.acknowledgeReview(validRequestId)).rejects.toThrow(
        NATIVE_ONLY_ERROR,
      );
      await expect(port.getDraft()).rejects.toThrow(NATIVE_ONLY_ERROR);
      await expect(
        port.saveDraft({ expectedRevision: null, draft: validDraft }),
      ).rejects.toThrow(NATIVE_ONLY_ERROR);
      await expect(port.clearDraft({ expectedRevision: null })).rejects.toThrow(
        NATIVE_ONLY_ERROR,
      );
      await expect(
        port.recordMetric({
          type: "real_task_confirmed",
          requestId: validRequestId,
          environment: "ready",
          interactiveAtMs: 100,
          confirmedAtMs: 250,
        }),
      ).rejects.toThrow(NATIVE_ONLY_ERROR);

      await expect(port.selectionRewrite.read()).rejects.toThrow(
        NATIVE_ONLY_ERROR,
      );
      await expect(
        port.selectionRewrite.save({
          text: "正文",
          documentRevision: 0,
        }),
      ).rejects.toThrow(NATIVE_ONLY_ERROR);
      await expect(
        port.selectionRewrite.prepare({
          text: "正文",
          documentRevision: 0,
          start: 0,
          end: 2,
        }),
      ).rejects.toThrow(NATIVE_ONLY_ERROR);
      await expect(
        port.selectionRewrite.generate({
          draftId: "draft-1",
          draftVersion: 1,
          documentRevision: 0,
          start: 0,
          end: 2,
        }),
      ).rejects.toThrow(NATIVE_ONLY_ERROR);
      await expect(
        port.selectionRewrite.replace({
          draftId: "draft-1",
          draftVersion: 1,
          documentRevision: 0,
          start: 0,
          end: 2,
          actionId: validRequestId,
        }),
      ).rejects.toThrow(NATIVE_ONLY_ERROR);
      await expect(
        port.selectionRewrite.undo({
          documentRevision: 1,
          actionId: validRequestId,
          replaceActionId: "33333333-3333-4333-8333-333333333333",
        }),
      ).rejects.toThrow(NATIVE_ONLY_ERROR);
    };

    await assertAllRejected(workbenchTask, false);
    await assertAllRejected(workbenchTask.forProject(validProjectScope), true);
    expect(() => workbenchTask.forProject("")).toThrow("unsafe_input");
    expect(() => workbenchTask.forProject("not-a-uuid")).toThrow(
      "unsafe_input",
    );
  });
});

describe("workbenchTask native Tauri port contract", () => {
  beforeEach(() => {
    invoke.mockReset();
  });

  it("wires workbenchTask into createTauriFeaturePorts() including forProject scoping", async () => {
    invoke.mockResolvedValueOnce(null).mockResolvedValueOnce(null);
    const ports = createTauriFeaturePorts();
    expect(ports.workbenchTask.isProjectBound).toBe(false);
    const scoped = ports.workbenchTask.forProject(validProjectScope);
    expect(scoped.isProjectBound).toBe(true);
    await expect(ports.workbenchTask.getSource()).resolves.toBeNull();
    await expect(scoped.getSource()).resolves.toBeNull();
    expect(invoke.mock.calls).toEqual([
      ["get_workbench_source"],
      ["get_workbench_source", { scope: validProjectScope }],
    ]);
  });

  describe("get_workbench_source", () => {
    it.each([
      validSource,
      {
        ...validSource,
        billingSource: "custom_gateway" as const,
        baseUrl: "https://gateway.example.test/v1",
        revision: "src-rev-2",
      },
      {
        ...validSource,
        billingSource: "local_model" as const,
        baseUrl: "http://127.0.0.1:11434/v1",
        isLocalModel: true,
        revision: "src-rev-3",
      },
    ])(
      "parses valid Codex source with billingSource=$billingSource",
      async (source) => {
        invoke.mockResolvedValueOnce(source);
        const port = createWorkbenchTaskPort();
        const parsed = await port.getSource();
        expect(parsed).toEqual(source);
        expect(parsed).not.toBe(source);
        expect(invoke.mock.calls).toEqual([["get_workbench_source"]]);
      },
    );

    it("returns null when native source is unavailable (null)", async () => {
      invoke.mockResolvedValueOnce(null);
      const port = createWorkbenchTaskPort();
      await expect(port.getSource()).resolves.toBeNull();
    });

    it.each([
      { ...validSource, agentId: "claude-code" },
      { ...validSource, agentId: "workbuddy" },
      { ...validSource, billingSource: "official_account" },
      { ...validSource, billingSource: "existing_live_config" },
      { ...validSource, billingSource: "local_model", isLocalModel: false },
      { ...validSource, revision: "" },
      { ...validSource, revision: "   " },
      { ...validSource, extraField: "untrusted" },
      "not-an-object",
      [],
      undefined,
    ])(
      "rejects untrusted get_workbench_source wire payload %j",
      async (wire) => {
        invoke.mockResolvedValueOnce(wire);
        const port = createWorkbenchTaskPort();
        await expect(port.getSource()).rejects.toBe("invalid_result");
      },
    );

    it("maps raw native errors to safe allowlisted code without leaking details", async () => {
      invoke.mockRejectedValueOnce(
        new Error("EACCES /Users/alice/.codex/auth.json"),
      );
      const port = createWorkbenchTaskPort();
      await expect(port.getSource()).rejects.toBe("unavailable");

      invoke.mockRejectedValueOnce("needs_auth");
      await expect(port.getSource()).rejects.toBe("needs_auth");
    });
  });

  describe("submit_workbench_task", () => {
    it("invokes submit_workbench_task with { request } including interactiveAtMs and environment and parses completed result", async () => {
      invoke.mockResolvedValueOnce(validCompleted);
      const port = createWorkbenchTaskPort();
      const request: WorkbenchTaskSubmitRequest = {
        requestId: validRequestId,
        promptText: "请总结三条重点",
        sourceRevision: "src-rev-1",
        explicitUserDispatch: true,
        interactiveAtMs: 1_700_000_000_500,
        environment: "ready",
      };
      const result = await port.submitTask(request);
      expect(result).toEqual(validCompleted);
      expect(result).not.toBe(validCompleted);
      expect(invoke.mock.calls).toEqual([
        ["submit_workbench_task", { request }],
      ]);
    });

    it("rejects invalid request shapes including interactiveAtMs and environment before calling invoke", async () => {
      const port = createWorkbenchTaskPort();
      const baseRequest: WorkbenchTaskSubmitRequest = {
        requestId: validRequestId,
        promptText: "你好",
        sourceRevision: "src-rev-1",
        explicitUserDispatch: true,
        interactiveAtMs: 1_000,
        environment: "ready",
      };
      await expect(
        port.submitTask({
          ...baseRequest,
          requestId: "not-a-uuid",
        }),
      ).rejects.toBe("unsafe_input");
      await expect(
        port.submitTask({
          ...baseRequest,
          promptText: "   ",
        }),
      ).rejects.toBe("unsafe_input");
      await expect(
        port.submitTask({
          ...baseRequest,
          sourceRevision: "",
        }),
      ).rejects.toBe("stale");
      await expect(
        port.submitTask({
          ...baseRequest,
          explicitUserDispatch: false as unknown as true,
        }),
      ).rejects.toBe("unsafe_input");
      await expect(
        port.submitTask({
          ...baseRequest,
          interactiveAtMs: 0,
        }),
      ).rejects.toBe("unsafe_input");
      await expect(
        port.submitTask({
          ...baseRequest,
          interactiveAtMs: -10,
        }),
      ).rejects.toBe("unsafe_input");
      await expect(
        port.submitTask({
          ...baseRequest,
          interactiveAtMs: 12.5,
        }),
      ).rejects.toBe("unsafe_input");
      await expect(
        port.submitTask({
          ...baseRequest,
          environment:
            "missing_account" as unknown as WorkbenchTaskSubmitRequest["environment"],
        }),
      ).rejects.toBe("unsafe_input");
      await expect(
        port.submitTask({
          ...baseRequest,
          extraField: "untrusted",
        } as unknown as WorkbenchTaskSubmitRequest),
      ).rejects.toBe("unsafe_input");
      expect(invoke).not.toHaveBeenCalled();
    });

    it.each(REWRITE_ERRORS)(
      "passes through allowlisted native error code %s",
      async (code) => {
        invoke.mockRejectedValueOnce(code);
        const port = createWorkbenchTaskPort();
        await expect(
          port.submitTask({
            requestId: validRequestId,
            promptText: "整理会议纪要",
            sourceRevision: "src-rev-1",
            explicitUserDispatch: true,
            interactiveAtMs: 1_000,
            environment: "offline",
          }),
        ).rejects.toBe(code);
      },
    );

    it("sanitizes unknown native errors and rejects malformed results", async () => {
      const port = createWorkbenchTaskPort();
      const request: WorkbenchTaskSubmitRequest = {
        requestId: validRequestId,
        promptText: "整理会议纪要",
        sourceRevision: "src-rev-1",
        explicitUserDispatch: true,
        interactiveAtMs: 1_000,
        environment: "ready",
      };

      invoke.mockRejectedValueOnce("failed: /Users/alice/secret/key");
      await expect(port.submitTask(request)).rejects.toBe(
        "pending_verification",
      );

      invoke.mockRejectedValueOnce(new Error("IPC channel disconnected"));
      await expect(port.submitTask(request)).rejects.toBe(
        "pending_verification",
      );

      invoke.mockResolvedValueOnce({ ...validCompleted, status: "pending" });
      await expect(port.submitTask(request)).rejects.toBe("invalid_result");

      invoke.mockResolvedValueOnce({ ...validCompleted, outputText: "" });
      await expect(port.submitTask(request)).rejects.toBe("invalid_result");
    });
  });

  describe("get_workbench_result", () => {
    it("invokes get_workbench_result with { request: { requestId } } and returns result or null", async () => {
      const port = createWorkbenchTaskPort();
      invoke.mockResolvedValueOnce(null).mockResolvedValueOnce(validCompleted);

      await expect(port.lookupResult(validRequestId)).resolves.toBeNull();
      const found = await port.lookupResult(validRequestId);
      expect(found).toEqual(validCompleted);
      expect(found).not.toBe(validCompleted);

      expect(invoke.mock.calls).toEqual([
        ["get_workbench_result", { request: { requestId: validRequestId } }],
        ["get_workbench_result", { request: { requestId: validRequestId } }],
      ]);
    });

    it("rejects non-UUID requestId before invoke, sanitizes command errors, and rejects malformed results", async () => {
      const port = createWorkbenchTaskPort();
      await expect(port.lookupResult("")).rejects.toBe("unsafe_input");
      await expect(port.lookupResult("not-a-uuid")).rejects.toBe(
        "unsafe_input",
      );
      expect(invoke).not.toHaveBeenCalled();

      invoke.mockRejectedValueOnce("storage");
      await expect(port.lookupResult(validRequestId)).rejects.toBe("storage");

      invoke.mockRejectedValueOnce(
        new Error("SQLITE_BUSY /Users/alice/private.db"),
      );
      await expect(port.lookupResult(validRequestId)).rejects.toBe("failed");

      invoke.mockResolvedValueOnce(undefined);
      await expect(port.lookupResult(validRequestId)).rejects.toBe(
        "invalid_result",
      );

      invoke.mockResolvedValueOnce({ ...validCompleted, status: "pending" });
      await expect(port.lookupResult(validRequestId)).rejects.toBe(
        "invalid_result",
      );

      invoke.mockResolvedValueOnce({
        ...validCompleted,
        extraField: "untrusted",
      });
      await expect(port.lookupResult(validRequestId)).rejects.toBe(
        "invalid_result",
      );
    });
  });

  describe("read_workbench_review", () => {
    it("invokes read_workbench_review with no request and parses null, pending, and completed reviews", async () => {
      const port = createWorkbenchTaskPort();
      invoke
        .mockResolvedValueOnce(null)
        .mockResolvedValueOnce(validPendingReview)
        .mockResolvedValueOnce(validCompletedReview);

      await expect(port.readReview()).resolves.toBeNull();
      const pending = await port.readReview();
      expect(pending).toEqual(validPendingReview);
      expect(pending).not.toBe(validPendingReview);

      const completed = await port.readReview();
      expect(completed).toEqual(validCompletedReview);
      expect(completed).not.toBe(validCompletedReview);
      expect(completed?.completed).not.toBe(validCompleted);

      expect(invoke.mock.calls).toEqual([
        ["read_workbench_review"],
        ["read_workbench_review"],
        ["read_workbench_review"],
      ]);
      expect(invoke.mock.calls[0]).toHaveLength(1);
    });

    it.each([
      undefined,
      "not-an-object",
      [],
      { ...validPendingReview, requestId: "not-a-uuid" },
      { ...validPendingReview, interactiveAtMs: 0 },
      { ...validPendingReview, interactiveAtMs: -1 },
      { ...validPendingReview, interactiveAtMs: 10.5 },
      { ...validPendingReview, environment: "missing_account" },
      { ...validPendingReview, agentId: "claude-code" },
      { ...validPendingReview, modelLabel: "   " },
      { ...validPendingReview, billingSource: "local_model" },
      { ...validPendingReview, billingSource: "official_account" },
      { ...validPendingReview, billingDisclosure: "" },
      {
        ...validPendingReview,
        completed: { ...validCompleted, status: "pending" },
      },
      { ...validPendingReview, extraField: "untrusted" },
    ])(
      "rejects malformed read_workbench_review wire payload %j",
      async (wire) => {
        invoke.mockResolvedValueOnce(wire);
        const port = createWorkbenchTaskPort();
        await expect(port.readReview()).rejects.toBe("invalid_result");
      },
    );

    it("passes through allowlisted error codes and sanitizes unknown native errors", async () => {
      const port = createWorkbenchTaskPort();
      invoke.mockRejectedValueOnce("storage");
      await expect(port.readReview()).rejects.toBe("storage");

      invoke.mockRejectedValueOnce(
        new Error("SQLITE_CORRUPT /Users/alice/private.db"),
      );
      await expect(port.readReview()).rejects.toBe("storage");
    });
  });

  describe("acknowledge_workbench_review", () => {
    it("invokes acknowledge_workbench_review with explicitUserReview:true and verifies matching requestId & acknowledged:true", async () => {
      const port = createWorkbenchTaskPort();
      invoke.mockResolvedValueOnce({
        requestId: validRequestId,
        acknowledged: true,
      });

      await expect(
        port.acknowledgeReview(validRequestId),
      ).resolves.toBeUndefined();
      expect(invoke.mock.calls).toEqual([
        [
          "acknowledge_workbench_review",
          {
            request: {
              requestId: validRequestId,
              explicitUserReview: true,
            },
          },
        ],
      ]);
    });

    it("rejects invalid requestId before invoke, rejects mismatched/unacknowledged replies, and never fakes pass", async () => {
      const port = createWorkbenchTaskPort();
      await expect(port.acknowledgeReview("")).rejects.toBe("unsafe_input");
      await expect(port.acknowledgeReview("not-a-uuid")).rejects.toBe(
        "unsafe_input",
      );
      expect(invoke).not.toHaveBeenCalled();

      // Mismatched requestId MUST fail
      invoke.mockResolvedValueOnce({
        requestId: "99999999-9999-4999-8999-999999999999",
        acknowledged: true,
      });
      await expect(port.acknowledgeReview(validRequestId)).rejects.toBe(
        "invalid_result",
      );

      // acknowledged: false MUST fail
      invoke.mockResolvedValueOnce({
        requestId: validRequestId,
        acknowledged: false,
      });
      await expect(port.acknowledgeReview(validRequestId)).rejects.toBe(
        "invalid_result",
      );

      // Extra fields or null/undefined MUST fail
      invoke.mockResolvedValueOnce({
        requestId: validRequestId,
        acknowledged: true,
        extra: 1,
      });
      await expect(port.acknowledgeReview(validRequestId)).rejects.toBe(
        "invalid_result",
      );

      invoke.mockResolvedValueOnce(null);
      await expect(port.acknowledgeReview(validRequestId)).rejects.toBe(
        "invalid_result",
      );

      // Passes through stale and sanitizes raw errors
      invoke.mockRejectedValueOnce("stale");
      await expect(port.acknowledgeReview(validRequestId)).rejects.toBe(
        "stale",
      );

      invoke.mockRejectedValueOnce(new Error("raw sqlite path /Users/a"));
      await expect(port.acknowledgeReview(validRequestId)).rejects.toBe(
        "storage",
      );
    });
  });

  describe("versioned draft commands", () => {
    it("invokes get/save/clear with versioned envelopes and parses strict revision contracts", async () => {
      const port = createWorkbenchTaskPort();
      const emptyInitial = { draft: null, revision: null };
      const savedV1 = { draft: validDraft, revision: validDraftRev1 };
      const clearedV2 = { draft: null, revision: validDraftRev2 };

      invoke
        .mockResolvedValueOnce(emptyInitial)
        .mockResolvedValueOnce(savedV1)
        .mockResolvedValueOnce(savedV1)
        .mockResolvedValueOnce(savedV1)
        .mockResolvedValueOnce(clearedV2)
        .mockResolvedValueOnce(clearedV2);

      await expect(port.getDraft()).resolves.toEqual(emptyInitial);
      await expect(
        port.saveDraft({ expectedRevision: null, draft: validDraft }),
      ).resolves.toEqual(savedV1);
      // Same-value save may retain the same UUID revision
      await expect(
        port.saveDraft({ expectedRevision: validDraftRev1, draft: validDraft }),
      ).resolves.toEqual(savedV1);
      await expect(port.getDraft()).resolves.toEqual(savedV1);
      await expect(
        port.clearDraft({ expectedRevision: validDraftRev1 }),
      ).resolves.toEqual(clearedV2);
      await expect(port.getDraft()).resolves.toEqual(clearedV2);

      expect(invoke.mock.calls).toEqual([
        ["get_workbench_draft"],
        [
          "save_workbench_draft",
          { request: { expectedRevision: null, draft: validDraft } },
        ],
        [
          "save_workbench_draft",
          { request: { expectedRevision: validDraftRev1, draft: validDraft } },
        ],
        ["get_workbench_draft"],
        [
          "clear_workbench_draft",
          { request: { expectedRevision: validDraftRev1 } },
        ],
        ["get_workbench_draft"],
      ]);
    });

    it("rejects invalid expectedRevision inputs, malformed versioned draft wire payloads, and passes through stale", async () => {
      const port = createWorkbenchTaskPort();
      await expect(
        port.saveDraft({
          expectedRevision: "not-a-uuid",
          draft: validDraft,
        }),
      ).rejects.toBe("unsafe_input");
      await expect(
        port.saveDraft({
          expectedRevision: null,
          draft: {
            content: "ok",
            preferredAgentId:
              "unknown-agent" as FirstUseDraftSnapshot["preferredAgentId"],
            updatedAtMs: 100,
          },
        }),
      ).rejects.toBe("unsafe_input");
      await expect(
        port.clearDraft({ expectedRevision: "not-a-uuid" }),
      ).rejects.toBe("unsafe_input");
      expect(invoke).not.toHaveBeenCalled();

      // getDraft rejects non-envelope or non-null draft without UUID revision
      invoke.mockResolvedValueOnce(null);
      await expect(port.getDraft()).rejects.toBe("storage");

      invoke.mockResolvedValueOnce({ draft: validDraft, revision: null });
      await expect(port.getDraft()).rejects.toBe("storage");

      invoke.mockResolvedValueOnce({ draft: null, revision: "not-a-uuid" });
      await expect(port.getDraft()).rejects.toBe("storage");

      // saveDraft rejects null revision, null draft, or non-UUID revision
      invoke.mockResolvedValueOnce({ draft: validDraft, revision: null });
      await expect(
        port.saveDraft({ expectedRevision: null, draft: validDraft }),
      ).rejects.toBe("storage");

      invoke.mockResolvedValueOnce({ draft: null, revision: validDraftRev1 });
      await expect(
        port.saveDraft({ expectedRevision: null, draft: validDraft }),
      ).rejects.toBe("storage");

      invoke.mockResolvedValueOnce({ draft: validDraft, revision: "bad-rev" });
      await expect(
        port.saveDraft({ expectedRevision: null, draft: validDraft }),
      ).rejects.toBe("storage");

      // clearDraft rejects non-null draft, null revision, or non-UUID revision
      invoke.mockResolvedValueOnce({
        draft: validDraft,
        revision: validDraftRev2,
      });
      await expect(
        port.clearDraft({ expectedRevision: validDraftRev1 }),
      ).rejects.toBe("storage");

      invoke.mockResolvedValueOnce({ draft: null, revision: null });
      await expect(port.clearDraft({ expectedRevision: null })).rejects.toBe(
        "storage",
      );

      invoke.mockResolvedValueOnce({ draft: null, revision: "bad-rev" });
      await expect(
        port.clearDraft({ expectedRevision: validDraftRev1 }),
      ).rejects.toBe("storage");

      // stale error code passes through; raw errors map to storage
      invoke.mockRejectedValueOnce("stale");
      await expect(
        port.saveDraft({ expectedRevision: validDraftRev1, draft: validDraft }),
      ).rejects.toBe("stale");

      invoke.mockRejectedValueOnce("stale");
      await expect(
        port.clearDraft({ expectedRevision: validDraftRev1 }),
      ).rejects.toBe("stale");

      invoke.mockRejectedValueOnce(new Error("SQLITE_FULL /private/path"));
      await expect(
        port.saveDraft({ expectedRevision: null, draft: validDraft }),
      ).rejects.toBe("storage");
    });
  });

  describe("record_workbench_metric", () => {
    it("invokes record_workbench_metric with metadata-only payload", async () => {
      invoke.mockResolvedValueOnce(null);
      const port = createWorkbenchTaskPort();
      const request: WorkbenchRealTaskConfirmedMetricRequest = {
        type: "real_task_confirmed",
        requestId: validRequestId,
        environment: "ready",
        interactiveAtMs: 1_000,
        confirmedAtMs: 4_500,
      };
      await expect(port.recordMetric(request)).resolves.toBeNull();
      expect(invoke.mock.calls).toEqual([
        ["record_workbench_metric", { request }],
      ]);
    });

    it("rejects invalid metric payloads or extra content fields before invoking", async () => {
      const port = createWorkbenchTaskPort();
      await expect(
        port.recordMetric({
          type: "real_task_confirmed",
          requestId: "bad-id",
          environment: "ready",
          interactiveAtMs: 100,
          confirmedAtMs: 200,
        }),
      ).rejects.toBe("unsafe_input");
      await expect(
        port.recordMetric({
          type: "real_task_confirmed",
          requestId: validRequestId,
          environment: "ready",
          interactiveAtMs: 500,
          confirmedAtMs: 400,
        }),
      ).rejects.toBe("unsafe_input");
      await expect(
        port.recordMetric({
          type: "real_task_confirmed",
          requestId: validRequestId,
          environment: "ready",
          interactiveAtMs: 100,
          confirmedAtMs: 200,
          promptText: "机密正文",
        } as unknown as WorkbenchRealTaskConfirmedMetricRequest),
      ).rejects.toBe("unsafe_input");
      expect(invoke).not.toHaveBeenCalled();

      invoke.mockResolvedValueOnce("unexpected");
      await expect(
        port.recordMetric({
          type: "real_task_confirmed",
          requestId: validRequestId,
          environment: "offline",
          interactiveAtMs: 100,
          confirmedAtMs: 200,
        }),
      ).rejects.toBe("invalid_result");
    });
  });

  describe("selection rewrite 6 native commands", () => {
    it("maps all 6 methods 1-to-1 to exact static invoke commands and DTO shapes", async () => {
      const port = createWorkbenchTaskPort().selectionRewrite;
      const saveReq: SaveRequest = {
        text: "前🙂原文后",
        documentRevision: 1,
        acknowledgePendingId: "pending-1",
      };
      const prepareReq: SelectionRequest = {
        text: "前🙂原文后",
        documentRevision: 2,
        start: 1,
        end: 5,
      };
      const generateReq: ConfirmRequest = {
        draftId: "draft-1",
        draftVersion: 1,
        documentRevision: 2,
        start: 1,
        end: 5,
      };
      const replaceReq: ReplaceRequest = {
        ...generateReq,
        actionId: validRequestId,
      };
      const undoReq: UndoRequest = {
        documentRevision: 3,
        actionId: "44444444-4444-4444-8444-444444444444",
        replaceActionId: validRequestId,
      };

      invoke
        .mockResolvedValueOnce(validSnapshot)
        .mockResolvedValueOnce(validSnapshot)
        .mockResolvedValueOnce(validReview)
        .mockResolvedValueOnce(validSnapshot)
        .mockResolvedValueOnce(validSnapshot)
        .mockResolvedValueOnce(validSnapshot);

      await expect(port.read()).resolves.toEqual(validSnapshot);
      await expect(port.save(saveReq)).resolves.toEqual(validSnapshot);
      await expect(port.prepare(prepareReq)).resolves.toEqual(validReview);
      await expect(port.generate(generateReq)).resolves.toEqual(validSnapshot);
      await expect(port.replace(replaceReq)).resolves.toEqual(validSnapshot);
      await expect(port.undo(undoReq)).resolves.toEqual(validSnapshot);

      expect(invoke.mock.calls).toEqual([
        ["get_selection_rewrite"],
        ["save_selection_rewrite", { request: saveReq }],
        ["prepare_selection_rewrite", { request: prepareReq }],
        ["generate_selection_rewrite", { request: generateReq }],
        ["replace_selection_rewrite", { request: replaceReq }],
        ["undo_selection_rewrite", { request: undoReq }],
      ]);
    });

    it("throws ONLY strings in REWRITE_ERRORS on native failure or malformed payloads", async () => {
      const port = createWorkbenchTaskPort().selectionRewrite;

      invoke.mockRejectedValueOnce("not_focused");
      await expect(
        port.prepare({
          text: "原文内容",
          documentRevision: 0,
          start: 0,
          end: 2,
        }),
      ).rejects.toBe("not_focused");

      invoke.mockRejectedValueOnce(new Error("raw sqlite stack /Users/a"));
      await expect(port.read()).rejects.toBe("storage");

      invoke.mockRejectedValueOnce(new Error("raw model transport error"));
      await expect(
        port.generate({
          draftId: "draft-1",
          draftVersion: 1,
          documentRevision: 0,
          start: 0,
          end: 2,
        }),
      ).rejects.toBe("failed");

      invoke.mockResolvedValueOnce({ ...validReview, model: "" });
      await expect(
        port.prepare({
          text: "原文内容",
          documentRevision: 0,
          start: 0,
          end: 2,
        }),
      ).rejects.toBe("invalid_result");

      invoke.mockResolvedValueOnce({ ...validSnapshot, documentRevision: -1 });
      await expect(
        port.replace({
          draftId: "draft-1",
          draftVersion: 1,
          documentRevision: 0,
          start: 0,
          end: 2,
          actionId: validRequestId,
        }),
      ).rejects.toBe("storage");

      // Invalid selection range rejected client-side without invoking native
      invoke.mockClear();
      await expect(
        port.prepare({
          text: "短",
          documentRevision: 0,
          start: 0,
          end: 5,
        }),
      ).rejects.toBe("invalid_selection");
      expect(invoke).not.toHaveBeenCalled();
    });
  });

  describe("project-scoped port binding (#511)", () => {
    it("binds top-level scope across all 15 invokes via createWorkbenchTaskPort(scope) and forProject(scope) while keeping unscoped calls untouched", async () => {
      const unscoped = createWorkbenchTaskPort();
      const scoped = unscoped.forProject(validProjectScope);
      const scopedDirect = createWorkbenchTaskPort(validProjectScopeB);
      expect(unscoped.isProjectBound).toBe(false);
      expect(scoped.isProjectBound).toBe(true);
      expect(scopedDirect.isProjectBound).toBe(true);

      const submitReq: WorkbenchTaskSubmitRequest = {
        requestId: validRequestId,
        promptText: "项目任务",
        sourceRevision: "src-rev-1",
        explicitUserDispatch: true,
        interactiveAtMs: 1_000,
        environment: "ready",
      };
      const saveDraftReq = {
        expectedRevision: null,
        draft: validDraft,
      };
      const clearDraftReq = { expectedRevision: validDraftRev1 };
      const metricReq: WorkbenchRealTaskConfirmedMetricRequest = {
        type: "real_task_confirmed",
        requestId: validRequestId,
        environment: "ready",
        interactiveAtMs: 1_000,
        confirmedAtMs: 2_000,
      };
      const saveRewriteReq: SaveRequest = {
        text: "前🙂原文后",
        documentRevision: 1,
      };
      const prepareReq: SelectionRequest = {
        text: "前🙂原文后",
        documentRevision: 2,
        start: 1,
        end: 5,
      };
      const generateReq: ConfirmRequest = {
        draftId: "draft-1",
        draftVersion: 1,
        documentRevision: 2,
        start: 1,
        end: 5,
      };
      const replaceReq: ReplaceRequest = {
        ...generateReq,
        actionId: validRequestId,
      };
      const undoReq: UndoRequest = {
        documentRevision: 3,
        actionId: "44444444-4444-4444-8444-444444444444",
        replaceActionId: validRequestId,
      };

      invoke
        .mockResolvedValueOnce(validSource)
        .mockResolvedValueOnce(validCompleted)
        .mockResolvedValueOnce(validCompleted)
        .mockResolvedValueOnce(validPendingReview)
        .mockResolvedValueOnce({
          requestId: validRequestId,
          acknowledged: true,
        })
        .mockResolvedValueOnce({ draft: validDraft, revision: validDraftRev1 })
        .mockResolvedValueOnce({ draft: validDraft, revision: validDraftRev1 })
        .mockResolvedValueOnce({ draft: null, revision: validDraftRev2 })
        .mockResolvedValueOnce(null)
        .mockResolvedValueOnce(validSnapshot)
        .mockResolvedValueOnce(validSnapshot)
        .mockResolvedValueOnce(validReview)
        .mockResolvedValueOnce(validSnapshot)
        .mockResolvedValueOnce(validSnapshot)
        .mockResolvedValueOnce(validSnapshot);

      await scoped.getSource();
      await scoped.submitTask(submitReq);
      await scoped.lookupResult(validRequestId);
      await scoped.readReview();
      await scoped.acknowledgeReview(validRequestId);
      await scoped.getDraft();
      await scoped.saveDraft(saveDraftReq);
      await scoped.clearDraft(clearDraftReq);
      await scoped.recordMetric(metricReq);
      await scoped.selectionRewrite.read();
      await scoped.selectionRewrite.save(saveRewriteReq);
      await scoped.selectionRewrite.prepare(prepareReq);
      await scoped.selectionRewrite.generate(generateReq);
      await scoped.selectionRewrite.replace(replaceReq);
      await scoped.selectionRewrite.undo(undoReq);

      expect(invoke.mock.calls).toEqual([
        ["get_workbench_source", { scope: validProjectScope }],
        [
          "submit_workbench_task",
          { scope: validProjectScope, request: submitReq },
        ],
        [
          "get_workbench_result",
          {
            scope: validProjectScope,
            request: { requestId: validRequestId },
          },
        ],
        ["read_workbench_review", { scope: validProjectScope }],
        [
          "acknowledge_workbench_review",
          {
            scope: validProjectScope,
            request: {
              requestId: validRequestId,
              explicitUserReview: true,
            },
          },
        ],
        ["get_workbench_draft", { scope: validProjectScope }],
        [
          "save_workbench_draft",
          { scope: validProjectScope, request: saveDraftReq },
        ],
        [
          "clear_workbench_draft",
          { scope: validProjectScope, request: clearDraftReq },
        ],
        [
          "record_workbench_metric",
          { scope: validProjectScope, request: metricReq },
        ],
        ["get_selection_rewrite", { scope: validProjectScope }],
        [
          "save_selection_rewrite",
          { scope: validProjectScope, request: saveRewriteReq },
        ],
        [
          "prepare_selection_rewrite",
          { scope: validProjectScope, request: prepareReq },
        ],
        [
          "generate_selection_rewrite",
          { scope: validProjectScope, request: generateReq },
        ],
        [
          "replace_selection_rewrite",
          { scope: validProjectScope, request: replaceReq },
        ],
        [
          "undo_selection_rewrite",
          { scope: validProjectScope, request: undoReq },
        ],
      ]);

      // Unscoped port remains completely unaffected (no scope or undefined arg)
      invoke.mockClear();
      invoke
        .mockResolvedValueOnce(null)
        .mockResolvedValueOnce(null)
        .mockResolvedValueOnce(null)
        .mockResolvedValueOnce({
          requestId: validRequestId,
          acknowledged: true,
        })
        .mockResolvedValueOnce(validSource);
      await unscoped.getSource();
      await unscoped.lookupResult(validRequestId);
      await unscoped.readReview();
      await unscoped.acknowledgeReview(validRequestId);
      await scopedDirect.getSource();

      expect(invoke.mock.calls).toEqual([
        ["get_workbench_source"],
        ["get_workbench_result", { request: { requestId: validRequestId } }],
        ["read_workbench_review"],
        [
          "acknowledge_workbench_review",
          {
            request: {
              requestId: validRequestId,
              explicitUserReview: true,
            },
          },
        ],
        ["get_workbench_source", { scope: validProjectScopeB }],
      ]);
      expect(invoke.mock.calls[0]).toHaveLength(1);
      expect(invoke.mock.calls[2]).toHaveLength(1);
      expect("scope" in (invoke.mock.calls[1]?.[1] as object)).toBe(false);
      expect("scope" in (invoke.mock.calls[3]?.[1] as object)).toBe(false);
    });

    it("rejects empty or non-UUID project scopes without calling invoke and allows rebinding via forProject", async () => {
      const unscoped = createWorkbenchTaskPort();
      expect(() => createWorkbenchTaskPort("")).toThrow("unsafe_input");
      expect(() => createWorkbenchTaskPort("   ")).toThrow("unsafe_input");
      expect(() => createWorkbenchTaskPort("project-1")).toThrow(
        "unsafe_input",
      );
      expect(() => unscoped.forProject("")).toThrow("unsafe_input");
      expect(() => unscoped.forProject("project-1")).toThrow("unsafe_input");
      expect(() => unscoped.forProject(undefined as unknown as string)).toThrow(
        "unsafe_input",
      );
      expect(invoke).not.toHaveBeenCalled();

      const scopedA = unscoped.forProject(validProjectScope);
      const scopedB = scopedA.forProject(validProjectScopeB);
      invoke.mockResolvedValueOnce(null).mockResolvedValueOnce(null);
      await scopedA.getSource();
      await scopedB.getSource();
      expect(invoke.mock.calls).toEqual([
        ["get_workbench_source", { scope: validProjectScope }],
        ["get_workbench_source", { scope: validProjectScopeB }],
      ]);
    });
  });
});
