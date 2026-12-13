#!/usr/bin/env node

// #514 / #504. Consume an already de-identified, consented export on stdin.
// Never inspect the application, its database, or a user's files.
import { readFileSync } from "node:fs";
import process from "node:process";

const DAY = 86_400_000;
const WEEK = 7 * DAY;
const MODES = ["full", "stage1", "lazy"];
const CHECKS = ["resources", "failures", "maintenance"];

class InvalidEvidence extends Error {}
function requireEvidence(valid, reason = "invalid_evidence") {
  if (!valid) throw new InvalidEvidence(reason);
}

function fields(value, allowed) {
  requireEvidence(
    value &&
      typeof value === "object" &&
      !Array.isArray(value) &&
      Object.keys(value).every((key) => allowed.includes(key)),
  );
}
function id(value) {
  return typeof value === "string" && /^[a-zA-Z0-9_-]{1,128}$/u.test(value);
}
function timestamp(value) {
  return (
    Number.isSafeInteger(value) && value > 0 && value <= 8_640_000_000_000_000
  );
}

function decision(criteriaMet, kind, pilot = false) {
  let status;
  if (criteriaMet == null) status = "insufficient";
  else if (!criteriaMet) status = "below_threshold";
  else if (kind !== "real") status = "simulation_only";
  else status = pilot ? "pilot_only" : "review_required";
  return { criteriaMet, status };
}

function assessGateway(data, kind) {
  requireEvidence(data, "no_measurements");
  fields(data, ["taskIds", "measurements", "basis", "costReview"]);
  requireEvidence(
    data.basis === "measured" &&
      Array.isArray(data.measurements) &&
      data.measurements.length,
    "no_measurements",
  );
  requireEvidence(
    Array.isArray(data.taskIds) && data.taskIds.every(id),
    "missing_task_set",
  );
  const expected = new Set(data.taskIds);
  requireEvidence(
    expected.size === data.taskIds.length &&
      data.measurements.length === expected.size * MODES.length,
    "task_set_mismatch",
  );
  const grouped = new Map();
  const first = data.measurements[0];
  for (const row of data.measurements) {
    fields(row, [
      "taskId",
      "mode",
      "toolTokens",
      "elapsedMs",
      "tokenizerId",
      "timingId",
    ]);
    requireEvidence(
      expected.has(row.taskId) && MODES.includes(row.mode),
      "task_set_mismatch",
    );
    requireEvidence(
      id(row.tokenizerId) &&
        row.tokenizerId === first.tokenizerId &&
        id(row.timingId) &&
        row.timingId === first.timingId &&
        Number.isSafeInteger(row.toolTokens) &&
        row.toolTokens >= 0 &&
        Number.isFinite(row.elapsedMs) &&
        row.elapsedMs >= 0,
      "incomparable_measurement",
    );
    const group = grouped.get(row.taskId) ?? {};
    requireEvidence(!group[row.mode], "task_set_mismatch");
    group[row.mode] = row;
    grouped.set(row.taskId, group);
  }

  const toolTokens = { full: 0, stage1: 0, lazy: 0 };
  const addedMs = [];
  for (const group of grouped.values()) {
    for (const mode of MODES) {
      requireEvidence(group[mode], "task_set_mismatch");
      toolTokens[mode] += group[mode].toolTokens;
      requireEvidence(Number.isSafeInteger(toolTokens[mode]));
    }
    // Do not silently drop a missing pair or treat an unknown denominator as zero.
    requireEvidence(group.stage1.toolTokens > 0, "missing_baseline");
    addedMs.push(group.lazy.elapsedMs - group.stage1.elapsedMs);
  }
  addedMs.sort((a, b) => a - b);
  const addedP95Ms = addedMs[Math.ceil(addedMs.length * 0.95) - 1];
  const saved = toolTokens.stage1 - toolTokens.lazy;
  const numericTargetsMet =
    100n * BigInt(saved) >= 30n * BigInt(toolTokens.stage1) &&
    addedP95Ms <= 200;
  const review = data.costReview ?? {};
  fields(review, CHECKS);
  const costReviewPassed = CHECKS.some((key) => review[key] === false)
    ? false
    : CHECKS.every((key) => review[key] === true)
      ? true
      : null;
  return {
    tasks: grouped.size,
    toolTokens,
    reductionRate: saved / toolTokens.stage1,
    addedP95Ms,
    numericTargetsMet,
    costReviewPassed,
    ...decision(numericTargetsMet && costReviewPassed, kind),
  };
}

// Calendar boundaries use the chosen business timezone. Durations use elapsed time.
function calendarDay(timeZone) {
  requireEvidence(
    typeof timeZone === "string" && timeZone.length > 0,
    "invalid_time_zone",
  );
  let formatter;
  try {
    formatter = new Intl.DateTimeFormat("en-US", {
      timeZone,
      year: "numeric",
      month: "numeric",
      day: "numeric",
    });
  } catch {
    throw new InvalidEvidence("invalid_time_zone");
  }
  return (atMs) => {
    const parts = Object.fromEntries(
      formatter
        .formatToParts(atMs)
        .map(({ type, value }) => [type, Number(value)]),
    );
    return Date.UTC(parts.year, parts.month - 1, parts.day) / DAY;
  };
}
const monday = (day) => day - ((((day + 3) % 7) + 7) % 7);
const label = (day) => new Date(day * DAY).toISOString().slice(0, 10);

function reuseCounts(eligibleUsers, reusedUsers) {
  return {
    eligibleUsers,
    reusedUsers,
    rate: eligibleUsers ? reusedUsers / eligibleUsers : null,
  };
}

function assessActivity(data, kind) {
  requireEvidence(data, "no_activity");
  fields(data, ["timeZone", "observedThroughMs", "completeHistory", "events"]);
  const { timeZone, observedThroughMs, events } = data;
  requireEvidence(
    data.completeHistory === true &&
      timestamp(observedThroughMs) &&
      Array.isArray(events) &&
      (kind !== "real" || observedThroughMs <= Date.now()),
    "incomplete_history",
  );
  const day = calendarDay(timeZone);
  const weeklyStart = monday(day(observedThroughMs)) - 7;
  const lastMature = monday(day(observedThroughMs - WEEK)) - 7;
  const inWeek = (d) => d >= weeklyStart && d < weeklyStart + 7;
  const active = new Set();
  const work = new Map();
  for (const row of events) {
    if (
      [
        "sample_demo_viewed",
        "active",
        "browse",
        "configuration",
        "probe",
      ].includes(row?.type)
    ) {
      fields(row, ["type", "userId", "atMs"]);
      requireEvidence(
        id(row.userId) && timestamp(row.atMs) && row.atMs <= observedThroughMs,
      );
      if (row.type !== "sample_demo_viewed" && inWeek(day(row.atMs)))
        active.add(row.userId);
      continue;
    }
    fields(row, [
      "type",
      "userId",
      "requestId",
      "projectId",
      "capabilityId",
      "confirmedAtMs",
    ]);
    requireEvidence(
      ["real_task_confirmed", "verified_completion"].includes(row.type) &&
        id(row.userId) &&
        id(row.projectId) &&
        id(row.requestId) &&
        (row.capabilityId === null || id(row.capabilityId)) &&
        timestamp(row.confirmedAtMs) &&
        row.confirmedAtMs <= observedThroughMs,
    );
    const old = work.get(row.requestId);
    requireEvidence(
      !old ||
        (old.userId === row.userId &&
          old.projectId === row.projectId &&
          old.capabilityId === row.capabilityId),
      "conflicting_receipt",
    );
    if (!old || row.confirmedAtMs < old.confirmedAtMs)
      work.set(row.requestId, row);
  }

  // Lifetime history establishes first successes and existing projects across weeks.
  const users = new Map();
  const returning = new Set();
  const ordered = [...work.values()].sort(
    (a, b) =>
      a.confirmedAtMs - b.confirmedAtMs || (a.requestId < b.requestId ? -1 : 1),
  );
  for (const row of ordered) {
    const { userId, projectId, capabilityId, confirmedAtMs: at } = row;
    const d = day(at);
    const person = users.get(userId) ?? {
      start: at,
      cohort: monday(d),
      projects: new Map(),
      reused: false,
      capability: null,
      repeated: false,
    };
    // Reuse is scoped to this person and project, never to a display label.
    const previous = person.projects.get(projectId);
    const crossDay = previous !== undefined && previous < d;
    if (previous === undefined) person.projects.set(projectId, d);
    if (inWeek(d)) {
      active.add(userId);
      if (crossDay) returning.add(userId);
    }
    if (crossDay && at <= person.start + WEEK) person.reused = true;
    if (capabilityId !== null) {
      person.capability ??= { id: capabilityId, start: at };
      const first = person.capability;
      if (
        capabilityId === first.id &&
        first.start < at &&
        at <= first.start + WEEK
      )
        person.repeated = true;
    }
    users.set(userId, person);
  }

  const people = [...users.values()];
  const pilotUsers = people.filter(
    (u) => u.capability && u.capability.start + WEEK <= observedThroughMs,
  );
  const pilot = reuseCounts(
    pilotUsers.length,
    pilotUsers.filter((u) => u.repeated).length,
  );
  const cohorts = [lastMature - 7, lastMature].map((week) => {
    const members = people.filter((u) => u.cohort === week);
    return {
      weekStart: label(week),
      ...reuseCounts(members.length, members.filter((u) => u.reused).length),
    };
  });
  return {
    timeZone,
    observedThroughMs,
    weekly: {
      weekStart: label(weeklyStart),
      activeUsers: active.size,
      reusedUsers: returning.size,
      rate: active.size ? returning.size / active.size : null,
    },
    pilot: {
      ...pilot,
      ...decision(
        pilot.eligibleUsers < 30
          ? null
          : pilot.reusedUsers * 4 >= pilot.eligibleUsers,
        kind,
        true,
      ),
    },
    store: {
      cohorts,
      ...decision(
        cohorts.some((c) => c.eligibleUsers < 100)
          ? null
          : cohorts.every((c) => 10 * c.reusedUsers >= 3 * c.eligibleUsers),
        kind,
      ),
    },
  };
}

function assess(input) {
  fields(input, ["version", "kind", "consented", "gateway", "activity"]);
  const { kind } = input;
  requireEvidence(
    input.version === 1 &&
      ["real", "sample_demo", "synthetic"].includes(kind) &&
      (kind !== "real" || input.consented === true),
  );
  const insufficient = decision(null, kind);
  let gateway = {
    ...insufficient,
    tasks: null,
    toolTokens: null,
    addedP95Ms: null,
    reductionRate: null,
    numericTargetsMet: null,
    costReviewPassed: null,
  };
  let activity = {
    weekly: {
      weekStart: null,
      activeUsers: null,
      reusedUsers: null,
      rate: null,
    },
    pilot: {
      ...insufficient,
      eligibleUsers: null,
      reusedUsers: null,
      rate: null,
    },
    store: { ...insufficient, cohorts: [] },
  };
  if (kind !== "sample_demo") {
    try {
      gateway = assessGateway(input.gateway, kind);
    } catch (error) {
      if (!(error instanceof InvalidEvidence)) throw error;
      gateway.reason = error.message;
    }
    try {
      activity = assessActivity(input.activity, kind);
    } catch (error) {
      if (!(error instanceof InvalidEvidence)) throw error;
      activity.store.reason = activity.pilot.reason = error.message;
    }
  }
  return { version: 1, kind, authorized: false, gateway, ...activity };
}

try {
  requireEvidence(process.argv.length === 2 && !process.stdin.isTTY);
  const input = JSON.parse(readFileSync(0, "utf8"));
  const report = assess(input);
  console.log(JSON.stringify(report, null, 2));
  const requested = [];
  if ("gateway" in input) requested.push(report.gateway);
  if ("activity" in input) requested.push(report.store);
  // Exit 0 means the requested decisions may go to human review, never release.
  process.exitCode =
    requested.length && requested.every((d) => d.status === "review_required")
      ? 0
      : 1;
} catch {
  console.log(JSON.stringify({ authorized: false, error: "invalid_input" }));
  process.exitCode = 2;
}
