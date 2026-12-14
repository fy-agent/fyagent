import { describe, expect, it, vi } from "vitest";

import {
  FIRST_USE_ENVIRONMENTS,
  FIRST_USE_READY_MEDIAN_TARGET_MS,
  FIRST_USE_READY_P90_TARGET_MS,
  readLocalFirstUseKpi,
  summarizeFirstUseKpi,
  type FirstUseKpiSample,
  type FirstUseLocalKpiPort,
  type WorkbenchFirstUseSample,
} from "@/pages/agents/first-use/metrics";

describe("AC-5E first-use KPI aggregation & sample exclusion", () => {
  it("excludes 100% of sample_demo records from completion rate, latency, and 7-day reuse", () => {
    const mixed: FirstUseKpiSample[] = [
      // Real ready samples (4 total: 3 completed, 2 reused within 7 days)
      {
        kind: "real",
        environment: "ready",
        completed: true,
        elapsedMs: 12_000,
        reusedWithin7Days: true,
      },
      {
        kind: "real",
        environment: "ready",
        completed: true,
        elapsedMs: 24_000,
        reusedWithin7Days: true,
      },
      {
        kind: "real",
        environment: "ready",
        completed: true,
        elapsedMs: 95_000,
        reusedWithin7Days: false,
      },
      {
        kind: "real",
        environment: "ready",
        completed: false,
        elapsedMs: null,
        reusedWithin7Days: false,
      },
      // Real missing_account sample
      {
        kind: "real",
        environment: "missing_account",
        completed: true,
        elapsedMs: 65_000,
        reusedWithin7Days: true,
      },
      // Sample demo records that MUST be 100% excluded (even if fast or marked reused in raw feed)
      {
        kind: "sample_demo",
        environment: "not_installed",
        sampleId: "meeting-notes",
      },
      {
        kind: "sample_demo",
        environment: "ready",
        sampleId: "polish-email",
      },
      {
        kind: "sample_demo",
        environment: "offline",
        sampleId: "debug-error",
      },
    ];

    const summary = summarizeFirstUseKpi(mixed);

    expect(summary.excludedSampleCount).toBe(3);
    expect(summary.overall.totalRealSessions).toBe(5);
    expect(summary.overall.completedRealSessions).toBe(4);
    expect(summary.overall.completionRate).toBeCloseTo(0.8);
    // 4 completed mature sessions (3 ready + 1 missing_account), 3 reused; the uncompleted ready session stays out of the 7-day reuse denominator.
    expect(summary.overall.sevenDayReuseRate).toBeCloseTo(0.75);

    const ready = summary.byEnvironment.ready;
    expect(ready.totalRealSessions).toBe(4);
    expect(ready.completedRealSessions).toBe(3);
    expect(ready.completionRate).toBeCloseTo(0.75);
    // 3 completed mature ready sessions, 2 reused; the uncompleted ready session with boolean reusedWithin7Days=false must not dilute the reuse denominator.
    expect(ready.sevenDayReuseRate).toBeCloseTo(2 / 3);
    expect(ready.medianMs).toBe(24_000);
    expect(ready.p90Ms).toBe(95_000);

    expect(summary.readyTargetCompliance).toEqual({
      medianTargetMs: FIRST_USE_READY_MEDIAN_TARGET_MS,
      p90TargetMs: FIRST_USE_READY_P90_TARGET_MS,
      medianMs: 24_000,
      p90Ms: 95_000,
      medianMet: true,
      p90Met: true,
      completedSampleCount: 3,
    });

    // not_installed had ONLY sample_demo sessions -> 0 real sessions, 0% completion
    expect(summary.byEnvironment.not_installed.totalRealSessions).toBe(0);
    expect(summary.byEnvironment.not_installed.completedRealSessions).toBe(0);
    expect(summary.byEnvironment.not_installed.completionRate).toBeNull();
    expect(summary.byEnvironment.not_installed.sevenDayReuseRate).toBeNull();
  });

  it("flags ready target non-compliance when median exceeds 30s or P90 exceeds 120s", () => {
    const slowReady: FirstUseKpiSample[] = [
      {
        kind: "real",
        environment: "ready",
        completed: true,
        elapsedMs: 35_000,
        reusedWithin7Days: true,
      },
      {
        kind: "real",
        environment: "ready",
        completed: true,
        elapsedMs: 140_000,
        reusedWithin7Days: false,
      },
    ];

    const summary = summarizeFirstUseKpi(slowReady);
    expect(summary.readyTargetCompliance.medianMs).toBe(87_500);
    expect(summary.readyTargetCompliance.p90Ms).toBe(140_000);
    expect(summary.readyTargetCompliance.medianMet).toBe(false);
    expect(summary.readyTargetCompliance.p90Met).toBe(false);
  });

  it("handles sample-only cohorts cleanly with zero real completions", () => {
    const summary = summarizeFirstUseKpi([
      { kind: "sample_demo", environment: "not_installed", sampleId: "a" },
      { kind: "sample_demo", environment: "ready", sampleId: "b" },
    ]);
    expect(summary.excludedSampleCount).toBe(2);
    expect(summary.overall.totalRealSessions).toBe(0);
    expect(summary.overall.completionRate).toBeNull();
    expect(summary.readyTargetCompliance.medianMet).toBeNull();
    expect(summary.readyTargetCompliance.p90Met).toBeNull();
  });

  it("returns null rates, latencies, and compliance for an empty cohort", () => {
    const summary = summarizeFirstUseKpi([]);

    expect(summary.excludedSampleCount).toBe(0);
    expect(summary.overall).toEqual({
      totalRealSessions: 0,
      completedRealSessions: 0,
      completionRate: null,
      sevenDayReuseRate: null,
      medianMs: null,
      p90Ms: null,
    });
    for (const env of FIRST_USE_ENVIRONMENTS) {
      expect(summary.byEnvironment[env]).toEqual({
        totalRealSessions: 0,
        completedRealSessions: 0,
        completionRate: null,
        sevenDayReuseRate: null,
        medianMs: null,
        p90Ms: null,
      });
    }
    expect(summary.readyTargetCompliance).toEqual({
      medianTargetMs: FIRST_USE_READY_MEDIAN_TARGET_MS,
      p90TargetMs: FIRST_USE_READY_P90_TARGET_MS,
      medianMs: null,
      p90Ms: null,
      medianMet: null,
      p90Met: null,
      completedSampleCount: 0,
    });
  });

  it("excludes immature 7-day observations from reuse denominator without affecting completion or latency", () => {
    const mixedMaturity: FirstUseKpiSample[] = [
      // Ready: 2 mature (1 reused, 1 not reused) + 2 immature (1 completed, 1 incomplete)
      {
        kind: "real",
        environment: "ready",
        completed: true,
        elapsedMs: 10_000,
        reusedWithin7Days: true,
      },
      {
        kind: "real",
        environment: "ready",
        completed: true,
        elapsedMs: 20_000,
        reusedWithin7Days: false,
      },
      {
        kind: "real",
        environment: "ready",
        completed: true,
        elapsedMs: 30_000,
        reusedWithin7Days: null,
      },
      {
        kind: "real",
        environment: "ready",
        completed: false,
        elapsedMs: null,
        reusedWithin7Days: null,
      },
      // Offline: only immature observations -> reuse rate must be null, completion/latency intact
      {
        kind: "real",
        environment: "offline",
        completed: true,
        elapsedMs: 40_000,
        reusedWithin7Days: null,
      },
      {
        kind: "real",
        environment: "offline",
        completed: true,
        elapsedMs: 50_000,
        reusedWithin7Days: null,
      },
      // Sample demo must still be excluded
      {
        kind: "sample_demo",
        environment: "ready",
        sampleId: "demo-immature-mix",
      },
    ];

    const summary = summarizeFirstUseKpi(mixedMaturity);

    expect(summary.excludedSampleCount).toBe(1);

    const ready = summary.byEnvironment.ready;
    expect(ready.totalRealSessions).toBe(4);
    expect(ready.completedRealSessions).toBe(3);
    expect(ready.completionRate).toBeCloseTo(0.75);
    expect(ready.sevenDayReuseRate).toBeCloseTo(0.5);
    expect(ready.medianMs).toBe(20_000);
    expect(ready.p90Ms).toBe(30_000);
    expect(summary.readyTargetCompliance).toEqual({
      medianTargetMs: FIRST_USE_READY_MEDIAN_TARGET_MS,
      p90TargetMs: FIRST_USE_READY_P90_TARGET_MS,
      medianMs: 20_000,
      p90Ms: 30_000,
      medianMet: true,
      p90Met: true,
      completedSampleCount: 3,
    });

    const offline = summary.byEnvironment.offline;
    expect(offline.totalRealSessions).toBe(2);
    expect(offline.completedRealSessions).toBe(2);
    expect(offline.completionRate).toBe(1);
    expect(offline.sevenDayReuseRate).toBeNull();
    expect(offline.medianMs).toBe(45_000);
    expect(offline.p90Ms).toBe(50_000);

    expect(summary.overall.totalRealSessions).toBe(6);
    expect(summary.overall.completedRealSessions).toBe(5);
    expect(summary.overall.completionRate).toBeCloseTo(5 / 6);
    expect(summary.overall.sevenDayReuseRate).toBeCloseTo(0.5);

    const allImmatureSummary = summarizeFirstUseKpi([
      {
        kind: "real",
        environment: "ready",
        completed: true,
        elapsedMs: 15_000,
        reusedWithin7Days: null,
      },
    ]);
    expect(allImmatureSummary.overall.completionRate).toBe(1);
    expect(allImmatureSummary.overall.medianMs).toBe(15_000);
    expect(allImmatureSummary.overall.sevenDayReuseRate).toBeNull();
    expect(allImmatureSummary.byEnvironment.ready.sevenDayReuseRate).toBeNull();
    expect(allImmatureSummary.readyTargetCompliance.medianMet).toBe(true);
    expect(allImmatureSummary.readyTargetCompliance.p90Met).toBe(true);
  });

  it("handles exact target boundaries, nearest-rank P90, 0ms timing, and ignores uncompleted elapsedMs", () => {
    const exactBoundaryDurations = [
      0, 10_000, 20_000, 25_000, 30_000, 30_000, 50_000, 80_000, 120_000,
      300_000,
    ];
    const exactMetSamples: FirstUseKpiSample[] = [
      ...exactBoundaryDurations.map((elapsedMs) => ({
        kind: "real" as const,
        environment: "ready" as const,
        completed: true,
        elapsedMs,
        reusedWithin7Days: true,
      })),
      // Uncompleted sample carries elapsedMs but must NOT enter timing or taint ready compliance
      {
        kind: "real",
        environment: "ready",
        completed: false,
        elapsedMs: 5_000,
        reusedWithin7Days: false,
      },
    ];

    const exactMet = summarizeFirstUseKpi(exactMetSamples);
    expect(exactMet.byEnvironment.ready.totalRealSessions).toBe(11);
    expect(exactMet.byEnvironment.ready.completedRealSessions).toBe(10);
    expect(exactMet.byEnvironment.ready.completionRate).toBeCloseTo(10 / 11);
    // Immediate completion rate keeps all 11 real sessions in its denominator, whereas 7-day reuse counts only the 10 completed mature sessions.
    expect(exactMet.byEnvironment.ready.sevenDayReuseRate).toBe(1);
    expect(exactMet.readyTargetCompliance).toEqual({
      medianTargetMs: FIRST_USE_READY_MEDIAN_TARGET_MS,
      p90TargetMs: FIRST_USE_READY_P90_TARGET_MS,
      medianMs: 30_000,
      p90Ms: 120_000,
      medianMet: true,
      p90Met: true,
      completedSampleCount: 10,
    });

    // Exceeding median by 1ms while staying within P90 target
    const medianJustOver = summarizeFirstUseKpi([
      {
        kind: "real",
        environment: "ready",
        completed: true,
        elapsedMs: 30_001,
        reusedWithin7Days: false,
      },
    ]);
    expect(medianJustOver.readyTargetCompliance.medianMs).toBe(30_001);
    expect(medianJustOver.readyTargetCompliance.p90Ms).toBe(30_001);
    expect(medianJustOver.readyTargetCompliance.medianMet).toBe(false);
    expect(medianJustOver.readyTargetCompliance.p90Met).toBe(true);

    // Staying within median target while exceeding P90 by 1ms
    const p90JustOver = summarizeFirstUseKpi([
      {
        kind: "real",
        environment: "ready",
        completed: true,
        elapsedMs: 10_000,
        reusedWithin7Days: true,
      },
      {
        kind: "real",
        environment: "ready",
        completed: true,
        elapsedMs: 20_000,
        reusedWithin7Days: true,
      },
      {
        kind: "real",
        environment: "ready",
        completed: true,
        elapsedMs: 120_001,
        reusedWithin7Days: true,
      },
    ]);
    expect(p90JustOver.readyTargetCompliance.medianMs).toBe(20_000);
    expect(p90JustOver.readyTargetCompliance.p90Ms).toBe(120_001);
    expect(p90JustOver.readyTargetCompliance.medianMet).toBe(true);
    expect(p90JustOver.readyTargetCompliance.p90Met).toBe(false);
  });

  it("refuses to claim ready target compliance when any completed ready session lacks valid timing", () => {
    // Fast valid timings mixed with an untimed completed ready session -> must NOT claim met
    const missingOneTiming = summarizeFirstUseKpi([
      {
        kind: "real",
        environment: "ready",
        completed: true,
        elapsedMs: 10_000,
        reusedWithin7Days: true,
      },
      {
        kind: "real",
        environment: "ready",
        completed: true,
        elapsedMs: 20_000,
        reusedWithin7Days: true,
      },
      {
        kind: "real",
        environment: "ready",
        completed: true,
        elapsedMs: null,
        reusedWithin7Days: false,
      },
    ]);

    expect(missingOneTiming.byEnvironment.ready.completedRealSessions).toBe(3);
    expect(missingOneTiming.byEnvironment.ready.completionRate).toBe(1);
    expect(missingOneTiming.readyTargetCompliance).toEqual({
      medianTargetMs: FIRST_USE_READY_MEDIAN_TARGET_MS,
      p90TargetMs: FIRST_USE_READY_P90_TARGET_MS,
      medianMs: 15_000,
      p90Ms: 20_000,
      medianMet: null,
      p90Met: null,
      completedSampleCount: 2,
    });

    // Invalid numeric durations (-1, NaN, Infinity) also count as missing valid timing
    const invalidNumericTimings = summarizeFirstUseKpi([
      {
        kind: "real",
        environment: "ready",
        completed: true,
        elapsedMs: 15_000,
        reusedWithin7Days: true,
      },
      {
        kind: "real",
        environment: "ready",
        completed: true,
        elapsedMs: -1,
        reusedWithin7Days: true,
      },
      {
        kind: "real",
        environment: "ready",
        completed: true,
        elapsedMs: Number.NaN,
        reusedWithin7Days: true,
      },
      {
        kind: "real",
        environment: "ready",
        completed: true,
        elapsedMs: Number.POSITIVE_INFINITY,
        reusedWithin7Days: true,
      },
    ]);

    expect(
      invalidNumericTimings.byEnvironment.ready.completedRealSessions,
    ).toBe(4);
    expect(
      invalidNumericTimings.readyTargetCompliance.completedSampleCount,
    ).toBe(1);
    expect(invalidNumericTimings.readyTargetCompliance.medianMet).toBeNull();
    expect(invalidNumericTimings.readyTargetCompliance.p90Met).toBeNull();

    // All completed ready sessions untimed -> null latencies and null compliance
    const allUntimedReady = summarizeFirstUseKpi([
      {
        kind: "real",
        environment: "ready",
        completed: true,
        elapsedMs: null,
        reusedWithin7Days: null,
      },
    ]);
    expect(allUntimedReady.byEnvironment.ready.completedRealSessions).toBe(1);
    expect(allUntimedReady.byEnvironment.ready.completionRate).toBe(1);
    expect(allUntimedReady.byEnvironment.ready.sevenDayReuseRate).toBeNull();
    expect(allUntimedReady.readyTargetCompliance).toEqual({
      medianTargetMs: FIRST_USE_READY_MEDIAN_TARGET_MS,
      p90TargetMs: FIRST_USE_READY_P90_TARGET_MS,
      medianMs: null,
      p90Ms: null,
      medianMet: null,
      p90Met: null,
      completedSampleCount: 0,
    });

    // Missing timing in a non-ready environment must NOT invalidate ready target compliance
    const untimedOtherEnv = summarizeFirstUseKpi([
      {
        kind: "real",
        environment: "ready",
        completed: true,
        elapsedMs: 12_000,
        reusedWithin7Days: true,
      },
      {
        kind: "real",
        environment: "missing_account",
        completed: true,
        elapsedMs: null,
        reusedWithin7Days: true,
      },
    ]);
    expect(untimedOtherEnv.readyTargetCompliance.medianMet).toBe(true);
    expect(untimedOtherEnv.readyTargetCompliance.p90Met).toBe(true);
    expect(untimedOtherEnv.byEnvironment.missing_account.medianMs).toBeNull();
  });

  it("excludes uncompleted real sessions carrying boolean reusedWithin7Days from 7-day reuse while preserving immediate completion denominator", () => {
    const samples: FirstUseKpiSample[] = [
      {
        kind: "real",
        environment: "ready",
        completed: true,
        elapsedMs: 12_000,
        reusedWithin7Days: true,
      },
      {
        kind: "real",
        environment: "ready",
        completed: true,
        elapsedMs: 15_000,
        reusedWithin7Days: true,
      },
      {
        kind: "real",
        environment: "ready",
        completed: true,
        elapsedMs: 18_000,
        reusedWithin7Days: false,
      },
      {
        kind: "real",
        environment: "ready",
        completed: true,
        elapsedMs: 24_000,
        reusedWithin7Days: null,
      },
      {
        kind: "real",
        environment: "ready",
        completed: false,
        elapsedMs: null,
        reusedWithin7Days: false,
      },
      {
        kind: "real",
        environment: "ready",
        completed: false,
        elapsedMs: null,
        reusedWithin7Days: false,
      },
      {
        kind: "real",
        environment: "ready",
        completed: false,
        elapsedMs: null,
        reusedWithin7Days: true,
      },
      // Completed mature false + uncompleted true -> reuse rate must stay 0, never inflated by uncompleted true
      {
        kind: "real",
        environment: "offline",
        completed: true,
        elapsedMs: 30_000,
        reusedWithin7Days: false,
      },
      {
        kind: "real",
        environment: "offline",
        completed: false,
        elapsedMs: null,
        reusedWithin7Days: true,
      },
      // Environment with only uncompleted sessions carrying boolean reuse values -> completionRate is 0, sevenDayReuseRate is null
      {
        kind: "real",
        environment: "missing_account",
        completed: false,
        elapsedMs: null,
        reusedWithin7Days: true,
      },
      {
        kind: "real",
        environment: "missing_account",
        completed: false,
        elapsedMs: null,
        reusedWithin7Days: false,
      },
    ];

    const summary = summarizeFirstUseKpi(samples);

    expect(summary.byEnvironment.ready.totalRealSessions).toBe(7);
    expect(summary.byEnvironment.ready.completedRealSessions).toBe(4);
    expect(summary.byEnvironment.ready.completionRate).toBeCloseTo(4 / 7);
    expect(summary.byEnvironment.ready.sevenDayReuseRate).toBeCloseTo(2 / 3);

    expect(summary.byEnvironment.offline.totalRealSessions).toBe(2);
    expect(summary.byEnvironment.offline.completedRealSessions).toBe(1);
    expect(summary.byEnvironment.offline.completionRate).toBeCloseTo(1 / 2);
    expect(summary.byEnvironment.offline.sevenDayReuseRate).toBe(0);

    expect(summary.byEnvironment.missing_account.totalRealSessions).toBe(2);
    expect(summary.byEnvironment.missing_account.completedRealSessions).toBe(0);
    expect(summary.byEnvironment.missing_account.completionRate).toBe(0);
    expect(summary.byEnvironment.missing_account.sevenDayReuseRate).toBeNull();

    expect(summary.overall.totalRealSessions).toBe(11);
    expect(summary.overall.completedRealSessions).toBe(5);
    expect(summary.overall.completionRate).toBeCloseTo(5 / 11);
    expect(summary.overall.sevenDayReuseRate).toBeCloseTo(2 / 4);

    const onlyUncompletedWithBooleans = summarizeFirstUseKpi([
      {
        kind: "real",
        environment: "offline",
        completed: false,
        elapsedMs: null,
        reusedWithin7Days: true,
      },
      {
        kind: "real",
        environment: "not_installed",
        completed: false,
        elapsedMs: null,
        reusedWithin7Days: false,
      },
    ]);
    expect(onlyUncompletedWithBooleans.overall.totalRealSessions).toBe(2);
    expect(onlyUncompletedWithBooleans.overall.completedRealSessions).toBe(0);
    expect(onlyUncompletedWithBooleans.overall.completionRate).toBe(0);
    expect(onlyUncompletedWithBooleans.overall.sevenDayReuseRate).toBeNull();
  });
});

describe("readLocalFirstUseKpi", () => {
  it("treats a null local sample as an empty cohort via summarizeFirstUseKpi", async () => {
    const readFirstUseSample = vi.fn<
      () => Promise<WorkbenchFirstUseSample | null>
    >(() => Promise.resolve(null));

    const summary = await readLocalFirstUseKpi({ readFirstUseSample });

    expect(readFirstUseSample).toHaveBeenCalledTimes(1);
    expect(readFirstUseSample).toHaveBeenCalledWith();
    expect(summary).toEqual(summarizeFirstUseKpi([]));
  });

  it("summarizes valid local samples without extra requests or caching across reads", async () => {
    const samplesQueue: Array<WorkbenchFirstUseSample | null> = [
      null,
      {
        kind: "real",
        environment: "not_installed",
        completed: false,
        elapsedMs: null,
        reusedWithin7Days: null,
      },
      {
        kind: "real",
        environment: "ready",
        completed: true,
        elapsedMs: 0,
        reusedWithin7Days: null,
      },
      {
        kind: "real",
        environment: "ready",
        completed: true,
        elapsedMs: 25_000,
        reusedWithin7Days: true,
      },
    ];

    let index = 0;
    const observeFirstUse = vi.fn(() => Promise.resolve(null));
    const submitTask = vi.fn();
    const recordMetric = vi.fn();
    const getSource = vi.fn();

    const port = {
      isProjectBound: true,
      marker: "project-port",
      observeFirstUse,
      submitTask,
      recordMetric,
      getSource,
      readFirstUseSample(this: { marker?: string }) {
        expect(this.marker).toBe("project-port");
        const next = samplesQueue[index] ?? null;
        index += 1;
        return Promise.resolve(next);
      },
    };

    const first = await readLocalFirstUseKpi(port);
    expect(first).toEqual(summarizeFirstUseKpi([]));

    const second = await readLocalFirstUseKpi(port);
    expect(second).toEqual(
      summarizeFirstUseKpi([
        {
          kind: "real",
          environment: "not_installed",
          completed: false,
          elapsedMs: null,
          reusedWithin7Days: null,
        },
      ]),
    );
    expect(second.overall.completionRate).toBe(0);
    expect(second.overall.sevenDayReuseRate).toBeNull();

    const third = await readLocalFirstUseKpi(port);
    expect(third.overall.completionRate).toBe(1);
    expect(third.overall.sevenDayReuseRate).toBeNull();
    expect(third.readyTargetCompliance.medianMs).toBe(0);
    expect(third.readyTargetCompliance.medianMet).toBe(true);

    const fourth = await readLocalFirstUseKpi(port);
    expect(fourth.overall.completionRate).toBe(1);
    expect(fourth.overall.sevenDayReuseRate).toBe(1);
    expect(fourth.byEnvironment.ready.medianMs).toBe(25_000);

    expect(observeFirstUse).not.toHaveBeenCalled();
    expect(submitTask).not.toHaveBeenCalled();
    expect(recordMetric).not.toHaveBeenCalled();
    expect(getSource).not.toHaveBeenCalled();
  });

  it("rejects missing capability, unbound ports, port failures, and malformed samples instead of faking empty data", async () => {
    await expect(readLocalFirstUseKpi({})).rejects.toThrow("unavailable");
    await expect(
      readLocalFirstUseKpi({ readFirstUseSample: undefined }),
    ).rejects.toThrow("unavailable");
    await expect(
      readLocalFirstUseKpi(null as unknown as FirstUseLocalKpiPort),
    ).rejects.toThrow("unavailable");

    const unboundReader = vi.fn(() => Promise.resolve(null));
    await expect(
      readLocalFirstUseKpi({
        isProjectBound: false,
        readFirstUseSample: unboundReader,
      }),
    ).rejects.toThrow("unavailable");
    expect(unboundReader).not.toHaveBeenCalled();

    const storageError = new Error("storage");
    await expect(
      readLocalFirstUseKpi({
        readFirstUseSample: () => Promise.reject(storageError),
      }),
    ).rejects.toBe(storageError);

    await expect(
      readLocalFirstUseKpi({
        readFirstUseSample: () => {
          throw new Error("sync_port_failure");
        },
      }),
    ).rejects.toThrow("sync_port_failure");

    const malformedPayloads: unknown[] = [
      undefined,
      {
        kind: "real",
        environment: "ready",
        completed: false,
        elapsedMs: null,
        reusedWithin7Days: null,
        extra: true,
      },
      {
        kind: "sample_demo",
        environment: "ready",
        completed: false,
        elapsedMs: null,
        reusedWithin7Days: null,
      },
      {
        kind: "real",
        environment: "unconfirmed",
        completed: false,
        elapsedMs: null,
        reusedWithin7Days: null,
      },
      {
        kind: "real",
        environment: "ready",
        completed: false,
        elapsedMs: 0,
        reusedWithin7Days: null,
      },
      {
        kind: "real",
        environment: "ready",
        completed: false,
        elapsedMs: null,
        reusedWithin7Days: false,
      },
      {
        kind: "real",
        environment: "ready",
        completed: true,
        elapsedMs: null,
        reusedWithin7Days: null,
      },
      {
        kind: "real",
        environment: "ready",
        completed: true,
        elapsedMs: -1,
        reusedWithin7Days: null,
      },
      {
        kind: "real",
        environment: "ready",
        completed: true,
        elapsedMs: 12.5,
        reusedWithin7Days: null,
      },
      {
        kind: "real",
        environment: "ready",
        completed: true,
        elapsedMs: Number.MAX_SAFE_INTEGER + 1,
        reusedWithin7Days: null,
      },
      {
        kind: "real",
        environment: "ready",
        completed: true,
        elapsedMs: 1000,
        reusedWithin7Days: "yes",
      },
    ];

    for (const payload of malformedPayloads) {
      await expect(
        readLocalFirstUseKpi({
          readFirstUseSample: () =>
            Promise.resolve(payload as WorkbenchFirstUseSample),
        }),
      ).rejects.toThrow("invalid_result");
    }
  });
});
