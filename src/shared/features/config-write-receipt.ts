import { isChangeSnapshotId } from "./change-snapshots";

export function extractConfigWriteSnapshotId(
  receipt: { readonly snapshotId?: string | null } | boolean | void,
): string | null {
  return receipt &&
    typeof receipt === "object" &&
    isChangeSnapshotId(receipt.snapshotId)
    ? receipt.snapshotId
    : null;
}
