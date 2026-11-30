const versionPattern =
  /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-([a-zA-Z0-9-]+(?:\.[a-zA-Z0-9-]+)*))?(?:\+[a-zA-Z0-9-]+(?:\.[a-zA-Z0-9-]+)*)?$/;

export function parseSemver(version: string) {
  const match = versionPattern.exec(version);
  const prerelease = match?.[4]?.split(".") ?? [];
  if (!match || prerelease.some((id) => /^0\d+$/.test(id))) {
    throw new Error("发布版本号无效");
  }
  return { core: match.slice(1, 4), prerelease };
}

// Compare digit strings without losing precision above Number.MAX_SAFE_INTEGER.
function compareIdentifier(a: string, b: string): number {
  if (a === b) return 0;
  const aNumeric = /^\d+$/.test(a);
  const bNumeric = /^\d+$/.test(b);
  if (aNumeric !== bNumeric) return aNumeric ? -1 : 1;
  if (aNumeric && a.length !== b.length) return Math.sign(a.length - b.length);
  return a < b ? -1 : 1;
}

export function compareSemver(a: string, b: string): number {
  const left = parseSemver(a);
  const right = parseSemver(b);
  for (const [i, part] of left.core.entries()) {
    const order = compareIdentifier(part, right.core[i]);
    if (order !== 0) return order;
  }

  const leftIds = left.prerelease;
  const rightIds = right.prerelease;
  if (leftIds.length === 0 || rightIds.length === 0)
    return Math.sign(rightIds.length - leftIds.length);
  for (let i = 0; i < Math.min(leftIds.length, rightIds.length); i++) {
    const order = compareIdentifier(leftIds[i], rightIds[i]);
    if (order !== 0) return order;
  }
  return Math.sign(leftIds.length - rightIds.length);
}

export function isNewerVersion(remote: string, current: string): boolean {
  return compareSemver(remote, current) > 0;
}
