import { beforeEach, expect, it, vi } from "vitest";
import { createTauriFeaturePorts } from "@/shared/platform/tauri/features";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));
const snapshotId = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaa1";
const reviewId = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbb2";
const preview = {
  snapshotId,
  reviewId,
  filesChanged: false,
  databaseChanged: true,
};
const kept = { snapshotId, status: "kept" };

beforeEach(() => {
  invoke.mockReset();
});

it("uses only typed identifiers for interrupted config checks and confirmation", async () => {
  const port = createTauriFeaturePorts().changeSnapshots;
  invoke.mockResolvedValueOnce(preview).mockResolvedValueOnce(kept);
  expect(await port.previewInterruptedConfig(snapshotId)).toEqual(preview);
  expect(await port.keepInterruptedConfig(snapshotId, reviewId)).toEqual(kept);
  expect(invoke.mock.calls).toEqual([
    ["preview_interrupted_config", { snapshotId }],
    ["keep_interrupted_config", { snapshotId, reviewId }],
  ]);
});

it("rejects invalid snapshot and review identifiers before invoking", async () => {
  const port = createTauriFeaturePorts().changeSnapshots;
  for (const id of ["../local", snapshotId.replace("-4", "-3")]) {
    await expect(port.previewInterruptedConfig(id)).rejects.toThrow();
    await expect(port.keepInterruptedConfig(id, reviewId)).rejects.toThrow();
    await expect(port.keepInterruptedConfig(snapshotId, id)).rejects.toThrow();
  }
  expect(invoke).not.toHaveBeenCalled();
});

it("rejects unexpected fields, unbound IDs, missing booleans and non-final outcomes", async () => {
  const port = createTauriFeaturePorts().changeSnapshots;
  for (const raw of [
    null,
    { ...preview, snapshotId: reviewId },
    { ...preview, reviewId: "invalid" },
    { ...preview, filesChanged: 1 },
    { ...preview, databaseChanged: null },
    { ...preview, raw: "PRIVATE" },
  ]) {
    invoke.mockResolvedValueOnce(raw);
    await expect(port.previewInterruptedConfig(snapshotId)).rejects.toThrow();
  }
  for (const raw of [
    null,
    { ...kept, snapshotId: reviewId },
    { ...kept, status: "pending" },
    { ...kept, extra: "PRIVATE" },
  ]) {
    invoke.mockResolvedValueOnce(raw);
    await expect(
      port.keepInterruptedConfig(snapshotId, reviewId),
    ).rejects.toThrow();
  }
});

it("bounds a missing acknowledgement without retrying the write or accepting a late result", async () => {
  vi.useFakeTimers();
  try {
    const port = createTauriFeaturePorts().changeSnapshots;
    let finish!: () => void;
    invoke.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = () => resolve(kept);
        }),
    );
    const outcome = port.keepInterruptedConfig(snapshotId, reviewId);
    const check = expect(outcome).rejects.toThrow();
    await vi.advanceTimersByTimeAsync(15_000);
    await check;
    finish();
    await vi.runAllTimersAsync();
    expect(invoke).toHaveBeenCalledTimes(1);
    expect(vi.getTimerCount()).toBe(0);
  } finally {
    vi.useRealTimers();
  }
});
