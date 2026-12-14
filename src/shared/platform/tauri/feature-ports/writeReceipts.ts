import { isChangeSnapshotId } from "../../../features/change-snapshots";
import {
  TARGET_RECEIPT_OUTCOMES,
  TARGET_RECEIPT_STAGES,
  isValidWriteMetadataValue,
  type TargetReceipt,
  type WriteRequest,
} from "../../../features/write-receipts";
import {
  hasExactKeys,
  hasRequiredAndOptionalKeys,
  isOneOf,
  isRecord,
} from "./validation";

const SAFE_REASON_CODE_PATTERN = /^[a-z][a-z0-9_]{0,63}$/u;

export function assertWriteRequest(
  write: WriteRequest,
  expectedTargetId: string,
): WriteRequest {
  if (
    !isRecord(write) ||
    !hasExactKeys(write, [
      "operationId",
      "requestDigest",
      "targetId",
      "expectedRevision",
      "previewId",
    ]) ||
    !isValidWriteMetadataValue(write.operationId) ||
    !isValidWriteMetadataValue(write.requestDigest) ||
    !isValidWriteMetadataValue(write.targetId) ||
    !isValidWriteMetadataValue(write.expectedRevision) ||
    !isValidWriteMetadataValue(write.previewId) ||
    write.targetId !== expectedTargetId
  ) {
    throw new Error("Write request is invalid");
  }
  return {
    operationId: write.operationId,
    requestDigest: write.requestDigest,
    targetId: write.targetId,
    expectedRevision: write.expectedRevision,
    previewId: write.previewId,
  };
}

export function assertUnversionedWriteRequest(
  write: WriteRequest,
  expectedTargetId: string,
): WriteRequest {
  const checked = assertWriteRequest(write, expectedTargetId);
  if (
    checked.expectedRevision !== "unversioned" ||
    checked.previewId !== checked.operationId
  ) {
    throw new Error("Write request is invalid");
  }
  return checked;
}

export function assertBatchWriteRequest(write: WriteRequest): WriteRequest {
  const checked = assertWriteRequest(write, "batch");
  if (
    checked.expectedRevision !== "unversioned" ||
    checked.previewId === checked.operationId
  ) {
    throw new Error("Write request is invalid");
  }
  return checked;
}

export function parseTargetReceipt(
  value: unknown,
  expectedTargetIds?: string | readonly string[],
): TargetReceipt {
  if (
    !isRecord(value) ||
    !hasRequiredAndOptionalKeys(
      value,
      ["targetId", "stage", "reason", "outcome", "beforeRevision"],
      ["afterRevision", "snapshotId"],
    ) ||
    !isValidWriteMetadataValue(value.targetId) ||
    !isOneOf(value.stage, TARGET_RECEIPT_STAGES) ||
    typeof value.reason !== "string" ||
    !SAFE_REASON_CODE_PATTERN.test(value.reason) ||
    !isOneOf(value.outcome, TARGET_RECEIPT_OUTCOMES) ||
    !isValidWriteMetadataValue(value.beforeRevision) ||
    (value.afterRevision !== undefined &&
      value.afterRevision !== null &&
      !isValidWriteMetadataValue(value.afterRevision)) ||
    (value.snapshotId !== undefined &&
      value.snapshotId !== null &&
      !isChangeSnapshotId(value.snapshotId))
  ) {
    throw new Error("Write result is unavailable");
  }

  if (expectedTargetIds !== undefined) {
    const allowed = Array.isArray(expectedTargetIds)
      ? expectedTargetIds
      : [expectedTargetIds];
    if (!allowed.includes(value.targetId)) {
      throw new Error("Write result is unavailable");
    }
  }

  return {
    targetId: value.targetId,
    stage: value.stage,
    reason: value.reason,
    outcome: value.outcome,
    beforeRevision: value.beforeRevision,
    ...(typeof value.afterRevision === "string"
      ? { afterRevision: value.afterRevision }
      : {}),
    ...(typeof value.snapshotId === "string"
      ? { snapshotId: value.snapshotId }
      : {}),
  };
}

export type ParsedRejectionReceipt =
  | { status: "valid"; receipt: TargetReceipt }
  | { status: "invalid" }
  | { status: "absent" };

export function parseRejectionReceipt(
  error: unknown,
  expectedTargetIds?: string | readonly string[],
): ParsedRejectionReceipt {
  if (
    !isRecord(error) ||
    !Object.prototype.hasOwnProperty.call(error, "receipt")
  ) {
    return { status: "absent" };
  }
  if (error.receipt === undefined || error.receipt === null) {
    return { status: "absent" };
  }
  try {
    return {
      status: "valid",
      receipt: parseTargetReceipt(error.receipt, expectedTargetIds),
    };
  } catch {
    return { status: "invalid" };
  }
}
