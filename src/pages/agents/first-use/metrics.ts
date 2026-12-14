import {
  parseWorkbenchFirstUseSampleResult,
  type WorkbenchTaskPort,
} from "../../../shared/features/workbench-task";
export type { WorkbenchFirstUseSample } from "../../../shared/features/workbench-task";
import type { FirstUseEnvironmentState } from "./contracts";

export const FIRST_USE_READY_MEDIAN_TARGET_MS = 30_000 as const;
export const FIRST_USE_READY_P90_TARGET_MS = 120_000 as const;

export const FIRST_USE_ENVIRONMENTS: readonly FirstUseEnvironmentState[] = [
  "ready",
  "missing_account",
  "not_installed",
  "offline",
] as const;

/**
 * Outcome of a completed 7-day reuse observation window after first valid completion:
 * - `true` / `false`: full 7-day window after first valid completion has elapsed and reuse was observed / not observed.
 * - `null`: session is not yet completed or its 7-day observation window is not yet complete (immature / pending)
 *   and must be excluded from the 7-day reuse denominator.
 */
export type FirstUseSevenDayReuseObservation = boolean | null;

export interface FirstUseRealKpiSample {
  readonly kind: "real";
  readonly environment: FirstUseEnvironmentState;
  readonly completed: boolean;
  /** Elapsed time from canvas interactive to manual user confirmation of real result. */
  readonly elapsedMs: number | null;
  /**
   * 7-day reuse outcome after a complete 7-day observation window following first valid completion,
   * or `null` when uncompleted or not yet mature.
   */
  readonly reusedWithin7Days: FirstUseSevenDayReuseObservation;
}

export type FirstUseLocalKpiPort = Pick<
  WorkbenchTaskPort,
  "isProjectBound" | "readFirstUseSample"
>;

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

function isValidDuration(elapsedMs: number | null): elapsedMs is number {
  return (
    typeof elapsedMs === "number" &&
    Number.isFinite(elapsedMs) &&
    elapsedMs >= 0
  );
}

function validDurations(samples: readonly FirstUseRealKpiSample[]): number[] {
  return samples
    .filter(
      (sample): sample is FirstUseRealKpiSample & { elapsedMs: number } =>
        sample.completed && isValidDuration(sample.elapsedMs),
    )
    .map((sample) => (sample.elapsedMs === 0 ? 0 : sample.elapsedMs))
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
  percentilePercent: number,
): number | null {
  if (sorted.length === 0) return null;
  const rank = Math.floor((sorted.length * percentilePercent + 99) / 100);
  const index = Math.min(sorted.length - 1, Math.max(0, rank - 1));
  return sorted[index] ?? null;
}

function summarizeGroup(
  realSamples: readonly FirstUseRealKpiSample[],
): EnvironmentKpiBreakdown {
  const totalRealSessions = realSamples.length;
  const completedRealSessions = realSamples.filter(
    (sample) => sample.completed,
  ).length;
  let matureSevenDaySessions = 0;
  let reusedCount = 0;

  for (const sample of realSamples) {
    if (sample.completed && typeof sample.reusedWithin7Days === "boolean") {
      matureSevenDaySessions += 1;
      if (sample.reusedWithin7Days) {
        reusedCount += 1;
      }
    }
  }

  const durations = validDurations(realSamples);

  return {
    totalRealSessions,
    completedRealSessions,
    completionRate:
      totalRealSessions > 0 ? completedRealSessions / totalRealSessions : null,
    sevenDayReuseRate:
      matureSevenDaySessions > 0 ? reusedCount / matureSevenDaySessions : null,
    medianMs: computeMedian(durations),
    p90Ms: computeNearestRankPercentile(durations, 90),
  };
}

/**
 * Pure AC-5E KPI summarizer.
 * Strictly excludes 100% of `kind === "sample_demo"` records from completion rate,
 * latency percentiles, and 7-day reuse rate across all environments.
 * Only completed real sessions (`completed: true`) with a mature boolean `reusedWithin7Days`
 * enter the 7-day reuse denominator, while immediate completion rate keeps `totalRealSessions`.
 * Ready target compliance stays indeterminate (`null`) whenever any completed ready session
 * lacks a valid non-negative finite duration.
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
  const hasCompleteReadyTimings =
    ready.completedRealSessions > 0 &&
    readyDurations.length === ready.completedRealSessions;

  return {
    overall: summarizeGroup(realSamples),
    byEnvironment,
    readyTargetCompliance: {
      medianTargetMs: FIRST_USE_READY_MEDIAN_TARGET_MS,
      p90TargetMs: FIRST_USE_READY_P90_TARGET_MS,
      medianMs: ready.medianMs,
      p90Ms: ready.p90Ms,
      medianMet:
        !hasCompleteReadyTimings || ready.medianMs === null
          ? null
          : ready.medianMs <= FIRST_USE_READY_MEDIAN_TARGET_MS,
      p90Met:
        !hasCompleteReadyTimings || ready.p90Ms === null
          ? null
          : ready.p90Ms <= FIRST_USE_READY_P90_TARGET_MS,
      completedSampleCount: readyDurations.length,
    },
    excludedSampleCount,
  };
}

/** Read the current local observation without uploading or caching it. */
export async function readLocalFirstUseKpi(
  port: FirstUseLocalKpiPort,
): Promise<FirstUseKpiSummary> {
  if (
    port?.isProjectBound === false ||
    typeof port?.readFirstUseSample !== "function"
  ) {
    throw new Error("unavailable");
  }
  const sample = parseWorkbenchFirstUseSampleResult(
    await port.readFirstUseSample(),
  );
  if (!sample.ok) throw new Error(sample.error);
  return summarizeFirstUseKpi(sample.value === null ? [] : [sample.value]);
}
