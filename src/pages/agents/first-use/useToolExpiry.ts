import { useEffect, useState } from "react";

const MAX_TIMEOUT_MS = 0x7fffffff;
const MAX_SAFE_DATE_MS = 8_640_000_000_000_000;

export interface ExpirableTool {
  expiresAt: number;
}

export function isValidToolExpiry(expiresAt: number): boolean {
  return (
    Number.isSafeInteger(expiresAt) &&
    expiresAt > 0 &&
    expiresAt <= MAX_SAFE_DATE_MS
  );
}

export function isToolExpired(expiresAt: number, now: number): boolean {
  return !isValidToolExpiry(expiresAt) || expiresAt <= now;
}

function findNextExpiry(
  tools: readonly ExpirableTool[] | undefined,
  after: number,
): number | null {
  if (!tools || tools.length === 0) return null;
  let nextExpiry: number | null = null;
  for (const tool of tools) {
    if (!isValidToolExpiry(tool.expiresAt)) continue;
    if (tool.expiresAt > after) {
      if (nextExpiry === null || tool.expiresAt < nextExpiry) {
        nextExpiry = tool.expiresAt;
      }
    }
  }
  return nextExpiry;
}

export function useToolExpiry(
  tools: readonly ExpirableTool[] | undefined,
  minNow = 0,
): [number, (nextNow?: number) => void] {
  const [clockNow, setClockNow] = useState(() => Date.now());
  const now = Math.max(clockNow, minNow);
  const nextExpiry = findNextExpiry(tools, now);

  useEffect(() => {
    if (nextExpiry === null) return;
    let timer: number | undefined;
    const schedule = () => {
      const current = Date.now();
      if (current >= nextExpiry) {
        timer = window.setTimeout(() => {
          setClockNow((prev) => Math.max(prev, Date.now(), current));
        }, 0);
        return;
      }
      const delay = Math.min(MAX_TIMEOUT_MS, nextExpiry - current);
      timer = window.setTimeout(() => {
        const live = Date.now();
        if (live >= nextExpiry) {
          setClockNow((prev) => Math.max(prev, live));
          return;
        }
        schedule();
      }, delay);
    };
    schedule();
    return () => {
      if (timer !== undefined) {
        window.clearTimeout(timer);
      }
    };
  }, [nextExpiry]);

  const refresh = (nextNow?: number) => {
    const live = nextNow ?? Date.now();
    setClockNow((prev) => (live > prev ? live : prev));
  };

  return [now, refresh];
}
