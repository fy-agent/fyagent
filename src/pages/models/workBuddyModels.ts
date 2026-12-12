export {
  classifyModelType,
  groupModelIds,
  type ModelIdGroup,
} from "../../domain/configuration/modelFamilies";

export function addUniqueModelIds(
  current: readonly string[],
  incoming: readonly string[],
): string[] {
  const seen = new Set<string>();
  const result: string[] = [];
  for (const raw of [...current, ...incoming]) {
    const id = raw.trim();
    if (!id || seen.has(id)) continue;
    seen.add(id);
    result.push(id);
  }
  return result;
}

export function splitWorkBuddyDraft(
  draftIds: readonly string[],
  fetchedSourceIds: ReadonlySet<string>,
): { selectedModelIds: string[]; manualModelIds: string[] } {
  const selectedModelIds: string[] = [];
  const manualModelIds: string[] = [];
  const seen = new Set<string>();

  for (const raw of draftIds) {
    const id = raw.trim();
    if (!id || seen.has(id)) continue;
    seen.add(id);
    if (fetchedSourceIds.has(id)) selectedModelIds.push(id);
    else manualModelIds.push(id);
  }

  return { selectedModelIds, manualModelIds };
}

export function nativeErrorCode(error: unknown): string | null {
  if (typeof error !== "object" || error === null || !("code" in error)) {
    return null;
  }
  return typeof error.code === "string" ? error.code : null;
}

export function filterModelIds(
  ids: readonly string[],
  query: string,
): string[] {
  const needle = query.trim().toLocaleLowerCase("en-US");
  if (!needle) return [...ids];
  return ids.filter((id) => id.toLocaleLowerCase("en-US").includes(needle));
}
