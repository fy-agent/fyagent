import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  WORKBENCH_METHODS_ERRORS,
  WORKBENCH_METHODS_MAX_BYTES,
  WORKBENCH_METHOD_PACKAGE_FORMAT,
  buildMethodBody,
  containsSuspectedSensitiveContent,
  countUnicodeChars,
  isNonNilLowercaseUuid,
  scanMethodPlaceholders,
  utf8ByteLength,
  type InstructionContent,
  type MethodContent,
  type WorkbenchMethodChange,
  type WorkbenchMethodExportPreview,
  type WorkbenchMethodExportResult,
  type WorkbenchMethodItem,
  type WorkbenchMethodPreview,
  type WorkbenchMethodsPort,
  type WorkbenchMethodsSnapshot,
} from "@/shared/features/workbench-methods";
import { createWorkbenchMethodsPort } from "@/shared/platform/tauri/feature-ports/workbenchMethods";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

const SCOPE_A = "a1111111-1111-4111-8111-11111111111a";
const SCOPE_B = "b2222222-2222-4222-8222-22222222222b";
const METHOD_ID = "c3333333-3333-4333-8333-33333333333c";
const INST_ID = "d4444444-4444-4444-8444-44444444444d";
const RUN_TOKEN = "e5555555-5555-4555-8555-55555555555e";
const EXPORT_TOKEN = "f6666666-6666-4666-8666-66666666666f";
const REF_ID = "12345678-1234-4123-8123-1234567890ab";
const NIL_UUID = "00000000-0000-0000-0000-000000000000";

const methodContent: MethodContent = {
  kind: "method",
  title: "整理 {{日期}} 周报",
  inputs: ["日期"],
  steps: ["收集 {{日期}} 已完成事项", "提炼下周重点"],
  checklist: ["确认数据口径一致"],
  contextRefs: [],
  capabilityLockRefs: [],
};

const instructionContent: InstructionContent = {
  kind: "instruction",
  title: "会议摘要指令",
  inputs: ["日期"],
  template: "请总结 {{日期}} 的会议结论与待办。",
  shortcutTag: "周会",
};

const methodItem: WorkbenchMethodItem = {
  id: METHOD_ID,
  currentRevision: 2,
  revisions: [
    {
      revision: 1,
      parentRevision: null,
      restoredFrom: null,
      createdAtMs: 1_760_000_000_000,
      content: methodContent,
      requiresRebind: false,
      verified: false,
      completedRuns: 1,
    },
    {
      revision: 2,
      parentRevision: 1,
      restoredFrom: null,
      createdAtMs: 1_760_000_005_000,
      content: {
        ...methodContent,
        steps: ["收集 {{日期}} 已完成事项", "补充风险与依赖"],
      },
      requiresRebind: false,
      verified: true,
      completedRuns: 2,
    },
  ],
};

const instructionItem: WorkbenchMethodItem = {
  id: INST_ID,
  currentRevision: 1,
  revisions: [
    {
      revision: 1,
      parentRevision: null,
      restoredFrom: null,
      createdAtMs: 1_760_000_010_000,
      content: instructionContent,
      requiresRebind: false,
      verified: false,
      completedRuns: 0,
    },
  ],
};

const emptySnapshot: WorkbenchMethodsSnapshot = {
  scope: SCOPE_A,
  items: [],
  reuse: {
    eligibleUsers: 0,
    reusedUsers: 0,
    rate: null,
    pauseTemplateExpansion: true,
  },
};

const populatedSnapshot: WorkbenchMethodsSnapshot = {
  scope: SCOPE_A,
  items: [methodItem, instructionItem],
  reuse: {
    eligibleUsers: 1,
    reusedUsers: 1,
    rate: 1,
    pauseTemplateExpansion: false,
  },
};

const validExportPackageJson = JSON.stringify({
  format: WORKBENCH_METHOD_PACKAGE_FORMAT,
  content: {
    kind: "method",
    title: "整理 {{日期}} 周报",
    inputs: ["日期"],
    steps: ["收集 {{日期}} 已完成事项", "提炼下周重点"],
    checklist: ["确认数据口径一致"],
    needsContext: false,
    needsCapabilities: false,
  },
});

describe("workbench-methods domain helpers", () => {
  it("validates non-nil lowercase UUIDs", () => {
    expect(isNonNilLowercaseUuid(SCOPE_A)).toBe(true);
    expect(isNonNilLowercaseUuid(NIL_UUID)).toBe(false);
    expect(isNonNilLowercaseUuid(SCOPE_A.toUpperCase())).toBe(false);
    expect(isNonNilLowercaseUuid("not-a-uuid")).toBe(false);
  });

  it("counts Unicode scalars and UTF-8 bytes accurately", () => {
    expect(countUnicodeChars("中文🙂A")).toBe(4);
    expect(utf8ByteLength("中文")).toBe(6);
    expect(utf8ByteLength("🙂")).toBe(4);
    expect(WORKBENCH_METHODS_MAX_BYTES).toBe(65_536);
  });

  it("builds method body matching Rust template::Content::body format", () => {
    expect(buildMethodBody(methodContent)).toBe(
      "整理 {{日期}} 周报\n1. 收集 {{日期}} 已完成事项\n2. 提炼下周重点\n\n完成检查\n- 确认数据口径一致",
    );
    expect(buildMethodBody(instructionContent)).toBe(
      "请总结 {{日期}} 的会议结论与待办。",
    );
  });

  it("scans Chinese and ASCII placeholders and rejects malformed braces", () => {
    expect(
      scanMethodPlaceholders(
        "整理 {{日期}} 与 {{project_1}}，再次确认 {{日期}}",
      ),
    ).toEqual({ ok: true, value: ["日期", "project_1"] });
    expect(scanMethodPlaceholders("无变量文本")).toEqual({
      ok: true,
      value: [],
    });
    expect(scanMethodPlaceholders("未闭合 {{日期")).toEqual({
      ok: false,
      error: "invalid",
    });
    expect(scanMethodPlaceholders("多余闭合 日期}}")).toEqual({
      ok: false,
      error: "invalid",
    });
    expect(scanMethodPlaceholders("空格变量 {{日 期}}")).toEqual({
      ok: false,
      error: "invalid",
    });
    expect(scanMethodPlaceholders("空变量 {{}}")).toEqual({
      ok: false,
      error: "invalid",
    });
  });

  it("detects synthetic sensitive patterns while allowing ordinary prose", () => {
    expect(
      containsSuspectedSensitiveContent(
        "测试密钥 sk-proj-00000000000000000000",
      ),
    ).toBe(true);
    expect(containsSuspectedSensitiveContent("password=FakeTestSecret99")).toBe(
      true,
    );
    expect(
      containsSuspectedSensitiveContent("整理 {{日期}} 的周报并核对指标"),
    ).toBe(false);
  });
});

describe("createWorkbenchMethodsPort Tauri contract", () => {
  let port: WorkbenchMethodsPort;
  let errorSpy: ReturnType<typeof vi.spyOn>;
  let warnSpy: ReturnType<typeof vi.spyOn>;

  beforeEach(() => {
    invoke.mockReset();
    port = createWorkbenchMethodsPort();
    errorSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    warnSpy = vi.spyOn(console, "warn").mockImplementation(() => {});
  });

  afterEach(() => {
    errorSpy.mockRestore();
    warnSpy.mockRestore();
  });

  describe("read(scope)", () => {
    it("reads snapshot via static read_workbench_methods with only {scope} and returns defensive clones", async () => {
      invoke.mockResolvedValueOnce(populatedSnapshot);

      const snapshot = await port.read(SCOPE_A);

      expect(snapshot).toEqual(populatedSnapshot);
      expect(snapshot).not.toBe(populatedSnapshot);
      expect(snapshot.items[0]).not.toBe(methodItem);
      expect(invoke.mock.calls).toEqual([
        ["read_workbench_methods", { scope: SCOPE_A }],
      ]);
    });

    it("accepts all 3 valid Rust reuse states", async () => {
      const states = [
        {
          eligibleUsers: 0,
          reusedUsers: 0,
          rate: null,
          pauseTemplateExpansion: true,
        },
        {
          eligibleUsers: 1,
          reusedUsers: 0,
          rate: 0,
          pauseTemplateExpansion: true,
        },
        {
          eligibleUsers: 1,
          reusedUsers: 1,
          rate: 1,
          pauseTemplateExpansion: false,
        },
      ] as const;
      for (const reuse of states) {
        invoke.mockResolvedValueOnce({ ...emptySnapshot, reuse });
        await expect(port.read(SCOPE_A)).resolves.toEqual({
          ...emptySnapshot,
          reuse,
        });
      }
    });

    it.each(["", NIL_UUID, SCOPE_A.toUpperCase(), "bad-scope", ` ${SCOPE_A}`])(
      "rejects invalid scope %j before invoking",
      async (badScope) => {
        await expect(port.read(badScope)).rejects.toBe("unsafe_input");
        expect(invoke).not.toHaveBeenCalled();
      },
    );

    it("保留资料过期前已完成的历史次数，并允许从同一本方法库重新绑定", async () => {
      const book = {
        ...emptySnapshot,
        items: [
          {
            ...methodItem,
            revisions: methodItem.revisions.map((rev) => ({
              ...rev,
              requiresRebind: true,
              content: { ...methodContent, contextRefs: [REF_ID] },
            })),
          },
        ],
      };
      invoke.mockResolvedValueOnce(book);
      await expect(port.read(SCOPE_A)).resolves.toEqual(book);
    });

    it.each<[string, unknown]>([
      ["non-object", "bad"],
      ["mismatched scope", { ...emptySnapshot, scope: SCOPE_B }],
      ["extra top-level key", { ...emptySnapshot, extra: 1 }],
      [
        "inconsistent reuse pauseTemplateExpansion",
        {
          ...emptySnapshot,
          reuse: {
            eligibleUsers: 1,
            reusedUsers: 1,
            rate: 1,
            pauseTemplateExpansion: true,
          },
        },
      ],
      [
        "reusedUsers > eligibleUsers",
        {
          ...emptySnapshot,
          reuse: {
            eligibleUsers: 0,
            reusedUsers: 1,
            rate: null,
            pauseTemplateExpansion: true,
          },
        },
      ],
      [
        "verified inconsistent with completedRuns",
        {
          ...emptySnapshot,
          items: [
            {
              ...instructionItem,
              revisions: [
                {
                  ...instructionItem.revisions[0],
                  completedRuns: 1,
                  verified: true,
                },
              ],
            },
          ],
        },
      ],
      [
        "requiresRebind with completedRuns > 0",
        {
          ...emptySnapshot,
          items: [
            {
              ...instructionItem,
              revisions: [
                {
                  ...instructionItem.revisions[0],
                  requiresRebind: true,
                  completedRuns: 1,
                  verified: false,
                },
              ],
            },
          ],
        },
      ],
      [
        "mismatched kind across revisions",
        {
          ...emptySnapshot,
          items: [
            {
              ...methodItem,
              revisions: [
                methodItem.revisions[0],
                {
                  ...methodItem.revisions[1],
                  content: instructionContent,
                },
              ],
            },
          ],
        },
      ],
      [
        "non-monotonic createdAtMs",
        {
          ...emptySnapshot,
          items: [
            {
              ...methodItem,
              revisions: [
                methodItem.revisions[0],
                {
                  ...methodItem.revisions[1],
                  createdAtMs: methodItem.revisions[0]!.createdAtMs - 1,
                },
              ],
            },
          ],
        },
      ],
      [
        "restoredFrom on revision 1",
        {
          ...emptySnapshot,
          items: [
            {
              ...instructionItem,
              revisions: [
                {
                  ...instructionItem.revisions[0],
                  restoredFrom: 1,
                },
              ],
            },
          ],
        },
      ],
    ])("rejects malformed snapshot (%s)", async (_label, badPayload) => {
      invoke.mockResolvedValueOnce(badPayload);
      await expect(port.read(SCOPE_A)).rejects.toBe("invalid_result");
    });

    it("maps unknown backend error to closed storage code without leaking raw error text", async () => {
      invoke.mockRejectedValueOnce(new Error("SQLITE_BUSY /Users/secret/path"));
      await expect(port.read(SCOPE_A)).rejects.toBe("storage");
    });
  });

  describe("update(scope, request)", () => {
    it("sends Change::Save via static update_workbench_methods with {scope, request}", async () => {
      const saveChange: WorkbenchMethodChange = {
        op: "save",
        id: METHOD_ID,
        expectedRevision: 0,
        content: methodContent,
      };
      const savedSnapshot: WorkbenchMethodsSnapshot = {
        scope: SCOPE_A,
        items: [
          {
            id: METHOD_ID,
            currentRevision: 1,
            revisions: [methodItem.revisions[0]!],
          },
        ],
        reuse: emptySnapshot.reuse,
      };
      invoke.mockResolvedValueOnce(savedSnapshot);

      const res = await port.update(SCOPE_A, saveChange);

      expect(res).toEqual(savedSnapshot);
      expect(invoke.mock.calls).toEqual([
        ["update_workbench_methods", { scope: SCOPE_A, request: saveChange }],
      ]);
    });

    it("sends Change::Rollback and verifies restoredFrom on returned snapshot", async () => {
      const rollbackChange: WorkbenchMethodChange = {
        op: "rollback",
        id: METHOD_ID,
        expectedRevision: 2,
        targetRevision: 1,
      };
      const rolledBackSnapshot: WorkbenchMethodsSnapshot = {
        scope: SCOPE_A,
        items: [
          {
            id: METHOD_ID,
            currentRevision: 3,
            revisions: [
              ...methodItem.revisions,
              {
                revision: 3,
                parentRevision: 2,
                restoredFrom: 1,
                createdAtMs: 1_760_000_020_000,
                content: methodContent,
                requiresRebind: false,
                verified: false,
                completedRuns: 0,
              },
            ],
          },
        ],
        reuse: emptySnapshot.reuse,
      };
      invoke.mockResolvedValueOnce(rolledBackSnapshot);

      const res = await port.update(SCOPE_A, rollbackChange);
      expect(res).toEqual(rolledBackSnapshot);
      expect(invoke.mock.calls).toEqual([
        [
          "update_workbench_methods",
          { scope: SCOPE_A, request: rollbackChange },
        ],
      ]);
    });

    it("rejects invalid changes locally before invoking", async () => {
      // Unused declared input
      await expect(
        port.update(SCOPE_A, {
          op: "save",
          id: METHOD_ID,
          expectedRevision: 0,
          content: {
            ...methodContent,
            inputs: ["日期", "未出现变量"],
          },
        }),
      ).rejects.toBe("invalid");

      // Nil UUID in refs
      await expect(
        port.update(SCOPE_A, {
          op: "save",
          id: METHOD_ID,
          expectedRevision: 0,
          content: {
            ...methodContent,
            contextRefs: [NIL_UUID],
          },
        }),
      ).rejects.toBe("unsafe_input");

      // Duplicate UUID in refs
      await expect(
        port.update(SCOPE_A, {
          op: "save",
          id: METHOD_ID,
          expectedRevision: 0,
          content: {
            ...methodContent,
            capabilityLockRefs: [REF_ID, REF_ID],
          },
        }),
      ).rejects.toBe("unsafe_input");

      // Sensitive text in template
      await expect(
        port.update(SCOPE_A, {
          op: "save",
          id: INST_ID,
          expectedRevision: 0,
          content: {
            ...instructionContent,
            template: "使用密钥 sk-proj-00000000000000000000 处理 {{日期}}",
          },
        }),
      ).rejects.toBe("unsafe");

      // Rollback target >= expectedRevision
      await expect(
        port.update(SCOPE_A, {
          op: "rollback",
          id: METHOD_ID,
          expectedRevision: 2,
          targetRevision: 2,
        }),
      ).rejects.toBe("unsafe_input");

      expect(invoke).not.toHaveBeenCalled();
    });

    it("rejects returned snapshot when expected new revision is missing", async () => {
      invoke.mockResolvedValueOnce(emptySnapshot);
      await expect(
        port.update(SCOPE_A, {
          op: "save",
          id: METHOD_ID,
          expectedRevision: 0,
          content: methodContent,
        }),
      ).rejects.toBe("invalid_result");
    });

    it("maps unknown update errors to pending_verification and preserves closed codes", async () => {
      invoke.mockRejectedValueOnce("stale");
      await expect(
        port.update(SCOPE_A, {
          op: "save",
          id: METHOD_ID,
          expectedRevision: 0,
          content: methodContent,
        }),
      ).rejects.toBe("stale");

      invoke.mockRejectedValueOnce(new Error("unexpected disk write crash"));
      await expect(
        port.update(SCOPE_A, {
          op: "save",
          id: METHOD_ID,
          expectedRevision: 0,
          content: methodContent,
        }),
      ).rejects.toBe("pending_verification");
    });

    it("sends bindContext via update_workbench_methods and accepts matching authoritative contextRefs (order-independent)", async () => {
      const memA = "11111111-1111-4111-8111-111111111111";
      const memB = "22222222-2222-4222-8222-222222222222";
      const bindChange: WorkbenchMethodChange = {
        op: "bindContext",
        id: METHOD_ID,
        expectedRevision: 2,
        bindings: [
          { id: memB, version: 3 },
          { id: memA, version: 1 },
        ],
      };

      const boundSnapshot: WorkbenchMethodsSnapshot = {
        scope: SCOPE_A,
        items: [
          {
            id: METHOD_ID,
            currentRevision: 3,
            revisions: [
              ...methodItem.revisions,
              {
                revision: 3,
                parentRevision: 2,
                restoredFrom: null,
                createdAtMs: 1_760_000_025_000,
                content: {
                  ...methodContent,
                  contextRefs: [memA, memB],
                  capabilityLockRefs: [],
                },
                requiresRebind: true,
                verified: false,
                completedRuns: 0,
              },
            ],
          },
        ],
        reuse: emptySnapshot.reuse,
      };
      invoke.mockResolvedValueOnce(boundSnapshot);

      const res = await port.update(SCOPE_A, bindChange);
      expect(res).toEqual(boundSnapshot);
      expect(invoke.mock.calls).toEqual([
        [
          "update_workbench_methods",
          {
            scope: SCOPE_A,
            request: {
              op: "bindContext",
              id: METHOD_ID,
              expectedRevision: 2,
              bindings: [
                { id: memB, version: 3 },
                { id: memA, version: 1 },
              ],
            },
          },
        ],
      ]);
    });

    it("accepts up to 8 unique bindContext bindings and rejects invalid, duplicate, nil, non-integer, or >8 bindings locally", async () => {
      const eightIds = Array.from(
        { length: 8 },
        (_, i) => `10000000-0000-4000-8000-00000000000${String(i + 1)}`,
      );
      const eightBindings = eightIds.map((id, i) => ({ id, version: i + 1 }));
      const boundEight: WorkbenchMethodsSnapshot = {
        scope: SCOPE_A,
        items: [
          {
            id: METHOD_ID,
            currentRevision: 3,
            revisions: [
              ...methodItem.revisions,
              {
                revision: 3,
                parentRevision: 2,
                restoredFrom: null,
                createdAtMs: 1_760_000_030_000,
                content: {
                  ...methodContent,
                  contextRefs: eightIds,
                  capabilityLockRefs: [],
                },
                requiresRebind: false,
                verified: false,
                completedRuns: 0,
              },
            ],
          },
        ],
        reuse: emptySnapshot.reuse,
      };
      invoke.mockResolvedValueOnce(boundEight);
      await expect(
        port.update(SCOPE_A, {
          op: "bindContext",
          id: METHOD_ID,
          expectedRevision: 2,
          bindings: eightBindings,
        }),
      ).resolves.toEqual(boundEight);
      expect(invoke).toHaveBeenCalledTimes(1);
      invoke.mockReset();

      const ninthId = "10000000-0000-4000-8000-000000000009";
      const badRequests: unknown[] = [
        // empty bindings
        {
          op: "bindContext",
          id: METHOD_ID,
          expectedRevision: 1,
          bindings: [],
        },
        // 9 bindings (> 8)
        {
          op: "bindContext",
          id: METHOD_ID,
          expectedRevision: 1,
          bindings: [...eightBindings, { id: ninthId, version: 1 }],
        },
        // duplicate binding id
        {
          op: "bindContext",
          id: METHOD_ID,
          expectedRevision: 1,
          bindings: [
            { id: eightIds[0], version: 1 },
            { id: eightIds[0], version: 2 },
          ],
        },
        // nil UUID binding id
        {
          op: "bindContext",
          id: METHOD_ID,
          expectedRevision: 1,
          bindings: [{ id: NIL_UUID, version: 1 }],
        },
        // uppercase UUID binding id
        {
          op: "bindContext",
          id: METHOD_ID,
          expectedRevision: 1,
          bindings: [{ id: REF_ID.toUpperCase(), version: 1 }],
        },
        // version <= 0, float, NaN, unsafe int, string
        {
          op: "bindContext",
          id: METHOD_ID,
          expectedRevision: 1,
          bindings: [{ id: eightIds[0], version: 0 }],
        },
        {
          op: "bindContext",
          id: METHOD_ID,
          expectedRevision: 1,
          bindings: [{ id: eightIds[0], version: -1 }],
        },
        {
          op: "bindContext",
          id: METHOD_ID,
          expectedRevision: 1,
          bindings: [{ id: eightIds[0], version: 1.5 }],
        },
        {
          op: "bindContext",
          id: METHOD_ID,
          expectedRevision: 1,
          bindings: [{ id: eightIds[0], version: Number.MAX_SAFE_INTEGER + 1 }],
        },
        {
          op: "bindContext",
          id: METHOD_ID,
          expectedRevision: 1,
          bindings: [{ id: eightIds[0], version: "1" }],
        },
        // expectedRevision = 0 (unsaved) or MAX_U32
        {
          op: "bindContext",
          id: METHOD_ID,
          expectedRevision: 0,
          bindings: [{ id: eightIds[0], version: 1 }],
        },
        {
          op: "bindContext",
          id: METHOD_ID,
          expectedRevision: 0xffff_ffff,
          bindings: [{ id: eightIds[0], version: 1 }],
        },
        // extra keys on request or binding item
        {
          op: "bindContext",
          id: METHOD_ID,
          expectedRevision: 1,
          bindings: [{ id: eightIds[0], version: 1 }],
          capabilityLockRefs: [REF_ID],
        },
        {
          op: "bindContext",
          id: METHOD_ID,
          expectedRevision: 1,
          bindings: [{ id: eightIds[0], version: 1, extra: true }],
        },
      ];

      for (const bad of badRequests) {
        await expect(
          port.update(SCOPE_A, bad as WorkbenchMethodChange),
        ).rejects.toBe("unsafe_input");
      }
      expect(invoke).not.toHaveBeenCalled();
    });

    it("rejects bindContext snapshot when scope, revision, restoredFrom, kind, contextRefs, or capabilityLockRefs mismatch", async () => {
      const memA = "11111111-1111-4111-8111-111111111111";
      const memB = "22222222-2222-4222-8222-222222222222";
      const memC = "33333333-3333-4333-8333-333333333333";
      const bindChange: WorkbenchMethodChange = {
        op: "bindContext",
        id: METHOD_ID,
        expectedRevision: 2,
        bindings: [
          { id: memA, version: 1 },
          { id: memB, version: 2 },
        ],
      };

      const makeResult = (
        overrides: Partial<WorkbenchMethodItem["revisions"][number]> & {
          scope?: string;
          contextRefs?: string[];
          capabilityLockRefs?: string[];
        },
      ): WorkbenchMethodsSnapshot => ({
        scope: overrides.scope ?? SCOPE_A,
        items: [
          {
            id: METHOD_ID,
            currentRevision: 3,
            revisions: [
              ...methodItem.revisions,
              {
                revision: 3,
                parentRevision: 2,
                restoredFrom: overrides.restoredFrom ?? null,
                createdAtMs: 1_760_000_025_000,
                content: {
                  ...methodContent,
                  contextRefs: overrides.contextRefs ?? [memA, memB],
                  capabilityLockRefs: overrides.capabilityLockRefs ?? [],
                },
                requiresRebind: overrides.requiresRebind ?? false,
                verified: false,
                completedRuns: 0,
              },
            ],
          },
        ],
        reuse: emptySnapshot.reuse,
      });

      const badResponses: WorkbenchMethodsSnapshot[] = [
        // wrong scope
        makeResult({ scope: SCOPE_B }),
        // missing one selected ref
        makeResult({ contextRefs: [memA] }),
        // extra unselected ref
        makeResult({ contextRefs: [memA, memB, memC] }),
        // swapped ref
        makeResult({ contextRefs: [memA, memC] }),
        // unexpected restoredFrom
        makeResult({ restoredFrom: 1 }),
        // revived capabilityLockRefs not in previous revision
        makeResult({ capabilityLockRefs: [REF_ID] }),
        // unchanged revision (still v2)
        populatedSnapshot,
      ];

      for (const bad of badResponses) {
        invoke.mockResolvedValueOnce(bad);
        await expect(port.update(SCOPE_A, bindChange)).rejects.toBe(
          "invalid_result",
        );
      }

      // Instruction item cannot be accepted as bindContext result
      invoke.mockResolvedValueOnce({
        scope: SCOPE_A,
        items: [
          {
            id: INST_ID,
            currentRevision: 2,
            revisions: [
              ...instructionItem.revisions,
              {
                revision: 2,
                parentRevision: 1,
                restoredFrom: null,
                createdAtMs: 1_760_000_030_000,
                content: instructionContent,
                requiresRebind: false,
                verified: false,
                completedRuns: 0,
              },
            ],
          },
        ],
        reuse: emptySnapshot.reuse,
      });
      await expect(
        port.update(SCOPE_A, {
          op: "bindContext",
          id: INST_ID,
          expectedRevision: 1,
          bindings: [{ id: memA, version: 1 }],
        }),
      ).rejects.toBe("invalid_result");
    });
  });

  describe("preview(scope, request)", () => {
    const formalPreview: WorkbenchMethodPreview = {
      scope: SCOPE_A,
      id: METHOD_ID,
      revision: 1,
      text: "整理 2026-12-13 周报\n1. 收集 2026-12-13 已完成事项",
      sample: false,
      requiresRebind: false,
      runToken: RUN_TOKEN,
    };

    it("calls preview_workbench_method and returns validated formal preview with runToken", async () => {
      invoke.mockResolvedValueOnce(formalPreview);

      const res = await port.preview(SCOPE_A, {
        id: METHOD_ID,
        revision: 1,
        values: { 日期: "2026-12-13" },
        sample: false,
      });

      expect(res).toEqual(formalPreview);
      expect(invoke.mock.calls).toEqual([
        [
          "preview_workbench_method",
          {
            scope: SCOPE_A,
            request: {
              id: METHOD_ID,
              revision: 1,
              values: { 日期: "2026-12-13" },
              sample: false,
            },
          },
        ],
      ]);
    });

    it("enforces runToken === null when sample or requiresRebind is true, and non-null UUID otherwise", async () => {
      // Valid sample preview (null runToken)
      invoke.mockResolvedValueOnce({
        ...formalPreview,
        sample: true,
        runToken: null,
      });
      await expect(
        port.preview(SCOPE_A, {
          id: METHOD_ID,
          revision: 1,
          values: { 日期: "2026-12-13" },
          sample: true,
        }),
      ).resolves.toMatchObject({ sample: true, runToken: null });

      // Invalid: sample preview WITH runToken -> invalid_result
      invoke.mockResolvedValueOnce({
        ...formalPreview,
        sample: true,
        runToken: RUN_TOKEN,
      });
      await expect(
        port.preview(SCOPE_A, {
          id: METHOD_ID,
          revision: 1,
          values: { 日期: "2026-12-13" },
          sample: true,
        }),
      ).rejects.toBe("invalid_result");

      // Invalid: requiresRebind preview WITH runToken -> invalid_result
      invoke.mockResolvedValueOnce({
        ...formalPreview,
        sample: false,
        requiresRebind: true,
        runToken: RUN_TOKEN,
      });
      await expect(
        port.preview(SCOPE_A, {
          id: METHOD_ID,
          revision: 1,
          values: { 日期: "2026-12-13" },
          sample: false,
        }),
      ).rejects.toBe("invalid_result");

      // Invalid: formal ready preview WITHOUT runToken -> invalid_result
      invoke.mockResolvedValueOnce({
        ...formalPreview,
        sample: false,
        requiresRebind: false,
        runToken: null,
      });
      await expect(
        port.preview(SCOPE_A, {
          id: METHOD_ID,
          revision: 1,
          values: { 日期: "2026-12-13" },
          sample: false,
        }),
      ).rejects.toBe("invalid_result");
    });

    it("rejects sensitive variable values locally before invoke", async () => {
      await expect(
        port.preview(SCOPE_A, {
          id: METHOD_ID,
          revision: 1,
          values: { 日期: "sk-proj-00000000000000000000" },
          sample: false,
        }),
      ).rejects.toBe("unsafe");
      expect(invoke).not.toHaveBeenCalled();
    });

    it("rejects mismatched preview scope/id/revision/sample and handles __proto__ key safely", async () => {
      invoke.mockResolvedValueOnce({ ...formalPreview, scope: SCOPE_B });
      await expect(
        port.preview(SCOPE_A, {
          id: METHOD_ID,
          revision: 1,
          values: { 日期: "2026-12-13" },
          sample: false,
        }),
      ).rejects.toBe("invalid_result");

      invoke.mockResolvedValueOnce({ ...formalPreview, revision: 2 });
      await expect(
        port.preview(SCOPE_A, {
          id: METHOD_ID,
          revision: 1,
          values: { 日期: "2026-12-13" },
          sample: false,
        }),
      ).rejects.toBe("invalid_result");

      const protoValues = JSON.parse('{"__proto__":"安全文本"}') as Record<
        string,
        string
      >;
      invoke.mockResolvedValueOnce(formalPreview);
      await port.preview(SCOPE_A, {
        id: METHOD_ID,
        revision: 1,
        values: protoValues,
        sample: false,
      });
      const sentRequest = invoke.mock.calls.at(-1)?.[1] as {
        request: { values: Record<string, string> };
      };
      expect(Object.getPrototypeOf(sentRequest.request.values)).toBe(
        Object.prototype,
      );
      expect(
        Object.prototype.hasOwnProperty.call(
          sentRequest.request.values,
          "__proto__",
        ),
      ).toBe(true);
    });
  });

  describe("previewExport & export", () => {
    const validExportPreview: WorkbenchMethodExportPreview = {
      scope: SCOPE_A,
      id: METHOD_ID,
      revision: 1,
      content: validExportPackageJson,
      token: EXPORT_TOKEN,
    };

    it("validates exact fyagent-method-v1 JSON package for method and instruction in previewExport", async () => {
      invoke.mockResolvedValueOnce(validExportPreview);

      const res = await port.previewExport(SCOPE_A, {
        id: METHOD_ID,
        revision: 1,
      });

      expect(res).toEqual(validExportPreview);
      expect(invoke.mock.calls).toEqual([
        [
          "preview_method_export",
          { scope: SCOPE_A, request: { id: METHOD_ID, revision: 1 } },
        ],
      ]);

      const instructionPackage = JSON.stringify({
        format: WORKBENCH_METHOD_PACKAGE_FORMAT,
        content: instructionContent,
      });
      invoke.mockResolvedValueOnce({
        scope: SCOPE_A,
        id: INST_ID,
        revision: 1,
        content: instructionPackage,
        token: EXPORT_TOKEN,
      });
      await expect(
        port.previewExport(SCOPE_A, { id: INST_ID, revision: 1 }),
      ).resolves.toMatchObject({ content: instructionPackage });
    });

    it("rejects previewExport content if JSON contains local IDs or unknown fields", async () => {
      invoke.mockResolvedValueOnce({
        ...validExportPreview,
        content: JSON.stringify({
          format: WORKBENCH_METHOD_PACKAGE_FORMAT,
          content: {
            kind: "method",
            id: METHOD_ID,
            title: "周报",
            inputs: [],
            steps: ["一步"],
            checklist: ["一检"],
            needsContext: false,
            needsCapabilities: false,
          },
        }),
      });
      await expect(
        port.previewExport(SCOPE_A, { id: METHOD_ID, revision: 1 }),
      ).rejects.toBe("invalid_result");
    });

    it("validates export status enum exported|cancelled strictly", async () => {
      const exported: WorkbenchMethodExportResult = {
        scope: SCOPE_A,
        token: EXPORT_TOKEN,
        status: "exported",
      };
      invoke.mockResolvedValueOnce(exported);
      await expect(
        port.export(SCOPE_A, { token: EXPORT_TOKEN }),
      ).resolves.toEqual(exported);

      invoke.mockResolvedValueOnce({
        scope: SCOPE_A,
        token: EXPORT_TOKEN,
        status: "cancelled",
      });
      await expect(
        port.export(SCOPE_A, { token: EXPORT_TOKEN }),
      ).resolves.toEqual({
        scope: SCOPE_A,
        token: EXPORT_TOKEN,
        status: "cancelled",
      });

      invoke.mockResolvedValueOnce({
        scope: SCOPE_A,
        token: EXPORT_TOKEN,
        status: "unknown_status",
      });
      await expect(port.export(SCOPE_A, { token: EXPORT_TOKEN })).rejects.toBe(
        "invalid_result",
      );
    });
  });

  describe("import(scope)", () => {
    it("calls import_workbench_method with only {scope} and handles null cancel or snapshot", async () => {
      invoke.mockResolvedValueOnce(null);
      await expect(port.import(SCOPE_A)).resolves.toBeNull();
      expect(invoke.mock.calls).toEqual([
        ["import_workbench_method", { scope: SCOPE_A }],
      ]);

      invoke.mockResolvedValueOnce(populatedSnapshot);
      await expect(port.import(SCOPE_A)).resolves.toEqual(populatedSnapshot);
    });

    it("exposes closed error union", () => {
      expect(WORKBENCH_METHODS_ERRORS).toContain("pending_verification");
      expect(WORKBENCH_METHODS_ERRORS).toContain("stale");
      expect(WORKBENCH_METHODS_ERRORS).toContain("unsafe");
    });
  });

  describe("draftFromResult(scope, requestId)", () => {
    const REQUEST_ID = "a2222222-2222-4222-8222-22222222222f";
    const OTHER_REQUEST_ID = "b3333333-3333-4333-8333-33333333333e";

    const draftedContent: MethodContent = {
      kind: "method",
      title: "整理 {{日期}} 项目周报",
      inputs: ["日期"],
      steps: ["汇总 {{日期}} 关键进展", "列出阻塞项与下一步"],
      checklist: ["确认数据来源与口径", "检查无敏感信息"],
      contextRefs: [],
      capabilityLockRefs: [],
    };

    const validDraftResponse = {
      scope: SCOPE_A,
      requestId: REQUEST_ID,
      content: draftedContent,
    };

    it("provides draftFromResult on real Tauri port and keeps old mocks without it compatible", () => {
      expect(typeof port.draftFromResult).toBe("function");

      const legacyMock: WorkbenchMethodsPort = {
        read: async () => emptySnapshot,
        update: async () => emptySnapshot,
        preview: async () => ({
          scope: SCOPE_A,
          id: METHOD_ID,
          revision: 1,
          text: "ok",
          sample: true,
          requiresRebind: false,
          runToken: null,
        }),
        previewExport: async () => ({
          scope: SCOPE_A,
          id: METHOD_ID,
          revision: 1,
          content: validExportPackageJson,
          token: EXPORT_TOKEN,
        }),
        export: async () => ({
          scope: SCOPE_A,
          token: EXPORT_TOKEN,
          status: "cancelled",
        }),
        import: async () => null,
      };
      expect(legacyMock.draftFromResult).toBeUndefined();
    });

    it("calls preview_workbench_method with only {scope, request:{op:'draftFromResult', requestId}} and returns defensive clone", async () => {
      invoke.mockResolvedValueOnce(validDraftResponse);

      const content = await port.draftFromResult!(SCOPE_A, REQUEST_ID);

      expect(content).toEqual(draftedContent);
      expect(content).not.toBe(draftedContent);
      expect(content.steps).not.toBe(draftedContent.steps);
      expect(content.checklist).not.toBe(draftedContent.checklist);
      expect(content.contextRefs).toEqual([]);
      expect(content.capabilityLockRefs).toEqual([]);
      expect(invoke.mock.calls).toEqual([
        [
          "preview_workbench_method",
          {
            scope: SCOPE_A,
            request: {
              op: "draftFromResult",
              requestId: REQUEST_ID,
            },
          },
        ],
      ]);
    });

    it.each([
      ["empty scope", "", REQUEST_ID],
      ["nil scope", NIL_UUID, REQUEST_ID],
      ["uppercase scope", SCOPE_A.toUpperCase(), REQUEST_ID],
      ["padded scope", ` ${SCOPE_A}`, REQUEST_ID],
      ["bad scope", "not-a-uuid", REQUEST_ID],
      ["empty requestId", SCOPE_A, ""],
      ["nil requestId", SCOPE_A, NIL_UUID],
      ["uppercase requestId", SCOPE_A, REQUEST_ID.toUpperCase()],
      ["padded requestId", SCOPE_A, `${REQUEST_ID} `],
      ["bad requestId", SCOPE_A, "req-123"],
    ])(
      "rejects invalid arguments (%s) locally before invoking",
      async (_label, badScope, badRequestId) => {
        await expect(
          port.draftFromResult!(badScope, badRequestId),
        ).rejects.toBe("unsafe_input");
        expect(invoke).not.toHaveBeenCalled();
      },
    );

    it.each<[string, unknown]>([
      ["null payload", null],
      ["array payload", []],
      ["primitive payload", "bad"],
      ["missing requestId", { scope: SCOPE_A, content: draftedContent }],
      ["missing content", { scope: SCOPE_A, requestId: REQUEST_ID }],
      [
        "extra top-level raw text",
        { ...validDraftResponse, text: "原始正文不可附带" },
      ],
      [
        "extra top-level outputText",
        { ...validDraftResponse, outputText: "原始输出不可附带" },
      ],
      [
        "extra top-level runToken",
        { ...validDraftResponse, runToken: RUN_TOKEN },
      ],
      [
        "extra top-level permissions",
        { ...validDraftResponse, permissions: ["fs:read"] },
      ],
      ["mismatched scope", { ...validDraftResponse, scope: SCOPE_B }],
      [
        "mismatched requestId",
        { ...validDraftResponse, requestId: OTHER_REQUEST_ID },
      ],
      [
        "instruction kind instead of method",
        { ...validDraftResponse, content: instructionContent },
      ],
      [
        "extra field on content",
        {
          ...validDraftResponse,
          content: { ...draftedContent, runToken: RUN_TOKEN },
        },
      ],
      [
        "non-empty contextRefs",
        {
          ...validDraftResponse,
          content: { ...draftedContent, contextRefs: [REF_ID] },
        },
      ],
      [
        "non-empty capabilityLockRefs",
        {
          ...validDraftResponse,
          content: { ...draftedContent, capabilityLockRefs: [REF_ID] },
        },
      ],
      [
        "empty steps",
        {
          ...validDraftResponse,
          content: { ...draftedContent, steps: [] },
        },
      ],
      [
        "empty checklist",
        {
          ...validDraftResponse,
          content: { ...draftedContent, checklist: [] },
        },
      ],
      [
        "undeclared placeholder in step",
        {
          ...validDraftResponse,
          content: {
            ...draftedContent,
            steps: ["整理 {{日期}} 与 {{未声明变量}}"],
          },
        },
      ],
      [
        "unused declared input",
        {
          ...validDraftResponse,
          content: {
            ...draftedContent,
            inputs: ["日期", "多余变量"],
          },
        },
      ],
      [
        "BOM character in title",
        {
          ...validDraftResponse,
          content: {
            ...draftedContent,
            title: "\uFEFF整理 {{日期}} 周报",
          },
        },
      ],
    ])(
      "rejects malformed or over-privileged response (%s)",
      async (_label, badPayload) => {
        invoke.mockResolvedValueOnce(badPayload);
        await expect(port.draftFromResult!(SCOPE_A, REQUEST_ID)).rejects.toBe(
          "invalid_result",
        );
      },
    );

    it.each<[string, MethodContent]>([
      [
        "secret token in title",
        {
          ...draftedContent,
          title: "密钥 sk-proj-00000000000000000000 {{日期}}",
        },
      ],
      [
        "password in step",
        {
          ...draftedContent,
          steps: ["使用 password=FakeTestSecret99 汇总 {{日期}} 进展"],
        },
      ],
      [
        "private key in checklist",
        {
          ...draftedContent,
          checklist: ["-----BEGIN RSA PRIVATE KEY-----"],
        },
      ],
    ])(
      "rejects sensitive content in returned draft (%s)",
      async (_label, unsafeContent) => {
        invoke.mockResolvedValueOnce({
          scope: SCOPE_A,
          requestId: REQUEST_ID,
          content: unsafeContent,
        });
        await expect(port.draftFromResult!(SCOPE_A, REQUEST_ID)).rejects.toBe(
          "unsafe",
        );
      },
    );

    it("preserves closed backend errors and maps unknown errors to unavailable without leaking raw text", async () => {
      invoke.mockRejectedValueOnce("not_found");
      await expect(port.draftFromResult!(SCOPE_A, REQUEST_ID)).rejects.toBe(
        "not_found",
      );

      invoke.mockRejectedValueOnce("unsafe");
      await expect(port.draftFromResult!(SCOPE_A, REQUEST_ID)).rejects.toBe(
        "unsafe",
      );

      invoke.mockRejectedValueOnce(
        new Error("RUST_PANIC /Users/private/secret.db raw task body"),
      );
      await expect(port.draftFromResult!(SCOPE_A, REQUEST_ID)).rejects.toBe(
        "unavailable",
      );
    });
  });
});
