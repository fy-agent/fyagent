import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  WORKBENCH_RULES_ERRORS,
  WORKBENCH_RULES_MAX_CURRENT_CHARS,
  isItemEligibleForRulesFilename,
  resolveWorkbenchRulesDecision,
  type WorkbenchRulesConfirmRequest,
  type WorkbenchRulesPort,
  type WorkbenchRulesPreview,
  type WorkbenchRulesPreviewRequest,
} from "@/shared/features/workbench-rules";
import type { Item } from "@/shared/features/workbench-memory";
import { createWorkbenchRulesPort } from "@/shared/platform/tauri/feature-ports/workbenchRules";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

const SCOPE_A = "a1111111-1111-4111-8111-11111111111a";
const SCOPE_B = "b2222222-2222-4222-8222-22222222222b";
const REV_1 = "c3333333-3333-4333-8333-33333333333c";
const ITEM_ID = "e5555555-5555-4555-8555-55555555555e";
const OTHER_ITEM_ID = "e5555555-5555-4555-8555-55555555555f";
const TOKEN_1 = "f7777777-7777-4777-8777-77777777777a";
const TOKEN_2 = "f7777777-7777-4777-8777-77777777777b";

const basePreviewRequest: WorkbenchRulesPreviewRequest = {
  expectedRevision: REV_1,
  itemId: ITEM_ID,
  version: 2,
  filename: "AGENTS.md",
};

const bindPreviewResponse: WorkbenchRulesPreview = {
  scope: SCOPE_A,
  token: TOKEN_1,
  itemId: ITEM_ID,
  filename: "AGENTS.md",
  folder: "my-workspace",
  status: "bind",
  current: null,
  proposed:
    "<!-- fyagent:managed:start -->\n先给结论再给步骤。\n<!-- fyagent:managed:end -->",
};

const updatePreviewResponse: WorkbenchRulesPreview = {
  scope: SCOPE_A,
  token: TOKEN_1,
  itemId: ITEM_ID,
  filename: "AGENTS.md",
  folder: "my-workspace",
  status: "update",
  current:
    "<!-- fyagent:managed:start -->\n旧约定。\n<!-- fyagent:managed:end -->",
  proposed:
    "<!-- fyagent:managed:start -->\n新约定。\n<!-- fyagent:managed:end -->",
};

function makeItem(overrides: Partial<Item> = {}): Item {
  return {
    id: ITEM_ID,
    version: 2,
    text: "回复保持简洁中文。",
    origin: "manual",
    locator: "manual",
    capturedAtMs: 1_760_000_000_000,
    confidence: "user_confirmed",
    scope: "project",
    allowedAgents: ["codex", "claude-code"],
    expiresAtMs: null,
    ruleKey: null,
    paused: false,
    expired: false,
    ...overrides,
  };
}

describe("workbenchRules domain helpers", () => {
  it("maps preview status strictly to allowed confirm decisions and blocks conflict", () => {
    expect(resolveWorkbenchRulesDecision("bind")).toBe("bind");
    expect(resolveWorkbenchRulesDecision("adopt")).toBe("bind");
    expect(resolveWorkbenchRulesDecision("update")).toBe("sync");
    expect(resolveWorkbenchRulesDecision("unchanged")).toBe("sync");
    expect(resolveWorkbenchRulesDecision("import")).toBe("import");
    expect(resolveWorkbenchRulesDecision("conflict")).toBeNull();
  });

  it("enforces item eligibility for AGENTS.md (codex) and CLAUDE.md (claude-code)", () => {
    const eligibleBoth = makeItem();
    expect(isItemEligibleForRulesFilename(eligibleBoth, "AGENTS.md")).toBe(
      true,
    );
    expect(isItemEligibleForRulesFilename(eligibleBoth, "CLAUDE.md")).toBe(
      true,
    );

    const codexOnly = makeItem({ allowedAgents: ["codex"] });
    expect(isItemEligibleForRulesFilename(codexOnly, "AGENTS.md")).toBe(true);
    expect(isItemEligibleForRulesFilename(codexOnly, "CLAUDE.md")).toBe(false);

    const claudeOnly = makeItem({ allowedAgents: ["claude-code"] });
    expect(isItemEligibleForRulesFilename(claudeOnly, "AGENTS.md")).toBe(false);
    expect(isItemEligibleForRulesFilename(claudeOnly, "CLAUDE.md")).toBe(true);

    expect(
      isItemEligibleForRulesFilename(makeItem({ paused: true }), "AGENTS.md"),
    ).toBe(false);
    expect(
      isItemEligibleForRulesFilename(
        makeItem({ expiresAtMs: 1_900_000_000_000, expired: false }),
        "AGENTS.md",
      ),
    ).toBe(false);
    expect(
      isItemEligibleForRulesFilename(
        makeItem({ scope: "personal" }),
        "AGENTS.md",
      ),
    ).toBe(false);
    expect(
      isItemEligibleForRulesFilename(
        makeItem({ allowedAgents: ["opencode"] }),
        "AGENTS.md",
      ),
    ).toBe(false);
  });
});

describe("createWorkbenchRulesPort Tauri contract", () => {
  let port: WorkbenchRulesPort;
  let errorSpy: ReturnType<typeof vi.spyOn>;
  let warnSpy: ReturnType<typeof vi.spyOn>;
  let logSpy: ReturnType<typeof vi.spyOn>;

  beforeEach(() => {
    invoke.mockReset();
    port = createWorkbenchRulesPort();
    errorSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    warnSpy = vi.spyOn(console, "warn").mockImplementation(() => {});
    logSpy = vi.spyOn(console, "log").mockImplementation(() => {});
  });

  afterEach(() => {
    errorSpy.mockRestore();
    warnSpy.mockRestore();
    logSpy.mockRestore();
  });

  describe("preview(scope, request)", () => {
    it("returns null when native folder picker is cancelled", async () => {
      invoke.mockResolvedValueOnce(null);

      const result = await port.preview(SCOPE_A, basePreviewRequest);

      expect(result).toBeNull();
      expect(invoke.mock.calls).toEqual([
        [
          "preview_workbench_rules",
          { scope: SCOPE_A, request: basePreviewRequest },
        ],
      ]);
    });

    it("accepts bind with current=null and all non-bind statuses with non-empty managed text", async () => {
      invoke.mockResolvedValueOnce(bindPreviewResponse);
      const bound = await port.preview(SCOPE_A, basePreviewRequest);
      expect(bound).toEqual(bindPreviewResponse);
      expect(bound).not.toBe(bindPreviewResponse);

      for (const status of [
        "adopt",
        "update",
        "unchanged",
        "import",
        "conflict",
      ] as const) {
        const wire: WorkbenchRulesPreview = {
          ...updatePreviewResponse,
          filename: "CLAUDE.md",
          status,
        };
        invoke.mockResolvedValueOnce(wire);
        const parsed = await port.preview(SCOPE_A, {
          ...basePreviewRequest,
          filename: "CLAUDE.md",
        });
        expect(parsed).toEqual(wire);
      }
    });

    it("enforces exact 16000 JS chars limit on current text (including UTF-16 surrogate pairs)", async () => {
      expect(WORKBENCH_RULES_MAX_CURRENT_CHARS).toBe(16_000);

      const maxAscii = "a".repeat(16_000);
      invoke.mockResolvedValueOnce({
        ...updatePreviewResponse,
        current: maxAscii,
      });
      const okAscii = await port.preview(SCOPE_A, basePreviewRequest);
      expect(okAscii?.current).toBe(maxAscii);

      const maxEmoji = "🙂".repeat(8_000);
      expect(maxEmoji.length).toBe(16_000);
      invoke.mockResolvedValueOnce({
        ...updatePreviewResponse,
        current: maxEmoji,
      });
      const okEmoji = await port.preview(SCOPE_A, basePreviewRequest);
      expect(okEmoji?.current).toBe(maxEmoji);

      invoke.mockResolvedValueOnce({
        ...updatePreviewResponse,
        current: "a".repeat(16_001),
      });
      await expect(port.preview(SCOPE_A, basePreviewRequest)).rejects.toBe(
        "invalid_result",
      );

      const overEmoji = "🙂".repeat(8_001);
      expect(overEmoji.length).toBe(16_002);
      invoke.mockResolvedValueOnce({
        ...updatePreviewResponse,
        current: overEmoji,
      });
      await expect(port.preview(SCOPE_A, basePreviewRequest)).rejects.toBe(
        "invalid_result",
      );
    });

    it.each<[string, string, unknown]>([
      ["uppercase scope", SCOPE_A.toUpperCase(), basePreviewRequest],
      [
        "null expectedRevision",
        SCOPE_A,
        { ...basePreviewRequest, expectedRevision: null },
      ],
      [
        "uppercase itemId",
        SCOPE_A,
        { ...basePreviewRequest, itemId: ITEM_ID.toUpperCase() },
      ],
      ["version 0", SCOPE_A, { ...basePreviewRequest, version: 0 }],
      [
        "disallowed filename",
        SCOPE_A,
        { ...basePreviewRequest, filename: "README.md" },
      ],
      [
        "extra path field forbidden",
        SCOPE_A,
        { ...basePreviewRequest, path: "/Users/alice/repo/AGENTS.md" },
      ],
      [
        "extra arbitrary content field forbidden",
        SCOPE_A,
        { ...basePreviewRequest, content: "arbitrary" },
      ],
    ])(
      "rejects invalid preview request (%s) before invoking IPC",
      async (_label, scope, request) => {
        await expect(
          port.preview(scope, request as WorkbenchRulesPreviewRequest),
        ).rejects.toBe("unsafe_input");
        expect(invoke).not.toHaveBeenCalled();
      },
    );

    it.each<[string, unknown, string]>([
      ["non-object response", "bad", "invalid_result"],
      [
        "mismatched scope",
        { ...bindPreviewResponse, scope: SCOPE_B },
        "invalid_result",
      ],
      [
        "mismatched itemId",
        { ...bindPreviewResponse, itemId: OTHER_ITEM_ID },
        "invalid_result",
      ],
      [
        "mismatched filename",
        { ...bindPreviewResponse, filename: "CLAUDE.md" },
        "invalid_result",
      ],
      [
        "uppercase token",
        { ...bindPreviewResponse, token: TOKEN_1.toUpperCase() },
        "invalid_result",
      ],
      [
        "extra key in response",
        { ...bindPreviewResponse, fullPath: "/Users/alice/repo" },
        "invalid_result",
      ],
      [
        "folder containing posix slash",
        { ...bindPreviewResponse, folder: "/Users/alice/repo" },
        "invalid_result",
      ],
      [
        "folder containing backslash",
        { ...bindPreviewResponse, folder: "C:\\repo" },
        "invalid_result",
      ],
      [
        "folder containing drive colon",
        { ...bindPreviewResponse, folder: "C:repo" },
        "invalid_result",
      ],
      [
        "folder traversal dotdot",
        { ...bindPreviewResponse, folder: ".." },
        "invalid_result",
      ],
      [
        "empty folder",
        { ...bindPreviewResponse, folder: "   " },
        "invalid_result",
      ],
      [
        "bind with non-null current",
        { ...bindPreviewResponse, current: "unexpected" },
        "invalid_result",
      ],
      [
        "adopt with null current",
        { ...updatePreviewResponse, status: "adopt", current: null },
        "invalid_result",
      ],
      [
        "update with null current",
        { ...updatePreviewResponse, status: "update", current: null },
        "invalid_result",
      ],
      [
        "unchanged with null current",
        { ...updatePreviewResponse, status: "unchanged", current: null },
        "invalid_result",
      ],
      [
        "import with null current",
        { ...updatePreviewResponse, status: "import", current: null },
        "invalid_result",
      ],
      [
        "conflict with null current",
        { ...updatePreviewResponse, status: "conflict", current: null },
        "invalid_result",
      ],
      [
        "whitespace-only current on update",
        { ...updatePreviewResponse, current: "   \n  " },
        "invalid_result",
      ],
      [
        "empty proposed",
        { ...bindPreviewResponse, proposed: "   " },
        "invalid_result",
      ],
      [
        "unknown status",
        { ...updatePreviewResponse, status: "overwrite" },
        "invalid_result",
      ],
      [
        "sensitive secret in current text",
        {
          ...updatePreviewResponse,
          current: "token sk-proj-1234567890abcdef123456",
        },
        "sensitive_content",
      ],
      [
        "sensitive secret in proposed text",
        {
          ...bindPreviewResponse,
          proposed: "密码：SuperSecret99",
        },
        "sensitive_content",
      ],
    ])(
      "rejects untrusted preview response: %s",
      async (_label, wire, expectedError) => {
        invoke.mockResolvedValueOnce(wire);

        await expect(port.preview(SCOPE_A, basePreviewRequest)).rejects.toBe(
          expectedError,
        );
        expect(errorSpy).not.toHaveBeenCalled();
        expect(warnSpy).not.toHaveBeenCalled();
        expect(logSpy).not.toHaveBeenCalled();
      },
    );

    it("maps unknown native preview error to fixed code without leaking raw message", async () => {
      invoke.mockRejectedValueOnce(
        new Error("ENOENT /Users/alice/secret-project/AGENTS.md"),
      );

      await expect(port.preview(SCOPE_A, basePreviewRequest)).rejects.toBe(
        "failed",
      );
      expect(errorSpy).not.toHaveBeenCalled();
      expect(warnSpy).not.toHaveBeenCalled();
      expect(logSpy).not.toHaveBeenCalled();
    });

    it.each(WORKBENCH_RULES_ERRORS)(
      "preserves allowlisted native error code %s on preview",
      async (code) => {
        invoke.mockRejectedValueOnce(code);
        await expect(port.preview(SCOPE_A, basePreviewRequest)).rejects.toBe(
          code,
        );
      },
    );
  });

  describe("confirm(scope, request)", () => {
    it("confirms bind and sync returning strict verified result", async () => {
      for (const decision of ["bind", "sync"] as const) {
        const request: WorkbenchRulesConfirmRequest = {
          token: TOKEN_1,
          decision,
        };
        const response = {
          scope: SCOPE_A,
          token: TOKEN_1,
          status: "verified" as const,
        };
        invoke.mockResolvedValueOnce(response);

        const result = await port.confirm(SCOPE_A, request);

        expect(result).toEqual(response);
        expect(result).not.toBe(response);
        expect(invoke).toHaveBeenLastCalledWith("confirm_workbench_rules", {
          scope: SCOPE_A,
          request,
        });
      }
    });

    it("confirms import returning strict captured result", async () => {
      const request: WorkbenchRulesConfirmRequest = {
        token: TOKEN_1,
        decision: "import",
      };
      const response = {
        scope: SCOPE_A,
        token: TOKEN_1,
        status: "captured" as const,
      };
      invoke.mockResolvedValueOnce(response);

      const result = await port.confirm(SCOPE_A, request);

      expect(result).toEqual(response);
      expect(invoke.mock.calls).toEqual([
        ["confirm_workbench_rules", { scope: SCOPE_A, request }],
      ]);
    });

    it.each<[string, string, unknown]>([
      [
        "uppercase scope",
        SCOPE_A.toUpperCase(),
        { token: TOKEN_1, decision: "bind" },
      ],
      ["invalid token", SCOPE_A, { token: "not-uuid", decision: "bind" }],
      [
        "conflict decision forbidden",
        SCOPE_A,
        { token: TOKEN_1, decision: "conflict" },
      ],
      [
        "extra path field forbidden",
        SCOPE_A,
        { token: TOKEN_1, decision: "sync", path: "/tmp/AGENTS.md" },
      ],
      [
        "extra content field forbidden",
        SCOPE_A,
        { token: TOKEN_1, decision: "sync", proposed: "abc" },
      ],
    ])(
      "rejects invalid confirm request (%s) without invoking IPC",
      async (_label, scope, request) => {
        await expect(
          port.confirm(scope, request as WorkbenchRulesConfirmRequest),
        ).rejects.toBe("unsafe_input");
        expect(invoke).not.toHaveBeenCalled();
      },
    );

    it.each<[string, WorkbenchRulesConfirmRequest, unknown]>([
      [
        "mismatched scope",
        { token: TOKEN_1, decision: "bind" },
        { scope: SCOPE_B, token: TOKEN_1, status: "verified" },
      ],
      [
        "mismatched token",
        { token: TOKEN_1, decision: "sync" },
        { scope: SCOPE_A, token: TOKEN_2, status: "verified" },
      ],
      [
        "captured returned for bind",
        { token: TOKEN_1, decision: "bind" },
        { scope: SCOPE_A, token: TOKEN_1, status: "captured" },
      ],
      [
        "captured returned for sync",
        { token: TOKEN_1, decision: "sync" },
        { scope: SCOPE_A, token: TOKEN_1, status: "captured" },
      ],
      [
        "verified returned for import",
        { token: TOKEN_1, decision: "import" },
        { scope: SCOPE_A, token: TOKEN_1, status: "verified" },
      ],
      [
        "extra property in confirm response",
        { token: TOKEN_1, decision: "bind" },
        { scope: SCOPE_A, token: TOKEN_1, status: "verified", extra: 1 },
      ],
    ])(
      "rejects untrusted confirm result: %s",
      async (_label, request, wire) => {
        invoke.mockResolvedValueOnce(wire);

        await expect(port.confirm(SCOPE_A, request)).rejects.toBe(
          "invalid_result",
        );
      },
    );

    it("maps unknown native confirm error to pending_verification without logging or leaking raw text", async () => {
      invoke.mockRejectedValueOnce(
        new Error("IPC disconnected while writing /Users/alice/repo/AGENTS.md"),
      );

      await expect(
        port.confirm(SCOPE_A, { token: TOKEN_1, decision: "sync" }),
      ).rejects.toBe("pending_verification");
      expect(errorSpy).not.toHaveBeenCalled();
      expect(warnSpy).not.toHaveBeenCalled();
      expect(logSpy).not.toHaveBeenCalled();
    });
  });
});
