import { describe, expect, it } from "vitest";

import {
  FIRST_USE_READY_MEDIAN_TARGET_MS,
  FIRST_USE_READY_P90_TARGET_MS,
  summarizeFirstUseKpi,
  type FirstUseKpiSample,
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
    expect(summary.overall.sevenDayReuseRate).toBeCloseTo(0.6);

    const ready = summary.byEnvironment.ready;
    expect(ready.totalRealSessions).toBe(4);
    expect(ready.completedRealSessions).toBe(3);
    expect(ready.completionRate).toBeCloseTo(0.75);
    expect(ready.sevenDayReuseRate).toBeCloseTo(0.5);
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
});
