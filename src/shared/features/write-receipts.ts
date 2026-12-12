export const TARGET_RECEIPT_STAGES = [
  "Lock",
  "PathPolicy",
  "Snapshot",
  "Backup",
  "Write",
  "Readback",
  "Rollback",
] as const;
export type TargetReceiptStage = (typeof TARGET_RECEIPT_STAGES)[number];

export const TARGET_RECEIPT_OUTCOMES = [
  "confirmed",
  "not_written",
  "rollback_verified",
  "rollback_failed",
  "unknown",
] as const;
export type TargetReceiptOutcome = (typeof TARGET_RECEIPT_OUTCOMES)[number];

export const TARGET_RECEIPT_REASONS = [
  "confirmed",
  "invalid_request",
  "operation_conflict",
  "path_rejected",
  "external_change",
  "lock_unavailable",
  "snapshot_failed",
  "snapshot_unrecognized_store",
  "backup_failed",
  "write_failed",
  "readback_failed",
  "rollback_failed",
  "permission_denied",
  "storage_full",
  "worker_failed",
  "batch_stopped",
  "no_change",
  "reconciliation_required",
  "preview_stale",
] as const;
export type KnownTargetReceiptReason = (typeof TARGET_RECEIPT_REASONS)[number];

export const WRITE_REQUEST_MAX_UTF8_BYTES = 512;

export interface WriteRequest {
  readonly operationId: string;
  readonly requestDigest: string;
  readonly targetId: string;
  readonly expectedRevision: string;
  readonly previewId: string;
}

export interface TargetReceipt {
  readonly targetId: string;
  readonly stage: TargetReceiptStage;
  readonly reason: string;
  readonly outcome: TargetReceiptOutcome;
  readonly beforeRevision: string;
  readonly afterRevision?: string;
  readonly snapshotId?: string;
}

const utf8Encoder = new TextEncoder();

export function hasWriteControlCharacters(value: string): boolean {
  for (const char of value) {
    const code = char.codePointAt(0) ?? 0;
    if (code <= 0x1f || (code >= 0x7f && code <= 0x9f)) {
      return true;
    }
  }
  return false;
}

export function utf8ByteLength(value: string): number {
  return utf8Encoder.encode(value).length;
}

export function isValidWriteMetadataValue(value: unknown): value is string {
  return (
    typeof value === "string" &&
    value.length > 0 &&
    utf8ByteLength(value) <= WRITE_REQUEST_MAX_UTF8_BYTES &&
    !hasWriteControlCharacters(value)
  );
}

export function createOperationId(): string {
  return globalThis.crypto.randomUUID();
}

export function createWriteRequest(input: {
  targetId: string;
  expectedRevision: string;
  previewId?: string;
  requestDigest?: string;
  operationId?: string;
}): WriteRequest {
  const operationId = input.operationId ?? createOperationId();
  const requestDigest = input.requestDigest ?? createOperationId();
  const previewId = input.previewId ?? operationId;
  return Object.freeze({
    operationId,
    requestDigest,
    targetId: input.targetId,
    expectedRevision: input.expectedRevision,
    previewId,
  });
}

export class WriteReceiptCommandError extends Error {
  readonly code?: string;
  readonly receipt?: TargetReceipt;

  constructor(options: {
    name?: string;
    message?: string;
    code?: string;
    receipt?: TargetReceipt;
  }) {
    super(options.message ?? "write_command_failed");
    this.name = options.name ?? "WriteReceiptCommandError";
    if (options.code !== undefined) this.code = options.code;
    if (options.receipt !== undefined) this.receipt = options.receipt;
  }
}

export function isTargetReceiptShape(value: unknown): value is TargetReceipt {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    return false;
  }
  const candidate = value as Record<string, unknown>;
  return (
    isValidWriteMetadataValue(candidate.targetId) &&
    typeof candidate.stage === "string" &&
    TARGET_RECEIPT_STAGES.some((item) => item === candidate.stage) &&
    typeof candidate.reason === "string" &&
    /^[a-z][a-z0-9_]{0,63}$/u.test(candidate.reason) &&
    typeof candidate.outcome === "string" &&
    TARGET_RECEIPT_OUTCOMES.some((item) => item === candidate.outcome) &&
    isValidWriteMetadataValue(candidate.beforeRevision) &&
    (candidate.afterRevision === undefined ||
      isValidWriteMetadataValue(candidate.afterRevision)) &&
    (candidate.snapshotId === undefined ||
      isValidWriteMetadataValue(candidate.snapshotId))
  );
}

export function extractTargetReceipt(error: unknown): TargetReceipt | null {
  if (typeof error !== "object" || error === null || !("receipt" in error)) {
    return null;
  }
  const candidate = (error as { receipt?: unknown }).receipt;
  return isTargetReceiptShape(candidate) ? candidate : null;
}
