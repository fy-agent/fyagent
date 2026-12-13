import * as z from "zod/mini";
import { invoke } from "@tauri-apps/api/core";
import { MCP_TARGET_IDS, SKILL_TARGET_IDS } from "../../../features/directory";
import {
  isChangeSnapshotId,
  type PendingAssignment,
} from "../../../features/change-snapshots";

const MAX_OPERATIONS = 512;
// Temporary isolated 7+2 MCP audit targets; switch to MCP_AUDIT_TARGET_IDS from ../../../features/directory on merge.
const MCP_EXTENDED_TARGET_IDS = ["gemini", "hermes"] as const;
const MCP_AUDIT_TARGET_IDS = [
  ...MCP_TARGET_IDS,
  ...MCP_EXTENDED_TARGET_IDS,
] as const;
const MCP_AUDIT_TARGETS_SET = new Set<string>(MCP_AUDIT_TARGET_IDS);
const SKILL_TARGETS_SET = new Set<string>(SKILL_TARGET_IDS);
const uuid = z.string().check(z.refine(isChangeSnapshotId));
const indexInt = z.int().check(z.minimum(0), z.maximum(MAX_OPERATIONS - 1));
const missingInt = z.int().check(z.minimum(0), z.maximum(MAX_OPERATIONS));
const pending = z.strictObject({
  operationId: uuid,
  targetId: z.enum(["mcp.bulk", "mcp.toggle", "skill.bulk"]),
  preconfigureOnly: z.boolean(),
  state: z.enum([
    "pending_verification",
    "confirmed",
    "conflict",
    "failed",
    "unchanged",
  ]),
  snapshotId: z.nullable(uuid),
  changedIndices: z.array(indexInt).check(z.maxLength(MAX_OPERATIONS)),
  missingCount: missingInt,
  operations: z
    .array(
      z.strictObject({
        id: z.string().check(z.minLength(1), z.maxLength(1024)),
        target: z.string(),
        enabled: z.boolean(),
      }),
    )
    .check(z.maxLength(MAX_OPERATIONS)),
});

function invalid(): never {
  throw new Error("暂时无法核对上一次分配，请刷新后再试");
}

function parseRow(
  row: z.infer<typeof pending>,
  expectedKind?: "mcp" | "skill",
): PendingAssignment {
  const isSkill = row.targetId === "skill.bulk";
  if (expectedKind !== undefined && (expectedKind === "skill") !== isSkill) {
    invalid();
  }
  const total = row.operations.length + row.missingCount;
  if (
    total < 1 ||
    total > MAX_OPERATIONS ||
    (row.missingCount > 0 && row.state !== "conflict") ||
    (row.targetId === "mcp.toggle" && total !== 1) ||
    (row.state === "confirmed") !== (row.snapshotId !== null)
  ) {
    invalid();
  }
  if (row.state === "confirmed") {
    if (row.changedIndices.length === 0) invalid();
    let previous = -1;
    for (const idx of row.changedIndices) {
      if (idx <= previous || idx >= row.operations.length) invalid();
      previous = idx;
    }
  } else if (row.changedIndices.length !== 0) {
    invalid();
  }
  const targets = isSkill ? SKILL_TARGETS_SET : MCP_AUDIT_TARGETS_SET;
  const cells = new Set<string>();
  const operations = row.operations.map(({ id, target, enabled }) => {
    const cell = JSON.stringify([id, target]);
    if (!id.trim() || !targets.has(target) || cells.has(cell)) invalid();
    cells.add(cell);
    return {
      id,
      target: target as PendingAssignment["operations"][number]["target"],
      enabled,
    };
  });
  return {
    ...row,
    operations,
    changedIndices: [...row.changedIndices],
  };
}

export async function pendingAssignments(
  kind: "mcp" | "skill",
): Promise<PendingAssignment[]> {
  if (kind !== "mcp" && kind !== "skill") invalid();
  const result = z
    .array(pending)
    .safeParse(await invoke<unknown>("list_pending_assignments", { kind }));
  if (!result.success) invalid();
  const seen = new Set<string>();
  return result.data.map((row) => {
    if (seen.has(row.operationId)) invalid();
    seen.add(row.operationId);
    return parseRow(row, kind);
  });
}

const deliveryKey = z.string().check(z.regex(/^[0-9a-f]{64}$/));
const deliveries = new WeakMap<PendingAssignment, string>();
const delivered = z.strictObject({
  operationId: uuid,
  deliveryId: deliveryKey,
  delivered: z.literal(true),
});
const ack = z.strictObject({
  deliveryId: deliveryKey,
  operationId: uuid,
  acknowledged: z.literal(true),
  record: pending,
});

export async function acknowledgeAssignment(
  operationId: string,
): Promise<PendingAssignment> {
  if (!isChangeSnapshotId(operationId)) invalid();
  const result = ack.safeParse(
    await invoke<unknown>("acknowledge_assignment", { operationId }),
  );
  if (
    !result.success ||
    result.data.operationId !== operationId ||
    result.data.record.operationId !== operationId ||
    result.data.record.state === "pending_verification"
  ) {
    invalid();
  }
  const row = parseRow(result.data.record);
  deliveries.set(row, result.data.deliveryId);
  return row;
}

// The native journal stays discoverable until the renderer accepts this
// exact response. A lost first reply must survive a complete application exit.
export async function confirmAssignmentDelivery(
  record: PendingAssignment,
): Promise<void> {
  const deliveryId = deliveries.get(record);
  if (!deliveryId) invalid();
  const operationId = record.operationId;
  const result = delivered.safeParse(
    await invoke<unknown>("acknowledge_assignment", {
      operationId,
      deliveryId,
    }),
  );
  if (
    !result.success ||
    result.data.operationId !== operationId ||
    result.data.deliveryId !== deliveryId
  )
    invalid();
  deliveries.delete(record);
}
