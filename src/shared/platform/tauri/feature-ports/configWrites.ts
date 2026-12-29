import { invoke } from "@tauri-apps/api/core";
import * as z from "zod/mini";
import type { WriteRequest } from "../../../features/write-receipts";
import { isChangeSnapshotId } from "../../../features/change-snapshots";
import { assertWriteRequest } from "./writeReceipts";
import { isRecord } from "./validation";

const states = [
  "pending_verification",
  "conflict",
  "failed",
  "confirmed",
  "unchanged",
] as const;
const snapshot = z.optional(z.string().check(z.refine(isChangeSnapshotId)));
const item = z.strictObject({
  index: z.int(),
  state: z.enum(states),
  committed: z.boolean(),
  snapshotId: snapshot,
});
const receiptSchema = z.strictObject({
  operationId: z.string(),
  previewId: z.string(),
  requestDigest: z.string(),
  targetId: z.string(),
  submittedCount: z.int(),
  confirmedNetChangedCount: z.int(),
  pendingVerificationCount: z.int(),
  conflictCount: z.int(),
  failedCount: z.int(),
  state: z.enum(states),
  snapshotId: snapshot,
  items: z.array(item).check(z.minLength(1), z.maxLength(512)),
});
type Receipt = z.infer<typeof receiptSchema>;
type ConfigTarget =
  | "mcp.upsert"
  | "mcp.delete"
  | "prompt.upsert"
  | "prompt.delete"
  | "prompt.enable";
const digest = /^[0-9a-f]{64}$/u;

export function parseWritePreview(
  raw: unknown,
  targetId: string,
): WriteRequest {
  if (
    !isRecord(raw) ||
    !isChangeSnapshotId(raw.operationId) ||
    !isChangeSnapshotId(raw.previewId) ||
    typeof raw.requestDigest !== "string" ||
    !digest.test(raw.requestDigest) ||
    typeof raw.expectedRevision !== "string" ||
    !digest.test(raw.expectedRevision) ||
    raw.targetId !== targetId
  )
    throw new Error("无法核对本次更改，请刷新后重试");
  return assertWriteRequest(
    {
      ...raw,
      operationId: raw.operationId,
      previewId: raw.previewId,
      requestDigest: raw.requestDigest,
      expectedRevision: raw.expectedRevision,
      targetId,
    },
    targetId,
  );
}

function verifiedReceipt(
  raw: unknown,
  write: Pick<
    WriteRequest,
    "operationId" | "targetId" | "requestDigest" | "previewId"
  >,
  count: number,
): Receipt | undefined {
  const parsed = receiptSchema.safeParse(raw);
  if (!parsed.success) return;
  const r = parsed.data;
  if (
    r.operationId !== write.operationId ||
    r.previewId !== write.previewId ||
    r.requestDigest !== write.requestDigest ||
    r.targetId !== write.targetId ||
    r.submittedCount !== count ||
    r.items.length !== count
  )
    return;
  const tally = (state: Receipt["state"]) =>
    r.items.filter((i) => i.state === state).length;
  if (
    r.items.some(
      (i, index) =>
        i.index !== index ||
        (i.state !== "pending_verification" &&
          i.committed !== (i.state === "confirmed")) ||
        (i.snapshotId !== undefined &&
          (i.state !== "confirmed" || i.snapshotId !== r.snapshotId)),
    )
  )
    return;
  if (
    r.confirmedNetChangedCount !== tally("confirmed") ||
    r.pendingVerificationCount !== tally("pending_verification") ||
    r.conflictCount !== tally("conflict") ||
    r.failedCount !== tally("failed") ||
    (r.snapshotId !== undefined && !r.confirmedNetChangedCount) ||
    states.find((s) => tally(s) > 0) !== r.state
  )
    return;
  return r;
}

const recoveredAssignment = z.strictObject({
  receipt: receiptSchema,
  ids: z
    .array(z.string().check(z.minLength(1), z.maxLength(1024)))
    .check(z.minLength(1), z.maxLength(512)),
  preconfigureOnly: z.boolean(),
});

export async function recoverAssignment(operationId: string) {
  const invalid = () => new Error("无法核对这次分配，请先刷新检查当前配置");
  if (!isChangeSnapshotId(operationId)) throw invalid();
  const parsed = recoveredAssignment.safeParse(
    await invoke<unknown>("get_write_operation_receipt", {
      operationId,
      resolveAssignment: true,
    }),
  );
  if (!parsed.success) throw invalid();
  const { receipt, ids } = parsed.data;
  if (
    receipt.operationId !== operationId ||
    !isChangeSnapshotId(receipt.previewId) ||
    !digest.test(receipt.requestDigest) ||
    !["mcp.bulk", "skill.bulk", "mcp.toggle"].includes(receipt.targetId) ||
    new Set(ids).size !== ids.length ||
    ids.some((id) => !id.trim()) ||
    !verifiedReceipt(receipt, receipt, ids.length)
  )
    throw invalid();
  return parsed.data;
}

const UNVERIFIED_WRITE_ERROR =
  "暂时无法核对更改结果，请先检查当前配置，避免重复提交";

export async function lookupRecorded(
  write: WriteRequest,
  count: number,
): Promise<Receipt> {
  const raw = await invoke<unknown>("get_write_operation_receipt", {
    operationId: write.operationId,
  });
  const result = verifiedReceipt(raw, write, count);
  if (!result) throw new Error(UNVERIFIED_WRITE_ERROR);
  return result;
}

// Only a read may follow an uncertain command. Never issue a new operation
// or replay the mutation to discover whether the first one committed.
export async function submitRecorded(
  write: WriteRequest,
  count: number,
  send: () => Promise<unknown>,
): Promise<Receipt> {
  let result: Receipt | undefined;
  try {
    result = verifiedReceipt(await send(), write, count);
  } catch {
    /* recover below */
  }
  if (!result || result.state === "pending_verification") {
    try {
      result = await lookupRecorded(write, count);
    } catch {
      /* keep only the verified partial outcome */
    }
  }
  if (!result) throw new Error(UNVERIFIED_WRITE_ERROR);
  return result;
}

export interface ConfigWriteOutcome {
  changed: boolean;
  snapshotId: string | null;
}

export async function writeConfig(
  targetId: ConfigTarget,
  fields: Record<string, unknown>,
  send: (write: WriteRequest) => Promise<unknown>,
): Promise<ConfigWriteOutcome> {
  const write = parseWritePreview(
    await invoke<unknown>("preview_user_config_write", {
      request: { ...fields, targetId },
    }),
    targetId,
  );
  const result = await submitRecorded(write, 1, () => send(write));
  const state = result.state;
  if (state === "confirmed" || state === "unchanged") {
    const changed = state === "confirmed";
    return {
      changed,
      snapshotId: changed ? (result.snapshotId ?? null) : null,
    };
  }
  throw new Error(
    state === "conflict"
      ? "配置已改变，请刷新后重新确认"
      : state === "failed"
        ? "未能保存，请检查当前配置后重试"
        : "结果待核对，请先检查当前配置，避免重复提交",
  );
}
