import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

// These are constructed, pseudonymous rows. No observed people or workloads.
const day = 86_400_000;
const start = Date.UTC(2025, 0, 6); // Monday
const review = { resources: true, failures: true, maintenance: true };
const prefix = { version: 1, kind: "synthetic" };
function evaluate(data: unknown, expectedExit = 1) {
  const result = spawnSync(
    process.execPath,
    ["scripts/audit/evaluate-expansion.mjs"],
    {
      input: JSON.stringify(data),
      encoding: "utf8",
      timeout: 5_000,
      windowsHide: true,
    },
  );
  expect(result.stderr).toBe("");
  expect(result.status).toBe(expectedExit);
  const report = JSON.parse(result.stdout);
  expect(report.authorized).toBe(false);
  return report;
}
function triple(taskId: string, tokens = 70, elapsedMs = 300) {
  const row = { taskId, tokenizerId: "pinned", timingId: "same-clock" };
  return [
    { ...row, mode: "full", toolTokens: 500, elapsedMs: 400 },
    { ...row, mode: "stage1", toolTokens: 100, elapsedMs: 100 },
    { ...row, mode: "lazy", toolTokens: tokens, elapsedMs },
  ];
}
function gateway(
  measurements: { taskId: string }[],
  costReview: unknown = review,
) {
  const taskIds = [...new Set(measurements.map((m) => m.taskId))];
  return { basis: "measured", taskIds, measurements, costReview };
}
function completion(
  userId: string,
  dayIndex: number,
  projectId = "p",
  capabilityId: string | null = "a",
) {
  const confirmedAtMs = start + dayIndex * day;
  return {
    type: "real_task_confirmed",
    userId,
    projectId,
    requestId: userId + "-" + confirmedAtMs,
    confirmedAtMs,
    capabilityId,
  };
}
function cohort(firstDay: number, size: number, reused: number) {
  return Array.from({ length: size }, (_, i) => {
    const userId = "member" + firstDay + "-" + i;
    return [
      completion(userId, firstDay),
      ...(i < reused ? [completion(userId, firstDay + 1)] : []),
    ];
  }).flat();
}
function activity(events: unknown[], asOf = 21, timeZone = "UTC") {
  return {
    events,
    observedThroughMs: start + asOf * day,
    timeZone,
    completeHistory: true,
  };
}

describe("offline expansion evidence", () => {
  it("runs the documented synthetic example with no real approval", () => {
    const guide = readFileSync(
      "docs/fyagent/development/tooling/expansion-evidence.md",
      "utf8",
    );
    const sample = guide
      .replace(/\r\n/gu, "\n")
      .split("<<'JSON'\n")[1]
      .split("\nJSON")[0];
    const report = evaluate(JSON.parse(sample));
    expect(report.gateway).toMatchObject({
      status: "simulation_only",
      addedP95Ms: 200,
      reductionRate: 0.3,
    });
    expect(report.weekly).toMatchObject({ activeUsers: 1, rate: 0 });
    expect(report.nextDay).toEqual({
      previousDay: "2025-01-25",
      followUpDay: "2025-01-26",
      eligibleUsers: 0,
      reusedUsers: 0,
      rate: null,
    });
    expect(report.sevenDay).toEqual({
      firstDayThrough: "2025-01-19",
      observedThroughDay: "2025-01-26",
      eligibleUsers: 1,
      reusedUsers: 1,
      rate: 1,
    });
    expect(report.pilot.eligibleUsers).toBe(1);
    expect(report.store.cohorts).toMatchObject([
      { eligibleUsers: 1 },
      { eligibleUsers: 0 },
    ]);
  });
  it("keeps missing data unknown and never authorizes release from simulated or demo material", () => {
    const blank = evaluate(prefix);
    expect(blank.gateway).toMatchObject({
      status: "insufficient",
      reductionRate: null,
      addedP95Ms: null,
    });
    expect(blank.store.status).toBe("insufficient");
    expect(blank.pilot.rate).toBeNull();
    expect(blank.weekly.rate).toBeNull();
    expect(blank.nextDay.rate).toBeNull();
    expect(blank.sevenDay.rate).toBeNull();
    const data = {
      ...prefix,
      gateway: gateway(triple("w")),
      activity: activity([...cohort(0, 100, 30), ...cohort(7, 100, 30)]),
    };
    const mock = evaluate(data);
    for (const field of ["gateway", "store", "pilot"])
      expect(mock[field]).toMatchObject({
        criteriaMet: true,
        status: "simulation_only",
      });
    const demo = evaluate({ ...data, kind: "sample_demo" });
    expect(demo.store.status).toBe("insufficient");
    expect(demo.gateway.reductionRate).toBeNull();
    expect(demo.nextDay.rate).toBeNull();
    expect(demo.sevenDay.rate).toBeNull();
  });
  it("reads the entire export when a pipe spans multiple writes", () => {
    const rows = Array.from({ length: 2048 }, (_, i) =>
      triple("task-" + i),
    ).flat();
    const report = evaluate({ ...prefix, gateway: gateway(rows) });
    expect(report.gateway).toMatchObject({
      tasks: 2048,
      status: "simulation_only",
      reductionRate: 0.3,
      addedP95Ms: 200,
    });
  });

  it("computes nearest-rank P95 of matched per-task differences, independent of row order and full-load cost", () => {
    const measurements = Array.from({ length: 20 }, (_, i) => {
      const rows = triple("task" + i);
      if (i === 0) rows[1].elapsedMs = 10_000;
      if (i === 1) rows[2].elapsedMs = 3_000;
      return rows;
    })
      .flat()
      .reverse();
    const result = evaluate({
      ...prefix,
      gateway: gateway(measurements),
    }).gateway;
    expect(result).toMatchObject({
      tasks: 20,
      toolTokens: { full: 10_000, stage1: 2_000, lazy: 1_400 },
      reductionRate: 0.3,
      addedP95Ms: 200,
      criteriaMet: true,
    });
    // Independent p95(lazy) - p95(stage1) would be 301 - 10,000.
    const paired = Array.from({ length: 20 }, (_, i) => {
      const rows = triple("another" + i);
      if (i < 2) rows[1].elapsedMs = 10_000;
      else if (i < 4) rows[2].elapsedMs = 301;
      return rows;
    }).flat();
    expect(
      evaluate({ ...prefix, gateway: gateway(paired) }).gateway,
    ).toMatchObject({ addedP95Ms: 201, criteriaMet: false });
    const first = triple("x", 7001);
    first[1].toolTokens = 10_000;
    expect(
      evaluate({ ...prefix, gateway: gateway(first) }).gateway,
    ).toMatchObject({ reductionRate: 0.2999, criteriaMet: false });
    expect(
      evaluate({ ...prefix, gateway: gateway(triple("x", 69, 301)) }).gateway,
    ).toMatchObject({ addedP95Ms: 201, criteriaMet: false });
  });
  it("compares paired decimal milliseconds exactly at the inclusive 200 ms limit", () => {
    for (const [stage1, lazy, delta, met] of [
      [56, 256, 200, true],
      [56.1, 256.1, 200, true],
      [56.1, 256.101, 200.001, false],
      [56.1, 256.099, 199.999, true],
      [0.000001, 200.000002, 200.000001, false],
      [100.100001, 100.1, -0.000001, true],
    ] as const) {
      const rows = triple("precise", 70, lazy);
      rows[1].elapsedMs = stage1;
      expect(
        evaluate({ ...prefix, gateway: gateway(rows) }).gateway,
      ).toMatchObject({
        addedP95Ms: delta,
        numericTargetsMet: met,
        criteriaMet: met,
      });
    }
    const report = evaluate({
      ...prefix,
      gateway: gateway(triple("fraction", 70, 300.0000001)),
      activity: activity(cohort(0, 32, 8)),
    });
    expect(report.gateway).toMatchObject({
      status: "insufficient",
      addedP95Ms: null,
    });
    expect(report.pilot.criteriaMet).toBe(true);
  });
  it("does not prune missing, duplicate, unmeasured or differently timed tasks", () => {
    const rows = triple("w");
    for (const bad of [
      rows.slice(1),
      [...rows, rows[2]],
      [rows[0], rows[1], { ...rows[2], taskId: "other" }],
      [rows[0], { ...rows[1], toolTokens: 0 }, rows[2]],
      [rows[0], rows[1], { ...rows[2], toolTokens: null }],
      [rows[0], rows[1], { ...rows[2], elapsedMs: null }],
      [rows[0], rows[1], { ...rows[2], timingId: "other" }],
      [rows[0], rows[1], { ...rows[2], tokenizerId: "other" }],
    ]) {
      const report = evaluate({
        ...prefix,
        gateway: gateway([...bad, ...triple("good")]),
      });
      expect(report.gateway).toMatchObject({
        status: "insufficient",
        addedP95Ms: null,
        reductionRate: null,
      });
    }
    expect(
      evaluate({
        ...prefix,
        gateway: { ...gateway(rows), basis: "byte_estimate" },
      }).gateway.status,
    ).toBe("insufficient");
  });
  it("requires resource, failure and maintenance review independently of the numeric thresholds", () => {
    for (const cost of [
      null,
      { ...review, failures: null },
      { ...review, resources: false },
      { ...review, maintenance: false },
    ]) {
      const data = evaluate({
        ...prefix,
        gateway: gateway(triple("ok"), cost),
      });
      expect(data.gateway.numericTargetsMet).toBe(true);
      expect(data.gateway.criteriaMet).not.toBe(true);
    }
  });
  it("reports the missing whole triplet from the frozen manifest and cannot promote an estimate or a mixed input", () => {
    const ready = gateway(triple("planned"));
    const implicit = evaluate({
      ...prefix,
      gateway: { ...ready, taskIds: undefined },
    });
    expect(implicit.gateway.status).toBe("insufficient");
    const missing = evaluate({
      ...prefix,
      gateway: { ...ready, taskIds: ["planned", "omitted"] },
    });
    expect(missing.gateway).toMatchObject({
      status: "insufficient",
      reason: "task_set_mismatch",
      tasks: null,
    });
    const mixed = evaluate({
      ...prefix,
      gateway: {
        ...ready,
        measurements: [...triple("planned"), ...triple("different")],
      },
    });
    expect(mixed.gateway.status).toBe("insufficient");
    const report = evaluate({
      ...prefix,
      activity: activity([], 21, "unknown-zone"),
    });
    expect(report.store).toMatchObject({
      status: "insufficient",
      reason: "invalid_time_zone",
    });
  });
  it("can recommend an independent review on a self-declared production-shaped fixture but never authorizes it", () => {
    const declared = { version: 1, kind: "real", consented: true };
    const onlyGateway = evaluate(
      { ...declared, gateway: gateway(triple("simulated")) },
      0,
    );
    expect(onlyGateway.gateway.status).toBe("review_required");
    expect(onlyGateway.store.status).toBe("insufficient");
    const onlyStore = evaluate(
      {
        ...declared,
        activity: activity([...cohort(0, 100, 30), ...cohort(7, 100, 30)]),
      },
      0,
    );
    expect(onlyStore.pilot.status).toBe("pilot_only");
    expect(onlyStore.store.status).toBe("review_required");
    expect(onlyStore.gateway.status).toBe("insufficient");
    const mislabeled = evaluate({
      ...declared,
      activity: activity([{ ...completion("test", 1), kind: "synthetic" }]),
    });
    expect(mislabeled.store.status).toBe("insufficient");
  });
  it("counts weekly active users once and only credits same-user same-project natural-day work with independent evidence", () => {
    const once = completion("once", 13);
    const events = [
      once,
      { ...once, confirmedAtMs: start + 15 * day }, // a duplicate is not another completion
      completion("same", 14),
      completion("same", 14.5),
      completion("different", 13, "p"),
      completion("different", 15, "q"),
      completion("new", 14, "p"),
      completion("return", 13),
      { ...completion("return", 14), type: "verified_completion" },
      completion("return", 16),
      ...["active", "browse", "configuration", "probe"].map((type) => ({
        type,
        userId: "activeOnly",
        atMs: start + 18 * day,
      })),
      { type: "sample_demo_viewed", userId: "demo", atMs: start + 18 * day },
    ];
    const result = evaluate({
      ...prefix,
      activity: activity(events.reverse()),
    });
    expect(result.weekly).toEqual({
      weekStart: "2025-01-20",
      activeUsers: 5,
      reusedUsers: 1,
      rate: 0.2,
    });
    expect(JSON.stringify(result)).not.toMatch(/activeOnly|different|return-/);
    const late = completion("tz", 15);
    late.confirmedAtMs += 16 * 3_600_000 - 1;
    const next = {
      ...late,
      requestId: "tz-new",
      confirmedAtMs: late.confirmedAtMs + 1,
    };
    expect(
      evaluate({
        ...prefix,
        activity: activity([late, next], 21, "Asia/Shanghai"),
      }).weekly.reusedUsers,
    ).toBe(1);
    expect(
      evaluate({ ...prefix, activity: activity([late, next]) }).weekly
        .reusedUsers,
    ).toBe(0);
  });
  it("checks each of the most recent two fully matured calendar cohorts, including empty weeks", () => {
    const data = (items: unknown[], asOf = 21) =>
      evaluate({ ...prefix, activity: activity(items, asOf) }).store;
    const exact = [...cohort(0, 100, 30), ...cohort(7, 100, 30)];
    expect(data(exact)).toMatchObject({
      criteriaMet: true,
      cohorts: [
        {
          weekStart: "2025-01-06",
          eligibleUsers: 100,
          reusedUsers: 30,
          rate: 0.3,
        },
        {
          weekStart: "2025-01-13",
          eligibleUsers: 100,
          reusedUsers: 30,
          rate: 0.3,
        },
      ],
    });
    expect(
      data([...cohort(0, 100, 31), ...cohort(7, 100, 29)]).criteriaMet,
    ).toBe(false);
    for (const insufficient of [
      data([...cohort(0, 99, 99), ...cohort(7, 101, 101)]),
      data(exact, 20),
      data(exact, 28),
      data([...cohort(-7, 100, 100), ...cohort(7, 100, 100)]),
    ])
      expect(insufficient.status).toBe("insufficient");
  });
  it("counts each person's first eligible success once, enforces seven days, and never promotes the same-capability pilot to store expansion", () => {
    const events = [
      ...cohort(0, 32, 6),
      completion("member0-6", 7, "other"),
      completion("member0-7", 0.5),
      { ...completion("member0-8", 7), confirmedAtMs: start + 7 * day + 1 },
      completion("member0-9", 1, "p", "different"),
      completion("member0-10", 6, "q", "different"),
      completion("member0-10", 7, "q", "different"),
      completion("newcomer", 17),
    ];
    const report = evaluate({ ...prefix, activity: activity(events) });
    expect(report.pilot).toMatchObject({
      eligibleUsers: 32,
      reusedUsers: 8,
      rate: 0.25,
      criteriaMet: true,
    });
    expect(report.store.cohorts[0]).toMatchObject({
      eligibleUsers: 32,
      reusedUsers: 8,
    });
    expect(report.store.status).toBe("insufficient");
    expect(
      evaluate({ ...prefix, activity: activity(cohort(0, 29, 29)) }).pilot
        .status,
    ).toBe("insufficient");
    expect(
      evaluate({ ...prefix, activity: activity(cohort(0, 30, 7)) }).pilot
        .criteriaMet,
    ).toBe(false);
  });
  it("uses no opaque ID to choose between simultaneous first capabilities and leaves project-based metrics intact", () => {
    function tied(first: string, second: string) {
      const events = [
        ...cohort(0, 29, 7),
        { ...completion("tie", 0), requestId: first },
        { ...completion("tie", 0, "p", "b"), requestId: second },
        completion("tie", 1),
        completion("tie", 14),
      ];
      return evaluate({ ...prefix, activity: activity(events) });
    }
    const original = tied("left", "right");
    const swapped = tied("right", "left");
    expect(original).toEqual(swapped);
    expect(original.pilot).toMatchObject({
      eligibleUsers: 30,
      reusedUsers: null,
      rate: null,
      criteriaMet: null,
      status: "insufficient",
      reason: "ambiguous_first_capability",
    });
    expect(original.weekly).toMatchObject({
      activeUsers: 1,
      reusedUsers: 1,
      rate: 1,
    });
    expect(original.store.cohorts[0]).toMatchObject({
      eligibleUsers: 30,
      reusedUsers: 8,
    });
  });
  it("keeps a definite count for identical first capabilities and unambiguous repeat evidence", () => {
    const cohortEvents = [...cohort(0, 100, 30), ...cohort(7, 100, 30)];
    const same = { ...completion("member0-0", 0), requestId: "duplicate-time" };
    const other = {
      ...completion("member0-0", 0, "p", "b"),
      requestId: "distinct-time",
    };
    const evaluateTie = (events: unknown[]) =>
      evaluate({
        ...prefix,
        activity: activity([...cohortEvents, ...events].reverse()),
      });
    expect(evaluateTie([same]).pilot.reusedUsers).toBe(60);
    expect(
      evaluateTie([other, completion("member0-0", 3, "p", "b")]).pilot
        .reusedUsers,
    ).toBe(60);
    const ambiguous = evaluateTie([other]);
    expect(ambiguous.pilot.status).toBe("insufficient");
    expect(ambiguous.store.criteriaMet).toBe(true);
    const recent = [
      completion("recent", 18),
      { ...completion("recent", 18, "p", "b"), requestId: "still-early" },
      completion("recent", 19),
    ];
    expect(evaluateTie(recent).pilot).toMatchObject({
      eligibleUsers: 200,
      reusedUsers: 60,
      criteriaMet: true,
    });
  });
  it("isolates invalid activity from gateway calculations and rejects unconsented evidence without echoing input", () => {
    const first = completion("u", 0);
    for (const bad of [
      activity([first, { ...first, userId: "another" }]),
      activity([first, { ...first, projectId: "other" }]),
      activity([first, completion("future", 30)]),
      activity([{ ...first, body: "private-marker" }]),
      activity([{ ...first, type: "delivered" }]),
      activity([{ type: "unknown", userId: "u", atMs: start }]),
      { ...activity([first]), completeHistory: false },
    ]) {
      const report = evaluate({
        ...prefix,
        gateway: gateway(triple("ok")),
        activity: bad,
      });
      expect(report.store.status).toBe("insufficient");
      expect(report.weekly.rate).toBeNull();
      expect(report.nextDay.rate).toBeNull();
      expect(report.sevenDay.rate).toBeNull();
      expect(report.gateway.criteriaMet).toBe(true);
      expect(JSON.stringify(report)).not.toContain("private-marker");
    }
    evaluate(
      {
        version: 1,
        kind: "real",
        consented: false,
        activity: activity([first]),
      },
      2,
    );
  });
  it("computes next-day same-project continuation and 7-day any-project calendar reuse without inflating non-completions", () => {
    const dupNext = completion("dupNext", 19, "p");
    const dupSeven = completion("dupSeven", 13, "p");
    const events = [
      // nextDay window (UTC, asOf=21): 2025-01-25 (19) -> 2025-01-26 (20)
      completion("sameDay", 19, "p"),
      completion("sameDay", 19.5, "p"),
      completion("diffProj", 16, "q"),
      completion("diffProj", 19, "p"),
      completion("diffProj", 20, "q"),
      completion("multiOne", 19, "p"),
      completion("multiOne", 19.25, "q"),
      completion("multiOne", 20, "q"),
      completion("multiBoth", 19, "p"),
      completion("multiBoth", 19.25, "q"),
      { ...completion("multiBoth", 20, "p"), type: "verified_completion" },
      completion("multiBoth", 20.25, "q"),
      dupNext,
      { ...dupNext, confirmedAtMs: start + 20 * day },
      completion("tail", 20, "p"),
      completion("tail", 21, "p"),
      // sevenDay mature cutoff (UTC, asOf=21): firstDay <= 2025-01-19 (13)
      completion("sevenSame", 13, "p"),
      completion("sevenSame", 13.5, "q"),
      completion("sevenAny", 13, "p", null),
      completion("sevenAny", 20, "q", null),
      completion("sevenLate", 13, "p"),
      completion("sevenLate", 21, "p"),
      completion("crossWeek", 3, "p"),
      completion("crossWeek", 8, "q"),
      dupSeven,
      { ...dupSeven, confirmedAtMs: start + 15 * day },
      completion("immature", 14, "p"),
      completion("immature", 15, "p"),
      ...[
        "sample_demo_viewed",
        "active",
        "browse",
        "configuration",
        "probe",
      ].flatMap((type) => [
        { type, userId: "noise", atMs: start + 19 * day },
        { type, userId: "noise", atMs: start + 20 * day },
        { type, userId: "sevenSame", atMs: start + 15 * day },
      ]),
    ];
    const report = evaluate({
      ...prefix,
      activity: activity(events.reverse()),
    });
    expect(report.nextDay).toEqual({
      previousDay: "2025-01-25",
      followUpDay: "2025-01-26",
      eligibleUsers: 5,
      reusedUsers: 2,
      rate: 0.4,
    });
    expect(report.sevenDay).toEqual({
      firstDayThrough: "2025-01-19",
      observedThroughDay: "2025-01-26",
      eligibleUsers: 5,
      reusedUsers: 2,
      rate: 0.4,
    });
    expect(JSON.stringify(report)).not.toMatch(/multiBoth|sevenAny|noise/);
    const empty = evaluate({
      ...prefix,
      activity: activity([
        { type: "sample_demo_viewed", userId: "d", atMs: start + 19 * day },
        { type: "configuration", userId: "c", atMs: start + 19 * day },
        { type: "probe", userId: "p", atMs: start + 20 * day },
        completion("tooNew", 14),
      ]),
    });
    expect(empty.nextDay).toMatchObject({
      eligibleUsers: 0,
      reusedUsers: 0,
      rate: null,
    });
    expect(empty.sevenDay).toMatchObject({
      eligibleUsers: 0,
      reusedUsers: 0,
      rate: null,
    });
  });
  it("applies local calendar day and maturity boundaries across timezones, weeks and DST transitions", () => {
    const at = (userId: string, ms: number, projectId = "p") => ({
      type: "real_task_confirmed",
      userId,
      projectId,
      requestId: `${userId}-${ms}-${projectId}`,
      confirmedAtMs: ms,
      capabilityId: null,
    });
    const run = (
      timeZone: string,
      observedThroughMs: number,
      events: unknown[],
    ) =>
      evaluate({
        ...prefix,
        activity: {
          timeZone,
          observedThroughMs,
          completeHistory: true,
          events,
        },
      });
    // US spring forward (2025-03-09, 23h) + Sun->Mon rollover
    const spring = [
      at("short", Date.UTC(2025, 2, 9, 5, 0, 0)),
      at("short", Date.UTC(2025, 2, 10, 4, 0, 0)),
      at("edge", Date.UTC(2025, 2, 9, 4, 30, 0)), // Mar 8 23:30 EST
      at("edge", Date.UTC(2025, 2, 16, 4, 0, 0)), // Mar 16 00:00 EDT (+167.5h, day +8)
      at("hit", Date.UTC(2025, 2, 9, 4, 30, 0)),
      at("hit", Date.UTC(2025, 2, 16, 3, 59, 59, 999), "q"), // Mar 15 23:59:59.999 EDT (day +7)
    ];
    expect(
      run(
        "America/New_York",
        Date.UTC(2025, 2, 11, 3, 59, 59, 999),
        spring.slice(0, 2),
      ).nextDay,
    ).toEqual({
      previousDay: "2025-03-08",
      followUpDay: "2025-03-09",
      eligibleUsers: 0,
      reusedUsers: 0,
      rate: null,
    });
    expect(
      run(
        "America/New_York",
        Date.UTC(2025, 2, 11, 4, 0, 0),
        spring.slice(0, 2),
      ).nextDay,
    ).toEqual({
      previousDay: "2025-03-09",
      followUpDay: "2025-03-10",
      eligibleUsers: 1,
      reusedUsers: 1,
      rate: 1,
    });
    expect(
      run("America/New_York", Date.UTC(2025, 2, 16, 4, 0, 0), spring).sevenDay,
    ).toEqual({
      firstDayThrough: "2025-03-08",
      observedThroughDay: "2025-03-15",
      eligibleUsers: 2,
      reusedUsers: 1,
      rate: 0.5,
    });
    // US fall back (2025-11-02, 25h): +24.5h is still same day; day +7 exceeds 168h
    const fall = [
      at("same", Date.UTC(2025, 10, 2, 4, 0, 0)),
      at("same", Date.UTC(2025, 10, 3, 4, 30, 0)), // Nov 2 23:30 EST
      at("wide", Date.UTC(2025, 10, 1, 4, 0, 0)),
      at("wide", Date.UTC(2025, 10, 9, 4, 30, 0), "q"), // Nov 8 23:30 EST (+192.5h, day +7)
    ];
    expect(
      run("America/New_York", Date.UTC(2025, 10, 4, 5, 0, 0), fall.slice(0, 2))
        .nextDay,
    ).toEqual({
      previousDay: "2025-11-02",
      followUpDay: "2025-11-03",
      eligibleUsers: 1,
      reusedUsers: 0,
      rate: 0,
    });
    expect(
      run("America/New_York", Date.UTC(2025, 10, 9, 4, 59, 59, 999), fall)
        .sevenDay,
    ).toEqual({
      firstDayThrough: "2025-10-31",
      observedThroughDay: "2025-11-07",
      eligibleUsers: 0,
      reusedUsers: 0,
      rate: null,
    });
    expect(
      run("America/New_York", Date.UTC(2025, 10, 9, 5, 0, 0), fall).sevenDay,
    ).toEqual({
      firstDayThrough: "2025-11-01",
      observedThroughDay: "2025-11-08",
      eligibleUsers: 1,
      reusedUsers: 1,
      rate: 1,
    });
    // Non-UTC maturity boundary (Asia/Shanghai)
    const sh = [
      at("cn", Date.UTC(2025, 0, 19, 16, 0, 0)), // 2025-01-20 00:00+08
      at("cn", Date.UTC(2025, 0, 20, 16, 0, 0), "q"), // 2025-01-21 00:00+08
    ];
    expect(
      run("Asia/Shanghai", Date.UTC(2025, 0, 27, 15, 59, 59, 999), sh).sevenDay,
    ).toMatchObject({
      firstDayThrough: "2025-01-19",
      eligibleUsers: 0,
      rate: null,
    });
    expect(
      run("Asia/Shanghai", Date.UTC(2025, 0, 27, 16, 0, 0), sh).sevenDay,
    ).toMatchObject({
      firstDayThrough: "2025-01-20",
      observedThroughDay: "2025-01-27",
      eligibleUsers: 1,
      reusedUsers: 1,
      rate: 1,
    });
  });
});
