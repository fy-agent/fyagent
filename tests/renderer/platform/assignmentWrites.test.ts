import { beforeEach, expect, it, vi } from "vitest";
import { sanitizeSkillBatchAssignmentError } from "@/shared/features/skills";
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
it("counts only the cells actually changed by a matrix write", async () => {
  invoke.mockResolvedValueOnce(preview).mockResolvedValueOnce(receipt);
  await expect(
    createChangeSnapshotsPort().batchToggleMcpApp({
      operationId,
      operations: [
        { id: "same", target: "codex", enabled: true },
        { id: "changed", target: "codex", enabled: true },
      ],
    }),
  ).resolves.toEqual({ snapshotId, changedIndices: [1] });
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
it("recovers the ordered assignment after the port was rebuilt, without resubmitting", async () => {
  invoke.mockResolvedValueOnce({
    receipt,
    ids: ["b", "a"],
    preconfigureOnly: true,
  });
  const result =
    await createChangeSnapshotsPort().lookupAssignment(operationId);
  expect(result?.items).toEqual([
    { id: "b", status: "unchanged" },
    { id: "a", status: "confirmed" },
  ]);
  expect(invoke.mock.calls).toEqual([
    ["get_write_operation_receipt", { operationId, resolveAssignment: true }],
  ]);
});
it.each([
  { receipt: { ...receipt, operationId: snapshotId }, ids: ["b", "a"] },
  { receipt, ids: ["a", "a"] },
  { receipt, ids: ["a"] },
  { receipt: { ...receipt, targetId: "prompt.enable" }, ids: ["a", "b"] },
])("does not promote a malformed journal response", async (reply) => {
  invoke.mockResolvedValueOnce({ ...reply, preconfigureOnly: false });
  await expect(
    createChangeSnapshotsPort().lookupAssignment(operationId),
  ).rejects.toThrow();
  expect(invoke).toHaveBeenCalledTimes(1);
});
it("binds the Skill source digest and distinguishes verified links from preference-only receipts", async () => {
  const port = createChangeSnapshotsPort();
  const targetId = "skill.bulk";
  const rev = "f".repeat(64);
  invoke
    .mockResolvedValueOnce({ ...preview, targetId })
    .mockResolvedValueOnce({ ...receipt, targetId });
  const out = await port.assign(targetId, {
    ...args,
    preconfigureOnly: false,
    expectedVersions: { a: rev },
  });
  expect(
    invoke.mock.calls[0][1].request.operations[1].expectedIdentity,
  ).toEqual({ sourceRevision: rev });
  expect(out.items?.[1]).toEqual({
    id: "a",
    status: "confirmed",
    verifiedProjection: true,
  });
  invoke.mockResolvedValueOnce({
    receipt: { ...receipt, targetId },
    ids: ["b", "a"],
    preconfigureOnly: true,
  });
  const saved = await createChangeSnapshotsPort().lookupAssignment(operationId);
  expect(saved?.items[1]).toEqual({ id: "a", status: "confirmed" });
});
it("rejects bad or inconsistent skill digests before preview", async () => {
  for (const value of ["raw", "a".repeat(64)]) {
    await expect(
      createChangeSnapshotsPort().assign("skill.bulk", {
        ...args,
        expectedVersions: { a: value },
        expectedIdentities: { a: { sourceRevision: "b".repeat(64) } },
      }),
    ).rejects.toMatchObject({ outcome: "uncommitted" });
  }
  expect(invoke).not.toHaveBeenCalled();
});
it("checks a no-op selection without applying or journaling any rows", async () => {
  const port = createChangeSnapshotsPort();
  invoke
    .mockResolvedValueOnce({ operationId, verified: true })
    .mockResolvedValueOnce({ operationId: snapshotId, verified: true })
    .mockResolvedValueOnce({ operationId, verified: false });
  expect(await port.verifyAssignment("mcp.bulk", args)).toBe(true);
  expect(await port.verifyAssignment("mcp.bulk", args)).toBe(false);
  expect(await port.verifyAssignment("mcp.bulk", args)).toBe(false);
  expect(invoke.mock.calls).toHaveLength(3);
  expect(
    invoke.mock.calls.every(
      ([cmd, p]) =>
        cmd === "preview_assignment_write" &&
        p.verifyOnly === true &&
        p.request.preconfigureOnly === true,
    ),
  ).toBe(true);
});

const pending = {
  operationId,
  targetId: "mcp.bulk",
  preconfigureOnly: false,
  state: "confirmed",
  snapshotId,
  changedIndices: [0, 1],
  missingCount: 0,
  operations: [
    { id: "a", target: "claude", enabled: false },
    { id: "a", target: "codex", enabled: true },
  ],
};
it("discovers the same resource under two matrix targets after a restart and acknowledges only the bound operation", async () => {
  const port = createChangeSnapshotsPort();
  invoke.mockResolvedValueOnce([pending]).mockResolvedValueOnce({
    operationId,
    acknowledged: true,
    deliveryId: "a".repeat(64),
    record: pending,
  });
  await expect(port.pendingAssignments("mcp")).resolves.toEqual([pending]);
  await expect(port.acknowledgeAssignment(operationId)).resolves.toEqual(
    pending,
  );
  expect(invoke.mock.calls).toEqual([
    ["list_pending_assignments", { kind: "mcp" }],
    ["acknowledge_assignment", { operationId }],
  ]);
});
it("accepts partial changedIndices on confirmed rows and missingCount>0 with subset or empty operations on conflict rows", async () => {
  const port = createChangeSnapshotsPort();
  const partialConfirmed = {
    ...pending,
    changedIndices: [1],
  };
  const partialConflict = {
    operationId,
    targetId: "skill.bulk",
    preconfigureOnly: false,
    state: "conflict",
    snapshotId: null,
    changedIndices: [],
    missingCount: 1,
    operations: [{ id: "a", target: "codex", enabled: true }],
  };
  const emptyConflict = {
    operationId: snapshotId,
    targetId: "mcp.toggle",
    preconfigureOnly: false,
    state: "conflict",
    snapshotId: null,
    changedIndices: [],
    missingCount: 1,
    operations: [],
  };
  invoke
    .mockResolvedValueOnce([partialConfirmed])
    .mockResolvedValueOnce([partialConflict])
    .mockResolvedValueOnce([emptyConflict])
    .mockResolvedValueOnce({
      operationId,
      acknowledged: true,
      deliveryId: "a".repeat(64),
      record: partialConflict,
    });
  await expect(port.pendingAssignments("mcp")).resolves.toEqual([
    partialConfirmed,
  ]);
  await expect(port.pendingAssignments("skill")).resolves.toEqual([
    partialConflict,
  ]);
  await expect(port.pendingAssignments("mcp")).resolves.toEqual([
    emptyConflict,
  ]);
  await expect(port.acknowledgeAssignment(operationId)).resolves.toEqual(
    partialConflict,
  );
});
it("preserves the caller operation ID when both matrix replies are lost", async () => {
  invoke.mockImplementation(async (command, payload) => {
    if (command === "preview_assignment_write")
      return { ...preview, operationId: payload.request.operationId };
    throw new Error("lost");
  });
  await expect(
    createChangeSnapshotsPort().batchToggleMcpApp({
      operationId,
      operations: [{ id: "a", target: "codex", enabled: true }],
    }),
  ).rejects.toThrow();
  expect(invoke.mock.calls[0][1].request.operationId).toBe(operationId);
  expect(invoke.mock.calls[2]).toEqual([
    "get_write_operation_receipt",
    { operationId },
  ]);
});
it.each(
  [
    [pending, pending],
    [
      {
        ...pending,
        operations: [pending.operations[0], pending.operations[0]],
      },
    ],
    [
      {
        ...pending,
        operations: [{ ...pending.operations[0], target: "future" }],
      },
    ],
    [
      {
        ...pending,
        operations: [{ ...pending.operations[0], expectedIdentity: {} }],
      },
    ],
    [{ ...pending, targetId: "skill.bulk" }],
    [{ ...pending, snapshotId: null }],
    [{ ...pending, state: "conflict" }],
    [{ ...pending, operationId: "bad" }],
    [{ ...pending, changedIndices: [] }],
    [{ ...pending, changedIndices: [0, 0] }],
    [{ ...pending, changedIndices: [1, 0] }],
    [{ ...pending, changedIndices: [2] }],
    [{ ...pending, changedIndices: [-1] }],
    [{ ...pending, changedIndices: [0.5] }],
    [
      {
        ...pending,
        state: "unchanged",
        snapshotId: null,
        changedIndices: [0],
      },
    ],
    [
      {
        ...pending,
        state: "conflict",
        snapshotId: null,
        changedIndices: [0],
      },
    ],
    [{ ...pending, missingCount: 1 }],
    [
      {
        ...pending,
        state: "unchanged",
        snapshotId: null,
        changedIndices: [],
        missingCount: 1,
      },
    ],
    [
      {
        ...pending,
        state: "conflict",
        snapshotId: null,
        changedIndices: [],
        operations: [],
        missingCount: 0,
      },
    ],
    [
      {
        ...pending,
        targetId: "mcp.toggle",
        state: "conflict",
        snapshotId: null,
        changedIndices: [],
        operations: [pending.operations[0]],
        missingCount: 1,
      },
    ],
    [
      {
        ...pending,
        state: "conflict",
        snapshotId: null,
        changedIndices: [],
        operations: [pending.operations[0]],
        missingCount: 512,
      },
    ],
    [
      {
        operationId,
        targetId: "mcp.bulk",
        preconfigureOnly: false,
        state: "confirmed",
        snapshotId,
        operations: pending.operations,
      },
    ],
  ].map((rows) => ({ rows })),
)("rejects a contradictory pending list %#", async ({ rows }) => {
  invoke.mockResolvedValueOnce(rows);
  await expect(
    createChangeSnapshotsPort().pendingAssignments("mcp"),
  ).rejects.toThrow();
});
it("rejects acknowledgements for another operation, legacy void-like replies, pending records, and invalid keys", async () => {
  const port = createChangeSnapshotsPort();
  const invalidReplies = [
    { operationId, acknowledged: true, record: pending },
    { operationId, acknowledged: true, record: pending, deliveryId: "wrong" },
    { operationId: snapshotId, acknowledged: true, record: pending },
    { operationId, acknowledged: true },
    { operationId, acknowledged: true, record: null },
    {
      operationId,
      acknowledged: true,
      deliveryId: "a".repeat(64),
      record: { ...pending, operationId: snapshotId },
    },
    {
      operationId,
      acknowledged: true,
      deliveryId: "a".repeat(64),
      record: {
        ...pending,
        state: "pending_verification",
        snapshotId: null,
        changedIndices: [],
      },
    },
    {
      operationId,
      acknowledged: true,
      deliveryId: "a".repeat(64),
      record: { ...pending, changedIndices: [] },
    },
    {
      operationId,
      acknowledged: true,
      deliveryId: "a".repeat(64),
      record: { ...pending, missingCount: 1 },
    },
  ];
  for (const reply of invalidReplies) {
    invoke.mockResolvedValueOnce(reply);
    await expect(port.acknowledgeAssignment(operationId)).rejects.toThrow();
  }
  await expect(port.acknowledgeAssignment("bad")).rejects.toThrow();
  expect(invoke).toHaveBeenCalledTimes(invalidReplies.length);
});
it("browser mock port returns recorded preview assignment on acknowledge and null instead of void for untracked IDs", async () => {
  const { createBrowserFeaturePorts } = await import(
    "@/shared/platform/browser/features"
  );
  const port = createBrowserFeaturePorts().changeSnapshots;
  const created = await port.batchToggleMcpApp({
    operationId,
    operations: [{ id: "a", target: "codex", enabled: true }],
  });
  expect(created.snapshotId).toBeTruthy();
  await expect(port.acknowledgeAssignment(operationId)).resolves.toEqual({
    operationId,
    targetId: "mcp.bulk",
    operations: [{ id: "a", target: "codex", enabled: true }],
    changedIndices: [0],
    missingCount: 0,
    preconfigureOnly: false,
    state: "confirmed",
    snapshotId: created.snapshotId,
  });
  await expect(port.acknowledgeAssignment(operationId)).resolves.toBeNull();
  await expect(port.acknowledgeAssignment(snapshotId)).resolves.toBeNull();
  await expect(port.acknowledgeAssignment("bad")).rejects.toThrow();
});

it("only confirms delivery for the exact final native receipt after readback", async () => {
  const port = createChangeSnapshotsPort();
  const deliveryId = "e".repeat(64);
  invoke
    .mockResolvedValueOnce({
      operationId,
      acknowledged: true,
      deliveryId,
      record: pending,
    })
    .mockResolvedValueOnce({ operationId, delivered: true, deliveryId });
  const observed = await port.acknowledgeAssignment(operationId);
  expect(invoke).toHaveBeenCalledTimes(1);
  await expect(
    port.confirmAssignmentDelivery!({ ...observed! }),
  ).rejects.toThrow();
  await port.confirmAssignmentDelivery!(observed!);
  expect(invoke.mock.calls[1]).toEqual([
    "acknowledge_assignment",
    { operationId, deliveryId },
  ]);
});

it("propagates closed batch_limit_exceeded and snapshot_size_exceeded reasonCodes through submitMatrix without forwarding raw backend text", async () => {
  const port = createChangeSnapshotsPort();

  // 1. > 512 operations rejected pre-flight as uncommitted with closed reasonCode and zero IPC calls
  const oversizedOps = Array.from({ length: 513 }, (_, index) => ({
    id: `skill-${index}`,
    target: "codex" as const,
    enabled: true,
  }));
  let caughtLimit: unknown;
  try {
    await port.batchToggleSkillApp({ operationId, operations: oversizedOps });
  } catch (error) {
    caughtLimit = error;
  }
  expect(caughtLimit).toMatchObject({
    outcome: "uncommitted",
    reasonCode: "batch_limit_exceeded",
  });
  expect(sanitizeSkillBatchAssignmentError(caughtLimit)).toBe(
    "单次最多分配 512 项，请分批应用。",
  );
  expect(invoke).not.toHaveBeenCalled();

  // 2. Preview rejecting with 64 MiB limit propagates closed reasonCode without leaking raw diagnostic
  invoke.mockRejectedValueOnce(
    new Error("Skill 批量快照超过 64 MiB: C:\\Users\\alice\\.claude\\skills"),
  );
  let caughtPreviewLimit: unknown;
  try {
    await port.batchToggleSkillApp({
      operationId,
      operations: [{ id: "s1", target: "codex", enabled: true }],
    });
  } catch (error) {
    caughtPreviewLimit = error;
  }
  expect(caughtPreviewLimit).toMatchObject({
    outcome: "uncommitted",
    reasonCode: "snapshot_size_exceeded",
  });
  expect(
    caughtPreviewLimit instanceof Error ? caughtPreviewLimit.message : "",
  ).not.toContain("C:\\Users\\alice");
  expect(sanitizeSkillBatchAssignmentError(caughtPreviewLimit)).toBe(
    "本批变更涉及的技能文件总大小超出安全备份限额，请分批提交。",
  );

  // 3. Apply rejecting with 64 MiB limit preserves uncertain-write receipt lookup and propagates closed reasonCode
  invoke.mockReset();
  invoke
    .mockResolvedValueOnce({ ...preview, targetId: "skill.bulk" })
    .mockRejectedValueOnce(
      new Error("Skill 批量快照超过 64 MiB: /Users/alice/.claude/skills"),
    )
    .mockResolvedValueOnce(null);
  let caughtApplyLimit: unknown;
  try {
    await port.batchToggleSkillApp({
      operationId,
      operations: [{ id: "s1", target: "codex", enabled: true }],
    });
  } catch (error) {
    caughtApplyLimit = error;
  }
  expect(invoke.mock.calls.map(([cmd]) => cmd)).toEqual([
    "preview_assignment_write",
    "apply_assignment_write",
    "get_write_operation_receipt",
  ]);
  expect(caughtApplyLimit).toMatchObject({
    reasonCode: "snapshot_size_exceeded",
  });
  expect(
    caughtApplyLimit &&
      typeof caughtApplyLimit === "object" &&
      "outcome" in caughtApplyLimit,
  ).toBe(false);
  expect(
    caughtApplyLimit instanceof Error ? caughtApplyLimit.message : "",
  ).not.toContain("/Users/alice");
  expect(sanitizeSkillBatchAssignmentError(caughtApplyLimit)).toBe(
    "本批变更涉及的技能文件总大小超出安全备份限额，请分批提交。",
  );
});
