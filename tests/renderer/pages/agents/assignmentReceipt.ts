import type {
  BatchAssignmentMutationArgs,
  BatchAssignmentMutationResponse,
} from "@/shared/features/bulk-assignment";

export function assignmentReceipt(
  args: BatchAssignmentMutationArgs,
): BatchAssignmentMutationResponse {
  return {
    snapshotId: "77777777-aaaa-4aaa-8aaa-aaaaaaaaaaa2",
    contractVersion: 2,
    operationId: args.operationId,
    submittedCount: args.ids.length,
    confirmedNetChangedCount: args.ids.length,
    pendingVerificationCount: 0,
    conflictCount: 0,
    failedCount: 0,
    items: args.ids.map((id) => ({ id, status: "confirmed" as const })),
  };
}
