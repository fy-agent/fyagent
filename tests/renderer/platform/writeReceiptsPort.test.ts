import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  BatchSetupCommandError,
  type OpenCodeSaveModelsRequest,
  type ProviderQuickSetupRequest,
} from "@/shared/features/models";
import { OmpPortError, ompErrorReceipt } from "@/shared/features/omp";
import {
  WorkspacePackExportError,
  type WorkspacePackExportRequest,
} from "@/shared/features/workspace-transfer";
import {
  createWriteRequest,
  extractTargetReceipt,
  type TargetReceipt,
  type WriteRequest,
} from "@/shared/features/write-receipts";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

const SNAPSHOT_ID = "11111111-1111-4111-8111-111111111111";
const OP_ID = "26e22460-74e1-4df4-811f-267327f24354";
const DIGEST_UUID = "9b54f7be-8b0c-4a34-974f-703f6743c0c1";

function ompSavedWire(receipt?: TargetReceipt) {
  return {
    ...(receipt?.snapshotId ? { snapshotId: receipt.snapshotId } : {}),
    ...(receipt ? { receipt } : {}),
    modelsPath: "~/.omp/agent/models.yml",
    configPath: "~/.omp/agent/config.yml",
    modelsRevision: "rev-models-2",
    configRevision: "rev-config-2",
    provider: {
      id: "fyagent-example",
      baseUrl: "https://example.invalid/v1",
      api: "openai-completions",
      auth: "apiKey",
      hasApiKey: true,
      hasCommandKey: false,
      models: [{ id: "model-a", name: null }],
    },
    defaultModel: "fyagent-example/model-a",
    modelsWritten: true,
    configWritten: true,
  };
}

describe("#500 native write-receipt and export port contracts", () => {
  beforeEach(() => {
    invoke.mockReset();
  });

  describe("apply_omp_save", () => {
    it("sends top-level write on retryable saves, supports missing-file first creation and no-op confirmed receipts", async () => {
      const { createOmpModelsPort } = await import(
        "@/shared/platform/tauri/feature-ports/ompModels"
      );
      const port = createOmpModelsPort();
      const write: WriteRequest = {
        operationId: OP_ID,
        requestDigest: "plan-digest-1",
        targetId: "omp",
        expectedRevision: "missing|missing",
        previewId: "plan-id-1",
      };
      const receipt: TargetReceipt = {
        targetId: "omp",
        stage: "Readback",
        reason: "confirmed",
        outcome: "confirmed",
        beforeRevision: "missing|missing",
        afterRevision: "rev-models-2|rev-config-2",
        snapshotId: SNAPSHOT_ID,
      };
      invoke.mockResolvedValueOnce(ompSavedWire(receipt));

      const result = await port.applySave(
        { planId: "plan-id-1", planDigest: "plan-digest-1" },
        write,
      );
      expect(invoke).toHaveBeenCalledWith("apply_omp_save", {
        plan: { planId: "plan-id-1", planDigest: "plan-digest-1" },
        write,
      });
      expect(result.receipt).toEqual(receipt);

      // Confirmed no-op without snapshotId is valid
      const noopReceipt: TargetReceipt = {
        targetId: "omp",
        stage: "Readback",
        reason: "confirmed",
        outcome: "confirmed",
        beforeRevision: "rev-models-2|rev-config-2",
        afterRevision: "rev-models-2|rev-config-2",
      };
      invoke.mockResolvedValueOnce(ompSavedWire(noopReceipt));
      const noopResult = await port.applySave({
        planId: "plan-id-2",
        planDigest: "plan-digest-2",
      });
      expect(invoke).toHaveBeenLastCalledWith("apply_omp_save", {
        plan: { planId: "plan-id-2", planDigest: "plan-digest-2" },
      });
      expect(noopResult.receipt).toEqual(noopReceipt);
    });

    it("rejects invalid WriteRequest metadata before invoke", async () => {
      const { createOmpModelsPort } = await import(
        "@/shared/platform/tauri/feature-ports/ompModels"
      );
      const port = createOmpModelsPort();
      const baseWrite: WriteRequest = {
        operationId: OP_ID,
        requestDigest: "plan-digest-1",
        targetId: "omp",
        expectedRevision: "missing|missing",
        previewId: "plan-id-1",
      };
      for (const bad of [
        { ...baseWrite, targetId: "opencode" },
        { ...baseWrite, previewId: "other-plan" },
        { ...baseWrite, requestDigest: "other-digest" },
        { ...baseWrite, operationId: "" },
        { ...baseWrite, operationId: "bad\nid" },
        { ...baseWrite, expectedRevision: "a".repeat(513) },
      ]) {
        await expect(
          port.applySave(
            { planId: "plan-id-1", planDigest: "plan-digest-1" },
            bad,
          ),
        ).rejects.toThrow(OmpPortError);
      }
      expect(invoke).not.toHaveBeenCalled();
    });

    it("preserves parsed rejection receipts and never treats unparseable rejections or non-confirmed fulfillments as safe", async () => {
      const { createOmpModelsPort } = await import(
        "@/shared/platform/tauri/feature-ports/ompModels"
      );
      const port = createOmpModelsPort();

      const rollbackVerified: TargetReceipt = {
        targetId: "omp",
        stage: "Write",
        reason: "write_failed",
        outcome: "rollback_verified",
        beforeRevision: "missing|missing",
        afterRevision: "missing|missing",
      };
      invoke.mockRejectedValueOnce({ receipt: rollbackVerified });
      try {
        await port.applySave({ planId: "p1", planDigest: "d1" });
        expect.unreachable("should reject");
      } catch (err) {
        expect(err).toBeInstanceOf(OmpPortError);
        expect(ompErrorReceipt(err)).toEqual(rollbackVerified);
      }

      const rollbackFailed: TargetReceipt = {
        targetId: "omp",
        stage: "Rollback",
        reason: "rollback_failed",
        outcome: "rollback_failed",
        beforeRevision: "missing|missing",
      };
      invoke.mockRejectedValueOnce({ receipt: rollbackFailed });
      try {
        await port.applySave({ planId: "p1", planDigest: "d1" });
        expect.unreachable("should reject");
      } catch (err) {
        expect(ompErrorReceipt(err)).toEqual(rollbackFailed);
      }

      // Unparseable transport rejection -> no fabricated not_written receipt
      invoke.mockRejectedValueOnce("IPC transport dropped sk-secret-123");
      try {
        await port.applySave({ planId: "p1", planDigest: "d1" });
        expect.unreachable("should reject");
      } catch (err) {
        expect(err).toBeInstanceOf(OmpPortError);
        expect((err as OmpPortError).code).toBe("unknown");
        expect(ompErrorReceipt(err)).toBeNull();
        expect(String(err)).not.toContain("sk-secret-123");
      }

      // Non-confirmed receipt on fulfilled response must NEVER be treated as confirmed success
      invoke.mockResolvedValueOnce(
        ompSavedWire({
          targetId: "omp",
          stage: "Readback",
          reason: "readback_failed",
          outcome: "unknown",
          beforeRevision: "missing|missing",
        }),
      );
      await expect(
        port.applySave({ planId: "p1", planDigest: "d1" }),
      ).rejects.toThrow(OmpPortError);
    });
  });

  describe("save_opencode_models", () => {
    const request: OpenCodeSaveModelsRequest = {
      providerId: "gateway",
      providerName: "Gateway",
      baseUrl: "https://example.invalid/v1",
      apiKey: "oc-secret-key",
      selectedModelIds: ["model-a"],
      expectedRevision: "oc-rev-1",
    };

    it("forwards write, parses receipt on saved, and preserves code + receipt on rejection", async () => {
      const { createModelFeaturePorts } = await import(
        "@/shared/platform/tauri/feature-ports/models"
      );
      const port = createModelFeaturePorts().opencodeModels;
      const write: WriteRequest = {
        operationId: OP_ID,
        requestDigest: DIGEST_UUID,
        targetId: "opencode",
        expectedRevision: "oc-rev-1",
        previewId: OP_ID,
      };
      const receipt: TargetReceipt = {
        targetId: "opencode",
        stage: "Readback",
        reason: "confirmed",
        outcome: "confirmed",
        beforeRevision: "oc-rev-1",
        afterRevision: "oc-rev-2",
        snapshotId: SNAPSHOT_ID,
      };
      invoke.mockResolvedValueOnce({
        state: "saved",
        snapshotId: SNAPSHOT_ID,
        revision: "oc-rev-2",
        modelCount: 1,
        createdEntries: 1,
        updatedEntries: 0,
        receipt,
      });

      const saved = await port.saveModels(request, write);
      expect(invoke).toHaveBeenCalledWith("save_opencode_models", {
        request,
        write,
      });
      expect(saved).toMatchObject({ state: "saved", receipt });

      // Rejection with { code, receipt } retains both
      const rejectedReceipt: TargetReceipt = {
        targetId: "opencode",
        stage: "Lock",
        reason: "lock_unavailable",
        outcome: "not_written",
        beforeRevision: "oc-rev-1",
      };
      invoke.mockRejectedValueOnce({
        code: "OPENCODE_WRITE_FAILED",
        receipt: rejectedReceipt,
      });
      try {
        await port.saveModels(request, write);
        expect.unreachable("should reject");
      } catch (err) {
        expect((err as { code?: string }).code).toBe("OPENCODE_WRITE_FAILED");
        expect(extractTargetReceipt(err)).toEqual(rejectedReceipt);
      }

      // Overwrite token binds previewId to token
      const overwriteReq = { ...request, overwriteToken: "tok-1" };
      await expect(port.saveModels(overwriteReq, write)).rejects.toThrow(
        "OpenCode model request is invalid",
      );
    });

    it("never treats malformed receipt or unknown fulfillment as success or not_written", async () => {
      const { createModelFeaturePorts } = await import(
        "@/shared/platform/tauri/feature-ports/models"
      );
      const port = createModelFeaturePorts().opencodeModels;

      invoke.mockResolvedValueOnce({
        state: "saved",
        revision: "oc-rev-2",
        modelCount: 1,
        createdEntries: 1,
        updatedEntries: 0,
        receipt: {
          targetId: "opencode",
          stage: "Readback",
          reason: "readback_failed",
          outcome: "unknown",
          beforeRevision: "oc-rev-1",
        },
      });
      await expect(port.saveModels(request)).rejects.toThrow();

      invoke.mockRejectedValueOnce({
        code: "OPENCODE_WRITE_FAILED",
        receipt: { targetId: "opencode", outcome: "not_written" },
      });
      try {
        await port.saveModels(request);
        expect.unreachable("should reject");
      } catch (err) {
        expect(extractTargetReceipt(err)).toBeNull();
      }
    });
  });

  describe("apply_provider_quick_setup_with_result", () => {
    const request: ProviderQuickSetupRequest = {
      name: "Grok",
      baseUrl: "https://example.invalid/v1",
      apiKey: "grok-secret-key",
      modelId: "grok-4",
    };

    it("forwards unversioned write, preserves receipt on success/failure, and degrades malformed receipt to unknown", async () => {
      const { createModelFeaturePorts } = await import(
        "@/shared/platform/tauri/feature-ports/models"
      );
      const port = createModelFeaturePorts().providers;
      const write = createWriteRequest({
        operationId: OP_ID,
        requestDigest: DIGEST_UUID,
        targetId: "grokbuild",
        expectedRevision: "unversioned",
      });
      const confirmedReceipt: TargetReceipt = {
        targetId: "grokbuild",
        stage: "Readback",
        reason: "confirmed",
        outcome: "confirmed",
        beforeRevision: "unversioned",
        snapshotId: SNAPSHOT_ID,
      };
      invoke.mockResolvedValueOnce({
        snapshotId: SNAPSHOT_ID,
        value: { warnings: [] },
        liveConfigChanged: true,
        app: "grokbuild",
        receipt: confirmedReceipt,
      });

      const ok = await port.applyQuickSetupWithResult(
        request,
        "grokbuild",
        write,
      );
      expect(invoke).toHaveBeenCalledWith(
        "apply_provider_quick_setup_with_result",
        { request, app: "grokbuild", write },
      );
      expect(ok.receipt).toEqual(confirmedReceipt);

      // Legacy code APPLY_FAILED_ROLLED_BACK paired with not_written receipt preserves receipt
      const preWriteReceipt: TargetReceipt = {
        targetId: "grokbuild",
        stage: "PathPolicy",
        reason: "path_rejected",
        outcome: "not_written",
        beforeRevision: "unversioned",
      };
      invoke.mockRejectedValueOnce({
        code: "APPLY_FAILED_ROLLED_BACK",
        receipt: preWriteReceipt,
      });
      try {
        await port.applyQuickSetupWithResult(request, "grokbuild", write);
        expect.unreachable("should reject");
      } catch (err) {
        expect((err as { code?: string }).code).toBe(
          "APPLY_FAILED_ROLLED_BACK",
        );
        expect(extractTargetReceipt(err)).toEqual(preWriteReceipt);
      }

      // Malformed receipt with legacy APPLY_FAILED_ROLLED_BACK must NOT trust legacy code
      invoke.mockRejectedValueOnce({
        code: "APPLY_FAILED_ROLLED_BACK",
        receipt: { bogus: true },
      });
      try {
        await port.applyQuickSetupWithResult(request, "grokbuild", write);
        expect.unreachable("should reject");
      } catch (err) {
        expect((err as { code?: string }).code).toBe(
          "ROLLBACK_PARTIAL_STATE_UNKNOWN",
        );
        expect(extractTargetReceipt(err)).toBeNull();
      }

      // Post-write DB readback failure preserves ROLLBACK_PARTIAL_STATE_UNKNOWN + unknown receipt with snapshotId
      const unknownWithSnapshot: TargetReceipt = {
        targetId: "grokbuild",
        stage: "Readback",
        reason: "readback_failed",
        outcome: "unknown",
        beforeRevision: "unversioned",
        snapshotId: SNAPSHOT_ID,
      };
      invoke.mockRejectedValueOnce({
        code: "ROLLBACK_PARTIAL_STATE_UNKNOWN",
        receipt: unknownWithSnapshot,
      });
      try {
        await port.applyQuickSetupWithResult(request, "grokbuild", write);
        expect.unreachable("should reject");
      } catch (err) {
        expect((err as { code?: string }).code).toBe(
          "ROLLBACK_PARTIAL_STATE_UNKNOWN",
        );
        expect(extractTargetReceipt(err)).toEqual(unknownWithSnapshot);
      }
    });
  });

  describe("preview_batch_provider_setup & apply_batch_provider_setup", () => {
    const batchReq = {
      apiKey: "batch-secret-key",
      targets: [
        {
          target: "omp" as const,
          providerId: "fyagent-demo",
          providerName: "Demo",
          baseUrl: "https://example.invalid/v1",
          modelId: "model-a",
        },
      ],
    };

    it("requires native previewId from preview_batch_provider_setup and passes it verbatim in apply write.previewId", async () => {
      const { createModelFeaturePorts } = await import(
        "@/shared/platform/tauri/feature-ports/models"
      );
      const port = createModelFeaturePorts().providers;

      // Missing previewId in batch setup preview must be rejected (never fabricate a frontend ticket)
      invoke.mockResolvedValueOnce({
        items: [
          {
            target: "omp",
            paths: ["~/.omp/agent/models.yml"],
            baseUrl: "https://example.invalid/v1",
            modelId: "model-a",
            ready: true,
          },
        ],
      });
      await expect(
        port.previewBatchSetup({ targets: batchReq.targets }),
      ).rejects.toThrow("Batch provider preview result is unavailable");

      // Valid preview returns native previewId verbatim
      invoke.mockResolvedValueOnce({
        previewId: "native-batch-preview-001",
        items: [
          {
            target: "omp",
            paths: ["~/.omp/agent/models.yml"],
            baseUrl: "https://example.invalid/v1",
            modelId: "model-a",
            ready: true,
            warning: "将更新已有配置的地址和密钥",
          },
        ],
      });
      const preview = await port.previewBatchSetup({
        targets: batchReq.targets,
      });
      expect(preview.previewId).toBe("native-batch-preview-001");

      // apply_batch_provider_setup rejects self-fabricated write where previewId === operationId
      const fabricatedWrite = createWriteRequest({
        operationId: OP_ID,
        requestDigest: DIGEST_UUID,
        targetId: "batch",
        expectedRevision: "unversioned",
      });
      await expect(
        port.applyBatchSetup(batchReq, fabricatedWrite),
      ).rejects.toThrow("Write request is invalid");
      expect(invoke).toHaveBeenCalledTimes(2);

      // Native previewId in write.previewId is forwarded verbatim and preview_stale receipt is preserved
      const nativeWrite = createWriteRequest({
        operationId: OP_ID,
        requestDigest: DIGEST_UUID,
        targetId: "batch",
        expectedRevision: "unversioned",
        previewId: preview.previewId!,
      });
      invoke.mockResolvedValueOnce({
        outcomes: [
          {
            target: "omp",
            status: "failed",
            message: "配置或预览已变化，本次未写入，请重新预览",
            paths: [],
            receipt: {
              targetId: "omp",
              stage: "Readback",
              reason: "preview_stale",
              outcome: "not_written",
              beforeRevision: "unversioned",
            },
          },
        ],
      });
      const staleRes = await port.applyBatchSetup(batchReq, nativeWrite);
      expect(invoke).toHaveBeenLastCalledWith("apply_batch_provider_setup", {
        request: batchReq,
        write: nativeWrite,
      });
      expect(staleRes.outcomes[0]?.receipt).toMatchObject({
        stage: "Readback",
        reason: "preview_stale",
        outcome: "not_written",
      });
    });

    it("forwards write, accepts per-target receipts, rejects applied+non-confirmed, and classifies command rejections", async () => {
      const { createModelFeaturePorts } = await import(
        "@/shared/platform/tauri/feature-ports/models"
      );
      const port = createModelFeaturePorts().providers;
      const write = createWriteRequest({
        operationId: OP_ID,
        requestDigest: DIGEST_UUID,
        targetId: "batch",
        expectedRevision: "unversioned",
        previewId: "native-batch-preview-002",
      });
      const receipt: TargetReceipt = {
        targetId: "omp",
        stage: "Readback",
        reason: "confirmed",
        outcome: "confirmed",
        beforeRevision: "missing|missing",
        afterRevision: "rev-2|rev-2",
        snapshotId: SNAPSHOT_ID,
      };
      invoke.mockResolvedValueOnce({
        outcomes: [
          {
            target: "omp",
            status: "applied",
            message: "ok",
            paths: ["~/.omp/agent/models.yml"],
            receipt,
          },
        ],
      });

      const res = await port.applyBatchSetup(batchReq, write);
      expect(invoke).toHaveBeenCalledWith("apply_batch_provider_setup", {
        request: batchReq,
        write,
      });
      expect(res.outcomes[0]?.receipt).toEqual(receipt);

      // Inconsistent status: applied with unknown receipt is rejected
      invoke.mockResolvedValueOnce({
        outcomes: [
          {
            target: "omp",
            status: "applied",
            message: "ok",
            paths: ["~/.omp/agent/models.yml"],
            receipt: { ...receipt, outcome: "unknown" },
          },
        ],
      });
      await expect(port.applyBatchSetup(batchReq, write)).rejects.toThrow(
        "Batch provider apply result is unavailable",
      );

      // Inconsistent status: failed paired with confirmed receipt is rejected
      invoke.mockResolvedValueOnce({
        outcomes: [
          {
            target: "omp",
            status: "failed",
            message: "failed",
            paths: ["~/.omp/agent/models.yml"],
            receipt,
          },
        ],
      });
      await expect(port.applyBatchSetup(batchReq, write)).rejects.toThrow(
        "Batch provider apply result is unavailable",
      );

      // Empty outcomes or missing requested target is rejected
      invoke.mockResolvedValueOnce({ outcomes: [] });
      await expect(port.applyBatchSetup(batchReq, write)).rejects.toThrow(
        "Batch provider apply result is unavailable",
      );

      const twoTargetReq = {
        apiKey: "batch-secret-key",
        targets: [
          batchReq.targets[0]!,
          {
            target: "codex" as const,
            providerId: "fyagent-demo",
            providerName: "Demo",
            baseUrl: "https://example.invalid/v1",
            modelId: "model-a",
          },
        ],
      };
      invoke.mockResolvedValueOnce({
        outcomes: [
          {
            target: "omp",
            status: "applied",
            message: "ok",
            paths: ["~/.omp/agent/models.yml"],
            receipt,
          },
        ],
      });
      await expect(port.applyBatchSetup(twoTargetReq, write)).rejects.toThrow(
        "Batch provider apply result is unavailable",
      );

      // Command-level reconciliation_required string becomes closed code
      invoke.mockRejectedValueOnce("reconciliation_required");
      await expect(port.applyBatchSetup(batchReq, write)).rejects.toMatchObject(
        {
          name: "BatchSetupCommandError",
          code: "reconciliation_required",
        },
      );

      // Command-level replay/state string errors become closed BatchSetupCommandError without leaking raw text
      invoke.mockRejectedValueOnce("operation_conflict");
      await expect(port.applyBatchSetup(batchReq, write)).rejects.toMatchObject(
        {
          name: "BatchSetupCommandError",
          code: "operation_conflict",
        },
      );

      invoke.mockRejectedValueOnce("raw backend secret batch-secret-key panic");
      try {
        await port.applyBatchSetup(batchReq, write);
        expect.unreachable("should reject");
      } catch (err) {
        expect(err).toBeInstanceOf(BatchSetupCommandError);
        expect((err as BatchSetupCommandError).code).toBe("unknown");
        expect(String(err)).not.toContain("batch-secret-key");
      }
    });

    it("validates optional HeaderProjectionSummary strictly per distribution.rs, strips empty optional fields, and rejects ready=true when headers block or have rows", async () => {
      const { createModelFeaturePorts } = await import(
        "@/shared/platform/tauri/feature-ports/models"
      );
      const port = createModelFeaturePorts().providers;
      const previewUuid = "11111111-1111-4111-8111-111111111111";

      // 1. Valid empty headers with ready=true succeeds and strips empty optional fields
      invoke.mockResolvedValueOnce({
        previewId: previewUuid,
        items: [
          {
            target: "codex",
            paths: ["~/.codex/config.toml"],
            baseUrl: "https://example.invalid/v1",
            modelId: "gpt-5.4",
            ready: true,
            warning: null,
            headers: {
              hasCustomHeaders: false,
              hasManagedTargetHeaders: false,
              rows: [],
              blocker: null,
            },
          },
        ],
      });
      const cleanPreview = await port.previewBatchSetup({
        targets: [
          {
            ...batchReq.targets[0]!,
            target: "codex",
          },
        ],
      });
      expect(cleanPreview.previewId).toBe(previewUuid);
      expect(cleanPreview.items[0]).toEqual({
        target: "codex",
        paths: ["~/.codex/config.toml"],
        baseUrl: "https://example.invalid/v1",
        modelId: "gpt-5.4",
        ready: true,
        headers: {
          hasCustomHeaders: false,
          hasManagedTargetHeaders: false,
          rows: [],
        },
      });
      expect(
        Object.prototype.hasOwnProperty.call(cleanPreview.items[0]!, "warning"),
      ).toBe(false);
      expect(
        Object.prototype.hasOwnProperty.call(
          cleanPreview.items[0]!.headers!,
          "blocker",
        ),
      ).toBe(false);

      // 2. Valid blocking headers (ready=false) accepts public name & x-redacted and strips empty row.code
      invoke.mockResolvedValueOnce({
        previewId: "22222222-2222-4222-8222-222222222222",
        items: [
          {
            target: "codex",
            paths: ["~/.codex/config.toml"],
            baseUrl: "https://example.invalid/v1",
            modelId: "gpt-5.4",
            ready: false,
            headers: {
              hasCustomHeaders: false,
              hasManagedTargetHeaders: true,
              blocker: "external_conflict",
              rows: [
                {
                  side: "target",
                  name: "x-team-id",
                  kind: "literal",
                  sensitive: false,
                  action: "conflict",
                  code: null,
                },
                {
                  side: "target",
                  name: "x-redacted",
                  kind: "external",
                  sensitive: true,
                  action: "conflict",
                  code: "external_conflict",
                },
              ],
            },
          },
        ],
      });
      const blockedPreview = await port.previewBatchSetup({
        targets: [{ ...batchReq.targets[0]!, target: "codex" }],
      });
      expect(blockedPreview.items[0]?.ready).toBe(false);
      expect(blockedPreview.items[0]?.headers?.blocker).toBe(
        "external_conflict",
      );
      expect(
        Object.prototype.hasOwnProperty.call(
          blockedPreview.items[0]!.headers!.rows[0]!,
          "code",
        ),
      ).toBe(false);
      expect(blockedPreview.items[0]?.headers?.rows[1]?.code).toBe(
        "external_conflict",
      );

      // 3. Rejects ready=true when blocker is present
      invoke.mockResolvedValueOnce({
        previewId: previewUuid,
        items: [
          {
            target: "codex",
            paths: ["~/.codex/config.toml"],
            baseUrl: "https://example.invalid/v1",
            modelId: "gpt-5.4",
            ready: true,
            headers: {
              hasCustomHeaders: false,
              hasManagedTargetHeaders: false,
              rows: [],
              blocker: "storage",
            },
          },
        ],
      });
      await expect(
        port.previewBatchSetup({ targets: batchReq.targets }),
      ).rejects.toThrow("Batch provider preview result is unavailable");

      // 4. Rejects ready=true when any header row exists (even retain with no blocker)
      invoke.mockResolvedValueOnce({
        previewId: previewUuid,
        items: [
          {
            target: "codex",
            paths: ["~/.codex/config.toml"],
            baseUrl: "https://example.invalid/v1",
            modelId: "gpt-5.4",
            ready: true,
            headers: {
              hasCustomHeaders: true,
              hasManagedTargetHeaders: true,
              rows: [
                {
                  side: "source",
                  name: "x-team",
                  kind: "literal",
                  sensitive: false,
                  action: "retain",
                },
              ],
            },
          },
        ],
      });
      await expect(
        port.previewBatchSetup({ targets: batchReq.targets }),
      ).rejects.toThrow("Batch provider preview result is unavailable");

      // 5. Rejects unsafe row.name (hc_*, sk-*, spaces, >64 chars), unknown HeaderCode, and contradictory hasCustomHeaders
      for (const badHeaders of [
        {
          hasCustomHeaders: false,
          hasManagedTargetHeaders: true,
          blocker: "external_conflict",
          rows: [
            {
              side: "target",
              name: "hc_secret_ref",
              kind: "credential",
              sensitive: true,
              action: "conflict",
            },
          ],
        },
        {
          hasCustomHeaders: false,
          hasManagedTargetHeaders: true,
          blocker: "external_conflict",
          rows: [
            {
              side: "target",
              name: "sk-live-secret",
              kind: "external",
              sensitive: true,
              action: "conflict",
            },
          ],
        },
        {
          hasCustomHeaders: false,
          hasManagedTargetHeaders: true,
          blocker: "not_a_real_header_code",
          rows: [],
        },
        {
          hasCustomHeaders: true,
          hasManagedTargetHeaders: false,
          blocker: "unsupported_client",
          rows: [],
        },
        {
          hasCustomHeaders: false,
          hasManagedTargetHeaders: true,
          blocker: "external_conflict",
          rows: [
            {
              side: "target",
              name: "x-env-secret",
              kind: "env",
              sensitive: false,
              action: "conflict",
            },
          ],
        },
      ]) {
        invoke.mockResolvedValueOnce({
          previewId: previewUuid,
          items: [
            {
              target: "codex",
              paths: ["~/.codex/config.toml"],
              baseUrl: "https://example.invalid/v1",
              modelId: "gpt-5.4",
              ready: false,
              headers: badHeaders,
            },
          ],
        });
        await expect(
          port.previewBatchSetup({ targets: batchReq.targets }),
        ).rejects.toThrow("Batch provider preview result is unavailable");
      }

      // 6. Strips null headers cleanly on BatchProviderPreviewItem
      invoke.mockResolvedValueOnce({
        previewId: previewUuid,
        items: [
          {
            target: "omp",
            paths: ["~/.omp/agent/models.yml"],
            baseUrl: "https://example.invalid/v1",
            modelId: "model-a",
            ready: true,
            headers: null,
          },
        ],
      });
      const nullHeadersRes = await port.previewBatchSetup({
        targets: batchReq.targets,
      });
      expect(
        Object.prototype.hasOwnProperty.call(
          nullHeadersRes.items[0]!,
          "headers",
        ),
      ).toBe(false);
    });
  });

  describe("preview_clone_model_config, apply_clone_model_config, and rotation preview", () => {
    const cloneReq = {
      sourceTarget: "codex" as const,
      destinationTargets: ["claude" as const],
    };

    it("requires previewId on preview_clone_model_config (passing only {request}), forwards {request, previewId} on apply, rejects missing previewId, and keeps rotation previewId optional", async () => {
      const { createModelFeaturePorts } = await import(
        "@/shared/platform/tauri/feature-ports/models"
      );
      const port = createModelFeaturePorts().providers;
      const clonePreviewId = "33333333-3333-4333-8333-333333333333";

      // preview_clone_model_config without previewId, with null previewId, or whitespace previewId MUST reject
      for (const badPreview of [
        {
          items: [
            {
              target: "claude",
              paths: ["~/.claude/settings.json"],
              baseUrl: "https://example.invalid/anthropic",
              modelId: "gpt-5.4",
              ready: true,
            },
          ],
        },
        {
          previewId: null,
          items: [
            {
              target: "claude",
              paths: ["~/.claude/settings.json"],
              baseUrl: "https://example.invalid/anthropic",
              modelId: "gpt-5.4",
              ready: true,
            },
          ],
        },
        {
          previewId: "   ",
          items: [
            {
              target: "claude",
              paths: ["~/.claude/settings.json"],
              baseUrl: "https://example.invalid/anthropic",
              modelId: "gpt-5.4",
              ready: true,
            },
          ],
        },
      ]) {
        invoke.mockResolvedValueOnce(badPreview);
        await expect(port.previewCloneModelConfig(cloneReq)).rejects.toThrow(
          "Batch provider preview result is unavailable",
        );
      }
      expect(invoke).toHaveBeenLastCalledWith("preview_clone_model_config", {
        request: cloneReq,
      });

      // Valid clone preview with previewId and blocking headers
      invoke.mockResolvedValueOnce({
        previewId: clonePreviewId,
        items: [
          {
            target: "claude",
            paths: ["~/.claude/settings.json"],
            baseUrl: "https://example.invalid/anthropic",
            modelId: "gpt-5.4",
            ready: false,
            headers: {
              hasCustomHeaders: true,
              hasManagedTargetHeaders: false,
              blocker: "unsupported_client",
              rows: [
                {
                  side: "source",
                  name: "x-tenant",
                  kind: "literal",
                  sensitive: false,
                  action: "unsupported",
                },
              ],
            },
          },
        ],
      });
      const clonePreview = await port.previewCloneModelConfig(cloneReq);
      expect(clonePreview.previewId).toBe(clonePreviewId);
      expect(clonePreview.items[0]?.headers?.blocker).toBe(
        "unsupported_client",
      );

      // applyCloneModelConfig MUST reject missing/empty/whitespace previewId before calling invoke
      const callsBeforeBadApply = invoke.mock.calls.length;
      await expect(port.applyCloneModelConfig(cloneReq, "")).rejects.toThrow();
      await expect(
        port.applyCloneModelConfig(cloneReq, "   "),
      ).rejects.toThrow();
      await expect(
        port.applyCloneModelConfig(cloneReq, undefined as unknown as string),
      ).rejects.toThrow();
      expect(invoke).toHaveBeenCalledTimes(callsBeforeBadApply);

      // applyCloneModelConfig forwards exact { request, previewId }
      invoke.mockResolvedValueOnce({
        outcomes: [
          {
            target: "claude",
            status: "applied",
            message: "ok",
            paths: ["~/.claude/settings.json"],
            receipt: {
              targetId: "claude",
              stage: "Readback",
              reason: "confirmed",
              outcome: "confirmed",
              beforeRevision: "unversioned",
            },
          },
        ],
      });
      await port.applyCloneModelConfig(cloneReq, clonePreviewId);
      expect(invoke).toHaveBeenLastCalledWith("apply_clone_model_config", {
        request: cloneReq,
        previewId: clonePreviewId,
      });

      // previewApiKeyRotation STILL works WITHOUT previewId (both omitted and null)
      invoke.mockResolvedValueOnce({
        items: [
          {
            target: "codex",
            paths: ["~/.codex/config.toml"],
            baseUrl: "https://example.invalid/v1",
            modelId: "gpt-5.4",
            ready: true,
          },
        ],
      });
      const rotatePreview = await port.previewApiKeyRotation({
        targets: ["codex"],
      });
      expect(rotatePreview.previewId).toBeUndefined();
      expect(
        Object.prototype.hasOwnProperty.call(rotatePreview, "previewId"),
      ).toBe(false);
      expect(rotatePreview.items).toHaveLength(1);

      invoke.mockResolvedValueOnce({
        previewId: null,
        items: [
          {
            target: "codex",
            paths: ["~/.codex/config.toml"],
            baseUrl: "https://example.invalid/v1",
            modelId: "gpt-5.4",
            ready: true,
          },
        ],
      });
      const rotateNullPreview = await port.previewApiKeyRotation({
        targets: ["codex"],
      });
      expect(
        Object.prototype.hasOwnProperty.call(rotateNullPreview, "previewId"),
      ).toBe(false);
    });

    it("accepts all 27 HeaderCode values in port parsing and maps every enum without leaking raw enum tokens", async () => {
      const { createModelFeaturePorts } = await import(
        "@/shared/platform/tauri/feature-ports/models"
      );
      const {
        HEADER_PROJECTION_ACTIONS,
        HEADER_PROJECTION_CODES,
        HEADER_PROJECTION_KINDS,
        HEADER_PROJECTION_SIDES,
        describeHeaderProjection,
      } = await import("@/shared/features/models");
      const port = createModelFeaturePorts().providers;
      const previewUuid = "99999999-9999-4999-8999-999999999999";

      const forbiddenTokens = [
        ...HEADER_PROJECTION_SIDES,
        ...HEADER_PROJECTION_KINDS,
        ...HEADER_PROJECTION_ACTIONS,
        ...HEADER_PROJECTION_CODES,
        "x-redacted",
      ];

      expect(HEADER_PROJECTION_CODES).toHaveLength(27);

      for (const code of HEADER_PROJECTION_CODES) {
        invoke.mockResolvedValueOnce({
          previewId: previewUuid,
          items: [
            {
              target: "codex",
              paths: ["~/.codex/config.toml"],
              baseUrl: "https://example.invalid/v1",
              modelId: "gpt-5.4",
              ready: false,
              headers: {
                hasCustomHeaders: false,
                hasManagedTargetHeaders: false,
                blocker: code,
                rows: [
                  {
                    side: "target",
                    name: "x-redacted",
                    kind: "credential",
                    sensitive: true,
                    action: "conflict",
                    code,
                  },
                ],
              },
            },
          ],
        });
        const parsed = await port.previewCloneModelConfig(cloneReq);
        const notice = describeHeaderProjection(parsed.items[0]?.headers, {
          mode: "clone",
          targetLabel: "Codex",
          sourceLabel: "Claude Code",
        });
        expect(notice).not.toBeNull();
        const rendered = [
          notice!.title,
          notice!.affectedScope,
          notice!.summary,
          notice!.nextStep,
          ...notice!.rows.flatMap((row) => [
            row.sideLabel,
            row.displayName,
            row.kindLabel,
            row.actionLabel,
            row.reasonLabel ?? "",
          ]),
        ].join(" ");
        for (const token of forbiddenTokens) {
          expect(rendered).not.toContain(token);
        }
      }
    });
  });

  describe("workspaceTransfer export port", () => {
    const exportReq: WorkspacePackExportRequest = {
      targetPath: "/tmp/my-pack",
      options: {
        includeModels: true,
        includeCustomTemplates: false,
        includeMcp: false,
        includePrompts: false,
        includeSkills: false,
        includeSessions: false,
        includeApiKeys: false,
        sessionMode: "full_dialogue",
      },
      passphrase: null,
    };

    it("enforces .fyagent-pack default filename and normalizes export error codes without leaking raw errors", async () => {
      const { createWorkspaceTransferPort } = await import(
        "@/shared/platform/tauri/feature-ports/workspaceTransfer"
      );
      const port = createWorkspaceTransferPort();

      invoke.mockResolvedValueOnce("/tmp/custom.fyagent-pack");
      await port.pickExportPath("my-backup");
      expect(invoke).toHaveBeenLastCalledWith(
        "pick_workspace_pack_export_path",
        { defaultName: "my-backup.fyagent-pack" },
      );

      // Dotfile ".fyagent-pack" has no stem in Rust Path::extension(), falls back to valid filename
      invoke.mockResolvedValueOnce("/tmp/fyagent-workspace.fyagent-pack");
      await port.pickExportPath(".fyagent-pack");
      expect(invoke).toHaveBeenLastCalledWith(
        "pick_workspace_pack_export_path",
        { defaultName: "fyagent-workspace.fyagent-pack" },
      );

      // Truncated outcome with only { path } must be rejected as workspace_pack_export_unknown
      invoke.mockResolvedValueOnce({ path: "/tmp/a.fyagent-pack" });
      await expect(port.exportPack(exportReq)).rejects.toMatchObject({
        name: "WorkspacePackExportError",
        code: "workspace_pack_export_unknown",
      });

      invoke.mockRejectedValueOnce(
        "workspace_pack_overwrite_confirmation_required",
      );
      await expect(port.exportPack(exportReq)).rejects.toMatchObject({
        name: "WorkspacePackExportError",
        code: "workspace_pack_overwrite_confirmation_required",
      });

      invoke.mockRejectedValueOnce("workspace_pack_export_failed");
      await expect(port.exportPack(exportReq)).rejects.toMatchObject({
        name: "WorkspacePackExportError",
        code: "workspace_pack_export_failed",
      });

      invoke.mockRejectedValueOnce("workspace_pack_export_unknown");
      await expect(port.exportPack(exportReq)).rejects.toMatchObject({
        name: "WorkspacePackExportError",
        code: "workspace_pack_export_unknown",
      });

      invoke.mockRejectedValueOnce("IO panic with passphrase-secret-999");
      try {
        await port.exportPack(exportReq);
        expect.unreachable("should reject");
      } catch (err) {
        expect(err).toBeInstanceOf(WorkspacePackExportError);
        expect((err as WorkspacePackExportError).code).toBe(
          "workspace_pack_export_unknown",
        );
        expect(String(err)).not.toContain("passphrase-secret-999");
      }
    });
  });
});
