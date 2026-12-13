import { beforeEach, expect, it, vi } from "vitest";
import { createChangeSnapshotsPort } from "@/shared/platform/tauri/feature-ports/changeSnapshots";
const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
const operationId = "11223344-5566-4788-9900-112233445566";
const snapshotId = "11113344-5566-4788-9900-112233445566";
const previewId = "12343344-5566-4788-9900-112233445566";
const args = {
  operationId,
  ids: ["b", "a"],
  target: "codex" as const,
  enabled: true,
  preconfigureOnly: true,
  expectedIdentities: { b: { name: "example" } },
};
const preview = {
  operationId,
  previewId,
  targetId: "mcp.bulk",
  requestDigest: "a".repeat(64),
  expectedRevision: "b".repeat(64),
};
const receipt = {
  operationId,
  previewId,
  targetId: preview.targetId,
  requestDigest: preview.requestDigest,
  submittedCount: 2,
  confirmedNetChangedCount: 1,
  pendingVerificationCount: 0,
  conflictCount: 0,
  failedCount: 0,
  state: "confirmed",
  snapshotId,
  items: [
    { index: 0, state: "unchanged", committed: false },
    { index: 1, state: "confirmed", committed: true, snapshotId },
  ],
};
beforeEach(() => {
  invoke.mockReset();
});
it("recovers lost replies by reading exactly this operation and preserves item order", async () => {
  const port = createChangeSnapshotsPort();
  invoke
    .mockResolvedValueOnce(preview)
    .mockRejectedValueOnce(new Error("lost"))
    .mockResolvedValueOnce(receipt);
  const result = await port.assign("mcp.bulk", args);
  expect(result).toMatchObject({
    contractVersion: 1,
    operationId,
    snapshotId,
    confirmedNetChangedCount: 1,
    items: [
      { id: "b", status: "unchanged" },
      { id: "a", status: "confirmed" },
    ],
  });
  expect(invoke.mock.calls.map(([c]) => c)).toEqual([
    "preview_assignment_write",
    "apply_assignment_write",
    "get_write_operation_receipt",
  ]);
  expect(invoke.mock.calls[1][1]).toEqual({
    write: preview,
    request: {
      operationId,
      targetId: "mcp.bulk",
      preconfigureOnly: true,
      operations: [
        {
          id: "b",
          enabled: true,
          target: "codex",
          expectedIdentity: { name: "example" },
        },
        { id: "a", target: "codex", enabled: true },
      ],
    },
  });
  invoke
    .mockResolvedValueOnce({ ...receipt, previewId: operationId })
    .mockResolvedValueOnce(null)
    .mockResolvedValueOnce(receipt);
  await expect(port.lookupAssignment(operationId)).rejects.toThrow();
  await expect(port.lookupAssignment(operationId)).rejects.toThrow();
  await expect(port.lookupAssignment(operationId)).resolves.toMatchObject({
    items: result.items,
  });
  await expect(
    createChangeSnapshotsPort().lookupAssignment(operationId),
  ).rejects.toThrow();
  expect(
    invoke.mock.calls.filter(([c]) => c === "apply_assignment_write"),
  ).toHaveLength(1);
});
it("blocks mismatched previews without a write", async () => {
  invoke.mockResolvedValueOnce({ ...preview, operationId: snapshotId });
  await expect(
    createChangeSnapshotsPort().assign("mcp.bulk", args),
  ).rejects.toMatchObject({ outcome: "uncommitted" });
  expect(invoke).toHaveBeenCalledTimes(1);
});
it("binds the matrix operations to the preview and rejects contradictory replies", async () => {
  invoke.mockImplementation(
    async (command: string, payload: { request?: { operationId: string } }) =>
      command === "preview_assignment_write"
        ? { ...preview, operationId: payload.request?.operationId }
        : receipt,
  );
  await expect(
    createChangeSnapshotsPort().batchToggleMcpApp({
      operations: [{ id: "s", enabled: true, target: "codex" }],
    }),
  ).rejects.toThrow();
  expect(invoke.mock.calls.map(([c]) => c)).toEqual([
    "preview_assignment_write",
    "apply_assignment_write",
    "get_write_operation_receipt",
  ]);
});

it("reads only fixed local runtime flags and rejects an incomplete probe", async () => {
  const { createSimpleFeaturePorts } = await import(
    "@/shared/platform/tauri/feature-ports/simple"
  );
  const { mcp } = createSimpleFeaturePorts();
  invoke
    .mockResolvedValueOnce({ node: true, npx: false })
    .mockResolvedValueOnce({ node: true, npx: "true" });
  await expect(mcp.probeRuntimes()).resolves.toEqual({
    node: true,
    npx: false,
  });
  await expect(mcp.probeRuntimes()).rejects.toThrow();
  expect(invoke.mock.calls).toEqual([
    ["probe_mcp_runtimes"],
    ["probe_mcp_runtimes"],
  ]);
});
