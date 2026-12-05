import { useEffect, useState } from "react";
import { QUOTA_STALE_THRESHOLD_MS } from "./formatters";

/**
 * Tracks wall-clock freshness and schedules a single exact wake-up right after
 * the earliest tracked timestamp crosses the 15-minute staleness threshold.
 */
export function useFreshnessClock(
  timestamps: ReadonlyArray<number | null | undefined>,
  enabled = true,
): { nowMs: number; markFreshNow: () => void } {
  const [nowMs, setNowMs] = useState(() => Date.now());

  const nextDeadlineMs = (() => {
    let earliest = Infinity;
    for (const ts of timestamps) {
      if (typeof ts !== "number" || !Number.isFinite(ts)) continue;
      const deadline = ts + QUOTA_STALE_THRESHOLD_MS;
      if (deadline > nowMs && deadline < earliest) {
        earliest = deadline;
      }
    }
    return earliest;
  })();

  useEffect(() => {
    if (!enabled || !Number.isFinite(nextDeadlineMs)) return;
    const delayMs = Math.max(0, nextDeadlineMs - Date.now()) + 50;
    const timer = window.setTimeout(() => {
      setNowMs(Date.now());
    }, delayMs);
    return () => window.clearTimeout(timer);
  }, [enabled, nextDeadlineMs]);

  return {
    nowMs,
    markFreshNow: () => setNowMs(Date.now()),
  };
}
