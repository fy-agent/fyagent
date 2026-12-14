import { beforeEach, describe, expect, it, vi } from "vitest";

import { createChangePlansPort } from "@/shared/platform/tauri/feature-ports/changePlans";
import { changeJobWire, changeJobWorkBuddyWire } from "../fixtures/changePlans";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

const operation = "codex_provider_switch" as const;
const entry = { operation, targetProviderName: "Target", job: changeJobWire };
const page = { items: [entry], nextBeforePlanId: null };
const request = { operation, planId: entry.job.planId };

describe("accepted plan receipts", () => {
  beforeEach(() => invoke.mockReset());

  it("reads a bounded page, older entries and one accepted plan using only the read command", async () => {
    const { readChangePlanReceipts: read } = createChangePlansPort();
    const items = Array.from({ length: 10 }, (_, i) => ({
      ...entry,
      job: {
        ...changeJobWire,
        planId: `p${i}`,
        idempotencyKey: `p${i}`,
        jobId: `j${i}`,
        executionId: `j${i}`,
      },
    }));
    const first = { items, nextBeforePlanId: "p9" };
    const empty = { items: [], nextBeforePlanId: null };
    invoke
      .mockResolvedValueOnce(first)
      .mockResolvedValueOnce(page)
      .mockResolvedValueOnce(page)
      .mockResolvedValueOnce(empty);
    expect(await read({ operation })).toEqual(first);
    expect(await read({ operation, beforePlanId: "p9" })).toEqual(page);
    expect(await read(request)).toEqual(page);
    expect(await read({ operation, planId: "missing" })).toEqual(empty);
    expect(invoke.mock.calls).toEqual(
      [
        { operation },
        { operation, beforePlanId: "p9" },
        request,
        { operation, planId: "missing" },
      ].map((input) => ["read_change_plan_receipts", { input }]),
    );
  });

  it("keeps WorkBuddy model and subscription receipts distinct, including remaining effects", async () => {
    const { readChangePlanReceipts: read } = createChangePlansPort();
    const operation = "workbuddy_models_save" as const;
    const item = { ...entry, operation, job: changeJobWorkBuddyWire };
    const model = { ...page, items: [item] };
    const subscription = "workbuddy_subscription_save" as const;
    const withBinding = {
      ...item,
      operation: subscription,
      job: {
        ...item.job,
        resources: [
          ...item.job.resources,
          {
            kind: "work_buddy_subscription_binding",
            status: "pending",
            code: "pending",
          },
        ],
      },
    };
    for (const valid of [item, withBinding]) {
      const response = { ...page, items: [valid] };
      invoke.mockResolvedValueOnce(response);
      expect(await read({ operation: valid.operation })).toEqual(response);
    }
    invoke.mockResolvedValueOnce({
      ...model,
      items: [{ ...item, operation: subscription }],
    });
    await expect(read({ operation: subscription })).rejects.toThrow();
    invoke.mockResolvedValueOnce({
      ...model,
      items: [
        {
          ...item,
          job: {
            ...item.job,
            partialResult: {
              ...item.job.partialResult,
              remainingEffects: ["work_buddy_subscription_binding"],
            },
          },
        },
      ],
    });
    await expect(read({ operation })).rejects.toThrow();
  });

  it("rejects extra, ambiguous or invalid lookup values before IPC", async () => {
    const port = createChangePlansPort();
    for (const invalid of [
      { ...request, beforePlanId: "other" },
      { ...request, planId: "" },
      { operation, beforePlanId: "../private" },
      { operation, planId: undefined },
      { operation, beforePlanId: 42 },
      { operation: "palette" },
      { operation, token: "synthetic" },
      { operation, planId: "a".repeat(129) },
    ])
      await expect(
        port.readChangePlanReceipts(invalid as never),
      ).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
  });

  it("checks operation, resource family, cursor, bound identity and exact DTO shape", async () => {
    const port = createChangePlansPort();
    for (const invalid of [
      { ...page, extra: "redacted" },
      { ...page, nextBeforePlanId: "other" },
      { ...page, items: [{ ...entry, extra: "redacted" }] },
      {
        ...page,
        items: [{ ...entry, operation: "codex_provider_upsert_and_switch" }],
      },
      { ...page, items: [{ ...entry, job: changeJobWorkBuddyWire }] },
      {
        ...page,
        items: [
          {
            ...entry,
            job: { ...changeJobWire, planId: "other", idempotencyKey: "other" },
          },
        ],
      },
      {
        ...page,
        items: [
          { ...entry, job: { ...changeJobWire, idempotencyKey: "other" } },
        ],
      },
      {
        ...page,
        items: [{ ...entry, job: { ...changeJobWire, executionId: "other" } }],
      },
      {
        ...page,
        items: [{ ...entry, job: { ...changeJobWire, extra: "redacted" } }],
      },
      { ...page, items: [entry, entry] },
    ]) {
      invoke.mockResolvedValueOnce(invalid);
      await expect(port.readChangePlanReceipts(request)).rejects.toThrow();
    }
    for (const invalid of [
      { ...page, nextBeforePlanId: "other" },
      { ...page, items: [entry, entry] },
      {
        ...page,
        items: Array.from({ length: 11 }, (_, i) => ({
          ...entry,
          job: {
            ...entry.job,
            planId: `p${i}`,
            idempotencyKey: `p${i}`,
            jobId: `j${i}`,
            executionId: `j${i}`,
          },
        })),
      },
    ]) {
      invoke.mockResolvedValueOnce(invalid);
      await expect(
        port.readChangePlanReceipts({ operation }),
      ).rejects.toThrow();
    }
    invoke.mockResolvedValueOnce(page);
    await expect(
      port.readChangePlanReceipts({
        operation,
        beforePlanId: entry.job.planId,
      }),
    ).rejects.toThrow();
  });
});
