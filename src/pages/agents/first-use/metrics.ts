import type { FirstUseEnvironmentState } from "./contracts";

export const FIRST_USE_READY_MEDIAN_TARGET_MS = 30_000 as const;
export const FIRST_USE_READY_P90_TARGET_MS = 120_000 as const;

export const FIRST_USE_ENVIRONMENTS: readonly FirstUseEnvironmentState[] = [
  "ready",
  "missing_account",
  "not_installed",
  "offline",
] as const;

export interface FirstUseRealKpiSample {
  readonly kind: "real";
  readonly environment: FirstUseEnvironmentState;
  readonly completed: boolean;
  /** Elapsed time from canvas interactive to manual user confirmation of real result. */
  readonly elapsedMs: number | null;
  readonly reusedWithin7Days: boolean;
}

export interface FirstUseSampleDemoKpiRecord {
  readonly kind: "sample_demo";
  readonly environment: FirstUseEnvironmentState;
  readonly sampleId: string;
}

export type FirstUseKpiSample =
  | FirstUseRealKpiSample
  | FirstUseSampleDemoKpiRecord;

export interface EnvironmentKpiBreakdown {
  readonly totalRealSessions: number;
  readonly completedRealSessions: number;
  readonly completionRate: number | null;
  readonly sevenDayReuseRate: number | null;
  readonly medianMs: number | null;
  readonly p90Ms: number | null;
}

export interface ReadyTargetCompliance {
  readonly medianTargetMs: typeof FIRST_USE_READY_MEDIAN_TARGET_MS;
  readonly p90TargetMs: typeof FIRST_USE_READY_P90_TARGET_MS;
  readonly medianMs: number | null;
  readonly p90Ms: number | null;
  readonly medianMet: boolean | null;
  readonly p90Met: boolean | null;
  readonly completedSampleCount: number;
}

export interface FirstUseKpiSummary {
  readonly overall: EnvironmentKpiBreakdown;
  readonly byEnvironment: Record<
    FirstUseEnvironmentState,
    EnvironmentKpiBreakdown
  >;
  readonly readyTargetCompliance: ReadyTargetCompliance;
  /** Count of sample_demo events strictly excluded from completion & reuse metrics. */
  readonly excludedSampleCount: number;
}

function validDurations(samples: readonly FirstUseRealKpiSample[]): number[] {
  return samples
    .filter(
      (sample): sample is FirstUseRealKpiSample & { elapsedMs: number } =>
        sample.completed &&
        typeof sample.elapsedMs === "number" &&
        Number.isFinite(sample.elapsedMs) &&
        sample.elapsedMs >= 0,
    )
    .map((sample) => sample.elapsedMs)
    .sort((a, b) => a - b);
}

function computeMedian(sorted: readonly number[]): number | null {
  if (sorted.length === 0) return null;
  const mid = Math.floor(sorted.length / 2);
  if (sorted.length % 2 === 1) {
    return sorted[mid] ?? null;
  }
  const lower = sorted[mid - 1];
  const upper = sorted[mid];
  if (lower === undefined || upper === undefined) return null;
  return (lower + upper) / 2;
}

function computeNearestRankPercentile(
  sorted: readonly number[],
  percentile: number,
): number | null {
  if (sorted.length === 0) return null;
  const index = Math.min(
    sorted.length - 1,
    Math.max(0, Math.ceil(sorted.length * percentile) - 1),
  );
  return sorted[index] ?? null;
}

function summarizeGroup(
  realSamples: readonly FirstUseRealKpiSample[],
): EnvironmentKpiBreakdown {
  const totalRealSessions = realSamples.length;
  const completedRealSessions = realSamples.filter(
    (sample) => sample.completed,
  ).length;
  const reusedCount = realSamples.filter(
    (sample) => sample.reusedWithin7Days,
  ).length;
  const durations = validDurations(realSamples);

  return {
    totalRealSessions,
    completedRealSessions,
    completionRate:
      totalRealSessions > 0 ? completedRealSessions / totalRealSessions : null,
    sevenDayReuseRate:
      totalRealSessions > 0 ? reusedCount / totalRealSessions : null,
    medianMs: computeMedian(durations),
    p90Ms: computeNearestRankPercentile(durations, 0.9),
  };
}

/**
 * Pure AC-5E KPI summarizer.
 * Strictly excludes 100% of `kind === "sample_demo"` records from completion rate,
 * latency percentiles, and 7-day reuse rate across all environments.
 */
export function summarizeFirstUseKpi(
  samples: readonly FirstUseKpiSample[],
): FirstUseKpiSummary {
  const realSamples: FirstUseRealKpiSample[] = [];
  let excludedSampleCount = 0;

  for (const sample of samples) {
    if (sample.kind === "sample_demo") {
      excludedSampleCount += 1;
      continue;
    }
    realSamples.push(sample);
  }

  const byEnvironment = Object.fromEntries(
    FIRST_USE_ENVIRONMENTS.map((env) => [
      env,
      summarizeGroup(
        realSamples.filter((sample) => sample.environment === env),
      ),
    ]),
  ) as Record<FirstUseEnvironmentState, EnvironmentKpiBreakdown>;

  const ready = byEnvironment.ready;
  const readyDurations = validDurations(
    realSamples.filter((sample) => sample.environment === "ready"),
  );

  return {
    overall: summarizeGroup(realSamples),
    byEnvironment,
    readyTargetCompliance: {
      medianTargetMs: FIRST_USE_READY_MEDIAN_TARGET_MS,
      p90TargetMs: FIRST_USE_READY_P90_TARGET_MS,
      medianMs: ready.medianMs,
      p90Ms: ready.p90Ms,
      medianMet:
        ready.medianMs === null
          ? null
          : ready.medianMs <= FIRST_USE_READY_MEDIAN_TARGET_MS,
      p90Met:
        ready.p90Ms === null
          ? null
          : ready.p90Ms <= FIRST_USE_READY_P90_TARGET_MS,
      completedSampleCount: readyDurations.length,
    },
    excludedSampleCount,
  };
}
