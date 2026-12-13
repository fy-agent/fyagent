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
  it("rejects every workbenchTask and selectionRewrite method in browser fallback", async () => {
    const { workbenchTask } = createBrowserFeaturePorts();

    await expect(workbenchTask.getSource()).rejects.toThrow(NATIVE_ONLY_ERROR);
    await expect(
      workbenchTask.submitTask({
        requestId: validRequestId,
        promptText: "你好",
        sourceRevision: "rev-1",
        explicitUserDispatch: true,
      }),
    ).rejects.toThrow(NATIVE_ONLY_ERROR);
    await expect(workbenchTask.getDraft()).rejects.toThrow(NATIVE_ONLY_ERROR);
    await expect(workbenchTask.saveDraft(validDraft)).rejects.toThrow(
      NATIVE_ONLY_ERROR,
    );
    await expect(workbenchTask.clearDraft()).rejects.toThrow(NATIVE_ONLY_ERROR);
    await expect(
      workbenchTask.recordMetric({
        type: "real_task_confirmed",
        requestId: validRequestId,
        environment: "ready",
        interactiveAtMs: 100,
        confirmedAtMs: 250,
      }),
    ).rejects.toThrow(NATIVE_ONLY_ERROR);

    await expect(workbenchTask.selectionRewrite.read()).rejects.toThrow(
      NATIVE_ONLY_ERROR,
    );
    await expect(
      workbenchTask.selectionRewrite.save({
        text: "正文",
        documentRevision: 0,
      }),
    ).rejects.toThrow(NATIVE_ONLY_ERROR);
    await expect(
      workbenchTask.selectionRewrite.prepare({
        text: "正文",
        documentRevision: 0,
        start: 0,
        end: 2,
      }),
    ).rejects.toThrow(NATIVE_ONLY_ERROR);
    await expect(
      workbenchTask.selectionRewrite.generate({
        draftId: "draft-1",
        draftVersion: 1,
        documentRevision: 0,
        start: 0,
        end: 2,
      }),
    ).rejects.toThrow(NATIVE_ONLY_ERROR);
    await expect(
      workbenchTask.selectionRewrite.replace({
        draftId: "draft-1",
        draftVersion: 1,
        documentRevision: 0,
        start: 0,
        end: 2,
        actionId: validRequestId,
      }),
    ).rejects.toThrow(NATIVE_ONLY_ERROR);
    await expect(
      workbenchTask.selectionRewrite.undo({
        documentRevision: 1,
        actionId: validRequestId,
        replaceActionId: "33333333-3333-4333-8333-333333333333",
      }),
    ).rejects.toThrow(NATIVE_ONLY_ERROR);
  });
});

describe("workbenchTask native Tauri port contract", () => {
  beforeEach(() => {
    invoke.mockReset();
  });

  it("wires workbenchTask into createTauriFeaturePorts()", async () => {
    invoke.mockResolvedValueOnce(null);
    const ports = createTauriFeaturePorts();
    await expect(ports.workbenchTask.getSource()).resolves.toBeNull();
    expect(invoke.mock.calls).toEqual([["get_workbench_source"]]);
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
    it("invokes submit_workbench_task with { request } and parses completed result", async () => {
      invoke.mockResolvedValueOnce(validCompleted);
      const port = createWorkbenchTaskPort();
      const request: WorkbenchTaskSubmitRequest = {
        requestId: validRequestId,
        promptText: "请总结三条重点",
        sourceRevision: "src-rev-1",
        explicitUserDispatch: true,
      };
      const result = await port.submitTask(request);
      expect(result).toEqual(validCompleted);
      expect(result).not.toBe(validCompleted);
      expect(invoke.mock.calls).toEqual([
        ["submit_workbench_task", { request }],
      ]);
    });

    it("rejects invalid request shapes before calling invoke", async () => {
      const port = createWorkbenchTaskPort();
      await expect(
        port.submitTask({
          requestId: "not-a-uuid",
          promptText: "你好",
          sourceRevision: "src-rev-1",
          explicitUserDispatch: true,
        }),
      ).rejects.toBe("unsafe_input");
      await expect(
        port.submitTask({
          requestId: validRequestId,
          promptText: "   ",
          sourceRevision: "src-rev-1",
          explicitUserDispatch: true,
        }),
      ).rejects.toBe("unsafe_input");
      await expect(
        port.submitTask({
          requestId: validRequestId,
          promptText: "你好",
          sourceRevision: "",
          explicitUserDispatch: true,
        }),
      ).rejects.toBe("stale");
      await expect(
        port.submitTask({
          requestId: validRequestId,
          promptText: "你好",
          sourceRevision: "src-rev-1",
          explicitUserDispatch: false as unknown as true,
        }),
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
      };

      invoke.mockRejectedValueOnce("failed: /Users/alice/secret/key");
      await expect(port.submitTask(request)).rejects.toBe("failed");

      invoke.mockResolvedValueOnce({ ...validCompleted, status: "pending" });
      await expect(port.submitTask(request)).rejects.toBe("invalid_result");

      invoke.mockResolvedValueOnce({ ...validCompleted, outputText: "" });
      await expect(port.submitTask(request)).rejects.toBe("invalid_result");
    });
  });

  describe("draft commands", () => {
    it("invokes get/save/clear with exact static names and parses DTOs", async () => {
      const port = createWorkbenchTaskPort();
      invoke
        .mockResolvedValueOnce(null)
        .mockResolvedValueOnce(validDraft)
        .mockResolvedValueOnce(validDraft)
        .mockResolvedValueOnce(null);

      await expect(port.getDraft()).resolves.toBeNull();
      await expect(port.saveDraft(validDraft)).resolves.toEqual(validDraft);
      await expect(port.getDraft()).resolves.toEqual(validDraft);
      await expect(port.clearDraft()).resolves.toBeNull();

      expect(invoke.mock.calls).toEqual([
        ["get_workbench_draft"],
        ["save_workbench_draft", { request: validDraft }],
        ["get_workbench_draft"],
        ["clear_workbench_draft"],
      ]);
    });

    it("rejects malformed draft wire payloads and invalid saveDraft inputs", async () => {
      const port = createWorkbenchTaskPort();
      await expect(
        port.saveDraft({
          content: "ok",
          preferredAgentId:
            "unknown-agent" as FirstUseDraftSnapshot["preferredAgentId"],
          updatedAtMs: 100,
        }),
      ).rejects.toBe("unsafe_input");
      expect(invoke).not.toHaveBeenCalled();

      invoke.mockResolvedValueOnce({
        content: "x",
        preferredAgentId: "fake",
        updatedAtMs: 1,
      });
      await expect(port.getDraft()).rejects.toBe("storage");

      invoke.mockResolvedValueOnce({ unexpected: true });
      await expect(port.clearDraft()).rejects.toBe("storage");

      invoke.mockRejectedValueOnce(new Error("SQLITE_FULL /private/path"));
      await expect(port.saveDraft(validDraft)).rejects.toBe("storage");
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
});
