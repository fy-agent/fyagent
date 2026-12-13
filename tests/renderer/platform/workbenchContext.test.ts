import { beforeEach, expect, it, vi } from "vitest";
import { contextApproval } from "@/shared/features/workbench-context";
import { teamFingerprintSchema } from "@/shared/features/workbench-team";
import { createContextPort } from "@/shared/platform/tauri/feature-ports/workbenchContext";
import { createBrowserFeaturePorts } from "@/shared/platform/browser/features";
const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
beforeEach(() => {
  invoke.mockReset();
});
const scope = "c0000000-a001-8000-a000-000000000001";
const id = "50000000-a001-4000-a000-000000000002";
const toolIdA = "60000000-a001-4000-a000-000000000001";
const toolIdB = "60000000-a001-4000-a000-000000000002";
const toolIdC = "60000000-a001-4000-a000-000000000003";
const makeToolId = (index: number) =>
  `60000000-a001-4000-a000-${index.toString(16).padStart(12, "0")}`;
const request = {
  sourceRevision: "b".repeat(64),
  promptText: "写摘要",
  excludedIds: [id],
  preferProject: [],
};
const memory = {
  id,
  version: 2,
  text: "无需发送",
  scope: "project",
  ruleKey: null,
  required: false,
  selected: false,
  sensitive: false,
};
const view = {
  agentId: "codex",
  sourceRevision: request.sourceRevision,
  digest: "d".repeat(64),
  modelLabel: "test",
  billingDisclosure: "按用量计费",
  estimatedTokens: 3,
  toolTokens: 0,
  conflicts: [],
  memories: [memory],
  sensitive: false,
  redactedPrompt: null,
  blocked: false,
};
const selectedToolA = {
  id: toolIdA,
  serverId: "mcp-alpha",
  toolName: "read_file.v1-beta",
  estimatedTokens: 42,
  expiresAt: 1,
  selected: true,
  schema: '{"type":"object","properties":{"path":{"type":"string"}}}',
};
const selectedToolB = {
  id: toolIdB,
  serverId: "mcp-beta",
  toolName: "read_file.v1-beta",
  estimatedTokens: 18,
  expiresAt: 1_700_000_000_000,
  selected: true,
  schema: '{"type":"object"}',
};
const unselectedToolC = {
  id: toolIdC,
  serverId: "mcp-alpha",
  toolName: "write_file",
  estimatedTokens: 64,
  expiresAt: 1_700_000_000_000,
  selected: false,
  schema: null,
};
it("binds the current project and checks exclusions against the native preview", async () => {
  const port = createContextPort();
  invoke.mockResolvedValueOnce(view);
  await expect(port.inspect(scope, request)).resolves.toEqual(view);
  expect(invoke).toHaveBeenCalledWith("inspect_workbench_context", {
    scope,
    request,
  });
  for (const reply of [
    { ...view, memories: [{ ...memory, selected: true }] },
    { ...view, sourceRevision: "other" },
    { ...view, sensitive: true },
    { ...view, tooLarge: true },
    { ...view, conflicts: ["语气"] },
    { ...view, memories: [memory, memory] },
    { ...view, memories: [] },
    { ...view, memories: [{ ...memory, required: true }] },
  ]) {
    invoke.mockResolvedValueOnce(reply);
    await expect(port.inspect(scope, request)).rejects.toBeDefined();
  }
  await expect(
    createBrowserFeaturePorts().workbenchContext.inspect(scope, request),
  ).rejects.toBeDefined();
});
it("does not log or echo native exception contents", async () => {
  invoke.mockRejectedValueOnce(new Error("private-fixture"));
  await expect(createContextPort().inspect(scope, request)).rejects.not.toThrow(
    "private-fixture",
  );
});
it("omits empty toolIds, preserves legacy compatibility, and accepts valid MCP tool selections without checking current time", async () => {
  const port = createContextPort();

  // Empty toolIds array and undefined toolIds are omitted on the wire and stay compatible with legacy previews.
  for (const emptyRequest of [
    { ...request, toolIds: [] },
    { ...request, toolIds: undefined },
  ]) {
    invoke.mockResolvedValueOnce(view);
    await expect(port.inspect(scope, emptyRequest)).resolves.toEqual(view);
    expect(invoke).toHaveBeenLastCalledWith("inspect_workbench_context", {
      scope,
      request,
    });
    const forwarded = invoke.mock.calls.at(-1)?.[1] as {
      request: Record<string, unknown>;
    };
    expect("toolIds" in forwarded.request).toBe(false);
  }

  // Unselected availableTools with no requested toolIds and toolTokens === 0.
  const unselectedOnlyView = {
    ...view,
    toolTokens: 0,
    availableTools: [unselectedToolC],
  };
  invoke.mockResolvedValueOnce(unselectedOnlyView);
  await expect(port.inspect(scope, request)).resolves.toEqual(
    unselectedOnlyView,
  );

  // Order-independent set match, past expiresAt accepted, same toolName across servers allowed.
  const selectedView = {
    ...view,
    toolTokens: selectedToolA.estimatedTokens + selectedToolB.estimatedTokens,
    availableTools: [selectedToolB, unselectedToolC, selectedToolA],
  };
  invoke.mockResolvedValueOnce(selectedView);
  await expect(
    port.inspect(scope, { ...request, toolIds: [toolIdA, toolIdB] }),
  ).resolves.toEqual(selectedView);
  expect(invoke).toHaveBeenLastCalledWith("inspect_workbench_context", {
    scope,
    request: { ...request, toolIds: [toolIdA, toolIdB] },
  });

  // Boundary lengths: serverId 512, toolName 128, selected schema exact 8192 UTF-8 bytes (multi-byte).
  const multiBytePadding = "中".repeat(2727); // 8181 UTF-8 bytes
  const exact8192Schema = JSON.stringify({ t: `${multiBytePadding}abc` }); // 8 + 8181 + 3 = 8192 bytes
  expect(new TextEncoder().encode(exact8192Schema).byteLength).toBe(8192);
  const boundaryTool = {
    id: toolIdA,
    serverId: "s".repeat(512),
    toolName: "A".repeat(128),
    estimatedTokens: Number.MAX_SAFE_INTEGER,
    expiresAt: Number.MAX_SAFE_INTEGER,
    selected: true,
    schema: exact8192Schema,
  };
  const boundaryView = {
    ...view,
    blocked: true,
    tooLarge: true,
    toolTokens: boundaryTool.estimatedTokens,
    availableTools: [boundaryTool],
  };
  invoke.mockResolvedValueOnce(boundaryView);
  await expect(
    port.inspect(scope, { ...request, toolIds: [toolIdA] }),
  ).resolves.toEqual(boundaryView);

  // Maximum 32 unique toolIds is allowed.
  const thirtyTwoIds = Array.from({ length: 32 }, (_, i) => makeToolId(i + 1));
  const thirtyTwoTools = thirtyTwoIds.map((tid, i) => ({
    id: tid,
    serverId: "mcp-alpha",
    toolName: `tool_${i}`,
    estimatedTokens: 10,
    expiresAt: 1,
    selected: true,
    schema: "{}",
  }));
  const maxView = {
    ...view,
    toolTokens: 320,
    availableTools: thirtyTwoTools,
  };
  invoke.mockResolvedValueOnce(maxView);
  await expect(
    port.inspect(scope, { ...request, toolIds: thirtyTwoIds }),
  ).resolves.toEqual(maxView);
});
it("validates request toolIds and shared contextApproval while keeping teamFingerprintSchema working", async () => {
  const port = createContextPort();
  const thirtyThreeIds = Array.from({ length: 33 }, (_, i) =>
    makeToolId(i + 1),
  );

  for (const badRequest of [
    { ...request, toolIds: [toolIdA, toolIdA] },
    { ...request, toolIds: thirtyThreeIds },
    { ...request, toolIds: [toolIdA.toUpperCase()] },
    { ...request, toolIds: ["not-a-uuid"] },
    { ...request, schema: "{}" },
    { ...request, command: "ls" },
    { ...request, availableTools: [] },
  ]) {
    await expect(
      port.inspect(scope, badRequest as typeof request),
    ).rejects.toThrow("unsafe_input");
  }
  expect(invoke).not.toHaveBeenCalled();

  const baseApproval = {
    digest: "a".repeat(64),
    excludedIds: [],
    preferProject: [],
  };
  expect(contextApproval.safeParse(baseApproval).success).toBe(true);
  expect(
    contextApproval.safeParse({ ...baseApproval, toolIds: [toolIdA, toolIdB] })
      .success,
  ).toBe(true);
  expect(
    contextApproval.safeParse({
      ...baseApproval,
      runToken: toolIdC,
      toolIds: [toolIdA],
    }).success,
  ).toBe(true);
  for (const badApproval of [
    { ...baseApproval, toolIds: [toolIdA, toolIdA] },
    { ...baseApproval, toolIds: thirtyThreeIds },
    { ...baseApproval, toolIds: ["bad-id"] },
    { ...baseApproval, schema: "{}" },
    { ...baseApproval, command: "rm -rf /" },
    { ...baseApproval, availableTools: [selectedToolA] },
  ]) {
    expect(contextApproval.safeParse(badApproval).success).toBe(false);
  }

  expect(contextApproval.shape.digest).toBe(teamFingerprintSchema);
  expect(teamFingerprintSchema.safeParse("f".repeat(64)).success).toBe(true);
  expect(teamFingerprintSchema.safeParse("invalid").success).toBe(false);
});
it("rejects unknown fields, missing required fields, duplicate keys, replacements, missing lists, cost mismatches, and invalid schemas", async () => {
  const port = createContextPort();
  const validWithToolA = {
    ...view,
    toolTokens: selectedToolA.estimatedTokens,
    availableTools: [selectedToolA, unselectedToolC],
  };

  // Unknown fields and missing required fields on preview or tool entries.
  const requiredFields = [
    "id",
    "serverId",
    "toolName",
    "estimatedTokens",
    "expiresAt",
    "selected",
    "schema",
  ] as const;
  const missingFieldReplies = requiredFields.map((field) => {
    const clone: Record<string, unknown> = { ...selectedToolA };
    delete clone[field];
    return { ...validWithToolA, availableTools: [clone] };
  });

  // Duplicate keys, replacements, missing list, cost mismatches, unselected schema, invalid schema/fields.
  const over8192Ascii = JSON.stringify({ t: "a".repeat(8185) }); // 8 + 8185 = 8193 bytes
  const over8192MultiByte = JSON.stringify({ t: "中".repeat(2729) }); // length 2737 <= 8192, bytes 8195 > 8192
  expect(over8192MultiByte.length).toBeLessThan(8192);
  expect(
    new TextEncoder().encode(over8192MultiByte).byteLength,
  ).toBeGreaterThan(8192);

  const invalidResultRepliesForToolA: unknown[] = [
    // Unknown fields
    { ...validWithToolA, extra: true },
    {
      ...validWithToolA,
      availableTools: [{ ...selectedToolA, extra: "nope" }],
    },
    {
      ...validWithToolA,
      availableTools: [{ ...selectedToolA, command: "sh" }],
    },
    { ...view, availableTools: null },
    ...missingFieldReplies,
    // Duplicate id (different serverId/toolName) and duplicate (serverId, toolName) (different id)
    {
      ...validWithToolA,
      availableTools: [
        selectedToolA,
        { ...unselectedToolC, id: selectedToolA.id },
      ],
    },
    {
      ...validWithToolA,
      availableTools: [
        selectedToolA,
        {
          ...unselectedToolC,
          serverId: selectedToolA.serverId,
          toolName: selectedToolA.toolName,
        },
      ],
    },
    // Cost inconsistency (including when blocked is true)
    { ...validWithToolA, toolTokens: 0 },
    { ...validWithToolA, toolTokens: selectedToolA.estimatedTokens + 1 },
    {
      ...validWithToolA,
      toolTokens:
        selectedToolA.estimatedTokens + unselectedToolC.estimatedTokens,
    },
    {
      ...validWithToolA,
      blocked: true,
      tooLarge: true,
      toolTokens: 0,
    },
    // Unselected schema must be null
    {
      ...validWithToolA,
      availableTools: [selectedToolA, { ...unselectedToolC, schema: "{}" }],
    },
    {
      ...validWithToolA,
      availableTools: [selectedToolA, { ...unselectedToolC, schema: "" }],
    },
    // Selected schema must be non-empty plain-text JSON <= 8192 UTF-8 bytes
    {
      ...validWithToolA,
      availableTools: [{ ...selectedToolA, schema: null }],
    },
    {
      ...validWithToolA,
      availableTools: [{ ...selectedToolA, schema: "" }],
    },
    {
      ...validWithToolA,
      availableTools: [{ ...selectedToolA, schema: "   " }],
    },
    {
      ...validWithToolA,
      availableTools: [{ ...selectedToolA, schema: "not-json" }],
    },
    {
      ...validWithToolA,
      availableTools: [
        { ...selectedToolA, schema: "<script>alert(1)</script>" },
      ],
    },
    {
      ...validWithToolA,
      availableTools: [{ ...selectedToolA, schema: '{"unterminated":' }],
    },
    {
      ...validWithToolA,
      availableTools: [{ ...selectedToolA, schema: over8192Ascii }],
    },
    {
      ...validWithToolA,
      availableTools: [{ ...selectedToolA, schema: over8192MultiByte }],
    },
    // Field constraints: id, serverId, toolName, estimatedTokens, expiresAt
    {
      ...validWithToolA,
      availableTools: [{ ...selectedToolA, id: toolIdA.toUpperCase() }],
    },
    {
      ...validWithToolA,
      availableTools: [{ ...selectedToolA, serverId: "" }],
    },
    {
      ...validWithToolA,
      availableTools: [{ ...selectedToolA, serverId: "   " }],
    },
    {
      ...validWithToolA,
      availableTools: [{ ...selectedToolA, serverId: " mcp-alpha" }],
    },
    {
      ...validWithToolA,
      availableTools: [{ ...selectedToolA, serverId: "mcp-alpha " }],
    },
    {
      ...validWithToolA,
      availableTools: [{ ...selectedToolA, serverId: "mcp\u0000alpha" }],
    },
    {
      ...validWithToolA,
      availableTools: [{ ...selectedToolA, serverId: "mcp\nalpha" }],
    },
    {
      ...validWithToolA,
      availableTools: [{ ...selectedToolA, serverId: "mcp\u007falpha" }],
    },
    {
      ...validWithToolA,
      availableTools: [{ ...selectedToolA, serverId: "mcp\u0085alpha" }],
    },
    {
      ...validWithToolA,
      availableTools: [{ ...selectedToolA, serverId: "s".repeat(513) }],
    },
    {
      ...validWithToolA,
      availableTools: [{ ...selectedToolA, toolName: "" }],
    },
    {
      ...validWithToolA,
      availableTools: [{ ...selectedToolA, toolName: "a".repeat(129) }],
    },
    {
      ...validWithToolA,
      availableTools: [{ ...selectedToolA, toolName: "bad name" }],
    },
    {
      ...validWithToolA,
      availableTools: [{ ...selectedToolA, toolName: "bad/name" }],
    },
    {
      ...validWithToolA,
      availableTools: [{ ...selectedToolA, toolName: "工具" }],
    },
    {
      ...validWithToolA,
      availableTools: [{ ...selectedToolA, estimatedTokens: 0 }],
      toolTokens: 0,
    },
    {
      ...validWithToolA,
      availableTools: [{ ...selectedToolA, estimatedTokens: -1 }],
      toolTokens: 0,
    },
    {
      ...validWithToolA,
      availableTools: [{ ...selectedToolA, estimatedTokens: 1.5 }],
    },
    {
      ...validWithToolA,
      availableTools: [
        { ...selectedToolA, estimatedTokens: Number.MAX_SAFE_INTEGER + 1 },
      ],
    },
    {
      ...validWithToolA,
      availableTools: [{ ...selectedToolA, expiresAt: 0 }],
    },
    {
      ...validWithToolA,
      availableTools: [{ ...selectedToolA, expiresAt: -100 }],
    },
    {
      ...validWithToolA,
      availableTools: [{ ...selectedToolA, expiresAt: 1.5 }],
    },
    {
      ...validWithToolA,
      availableTools: [
        { ...selectedToolA, expiresAt: Number.MAX_SAFE_INTEGER + 1 },
      ],
    },
  ];

  for (const reply of invalidResultRepliesForToolA) {
    invoke.mockResolvedValueOnce(reply);
    await expect(
      port.inspect(scope, { ...request, toolIds: [toolIdA] }),
    ).rejects.toThrow("invalid_result");
  }

  // Missing list / empty list / unselected requested tool / replaced tool / extra selected tool (including blocked)
  const staleRepliesForToolA: unknown[] = [
    view,
    { ...view, toolTokens: 0, availableTools: [] },
    {
      ...view,
      toolTokens: 0,
      availableTools: [{ ...selectedToolA, selected: false, schema: null }],
    },
    {
      ...view,
      toolTokens: selectedToolB.estimatedTokens,
      availableTools: [selectedToolB],
    },
    {
      ...view,
      blocked: true,
      tooLarge: true,
      toolTokens: selectedToolB.estimatedTokens,
      availableTools: [selectedToolB],
    },
    {
      ...view,
      toolTokens: selectedToolA.estimatedTokens + selectedToolB.estimatedTokens,
      availableTools: [selectedToolA, selectedToolB],
    },
  ];

  for (const reply of staleRepliesForToolA) {
    invoke.mockResolvedValueOnce(reply);
    await expect(
      port.inspect(scope, { ...request, toolIds: [toolIdA] }),
    ).rejects.toThrow("stale");
  }

  // No requested toolIds: reject unsolicited selection as stale, and non-zero toolTokens as invalid_result.
  invoke.mockResolvedValueOnce({
    ...view,
    toolTokens: selectedToolA.estimatedTokens,
    availableTools: [selectedToolA],
  });
  await expect(port.inspect(scope, request)).rejects.toThrow("stale");

  for (const reply of [
    { ...view, toolTokens: 5 },
    {
      ...view,
      toolTokens: unselectedToolC.estimatedTokens,
      availableTools: [unselectedToolC],
    },
    { ...view, toolTokens: 1, availableTools: [] },
  ]) {
    invoke.mockResolvedValueOnce(reply);
    await expect(port.inspect(scope, request)).rejects.toThrow(
      "invalid_result",
    );
  }

  // Overflowing estimatedTokens sum across multiple selected tools must be rejected.
  invoke.mockResolvedValueOnce({
    ...view,
    toolTokens: Number.MAX_SAFE_INTEGER,
    availableTools: [
      { ...selectedToolA, estimatedTokens: Number.MAX_SAFE_INTEGER },
      { ...selectedToolB, estimatedTokens: Number.MAX_SAFE_INTEGER },
    ],
  });
  await expect(
    port.inspect(scope, { ...request, toolIds: [toolIdA, toolIdB] }),
  ).rejects.toThrow("invalid_result");
});
it("validates optional toolBudget boundaries with BigInt precision and keeps requests/approvals budget-free", async () => {
  const port = createContextPort();
  const maxSafe = Number.MAX_SAFE_INTEGER;
  const maxBelow80 = 7_205_759_403_792_792;
  const maxAt80 = 7_205_759_403_792_793;
  const withToolBudget = (
    estimatedTokens: number,
    limit: number,
    status: string,
    extra: Record<string, unknown> = {},
  ) => ({
    ...view,
    toolTokens: estimatedTokens,
    availableTools: [{ ...selectedToolA, estimatedTokens }],
    toolBudget: { estimatedTokens, limit, status },
    ...extra,
  });

  // Valid boundary cases across dynamic limits, native 8192 limit, and MAX_SAFE_INTEGER.
  const validCases = [
    withToolBudget(79, 100, "within"),
    withToolBudget(80, 100, "warning"),
    withToolBudget(99, 100, "warning"),
    withToolBudget(100, 100, "requires_confirmation", { blocked: true }),
    withToolBudget(101, 100, "requires_confirmation", {
      blocked: true,
      tooLarge: true,
    }),
    withToolBudget(6553, 8192, "within"),
    withToolBudget(6554, 8192, "warning"),
    withToolBudget(8191, 8192, "warning", { blocked: true, tooLarge: true }),
    withToolBudget(8192, 8192, "requires_confirmation", {
      blocked: true,
      tooLarge: true,
    }),
    withToolBudget(8193, 8192, "requires_confirmation", { blocked: true }),
    withToolBudget(1, 1, "requires_confirmation", { blocked: true }),
    withToolBudget(maxBelow80, maxSafe, "within"),
    withToolBudget(maxAt80, maxSafe, "warning"),
    withToolBudget(maxSafe, maxSafe, "requires_confirmation", {
      blocked: true,
    }),
  ];
  for (const reply of validCases) {
    invoke.mockResolvedValueOnce(reply);
    await expect(
      port.inspect(scope, { ...request, toolIds: [toolIdA] }),
    ).resolves.toEqual(reply);
  }

  // Multi-tool sum matches toolBudget.estimatedTokens.
  const multiToolBudgetView = {
    ...view,
    toolTokens: selectedToolA.estimatedTokens + selectedToolB.estimatedTokens,
    availableTools: [selectedToolA, selectedToolB, unselectedToolC],
    toolBudget: {
      estimatedTokens:
        selectedToolA.estimatedTokens + selectedToolB.estimatedTokens,
      limit: 75,
      status: "warning" as const,
    },
  };
  invoke.mockResolvedValueOnce(multiToolBudgetView);
  await expect(
    port.inspect(scope, { ...request, toolIds: [toolIdA, toolIdB] }),
  ).resolves.toEqual(multiToolBudgetView);

  // Rejects toolBudget when no tool is selected.
  for (const reply of [
    {
      ...view,
      toolBudget: { estimatedTokens: 1, limit: 8192, status: "within" },
    },
    {
      ...view,
      availableTools: [],
      toolBudget: { estimatedTokens: 1, limit: 8192, status: "within" },
    },
    {
      ...view,
      availableTools: [unselectedToolC],
      toolBudget: {
        estimatedTokens: unselectedToolC.estimatedTokens,
        limit: 8192,
        status: "within",
      },
    },
  ]) {
    invoke.mockResolvedValueOnce(reply);
    await expect(port.inspect(scope, request)).rejects.toThrow(
      "invalid_result",
    );
  }

  // Rejects malformed fields, mismatches, boundary status errors, and unblocked >=100%.
  const invalidRepliesForToolA: unknown[] = [
    {
      ...view,
      toolTokens: selectedToolA.estimatedTokens,
      availableTools: [selectedToolA],
      toolBudget: null,
    },
    {
      ...view,
      toolTokens: selectedToolA.estimatedTokens,
      availableTools: [selectedToolA],
      toolBudget: {
        estimatedTokens: selectedToolA.estimatedTokens,
        limit: 8192,
        status: "within",
        extra: true,
      },
    },
    {
      ...view,
      toolTokens: selectedToolA.estimatedTokens,
      availableTools: [selectedToolA],
      toolBudget: {
        estimatedTokens: selectedToolA.estimatedTokens,
        limit: 8192,
        status: "unknown",
      },
    },
    {
      ...view,
      toolTokens: selectedToolA.estimatedTokens,
      availableTools: [selectedToolA],
      toolBudget: {
        estimatedTokens: selectedToolA.estimatedTokens + 1,
        limit: 8192,
        status: "within",
      },
    },
    {
      ...view,
      toolTokens: selectedToolA.estimatedTokens,
      availableTools: [selectedToolA],
      toolBudget: { estimatedTokens: 0, limit: 8192, status: "within" },
    },
    {
      ...view,
      toolTokens: selectedToolA.estimatedTokens,
      availableTools: [selectedToolA],
      toolBudget: {
        estimatedTokens: selectedToolA.estimatedTokens,
        limit: 0,
        status: "requires_confirmation",
      },
      blocked: true,
    },
    {
      ...view,
      toolTokens: selectedToolA.estimatedTokens,
      availableTools: [selectedToolA],
      toolBudget: {
        estimatedTokens: selectedToolA.estimatedTokens,
        limit: -1,
        status: "within",
      },
    },
    {
      ...view,
      toolTokens: selectedToolA.estimatedTokens,
      availableTools: [selectedToolA],
      toolBudget: {
        estimatedTokens: selectedToolA.estimatedTokens,
        limit: 8192.5,
        status: "within",
      },
    },
    {
      ...view,
      toolTokens: selectedToolA.estimatedTokens,
      availableTools: [selectedToolA],
      toolBudget: {
        estimatedTokens: selectedToolA.estimatedTokens,
        limit: maxSafe + 1,
        status: "within",
      },
    },
    withToolBudget(79, 100, "warning"),
    withToolBudget(80, 100, "within"),
    withToolBudget(80, 100, "requires_confirmation", { blocked: true }),
    withToolBudget(100, 100, "warning", { blocked: true }),
    withToolBudget(100, 100, "requires_confirmation", { blocked: false }),
    withToolBudget(6553, 8192, "warning"),
    withToolBudget(6554, 8192, "within"),
    withToolBudget(8191, 8192, "requires_confirmation", { blocked: true }),
    withToolBudget(8192, 8192, "warning", { blocked: true }),
    withToolBudget(8192, 8192, "requires_confirmation", { blocked: false }),
    withToolBudget(8193, 8192, "requires_confirmation", { blocked: false }),
    withToolBudget(maxBelow80, maxSafe, "warning"),
    withToolBudget(maxAt80, maxSafe, "within"),
    withToolBudget(maxSafe, maxSafe, "requires_confirmation", {
      blocked: false,
    }),
  ];
  for (const reply of invalidRepliesForToolA) {
    invoke.mockResolvedValueOnce(reply);
    await expect(
      port.inspect(scope, { ...request, toolIds: [toolIdA] }),
    ).rejects.toThrow("invalid_result");
  }

  // Requests and approvals must never carry toolBudget.
  await expect(
    port.inspect(scope, {
      ...request,
      toolIds: [toolIdA],
      toolBudget: { estimatedTokens: 42, limit: 8192, status: "within" },
    } as typeof request),
  ).rejects.toThrow("unsafe_input");
  expect(
    contextApproval.safeParse({
      digest: "a".repeat(64),
      excludedIds: [],
      preferProject: [],
      toolIds: [toolIdA],
      toolBudget: { estimatedTokens: 42, limit: 8192, status: "within" },
    }).success,
  ).toBe(false);
});
