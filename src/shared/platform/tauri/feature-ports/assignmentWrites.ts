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
  parseWritePreview,
  submitRecorded,
} from "./configWrites";

interface Binding {
  ids: string[];
  write: WriteRequest;
}
type Result = Awaited<ReturnType<typeof submitRecorded>>;
function project(
  ids: string[],
  result: Result,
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
async function submit(
  targetId: AssignmentKind,
  operations: BatchToggleOperation[],
  operationId = createOperationId(),
  preconfigureOnly = false,
  remember?: (binding: Binding) => void,
) {
  const request = { operationId, targetId, operations, preconfigureOnly };
  const ids = operations.map((o) => o.id);
  let write: WriteRequest;
  try {
    write = parseWritePreview(
      await invoke<unknown>("preview_assignment_write", { request }),
      targetId,
    );
    if (write.operationId !== operationId) throw new Error();
  } catch {
    throw Object.assign(new Error("未能核对分配，请刷新后重试"), {
      outcome: "uncommitted",
    });
  }
  remember?.({ ids, write });
  return submitRecorded(write, ids.length, () =>
    invoke<unknown>("apply_assignment_write", { request, write }),
  );
}
export function createAssignmentWrites(): Pick<
  ChangeSnapshotsPort,
  "assign" | "lookupAssignment"
> {
  // Keep only the local index-to-ID mapping and receipt binding. Never cache server specs.
  const records = new Map<string, Binding>();
  return {
    async assign(targetId, args) {
      const operations = args.ids.map((id) => ({
        id,
        target: args.target,
        enabled: args.enabled,
        expectedIdentity: args.expectedIdentities?.[id],
      }));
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
      return { contractVersion: 1, ...project(args.ids, result) };
    },
    async lookupAssignment(operationId) {
      const binding = records.get(operationId);
      if (!binding) throw new Error("无法核对这次分配，请先刷新检查当前配置");
      return project(
        binding.ids,
        await lookupRecorded(binding.write, binding.ids.length),
      );
    },
  };
}
export async function submitMatrix(
  targetId: AssignmentKind,
  operations: BatchToggleOperation[],
) {
  const result = await submit(targetId, operations);
  if (result.state === "unchanged") return { snapshotId: null };
  if (result.state === "confirmed" && result.snapshotId)
    return { snapshotId: result.snapshotId };
  throw new Error("未能确认全部分配，请先刷新检查当前配置");
}
