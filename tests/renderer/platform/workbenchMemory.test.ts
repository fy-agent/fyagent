import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  WORKBENCH_MEMORY_ERRORS,
  countUnicodeChars,
  containsSuspectedSensitiveContent,
  isStrictNonEmptyAgentSubset,
  type Capture,
  type Item,
  type MemoryChange,
  type WorkbenchMemoryPort,
  type WorkbenchMemorySnapshot,
  type WorkbenchMemoryUpdateRequest,
} from "@/shared/features/workbench-memory";
import { createWorkbenchMemoryPort } from "@/shared/platform/tauri/feature-ports/workbenchMemory";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

const SCOPE_A = "a1111111-1111-4111-8111-11111111111a";
const SCOPE_B = "b2222222-2222-4222-8222-22222222222b";
const REV_1 = "c3333333-3333-4333-8333-33333333333c";
const REV_2 = "c3333333-3333-4333-8333-33333333333d";
const CAPTURE_ID = "d4444444-4444-4444-8444-44444444444d";
const ITEM_ID = "e5555555-5555-4555-8555-55555555555e";

const validCapture: Capture = {
  id: CAPTURE_ID,
  version: 1,
  text: "本项目的结论先给摘要再给细节。",
  origin: "manual",
  locator: "manual",
  capturedAtMs: 1_760_000_000_000,
  confidence: "unknown",
  reviewDue: false,
};

const validItem: Item = {
  id: ITEM_ID,
  version: 2,
  text: "默认使用简洁中文输出，避免多余寒暄。",
  origin: "manual",
  locator: "manual",
  capturedAtMs: 1_760_000_001_000,
  confidence: "user_confirmed",
  scope: "project",
  allowedAgents: ["codex", "claude-code"],
  expiresAtMs: 1_765_000_000_000,
  ruleKey: "回复风格",
  paused: false,
  expired: false,
};

const emptySnapshot: WorkbenchMemorySnapshot = {
  scope: SCOPE_A,
  revision: null,
  captures: [],
  items: [],
  cleanupPending: 0,
};

const populatedSnapshot: WorkbenchMemorySnapshot = {
  scope: SCOPE_A,
  revision: REV_1,
  captures: [validCapture],
  items: [validItem],
  cleanupPending: 1,
};

describe("workbenchMemory domain helpers", () => {
  it("counts Unicode code points rather than UTF-16 code units", () => {
    expect(countUnicodeChars("中文🙂A")).toBe(4);
    expect(countUnicodeChars("🙂".repeat(4000))).toBe(4000);
    expect(countUnicodeChars("🙂".repeat(4001))).toBe(4001);
  });

  it.each([
    "请保存我的密钥 sk-proj-1234567890abcdef1234567890",
    "token: ghp_1234567890abcdefghij1234567890",
    "Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0In0.sig12345678",
    "-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEA",
    "password=MySuperSecret99",
    "密码：SecretPass2026",
    "postgres://admin:supersecret@db.internal:5432/app",
    "AKIAIOSFODNN7EXAMPLE",
  ])("flags suspected sensitive content: %s", (text) => {
    expect(containsSuspectedSensitiveContent(text)).toBe(true);
  });

  it.each([
    "本项目的结论先给摘要，再列下一步。",
    "代码评审时提醒不要在日志里打印 API Key 或密码。",
    "优先使用 Codex，其他软件先预留接力范围。",
    "规则键支持中文，如「代码风格」「文档语气」。",
  ])("allows ordinary non-sensitive memory text: %s", (text) => {
    expect(containsSuspectedSensitiveContent(text)).toBe(false);
  });

  it("checks strict non-empty agent subset", () => {
    expect(
      isStrictNonEmptyAgentSubset(["codex", "claude-code"], ["codex"]),
    ).toBe(true);
    expect(
      isStrictNonEmptyAgentSubset(
        ["codex", "claude-code"],
        ["codex", "claude-code"],
      ),
    ).toBe(false);
    expect(isStrictNonEmptyAgentSubset(["codex", "claude-code"], [])).toBe(
      false,
    );
    expect(
      isStrictNonEmptyAgentSubset(["codex", "claude-code"], ["opencode"]),
    ).toBe(false);
    expect(isStrictNonEmptyAgentSubset(["codex"], ["codex"])).toBe(false);
  });
});

describe("createWorkbenchMemoryPort Tauri contract", () => {
  let port: WorkbenchMemoryPort;
  let errorSpy: ReturnType<typeof vi.spyOn>;
  let warnSpy: ReturnType<typeof vi.spyOn>;
  let logSpy: ReturnType<typeof vi.spyOn>;

  beforeEach(() => {
    invoke.mockReset();
    port = createWorkbenchMemoryPort();
    errorSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    warnSpy = vi.spyOn(console, "warn").mockImplementation(() => {});
    logSpy = vi.spyOn(console, "log").mockImplementation(() => {});
  });

  afterEach(() => {
    errorSpy.mockRestore();
    warnSpy.mockRestore();
    logSpy.mockRestore();
  });

  it("rejects missing, malformed or untrusted proposal fields before adoption", async () => {
    const change = {
      kind: "adoptProposal",
      id: CAPTURE_ID,
      version: 1,
      proposal: "lead",
      proposalSource: "source-A",
    } as const;
    for (const source of [
      "",
      "a b",
      "a\n",
      "a\u007f",
      "x".repeat(257),
      undefined,
    ]) {
      const request = {
        expectedRevision: REV_1,
        change: { ...change, proposalSource: source },
      };
      await expect(
        port.update(SCOPE_A, request as WorkbenchMemoryUpdateRequest),
      ).rejects.toBe("unsafe_input");
    }
    expect(invoke).not.toHaveBeenCalled();
    for (const extra of [
      { proposal: "lead" },
      { proposalSource: "source-A" },
      { proposal: "other", proposalSource: "source-A" },
      { proposal: "lead", proposalSource: "source-A", origin: "repository" },
      { origin: "conversation", locator: "Codex 本人发言" },
      { origin: "conversation", locator: "Codex 本人发言", proposal: "lead" },
      {
        origin: "conversation",
        locator: "其他发言",
        proposal: "lead",
        proposalSource: "source-A",
      },
    ]) {
      invoke.mockResolvedValueOnce({
        ...populatedSnapshot,
        captures: [{ ...validCapture, ...extra }],
      });
      await expect(port.read(SCOPE_A)).rejects.toBe("invalid_result");
    }
    const item = {
      ...validItem,
      id: CAPTURE_ID,
      proposal: "lead",
      text: "开头先给出是否建议合作的判断。",
      expiresAtMs: null,
      ruleKey: null,
      allowedAgents: ["codex"],
    };
    const after = { ...emptySnapshot, revision: REV_2, items: [item] };
    invoke.mockResolvedValueOnce({
      ...after,
      items: [
        { ...validItem, origin: "conversation", locator: "Codex 本人发言" },
      ],
    });
    await expect(port.read(SCOPE_A)).rejects.toBe("invalid_result");
    const request = { expectedRevision: REV_1, change };
    for (const extra of [
      { id: ITEM_ID },
      { version: 1 },
      { paused: true },
      { text: "改写" },
      { scope: "personal" },
      { allowedAgents: ["codex", "claude-code"] },
      { proposalSource: "source-A" },
      { origin: "conversation", locator: "其他发言" },
      { origin: "conversation", locator: "Codex 本人发言", scope: "personal" },
    ]) {
      invoke.mockResolvedValueOnce({
        ...after,
        items: [{ ...item, ...extra }],
      });
      await expect(port.update(SCOPE_A, request)).rejects.toBe(
        "invalid_result",
      );
    }
    invoke.mockResolvedValueOnce(after);
    await expect(port.update(SCOPE_A, request)).resolves.toEqual(after);
  });

  describe("read(scope)", () => {
    it("reads an empty store with revision null via static read_workbench_memory invoke", async () => {
      invoke.mockResolvedValueOnce(emptySnapshot);

      const snapshot = await port.read(SCOPE_A);

      expect(snapshot).toEqual(emptySnapshot);
      expect(snapshot).not.toBe(emptySnapshot);
      expect(invoke.mock.calls).toEqual([
        ["read_workbench_memory", { scope: SCOPE_A }],
      ]);
    });

    it("reads populated manual and repository captures/items and returns defensive clones", async () => {
      const repoCapture: Capture = {
        ...validCapture,
        id: "d4444444-4444-4444-8444-44444444444e",
        origin: "repository",
        locator: "AGENTS.md",
      };
      const repoItem: Item = {
        ...validItem,
        id: "e5555555-5555-4555-8555-55555555555f",
        origin: "repository",
        locator: "CLAUDE.md",
      };
      const mixedSnapshot: WorkbenchMemorySnapshot = {
        ...populatedSnapshot,
        captures: [validCapture, repoCapture],
        items: [validItem, repoItem],
      };
      invoke.mockResolvedValueOnce(mixedSnapshot);

      const snapshot = await port.read(SCOPE_A);

      expect(snapshot).toEqual(mixedSnapshot);
      expect(snapshot.captures[0]).not.toBe(validCapture);
      expect(snapshot.captures[1]).not.toBe(repoCapture);
      expect(snapshot.items[0]).not.toBe(validItem);
      expect(snapshot.items[1]).not.toBe(repoItem);
      expect(snapshot.items[0]?.allowedAgents).not.toBe(
        validItem.allowedAgents,
      );
    });

    it.each([
      "",
      "   ",
      "not-a-uuid",
      SCOPE_A.toUpperCase(),
      ` ${SCOPE_A} `,
      "11111111-1111-4111-8111-11111111111A",
    ])(
      "rejects invalid scope %j before calling invoke",
      async (invalidScope) => {
        await expect(port.read(invalidScope)).rejects.toBe("unsafe_input");
        expect(invoke).not.toHaveBeenCalled();
      },
    );

    it.each<[string, unknown]>([
      ["non-object", "bad"],
      ["mismatched scope", { ...emptySnapshot, scope: SCOPE_B }],
      [
        "uppercase scope in response",
        { ...emptySnapshot, scope: SCOPE_A.toUpperCase() },
      ],
      [
        "null revision with captures",
        { ...emptySnapshot, captures: [validCapture] },
      ],
      ["null revision with items", { ...emptySnapshot, items: [validItem] }],
      [
        "null revision with cleanupPending > 0",
        { ...emptySnapshot, cleanupPending: 1 },
      ],
      [
        "uppercase revision",
        { ...populatedSnapshot, revision: REV_1.toUpperCase() },
      ],
      ["extra snapshot key", { ...emptySnapshot, extra: true }],
      ["negative cleanupPending", { ...populatedSnapshot, cleanupPending: -1 }],
      [
        "capture with wrong confidence",
        {
          ...populatedSnapshot,
          captures: [{ ...validCapture, confidence: "user_confirmed" }],
        },
      ],
      [
        "capture with wrong origin",
        {
          ...populatedSnapshot,
          captures: [{ ...validCapture, origin: "auto" }],
        },
      ],
      [
        "capture with uppercase repository origin",
        {
          ...populatedSnapshot,
          captures: [{ ...validCapture, origin: "REPOSITORY" }],
        },
      ],
      [
        "capture with empty locator",
        {
          ...populatedSnapshot,
          captures: [{ ...validCapture, locator: "" }],
        },
      ],
      [
        "capture with untrimmed locator",
        {
          ...populatedSnapshot,
          captures: [
            { ...validCapture, origin: "repository", locator: " AGENTS.md " },
          ],
        },
      ],
      [
        "capture with newline in locator",
        {
          ...populatedSnapshot,
          captures: [
            {
              ...validCapture,
              origin: "repository",
              locator: "AGENTS.md\nnext",
            },
          ],
        },
      ],
      [
        "item with wrong origin",
        {
          ...populatedSnapshot,
          items: [{ ...validItem, origin: "import" }],
        },
      ],
      [
        "item with empty locator",
        {
          ...populatedSnapshot,
          items: [{ ...validItem, origin: "repository", locator: "   " }],
        },
      ],
      [
        "capture with version 0",
        {
          ...populatedSnapshot,
          captures: [{ ...validCapture, version: 0 }],
        },
      ],
      [
        "capture with uppercase id",
        {
          ...populatedSnapshot,
          captures: [{ ...validCapture, id: CAPTURE_ID.toUpperCase() }],
        },
      ],
      [
        "capture with negative capturedAtMs",
        {
          ...populatedSnapshot,
          captures: [{ ...validCapture, capturedAtMs: -1 }],
        },
      ],
      [
        "item with unknown confidence",
        {
          ...populatedSnapshot,
          items: [{ ...validItem, confidence: "unknown" }],
        },
      ],
      [
        "item with empty allowedAgents",
        {
          ...populatedSnapshot,
          items: [{ ...validItem, allowedAgents: [] }],
        },
      ],
      [
        "item with duplicate allowedAgents",
        {
          ...populatedSnapshot,
          items: [{ ...validItem, allowedAgents: ["codex", "codex"] }],
        },
      ],
      [
        "item with unknown agent id",
        {
          ...populatedSnapshot,
          items: [{ ...validItem, allowedAgents: ["cursor"] }],
        },
      ],
      [
        "item expired without expiresAtMs",
        {
          ...populatedSnapshot,
          items: [{ ...validItem, expiresAtMs: null, expired: true }],
        },
      ],
      [
        "item with oversized ruleKey",
        {
          ...populatedSnapshot,
          items: [{ ...validItem, ruleKey: "规".repeat(81) }],
        },
      ],
      [
        "item with oversized text",
        {
          ...populatedSnapshot,
          items: [{ ...validItem, text: "字".repeat(4001) }],
        },
      ],
      [
        "duplicate capture ids",
        {
          ...populatedSnapshot,
          captures: [validCapture, { ...validCapture }],
        },
      ],
      [
        "duplicate item ids",
        {
          ...populatedSnapshot,
          items: [validItem, { ...validItem }],
        },
      ],
    ])("rejects untrusted readback wire payload: %s", async (_label, wire) => {
      invoke.mockResolvedValueOnce(wire);

      await expect(port.read(SCOPE_A)).rejects.toBe("invalid_result");
      expect(errorSpy).not.toHaveBeenCalled();
      expect(warnSpy).not.toHaveBeenCalled();
      expect(logSpy).not.toHaveBeenCalled();
    });

    it("maps raw native read error to safe code without logging or leaking message", async () => {
      invoke.mockRejectedValueOnce(
        new Error("SQLITE_CANTOPEN /Users/alice/private/db.sqlite"),
      );

      await expect(port.read(SCOPE_A)).rejects.toBe("storage");
      expect(errorSpy).not.toHaveBeenCalled();
      expect(warnSpy).not.toHaveBeenCalled();
      expect(logSpy).not.toHaveBeenCalled();
    });

    it.each(WORKBENCH_MEMORY_ERRORS)(
      "preserves allowlisted native error code %s",
      async (code) => {
        invoke.mockRejectedValueOnce(code);
        await expect(port.read(SCOPE_A)).rejects.toBe(code);
      },
    );
  });

  describe("update(scope, request)", () => {
    it("sends capture with null expectedRevision and allows 4000 Unicode emoji chars", async () => {
      const emojiText = "🙂".repeat(4000);
      const returned: WorkbenchMemorySnapshot = {
        scope: SCOPE_A,
        revision: REV_1,
        captures: [{ ...validCapture, text: emojiText }],
        items: [],
        cleanupPending: 0,
      };
      invoke.mockResolvedValueOnce(returned);

      const request: WorkbenchMemoryUpdateRequest = {
        expectedRevision: null,
        change: { kind: "capture", text: emojiText },
      };
      const result = await port.update(SCOPE_A, request);

      expect(result).toEqual(returned);
      expect(invoke.mock.calls).toEqual([
        ["update_workbench_memory", { scope: SCOPE_A, request }],
      ]);
    });

    it("supports dismiss, confirm (trimming Chinese ruleKey), pause, withdraw, narrow, retryCleanup", async () => {
      const afterUpdate: WorkbenchMemorySnapshot = {
        ...populatedSnapshot,
        revision: REV_2,
      };
      const cases: Array<{
        input: WorkbenchMemoryUpdateRequest;
        wireRequest: WorkbenchMemoryUpdateRequest;
      }> = [
        {
          input: {
            expectedRevision: REV_1,
            change: { kind: "dismiss", id: CAPTURE_ID, version: 1 },
          },
          wireRequest: {
            expectedRevision: REV_1,
            change: { kind: "dismiss", id: CAPTURE_ID, version: 1 },
          },
        },
        {
          input: {
            expectedRevision: REV_1,
            change: {
              kind: "confirm",
              id: CAPTURE_ID,
              version: 1,
              text: "优先给出简洁中文结论。",
              scope: "project",
              allowedAgents: ["codex", "claude-code"],
              expiresAtMs: null,
              ruleKey: "  中文偏好键  ",
            },
          },
          wireRequest: {
            expectedRevision: REV_1,
            change: {
              kind: "confirm",
              id: CAPTURE_ID,
              version: 1,
              text: "优先给出简洁中文结论。",
              scope: "project",
              allowedAgents: ["codex", "claude-code"],
              expiresAtMs: null,
              ruleKey: "中文偏好键",
            },
          },
        },
        {
          input: {
            expectedRevision: REV_1,
            change: {
              kind: "confirm",
              id: CAPTURE_ID,
              version: 1,
              text: "允许空规则键归一化。",
              scope: "personal",
              allowedAgents: ["codex"],
              expiresAtMs: 1_770_000_000_000,
              ruleKey: "   ",
            },
          },
          wireRequest: {
            expectedRevision: REV_1,
            change: {
              kind: "confirm",
              id: CAPTURE_ID,
              version: 1,
              text: "允许空规则键归一化。",
              scope: "personal",
              allowedAgents: ["codex"],
              expiresAtMs: 1_770_000_000_000,
              ruleKey: null,
            },
          },
        },
        {
          input: {
            expectedRevision: REV_1,
            change: { kind: "pause", id: ITEM_ID, version: 2, paused: true },
          },
          wireRequest: {
            expectedRevision: REV_1,
            change: { kind: "pause", id: ITEM_ID, version: 2, paused: true },
          },
        },
        {
          input: {
            expectedRevision: REV_1,
            change: { kind: "withdraw", id: ITEM_ID, version: 2 },
          },
          wireRequest: {
            expectedRevision: REV_1,
            change: { kind: "withdraw", id: ITEM_ID, version: 2 },
          },
        },
        {
          input: {
            expectedRevision: REV_1,
            change: {
              kind: "narrow",
              id: ITEM_ID,
              version: 2,
              allowedAgents: ["codex"],
            },
          },
          wireRequest: {
            expectedRevision: REV_1,
            change: {
              kind: "narrow",
              id: ITEM_ID,
              version: 2,
              allowedAgents: ["codex"],
            },
          },
        },
        {
          input: {
            expectedRevision: REV_1,
            change: { kind: "retryCleanup" },
          },
          wireRequest: {
            expectedRevision: REV_1,
            change: { kind: "retryCleanup" },
          },
        },
      ];

      for (const { input, wireRequest } of cases) {
        invoke.mockResolvedValueOnce(afterUpdate);
        const result = await port.update(SCOPE_A, input);
        expect(result).toEqual(afterUpdate);
        expect(invoke).toHaveBeenLastCalledWith("update_workbench_memory", {
          scope: SCOPE_A,
          request: wireRequest,
        });
      }
    });

    it.each<[string, string, WorkbenchMemoryUpdateRequest, string]>([
      [
        "uppercase scope",
        SCOPE_A.toUpperCase(),
        {
          expectedRevision: null,
          change: { kind: "capture", text: "正常文本" },
        },
        "unsafe_input",
      ],
      [
        "invalid expectedRevision",
        SCOPE_A,
        {
          expectedRevision: "not-a-uuid",
          change: { kind: "capture", text: "正常文本" },
        },
        "unsafe_input",
      ],
      [
        "empty capture text",
        SCOPE_A,
        { expectedRevision: null, change: { kind: "capture", text: "   " } },
        "unsafe_input",
      ],
      [
        "4001 Unicode chars in capture",
        SCOPE_A,
        {
          expectedRevision: null,
          change: { kind: "capture", text: "🙂".repeat(4001) },
        },
        "too_long",
      ],
      [
        "sensitive token in capture",
        SCOPE_A,
        {
          expectedRevision: null,
          change: {
            kind: "capture",
            text: "记住我的 key: sk-proj-1234567890abcdef123456",
          },
        },
        "sensitive_content",
      ],
      [
        "sensitive Chinese password in confirm",
        SCOPE_A,
        {
          expectedRevision: REV_1,
          change: {
            kind: "confirm",
            id: CAPTURE_ID,
            version: 1,
            text: "内网密码：Pass123456",
            scope: "project",
            allowedAgents: ["codex"],
            expiresAtMs: null,
            ruleKey: null,
          },
        },
        "sensitive_content",
      ],
      [
        "ruleKey > 80 Unicode chars after trim",
        SCOPE_A,
        {
          expectedRevision: REV_1,
          change: {
            kind: "confirm",
            id: CAPTURE_ID,
            version: 1,
            text: "简洁回复",
            scope: "project",
            allowedAgents: ["codex"],
            expiresAtMs: null,
            ruleKey: `  ${"键".repeat(81)}  `,
          },
        },
        "too_long",
      ],
      [
        "empty allowedAgents in confirm",
        SCOPE_A,
        {
          expectedRevision: REV_1,
          change: {
            kind: "confirm",
            id: CAPTURE_ID,
            version: 1,
            text: "简洁回复",
            scope: "project",
            allowedAgents: [],
            expiresAtMs: null,
            ruleKey: null,
          },
        },
        "unsafe_input",
      ],
      [
        "duplicate allowedAgents in narrow",
        SCOPE_A,
        {
          expectedRevision: REV_1,
          change: {
            kind: "narrow",
            id: ITEM_ID,
            version: 1,
            allowedAgents: ["codex", "codex"],
          },
        },
        "unsafe_input",
      ],
      [
        "zero version in dismiss",
        SCOPE_A,
        {
          expectedRevision: REV_1,
          change: { kind: "dismiss", id: CAPTURE_ID, version: 0 },
        },
        "unsafe_input",
      ],
      [
        "uppercase id in withdraw",
        SCOPE_A,
        {
          expectedRevision: REV_1,
          change: { kind: "withdraw", id: ITEM_ID.toUpperCase(), version: 1 },
        },
        "unsafe_input",
      ],
      [
        "negative expiresAtMs in confirm",
        SCOPE_A,
        {
          expectedRevision: REV_1,
          change: {
            kind: "confirm",
            id: CAPTURE_ID,
            version: 1,
            text: "简洁回复",
            scope: "project",
            allowedAgents: ["codex"],
            expiresAtMs: -10,
            ruleKey: null,
          },
        },
        "unsafe_input",
      ],
      [
        "unknown change kind",
        SCOPE_A,
        {
          expectedRevision: REV_1,
          change: { kind: "purgeAll" } as unknown as MemoryChange,
        },
        "unsafe_input",
      ],
    ])(
      "rejects invalid update input (%s) without invoking IPC",
      async (_label, scope, request, expectedError) => {
        await expect(port.update(scope, request)).rejects.toBe(expectedError);
        expect(invoke).not.toHaveBeenCalled();
        expect(errorSpy).not.toHaveBeenCalled();
      },
    );

    it("rejects update readback when revision remains null after write", async () => {
      invoke.mockResolvedValueOnce(emptySnapshot);

      await expect(
        port.update(SCOPE_A, {
          expectedRevision: null,
          change: { kind: "capture", text: "普通记录" },
        }),
      ).rejects.toBe("invalid_result");
    });

    it("rejects update readback when response scope mismatches request scope", async () => {
      invoke.mockResolvedValueOnce({
        ...populatedSnapshot,
        scope: SCOPE_B,
      });

      await expect(
        port.update(SCOPE_A, {
          expectedRevision: REV_1,
          change: { kind: "retryCleanup" },
        }),
      ).rejects.toBe("invalid_result");
    });

    it("maps unknown native update error to pending_verification without logging or leaking raw text", async () => {
      invoke.mockRejectedValueOnce(
        new Error("IPC channel reset while saving 私密正文内容"),
      );

      await expect(
        port.update(SCOPE_A, {
          expectedRevision: null,
          change: { kind: "capture", text: "普通记录" },
        }),
      ).rejects.toBe("pending_verification");
      expect(errorSpy).not.toHaveBeenCalled();
      expect(warnSpy).not.toHaveBeenCalled();
      expect(logSpy).not.toHaveBeenCalled();
    });
  });
});
