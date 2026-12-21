import { invoke } from "@tauri-apps/api/core";
import type { BackendOperationReconciliationReceipt } from "../../../features/bulk-assignment";
import type {
  AssignmentKind,
  BatchToggleOperation,
  ChangeSnapshotsPort,
} from "../../../features/change-snapshots";
import {
  createOperationId,
  type WriteRequest,
} from "../../../features/write-receipts";
import {
  lookupRecorded,
  recoverAssignment,
  parseWritePreview,
  submitRecorded,
} from "./configWrites";

interface Binding {
  ids: string[];
  write: WriteRequest;
  preconfigureOnly: boolean;
}
type Result = Awaited<ReturnType<typeof submitRecorded>>;
function project(
  ids: string[],
  result: Result,
  preconfigureOnly = false,
): BackendOperationReconciliationReceipt {
  const {
    operationId,
    snapshotId,
    submittedCount,
    confirmedNetChangedCount,
    pendingVerificationCount,
    conflictCount,
    failedCount,
  } = result;
  return {
    operationId,
    snapshotId: snapshotId ?? null,
    submittedCount,
    confirmedNetChangedCount,
    pendingVerificationCount,
    conflictCount,
    failedCount,
    items: result.items.map(({ index, state, committed }) => ({
      id: ids[index],
      status: state,
      ...(result.targetId === "skill.bulk" &&
      state === "confirmed" &&
      committed &&
      result.snapshotId &&
      !preconfigureOnly &&
      result.items[index].snapshotId === result.snapshotId
        ? { verifiedProjection: true }
        : {}),
      ...(state === "pending_verification"
        ? {
            verificationReason: committed
              ? ("submitted_readback_failed" as const)
              : ("response_lost" as const),
          }
        : {}),
    })),
  };
}
export type AssignmentWriteReasonCode =
  | "batch_limit_exceeded"
  | "snapshot_size_exceeded";

const MAX_ASSIGNMENT_BATCH_OPERATIONS = 512;

function classifyAssignmentWriteReasonCode(
  error: unknown,
): AssignmentWriteReasonCode | undefined {
  const raw =
    typeof error === "string"
      ? error
      : error instanceof Error
        ? error.message
        : "";
  if (!raw) return undefined;
  if (/单次最多.*512|\b512\s*项/u.test(raw)) {
    return "batch_limit_exceeded";
  }
  if (/64\s*MiB/iu.test(raw)) {
    return "snapshot_size_exceeded";
  }
  return undefined;
}

async function submit(
  targetId: AssignmentKind,
  operations: BatchToggleOperation[],
  operationId = createOperationId(),
  preconfigureOnly = false,
  remember?: (binding: Binding) => void,
) {
  if (operations.length > MAX_ASSIGNMENT_BATCH_OPERATIONS) {
    throw Object.assign(new Error("未能核对分配，请刷新后重试"), {
      outcome: "uncommitted" as const,
      reasonCode: "batch_limit_exceeded" as const,
    });
  }
  const request = { operationId, targetId, operations, preconfigureOnly };
  const ids = operations.map((o) => o.id);
  let write: WriteRequest;
  try {
    write = parseWritePreview(
      await invoke<unknown>("preview_assignment_write", { request }),
      targetId,
    );
    if (write.operationId !== operationId) throw new Error();
  } catch (previewError) {
    const reasonCode = classifyAssignmentWriteReasonCode(previewError);
    throw Object.assign(new Error("未能核对分配，请刷新后重试"), {
      outcome: "uncommitted" as const,
      ...(reasonCode ? { reasonCode } : {}),
    });
  }
  remember?.({ ids, write, preconfigureOnly });
  let applyReasonCode: AssignmentWriteReasonCode | undefined;
  try {
    return await submitRecorded(write, ids.length, async () => {
      try {
        return await invoke<unknown>("apply_assignment_write", {
          request,
          write,
        });
      } catch (applyError) {
        applyReasonCode = classifyAssignmentWriteReasonCode(applyError);
        throw applyError;
      }
    });
  } catch (error) {
    if (applyReasonCode) {
      throw Object.assign(
        error instanceof Error
          ? error
          : new Error("暂时无法核对更改结果，请先检查当前配置，避免重复提交"),
        { reasonCode: applyReasonCode },
      );
    }
    throw error;
  }
}
function assignmentOperations(
  targetId: AssignmentKind,
  args: Parameters<ChangeSnapshotsPort["verifyAssignment"]>[1],
) {
  return args.ids.map((id) => {
    const identity = args.expectedIdentities?.[id];
    const version =
      targetId === "skill.bulk" ? args.expectedVersions?.[id] : undefined;
    if (
      version !== undefined &&
      (!/^[0-9a-f]{64}$/u.test(version) ||
        (identity?.sourceRevision !== undefined &&
          version !== identity.sourceRevision))
    ) {
      throw Object.assign(new Error("技能已发生变化，请刷新后重试"), {
        outcome: "uncommitted",
      });
    }
    return {
      id,
      target: args.target,
      enabled: args.enabled,
      expectedIdentity: version
        ? { ...identity, sourceRevision: version }
        : identity,
    };
  });
}
export function createAssignmentWrites(): Pick<
  ChangeSnapshotsPort,
  "assign" | "lookupAssignment" | "verifyAssignment"
> {
  // Keep only the local index-to-ID mapping and receipt binding. Never cache server specs.
  const records = new Map<string, Binding>();
  return {
    async verifyAssignment(targetId, args) {
      const operationId = args.operationId ?? createOperationId();
      const request = {
        operationId,
        targetId,
        operations: assignmentOperations(targetId, args),
        preconfigureOnly: args.preconfigureOnly ?? false,
      };
      const result = await invoke<unknown>("preview_assignment_write", {
        request,
        verifyOnly: true,
      });
      return (
        !!result &&
        typeof result === "object" &&
        "operationId" in result &&
        result.operationId === operationId &&
        "verified" in result &&
        result.verified === true
      );
    },
    async assign(targetId, args) {
      const operations = assignmentOperations(targetId, args);
      const result = await submit(
        targetId,
        operations,
        args.operationId,
        args.preconfigureOnly,
        (binding) => {
          const key = binding.write.operationId;
          if (records.has(key)) throw new Error("请先核对上一次分配的结果");
          records.set(key, binding);
          if (records.size > 128) {
            const oldest = records.keys().next().value;
            if (oldest !== undefined) records.delete(oldest);
          }
        },
      );
      return {
        contractVersion: 1,
        ...project(args.ids, result, args.preconfigureOnly),
      };
    },
    async lookupAssignment(operationId) {
      const binding = records.get(operationId);
      if (!binding) {
        const saved = await recoverAssignment(operationId);
        return project(saved.ids, saved.receipt, saved.preconfigureOnly);
      }
      return project(
        binding.ids,
        await lookupRecorded(binding.write, binding.ids.length),
        binding.preconfigureOnly,
      );
    },
  };
}
export async function submitMatrix(
  targetId: AssignmentKind,
  operations: BatchToggleOperation[],
  operationId?: string,
) {
  const result = await submit(targetId, operations, operationId);
  if (result.state === "unchanged")
    return { snapshotId: null, changedIndices: [] };
  if (result.state === "confirmed" && result.snapshotId) {
    const changedIndices = result.items
      .filter(
        (item) =>
          item.state === "confirmed" &&
          item.committed &&
          item.snapshotId === result.snapshotId,
      )
      .map((item) => item.index);
    if (changedIndices.length === result.confirmedNetChangedCount)
      return { snapshotId: result.snapshotId, changedIndices };
  }
  throw new Error("未能确认全部分配，请先刷新检查当前配置");
}
