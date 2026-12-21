import { useCallback, useEffect, useState } from "react";
import { QUOTA_STALE_THRESHOLD_MS } from "./formatters";

const MAX_TIMEOUT_MS = 2_147_483_000;

/**
 * Tracks wall-clock freshness and schedules a single exact wake-up right after
 * the earliest tracked timestamp crosses the 15-minute staleness threshold.
 * Self-rearms after early wake-ups and resynchronizes cleanly if the system
 * clock jumps backward.
 */
export function useFreshnessClock(
  timestamps: ReadonlyArray<number | null | undefined>,
  enabled = true,
): { nowMs: number; markFreshNow: () => void } {
  const [nowMs, setNowMs] = useState(() => Date.now());
  const [rearmToken, setRearmToken] = useState(0);

  let nextDeadlineMs = Infinity;
  for (const ts of timestamps) {
    if (typeof ts !== "number" || !Number.isFinite(ts)) continue;
    const deadline = ts + QUOTA_STALE_THRESHOLD_MS;
    if (deadline > nowMs && deadline < nextDeadlineMs) {
      nextDeadlineMs = deadline;
    }
  }

  useEffect(() => {
    if (!enabled) return;
    let timerId: number | null = null;
    let disposed = false;

    const clearTimer = () => {
      if (timerId !== null) {
        window.clearTimeout(timerId);
        timerId = null;
      }
    };

    const arm = () => {
      clearTimer();
      if (disposed || !Number.isFinite(nextDeadlineMs)) return;
      const remaining = nextDeadlineMs - Date.now();
      const delayMs =
        remaining <= 0 ? 0 : Math.min(MAX_TIMEOUT_MS, remaining + 50);
      timerId = window.setTimeout(() => {
        timerId = null;
        if (disposed) return;
        const current = Date.now();
        setNowMs(current);
        if (current < nextDeadlineMs) {
          arm();
        }
      }, delayMs);
    };

    const syncClock = () => {
      if (disposed) return;
      const current = Date.now();
      setNowMs((prev) =>
        current < prev ||
        (Number.isFinite(nextDeadlineMs) && current >= nextDeadlineMs)
          ? current
          : prev,
      );
      if (Number.isFinite(nextDeadlineMs) && current < nextDeadlineMs) {
        arm();
      }
    };

    arm();
    window.addEventListener("focus", syncClock);
    document.addEventListener("visibilitychange", syncClock);

    return () => {
      disposed = true;
      clearTimer();
      window.removeEventListener("focus", syncClock);
      document.removeEventListener("visibilitychange", syncClock);
    };
  }, [enabled, nextDeadlineMs, rearmToken]);

  const markFreshNow = useCallback(() => {
    setNowMs(Date.now());
    setRearmToken((token) => token + 1);
  }, []);

  return {
    nowMs,
    markFreshNow,
  };
}
