export const DEFAULT_VISIBLE_MODEL_CHIP_LIMIT = 6;

export interface ModelChipPartition {
  readonly visibleIds: readonly string[];
  readonly totalCount: number;
  readonly hiddenCount: number;
  readonly isCollapsible: boolean;
}

export function partitionModelChips(
  ids: readonly string[],
  options: {
    readonly limit?: number;
    readonly selectedId?: string;
    readonly selectedIds?: readonly string[];
    readonly expanded: boolean;
  },
): ModelChipPartition {
  const limit = options.limit ?? DEFAULT_VISIBLE_MODEL_CHIP_LIMIT;
  const totalCount = ids.length;
  if (!Number.isFinite(limit) || limit <= 0 || totalCount <= limit) {
    return {
      visibleIds: ids,
      totalCount,
      hiddenCount: 0,
      isCollapsible: false,
    };
  }

  const selectedSet = new Set<string>();
  if (options.selectedId) selectedSet.add(options.selectedId);
  if (options.selectedIds) {
    for (const id of options.selectedIds) selectedSet.add(id);
  }

  const compact: string[] = [];
  const seen = new Set<string>();
  for (let index = 0; index < ids.length; index += 1) {
    const id = ids[index];
    if (seen.has(id)) continue;
    if (index < limit || selectedSet.has(id)) {
      seen.add(id);
      compact.push(id);
    }
  }

  const hiddenCount = Math.max(0, totalCount - compact.length);
  const isCollapsible = hiddenCount > 0;
  return {
    visibleIds: options.expanded || !isCollapsible ? ids : compact,
    totalCount,
    hiddenCount: options.expanded ? 0 : hiddenCount,
    isCollapsible,
  };
}

export function modelGroupDisplayLabel(type: string): string {
  if (type === "image") return "生图模型";
  return type;
}
