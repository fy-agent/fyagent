// Work on code points so a shared high surrogate is never rendered alone.
export function InlineDiff({
  original,
  proposed,
}: {
  original: string;
  proposed: string;
}) {
  const before = Array.from(original);
  const after = Array.from(proposed);
  const limit = Math.min(before.length, after.length);
  let first = 0;
  while (first < limit && before[first] === after[first]) first++;
  let tail = 0;
  while (
    first + tail < limit &&
    before[before.length - 1 - tail] === after[after.length - 1 - tail]
  )
    tail++;
  const removed = before.slice(first, before.length - tail).join("");
  const added = after.slice(first, after.length - tail).join("");
  return (
    <p className="fy-selection-diff" aria-label="改写前后对比">
      {before.slice(0, first).join("")}
      {removed && <del aria-label="原文">{removed}</del>}
      {added && <ins aria-label="改写后">{added}</ins>}
      {before.slice(before.length - tail).join("")}
    </p>
  );
}
