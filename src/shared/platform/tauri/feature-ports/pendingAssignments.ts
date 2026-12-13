import * as z from "zod/mini";
import { invoke } from "@tauri-apps/api/core";
import { MCP_TARGET_IDS, SKILL_TARGET_IDS } from "../../../features/directory";
import {
  isChangeSnapshotId,
  type PendingAssignment,
} from "../../../features/change-snapshots";

const uuid = z.string().check(z.refine(isChangeSnapshotId));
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
  operations: z
    .array(
      z.strictObject({
        id: z.string().check(z.minLength(1), z.maxLength(1024)),
        target: z.string(),
        enabled: z.boolean(),
      }),
    )
    .check(z.minLength(1), z.maxLength(512)),
});

function invalid(): never {
  throw new Error("暂时无法核对上一次分配，请刷新后再试");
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
  const targets = new Set<string>(
    kind === "mcp" ? MCP_TARGET_IDS : SKILL_TARGET_IDS,
  );
  return result.data.map((row) => {
    const cells = new Set<string>();
    if (
      seen.has(row.operationId) ||
      (kind === "skill") !== (row.targetId === "skill.bulk") ||
      (row.targetId === "mcp.toggle" && row.operations.length !== 1) ||
      (row.state === "confirmed") !== (row.snapshotId !== null)
    )
      invalid();
    seen.add(row.operationId);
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
    return { ...row, operations };
  });
}
const ack = z.strictObject({
  operationId: uuid,
  acknowledged: z.literal(true),
});
export async function acknowledgeAssignment(
  operationId: string,
): Promise<void> {
  if (!isChangeSnapshotId(operationId)) invalid();
  const result = ack.safeParse(
    await invoke<unknown>("acknowledge_assignment", { operationId }),
  );
  if (!result.success || result.data.operationId !== operationId) invalid();
}
